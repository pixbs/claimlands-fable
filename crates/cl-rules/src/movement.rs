//! Unit movement and claiming: R-UNIT-04, R-UNIT-05, R-UNIT-10, R-FOR-02, R-BLD-03; entering an
//! enemy capital hands over to R-CAP-01 (`crate::capital`).
//!
//! One search serves both the UI and `apply`: [`reachable`] lists exactly the destinations for
//! which `apply` accepts `Command::MoveUnit`, so highlighting, legal-command enumeration and the
//! rules can never disagree.

use std::collections::VecDeque;

use cl_model::{Board, Cover, TileId, UnitKind};

use crate::apply::check_tile;
use crate::capital::capture_capital;
use crate::command::{Event, RuleError};
use crate::constants::{MOVE_RANGE_CLAIM, MOVE_RANGE_OWN};
use crate::state::{GameState, Unit};

// The search adds the claim step once, after the walk through the territory; a longer claim
// would need a walk through foreign tiles, which R-UNIT-04 does not allow.
const _: () = assert!(MOVE_RANGE_CLAIM == 1, "R-UNIT-04 claims exactly one tile");

/// Tiles the unit on `from` may move to this turn, with the fewest steps that reach each, in
/// ascending tile order. Empty unless `from` holds a unit of the current faction that has not
/// acted and the match is running. `apply` accepts `MoveUnit { from, to }` exactly when `to` is
/// listed here.
pub fn reachable(state: &GameState, board: &dyn Board, from: TileId) -> Vec<(TileId, u32)> {
    if state.winner.is_some() {
        return Vec::new();
    }
    let Ok(unit) = mover(state, from) else {
        return Vec::new();
    };
    steps_from(state, board, from, unit)
        .into_iter()
        .enumerate()
        .filter_map(|(i, steps)| {
            let to = TileId(i as u32);
            let steps = steps?;
            entry(state, unit, from, to).ok().map(|()| (to, steps))
        })
        .collect()
}

/// R-UNIT-04 and R-UNIT-10: moves the unit on `from` to `to`, claims `to`, clears a forest
/// (R-FOR-02), destroys a foreign field or town (R-BLD-03) and captures a foreign capital
/// (R-CAP-01, R-CAP-02). Every check runs before the first write.
pub(crate) fn move_unit(
    state: &mut GameState,
    board: &dyn Board,
    from: TileId,
    to: TileId,
) -> Result<Vec<Event>, RuleError> {
    let unit = mover(state, from)?;
    check_tile(state, to)?;
    let in_range = to != from && steps_from(state, board, from, unit)[to.index()].is_some();
    if !in_range {
        return Err(RuleError::OutOfRange { from, to });
    }
    entry(state, unit, from, to)?;

    let mut events = vec![Event::UnitMoved { from, to }];
    state.tile_mut(from).unit = None;
    let tile = state.tile_mut(to);
    tile.unit = Some(Unit {
        acted: true,
        ..unit
    });
    let previous_owner = tile.owner;
    let foreign = previous_owner != Some(unit.owner);
    if foreign {
        events.push(Event::OwnerChanged {
            tile: to,
            from: tile.owner,
            to: Some(unit.owner),
        });
        tile.owner = Some(unit.owner);
    }
    let cleared = match tile.cover {
        Cover::Forest => true,
        Cover::Field | Cover::Town => foreign,
        Cover::None | Cover::Capital => false,
    };
    if cleared {
        events.push(Event::CoverChanged {
            tile: to,
            from: tile.cover,
            to: Cover::None,
        });
        tile.cover = Cover::None;
    }
    // `entry` refuses foreign capitals until R-UNIT-06 lets warriors and knights in (#24).
    if foreign && tile.cover == Cover::Capital {
        events.extend(capture_capital(state, board, to, previous_owner));
    }
    // TODO(#29): a claim can split the previous owner's territory or join two of the mover's;
    // capitals and treasuries are rebalanced here (R-CAP-03..05).
    Ok(events)
}

/// The unit on `from` if the current faction may still move it this turn.
fn mover(state: &GameState, from: TileId) -> Result<Unit, RuleError> {
    if from.index() >= state.tiles.len() {
        return Err(RuleError::NoSuchTile(from));
    }
    let unit = state
        .tile(from)
        .unit
        .filter(|u| u.owner == state.current)
        .ok_or(RuleError::NoUnit(from))?;
    if unit.acted {
        return Err(RuleError::AlreadyActed(from));
    }
    Ok(unit)
}

