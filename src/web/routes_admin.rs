use askama::Template;
use axum::{
    Form,
    extract::{Path, Query, State},
    response::{IntoResponse, Redirect, Response},
};
use serde::Deserialize;
use zeroize::Zeroizing;

use crate::db::record_audit;
use crate::domain::models::{AllowedFaction, User};
use crate::error::{AppError, AppResult};
use crate::web::{AppState, auth::RequireAdmin, format_ts_utc, render_template};

#[derive(Deserialize, Default)]
pub struct AdminQuery {
    pub msg: Option<String>,
    pub err: Option<String>,
}

struct FactionDisplay {
    f: AllowedFaction,
    synced_str: String,
    cached_members: i64,
}

#[derive(Template)]
#[template(path = "admin.html")]
struct AdminTemplate {
    app_name: String,
    torn_comment: String,
    user: User,
    factions: Vec<FactionDisplay>,
    users: Vec<User>,
    has_service_key: bool,
    log_cat_count: i64,
    log_type_count: i64,
    item_count: i64,
    active_keys_total: i64,
    flash_msg: Option<String>,
    flash_err: Option<String>,
}

pub async fn admin_page(
    RequireAdmin(user): RequireAdmin,
    State(state): State<AppState>,
    Query(q): Query<AdminQuery>,
) -> AppResult<Response> {
    let raw_factions: Vec<AllowedFaction> =
        sqlx::query_as("SELECT faction_id, name, tag, synced_at FROM allowed_factions ORDER BY name ASC")
            .fetch_all(&state.pool)
            .await?;

    let mut factions = Vec::with_capacity(raw_factions.len());
    for f in raw_factions {
        let count: i64 = sqlx::query_scalar(
            "SELECT COUNT(*) FROM faction_roster_cache WHERE faction_id = ?",
        )
        .bind(f.faction_id)
        .fetch_one(&state.pool)
        .await?;
        let synced_str = format_ts_utc(f.synced_at);
        factions.push(FactionDisplay {
            f,
            synced_str,
            cached_members: count,
        });
    }

    let users: Vec<User> = sqlx::query_as(
        "SELECT torn_id, name, faction_id, faction_name, role, last_login_at FROM users ORDER BY CASE role WHEN 'admin' THEN 0 WHEN 'events_team' THEN 1 ELSE 2 END, name ASC",
    )
    .fetch_all(&state.pool)
    .await?;

    let log_cat_count: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM torn_log_categories")
        .fetch_one(&state.pool)
        .await?;
    let log_type_count: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM torn_log_types")
        .fetch_one(&state.pool)
        .await?;
    let item_count: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM torn_items")
        .fetch_one(&state.pool)
        .await?;
    let active_keys_total: i64 =
        sqlx::query_scalar("SELECT COUNT(*) FROM event_api_keys WHERE status = 'active'")
            .fetch_one(&state.pool)
            .await?;

    render_template(AdminTemplate {
        app_name: state.cfg.branding.app_name.clone(),
        torn_comment: state.cfg.branding.torn_api_comment.clone(),
        user,
        factions,
        users,
        has_service_key: !state.cfg.torn_api.public_service_key.trim().is_empty(),
        log_cat_count,
        log_type_count,
        item_count,
        active_keys_total,
        flash_msg: q.msg,
        flash_err: q.err,
    })
}

#[derive(Deserialize)]
pub struct AddFactionForm {
    pub faction_id: i64,
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub tag: String,
}

pub async fn add_allowed_faction(
    RequireAdmin(user): RequireAdmin,
    State(state): State<AppState>,
    Form(form): Form<AddFactionForm>,
) -> AppResult<Response> {
    if form.faction_id <= 0 {
        return Err(AppError::BadRequest("Faction ID must be positive.".into()));
    }
    let name = if form.name.trim().is_empty() {
        format!("Faction #{}", form.faction_id)
    } else {
        form.name.trim().to_string()
    };
    let now = chrono::Utc::now().timestamp();

    sqlx::query(
        r#"INSERT INTO allowed_factions (faction_id, name, tag, added_by_torn_id, created_at)
           VALUES (?, ?, ?, ?, ?)
           ON CONFLICT(faction_id) DO UPDATE SET name = excluded.name, tag = excluded.tag"#,
    )
    .bind(form.faction_id)
    .bind(&name)
    .bind(form.tag.trim())
    .bind(user.torn_id)
    .bind(now)
    .execute(&state.pool)
    .await?;

    let _ = record_audit(
        &state.pool,
        None,
        user.torn_id,
        &user.name,
        "admin",
        "allowed_faction_added",
        &format!("{} [{}]", name, form.faction_id),
        serde_json::json!({ "faction_id": form.faction_id }),
    )
    .await;

    Ok(Redirect::to("/admin?msg=Faction+added+to+family+allowlist").into_response())
}

