use askama::Template;
use axum::{
    extract::{Path, State},
    http::{StatusCode, header},
    response::{IntoResponse, Redirect, Response},
};
use sqlx::FromRow;

use crate::db::record_audit;
use crate::domain::models::User;
use crate::error::{AppError, AppResult};
use crate::torn::tos::{TosDisclosure, event_tracking_tos, login_tos, staff_item_verify_tos};
use crate::web::{AppState, StaticAssets, auth::RequireUser, format_ts_utc, render_template};

pub async fn health() -> impl IntoResponse {
    (StatusCode::OK, "ok")
}

pub async fn serve_static(Path(path): Path<String>) -> Response {
    let clean = path.trim_start_matches('/');
    match StaticAssets::get(clean) {
        Some(content) => {
            let mime = mime_guess::from_path(clean).first_or_octet_stream();
            (
                [
                    (header::CONTENT_TYPE, mime.as_ref().to_string()),
                    (header::CACHE_CONTROL, "public, max-age=3600".to_string()),
                ],
                content.data,
            )
                .into_response()
        }
        None => StatusCode::NOT_FOUND.into_response(),
    }
}

/// Authenticated serving of local proof images with strict filename sanitization (no path traversal).
pub async fn serve_upload(
    RequireUser(_user): RequireUser,
    State(state): State<AppState>,
    Path(filename): Path<String>,
) -> AppResult<Response> {
    if filename.contains('/') || filename.contains('\\') || filename.contains("..") {
        return Err(AppError::BadRequest("Invalid filename".into()));
    }
    let full_path = state.cfg.server.uploads_dir.join(&filename);
    let bytes = tokio::fs::read(&full_path)
        .await
        .map_err(|_| AppError::NotFound("Proof image not found".into()))?;
    let mime = mime_guess::from_path(&filename).first_or_octet_stream();
    Ok((
        [
            (header::CONTENT_TYPE, mime.as_ref().to_string()),
            (header::CACHE_CONTROL, "private, max-age=86400".to_string()),
        ],
        bytes,
    )
        .into_response())
}

#[derive(Template)]
#[template(path = "tos.html")]
struct TosPageTemplate {
    app_name: String,
    torn_comment: String,
    login_tos: TosDisclosure,
    tracking_tos: TosDisclosure,
    verify_tos: TosDisclosure,
    user: Option<User>,
}

pub async fn tos_page(
    State(state): State<AppState>,
    req: axum::http::Request<axum::body::Body>,
) -> AppResult<Response> {
    let (parts, _) = req.into_parts();
    let user = crate::web::auth::extract_session_user(&parts, &state).await?;
    render_template(TosPageTemplate {
        app_name: state.cfg.branding.app_name.clone(),
        torn_comment: state.cfg.branding.torn_api_comment.clone(),
        login_tos: login_tos(),
        tracking_tos: event_tracking_tos(),
        verify_tos: staff_item_verify_tos(),
        user,
    })
}

#[derive(Debug, FromRow)]
struct PlayerKeyRow {
    event_id: i64,
    event_slug: String,
    event_title: String,
    event_status: String,
    key_last4: String,
    access_type: String,
    status: String,
    last_error_msg: String,
    last_sync_at: Option<i64>,
}

struct PlayerKeyDisplay {
    event_id: i64,
    event_slug: String,
    event_title: String,
    event_status: String,
    key_last4: String,
    access_type: String,
    status: String,
    last_error_msg: String,
    last_sync_str: String,
}

#[derive(Template)]
#[template(path = "settings.html")]
struct SettingsTemplate {
    app_name: String,
    user: User,
    keys: Vec<PlayerKeyDisplay>,
    tos: TosDisclosure,
}

pub async fn settings_page(
    RequireUser(user): RequireUser,
    State(state): State<AppState>,
) -> AppResult<Response> {
    let rows: Vec<PlayerKeyRow> = sqlx::query_as(
        r#"SELECT k.event_id, e.slug AS event_slug, e.title AS event_title, e.status AS event_status,
                  k.key_last4, k.access_type, k.status, k.last_error_code, k.last_error_msg, k.last_sync_at
           FROM event_api_keys k
           JOIN events e ON e.id = k.event_id
           WHERE k.torn_id = ?
           ORDER BY k.created_at DESC"#,
    )
    .bind(user.torn_id)
    .fetch_all(&state.pool)
    .await?;

    let keys = rows
        .into_iter()
        .map(|r| PlayerKeyDisplay {
            event_id: r.event_id,
            event_slug: r.event_slug,
            event_title: r.event_title,
            event_status: r.event_status,
            key_last4: r.key_last4,
            access_type: r.access_type,
            status: r.status,
            last_error_msg: r.last_error_msg,
            last_sync_str: format_ts_utc(r.last_sync_at),
        })
        .collect();

    render_template(SettingsTemplate {
        app_name: state.cfg.branding.app_name.clone(),
        user,
        keys,
        tos: event_tracking_tos(),
    })
}

/// Permanently deletes the player's encrypted event API key from SQLite.
pub async fn revoke_my_key(
    RequireUser(user): RequireUser,
    State(state): State<AppState>,
    Path(event_id): Path<i64>,
) -> AppResult<Response> {
    let res = sqlx::query("DELETE FROM event_api_keys WHERE event_id = ? AND torn_id = ?")
        .bind(event_id)
        .bind(user.torn_id)
        .execute(&state.pool)
        .await?;

    if res.rows_affected() > 0 {
        let _ = record_audit(
            &state.pool,
            Some(event_id),
            user.torn_id,
            &user.name,
            "privacy",
            "player_key_revoked",
            &format!("{} purged their stored event API key", user.name),
            serde_json::json!({}),
        )
        .await;
    }

    Ok(Redirect::to("/settings").into_response())
}
