#![allow(clippy::pedantic)]
//! Random games keep the invariants of `docs/design/rules.md`.
//!
//! Each case builds a small hex board (some of it sea, rimmed or wrapped) with two to four
//! factions, one territory and one capital each, random covers, units and treasuries, then
//! drives a few hundred commands through `apply`: most are picked from `legal_commands`, some
//! are `EndTurn`, and some are random probes that are usually refused. After every step:
//!
//! - every command `legal_commands` lists is accepted by `apply` (each is tried on a copy), and
//!   an accepted command was listed;
//! - a refused command leaves the state bit-identical;
//! - the state passes [`check_state`] and the step passes [`check_step`], which report every
//!   broken invariant with its rule id, one message each;
//!
//! and at the end the log of accepted commands, replayed from the start, reproduces every
//! intermediate state and every event list (R-STAT-02).
//!
//! One invariant is checked only in part until split and merge land (TODO(#29), see
//! [`unsettles_capitals`]): every territory has exactly one capital.
//!
//! The property test draws new games on every run. [`r_stat_02_fixed_games_reach_every_rule`]
//! plays a fixed set through the same checks and asserts that they reach every rule the
//! invariants guard, so the checks cannot pass on games that never get anywhere.

use std::collections::{BTreeMap, BTreeSet, VecDeque};

use cl_model::{
    Board, Cover, Faction, GraphBoard, Terrain, TileId, TileState, UnitKind, WorldSnapshot,
};
use cl_rules::{
    Command, DeathCause, Event, GameState, RuleError, Settings, Treasury, VictoryRule, apply,
    legal_commands, territories,
};
use proptest::prelude::*;
use proptest::sample::Index;
use proptest::strategy::ValueTree;
use proptest::test_runner::FileFailurePersistence;

/// Widest and tallest board side. 6 × 6 = 36 tiles is large enough for territories to touch,
/// split and surround one another, and small enough that a game reaches every rule within a few
/// hundred commands.
const MAX_SIDE: u32 = 6;

/// Tiles of the largest board.
const MAX_TILES: usize = (MAX_SIDE * MAX_SIDE) as usize;

/// Tile ids a probe may name: a few beyond the largest board, so `NoSuchTile` is exercised.
const PROBE_IDS: u32 = MAX_TILES as u32 + 4;

/// Largest starting territory, in tiles.
const MAX_START_TILES: usize = 8;

/// Commands per game. Long enough for several rounds of every faction, captures, relocations
/// and starvation; see `CASES` for the time budget.
const STEPS: std::ops::RangeInclusive<usize> = 150..=300;

/// Games per run: about 18 000 accepted commands, each preceded by a check that `apply` accepts
/// every listed command. Measured on a 4-core container, with the fixed games of
/// [`r_stat_02_fixed_games_reach_every_rule`] running beside it: 0.6 s under the `test` profile
/// (`opt-level = 2`), which CI's `cargo nextest run` and `cargo xtask test` use; 3.2 s with
/// optimisation off. That keeps the test inside the 10 s budget of issue #32 even unoptimised or
/// under coverage instrumentation; twice the games would come close to it unoptimised. What the
/// games reach is measured and guarded by the fixed games.
const CASES: u32 = 128;

// ---------------------------------------------------------------------------------------------
// Boards and starting positions.

/// A `width × height` patch of hexagons in axial coordinates; tile `q + width·r` sits at
/// `(q, r)`. With `wrap` both edges wrap round, so there is no rim, as on the sphere.
fn hex_patch(width: u32, height: u32, wrap: bool) -> GraphBoard {
    let mut edges = Vec::new();
    for r in 0..height {
        for q in 0..width {
            // Three of the six directions; the other three are the same edges seen from the far
            // tile.
            for (dq, dr) in [(1i64, 0i64), (0, 1), (1, -1)] {
                let (nq, nr) = (i64::from(q) + dq, i64::from(r) + dr);
                let inside =
                    (0..i64::from(width)).contains(&nq) && (0..i64::from(height)).contains(&nr);
                if inside || wrap {
                    let nq = nq.rem_euclid(i64::from(width)) as u32;
                    let nr = nr.rem_euclid(i64::from(height)) as u32;
                    edges.push((q + width * r, nq + width * nr));
                }
            }
        }
    }
    GraphBoard::from_edges((width * height) as usize, &edges)
}

/// The random choices behind one starting position; [`Setup::build`] turns them into a board
/// and a state that satisfies every invariant.
#[derive(Debug, Clone)]
struct Setup {
    width: u32,
    height: u32,
    /// Sides at least 3 wrap without repeating a neighbour.
    wrap: bool,
    /// Per tile: sea. Tile 0 is always land, so the first faction always finds a seed.
    sea: Vec<bool>,
    /// Per faction in play: which free land tile seeds its territory, and how many tiles the
    /// territory grows to.
    factions: Vec<(Index, usize)>,
    /// Per tile: cover selector for land that is not a capital.
    covers: Vec<u8>,
    /// Per tile: the kind of the unit standing there, if the tile is owned.
    units: Vec<Option<UnitKind>>,
    /// Per faction: starting gold and wheat.
    treasuries: Vec<(i64, i64)>,
    /// R-VIC-02 majority: percent of the land and consecutive own turns. Varied so that both
    /// victory rules end some games, and most games run long enough to reach the other rules.
    victory: (u8, u8),
    /// R-FOR-03 chance in percent: the level default half the time, else 20–100 so that forests
    /// often grow within a game of a few rounds.
    forest_percent: u8,
    /// Match RNG seed (R-CAP-02 ties, R-FOR-03).
    seed: u32,
}