/// R-UNIT-04 range, per tile id: the fewest steps from `from` to each tile, walking at most
/// `MOVE_RANGE_OWN` steps through tiles of the unit's owner and then at most one step onto any
/// other tile. `None` for tiles out of range and for `from` itself. Units on the way do not
/// block (only the destination must be free), and nothing here checks what the destination
/// holds: that is [`entry`].
fn steps_from(state: &GameState, board: &dyn Board, from: TileId, unit: Unit) -> Vec<Option<u32>> {
    let n = state.tiles.len();
    debug_assert_eq!(
        n,
        board.tile_count(),
        "state and board disagree on tile count"
    );
    let own = |id: TileId| state.tile(id).owner == Some(unit.owner);
    // Breadth-first through the territory: tiles leave the queue in non-decreasing step order,
    // so the first step count written for a tile is its minimum.
    let mut inside: Vec<Option<u32>> = vec![None; n];
    let mut claim: Vec<Option<u32>> = vec![None; n];
    inside[from.index()] = Some(0);
    let mut queue = VecDeque::from([from]);
    while let Some(id) = queue.pop_front() {
        let walked = inside[id.index()].expect("queued tiles have a step count");
        for &next in board.neighbors(id) {
            let k = next.index();
            if own(next) {
                if inside[k].is_none() && walked < MOVE_RANGE_OWN {
                    inside[k] = Some(walked + 1);
                    queue.push_back(next);
                }
            } else if claim[k].is_none() {
                claim[k] = Some(walked + MOVE_RANGE_CLAIM);
            }
        }
    }
    (0..n)
        .map(|k| {
            let id = TileId(k as u32);
            if id == from {
                None
            } else if own(id) {
                inside[k]
            } else {
                claim[k]
            }
        })
        .collect()
}

/// Whether `unit` may end its move on `to`, range aside: land, no unit of its own side (R-UNIT-04),
/// and outside its territory only empty, forest and field tiles without a unit (R-UNIT-05).
/// Inside its territory a unit may stand on any land tile, as a recruit may (R-UNIT-01).
/// Captures by warriors and knights report the rule that will allow them (R-UNIT-06, R-UNIT-07).
fn entry(state: &GameState, unit: Unit, from: TileId, to: TileId) -> Result<(), RuleError> {
    let tile = state.tile(to);
    if !tile.terrain.is_land() {
        return Err(RuleError::NotLand(to));
    }
    if let Some(other) = tile.unit {
        if other.owner == unit.owner {
            return Err(RuleError::Occupied(to));
        }
        return Err(match (unit.kind, other.kind) {
            (UnitKind::Warrior, UnitKind::Pawn) => RuleError::NotYetImplemented("R-UNIT-06"),
            (UnitKind::Knight, _) => RuleError::NotYetImplemented("R-UNIT-07"),
            _ => RuleError::Forbidden { from, to },
        });
    }
    if tile.owner != Some(unit.owner) && tile.cover.is_building() {
        return Err(match unit.kind {
            UnitKind::Pawn => RuleError::Forbidden { from, to },
            UnitKind::Warrior | UnitKind::Knight => RuleError::NotYetImplemented("R-UNIT-06"),
        });
    }
    Ok(())
}

#[cfg(test)]
#[allow(clippy::pedantic)]
mod tests {
    use cl_model::{Faction, GraphBoard, Terrain, TileState, WorldSnapshot};
    use proptest::prelude::*;

    use super::*;
    use crate::{Command, Settings, Tile, apply, territory_of};

    /// A hexagon of radius 2 in axial coordinates, ids row by row:
    ///
    /// ```text
    ///     0  1  2
    ///    3  4  5  6
    ///   7  8  9 10 11
    ///    12 13 14 15
    ///     16 17 18
    /// ```
    fn hex19() -> GraphBoard {
        let mut cells = Vec::new();
        for r in -2i32..=2 {
            for q in -2i32..=2 {
                if (q + r).abs() <= 2 {
                    cells.push((q, r));
                }
            }
        }
        let mut edges = Vec::new();
        for (i, &(q, r)) in cells.iter().enumerate() {
            for (j, &(q2, r2)) in cells.iter().enumerate().skip(i + 1) {
                if matches!(
                    (q2 - q, r2 - r),
                    (1, 0) | (-1, 0) | (0, 1) | (0, -1) | (1, -1) | (-1, 1)
                ) {
                    edges.push((i as u32, j as u32));
                }
            }
        }
        GraphBoard::from_edges(cells.len(), &edges)
    }

