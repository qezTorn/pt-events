use std::collections::{HashMap, HashSet};

use askama::Template;
use axum::{
    Form,
    extract::{Path, Query, State},
    http::header,
    response::{IntoResponse, Redirect, Response},
};
use serde::Deserialize;
use sqlx::FromRow;
use zeroize::Zeroizing;

use crate::db::record_audit;
use crate::domain::{
    models::{Event, PayoutRow, Team, TeamMember, User},
    payouts::{
        TORN_ITEM_SEND_LOG_IDS, export_hq_cash_csv as build_hq_csv, find_matching_item_send_log,
        summarize_accounting,
    },
};
use crate::error::{AppError, AppResult};
use crate::torn::tos::{TosDisclosure, item_verify_custom_key_url, staff_item_verify_tos};
use crate::web::{AppState, auth::RequireEventsTeam, format_cash, render_template};

#[derive(Deserialize, Default)]
pub struct PayoutsQuery {
    pub msg: Option<String>,
    pub err: Option<String>,
    pub faction_id: Option<i64>,
}

#[derive(FromRow)]
struct ItemOption {
    id: i64,
    name: String,
}

struct FactionBucketView {
    faction_id: Option<i64>,
    faction_name: String,
    total_cash_fmt: String,
    unclaimed_cash_fmt: String,
    claimed_cash_fmt: String,
    paid_cash_fmt: String,
    row_count: usize,
}

struct PayoutDisplay {
    row: PayoutRow,
    amount_display: String,
    claimed_by_name: String,
    paid_by_name: String,
    can_claim: bool,
    can_pay: bool,
    can_unclaim: bool,
    can_cancel: bool,
}

