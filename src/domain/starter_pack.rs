use serde::{Deserialize, Serialize};
use sqlx::SqlitePool;

use crate::rules::{AggregationKind, FieldFilter, FilterOp, GoalRule, RuleCombinator, SubGoalRule};

/// All 11 official Torn City international travel destinations (for 1-click batch tile generation).
pub const TORN_TRAVEL_DESTINATIONS: &[(&str, &str)] = &[
    ("Mexico", "Mexico"),
    ("Cayman Islands", "Cayman Islands"),
    ("Canada", "Canada"),
    ("Hawaii", "Hawaii"),
    ("United Kingdom", "United Kingdom"),
    ("Argentina", "Argentina"),
    ("Switzerland", "Switzerland"),
    ("Japan", "Japan"),
    ("China", "China"),
    ("UAE", "UAE"),
    ("South Africa", "South Africa"),
];

/// Full 13-item Torn Museum Plushie Set (item names resolved to exact Torn IDs on catalog sync).
pub const TORN_PLUSHIE_SET: &[&str] = &[
    "Sheep Plushie",
    "Teddy Bear Plushie",
    "Kitten Plushie",
    "Jaguar Plushie",
    "Wolverine Plushie",
    "Nessie Plushie",
    "Red Fox Plushie",
    "Monkey Plushie",
    "Chamois Plushie",
    "Panda Plushie",
    "Lion Plushie",
    "Camel Plushie",
    "Stingray Plushie",
];

/// Full 11-item Torn Museum Flower Set (item names resolved to exact Torn IDs on catalog sync).
pub const TORN_FLOWER_SET: &[&str] = &[
    "Dahlia",
    "Orchid",
    "African Violet",
    "Cherry Blossom",
    "Peony",
    "Ceibo Flower",
    "Edelweiss",
    "Crocus",
    "Heather",
    "Tribulus Omanense",
    "Banana Orchid",
];

/// Portable JSON schema for importing/exporting Tile Library templates (UI & `/api/v1/templates/bulk`).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TileTemplateInput {
    pub title: String,
    #[serde(default)]
    pub description: String,
    #[serde(default = "default_category")]
    pub category_tag: String,
    #[serde(default = "default_points")]
    pub points: i64,
    #[serde(default = "default_ammo")]
    pub ammo_reward: i64,
    #[serde(default)]
    pub repeatable: bool,
    #[serde(default = "default_ver_mode")]
    pub verification_mode: String,
    #[serde(default = "default_difficulty")]
    pub difficulty: String,
    #[serde(default = "default_weight")]
    pub weight: i64,
    #[serde(default = "default_scaling_mode")]
    pub scaling_mode: String,
    #[serde(default = "default_scaling_mult")]
    pub scaling_per_player: f64,
    #[serde(default = "default_recipe")]
    pub recipe_kind: String,
    #[serde(default)]
    pub notes: String,
    pub rule: GoalRule,
}

fn default_category() -> String { "General".into() }
fn default_points() -> i64 { 10 }
fn default_ammo() -> i64 { 1 }
fn default_ver_mode() -> String { "hybrid".into() }
fn default_difficulty() -> String { "medium".into() }
fn default_weight() -> i64 { 2 }
fn default_scaling_mode() -> String { "fixed".into() }
fn default_scaling_mult() -> f64 { 1.0 }
fn default_recipe() -> String { "custom".into() }

fn sg(
    label: &str,
    log_ids: Vec<i64>,
    log_hints: &[&str],
    item_hint: Option<&str>,
    aggregation: AggregationKind,
    value_field: Option<&str>,
    target: f64,
    filters: Vec<FieldFilter>,
) -> SubGoalRule {
    SubGoalRule {
        label: label.into(),
        log_type_ids: log_ids,
        log_type_hints: log_hints.iter().map(|s| (*s).to_string()).collect(),
        item_name_hint: item_hint.map(String::from),
        aggregation,
        value_field: value_field.map(String::from),
        target,
        per_member_target: 1.0,
        filters,
    }
}

fn filter(field: &str, op: FilterOp, value: &str) -> FieldFilter {
    FieldFilter {
        field: field.into(),
        op,
        value: value.into(),
    }
}

/// Generates 11 travel destination tiles (one per Torn international destination).
pub fn build_all_travel_destination_templates(flights: i64) -> Vec<TileTemplateInput> {
    let flights = flights.max(1);
    TORN_TRAVEL_DESTINATIONS
        .iter()
        .map(|(display, match_val)| {
            let (diff, weight, ammo, pts) = match *display {
                "Mexico" | "Cayman Islands" | "Canada" => ("easy", 2, 1, 10),
                "Hawaii" | "United Kingdom" | "Argentina" | "Switzerland" => ("medium", 3, 2, 15),
                _ => ("hard", 4, 2, 20),
            };
            TileTemplateInput {
                title: format!("Fly {flights}× to {display}"),
                description: format!("Complete {flights} team flights arriving in {display}."),
                category_tag: "Travel".into(),
                points: pts,
                ammo_reward: ammo,
                repeatable: false,
                verification_mode: "hybrid".into(),
                difficulty: diff.into(),
                weight,
                scaling_mode: "fixed".into(),
                scaling_per_player: 1.0,
                recipe_kind: "travel_runs".into(),
                notes: "Auto-resolves Travel arrive log on catalog sync.".into(),
                rule: GoalRule {
                    combinator: RuleCombinator::All,
                    subgoals: vec![sg(
                        &format!("Arrive in {display}"),
                        vec![],
                        &["Travel arrive"],
                        None,
                        AggregationKind::Count,
                        None,
                        flights as f64,
                        vec![filter("destination", FilterOp::Contains, match_val)],
                    )],
                },
            }
        })
        .collect()
}

