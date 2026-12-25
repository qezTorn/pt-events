use std::collections::{BTreeSet, HashSet};

use askama::Template;
use axum::{
    Form,
    extract::{Path, Query, State},
    http::header,
    response::{IntoResponse, Redirect, Response},
};
use serde::Deserialize;
use sqlx::FromRow;

use crate::db::record_audit;
use crate::domain::{
    battleship::generate_random_fleet,
    models::{AllowedFaction, Event, EventTile, Team, TeamMember, TileTemplate, User},
    starter_pack::{
        TileTemplateInput, build_all_travel_destination_templates, pt_starter_pack,
        resolve_all_templates_against_catalog, upsert_templates_batch,
    },
};
use crate::error::{AppError, AppResult};
use crate::rules::{AggregationKind, FieldFilter, FilterOp, GoalRule, RuleCombinator, SubGoalRule};
use crate::web::{
    AppState, auth::RequireEventsTeam, render_template, routes_events::persist_team_fleet, slugify,
};

#[derive(Deserialize, Default)]
pub struct FlashQuery {
    pub msg: Option<String>,
    pub err: Option<String>,
}

#[derive(Template)]
#[template(path = "event_new.html")]
struct NewEventTemplate {
    app_name: String,
    user: User,
}

pub async fn new_event_page(
    RequireEventsTeam(user): RequireEventsTeam,
    State(state): State<AppState>,
) -> AppResult<Response> {
    render_template(NewEventTemplate {
        app_name: state.cfg.branding.app_name.clone(),
        user,
    })
}

#[derive(Deserialize)]
pub struct CreateEventForm {
    pub title: String,
    #[serde(default)]
    pub description: String,
    pub mode: String,      // "bingo" | "battleship"
    pub team_mode: String, // "custom" | "faction_vs_faction"
    #[serde(default)]
    pub fog_of_war: Option<String>,
    #[serde(default = "def_5")]
    pub grid_rows: i64,
    #[serde(default = "def_5")]
    pub grid_cols: i64,
    #[serde(default)]
    pub bingo_lockout: Option<String>,
    #[serde(default = "def_5")]
    pub bingo_row_bonus: i64,
    #[serde(default = "def_5")]
    pub bingo_col_bonus: i64,
    #[serde(default = "def_10")]
    pub bingo_diag_bonus: i64,
    #[serde(default = "def_25")]
    pub bingo_blackout_bonus: i64,
    #[serde(default = "def_10")]
    pub battleship_grid_size: i64,
    #[serde(default)]
    pub battleship_fleet_csv: String,
    #[serde(default)]
    pub budget_cash: i64,
    #[serde(default)]
    pub discord_public_webhook: String,
    #[serde(default)]
    pub discord_staff_webhook: String,
}

fn def_5() -> i64 { 5 }
fn def_10() -> i64 { 10 }
fn def_25() -> i64 { 25 }

fn parse_fleet_csv(csv: &str) -> String {
    let nums: Vec<i64> = csv
        .split(',')
        .filter_map(|s| s.trim().parse::<i64>().ok())
        .filter(|&n| (2..=6).contains(&n))
        .collect();
    if nums.is_empty() {
        "[5,4,3,3,2]".into()
    } else {
        serde_json::to_string(&nums).unwrap_or_else(|_| "[5,4,3,3,2]".into())
    }
}

pub async fn create_event(
    RequireEventsTeam(user): RequireEventsTeam,
    State(state): State<AppState>,
    Form(form): Form<CreateEventForm>,
) -> AppResult<Response> {
    let title = form.title.trim();
    if title.is_empty() {
        return Err(AppError::BadRequest("Event title is required.".into()));
    }
    let mode = if form.mode == "battleship" { "battleship" } else { "bingo" };
    let team_mode = if form.team_mode == "faction_vs_faction" {
        "faction_vs_faction"
    } else {
        "custom"
    };

    let base_slug = slugify(title);
    let mut slug = base_slug.clone();
    let exists: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM events WHERE slug = ?")
        .bind(&slug)
        .fetch_one(&state.pool)
        .await?;
    if exists > 0 {
        slug = format!("{}-{}", base_slug, chrono::Utc::now().timestamp() % 10000);
    }

    let now = chrono::Utc::now().timestamp();
    let fleet_json = parse_fleet_csv(&form.battleship_fleet_csv);

    let res = sqlx::query(
        r#"INSERT INTO events
           (slug, title, description, mode, status, team_mode, fog_of_war, grid_rows, grid_cols,
            bingo_lockout, bingo_row_bonus, bingo_col_bonus, bingo_diag_bonus, bingo_blackout_bonus,
            battleship_grid_size, battleship_fleet_json, discord_public_webhook, discord_staff_webhook,
            budget_cash, created_by_torn_id, created_at, updated_at)
           VALUES (?, ?, ?, ?, 'draft', ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)"#,
    )
    .bind(&slug)
    .bind(title)
    .bind(form.description.trim())
    .bind(mode)
    .bind(team_mode)
    .bind(i64::from(form.fog_of_war.is_some()))
    .bind(form.grid_rows.clamp(1, 10))
    .bind(form.grid_cols.clamp(1, 10))
    .bind(i64::from(form.bingo_lockout.is_some()))
    .bind(form.bingo_row_bonus.max(0))
    .bind(form.bingo_col_bonus.max(0))
    .bind(form.bingo_diag_bonus.max(0))
    .bind(form.bingo_blackout_bonus.max(0))
    .bind(form.battleship_grid_size.clamp(6, 15))
    .bind(&fleet_json)
    .bind(form.discord_public_webhook.trim())
    .bind(form.discord_staff_webhook.trim())
    .bind(form.budget_cash.max(0))
    .bind(user.torn_id)
    .bind(now)
    .bind(now)
    .execute(&state.pool)
    .await?;

    let event_id = res.last_insert_rowid();
    let _ = record_audit(
        &state.pool,
        Some(event_id),
        user.torn_id,
        &user.name,
        "lifecycle",
        "event_created",
        &format!("Created {mode} event '{title}'"),
        serde_json::json!({ "mode": mode, "team_mode": team_mode }),
    )
    .await;

    Ok(Redirect::to(&format!("/events/{slug}/manage?msg=Event+created")).into_response())
}

#[derive(FromRow)]
struct CatalogLogType {
    id: i64,
    title: String,
    category_title: String,
}

#[derive(FromRow)]
struct CatalogItem {
    id: i64,
    name: String,
}

struct TileEditView {
    tile: EventTile,
    rule_summary: String,
    tracking_status: &'static str,
}

#[derive(Template)]
#[template(path = "event_manage.html")]
struct ManageEventTemplate {
    app_name: String,
    user: User,
    event: Event,
    tiles: Vec<TileEditView>,
    templates: Vec<TileTemplate>,
    log_types: Vec<CatalogLogType>,
    items: Vec<CatalogItem>,
    active_keys_count: i64,
    total_board_weight: i64,
    total_board_ammo: i64,
    total_board_points: i64,
    avg_team_size: i64,
    templates_composer_json: String,
    flash_msg: Option<String>,
    flash_err: Option<String>,
}

async fn load_event(state: &AppState, slug: &str) -> AppResult<Event> {
    sqlx::query_as::<_, Event>("SELECT * FROM events WHERE slug = ?")
        .bind(slug)
        .fetch_optional(&state.pool)
        .await?
        .ok_or_else(|| AppError::NotFound("Event not found".into()))
}

