use std::collections::{HashMap, HashSet};

use crate::rules::{AggregationKind, FieldFilter, FilterOp, GoalRule, RuleCombinator, SubGoalRule};
use crate::torn::types::TornLogEntry;

/// Result of matching a single Torn log entry against a single SubGoalRule.
#[derive(Debug, Clone)]
pub struct MatchedContribution {
    pub subgoal_idx: usize,
    pub delta_value: f64,
    pub distinct_key: Option<String>,
    pub summary: String,
}

/// Contribution row abstraction fed into the pure tile progress evaluator.
#[derive(Debug, Clone)]
pub struct EvalContribution {
    pub subgoal_idx: usize,
    pub torn_id: i64,
    pub delta_value: f64,
    pub distinct_key: Option<String>,
}

/// Evaluated tile progress for one team.
#[derive(Debug, Clone)]
pub struct TileEvaluation {
    pub completions_count: i64,
    pub progress_value: f64,
    pub target_value: f64,
    pub subgoal_progress: Vec<(f64, f64)>,
}

/// Checks if a single Torn log matches any sub-goals of a tile's `GoalRule`.
pub fn match_log_against_rule(log: &TornLogEntry, rule: &GoalRule) -> Vec<MatchedContribution> {
    let mut matches = Vec::new();
    for (idx, sg) in rule.subgoals.iter().enumerate() {
        if sg.log_type_ids.is_empty() || !sg.log_type_ids.contains(&log.log_type_id) {
            continue;
        }
        if !sg.filters.iter().all(|f| eval_filter(&log.data, f)) {
            continue;
        }

        let (delta_value, distinct_key) = extract_delta_and_key(log, sg);
        if delta_value <= 0.0 && matches!(sg.aggregation, AggregationKind::SumField) {
            continue;
        }

        let summary = format!(
            "{} (+{})",
            if log.title.is_empty() {
                sg.label.clone()
            } else {
                log.title.clone()
            },
            format_num(delta_value)
        );
        matches.push(MatchedContribution {
            subgoal_idx: idx,
            delta_value,
            distinct_key,
            summary,
        });
    }
    matches
}

fn format_num(v: f64) -> String {
    if v.fract().abs() < 1e-9 {
        format!("{}", v.round() as i64)
    } else {
        format!("{v:.2}")
    }
}

fn extract_delta_and_key(log: &TornLogEntry, sg: &SubGoalRule) -> (f64, Option<String>) {
    match sg.aggregation {
        AggregationKind::Count | AggregationKind::SingleMatch | AggregationKind::DistinctMembers => {
            // If an explicit quantity field is configured (e.g. `quantity` or `items.qty`), use it; else 1.0
            let delta = sg
                .value_field
                .as_deref()
                .filter(|s| !s.trim().is_empty())
                .and_then(|f| extract_number(&log.data, f))
                .unwrap_or(1.0);
            (delta, None)
        }
        AggregationKind::SumField => {
            let field = sg.value_field.as_deref().unwrap_or("quantity");
            let delta = extract_number(&log.data, field).unwrap_or(1.0);
            (delta, None)
        }
        AggregationKind::DistinctField => {
            let field = sg.value_field.as_deref().unwrap_or("item");
            let key = extract_strings(&log.data, field).into_iter().next();
            (1.0, key)
        }
        AggregationKind::Streak => {
            // If a numeric streak field exists on the log (e.g. Hi-Lo streak), capture its value;
            // otherwise count 1 per consecutive matching event.
            let delta = sg
                .value_field
                .as_deref()
                .filter(|s| !s.trim().is_empty())
                .and_then(|f| extract_number(&log.data, f))
                .unwrap_or(1.0);
            (delta, None)
        }
    }
}

/// Evaluates a predicate against Torn's flexible `log.data` JSON structure.
/// Handles nested dot paths (e.g. `items.id`), direct numbers/strings, and Torn's `items: [{"id": 206, "qty": 1}]` array pattern!
pub fn eval_filter(data: &serde_json::Value, filter: &FieldFilter) -> bool {
    let field = filter.field.trim();
    if field.is_empty() {
        return true;
    }
    let values = extract_strings(data, field);
    if values.is_empty() {
        return false;
    }

    match filter.op {
        FilterOp::Eq => values
            .iter()
            .any(|v| v.eq_ignore_ascii_case(filter.value.trim())),
        FilterOp::Neq => values
            .iter()
            .all(|v| !v.eq_ignore_ascii_case(filter.value.trim())),
        FilterOp::Contains => {
            let needle = filter.value.trim().to_ascii_lowercase();
            values.iter().any(|v| v.to_ascii_lowercase().contains(&needle))
        }
        FilterOp::InList => {
            let allowed: Vec<&str> = filter
                .value
                .split(',')
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .collect();
            values
                .iter()
                .any(|v| allowed.iter().any(|a| v.eq_ignore_ascii_case(a)))
        }
        FilterOp::Gte | FilterOp::Lte | FilterOp::Gt | FilterOp::Lt => {
            let Ok(target) = filter.value.trim().parse::<f64>() else {
                return false;
            };
            values.iter().filter_map(|v| v.parse::<f64>().ok()).any(|n| match filter.op {
                FilterOp::Gte => n >= target,
                FilterOp::Lte => n <= target,
                FilterOp::Gt => n > target,
                FilterOp::Lt => n < target,
                _ => false,
            })
        }
    }
}

