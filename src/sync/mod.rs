use std::collections::{BTreeSet, HashMap, HashSet};
use std::sync::Arc;
use std::time::Duration;

use serde::Serialize;
use sqlx::{FromRow, SqlitePool};
use tokio::sync::RwLock;
use uuid::Uuid;

use crate::config::AppConfig;
use crate::crypto::KeyCipher;
use crate::domain::models::{Event, EventTile};
use crate::domain::webhooks::WebhookDispatcher;
use crate::error::AppError;
use crate::rules::GoalRule;
use crate::rules::evaluator::{EvalContribution, evaluate_tile, match_log_against_rule};
use crate::torn::TornClient;
use crate::torn::types::TornErrorDetail;

#[derive(Debug, Clone, Serialize)]
pub struct SyncJobStatus {
    pub job_id: String,
    pub event_id: i64,
    pub scope_label: String,
    pub triggered_by: String,
    pub total_players: usize,
    pub completed_players: usize,
    pub skipped_recent: usize,
    pub matched_logs: usize,
    pub tiles_completed: usize,
    pub errors: usize,
    pub current_player: String,
    pub state: String, // "running" | "completed" | "failed"
    pub messages: Vec<String>,
    pub started_at: i64,
    pub finished_at: Option<i64>,
}

impl SyncJobStatus {
    pub fn percent(&self) -> usize {
        if self.total_players == 0 {
            return 100;
        }
        ((self.completed_players * 100) / self.total_players).min(100)
    }

    pub fn is_running(&self) -> bool {
        self.state == "running"
    }
}

#[derive(Debug, FromRow)]
struct ActiveKeyRow {
    id: i64,
    torn_id: i64,
    player_name: String,
    team_id: i64,
    encrypted_key: Vec<u8>,
    last_sync_at: Option<i64>,
    cursor_timestamp: Option<i64>,
    cursor_nanostamp: Option<String>,
}

/// Coordinates background polling and on-demand Player / Team / Event sync jobs with:
/// - In-flight deduplication (clicking twice attaches to the running job or skips in-flight players)
/// - Configurable short per-player dedup cooldown (default 15s)
/// - Live progress tracking per `job_id` for smooth HTMX progress bars
/// - Strict Torn API compliance (filtered `log=<ids>` only, nanostamp pagination, auto-pause on fatal key errors)
#[derive(Clone)]
pub struct SyncCoordinator {
    pool: SqlitePool,
    torn: TornClient,
    cipher: KeyCipher,
    webhooks: WebhookDispatcher,
    cfg: AppConfig,
    jobs: Arc<RwLock<HashMap<String, SyncJobStatus>>>,
    in_flight_players: Arc<RwLock<HashSet<(i64, i64)>>>, // (event_id, torn_id)
}

impl SyncCoordinator {
    pub fn new(
        pool: SqlitePool,
        torn: TornClient,
        cipher: KeyCipher,
        webhooks: WebhookDispatcher,
        cfg: AppConfig,
    ) -> Self {
        Self {
            pool,
            torn,
            cipher,
            webhooks,
            cfg,
            jobs: Arc::new(RwLock::new(HashMap::new())),
            in_flight_players: Arc::new(RwLock::new(HashSet::new())),
        }
    }

    pub async fn get_job(&self, job_id: &str) -> Option<SyncJobStatus> {
        self.jobs.read().await.get(job_id).cloned()
    }

    /// Spawns the conservative background polling loop (polls opted-in players in Live events every `poll_interval_secs`).
    pub fn spawn_background_poller(self) {
        let interval = Duration::from_secs(self.cfg.torn_api.poll_interval_secs.max(60));
        tokio::spawn(async move {
            let mut ticker = tokio::time::interval(interval);
            ticker.tick().await; // skip immediate startup tick
            loop {
                ticker.tick().await;
                if let Err(err) = self.poll_all_live_events().await {
                    tracing::warn!(error = %err, "Background Torn log poll tick encountered an error");
                }
            }
        });
    }

    async fn poll_all_live_events(&self) -> anyhow::Result<()> {
        let event_ids: Vec<(i64,)> =
            sqlx::query_as("SELECT id FROM events WHERE status = 'live'")
                .fetch_all(&self.pool)
                .await?;
        for (event_id,) in event_ids {
            let _ = self
                .start_sync_job(event_id, None, None, "Background Poller".into(), false)
                .await;
        }
        // Periodically prune finished jobs older than 1 hour from memory
        let cutoff = chrono::Utc::now().timestamp() - 3600;
        let mut guard = self.jobs.write().await;
        guard.retain(|_, j| j.is_running() || j.finished_at.unwrap_or(j.started_at) >= cutoff);
        Ok(())
    }

