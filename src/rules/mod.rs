pub mod evaluator;

use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;

/// Combinator across multiple sub-goals on a single tile.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum RuleCombinator {
    #[default]
    All, // AND: every sub-goal must be satisfied
    Any, // OR: any single sub-goal completes the tile
}

/// How matched log entries / contributions aggregate toward `target_value`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum AggregationKind {
    /// Count total matching occurrences across the team (e.g., "Use 50 Xanax" or "Win 100 attacks")
    #[default]
    Count,
    /// Sum a numeric field from `log.data` across the team (e.g., "Mug $50,000,000 total" via field `money_mugged`)
    SumField,
    /// Any single matching event meets threshold (e.g., "50 beer from a single keg" or "Billfold FHC")
    SingleMatch,
    /// Require N distinct teammates to each reach `per_member_target` (e.g., "5 teammates each complete 10 crimes")
    DistinctMembers,
    /// Count distinct values of a `data` field across the team (e.g., "Find 10 different items in the city")
    DistinctField,
    /// Reach a streak / consecutive run of `target` (either via a numeric `value_field` like Hi-Lo streak or consecutive player matches)
    Streak,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FilterOp {
    Eq,
    Neq,
    Gte,
    Lte,
    Gt,
    Lt,
    Contains,
    InList,
}

/// Filter predicate evaluated against a Torn log's `data` JSON object (supports dot-paths & Torn item arrays).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FieldFilter {
    pub field: String,
    pub op: FilterOp,
    pub value: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SubGoalRule {
    pub label: String,
    /// One or more Torn log type IDs (from `v2/torn/logtypes`). Empty means either manual-only or awaiting catalog resolution.
    #[serde(default)]
    pub log_type_ids: Vec<i64>,
    /// Human-readable Torn log type title hints (e.g. "Attack mug", "Jail bust") used to auto-resolve exact `log_type_ids` from synced Torn catalogs.
    #[serde(default)]
    pub log_type_hints: Vec<String>,
    /// Optional human-readable Torn item name hint (e.g. "Feathery Hotel Coupon", "Xanax") used to auto-resolve an `item == <id>` filter from synced `torn_items`.
    #[serde(default)]
    pub item_name_hint: Option<String>,
    #[serde(default)]
    pub aggregation: AggregationKind,
    /// Optional `data` field name used for `SumField`, `DistinctField`, `Streak`, or quantity extraction (e.g., `money_mugged`, `quantity`, `item`).
    #[serde(default)]
    pub value_field: Option<String>,
    /// Target number needed to complete this sub-goal (or number of distinct members for `DistinctMembers`).
    pub target: f64,
    /// Used only with `DistinctMembers`: threshold each distinct teammate must reach (default 1.0).
    #[serde(default = "default_one")]
    pub per_member_target: f64,
    /// Optional structured predicates on `log.data`.
    #[serde(default)]
    pub filters: Vec<FieldFilter>,
}

