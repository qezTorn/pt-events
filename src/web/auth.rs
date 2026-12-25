use askama::Template;
use axum::{
    Form,
    extract::{FromRequestParts, State},
    http::{HeaderValue, header, request::Parts},
    response::{IntoResponse, Redirect, Response},
};
use serde::Deserialize;
use zeroize::Zeroizing;

use crate::crypto::{generate_session_token, hash_session_token};
use crate::domain::models::User;
use crate::error::{AppError, AppResult};
use crate::torn::tos::{TosDisclosure, login_custom_key_url, login_tos};
use crate::web::{AppState, render_template};

pub const SESSION_COOKIE_NAME: &str = "pt_events_session";

pub struct RequireUser(pub User);
pub struct RequireEventsTeam(pub User);
pub struct RequireAdmin(pub User);

impl FromRequestParts<AppState> for RequireUser {
    type Rejection = AppError;

    async fn from_request_parts(parts: &mut Parts, state: &AppState) -> Result<Self, Self::Rejection> {
        let user = extract_session_user(parts, state).await?;
        user.map(RequireUser).ok_or(AppError::Unauthorized)
    }
}

impl FromRequestParts<AppState> for RequireEventsTeam {
    type Rejection = AppError;

    async fn from_request_parts(parts: &mut Parts, state: &AppState) -> Result<Self, Self::Rejection> {
        let RequireUser(user) = RequireUser::from_request_parts(parts, state).await?;
        if user.is_events_team() {
            Ok(RequireEventsTeam(user))
        } else {
            Err(AppError::Forbidden(
                "This area requires Events Team or Admin permissions.".into(),
            ))
        }
    }
}

impl FromRequestParts<AppState> for RequireAdmin {
    type Rejection = AppError;

    async fn from_request_parts(parts: &mut Parts, state: &AppState) -> Result<Self, Self::Rejection> {
        let RequireUser(user) = RequireUser::from_request_parts(parts, state).await?;
        if user.is_admin() {
            Ok(RequireAdmin(user))
        } else {
            Err(AppError::Forbidden("This area requires Admin permissions.".into()))
        }
    }
}

pub async fn extract_session_user(parts: &Parts, state: &AppState) -> AppResult<Option<User>> {
    let Some(cookie_header) = parts.headers.get(header::COOKIE).and_then(|v| v.to_str().ok()) else {
        return Ok(None);
    };
    let Some(raw_token) = parse_cookie(cookie_header, SESSION_COOKIE_NAME) else {
        return Ok(None);
    };
    let token_hash = hash_session_token(raw_token);
    let now = chrono::Utc::now().timestamp();

    let user: Option<User> = sqlx::query_as(
        r#"SELECT u.torn_id, u.name, u.faction_id, u.faction_name, u.role, u.last_login_at
           FROM sessions s
           JOIN users u ON u.torn_id = s.torn_id
           WHERE s.token_hash = ? AND s.expires_at > ?"#,
    )
    .bind(&token_hash)
    .bind(now)
    .fetch_optional(&state.pool)
    .await?;

    if user.is_some() {
        let _ = sqlx::query("UPDATE sessions SET last_seen_at = ? WHERE token_hash = ?")
            .bind(now)
            .bind(&token_hash)
            .execute(&state.pool)
            .await;
    }

    Ok(user)
}

fn parse_cookie<'a>(header_val: &'a str, name: &str) -> Option<&'a str> {
    for part in header_val.split(';') {
        let trimmed = part.trim();
        if let Some((k, v)) = trimmed.split_once('=')
            && k.trim() == name
        {
            return Some(v.trim());
        }
    }
    None
}

#[derive(Template)]
#[template(path = "login.html")]
struct LoginTemplate {
    app_name: String,
    family_name: String,
    custom_key_url: String,
    tos: TosDisclosure,
    error: Option<String>,
}

pub async fn login_page(State(state): State<AppState>) -> AppResult<Response> {
    render_template(LoginTemplate {
        app_name: state.cfg.branding.app_name.clone(),
        family_name: state.cfg.branding.family_name.clone(),
        custom_key_url: login_custom_key_url(&state.cfg.branding.app_name),
        tos: login_tos(),
        error: None,
    })
}

#[derive(Deserialize)]
pub struct LoginForm {
    pub api_key: String,
}