#[derive(Template)]
#[template(path = "event_payouts.html")]
struct PayoutsTemplate {
    app_name: String,
    user: User,
    event: Event,
    teams: Vec<Team>,
    members: Vec<TeamMember>,
    items: Vec<ItemOption>,
    budget_fmt: String,
    awarded_fmt: String,
    remaining_fmt: String,
    over_budget: bool,
    unclaimed_fmt: String,
    claimed_fmt: String,
    paid_fmt: String,
    total_item_rows: usize,
    verified_item_rows: usize,
    faction_buckets: Vec<FactionBucketView>,
    payouts: Vec<PayoutDisplay>,
    verify_key_url: String,
    verify_tos: TosDisclosure,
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

pub async fn payouts_page(
    RequireEventsTeam(user): RequireEventsTeam,
    State(state): State<AppState>,
    Path(slug): Path<String>,
    Query(q): Query<PayoutsQuery>,
) -> AppResult<Response> {
    let event = load_event(&state, &slug).await?;
    let teams: Vec<Team> =
        sqlx::query_as("SELECT * FROM teams WHERE event_id = ? ORDER BY name ASC")
            .bind(event.id)
            .fetch_all(&state.pool)
            .await?;

    let members: Vec<TeamMember> = sqlx::query_as(
        "SELECT * FROM team_members WHERE event_id = ? ORDER BY player_name ASC",
    )
    .bind(event.id)
    .fetch_all(&state.pool)
    .await?;

    let items: Vec<ItemOption> =
        sqlx::query_as("SELECT id, name FROM torn_items ORDER BY name ASC")
            .fetch_all(&state.pool)
            .await?;

    let raw_payouts: Vec<PayoutRow> = sqlx::query_as(
        r#"SELECT * FROM payouts
           WHERE event_id = ?
           ORDER BY CASE status WHEN 'unclaimed' THEN 0 WHEN 'claimed' THEN 1 WHEN 'paid' THEN 2 WHEN 'verified' THEN 3 ELSE 4 END,
                    recipient_faction_name ASC, recipient_name ASC"#,
    )
    .bind(event.id)
    .fetch_all(&state.pool)
    .await?;

    let staff_names: HashMap<i64, String> =
        sqlx::query_as::<_, (i64, String)>("SELECT torn_id, name FROM users")
            .fetch_all(&state.pool)
            .await?
            .into_iter()
            .collect();

    let acc = summarize_accounting(event.budget_cash, &raw_payouts);
    let faction_buckets: Vec<FactionBucketView> = acc
        .faction_cash_buckets
        .into_iter()
        .map(|b| FactionBucketView {
            faction_id: b.faction_id,
            faction_name: b.faction_name,
            total_cash_fmt: format_cash(b.total_cash),
            unclaimed_cash_fmt: format_cash(b.unclaimed_cash),
            claimed_cash_fmt: format_cash(b.claimed_cash),
            paid_cash_fmt: format_cash(b.paid_cash),
            row_count: b.rows.len(),
        })
        .collect();

    let payouts: Vec<PayoutDisplay> = raw_payouts
        .into_iter()
        .filter(|p| q.faction_id.is_none() || p.recipient_faction_id == q.faction_id)
        .map(|row| {
            let amount_display = match row.asset_type.as_str() {
                "cash" => format_cash(row.cash_amount),
                "item" => format!("{}× {} (#{})", row.item_qty, row.item_name, row.item_id.unwrap_or(0)),
                _ => row.custom_label.clone(),
            };
            let claimed_by_name = row
                .claimed_by_torn_id
                .map(|id| staff_names.get(&id).cloned().unwrap_or_else(|| format!("#{id}")))
                .unwrap_or_else(|| "-".into());
            let paid_by_name = row
                .paid_by_torn_id
                .map(|id| staff_names.get(&id).cloned().unwrap_or_else(|| format!("#{id}")))
                .unwrap_or_else(|| "-".into());

            let is_mine = row.claimed_by_torn_id == Some(user.torn_id);
            let can_claim = row.status == "unclaimed";
            let can_pay = row.status == "claimed" && (is_mine || user.is_admin());
            let can_unclaim = row.status == "claimed" && (is_mine || user.is_admin());
            let can_cancel = matches!(row.status.as_str(), "unclaimed" | "claimed");

            PayoutDisplay {
                row,
                amount_display,
                claimed_by_name,
                paid_by_name,
                can_claim,
                can_pay,
                can_unclaim,
                can_cancel,
            }
        })
        .collect();

    render_template(PayoutsTemplate {
        app_name: state.cfg.branding.app_name.clone(),
        user,
        event,
        teams,
        members,
        items,
        budget_fmt: format_cash(acc.budget_cash),
        awarded_fmt: format_cash(acc.total_awarded_cash),
        remaining_fmt: format_cash(acc.remaining_budget_cash),
        over_budget: acc.remaining_budget_cash < 0,
        unclaimed_fmt: format_cash(acc.unclaimed_cash),
        claimed_fmt: format_cash(acc.claimed_cash),
        paid_fmt: format_cash(acc.paid_cash),
        total_item_rows: acc.total_item_rows,
        verified_item_rows: acc.verified_item_rows,
        faction_buckets,
        payouts,
        verify_key_url: item_verify_custom_key_url(&state.cfg.branding.app_name),
        verify_tos: staff_item_verify_tos(),
        flash_msg: q.msg,
        flash_err: q.err,
    })
}

#[derive(Deserialize)]
pub struct CreatePayoutForm {
    pub scope: String,      // "individual" | "team_split"
    pub asset_type: String, // "cash" | "item" | "custom"
    #[serde(default)]
    pub recipient_torn_id: String,
    #[serde(default)]
    pub team_id: String,
    #[serde(default)]
    pub cash_amount: i64,
    #[serde(default)]
    pub item_id: String,
    #[serde(default)]
    pub item_qty: i64,
    #[serde(default)]
    pub custom_label: String,
    #[serde(default)]
    pub reason: String,
}

pub async fn create_payout(
    RequireEventsTeam(user): RequireEventsTeam,
    State(state): State<AppState>,
    Path(slug): Path<String>,
    Form(form): Form<CreatePayoutForm>,
) -> AppResult<Response> {
    let event = load_event(&state, &slug).await?;
    let asset_type = match form.asset_type.as_str() {
        "cash" | "item" | "custom" => form.asset_type.as_str(),
        _ => return Err(AppError::BadRequest("Invalid prize asset type".into())),
    };

    let item_id: Option<i64> = form.item_id.trim().parse().ok();
    let item_name = if let Some(iid) = item_id {
        sqlx::query_scalar("SELECT name FROM torn_items WHERE id = ?")
            .bind(iid)
            .fetch_optional(&state.pool)
            .await?
            .unwrap_or_else(|| format!("Item #{iid}"))
    } else {
        String::new()
    };

    let now = chrono::Utc::now().timestamp();
    let mut created_rows = 0usize;

    if form.scope == "team_split" {
        let team_id: i64 = form
            .team_id
            .trim()
            .parse()
            .map_err(|_| AppError::BadRequest("Please select a team to split among.".into()))?;
        let members: Vec<TeamMember> = sqlx::query_as(
            "SELECT * FROM team_members WHERE event_id = ? AND team_id = ? ORDER BY player_name ASC",
        )
        .bind(event.id)
        .bind(team_id)
        .fetch_all(&state.pool)
        .await?;

        if members.is_empty() {
            return Ok(Redirect::to(&format!(
                "/events/{slug}/payouts?err={}",
                urlencoding::encode("Selected team has no members to split prizes across.")
            ))
            .into_response());
        }

        let n = members.len() as i64;
        let per_cash = if asset_type == "cash" { form.cash_amount / n } else { 0 };
        let per_qty = if asset_type == "item" { (form.item_qty / n).max(1) } else { 0 };

        for m in members {
            sqlx::query(
                r#"INSERT INTO payouts
                   (event_id, team_id, recipient_torn_id, recipient_name, recipient_faction_id, recipient_faction_name,
                    asset_type, cash_amount, item_id, item_name, item_qty, custom_label, reason, status,
                    created_by_torn_id, created_at, updated_at)
                   VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, 'unclaimed', ?, ?, ?)"#,
            )
            .bind(event.id)
            .bind(team_id)
            .bind(m.torn_id)
            .bind(&m.player_name)
            .bind(m.payout_faction_id)
            .bind(&m.payout_faction_name)
            .bind(asset_type)
            .bind(per_cash)
            .bind(item_id)
            .bind(&item_name)
            .bind(per_qty)
            .bind(form.custom_label.trim())
            .bind(form.reason.trim())
            .bind(user.torn_id)
            .bind(now)
            .bind(now)
            .execute(&state.pool)
            .await?;
            created_rows += 1;
        }
    } else {
        let torn_id: i64 = form
            .recipient_torn_id
            .trim()
            .parse()
            .map_err(|_| AppError::BadRequest("Please select or enter a recipient Torn ID.".into()))?;

        let mem: Option<TeamMember> = sqlx::query_as(
            "SELECT * FROM team_members WHERE event_id = ? AND torn_id = ?",
        )
        .bind(event.id)
        .bind(torn_id)
        .fetch_optional(&state.pool)
        .await?;

        let (rname, tid, rfid, rfname) = if let Some(m) = mem {
            (m.player_name, Some(m.team_id), m.payout_faction_id, m.payout_faction_name)
        } else {
            let u: Option<(String, Option<i64>, String)> =
                sqlx::query_as("SELECT name, faction_id, faction_name FROM users WHERE torn_id = ?")
                    .bind(torn_id)
                    .fetch_optional(&state.pool)
                    .await?;
            match u {
                Some((n, fid, fname)) => (n, None, fid, fname),
                None => (format!("Player [{torn_id}]"), None, None, String::new()),
            }
        };

        sqlx::query(
            r#"INSERT INTO payouts
               (event_id, team_id, recipient_torn_id, recipient_name, recipient_faction_id, recipient_faction_name,
                asset_type, cash_amount, item_id, item_name, item_qty, custom_label, reason, status,
                created_by_torn_id, created_at, updated_at)
               VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, 'unclaimed', ?, ?, ?)"#,
        )
        .bind(event.id)
        .bind(tid)
        .bind(torn_id)
        .bind(&rname)
        .bind(rfid)
        .bind(&rfname)
        .bind(asset_type)
        .bind(if asset_type == "cash" { form.cash_amount.max(0) } else { 0 })
        .bind(item_id)
        .bind(&item_name)
        .bind(if asset_type == "item" { form.item_qty.max(1) } else { 0 })
        .bind(form.custom_label.trim())
        .bind(form.reason.trim())
        .bind(user.torn_id)
        .bind(now)
        .bind(now)
        .execute(&state.pool)
        .await?;
        created_rows = 1;
    }

    let _ = record_audit(
        &state.pool,
        Some(event.id),
        user.torn_id,
        &user.name,
        "payout",
        "payout_allocated",
        &format!("Allocated {created_rows} {asset_type} payout row(s): {}", form.reason.trim()),
        serde_json::json!({
            "scope": form.scope,
            "asset_type": asset_type,
            "cash_amount": form.cash_amount,
            "item_id": item_id,
            "item_qty": form.item_qty,
            "rows": created_rows
        }),
    )
    .await;

    Ok(Redirect::to(&format!(
        "/events/{slug}/payouts?msg={}",
        urlencoding::encode(&format!("Added {created_rows} payout entry(s) to the ledger."))
    ))
    .into_response())
}

