pub mod auth;
pub mod routes_admin;
pub mod routes_api;
pub mod routes_events;
pub mod routes_manage;
pub mod routes_payouts;
pub mod routes_proofs;
pub mod routes_public;

use askama::Template;
use axum::{
    Router,
    extract::DefaultBodyLimit,
    http::header,
    response::{Html, IntoResponse, Response},
    routing::{get, post, put},
};
use rust_embed::RustEmbed;
use sqlx::SqlitePool;
use tower_http::trace::TraceLayer;

use crate::config::AppConfig;
use crate::crypto::KeyCipher;
use crate::domain::webhooks::WebhookDispatcher;
use crate::error::{AppError, AppResult};
use crate::sync::SyncCoordinator;
use crate::torn::TornClient;

#[derive(RustEmbed)]
#[folder = "static/"]
pub struct StaticAssets;

#[derive(Clone)]
pub struct AppState {
    pub pool: SqlitePool,
    pub cfg: AppConfig,
    pub torn: TornClient,
    pub cipher: KeyCipher,
    pub webhooks: WebhookDispatcher,
    pub sync: SyncCoordinator,
}

pub fn build_router(state: AppState) -> Router {
    let max_body = state.cfg.server.max_upload_bytes + (512 * 1024);

    Router::new()
        // Public & auth
        .route("/health", get(routes_public::health))
        .route("/tos", get(routes_public::tos_page))
        .route("/static/{*path}", get(routes_public::serve_static))
        .route("/uploads/{filename}", get(routes_public::serve_upload))
        .route("/login", get(auth::login_page).post(auth::login_submit))
        .route("/login/token", post(auth::token_login_submit))
        .route("/logout", post(auth::logout))
        // Player dashboard & privacy/API settings
        .route("/", get(routes_events::dashboard))
        .route("/settings", get(routes_public::settings_page))
        .route("/settings/keys/{event_id}/revoke", post(routes_public::revoke_my_key))
        // Event player views, boards, key opt-in, sync, Battleship
        .route("/events/{slug}", get(routes_events::event_detail))
        .route("/events/{slug}/partials/board", get(routes_events::event_board_partial))
        .route("/events/{slug}/opt-in-key", post(routes_events::opt_in_event_key))
        .route("/events/{slug}/revoke-key", post(routes_events::revoke_event_key))
        .route("/events/{slug}/sync", post(routes_events::trigger_sync))
        .route("/sync-jobs/{job_id}", get(routes_events::sync_job_partial))
        .route("/events/{slug}/ships", get(routes_events::ship_setup_page).post(routes_events::save_ship_placement))
        .route("/events/{slug}/ships/auto", post(routes_events::auto_place_ships))
        .route("/events/{slug}/fire", post(routes_events::fire_battleship_shot))
        // Proofs, overrides & audit
        .route("/events/{slug}/proofs", get(routes_proofs::proofs_page).post(routes_proofs::submit_proof))
        .route("/events/{slug}/proofs/{proof_id}/review", post(routes_proofs::review_proof))
        .route("/events/{slug}/overrides/progress", post(routes_proofs::manual_progress_override))
        .route("/events/{slug}/overrides/ammo", post(routes_proofs::manual_ammo_override))
        .route("/events/{slug}/audit", get(routes_proofs::audit_page))
        // Events Team management, goal builder, templates, teams
        .route("/manage/events/new", get(routes_manage::new_event_page).post(routes_manage::create_event))
        .route("/events/{slug}/manage", get(routes_manage::manage_event_page).post(routes_manage::update_event_settings))
        .route("/events/{slug}/lifecycle", post(routes_manage::change_event_lifecycle))
        .route("/events/{slug}/tiles", post(routes_manage::upsert_tile))
        .route("/events/{slug}/tiles/from-template", post(routes_manage::apply_template_to_tile))
        .route("/events/{slug}/tiles/batch-from-templates", post(routes_manage::apply_templates_batch))
        .route("/events/{slug}/tiles/{tile_id}/delete", post(routes_manage::delete_tile))
        .route("/events/{slug}/teams", get(routes_manage::teams_page).post(routes_manage::create_team))
        .route("/events/{slug}/teams/generate-factions", post(routes_manage::generate_faction_teams))
        .route("/events/{slug}/teams/assign", post(routes_manage::assign_team_member))
        .route("/events/{slug}/teams/member-role", post(routes_manage::update_member_role))
        .route("/events/{slug}/teams/member-remove", post(routes_manage::remove_team_member))
        // Tile Library (Recipe Wizard, Edit/Duplicate, Starter Pack, Travel Batch, Catalog Resolver, JSON Import/Export)
        .route("/templates", get(routes_manage::templates_library_page).post(routes_manage::create_tile_template))
        .route("/templates/{id}/duplicate", post(routes_manage::duplicate_tile_template))
        .route("/templates/{id}/delete", post(routes_manage::delete_tile_template))
        .route("/templates/seed-starter-pack", post(routes_manage::seed_starter_pack_action))
        .route("/templates/generate-travel-all", post(routes_manage::generate_travel_all_action))
        .route("/templates/resolve-catalog", post(routes_manage::resolve_templates_catalog_action))
        .route("/templates/export.json", get(routes_manage::export_templates_json))
        .route("/templates/import-json", post(routes_manage::import_templates_json))
        // Payouts, per-faction HQ accounting & Torn item-send verifier
        .route("/events/{slug}/payouts", get(routes_payouts::payouts_page).post(routes_payouts::create_payout))
        .route("/events/{slug}/payouts/{payout_id}/action", post(routes_payouts::payout_action))
        .route("/events/{slug}/payouts/verify-items", post(routes_payouts::verify_item_payouts))
        .route("/events/{slug}/payouts/export-hq.csv", get(routes_payouts::export_hq_csv))
        // Admin console & Automation Tokens
        .route("/admin", get(routes_admin::admin_page))
        .route("/admin/factions", post(routes_admin::add_allowed_faction))
        .route("/admin/factions/{faction_id}/delete", post(routes_admin::remove_allowed_faction))
        .route("/admin/factions/sync-rosters", post(routes_admin::sync_family_rosters))
        .route("/admin/users/role", post(routes_admin::update_user_role))
        .route("/admin/catalogs/sync", post(routes_admin::sync_torn_catalogs))
        .route("/admin/tokens", post(routes_admin::create_api_token))
        .route("/admin/tokens/{id}/revoke", post(routes_admin::revoke_api_token))
        // Scoped Automation / Bot JSON REST API (/api/v1/* — Bearer pte_... tokens, zero Torn API key access)
        .route("/api/v1/me", get(routes_api::api_me))
        .route("/api/v1/catalog/logcategories", get(routes_api::api_catalog_log_categories))
        .route("/api/v1/catalog/logtypes", get(routes_api::api_catalog_log_types))
        .route("/api/v1/catalog/items", get(routes_api::api_catalog_items))
        .route("/api/v1/templates", get(routes_api::api_list_templates).post(routes_api::api_create_template))
        .route("/api/v1/templates/bulk", post(routes_api::api_bulk_templates))
        .route("/api/v1/templates/seed-starter-pack", post(routes_api::api_seed_starter_pack))
        .route("/api/v1/templates/resolve-catalog", post(routes_api::api_resolve_catalog))
        .route(
            "/api/v1/templates/{id}",
            put(routes_api::api_update_template).delete(routes_api::api_delete_template),
        )
        .layer(DefaultBodyLimit::max(max_body))
        .layer(TraceLayer::new_for_http())
        .with_state(state)
}