impl Setup {
    fn build(&self) -> (GraphBoard, GameState) {
        let board = hex_patch(self.width, self.height, self.wrap);
        let n = board.tile_count();
        let mut tiles: Vec<TileState> = (0..n)
            .map(|i| {
                if self.sea[i] && i != 0 {
                    TileState {
                        terrain: Terrain::Sea,
                        ..TileState::land()
                    }
                } else {
                    TileState::land()
                }
            })
            .collect();

        // One territory per faction, grown breadth first from its seed over unowned land, with
        // the capital on the seed.
        let mut placed = Vec::new();
        for (i, &(seed, size)) in self.factions.iter().enumerate() {
            let faction = Faction::ALL[i];
            let free: Vec<usize> = (0..n)
                .filter(|&k| tiles[k].terrain.is_land() && tiles[k].owner.is_none())
                .collect();
            if free.is_empty() {
                break;
            }
            let start = *seed.get(&free);
            tiles[start].owner = Some(faction);
            tiles[start].cover = Cover::Capital;
            let mut grown = 1;
            let mut queue = VecDeque::from([start]);
            while let Some(k) = queue.pop_front() {
                for &next in board.neighbors(TileId(k as u32)) {
                    let t = &mut tiles[next.index()];
                    if grown < size && t.terrain.is_land() && t.owner.is_none() {
                        t.owner = Some(faction);
                        grown += 1;
                        queue.push_back(next.index());
                    }
                }
            }
            placed.push(faction);
        }

        for (k, tile) in tiles.iter_mut().enumerate() {
            if !tile.terrain.is_land() || tile.cover == Cover::Capital {
                continue;
            }
            tile.cover = match self.covers[k] % 8 {
                0..=4 => Cover::None,
                5 => Cover::Forest,
                6 => Cover::Field,
                _ => Cover::Town,
            };
            if let (Some(owner), Some(kind)) = (tile.owner, self.units[k]) {
                tile.unit = Some(cl_model::UnitView {
                    kind,
                    owner,
                    can_act: false,
                });
            }
        }

        let world = WorldSnapshot {
            frequency: 2,
            seed: 0,
            tiles,
        };
        let (percent, turns) = self.victory;
        let settings = Settings {
            factions: placed,
            victory: VictoryRule::Majority { percent, turns },
            forest_percent: self.forest_percent,
            ..Settings::default()
        };
        let mut state = GameState::new(&world, settings, self.seed);
        for id in state.treasuries.keys().copied().collect::<Vec<_>>() {
            let owner = state.tile(id).owner.expect("capitals are owned");
            let (gold, wheat) = self.treasuries[owner.index()];
            state.treasuries.insert(id, Treasury { gold, wheat });
        }
        (board, state)
    }
}

fn arb_setup() -> impl Strategy<Value = Setup> {
    (3..=MAX_SIDE, 3..=MAX_SIDE, any::<bool>(), 2..=4usize).prop_flat_map(
        |(width, height, wrap, players)| {
            (
                prop::collection::vec(prop::bool::weighted(0.2), MAX_TILES),
                prop::collection::vec((any::<Index>(), 1..=MAX_START_TILES), players),
                prop::collection::vec(any::<u8>(), MAX_TILES),
                prop::collection::vec(
                    prop::option::weighted(
                        0.3,
                        prop::sample::select(vec![
                            UnitKind::Pawn,
                            UnitKind::Warrior,
                            UnitKind::Knight,
                        ]),
                    ),
                    MAX_TILES,
                ),
                prop::collection::vec((0..=20i64, 0..=20i64), 4),
                // Round percents half the time, so that a faction often owns exactly the
                // share (R-VIC-02 compares with `>=`).
                (
                    prop_oneof![prop::sample::select(vec![50u8, 60, 75, 80]), 50..=100u8,],
                    1..=4u8,
                ),
                (
                    prop_oneof![Just(Settings::default().forest_percent), 20..=100u8],
                    any::<u32>(),
                ),
            )
                .prop_map(
                    move |(
                        sea,
                        factions,
                        covers,
                        units,
                        treasuries,
                        victory,
                        (forest_percent, seed),
                    )| Setup {
                        width,
                        height,
                        wrap,
                        sea,
                        factions,
                        covers,
                        units,
                        treasuries,
                        victory,
                        forest_percent,
                        seed,
                    },
                )
        },
    )
}

/// One move of the driver.
#[derive(Debug, Clone)]
enum Step {
    /// A command other than `EndTurn` from `legal_commands`, picked by index; `EndTurn` when it
    /// is the only one.
    Legal(Index),
    /// `EndTurn`.
    EndTurn,
    /// Any command on any tile id, mostly refused.
    Probe(Command),
}

fn arb_probe() -> impl Strategy<Value = Command> {
    let id = (0..PROBE_IDS).prop_map(TileId);
    prop_oneof![
        (id.clone(), id.clone()).prop_map(|(from, to)| Command::MoveUnit { from, to }),
        id.clone().prop_map(|at| Command::RecruitPawn { at }),
        id.clone().prop_map(|at| Command::Upgrade { at }),
        id.clone().prop_map(|at| Command::BuildTown { at }),
        id.prop_map(|at| Command::BuildField { at }),
    ]
}

fn arb_step() -> impl Strategy<Value = Step> {
    prop_oneof![
        14 => any::<Index>().prop_map(Step::Legal),
        3 => Just(Step::EndTurn),
        3 => arb_probe().prop_map(Step::Probe),
    ]
}

// ---------------------------------------------------------------------------------------------
// The invariants.

