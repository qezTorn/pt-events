pub mod tos;
pub mod types;

use std::collections::{HashMap, VecDeque};
use std::sync::Arc;
use std::time::{Duration, Instant};

use reqwest::Client;
use tokio::sync::{Mutex, Semaphore};

use crate::config::AppConfig;
use crate::error::{AppError, AppResult};
use crate::torn::types::*;

/// Strict rolling-window rate limiter enforcing BOTH Torn's per-IP ceiling (well below 5,000/min)
/// and a conservative per-user ceiling (leaving >80% of each user's 100/min budget free for TornPDA/TornTools).
struct RateLimiter {
    global_cap_per_min: usize,
    per_user_cap_per_min: usize,
    global_window: Mutex<VecDeque<Instant>>,
    user_windows: Mutex<HashMap<i64, VecDeque<Instant>>>,
    concurrency: Arc<Semaphore>,
}

impl RateLimiter {
    fn new(max_concurrent: usize, global_cap_per_min: usize, per_user_cap_per_min: usize) -> Self {
        Self {
            global_cap_per_min,
            per_user_cap_per_min,
            global_window: Mutex::new(VecDeque::new()),
            user_windows: Mutex::new(HashMap::new()),
            concurrency: Arc::new(Semaphore::new(max_concurrent.max(1))),
        }
    }

    /// Acquires both a concurrency permit and rolling 60-second rate budget (waiting politely if full).
    async fn acquire(&self, user_bucket_id: Option<i64>) -> tokio::sync::OwnedSemaphorePermit {
        loop {
            let mut wait_for: Option<Duration> = None;
            let now = Instant::now();
            let cutoff = now - Duration::from_secs(60);

            {
                let mut g = self.global_window.lock().await;
                while g.front().is_some_and(|&t| t < cutoff) {
                    g.pop_front();
                }
                if g.len() >= self.global_cap_per_min {
                    if let Some(&oldest) = g.front() {
                        wait_for = Some(Duration::from_secs(60).saturating_sub(now.duration_since(oldest)));
                    }
                } else if let Some(uid) = user_bucket_id {
                    let mut umap = self.user_windows.lock().await;
                    let uq = umap.entry(uid).or_default();
                    while uq.front().is_some_and(|&t| t < cutoff) {
                        uq.pop_front();
                    }
                    if uq.len() >= self.per_user_cap_per_min {
                        if let Some(&oldest) = uq.front() {
                            wait_for = Some(Duration::from_secs(60).saturating_sub(now.duration_since(oldest)));
                        }
                    } else {
                        g.push_back(now);
                        uq.push_back(now);
                    }
                } else {
                    g.push_back(now);
                }
            }

            if let Some(delay) = wait_for {
                tokio::time::sleep(delay.max(Duration::from_millis(100))).await;
                continue;
            }

            return self
                .concurrency
                .clone()
                .acquire_owned()
                .await
                .expect("Torn rate-limiter semaphore closed");
        }
    }
}

/// Torn City API v2 HTTP client.
/// - Sends keys strictly in `Authorization: ApiKey <key>` header (never in URL query strings).
/// - Always attaches `comment=<configured_tag>` so players see our requests transparently in Torn settings.
/// - Enforces rolling per-user & global IP rate limits.
#[derive(Clone)]
pub struct TornClient {
    http: Client,
    base_url: String,
    comment: String,
    limiter: Arc<RateLimiter>,
}

impl TornClient {
    pub fn from_config(cfg: &AppConfig) -> anyhow::Result<Self> {
        let http = Client::builder()
            .timeout(Duration::from_secs(20))
            .user_agent(format!("PT-Events/{}", env!("CARGO_PKG_VERSION")))
            .build()?;
        Ok(Self {
            http,
            base_url: cfg.torn_api.api_base_url.trim_end_matches('/').to_string(),
            comment: cfg.branding.torn_api_comment.clone(),
            limiter: Arc::new(RateLimiter::new(
                cfg.torn_api.max_concurrent_requests,
                cfg.torn_api.global_max_requests_per_min,
                cfg.torn_api.per_user_max_requests_per_min,
            )),
        })
    }

    async fn get_json(
        &self,
        path: &str,
        query: &[(&str, String)],
        api_key: &str,
        user_bucket_id: Option<i64>,
    ) -> AppResult<serde_json::Value> {
        let _permit = self.limiter.acquire(user_bucket_id).await;

        let url = format!("{}{}", self.base_url, path);
        let mut params: Vec<(&str, String)> = query.to_vec();
        params.push(("comment", self.comment.clone()));

        let resp = self
            .http
            .get(&url)
            .header("Authorization", format!("ApiKey {}", api_key.trim()))
            .header("Accept", "application/json")
            .query(&params)
            .send()
            .await
            .map_err(|e| AppError::TornApi {
                code: -1,
                message: format!("Network error contacting Torn API: {e}"),
            })?;

        let status = resp.status();
        let val: serde_json::Value = resp.json().await.map_err(|e| AppError::TornApi {
            code: -2,
            message: format!("Failed to decode Torn API JSON (HTTP {status}): {e}"),
        })?;

        if let Some(err_obj) = val.get("error")
            && let Ok(detail) = serde_json::from_value::<TornErrorDetail>(err_obj.clone())
        {
            return Err(AppError::TornApi {
                code: detail.code,
                message: detail.error,
            });
        }

        if !status.is_success() {
            return Err(AppError::TornApi {
                code: status.as_u16() as i64,
                message: format!("Unexpected HTTP {status} from Torn API"),
            });
        }

        Ok(val)
    }