    /// Starts an asynchronous sync job for:
    /// - Single player (`only_torn_id = Some(uid)`)
    /// - Single team (`only_team_id = Some(tid)`)
    /// - Entire event (`None, None`)
    pub async fn start_sync_job(
        &self,
        event_id: i64,
        only_team_id: Option<i64>,
        only_torn_id: Option<i64>,
        triggered_by: String,
        respect_manual_cooldown: bool,
    ) -> anyhow::Result<SyncJobStatus> {
        let scope_label = if only_torn_id.is_some() {
            "My Logs".to_string()
        } else if let Some(tid) = only_team_id {
            let tname: Option<(String,)> = sqlx::query_as("SELECT name FROM teams WHERE id = ?")
                .bind(tid)
                .fetch_optional(&self.pool)
                .await?;
            format!("Team {}", tname.map(|x| x.0).unwrap_or_else(|| format!("#{tid}")))
        } else {
            "All Opted-In Players".to_string()
        };

        // If an identical scope job is already running for this event, return it directly!
        {
            let jobs = self.jobs.read().await;
            if let Some(existing) = jobs
                .values()
                .find(|j| j.event_id == event_id && j.scope_label == scope_label && j.is_running())
            {
                return Ok(existing.clone());
            }
        }

        let keys = self.load_target_keys(event_id, only_team_id, only_torn_id).await?;
        let job_id = Uuid::new_v4().to_string();
        let now = chrono::Utc::now().timestamp();
        let initial = SyncJobStatus {
            job_id: job_id.clone(),
            event_id,
            scope_label,
            triggered_by,
            total_players: keys.len(),
            completed_players: 0,
            skipped_recent: 0,
            matched_logs: 0,
            tiles_completed: 0,
            errors: 0,
            current_player: if keys.is_empty() {
                "No active opted-in keys found".into()
            } else {
                "Starting sync…".into()
            },
            state: if keys.is_empty() { "completed".into() } else { "running".into() },
            messages: Vec::new(),
            started_at: now,
            finished_at: if keys.is_empty() { Some(now) } else { None },
        };

        self.jobs.write().await.insert(job_id.clone(), initial.clone());

        if !keys.is_empty() {
            let coord = self.clone();
            let jid = job_id.clone();
            tokio::spawn(async move {
                coord.run_job(jid, event_id, keys, respect_manual_cooldown).await;
            });
        }

        Ok(initial)
    }

    async fn load_target_keys(
        &self,
        event_id: i64,
        only_team_id: Option<i64>,
        only_torn_id: Option<i64>,
    ) -> anyhow::Result<Vec<ActiveKeyRow>> {
        let rows: Vec<ActiveKeyRow> = if let Some(uid) = only_torn_id {
            sqlx::query_as(
                r#"SELECT k.id, k.torn_id, tm.player_name, tm.team_id, k.encrypted_key,
                          k.last_sync_at, k.cursor_timestamp, k.cursor_nanostamp
                   FROM event_api_keys k
                   JOIN team_members tm ON tm.event_id = k.event_id AND tm.torn_id = k.torn_id
                   WHERE k.event_id = ? AND k.status = 'active' AND k.torn_id = ?"#,
            )
            .bind(event_id)
            .bind(uid)
            .fetch_all(&self.pool)
            .await?
        } else if let Some(tid) = only_team_id {
            sqlx::query_as(
                r#"SELECT k.id, k.torn_id, tm.player_name, tm.team_id, k.encrypted_key,
                          k.last_sync_at, k.cursor_timestamp, k.cursor_nanostamp
                   FROM event_api_keys k
                   JOIN team_members tm ON tm.event_id = k.event_id AND tm.torn_id = k.torn_id
                   WHERE k.event_id = ? AND k.status = 'active' AND tm.team_id = ?
                   ORDER BY COALESCE(k.last_sync_at, 0) ASC"#,
            )
            .bind(event_id)
            .bind(tid)
            .fetch_all(&self.pool)
            .await?
        } else {
            sqlx::query_as(
                r#"SELECT k.id, k.torn_id, tm.player_name, tm.team_id, k.encrypted_key,
                          k.last_sync_at, k.cursor_timestamp, k.cursor_nanostamp
                   FROM event_api_keys k
                   JOIN team_members tm ON tm.event_id = k.event_id AND tm.torn_id = k.torn_id
                   WHERE k.event_id = ? AND k.status = 'active'
                   ORDER BY COALESCE(k.last_sync_at, 0) ASC"#,
            )
            .bind(event_id)
            .fetch_all(&self.pool)
            .await?
        };
        Ok(rows)
    }

