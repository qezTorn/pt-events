use askama::Template;
use axum::{
    Form,
    extract::{Multipart, Path, Query, State},
    response::{IntoResponse, Redirect, Response},
};
use serde::Deserialize;
use uuid::Uuid;

use crate::db::record_audit;
use crate::domain::models::{
    AuditLogRow, Event, EventTile, ProofSubmissionView, Team, TeamMember, User,
};
use crate::error::{AppError, AppResult};
use crate::sync::recompute_team_tile_state;
use crate::web::{
    AppState,
    auth::{RequireEventsTeam, RequireUser},
    format_ts_utc, render_template, sniff_image_extension,
};

#[derive(Deserialize, Default)]
pub struct ProofsQuery {
    pub msg: Option<String>,
    pub err: Option<String>,
    pub category: Option<String>,
}

struct ProofDisplay {
    p: ProofSubmissionView,
    created_str: String,
}

#[derive(Template)]
#[template(path = "event_proofs.html")]
struct ProofsTemplate {
    app_name: String,
    user: User,
    event: Event,
    my_membership: Option<TeamMember>,
    tiles: Vec<EventTile>,
    teams: Vec<Team>,
    proofs: Vec<ProofDisplay>,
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

pub async fn proofs_page(
    RequireUser(user): RequireUser,
    State(state): State<AppState>,
    Path(slug): Path<String>,
    Query(q): Query<ProofsQuery>,
) -> AppResult<Response> {
    let event = load_event(&state, &slug).await?;
    let my_membership: Option<TeamMember> = sqlx::query_as(
        "SELECT * FROM team_members WHERE event_id = ? AND torn_id = ?",
    )
    .bind(event.id)
    .bind(user.torn_id)
    .fetch_optional(&state.pool)
    .await?;

    let tiles: Vec<EventTile> = sqlx::query_as(
        "SELECT * FROM event_tiles WHERE event_id = ? ORDER BY row_idx ASC, col_idx ASC",
    )
    .bind(event.id)
    .fetch_all(&state.pool)
    .await?;

    let teams: Vec<Team> =
        sqlx::query_as("SELECT * FROM teams WHERE event_id = ? ORDER BY name ASC")
            .bind(event.id)
            .fetch_all(&state.pool)
            .await?;

    let raw_proofs: Vec<ProofSubmissionView> = if user.is_events_team() {
        sqlx::query_as(
            r#"SELECT ps.id, ps.event_id, ps.tile_id, et.title AS tile_title, ps.team_id,
                      t.name AS team_name, ps.submitted_by_torn_id,
                      COALESCE(u.name, 'Player #' || ps.submitted_by_torn_id) AS submitted_by_name,
                      ps.subgoal_idx, ps.claimed_delta, ps.note, ps.external_url, ps.image_filename,
                      ps.status, ps.reviewed_by_torn_id, ps.review_note, ps.created_at
               FROM proof_submissions ps
               JOIN event_tiles et ON et.id = ps.tile_id
               JOIN teams t ON t.id = ps.team_id
               LEFT JOIN users u ON u.torn_id = ps.submitted_by_torn_id
               WHERE ps.event_id = ?
               ORDER BY CASE ps.status WHEN 'pending' THEN 0 ELSE 1 END, ps.created_at DESC"#,
        )
        .bind(event.id)
        .fetch_all(&state.pool)
        .await?
    } else if let Some(ref mem) = my_membership {
        sqlx::query_as(
            r#"SELECT ps.id, ps.event_id, ps.tile_id, et.title AS tile_title, ps.team_id,
                      t.name AS team_name, ps.submitted_by_torn_id,
                      COALESCE(u.name, 'Player #' || ps.submitted_by_torn_id) AS submitted_by_name,
                      ps.subgoal_idx, ps.claimed_delta, ps.note, ps.external_url, ps.image_filename,
                      ps.status, ps.reviewed_by_torn_id, ps.review_note, ps.created_at
               FROM proof_submissions ps
               JOIN event_tiles et ON et.id = ps.tile_id
               JOIN teams t ON t.id = ps.team_id
               LEFT JOIN users u ON u.torn_id = ps.submitted_by_torn_id
               WHERE ps.event_id = ? AND ps.team_id = ?
               ORDER BY ps.created_at DESC"#,
        )
        .bind(event.id)
        .bind(mem.team_id)
        .fetch_all(&state.pool)
        .await?
    } else {
        Vec::new()
    };

    let proofs = raw_proofs
        .into_iter()
        .map(|p| {
            let created_str = format_ts_utc(Some(p.created_at));
            ProofDisplay { p, created_str }
        })
        .collect();

    render_template(ProofsTemplate {
        app_name: state.cfg.branding.app_name.clone(),
        user,
        event,
        my_membership,
        tiles,
        teams,
        proofs,
        flash_msg: q.msg,
        flash_err: q.err,
    })
}

/// Handles multipart proof submission: validates PNG/JPG/WebP magic bytes & size cap,
/// saves locally in `uploads_dir`, and pings optional Discord Staff Webhook!
pub async fn submit_proof(
    RequireUser(user): RequireUser,
    State(state): State<AppState>,
    Path(slug): Path<String>,
    mut multipart: Multipart,
) -> AppResult<Response> {
    let event = load_event(&state, &slug).await?;
    if !matches!(event.status.as_str(), "live" | "audit_freeze") {
        return Err(AppError::BadRequest(
            "Proof submissions are only open while the event is Live or in Audit Freeze.".into(),
        ));
    }

    let mem: TeamMember = sqlx::query_as(
        "SELECT * FROM team_members WHERE event_id = ? AND torn_id = ?",
    )
    .bind(event.id)
    .bind(user.torn_id)
    .fetch_optional(&state.pool)
    .await?
    .ok_or_else(|| AppError::Forbidden("You must be on a team to submit proof.".into()))?;

    let mut tile_id: Option<i64> = None;
    let mut subgoal_idx: i64 = 0;
    let mut claimed_delta: f64 = 1.0;
    let mut note = String::new();
    let mut external_url = String::new();
    let mut image_filename: Option<String> = None;

    while let Some(field) = multipart
        .next_field()
        .await
        .map_err(|e| AppError::BadRequest(format!("Multipart error: {e}")))?
    {
        let name = field.name().unwrap_or("").to_string();
        match name.as_str() {
            "tile_id" => {
                if let Ok(t) = field.text().await {
                    tile_id = t.trim().parse().ok();
                }
            }
            "subgoal_idx" => {
                if let Ok(t) = field.text().await {
                    subgoal_idx = t.trim().parse().unwrap_or(0).max(0);
                }
            }
            "claimed_delta" => {
                if let Ok(t) = field.text().await {
                    claimed_delta = t.trim().parse::<f64>().unwrap_or(1.0).max(0.01);
                }
            }
            "note" => {
                if let Ok(t) = field.text().await {
                    note = t.trim().chars().take(1000).collect();
                }
            }
            "external_url" => {
                if let Ok(t) = field.text().await {
                    let trimmed = t.trim();
                    if trimmed.is_empty()
                        || trimmed.starts_with("https://")
                        || trimmed.starts_with("http://")
                    {
                        external_url = trimmed.chars().take(500).collect();
                    }
                }
            }
            "proof_image" => {
                let data = field
                    .bytes()
                    .await
                    .map_err(|e| AppError::BadRequest(format!("Failed reading upload: {e}")))?;
                if !data.is_empty() {
                    if data.len() > state.cfg.server.max_upload_bytes {
                        return Ok(Redirect::to(&format!(
                            "/events/{slug}/proofs?err={}",
                            urlencoding::encode("Image exceeds the maximum upload size limit.")
                        ))
                        .into_response());
                    }
                    let Some(ext) = sniff_image_extension(&data) else {
                        return Ok(Redirect::to(&format!(
                            "/events/{slug}/proofs?err={}",
                            urlencoding::encode("Only valid PNG, JPEG, or WebP images are accepted.")
                        ))
                        .into_response());
                    };
                    let fname = format!("{}.{ext}", Uuid::new_v4());
                    let path = state.cfg.server.uploads_dir.join(&fname);
                    tokio::fs::write(&path, &data)
                        .await
                        .map_err(|e| AppError::Internal(e.into()))?;
                    image_filename = Some(fname);
                }
            }
            _ => {}
        }
    }

    let Some(tid) = tile_id else {
        return Err(AppError::BadRequest("Please select a tile.".into()));
    };

    let tile_title: String =
        sqlx::query_scalar("SELECT title FROM event_tiles WHERE id = ? AND event_id = ?")
            .bind(tid)
            .bind(event.id)
            .fetch_optional(&state.pool)
            .await?
            .ok_or_else(|| AppError::BadRequest("Selected tile does not belong to this event.".into()))?;

    let now = chrono::Utc::now().timestamp();
    sqlx::query(
        r#"INSERT INTO proof_submissions
           (event_id, tile_id, team_id, submitted_by_torn_id, subgoal_idx, claimed_delta,
            note, external_url, image_filename, status, created_at)
           VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, 'pending', ?)"#,
    )
    .bind(event.id)
    .bind(tid)
    .bind(mem.team_id)
    .bind(user.torn_id)
    .bind(subgoal_idx)
    .bind(claimed_delta)
    .bind(&note)
    .bind(&external_url)
    .bind(&image_filename)
    .bind(now)
    .execute(&state.pool)
    .await?;

