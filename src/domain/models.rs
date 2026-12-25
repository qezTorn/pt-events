use serde::{Deserialize, Serialize};
use sqlx::FromRow;

#[derive(Debug, Clone, FromRow, Serialize, Deserialize)]
pub struct User {
    pub torn_id: i64,
    pub name: String,
    pub faction_id: Option<i64>,
    pub faction_name: String,
    pub role: String,
    pub last_login_at: Option<i64>,
}

impl User {
    pub fn is_admin(&self) -> bool {
        self.role == "admin"
    }

    pub fn is_events_team(&self) -> bool {
        self.role == "admin" || self.role == "events_team"
    }
}

#[derive(Debug, Clone, FromRow, Serialize, Deserialize)]
pub struct AllowedFaction {
    pub faction_id: i64,
    pub name: String,
    pub tag: String,
    pub synced_at: Option<i64>,
}

#[derive(Debug, Clone, FromRow, Serialize, Deserialize)]
pub struct Event {
    pub id: i64,
    pub slug: String,
    pub title: String,
    pub description: String,
    pub mode: String,
    pub status: String,
    pub team_mode: String,
    pub fog_of_war: i64,
    pub grid_rows: i64,
    pub grid_cols: i64,
    pub bingo_lockout: i64,
    pub bingo_row_bonus: i64,
    pub bingo_col_bonus: i64,
    pub bingo_diag_bonus: i64,
    pub bingo_blackout_bonus: i64,
    pub battleship_grid_size: i64,
    pub battleship_fleet_json: String,
    pub battleship_hit_points: i64,
    pub battleship_sink_points: i64,
    pub battleship_surviving_ship_points: i64,
    pub starts_at: Option<i64>,
    pub ends_at: Option<i64>,
    pub discord_public_webhook: String,
    pub discord_staff_webhook: String,
    pub budget_cash: i64,
    pub created_by_torn_id: i64,
    pub created_at: i64,
    pub updated_at: i64,
}

impl Event {
    pub fn is_bingo(&self) -> bool {
        self.mode == "bingo"
    }

    pub fn is_battleship(&self) -> bool {
        self.mode == "battleship"
    }

    pub fn is_board_hidden_for(&self, is_staff: bool) -> bool {
        if is_staff {
            return false;
        }
        self.fog_of_war != 0 && matches!(self.status.as_str(), "draft" | "setup")
    }

    pub fn fleet_lengths(&self) -> Vec<i64> {
        serde_json::from_str(&self.battleship_fleet_json).unwrap_or_else(|_| vec![5, 4, 3, 3, 2])
    }

    pub fn allows_key_opt_in(&self) -> bool {
        matches!(self.status.as_str(), "setup" | "live" | "audit_freeze")
    }

    pub fn allows_sync(&self) -> bool {
        matches!(self.status.as_str(), "live" | "audit_freeze")
    }

    pub fn allows_gameplay_actions(&self) -> bool {
        self.status == "live"
    }
}

#[derive(Debug, Clone, FromRow, Serialize, Deserialize)]
pub struct Team {
    pub id: i64,
    pub event_id: i64,
    pub name: String,
    pub color: String,
    pub faction_id: Option<i64>,
    pub ammo_earned: i64,
    pub ammo_spent: i64,
    pub ammo_manual_adj: i64,
    pub ships_locked: i64,
}

impl Team {
    pub fn ammo_available(&self) -> i64 {
        (self.ammo_earned + self.ammo_manual_adj - self.ammo_spent).max(0)
    }
}

#[derive(Debug, Clone, FromRow, Serialize, Deserialize)]
pub struct TeamMember {
    pub event_id: i64,
    pub team_id: i64,
    pub torn_id: i64,
    pub player_name: String,
    pub payout_faction_id: Option<i64>,
    pub payout_faction_name: String,
    pub team_role: String,
    pub joined_at: i64,
}

impl TeamMember {
    pub fn can_command_team(&self) -> bool {
        matches!(self.team_role.as_str(), "captain" | "officer")
    }
}

#[derive(Debug, Clone, FromRow, Serialize, Deserialize)]
pub struct EventTile {
    pub id: i64,
    pub event_id: i64,
    pub row_idx: i64,
    pub col_idx: i64,
    pub title: String,
    pub description: String,
    pub points: i64,
    pub ammo_reward: i64,
    pub repeatable: i64,
    pub max_completions: Option<i64>,
    pub verification_mode: String,
    pub rule_json: String,
    pub difficulty: String,
    pub weight: i64,
    pub locked_by_team_id: Option<i64>,
    pub locked_at: Option<i64>,
}