    async fn run_job(
        &self,
        job_id: String,
        event_id: i64,
        keys: Vec<ActiveKeyRow>,
        respect_manual_cooldown: bool,
    ) {
        let Ok(Some(event)) = sqlx::query_as::<_, Event>("SELECT * FROM events WHERE id = ?")
            .bind(event_id)
            .fetch_optional(&self.pool)
            .await
        else {
            self.finish_job(&job_id, "failed", Some("Event not found".into())).await;
            return;
        };

        let tiles: Vec<EventTile> = match sqlx::query_as(
            "SELECT * FROM event_tiles WHERE event_id = ? ORDER BY row_idx, col_idx",
        )
        .bind(event_id)
        .fetch_all(&self.pool)
        .await
        {
            Ok(t) => t,
            Err(e) => {
                self.finish_job(&job_id, "failed", Some(format!("Failed loading tiles: {e}")))
                    .await;
                return;
            }
        };

        let parsed_tiles: Vec<(EventTile, GoalRule)> = tiles
            .into_iter()
            .map(|t| {
                let rule = GoalRule::from_json(&t.rule_json);
                (t, rule)
            })
            .collect();

        // Collect ONLY the exact Torn log_type_ids referenced by active tiles (strict minimal fetch!)
        let mut needed_log_ids: BTreeSet<i64> = BTreeSet::new();
        for (_, rule) in &parsed_tiles {
            needed_log_ids.extend(rule.referenced_log_type_ids());
        }
        let log_id_vec: Vec<i64> = needed_log_ids.into_iter().collect();

        if log_id_vec.is_empty() {
            self.finish_job(
                &job_id,
                "completed",
                Some("No automated Torn-log tiles configured on this event yet.".into()),
            )
            .await;
            return;
        }

        let cooldown_secs = if respect_manual_cooldown {
            self.cfg.torn_api.manual_sync_cooldown_secs as i64
        } else {
            (self.cfg.torn_api.poll_interval_secs as i64).saturating_sub(10).max(30)
        };

        for row in keys {
            // Update current player indicator
            if let Some(job) = self.jobs.write().await.get_mut(&job_id) {
                job.current_player = row.player_name.clone();
            }

            let now = chrono::Utc::now().timestamp();
            if let Some(last) = row.last_sync_at
                && now - last < cooldown_secs
            {
                if let Some(job) = self.jobs.write().await.get_mut(&job_id) {
                    job.completed_players += 1;
                    job.skipped_recent += 1;
                }
                continue;
            }

            // In-flight dedup guard
            let flight_key = (event_id, row.torn_id);
            {
                let mut inflight = self.in_flight_players.write().await;
                if !inflight.insert(flight_key) {
                    if let Some(job) = self.jobs.write().await.get_mut(&job_id) {
                        job.completed_players += 1;
                        job.skipped_recent += 1;
                    }
                    continue;
                }
            }

            let sync_res = self
                .sync_single_player(&event, &parsed_tiles, &log_id_vec, &row)
                .await;

            self.in_flight_players.write().await.remove(&flight_key);

            if let Some(job) = self.jobs.write().await.get_mut(&job_id) {
                job.completed_players += 1;
                match sync_res {
                    Ok((matches, completions)) => {
                        job.matched_logs += matches;
                        job.tiles_completed += completions;
                    }
                    Err(msg) => {
                        job.errors += 1;
                        if job.messages.len() < 10 {
                            job.messages.push(format!("{}: {msg}", row.player_name));
                        }
                    }
                }
            }
        }

        self.finish_job(&job_id, "completed", None).await;
    }

    async fn finish_job(&self, job_id: &str, state: &str, msg: Option<String>) {
        if let Some(job) = self.jobs.write().await.get_mut(job_id) {
            job.state = state.into();
            job.current_player = "Done".into();
            job.finished_at = Some(chrono::Utc::now().timestamp());
            if let Some(m) = msg {
                job.messages.push(m);
            }
        }
    }

