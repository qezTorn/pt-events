use std::collections::{HashMap, HashSet};

use askama::Template;
use axum::{
    Form,
    extract::{Path, Query, State},
    response::{IntoResponse, Redirect, Response},
};
use serde::Deserialize;
use zeroize::Zeroizing;

use crate::crypto::key_last4;
use crate::db::record_audit;
use crate::domain::{
    battleship::{
        BattleshipTeamScore, ShipPlacementInput, compute_battleship_standings, default_ship_name,
        generate_random_fleet, resolve_shot, ship_cells, validate_fleet_placement,
    },
    bingo::{BingoTeamScore, compute_bingo_standings},
    models::{
        BattleshipShip, BattleshipShot, Event, EventApiKeyView, EventTile, Team, TeamMember,
        TeamTileState, User,
    },
};
use crate::error::{AppError, AppResult};
use crate::rules::GoalRule;
use crate::sync::SyncJobStatus;
use crate::torn::tos::{
    TosDisclosure, TrackingKeyCheck, evaluate_tracking_key, event_tracking_tos,
    tracking_custom_key_url,
};
use crate::web::{AppState, auth::RequireUser, format_ts_utc, render_template};

#[derive(Template)]
#[template(path = "dashboard.html")]
struct DashboardTemplate {
    app_name: String,
    family_name: String,
    user: User,
    live_events: Vec<Event>,
    upcoming_events: Vec<Event>,
    other_events: Vec<Event>,
    paused_key_alerts: Vec<(String, String, i64, String)>,
}

pub async fn dashboard(
    RequireUser(user): RequireUser,
    State(state): State<AppState>,
) -> AppResult<Response> {
    let all_events: Vec<Event> = if user.is_events_team() {
        sqlx::query_as("SELECT * FROM events ORDER BY created_at DESC")
            .fetch_all(&state.pool)
            .await?
    } else {
        sqlx::query_as("SELECT * FROM events WHERE status != 'draft' ORDER BY created_at DESC")
            .fetch_all(&state.pool)
            .await?
    };

    let mut live_events = Vec::new();
    let mut upcoming_events = Vec::new();
    let mut other_events = Vec::new();
    for ev in all_events {
        match ev.status.as_str() {
            "live" => live_events.push(ev),
            "setup" | "draft" => upcoming_events.push(ev),
            _ => other_events.push(ev),
        }
    }

    let paused_key_alerts: Vec<(String, String, i64, String)> = sqlx::query_as(
        r#"SELECT e.slug, e.title, COALESCE(k.last_error_code, 0), k.last_error_msg
           FROM event_api_keys k
           JOIN events e ON e.id = k.event_id
           WHERE k.torn_id = ? AND k.status = 'paused_error'"#,
    )
    .bind(user.torn_id)
    .fetch_all(&state.pool)
    .await?;

    render_template(DashboardTemplate {
        app_name: state.cfg.branding.app_name.clone(),
        family_name: state.cfg.branding.family_name.clone(),
        user,
        live_events,
        upcoming_events,
        other_events,
        paused_key_alerts,
    })
}

pub struct TileCellView {
    pub id: i64,
    pub row_idx: i64,
    pub col_idx: i64,
    pub title: String,
    pub description: String,
    pub rule_summary: String,
    pub points: i64,
    pub ammo_reward: i64,
    pub repeatable: bool,
    pub verification_mode: String,
    pub completions_count: i64,
    pub progress_label: String,
    pub progress_pct: i64,
    pub is_completed: bool,
    pub locked_by_name: Option<String>,
    pub locked_by_color: Option<String>,
    pub locked_by_other: bool,
}

pub struct OceanCellView {
    pub row_idx: i64,
    pub col_idx: i64,
    pub coord_label: String,
    pub has_own_ship: bool,
    pub is_shot: bool,
    pub is_hit: bool,
    pub is_sunk_ship: bool,
    pub can_fire: bool,
}

pub struct TargetOceanView {
    pub team_id: i64,
    pub team_name: String,
    pub team_color: String,
    pub is_own_team: bool,
    pub grid_size: i64,
    pub rows: Vec<Vec<OceanCellView>>,
}

#[derive(Deserialize, Default)]
pub struct BoardQuery {
    pub team_id: Option<i64>,
    pub msg: Option<String>,
    pub err: Option<String>,
}

#[derive(Template)]
#[template(path = "event_detail.html")]
struct EventDetailTemplate {
    app_name: String,
    user: User,
    event: Event,
    teams: Vec<Team>,
    selected_team_id: Option<i64>,
    my_membership: Option<TeamMember>,
    my_team: Option<Team>,
    my_key: Option<EventApiKeyView>,
    my_key_last_sync: String,
    opted_in_count: i64,
    total_members_count: i64,
    fog_hidden: bool,
    can_sync_self: bool,
    can_sync_team: bool,
    can_sync_all: bool,
    tracking_key_url: String,
    tos: TosDisclosure,
    flash_msg: Option<String>,
    flash_err: Option<String>,
    // Embedded board data
    bingo_rows: Vec<Vec<Option<TileCellView>>>,
    bingo_standings: Vec<BingoTeamScore>,
    battleship_tasks: Vec<TileCellView>,
    battleship_standings: Vec<BattleshipTeamScore>,
    battleship_oceans: Vec<TargetOceanView>,
    can_fire_now: bool,
    my_ammo_available: i64,
}