/// Every invariant a single state must satisfy, as one message per violation, each led by the
/// rule it breaks. Empty when the state is sound. `capitals_settled` is `false` once the game
/// has made a split or merge that R-CAP-03..05 would resolve (see [`unsettles_capitals`]).
fn check_state(state: &GameState, board: &dyn Board, capitals_settled: bool) -> Vec<String> {
    let mut out = Vec::new();
    if state.tiles.len() != board.tile_count() {
        out.push(format!(
            "[board] the state has {} tiles, the board {}",
            state.tiles.len(),
            board.tile_count()
        ));
        return out;
    }

    let capitals: BTreeSet<TileId> = state
        .ids()
        .filter(|&id| state.tile(id).cover == Cover::Capital)
        .collect();
    for id in state.ids() {
        let tile = state.tile(id);
        // Sea tiles never carry cover, owner or unit (crate README).
        if !tile.terrain.is_land()
            && (tile.cover != Cover::None || tile.owner.is_some() || tile.unit.is_some())
        {
            out.push(format!("[sea] sea tile {id} carries {tile:?}"));
        }
        // R-CAP-02 / R-CAP-04: a capital records its founding turn, and only a capital does.
        match (tile.cover == Cover::Capital, tile.capital_born) {
            (true, None) => out.push(format!("[R-CAP-04] capital {id} has no founding turn")),
            (false, Some(_)) => out.push(format!(
                "[R-CAP-04] {id} is a {:?}, not a capital, but has a founding turn",
                tile.cover
            )),
            (true, Some(born)) if born > state.turn => out.push(format!(
                "[R-CAP-04] capital {id} was founded on turn {born}, after the current turn {}",
                state.turn
            )),
            _ => {}
        }
        // R-CAP-02: a capital belongs to a territory.
        if tile.cover == Cover::Capital && tile.owner.is_none() {
            out.push(format!("[R-CAP-02] capital {id} has no owner"));
        }
        if let Some(unit) = tile.unit {
            // R-UNIT-04 / R-UNIT-10: a unit stands on its own land; R-CAP-02 leaves the units
            // of a dissolved territory on unowned land. Never on a rival's tile: entering one
            // claims it.
            if let Some(owner) = tile.owner
                && owner != unit.owner
            {
                out.push(format!(
                    "[R-UNIT-10] a {:?} unit stands on {id}, which {owner:?} owns",
                    unit.owner
                ));
            }
            if unit.born > state.turn {
                out.push(format!(
                    "[R-UNIT-03] the unit on {id} was born on turn {}, after the current turn {}",
                    unit.born, state.turn
                ));
            }
        }
    }

    // Treasuries are keyed by capital tile, one per capital (R-CAP-01, R-CAP-02, crate README).
    let keys: BTreeSet<TileId> = state.treasuries.keys().copied().collect();
    for id in keys.difference(&capitals) {
        out.push(format!(
            "[R-CAP-02] treasury keyed by {id}, which is not a capital"
        ));
    }
    for id in capitals.difference(&keys) {
        out.push(format!("[R-CAP-02] capital {id} has no treasury"));
    }
    // R-UNIT-03 starves units rather than overdraw, R-ECO-04 feeds towns only from wheat in
    // hand, purchases check the gold first, and R-CAP-01 takes a share of a positive treasury.
    for (id, t) in &state.treasuries {
        if t.gold < 0 || t.wheat < 0 {
            out.push(format!(
                "[R-UNIT-03] the treasury of {id} is in debt: {} gold, {} wheat",
                t.gold, t.wheat
            ));
        }
    }

    // R-CAP-02: every territory has exactly one capital.
    if capitals_settled {
        for territory in territories(state, board) {
            let held: Vec<TileId> = territory
                .tiles
                .iter()
                .copied()
                .filter(|id| capitals.contains(id))
                .collect();
            if held.len() != 1 {
                out.push(format!(
                    "[R-CAP-02] the {:?} territory of {} tiles from {} has capitals {held:?}",
                    territory.owner,
                    territory.tiles.len(),
                    territory.tiles[0]
                ));
            }
        }
    }

    // R-TURN-01: the faction to move is in play and, while anyone owns a capital, owns one.
    let living = state.living_factions();
    if !state.settings.factions.contains(&state.current) {
        out.push(format!(
            "[R-TURN-01] {:?} moves but is not in play",
            state.current
        ));
    } else if state.winner.is_none() && !living.is_empty() && !living.contains(&state.current) {
        out.push(format!(
            "[R-TURN-01] {:?} moves without a capital; living: {living:?}",
            state.current
        ));
    }
    // R-VIC-02: a streak belongs to a faction in play, is never zero (it is removed instead) and,
    // while the match runs, is below the turns that would win it. A winner is in play.
    let VictoryRule::Majority { turns, .. } = state.settings.victory;
    for (f, streak) in &state.majority_streak {
        if !state.settings.factions.contains(f) || *streak == 0 {
            out.push(format!("[R-VIC-02] {f:?} has a streak of {streak}"));
        }
        if state.winner.is_none() && *streak >= turns {
            out.push(format!(
                "[R-VIC-02] {f:?} has held the majority for {streak} of {turns} turns without winning"
            ));
        }
    }
    if let Some(w) = state.winner
        && !state.settings.factions.contains(&w)
    {
        out.push(format!("[R-VIC] {w:?} won but is not in play"));
    }
    // R-STAT-01: completed rounds.
    if state.stats.turns != state.turn {
        out.push(format!(
            "[R-STAT-01] stats count {} turns, the state is on turn {}",
            state.stats.turns, state.turn
        ));
    }

    // `legal_commands`: each command once, `EndTurn` last, nothing once the match is over.
    let legal = legal_commands(state, board);
    if state.winner.is_some() {
        if !legal.is_empty() {
            out.push("[R-VIC] the match is over but commands are listed".to_string());
        }
    } else {
        let unique: BTreeSet<String> = legal.iter().map(|c| format!("{c:?}")).collect();
        if unique.len() != legal.len() {
            out.push("[legal] legal_commands lists a command twice".to_string());
        }
        let ends = legal.iter().filter(|c| **c == Command::EndTurn).count();
        if ends != 1 || legal.last() != Some(&Command::EndTurn) {
            out.push(format!(
                "[R-TURN-02] legal_commands lists EndTurn {ends} times, last: {:?}",
                legal.last()
            ));
        }
    }
    out
}

/// What the events of an accepted command say the tiles and treasuries became.
#[derive(Debug, Default)]
struct Replayed {
    owners: Vec<Option<Faction>>,
    covers: Vec<Cover>,
    units: Vec<Option<(Faction, UnitKind)>>,
    treasuries: BTreeMap<TileId, Treasury>,
}