    /// `0 – 1 – 2 – … – (n-1)`.
    fn line(n: u32) -> GraphBoard {
        let edges: Vec<(u32, u32)> = (1..n).map(|i| (i - 1, i)).collect();
        GraphBoard::from_edges(n as usize, &edges)
    }

    /// Unowned bare land on every tile of `board`; Red to move.
    fn land(board: &GraphBoard) -> GameState {
        let world = WorldSnapshot {
            frequency: 2,
            seed: 0,
            tiles: vec![TileState::land(); board.tile_count()],
        };
        GameState::new(&world, Settings::default(), 7)
    }

    fn own(state: &mut GameState, faction: Faction, tiles: &[u32]) {
        for &t in tiles {
            state.tile_mut(TileId(t)).owner = Some(faction);
        }
    }

    fn put(state: &mut GameState, at: u32, kind: UnitKind, owner: Faction) {
        state.tile_mut(TileId(at)).unit = Some(Unit {
            kind,
            owner,
            born: 0,
            acted: false,
        });
    }

    fn mv(from: u32, to: u32) -> Command {
        Command::MoveUnit {
            from: TileId(from),
            to: TileId(to),
        }
    }

    fn ids(pairs: &[(u32, u32)]) -> Vec<(TileId, u32)> {
        pairs.iter().map(|&(t, s)| (TileId(t), s)).collect()
    }

    /// Red owns the arc 16–17–18–15–11–6–2–1–0 around the right side of `hex19`; a red pawn
    /// stands on 16.
    fn snake() -> (GraphBoard, GameState) {
        let board = hex19();
        let mut state = land(&board);
        own(&mut state, Faction::Red, &[16, 17, 18, 15, 11, 6, 2, 1, 0]);
        put(&mut state, 16, UnitKind::Pawn, Faction::Red);
        (board, state)
    }

    #[test]
    fn hex19_is_a_radius_two_hexagon() {
        let b = hex19();
        assert_eq!(b.tile_count(), 19);
        assert_eq!(b.neighbors(TileId(9)).len(), 6, "centre");
        assert_eq!(b.neighbors(TileId(0)).len(), 3, "corner");
        assert_eq!(b.neighbors(TileId(1)).len(), 4, "edge");
        let mut around: Vec<u32> = b.neighbors(TileId(9)).iter().map(|t| t.0).collect();
        around.sort_unstable();
        assert_eq!(around, vec![4, 5, 8, 10, 13, 14]);
    }

    #[test]
    fn r_unit_04_range_walks_four_steps_through_own_territory_then_one_beyond() {
        let (board, state) = snake();
        // Own tiles 17, 18, 15, 11 at 1..4 steps; 6 is own but five steps away. Foreign tiles
        // one step past the walk: 12, 13 beside the start, 14 past 17, 10 past 15. Tile 9 is
        // two steps away as the crow flies but only across foreign land.
        assert_eq!(
            reachable(&state, &board, TileId(16)),
            ids(&[
                (10, 4),
                (11, 4),
                (12, 1),
                (13, 1),
                (14, 2),
                (15, 3),
                (17, 1),
                (18, 2)
            ])
        );
        for to in [6, 9, 5, 2, 0] {
            let mut s = state.clone();
            assert_eq!(
                apply(&mut s, &board, mv(16, to)),
                Err(RuleError::OutOfRange {
                    from: TileId(16),
                    to: TileId(to)
                }),
                "16 → {to}"
            );
            assert_eq!(s, state, "refused 16 → {to} leaves the state untouched");
        }
    }

    #[test]
    fn r_unit_04_own_tile_five_steps_away_is_out_of_range_and_the_claim_is_one_tile() {
        let board = line(8);
        let mut state = land(&board);
        own(&mut state, Faction::Red, &[0, 1, 2, 3, 4, 5]);
        put(&mut state, 0, UnitKind::Pawn, Faction::Red);
        assert_eq!(
            reachable(&state, &board, TileId(0)),
            ids(&[(1, 1), (2, 2), (3, 3), (4, 4)]),
            "own tile 5 and foreign tile 6 lie beyond the four-step walk"
        );

        state.tile_mut(TileId(5)).owner = None;
        assert_eq!(
            reachable(&state, &board, TileId(0)),
            ids(&[(1, 1), (2, 2), (3, 3), (4, 4), (5, 5)]),
            "a foreign tile next to the fourth step is the fifth; 6 would be a second claim"
        );
    }