#[derive(Template)]
#[template(path = "partials/board_content.html")]
struct BoardPartialTemplate {
    event: Event,
    teams: Vec<Team>,
    selected_team_id: Option<i64>,
    fog_hidden: bool,
    bingo_rows: Vec<Vec<Option<TileCellView>>>,
    bingo_standings: Vec<BingoTeamScore>,
    battleship_tasks: Vec<TileCellView>,
    battleship_standings: Vec<BattleshipTeamScore>,
    battleship_oceans: Vec<TargetOceanView>,
    can_fire_now: bool,
    my_ammo_available: i64,
}

struct BoardBundle {
    teams: Vec<Team>,
    selected_team_id: Option<i64>,
    bingo_rows: Vec<Vec<Option<TileCellView>>>,
    bingo_standings: Vec<BingoTeamScore>,
    battleship_tasks: Vec<TileCellView>,
    battleship_standings: Vec<BattleshipTeamScore>,
    battleship_oceans: Vec<TargetOceanView>,
    can_fire_now: bool,
    my_ammo_available: i64,
}

async fn load_event_by_slug(state: &AppState, slug: &str) -> AppResult<Event> {
    sqlx::query_as::<_, Event>("SELECT * FROM events WHERE slug = ?")
        .bind(slug)
        .fetch_optional(&state.pool)
        .await?
        .ok_or_else(|| AppError::NotFound(format!("Event '{slug}' not found")))
}