/// Every invariant of one accepted command, `before` to `after` with its `events`, one message
/// per violation.
fn check_step(
    before: &GameState,
    after: &GameState,
    board: &dyn Board,
    cmd: Command,
    events: &[Event],
) -> Vec<String> {
    let mut out = Vec::new();
    let mover = before.current;

    // R-TURN-01 / R-TURN-02: only EndTurn passes the turn, to the next faction that owns a
    // capital, and a full round increments the turn counter. R-VIC-01/02: the victory check
    // runs at EndTurn only; a win ends the match on `Victory` instead of `TurnStarted`, with the
    // ending faction still current.
    let starts: Vec<&Event> = events
        .iter()
        .filter(|e| matches!(e, Event::TurnStarted { .. }))
        .collect();
    let victories: Vec<&Event> = events
        .iter()
        .filter(|e| matches!(e, Event::Victory { .. }))
        .collect();
    if before.winner.is_some() {
        out.push(format!(
            "[R-VIC] {cmd:?} was accepted after the match was over"
        ));
    }
    if cmd == Command::EndTurn {
        let order = before.living_factions();
        let (next, wrapped) = match order.iter().position(|f| *f == mover) {
            Some(pos) => (order[(pos + 1) % order.len()], pos + 1 == order.len()),
            None => (after.current, after.turn == before.turn + 1),
        };
        let turn = before.turn + u32::from(wrapped);
        if after.turn != turn {
            out.push(format!(
                "[R-TURN-02] the turn counter went from {} to {}, not {turn}",
                before.turn, after.turn
            ));
        }
        match after.winner {
            None => {
                if after.current != next {
                    out.push(format!(
                        "[R-TURN-01] after {mover:?} ends its turn {:?} moves, not {next:?}",
                        after.current
                    ));
                }
                let expected = Event::TurnStarted {
                    faction: after.current,
                    turn: after.turn,
                };
                if starts.len() != 1 || events.last() != Some(&expected) {
                    out.push(format!(
                        "[R-TURN-02] EndTurn must end with exactly one {expected:?}; got {starts:?}"
                    ));
                }
                if !victories.is_empty() {
                    out.push(format!("[R-VIC] {victories:?} reported but no winner set"));
                }
                // R-VIC-01: the check would have named the last faction standing.
                if order.len() == 1 {
                    out.push(format!(
                        "[R-VIC-01] only {order:?} owns a capital, but {mover:?} ended its turn without a winner"
                    ));
                }
            }
            Some(winner) => {
                let expected = Event::Victory { faction: winner };
                if victories.len() != 1 || events.last() != Some(&expected) || !starts.is_empty() {
                    out.push(format!(
                        "[R-VIC] a won EndTurn must end with exactly one {expected:?} and no TurnStarted; got {victories:?}, {starts:?}"
                    ));
                }
                if after.current != mover {
                    out.push(format!(
                        "[R-VIC] the match ended on {mover:?}'s turn but {:?} is current",
                        after.current
                    ));
                }
                // R-VIC-01 when one faction is left, else R-VIC-02 for the ending faction.
                let streak = after.majority_streak.get(&winner).copied().unwrap_or(0);
                let VictoryRule::Majority { turns, .. } = after.settings.victory;
                let by_capitals = order == [winner];
                let by_majority = winner == mover && streak > 0 && streak >= turns;
                if !by_capitals && !by_majority {
                    out.push(format!(
                        "[R-VIC] {winner:?} won, but living factions are {order:?} and its streak is {streak} of {turns}"
                    ));
                }
            }
        }
        // R-VIC-02: a streak changes only at its own faction's EndTurn: it grows by one when the
        // faction ends the turn with a capital and at least `percent` of the land (in integers;
        // no land, no majority), and is removed otherwise. The share is recomputed here from the
        // tiles, independently of `cl_rules`.
        let VictoryRule::Majority { percent, .. } = after.settings.victory;
        let land = after.tiles.iter().filter(|t| t.terrain.is_land()).count() as u64;
        let owned = after
            .tiles
            .iter()
            .filter(|t| t.terrain.is_land() && t.owner == Some(mover))
            .count() as u64;
        let holds = land > 0
            && owned * 100 >= u64::from(percent) * land
            && after.living_factions().contains(&mover);
        for f in Faction::ALL {
            let (was, is) = (
                before.majority_streak.get(&f),
                after.majority_streak.get(&f),
            );
            let ok = if f == mover {
                let grown = was.copied().unwrap_or(0).saturating_add(1);
                is.copied() == holds.then_some(grown)
            } else {
                was == is
            };
            if !ok {
                out.push(format!(
                    "[R-VIC-02] {mover:?}'s EndTurn moved the streak of {f:?} from {was:?} to {is:?} (mover holds the majority: {holds})"
                ));
            }
        }
    } else {
        if (after.current, after.turn) != (before.current, before.turn) {
            out.push(format!(
                "[R-TURN-02] {cmd:?} passed the turn from {:?} on {} to {:?} on {}",
                before.current, before.turn, after.current, after.turn
            ));
        }
        if !starts.is_empty() || !victories.is_empty() {
            out.push(format!(
                "[R-TURN-02] {cmd:?} reported {starts:?} {victories:?}"
            ));
        }
        if after.winner.is_some() || after.majority_streak != before.majority_streak {
            out.push(format!(
                "[R-VIC-02] {cmd:?} changed the winner or a streak; only EndTurn decides them"
            ));
        }
    }

    // R-FOR-03: at an EndTurn that completes a round, covers change only where a forest seeds:
    // bare land without a unit, owned or not, next to a tile that was forest before the turn
    // (a unit that starved in the same EndTurn leaves its tile free, since growth runs last),
    // at most one new forest per old one. No other EndTurn changes a cover.
    if cmd == Command::EndTurn {
        let completes_round = after.turn == before.turn + 1;
        let old_forests = before
            .tiles
            .iter()
            .filter(|t| t.cover == Cover::Forest)
            .count();
        let mut grown = 0;
        for id in before.ids() {
            let (was, is) = (before.tile(id), after.tile(id));
            if was.cover == is.cover {
                continue;
            }
            grown += 1;
            let seeded = completes_round
                && was.cover == Cover::None
                && is.cover == Cover::Forest
                && was.terrain.is_land()
                && is.unit.is_none()
                && board
                    .neighbors(id)
                    .iter()
                    .any(|n| before.tile(*n).cover == Cover::Forest);
            if !seeded {
                out.push(format!(
                    "[R-FOR-03] EndTurn turned {id} from {:?} into {:?} (round completed: {completes_round})",
                    was.cover, is.cover
                ));
            }
        }
        if grown > old_forests {
            out.push(format!(
                "[R-FOR-03] {grown} forests grew from {old_forests} forests"
            ));
        }
    }

    // Units: a command touches only the units on the tiles it names; EndTurn starves units of
    // the ending faction only (R-UNIT-03) and gives the next faction its moves back (R-UNIT-04).
    let named: Vec<TileId> = match cmd {
        Command::MoveUnit { from, to } => vec![from, to],
        Command::RecruitPawn { at } | Command::Upgrade { at } => vec![at],
        Command::BuildTown { .. } | Command::BuildField { .. } | Command::EndTurn => vec![],
    };
    for id in before.ids() {
        let (was, is) = (before.tile(id).unit, after.tile(id).unit);
        if cmd == Command::EndTurn {
            // The ending faction may also be the next one, when it is the last one standing; a
            // won match gives nobody their moves back.
            let ok = match was {
                None => is.is_none(),
                Some(u) => {
                    let kept = if after.winner.is_none() && u.owner == after.current {
                        cl_rules::Unit { acted: false, ..u }
                    } else {
                        u
                    };
                    is == Some(kept) || (u.owner == mover && is.is_none())
                }
            };
            if !ok {
                out.push(format!(
                    "[R-UNIT-03] EndTurn turned the unit on {id} from {was:?} into {is:?}"
                ));
            }
        } else if !named.contains(&id) && was != is {
            out.push(format!(
                "[R-UNIT-04] {cmd:?} changed the unit on {id} from {was:?} to {is:?}"
            ));
        }
        // R-UNIT-04, R-UNIT-08/09: one move or upgrade per unit and turn, and it uses the turn up.
        if let Command::MoveUnit { from: at, .. } | Command::Upgrade { at } = cmd {
            let acting = before.tile(at).unit;
            let landed = match cmd {
                Command::MoveUnit { to, .. } => after.tile(to).unit,
                _ => after.tile(at).unit,
            };
            if acting.is_none_or(|u| u.acted || u.owner != mover) || landed.is_none_or(|u| !u.acted)
            {
                out.push(format!(
                    "[R-UNIT-04] {cmd:?} acted with {acting:?}, which became {landed:?}"
                ));
            }
        }
        // R-CAP-02: units stay on the land of a dissolved territory; nothing else puts a unit on
        // unowned land.
        if let Some(u) = is
            && after.tile(id).owner.is_none()
            && was.map(|w| w.owner) != Some(u.owner)
        {
            out.push(format!(
                "[R-UNIT-10] {cmd:?} put a {:?} unit on unowned {id}",
                u.owner
            ));
        }
    }

    // R-STAT-01: kills, losses and all-time gold grow by exactly what the events report. A
    // taken unit is a kill of the mover and a loss of its owner; a starved unit is a loss of its
    // owner. All-time gold grows only at its faction's EndTurn, by the gold credits of that
    // EndTurn (capital income and fed towns; upkeep only debits), never by captured gold.
    for f in Faction::ALL {
        let mut taken = 0;
        let mut lost = 0;
        for e in events {
            if let Event::UnitDied { tile, cause, .. } = e {
                if before.tile(*tile).unit.map(|u| u.owner) == Some(f) {
                    lost += 1;
                }
                if *cause == DeathCause::Captured && f == mover {
                    taken += 1;
                }
            }
        }
        let get = |m: &BTreeMap<Faction, u32>| m.get(&f).copied().unwrap_or(0);
        if get(&after.stats.killed) != get(&before.stats.killed) + taken {
            out.push(format!(
                "[R-STAT-01] {f:?} took {taken} units but its kills went from {} to {}",
                get(&before.stats.killed),
                get(&after.stats.killed)
            ));
        }
        if get(&after.stats.lost) != get(&before.stats.lost) + lost {
            out.push(format!(
                "[R-STAT-01] {f:?} lost {lost} units but its losses went from {} to {}",
                get(&before.stats.lost),
                get(&after.stats.lost)
            ));
        }
        let earned: i64 = if cmd == Command::EndTurn && f == mover {
            events
                .iter()
                .map(|e| match e {
                    Event::TreasuryChanged { gold, .. } => (*gold).max(0),
                    _ => 0,
                })
                .sum()
        } else {
            0
        };
        let gold = |s: &GameState| s.stats.all_time_gold.get(&f).copied().unwrap_or(0);
        if gold(after) != gold(before) + earned {
            out.push(format!(
                "[R-STAT-01] {f:?} earned {earned} gold but its all-time gold went from {} to {}",
                gold(before),
                gold(after)
            ));
        }
    }

    // The events describe the change: folding them over `before` gives `after`'s owners,
    // covers, units and treasuries (the view and the replay read nothing else).
    let mut r = Replayed {
        owners: before.tiles.iter().map(|t| t.owner).collect(),
        covers: before.tiles.iter().map(|t| t.cover).collect(),
        units: before
            .tiles
            .iter()
            .map(|t| t.unit.map(|u| (u.owner, u.kind)))
            .collect(),
        treasuries: before.treasuries.clone(),
    };
    for event in events {
        if let Err(e) = fold(&mut r, mover, *event) {
            out.push(format!("[events] {cmd:?}: {e}"));
        }
    }
    r.treasuries
        .retain(|id, _| after.tile(*id).cover == Cover::Capital);
    for id in after.ids() {
        let t = after.tile(id);
        let k = id.index();
        if r.owners[k] != t.owner {
            out.push(format!(
                "[events] {cmd:?}: events leave {id} owned by {:?}, the state by {:?}",
                r.owners[k], t.owner
            ));
        }
        if r.covers[k] != t.cover {
            out.push(format!(
                "[events] {cmd:?}: events leave {id} with {:?}, the state with {:?}",
                r.covers[k], t.cover
            ));
        }
        if r.units[k] != t.unit.map(|u| (u.owner, u.kind)) {
            out.push(format!(
                "[events] {cmd:?}: events leave {:?} on {id}, the state {:?}",
                r.units[k], t.unit
            ));
        }
    }
    if r.treasuries != after.treasuries {
        out.push(format!(
            "[events] {cmd:?}: events give treasuries {:?}, the state {:?}",
            r.treasuries, after.treasuries
        ));
    }
    out
}