    #[test]
    fn r_unit_04_no_walk_across_a_foreign_tile_into_another_own_territory() {
        // Red owns 0–1 and 3–4; tile 2 between them is unowned, tile 5 is Yellow's.
        let board = line(6);
        let mut state = land(&board);
        own(&mut state, Faction::Red, &[0, 1, 3, 4]);
        own(&mut state, Faction::Yellow, &[5]);
        put(&mut state, 0, UnitKind::Pawn, Faction::Red);
        assert_eq!(
            reachable(&state, &board, TileId(0)),
            ids(&[(1, 1), (2, 2)]),
            "the second red territory lies past a foreign tile"
        );
        // Claiming 2 joins both red groups into one territory (capitals and treasuries: #29).
        apply(&mut state, &board, mv(0, 2)).unwrap();
        let joined = territory_of(&state, &board, TileId(0)).unwrap();
        assert_eq!(
            joined.tiles,
            vec![TileId(0), TileId(1), TileId(2), TileId(3), TileId(4)]
        );
    }

    #[test]
    fn r_unit_04_units_on_the_way_do_not_block_but_the_destination_must_be_free() {
        let board = line(5);
        let mut state = land(&board);
        own(&mut state, Faction::Red, &[0, 1, 2, 3]);
        put(&mut state, 0, UnitKind::Pawn, Faction::Red);
        put(&mut state, 1, UnitKind::Knight, Faction::Red);
        let before = state.clone();
        assert_eq!(
            apply(&mut state, &board, mv(0, 1)),
            Err(RuleError::Occupied(TileId(1)))
        );
        assert_eq!(state, before);
        assert_eq!(
            reachable(&state, &board, TileId(0)),
            ids(&[(2, 2), (3, 3), (4, 4)])
        );
        assert!(apply(&mut state, &board, mv(0, 4)).is_ok());
    }

    #[test]
    fn r_unit_04_one_move_per_turn() {
        let board = GraphBoard::flower();
        let mut state = land(&board);
        own(&mut state, Faction::Red, &[0, 1]);
        own(&mut state, Faction::Yellow, &[4]);
        state.tile_mut(TileId(0)).cover = Cover::Capital;
        state.tile_mut(TileId(4)).cover = Cover::Capital;
        put(&mut state, 1, UnitKind::Pawn, Faction::Red);
        apply(&mut state, &board, mv(1, 0)).unwrap();
        assert!(state.tile(TileId(0)).unit.unwrap().acted);
        assert!(reachable(&state, &board, TileId(0)).is_empty());
        let before = state.clone();
        assert_eq!(
            apply(&mut state, &board, mv(0, 1)),
            Err(RuleError::AlreadyActed(TileId(0)))
        );
        assert_eq!(state, before);

        apply(&mut state, &board, Command::EndTurn).unwrap();
        assert!(
            reachable(&state, &board, TileId(0)).is_empty(),
            "not Red's turn"
        );
        apply(&mut state, &board, Command::EndTurn).unwrap();
        assert!(apply(&mut state, &board, mv(0, 1)).is_ok(), "a new turn");
    }

    #[test]
    fn r_unit_04_an_upgrade_uses_the_move() {
        let board = GraphBoard::flower();
        let mut state = land(&board);
        own(&mut state, Faction::Red, &[0, 1]);
        state.tile_mut(TileId(0)).cover = Cover::Capital;
        state
            .treasuries
            .insert(TileId(0), Settings::default().starting_treasury);
        put(&mut state, 1, UnitKind::Pawn, Faction::Red);
        apply(&mut state, &board, Command::Upgrade { at: TileId(1) }).unwrap();
        assert_eq!(
            apply(&mut state, &board, mv(1, 2)),
            Err(RuleError::AlreadyActed(TileId(1)))
        );
    }