async fn build_board_bundle(
    state: &AppState,
    event: &Event,
    my_membership: Option<&TeamMember>,
    requested_team_id: Option<i64>,
) -> AppResult<BoardBundle> {
    let teams: Vec<Team> =
        sqlx::query_as("SELECT * FROM teams WHERE event_id = ? ORDER BY name ASC")
            .bind(event.id)
            .fetch_all(&state.pool)
            .await?;

    let selected_team_id = requested_team_id
        .filter(|tid| teams.iter().any(|t| t.id == *tid))
        .or_else(|| my_membership.map(|m| m.team_id))
        .or_else(|| teams.first().map(|t| t.id));

    let tiles: Vec<EventTile> = sqlx::query_as(
        "SELECT * FROM event_tiles WHERE event_id = ? ORDER BY row_idx ASC, col_idx ASC",
    )
    .bind(event.id)
    .fetch_all(&state.pool)
    .await?;

    let states: Vec<TeamTileState> =
        sqlx::query_as("SELECT * FROM team_tile_state WHERE event_id = ?")
            .bind(event.id)
            .fetch_all(&state.pool)
            .await?;

    let team_map: HashMap<i64, &Team> = teams.iter().map(|t| (t.id, t)).collect();
    let state_by_pair: HashMap<(i64, i64), &TeamTileState> =
        states.iter().map(|s| ((s.team_id, s.tile_id), s)).collect();

    let make_tile_view = |tile: &EventTile| -> TileCellView {
        let rule = GoalRule::from_json(&tile.rule_json);
        let st = selected_team_id.and_then(|tid| state_by_pair.get(&(tid, tile.id)).copied());
        let (prog, targ, comps) = match st {
            Some(s) => (s.progress_value, s.target_value.max(0.0001), s.completions_count),
            None => {
                let default_t = rule.subgoals.first().map(|g| g.target).unwrap_or(1.0).max(1.0);
                (0.0, default_t, 0)
            }
        };
        let pct = ((prog / targ) * 100.0).clamp(0.0, 100.0).round() as i64;
        let locked_by = tile.locked_by_team_id.and_then(|tid| team_map.get(&tid).copied());
        let locked_by_other = event.bingo_lockout != 0
            && tile.locked_by_team_id.is_some()
            && tile.locked_by_team_id != selected_team_id;
        let is_completed = if event.is_bingo() && event.bingo_lockout != 0 {
            tile.locked_by_team_id == selected_team_id && selected_team_id.is_some()
        } else {
            comps > 0
        };

        let prog_str = if prog.fract().abs() < 1e-6 && targ.fract().abs() < 1e-6 {
            format!("{} / {}", prog.round() as i64, targ.round() as i64)
        } else {
            format!("{prog:.1} / {targ:.1}")
        };

        TileCellView {
            id: tile.id,
            row_idx: tile.row_idx,
            col_idx: tile.col_idx,
            title: tile.title.clone(),
            description: tile.description.clone(),
            rule_summary: rule.human_summary(),
            points: tile.points,
            ammo_reward: tile.ammo_reward,
            repeatable: tile.repeatable != 0,
            verification_mode: tile.verification_mode.clone(),
            completions_count: comps,
            progress_label: prog_str,
            progress_pct: pct,
            is_completed,
            locked_by_name: locked_by.map(|t| t.name.clone()),
            locked_by_color: locked_by.map(|t| t.color.clone()),
            locked_by_other,
        }
    };

    let mut bingo_rows = Vec::new();
    let mut bingo_standings = Vec::new();
    let mut battleship_tasks = Vec::new();
    let mut battleship_standings = Vec::new();
    let mut battleship_oceans = Vec::new();

    let my_team_obj = my_membership.and_then(|m| team_map.get(&m.team_id).copied());
    let my_ammo_available = my_team_obj.map(|t| t.ammo_available()).unwrap_or(0);
    let can_fire_now = event.is_battleship()
        && event.allows_gameplay_actions()
        && my_membership.is_some_and(|m| m.can_command_team())
        && my_ammo_available > 0;

    if event.is_bingo() {
        bingo_standings = compute_bingo_standings(event, &teams, &tiles, &states);
        let tile_pos: HashMap<(i64, i64), &EventTile> =
            tiles.iter().map(|t| ((t.row_idx, t.col_idx), t)).collect();
        for r in 0..event.grid_rows.max(1) {
            let mut row_cells = Vec::new();
            for c in 0..event.grid_cols.max(1) {
                row_cells.push(tile_pos.get(&(r, c)).map(|t| make_tile_view(t)));
            }
            bingo_rows.push(row_cells);
        }
    } else {
        battleship_tasks = tiles.iter().map(&make_tile_view).collect();
        let ships: Vec<BattleshipShip> =
            sqlx::query_as("SELECT * FROM battleship_ships WHERE event_id = ?")
                .bind(event.id)
                .fetch_all(&state.pool)
                .await?;
        let shots: Vec<BattleshipShot> =
            sqlx::query_as("SELECT * FROM battleship_shots WHERE event_id = ?")
                .bind(event.id)
                .fetch_all(&state.pool)
                .await?;

        battleship_standings = compute_battleship_standings(event, &teams, &ships, &shots);

        let grid_size = event.battleship_grid_size.max(5);
        for team in &teams {
            let is_own = my_membership.is_some_and(|m| m.team_id == team.id);
            let team_ships: Vec<&BattleshipShip> = ships.iter().filter(|s| s.team_id == team.id).collect();
            let team_shots: HashMap<(i64, i64), &BattleshipShot> = shots
                .iter()
                .filter(|s| s.target_team_id == team.id)
                .map(|s| ((s.row_idx, s.col_idx), s))
                .collect();

            // Determine which ships are completely sunk (visible to everyone!)
            let mut own_ship_cells: HashSet<(i64, i64)> = HashSet::new();
            let mut sunk_ship_cells: HashSet<(i64, i64)> = HashSet::new();
            for s in &team_ships {
                if let Ok(cells) = ship_cells(s.row_idx, s.col_idx, s.length, &s.orientation) {
                    let all_hit = cells.iter().all(|c| {
                        team_shots.get(c).is_some_and(|sh| sh.is_hit != 0)
                    });
                    for c in cells {
                        if is_own || matches!(event.status.as_str(), "audit_freeze" | "payouts" | "archived") {
                            own_ship_cells.insert(c);
                        }
                        if all_hit {
                            sunk_ship_cells.insert(c);
                        }
                    }
                }
            }

            let mut grid_rows_vec = Vec::new();
            for r in 0..grid_size {
                let mut row_v = Vec::new();
                for c in 0..grid_size {
                    let shot = team_shots.get(&(r, c)).copied();
                    let col_letter = (b'A' + (c as u8 % 26)) as char;
                    row_v.push(OceanCellView {
                        row_idx: r,
                        col_idx: c,
                        coord_label: format!("{col_letter}{}", r + 1),
                        has_own_ship: own_ship_cells.contains(&(r, c)),
                        is_shot: shot.is_some(),
                        is_hit: shot.is_some_and(|s| s.is_hit != 0),
                        is_sunk_ship: sunk_ship_cells.contains(&(r, c)),
                        can_fire: can_fire_now && !is_own && shot.is_none(),
                    });
                }
                grid_rows_vec.push(row_v);
            }

            battleship_oceans.push(TargetOceanView {
                team_id: team.id,
                team_name: team.name.clone(),
                team_color: team.color.clone(),
                is_own_team: is_own,
                grid_size,
                rows: grid_rows_vec,
            });
        }
    }

    Ok(BoardBundle {
        teams,
        selected_team_id,
        bingo_rows,
        bingo_standings,
        battleship_tasks,
        battleship_standings,
        battleship_oceans,
        can_fire_now,
        my_ammo_available,
    })
}

