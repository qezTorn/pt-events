use anyhow::{Context, Result, bail};
use serde::Deserialize;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Deserialize)]
pub struct AppConfig {
    #[serde(default)]
    pub server: ServerConfig,
    #[serde(default)]
    pub branding: BrandingConfig,
    #[serde(default)]
    pub security: SecurityConfig,
    #[serde(default)]
    pub bootstrap: BootstrapConfig,
    #[serde(default)]
    pub torn_api: TornApiConfig,
}

#[derive(Debug, Clone, Deserialize)]
pub struct ServerConfig {
    #[serde(default = "default_bind_addr")]
    pub bind_addr: String,
    #[serde(default = "default_port")]
    pub port: u16,
    #[serde(default = "default_true")]
    pub behind_https_proxy: bool,
    #[serde(default = "default_public_base_url")]
    pub public_base_url: String,
    #[serde(default = "default_database_path")]
    pub database_path: PathBuf,
    #[serde(default = "default_uploads_dir")]
    pub uploads_dir: PathBuf,
    #[serde(default = "default_max_upload_bytes")]
    pub max_upload_bytes: usize,
}

impl Default for ServerConfig {
    fn default() -> Self {
        Self {
            bind_addr: default_bind_addr(),
            port: default_port(),
            behind_https_proxy: true,
            public_base_url: default_public_base_url(),
            database_path: default_database_path(),
            uploads_dir: default_uploads_dir(),
            max_upload_bytes: default_max_upload_bytes(),
        }
    }
}

#[derive(Debug, Clone, Deserialize)]
pub struct BrandingConfig {
    #[serde(default = "default_app_name")]
    pub app_name: String,
    #[serde(default = "default_torn_api_comment")]
    pub torn_api_comment: String,
    #[serde(default = "default_family_name")]
    pub family_name: String,
}

impl Default for BrandingConfig {
    fn default() -> Self {
        Self {
            app_name: default_app_name(),
            torn_api_comment: default_torn_api_comment(),
            family_name: default_family_name(),
        }
    }
}

#[derive(Debug, Clone, Deserialize)]
pub struct SecurityConfig {
    #[serde(default)]
    pub master_key_hex: String,
    #[serde(default = "default_session_ttl_hours")]
    pub session_ttl_hours: i64,
}

impl Default for SecurityConfig {
    fn default() -> Self {
        Self {
            master_key_hex: String::new(),
            session_ttl_hours: default_session_ttl_hours(),
        }
    }
}

