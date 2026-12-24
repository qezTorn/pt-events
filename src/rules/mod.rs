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
    /// Any single matching event meets threshold (e.g., "Find a Boxing Gloves" or "Single mug >= $5,000,000")
    SingleMatch,
    /// Require N distinct teammates to each reach `per_member_target` (e.g., "5 teammates each complete 10 crimes")
    DistinctMembers,
    /// Count distinct values of a `data` field across the team (e.g., "Find 10 different items in the city")
    DistinctField,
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
    /// One or more Torn log type IDs (from `v2/torn/logtypes`). Empty means manual-only sub-goal.
    #[serde(default)]
    pub log_type_ids: Vec<i64>,
    #[serde(default)]
    pub aggregation: AggregationKind,
    /// Optional `data` field name used for `SumField`, `DistinctField`, or quantity extraction (e.g., `money`, `quantity`, `item`).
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

    /// Human-readable summary shown on tiles and in the Events Team builder.
    pub fn human_summary(&self) -> String {
        if self.subgoals.is_empty() {
            return "Manual verification".into();
        }
        let sep = match self.combinator {
            RuleCombinator::All => " AND ",
            RuleCombinator::Any => " OR ",
        };
        self.subgoals
            .iter()
            .map(|sg| {
                let target_str = if sg.target.fract() == 0.0 {
                    format!("{}", sg.target as i64)
                } else {
                    format!("{:.1}", sg.target)
                };
                match sg.aggregation {
                    AggregationKind::Count => format!("{} ({}x)", sg.label, target_str),
                    AggregationKind::SumField => format!("{} (total {})", sg.label, target_str),
                    AggregationKind::SingleMatch => format!("{} (any 1 match)", sg.label),
                    AggregationKind::DistinctMembers => {
                        format!(
                            "{} ({} members × {})",
                            sg.label, target_str, sg.per_member_target as i64
                        )
                    }
                    AggregationKind::DistinctField => {
                        format!("{} ({} unique)", sg.label, target_str)
                    }
                }
            })
            .collect::<Vec<_>>()
            .join(sep)
    }
}
