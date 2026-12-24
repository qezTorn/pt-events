use anyhow::{Context, Result};
use std::net::SocketAddr;
use tracing_subscriber::{EnvFilter, fmt, prelude::*};

use pt_events::{
    config::AppConfig,
    crypto::KeyCipher,
    db,
    domain::webhooks::WebhookDispatcher,
    sync::SyncCoordinator,
    torn::TornClient,
    web::{AppState, build_router},
};

#[tokio::main]
async fn main() -> Result<()> {
    tracing_subscriber::registry()
        .with(fmt::layer())
        .with(EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new("info,sqlx=warn")))
        .init();

    let cfg = AppConfig::load().context("Failed to load PT Events configuration")?;
    let master_key = cfg.master_key_bytes()?;
    let cipher = KeyCipher::new(master_key);

    std::fs::create_dir_all(&cfg.server.uploads_dir)
        .with_context(|| format!("Failed to create uploads dir {:?}", cfg.server.uploads_dir))?;

    let pool = db::init_pool(&cfg.server.database_path).await?;
    db::apply_bootstrap(&pool, &cfg).await?;

    let torn = TornClient::from_config(&cfg)?;
    let webhooks = WebhookDispatcher::new(
        cfg.branding.app_name.clone(),
        cfg.server.public_base_url.clone(),
    );
    let sync = SyncCoordinator::new(
        pool.clone(),
        torn.clone(),
        cipher.clone(),
        webhooks.clone(),
        cfg.clone(),
    );

    // Start background Torn log poller for Live events
    sync.clone().spawn_background_poller();

    let state = AppState {
        pool,
        cfg: cfg.clone(),
        torn,
        cipher,
        webhooks,
        sync,
    };

    let app = build_router(state);
    let addr: SocketAddr = format!("{}:{}", cfg.server.bind_addr, cfg.server.port)
        .parse()
        .context("Invalid server.bind_addr or server.port")?;

    tracing::info!(
        app_name = %cfg.branding.app_name,
        torn_comment = %cfg.branding.torn_api_comment,
        bind = %addr,
        behind_https_proxy = cfg.server.behind_https_proxy,
        "Starting PT Events server"
    );

    let listener = tokio::net::TcpListener::bind(addr).await?;
    axum::serve(listener, app)
        .with_graceful_shutdown(shutdown_signal())
        .await?;

    Ok(())
}

async fn shutdown_signal() {
    let _ = tokio::signal::ctrl_c().await;
    tracing::info!("Shutdown signal received, stopping gracefully");
}