#[derive(Deserialize)]
pub struct PayoutActionForm {
    pub action: String, // "claim" | "unclaim" | "mark_paid_hq" | "mark_paid_manual" | "cancel"
    #[serde(default)]
    pub payment_ref: String,
}

/// Atomic multi-staff Claim / Pay / Unclaim / Cancel state transitions preventing double-payments!
pub async fn payout_action(
    RequireEventsTeam(user): RequireEventsTeam,
    State(state): State<AppState>,
    Path((slug, payout_id)): Path<(String, i64)>,
    Form(form): Form<PayoutActionForm>,
) -> AppResult<Response> {
    let event = load_event(&state, &slug).await?;
    let now = chrono::Utc::now().timestamp();

    let (affected, action_label) = match form.action.as_str() {
        "claim" => {
            let res = sqlx::query(
                r#"UPDATE payouts
                   SET status = 'claimed', claimed_by_torn_id = ?, claimed_at = ?, updated_at = ?
                   WHERE id = ? AND event_id = ? AND status = 'unclaimed'"#,
            )
            .bind(user.torn_id)
            .bind(now)
            .bind(now)
            .bind(payout_id)
            .bind(event.id)
            .execute(&state.pool)
            .await?;
            (res.rows_affected(), "payout_claimed")
        }
        "unclaim" => {
            let res = if user.is_admin() {
                sqlx::query(
                    r#"UPDATE payouts
                       SET status = 'unclaimed', claimed_by_torn_id = NULL, claimed_at = NULL, updated_at = ?
                       WHERE id = ? AND event_id = ? AND status = 'claimed'"#,
                )
                .bind(now)
                .bind(payout_id)
                .bind(event.id)
                .execute(&state.pool)
                .await?
            } else {
                sqlx::query(
                    r#"UPDATE payouts
                       SET status = 'unclaimed', claimed_by_torn_id = NULL, claimed_at = NULL, updated_at = ?
                       WHERE id = ? AND event_id = ? AND status = 'claimed' AND claimed_by_torn_id = ?"#,
                )
                .bind(now)
                .bind(payout_id)
                .bind(event.id)
                .bind(user.torn_id)
                .execute(&state.pool)
                .await?
            };
            (res.rows_affected(), "payout_unclaimed")
        }
        "mark_paid_hq" | "mark_paid_manual" => {
            let method = if form.action == "mark_paid_hq" { "hq_vault" } else { "manual" };
            let res = if user.is_admin() {
                sqlx::query(
                    r#"UPDATE payouts
                       SET status = 'paid', paid_by_torn_id = ?, paid_at = ?, payment_method = ?, payment_ref = ?, updated_at = ?
                       WHERE id = ? AND event_id = ? AND status = 'claimed'"#,
                )
                .bind(user.torn_id)
                .bind(now)
                .bind(method)
                .bind(form.payment_ref.trim())
                .bind(now)
                .bind(payout_id)
                .bind(event.id)
                .execute(&state.pool)
                .await?
            } else {
                sqlx::query(
                    r#"UPDATE payouts
                       SET status = 'paid', paid_by_torn_id = ?, paid_at = ?, payment_method = ?, payment_ref = ?, updated_at = ?
                       WHERE id = ? AND event_id = ? AND status = 'claimed' AND claimed_by_torn_id = ?"#,
                )
                .bind(user.torn_id)
                .bind(now)
                .bind(method)
                .bind(form.payment_ref.trim())
                .bind(now)
                .bind(payout_id)
                .bind(event.id)
                .bind(user.torn_id)
                .execute(&state.pool)
                .await?
            };
            (res.rows_affected(), "payout_marked_paid")
        }
        "cancel" => {
            let res = sqlx::query(
                r#"UPDATE payouts
                   SET status = 'cancelled', updated_at = ?
                   WHERE id = ? AND event_id = ? AND status IN ('unclaimed', 'claimed')"#,
            )
            .bind(now)
            .bind(payout_id)
            .bind(event.id)
            .execute(&state.pool)
            .await?;
            (res.rows_affected(), "payout_cancelled")
        }
        _ => return Err(AppError::BadRequest("Unknown payout action".into())),
    };

    if affected == 0 {
        return Ok(Redirect::to(&format!(
            "/events/{slug}/payouts?err={}",
            urlencoding::encode("That payout row was already claimed or modified by another staff member.")
        ))
        .into_response());
    }

    let _ = record_audit(
        &state.pool,
        Some(event.id),
        user.torn_id,
        &user.name,
        "payout",
        action_label,
        &format!("Payout #{payout_id} -> {}", form.action),
        serde_json::json!({ "payout_id": payout_id, "action": form.action, "ref": form.payment_ref.trim() }),
    )
    .await;

    Ok(Redirect::to(&format!("/events/{slug}/payouts?msg=Payout+ledger+updated")).into_response())
}