    /// Inspects key permissions and owner IDs via `GET /v2/key/info`.
    pub async fn key_info(&self, api_key: &str) -> AppResult<KeyInfo> {
        let val = self.get_json("/v2/key/info", &[], api_key, None).await?;
        parse_key_info(&val).map_err(AppError::Internal)
    }

    /// Fetches authenticated user's basic profile via `GET /v2/user/basic` + optional faction lookup.
    pub async fn user_basic(&self, api_key: &str, key_info: &KeyInfo) -> AppResult<VerifiedTornUser> {
        let val = self
            .get_json("/v2/user/basic", &[], api_key, key_info.user_id)
            .await?;
        let mut user = parse_user_basic(&val, key_info.faction_id).map_err(AppError::Internal)?;

        // If faction name wasn't included in basic profile, fetch public faction basic info
        if let Some(fid) = user.faction_id
            && user.faction_name.is_empty()
            && let Ok(finfo) = self.faction_basic(fid, api_key, key_info.user_id).await
        {
            user.faction_name = finfo.name;
        }
        Ok(user)
    }

    /// Fetches strictly filtered personal logs (`GET /v2/user/log?log=<ids>&from=<ts>`).
    /// REFUSES to call Torn without an explicit non-empty list of log_type_ids (strict data minimization!).
    pub async fn user_logs_filtered(
        &self,
        api_key: &str,
        owner_torn_id: i64,
        log_type_ids: &[i64],
        from_ts: Option<i64>,
        to_ts: Option<i64>,
        nanostamp: Option<&str>,
    ) -> AppResult<TornLogPage> {
        if log_type_ids.is_empty() {
            return Ok(TornLogPage {
                logs: Vec::new(),
                next_nanostamp: nanostamp.map(String::from),
            });
        }
        let log_csv = log_type_ids
            .iter()
            .map(|id| id.to_string())
            .collect::<Vec<_>>()
            .join(",");

        let mut query = vec![
            ("log", log_csv),
            ("limit", "100".to_string()),
        ];
        if let Some(ns) = nanostamp
            && !ns.is_empty()
        {
            query.push(("nanostamp", ns.to_string()));
        } else if let Some(from) = from_ts {
            query.push(("from", from.to_string()));
            if let Some(to) = to_ts {
                query.push(("to", to.to_string()));
            }
        }

        let val = self
            .get_json("/v2/user/log", &query, api_key, Some(owner_torn_id))
            .await?;
        Ok(parse_user_logs(&val))
    }

    pub async fn torn_log_categories(&self, api_key: &str, bucket_uid: Option<i64>) -> AppResult<Vec<TornLogCategory>> {
        let val = self.get_json("/v2/torn/logcategories", &[], api_key, bucket_uid).await?;
        Ok(parse_log_categories(&val))
    }

    pub async fn torn_log_types(&self, api_key: &str, bucket_uid: Option<i64>) -> AppResult<Vec<TornLogType>> {
        let val = self.get_json("/v2/torn/logtypes", &[], api_key, bucket_uid).await?;
        Ok(parse_log_types(&val, None))
    }

    pub async fn torn_log_types_for_category(
        &self,
        category_id: i64,
        api_key: &str,
        bucket_uid: Option<i64>,
    ) -> AppResult<Vec<TornLogType>> {
        let path = format!("/v2/torn/{category_id}/logtypes");
        let val = self.get_json(&path, &[], api_key, bucket_uid).await?;
        Ok(parse_log_types(&val, Some(category_id)))
    }

    pub async fn torn_items(&self, api_key: &str, bucket_uid: Option<i64>) -> AppResult<Vec<TornItemInfo>> {
        let val = self.get_json("/v2/torn/items", &[], api_key, bucket_uid).await?;
        Ok(parse_items(&val))
    }

    pub async fn faction_basic(
        &self,
        faction_id: i64,
        api_key: &str,
        bucket_uid: Option<i64>,
    ) -> AppResult<FactionBasicInfo> {
        let path = format!("/v2/faction/{faction_id}/basic");
        let val = self.get_json(&path, &[], api_key, bucket_uid).await?;
        Ok(parse_faction_basic(&val, faction_id))
    }

    pub async fn faction_members(
        &self,
        faction_id: i64,
        api_key: &str,
        bucket_uid: Option<i64>,
    ) -> AppResult<Vec<FactionMemberInfo>> {
        let path = format!("/v2/faction/{faction_id}/members");
        let val = self
            .get_json(&path, &[("striptags", "true".to_string())], api_key, bucket_uid)
            .await?;
        Ok(parse_faction_members(&val))
    }
}
