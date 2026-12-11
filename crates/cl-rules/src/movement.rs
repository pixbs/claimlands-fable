//! Unit movement and claiming: R-UNIT-04, R-UNIT-10, R-FOR-02, R-BLD-03. Which tiles a unit
//! may enter and what it takes there (R-UNIT-05..07) is `crate::capture`; what entering an enemy
//! capital does (R-CAP-01, R-CAP-02) is `crate::capital`; what a claim does to the territories
//! around it (R-CAP-03..05) is `crate::territory`.
//!
//! One search serves both the UI and `apply`: [`reachable`] lists exactly the destinations for
//! which `apply` accepts `Command::MoveUnit`, so highlighting, legal-command enumeration and the
//! rules can never disagree. [`move_path`] reads the same search for the way a move takes.

use std::collections::VecDeque;

use cl_model::{Board, Cover, TileId};

use crate::apply::check_tile;
use crate::capture::{self, enters_enemy_capital, take};
use crate::command::{Event, RuleError};
use crate::constants::{MOVE_RANGE_CLAIM, MOVE_RANGE_OWN};
use crate::state::{GameState, Unit};
use crate::territory::settle_claim;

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
    let range = Range::of_unit(state, board, from, unit);
    let mut out: Vec<(TileId, u32)> = range
        .reached
        .iter()
        .filter_map(|&(to, _)| {
            let steps = range.steps(to)?;
            capture::entry(state, unit, from, to)
                .ok()
                .map(|_| (to, steps))
        })
        .collect();
    out.sort_unstable_by_key(|&(to, _)| to);
    out
}

/// R-UNIT-04 and R-UNIT-10: moves the unit on `from` to `to`, takes the enemy unit standing
/// there (R-UNIT-06, R-UNIT-07), claims `to`, clears a forest (R-FOR-02), destroys a foreign
/// field or town (R-BLD-03), captures a foreign capital (R-CAP-01, R-CAP-02) and settles the
/// territories the claim split or joined (R-CAP-03..05). Every check runs before the first
/// write. A taken unit is reported before the move, so a view that replays the events in order
/// removes it before the mover arrives on its tile.
pub(crate) fn move_unit(
    state: &mut GameState,
    board: &dyn Board,
    from: TileId,
    to: TileId,
) -> Result<Vec<Event>, RuleError> {
    let unit = mover(state, from)?;
    check_tile(state, to)?;
    let in_range = Range::of_unit(state, board, from, unit).steps(to).is_some();
    if !in_range {
        return Err(RuleError::OutOfRange { from, to });
    }
    let victim = capture::entry(state, unit, from, to)?;
    let captures_capital = enters_enemy_capital(state, unit, to);

    let mut events = Vec::new();
    if let Some(victim) = victim {
        events.push(take(state, unit.owner, to, victim));
    }
    events.push(Event::UnitMoved { from, to });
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
    if foreign {
        events.extend(settle_claim(
            state,
            board,
            to,
            previous_owner,
            captures_capital,
        ));
    }
    Ok(events)
}

