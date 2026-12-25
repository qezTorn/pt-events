use axum::{
    Json,
    extract::{FromRequestParts, Path, Query, State},
    http::{StatusCode, header, request::Parts},
    response::{IntoResponse, Response},
};
use serde::{Deserialize, Serialize};
use serde_json::json;
use sqlx::FromRow;

use crate::crypto::hash_session_token;
use crate::db::record_audit;
use crate::domain::{
    models::{ApiTokenRow, TileTemplate},
    starter_pack::{
        TileTemplateInput, build_all_travel_destination_templates, pt_starter_pack,
        resolve_all_templates_against_catalog, upsert_templates_batch,
    },
};
use crate::rules::GoalRule;
use crate::web::AppState;

/// Authenticated Automation / Bot API caller (`Authorization: Bearer pte_...`).
pub struct ApiPrincipal {
    pub token: ApiTokenRow,
    pub owner_name: String,
}

#[derive(Debug)]
pub struct ApiJsonError {
    pub status: StatusCode,
    pub message: String,
}

impl ApiJsonError {
    pub fn new(status: StatusCode, message: impl Into<String>) -> Self {
        Self {
            status,
            message: message.into(),
        }
    }
}

impl IntoResponse for ApiJsonError {
    fn into_response(self) -> Response {
        (self.status, Json(json!({ "error": self.message }))).into_response()
    }
}

pub type ApiResult<T> = Result<Json<T>, ApiJsonError>;

impl FromRequestParts<AppState> for ApiPrincipal {
    type Rejection = ApiJsonError;

    async fn from_request_parts(parts: &mut Parts, state: &AppState) -> Result<Self, Self::Rejection> {
        let auth_hdr = parts
            .headers
            .get(header::AUTHORIZATION)
            .and_then(|v| v.to_str().ok())
            .ok_or_else(|| {
                ApiJsonError::new(
                    StatusCode::UNAUTHORIZED,
                    "Missing Authorization: Bearer <pte_token> header",
                )
            })?;

        let raw_token = auth_hdr
            .strip_prefix("Bearer ")
            .or_else(|| auth_hdr.strip_prefix("bearer "))
            .map(str::trim)
            .filter(|t| t.starts_with("pte_"))
            .ok_or_else(|| {
                ApiJsonError::new(
                    StatusCode::UNAUTHORIZED,
                    "Invalid bearer token format (expected pte_...)",
                )
            })?;

        let token_hash = hash_session_token(raw_token);
        let now = chrono::Utc::now().timestamp();

        let token: ApiTokenRow = sqlx::query_as(
            r#"SELECT id, name, token_prefix, scopes, created_by_torn_id, last_used_at, expires_at, revoked_at, created_at
               FROM api_tokens
               WHERE token_hash = ? AND revoked_at IS NULL AND (expires_at IS NULL OR expires_at > ?)"#,
        )
        .bind(&token_hash)
        .bind(now)
        .fetch_optional(&state.pool)
        .await
        .map_err(|e| ApiJsonError::new(StatusCode::INTERNAL_SERVER_ERROR, format!("DB error: {e}")))?
        .ok_or_else(|| {
            ApiJsonError::new(
                StatusCode::UNAUTHORIZED,
                "Token is invalid, expired, or revoked",
            )
        })?;

        let owner_name: String =
            sqlx::query_scalar("SELECT name FROM users WHERE torn_id = ?")
                .bind(token.created_by_torn_id)
                .fetch_optional(&state.pool)
                .await
                .unwrap_or(None)
                .unwrap_or_else(|| format!("Admin #{}", token.created_by_torn_id));

        let _ = sqlx::query("UPDATE api_tokens SET last_used_at = ? WHERE id = ?")
            .bind(now)
            .bind(token.id)
            .execute(&state.pool)
            .await;

        Ok(ApiPrincipal { token, owner_name })
    }
}

