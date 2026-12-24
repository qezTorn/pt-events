use serde::{Deserialize, Serialize};
use std::collections::HashMap;

/// Standardized Torn API error payload (`{"error": {"code": N, "error": "..."}}`).
#[derive(Debug, Clone, Deserialize)]
pub struct TornErrorEnvelope {
    pub error: TornErrorDetail,
}

#[derive(Debug, Clone, Deserialize)]
pub struct TornErrorDetail {
    pub code: i64,
    pub error: String,
}

impl TornErrorDetail {
    /// Returns true if Torn requires immediately stopping calls with this key to avoid IP bans.
    pub fn should_pause_key(&self) -> bool {
        matches!(self.code, 1 | 2 | 10 | 13 | 16 | 18)
    }

    /// Returns true if the error is transient and callers should back off rather than revoke.
    pub fn is_transient_backoff(&self) -> bool {
        matches!(self.code, 5 | 8 | 9 | 12 | 14 | 15 | 17)
    }
}

/// Parsed response from `GET /v2/key/info`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct KeyInfo {
    pub access_type: String,
    pub access_level: i64,
    pub user_id: Option<i64>,
    pub faction_id: Option<i64>,
    pub user_selections: Vec<String>,
    pub faction_selections: Vec<String>,
    pub torn_selections: Vec<String>,
}

impl KeyInfo {
    pub fn has_user_selection(&self, sel: &str) -> bool {
        self.user_selections.iter().any(|s| s.eq_ignore_ascii_case(sel))
            || self.is_full_access()
    }

    pub fn is_full_access(&self) -> bool {
        if self.access_type.eq_ignore_ascii_case("Custom") {
            return false;
        }
        self.access_level >= 4 || self.access_type.eq_ignore_ascii_case("Full Access")
    }

    /// Returns true when the key grants permissions strictly beyond `user:basic` and `user:log`.
    pub fn has_excess_tracking_permissions(&self) -> bool {
        if self.is_full_access() {
            return true;
        }
        let extra_user = self.user_selections.iter().any(|s| {
            !matches!(s.to_ascii_lowercase().as_str(), "basic" | "log" | "profile")
        });
        extra_user || !self.faction_selections.is_empty()
    }
}

/// Verified Torn user profile from `GET /v2/user/basic` + `/v2/key/info`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct VerifiedTornUser {
    pub torn_id: i64,
    pub name: String,
    pub faction_id: Option<i64>,
    pub faction_name: String,
}

/// Single personal activity log entry from `GET /v2/user/log`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TornLogEntry {
    pub id: String,
    pub timestamp: i64,
    pub log_type_id: i64,
    pub title: String,
    pub category: String,
    pub data: serde_json::Value,
}