/// The unit on `from` if the current faction may still move it this turn.
pub(crate) fn mover(state: &GameState, from: TileId) -> Result<Unit, RuleError> {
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

/// Marks a tile the search has not reached in [`Range::walked`].
const UNREACHED: u8 = u8::MAX;

/// Room reserved for the tiles one search reaches, so the lists rarely grow: a four-step walk
/// on hexagons covers up to 61 tiles and the claims around them 30 more.
const REACH_CAPACITY: usize = 96;

// Step counts are stored in a byte; the longest is a full walk plus the claim.
const _: () = assert!(MOVE_RANGE_OWN + MOVE_RANGE_CLAIM < UNREACHED as u32);

/// R-UNIT-04 range of one unit: the fewest steps from `from` to each tile, walking at most
/// `MOVE_RANGE_OWN` steps through tiles of the unit's owner and then at most one step onto any
/// other tile. Units on the way do not block (only the destination must be free), and nothing
/// here checks what the destination holds: that is [`capture::entry`]. Both [`reachable`] and
/// [`move_path`] read it, so the range and the way drawn can never disagree.
///
/// The walk touches a few dozen tiles of a board of hundreds, so the search keeps one byte per
/// tile and lists the tiles it reached instead of building a step count for every tile.
struct Range {
    from: TileId,
    /// Per tile id: the steps to it, or [`UNREACHED`]. An own tile records the walk through the
    /// territory, any other tile the claim; one tile is never both.
    walked: Vec<u8>,
    /// The tiles with a step count, `from` included, in the order the search reached them, each
    /// with the tile its first and shortest step came from (`from` comes from itself).
    reached: Vec<(TileId, TileId)>,
}

impl Range {
    /// The search from `from`, where `own` says which tiles belong to the mover's faction.
    fn search(board: &dyn Board, from: TileId, own: impl Fn(TileId) -> bool) -> Self {
        let byte = |steps: u32| u8::try_from(steps).expect("step counts fit a byte");
        let mut walked = vec![UNREACHED; board.tile_count()];
        let mut reached = Vec::with_capacity(REACH_CAPACITY);
        reached.push((from, from));
        walked[from.index()] = 0;
        // Breadth-first through the territory: tiles leave the queue in non-decreasing step
        // order, so the first step count written for a tile is its minimum. `from` starts the
        // walk whoever owns it and is never a destination, so its count of 0 stays.
        let mut queue = VecDeque::with_capacity(REACH_CAPACITY);
        queue.push_back(from);
        while let Some(id) = queue.pop_front() {
            let steps = u32::from(walked[id.index()]);
            for &next in board.neighbors(id) {
                let k = next.index();
                if walked[k] != UNREACHED {
                    continue;
                }
                if own(next) {
                    if steps < MOVE_RANGE_OWN {
                        walked[k] = byte(steps + 1);
                        reached.push((next, id));
                        queue.push_back(next);
                    }
                } else {
                    walked[k] = byte(steps + MOVE_RANGE_CLAIM);
                    reached.push((next, id));
                }
            }
        }
        Self {
            from,
            walked,
            reached,
        }
    }

    /// The search for the unit on `from` in `state`.
    fn of_unit(state: &GameState, board: &dyn Board, from: TileId, unit: Unit) -> Self {
        debug_assert_eq!(
            state.tiles.len(),
            board.tile_count(),
            "state and board disagree on tile count"
        );
        Self::search(board, from, |id| state.tile(id).owner == Some(unit.owner))
    }

    /// The fewest steps to `to`; `None` out of range, for `from` itself and for ids beyond the
    /// board.
    fn steps(&self, to: TileId) -> Option<u32> {
        let &walked = self.walked.get(to.index())?;
        (to != self.from && walked != UNREACHED).then_some(u32::from(walked))
    }

    /// The tile the shortest step onto `id` came from; `None` for tiles the search did not
    /// reach.
    fn via(&self, id: TileId) -> Option<TileId> {
        self.reached
            .iter()
            .find(|&&(tile, _)| tile == id)
            .map(|&(_, via)| via)
    }
}

/// The tiles a move from `from` to `to` crosses, both ends included, in order: the walk whose
/// length [`reachable`] reports, so a view can draw the move tile by tile along the way the rules
/// took. `own` says which tiles belong to the mover's faction as the move starts.
///
/// Among walks of equal length the first one the search finds is taken: neighbours in board
/// order, breadth first, so the same board and owners always give the same path. `None` when
/// `to` is `from`, off the board or out of R-UNIT-04 range. Nothing here checks what `to` holds
/// (that is the rules' `entry`), so a path also exists for a move `apply` would refuse there.
pub fn move_path(
    board: &dyn Board,
    from: TileId,
    to: TileId,
    own: impl Fn(TileId) -> bool,
) -> Option<Vec<TileId>> {
    if from.index() >= board.tile_count() || to.index() >= board.tile_count() {
        return None;
    }
    let range = Range::search(board, from, own);
    let steps = range.steps(to)?;
    let mut path = vec![to];
    let mut here = to;
    while here != from {
        here = range.via(here)?;
        path.push(here);
    }
    path.reverse();
    debug_assert_eq!(path.len() as u32, steps + 1, "one tile per step");
    Some(path)
}

#[cfg(test)]
#[allow(clippy::pedantic)]
mod tests {
    use cl_model::{Faction, GraphBoard, Terrain, TileState, WorldSnapshot};
    use proptest::prelude::*;

    use super::*;
    use crate::{Command, DeathCause, Settings, Tile, Treasury, apply, territory_of};
    use cl_model::UnitKind;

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

    /// A capital founded at the start of the match with an empty treasury.
    fn capital(state: &mut GameState, at: u32) {
        let tile = state.tile_mut(TileId(at));
        tile.cover = Cover::Capital;
        tile.capital_born = Some(0);
        state.treasuries.insert(TileId(at), Treasury::default());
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
    fn r_unit_04_move_path_walks_the_territory_then_steps_out() {
        let (board, state) = snake();
        let own = |t: TileId| state.tile(t).owner == Some(Faction::Red);
        let path = |to: u32| {
            move_path(&board, TileId(16), TileId(to), own)
                .map(|p| p.iter().map(|t| t.0).collect::<Vec<_>>())
        };
        // Round the arc, never across the foreign middle.
        assert_eq!(path(11), Some(vec![16, 17, 18, 15, 11]));
        assert_eq!(path(10), Some(vec![16, 17, 18, 15, 10]));
        assert_eq!(path(12), Some(vec![16, 12]));
        assert_eq!(path(14), Some(vec![16, 17, 14]));
        // Out of range, the start itself, off the board.
        assert_eq!(path(9), None);
        assert_eq!(path(6), None);
        assert_eq!(path(16), None);
        assert_eq!(move_path(&board, TileId(16), TileId(19), own), None);
        assert_eq!(move_path(&board, TileId(19), TileId(16), own), None);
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
        own(&mut state, Faction::Red, &[0, 1]);
        own(&mut state, Faction::Yellow, &[2, 3]);
        capital(&mut state, 1);
        capital(&mut state, 3);
        put(&mut state, 0, UnitKind::Pawn, Faction::Red);
        put(&mut state, 1, UnitKind::Pawn, Faction::Red);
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
        own(&mut state, Faction::Red, &[0, 1, 2]);
        capital(&mut state, 0);
        state.tile_mut(TileId(1)).cover = Cover::Forest;
        state.tile_mut(TileId(4)).cover = Cover::Forest;
        put(&mut state, 0, UnitKind::Pawn, Faction::Red);
        put(&mut state, 2, UnitKind::Warrior, Faction::Red);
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
        own(&mut state, Faction::Red, &[0, 1, 3, 6]);
        own(&mut state, Faction::Yellow, &[2]);
        capital(&mut state, 0);
        state.tile_mut(TileId(1)).cover = Cover::Field;
        state.tile_mut(TileId(2)).cover = Cover::Field;
        state.tile_mut(TileId(4)).cover = Cover::Field; // unowned
        put(&mut state, 0, UnitKind::Pawn, Faction::Red);
        put(&mut state, 3, UnitKind::Pawn, Faction::Red);
        put(&mut state, 6, UnitKind::Pawn, Faction::Red);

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

    fn died(at: u32, kind: UnitKind) -> Event {
        Event::UnitDied {
            tile: TileId(at),
            kind,
            cause: DeathCause::Captured,
        }
    }

    fn forbidden(from: u32, to: u32) -> RuleError {
        RuleError::Forbidden {
            from: TileId(from),
            to: TileId(to),
        }
    }

    /// Red holds the centre of the flower, its capital; Yellow holds ring tiles 1–4: a town on
    /// 1, a pawn on 2, a warrior on its capital 3, a knight on 4. Tile 5 is a neutral town, tile
    /// 6 bare neutral land.
    fn front(attacker: UnitKind) -> (GraphBoard, GameState) {
        let board = GraphBoard::flower();
        let mut state = land(&board);
        own(&mut state, Faction::Red, &[0]);
        own(&mut state, Faction::Yellow, &[1, 2, 3, 4]);
        capital(&mut state, 0);
        capital(&mut state, 3);
        state.tile_mut(TileId(1)).cover = Cover::Town;
        state.tile_mut(TileId(5)).cover = Cover::Town;
        put(&mut state, 0, attacker, Faction::Red);
        put(&mut state, 2, UnitKind::Pawn, Faction::Yellow);
        put(&mut state, 3, UnitKind::Warrior, Faction::Yellow);
        put(&mut state, 4, UnitKind::Knight, Faction::Yellow);
        (board, state)
    }

    #[test]
    fn r_unit_06_a_warrior_takes_an_enemy_pawn_and_claims_its_tile() {
        let (board, mut state) = front(UnitKind::Warrior);
        assert_eq!(
            apply(&mut state, &board, mv(0, 2)),
            Ok(vec![
                died(2, UnitKind::Pawn),
                Event::UnitMoved {
                    from: TileId(0),
                    to: TileId(2)
                },
                Event::OwnerChanged {
                    tile: TileId(2),
                    from: Some(Faction::Yellow),
                    to: Some(Faction::Red)
                },
                // The claim cuts Yellow's town on 1 off its capital: it becomes the capital of
                // the new part (R-CAP-02, R-CAP-03), with no gold or wheat to share.
                Event::CapitalMoved {
                    from: None,
                    to: TileId(1)
                },
                Event::CoverChanged {
                    tile: TileId(1),
                    from: Cover::Town,
                    to: Cover::Capital
                },
            ])
        );
        let dest = state.tile(TileId(2));
        assert_eq!(dest.owner, Some(Faction::Red));
        assert_eq!(
            dest.unit.map(|u| (u.kind, u.owner, u.acted)),
            Some((UnitKind::Warrior, Faction::Red, true)),
            "the taker stands where the pawn stood"
        );
        assert_eq!(state.tile(TileId(0)).unit, None);
    }

    #[test]
    fn r_unit_06_a_warrior_never_takes_a_warrior_or_a_knight() {
        let (board, state) = front(UnitKind::Warrior);
        for to in [3, 4] {
            let mut s = state.clone();
            assert_eq!(apply(&mut s, &board, mv(0, to)), Err(forbidden(0, to)));
            assert_eq!(s, state, "refused 0 → {to} leaves the state untouched");
        }
        assert_eq!(
            reachable(&state, &board, TileId(0)),
            ids(&[(1, 1), (2, 1), (5, 1), (6, 1)])
        );
    }

    #[test]
    fn r_unit_06_a_warrior_enters_enemy_and_neutral_towns_and_razes_them() {
        let (board, mut state) = front(UnitKind::Warrior);
        let mut s = state.clone();
        assert_eq!(
            apply(&mut s, &board, mv(0, 1)),
            Ok(vec![
                Event::UnitMoved {
                    from: TileId(0),
                    to: TileId(1)
                },
                Event::OwnerChanged {
                    tile: TileId(1),
                    from: Some(Faction::Yellow),
                    to: Some(Faction::Red)
                },
                Event::CoverChanged {
                    tile: TileId(1),
                    from: Cover::Town,
                    to: Cover::None
                },
            ])
        );
        let events = apply(&mut state, &board, mv(0, 5)).unwrap();
        assert!(
            events.contains(&Event::CoverChanged {
                tile: TileId(5),
                from: Cover::Town,
                to: Cover::None
            }),
            "a neutral town is foreign too (R-BLD-03): {events:?}"
        );
    }

    #[test]
    fn r_unit_06_a_warrior_takes_a_pawn_standing_on_an_enemy_town() {
        let (board, mut state) = front(UnitKind::Warrior);
        put(&mut state, 1, UnitKind::Pawn, Faction::Yellow);
        assert_eq!(
            apply(&mut state, &board, mv(0, 1)),
            Ok(vec![
                died(1, UnitKind::Pawn),
                Event::UnitMoved {
                    from: TileId(0),
                    to: TileId(1)
                },
                Event::OwnerChanged {
                    tile: TileId(1),
                    from: Some(Faction::Yellow),
                    to: Some(Faction::Red)
                },
                Event::CoverChanged {
                    tile: TileId(1),
                    from: Cover::Town,
                    to: Cover::None
                },
            ])
        );
    }

    #[test]
    fn r_unit_06_never_a_tile_with_an_allied_unit() {
        // Red's own units are its only allies. A knight that may take anything still may not
        // take one of them, inside the territory or outside it.
        let (board, mut state) = front(UnitKind::Knight);
        put(&mut state, 6, UnitKind::Pawn, Faction::Red);
        own(&mut state, Faction::Red, &[1]);
        put(&mut state, 1, UnitKind::Pawn, Faction::Red);
        for to in [1, 6] {
            let mut s = state.clone();
            assert_eq!(
                apply(&mut s, &board, mv(0, to)),
                Err(RuleError::Occupied(TileId(to)))
            );
            assert_eq!(s, state);
        }
        assert!(
            !reachable(&state, &board, TileId(0))
                .iter()
                .any(|&(t, _)| t == TileId(1) || t == TileId(6))
        );
    }

    #[test]
    fn r_unit_06_r_cap_01_warriors_and_knights_capture_an_enemy_capital() {
        for attacker in [UnitKind::Pawn, UnitKind::Warrior, UnitKind::Knight] {
            let (board, mut state) = front(attacker);
            // Yellow's capital stands on its town on 1 instead of on 3.
            state.tile_mut(TileId(3)).cover = Cover::None;
            state.tile_mut(TileId(3)).capital_born = None;
            state.treasuries.remove(&TileId(3));
            for (at, gold) in [(0, 5), (1, 8)] {
                let tile = state.tile_mut(TileId(at));
                tile.cover = Cover::Capital;
                tile.capital_born = Some(0);
                state
                    .treasuries
                    .insert(TileId(at), Treasury { gold, wheat: 4 });
            }
            put(&mut state, 1, UnitKind::Pawn, Faction::Yellow);
            let before = state.clone();
            let result = apply(&mut state, &board, mv(0, 1));
            if attacker == UnitKind::Pawn {
                assert_eq!(result, Err(forbidden(0, 1)));
                assert_eq!(state, before, "nothing taken, nothing counted");
                assert!(
                    !reachable(&state, &board, TileId(0))
                        .iter()
                        .any(|&(t, _)| t == TileId(1))
                );
                continue;
            }
            assert!(
                reachable(&before, &board, TileId(0))
                    .iter()
                    .any(|&(t, _)| t == TileId(1)),
                "{attacker:?}"
            );
            // Yellow keeps the arc 2–3–4, whose centre is 3; Red's capital on 0 takes a
            // quarter of 8 gold.
            assert_eq!(
                result,
                Ok(vec![
                    died(1, UnitKind::Pawn),
                    Event::UnitMoved {
                        from: TileId(0),
                        to: TileId(1)
                    },
                    Event::OwnerChanged {
                        tile: TileId(1),
                        from: Some(Faction::Yellow),
                        to: Some(Faction::Red)
                    },
                    Event::TreasuryChanged {
                        capital: TileId(1),
                        gold: -2,
                        wheat: 0
                    },
                    Event::TreasuryChanged {
                        capital: TileId(0),
                        gold: 2,
                        wheat: 0
                    },
                    Event::CoverChanged {
                        tile: TileId(1),
                        from: Cover::Capital,
                        to: Cover::None
                    },
                    Event::CapitalMoved {
                        from: Some(TileId(1)),
                        to: TileId(3)
                    },
                    Event::CoverChanged {
                        tile: TileId(3),
                        from: Cover::None,
                        to: Cover::Capital
                    },
                ]),
                "{attacker:?}"
            );
            assert_eq!(state.treasuries[&TileId(0)], Treasury { gold: 7, wheat: 4 });
            assert_eq!(state.treasuries[&TileId(3)], Treasury { gold: 6, wheat: 4 });
            assert!(!state.treasuries.contains_key(&TileId(1)));
            assert_eq!(state.stats.killed[&Faction::Red], 1);
        }
    }

    #[test]
    fn r_unit_07_a_knight_takes_any_enemy_unit() {
        for (to, kind) in [
            (2, UnitKind::Pawn),
            (3, UnitKind::Warrior),
            (4, UnitKind::Knight),
        ] {
            let (board, mut state) = front(UnitKind::Knight);
            assert_eq!(
                reachable(&state, &board, TileId(0)),
                ids(&[(1, 1), (2, 1), (3, 1), (4, 1), (5, 1), (6, 1)])
            );
            let events = apply(&mut state, &board, mv(0, to)).unwrap();
            assert_eq!(events[0], died(to, kind), "{kind:?}");
            let dest = state.tile(TileId(to)).unit.unwrap();
            assert_eq!((dest.kind, dest.owner), (UnitKind::Knight, Faction::Red));
        }
    }

    #[test]
    fn r_unit_05_a_pawn_takes_nothing() {
        let (board, state) = front(UnitKind::Pawn);
        for to in [1, 2, 3, 4, 5] {
            let mut s = state.clone();
            assert_eq!(apply(&mut s, &board, mv(0, to)), Err(forbidden(0, to)));
            assert_eq!(s, state);
        }
        assert_eq!(reachable(&state, &board, TileId(0)), ids(&[(6, 1)]));
    }

    #[test]
    fn r_stat_01_takes_count_kills_for_the_taker_and_losses_per_victim_faction() {
        let board = GraphBoard::flower();
        let mut state = land(&board);
        state.settings.factions = vec![Faction::Red, Faction::Yellow, Faction::Green];
        own(&mut state, Faction::Red, &[0, 1, 2]);
        own(&mut state, Faction::Yellow, &[3, 4]);
        own(&mut state, Faction::Green, &[5]);
        put(&mut state, 0, UnitKind::Knight, Faction::Red);
        put(&mut state, 1, UnitKind::Knight, Faction::Red);
        put(&mut state, 2, UnitKind::Warrior, Faction::Red);
        put(&mut state, 3, UnitKind::Knight, Faction::Yellow);
        put(&mut state, 4, UnitKind::Pawn, Faction::Yellow);
        put(&mut state, 5, UnitKind::Pawn, Faction::Green);
        apply(&mut state, &board, mv(0, 3)).unwrap();
        apply(&mut state, &board, mv(1, 5)).unwrap();
        apply(&mut state, &board, mv(2, 4)).unwrap();
        let tally = |m: &std::collections::BTreeMap<Faction, u32>| {
            m.iter().map(|(&f, &n)| (f, n)).collect::<Vec<_>>()
        };
        assert_eq!(tally(&state.stats.killed), vec![(Faction::Red, 3)]);
        assert_eq!(
            tally(&state.stats.lost),
            vec![(Faction::Yellow, 2), (Faction::Green, 1)]
        );
        assert!([3, 4, 5].iter().all(|&t| {
            state
                .tile(TileId(t))
                .unit
                .is_some_and(|u| u.owner == Faction::Red)
        }));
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

    /// Whether R-UNIT-04..07 let `unit` end on `to` today, range aside, written out case by
    /// case from `docs/design/rules.md` rather than from the matrix in `crate::capture`.
    fn may_end_on(state: &GameState, unit: Unit, to: TileId) -> bool {
        let t = state.tile(to);
        let rank = |k: UnitKind| match k {
            UnitKind::Pawn => 0,
            UnitKind::Warrior => 1,
            UnitKind::Knight => 2,
        };
        let unit_ok = match t.unit {
            None => true,
            Some(other) if other.owner == unit.owner => false,
            // A warrior takes pawns, a knight takes anything.
            Some(other) => match unit.kind {
                UnitKind::Pawn => false,
                UnitKind::Warrior => rank(other.kind) == 0,
                UnitKind::Knight => true,
            },
        };
        let cover_ok = t.owner == Some(unit.owner)
            || match t.cover {
                Cover::None | Cover::Forest | Cover::Field => true,
                Cover::Town | Cover::Capital => rank(unit.kind) >= 1,
            };
        t.terrain.is_land() && unit_ok && cover_ok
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
        /// refusal changes nothing and an accepted move has every effect of R-UNIT-04/06/07/10,
        /// R-FOR-02, R-BLD-03 and R-STAT-01.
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
                                .filter(|&(to, _)| may_end_on(&state, u, to))
                                .collect();
                        prop_assert_eq!(&reach, &oracle, "from {}", from);
                    }
                }
                if let Some(u) = mover {
                    let own = |t: TileId| state.tile(t).owner == Some(u.owner);
                    for &(to, steps) in &reach {
                        let path = move_path(&board, from, to, own).expect("a listed move has a path");
                        prop_assert_eq!(path.len() as u32, steps + 1, "{} → {}: {:?}", from, to, path);
                        prop_assert_eq!(path.first(), Some(&from));
                        prop_assert_eq!(path.last(), Some(&to));
                        for w in path.windows(2) {
                            prop_assert!(board.neighbors(w[0]).contains(&w[1]), "{:?} is not a walk", path);
                        }
                        for &t in &path[1..path.len() - 1] {
                            prop_assert!(own(t), "{} → {} crosses foreign {}: {:?}", from, to, t, path);
                        }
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
                            let victim = before.unit;
                            let mut expected = Vec::new();
                            if let Some(v) = victim {
                                expected.push(Event::UnitDied {
                                    tile: to,
                                    kind: v.kind,
                                    cause: DeathCause::Captured,
                                });
                            }
                            expected.push(Event::UnitMoved { from, to });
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
                            if foreign {
                                // R-CAP-01..05 continue from the state the move leaves behind;
                                // `crate::capital` and `crate::territory` test what they do.
                                let mut moved = state.clone();
                                let tile = moved.tile_mut(to);
                                tile.unit = Some(Unit { acted: true, ..unit });
                                tile.owner = Some(unit.owner);
                                if cleared {
                                    tile.cover = Cover::None;
                                }
                                moved.tile_mut(from).unit = None;
                                if let Some(v) = victim {
                                    *moved.stats.killed.entry(unit.owner).or_default() += 1;
                                    *moved.stats.lost.entry(v.owner).or_default() += 1;
                                }
                                let captured = before.cover == Cover::Capital;
                                expected.extend(settle_claim(
                                    &mut moved, &board, to, before.owner, captured,
                                ));
                                prop_assert_eq!(&events, &expected, "{} → {}", from, to);
                                prop_assert_eq!(&after, &moved, "{} → {}", from, to);
                                prop_assert_eq!(after.tile(to).owner, Some(unit.owner));
                                prop_assert_eq!(after.tile(to).unit, Some(Unit { acted: true, ..unit }));
                                continue;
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
                            let mut stats = state.stats.clone();
                            if let Some(v) = victim {
                                *stats.killed.entry(unit.owner).or_default() += 1;
                                *stats.lost.entry(v.owner).or_default() += 1;
                            }
                            prop_assert_eq!(&after.stats, &stats);
                        }
                    }
                }
            }
        }
    }
}