pub async fn manage_event_page(
    RequireEventsTeam(user): RequireEventsTeam,
    State(state): State<AppState>,
    Path(slug): Path<String>,
    Query(q): Query<FlashQuery>,
) -> AppResult<Response> {
    let event = load_event(&state, &slug).await?;
    let raw_tiles: Vec<EventTile> = sqlx::query_as(
        "SELECT * FROM event_tiles WHERE event_id = ? ORDER BY row_idx ASC, col_idx ASC",
    )
    .bind(event.id)
    .fetch_all(&state.pool)
    .await?;

    let mut total_board_weight = 0i64;
    let mut total_board_ammo = 0i64;
    let mut total_board_points = 0i64;

    let tiles = raw_tiles
        .into_iter()
        .map(|tile| {
            total_board_weight += tile.weight;
            total_board_ammo += tile.ammo_reward;
            total_board_points += tile.points;
            let rule = GoalRule::from_json(&tile.rule_json);
            let summary = rule.human_summary();
            let tracking_status = rule.tracking_status();
            TileEditView {
                tile,
                rule_summary: summary,
                tracking_status,
            }
        })
        .collect();

    let team_count: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM teams WHERE event_id = ?")
        .bind(event.id)
        .fetch_one(&state.pool)
        .await?;
    let member_count: i64 =
        sqlx::query_scalar("SELECT COUNT(*) FROM team_members WHERE event_id = ?")
            .bind(event.id)
            .fetch_one(&state.pool)
            .await?;
    let avg_team_size = if team_count > 0 && member_count > 0 {
        (member_count / team_count).max(1)
    } else {
        15
    };

    let templates: Vec<TileTemplate> =
        sqlx::query_as("SELECT * FROM tile_templates ORDER BY category_tag ASC, title ASC")
            .fetch_all(&state.pool)
            .await?;

    let composer_entries: Vec<serde_json::Value> = templates
        .iter()
        .map(|t| {
            serde_json::json!({
                "id": t.id,
                "title": t.title,
                "category": t.category_tag,
                "difficulty": t.difficulty,
                "weight": t.weight,
                "ammo": t.ammo_reward,
                "scaling": t.scaling_mode,
            })
        })
        .collect();
    let templates_composer_json =
        serde_json::to_string(&composer_entries).unwrap_or_else(|_| "[]".into());

    let log_types: Vec<CatalogLogType> = sqlx::query_as(
        r#"SELECT lt.id, lt.title, COALESCE(lc.title, 'General') AS category_title
           FROM torn_log_types lt
           LEFT JOIN torn_log_categories lc ON lc.id = lt.category_id
           ORDER BY category_title ASC, lt.title ASC"#,
    )
    .fetch_all(&state.pool)
    .await?;

    let items: Vec<CatalogItem> =
        sqlx::query_as("SELECT id, name FROM torn_items ORDER BY name ASC")
            .fetch_all(&state.pool)
            .await?;

    let active_keys_count: i64 =
        sqlx::query_scalar("SELECT COUNT(*) FROM event_api_keys WHERE event_id = ?")
            .bind(event.id)
            .fetch_one(&state.pool)
            .await?;

    render_template(ManageEventTemplate {
        app_name: state.cfg.branding.app_name.clone(),
        user,
        event,
        tiles,
        templates,
        log_types,
        items,
        active_keys_count,
        total_board_weight,
        total_board_ammo,
        total_board_points,
        avg_team_size,
        templates_composer_json,
        flash_msg: q.msg,
        flash_err: q.err,
    })
}

#[derive(Deserialize)]
pub struct UpdateEventSettingsForm {
    pub title: String,
    #[serde(default)]
    pub description: String,
    #[serde(default)]
    pub fog_of_war: Option<String>,
    #[serde(default)]
    pub bingo_lockout: Option<String>,
    #[serde(default)]
    pub budget_cash: i64,
    #[serde(default)]
    pub discord_public_webhook: String,
    #[serde(default)]
    pub discord_staff_webhook: String,
}

pub async fn update_event_settings(
    RequireEventsTeam(user): RequireEventsTeam,
    State(state): State<AppState>,
    Path(slug): Path<String>,
    Form(form): Form<UpdateEventSettingsForm>,
) -> AppResult<Response> {
    let event = load_event(&state, &slug).await?;
    let now = chrono::Utc::now().timestamp();
    sqlx::query(
        r#"UPDATE events
           SET title = ?, description = ?, fog_of_war = ?, bingo_lockout = ?,
               budget_cash = ?, discord_public_webhook = ?, discord_staff_webhook = ?, updated_at = ?
           WHERE id = ?"#,
    )
    .bind(form.title.trim())
    .bind(form.description.trim())
    .bind(i64::from(form.fog_of_war.is_some()))
    .bind(i64::from(form.bingo_lockout.is_some()))
    .bind(form.budget_cash.max(0))
    .bind(form.discord_public_webhook.trim())
    .bind(form.discord_staff_webhook.trim())
    .bind(now)
    .bind(event.id)
    .execute(&state.pool)
    .await?;

    let _ = record_audit(
        &state.pool,
        Some(event.id),
        user.torn_id,
        &user.name,
        "lifecycle",
        "event_settings_updated",
        &format!("Updated settings for '{}'", form.title.trim()),
        serde_json::json!({ "budget_cash": form.budget_cash }),
    )
    .await;

    Ok(Redirect::to(&format!("/events/{slug}/manage?msg=Settings+saved")).into_response())
}

#[derive(Deserialize)]
pub struct LifecycleForm {
    pub next_status: String,
}

/// Transitions event lifecycle:
/// `draft -> setup -> live -> audit_freeze -> payouts -> archived`
/// - Moving to `live`: sets `starts_at` if unset & auto-places random Battleship fleets for any team that didn't place one!
/// - Moving to `audit_freeze`: sets `ends_at` if unset!
/// - Moving to `archived`: **AUTOMATICALLY PURGES ALL STORED EVENT API KEYS** (strict Torn API compliance)!
pub async fn change_event_lifecycle(
    RequireEventsTeam(user): RequireEventsTeam,
    State(state): State<AppState>,
    Path(slug): Path<String>,
    Form(form): Form<LifecycleForm>,
) -> AppResult<Response> {
    let event = load_event(&state, &slug).await?;
    let next = form.next_status.as_str();
    if !matches!(next, "draft" | "setup" | "live" | "audit_freeze" | "payouts" | "archived") {
        return Err(AppError::BadRequest("Invalid lifecycle status".into()));
    }

    let now = chrono::Utc::now().timestamp();
    let starts_at = if next == "live" && event.starts_at.is_none() {
        Some(now)
    } else {
        event.starts_at
    };
    let ends_at = if matches!(next, "audit_freeze" | "payouts" | "archived") && event.ends_at.is_none() {
        Some(now)
    } else {
        event.ends_at
    };

    // If going Live in Battleship mode, guarantee every team has a valid fleet (auto-place fallback!)
    let mut auto_placed = 0usize;
    if next == "live" && event.is_battleship() {
        let teams: Vec<Team> = sqlx::query_as("SELECT * FROM teams WHERE event_id = ?")
            .bind(event.id)
            .fetch_all(&state.pool)
            .await?;
        let lengths = event.fleet_lengths();
        for team in teams {
            let count: i64 = sqlx::query_scalar(
                "SELECT COUNT(*) FROM battleship_ships WHERE event_id = ? AND team_id = ?",
            )
            .bind(event.id)
            .bind(team.id)
            .fetch_one(&state.pool)
            .await?;
            if count == 0 {
                let fleet = generate_random_fleet(event.battleship_grid_size, &lengths)
                    .map_err(AppError::Internal)?;
                persist_team_fleet(&state.pool, event.id, team.id, &fleet).await?;
                auto_placed += 1;
            }
        }
    }

    // Strict Torn API privacy compliance: auto-purge ALL encrypted player API keys when archiving!
    let mut purged_keys = 0u64;
    if next == "archived" {
        let res = sqlx::query("DELETE FROM event_api_keys WHERE event_id = ?")
            .bind(event.id)
            .execute(&state.pool)
            .await?;
        purged_keys = res.rows_affected();
        let _ = record_audit(
            &state.pool,
            Some(event.id),
            user.torn_id,
            &user.name,
            "privacy",
            "event_keys_auto_purged",
            &format!("Auto-purged {purged_keys} encrypted event API key(s) on archival"),
            serde_json::json!({ "purged_keys": purged_keys }),
        )
        .await;
    }

    sqlx::query(
        "UPDATE events SET status = ?, starts_at = ?, ends_at = ?, updated_at = ? WHERE id = ?",
    )
    .bind(next)
    .bind(starts_at)
    .bind(ends_at)
    .bind(now)
    .bind(event.id)
    .execute(&state.pool)
    .await?;

    let _ = record_audit(
        &state.pool,
        Some(event.id),
        user.torn_id,
        &user.name,
        "lifecycle",
        "status_changed",
        &format!("{} -> {}", event.status, next),
        serde_json::json!({ "from": event.status, "to": next, "auto_placed_fleets": auto_placed, "purged_keys": purged_keys }),
    )
    .await;

    if next == "live" && !event.discord_public_webhook.is_empty() {
        state.webhooks.send_embed(
            &event.discord_public_webhook,
            format!("Event LIVE — {}", event.title),
            "The board is now revealed and tracking is active! Good luck, PT!".into(),
            0x38bdf8,
            &event.slug,
        );
    }

    let msg = if next == "archived" {
        format!("Event archived. {purged_keys} stored API key(s) permanently purged.")
    } else if auto_placed > 0 {
        format!("Event is now {next}. Auto-placed fleets for {auto_placed} team(s).")
    } else {
        format!("Event status changed to {next}.")
    };

    Ok(Redirect::to(&format!(
        "/events/{slug}/manage?msg={}",
        urlencoding::encode(&msg)
    ))
    .into_response())
}

