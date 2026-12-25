use std::collections::{HashMap, HashSet};

use crate::domain::models::{Event, EventTile, Team, TeamTileState};

#[derive(Debug, Clone)]
pub struct BingoTeamScore {
    pub team_id: i64,
    pub team_name: String,
    pub team_color: String,
    pub tiles_completed: usize,
    pub tile_points: i64,
    pub completed_rows: Vec<i64>,
    pub completed_cols: Vec<i64>,
    pub completed_diagonals: usize,
    pub blackout: bool,
    pub bonus_points: i64,
    pub total_points: i64,
}

/// Computes exact Bingo standings for every team in the event.
/// Supports arbitrary R×C grids, row/column/diagonal/blackout bonuses, and Standard vs. Lockout rules.
pub fn compute_bingo_standings(
    event: &Event,
    teams: &[Team],
    tiles: &[EventTile],
    states: &[TeamTileState],
) -> Vec<BingoTeamScore> {
    let rows = event.grid_rows.max(1);
    let cols = event.grid_cols.max(1);
    let lockout = event.bingo_lockout != 0;

    let tile_by_pos: HashMap<(i64, i64), &EventTile> =
        tiles.iter().map(|t| ((t.row_idx, t.col_idx), t)).collect();
    let state_by_pair: HashMap<(i64, i64), &TeamTileState> =
        states.iter().map(|s| ((s.team_id, s.tile_id), s)).collect();

    let mut scores = Vec::with_capacity(teams.len());

    for team in teams {
        let mut completed_coords: HashSet<(i64, i64)> = HashSet::new();
        let mut tile_points = 0i64;

        for tile in tiles {
            let owned = if lockout {
                tile.locked_by_team_id == Some(team.id)
            } else {
                state_by_pair
                    .get(&(team.id, tile.id))
                    .is_some_and(|st| st.completions_count > 0)
            };
            if owned {
                completed_coords.insert((tile.row_idx, tile.col_idx));
                tile_points += tile.points;
            }
        }

        let mut completed_rows = Vec::new();
        for r in 0..rows {
            if (0..cols).all(|c| tile_by_pos.contains_key(&(r, c)) && completed_coords.contains(&(r, c))) {
                completed_rows.push(r);
            }
        }

        let mut completed_cols = Vec::new();
        for c in 0..cols {
            if (0..rows).all(|r| tile_by_pos.contains_key(&(r, c)) && completed_coords.contains(&(r, c))) {
                completed_cols.push(c);
            }
        }

        let mut completed_diagonals = 0usize;
        if rows == cols {
            if (0..rows).all(|i| tile_by_pos.contains_key(&(i, i)) && completed_coords.contains(&(i, i))) {
                completed_diagonals += 1;
            }
            if (0..rows).all(|i| {
                let c = cols - 1 - i;
                tile_by_pos.contains_key(&(i, c)) && completed_coords.contains(&(i, c))
            }) {
                completed_diagonals += 1;
            }
        }

        let total_expected = (rows * cols) as usize;
        let blackout = !tiles.is_empty() && completed_coords.len() >= total_expected && tiles.len() >= total_expected;

        let bonus_points = (completed_rows.len() as i64) * event.bingo_row_bonus
            + (completed_cols.len() as i64) * event.bingo_col_bonus
            + (completed_diagonals as i64) * event.bingo_diag_bonus
            + if blackout { event.bingo_blackout_bonus } else { 0 };

        scores.push(BingoTeamScore {
            team_id: team.id,
            team_name: team.name.clone(),
            team_color: team.color.clone(),
            tiles_completed: completed_coords.len(),
            tile_points,
            completed_rows,
            completed_cols,
            completed_diagonals,
            blackout,
            bonus_points,
            total_points: tile_points + bonus_points,
        });
    }

    scores.sort_by(|a, b| {
        b.total_points
            .cmp(&a.total_points)
            .then_with(|| b.tiles_completed.cmp(&a.tiles_completed))
            .then_with(|| a.team_name.cmp(&b.team_name))
    });
    scores
}

#[cfg(test)]
mod tests {
    use super::*;

    fn test_event(rows: i64, cols: i64, lockout: bool) -> Event {
        Event {
            id: 1,
            slug: "test".into(),
            title: "Test Bingo".into(),
            description: String::new(),
            mode: "bingo".into(),
            status: "live".into(),
            team_mode: "custom".into(),
            fog_of_war: 0,
            grid_rows: rows,
            grid_cols: cols,
            bingo_lockout: i64::from(lockout),
            bingo_row_bonus: 5,
            bingo_col_bonus: 5,
            bingo_diag_bonus: 10,
            bingo_blackout_bonus: 25,
            battleship_grid_size: 10,
            battleship_fleet_json: "[5,4,3,3,2]".into(),
            battleship_hit_points: 10,
            battleship_sink_points: 25,
            battleship_surviving_ship_points: 15,
            starts_at: None,
            ends_at: None,
            discord_public_webhook: String::new(),
            discord_staff_webhook: String::new(),
            budget_cash: 0,
            created_by_torn_id: 1,
            created_at: 0,
            updated_at: 0,
        }
    }

    #[test]
    fn scores_rows_cols_diags_and_blackout() {
        let ev = test_event(2, 2, false);
        let teams = vec![Team {
            id: 1,
            event_id: 1,
            name: "Alpha".into(),
            color: "#38bdf8".into(),
            faction_id: None,
            ammo_earned: 0,
            ammo_spent: 0,
            ammo_manual_adj: 0,
            ships_locked: 0,
        }];
        let mut tiles = Vec::new();
        let mut states = Vec::new();
        let mut id = 1;
        for r in 0..2 {
            for c in 0..2 {
                tiles.push(EventTile {
                    id,
                    event_id: 1,
                    row_idx: r,
                    col_idx: c,
                    title: format!("T{id}"),
                    description: String::new(),
                    points: 10,
                    ammo_reward: 1,
                    repeatable: 0,
                    max_completions: None,
                    verification_mode: "hybrid".into(),
                    rule_json: "{}".into(),
                    difficulty: "medium".into(),
                    weight: 2,
                    locked_by_team_id: None,
                    locked_at: None,
                });
                states.push(TeamTileState {
                    event_id: 1,
                    team_id: 1,
                    tile_id: id,
                    completions_count: 1,
                    progress_value: 1.0,
                    target_value: 1.0,
                    completed_at: Some(1),
                });
                id += 1;
            }
        }
        let standings = compute_bingo_standings(&ev, &teams, &tiles, &states);
        assert_eq!(standings[0].tiles_completed, 4);
        assert_eq!(standings[0].tile_points, 40);
        // 2 rows (10) + 2 cols (10) + 2 diags (20) + blackout (25) = 65
        assert_eq!(standings[0].bonus_points, 65);
        assert_eq!(standings[0].total_points, 105);
        assert!(standings[0].blackout);
    }
}