    #[test]
    fn r_unit_04_refusals_name_the_reason_and_leave_the_state_untouched() {
        let board = GraphBoard::flower();
        let mut state = land(&board);
        own(&mut state, Faction::Red, &[0, 1]);
        put(&mut state, 0, UnitKind::Pawn, Faction::Red);
        put(&mut state, 4, UnitKind::Pawn, Faction::Yellow);
        state.tile_mut(TileId(3)).terrain = Terrain::Sea;
        let cases = [
            (mv(99, 1), RuleError::NoSuchTile(TileId(99))),
            (mv(0, 99), RuleError::NoSuchTile(TileId(99))),
            (mv(1, 2), RuleError::NoUnit(TileId(1))),
            (mv(4, 5), RuleError::NoUnit(TileId(4))),
            (mv(0, 3), RuleError::NotLand(TileId(3))),
            (
                mv(0, 0),
                RuleError::OutOfRange {
                    from: TileId(0),
                    to: TileId(0),
                },
            ),
        ];
        for (cmd, err) in cases {
            let mut s = state.clone();
            assert_eq!(apply(&mut s, &board, cmd), Err(err), "{cmd:?}");
            assert_eq!(s, state, "{cmd:?} leaves the state untouched");
        }
        assert!(reachable(&state, &board, TileId(99)).is_empty());
        assert!(reachable(&state, &board, TileId(1)).is_empty(), "no unit");
        assert!(
            reachable(&state, &board, TileId(4)).is_empty(),
            "enemy unit"
        );

        state.winner = Some(Faction::Yellow);
        assert!(reachable(&state, &board, TileId(0)).is_empty(), "game over");
        assert_eq!(
            apply(&mut state, &board, mv(0, 1)),
            Err(RuleError::GameOver)
        );
    }

    #[test]
    fn r_unit_05_pawn_enters_empty_forest_and_field_tiles_only() {
        let board = GraphBoard::flower();
        let mut state = land(&board);
        own(&mut state, Faction::Red, &[0]);
        own(&mut state, Faction::Yellow, &[1, 2, 3, 4]);
        put(&mut state, 0, UnitKind::Pawn, Faction::Red);
        state.tile_mut(TileId(1)).cover = Cover::Town;
        state.tile_mut(TileId(2)).cover = Cover::Capital;
        state.tile_mut(TileId(3)).cover = Cover::Field;
        put(&mut state, 4, UnitKind::Pawn, Faction::Yellow);
        state.tile_mut(TileId(5)).cover = Cover::Town; // a neutral village
        state.tile_mut(TileId(6)).cover = Cover::Forest;
        assert_eq!(reachable(&state, &board, TileId(0)), ids(&[(3, 1), (6, 1)]));
        for to in [1, 2, 4, 5] {
            let mut s = state.clone();
            assert_eq!(
                apply(&mut s, &board, mv(0, to)),
                Err(RuleError::Forbidden {
                    from: TileId(0),
                    to: TileId(to)
                }),
                "pawn 0 → {to}"
            );
            assert_eq!(s, state);
        }
    }

    #[test]
    fn r_unit_05_inside_its_territory_a_pawn_may_stand_on_towns_and_the_capital() {
        let board = GraphBoard::flower();
        let mut state = land(&board);
        own(&mut state, Faction::Red, &[0, 1, 2]);
        state.tile_mut(TileId(0)).cover = Cover::Capital;
        state.tile_mut(TileId(2)).cover = Cover::Town;
        put(&mut state, 1, UnitKind::Pawn, Faction::Red);
        let reach = reachable(&state, &board, TileId(1));
        assert!(reach.contains(&(TileId(0), 1)) && reach.contains(&(TileId(2), 1)));
        assert_eq!(
            apply(&mut state, &board, mv(1, 2)),
            Ok(vec![Event::UnitMoved {
                from: TileId(1),
                to: TileId(2)
            }])
        );
        assert_eq!(state.tile(TileId(2)).cover, Cover::Town, "own town stays");
    }

