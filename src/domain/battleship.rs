use anyhow::{Result, bail};
use rand::Rng;
use std::collections::{HashMap, HashSet};

use crate::domain::models::{BattleshipShip, BattleshipShot, Event, Team};

#[derive(Debug, Clone)]
pub struct ShipPlacementInput {
    pub ship_index: i64,
    pub ship_name: String,
    pub length: i64,
    pub row_idx: i64,
    pub col_idx: i64,
    pub orientation: String, // "H" or "V"
}

#[derive(Debug, Clone)]
pub struct BattleshipTeamScore {
    pub team_id: i64,
    pub team_name: String,
    pub team_color: String,
    pub ammo_available: i64,
    pub ammo_earned: i64,
    pub ammo_spent: i64,
    pub hits_scored: i64,
    pub ships_sunk: i64,
    pub surviving_ships: i64,
    pub total_ships: i64,
    pub total_points: i64,
}

pub fn default_ship_name(idx: usize, length: i64) -> String {
    match (idx, length) {
        (0, 5) => "Carrier".into(),
        (1, 4) => "Battleship".into(),
        (2, 3) => "Cruiser".into(),
        (3, 3) => "Submarine".into(),
        (4, 2) => "Destroyer".into(),
        _ => format!("Vessel #{} ({length})", idx + 1),
    }
}

pub fn ship_cells(row: i64, col: i64, length: i64, orientation: &str) -> Result<Vec<(i64, i64)>> {
    let mut cells = Vec::with_capacity(length.max(0) as usize);
    for i in 0..length {
        let (r, c) = match orientation {
            "H" => (row, col + i),
            "V" => (row + i, col),
            other => bail!("Invalid ship orientation '{other}', expected H or V"),
        };
        cells.push((r, c));
    }
    Ok(cells)
}

/// Validates a complete fleet placement against board bounds, expected ship lengths, and zero overlap.
pub fn validate_fleet_placement(
    grid_size: i64,
    expected_lengths: &[i64],
    placements: &[ShipPlacementInput],
) -> Result<()> {
    if placements.len() != expected_lengths.len() {
        bail!(
            "Expected {} ships in fleet, got {}",
            expected_lengths.len(),
            placements.len()
        );
    }

    let mut occupied: HashSet<(i64, i64)> = HashSet::new();
    for (idx, p) in placements.iter().enumerate() {
        let expected_len = expected_lengths[idx];
        if p.length != expected_len {
            bail!("Ship #{idx} must have length {expected_len}, got {}", p.length);
        }
        let cells = ship_cells(p.row_idx, p.col_idx, p.length, &p.orientation)?;
        for (r, c) in cells {
            if r < 0 || c < 0 || r >= grid_size || c >= grid_size {
                bail!("Ship '{}' extends out of bounds ({r},{c}) on {grid_size}×{grid_size} grid", p.ship_name);
            }
            if !occupied.insert((r, c)) {
                bail!("Ship '{}' overlaps another ship at ({r},{c})", p.ship_name);
            }
        }
    }
    Ok(())
}

/// Generates a guaranteed valid random fleet placement (used as auto-place fallback when an event goes Live).
pub fn generate_random_fleet(grid_size: i64, expected_lengths: &[i64]) -> Result<Vec<ShipPlacementInput>> {
    let mut rng = rand::thread_rng();
    for _attempt in 0..200 {
        let mut occupied: HashSet<(i64, i64)> = HashSet::new();
        let mut placed = Vec::with_capacity(expected_lengths.len());
        let mut ok = true;

        for (idx, &len) in expected_lengths.iter().enumerate() {
            let mut found = false;
            for _try in 0..100 {
                let horiz: bool = rng.r#gen();
                let orient = if horiz { "H" } else { "V" };
                let max_r = if horiz { grid_size } else { grid_size - len + 1 };
                let max_c = if horiz { grid_size - len + 1 } else { grid_size };
                if max_r <= 0 || max_c <= 0 {
                    bail!("Ship length {len} does not fit on {grid_size}×{grid_size} grid");
                }
                let r = rng.gen_range(0..max_r);
                let c = rng.gen_range(0..max_c);
                let cells = ship_cells(r, c, len, orient)?;
                if cells.iter().all(|cell| !occupied.contains(cell)) {
                    for cell in cells {
                        occupied.insert(cell);
                    }
                    placed.push(ShipPlacementInput {
                        ship_index: idx as i64,
                        ship_name: default_ship_name(idx, len),
                        length: len,
                        row_idx: r,
                        col_idx: c,
                        orientation: orient.into(),
                    });
                    found = true;
                    break;
                }
            }
            if !found {
                ok = false;
                break;
            }
        }

        if ok {
            return Ok(placed);
        }
    }
    bail!("Could not auto-place fleet on {grid_size}×{grid_size} grid")
}