#[derive(Deserialize)]
pub struct UpsertTileForm {
    pub row_idx: i64,
    pub col_idx: i64,
    pub title: String,
    #[serde(default)]
    pub description: String,
    #[serde(default = "def_10")]
    pub points: i64,
    #[serde(default = "def_1")]
    pub ammo_reward: i64,
    #[serde(default)]
    pub repeatable: Option<String>,
    #[serde(default)]
    pub max_completions: String,
    #[serde(default)]
    pub verification_mode: String,
    #[serde(default)]
    pub difficulty: String,
    #[serde(default = "def_2")]
    pub weight: i64,
    #[serde(default)]
    pub scaling_mode: String,
    #[serde(default = "def_1_f64")]
    pub scaling_per_player: f64,
    #[serde(default)]
    pub recipe_kind: String,
    #[serde(default)]
    pub notes: String,
    #[serde(default)]
    pub rule_json: String,
    // Simple visual builder fallback fields when rule_json isn't pre-built by JS
    #[serde(default)]
    pub simple_log_type_id: String,
    #[serde(default)]
    pub simple_aggregation: String,
    #[serde(default)]
    pub simple_target: String,
    #[serde(default)]
    pub simple_item_id: String,
    #[serde(default)]
    pub simple_value_field: String,
    #[serde(default)]
    pub save_as_template: Option<String>,
    #[serde(default)]
    pub template_category: String,
}

fn def_1() -> i64 { 1 }
fn def_2() -> i64 { 2 }
fn def_1_f64() -> f64 { 1.0 }

fn parse_rule_from_form(form: &UpsertTileForm) -> GoalRule {
    if !form.rule_json.trim().is_empty()
        && let Ok(parsed) = serde_json::from_str::<GoalRule>(form.rule_json.trim())
        && !parsed.subgoals.is_empty()
    {
        return parsed;
    }

    let log_ids: Vec<i64> = form
        .simple_log_type_id
        .split(',')
        .filter_map(|s| s.trim().parse::<i64>().ok())
        .filter(|&id| id > 0)
        .collect();

    let agg = match form.simple_aggregation.as_str() {
        "sum_field" => AggregationKind::SumField,
        "single_match" => AggregationKind::SingleMatch,
        "distinct_members" => AggregationKind::DistinctMembers,
        "distinct_field" => AggregationKind::DistinctField,
        "streak" => AggregationKind::Streak,
        _ => AggregationKind::Count,
    };

    let target = form.simple_target.trim().parse::<f64>().unwrap_or(1.0).max(1.0);
    let mut filters = Vec::new();
    if !form.simple_item_id.trim().is_empty() {
        filters.push(FieldFilter {
            field: "item".into(),
            op: FilterOp::Eq,
            value: form.simple_item_id.trim().to_string(),
        });
    }
    let vf = form.simple_value_field.trim();
    GoalRule {
        combinator: RuleCombinator::All,
        subgoals: vec![SubGoalRule {
            label: form.title.trim().to_string(),
            log_type_ids: log_ids,
            log_type_hints: Vec::new(),
            item_name_hint: None,
            aggregation: agg,
            value_field: if vf.is_empty() { None } else { Some(vf.to_string()) },
            target,
            per_member_target: 1.0,
            filters,
        }],
    }
}

pub async fn upsert_tile(
    RequireEventsTeam(user): RequireEventsTeam,
    State(state): State<AppState>,
    Path(slug): Path<String>,
    Form(form): Form<UpsertTileForm>,
) -> AppResult<Response> {
    let event = load_event(&state, &slug).await?;
    let title = form.title.trim();
    if title.is_empty() {
        return Err(AppError::BadRequest("Tile title is required.".into()));
    }

    let mut rule = parse_rule_from_form(&form);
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

    let rule_json = rule.to_json();
    let ver_mode = match form.verification_mode.as_str() {
        "auto" | "manual" | "hybrid" => form.verification_mode.as_str(),
        _ => "hybrid",
    };
    let diff = match form.difficulty.as_str() {
        "easy" | "medium" | "hard" | "rng" | "meme" => form.difficulty.as_str(),
        _ => "medium",
    };
    let weight = form.weight.clamp(1, 20);
    let max_comps: Option<i64> = form
        .max_completions
        .trim()
        .parse::<i64>()
        .ok()
        .filter(|&v| v > 0);
    let now = chrono::Utc::now().timestamp();

    sqlx::query(
        r#"INSERT INTO event_tiles
           (event_id, row_idx, col_idx, title, description, points, ammo_reward, repeatable,
            max_completions, verification_mode, rule_json, difficulty, weight, created_at)
           VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)
           ON CONFLICT(event_id, row_idx, col_idx) DO UPDATE SET
             title = excluded.title,
             description = excluded.description,
             points = excluded.points,
             ammo_reward = excluded.ammo_reward,
             repeatable = excluded.repeatable,
             max_completions = excluded.max_completions,
             verification_mode = excluded.verification_mode,
             rule_json = excluded.rule_json,
             difficulty = excluded.difficulty,
             weight = excluded.weight"#,
    )
    .bind(event.id)
    .bind(form.row_idx.max(0))
    .bind(form.col_idx.max(0))
    .bind(title)
    .bind(form.description.trim())
    .bind(form.points.max(0))
    .bind(form.ammo_reward.max(0))
    .bind(i64::from(form.repeatable.is_some()))
    .bind(max_comps)
    .bind(ver_mode)
    .bind(&rule_json)
    .bind(diff)
    .bind(weight)
    .bind(now)
    .execute(&state.pool)
    .await?;

    if form.save_as_template.is_some() {
        let cat = if form.template_category.trim().is_empty() {
            "General"
        } else {
            form.template_category.trim()
        };
        let scaling_mode = if form.scaling_mode == "per_player" { "per_player" } else { "fixed" };
        let recipe = if form.recipe_kind.trim().is_empty() { "custom" } else { form.recipe_kind.trim() };
        sqlx::query(
            r#"INSERT INTO tile_templates
               (title, description, category_tag, points, ammo_reward, repeatable, verification_mode,
                rule_json, difficulty, weight, scaling_mode, scaling_per_player, recipe_kind, notes,
                created_by_torn_id, created_at, updated_at)
               VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)"#,
        )
        .bind(title)
        .bind(form.description.trim())
        .bind(cat)
        .bind(form.points.max(0))
        .bind(form.ammo_reward.max(0))
        .bind(i64::from(form.repeatable.is_some()))
        .bind(ver_mode)
        .bind(&rule_json)
        .bind(diff)
        .bind(weight)
        .bind(scaling_mode)
        .bind(form.scaling_per_player.max(0.05))
        .bind(recipe)
        .bind(form.notes.trim())
        .bind(user.torn_id)
        .bind(now)
        .bind(now)
        .execute(&state.pool)
        .await?;
    }

    Ok(Redirect::to(&format!(
        "/events/{slug}/manage?msg={}",
        urlencoding::encode(&format!("Saved tile ({},{}) — {}", form.row_idx, form.col_idx, title))
    ))
    .into_response())
}