fn require_scope(principal: &ApiPrincipal, scope: &str) -> Result<(), ApiJsonError> {
    if principal.token.has_scope(scope) {
        Ok(())
    } else {
        Err(ApiJsonError::new(
            StatusCode::FORBIDDEN,
            format!("Token '{}' is missing required scope '{scope}'", principal.token.name),
        ))
    }
}

pub async fn api_me(principal: ApiPrincipal, State(state): State<AppState>) -> ApiResult<serde_json::Value> {
    let scopes: Vec<&str> = principal
        .token
        .scopes
        .split(',')
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .collect();
    Ok(Json(json!({
        "app_name": state.cfg.branding.app_name,
        "version": env!("CARGO_PKG_VERSION"),
        "token_name": principal.token.name,
        "token_prefix": principal.token.token_prefix,
        "owner_torn_id": principal.token.created_by_torn_id,
        "owner_name": principal.owner_name,
        "scopes": scopes,
    })))
}

#[derive(Deserialize, Default)]
pub struct CatalogSearchQuery {
    #[serde(default)]
    pub q: String,
    pub category_id: Option<i64>,
    pub limit: Option<i64>,
}

#[derive(Serialize, FromRow)]
pub struct ApiLogCategory {
    pub id: i64,
    pub title: String,
}

#[derive(Serialize, FromRow)]
pub struct ApiLogType {
    pub id: i64,
    pub title: String,
    pub category_id: Option<i64>,
    pub category_title: String,
}

#[derive(Serialize, FromRow)]
pub struct ApiTornItem {
    pub id: i64,
    pub name: String,
    pub item_type: String,
    pub market_value: i64,
}