/// Applies one event to `r`, checking that it starts from what `r` holds.
fn fold(r: &mut Replayed, mover: Faction, event: Event) -> Result<(), String> {
    match event {
        Event::TurnStarted { .. } | Event::TownUnfed { .. } | Event::Victory { .. } => {}
        Event::TreasuryChanged {
            capital,
            gold,
            wheat,
        } => {
            let t = r.treasuries.entry(capital).or_default();
            t.gold += gold;
            t.wheat += wheat;
        }
        Event::OwnerChanged { tile, from, to } => {
            let owner = &mut r.owners[tile.index()];
            if *owner != from {
                return Err(format!("{event:?} but {tile} was owned by {owner:?}"));
            }
            *owner = to;
        }
        Event::CoverChanged { tile, from, to } => {
            let cover = &mut r.covers[tile.index()];
            if *cover != from {
                return Err(format!("{event:?} but {tile} held {cover:?}"));
            }
            *cover = to;
        }
        Event::UnitCreated { tile, kind } => {
            let unit = &mut r.units[tile.index()];
            if unit.is_some() {
                return Err(format!("{event:?} on {unit:?}"));
            }
            *unit = Some((mover, kind));
        }
        Event::UnitUpgraded { tile, kind } => match &mut r.units[tile.index()] {
            Some((_, k)) => *k = kind,
            None => return Err(format!("{event:?} but no unit stands there")),
        },
        Event::UnitMoved { from, to } => {
            let unit = r.units[from.index()].take();
            if unit.is_none() || r.units[to.index()].is_some() {
                return Err(format!(
                    "{event:?} from {unit:?} onto {:?}",
                    r.units[to.index()]
                ));
            }
            r.units[to.index()] = unit;
        }
        Event::UnitDied { tile, kind, .. } => {
            let unit = r.units[tile.index()].take();
            if unit.map(|u| u.1) != Some(kind) {
                return Err(format!("{event:?} but {unit:?} stood there"));
            }
        }
        Event::CapitalMoved { from, to } => {
            let treasury = from
                .and_then(|f| r.treasuries.remove(&f))
                .unwrap_or_default();
            r.treasuries.insert(to, treasury);
        }
    }
    Ok(())
}

/// TODO(#29): R-CAP-03..05 are not implemented, so a claim that cuts a rival territory leaves a
/// part without a capital, one that joins two territories of the mover leaves two capitals, and
/// a unit that stands on unowned land (R-CAP-02 dissolution) founds a territory without one.
/// This says whether the accepted `cmd` did any of those; from then on the game does not check
/// the one-capital invariant until every territory holds exactly one capital again (see
/// [`one_capital_each`]). A capital capture is not one of them: R-CAP-01 resolves every part it
/// leaves. Delete this function, [`one_capital_each`] and the flag when #29 lands.
fn unsettles_capitals(before: &GameState, board: &dyn Board, cmd: Command) -> bool {
    let Command::MoveUnit { to, .. } = cmd else {
        return false;
    };
    let mover = before.current;
    let victim = before.tile(to).owner;
    if victim == Some(mover) {
        return false;
    }
    let groups = territories(before, board);
    let group_of = |id: TileId| {
        groups
            .iter()
            .position(|t| t.tiles.binary_search(&id).is_ok())
    };
    let joined: BTreeSet<usize> = board
        .neighbors(to)
        .iter()
        .filter(|n| before.tile(**n).owner == Some(mover))
        .filter_map(|n| group_of(*n))
        .collect();
    if joined.len() != 1 {
        return true;
    }
    let Some(victim) = victim else {
        return false;
    };
    if before.tile(to).cover == Cover::Capital {
        return false;
    }
    // Is the victim's territory still connected without `to`?
    let rest: Vec<TileId> = groups[group_of(to).expect("owned")]
        .tiles
        .iter()
        .copied()
        .filter(|id| *id != to)
        .collect();
    let Some(&first) = rest.first() else {
        return false;
    };
    let mut seen = BTreeSet::from([first]);
    let mut queue = vec![first];
    while let Some(id) = queue.pop() {
        for &n in board.neighbors(id) {
            if n != to && before.tile(n).owner == Some(victim) && seen.insert(n) {
                queue.push(n);
            }
        }
    }
    seen.len() != rest.len()
}