#[derive(Deserialize)]
pub struct ApplyTemplateForm {
    pub template_id: i64,
    pub row_idx: i64,
    pub col_idx: i64,
    #[serde(default)]
    pub team_size: Option<usize>,
}

pub async fn apply_template_to_tile(
    RequireEventsTeam(_user): RequireEventsTeam,
    State(state): State<AppState>,
    Path(slug): Path<String>,
    Form(form): Form<ApplyTemplateForm>,
) -> AppResult<Response> {
    let event = load_event(&state, &slug).await?;
    let tmpl: TileTemplate = sqlx::query_as("SELECT * FROM tile_templates WHERE id = ?")
        .bind(form.template_id)
        .fetch_optional(&state.pool)
        .await?
        .ok_or_else(|| AppError::NotFound("Tile template not found".into()))?;

    let mut rule = GoalRule::from_json(&tmpl.rule_json);
    if tmpl.scaling_mode == "per_player"
        && let Some(sz) = form.team_size
        && sz > 0
    {
        rule = rule.scaled_for_team_size(sz, tmpl.scaling_per_player);
    }

    let now = chrono::Utc::now().timestamp();
    sqlx::query(
        r#"INSERT INTO event_tiles
           (event_id, row_idx, col_idx, title, description, points, ammo_reward, repeatable,
            verification_mode, rule_json, difficulty, weight, created_at)
           VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)
           ON CONFLICT(event_id, row_idx, col_idx) DO UPDATE SET
             title = excluded.title,
             description = excluded.description,
             points = excluded.points,
             ammo_reward = excluded.ammo_reward,
             repeatable = excluded.repeatable,
             verification_mode = excluded.verification_mode,
             rule_json = excluded.rule_json,
             difficulty = excluded.difficulty,
             weight = excluded.weight"#,
    )
    .bind(event.id)
    .bind(form.row_idx.max(0))
    .bind(form.col_idx.max(0))
    .bind(&tmpl.title)
    .bind(&tmpl.description)
    .bind(tmpl.points)
    .bind(tmpl.ammo_reward)
    .bind(tmpl.repeatable)
    .bind(&tmpl.verification_mode)
    .bind(rule.to_json())
    .bind(&tmpl.difficulty)
    .bind(tmpl.weight)
    .bind(now)
    .execute(&state.pool)
    .await?;

    Ok(Redirect::to(&format!(
        "/events/{slug}/manage?msg={}",
        urlencoding::encode(&format!("Cloned template '{}' onto ({},{})", tmpl.title, form.row_idx, form.col_idx))
    ))
    .into_response())
}

#[derive(Deserialize)]
pub struct BatchApplyTemplatesForm {
    pub template_ids_csv: String,
    #[serde(default)]
    pub team_size: Option<usize>,
}

/// Multi-select Board Composer: places a batch of selected library templates onto the next open board slots,
/// scaling any `per_player` templates by `team_size` automatically!
pub async fn apply_templates_batch(
    RequireEventsTeam(_user): RequireEventsTeam,
    State(state): State<AppState>,
    Path(slug): Path<String>,
    Form(form): Form<BatchApplyTemplatesForm>,
) -> AppResult<Response> {
    let event = load_event(&state, &slug).await?;
    let ids: Vec<i64> = form
        .template_ids_csv
        .split(',')
        .filter_map(|s| s.trim().parse::<i64>().ok())
        .collect();
    if ids.is_empty() {
        return Ok(Redirect::to(&format!(
            "/events/{slug}/manage?err={}",
            urlencoding::encode("Select at least one template to add to the board.")
        ))
        .into_response());
    }

    let occupied_rows: Vec<(i64, i64)> =
        sqlx::query_as("SELECT row_idx, col_idx FROM event_tiles WHERE event_id = ?")
            .bind(event.id)
            .fetch_all(&state.pool)
            .await?;
    let mut occupied: HashSet<(i64, i64)> = occupied_rows.into_iter().collect();

    let cols = if event.is_bingo() { event.grid_cols.max(1) } else { 5 };
    let max_rows = if event.is_bingo() { event.grid_rows.max(1) } else { 200 };
    let now = chrono::Utc::now().timestamp();

    let mut added = 0usize;
    let mut added_weight = 0i64;
    let mut cursor_r = 0i64;
    let mut cursor_c = 0i64;

    for tid in ids {
        // Advance to next unoccupied slot
        while cursor_r < max_rows && occupied.contains(&(cursor_r, cursor_c)) {
            cursor_c += 1;
            if cursor_c >= cols {
                cursor_c = 0;
                cursor_r += 1;
            }
        }
        if cursor_r >= max_rows {
            break;
        }

        let Some(tmpl) = sqlx::query_as::<_, TileTemplate>("SELECT * FROM tile_templates WHERE id = ?")
            .bind(tid)
            .fetch_optional(&state.pool)
            .await?
        else {
            continue;
        };

        let mut rule = GoalRule::from_json(&tmpl.rule_json);
        if tmpl.scaling_mode == "per_player"
            && let Some(sz) = form.team_size
            && sz > 0
        {
            rule = rule.scaled_for_team_size(sz, tmpl.scaling_per_player);
        }

        sqlx::query(
            r#"INSERT INTO event_tiles
               (event_id, row_idx, col_idx, title, description, points, ammo_reward, repeatable,
                verification_mode, rule_json, difficulty, weight, created_at)
               VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)"#,
        )
        .bind(event.id)
        .bind(cursor_r)
        .bind(cursor_c)
        .bind(&tmpl.title)
        .bind(&tmpl.description)
        .bind(tmpl.points)
        .bind(tmpl.ammo_reward)
        .bind(tmpl.repeatable)
        .bind(&tmpl.verification_mode)
        .bind(rule.to_json())
        .bind(&tmpl.difficulty)
        .bind(tmpl.weight)
        .bind(now)
        .execute(&state.pool)
        .await?;

        occupied.insert((cursor_r, cursor_c));
        added += 1;
        added_weight += tmpl.weight;
    }

    Ok(Redirect::to(&format!(
        "/events/{slug}/manage?msg={}",
        urlencoding::encode(&format!("Added {added} tile(s) from library (+{added_weight} total weight)!"))
    ))
    .into_response())
}