#[derive(Debug, Clone, Default, Deserialize)]
pub struct BootstrapConfig {
    #[serde(default)]
    pub admin_torn_ids: Vec<i64>,
    #[serde(default)]
    pub allowed_faction_ids: Vec<i64>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct TornApiConfig {
    #[serde(default)]
    pub public_service_key: String,
    #[serde(default = "default_poll_interval_secs")]
    pub poll_interval_secs: u64,
    #[serde(default = "default_manual_sync_cooldown_secs")]
    pub manual_sync_cooldown_secs: u64,
    #[serde(default = "default_max_concurrent_requests")]
    pub max_concurrent_requests: usize,
    #[serde(default = "default_global_rpm")]
    pub global_max_requests_per_min: usize,
    #[serde(default = "default_per_user_rpm")]
    pub per_user_max_requests_per_min: usize,
    #[serde(default = "default_max_log_pages")]
    pub max_log_pages_per_sync: usize,
    #[serde(default = "default_torn_api_base")]
    pub api_base_url: String,
}

impl Default for TornApiConfig {
    fn default() -> Self {
        Self {
            public_service_key: String::new(),
            poll_interval_secs: default_poll_interval_secs(),
            manual_sync_cooldown_secs: default_manual_sync_cooldown_secs(),
            max_concurrent_requests: default_max_concurrent_requests(),
            global_max_requests_per_min: default_global_rpm(),
            per_user_max_requests_per_min: default_per_user_rpm(),
            max_log_pages_per_sync: default_max_log_pages(),
            api_base_url: default_torn_api_base(),
        }
    }
}

impl Default for AppConfig {
    fn default() -> Self {
        Self {
            server: ServerConfig::default(),
            branding: BrandingConfig::default(),
            security: SecurityConfig::default(),
            bootstrap: BootstrapConfig::default(),
            torn_api: TornApiConfig::default(),
        }
    }
}

fn default_bind_addr() -> String { "127.0.0.1".into() }
fn default_port() -> u16 { 8085 }
fn default_true() -> bool { true }
fn default_public_base_url() -> String { "http://127.0.0.1:8085".into() }
fn default_database_path() -> PathBuf { PathBuf::from("./data/pt-events.db") }
fn default_uploads_dir() -> PathBuf { PathBuf::from("./data/uploads") }
fn default_max_upload_bytes() -> usize { 5 * 1024 * 1024 }
fn default_app_name() -> String { "PT Events".into() }
fn default_torn_api_comment() -> String { "PTEvents".into() }
fn default_family_name() -> String { "PT Family".into() }
fn default_session_ttl_hours() -> i64 { 24 * 14 }
fn default_poll_interval_secs() -> u64 { 240 }
fn default_manual_sync_cooldown_secs() -> u64 { 15 }
fn default_max_concurrent_requests() -> usize { 6 }
fn default_global_rpm() -> usize { 400 }
fn default_per_user_rpm() -> usize { 20 }
fn default_max_log_pages() -> usize { 5 }
fn default_torn_api_base() -> String { "https://api.torn.com".into() }

impl AppConfig {
    /// Load configuration from `config.toml` (or `PT_EVENTS_CONFIG`) and apply `PT_EVENTS_*` env overrides.
    pub fn load() -> Result<Self> {
        let path = std::env::var("PT_EVENTS_CONFIG").unwrap_or_else(|_| "config.toml".into());
        let mut cfg = if Path::new(&path).exists() {
            let raw = std::fs::read_to_string(&path)
                .with_context(|| format!("Failed to read config file {path}"))?;
            toml::from_str::<AppConfig>(&raw)
                .with_context(|| format!("Failed to parse TOML in {path}"))?
        } else {
            AppConfig::default()
        };

        // Environment variable overrides (convenient for Docker / systemd / home server)
        if let Ok(v) = std::env::var("PT_EVENTS_BIND_ADDR") { cfg.server.bind_addr = v; }
        if let Ok(v) = std::env::var("PT_EVENTS_PORT") {
            cfg.server.port = v.parse().context("Invalid PT_EVENTS_PORT")?;
        }
        if let Ok(v) = std::env::var("PT_EVENTS_BEHIND_HTTPS_PROXY") {
            cfg.server.behind_https_proxy = matches!(v.to_lowercase().as_str(), "1" | "true" | "yes");
        }
        if let Ok(v) = std::env::var("PT_EVENTS_PUBLIC_BASE_URL") { cfg.server.public_base_url = v; }
        if let Ok(v) = std::env::var("PT_EVENTS_DATABASE_PATH") { cfg.server.database_path = PathBuf::from(v); }
        if let Ok(v) = std::env::var("PT_EVENTS_UPLOADS_DIR") { cfg.server.uploads_dir = PathBuf::from(v); }
        if let Ok(v) = std::env::var("PT_EVENTS_APP_NAME") { cfg.branding.app_name = v; }
        if let Ok(v) = std::env::var("PT_EVENTS_TORN_API_COMMENT") { cfg.branding.torn_api_comment = v; }
        if let Ok(v) = std::env::var("PT_EVENTS_FAMILY_NAME") { cfg.branding.family_name = v; }
        if let Ok(v) = std::env::var("PT_EVENTS_MASTER_KEY") { cfg.security.master_key_hex = v; }
        if let Ok(v) = std::env::var("PT_EVENTS_PUBLIC_SERVICE_KEY") { cfg.torn_api.public_service_key = v; }
        if let Ok(v) = std::env::var("PT_EVENTS_TORN_API_BASE") { cfg.torn_api.api_base_url = v; }
        if let Ok(v) = std::env::var("PT_EVENTS_ADMIN_TORN_IDS") {
            cfg.bootstrap.admin_torn_ids = parse_id_list(&v)?;
        }
        if let Ok(v) = std::env::var("PT_EVENTS_ALLOWED_FACTION_IDS") {
            cfg.bootstrap.allowed_faction_ids = parse_id_list(&v)?;
        }

        // Enforce strict safety ceilings matching Torn API rules
        if cfg.torn_api.global_max_requests_per_min == 0 || cfg.torn_api.global_max_requests_per_min > 4500 {
            bail!("global_max_requests_per_min must be between 1 and 4500 (Torn hard IP limit is 5000/min)");
        }
        if cfg.torn_api.per_user_max_requests_per_min == 0 || cfg.torn_api.per_user_max_requests_per_min > 80 {
            bail!("per_user_max_requests_per_min must be between 1 and 80 (Torn hard user limit is 100/min across all keys)");
        }

        Ok(cfg)
    }

    pub fn master_key_bytes(&self) -> Result<[u8; 32]> {
        if self.security.master_key_hex.is_empty() {
            bail!("security.master_key_hex (or PT_EVENTS_MASTER_KEY) must be set to a 64-char hex string (32 bytes). Generate one with: openssl rand -hex 32");
        }
        let decoded = hex::decode(self.security.master_key_hex.trim())
            .context("master_key_hex must be valid hex")?;
        if decoded.len() != 32 {
            bail!("master_key_hex must decode to exactly 32 bytes (64 hex chars), got {}", decoded.len());
        }
        let mut arr = [0u8; 32];
        arr.copy_from_slice(&decoded);
        Ok(arr)
    }
}

fn parse_id_list(s: &str) -> Result<Vec<i64>> {
    s.split(',')
        .map(str::trim)
        .filter(|x| !x.is_empty())
        .map(|x| x.parse::<i64>().with_context(|| format!("Invalid integer ID '{x}'")))
        .collect()
}
