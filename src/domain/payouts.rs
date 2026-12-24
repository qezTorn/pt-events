use std::collections::BTreeMap;

use crate::domain::models::PayoutRow;
use crate::torn::types::TornLogEntry;

/// Standard Torn log type IDs for sending items to another player (`4103` = Item send, `4102` = Item send/receive variants).
pub const TORN_ITEM_SEND_LOG_IDS: &[i64] = &[4102, 4103];

#[derive(Debug, Clone, Default)]
pub struct FactionCashBucket {
    pub faction_id: Option<i64>,
    pub faction_name: String,
    pub total_cash: i64,
    pub unclaimed_cash: i64,
    pub claimed_cash: i64,
    pub paid_cash: i64,
    pub rows: Vec<PayoutRow>,
}

#[derive(Debug, Clone, Default)]
pub struct EventAccountingSummary {
    pub budget_cash: i64,
    pub total_awarded_cash: i64,
    pub remaining_budget_cash: i64,
    pub unclaimed_cash: i64,
    pub claimed_cash: i64,
    pub paid_cash: i64,
    pub total_item_rows: usize,
    pub verified_item_rows: usize,
    pub paid_or_verified_rows: usize,
    pub active_rows: usize,
    pub faction_cash_buckets: Vec<FactionCashBucket>,
}

/// Computes full financial accounting & groups cash payouts by recipient faction (for per-faction HQ vault transfers).
pub fn summarize_accounting(budget_cash: i64, payouts: &[PayoutRow]) -> EventAccountingSummary {
    let mut summary = EventAccountingSummary {
        budget_cash,
        ..Default::default()
    };

    let mut buckets: BTreeMap<(Option<i64>, String), FactionCashBucket> = BTreeMap::new();

    for p in payouts {
        if p.status == "cancelled" {
            continue;
        }
        summary.active_rows += 1;
        if matches!(p.status.as_str(), "paid" | "verified") {
            summary.paid_or_verified_rows += 1;
        }

        if p.asset_type == "item" {
            summary.total_item_rows += 1;
            if p.status == "verified" {
                summary.verified_item_rows += 1;
            }
        }

        if p.asset_type == "cash" {
            summary.total_awarded_cash += p.cash_amount;
            match p.status.as_str() {
                "unclaimed" => summary.unclaimed_cash += p.cash_amount,
                "claimed" => summary.claimed_cash += p.cash_amount,
                "paid" | "verified" => summary.paid_cash += p.cash_amount,
                _ => {}
            }

            let fname = if p.recipient_faction_name.trim().is_empty() {
                p.recipient_faction_id
                    .map(|id| format!("Faction #{id}"))
                    .unwrap_or_else(|| "Unassigned Faction".to_string())
            } else {
                p.recipient_faction_name.clone()
            };

            let bucket = buckets
                .entry((p.recipient_faction_id, fname.clone()))
                .or_insert_with(|| FactionCashBucket {
                    faction_id: p.recipient_faction_id,
                    faction_name: fname,
                    ..Default::default()
                });
            bucket.total_cash += p.cash_amount;
            match p.status.as_str() {
                "unclaimed" => bucket.unclaimed_cash += p.cash_amount,
                "claimed" => bucket.claimed_cash += p.cash_amount,
                "paid" | "verified" => bucket.paid_cash += p.cash_amount,
                _ => {}
            }
            bucket.rows.push(p.clone());
        }
    }

    summary.remaining_budget_cash = summary.budget_cash - summary.total_awarded_cash;
    summary.faction_cash_buckets = buckets.into_values().collect();
    summary
}

/// Generates an HQ-friendly CSV for a specific faction's cash payouts (or all factions when `faction_id` is None).
pub fn export_hq_cash_csv(payouts: &[PayoutRow], faction_filter: Option<i64>) -> String {
    let mut out = String::from("payout_id,recipient_torn_id,recipient_name,faction_id,faction_name,cash_amount,status,reason,payment_ref\n");
    for p in payouts {
        if p.asset_type != "cash" || p.status == "cancelled" {
            continue;
        }
        if let Some(fid) = faction_filter
            && p.recipient_faction_id != Some(fid)
        {
            continue;
        }
        out.push_str(&format!(
            "{},{},{},{},{},{},{},{},{}\n",
            p.id,
            p.recipient_torn_id,
            csv_escape(&p.recipient_name),
            p.recipient_faction_id.map(|x| x.to_string()).unwrap_or_default(),
            csv_escape(&p.recipient_faction_name),
            p.cash_amount,
            csv_escape(&p.status),
            csv_escape(&p.reason),
            csv_escape(&p.payment_ref),
        ));
    }
    out
}