pub async fn delete_tile(
    RequireEventsTeam(_user): RequireEventsTeam,
    State(state): State<AppState>,
    Path((slug, tile_id)): Path<(String, i64)>,
) -> AppResult<Response> {
    let event = load_event(&state, &slug).await?;
    sqlx::query("DELETE FROM event_tiles WHERE id = ? AND event_id = ?")
        .bind(tile_id)
        .bind(event.id)
        .execute(&state.pool)
        .await?;
    Ok(Redirect::to(&format!("/events/{slug}/manage?msg=Tile+removed")).into_response())
}

// =========================================================================
// Teams & Family Roster Assignment
// =========================================================================

#[derive(FromRow)]
struct RosterCandidate {
    torn_id: i64,
    name: String,
    faction_name: String,
    level: i64,
}

struct TeamWithMembers {
    team: Team,
    members: Vec<TeamMember>,
}

#[derive(Template)]
#[template(path = "event_teams.html")]
struct TeamsTemplate {
    app_name: String,
    user: User,
    event: Event,
    teams: Vec<TeamWithMembers>,
    roster: Vec<RosterCandidate>,
    factions: Vec<AllowedFaction>,
    flash_msg: Option<String>,
    flash_err: Option<String>,
}

pub async fn teams_page(
    RequireEventsTeam(user): RequireEventsTeam,
    State(state): State<AppState>,
    Path(slug): Path<String>,
    Query(q): Query<FlashQuery>,
) -> AppResult<Response> {
    let event = load_event(&state, &slug).await?;
    let teams: Vec<Team> =
        sqlx::query_as("SELECT * FROM teams WHERE event_id = ? ORDER BY name ASC")
            .bind(event.id)
            .fetch_all(&state.pool)
            .await?;

    let all_members: Vec<TeamMember> = sqlx::query_as(
        "SELECT * FROM team_members WHERE event_id = ? ORDER BY CASE team_role WHEN 'captain' THEN 0 WHEN 'officer' THEN 1 ELSE 2 END, player_name ASC",
    )
    .bind(event.id)
    .fetch_all(&state.pool)
    .await?;

    let teams_with_members = teams
        .into_iter()
        .map(|team| {
            let members = all_members
                .iter()
                .filter(|m| m.team_id == team.id)
                .cloned()
                .collect();
            TeamWithMembers { team, members }
        })
        .collect();

    let roster: Vec<RosterCandidate> = sqlx::query_as(
        r#"SELECT r.torn_id, r.name, r.faction_id, af.name AS faction_name, r.level
           FROM faction_roster_cache r
           JOIN allowed_factions af ON af.faction_id = r.faction_id
           ORDER BY af.name ASC, r.name ASC"#,
    )
    .fetch_all(&state.pool)
    .await?;

    let factions: Vec<AllowedFaction> =
        sqlx::query_as("SELECT faction_id, name, tag, synced_at FROM allowed_factions ORDER BY name ASC")
            .fetch_all(&state.pool)
            .await?;

    render_template(TeamsTemplate {
        app_name: state.cfg.branding.app_name.clone(),
        user,
        event,
        teams: teams_with_members,
        roster,
        factions,
        flash_msg: q.msg,
        flash_err: q.err,
    })
}

#[derive(Deserialize)]
pub struct CreateTeamForm {
    pub name: String,
    pub color: String,
    #[serde(default)]
    pub faction_id: String,
}

pub async fn create_team(
    RequireEventsTeam(user): RequireEventsTeam,
    State(state): State<AppState>,
    Path(slug): Path<String>,
    Form(form): Form<CreateTeamForm>,
) -> AppResult<Response> {
    let event = load_event(&state, &slug).await?;
    let name = form.name.trim();
    if name.is_empty() {
        return Err(AppError::BadRequest("Team name is required.".into()));
    }
    let color = if form.color.starts_with('#') && form.color.len() == 7 {
        form.color.as_str()
    } else {
        "#38bdf8"
    };
    let fid: Option<i64> = form.faction_id.trim().parse().ok();
    let now = chrono::Utc::now().timestamp();

    sqlx::query(
        "INSERT OR IGNORE INTO teams (event_id, name, color, faction_id, created_at) VALUES (?, ?, ?, ?, ?)",
    )
    .bind(event.id)
    .bind(name)
    .bind(color)
    .bind(fid)
    .bind(now)
    .execute(&state.pool)
    .await?;

    let _ = record_audit(
        &state.pool,
        Some(event.id),
        user.torn_id,
        &user.name,
        "roster",
        "team_created",
        name,
        serde_json::json!({ "faction_id": fid }),
    )
    .await;

    Ok(Redirect::to(&format!("/events/{slug}/teams?msg=Team+created")).into_response())
}

/// One-click Faction-vs-Faction generator: creates one team per allowed family faction and imports its cached roster!
pub async fn generate_faction_teams(
    RequireEventsTeam(user): RequireEventsTeam,
    State(state): State<AppState>,
    Path(slug): Path<String>,
) -> AppResult<Response> {
    let event = load_event(&state, &slug).await?;
    let factions: Vec<AllowedFaction> =
        sqlx::query_as("SELECT faction_id, name, tag, synced_at FROM allowed_factions ORDER BY name ASC")
            .fetch_all(&state.pool)
            .await?;

    let palette = ["#38bdf8", "#f43f5e", "#22c55e", "#f59e0b", "#a855f7", "#14b8a6"];
    let now = chrono::Utc::now().timestamp();
    let mut imported = 0usize;

    for (idx, f) in factions.iter().enumerate() {
        let color = palette[idx % palette.len()];
        sqlx::query(
            "INSERT OR IGNORE INTO teams (event_id, name, color, faction_id, created_at) VALUES (?, ?, ?, ?, ?)",
        )
        .bind(event.id)
        .bind(&f.name)
        .bind(color)
        .bind(f.faction_id)
        .bind(now)
        .execute(&state.pool)
        .await?;

        let team_id: i64 = sqlx::query_scalar(
            "SELECT id FROM teams WHERE event_id = ? AND name = ?",
        )
        .bind(event.id)
        .bind(&f.name)
        .fetch_one(&state.pool)
        .await?;

        let members: Vec<(i64, String)> = sqlx::query_as(
            "SELECT torn_id, name FROM faction_roster_cache WHERE faction_id = ?",
        )
        .bind(f.faction_id)
        .fetch_all(&state.pool)
        .await?;

        for (tid, pname) in members {
            let res = sqlx::query(
                r#"INSERT OR IGNORE INTO team_members
                   (event_id, team_id, torn_id, player_name, payout_faction_id, payout_faction_name, team_role, joined_at)
                   VALUES (?, ?, ?, ?, ?, ?, 'member', ?)"#,
            )
            .bind(event.id)
            .bind(team_id)
            .bind(tid)
            .bind(&pname)
            .bind(f.faction_id)
            .bind(&f.name)
            .bind(now)
            .execute(&state.pool)
            .await?;
            if res.rows_affected() > 0 {
                imported += 1;
            }
        }
    }

    let _ = record_audit(
        &state.pool,
        Some(event.id),
        user.torn_id,
        &user.name,
        "roster",
        "fvf_teams_generated",
        &format!("Generated {} faction teams ({imported} members imported)", factions.len()),
        serde_json::json!({ "factions": factions.len(), "imported": imported }),
    )
    .await;

    Ok(Redirect::to(&format!(
        "/events/{slug}/teams?msg={}",
        urlencoding::encode(&format!("Generated faction teams & imported {imported} roster members."))
    ))
    .into_response())
}