/// Curated PT Faction Family Starter Pack derived directly from the "Pt Battleship ideas" brainstorm sheet.
/// Covers Combat, Crimes 2.0, Travel, Casino & RNG, Jail & Missions, Market & Items, Progression & Racing, and PT Classics.
pub fn pt_starter_pack() -> Vec<TileTemplateInput> {
    let mut list = vec![
        // ================= COMBAT =================
        TileTemplateInput {
            title: "Team Mug Haul ($50M)".into(),
            description: "Mug a combined $50,000,000 across your team during the event.".into(),
            category_tag: "Combat".into(),
            points: 15,
            ammo_reward: 2,
            repeatable: false,
            verification_mode: "hybrid".into(),
            difficulty: "medium".into(),
            weight: 3,
            scaling_mode: "fixed".into(),
            scaling_per_player: 1.0,
            recipe_kind: "cumulative_value".into(),
            notes: "Adjust cash target to match team size & event length.".into(),
            rule: GoalRule {
                combinator: RuleCombinator::All,
                subgoals: vec![sg(
                    "Total Cash Mugged",
                    vec![],
                    &["Attack mug"],
                    None,
                    AggregationKind::SumField,
                    Some("money_mugged"),
                    50_000_000.0,
                    vec![],
                )],
            },
        },
        TileTemplateInput {
            title: "Kill an NPC".into(),
            description: "Land a winning finishing hit on any Torn Loot NPC (Duke, Leslie, Jimmy, Fernando, Tiny, etc.).".into(),
            category_tag: "Combat".into(),
            points: 20,
            ammo_reward: 2,
            repeatable: false,
            verification_mode: "hybrid".into(),
            difficulty: "hard".into(),
            weight: 4,
            scaling_mode: "fixed".into(),
            scaling_per_player: 1.0,
            recipe_kind: "action_count".into(),
            notes: "NPC Torn IDs: Duke [4], Jimmy [19], Fernando [20], Tiny [21], Leslie [15], Scrooge [10].".into(),
            rule: GoalRule {
                combinator: RuleCombinator::All,
                subgoals: vec![sg(
                    "Defeat Torn NPC",
                    vec![],
                    &["Attack leave", "Attack hospitalize", "Attack mug"],
                    None,
                    AggregationKind::SingleMatch,
                    None,
                    1.0,
                    vec![filter("defender", FilterOp::InList, "4,10,15,17,19,20,21")],
                )],
            },
        },
        TileTemplateInput {
            title: "Loot an NPC".into(),
            description: "Participate in an NPC loot fight and receive an item drop from a Torn NPC.".into(),
            category_tag: "Combat".into(),
            points: 15,
            ammo_reward: 2,
            repeatable: false,
            verification_mode: "hybrid".into(),
            difficulty: "medium".into(),
            weight: 3,
            scaling_mode: "fixed".into(),
            scaling_per_player: 1.0,
            recipe_kind: "container_pull".into(),
            notes: "Auto-resolves NPC loot receive log or verify via screenshot.".into(),
            rule: GoalRule {
                combinator: RuleCombinator::All,
                subgoals: vec![sg(
                    "Receive NPC Loot Drop",
                    vec![],
                    &["NPC loot", "Loot receive"],
                    None,
                    AggregationKind::SingleMatch,
                    None,
                    1.0,
                    vec![],
                )],
            },
        },
        TileTemplateInput {
            title: "Hold the Line (200 Defends)".into(),
            description: "Score 200 successful defends as a team.".into(),
            category_tag: "Combat".into(),
            points: 20,
            ammo_reward: 3,
            repeatable: false,
            verification_mode: "hybrid".into(),
            difficulty: "hard".into(),
            weight: 4,
            scaling_mode: "per_player".into(),
            scaling_per_player: 10.0,
            recipe_kind: "action_count".into(),
            notes: "Scales cleanly with team size (default 200 total or 10 per player).".into(),
            rule: GoalRule {
                combinator: RuleCombinator::All,
                subgoals: vec![sg(
                    "Successful Defends",
                    vec![],
                    &["Attack defend"],
                    None,
                    AggregationKind::Count,
                    None,
                    200.0,
                    vec![],
                )],
            },
        },
        TileTemplateInput {
            title: "Instant Retal (10 Retaliations)".into(),
            description: "Complete 10 retaliation hits during the event.".into(),
            category_tag: "Combat".into(),
            points: 15,
            ammo_reward: 2,
            repeatable: false,
            verification_mode: "hybrid".into(),
            difficulty: "medium".into(),
            weight: 3,
            scaling_mode: "fixed".into(),
            scaling_per_player: 1.0,
            recipe_kind: "action_count".into(),
            notes: "Tracks retaliation attacks or verify via faction attack log screenshot.".into(),
            rule: GoalRule {
                combinator: RuleCombinator::All,
                subgoals: vec![sg(
                    "Retaliation Hits",
                    vec![],
                    &["Attack hospitalize", "Attack leave", "Attack mug"],
                    None,
                    AggregationKind::Count,
                    None,
                    10.0,
                    vec![filter("retaliation", FilterOp::Eq, "1")],
                )],
            },
        },
        TileTemplateInput {
            title: "Bounty Hunter ($10M Claimed)".into(),
            description: "Claim $10,000,000 total value in bounties across the team.".into(),
            category_tag: "Combat".into(),
            points: 15,
            ammo_reward: 2,
            repeatable: false,
            verification_mode: "hybrid".into(),
            difficulty: "medium".into(),
            weight: 3,
            scaling_mode: "fixed".into(),
            scaling_per_player: 1.0,
            recipe_kind: "cumulative_value".into(),
            notes: "Sums bounty reward field from Torn Bounty claim logs.".into(),
            rule: GoalRule {
                combinator: RuleCombinator::All,
                subgoals: vec![sg(
                    "Bounty Value Claimed",
                    vec![],
                    &["Bounty claim"],
                    None,
                    AggregationKind::SumField,
                    Some("reward"),
                    10_000_000.0,
                    vec![],
                )],
            },
        },

        // ================= CRIMES 2.0 =================
        TileTemplateInput {
            title: "Dispose 25 Dead Bodies".into(),
            description: "Successfully complete 25 Dead Body disposal jobs in Crimes 2.0.".into(),
            category_tag: "Crimes 2.0".into(),
            points: 15,
            ammo_reward: 2,
            repeatable: false,
            verification_mode: "hybrid".into(),
            difficulty: "medium".into(),
            weight: 3,
            scaling_mode: "fixed".into(),
            scaling_per_player: 1.0,
            recipe_kind: "action_count".into(),
            notes: "Crimes 2.0 Disposal — Dead Body.".into(),
            rule: GoalRule {
                combinator: RuleCombinator::All,
                subgoals: vec![sg(
                    "Dead Bodies Disposed",
                    vec![],
                    &["Crime success"],
                    None,
                    AggregationKind::Count,
                    None,
                    25.0,
                    vec![filter("crime", FilterOp::Contains, "Dead Body")],
                )],
            },
        },
        TileTemplateInput {
            title: "Pickpocket 50 Police Officers".into(),
            description: "Successfully pickpocket 50 cops in Crimes 2.0 Pickpocketing.".into(),
            category_tag: "Crimes 2.0".into(),
            points: 15,
            ammo_reward: 2,
            repeatable: false,
            verification_mode: "hybrid".into(),
            difficulty: "medium".into(),
            weight: 3,
            scaling_mode: "fixed".into(),
            scaling_per_player: 1.0,
            recipe_kind: "action_count".into(),
            notes: "Crimes 2.0 Pickpocketing — Police Officer.".into(),
            rule: GoalRule {
                combinator: RuleCombinator::All,
                subgoals: vec![sg(
                    "Pickpocket Police Officer",
                    vec![],
                    &["Crime success"],
                    None,
                    AggregationKind::Count,
                    None,
                    50.0,
                    vec![filter("crime", FilterOp::Contains, "Police")],
                )],
            },
        },
        TileTemplateInput {
            title: "Xanax from a Cyclist".into(),
            description: "Score a Xanax drop while pickpocketing a Cyclist!".into(),
            category_tag: "Crimes 2.0".into(),
            points: 20,
            ammo_reward: 2,
            repeatable: false,
            verification_mode: "hybrid".into(),
            difficulty: "rng".into(),
            weight: 4,
            scaling_mode: "fixed".into(),
            scaling_per_player: 1.0,
            recipe_kind: "container_pull".into(),
            notes: "Matches Crime success with Cyclist + Xanax item ID (206).".into(),
            rule: GoalRule {
                combinator: RuleCombinator::All,
                subgoals: vec![sg(
                    "Xanax Pickpocketed from Cyclist",
                    vec![],
                    &["Crime success"],
                    Some("Xanax"),
                    AggregationKind::SingleMatch,
                    None,
                    1.0,
                    vec![
                        filter("crime", FilterOp::Contains, "Cyclist"),
                        filter("item", FilterOp::Eq, "206"),
                    ],
                )],
            },
        },
        TileTemplateInput {
            title: "Billfold → Feathery Hotel Coupon".into(),
            description: "Open a Billfold and pull a Feathery Hotel Coupon (FHC).".into(),
            category_tag: "Crimes 2.0".into(),
            points: 25,
            ammo_reward: 3,
            repeatable: false,
            verification_mode: "hybrid".into(),
            difficulty: "rng".into(),
            weight: 5,
            scaling_mode: "fixed".into(),
            scaling_per_player: 1.0,
            recipe_kind: "container_pull".into(),
            notes: "Auto-resolves Item open + Feathery Hotel Coupon item ID on catalog sync.".into(),
            rule: GoalRule {
                combinator: RuleCombinator::All,
                subgoals: vec![sg(
                    "Pull FHC from Billfold",
                    vec![],
                    &["Item open", "Supply pack open"],
                    Some("Feathery Hotel Coupon"),
                    AggregationKind::SingleMatch,
                    None,
                    1.0,
                    vec![],
                )],
            },
        },
        TileTemplateInput {
            title: "Billfold → Business Class Ticket".into(),
            description: "Open a Billfold and pull a Business Class Ticket (BCT).".into(),
            category_tag: "Crimes 2.0".into(),
            points: 25,
            ammo_reward: 3,
            repeatable: false,
            verification_mode: "hybrid".into(),
            difficulty: "rng".into(),
            weight: 5,
            scaling_mode: "fixed".into(),
            scaling_per_player: 1.0,
            recipe_kind: "container_pull".into(),
            notes: "Auto-resolves Business Class Ticket item ID on catalog sync.".into(),
            rule: GoalRule {
                combinator: RuleCombinator::All,
                subgoals: vec![sg(
                    "Pull BCT from Billfold",
                    vec![],
                    &["Item open", "Supply pack open"],
                    Some("Business Class Ticket"),
                    AggregationKind::SingleMatch,
                    None,
                    1.0,
                    vec![],
                )],
            },
        },
        TileTemplateInput {
            title: "Zip Wallet → Ecstasy".into(),
            description: "Open a Zip Wallet and pull Ecstasy.".into(),
            category_tag: "Crimes 2.0".into(),
            points: 10,
            ammo_reward: 1,
            repeatable: false,
            verification_mode: "hybrid".into(),
            difficulty: "easy".into(),
            weight: 2,
            scaling_mode: "fixed".into(),
            scaling_per_player: 1.0,
            recipe_kind: "container_pull".into(),
            notes: "Auto-resolves Ecstasy item ID on catalog sync.".into(),
            rule: GoalRule {
                combinator: RuleCombinator::All,
                subgoals: vec![sg(
                    "Pull Ecstasy from Zip Wallet",
                    vec![],
                    &["Item open", "Supply pack open"],
                    Some("Ecstasy"),
                    AggregationKind::SingleMatch,
                    None,
                    1.0,
                    vec![],
                )],
            },
        },
        TileTemplateInput {
            title: "Zip Wallet → Cannabis".into(),
            description: "Open a Zip Wallet and pull Cannabis.".into(),
            category_tag: "Crimes 2.0".into(),
            points: 10,
            ammo_reward: 1,
            repeatable: false,
            verification_mode: "hybrid".into(),
            difficulty: "easy".into(),
            weight: 2,
            scaling_mode: "fixed".into(),
            scaling_per_player: 1.0,
            recipe_kind: "container_pull".into(),
            notes: "Auto-resolves Cannabis item ID on catalog sync.".into(),
            rule: GoalRule {
                combinator: RuleCombinator::All,
                subgoals: vec![sg(
                    "Pull Cannabis from Zip Wallet",
                    vec![],
                    &["Item open", "Supply pack open"],
                    Some("Cannabis"),
                    AggregationKind::SingleMatch,
                    None,
                    1.0,
                    vec![],
                )],
            },
        },
        TileTemplateInput {
            title: "Zip Wallet → Medical Bill".into(),
            description: "Open a Zip Wallet and pull a Medical Bill.".into(),
            category_tag: "Crimes 2.0".into(),
            points: 10,
            ammo_reward: 1,
            repeatable: false,
            verification_mode: "hybrid".into(),
            difficulty: "easy".into(),
            weight: 2,
            scaling_mode: "fixed".into(),
            scaling_per_player: 1.0,
            recipe_kind: "container_pull".into(),
            notes: "Auto-resolves Medical Bill item ID on catalog sync.".into(),
            rule: GoalRule {
                combinator: RuleCombinator::All,
                subgoals: vec![sg(
                    "Pull Medical Bill from Zip Wallet",
                    vec![],
                    &["Item open", "Supply pack open"],
                    Some("Medical Bill"),
                    AggregationKind::SingleMatch,
                    None,
                    1.0,
                    vec![],
                )],
            },
        },
        TileTemplateInput {
            title: "Clutch → Knife".into(),
            description: "Open a Clutch and pull a Knife.".into(),
            category_tag: "Crimes 2.0".into(),
            points: 10,
            ammo_reward: 1,
            repeatable: false,
            verification_mode: "hybrid".into(),
            difficulty: "easy".into(),
            weight: 2,
            scaling_mode: "fixed".into(),
            scaling_per_player: 1.0,
            recipe_kind: "container_pull".into(),
            notes: "Auto-resolves Knife item ID on catalog sync.".into(),
            rule: GoalRule {
                combinator: RuleCombinator::All,
                subgoals: vec![sg(
                    "Pull Knife from Clutch",
                    vec![],
                    &["Item open", "Supply pack open"],
                    Some("Knife"),
                    AggregationKind::SingleMatch,
                    None,
                    1.0,
                    vec![],
                )],
            },
        },
        TileTemplateInput {
            title: "Clutch → Taser".into(),
            description: "Open a Clutch and pull a Taser.".into(),
            category_tag: "Crimes 2.0".into(),
            points: 15,
            ammo_reward: 1,
            repeatable: false,
            verification_mode: "hybrid".into(),
            difficulty: "medium".into(),
            weight: 3,
            scaling_mode: "fixed".into(),
            scaling_per_player: 1.0,
            recipe_kind: "container_pull".into(),
            notes: "Auto-resolves Taser item ID on catalog sync.".into(),
            rule: GoalRule {
                combinator: RuleCombinator::All,
                subgoals: vec![sg(
                    "Pull Taser from Clutch",
                    vec![],
                    &["Item open", "Supply pack open"],
                    Some("Taser"),
                    AggregationKind::SingleMatch,
                    None,
                    1.0,
                    vec![],
                )],
            },
        },
        TileTemplateInput {
            title: "Trigger 10 Crime Uniques".into(),
            description: "Trigger 10 Crimes 2.0 unique outcomes across your team.".into(),
            category_tag: "Crimes 2.0".into(),
            points: 15,
            ammo_reward: 2,
            repeatable: false,
            verification_mode: "hybrid".into(),
            difficulty: "medium".into(),
            weight: 3,
            scaling_mode: "per_player".into(),
            scaling_per_player: 0.5,
            recipe_kind: "action_count".into(),
            notes: "Scales well with team size (e.g. 0.5 unique per player).".into(),
            rule: GoalRule {
                combinator: RuleCombinator::All,
                subgoals: vec![sg(
                    "Crime Unique Outcomes",
                    vec![],
                    &["Crime unique"],
                    None,
                    AggregationKind::Count,
                    None,
                    10.0,
                    vec![],
                )],
            },
        },
        TileTemplateInput {
            title: "Gain 25 Crime Skill Levels".into(),
            description: "Gain 25 combined Crimes 2.0 skill level-ups across the team.".into(),
            category_tag: "Crimes 2.0".into(),
            points: 15,
            ammo_reward: 2,
            repeatable: false,
            verification_mode: "hybrid".into(),
            difficulty: "medium".into(),
            weight: 3,
            scaling_mode: "per_player".into(),
            scaling_per_player: 1.0,
            recipe_kind: "action_count".into(),
            notes: "Encourages newer & mid-level members to grind Crimes 2.0.".into(),
            rule: GoalRule {
                combinator: RuleCombinator::All,
                subgoals: vec![sg(
                    "Crime Skill Level Ups",
                    vec![],
                    &["Crime skill"],
                    None,
                    AggregationKind::Count,
                    None,
                    25.0,
                    vec![],
                )],
            },
        },

        // ================= TRAVEL =================
        TileTemplateInput {
            title: "Fly 10× to Cayman Islands".into(),
            description: "Complete 10 flights to Cayman Islands. (Tip: use the Travel Batch Generator to create all 11 destinations in 1 click!)".into(),
            category_tag: "Travel".into(),
            points: 10,
            ammo_reward: 1,
            repeatable: false,
            verification_mode: "hybrid".into(),
            difficulty: "easy".into(),
            weight: 2,
            scaling_mode: "fixed".into(),
            scaling_per_player: 1.0,
            recipe_kind: "travel_runs".into(),
            notes: "Use 'Generate All 11 Travel Destinations' in Tile Library to expand all countries.".into(),
            rule: GoalRule {
                combinator: RuleCombinator::All,
                subgoals: vec![sg(
                    "Arrive in Cayman Islands",
                    vec![],
                    &["Travel arrive"],
                    None,
                    AggregationKind::Count,
                    None,
                    10.0,
                    vec![filter("destination", FilterOp::Contains, "Cayman")],
                )],
            },
        },
        TileTemplateInput {
            title: "Fly to Complete a Plushie Set".into(),
            description: "Buy abroad all 13 Torn Museum Plushies during the event (scales cleanly with team size!).".into(),
            category_tag: "Travel".into(),
            points: 20,
            ammo_reward: 3,
            repeatable: false,
            verification_mode: "hybrid".into(),
            difficulty: "medium".into(),
            weight: 4,
            scaling_mode: "per_player".into(),
            scaling_per_player: 0.25,
            recipe_kind: "item_set".into(),
            notes: "13-item Plushie Set; auto-resolves all 13 item IDs on catalog sync. Scales to team size!".into(),
            rule: GoalRule {
                combinator: RuleCombinator::All,
                subgoals: TORN_PLUSHIE_SET
                    .iter()
                    .map(|name| {
                        sg(
                            name,
                            vec![],
                            &["Item buy abroad", "Travel buy"],
                            Some(name),
                            AggregationKind::SumField,
                            Some("quantity"),
                            1.0,
                            vec![],
                        )
                    })
                    .collect(),
            },
        },
        TileTemplateInput {
            title: "Fly to Complete a Flower Set".into(),
            description: "Buy abroad all 11 Torn Museum Flowers during the event (scales cleanly with team size!).".into(),
            category_tag: "Travel".into(),
            points: 20,
            ammo_reward: 3,
            repeatable: false,
            verification_mode: "hybrid".into(),
            difficulty: "medium".into(),
            weight: 4,
            scaling_mode: "per_player".into(),
            scaling_per_player: 0.25,
            recipe_kind: "item_set".into(),
            notes: "11-item Flower Set; auto-resolves all 11 item IDs on catalog sync. Scales to team size!".into(),
            rule: GoalRule {
                combinator: RuleCombinator::All,
                subgoals: TORN_FLOWER_SET
                    .iter()
                    .map(|name| {
                        sg(
                            name,
                            vec![],
                            &["Item buy abroad", "Travel buy"],
                            Some(name),
                            AggregationKind::SumField,
                            Some("quantity"),
                            1.0,
                            vec![],
                        )
                    })
                    .collect(),
            },
        },
        TileTemplateInput {
            title: "Fly to Complete a Point Set".into(),
            description: "Fly abroad to gather a complete Museum artifact/point set (scales to # of players).".into(),
            category_tag: "Travel".into(),
            points: 25,
            ammo_reward: 3,
            repeatable: false,
            verification_mode: "hybrid".into(),
            difficulty: "hard".into(),
            weight: 4,
            scaling_mode: "per_player".into(),
            scaling_per_player: 0.25,
            recipe_kind: "manual".into(),
            notes: "Specify Museum set type (Medieval Coins / Vairocana / Quran / Senet) or verify via Museum exchange log.".into(),
            rule: GoalRule {
                combinator: RuleCombinator::All,
                subgoals: vec![sg(
                    "Museum Point Set Exchanges",
                    vec![],
                    &["Museum exchange"],
                    None,
                    AggregationKind::Count,
                    None,
                    1.0,
                    vec![],
                )],
            },
        },
        TileTemplateInput {
            title: "Fly for a Meteor Fragment".into(),
            description: "Acquire Meteor Fragment(s) via travel/expedition (scales to # of players).".into(),
            category_tag: "Travel".into(),
            points: 15,
            ammo_reward: 2,
            repeatable: false,
            verification_mode: "hybrid".into(),
            difficulty: "medium".into(),
            weight: 3,
            scaling_mode: "per_player".into(),
            scaling_per_player: 0.25,
            recipe_kind: "container_pull".into(),
            notes: "Verify via travel buy/find log or screenshot.".into(),
            rule: GoalRule {
                combinator: RuleCombinator::All,
                subgoals: vec![sg(
                    "Obtain Meteor Fragment",
                    vec![],
                    &["Item buy abroad", "Item find"],
                    Some("Meteor"),
                    AggregationKind::Count,
                    None,
                    1.0,
                    vec![],
                )],
            },
        },
        TileTemplateInput {
            title: "Hunt a Tiger in South Africa".into(),
            description: "Fly to South Africa and successfully hunt a Tiger (or verify hunting log screenshot).".into(),
            category_tag: "Travel".into(),
            points: 15,
            ammo_reward: 2,
            repeatable: false,
            verification_mode: "hybrid".into(),
            difficulty: "medium".into(),
            weight: 3,
            scaling_mode: "fixed".into(),
            scaling_per_player: 1.0,
            recipe_kind: "action_count".into(),
            notes: "Auto-resolves Hunting log; screenshot proof fallback if Torn doesn't distinguish species in log data.".into(),
            rule: GoalRule {
                combinator: RuleCombinator::All,
                subgoals: vec![sg(
                    "Hunt a Tiger",
                    vec![],
                    &["Hunting"],
                    None,
                    AggregationKind::SingleMatch,
                    None,
                    1.0,
                    vec![],
                )],
            },
        },

        // ================= CASINO & RNG =================
        TileTemplateInput {
            title: "Poker Score Merit Push (7.7M)".into(),
            description: "Gain 7,700,000+ poker score across the team (encourages Poker merit progress!).".into(),
            category_tag: "Casino & RNG".into(),
            points: 20,
            ammo_reward: 3,
            repeatable: false,
            verification_mode: "hybrid".into(),
            difficulty: "hard".into(),
            weight: 4,
            scaling_mode: "fixed".into(),
            scaling_per_player: 1.0,
            recipe_kind: "cumulative_value".into(),
            notes: "From voicechat brainstorm: 7.7m in 38 hours benchmark. Supports Casino Poker win logs + screenshot proof.".into(),
            rule: GoalRule {
                combinator: RuleCombinator::All,
                subgoals: vec![sg(
                    "Poker Score Gained",
                    vec![],
                    &["Casino poker win"],
                    None,
                    AggregationKind::SumField,
                    Some("money_won"),
                    7_700_000.0,
                    vec![],
                )],
            },
        },
        TileTemplateInput {
            title: "Slots: Gunfight or Better".into(),
            description: "Hit Gunfight (or any higher jackpot tier) on the Casino Slot Machine.".into(),
            category_tag: "Casino & RNG".into(),
            points: 20,
            ammo_reward: 2,
            repeatable: false,
            verification_mode: "hybrid".into(),
            difficulty: "rng".into(),
            weight: 4,
            scaling_mode: "fixed".into(),
            scaling_per_player: 1.0,
            recipe_kind: "container_pull".into(),
            notes: "Hybrid verification recommended (screenshot or Casino slots win log).".into(),
            rule: GoalRule {
                combinator: RuleCombinator::All,
                subgoals: vec![sg(
                    "Slots Gunfight+",
                    vec![],
                    &["Casino slots win"],
                    None,
                    AggregationKind::SingleMatch,
                    None,
                    1.0,
                    vec![],
                )],
            },
        },
        TileTemplateInput {
            title: "High-Low: 25 in a Row".into(),
            description: "Reach a streak of 25 consecutive correct calls in Casino High-Low.".into(),
            category_tag: "Casino & RNG".into(),
            points: 25,
            ammo_reward: 3,
            repeatable: false,
            verification_mode: "hybrid".into(),
            difficulty: "rng".into(),
            weight: 5,
            scaling_mode: "fixed".into(),
            scaling_per_player: 1.0,
            recipe_kind: "streak".into(),
            notes: "Tracks Casino high-low streak >= 25 or screenshot proof.".into(),
            rule: GoalRule {
                combinator: RuleCombinator::All,
                subgoals: vec![sg(
                    "High-Low Streak",
                    vec![],
                    &["Casino high-low"],
                    None,
                    AggregationKind::Streak,
                    Some("streak"),
                    25.0,
                    vec![],
                )],
            },
        },
        TileTemplateInput {
            title: "Spin the Wheel (Prize Hit)".into(),
            description: "Spin Leslie's Wheel of Lame/Mediocrity/Awesome and hit the chosen event prize.".into(),
            category_tag: "Casino & RNG".into(),
            points: 10,
            ammo_reward: 1,
            repeatable: false,
            verification_mode: "hybrid".into(),
            difficulty: "easy".into(),
            weight: 2,
            scaling_mode: "fixed".into(),
            scaling_per_player: 1.0,
            recipe_kind: "action_count".into(),
            notes: "Set specific wheel prize in description or filter before launch.".into(),
            rule: GoalRule {
                combinator: RuleCombinator::All,
                subgoals: vec![sg(
                    "Spin Casino Wheel",
                    vec![],
                    &["Casino spin"],
                    None,
                    AggregationKind::Count,
                    None,
                    10.0,
                    vec![],
                )],
            },
        },
        TileTemplateInput {
            title: "50 Beer from a Single Keg".into(),
            description: "Open a Keg of Beer and roll 50+ bottles of Beer in a single open!".into(),
            category_tag: "Casino & RNG".into(),
            points: 15,
            ammo_reward: 2,
            repeatable: false,
            verification_mode: "hybrid".into(),
            difficulty: "rng".into(),
            weight: 3,
            scaling_mode: "fixed".into(),
            scaling_per_player: 1.0,
            recipe_kind: "container_pull".into(),
            notes: "Checks a single Keg open log with quantity >= 50.".into(),
            rule: GoalRule {
                combinator: RuleCombinator::All,
                subgoals: vec![sg(
                    "Single Keg >= 50 Beer",
                    vec![],
                    &["Item open", "Supply pack open"],
                    Some("Bottle of Beer"),
                    AggregationKind::SingleMatch,
                    None,
                    1.0,
                    vec![filter("quantity", FilterOp::Gte, "50")],
                )],
            },
        },
        TileTemplateInput {
            title: "5 Xanax in a Row from Drug Packs".into(),
            description: "Pull 5 consecutive Xanax rolls from opening Drug Packs (screenshot proof or consecutive log check).".into(),
            category_tag: "Casino & RNG".into(),
            points: 25,
            ammo_reward: 3,
            repeatable: false,
            verification_mode: "hybrid".into(),
            difficulty: "rng".into(),
            weight: 5,
            scaling_mode: "fixed".into(),
            scaling_per_player: 1.0,
            recipe_kind: "streak".into(),
            notes: "Classic high-variance RNG tile; verify streak via screenshot or Drug Pack open logs.".into(),
            rule: GoalRule {
                combinator: RuleCombinator::All,
                subgoals: vec![sg(
                    "5 Xanax in a Row",
                    vec![],
                    &["Item open", "Supply pack open"],
                    Some("Xanax"),
                    AggregationKind::Streak,
                    None,
                    5.0,
                    vec![filter("item", FilterOp::Eq, "206")],
                )],
            },
        },
        TileTemplateInput {
            title: "5 Vicodin in a Row from Drug Packs".into(),
            description: "Pull 5 consecutive Vicodin rolls from opening Drug Packs (painful RNG!).".into(),
            category_tag: "Casino & RNG".into(),
            points: 20,
            ammo_reward: 2,
            repeatable: false,
            verification_mode: "hybrid".into(),
            difficulty: "rng".into(),
            weight: 4,
            scaling_mode: "fixed".into(),
            scaling_per_player: 1.0,
            recipe_kind: "streak".into(),
            notes: "Auto-resolves Vicodin item ID on catalog sync.".into(),
            rule: GoalRule {
                combinator: RuleCombinator::All,
                subgoals: vec![sg(
                    "5 Vicodin in a Row",
                    vec![],
                    &["Item open", "Supply pack open"],
                    Some("Vicodin"),
                    AggregationKind::Streak,
                    None,
                    5.0,
                    vec![],
                )],
            },
        },
        TileTemplateInput {
            title: "Full Set of Denim from a Cache".into(),
            description: "Open Ranked War Armor Cache(s) and pull a full set of Denim armor pieces.".into(),
            category_tag: "Casino & RNG".into(),
            points: 30,
            ammo_reward: 4,
            repeatable: false,
            verification_mode: "manual".into(),
            difficulty: "rng".into(),
            weight: 6,
            scaling_mode: "fixed".into(),
            scaling_per_player: 1.0,
            recipe_kind: "manual".into(),
            notes: "Manual screenshot verification recommended for cache armor set rolls.".into(),
            rule: GoalRule::default(),
        },
        TileTemplateInput {
            title: "5 Blue Party Hats from Christmas Crackers".into(),
            description: "Pop Christmas Crackers and pull 5 Blue Party Hats across the team.".into(),
            category_tag: "Casino & RNG".into(),
            points: 15,
            ammo_reward: 2,
            repeatable: false,
            verification_mode: "hybrid".into(),
            difficulty: "medium".into(),
            weight: 3,
            scaling_mode: "fixed".into(),
            scaling_per_player: 1.0,
            recipe_kind: "container_pull".into(),
            notes: "Auto-resolves Blue Party Hat item ID on catalog sync.".into(),
            rule: GoalRule {
                combinator: RuleCombinator::All,
                subgoals: vec![sg(
                    "Blue Party Hats Pulled",
                    vec![],
                    &["Item open", "Christmas cracker"],
                    Some("Blue Party Hat"),
                    AggregationKind::Count,
                    None,
                    5.0,
                    vec![],
                )],
            },
        },

        // ================= JAIL & MISSIONS =================
        TileTemplateInput {
            title: "Jailbreak: Bust 50 People".into(),
            description: "Successfully bust 50 players out of Torn Jail as a team.".into(),
            category_tag: "Jail & Missions".into(),
            points: 15,
            ammo_reward: 2,
            repeatable: false,
            verification_mode: "hybrid".into(),
            difficulty: "medium".into(),
            weight: 3,
            scaling_mode: "per_player".into(),
            scaling_per_player: 3.0,
            recipe_kind: "action_count".into(),
            notes: "Auto-resolves Jail bust success log.".into(),
            rule: GoalRule {
                combinator: RuleCombinator::All,
                subgoals: vec![sg(
                    "Successful Jail Busts",
                    vec![],
                    &["Jail bust success", "Jail bust"],
                    None,
                    AggregationKind::Count,
                    None,
                    50.0,
                    vec![],
                )],
            },
        },
        TileTemplateInput {
            title: "Bail Bondsman: Bail 25 People".into(),
            description: "Bail 25 players out of Torn Jail across your team.".into(),
            category_tag: "Jail & Missions".into(),
            points: 10,
            ammo_reward: 1,
            repeatable: false,
            verification_mode: "hybrid".into(),
            difficulty: "easy".into(),
            weight: 2,
            scaling_mode: "fixed".into(),
            scaling_per_player: 1.0,
            recipe_kind: "action_count".into(),
            notes: "Auto-resolves Jail bail log.".into(),
            rule: GoalRule {
                combinator: RuleCombinator::All,
                subgoals: vec![sg(
                    "Players Bailed Out",
                    vec![],
                    &["Jail bail"],
                    None,
                    AggregationKind::Count,
                    None,
                    25.0,
                    vec![],
                )],
            },
        },
        TileTemplateInput {
            title: "Complete 25 Duke Missions".into(),
            description: "Complete 25 agent missions across your team.".into(),
            category_tag: "Jail & Missions".into(),
            points: 15,
            ammo_reward: 2,
            repeatable: false,
            verification_mode: "hybrid".into(),
            difficulty: "medium".into(),
            weight: 3,
            scaling_mode: "per_player".into(),
            scaling_per_player: 1.0,
            recipe_kind: "action_count".into(),
            notes: "Auto-resolves Mission complete log.".into(),
            rule: GoalRule {
                combinator: RuleCombinator::All,
                subgoals: vec![sg(
                    "Missions Completed",
                    vec![],
                    &["Mission complete"],
                    None,
                    AggregationKind::Count,
                    None,
                    25.0,
                    vec![],
                )],
            },
        },
        TileTemplateInput {
            title: "Earn 500 Mission Credits".into(),
            description: "Earn 500 combined Mission Credits across your team.".into(),
            category_tag: "Jail & Missions".into(),
            points: 15,
            ammo_reward: 2,
            repeatable: false,
            verification_mode: "hybrid".into(),
            difficulty: "medium".into(),
            weight: 3,
            scaling_mode: "per_player".into(),
            scaling_per_player: 25.0,
            recipe_kind: "cumulative_value".into(),
            notes: "Sums mission credits earned on Mission complete logs.".into(),
            rule: GoalRule {
                combinator: RuleCombinator::All,
                subgoals: vec![sg(
                    "Mission Credits Earned",
                    vec![],
                    &["Mission complete"],
                    None,
                    AggregationKind::SumField,
                    Some("credits"),
                    500.0,
                    vec![],
                )],
            },
        },

        // ================= MARKET & ITEMS =================
        TileTemplateInput {
            title: "Win a Torn Auction".into(),
            description: "Win an item in the official Torn Auction House.".into(),
            category_tag: "Market & Items".into(),
            points: 15,
            ammo_reward: 2,
            repeatable: false,
            verification_mode: "hybrid".into(),
            difficulty: "medium".into(),
            weight: 3,
            scaling_mode: "fixed".into(),
            scaling_per_player: 1.0,
            recipe_kind: "action_count".into(),
            notes: "Auto-resolves Auction house win log.".into(),
            rule: GoalRule {
                combinator: RuleCombinator::All,
                subgoals: vec![sg(
                    "Auctions Won",
                    vec![],
                    &["Auction house win", "Auction win"],
                    None,
                    AggregationKind::Count,
                    None,
                    1.0,
                    vec![],
                )],
            },
        },
        TileTemplateInput {
            title: "Snipe 10× $1 Items".into(),
            description: "Buy 10 items listed for $1 each on the Item Market or Bazaars.".into(),
            category_tag: "Market & Items".into(),
            points: 15,
            ammo_reward: 2,
            repeatable: false,
            verification_mode: "hybrid".into(),
            difficulty: "medium".into(),
            weight: 3,
            scaling_mode: "fixed".into(),
            scaling_per_player: 1.0,
            recipe_kind: "action_count".into(),
            notes: "Filters market/bazaar buy logs where cost_each == 1.".into(),
            rule: GoalRule {
                combinator: RuleCombinator::All,
                subgoals: vec![sg(
                    "$1 Items Bought",
                    vec![],
                    &["Item market buy", "Bazaar buy"],
                    None,
                    AggregationKind::Count,
                    None,
                    10.0,
                    vec![filter("cost_each", FilterOp::Eq, "1")],
                )],
            },
        },
        TileTemplateInput {
            title: "Big Al's 60%+ Quality Weapon".into(),
            description: "Buy a weapon directly from Big Al's Gun Shop that rolls 60% quality or higher!".into(),
            category_tag: "Market & Items".into(),
            points: 20,
            ammo_reward: 2,
            repeatable: false,
            verification_mode: "manual".into(),
            difficulty: "rng".into(),
            weight: 4,
            scaling_mode: "fixed".into(),
            scaling_per_player: 1.0,
            recipe_kind: "manual".into(),
            notes: "Manual screenshot required showing purchase timestamp + >= 60% weapon quality.".into(),
            rule: GoalRule::default(),
        },
        TileTemplateInput {
            title: "Blood Bank: Fill 500 Blood Bags".into(),
            description: "Fill 500 Empty Blood Bags across your team.".into(),
            category_tag: "Market & Items".into(),
            points: 15,
            ammo_reward: 2,
            repeatable: false,
            verification_mode: "hybrid".into(),
            difficulty: "medium".into(),
            weight: 3,
            scaling_mode: "per_player".into(),
            scaling_per_player: 20.0,
            recipe_kind: "action_count".into(),
            notes: "Auto-resolves Empty Blood Bag fill/use log.".into(),
            rule: GoalRule {
                combinator: RuleCombinator::All,
                subgoals: vec![sg(
                    "Blood Bags Filled",
                    vec![],
                    &["Blood bag fill", "Item blood bag"],
                    None,
                    AggregationKind::Count,
                    None,
                    500.0,
                    vec![],
                )],
            },
        },
        TileTemplateInput {
            title: "Dumpster Merit Push: Trash 15,000 Items".into(),
            description: "Dump 15,000 items into the City Dump as a team (great way to help newer members earn Dump merits!).".into(),
            category_tag: "Market & Items".into(),
            points: 15,
            ammo_reward: 2,
            repeatable: false,
            verification_mode: "hybrid".into(),
            difficulty: "medium".into(),
            weight: 3,
            scaling_mode: "fixed".into(),
            scaling_per_player: 1.0,
            recipe_kind: "cumulative_value".into(),
            notes: "Sums quantity on Item dump/trash logs.".into(),
            rule: GoalRule {
                combinator: RuleCombinator::All,
                subgoals: vec![sg(
                    "Items Trashed in Dump",
                    vec![],
                    &["Item dump", "Dump trash"],
                    None,
                    AggregationKind::SumField,
                    Some("quantity"),
                    15_000.0,
                    vec![],
                )],
            },
        },
        TileTemplateInput {
            title: "Dumpster Diving: Find 50 Dump Items".into(),
            description: "Search the City Dump and recover 50 items across the team.".into(),
            category_tag: "Market & Items".into(),
            points: 10,
            ammo_reward: 1,
            repeatable: false,
            verification_mode: "hybrid".into(),
            difficulty: "easy".into(),
            weight: 2,
            scaling_mode: "per_player".into(),
            scaling_per_player: 3.0,
            recipe_kind: "action_count".into(),
            notes: "Auto-resolves Dump search find log.".into(),
            rule: GoalRule {
                combinator: RuleCombinator::All,
                subgoals: vec![sg(
                    "Dump Items Found",
                    vec![],
                    &["Dump find", "Dump search"],
                    None,
                    AggregationKind::Count,
                    None,
                    50.0,
                    vec![],
                )],
            },
        },
        TileTemplateInput {
            title: "Pop a Donator Pack".into(),
            description: "Use a Donator Pack during the event.".into(),
            category_tag: "Market & Items".into(),
            points: 15,
            ammo_reward: 2,
            repeatable: false,
            verification_mode: "hybrid".into(),
            difficulty: "medium".into(),
            weight: 3,
            scaling_mode: "fixed".into(),
            scaling_per_player: 1.0,
            recipe_kind: "container_pull".into(),
            notes: "Auto-resolves Donator Pack item ID on catalog sync.".into(),
            rule: GoalRule {
                combinator: RuleCombinator::All,
                subgoals: vec![sg(
                    "Use Donator Pack",
                    vec![],
                    &["Item use", "Donator pack"],
                    Some("Donator Pack"),
                    AggregationKind::Count,
                    None,
                    1.0,
                    vec![],
                )],
            },
        },

        // ================= PROGRESSION & RACING =================
        TileTemplateInput {
            title: "Win an Official Torn Race".into(),
            description: "Finish 1st place in an official Torn Raceway event.".into(),
            category_tag: "Progression & Racing".into(),
            points: 15,
            ammo_reward: 2,
            repeatable: false,
            verification_mode: "hybrid".into(),
            difficulty: "medium".into(),
            weight: 3,
            scaling_mode: "fixed".into(),
            scaling_per_player: 1.0,
            recipe_kind: "action_count".into(),
            notes: "Auto-resolves Racing finish log filtered to position == 1 (verify official race).".into(),
            rule: GoalRule {
                combinator: RuleCombinator::All,
                subgoals: vec![sg(
                    "Official Race 1st Place",
                    vec![],
                    &["Racing finish", "Race win"],
                    None,
                    AggregationKind::SingleMatch,
                    None,
                    1.0,
                    vec![filter("position", FilterOp::Eq, "1")],
                )],
            },
        },
        TileTemplateInput {
            title: "Gain 10 Merits".into(),
            description: "Earn 10 combined Merits (honors/medals) across the team.".into(),
            category_tag: "Progression & Racing".into(),
            points: 15,
            ammo_reward: 2,
            repeatable: false,
            verification_mode: "hybrid".into(),
            difficulty: "medium".into(),
            weight: 3,
            scaling_mode: "per_player".into(),
            scaling_per_player: 0.5,
            recipe_kind: "action_count".into(),
            notes: "Tracks Merit / Award earned logs.".into(),
            rule: GoalRule {
                combinator: RuleCombinator::All,
                subgoals: vec![sg(
                    "Merits Earned",
                    vec![],
                    &["Award receive", "Honor award", "Medal award"],
                    None,
                    AggregationKind::Count,
                    None,
                    10.0,
                    vec![],
                )],
            },
        },
        TileTemplateInput {
            title: "Buy 5 Merits from the Points Building".into(),
            description: "Purchase 5 Merit upgrades from the Points Building across your team.".into(),
            category_tag: "Progression & Racing".into(),
            points: 15,
            ammo_reward: 2,
            repeatable: false,
            verification_mode: "hybrid".into(),
            difficulty: "medium".into(),
            weight: 3,
            scaling_mode: "fixed".into(),
            scaling_per_player: 1.0,
            recipe_kind: "action_count".into(),
            notes: "Auto-resolves Points building merit buy log.".into(),
            rule: GoalRule {
                combinator: RuleCombinator::All,
                subgoals: vec![sg(
                    "Points Building Merits Bought",
                    vec![],
                    &["Points merit", "Points building"],
                    None,
                    AggregationKind::Count,
                    None,
                    5.0,
                    vec![],
                )],
            },
        },
        TileTemplateInput {
            title: "Level Up 5 Times".into(),
            description: "Collect 5 player level-ups across your team (incentivizes holding/pushing levels!).".into(),
            category_tag: "Progression & Racing".into(),
            points: 15,
            ammo_reward: 2,
            repeatable: false,
            verification_mode: "hybrid".into(),
            difficulty: "medium".into(),
            weight: 3,
            scaling_mode: "fixed".into(),
            scaling_per_player: 1.0,
            recipe_kind: "action_count".into(),
            notes: "Auto-resolves Level up log.".into(),
            rule: GoalRule {
                combinator: RuleCombinator::All,
                subgoals: vec![sg(
                    "Player Level Ups",
                    vec![],
                    &["Level up"],
                    None,
                    AggregationKind::Count,
                    None,
                    5.0,
                    vec![],
                )],
            },
        },
        TileTemplateInput {
            title: "Clean & Sober: Rehab 20 Times".into(),
            description: "Complete 20 rehabilitation trips in Switzerland across your team.".into(),
            category_tag: "Progression & Racing".into(),
            points: 10,
            ammo_reward: 1,
            repeatable: false,
            verification_mode: "hybrid".into(),
            difficulty: "easy".into(),
            weight: 2,
            scaling_mode: "per_player".into(),
            scaling_per_player: 1.0,
            recipe_kind: "action_count".into(),
            notes: "Auto-resolves Rehabilitation log.".into(),
            rule: GoalRule {
                combinator: RuleCombinator::All,
                subgoals: vec![sg(
                    "Rehabs Completed",
                    vec![],
                    &["Rehab"],
                    None,
                    AggregationKind::Count,
                    None,
                    20.0,
                    vec![],
                )],
            },
        },
        TileTemplateInput {
            title: "Director's Pet: Get Trained 30 Times".into(),
            description: "Receive 30 company work-stat trains from your Company Director.".into(),
            category_tag: "Progression & Racing".into(),
            points: 15,
            ammo_reward: 2,
            repeatable: false,
            verification_mode: "hybrid".into(),
            difficulty: "medium".into(),
            weight: 3,
            scaling_mode: "per_player".into(),
            scaling_per_player: 2.0,
            recipe_kind: "action_count".into(),
            notes: "Auto-resolves Company train receive log.".into(),
            rule: GoalRule {
                combinator: RuleCombinator::All,
                subgoals: vec![sg(
                    "Company Trains Received",
                    vec![],
                    &["Company train"],
                    None,
                    AggregationKind::Count,
                    None,
                    30.0,
                    vec![],
                )],
            },
        },
        TileTemplateInput {
            title: "Gym Grind: Gain 100M Battle Stats".into(),
            description: "Gain 100,000,000 combined Battle Stats across your team during the event.".into(),
            category_tag: "Progression & Racing".into(),
            points: 20,
            ammo_reward: 3,
            repeatable: false,
            verification_mode: "hybrid".into(),
            difficulty: "hard".into(),
            weight: 4,
            scaling_mode: "fixed".into(),
            scaling_per_player: 1.0,
            recipe_kind: "cumulative_value".into(),
            notes: "Sums gym gain across Gym train logs (or verify via TornStats / Gym screenshots).".into(),
            rule: GoalRule {
                combinator: RuleCombinator::All,
                subgoals: vec![sg(
                    "Total Battle Stats Gained",
                    vec![],
                    &["Gym train"],
                    None,
                    AggregationKind::SumField,
                    Some("stat_gain"),
                    100_000_000.0,
                    vec![],
                )],
            },
        },
        TileTemplateInput {
            title: "Make 0.5% Gain".into(),
            description: "Hit a +0.5% stat / target growth milestone during the event (submit before/after screenshot proof).".into(),
            category_tag: "Progression & Racing".into(),
            points: 15,
            ammo_reward: 2,
            repeatable: false,
            verification_mode: "manual".into(),
            difficulty: "medium".into(),
            weight: 3,
            scaling_mode: "fixed".into(),
            scaling_per_player: 1.0,
            recipe_kind: "manual".into(),
            notes: "Percentage growth requires before/after baseline verification by Events Team.".into(),
            rule: GoalRule::default(),
        },

        // ================= PT CLASSICS (Editable Target IDs!) =================
        TileTemplateInput {
            title: "Mug Xanty".into(),
            description: "Successfully mug Xanty during the event!".into(),
            category_tag: "PT Classics".into(),
            points: 15,
            ammo_reward: 2,
            repeatable: false,
            verification_mode: "hybrid".into(),
            difficulty: "meme".into(),
            weight: 3,
            scaling_mode: "fixed".into(),
            scaling_per_player: 1.0,
            recipe_kind: "action_count".into(),
            notes: "SETUP: Edit the defender Torn ID filter to Xanty's exact Torn ID before launching!".into(),
            rule: GoalRule {
                combinator: RuleCombinator::All,
                subgoals: vec![sg(
                    "Mug Xanty",
                    vec![],
                    &["Attack mug"],
                    None,
                    AggregationKind::SingleMatch,
                    None,
                    1.0,
                    vec![filter("defender", FilterOp::Eq, "SET_XANTY_TORN_ID")],
                )],
            },
        },
        TileTemplateInput {
            title: "Send qez a Stat Enhancer (SE)".into(),
            description: "Send qez any Stat Enhancer (Boxing Gloves, Dumbbells, Parachute, or Skateboard)!".into(),
            category_tag: "PT Classics".into(),
            points: 30,
            ammo_reward: 5,
            repeatable: false,
            verification_mode: "hybrid".into(),
            difficulty: "meme".into(),
            weight: 5,
            scaling_mode: "fixed".into(),
            scaling_per_player: 1.0,
            recipe_kind: "send_item".into(),
            notes: "SETUP: Set receiver Torn ID to qez's Torn ID. SE Item IDs: 329 (Skateboard), 330 (Boxing Gloves), 331 (Dumbbells), 106 (Parachute).".into(),
            rule: GoalRule {
                combinator: RuleCombinator::All,
                subgoals: vec![sg(
                    "Send SE to qez",
                    vec![4102],
                    &["Item send"],
                    None,
                    AggregationKind::SingleMatch,
                    None,
                    1.0,
                    vec![
                        filter("receiver", FilterOp::Eq, "SET_QEZ_TORN_ID"),
                        filter("item", FilterOp::InList, "106,329,330,331"),
                    ],
                )],
            },
        },
        TileTemplateInput {
            title: "Send qez Red Nunchucks".into(),
            description: "Send qez a Red-quality Nunchucks!".into(),
            category_tag: "PT Classics".into(),
            points: 25,
            ammo_reward: 4,
            repeatable: false,
            verification_mode: "manual".into(),
            difficulty: "meme".into(),
            weight: 5,
            scaling_mode: "fixed".into(),
            scaling_per_player: 1.0,
            recipe_kind: "manual".into(),
            notes: "Item rarity color (Red) requires screenshot/trade confirmation by Events Team (or qez!).".into(),
            rule: GoalRule::default(),
        },
        TileTemplateInput {
            title: "Send tag 100 Trailers".into(),
            description: "Send tag 100 Trailers (or properties/items) during the event!".into(),
            category_tag: "PT Classics".into(),
            points: 15,
            ammo_reward: 2,
            repeatable: false,
            verification_mode: "hybrid".into(),
            difficulty: "meme".into(),
            weight: 3,
            scaling_mode: "fixed".into(),
            scaling_per_player: 1.0,
            recipe_kind: "send_item".into(),
            notes: "SETUP: Set receiver Torn ID to tag's Torn ID (and verify if Trailer property transfer needs manual proof).".into(),
            rule: GoalRule {
                combinator: RuleCombinator::All,
                subgoals: vec![sg(
                    "Send 100 Trailers to tag",
                    vec![4102],
                    &["Item send", "Property send"],
                    Some("Trailer"),
                    AggregationKind::SumField,
                    Some("quantity"),
                    100.0,
                    vec![filter("receiver", FilterOp::Eq, "SET_TAG_TORN_ID")],
                )],
            },
        },
        TileTemplateInput {
            title: "Send Lily 5,000 Tampons".into(),
            description: "Collectively send Lily 5,000 Tampons during the event!".into(),
            category_tag: "PT Classics".into(),
            points: 15,
            ammo_reward: 2,
            repeatable: false,
            verification_mode: "hybrid".into(),
            difficulty: "meme".into(),
            weight: 3,
            scaling_mode: "fixed".into(),
            scaling_per_player: 1.0,
            recipe_kind: "send_item".into(),
            notes: "SETUP: Edit receiver Torn ID filter to Lily's exact Torn ID before launching!".into(),
            rule: GoalRule {
                combinator: RuleCombinator::All,
                subgoals: vec![sg(
                    "Send Tampons to Lily",
                    vec![4102],
                    &["Item send"],
                    Some("Tampon"),
                    AggregationKind::SumField,
                    Some("quantity"),
                    5_000.0,
                    vec![filter("receiver", FilterOp::Eq, "SET_LILY_TORN_ID")],
                )],
            },
        },
    ];

    // Also resolve any known catalog-free defaults cleanly
    for item in &mut list {
        if item.weight < 1 {
            item.weight = 1;
        }
    }
    list
}