    async fn sync_single_player(
        &self,
        event: &Event,
        tiles: &[(EventTile, GoalRule)],
        log_id_vec: &[i64],
        key_row: &ActiveKeyRow,
    ) -> Result<(usize, usize), String> {
        let decrypted = self
            .cipher
            .decrypt(&key_row.encrypted_key)
            .map_err(|e| format!("Decryption error: {e}"))?;

        let mut cursor_ts = key_row
            .cursor_timestamp
            .or(event.starts_at)
            .unwrap_or(event.created_at);
        let mut cursor_ns = key_row.cursor_nanostamp.clone();

        let mut total_matched = 0usize;
        let mut touched_tiles: HashSet<i64> = HashSet::new();
        let max_pages = self.cfg.torn_api.max_log_pages_per_sync.max(1);

        for _page in 0..max_pages {
            let page_res = self
                .torn
                .user_logs_filtered(
                    decrypted.as_str(),
                    key_row.torn_id,
                    log_id_vec,
                    Some(cursor_ts),
                    event.ends_at,
                    cursor_ns.as_deref(),
                )
                .await;

            let page = match page_res {
                Ok(p) => p,
                Err(AppError::TornApi { code, message }) => {
                    let detail = TornErrorDetail {
                        code,
                        error: message.clone(),
                    };
                    if detail.should_pause_key() {
                        let _ = sqlx::query(
                            "UPDATE event_api_keys SET status = 'paused_error', last_error_code = ?, last_error_msg = ? WHERE id = ?",
                        )
                        .bind(code)
                        .bind(&message)
                        .bind(key_row.id)
                        .execute(&self.pool)
                        .await;
                        return Err(format!("Key paused (Torn error {code}: {message})"));
                    }
                    return Err(format!("Torn API error {code}: {message}"));
                }
                Err(other) => return Err(other.to_string()),
            };

            let fetched_count = page.logs.len();
            let now = chrono::Utc::now().timestamp();

            for log in &page.logs {
                if let Some(start) = event.starts_at
                    && log.timestamp < start
                {
                    continue;
                }
                if let Some(end) = event.ends_at
                    && log.timestamp > end
                {
                    continue;
                }
                if log.timestamp > cursor_ts {
                    cursor_ts = log.timestamp;
                }

                for (tile, rule) in tiles {
                    let matches = match_log_against_rule(log, rule);
                    for m in matches {
                        let inserted = sqlx::query(
                            r#"INSERT OR IGNORE INTO tile_contributions
                               (event_id, tile_id, team_id, torn_id, player_name, subgoal_idx, source, source_ref,
                                log_type_id, delta_value, distinct_key, summary, occurred_at, created_at)
                               VALUES (?, ?, ?, ?, ?, ?, 'torn_log', ?, ?, ?, ?, ?, ?, ?)"#,
                        )
                        .bind(event.id)
                        .bind(tile.id)
                        .bind(key_row.team_id)
                        .bind(key_row.torn_id)
                        .bind(&key_row.player_name)
                        .bind(m.subgoal_idx as i64)
                        .bind(&log.id)
                        .bind(log.log_type_id)
                        .bind(m.delta_value)
                        .bind(&m.distinct_key)
                        .bind(&m.summary)
                        .bind(log.timestamp)
                        .bind(now)
                        .execute(&self.pool)
                        .await
                        .map_err(|e| format!("DB error saving contribution: {e}"))?;

                        if inserted.rows_affected() > 0 {
                            total_matched += 1;
                            touched_tiles.insert(tile.id);
                        }
                    }
                }
            }

            if let Some(ns) = page.next_nanostamp {
                cursor_ns = Some(ns);
            }

            if fetched_count < 100 {
                break;
            }
        }

        let now = chrono::Utc::now().timestamp();
        let _ = sqlx::query(
            r#"UPDATE event_api_keys
               SET last_sync_at = ?, cursor_timestamp = ?, cursor_nanostamp = ?, last_error_code = NULL, last_error_msg = ''
               WHERE id = ?"#,
        )
        .bind(now)
        .bind(cursor_ts)
        .bind(&cursor_ns)
        .bind(key_row.id)
        .execute(&self.pool)
        .await;

        let mut newly_completed = 0usize;
        for tile_id in touched_tiles {
            if let Ok(added_completions) =
                recompute_team_tile_state(&self.pool, &self.webhooks, event, key_row.team_id, tile_id).await
                && added_completions > 0
            {
                newly_completed += added_completions as usize;
            }
        }

        Ok((total_matched, newly_completed))
    }
}