pub fn render_template<T: Template>(tmpl: T) -> AppResult<Response> {
    let html = tmpl.render().map_err(AppError::Template)?;
    Ok(([(header::CACHE_CONTROL, "no-store")], Html(html)).into_response())
}

pub fn slugify(input: &str) -> String {
    let mut out = String::new();
    let mut last_dash = false;
    for ch in input.trim().chars() {
        if ch.is_ascii_alphanumeric() {
            out.push(ch.to_ascii_lowercase());
            last_dash = false;
        } else if !last_dash && !out.is_empty() {
            out.push('-');
            last_dash = true;
        }
    }
    let cleaned = out.trim_matches('-').to_string();
    if cleaned.is_empty() {
        format!("event-{}", chrono::Utc::now().timestamp())
    } else {
        cleaned
    }
}

pub fn format_cash(amount: i64) -> String {
    let neg = amount < 0;
    let digits = amount.unsigned_abs().to_string();
    let mut out = String::new();
    for (i, ch) in digits.chars().rev().enumerate() {
        if i > 0 && i % 3 == 0 {
            out.push(',');
        }
        out.push(ch);
    }
    let formatted: String = out.chars().rev().collect();
    if neg {
        format!("-${formatted}")
    } else {
        format!("${formatted}")
    }
}

pub fn format_ts_utc(ts: Option<i64>) -> String {
    match ts {
        Some(t) if t > 0 => chrono::DateTime::from_timestamp(t, 0)
            .map(|dt| dt.format("%Y-%m-%d %H:%M TCT").to_string())
            .unwrap_or_else(|| "-".into()),
        _ => "-".into(),
    }
}

/// Validates proof upload image bytes via magic headers (PNG, JPEG, WebP) and returns safe extension.
pub fn sniff_image_extension(bytes: &[u8]) -> Option<&'static str> {
    if bytes.len() >= 8 && &bytes[0..8] == b"\x89PNG\r\n\x1a\n" {
        return Some("png");
    }
    if bytes.len() >= 3 && bytes[0] == 0xFF && bytes[1] == 0xD8 && bytes[2] == 0xFF {
        return Some("jpg");
    }
    if bytes.len() >= 12 && &bytes[0..4] == b"RIFF" && &bytes[8..12] == b"WEBP" {
        return Some("webp");
    }
    None
}