pub async fn event_detail(
    RequireUser(user): RequireUser,
    State(state): State<AppState>,
    Path(slug): Path<String>,
    Query(q): Query<BoardQuery>,
) -> AppResult<Response> {
    let event = load_event_by_slug(&state, &slug).await?;
    if event.status == "draft" && !user.is_events_team() {
        return Err(AppError::Forbidden("This event is still a Draft.".into()));
    }

    let my_membership: Option<TeamMember> = sqlx::query_as(
        "SELECT * FROM team_members WHERE event_id = ? AND torn_id = ?",
    )
    .bind(event.id)
    .bind(user.torn_id)
    .fetch_optional(&state.pool)
    .await?;

    let my_team: Option<Team> = if let Some(ref m) = my_membership {
        sqlx::query_as("SELECT * FROM teams WHERE id = ?")
            .bind(m.team_id)
            .fetch_optional(&state.pool)
            .await?
    } else {
        None
    };

    let my_key: Option<EventApiKeyView> = sqlx::query_as(
        r#"SELECT id, event_id, torn_id, key_last4, access_type, full_access_consented,
                  status, last_error_code, last_error_msg, last_sync_at
           FROM event_api_keys
           WHERE event_id = ? AND torn_id = ?"#,
    )
    .bind(event.id)
    .bind(user.torn_id)
    .fetch_optional(&state.pool)
    .await?;

    let opted_in_count: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM event_api_keys WHERE event_id = ? AND status = 'active'",
    )
    .bind(event.id)
    .fetch_one(&state.pool)
    .await?;

    let total_members_count: i64 =
        sqlx::query_scalar("SELECT COUNT(*) FROM team_members WHERE event_id = ?")
            .bind(event.id)
            .fetch_one(&state.pool)
            .await?;

    let fog_hidden = event.is_board_hidden_for(user.is_events_team());
    let bundle = build_board_bundle(&state, &event, my_membership.as_ref(), q.team_id).await?;

    let can_sync_self = event.allows_sync() && my_key.as_ref().is_some_and(|k| k.status == "active");
    let can_sync_team = event.allows_sync()
        && my_membership.as_ref().is_some_and(|m| m.can_command_team());
    let can_sync_all = event.allows_sync() && user.is_events_team();
    let my_key_last_sync = format_ts_utc(my_key.as_ref().and_then(|k| k.last_sync_at));

    render_template(EventDetailTemplate {
        app_name: state.cfg.branding.app_name.clone(),
        user,
        event,
        teams: bundle.teams,
        selected_team_id: bundle.selected_team_id,
        my_membership,
        my_team,
        my_key,
        my_key_last_sync,
        opted_in_count,
        total_members_count,
        fog_hidden,
        can_sync_self,
        can_sync_team,
        can_sync_all,
        tracking_key_url: tracking_custom_key_url(&state.cfg.branding.app_name),
        tos: event_tracking_tos(),
        flash_msg: q.msg,
        flash_err: q.err,
        bingo_rows: bundle.bingo_rows,
        bingo_standings: bundle.bingo_standings,
        battleship_tasks: bundle.battleship_tasks,
        battleship_standings: bundle.battleship_standings,
        battleship_oceans: bundle.battleship_oceans,
        can_fire_now: bundle.can_fire_now,
        my_ammo_available: bundle.my_ammo_available,
    })
}

pub async fn event_board_partial(
    RequireUser(user): RequireUser,
    State(state): State<AppState>,
    Path(slug): Path<String>,
    Query(q): Query<BoardQuery>,
) -> AppResult<Response> {
    let event = load_event_by_slug(&state, &slug).await?;
    let my_membership: Option<TeamMember> = sqlx::query_as(
        "SELECT * FROM team_members WHERE event_id = ? AND torn_id = ?",
    )
    .bind(event.id)
    .bind(user.torn_id)
    .fetch_optional(&state.pool)
    .await?;

    let fog_hidden = event.is_board_hidden_for(user.is_events_team());
    let bundle = build_board_bundle(&state, &event, my_membership.as_ref(), q.team_id).await?;

    render_template(BoardPartialTemplate {
        event,
        teams: bundle.teams,
        selected_team_id: bundle.selected_team_id,
        fog_hidden,
        bingo_rows: bundle.bingo_rows,
        bingo_standings: bundle.bingo_standings,
        battleship_tasks: bundle.battleship_tasks,
        battleship_standings: bundle.battleship_standings,
        battleship_oceans: bundle.battleship_oceans,
        can_fire_now: bundle.can_fire_now,
        my_ammo_available: bundle.my_ammo_available,
    })
}

#[derive(Deserialize)]
pub struct OptInKeyForm {
    pub api_key: String,
    #[serde(default)]
    pub accept_tos: Option<String>,
    #[serde(default)]
    pub consent_full_access: Option<String>,
}