    if !event.discord_staff_webhook.is_empty() {
        state.webhooks.send_embed(
            &event.discord_staff_webhook,
            format!("New Proof Pending Review — {}", event.title),
            format!(
                "**{}** submitted proof (+{}) for **{}**.",
                user.name, claimed_delta, tile_title
            ),
            0xf59e0b,
            &format!("{}/proofs", event.slug),
        );
    }

    Ok(Redirect::to(&format!(
        "/events/{slug}/proofs?msg={}",
        urlencoding::encode("Proof submitted for Events Team review!")
    ))
    .into_response())
}

#[derive(Deserialize)]
pub struct ReviewProofForm {
    pub decision: String, // "approve" | "reject"
    #[serde(default)]
    pub review_note: String,
    #[serde(default)]
    pub override_delta: String,
}

pub async fn review_proof(
    RequireEventsTeam(user): RequireEventsTeam,
    State(state): State<AppState>,
    Path((slug, proof_id)): Path<(String, i64)>,
    Form(form): Form<ReviewProofForm>,
) -> AppResult<Response> {
    let event = load_event(&state, &slug).await?;

    #[derive(sqlx::FromRow)]
    struct ProofCore {
        tile_id: i64,
        team_id: i64,
        submitted_by_torn_id: i64,
        subgoal_idx: i64,
        claimed_delta: f64,
        status: String,
    }

    let proof: ProofCore = sqlx::query_as(
        "SELECT tile_id, team_id, submitted_by_torn_id, subgoal_idx, claimed_delta, status FROM proof_submissions WHERE id = ? AND event_id = ?",
    )
    .bind(proof_id)
    .bind(event.id)
    .fetch_optional(&state.pool)
    .await?
    .ok_or_else(|| AppError::NotFound("Proof submission not found".into()))?;

    if proof.status != "pending" {
        return Ok(Redirect::to(&format!(
            "/events/{slug}/proofs?err={}",
            urlencoding::encode("This proof has already been reviewed.")
        ))
        .into_response());
    }

    let now = chrono::Utc::now().timestamp();
    if form.decision == "approve" {
        let delta = form
            .override_delta
            .trim()
            .parse::<f64>()
            .ok()
            .filter(|&v| v > 0.0)
            .unwrap_or(proof.claimed_delta);

        sqlx::query(
            "UPDATE proof_submissions SET status = 'approved', reviewed_by_torn_id = ?, review_note = ?, reviewed_at = ? WHERE id = ?",
        )
        .bind(user.torn_id)
        .bind(form.review_note.trim())
        .bind(now)
        .bind(proof_id)
        .execute(&state.pool)
        .await?;

        let submitter_name: String =
            sqlx::query_scalar("SELECT name FROM users WHERE torn_id = ?")
                .bind(proof.submitted_by_torn_id)
                .fetch_optional(&state.pool)
                .await?
                .unwrap_or_else(|| format!("Player #{}", proof.submitted_by_torn_id));

        sqlx::query(
            r#"INSERT OR IGNORE INTO tile_contributions
               (event_id, tile_id, team_id, torn_id, player_name, subgoal_idx, source, source_ref,
                delta_value, summary, occurred_at, created_at)
               VALUES (?, ?, ?, ?, ?, ?, 'manual_proof', ?, ?, ?, ?, ?)"#,
        )
        .bind(event.id)
        .bind(proof.tile_id)
        .bind(proof.team_id)
        .bind(proof.submitted_by_torn_id)
        .bind(&submitter_name)
        .bind(proof.subgoal_idx)
        .bind(format!("proof:{proof_id}"))
        .bind(delta)
        .bind(format!("Approved manual proof #{proof_id} (+{delta})"))
        .bind(now)
        .bind(now)
        .execute(&state.pool)
        .await?;

        recompute_team_tile_state(&state.pool, &state.webhooks, &event, proof.team_id, proof.tile_id)
            .await
            .map_err(AppError::Internal)?;

        let _ = record_audit(
            &state.pool,
            Some(event.id),
            user.torn_id,
            &user.name,
            "proof",
            "proof_approved",
            &format!("Approved proof #{proof_id} (+{delta}) for team #{}", proof.team_id),
            serde_json::json!({ "proof_id": proof_id, "delta": delta, "note": form.review_note.trim() }),
        )
        .await;
    } else {
        sqlx::query(
            "UPDATE proof_submissions SET status = 'rejected', reviewed_by_torn_id = ?, review_note = ?, reviewed_at = ? WHERE id = ?",
        )
        .bind(user.torn_id)
        .bind(form.review_note.trim())
        .bind(now)
        .bind(proof_id)
        .execute(&state.pool)
        .await?;

        let _ = record_audit(
            &state.pool,
            Some(event.id),
            user.torn_id,
            &user.name,
            "proof",
            "proof_rejected",
            &format!("Rejected proof #{proof_id}"),
            serde_json::json!({ "proof_id": proof_id, "reason": form.review_note.trim() }),
        )
        .await;
    }

    Ok(Redirect::to(&format!("/events/{slug}/proofs?msg=Proof+review+recorded")).into_response())
}

