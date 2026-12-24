use anyhow::{Context, Result};
use sqlx::{
    SqlitePool,
    sqlite::{SqliteConnectOptions, SqliteJournalMode, SqlitePoolOptions, SqliteSynchronous},
};
use std::path::Path;
use std::time::Duration;

use crate::config::AppConfig;

pub async fn init_pool(db_path: &Path) -> Result<SqlitePool> {
    if let Some(parent) = db_path.parent()
        && !parent.as_os_str().is_empty()
    {
        std::fs::create_dir_all(parent)
            .with_context(|| format!("Failed to create database directory {:?}", parent))?;
    }

    let opts = SqliteConnectOptions::new()
        .filename(db_path)
        .create_if_missing(true)
        .journal_mode(SqliteJournalMode::Wal)
        .synchronous(SqliteSynchronous::Normal)
        .foreign_keys(true)
        .busy_timeout(Duration::from_secs(10));

    let pool = SqlitePoolOptions::new()
        .max_connections(12)
        .connect_with(opts)
        .await
        .with_context(|| format!("Failed to connect to SQLite database {:?}", db_path))?;

    sqlx::migrate!("./migrations")
        .run(&pool)
        .await
        .context("Failed to run SQLite migrations")?;

    Ok(pool)
}

/// Initializes an in-memory SQLite pool for fast unit and integration tests.
pub async fn init_memory_pool() -> Result<SqlitePool> {
    let opts = SqliteConnectOptions::new()
        .in_memory(true)
        .foreign_keys(true);
    let pool = SqlitePoolOptions::new()
        .max_connections(1)
        .connect_with(opts)
        .await?;
    sqlx::migrate!("./migrations").run(&pool).await?;
    Ok(pool)
}

/// Seeds bootstrap allowed factions and promotes bootstrap admin IDs on startup.
pub async fn apply_bootstrap(pool: &SqlitePool, cfg: &AppConfig) -> Result<()> {
    let now = chrono::Utc::now().timestamp();
    for &fid in &cfg.bootstrap.allowed_faction_ids {
        sqlx::query(
            "INSERT OR IGNORE INTO allowed_factions (faction_id, name, tag, created_at) VALUES (?, ?, '', ?)",
        )
        .bind(fid)
        .bind(format!("Faction #{fid}"))
        .bind(now)
        .execute(pool)
        .await?;
    }

    for &admin_id in &cfg.bootstrap.admin_torn_ids {
        sqlx::query(
            "UPDATE users SET role = 'admin', updated_at = ? WHERE torn_id = ?",
        )
        .bind(now)
        .bind(admin_id)
        .execute(pool)
        .await?;
    }

    Ok(())
}

/// Appends an immutable entry to the audit log.
pub async fn record_audit(
    pool: &SqlitePool,
    event_id: Option<i64>,
    actor_torn_id: i64,
    actor_name: &str,
    category: &str,
    action: &str,
    target_summary: &str,
    details: serde_json::Value,
) -> Result<()> {
    let now = chrono::Utc::now().timestamp();
    sqlx::query(
        r#"INSERT INTO audit_logs
           (event_id, actor_torn_id, actor_name, category, action, target_summary, details_json, created_at)
           VALUES (?, ?, ?, ?, ?, ?, ?, ?)"#,
    )
    .bind(event_id)
    .bind(actor_torn_id)
    .bind(actor_name)
    .bind(category)
    .bind(action)
    .bind(target_summary)
    .bind(details.to_string())
    .bind(now)
    .execute(pool)
    .await?;
    Ok(())
}