pub async fn remove_allowed_faction(
    RequireAdmin(user): RequireAdmin,
    State(state): State<AppState>,
    Path(faction_id): Path<i64>,
) -> AppResult<Response> {
    sqlx::query("DELETE FROM allowed_factions WHERE faction_id = ?")
        .bind(faction_id)
        .execute(&state.pool)
        .await?;

    let _ = record_audit(
        &state.pool,
        None,
        user.torn_id,
        &user.name,
        "admin",
        "allowed_faction_removed",
        &format!("Removed faction #{faction_id}"),
        serde_json::json!({ "faction_id": faction_id }),
    )
    .await;

    Ok(Redirect::to("/admin?msg=Faction+removed").into_response())
}

#[derive(Deserialize)]
pub struct UpdateRoleForm {
    pub torn_id: i64,
    pub role: String,
}

pub async fn update_user_role(
    RequireAdmin(user): RequireAdmin,
    State(state): State<AppState>,
    Form(form): Form<UpdateRoleForm>,
) -> AppResult<Response> {
    let role = match form.role.as_str() {
        "player" | "events_team" | "admin" => form.role.as_str(),
        _ => return Err(AppError::BadRequest("Invalid role".into())),
    };
    if form.torn_id == user.torn_id && role != "admin" {
        return Ok(Redirect::to(&format!(
            "/admin?err={}",
            urlencoding::encode("You cannot demote yourself from Admin.")
        ))
        .into_response());
    }

    let now = chrono::Utc::now().timestamp();
    sqlx::query("UPDATE users SET role = ?, updated_at = ? WHERE torn_id = ?")
        .bind(role)
        .bind(now)
        .bind(form.torn_id)
        .execute(&state.pool)
        .await?;

    let _ = record_audit(
        &state.pool,
        None,
        user.torn_id,
        &user.name,
        "admin",
        "user_role_updated",
        &format!("User [{}] -> {role}", form.torn_id),
        serde_json::json!({ "torn_id": form.torn_id, "role": role }),
    )
    .await;

    Ok(Redirect::to("/admin?msg=User+role+updated").into_response())
}

#[derive(Deserialize)]
pub struct PublicSyncKeyForm {
    #[serde(default)]
    pub public_api_key: String,
}

fn pick_public_key(state: &AppState, provided: &str) -> Result<Zeroizing<String>, String> {
    let p = provided.trim();
    if !p.is_empty() {
        return Ok(Zeroizing::new(p.to_string()));
    }
    let cfg_key = state.cfg.torn_api.public_service_key.trim();
    if !cfg_key.is_empty() {
        return Ok(Zeroizing::new(cfg_key.to_string()));
    }
    Err("No Public service key configured in config.toml. Paste a Public Torn API key for this one-time sync (it will not be stored).".into())
}