    #[test]
    fn r_unit_10_entering_claims_the_tile_from_nobody_or_an_enemy() {
        let board = GraphBoard::flower();
        let mut state = land(&board);
        own(&mut state, Faction::Red, &[0]);
        own(&mut state, Faction::Yellow, &[2]);
        put(&mut state, 0, UnitKind::Pawn, Faction::Red);
        put(&mut state, 1, UnitKind::Pawn, Faction::Red);
        state.tile_mut(TileId(1)).owner = Some(Faction::Red);
        assert_eq!(
            apply(&mut state, &board, mv(0, 6)),
            Ok(vec![
                Event::UnitMoved {
                    from: TileId(0),
                    to: TileId(6)
                },
                Event::OwnerChanged {
                    tile: TileId(6),
                    from: None,
                    to: Some(Faction::Red)
                },
            ])
        );
        assert_eq!(
            apply(&mut state, &board, mv(1, 2)),
            Ok(vec![
                Event::UnitMoved {
                    from: TileId(1),
                    to: TileId(2)
                },
                Event::OwnerChanged {
                    tile: TileId(2),
                    from: Some(Faction::Yellow),
                    to: Some(Faction::Red)
                },
            ])
        );
        assert_eq!(state.tile(TileId(0)).owner, Some(Faction::Red), "kept");
        assert_eq!(state.tile(TileId(0)).unit, None, "left behind");
        let moved = state.tile(TileId(6)).unit.unwrap();
        assert_eq!(
            (moved.kind, moved.owner, moved.acted),
            (UnitKind::Pawn, Faction::Red, true)
        );
    }

    #[test]
    fn r_for_02_entering_a_forest_clears_it_inside_and_outside_the_territory() {
        let board = GraphBoard::flower();
        let mut state = land(&board);
        own(&mut state, Faction::Red, &[0, 1]);
        state.tile_mut(TileId(1)).cover = Cover::Forest;
        state.tile_mut(TileId(4)).cover = Cover::Forest;
        put(&mut state, 0, UnitKind::Pawn, Faction::Red);
        put(&mut state, 2, UnitKind::Warrior, Faction::Red);
        state.tile_mut(TileId(2)).owner = Some(Faction::Red);
        assert_eq!(
            apply(&mut state, &board, mv(0, 1)),
            Ok(vec![
                Event::UnitMoved {
                    from: TileId(0),
                    to: TileId(1)
                },
                Event::CoverChanged {
                    tile: TileId(1),
                    from: Cover::Forest,
                    to: Cover::None
                },
            ])
        );
        assert_eq!(
            apply(&mut state, &board, mv(2, 4)),
            Ok(vec![
                Event::UnitMoved {
                    from: TileId(2),
                    to: TileId(4)
                },
                Event::OwnerChanged {
                    tile: TileId(4),
                    from: None,
                    to: Some(Faction::Red)
                },
                Event::CoverChanged {
                    tile: TileId(4),
                    from: Cover::Forest,
                    to: Cover::None
                },
            ])
        );
        assert_eq!(state.tile(TileId(1)).cover, Cover::None);
        assert_eq!(state.tile(TileId(4)).cover, Cover::None);
    }

    #[test]
    fn r_bld_03_an_enemy_field_entered_becomes_empty_an_own_field_stays() {
        let board = GraphBoard::flower();
        let mut state = land(&board);
        own(&mut state, Faction::Red, &[0, 1]);
        own(&mut state, Faction::Yellow, &[2]);
        state.tile_mut(TileId(1)).cover = Cover::Field;
        state.tile_mut(TileId(2)).cover = Cover::Field;
        state.tile_mut(TileId(4)).cover = Cover::Field; // unowned
        put(&mut state, 0, UnitKind::Pawn, Faction::Red);
        put(&mut state, 3, UnitKind::Pawn, Faction::Red);
        state.tile_mut(TileId(3)).owner = Some(Faction::Red);
        put(&mut state, 6, UnitKind::Pawn, Faction::Red);
        state.tile_mut(TileId(6)).owner = Some(Faction::Red);

        assert_eq!(
            apply(&mut state, &board, mv(0, 1)),
            Ok(vec![Event::UnitMoved {
                from: TileId(0),
                to: TileId(1)
            }])
        );
        assert_eq!(state.tile(TileId(1)).cover, Cover::Field);
        assert_eq!(
            apply(&mut state, &board, mv(3, 2)),
            Ok(vec![
                Event::UnitMoved {
                    from: TileId(3),
                    to: TileId(2)
                },
                Event::OwnerChanged {
                    tile: TileId(2),
                    from: Some(Faction::Yellow),
                    to: Some(Faction::Red)
                },
                Event::CoverChanged {
                    tile: TileId(2),
                    from: Cover::Field,
                    to: Cover::None
                },
            ])
        );
        let events = apply(&mut state, &board, mv(6, 5)).unwrap();
        assert_eq!(events.len(), 2, "bare neutral land: move and claim only");
        state.tile_mut(TileId(5)).unit.as_mut().unwrap().acted = false;
        let events = apply(&mut state, &board, mv(5, 4)).unwrap();
        assert!(
            events.contains(&Event::CoverChanged {
                tile: TileId(4),
                from: Cover::Field,
                to: Cover::None
            }),
            "a neutral field is foreign too: {events:?}"
        );
    }