/// TODO(#29): whether every territory holds exactly one capital, the state in which the
/// one-capital check of [`check_state`] can be armed again after an unsettling claim.
fn one_capital_each(state: &GameState, board: &dyn Board) -> bool {
    territories(state, board).iter().all(|t| {
        t.tiles
            .iter()
            .filter(|id| state.tile(**id).cover == Cover::Capital)
            .count()
            == 1
    })
}

// ---------------------------------------------------------------------------------------------
// The driver.

/// What a game reached, so a run can show that the invariants were checked on the states that
/// matter and not only on quiet ones (see [`r_stat_02_fixed_games_reach_every_rule`]).
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
struct Tally {
    /// Commands `apply` accepted.
    accepted: u32,
    /// Commands `apply` refused, the state unchanged.
    refused: u32,
    /// Accepted commands after which every territory was checked for exactly one capital.
    capitals_checked: u32,
    /// Units taken by a move (R-UNIT-06/07).
    taken: u32,
    /// Rival capitals entered (R-CAP-01).
    capitals_captured: u32,
    /// Territories that lost their capital and found no site for a new one (R-CAP-02).
    dissolved: u32,
    /// Units starved by upkeep (R-UNIT-03).
    starved: u32,
    /// Towns fed at an `EndTurn` (R-ECO-04).
    towns_fed: u32,
    /// Towns left unfed at an `EndTurn` (R-ECO-04).
    towns_unfed: u32,
    /// Forests grown at the end of a round (R-FOR-03).
    forests_grown: u32,
    /// Games won by the last capital (R-VIC-01).
    won_by_capitals: u32,
    /// Games won by the land majority (R-VIC-02).
    won_by_majority: u32,
    /// Commands refused with `GameOver` once the match was over.
    after_the_end: u32,
}

impl Tally {
    fn add(&mut self, o: Tally) {
        self.accepted += o.accepted;
        self.refused += o.refused;
        self.capitals_checked += o.capitals_checked;
        self.taken += o.taken;
        self.capitals_captured += o.capitals_captured;
        self.dissolved += o.dissolved;
        self.starved += o.starved;
        self.towns_fed += o.towns_fed;
        self.towns_unfed += o.towns_unfed;
        self.forests_grown += o.forests_grown;
        self.won_by_capitals += o.won_by_capitals;
        self.won_by_majority += o.won_by_majority;
        self.after_the_end += o.after_the_end;
    }

    /// Counts what the accepted `cmd` did, from `before`, `after` and its `events`.
    fn count(
        &mut self,
        before: &GameState,
        after: &GameState,
        board: &dyn Board,
        cmd: Command,
        events: &[Event],
    ) {
        self.accepted += 1;
        for e in events {
            match e {
                Event::UnitDied {
                    cause: DeathCause::Captured,
                    ..
                } => self.taken += 1,
                Event::UnitDied {
                    cause: DeathCause::Starved,
                    ..
                } => self.starved += 1,
                Event::TownUnfed { .. } => self.towns_unfed += 1,
                _ => {}
            }
        }
        match cmd {
            Command::MoveUnit { to, .. }
                if before.tile(to).cover == Cover::Capital
                    && before.tile(to).owner != Some(before.current) =>
            {
                self.capitals_captured += 1;
                if !events
                    .iter()
                    .any(|e| matches!(e, Event::CapitalMoved { .. }))
                {
                    self.dissolved += 1;
                }
            }
            Command::EndTurn => {
                // Every town of a territory with a capital is fed or reported unfed; towns do
                // not change at `EndTurn` (forests grow only on bare land).
                self.forests_grown += events
                    .iter()
                    .filter(|e| {
                        matches!(
                            e,
                            Event::CoverChanged {
                                to: Cover::Forest,
                                ..
                            }
                        )
                    })
                    .count() as u32;
                let towns: u32 = territories(before, board)
                    .iter()
                    .filter(|t| t.owner == before.current && t.capital.is_some())
                    .map(|t| {
                        t.tiles
                            .iter()
                            .filter(|id| before.tile(**id).cover == Cover::Town)
                            .count() as u32
                    })
                    .sum();
                let unfed = events
                    .iter()
                    .filter(|e| matches!(e, Event::TownUnfed { .. }))
                    .count() as u32;
                self.towns_fed += towns.saturating_sub(unfed);
                if let Some(w) = after.winner {
                    if after.living_factions() == [w] {
                        self.won_by_capitals += 1;
                    } else {
                        self.won_by_majority += 1;
                    }
                }
            }
            _ => {}
        }
    }
}

/// Plays `steps` from `setup` and checks every invariant after every step, then replays the
/// log. Returns what the game reached.
fn play(setup: &Setup, steps: &[Step]) -> Result<Tally, TestCaseError> {
    let (board, start) = setup.build();
    let report = |v: Vec<String>| v.join("\n  ");
    let mut settled = true;
    let mut tally = Tally::default();
    let initial = check_state(&start, &board, settled);
    prop_assert!(initial.is_empty(), "start position:\n  {}", report(initial));

    let mut state = start.clone();
    let mut log: Vec<(Command, Vec<Event>, GameState)> = Vec::new();
    for (i, step) in steps.iter().enumerate() {
        let legal = legal_commands(&state, &board);
        if legal.is_empty() {
            // R-VIC: once the match is over `apply` refuses everything and changes nothing.
            prop_assert!(
                state.winner.is_some(),
                "step {i}: nothing is legal in a running match"
            );
            let cmd = match step {
                Step::Probe(cmd) => *cmd,
                Step::Legal(_) | Step::EndTurn => Command::EndTurn,
            };
            let before = state.clone();
            prop_assert_eq!(apply(&mut state, &board, cmd), Err(RuleError::GameOver));
            prop_assert!(
                state == before,
                "step {i}: {cmd:?} after the match changed the state"
            );
            tally.after_the_end += 1;
            continue;
        }
        // Every listed command is accepted (R-UI-01/02 and the AI rely on it).
        for &cmd in &legal {
            let mut probe = state.clone();
            if let Err(e) = apply(&mut probe, &board, cmd) {
                prop_assert!(
                    false,
                    "step {i}: legal_commands lists {cmd:?}, apply refuses it: {e}"
                );
            }
        }
        let cmd = match step {
            Step::Legal(pick) => {
                let actions: Vec<Command> = legal
                    .iter()
                    .copied()
                    .filter(|c| *c != Command::EndTurn)
                    .collect();
                if actions.is_empty() {
                    Command::EndTurn
                } else {
                    *pick.get(&actions)
                }
            }
            Step::EndTurn => Command::EndTurn,
            Step::Probe(cmd) => *cmd,
        };
        let before = state.clone();
        match apply(&mut state, &board, cmd) {
            Ok(events) => {
                prop_assert!(
                    legal.contains(&cmd),
                    "step {i}: apply accepted {cmd:?}, which legal_commands does not list"
                );
                if unsettles_capitals(&before, &board, cmd) {
                    settled = false;
                }
                let mut broken = check_step(&before, &state, &board, cmd, &events);
                broken.extend(check_state(&state, &board, settled));
                prop_assert!(
                    broken.is_empty(),
                    "step {i}, {cmd:?}:\n  {}",
                    report(broken)
                );
                tally.count(&before, &state, &board, cmd, &events);
                tally.capitals_checked += u32::from(settled);
                // TODO(#29): once play has resolved every unsettled territory (captured,
                // dissolved or claimed away), the one-capital check is armed again.
                settled = settled || one_capital_each(&state, &board);
                log.push((cmd, events, state.clone()));
            }
            Err(e) => {
                prop_assert!(
                    !legal.contains(&cmd),
                    "step {i}: legal_commands lists {cmd:?}, apply refuses it: {e}"
                );
                prop_assert!(
                    state == before,
                    "step {i}: refused {cmd:?} ({e}) changed the state"
                );
                tally.refused += 1;
            }
        }
    }

    // R-STAT-02: the level plus the command log reproduce the match, state and events alike.
    let mut replay = start;
    for (i, (cmd, events, after)) in log.iter().enumerate() {
        let again = apply(&mut replay, &board, *cmd);
        prop_assert_eq!(
            again.as_ref(),
            Ok(events),
            "replayed command {} ({:?})",
            i,
            cmd
        );
        prop_assert!(
            &replay == after,
            "replayed command {i} ({cmd:?}) reached another state"
        );
    }
    Ok(tally)
}