#[derive(Deserialize)]
pub struct VerifyItemsForm {
    pub staff_api_key: String,
}

/// On-demand Torn item-send verifier:
/// Uses the Events Team member's key strictly for ONE filtered `v2/user/log?log=4102,4103` query
/// and immediately zeroizes/discards it (NEVER stored!).
pub async fn verify_item_payouts(
    RequireEventsTeam(user): RequireEventsTeam,
    State(state): State<AppState>,
    Path(slug): Path<String>,
    Form(form): Form<VerifyItemsForm>,
) -> AppResult<Response> {
    let event = load_event(&state, &slug).await?;
    let key = Zeroizing::new(form.staff_api_key.trim().to_string());
    if key.len() != 16 {
        return Ok(Redirect::to(&format!(
            "/events/{slug}/payouts?err={}",
            urlencoding::encode("Please provide a valid 16-character Custom Torn key with user:log.")
        ))
        .into_response());
    }

    let min_ts = event.starts_at.unwrap_or(event.created_at);
    let page = match state
        .torn
        .user_logs_filtered(&key, user.torn_id, TORN_ITEM_SEND_LOG_IDS, Some(min_ts), None, None)
        .await
    {
        Ok(p) => p,
        Err(e) => {
            return Ok(Redirect::to(&format!(
                "/events/{slug}/payouts?err={}",
                urlencoding::encode(&format!("Failed checking Torn item-send logs: {e}"))
            ))
            .into_response());
        }
    };
    drop(key); // Immediately zeroized and discarded — never stored!

    let pending_items: Vec<PayoutRow> = sqlx::query_as(
        "SELECT * FROM payouts WHERE event_id = ? AND asset_type = 'item' AND status IN ('unclaimed', 'claimed', 'paid')",
    )
    .bind(event.id)
    .fetch_all(&state.pool)
    .await?;

    let existing_refs: Vec<(String,)> = sqlx::query_as(
        "SELECT payment_ref FROM payouts WHERE event_id = ? AND payment_ref != ''",
    )
    .bind(event.id)
    .fetch_all(&state.pool)
    .await?;
    let mut used_refs: HashSet<String> = existing_refs.into_iter().map(|x| x.0).collect();

    let now = chrono::Utc::now().timestamp();
    let mut verified_count = 0usize;

    for row in &pending_items {
        if let Some(log_uuid) = find_matching_item_send_log(row, &page.logs, min_ts, &used_refs) {
            sqlx::query(
                r#"UPDATE payouts
                   SET status = 'verified',
                       claimed_by_torn_id = COALESCE(claimed_by_torn_id, ?),
                       paid_by_torn_id = ?,
                       paid_at = COALESCE(paid_at, ?),
                       payment_method = 'torn_item_send',
                       payment_ref = ?,
                       updated_at = ?
                   WHERE id = ? AND status IN ('unclaimed', 'claimed', 'paid')"#,
            )
            .bind(user.torn_id)
            .bind(user.torn_id)
            .bind(now)
            .bind(&log_uuid)
            .bind(now)
            .bind(row.id)
            .execute(&state.pool)
            .await?;

            used_refs.insert(log_uuid.clone());
            verified_count += 1;

            let _ = record_audit(
                &state.pool,
                Some(event.id),
                user.torn_id,
                &user.name,
                "payout",
                "item_payout_verified",
                &format!("Verified {}× {} to {} via Torn log {}", row.item_qty, row.item_name, row.recipient_name, log_uuid),
                serde_json::json!({ "payout_id": row.id, "torn_log_uuid": log_uuid }),
            )
            .await;
        }
    }

    Ok(Redirect::to(&format!(
        "/events/{slug}/payouts?msg={}",
        urlencoding::encode(&format!(
            "Checked {} Torn item-send log(s); auto-verified {} item payout(s). Your key was discarded immediately.",
            page.logs.len(),
            verified_count
        ))
    ))
    .into_response())
}

pub async fn export_hq_csv(
    RequireEventsTeam(_user): RequireEventsTeam,
    State(state): State<AppState>,
    Path(slug): Path<String>,
    Query(q): Query<PayoutsQuery>,
) -> AppResult<Response> {
    let event = load_event(&state, &slug).await?;
    let payouts: Vec<PayoutRow> =
        sqlx::query_as("SELECT * FROM payouts WHERE event_id = ? ORDER BY recipient_faction_id ASC, recipient_name ASC")
            .bind(event.id)
            .fetch_all(&state.pool)
            .await?;

    let csv = build_hq_csv(&payouts, q.faction_id);
    let fname = match q.faction_id {
        Some(fid) => format!("{}-hq-faction-{}.csv", event.slug, fid),
        None => format!("{}-hq-all-factions.csv", event.slug),
    };

    Ok((
        [
            (header::CONTENT_TYPE, "text/csv; charset=utf-8".to_string()),
            (
                header::CONTENT_DISPOSITION,
                format!("attachment; filename=\"{fname}\""),
            ),
        ],
        csv,
    )
        .into_response())
}