fn extract_number(data: &serde_json::Value, field: &str) -> Option<f64> {
    extract_strings(data, field)
        .into_iter()
        .filter_map(|s| s.parse::<f64>().ok())
        .reduce(|a, b| a + b)
}

/// Extracts stringified values from `data` for `field`.
/// Special Torn convenience: if `field` is `"item"` and `data` has `items: [{"id": 206, "qty": 1}]`,
/// we automatically extract every item's `id`!
fn extract_strings(data: &serde_json::Value, field: &str) -> Vec<String> {
    let mut out = Vec::new();
    let parts: Vec<&str> = field.split('.').collect();
    collect_path(data, &parts, &mut out);

    // Convenience fallback for Torn log `items` arrays when Events Team filters on `item` or `quantity`
    if out.is_empty() && field.eq_ignore_ascii_case("item") {
        collect_path(data, &["items", "id"], &mut out);
    }
    if out.is_empty() && field.eq_ignore_ascii_case("quantity") {
        collect_path(data, &["items", "qty"], &mut out);
    }
    out
}

fn collect_path(node: &serde_json::Value, parts: &[&str], out: &mut Vec<String>) {
    if parts.is_empty() {
        match node {
            serde_json::Value::String(s) => out.push(s.clone()),
            serde_json::Value::Number(n) => out.push(n.to_string()),
            serde_json::Value::Bool(b) => out.push(b.to_string()),
            serde_json::Value::Array(arr) => {
                for item in arr {
                    collect_path(item, &[], out);
                }
            }
            _ => {}
        }
        return;
    }

    match node {
        serde_json::Value::Object(map) => {
            if let Some(next) = map.get(parts[0]) {
                collect_path(next, &parts[1..], out);
            }
        }
        serde_json::Value::Array(arr) => {
            for item in arr {
                collect_path(item, parts, out);
            }
        }
        _ => {}
    }
}