#[derive(Deserialize)]
pub struct ProgressOverrideForm {
    pub team_id: i64,
    pub tile_id: i64,
    #[serde(default)]
    pub subgoal_idx: i64,
    pub delta_value: f64,
    pub reason: String,
}

pub async fn manual_progress_override(
    RequireEventsTeam(user): RequireEventsTeam,
    State(state): State<AppState>,
    Path(slug): Path<String>,
    Form(form): Form<ProgressOverrideForm>,
) -> AppResult<Response> {
    let event = load_event(&state, &slug).await?;
    let reason = form.reason.trim();
    if reason.is_empty() {
        return Err(AppError::BadRequest(
            "A reason is required for all manual progress overrides.".into(),
        ));
    }

    let now = chrono::Utc::now().timestamp();
    let ref_id = format!("override:{}", Uuid::new_v4());
    sqlx::query(
        r#"INSERT INTO tile_contributions
           (event_id, tile_id, team_id, torn_id, player_name, subgoal_idx, source, source_ref,
            delta_value, summary, occurred_at, created_at)
           VALUES (?, ?, ?, ?, ?, ?, 'staff_override', ?, ?, ?, ?, ?)"#,
    )
    .bind(event.id)
    .bind(form.tile_id)
    .bind(form.team_id)
    .bind(user.torn_id)
    .bind(&user.name)
    .bind(form.subgoal_idx.max(0))
    .bind(&ref_id)
    .bind(form.delta_value)
    .bind(format!("Staff override ({:+}): {reason}", form.delta_value))
    .bind(now)
    .bind(now)
    .execute(&state.pool)
    .await?;

    recompute_team_tile_state(&state.pool, &state.webhooks, &event, form.team_id, form.tile_id)
        .await
        .map_err(AppError::Internal)?;

    let _ = record_audit(
        &state.pool,
        Some(event.id),
        user.torn_id,
        &user.name,
        "progress",
        "manual_progress_override",
        &format!("Team #{} Tile #{} delta {:+}", form.team_id, form.tile_id, form.delta_value),
        serde_json::json!({ "team_id": form.team_id, "tile_id": form.tile_id, "delta": form.delta_value, "reason": reason }),
    )
    .await;

    Ok(Redirect::to(&format!("/events/{slug}/proofs?msg=Progress+override+applied")).into_response())
}