fn default_one() -> f64 {
    1.0
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GoalRule {
    #[serde(default)]
    pub combinator: RuleCombinator,
    #[serde(default)]
    pub subgoals: Vec<SubGoalRule>,
}

impl Default for GoalRule {
    fn default() -> Self {
        Self {
            combinator: RuleCombinator::All,
            subgoals: vec![SubGoalRule {
                label: "Complete goal".into(),
                log_type_ids: Vec::new(),
                log_type_hints: Vec::new(),
                item_name_hint: None,
                aggregation: AggregationKind::Count,
                value_field: None,
                target: 1.0,
                per_member_target: 1.0,
                filters: Vec::new(),
            }],
        }
    }
}

impl GoalRule {
    pub fn from_json(raw: &str) -> Self {
        serde_json::from_str(raw).unwrap_or_default()
    }

    pub fn to_json(&self) -> String {
        serde_json::to_string(self).unwrap_or_else(|_| "{}".into())
    }

    /// Returns all unique Torn `log_type_id`s referenced by this rule so the poller ONLY fetches needed logs.
    pub fn referenced_log_type_ids(&self) -> BTreeSet<i64> {
        let mut set = BTreeSet::new();
        for sg in &self.subgoals {
            for &id in &sg.log_type_ids {
                if id > 0 {
                    set.insert(id);
                }
            }
        }
        set
    }

    pub fn is_auto_trackable(&self) -> bool {
        !self.referenced_log_type_ids().is_empty()
    }

    pub fn has_unresolved_hints(&self) -> bool {
        self.subgoals.iter().any(|sg| {
            let missing_log = sg.log_type_ids.is_empty() && !sg.log_type_hints.is_empty();
            let missing_item = sg.item_name_hint.as_deref().is_some_and(|h| !h.trim().is_empty())
                && !sg.filters.iter().any(|f| f.field.eq_ignore_ascii_case("item"));
            missing_log || missing_item
        })
    }

    /// Status label for Events Team UI: `"auto_ready"`, `"needs_catalog"`, or `"manual_only"`.
    pub fn tracking_status(&self) -> &'static str {
        if self.has_unresolved_hints() {
            "needs_catalog"
        } else if self.is_auto_trackable() {
            "auto_ready"
        } else {
            "manual_only"
        }
    }

    /// Scales every sub-goal target by `team_size * per_player_multiplier` (rounded up, min 1)
    /// for `per_player` scaled templates when cloning onto an event.
    pub fn scaled_for_team_size(&self, team_size: usize, per_player_multiplier: f64) -> Self {
        let mut cloned = self.clone();
        let factor = (team_size.max(1) as f64) * per_player_multiplier.max(0.01);
        for sg in &mut cloned.subgoals {
            sg.target = (sg.target * factor).ceil().max(1.0);
        }
        cloned
    }

    /// Resolves `log_type_hints` and `item_name_hint` against synced Torn public catalogs (`torn_log_types`, `torn_items`).
    /// Returns `true` if any ID or filter was added/updated.
    pub fn resolve_against_catalog(
        &mut self,
        log_types: &[(i64, String)],
        items: &[(i64, String)],
    ) -> bool {
        let mut changed = false;

        for sg in &mut self.subgoals {
            if sg.log_type_ids.is_empty() && !sg.log_type_hints.is_empty() {
                let mut resolved: BTreeSet<i64> = BTreeSet::new();
                for hint in &sg.log_type_hints {
                    let h = hint.trim().to_ascii_lowercase();
                    if h.is_empty() {
                        continue;
                    }
                    // Prefer exact title match first; fall back to substring match
                    let exact: Vec<i64> = log_types
                        .iter()
                        .filter(|(_, t)| t.to_ascii_lowercase() == h)
                        .map(|(id, _)| *id)
                        .collect();
                    if !exact.is_empty() {
                        resolved.extend(exact);
                    } else {
                        for (id, t) in log_types {
                            if t.to_ascii_lowercase().contains(&h) {
                                resolved.insert(*id);
                            }
                        }
                    }
                }
                if !resolved.is_empty() {
                    sg.log_type_ids = resolved.into_iter().collect();
                    changed = true;
                }
            }

            if let Some(ref item_hint) = sg.item_name_hint {
                let h = item_hint.trim().to_ascii_lowercase();
                let already_has_item = sg
                    .filters
                    .iter()
                    .any(|f| f.field.eq_ignore_ascii_case("item") && !f.value.trim().is_empty());
                if !h.is_empty() && !already_has_item {
                    let matched_id = items
                        .iter()
                        .find(|(_, name)| name.to_ascii_lowercase() == h)
                        .or_else(|| {
                            items
                                .iter()
                                .find(|(_, name)| name.to_ascii_lowercase().contains(&h))
                        })
                        .map(|(id, _)| *id);

                    if let Some(id) = matched_id {
                        sg.filters.push(FieldFilter {
                            field: "item".into(),
                            op: FilterOp::Eq,
                            value: id.to_string(),
                        });
                        changed = true;
                    }
                }
            }
        }

        changed
    }

    /// Human-readable summary shown on tiles and in the Events Team builder.
    pub fn human_summary(&self) -> String {
        if self.subgoals.is_empty() {
            return "Manual verification".into();
        }
        let sep = match self.combinator {
            RuleCombinator::All => " AND ",
            RuleCombinator::Any => " OR ",
        };
        if self.subgoals.len() > 4 {
            return format!(
                "{} sub-goals ({}) — e.g. {}, {}…",
                self.subgoals.len(),
                if self.combinator == RuleCombinator::All { "ALL" } else { "ANY" },
                self.subgoals[0].label,
                self.subgoals[1].label
            );
        }
        self.subgoals
            .iter()
            .map(|sg| {
                let target_str = format_compact_target(sg.target);
                match sg.aggregation {
                    AggregationKind::Count => format!("{} ({}×)", sg.label, target_str),
                    AggregationKind::SumField => format!("{} (total {})", sg.label, target_str),
                    AggregationKind::SingleMatch => format!("{} (1× drop/hit)", sg.label),
                    AggregationKind::DistinctMembers => {
                        format!(
                            "{} ({} members × {})",
                            sg.label, target_str, sg.per_member_target as i64
                        )
                    }
                    AggregationKind::DistinctField => {
                        format!("{} ({} unique)", sg.label, target_str)
                    }
                    AggregationKind::Streak => {
                        format!("{} ({} streak)", sg.label, target_str)
                    }
                }
            })
            .collect::<Vec<_>>()
            .join(sep)
    }
}

fn format_compact_target(val: f64) -> String {
    if val >= 1_000_000_000.0 && (val % 1_000_000_000.0).abs() < 1e-6 {
        format!("{}B", (val / 1_000_000_000.0) as i64)
    } else if val >= 1_000_000.0 && (val % 1_000_000.0).abs() < 1e-6 {
        format!("{}M", (val / 1_000_000.0) as i64)
    } else if val.fract().abs() < 1e-6 {
        format!("{}", val.round() as i64)
    } else {
        format!("{val:.1}")
    }
}