    #[test]
    fn warriors_and_knights_move_like_pawns_until_r_unit_06_07_land() {
        let board = GraphBoard::flower();
        let mut state = land(&board);
        own(&mut state, Faction::Red, &[0]);
        own(&mut state, Faction::Yellow, &[1, 2, 3]);
        state.tile_mut(TileId(1)).cover = Cover::Town;
        put(&mut state, 2, UnitKind::Pawn, Faction::Yellow);
        put(&mut state, 3, UnitKind::Warrior, Faction::Yellow);
        put(&mut state, 0, UnitKind::Warrior, Faction::Red);
        let expect = |s: &GameState, to: u32| {
            let mut s = s.clone();
            apply(&mut s, &board, mv(0, to))
        };
        assert_eq!(
            expect(&state, 1),
            Err(RuleError::NotYetImplemented("R-UNIT-06"))
        );
        assert_eq!(
            expect(&state, 2),
            Err(RuleError::NotYetImplemented("R-UNIT-06"))
        );
        assert_eq!(
            expect(&state, 3),
            Err(RuleError::Forbidden {
                from: TileId(0),
                to: TileId(3)
            }),
            "a warrior never takes a warrior"
        );
        assert_eq!(
            reachable(&state, &board, TileId(0)),
            ids(&[(4, 1), (5, 1), (6, 1)])
        );
        state.tile_mut(TileId(0)).unit.as_mut().unwrap().kind = UnitKind::Knight;
        assert_eq!(
            expect(&state, 3),
            Err(RuleError::NotYetImplemented("R-UNIT-07"))
        );
        assert_eq!(
            expect(&state, 1),
            Err(RuleError::NotYetImplemented("R-UNIT-06"))
        );
    }

    /// Fewest steps to `to` over every simple path of R-UNIT-04, found by exhaustive search:
    /// every tile strictly between `from` and the destination is owned by `owner`, a destination
    /// of `owner` is at most `MOVE_RANGE_OWN` steps away, any other at most one step more.
    fn brute_force_steps(
        state: &GameState,
        board: &GraphBoard,
        from: TileId,
        owner: Faction,
    ) -> Vec<Option<u32>> {
        fn walk(
            state: &GameState,
            board: &GraphBoard,
            owner: Faction,
            path: &mut Vec<TileId>,
            best: &mut Vec<Option<u32>>,
        ) {
            let here = *path.last().unwrap();
            let steps = path.len() as u32 - 1;
            if steps > 0 {
                let own = state.tile(here).owner == Some(owner);
                let limit = if own {
                    MOVE_RANGE_OWN
                } else {
                    MOVE_RANGE_OWN + 1
                };
                if steps <= limit && best[here.index()].is_none_or(|b| steps < b) {
                    best[here.index()] = Some(steps);
                }
                // Only own tiles are walked through; past the fourth step only a claim is left.
                if !own || steps > MOVE_RANGE_OWN {
                    return;
                }
            }
            for &next in board.neighbors(here) {
                if !path.contains(&next) {
                    path.push(next);
                    walk(state, board, owner, path, best);
                    path.pop();
                }
            }
        }
        let mut best = vec![None; state.tiles.len()];
        walk(state, board, owner, &mut vec![from], &mut best);
        best
    }

    /// Whether R-UNIT-04/05 let a unit of `owner` end on `to` today, range aside.
    fn may_end_on(state: &GameState, owner: Faction, to: TileId) -> bool {
        let t = state.tile(to);
        t.terrain.is_land()
            && t.unit.is_none()
            && (t.owner == Some(owner)
                || matches!(t.cover, Cover::None | Cover::Forest | Cover::Field))
    }