/// Evaluates all contributions for a single `(team, tile)` pair into progress and completion count.
pub fn evaluate_tile(
    rule: &GoalRule,
    contributions: &[EvalContribution],
    repeatable: bool,
    max_completions: Option<i64>,
) -> TileEvaluation {
    if rule.subgoals.is_empty() {
        let total: f64 = contributions.iter().map(|c| c.delta_value).sum();
        let comps = if repeatable {
            let raw = total.floor().max(0.0) as i64;
            max_completions.map(|m| raw.min(m)).unwrap_or(raw)
        } else if total >= 1.0 {
            1
        } else {
            0
        };
        return TileEvaluation {
            completions_count: comps,
            progress_value: total.max(0.0),
            target_value: 1.0,
            subgoal_progress: vec![(total.max(0.0), 1.0)],
        };
    }

    let mut sg_results: Vec<(f64, f64, i64)> = Vec::with_capacity(rule.subgoals.len());

    for (idx, sg) in rule.subgoals.iter().enumerate() {
        let target = sg.target.max(0.0001);
        let relevant: Vec<&EvalContribution> = contributions
            .iter()
            .filter(|c| c.subgoal_idx == idx)
            .collect();

        let (progress, completions) = match sg.aggregation {
            AggregationKind::Count | AggregationKind::SumField => {
                let sum: f64 = relevant.iter().map(|c| c.delta_value).sum::<f64>().max(0.0);
                let comps = (sum / target).floor() as i64;
                (sum, comps)
            }
            AggregationKind::SingleMatch => {
                let count = relevant.iter().filter(|c| c.delta_value > 0.0).count() as f64;
                let comps = (count / target).floor() as i64;
                (count, comps)
            }
            AggregationKind::DistinctMembers => {
                let mut by_member: HashMap<i64, f64> = HashMap::new();
                for c in relevant {
                    *by_member.entry(c.torn_id).or_default() += c.delta_value;
                }
                let qualified = by_member
                    .values()
                    .filter(|&&v| v >= sg.per_member_target.max(0.0001))
                    .count() as f64;
                let comps = if qualified >= target { 1 } else { 0 };
                (qualified, comps)
            }
            AggregationKind::DistinctField => {
                let mut keys: HashSet<String> = HashSet::new();
                for c in relevant {
                    if let Some(ref k) = c.distinct_key
                        && !k.is_empty()
                    {
                        keys.insert(k.clone());
                    }
                }
                let unique = keys.len() as f64;
                let comps = (unique / target).floor() as i64;
                (unique, comps)
            }
            AggregationKind::Streak => {
                if sg.value_field.as_deref().is_some_and(|s| !s.trim().is_empty()) {
                    // Best single recorded streak across any teammate (e.g. Hi-Lo streak >= 25)
                    let best = relevant
                        .iter()
                        .map(|c| c.delta_value)
                        .fold(0.0_f64, f64::max);
                    let comps = relevant.iter().filter(|c| c.delta_value >= target).count() as i64;
                    (best, comps)
                } else {
                    // Highest per-member consecutive/accumulated streak count
                    let mut by_member: HashMap<i64, f64> = HashMap::new();
                    for c in relevant {
                        *by_member.entry(c.torn_id).or_default() += c.delta_value;
                    }
                    let best = by_member.values().copied().fold(0.0_f64, f64::max);
                    let comps = by_member
                        .values()
                        .map(|&v| (v / target).floor() as i64)
                        .sum();
                    (best, comps)
                }
            }
        };

        sg_results.push((progress, target, completions));
    }

    let raw_completions = match rule.combinator {
        RuleCombinator::All => sg_results.iter().map(|x| x.2).min().unwrap_or(0),
        RuleCombinator::Any => sg_results.iter().map(|x| x.2).sum(),
    };

    let completions_count = if repeatable {
        let c = raw_completions.max(0);
        max_completions.map(|m| c.min(m)).unwrap_or(c)
    } else if raw_completions >= 1 {
        1
    } else {
        0
    };

    // Representative progress/target for single-bar tile rendering
    let (progress_value, target_value) = if sg_results.len() == 1 {
        (sg_results[0].0, sg_results[0].1)
    } else {
        match rule.combinator {
            RuleCombinator::All => {
                let done = sg_results.iter().filter(|x| x.2 >= 1).count() as f64;
                (done, sg_results.len() as f64)
            }
            RuleCombinator::Any => {
                // Best percentage sub-goal
                sg_results
                    .iter()
                    .max_by(|a, b| (a.0 / a.1).partial_cmp(&(b.0 / b.1)).unwrap_or(std::cmp::Ordering::Equal))
                    .map(|x| (x.0, x.1))
                    .unwrap_or((0.0, 1.0))
            }
        }
    };

    TileEvaluation {
        completions_count,
        progress_value,
        target_value,
        subgoal_progress: sg_results.into_iter().map(|(p, t, _)| (p, t)).collect(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn sample_log(log_type_id: i64, data: serde_json::Value) -> TornLogEntry {
        TornLogEntry {
            id: "uuid-1".into(),
            timestamp: 1700000000,
            log_type_id,
            title: "Item use".into(),
            category: "Items".into(),
            data,
        }
    }

    #[test]
    fn matches_torn_item_array_and_sums() {
        let rule = GoalRule {
            combinator: RuleCombinator::All,
            subgoals: vec![SubGoalRule {
                label: "Use 50 Xanax".into(),
                log_type_ids: vec![2290],
                log_type_hints: vec![],
                item_name_hint: None,
                aggregation: AggregationKind::Count,
                value_field: None,
                target: 50.0,
                per_member_target: 1.0,
                filters: vec![FieldFilter {
                    field: "item".into(),
                    op: FilterOp::Eq,
                    value: "206".into(),
                }],
            }],
        };

        let log_xan = sample_log(2290, json!({"items": [{"id": 206, "qty": 1}]}));
        let log_other = sample_log(2290, json!({"items": [{"id": 197, "qty": 1}]}));

        assert_eq!(match_log_against_rule(&log_xan, &rule).len(), 1);
        assert_eq!(match_log_against_rule(&log_other, &rule).len(), 0);
    }

    #[test]
    fn evaluates_distinct_members_and_repeatable_tasks() {
        let rule = GoalRule {
            combinator: RuleCombinator::All,
            subgoals: vec![SubGoalRule {
                label: "3 teammates do 2 crimes each".into(),
                log_type_ids: vec![9005],
                log_type_hints: vec![],
                item_name_hint: None,
                aggregation: AggregationKind::DistinctMembers,
                value_field: None,
                target: 3.0,
                per_member_target: 2.0,
                filters: vec![],
            }],
        };

        let contribs = vec![
            EvalContribution { subgoal_idx: 0, torn_id: 1, delta_value: 2.0, distinct_key: None },
            EvalContribution { subgoal_idx: 0, torn_id: 2, delta_value: 1.0, distinct_key: None },
            EvalContribution { subgoal_idx: 0, torn_id: 2, delta_value: 1.0, distinct_key: None },
            EvalContribution { subgoal_idx: 0, torn_id: 3, delta_value: 1.0, distinct_key: None },
        ];
        let eval1 = evaluate_tile(&rule, &contribs, false, None);
        assert_eq!(eval1.completions_count, 0);
        assert_eq!(eval1.progress_value, 2.0);

        let mut contribs2 = contribs;
        contribs2.push(EvalContribution { subgoal_idx: 0, torn_id: 3, delta_value: 1.0, distinct_key: None });
        let eval2 = evaluate_tile(&rule, &contribs2, false, None);
        assert_eq!(eval2.completions_count, 1);
        assert_eq!(eval2.progress_value, 3.0);
    }

    #[test]
    fn evaluates_or_combinator_and_numeric_filter() {
        let rule = GoalRule {
            combinator: RuleCombinator::Any,
            subgoals: vec![
                SubGoalRule {
                    label: "Single mug >= 5M".into(),
                    log_type_ids: vec![8155],
                    log_type_hints: vec![],
                    item_name_hint: None,
                    aggregation: AggregationKind::SingleMatch,
                    value_field: None,
                    target: 1.0,
                    per_member_target: 1.0,
                    filters: vec![FieldFilter {
                        field: "money_mugged".into(),
                        op: FilterOp::Gte,
                        value: "5000000".into(),
                    }],
                },
                SubGoalRule {
                    label: "Find Boxing Gloves".into(),
                    log_type_ids: vec![5360],
                    log_type_hints: vec![],
                    item_name_hint: None,
                    aggregation: AggregationKind::SingleMatch,
                    value_field: None,
                    target: 1.0,
                    per_member_target: 1.0,
                    filters: vec![FieldFilter {
                        field: "item".into(),
                        op: FilterOp::Eq,
                        value: "330".into(),
                    }],
                },
            ],
        };

        let small_mug = sample_log(8155, json!({"money_mugged": 100000}));
        let big_mug = sample_log(8155, json!({"money_mugged": 7500000}));
        assert!(match_log_against_rule(&small_mug, &rule).is_empty());
        let matched = match_log_against_rule(&big_mug, &rule);
        assert_eq!(matched.len(), 1);
        assert_eq!(matched[0].subgoal_idx, 0);

        let eval = evaluate_tile(
            &rule,
            &[EvalContribution {
                subgoal_idx: 0,
                torn_id: 10,
                delta_value: 1.0,
                distinct_key: None,
            }],
            false,
            None,
        );
        assert_eq!(eval.completions_count, 1);
    }

    #[test]
    fn resolves_catalog_hints_and_evaluates_streak() {
        let mut rule = GoalRule {
            combinator: RuleCombinator::All,
            subgoals: vec![SubGoalRule {
                label: "Hi-Lo 25 in a row".into(),
                log_type_ids: vec![],
                log_type_hints: vec!["Casino high-low win".into()],
                item_name_hint: None,
                aggregation: AggregationKind::Streak,
                value_field: Some("streak".into()),
                target: 25.0,
                per_member_target: 1.0,
                filters: vec![],
            }],
        };
        assert_eq!(rule.tracking_status(), "needs_catalog");
        let changed = rule.resolve_against_catalog(
            &[(8462, "Casino high-low win".into())],
            &[(206, "Xanax".into())],
        );
        assert!(changed);
        assert_eq!(rule.tracking_status(), "auto_ready");
        assert_eq!(rule.subgoals[0].log_type_ids, vec![8462]);

        let eval = evaluate_tile(
            &rule,
            &[
                EvalContribution { subgoal_idx: 0, torn_id: 1, delta_value: 18.0, distinct_key: None },
                EvalContribution { subgoal_idx: 0, torn_id: 2, delta_value: 25.0, distinct_key: None },
            ],
            false,
            None,
        );
        assert_eq!(eval.progress_value, 25.0);
        assert_eq!(eval.completions_count, 1);
    }
}