/// Verifies Torn API key live via `/v2/key/info` + `/v2/user/basic`, enforces family faction allowlist,
/// issues HttpOnly session cookie, and NEVER persists the login API key!
pub async fn login_submit(
    State(state): State<AppState>,
    Form(form): Form<LoginForm>,
) -> AppResult<Response> {
    let api_key = Zeroizing::new(form.api_key.trim().to_string());
    if api_key.len() != 16 || !api_key.chars().all(|c| c.is_ascii_alphanumeric()) {
        return render_login_error(
            &state,
            "Please enter a valid 16-character Torn API key (Public or Custom user:basic).",
        );
    }

    let key_info = match state.torn.key_info(&api_key).await {
        Ok(k) => k,
        Err(e) => return render_login_error(&state, &format!("Could not verify API key with Torn: {e}")),
    };

    let verified = match state.torn.user_basic(&api_key, &key_info).await {
        Ok(u) => u,
        Err(e) => return render_login_error(&state, &format!("Could not load your Torn profile: {e}")),
    };

    // Drop login API key immediately — never stored on disk or logged!
    drop(api_key);

    let is_bootstrap_admin = state.cfg.bootstrap.admin_torn_ids.contains(&verified.torn_id);

    // Check existing role or family faction allowlist
    let existing_role: Option<String> = sqlx::query_scalar("SELECT role FROM users WHERE torn_id = ?")
        .bind(verified.torn_id)
        .fetch_optional(&state.pool)
        .await?;

    let allowed_count: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM allowed_factions")
        .fetch_one(&state.pool)
        .await?;

    let in_allowed_faction = if let Some(fid) = verified.faction_id {
        let found: i64 =
            sqlx::query_scalar("SELECT COUNT(*) FROM allowed_factions WHERE faction_id = ?")
                .bind(fid)
                .fetch_one(&state.pool)
                .await?;
        found > 0
    } else {
        false
    };

    let is_existing_staff = matches!(existing_role.as_deref(), Some("admin" | "events_team"));
    if !is_bootstrap_admin && !is_existing_staff && allowed_count > 0 && !in_allowed_faction {
        return render_login_error(
            &state,
            "Access restricted: your current Torn faction is not on this site's PT family allowlist. Ask an Admin to add your faction ID.",
        );
    }

    // If database has zero users yet and no bootstrap admin was configured, promote the very first user to Admin
    let total_users: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM users")
        .fetch_one(&state.pool)
        .await?;
    let role = if is_bootstrap_admin || (total_users == 0 && state.cfg.bootstrap.admin_torn_ids.is_empty()) {
        "admin".to_string()
    } else {
        existing_role.unwrap_or_else(|| "player".to_string())
    };

    let now = chrono::Utc::now().timestamp();
    sqlx::query(
        r#"INSERT INTO users (torn_id, name, faction_id, faction_name, role, last_login_at, created_at, updated_at)
           VALUES (?, ?, ?, ?, ?, ?, ?, ?)
           ON CONFLICT(torn_id) DO UPDATE SET
             name = excluded.name,
             faction_id = excluded.faction_id,
             faction_name = CASE WHEN excluded.faction_name != '' THEN excluded.faction_name ELSE users.faction_name END,
             role = CASE WHEN excluded.role = 'admin' THEN 'admin' ELSE users.role END,
             last_login_at = excluded.last_login_at,
             updated_at = excluded.updated_at"#,
    )
    .bind(verified.torn_id)
    .bind(&verified.name)
    .bind(verified.faction_id)
    .bind(&verified.faction_name)
    .bind(&role)
    .bind(now)
    .bind(now)
    .bind(now)
    .execute(&state.pool)
    .await?;

    let (raw_token, token_hash) = generate_session_token();
    let ttl_secs = state.cfg.security.session_ttl_hours * 3600;
    let expires_at = now + ttl_secs;

    sqlx::query(
        "INSERT INTO sessions (token_hash, torn_id, expires_at, created_at, last_seen_at) VALUES (?, ?, ?, ?, ?)",
    )
    .bind(&token_hash)
    .bind(verified.torn_id)
    .bind(expires_at)
    .bind(now)
    .bind(now)
    .execute(&state.pool)
    .await?;

    let secure_attr = if state.cfg.server.behind_https_proxy {
        "; Secure"
    } else {
        ""
    };
    let cookie = format!(
        "{SESSION_COOKIE_NAME}={raw_token}; HttpOnly; SameSite=Lax; Path=/; Max-Age={ttl_secs}{secure_attr}"
    );

    let mut resp = Redirect::to("/").into_response();
    resp.headers_mut().insert(
        header::SET_COOKIE,
        HeaderValue::from_str(&cookie).map_err(|e| AppError::Internal(e.into()))?,
    );
    Ok(resp)
}

fn render_login_error(state: &AppState, msg: &str) -> AppResult<Response> {
    render_template(LoginTemplate {
        app_name: state.cfg.branding.app_name.clone(),
        family_name: state.cfg.branding.family_name.clone(),
        custom_key_url: login_custom_key_url(&state.cfg.branding.app_name),
        tos: login_tos(),
        error: Some(msg.to_string()),
    })
}