/// Syncs faction names, tags, and member rosters for all allowed family factions via public v2 endpoints.
pub async fn sync_family_rosters(
    RequireAdmin(user): RequireAdmin,
    State(state): State<AppState>,
    Form(form): Form<PublicSyncKeyForm>,
) -> AppResult<Response> {
    let key = match pick_public_key(&state, &form.public_api_key) {
        Ok(k) => k,
        Err(msg) => {
            return Ok(Redirect::to(&format!("/admin?err={}", urlencoding::encode(&msg))).into_response());
        }
    };

    let factions: Vec<(i64,)> = sqlx::query_as("SELECT faction_id FROM allowed_factions")
        .fetch_all(&state.pool)
        .await?;

    let now = chrono::Utc::now().timestamp();
    let mut total_members = 0usize;

    for (fid,) in factions {
        if let Ok(basic) = state.torn.faction_basic(fid, &key, Some(user.torn_id)).await {
            let _ = sqlx::query(
                "UPDATE allowed_factions SET name = ?, tag = ?, synced_at = ? WHERE faction_id = ?",
            )
            .bind(&basic.name)
            .bind(&basic.tag)
            .bind(now)
            .bind(fid)
            .execute(&state.pool)
            .await;
        }

        match state.torn.faction_members(fid, &key, Some(user.torn_id)).await {
            Ok(members) => {
                let mut tx = state.pool.begin().await?;
                sqlx::query("DELETE FROM faction_roster_cache WHERE faction_id = ?")
                    .bind(fid)
                    .execute(&mut *tx)
                    .await?;
                for m in &members {
                    sqlx::query(
                        r#"INSERT OR REPLACE INTO faction_roster_cache
                           (torn_id, name, faction_id, level, position, status_state, last_action_relative, synced_at)
                           VALUES (?, ?, ?, ?, ?, ?, ?, ?)"#,
                    )
                    .bind(m.torn_id)
                    .bind(&m.name)
                    .bind(fid)
                    .bind(m.level)
                    .bind(&m.position)
                    .bind(&m.status_state)
                    .bind(&m.last_action_relative)
                    .bind(now)
                    .execute(&mut *tx)
                    .await?;
                }
                tx.commit().await?;
                total_members += members.len();
            }
            Err(e) => {
                return Ok(Redirect::to(&format!(
                    "/admin?err={}",
                    urlencoding::encode(&format!("Failed syncing faction #{fid}: {e}"))
                ))
                .into_response());
            }
        }
    }

    drop(key);
    Ok(Redirect::to(&format!(
        "/admin?msg={}",
        urlencoding::encode(&format!("Synced {total_members} family roster member(s)."))
    ))
    .into_response())
}

/// Syncs Torn's public reference catalogs (`logcategories`, `logtypes`, `items`) so Events Team can
/// pick human-readable log names and items in the visual goal builder!
pub async fn sync_torn_catalogs(
    RequireAdmin(user): RequireAdmin,
    State(state): State<AppState>,
    Form(form): Form<PublicSyncKeyForm>,
) -> AppResult<Response> {
    let key = match pick_public_key(&state, &form.public_api_key) {
        Ok(k) => k,
        Err(msg) => {
            return Ok(Redirect::to(&format!("/admin?err={}", urlencoding::encode(&msg))).into_response());
        }
    };

    let now = chrono::Utc::now().timestamp();
    let cats = match state.torn.torn_log_categories(&key, Some(user.torn_id)).await {
        Ok(c) => c,
        Err(e) => {
            return Ok(Redirect::to(&format!(
                "/admin?err={}",
                urlencoding::encode(&format!("Failed syncing log categories: {e}"))
            ))
            .into_response());
        }
    };

    let mut tx = state.pool.begin().await?;
    for c in &cats {
        sqlx::query("INSERT OR REPLACE INTO torn_log_categories (id, title, synced_at) VALUES (?, ?, ?)")
            .bind(c.id)
            .bind(&c.title)
            .bind(now)
            .execute(&mut *tx)
            .await?;
    }
    tx.commit().await?;

    let types = state
        .torn
        .torn_log_types(&key, Some(user.torn_id))
        .await
        .unwrap_or_default();
    let mut tx = state.pool.begin().await?;
    for t in &types {
        sqlx::query("INSERT OR REPLACE INTO torn_log_types (id, title, category_id, synced_at) VALUES (?, ?, ?, ?)")
            .bind(t.id)
            .bind(&t.title)
            .bind(t.category_id)
            .bind(now)
            .execute(&mut *tx)
            .await?;
    }
    tx.commit().await?;

    let items = state
        .torn
        .torn_items(&key, Some(user.torn_id))
        .await
        .unwrap_or_default();
    let mut tx = state.pool.begin().await?;
    for it in &items {
        sqlx::query("INSERT OR REPLACE INTO torn_items (id, name, item_type, market_value, synced_at) VALUES (?, ?, ?, ?, ?)")
            .bind(it.id)
            .bind(&it.name)
            .bind(&it.item_type)
            .bind(it.market_value)
            .bind(now)
            .execute(&mut *tx)
            .await?;
    }
    tx.commit().await?;

    drop(key);

    Ok(Redirect::to(&format!(
        "/admin?msg={}",
        urlencoding::encode(&format!(
            "Synced {} log categories, {} log types, and {} Torn items.",
            cats.len(),
            types.len(),
            items.len()
        ))
    ))
    .into_response())
}