#[derive(Deserialize)]
pub struct AssignMemberForm {
    pub team_id: i64,
    pub torn_id: i64,
    #[serde(default)]
    pub player_name: String,
    #[serde(default)]
    pub team_role: String,
    #[serde(default)]
    pub payout_faction_id: String,
}

pub async fn assign_team_member(
    RequireEventsTeam(user): RequireEventsTeam,
    State(state): State<AppState>,
    Path(slug): Path<String>,
    Form(form): Form<AssignMemberForm>,
) -> AppResult<Response> {
    let event = load_event(&state, &slug).await?;
    let role = match form.team_role.as_str() {
        "captain" | "officer" => form.team_role.as_str(),
        _ => "member",
    };

    // Resolve player name & faction from roster cache / users table if not manually provided
    let cached: Option<(String, i64, String)> = sqlx::query_as(
        r#"SELECT r.name, r.faction_id, af.name
           FROM faction_roster_cache r
           JOIN allowed_factions af ON af.faction_id = r.faction_id
           WHERE r.torn_id = ?"#,
    )
    .bind(form.torn_id)
    .fetch_optional(&state.pool)
    .await?;

    let (pname, default_fid, default_fname) = if let Some((n, fid, fname)) = cached {
        (
            if form.player_name.trim().is_empty() { n } else { form.player_name.trim().to_string() },
            Some(fid),
            fname,
        )
    } else {
        let u: Option<(String, Option<i64>, String)> =
            sqlx::query_as("SELECT name, faction_id, faction_name FROM users WHERE torn_id = ?")
                .bind(form.torn_id)
                .fetch_optional(&state.pool)
                .await?;
        match u {
            Some((n, fid, fname)) => (
                if form.player_name.trim().is_empty() { n } else { form.player_name.trim().to_string() },
                fid,
                fname,
            ),
            None => (
                if form.player_name.trim().is_empty() {
                    format!("Player [{}]", form.torn_id)
                } else {
                    form.player_name.trim().to_string()
                },
                None,
                String::new(),
            ),
        }
    };

    let payout_fid = form.payout_faction_id.trim().parse::<i64>().ok().or(default_fid);
    let payout_fname = if let Some(fid) = payout_fid {
        sqlx::query_scalar("SELECT name FROM allowed_factions WHERE faction_id = ?")
            .bind(fid)
            .fetch_optional(&state.pool)
            .await?
            .unwrap_or(default_fname)
    } else {
        default_fname
    };

    let now = chrono::Utc::now().timestamp();
    sqlx::query(
        r#"INSERT INTO team_members
           (event_id, team_id, torn_id, player_name, payout_faction_id, payout_faction_name, team_role, joined_at)
           VALUES (?, ?, ?, ?, ?, ?, ?, ?)
           ON CONFLICT(event_id, torn_id) DO UPDATE SET
             team_id = excluded.team_id,
             player_name = excluded.player_name,
             payout_faction_id = COALESCE(excluded.payout_faction_id, team_members.payout_faction_id),
             payout_faction_name = CASE WHEN excluded.payout_faction_name != '' THEN excluded.payout_faction_name ELSE team_members.payout_faction_name END,
             team_role = excluded.team_role"#,
    )
    .bind(event.id)
    .bind(form.team_id)
    .bind(form.torn_id)
    .bind(&pname)
    .bind(payout_fid)
    .bind(&payout_fname)
    .bind(role)
    .bind(now)
    .execute(&state.pool)
    .await?;

    let _ = record_audit(
        &state.pool,
        Some(event.id),
        user.torn_id,
        &user.name,
        "roster",
        "member_assigned",
        &format!("{} [{}] -> team #{} ({})", pname, form.torn_id, form.team_id, role),
        serde_json::json!({ "torn_id": form.torn_id, "team_id": form.team_id, "role": role }),
    )
    .await;

    Ok(Redirect::to(&format!("/events/{slug}/teams?msg=Member+assigned")).into_response())
}

#[derive(Deserialize)]
pub struct UpdateMemberRoleForm {
    pub torn_id: i64,
    pub team_role: String,
}

pub async fn update_member_role(
    RequireEventsTeam(user): RequireEventsTeam,
    State(state): State<AppState>,
    Path(slug): Path<String>,
    Form(form): Form<UpdateMemberRoleForm>,
) -> AppResult<Response> {
    let event = load_event(&state, &slug).await?;
    let role = match form.team_role.as_str() {
        "captain" | "officer" | "member" => form.team_role.as_str(),
        _ => return Err(AppError::BadRequest("Invalid team role".into())),
    };
    sqlx::query("UPDATE team_members SET team_role = ? WHERE event_id = ? AND torn_id = ?")
        .bind(role)
        .bind(event.id)
        .bind(form.torn_id)
        .execute(&state.pool)
        .await?;

    let _ = record_audit(
        &state.pool,
        Some(event.id),
        user.torn_id,
        &user.name,
        "roster",
        "member_role_updated",
        &format!("Player [{}] set to {role}", form.torn_id),
        serde_json::json!({ "torn_id": form.torn_id, "role": role }),
    )
    .await;

    Ok(Redirect::to(&format!("/events/{slug}/teams?msg=Role+updated")).into_response())
}

#[derive(Deserialize)]
pub struct RemoveMemberForm {
    pub torn_id: i64,
}

pub async fn remove_team_member(
    RequireEventsTeam(user): RequireEventsTeam,
    State(state): State<AppState>,
    Path(slug): Path<String>,
    Form(form): Form<RemoveMemberForm>,
) -> AppResult<Response> {
    let event = load_event(&state, &slug).await?;
    sqlx::query("DELETE FROM team_members WHERE event_id = ? AND torn_id = ?")
        .bind(event.id)
        .bind(form.torn_id)
        .execute(&state.pool)
        .await?;

    let _ = record_audit(
        &state.pool,
        Some(event.id),
        user.torn_id,
        &user.name,
        "roster",
        "member_removed",
        &format!("Removed player [{}] from event roster", form.torn_id),
        serde_json::json!({ "torn_id": form.torn_id }),
    )
    .await;

    Ok(Redirect::to(&format!("/events/{slug}/teams?msg=Member+removed")).into_response())
}

// =========================================================================
// Reusable Tile Template Library (Fresh Pass)
// =========================================================================

#[derive(Deserialize, Default)]
pub struct TemplatesQuery {
    pub q: Option<String>,
    pub category: Option<String>,
    pub difficulty: Option<String>,
    pub edit_id: Option<i64>,
    pub msg: Option<String>,
    pub err: Option<String>,
}

struct TemplateDisplay {
    tmpl: TileTemplate,
    rule_summary: String,
    tracking_status: &'static str,
}

#[derive(Template)]
#[template(path = "templates_library.html")]
struct TemplatesLibraryTemplate {
    app_name: String,
    user: User,
    templates: Vec<TemplateDisplay>,
    categories: Vec<String>,
    total_count: usize,
    total_weight: i64,
    needs_catalog_count: usize,
    editing: Option<TileTemplate>,
    editing_rule_json: String,
    filter_q: String,
    filter_category: String,
    filter_difficulty: String,
    log_types: Vec<CatalogLogType>,
    items: Vec<CatalogItem>,
    flash_msg: Option<String>,
    flash_err: Option<String>,
}