    fn arb_tile() -> impl Strategy<Value = Tile> {
        let owner = prop_oneof![
            Just(None),
            Just(Some(Faction::Red)),
            Just(Some(Faction::Yellow))
        ];
        let cover = prop_oneof![
            Just(Cover::None),
            Just(Cover::Field),
            Just(Cover::Forest),
            Just(Cover::Town),
            Just(Cover::Capital)
        ];
        let unit = prop::option::weighted(
            0.35,
            (
                prop_oneof![
                    Just(UnitKind::Pawn),
                    Just(UnitKind::Warrior),
                    Just(UnitKind::Knight)
                ],
                prop_oneof![Just(Faction::Red), Just(Faction::Yellow)],
                any::<bool>(),
            ),
        );
        (prop::bool::weighted(0.85), owner, cover, unit).prop_map(
            |(is_land, owner, cover, unit)| {
                if !is_land {
                    return Tile {
                        terrain: Terrain::Sea,
                        cover: Cover::None,
                        owner: None,
                        unit: None,
                        capital_born: None,
                    };
                }
                let cover = if cover == Cover::Capital && owner.is_none() {
                    Cover::None
                } else {
                    cover
                };
                Tile {
                    terrain: Terrain::Land,
                    cover,
                    owner,
                    unit: unit.map(|(kind, owner, acted)| Unit {
                        kind,
                        owner,
                        born: 0,
                        acted,
                    }),
                    capital_born: (cover == Cover::Capital).then_some(0),
                }
            },
        )
    }

    proptest! {
        #![proptest_config(ProptestConfig::with_cases(96))]

        /// On random 19-tile boards, for every pair of tiles: `apply` accepts the move exactly
        /// when `reachable` lists it, `reachable` agrees with an exhaustive path search, a
        /// refusal changes nothing and an accepted move has every effect of R-UNIT-04/10,
        /// R-FOR-02 and R-BLD-03.
        #[test]
        fn r_unit_04_reachable_is_exactly_what_apply_accepts(
            tiles in prop::collection::vec(arb_tile(), 19),
        ) {
            let board = hex19();
            let mut state = land(&board);
            state.tiles = tiles;
            for from in state.ids() {
                let reach = reachable(&state, &board, from);
                let mover = state
                    .tile(from)
                    .unit
                    .filter(|u| u.owner == state.current && !u.acted);
                match mover {
                    None => prop_assert!(reach.is_empty(), "{from}: {reach:?}"),
                    Some(u) => {
                        let oracle: Vec<(TileId, u32)> =
                            brute_force_steps(&state, &board, from, u.owner)
                                .into_iter()
                                .enumerate()
                                .filter_map(|(i, s)| Some((TileId(i as u32), s?)))
                                .filter(|&(to, _)| may_end_on(&state, u.owner, to))
                                .collect();
                        prop_assert_eq!(&reach, &oracle, "from {}", from);
                    }
                }
                for to in state.ids() {
                    let mut after = state.clone();
                    let listed = reach.iter().any(|&(t, _)| t == to);
                    match apply(&mut after, &board, Command::MoveUnit { from, to }) {
                        Err(e) => {
                            prop_assert!(!listed, "{from} → {to} listed but refused: {e}");
                            prop_assert_eq!(&after, &state, "{} → {} refused", from, to);
                        }
                        Ok(events) => {
                            prop_assert!(listed, "{from} → {to} accepted but not listed");
                            let unit = state.tile(from).unit.unwrap();
                            let before = *state.tile(to);
                            let foreign = before.owner != Some(unit.owner);
                            let cleared = before.cover == Cover::Forest
                                || (foreign && matches!(before.cover, Cover::Field | Cover::Town));
                            let mut expected = vec![Event::UnitMoved { from, to }];
                            if foreign {
                                expected.push(Event::OwnerChanged {
                                    tile: to,
                                    from: before.owner,
                                    to: Some(unit.owner),
                                });
                            }
                            if cleared {
                                expected.push(Event::CoverChanged {
                                    tile: to,
                                    from: before.cover,
                                    to: Cover::None,
                                });
                            }
                            prop_assert_eq!(&events, &expected, "{} → {}", from, to);
                            let dest = after.tile(to);
                            prop_assert_eq!(after.tile(from).unit, None);
                            prop_assert_eq!(dest.unit, Some(Unit { acted: true, ..unit }));
                            prop_assert_eq!(dest.owner, Some(unit.owner));
                            let cover = if cleared { Cover::None } else { before.cover };
                            prop_assert_eq!(dest.cover, cover);
                            let changed: Vec<TileId> =
                                after.ids().filter(|&i| after.tile(i) != state.tile(i)).collect();
                            prop_assert_eq!(changed, vec![from.min(to), from.max(to)]);
                        }
                    }
                }
            }
        }
    }
}