/// Strict Torn API compliant per-event key opt-in:
/// 1. Requires ToS checkbox acknowledgment.
/// 2. Inspects key via `v2/key/info` to verify owner matches logged-in user and key has `user:log`.
/// 3. If Full Access / excess permissions, blocks save unless explicit `consent_full_access` is checked.
/// 4. Encrypts with AES-256-GCM before persisting.
pub async fn opt_in_event_key(
    RequireUser(user): RequireUser,
    State(state): State<AppState>,
    Path(slug): Path<String>,
    Form(form): Form<OptInKeyForm>,
) -> AppResult<Response> {
    let event = load_event_by_slug(&state, &slug).await?;
    if !event.allows_key_opt_in() {
        return Ok(Redirect::to(&format!(
            "/events/{slug}?err={}",
            urlencoding::encode("This event is not currently accepting tracking keys.")
        ))
        .into_response());
    }
    if form.accept_tos.is_none() {
        return Ok(Redirect::to(&format!(
            "/events/{slug}?err={}",
            urlencoding::encode("You must acknowledge the Torn API Terms of Service disclosure before opting in.")
        ))
        .into_response());
    }

    let api_key = Zeroizing::new(form.api_key.trim().to_string());
    if api_key.len() != 16 || !api_key.chars().all(|c| c.is_ascii_alphanumeric()) {
        return Ok(Redirect::to(&format!(
            "/events/{slug}?err={}",
            urlencoding::encode("Invalid API key format: expected a 16-character Torn API key.")
        ))
        .into_response());
    }

    let info = match state.torn.key_info(&api_key).await {
        Ok(i) => i,
        Err(e) => {
            return Ok(Redirect::to(&format!(
                "/events/{slug}?err={}",
                urlencoding::encode(&format!("Torn rejected that key: {e}"))
            ))
            .into_response());
        }
    };

    if let Some(owner_id) = info.user_id
        && owner_id != user.torn_id
    {
        return Ok(Redirect::to(&format!(
            "/events/{slug}?err={}",
            urlencoding::encode("That API key belongs to a different Torn account. You may only submit your own key.")
        ))
        .into_response());
    }

    let full_consented = match evaluate_tracking_key(&info) {
        TrackingKeyCheck::OkLeastPrivilege => false,
        TrackingKeyCheck::InsufficientPermissions { reason } => {
            return Ok(Redirect::to(&format!(
                "/events/{slug}?err={}",
                urlencoding::encode(&reason)
            ))
            .into_response());
        }
        TrackingKeyCheck::NeedsFullAccessConsent { reason } => {
            if form.consent_full_access.is_none() {
                return Ok(Redirect::to(&format!(
                    "/events/{slug}?err={}",
                    urlencoding::encode(&reason)
                ))
                .into_response());
            }
            true
        }
    };

    let encrypted = state
        .cipher
        .encrypt(&api_key)
        .map_err(AppError::Internal)?;
    let last4 = key_last4(&api_key);
    let selections_json = serde_json::json!({
        "user": info.user_selections,
        "faction": info.faction_selections,
        "torn": info.torn_selections
    })
    .to_string();
    let now = chrono::Utc::now().timestamp();
    let initial_cursor = event.starts_at.unwrap_or(event.created_at);

    sqlx::query(
        r#"INSERT INTO event_api_keys
           (event_id, torn_id, encrypted_key, key_last4, access_type, selections_json,
            full_access_consented, tos_accepted_at, status, cursor_timestamp, created_at)
           VALUES (?, ?, ?, ?, ?, ?, ?, ?, 'active', ?, ?)
           ON CONFLICT(event_id, torn_id) DO UPDATE SET
             encrypted_key = excluded.encrypted_key,
             key_last4 = excluded.key_last4,
             access_type = excluded.access_type,
             selections_json = excluded.selections_json,
             full_access_consented = excluded.full_access_consented,
             tos_accepted_at = excluded.tos_accepted_at,
             status = 'active',
             last_error_code = NULL,
             last_error_msg = ''"#,
    )
    .bind(event.id)
    .bind(user.torn_id)
    .bind(&encrypted)
    .bind(&last4)
    .bind(&info.access_type)
    .bind(&selections_json)
    .bind(i64::from(full_consented))
    .bind(now)
    .bind(initial_cursor)
    .bind(now)
    .execute(&state.pool)
    .await?;

    let _ = record_audit(
        &state.pool,
        Some(event.id),
        user.torn_id,
        &user.name,
        "privacy",
        "player_key_opt_in",
        &format!("{} opted in ({} key ...{})", user.name, info.access_type, last4),
        serde_json::json!({ "access_type": info.access_type, "full_consented": full_consented }),
    )
    .await;

    Ok(Redirect::to(&format!(
        "/events/{slug}?msg={}",
        urlencoding::encode("Tracking key encrypted and enabled for this event!")
    ))
    .into_response())
}

pub async fn revoke_event_key(
    RequireUser(user): RequireUser,
    State(state): State<AppState>,
    Path(slug): Path<String>,
) -> AppResult<Response> {
    let event = load_event_by_slug(&state, &slug).await?;
    sqlx::query("DELETE FROM event_api_keys WHERE event_id = ? AND torn_id = ?")
        .bind(event.id)
        .bind(user.torn_id)
        .execute(&state.pool)
        .await?;

    let _ = record_audit(
        &state.pool,
        Some(event.id),
        user.torn_id,
        &user.name,
        "privacy",
        "player_key_revoked",
        &format!("{} revoked and purged their event API key", user.name),
        serde_json::json!({}),
    )
    .await;

    Ok(Redirect::to(&format!(
        "/events/{slug}?msg={}",
        urlencoding::encode("Your API key for this event has been permanently purged.")
    ))
    .into_response())
}

#[derive(Deserialize)]
pub struct TriggerSyncForm {
    pub scope: String, // "self" | "team" | "all"
}

#[derive(Template)]
#[template(path = "partials/sync_status.html")]
struct SyncStatusTemplate {
    job: SyncJobStatus,
}