pub async fn templates_library_page(
    RequireEventsTeam(user): RequireEventsTeam,
    State(state): State<AppState>,
    Query(query): Query<TemplatesQuery>,
) -> AppResult<Response> {
    let raw: Vec<TileTemplate> =
        sqlx::query_as("SELECT * FROM tile_templates ORDER BY category_tag ASC, title ASC")
            .fetch_all(&state.pool)
            .await?;

    let mut cat_set: BTreeSet<String> = BTreeSet::new();
    let mut needs_catalog_count = 0usize;
    let total_count = raw.len();

    let fq = query.q.unwrap_or_default().trim().to_string();
    let fq_lower = fq.to_ascii_lowercase();
    let fcat = query.category.unwrap_or_default().trim().to_string();
    let fdiff = query.difficulty.unwrap_or_default().trim().to_string();

    let mut editing: Option<TileTemplate> = None;
    let mut templates = Vec::new();
    let mut total_weight = 0i64;

    for tmpl in raw {
        cat_set.insert(tmpl.category_tag.clone());
        let rule = GoalRule::from_json(&tmpl.rule_json);
        let tracking_status = rule.tracking_status();
        if tracking_status == "needs_catalog" {
            needs_catalog_count += 1;
        }
        if query.edit_id == Some(tmpl.id) {
            editing = Some(tmpl.clone());
        }

        if !fcat.is_empty() && tmpl.category_tag != fcat {
            continue;
        }
        if !fdiff.is_empty() && tmpl.difficulty != fdiff {
            continue;
        }
        if !fq_lower.is_empty()
            && !tmpl.title.to_ascii_lowercase().contains(&fq_lower)
            && !tmpl.description.to_ascii_lowercase().contains(&fq_lower)
            && !tmpl.notes.to_ascii_lowercase().contains(&fq_lower)
            && !tmpl.category_tag.to_ascii_lowercase().contains(&fq_lower)
        {
            continue;
        }

        total_weight += tmpl.weight;
        let rule_summary = rule.human_summary();
        templates.push(TemplateDisplay {
            tmpl,
            rule_summary,
            tracking_status,
        });
    }

    let editing_rule_json = editing
        .as_ref()
        .map(|e| e.rule_json.clone())
        .unwrap_or_else(|| "{}".into());

    let log_types: Vec<CatalogLogType> = sqlx::query_as(
        r#"SELECT lt.id, lt.title, COALESCE(lc.title, 'General') AS category_title
           FROM torn_log_types lt
           LEFT JOIN torn_log_categories lc ON lc.id = lt.category_id
           ORDER BY category_title ASC, lt.title ASC"#,
    )
    .fetch_all(&state.pool)
    .await?;

    let items: Vec<CatalogItem> =
        sqlx::query_as("SELECT id, name FROM torn_items ORDER BY name ASC")
            .fetch_all(&state.pool)
            .await?;

    render_template(TemplatesLibraryTemplate {
        app_name: state.cfg.branding.app_name.clone(),
        user,
        templates,
        categories: cat_set.into_iter().collect(),
        total_count,
        total_weight,
        needs_catalog_count,
        editing,
        editing_rule_json,
        filter_q: fq,
        filter_category: fcat,
        filter_difficulty: fdiff,
        log_types,
        items,
        flash_msg: query.msg,
        flash_err: query.err,
    })
}

#[derive(Deserialize)]
pub struct CreateTemplateForm {
    #[serde(default)]
    pub edit_id: String,
    pub title: String,
    #[serde(default)]
    pub description: String,
    #[serde(default)]
    pub category_tag: String,
    #[serde(default = "def_10")]
    pub points: i64,
    #[serde(default = "def_1")]
    pub ammo_reward: i64,
    #[serde(default)]
    pub repeatable: Option<String>,
    #[serde(default)]
    pub verification_mode: String,
    #[serde(default)]
    pub difficulty: String,
    #[serde(default = "def_2")]
    pub weight: i64,
    #[serde(default)]
    pub scaling_mode: String,
    #[serde(default = "def_1_f64")]
    pub scaling_per_player: f64,
    #[serde(default)]
    pub recipe_kind: String,
    #[serde(default)]
    pub notes: String,
    #[serde(default)]
    pub rule_json: String,
    #[serde(default)]
    pub simple_log_type_id: String,
    #[serde(default)]
    pub simple_aggregation: String,
    #[serde(default)]
    pub simple_target: String,
    #[serde(default)]
    pub simple_item_id: String,
    #[serde(default)]
    pub simple_value_field: String,
}

pub async fn create_tile_template(
    RequireEventsTeam(user): RequireEventsTeam,
    State(state): State<AppState>,
    Form(form): Form<CreateTemplateForm>,
) -> AppResult<Response> {
    if form.title.trim().is_empty() {
        return Err(AppError::BadRequest("Template title is required.".into()));
    }
    let fake_upsert = UpsertTileForm {
        row_idx: 0,
        col_idx: 0,
        title: form.title.clone(),
        description: form.description.clone(),
        points: form.points,
        ammo_reward: form.ammo_reward,
        repeatable: form.repeatable.clone(),
        max_completions: String::new(),
        verification_mode: form.verification_mode.clone(),
        difficulty: form.difficulty.clone(),
        weight: form.weight,
        scaling_mode: form.scaling_mode.clone(),
        scaling_per_player: form.scaling_per_player,
        recipe_kind: form.recipe_kind.clone(),
        notes: form.notes.clone(),
        rule_json: form.rule_json,
        simple_log_type_id: form.simple_log_type_id,
        simple_aggregation: form.simple_aggregation,
        simple_target: form.simple_target,
        simple_item_id: form.simple_item_id,
        simple_value_field: form.simple_value_field,
        save_as_template: None,
        template_category: form.category_tag.clone(),
    };

    let mut rule = parse_rule_from_form(&fake_upsert);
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

    let cat = if form.category_tag.trim().is_empty() {
        "General"
    } else {
        form.category_tag.trim()
    };
    let ver = match form.verification_mode.as_str() {
        "auto" | "manual" | "hybrid" => form.verification_mode.as_str(),
        _ => "hybrid",
    };
    let diff = match form.difficulty.as_str() {
        "easy" | "medium" | "hard" | "rng" | "meme" => form.difficulty.as_str(),
        _ => "medium",
    };
    let scaling_mode = if form.scaling_mode == "per_player" { "per_player" } else { "fixed" };
    let recipe = if form.recipe_kind.trim().is_empty() { "custom" } else { form.recipe_kind.trim() };
    let now = chrono::Utc::now().timestamp();

    if let Ok(eid) = form.edit_id.trim().parse::<i64>()
        && eid > 0
    {
        sqlx::query(
            r#"UPDATE tile_templates
               SET title = ?, description = ?, category_tag = ?, points = ?, ammo_reward = ?,
                   repeatable = ?, verification_mode = ?, rule_json = ?, difficulty = ?, weight = ?,
                   scaling_mode = ?, scaling_per_player = ?, recipe_kind = ?, notes = ?, updated_at = ?
               WHERE id = ?"#,
        )
        .bind(form.title.trim())
        .bind(form.description.trim())
        .bind(cat)
        .bind(form.points.max(0))
        .bind(form.ammo_reward.max(0))
        .bind(i64::from(form.repeatable.is_some()))
        .bind(ver)
        .bind(rule.to_json())
        .bind(diff)
        .bind(form.weight.clamp(1, 20))
        .bind(scaling_mode)
        .bind(form.scaling_per_player.max(0.05))
        .bind(recipe)
        .bind(form.notes.trim())
        .bind(now)
        .bind(eid)
        .execute(&state.pool)
        .await?;

        return Ok(Redirect::to(&format!(
            "/templates?msg={}",
            urlencoding::encode(&format!("Updated template '{}'.", form.title.trim()))
        ))
        .into_response());
    }

    sqlx::query(
        r#"INSERT INTO tile_templates
           (title, description, category_tag, points, ammo_reward, repeatable, verification_mode,
            rule_json, difficulty, weight, scaling_mode, scaling_per_player, recipe_kind, notes,
            created_by_torn_id, created_at, updated_at)
           VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)"#,
    )
    .bind(form.title.trim())
    .bind(form.description.trim())
    .bind(cat)
    .bind(form.points.max(0))
    .bind(form.ammo_reward.max(0))
    .bind(i64::from(form.repeatable.is_some()))
    .bind(ver)
    .bind(rule.to_json())
    .bind(diff)
    .bind(form.weight.clamp(1, 20))
    .bind(scaling_mode)
    .bind(form.scaling_per_player.max(0.05))
    .bind(recipe)
    .bind(form.notes.trim())
    .bind(user.torn_id)
    .bind(now)
    .bind(now)
    .execute(&state.pool)
    .await?;

    Ok(Redirect::to(&format!(
        "/templates?msg={}",
        urlencoding::encode(&format!("Saved '{}' to Tile Library.", form.title.trim()))
    ))
    .into_response())
}