proptest! {
    // Failing cases are saved beside the other cl-rules regressions and replayed first; the
    // default location needs a `src/lib.rs` beside the test, which an integration test lacks.
    #![proptest_config(ProptestConfig {
        cases: CASES,
        failure_persistence: Some(Box::new(FileFailurePersistence::Direct(
            "proptest-regressions/invariants.txt",
        ))),
        ..ProptestConfig::default()
    })]

    /// R-STAT-02, R-TURN-01/02, R-CAP-01/02, R-UNIT-03/04/10, R-STAT-01 and `legal_commands`
    /// under random play: see the module documentation.
    #[test]
    fn r_stat_02_random_command_sequences_keep_the_invariants(
        setup in arb_setup(),
        steps in prop::collection::vec(arb_step(), STEPS),
    ) {
        play(&setup, &steps)?;
    }
}

/// Games of the fixed-seed coverage guard: enough that every counter below clears its floor by a
/// wide margin, few enough to add well under a second to the run.
const FIXED_GAMES: u32 = 48;

/// The property test above draws fresh games on every run, so it can say nothing about what
/// they reach. This plays [`FIXED_GAMES`] games from proptest's deterministic RNG through the
/// same checks and asserts that they reach every rule the invariants guard, often: otherwise a
/// change to the generators (or to the rules) could leave the checks passing on games that never
/// capture, starve, feed a town or end. The floors are about a third of what the fixed games
/// reach today, so they only trip when a generator really stops reaching a rule.
#[test]
fn r_stat_02_fixed_games_reach_every_rule() {
    let mut runner = proptest::test_runner::TestRunner::deterministic();
    let games = (arb_setup(), prop::collection::vec(arb_step(), STEPS));
    let mut total = Tally::default();
    for game in 0..FIXED_GAMES {
        let (setup, steps) = games
            .new_tree(&mut runner)
            .expect("the generators never reject")
            .current();
        match play(&setup, &steps) {
            Ok(tally) => total.add(tally),
            Err(e) => panic!("fixed game {game} broke an invariant: {e}\n{setup:?}"),
        }
    }
    let floors = [
        ("accepted", total.accepted, 2_000),
        ("refused", total.refused, 300),
        ("capitals_checked", total.capitals_checked, 1_000),
        ("taken", total.taken, 100),
        ("capitals_captured", total.capitals_captured, 60),
        ("dissolved", total.dissolved, 10),
        ("starved", total.starved, 40),
        ("towns_fed", total.towns_fed, 300),
        ("towns_unfed", total.towns_unfed, 300),
        ("forests_grown", total.forests_grown, 15),
        ("won_by_capitals", total.won_by_capitals, 1),
        ("won_by_majority", total.won_by_majority, 4),
        ("after_the_end", total.after_the_end, 300),
    ];
    for (name, reached, floor) in floors {
        assert!(
            reached >= floor,
            "the fixed games reach {name} only {reached} times, under the floor {floor}: {total:#?}"
        );
    }
}

// ---------------------------------------------------------------------------------------------
// The checkers catch what they claim to: each broken invariant on a sound position is reported
// under its rule.

/// The flower: Red owns the centre (capital) and ring tiles 1–3 with a pawn on 2, Yellow owns
/// 4–6 with a capital on 5. Red to move.
fn flower_game() -> (GraphBoard, GameState) {
    let mut tiles = vec![TileState::land(); 7];
    for (i, tile) in tiles.iter_mut().enumerate() {
        tile.owner = Some(if i <= 3 {
            Faction::Red
        } else {
            Faction::Yellow
        });
    }
    tiles[0].cover = Cover::Capital;
    tiles[5].cover = Cover::Capital;
    tiles[2].unit = Some(cl_model::UnitView {
        kind: UnitKind::Pawn,
        owner: Faction::Red,
        can_act: false,
    });
    let world = WorldSnapshot {
        frequency: 2,
        seed: 0,
        tiles,
    };
    (
        GraphBoard::flower(),
        GameState::new(&world, Settings::default(), 7),
    )
}

