use crate::torn::types::KeyInfo;

/// Official Torn API Terms of Service 5-field disclosure rows required on every page accepting a key.
#[derive(Debug, Clone, Copy)]
pub struct TosDisclosure {
    pub context_title: &'static str,
    pub data_storage: &'static str,
    pub data_sharing: &'static str,
    pub purpose_of_use: &'static str,
    pub key_storage_and_sharing: &'static str,
    pub key_access_level: &'static str,
}

pub fn login_tos() -> TosDisclosure {
    TosDisclosure {
        context_title: "Sign-In Key (One-Time Verification — Never Stored)",
        data_storage: "Only your Torn ID, player name, and faction ID are stored in our session database so you can access PT family events.",
        data_sharing: "Your name and team placement are visible to authenticated members of the PT faction family on this site. Never shared with third parties.",
        purpose_of_use: "Authenticating your Torn identity and verifying membership in an allowed PT family faction.",
        key_storage_and_sharing: "NOT STORED. Your login API key is verified once against api.torn.com, used to issue an HttpOnly session cookie, and immediately discarded from memory. Never logged or shared.",
        key_access_level: "Public / Custom (user:basic only). Recommended: create a dedicated Custom key with only user:basic.",
    }
}

pub fn event_tracking_tos() -> TosDisclosure {
    TosDisclosure {
        context_title: "Opt-In Event Tracking Key (Per-Event, Encrypted, Auto-Purged)",
        data_storage: "Only minimal event-matched progress records (log UUID for deduplication, timestamp, tile ID, numeric delta, short match summary) are saved. Unrelated personal logs are NEVER fetched or stored.",
        data_sharing: "Event contribution progress is shown to authenticated PT family members participating in the event. Events Team can view matched event-log summaries for dispute auditing. Never shared outside this server.",
        purpose_of_use: "Automatically tracking your team's progress on active PT Bingo and Battleship event goals via filtered v2/user/log queries.",
        key_storage_and_sharing: "Encrypted at rest with AES-256-GCM (per-record nonce), decrypted in memory only during filtered api.torn.com polls, never logged or returned to browsers, never shared. You can revoke & purge it in one click anytime, and all event keys are automatically purged when the event is archived.",
        key_access_level: "Custom key with ONLY user:basic and user:log (recommended via our one-click link). Full Access keys are discouraged and require explicit consent.",
    }
}

pub fn staff_item_verify_tos() -> TosDisclosure {
    TosDisclosure {
        context_title: "Events Team On-Demand Item Payout Verification Key (Never Stored)",
        data_storage: "Only matched item-send log UUIDs and verification timestamps are saved on the corresponding payout ledger row.",
        data_sharing: "Verification status and log UUID are visible to Events Team and Admins in the event payout audit ledger.",
        purpose_of_use: "Verifying that an item prize was sent in Torn to the winning player after the event ended.",
        key_storage_and_sharing: "NOT STORED. Used strictly for this single filtered v2/user/log item-send query and immediately zeroized from memory. Never written to disk, logged, or shared.",
        key_access_level: "Custom key with ONLY user:log (recommended via our one-click link).",
    }
}

/// Builds Torn's official one-click Custom API Key creation link (`preferences.php#tab=api?step=addNewKey...`).
pub fn build_custom_key_url(title: &str, user_selections: &[&str]) -> String {
    let encoded_title = urlencoding::encode(title);
    let user_csv = user_selections.join(",");
    format!(
        "https://www.torn.com/preferences.php#tab=api?step=addNewKey&title={encoded_title}&user={user_csv}"
    )
}

pub fn login_custom_key_url(app_name: &str) -> String {
    build_custom_key_url(&format!("{app_name} Login"), &["basic"])
}

pub fn tracking_custom_key_url(app_name: &str) -> String {
    build_custom_key_url(&format!("{app_name} Tracking"), &["basic", "log"])
}

pub fn item_verify_custom_key_url(app_name: &str) -> String {
    build_custom_key_url(&format!("{app_name} Item Verify"), &["log"])
}

/// Validates whether a key is suitable for event log tracking and flags if explicit Full Access consent is required.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TrackingKeyCheck {
    OkLeastPrivilege,
    NeedsFullAccessConsent { reason: String },
    InsufficientPermissions { reason: String },
}

pub fn evaluate_tracking_key(info: &KeyInfo) -> TrackingKeyCheck {
    if !info.has_user_selection("log") {
        return TrackingKeyCheck::InsufficientPermissions {
            reason: format!(
                "This key (access type: '{}') does not include `user:log`. Please create a Custom key with `user:basic,log` using the one-click link.",
                info.access_type
            ),
        };
    }
    if info.has_excess_tracking_permissions() {
        return TrackingKeyCheck::NeedsFullAccessConsent {
            reason: format!(
                "This key is '{}' and grants more permissions than PT Events needs (only `user:basic,log` is required). We strongly recommend creating a least-privilege Custom key instead, or you must explicitly acknowledge and consent to storing this broader key for this event.",
                info.access_type
            ),
        };
    }
    TrackingKeyCheck::OkLeastPrivilege
}