pub async fn duplicate_tile_template(
    RequireEventsTeam(user): RequireEventsTeam,
    State(state): State<AppState>,
    Path(id): Path<i64>,
) -> AppResult<Response> {
    let orig: TileTemplate = sqlx::query_as("SELECT * FROM tile_templates WHERE id = ?")
        .bind(id)
        .fetch_optional(&state.pool)
        .await?
        .ok_or_else(|| AppError::NotFound("Template not found".into()))?;
    let now = chrono::Utc::now().timestamp();
    let new_title = format!("{} (Copy)", orig.title);
    let res = sqlx::query(
        r#"INSERT INTO tile_templates
           (title, description, category_tag, points, ammo_reward, repeatable, verification_mode,
            rule_json, difficulty, weight, scaling_mode, scaling_per_player, recipe_kind, notes,
            created_by_torn_id, created_at, updated_at)
           VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)"#,
    )
    .bind(&new_title)
    .bind(&orig.description)
    .bind(&orig.category_tag)
    .bind(orig.points)
    .bind(orig.ammo_reward)
    .bind(orig.repeatable)
    .bind(&orig.verification_mode)
    .bind(&orig.rule_json)
    .bind(&orig.difficulty)
    .bind(orig.weight)
    .bind(&orig.scaling_mode)
    .bind(orig.scaling_per_player)
    .bind(&orig.recipe_kind)
    .bind(&orig.notes)
    .bind(user.torn_id)
    .bind(now)
    .bind(now)
    .execute(&state.pool)
    .await?;

    let new_id = res.last_insert_rowid();
    Ok(Redirect::to(&format!(
        "/templates?edit_id={new_id}&msg={}",
        urlencoding::encode(&format!("Duplicated as '{new_title}'. Edit it below!"))
    ))
    .into_response())
}

pub async fn delete_tile_template(
    RequireEventsTeam(_user): RequireEventsTeam,
    State(state): State<AppState>,
    Path(id): Path<i64>,
) -> AppResult<Response> {
    sqlx::query("DELETE FROM tile_templates WHERE id = ?")
        .bind(id)
        .execute(&state.pool)
        .await?;
    Ok(Redirect::to("/templates?msg=Template+deleted").into_response())
}

pub async fn seed_starter_pack_action(
    RequireEventsTeam(user): RequireEventsTeam,
    State(state): State<AppState>,
) -> AppResult<Response> {
    let pack = pt_starter_pack();
    let (inserted, _updated, skipped) = upsert_templates_batch(&state.pool, user.torn_id, &pack, false)
        .await
        .map_err(AppError::Internal)?;

    Ok(Redirect::to(&format!(
        "/templates?msg={}",
        urlencoding::encode(&format!(
            "Loaded PT Starter Pack: {inserted} added, {skipped} already existed."
        ))
    ))
    .into_response())
}

#[derive(Deserialize)]
pub struct GenerateTravelForm {
    #[serde(default = "def_10")]
    pub flights: i64,
}

pub async fn generate_travel_all_action(
    RequireEventsTeam(user): RequireEventsTeam,
    State(state): State<AppState>,
    Form(form): Form<GenerateTravelForm>,
) -> AppResult<Response> {
    let pack = build_all_travel_destination_templates(form.flights.clamp(1, 500));
    let (inserted, _updated, skipped) = upsert_templates_batch(&state.pool, user.torn_id, &pack, false)
        .await
        .map_err(AppError::Internal)?;

    Ok(Redirect::to(&format!(
        "/templates?category=Travel&msg={}",
        urlencoding::encode(&format!(
            "Generated all 11 Torn Travel destination tiles ({}× flights): {inserted} added, {skipped} already existed.",
            form.flights
        ))
    ))
    .into_response())
}

pub async fn resolve_templates_catalog_action(
    RequireEventsTeam(_user): RequireEventsTeam,
    State(state): State<AppState>,
) -> AppResult<Response> {
    let resolved = resolve_all_templates_against_catalog(&state.pool)
        .await
        .map_err(AppError::Internal)?;
    let msg = if resolved == 0 {
        "No additional templates resolved. Make sure Torn Log Types & Items have been synced on /admin first."
            .to_string()
    } else {
        format!("Auto-resolved verified Torn log/item IDs on {resolved} template(s)!")
    };
    Ok(Redirect::to(&format!("/templates?msg={}", urlencoding::encode(&msg))).into_response())
}

pub async fn export_templates_json(
    RequireEventsTeam(_user): RequireEventsTeam,
    State(state): State<AppState>,
) -> AppResult<Response> {
    let raw: Vec<TileTemplate> =
        sqlx::query_as("SELECT * FROM tile_templates ORDER BY category_tag ASC, title ASC")
            .fetch_all(&state.pool)
            .await?;

    let export: Vec<TileTemplateInput> = raw
        .into_iter()
        .map(|t| TileTemplateInput {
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
            rule: GoalRule::from_json(&t.rule_json),
        })
        .collect();

    let body = serde_json::to_string_pretty(&export).unwrap_or_else(|_| "[]".into());
    Ok((
        [
            (header::CONTENT_TYPE, "application/json; charset=utf-8".to_string()),
            (
                header::CONTENT_DISPOSITION,
                "attachment; filename=\"pt-events-tile-library.json\"".to_string(),
            ),
        ],
        body,
    )
        .into_response())
}

#[derive(Deserialize)]
pub struct ImportJsonForm {
    pub json_payload: String,
    #[serde(default)]
    pub overwrite_by_title: Option<String>,
}

pub async fn import_templates_json(
    RequireEventsTeam(user): RequireEventsTeam,
    State(state): State<AppState>,
    Form(form): Form<ImportJsonForm>,
) -> AppResult<Response> {
    let parsed: Vec<TileTemplateInput> = match serde_json::from_str(form.json_payload.trim()) {
        Ok(v) => v,
        Err(e) => {
            return Ok(Redirect::to(&format!(
                "/templates?err={}",
                urlencoding::encode(&format!("Invalid JSON array of templates: {e}"))
            ))
            .into_response());
        }
    };

    let (inserted, updated, skipped) = upsert_templates_batch(
        &state.pool,
        user.torn_id,
        &parsed,
        form.overwrite_by_title.is_some(),
    )
    .await
    .map_err(AppError::Internal)?;

    Ok(Redirect::to(&format!(
        "/templates?msg={}",
        urlencoding::encode(&format!(
            "Imported JSON templates: {inserted} inserted, {updated} updated, {skipped} skipped."
        ))
    ))
    .into_response())
}