/// Triggers Player ("Sync My Logs"), Captain/Officer ("Sync My Team"), or Events Team/Admin ("Sync Everybody")
/// and returns an HTMX live-progress bar partial that polls every 1s until done!
pub async fn trigger_sync(
    RequireUser(user): RequireUser,
    State(state): State<AppState>,
    Path(slug): Path<String>,
    Form(form): Form<TriggerSyncForm>,
) -> AppResult<Response> {
    let event = load_event_by_slug(&state, &slug).await?;
    if !event.allows_sync() {
        return Err(AppError::BadRequest(
            "Syncing is only available while an event is Live or in Audit Freeze.".into(),
        ));
    }

    let (only_team, only_user) = match form.scope.as_str() {
        "self" => (None, Some(user.torn_id)),
        "team" => {
            let m: Option<TeamMember> = sqlx::query_as(
                "SELECT * FROM team_members WHERE event_id = ? AND torn_id = ?",
            )
            .bind(event.id)
            .bind(user.torn_id)
            .fetch_optional(&state.pool)
            .await?;
            match m {
                Some(mem) if mem.can_command_team() || user.is_events_team() => (Some(mem.team_id), None),
                _ => {
                    return Err(AppError::Forbidden(
                        "Only Team Captains, Officers, or Events Team can sync the whole team.".into(),
                    ));
                }
            }
        }
        "all" => {
            if !user.is_events_team() {
                return Err(AppError::Forbidden(
                    "Only Admins and Events Team can sync everybody.".into(),
                ));
            }
            (None, None)
        }
        _ => return Err(AppError::BadRequest("Unknown sync scope".into())),
    };

    let job = state
        .sync
        .start_sync_job(event.id, only_team, only_user, user.name.clone(), true)
        .await
        .map_err(AppError::Internal)?;

    render_template(SyncStatusTemplate { job })
}

pub async fn sync_job_partial(
    RequireUser(_user): RequireUser,
    State(state): State<AppState>,
    Path(job_id): Path<String>,
) -> AppResult<Response> {
    let job = state
        .sync
        .get_job(&job_id)
        .await
        .ok_or_else(|| AppError::NotFound("Sync job expired or not found".into()))?;

    let mut resp = render_template(SyncStatusTemplate { job: job.clone() })?;
    if !job.is_running() {
        resp.headers_mut().insert(
            axum::http::header::HeaderName::from_static("hx-trigger"),
            axum::http::HeaderValue::from_static("boardRefresh"),
        );
    }
    Ok(resp)
}

// =========================================================================
// Battleship Fleet Setup & Firing
// =========================================================================

#[derive(Template)]
#[template(path = "event_ship_setup.html")]
struct ShipSetupTemplate {
    app_name: String,
    user: User,
    event: Event,
    team: Team,
    grid_size: i64,
    fleet_specs: Vec<(usize, String, i64)>,
    existing_ships_json: String,
    locked: bool,
    flash_msg: Option<String>,
    flash_err: Option<String>,
}

pub async fn ship_setup_page(
    RequireUser(user): RequireUser,
    State(state): State<AppState>,
    Path(slug): Path<String>,
    Query(q): Query<BoardQuery>,
) -> AppResult<Response> {
    let event = load_event_by_slug(&state, &slug).await?;
    if !event.is_battleship() {
        return Err(AppError::BadRequest("This event is not a Battleship event.".into()));
    }

    let team = resolve_commandable_team(&state, &event, &user, q.team_id).await?;
    let existing: Vec<BattleshipShip> = sqlx::query_as(
        "SELECT * FROM battleship_ships WHERE event_id = ? AND team_id = ? ORDER BY ship_index ASC",
    )
    .bind(event.id)
    .bind(team.id)
    .fetch_all(&state.pool)
    .await?;

    let fleet_lengths = event.fleet_lengths();
    let fleet_specs: Vec<(usize, String, i64)> = fleet_lengths
        .iter()
        .enumerate()
        .map(|(i, &l)| (i, default_ship_name(i, l), l))
        .collect();

    let locked = !matches!(event.status.as_str(), "draft" | "setup") && !user.is_events_team();

    render_template(ShipSetupTemplate {
        app_name: state.cfg.branding.app_name.clone(),
        user,
        event: event.clone(),
        team,
        grid_size: event.battleship_grid_size.max(5),
        fleet_specs,
        existing_ships_json: serde_json::to_string(&existing).unwrap_or_else(|_| "[]".into()),
        locked,
        flash_msg: q.msg,
        flash_err: q.err,
    })
}

async fn resolve_commandable_team(
    state: &AppState,
    event: &Event,
    user: &User,
    team_id: Option<i64>,
) -> AppResult<Team> {
    if let Some(tid) = team_id
        && user.is_events_team()
    {
        return sqlx::query_as::<_, Team>("SELECT * FROM teams WHERE id = ? AND event_id = ?")
            .bind(tid)
            .bind(event.id)
            .fetch_optional(&state.pool)
            .await?
            .ok_or_else(|| AppError::NotFound("Team not found".into()));
    }

    let m: Option<TeamMember> = sqlx::query_as(
        "SELECT * FROM team_members WHERE event_id = ? AND torn_id = ?",
    )
    .bind(event.id)
    .bind(user.torn_id)
    .fetch_optional(&state.pool)
    .await?;

    match m {
        Some(mem) if mem.can_command_team() || user.is_events_team() => {
            sqlx::query_as::<_, Team>("SELECT * FROM teams WHERE id = ?")
                .bind(mem.team_id)
                .fetch_one(&state.pool)
                .await
                .map_err(AppError::Db)
        }
        _ => Err(AppError::Forbidden(
            "Only Team Captains, Officers, or Events Team can manage Battleship fleet placement.".into(),
        )),
    }
}