#[derive(Debug, Clone)]
pub struct TornLogPage {
    pub logs: Vec<TornLogEntry>,
    pub next_nanostamp: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TornLogCategory {
    pub id: i64,
    pub title: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TornLogType {
    pub id: i64,
    pub title: String,
    pub category_id: Option<i64>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TornItemInfo {
    pub id: i64,
    pub name: String,
    pub item_type: String,
    pub market_value: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FactionBasicInfo {
    pub id: i64,
    pub name: String,
    pub tag: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FactionMemberInfo {
    pub torn_id: i64,
    pub name: String,
    pub level: i64,
    pub position: String,
    pub status_state: String,
    pub last_action_relative: String,
}

/// Flexible parser for `GET /v2/key/info` JSON.
pub fn parse_key_info(val: &serde_json::Value) -> anyhow::Result<KeyInfo> {
    let root = val.get("info").unwrap_or(val);
    let access = root.get("access").unwrap_or(root);
    let access_type = access
        .get("type")
        .and_then(|v| v.as_str())
        .unwrap_or("Unknown")
        .to_string();
    let access_level = access
        .get("level")
        .and_then(|v| v.as_i64())
        .unwrap_or(0);

    let user_obj = root.get("user");
    let user_id = user_obj.and_then(|u| u.get("id")).and_then(|v| v.as_i64());
    let faction_id = user_obj
        .and_then(|u| u.get("faction_id"))
        .and_then(|v| v.as_i64())
        .filter(|&id| id > 0);

    let selections = root.get("selections");
    let extract_vec = |field: &str| -> Vec<String> {
        selections
            .and_then(|s| s.get(field))
            .and_then(|v| v.as_array())
            .map(|arr| {
                arr.iter()
                    .filter_map(|x| x.as_str().map(String::from))
                    .collect()
            })
            .unwrap_or_default()
    };

    Ok(KeyInfo {
        access_type,
        access_level,
        user_id,
        faction_id,
        user_selections: extract_vec("user"),
        faction_selections: extract_vec("faction"),
        torn_selections: extract_vec("torn"),
    })
}

/// Flexible parser for `GET /v2/user/basic` JSON (supports both v2 nested `profile` and flat formats).
pub fn parse_user_basic(val: &serde_json::Value, fallback_faction_id: Option<i64>) -> anyhow::Result<VerifiedTornUser> {
    let profile = val.get("profile").unwrap_or(val);
    let torn_id = profile
        .get("id")
        .or_else(|| val.get("player_id"))
        .and_then(|v| v.as_i64())
        .ok_or_else(|| anyhow::anyhow!("Torn user/basic response missing player id"))?;
    let name = profile
        .get("name")
        .or_else(|| val.get("name"))
        .and_then(|v| v.as_str())
        .unwrap_or("Unknown")
        .to_string();

    let faction_obj = val.get("faction").or_else(|| profile.get("faction"));
    let faction_id = faction_obj
        .and_then(|f| f.get("id").or_else(|| f.get("faction_id")))
        .and_then(|v| v.as_i64())
        .filter(|&id| id > 0)
        .or(fallback_faction_id);
    let faction_name = faction_obj
        .and_then(|f| f.get("name").or_else(|| f.get("faction_name")))
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string();

    Ok(VerifiedTornUser {
        torn_id,
        name,
        faction_id,
        faction_name,
    })
}

/// Flexible parser for `GET /v2/user/log` JSON (supports both v2 array and v1 map-of-UUIDs).
pub fn parse_user_logs(val: &serde_json::Value) -> TornLogPage {
    let mut logs = Vec::new();
    let next_nanostamp = val
        .get("_metadata")
        .and_then(|m| m.get("nanostamp"))
        .and_then(|v| v.as_str())
        .map(String::from);

    if let Some(log_val) = val.get("log") {
        if let Some(arr) = log_val.as_array() {
            for item in arr {
                if let Some(entry) = parse_single_log(None, item) {
                    logs.push(entry);
                }
            }
        } else if let Some(obj) = log_val.as_object() {
            for (k, item) in obj {
                if let Some(entry) = parse_single_log(Some(k.clone()), item) {
                    logs.push(entry);
                }
            }
        }
    }

    // Sort oldest -> newest for deterministic cursor advancement & rule evaluation
    logs.sort_by_key(|l| (l.timestamp, l.id.clone()));
    TornLogPage {
        logs,
        next_nanostamp,
    }
}

fn parse_single_log(fallback_id: Option<String>, item: &serde_json::Value) -> Option<TornLogEntry> {
    let id = item
        .get("id")
        .and_then(|v| v.as_str())
        .map(String::from)
        .or(fallback_id)?;
    let timestamp = item.get("timestamp").and_then(|v| v.as_i64())?;

    // Torn v2 nests details under `details: { id, title, category }` while v1 has top-level `log`, `title`, `category`
    let details = item.get("details");
    let log_type_id = details
        .and_then(|d| d.get("id"))
        .or_else(|| item.get("log"))
        .and_then(|v| v.as_i64())?;
    let title = details
        .and_then(|d| d.get("title"))
        .or_else(|| item.get("title"))
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string();
    let category = details
        .and_then(|d| d.get("category"))
        .or_else(|| item.get("category"))
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string();
    let data = item
        .get("data")
        .cloned()
        .unwrap_or_else(|| serde_json::Value::Object(serde_json::Map::new()));

    Some(TornLogEntry {
        id,
        timestamp,
        log_type_id,
        title,
        category,
        data,
    })
}

pub fn parse_log_categories(val: &serde_json::Value) -> Vec<TornLogCategory> {
    let mut out = Vec::new();
    if let Some(node) = val.get("logcategories") {
        if let Some(arr) = node.as_array() {
            for item in arr {
                if let (Some(id), Some(title)) = (
                    item.get("id").and_then(|v| v.as_i64()),
                    item.get("title").and_then(|v| v.as_str()),
                ) {
                    out.push(TornLogCategory {
                        id,
                        title: title.to_string(),
                    });
                }
            }
        } else if let Some(obj) = node.as_object() {
            for (k, v) in obj {
                if let (Ok(id), Some(title)) = (
                    k.parse::<i64>(),
                    v.get("title").and_then(|x| x.as_str()).or_else(|| v.as_str()),
                ) {
                    out.push(TornLogCategory {
                        id,
                        title: title.to_string(),
                    });
                }
            }
        }
    }
    out.sort_by(|a, b| a.title.cmp(&b.title));
    out
}

pub fn parse_log_types(val: &serde_json::Value, forced_category_id: Option<i64>) -> Vec<TornLogType> {
    let mut out = Vec::new();
    if let Some(node) = val.get("logtypes") {
        if let Some(arr) = node.as_array() {
            for item in arr {
                if let (Some(id), Some(title)) = (
                    item.get("id").and_then(|v| v.as_i64()),
                    item.get("title").and_then(|v| v.as_str()),
                ) {
                    let cat_id = forced_category_id.or_else(|| {
                        item.get("category_id")
                            .or_else(|| item.get("category"))
                            .and_then(|v| v.as_i64())
                    });
                    out.push(TornLogType {
                        id,
                        title: title.to_string(),
                        category_id: cat_id,
                    });
                }
            }
        } else if let Some(obj) = node.as_object() {
            for (k, v) in obj {
                if let (Ok(id), Some(title)) = (
                    k.parse::<i64>(),
                    v.get("title").and_then(|x| x.as_str()).or_else(|| v.as_str()),
                ) {
                    out.push(TornLogType {
                        id,
                        title: title.to_string(),
                        category_id: forced_category_id,
                    });
                }
            }
        }
    }
    out.sort_by_key(|t| t.id);
    out
}

pub fn parse_items(val: &serde_json::Value) -> Vec<TornItemInfo> {
    let mut out = Vec::new();
    if let Some(node) = val.get("items") {
        if let Some(arr) = node.as_array() {
            for item in arr {
                if let (Some(id), Some(name)) = (
                    item.get("id").and_then(|v| v.as_i64()),
                    item.get("name").and_then(|v| v.as_str()),
                ) {
                    let item_type = item.get("type").and_then(|v| v.as_str()).unwrap_or("").to_string();
                    let market_value = item
                        .get("value")
                        .and_then(|v| v.get("market_price"))
                        .or_else(|| item.get("market_value"))
                        .and_then(|v| v.as_i64())
                        .unwrap_or(0);
                    out.push(TornItemInfo {
                        id,
                        name: name.to_string(),
                        item_type,
                        market_value,
                    });
                }
            }
        } else if let Some(obj) = node.as_object() {
            for (k, item) in obj {
                if let (Ok(id), Some(name)) = (k.parse::<i64>(), item.get("name").and_then(|v| v.as_str())) {
                    let item_type = item.get("type").and_then(|v| v.as_str()).unwrap_or("").to_string();
                    let market_value = item
                        .get("market_value")
                        .and_then(|v| v.as_i64())
                        .unwrap_or(0);
                    out.push(TornItemInfo {
                        id,
                        name: name.to_string(),
                        item_type,
                        market_value,
                    });
                }
            }
        }
    }
    out.sort_by(|a, b| a.name.cmp(&b.name));
    out
}

pub fn parse_faction_basic(val: &serde_json::Value, fallback_id: i64) -> FactionBasicInfo {
    let root = val.get("basic").unwrap_or(val);
    let id = root
        .get("id")
        .or_else(|| root.get("ID"))
        .and_then(|v| v.as_i64())
        .unwrap_or(fallback_id);
    let name = root
        .get("name")
        .and_then(|v| v.as_str())
        .unwrap_or("Unknown Faction")
        .to_string();
    let tag = root
        .get("tag")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string();
    FactionBasicInfo { id, name, tag }
}

pub fn parse_faction_members(val: &serde_json::Value) -> Vec<FactionMemberInfo> {
    let mut out = Vec::new();
    if let Some(node) = val.get("members") {
        if let Some(arr) = node.as_array() {
            for m in arr {
                if let Some(info) = parse_member_node(None, m) {
                    out.push(info);
                }
            }
        } else if let Some(obj) = node.as_object() {
            let map: HashMap<String, &serde_json::Value> = obj.iter().map(|(k, v)| (k.clone(), v)).collect();
            for (k, m) in map {
                if let Ok(id) = k.parse::<i64>()
                    && let Some(info) = parse_member_node(Some(id), m)
                {
                    out.push(info);
                }
            }
        }
    }
    out.sort_by(|a, b| a.name.to_lowercase().cmp(&b.name.to_lowercase()));
    out
}

fn parse_member_node(fallback_id: Option<i64>, m: &serde_json::Value) -> Option<FactionMemberInfo> {
    let torn_id = m.get("id").and_then(|v| v.as_i64()).or(fallback_id)?;
    let name = m.get("name").and_then(|v| v.as_str())?.to_string();
    let level = m.get("level").and_then(|v| v.as_i64()).unwrap_or(0);
    let position = m.get("position").and_then(|v| v.as_str()).unwrap_or("").to_string();
    let status_state = m
        .get("status")
        .and_then(|s| s.get("state"))
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string();
    let last_action_relative = m
        .get("last_action")
        .and_then(|l| l.get("relative"))
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string();
    Some(FactionMemberInfo {
        torn_id,
        name,
        level,
        position,
        status_state,
        last_action_relative,
    })
}