fn csv_escape(s: &str) -> String {
    if s.contains(',') || s.contains('"') || s.contains('\n') {
        format!("\"{}\"", s.replace('"', "\"\""))
    } else {
        s.to_string()
    }
}

/// Matches a pending/claimed item payout row against Torn `user/log` item-send logs.
/// Returns the matching Torn log UUID if a send to `recipient_torn_id` containing `item_id` with qty >= `item_qty`
/// occurred at or after `min_timestamp` and wasn't already claimed by another payout row.
pub fn find_matching_item_send_log(
    payout: &PayoutRow,
    logs: &[TornLogEntry],
    min_timestamp: i64,
    already_used_refs: &std::collections::HashSet<String>,
) -> Option<String> {
    if payout.asset_type != "item" {
        return None;
    }
    let want_item = payout.item_id?;
    let want_qty = payout.item_qty.max(1);

    for log in logs {
        if log.timestamp < min_timestamp || already_used_refs.contains(&log.id) {
            continue;
        }
        // Check receiver matches recipient_torn_id
        let receiver = log
            .data
            .get("receiver")
            .or_else(|| log.data.get("target"))
            .or_else(|| log.data.get("recipient"))
            .and_then(|v| v.as_i64());
        if receiver != Some(payout.recipient_torn_id) {
            continue;
        }

        // Torn item-send logs store either `items: [{"id": X, "qty": Y}]` or `item: X, quantity: Y`
        let mut matched_qty = 0i64;
        if let Some(items) = log.data.get("items").and_then(|v| v.as_array()) {
            for it in items {
                let id = it.get("id").and_then(|v| v.as_i64());
                let qty = it.get("qty").or_else(|| it.get("quantity")).and_then(|v| v.as_i64()).unwrap_or(1);
                if id == Some(want_item) {
                    matched_qty += qty;
                }
            }
        } else if log.data.get("item").and_then(|v| v.as_i64()) == Some(want_item) {
            matched_qty += log
                .data
                .get("quantity")
                .or_else(|| log.data.get("qty"))
                .and_then(|v| v.as_i64())
                .unwrap_or(1);
        }

        if matched_qty >= want_qty {
            return Some(log.id.clone());
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::collections::HashSet;

    #[test]
    fn groups_cash_by_faction_and_verifies_item_send() {
        let p1 = PayoutRow {
            id: 1,
            event_id: 1,
            team_id: Some(1),
            recipient_torn_id: 1001,
            recipient_name: "Alice".into(),
            recipient_faction_id: Some(500),
            recipient_faction_name: "PT Main".into(),
            asset_type: "cash".into(),
            cash_amount: 10_000_000,
            item_id: None,
            item_name: String::new(),
            item_qty: 0,
            custom_label: String::new(),
            reason: "1st Place".into(),
            status: "paid".into(),
            claimed_by_torn_id: Some(9),
            claimed_at: Some(1),
            paid_by_torn_id: Some(9),
            paid_at: Some(2),
            payment_method: "hq_vault".into(),
            payment_ref: "HQ-1".into(),
            created_by_torn_id: 9,
            created_at: 1,
        };
        let p2 = PayoutRow {
            id: 2,
            recipient_torn_id: 1002,
            recipient_name: "Bob".into(),
            recipient_faction_id: Some(501),
            recipient_faction_name: "PT Sub".into(),
            asset_type: "item".into(),
            cash_amount: 0,
            item_id: Some(206),
            item_name: "Xanax".into(),
            item_qty: 5,
            status: "claimed".into(),
            ..p1.clone()
        };

        let acc = summarize_accounting(25_000_000, &[p1, p2.clone()]);
        assert_eq!(acc.total_awarded_cash, 10_000_000);
        assert_eq!(acc.remaining_budget_cash, 15_000_000);
        assert_eq!(acc.faction_cash_buckets.len(), 1);
        assert_eq!(acc.faction_cash_buckets[0].faction_id, Some(500));

        let log = TornLogEntry {
            id: "send-uuid-77".into(),
            timestamp: 1700000500,
            log_type_id: 4103,
            title: "Item send".into(),
            category: "Items".into(),
            data: json!({"receiver": 1002, "items": [{"id": 206, "qty": 5}]}),
        };
        let matched = find_matching_item_send_log(&p2, &[log], 1700000000, &HashSet::new());
        assert_eq!(matched.as_deref(), Some("send-uuid-77"));
    }
}