#[test]
fn check_state_reports_each_broken_invariant_under_its_rule() {
    let (board, sound) = flower_game();
    assert_eq!(check_state(&sound, &board, true), Vec::<String>::new());
    let cases: [(&str, fn(&mut GameState)); 15] = [
        ("[sea] sea tile #6", |s| s.tiles[6].terrain = Terrain::Sea),
        ("[R-CAP-04] capital #0 has no founding turn", |s| {
            s.tiles[0].capital_born = None;
        }),
        ("[R-CAP-04] #1 is a None, not a capital", |s| {
            s.tiles[1].capital_born = Some(0);
        }),
        ("[R-CAP-02] capital #0 has no owner", |s| {
            s.tiles[0].owner = None
        }),
        ("[R-CAP-02] capital #0 has no treasury", |s| {
            s.treasuries.remove(&TileId(0));
        }),
        ("[R-CAP-02] treasury keyed by #1", |s| {
            s.treasuries.insert(TileId(1), Treasury::default());
        }),
        ("[R-CAP-02] the Red territory of 4 tiles from #0", |s| {
            s.tiles[1].cover = Cover::Capital;
            s.tiles[1].capital_born = Some(0);
            s.treasuries.insert(TileId(1), Treasury::default());
        }),
        ("[R-UNIT-10] a Red unit stands on #4", |s| {
            s.tiles[4].unit = s.tiles[2].unit.take();
        }),
        ("[R-UNIT-03] the unit on #2 was born on turn 1", |s| {
            s.tiles[2].unit.as_mut().unwrap().born = 1;
        }),
        ("[R-UNIT-03] the treasury of #5 is in debt", |s| {
            s.treasuries.get_mut(&TileId(5)).unwrap().wheat = -1;
        }),
        ("[R-TURN-01] Green moves but is not in play", |s| {
            s.current = Faction::Green;
        }),
        ("[R-TURN-01] Yellow moves without a capital", |s| {
            s.current = Faction::Yellow;
            s.tiles[5].cover = Cover::None;
            s.tiles[5].capital_born = None;
            s.treasuries.remove(&TileId(5));
        }),
        ("[R-STAT-01] stats count 1 turns", |s| s.stats.turns = 1),
        (
            "[R-VIC-02] Red has held the majority for 3 of 3 turns",
            |s| {
                s.majority_streak.insert(Faction::Red, 3);
            },
        ),
        ("[R-VIC] Blue won but is not in play", |s| {
            s.winner = Some(Faction::Blue)
        }),
    ];
    for (expected, break_it) in cases {
        let mut state = sound.clone();
        break_it(&mut state);
        let report = check_state(&state, &board, true);
        assert!(
            report.iter().any(|m| m.starts_with(expected)),
            "expected {expected:?} in {report:#?}"
        );
    }
    // The one-capital check is the only one the flag turns off.
    let mut two = sound.clone();
    two.tiles[1].cover = Cover::Capital;
    two.tiles[1].capital_born = Some(0);
    two.treasuries.insert(TileId(1), Treasury::default());
    assert_eq!(check_state(&two, &board, false), Vec::<String>::new());
}

#[test]
fn check_step_reports_each_broken_invariant_under_its_rule() {
    let (board, start) = flower_game();
    let recruit = Command::RecruitPawn { at: TileId(1) };
    let mut after = start.clone();
    let events = apply(&mut after, &board, recruit).unwrap();
    assert_eq!(
        check_step(&start, &after, &board, recruit, &events),
        Vec::<String>::new()
    );

    let without = |dropped: fn(&Event) -> bool| -> Vec<Event> {
        events.iter().copied().filter(|e| !dropped(e)).collect()
    };
    let unreported_unit = without(|e| matches!(e, Event::UnitCreated { .. }));
    let unreported_cost = without(|e| matches!(e, Event::TreasuryChanged { .. }));
    let report =
        |after: &GameState, events: &[Event]| check_step(&start, after, &board, recruit, events);
    let has = |report: Vec<String>, expected: &str| {
        assert!(
            report.iter().any(|m| m.starts_with(expected)),
            "expected {expected:?} in {report:#?}"
        );
    };
    has(
        report(&after, &unreported_unit),
        "[events] RecruitPawn { at: TileId(1) }: events leave None on #1",
    );
    has(
        report(&after, &unreported_cost),
        "[events] RecruitPawn { at: TileId(1) }: events give treasuries",
    );

    let mut passed = after.clone();
    passed.current = Faction::Yellow;
    has(
        report(&passed, &events),
        "[R-TURN-02] RecruitPawn { at: TileId(1) } passed the turn",
    );
    let mut moved = after.clone();
    moved.tiles[3].unit = moved.tiles[2].unit.take();
    has(
        report(&moved, &events),
        "[R-UNIT-04] RecruitPawn { at: TileId(1) } changed the unit on #2",
    );
    let mut killed = after.clone();
    killed.stats.killed.insert(Faction::Red, 1);
    has(
        report(&killed, &events),
        "[R-STAT-01] Red took 0 units but its kills went from 0 to 1",
    );
    let mut lost = after.clone();
    lost.stats.lost.insert(Faction::Yellow, 1);
    has(
        report(&lost, &events),
        "[R-STAT-01] Yellow lost 0 units but its losses went from 0 to 1",
    );
    let mut earned = after.clone();
    earned.stats.all_time_gold.insert(Faction::Red, 1);
    has(
        report(&earned, &events),
        "[R-STAT-01] Red earned 0 gold but its all-time gold went from 0 to 1",
    );

    let mut ended = start.clone();
    let events = apply(&mut ended, &board, Command::EndTurn).unwrap();
    assert_eq!(
        check_step(&start, &ended, &board, Command::EndTurn, &events),
        Vec::<String>::new()
    );
    let silent: Vec<Event> = events
        .iter()
        .copied()
        .filter(|e| !matches!(e, Event::TurnStarted { .. }))
        .collect();
    has(
        check_step(&start, &ended, &board, Command::EndTurn, &silent),
        "[R-TURN-02] EndTurn must end with exactly one TurnStarted",
    );
    let mut won = ended.clone();
    won.winner = Some(Faction::Red);
    has(
        check_step(&start, &won, &board, Command::EndTurn, &events),
        "[R-VIC] a won EndTurn must end with exactly one Victory",
    );
    // Red owns 4 of the 7 tiles, under the default 60 %.
    let mut streak = ended.clone();
    streak.majority_streak.insert(Faction::Red, 1);
    has(
        check_step(&start, &streak, &board, Command::EndTurn, &events),
        "[R-VIC-02] Red's EndTurn moved the streak of Red from None to Some(1) (mover holds the majority: false)",
    );
    // R-FOR-03: Red's EndTurn does not complete the round, so no cover may change; and when a
    // round does complete, a forest grows only next to an old one, never on a field.
    let mut grew = ended.clone();
    grew.tiles[1].cover = Cover::Forest;
    has(
        check_step(&start, &grew, &board, Command::EndTurn, &events),
        "[R-FOR-03] EndTurn turned #1 from None into Forest (round completed: false)",
    );
    let mut round = start.clone();
    round.current = Faction::Yellow;
    round.tiles[3].cover = Cover::Forest;
    round.tiles[2].cover = Cover::Field;
    let mut rounded = round.clone();
    let round_events = apply(&mut rounded, &board, Command::EndTurn).unwrap();
    assert_eq!(
        check_step(&round, &rounded, &board, Command::EndTurn, &round_events),
        Vec::<String>::new()
    );
    let mut on_field = rounded.clone();
    on_field.tiles[2].cover = Cover::Forest;
    has(
        check_step(&round, &on_field, &board, Command::EndTurn, &round_events),
        "[R-FOR-03] EndTurn turned #2 from Field into Forest (round completed: true)",
    );
    let mut stuck = ended.clone();
    stuck.current = Faction::Red;
    has(
        check_step(&start, &stuck, &board, Command::EndTurn, &events),
        "[R-TURN-01] after Red ends its turn Red moves, not Yellow",
    );
}