#[derive(Deserialize)]
pub struct AmmoOverrideForm {
    pub team_id: i64,
    pub ammo_delta: i64,
    pub reason: String,
}

pub async fn manual_ammo_override(
    RequireEventsTeam(user): RequireEventsTeam,
    State(state): State<AppState>,
    Path(slug): Path<String>,
    Form(form): Form<AmmoOverrideForm>,
) -> AppResult<Response> {
    let event = load_event(&state, &slug).await?;
    let reason = form.reason.trim();
    if reason.is_empty() {
        return Err(AppError::BadRequest(
            "A reason is required for Battleship ammo adjustments.".into(),
        ));
    }

    sqlx::query("UPDATE teams SET ammo_manual_adj = ammo_manual_adj + ? WHERE id = ? AND event_id = ?")
        .bind(form.ammo_delta)
        .bind(form.team_id)
        .bind(event.id)
        .execute(&state.pool)
        .await?;

    let _ = record_audit(
        &state.pool,
        Some(event.id),
        user.torn_id,
        &user.name,
        "ammo",
        "manual_ammo_override",
        &format!("Team #{} ammo {:+}", form.team_id, form.ammo_delta),
        serde_json::json!({ "team_id": form.team_id, "ammo_delta": form.ammo_delta, "reason": reason }),
    )
    .await;

    Ok(Redirect::to(&format!("/events/{slug}/proofs?msg=Ammo+adjustment+applied")).into_response())
}