/// Inserts a batch of `TileTemplateInput` entries into `tile_templates`.
/// If `overwrite_by_title` is false, existing templates with the exact same title are skipped (idempotent).
/// Returns `(inserted_count, updated_count, skipped_count)`.
pub async fn upsert_templates_batch(
    pool: &SqlitePool,
    created_by_torn_id: i64,
    inputs: &[TileTemplateInput],
    overwrite_by_title: bool,
) -> anyhow::Result<(usize, usize, usize)> {
    // Load synced Torn catalogs once so newly seeded templates auto-resolve immediately if catalogs exist!
    let log_types: Vec<(i64, String)> = sqlx::query_as("SELECT id, title FROM torn_log_types")
        .fetch_all(pool)
        .await?;
    let items: Vec<(i64, String)> = sqlx::query_as("SELECT id, name FROM torn_items")
        .fetch_all(pool)
        .await?;

    let now = chrono::Utc::now().timestamp();
    let mut inserted = 0usize;
    let mut updated = 0usize;
    let mut skipped = 0usize;

    for inp in inputs {
        let title = inp.title.trim();
        if title.is_empty() {
            continue;
        }
        let mut rule = inp.rule.clone();
        if !log_types.is_empty() || !items.is_empty() {
            rule.resolve_against_catalog(&log_types, &items);
        }
        let rule_json = rule.to_json();
        let ver_mode = match inp.verification_mode.as_str() {
            "auto" | "manual" | "hybrid" => inp.verification_mode.as_str(),
            _ => "hybrid",
        };
        let diff = match inp.difficulty.as_str() {
            "easy" | "medium" | "hard" | "rng" | "meme" => inp.difficulty.as_str(),
            _ => "medium",
        };
        let scaling_mode = if inp.scaling_mode == "per_player" {
            "per_player"
        } else {
            "fixed"
        };
        let cat = if inp.category_tag.trim().is_empty() {
            "General"
        } else {
            inp.category_tag.trim()
        };

        let existing_id: Option<i64> =
            sqlx::query_scalar("SELECT id FROM tile_templates WHERE lower(title) = lower(?)")
                .bind(title)
                .fetch_optional(pool)
                .await?;

        if let Some(eid) = existing_id {
            if overwrite_by_title {
                sqlx::query(
                    r#"UPDATE tile_templates
                       SET description = ?, category_tag = ?, points = ?, ammo_reward = ?, repeatable = ?,
                           verification_mode = ?, rule_json = ?, difficulty = ?, weight = ?,
                           scaling_mode = ?, scaling_per_player = ?, recipe_kind = ?, notes = ?, updated_at = ?
                       WHERE id = ?"#,
                )
                .bind(inp.description.trim())
                .bind(cat)
                .bind(inp.points.max(0))
                .bind(inp.ammo_reward.max(0))
                .bind(i64::from(inp.repeatable))
                .bind(ver_mode)
                .bind(&rule_json)
                .bind(diff)
                .bind(inp.weight.clamp(1, 20))
                .bind(scaling_mode)
                .bind(inp.scaling_per_player.max(0.05))
                .bind(inp.recipe_kind.trim())
                .bind(inp.notes.trim())
                .bind(now)
                .bind(eid)
                .execute(pool)
                .await?;
                updated += 1;
            } else {
                skipped += 1;
            }
        } else {
            sqlx::query(
                r#"INSERT INTO tile_templates
                   (title, description, category_tag, points, ammo_reward, repeatable, verification_mode,
                    rule_json, difficulty, weight, scaling_mode, scaling_per_player, recipe_kind, notes,
                    created_by_torn_id, created_at, updated_at)
                   VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)"#,
            )
            .bind(title)
            .bind(inp.description.trim())
            .bind(cat)
            .bind(inp.points.max(0))
            .bind(inp.ammo_reward.max(0))
            .bind(i64::from(inp.repeatable))
            .bind(ver_mode)
            .bind(&rule_json)
            .bind(diff)
            .bind(inp.weight.clamp(1, 20))
            .bind(scaling_mode)
            .bind(inp.scaling_per_player.max(0.05))
            .bind(inp.recipe_kind.trim())
            .bind(inp.notes.trim())
            .bind(created_by_torn_id)
            .bind(now)
            .bind(now)
            .execute(pool)
            .await?;
            inserted += 1;
        }
    }

    Ok((inserted, updated, skipped))
}