pub async fn logout(
    State(state): State<AppState>,
    req: axum::http::Request<axum::body::Body>,
) -> AppResult<Response> {
    if let Some(cookie_hdr) = req.headers().get(header::COOKIE).and_then(|v| v.to_str().ok())
        && let Some(raw_token) = parse_cookie(cookie_hdr, SESSION_COOKIE_NAME)
    {
        let hash = hash_session_token(raw_token);
        let _ = sqlx::query("DELETE FROM sessions WHERE token_hash = ?")
            .bind(&hash)
            .execute(&state.pool)
            .await;
    }

    let secure_attr = if state.cfg.server.behind_https_proxy {
        "; Secure"
    } else {
        ""
    };
    let cookie = format!("{SESSION_COOKIE_NAME}=; HttpOnly; SameSite=Lax; Path=/; Max-Age=0{secure_attr}");
    let mut resp = Redirect::to("/login").into_response();
    resp.headers_mut().insert(
        header::SET_COOKIE,
        HeaderValue::from_str(&cookie).map_err(|e| AppError::Internal(e.into()))?,
    );
    Ok(resp)
}

#[derive(Deserialize)]
pub struct TokenLoginForm {
    pub automation_token: String,
}

/// Optional browser sign-in using an Admin-issued PT Events Automation Token (`pte_...`)
/// ONLY if that token was explicitly granted the `web_login` scope. Zero Torn API keys involved!
pub async fn token_login_submit(
    State(state): State<AppState>,
    Form(form): Form<TokenLoginForm>,
) -> AppResult<Response> {
    let raw = form.automation_token.trim();
    if !raw.starts_with("pte_") {
        return render_login_error(
            &state,
            "Invalid automation token format (must start with pte_).",
        );
    }

    let token_hash = hash_session_token(raw);
    let now = chrono::Utc::now().timestamp();
    let token: Option<crate::domain::models::ApiTokenRow> = sqlx::query_as(
        r#"SELECT id, name, token_prefix, scopes, created_by_torn_id, last_used_at, expires_at, revoked_at, created_at
           FROM api_tokens
           WHERE token_hash = ? AND revoked_at IS NULL AND (expires_at IS NULL OR expires_at > ?)"#,
    )
    .bind(&token_hash)
    .bind(now)
    .fetch_optional(&state.pool)
    .await?;

    let Some(tok) = token else {
        return render_login_error(
            &state,
            "Automation token is invalid, expired, or has been revoked.",
        );
    };
    if !tok.has_scope("web_login") {
        return render_login_error(
            &state,
            "That automation token does not have the `web_login` scope. Use it via Authorization: Bearer on /api/v1/* or issue a token with web_login enabled.",
        );
    }

    let owner_name: String =
        sqlx::query_scalar("SELECT name FROM users WHERE torn_id = ?")
            .bind(tok.created_by_torn_id)
            .fetch_optional(&state.pool)
            .await?
            .unwrap_or_else(|| format!("Admin #{}", tok.created_by_torn_id));

    let (raw_session, session_hash) = generate_session_token();
    let ttl_secs = 24 * 3600; // Shorter 24h session for token logins
    let expires_at = now + ttl_secs;

    sqlx::query(
        "INSERT INTO sessions (token_hash, torn_id, expires_at, created_at, last_seen_at) VALUES (?, ?, ?, ?, ?)",
    )
    .bind(&session_hash)
    .bind(tok.created_by_torn_id)
    .bind(expires_at)
    .bind(now)
    .bind(now)
    .execute(&state.pool)
    .await?;

    let _ = sqlx::query("UPDATE api_tokens SET last_used_at = ? WHERE id = ?")
        .bind(now)
        .bind(tok.id)
        .execute(&state.pool)
        .await;

    let _ = crate::db::record_audit(
        &state.pool,
        None,
        tok.created_by_torn_id,
        &owner_name,
        "admin",
        "token_web_login",
        &format!("Browser session created via automation token '{}' ({}…)", tok.name, tok.token_prefix),
        serde_json::json!({ "token_id": tok.id, "token_name": tok.name }),
    )
    .await;

    let secure_attr = if state.cfg.server.behind_https_proxy {
        "; Secure"
    } else {
        ""
    };
    let cookie = format!(
        "{SESSION_COOKIE_NAME}={raw_session}; HttpOnly; SameSite=Lax; Path=/; Max-Age={ttl_secs}{secure_attr}"
    );
    let mut resp = Redirect::to("/templates").into_response();
    resp.headers_mut().insert(
        header::SET_COOKIE,
        HeaderValue::from_str(&cookie).map_err(|e| AppError::Internal(e.into()))?,
    );
    Ok(resp)
}