#[derive(Debug, Clone, FromRow, Serialize, Deserialize)]
pub struct TeamTileState {
    pub event_id: i64,
    pub team_id: i64,
    pub tile_id: i64,
    pub completions_count: i64,
    pub progress_value: f64,
    pub target_value: f64,
    pub completed_at: Option<i64>,
}

#[derive(Debug, Clone, FromRow, Serialize, Deserialize)]
pub struct EventApiKeyView {
    pub id: i64,
    pub event_id: i64,
    pub torn_id: i64,
    pub key_last4: String,
    pub access_type: String,
    pub full_access_consented: i64,
    pub status: String,
    pub last_error_code: Option<i64>,
    pub last_error_msg: String,
    pub last_sync_at: Option<i64>,
}

#[derive(Debug, Clone, FromRow, Serialize, Deserialize)]
pub struct BattleshipShip {
    pub id: i64,
    pub event_id: i64,
    pub team_id: i64,
    pub ship_index: i64,
    pub ship_name: String,
    pub length: i64,
    pub row_idx: i64,
    pub col_idx: i64,
    pub orientation: String,
}

#[derive(Debug, Clone, FromRow, Serialize, Deserialize)]
pub struct BattleshipShot {
    pub id: i64,
    pub event_id: i64,
    pub attacker_team_id: i64,
    pub target_team_id: i64,
    pub row_idx: i64,
    pub col_idx: i64,
    pub fired_by_torn_id: i64,
    pub is_hit: i64,
    pub hit_ship_id: Option<i64>,
    pub sunk_ship: i64,
    pub fired_at: i64,
}

#[derive(Debug, Clone, FromRow, Serialize, Deserialize)]
pub struct ProofSubmissionView {
    pub id: i64,
    pub event_id: i64,
    pub tile_id: i64,
    pub tile_title: String,
    pub team_id: i64,
    pub team_name: String,
    pub submitted_by_torn_id: i64,
    pub submitted_by_name: String,
    pub subgoal_idx: i64,
    pub claimed_delta: f64,
    pub note: String,
    pub external_url: String,
    pub image_filename: Option<String>,
    pub status: String,
    pub reviewed_by_torn_id: Option<i64>,
    pub review_note: String,
    pub created_at: i64,
}

#[derive(Debug, Clone, FromRow, Serialize, Deserialize)]
pub struct PayoutRow {
    pub id: i64,
    pub event_id: i64,
    pub team_id: Option<i64>,
    pub recipient_torn_id: i64,
    pub recipient_name: String,
    pub recipient_faction_id: Option<i64>,
    pub recipient_faction_name: String,
    pub asset_type: String,
    pub cash_amount: i64,
    pub item_id: Option<i64>,
    pub item_name: String,
    pub item_qty: i64,
    pub custom_label: String,
    pub reason: String,
    pub status: String,
    pub claimed_by_torn_id: Option<i64>,
    pub claimed_at: Option<i64>,
    pub paid_by_torn_id: Option<i64>,
    pub paid_at: Option<i64>,
    pub payment_method: String,
    pub payment_ref: String,
    pub created_by_torn_id: i64,
    pub created_at: i64,
}

#[derive(Debug, Clone, FromRow, Serialize, Deserialize)]
pub struct AuditLogRow {
    pub id: i64,
    pub event_id: Option<i64>,
    pub actor_torn_id: i64,
    pub actor_name: String,
    pub category: String,
    pub action: String,
    pub target_summary: String,
    pub details_json: String,
    pub created_at: i64,
}

#[derive(Debug, Clone, FromRow, Serialize, Deserialize)]
pub struct TileTemplate {
    pub id: i64,
    pub title: String,
    pub description: String,
    pub category_tag: String,
    pub points: i64,
    pub ammo_reward: i64,
    pub repeatable: i64,
    pub verification_mode: String,
    pub rule_json: String,
    pub difficulty: String,
    pub weight: i64,
    pub scaling_mode: String,
    pub scaling_per_player: f64,
    pub recipe_kind: String,
    pub notes: String,
    pub created_by_torn_id: i64,
}

#[derive(Debug, Clone, FromRow, Serialize, Deserialize)]
pub struct ApiTokenRow {
    pub id: i64,
    pub name: String,
    pub token_prefix: String,
    pub scopes: String,
    pub created_by_torn_id: i64,
    pub last_used_at: Option<i64>,
    pub expires_at: Option<i64>,
    pub revoked_at: Option<i64>,
    pub created_at: i64,
}

impl ApiTokenRow {
    pub fn has_scope(&self, needed: &str) -> bool {
        self.scopes
            .split(',')
            .map(str::trim)
            .any(|s| s == needed || s == "*")
    }
}