/// Resolves all `tile_templates` (and draft/setup `event_tiles`) whose rules carry `log_type_hints`
/// or `item_name_hint` against the live synced `torn_log_types` and `torn_items` tables.
/// Returns the number of templates/tiles updated.
pub async fn resolve_all_templates_against_catalog(pool: &SqlitePool) -> anyhow::Result<usize> {
    let log_types: Vec<(i64, String)> = sqlx::query_as("SELECT id, title FROM torn_log_types")
        .fetch_all(pool)
        .await?;
    let items: Vec<(i64, String)> = sqlx::query_as("SELECT id, name FROM torn_items")
        .fetch_all(pool)
        .await?;

    if log_types.is_empty() && items.is_empty() {
        return Ok(0);
    }

    let now = chrono::Utc::now().timestamp();
    let mut updated = 0usize;

    let tmpls: Vec<(i64, String)> = sqlx::query_as("SELECT id, rule_json FROM tile_templates")
        .fetch_all(pool)
        .await?;
    for (id, raw) in tmpls {
        let mut rule = GoalRule::from_json(&raw);
        if rule.resolve_against_catalog(&log_types, &items) {
            sqlx::query("UPDATE tile_templates SET rule_json = ?, updated_at = ? WHERE id = ?")
                .bind(rule.to_json())
                .bind(now)
                .bind(id)
                .execute(pool)
                .await?;
            updated += 1;
        }
    }

    let tiles: Vec<(i64, String)> = sqlx::query_as(
        r#"SELECT t.id, t.rule_json
           FROM event_tiles t
           JOIN events e ON e.id = t.event_id
           WHERE e.status IN ('draft', 'setup')"#,
    )
    .fetch_all(pool)
    .await?;
    for (id, raw) in tiles {
        let mut rule = GoalRule::from_json(&raw);
        if rule.resolve_against_catalog(&log_types, &items) {
            sqlx::query("UPDATE event_tiles SET rule_json = ? WHERE id = ?")
                .bind(rule.to_json())
                .bind(id)
                .execute(pool)
                .await?;
            updated += 1;
        }
    }

    Ok(updated)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn starter_pack_is_rich_and_balanced() {
        let pack = pt_starter_pack();
        assert!(pack.len() >= 40, "Starter pack should cover all strong ideas from the sheet");
        let total_weight: i64 = pack.iter().map(|t| t.weight).sum();
        assert!(total_weight >= 120, "Total weight should easily reach ~150 Battleship task weight pool");
        let travel = build_all_travel_destination_templates(10);
        assert_eq!(travel.len(), 11);
    }
}