#[derive(Deserialize)]
pub struct SaveShipsForm {
    pub team_id: i64,
    pub placements_json: String,
}

#[derive(Deserialize)]
struct RawShipPlacement {
    row_idx: i64,
    col_idx: i64,
    orientation: String,
}

pub async fn save_ship_placement(
    RequireUser(user): RequireUser,
    State(state): State<AppState>,
    Path(slug): Path<String>,
    Form(form): Form<SaveShipsForm>,
) -> AppResult<Response> {
    let event = load_event_by_slug(&state, &slug).await?;
    if !matches!(event.status.as_str(), "draft" | "setup") && !user.is_events_team() {
        return Err(AppError::Forbidden(
            "Ships are locked once the Battleship event goes Live.".into(),
        ));
    }
    let team = resolve_commandable_team(&state, &event, &user, Some(form.team_id)).await?;
    let raw: Vec<RawShipPlacement> = serde_json::from_str(&form.placements_json)
        .map_err(|e| AppError::BadRequest(format!("Invalid fleet JSON: {e}")))?;

    let lengths = event.fleet_lengths();
    if raw.len() != lengths.len() {
        return Ok(Redirect::to(&format!(
            "/events/{slug}/ships?team_id={}&err={}",
            team.id,
            urlencoding::encode("Please place every ship before saving.")
        ))
        .into_response());
    }

    let placements: Vec<ShipPlacementInput> = raw
        .into_iter()
        .enumerate()
        .map(|(idx, r)| ShipPlacementInput {
            ship_index: idx as i64,
            ship_name: default_ship_name(idx, lengths[idx]),
            length: lengths[idx],
            row_idx: r.row_idx,
            col_idx: r.col_idx,
            orientation: r.orientation.to_uppercase(),
        })
        .collect();

    if let Err(e) = validate_fleet_placement(event.battleship_grid_size, &lengths, &placements) {
        return Ok(Redirect::to(&format!(
            "/events/{slug}/ships?team_id={}&err={}",
            team.id,
            urlencoding::encode(&e.to_string())
        ))
        .into_response());
    }

    persist_team_fleet(&state.pool, event.id, team.id, &placements).await?;
    Ok(Redirect::to(&format!(
        "/events/{slug}/ships?team_id={}&msg={}",
        team.id,
        urlencoding::encode("Fleet placement saved and ready for battle!")
    ))
    .into_response())
}

#[derive(Deserialize)]
pub struct AutoPlaceForm {
    pub team_id: i64,
}

pub async fn auto_place_ships(
    RequireUser(user): RequireUser,
    State(state): State<AppState>,
    Path(slug): Path<String>,
    Form(form): Form<AutoPlaceForm>,
) -> AppResult<Response> {
    let event = load_event_by_slug(&state, &slug).await?;
    if !matches!(event.status.as_str(), "draft" | "setup") && !user.is_events_team() {
        return Err(AppError::Forbidden("Ships are locked once Live.".into()));
    }
    let team = resolve_commandable_team(&state, &event, &user, Some(form.team_id)).await?;
    let lengths = event.fleet_lengths();
    let placements = generate_random_fleet(event.battleship_grid_size, &lengths)
        .map_err(AppError::Internal)?;
    persist_team_fleet(&state.pool, event.id, team.id, &placements).await?;

    Ok(Redirect::to(&format!(
        "/events/{slug}/ships?team_id={}&msg={}",
        team.id,
        urlencoding::encode("Random valid fleet placed! You can adjust it or keep as-is.")
    ))
    .into_response())
}

pub async fn persist_team_fleet(
    pool: &sqlx::SqlitePool,
    event_id: i64,
    team_id: i64,
    placements: &[ShipPlacementInput],
) -> AppResult<()> {
    let mut tx = pool.begin().await?;
    sqlx::query("DELETE FROM battleship_ships WHERE event_id = ? AND team_id = ?")
        .bind(event_id)
        .bind(team_id)
        .execute(&mut *tx)
        .await?;
    for p in placements {
        sqlx::query(
            r#"INSERT INTO battleship_ships
               (event_id, team_id, ship_index, ship_name, length, row_idx, col_idx, orientation)
               VALUES (?, ?, ?, ?, ?, ?, ?, ?)"#,
        )
        .bind(event_id)
        .bind(team_id)
        .bind(p.ship_index)
        .bind(&p.ship_name)
        .bind(p.length)
        .bind(p.row_idx)
        .bind(p.col_idx)
        .bind(&p.orientation)
        .execute(&mut *tx)
        .await?;
    }
    sqlx::query("UPDATE teams SET ships_locked = 1 WHERE id = ?")
        .bind(team_id)
        .execute(&mut *tx)
        .await?;
    tx.commit().await?;
    Ok(())
}

#[derive(Deserialize)]
pub struct FireShotForm {
    pub target_team_id: i64,
    pub row_idx: i64,
    pub col_idx: i64,
}