/// Resolves whether firing at `(row, col)` on `target_ships` (given prior `existing_shots` on that target)
/// is a hit and whether it sinks that ship.
pub fn resolve_shot(
    target_ships: &[BattleshipShip],
    existing_shots_on_target: &[BattleshipShot],
    row: i64,
    col: i64,
) -> (bool, Option<i64>, bool, Option<String>) {
    let mut prior_hits: HashSet<(i64, i64)> = existing_shots_on_target
        .iter()
        .filter(|s| s.is_hit != 0)
        .map(|s| (s.row_idx, s.col_idx))
        .collect();

    for ship in target_ships {
        if let Ok(cells) = ship_cells(ship.row_idx, ship.col_idx, ship.length, &ship.orientation)
            && cells.contains(&(row, col))
        {
            prior_hits.insert((row, col));
            let sunk = cells.iter().all(|c| prior_hits.contains(c));
            return (true, Some(ship.id), sunk, Some(ship.ship_name.clone()));
        }
    }
    (false, None, false, None)
}

/// Computes Battleship standings: points from hits scored, enemy ships sunk, and own surviving ships.
pub fn compute_battleship_standings(
    event: &Event,
    teams: &[Team],
    ships: &[BattleshipShip],
    shots: &[BattleshipShot],
) -> Vec<BattleshipTeamScore> {
    let mut ships_by_team: HashMap<i64, Vec<&BattleshipShip>> = HashMap::new();
    for s in ships {
        ships_by_team.entry(s.team_id).or_default().push(s);
    }

    let mut hit_cells_by_target: HashMap<i64, HashSet<(i64, i64)>> = HashMap::new();
    for sh in shots {
        if sh.is_hit != 0 {
            hit_cells_by_target
                .entry(sh.target_team_id)
                .or_default()
                .insert((sh.row_idx, sh.col_idx));
        }
    }

    let mut scores = Vec::with_capacity(teams.len());
    for team in teams {
        let hits_scored = shots
            .iter()
            .filter(|s| s.attacker_team_id == team.id && s.is_hit != 0)
            .count() as i64;
        let ships_sunk = shots
            .iter()
            .filter(|s| s.attacker_team_id == team.id && s.sunk_ship != 0)
            .count() as i64;

        let own_ships = ships_by_team.get(&team.id).map(Vec::as_slice).unwrap_or(&[]);
        let hits_taken = hit_cells_by_target.get(&team.id);
        let surviving_ships = own_ships
            .iter()
            .filter(|ship| {
                let Ok(cells) = ship_cells(ship.row_idx, ship.col_idx, ship.length, &ship.orientation) else {
                    return false;
                };
                match hits_taken {
                    Some(h) => !cells.iter().all(|c| h.contains(c)),
                    None => true,
                }
            })
            .count() as i64;

        let total_points = hits_scored * event.battleship_hit_points
            + ships_sunk * event.battleship_sink_points
            + surviving_ships * event.battleship_surviving_ship_points;

        scores.push(BattleshipTeamScore {
            team_id: team.id,
            team_name: team.name.clone(),
            team_color: team.color.clone(),
            ammo_available: team.ammo_available(),
            ammo_earned: team.ammo_earned + team.ammo_manual_adj,
            ammo_spent: team.ammo_spent,
            hits_scored,
            ships_sunk,
            surviving_ships,
            total_ships: own_ships.len() as i64,
            total_points,
        });
    }

    scores.sort_by(|a, b| {
        b.total_points
            .cmp(&a.total_points)
            .then_with(|| b.ships_sunk.cmp(&a.ships_sunk))
            .then_with(|| b.surviving_ships.cmp(&a.surviving_ships))
            .then_with(|| a.team_name.cmp(&b.team_name))
    });
    scores
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn random_fleet_always_passes_validation() {
        let lengths = vec![5, 4, 3, 3, 2];
        let fleet = generate_random_fleet(10, &lengths).unwrap();
        validate_fleet_placement(10, &lengths, &fleet).unwrap();
    }

    #[test]
    fn resolves_hit_and_sink_accurately() {
        let ship = BattleshipShip {
            id: 99,
            event_id: 1,
            team_id: 2,
            ship_index: 0,
            ship_name: "Destroyer".into(),
            length: 2,
            row_idx: 3,
            col_idx: 4,
            orientation: "H".into(),
        };

        let (hit1, sid1, sunk1, _) = resolve_shot(&[ship.clone()], &[], 3, 4);
        assert!(hit1);
        assert_eq!(sid1, Some(99));
        assert!(!sunk1);

        let prior = vec![BattleshipShot {
            id: 1,
            event_id: 1,
            attacker_team_id: 1,
            target_team_id: 2,
            row_idx: 3,
            col_idx: 4,
            fired_by_torn_id: 100,
            is_hit: 1,
            hit_ship_id: Some(99),
            sunk_ship: 0,
            fired_at: 10,
        }];
        let (hit2, sid2, sunk2, name2) = resolve_shot(&[ship], &prior, 3, 5);
        assert!(hit2);
        assert_eq!(sid2, Some(99));
        assert!(sunk2);
        assert_eq!(name2.as_deref(), Some("Destroyer"));
    }
}