/// Recomputes `team_tile_state` from `tile_contributions`, handles Bingo Lockout claims,
/// awards Battleship Ammo deltas, and fires Discord webhooks on newly completed tiles!
/// Returns the number of newly added completions (`>= 0`).
pub async fn recompute_team_tile_state(
    pool: &SqlitePool,
    webhooks: &WebhookDispatcher,
    event: &Event,
    team_id: i64,
    tile_id: i64,
) -> anyhow::Result<i64> {
    let tile: EventTile = sqlx::query_as("SELECT * FROM event_tiles WHERE id = ?")
        .bind(tile_id)
        .fetch_one(pool)
        .await?;
    let rule = GoalRule::from_json(&tile.rule_json);

    #[derive(FromRow)]
    struct ContribRow {
        subgoal_idx: i64,
        torn_id: i64,
        delta_value: f64,
        distinct_key: Option<String>,
    }

    let contribs: Vec<ContribRow> = sqlx::query_as(
        "SELECT subgoal_idx, torn_id, delta_value, distinct_key FROM tile_contributions WHERE event_id = ? AND tile_id = ? AND team_id = ?",
    )
    .bind(event.id)
    .bind(tile_id)
    .bind(team_id)
    .fetch_all(pool)
    .await?;

    let eval_in: Vec<EvalContribution> = contribs
        .into_iter()
        .map(|c| EvalContribution {
            subgoal_idx: c.subgoal_idx as usize,
            torn_id: c.torn_id,
            delta_value: c.delta_value,
            distinct_key: c.distinct_key,
        })
        .collect();

    let eval = evaluate_tile(&rule, &eval_in, tile.repeatable != 0, tile.max_completions);

    let prev_completions: i64 = sqlx::query_scalar(
        "SELECT completions_count FROM team_tile_state WHERE team_id = ? AND tile_id = ?",
    )
    .bind(team_id)
    .bind(tile_id)
    .fetch_optional(pool)
    .await?
    .unwrap_or(0);

    let now = chrono::Utc::now().timestamp();
    let completed_at = if eval.completions_count > 0 {
        Some(now)
    } else {
        None
    };

    sqlx::query(
        r#"INSERT INTO team_tile_state (event_id, team_id, tile_id, completions_count, progress_value, target_value, completed_at, updated_at)
           VALUES (?, ?, ?, ?, ?, ?, ?, ?)
           ON CONFLICT(team_id, tile_id) DO UPDATE SET
             completions_count = excluded.completions_count,
             progress_value = excluded.progress_value,
             target_value = excluded.target_value,
             completed_at = COALESCE(team_tile_state.completed_at, excluded.completed_at),
             updated_at = excluded.updated_at"#,
    )
    .bind(event.id)
    .bind(team_id)
    .bind(tile_id)
    .bind(eval.completions_count)
    .bind(eval.progress_value)
    .bind(eval.target_value)
    .bind(completed_at)
    .bind(now)
    .execute(pool)
    .await?;

    let delta_completions = eval.completions_count - prev_completions;

    // Bingo Lockout: first team to complete claims the tile atomically if unlocked
    if event.is_bingo() && event.bingo_lockout != 0 && eval.completions_count > 0 && tile.locked_by_team_id.is_none() {
        let _ = sqlx::query(
            "UPDATE event_tiles SET locked_by_team_id = ?, locked_at = ? WHERE id = ? AND locked_by_team_id IS NULL",
        )
        .bind(team_id)
        .bind(now)
        .bind(tile_id)
        .execute(pool)
        .await;
    }

    // Battleship Ammo: recompute total ammo_earned cleanly from all team_tile_state × tile.ammo_reward
    if event.is_battleship() && delta_completions != 0 {
        let total_earned: i64 = sqlx::query_scalar(
            r#"SELECT COALESCE(SUM(s.completions_count * t.ammo_reward), 0)
               FROM team_tile_state s
               JOIN event_tiles t ON t.id = s.tile_id
               WHERE s.event_id = ? AND s.team_id = ?"#,
        )
        .bind(event.id)
        .bind(team_id)
        .fetch_one(pool)
        .await?;

        sqlx::query("UPDATE teams SET ammo_earned = ? WHERE id = ?")
            .bind(total_earned)
            .bind(team_id)
            .execute(pool)
            .await?;
    }

    // Fire Discord webhook when a tile gains a new completion
    if delta_completions > 0 && !event.discord_public_webhook.is_empty() {
        let team_name: String = sqlx::query_scalar("SELECT name FROM teams WHERE id = ?")
            .bind(team_id)
            .fetch_one(pool)
            .await
            .unwrap_or_else(|_| format!("Team #{team_id}"));

        let desc = if event.is_battleship() {
            format!(
                "**{}** completed **{}** (+{} Ammo)!",
                team_name,
                tile.title,
                delta_completions * tile.ammo_reward
            )
        } else {
            format!(
                "**{}** completed tile **{}** (+{} pts)!",
                team_name, tile.title, tile.points
            )
        };
        webhooks.send_embed(
            &event.discord_public_webhook,
            format!("Tile Completed — {}", event.title),
            desc,
            0x22c55e,
            &event.slug,
        );
    }

    Ok(delta_completions.max(0))
}