struct AuditDisplay {
    row: AuditLogRow,
    created_str: String,
}

#[derive(Template)]
#[template(path = "event_audit.html")]
struct AuditTemplate {
    app_name: String,
    user: User,
    event: Event,
    entries: Vec<AuditDisplay>,
    active_category: String,
}

pub async fn audit_page(
    RequireUser(user): RequireUser,
    State(state): State<AppState>,
    Path(slug): Path<String>,
    Query(q): Query<ProofsQuery>,
) -> AppResult<Response> {
    let event = load_event(&state, &slug).await?;
    let cat = q.category.unwrap_or_default();

    let rows: Vec<AuditLogRow> = if cat.is_empty() {
        sqlx::query_as(
            "SELECT * FROM audit_logs WHERE event_id = ? ORDER BY created_at DESC LIMIT 300",
        )
        .bind(event.id)
        .fetch_all(&state.pool)
        .await?
    } else {
        sqlx::query_as(
            "SELECT * FROM audit_logs WHERE event_id = ? AND category = ? ORDER BY created_at DESC LIMIT 300",
        )
        .bind(event.id)
        .bind(&cat)
        .fetch_all(&state.pool)
        .await?
    };

    let entries = rows
        .into_iter()
        .map(|row| {
            let created_str = format_ts_utc(Some(row.created_at));
            AuditDisplay { row, created_str }
        })
        .collect();

    render_template(AuditTemplate {
        app_name: state.cfg.branding.app_name.clone(),
        user,
        event,
        entries,
        active_category: cat,
    })
}