/// Fires 1 Ammo from the captain/officer's team at `(row_idx, col_idx)` on an enemy team's ocean grid.
/// Atomically decrements ammo and inserts the shot in a transaction to prevent double-spend races.
pub async fn fire_battleship_shot(
    RequireUser(user): RequireUser,
    State(state): State<AppState>,
    Path(slug): Path<String>,
    Form(form): Form<FireShotForm>,
) -> AppResult<Response> {
    let event = load_event_by_slug(&state, &slug).await?;
    if !event.is_battleship() || !event.allows_gameplay_actions() {
        return Err(AppError::BadRequest(
            "Shots can only be fired during a Live Battleship event.".into(),
        ));
    }

    let grid_size = event.battleship_grid_size.max(5);
    if form.row_idx < 0 || form.col_idx < 0 || form.row_idx >= grid_size || form.col_idx >= grid_size {
        return Err(AppError::BadRequest("Target coordinates out of bounds.".into()));
    }

    let mem: TeamMember = sqlx::query_as(
        "SELECT * FROM team_members WHERE event_id = ? AND torn_id = ?",
    )
    .bind(event.id)
    .bind(user.torn_id)
    .fetch_optional(&state.pool)
    .await?
    .ok_or_else(|| AppError::Forbidden("You are not assigned to a team in this event.".into()))?;

    if !mem.can_command_team() {
        return Err(AppError::Forbidden(
            "Only Team Captains and Officers can fire Battleship shots.".into(),
        ));
    }
    if mem.team_id == form.target_team_id {
        return Err(AppError::BadRequest("You cannot fire at your own fleet!".into()));
    }

    let mut tx = state.pool.begin().await?;

    // Atomic ammo spend check
    let updated = sqlx::query(
        "UPDATE teams SET ammo_spent = ammo_spent + 1 WHERE id = ? AND (ammo_earned + ammo_manual_adj - ammo_spent) >= 1",
    )
    .bind(mem.team_id)
    .execute(&mut *tx)
    .await?;

    if updated.rows_affected() == 0 {
        return Ok(Redirect::to(&format!(
            "/events/{slug}?err={}",
            urlencoding::encode("No Ammo available! Complete Task Board goals to earn more shots.")
        ))
        .into_response());
    }

    let target_ships: Vec<BattleshipShip> = sqlx::query_as(
        "SELECT * FROM battleship_ships WHERE event_id = ? AND team_id = ?",
    )
    .bind(event.id)
    .bind(form.target_team_id)
    .fetch_all(&mut *tx)
    .await?;

    let prior_shots: Vec<BattleshipShot> = sqlx::query_as(
        "SELECT * FROM battleship_shots WHERE event_id = ? AND target_team_id = ?",
    )
    .bind(event.id)
    .bind(form.target_team_id)
    .fetch_all(&mut *tx)
    .await?;

    let (is_hit, hit_ship_id, sunk_ship, ship_name) =
        resolve_shot(&target_ships, &prior_shots, form.row_idx, form.col_idx);

    let now = chrono::Utc::now().timestamp();
    let insert_res = sqlx::query(
        r#"INSERT INTO battleship_shots
           (event_id, attacker_team_id, target_team_id, row_idx, col_idx, fired_by_torn_id, is_hit, hit_ship_id, sunk_ship, fired_at)
           VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?)"#,
    )
    .bind(event.id)
    .bind(mem.team_id)
    .bind(form.target_team_id)
    .bind(form.row_idx)
    .bind(form.col_idx)
    .bind(user.torn_id)
    .bind(i64::from(is_hit))
    .bind(hit_ship_id)
    .bind(i64::from(sunk_ship))
    .bind(now)
    .execute(&mut *tx)
    .await;

    if let Err(err) = insert_res {
        // Cell already fired upon — rollback ammo spend cleanly!
        tx.rollback().await?;
        tracing::debug!(error = %err, "Duplicate Battleship cell shot rejected");
        return Ok(Redirect::to(&format!(
            "/events/{slug}?err={}",
            urlencoding::encode("That coordinate has already been fired upon.")
        ))
        .into_response());
    }

    let attacker_name: String = sqlx::query_scalar("SELECT name FROM teams WHERE id = ?")
        .bind(mem.team_id)
        .fetch_one(&mut *tx)
        .await?;
    let target_name: String = sqlx::query_scalar("SELECT name FROM teams WHERE id = ?")
        .bind(form.target_team_id)
        .fetch_one(&mut *tx)
        .await?;

    tx.commit().await?;

    let coord = format!("{}{}", (b'A' + (form.col_idx as u8 % 26)) as char, form.row_idx + 1);
    let outcome = if sunk_ship {
        format!(
            "DIRECT HIT & SUNK! {} sank {}'s {} at {}!",
            attacker_name,
            target_name,
            ship_name.unwrap_or_else(|| "Vessel".into()),
            coord
        )
    } else if is_hit {
        format!("HIT! {} struck {} at {}!", attacker_name, target_name, coord)
    } else {
        format!("SPLASH! {} missed {} at {}.", attacker_name, target_name, coord)
    };

    if is_hit && !event.discord_public_webhook.is_empty() {
        let color = if sunk_ship { 0xef4444 } else { 0xf59e0b };
        state.webhooks.send_embed(
            &event.discord_public_webhook,
            format!("Battleship Salvo — {}", event.title),
            outcome.clone(),
            color,
            &event.slug,
        );
    }

    Ok(Redirect::to(&format!(
        "/events/{slug}?msg={}",
        urlencoding::encode(&outcome)
    ))
    .into_response())
}