pub async fn api_catalog_log_categories(
    principal: ApiPrincipal,
    State(state): State<AppState>,
) -> ApiResult<Vec<ApiLogCategory>> {
    require_scope(&principal, "catalogs:read")?;
    let rows: Vec<ApiLogCategory> =
        sqlx::query_as("SELECT id, title FROM torn_log_categories ORDER BY title ASC")
            .fetch_all(&state.pool)
            .await
            .map_err(|e| ApiJsonError::new(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;
    Ok(Json(rows))
}

pub async fn api_catalog_log_types(
    principal: ApiPrincipal,
    State(state): State<AppState>,
    Query(q): Query<CatalogSearchQuery>,
) -> ApiResult<Vec<ApiLogType>> {
    require_scope(&principal, "catalogs:read")?;
    let limit = q.limit.unwrap_or(200).clamp(1, 2000);
    let needle = format!("%{}%", q.q.trim());

    let rows: Vec<ApiLogType> = if let Some(cid) = q.category_id {
        sqlx::query_as(
            r#"SELECT lt.id, lt.title, lt.category_id, COALESCE(lc.title, 'General') AS category_title
               FROM torn_log_types lt
               LEFT JOIN torn_log_categories lc ON lc.id = lt.category_id
               WHERE lt.category_id = ? AND lt.title LIKE ?
               ORDER BY lt.title ASC LIMIT ?"#,
        )
        .bind(cid)
        .bind(&needle)
        .bind(limit)
        .fetch_all(&state.pool)
        .await
    } else {
        sqlx::query_as(
            r#"SELECT lt.id, lt.title, lt.category_id, COALESCE(lc.title, 'General') AS category_title
               FROM torn_log_types lt
               LEFT JOIN torn_log_categories lc ON lc.id = lt.category_id
               WHERE lt.title LIKE ? OR CAST(lt.id AS TEXT) LIKE ?
               ORDER BY category_title ASC, lt.title ASC LIMIT ?"#,
        )
        .bind(&needle)
        .bind(&needle)
        .bind(limit)
        .fetch_all(&state.pool)
        .await
    }
    .map_err(|e| ApiJsonError::new(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;

    Ok(Json(rows))
}

pub async fn api_catalog_items(
    principal: ApiPrincipal,
    State(state): State<AppState>,
    Query(q): Query<CatalogSearchQuery>,
) -> ApiResult<Vec<ApiTornItem>> {
    require_scope(&principal, "catalogs:read")?;
    let limit = q.limit.unwrap_or(200).clamp(1, 2000);
    let needle = format!("%{}%", q.q.trim());

    let rows: Vec<ApiTornItem> = sqlx::query_as(
        r#"SELECT id, name, item_type, market_value
           FROM torn_items
           WHERE name LIKE ? OR CAST(id AS TEXT) LIKE ?
           ORDER BY name ASC LIMIT ?"#,
    )
    .bind(&needle)
    .bind(&needle)
    .bind(limit)
    .fetch_all(&state.pool)
    .await
    .map_err(|e| ApiJsonError::new(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;

    Ok(Json(rows))
}

#[derive(Serialize)]
pub struct ApiTemplateResponse {
    pub id: i64,
    pub title: String,
    pub description: String,
    pub category_tag: String,
    pub points: i64,
    pub ammo_reward: i64,
    pub repeatable: bool,
    pub verification_mode: String,
    pub difficulty: String,
    pub weight: i64,
    pub scaling_mode: String,
    pub scaling_per_player: f64,
    pub recipe_kind: String,
    pub notes: String,
    pub tracking_status: String,
    pub rule_summary: String,
    pub rule: GoalRule,
}

fn to_api_template(t: TileTemplate) -> ApiTemplateResponse {
    let rule = GoalRule::from_json(&t.rule_json);
    let tracking_status = rule.tracking_status().to_string();
    let rule_summary = rule.human_summary();
    ApiTemplateResponse {
        id: t.id,
        title: t.title,
        description: t.description,
        category_tag: t.category_tag,
        points: t.points,
        ammo_reward: t.ammo_reward,
        repeatable: t.repeatable != 0,
        verification_mode: t.verification_mode,
        difficulty: t.difficulty,
        weight: t.weight,
        scaling_mode: t.scaling_mode,
        scaling_per_player: t.scaling_per_player,
        recipe_kind: t.recipe_kind,
        notes: t.notes,
        tracking_status,
        rule_summary,
        rule,
    }
}

pub async fn api_list_templates(
    principal: ApiPrincipal,
    State(state): State<AppState>,
) -> ApiResult<Vec<ApiTemplateResponse>> {
    require_scope(&principal, "templates:read")?;
    let rows: Vec<TileTemplate> =
        sqlx::query_as("SELECT * FROM tile_templates ORDER BY category_tag ASC, title ASC")
            .fetch_all(&state.pool)
            .await
            .map_err(|e| ApiJsonError::new(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;
    Ok(Json(rows.into_iter().map(to_api_template).collect()))
}

pub async fn api_create_template(
    principal: ApiPrincipal,
    State(state): State<AppState>,
    Json(input): Json<TileTemplateInput>,
) -> ApiResult<ApiTemplateResponse> {
    require_scope(&principal, "templates:write")?;
    if input.title.trim().is_empty() {
        return Err(ApiJsonError::new(StatusCode::BAD_REQUEST, "title is required"));
    }

    let now = chrono::Utc::now().timestamp();
    let mut rule = input.rule.clone();
    let log_types: Vec<(i64, String)> = sqlx::query_as("SELECT id, title FROM torn_log_types")
        .fetch_all(&state.pool)
        .await
        .unwrap_or_default();
    let items: Vec<(i64, String)> = sqlx::query_as("SELECT id, name FROM torn_items")
        .fetch_all(&state.pool)
        .await
        .unwrap_or_default();
    if !log_types.is_empty() || !items.is_empty() {
        rule.resolve_against_catalog(&log_types, &items);
    }

    let ver = match input.verification_mode.as_str() {
        "auto" | "manual" | "hybrid" => input.verification_mode.as_str(),
        _ => "hybrid",
    };
    let diff = match input.difficulty.as_str() {
        "easy" | "medium" | "hard" | "rng" | "meme" => input.difficulty.as_str(),
        _ => "medium",
    };
    let scaling = if input.scaling_mode == "per_player" { "per_player" } else { "fixed" };
    let cat = if input.category_tag.trim().is_empty() { "General" } else { input.category_tag.trim() };

    let res = sqlx::query(
        r#"INSERT INTO tile_templates
           (title, description, category_tag, points, ammo_reward, repeatable, verification_mode,
            rule_json, difficulty, weight, scaling_mode, scaling_per_player, recipe_kind, notes,
            created_by_torn_id, created_at, updated_at)
           VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)"#,
    )
    .bind(input.title.trim())
    .bind(input.description.trim())
    .bind(cat)
    .bind(input.points.max(0))
    .bind(input.ammo_reward.max(0))
    .bind(i64::from(input.repeatable))
    .bind(ver)
    .bind(rule.to_json())
    .bind(diff)
    .bind(input.weight.clamp(1, 20))
    .bind(scaling)
    .bind(input.scaling_per_player.max(0.05))
    .bind(input.recipe_kind.trim())
    .bind(input.notes.trim())
    .bind(principal.token.created_by_torn_id)
    .bind(now)
    .bind(now)
    .execute(&state.pool)
    .await
    .map_err(|e| ApiJsonError::new(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;

    let created: TileTemplate = sqlx::query_as("SELECT * FROM tile_templates WHERE id = ?")
        .bind(res.last_insert_rowid())
        .fetch_one(&state.pool)
        .await
        .map_err(|e| ApiJsonError::new(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;

    let _ = record_audit(
        &state.pool,
        None,
        principal.token.created_by_torn_id,
        &format!("{} (token: {})", principal.owner_name, principal.token.name),
        "admin",
        "api_template_created",
        &created.title,
        json!({ "template_id": created.id }),
    )
    .await;

    Ok(Json(to_api_template(created)))
}

pub async fn api_update_template(
    principal: ApiPrincipal,
    State(state): State<AppState>,
    Path(id): Path<i64>,
    Json(input): Json<TileTemplateInput>,
) -> ApiResult<ApiTemplateResponse> {
    require_scope(&principal, "templates:write")?;
    let now = chrono::Utc::now().timestamp();
    let ver = match input.verification_mode.as_str() {
        "auto" | "manual" | "hybrid" => input.verification_mode.as_str(),
        _ => "hybrid",
    };
    let diff = match input.difficulty.as_str() {
        "easy" | "medium" | "hard" | "rng" | "meme" => input.difficulty.as_str(),
        _ => "medium",
    };
    let scaling = if input.scaling_mode == "per_player" { "per_player" } else { "fixed" };
    let cat = if input.category_tag.trim().is_empty() { "General" } else { input.category_tag.trim() };

    let res = sqlx::query(
        r#"UPDATE tile_templates
           SET title = ?, description = ?, category_tag = ?, points = ?, ammo_reward = ?,
               repeatable = ?, verification_mode = ?, rule_json = ?, difficulty = ?, weight = ?,
               scaling_mode = ?, scaling_per_player = ?, recipe_kind = ?, notes = ?, updated_at = ?
           WHERE id = ?"#,
    )
    .bind(input.title.trim())
    .bind(input.description.trim())
    .bind(cat)
    .bind(input.points.max(0))
    .bind(input.ammo_reward.max(0))
    .bind(i64::from(input.repeatable))
    .bind(ver)
    .bind(input.rule.to_json())
    .bind(diff)
    .bind(input.weight.clamp(1, 20))
    .bind(scaling)
    .bind(input.scaling_per_player.max(0.05))
    .bind(input.recipe_kind.trim())
    .bind(input.notes.trim())
    .bind(now)
    .bind(id)
    .execute(&state.pool)
    .await
    .map_err(|e| ApiJsonError::new(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;

    if res.rows_affected() == 0 {
        return Err(ApiJsonError::new(StatusCode::NOT_FOUND, "Template not found"));
    }

    let updated: TileTemplate = sqlx::query_as("SELECT * FROM tile_templates WHERE id = ?")
        .bind(id)
        .fetch_one(&state.pool)
        .await
        .map_err(|e| ApiJsonError::new(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;

    Ok(Json(to_api_template(updated)))
}

pub async fn api_delete_template(
    principal: ApiPrincipal,
    State(state): State<AppState>,
    Path(id): Path<i64>,
) -> ApiResult<serde_json::Value> {
    require_scope(&principal, "templates:write")?;
    let res = sqlx::query("DELETE FROM tile_templates WHERE id = ?")
        .bind(id)
        .execute(&state.pool)
        .await
        .map_err(|e| ApiJsonError::new(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;
    if res.rows_affected() == 0 {
        return Err(ApiJsonError::new(StatusCode::NOT_FOUND, "Template not found"));
    }
    Ok(Json(json!({ "deleted": id })))
}

#[derive(Deserialize)]
pub struct BulkTemplatesRequest {
    pub templates: Vec<TileTemplateInput>,
    #[serde(default)]
    pub overwrite_by_title: bool,
}

pub async fn api_bulk_templates(
    principal: ApiPrincipal,
    State(state): State<AppState>,
    Json(req): Json<BulkTemplatesRequest>,
) -> ApiResult<serde_json::Value> {
    require_scope(&principal, "templates:write")?;
    let (inserted, updated, skipped) = upsert_templates_batch(
        &state.pool,
        principal.token.created_by_torn_id,
        &req.templates,
        req.overwrite_by_title,
    )
    .await
    .map_err(|e| ApiJsonError::new(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;

    let _ = record_audit(
        &state.pool,
        None,
        principal.token.created_by_torn_id,
        &format!("{} (token: {})", principal.owner_name, principal.token.name),
        "admin",
        "api_templates_bulk",
        &format!("Bulk templates: {inserted} inserted, {updated} updated, {skipped} skipped"),
        json!({ "inserted": inserted, "updated": updated, "skipped": skipped }),
    )
    .await;

    Ok(Json(json!({
        "inserted": inserted,
        "updated": updated,
        "skipped": skipped
    })))
}

#[derive(Deserialize, Default)]
pub struct SeedStarterRequest {
    #[serde(default)]
    pub overwrite: bool,
    #[serde(default)]
    pub include_all_11_travel: bool,
    #[serde(default = "default_10_flights")]
    pub travel_flights: i64,
}
fn default_10_flights() -> i64 { 10 }

pub async fn api_seed_starter_pack(
    principal: ApiPrincipal,
    State(state): State<AppState>,
    Json(req): Json<SeedStarterRequest>,
) -> ApiResult<serde_json::Value> {
    require_scope(&principal, "templates:write")?;
    let mut pack = pt_starter_pack();
    if req.include_all_11_travel {
        pack.extend(build_all_travel_destination_templates(req.travel_flights));
    }
    let (inserted, updated, skipped) = upsert_templates_batch(
        &state.pool,
        principal.token.created_by_torn_id,
        &pack,
        req.overwrite,
    )
    .await
    .map_err(|e| ApiJsonError::new(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;

    Ok(Json(json!({
        "inserted": inserted,
        "updated": updated,
        "skipped": skipped
    })))
}

pub async fn api_resolve_catalog(
    principal: ApiPrincipal,
    State(state): State<AppState>,
) -> ApiResult<serde_json::Value> {
    require_scope(&principal, "templates:write")?;
    let resolved = resolve_all_templates_against_catalog(&state.pool)
        .await
        .map_err(|e| ApiJsonError::new(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;
    Ok(Json(json!({ "resolved_count": resolved })))
}
