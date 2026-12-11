//! The implementation of `apply`, `legal_commands`, `price`, `reachable`, `move_path`,
//! `territories` and `territory_of` before #149 made them cheaper, kept as the oracle that the property test below
//! compares the current implementation with. Each function here is the code `main` ran, with
//! paths adjusted; the rules it shares with the current implementation (capture, R-CAP-01..03
//! resolution, R-CAP-02 placement, the economy) were not changed by #149.

#![allow(clippy::pedantic)]

use std::collections::VecDeque;

use cl_model::{Board, Cover, Faction, TileId};

use crate::apply::{Request, TerritorySummary, buy, check_tile, purchase};
use crate::capital::{capture_capital, relocate};
use crate::capture::{self, enters_enemy_capital, take};
use crate::command::{Command, Event, RuleError};
use crate::constants::{
    CAPITAL_GOLD, CAPITAL_WHEAT, EMPTY_WHEAT, FIELD_WHEAT, MOVE_RANGE_CLAIM, MOVE_RANGE_OWN,
};
use crate::feeding::feed_towns;
use crate::forest::grow_forests;
use crate::movement::mover;
use crate::state::{GameState, Territory, Treasury, Unit};
use crate::territory::{Heir, split, transfer};
use crate::upkeep::pay_upkeep;
use crate::victory::check_victory;

// --- crates/cl-rules/src/state.rs -------------------------------------------------------------

/// Connected same-owner components over `board`, each with its capital if it has one.
pub(crate) fn territories(state: &GameState, board: &dyn Board) -> Vec<Territory> {
    let n = state.tiles.len();
    let mut seen = vec![false; n];
    (0..n)
        .filter_map(|start| component(state, board, TileId(start as u32), &mut seen))
        .collect()
}

/// The territory holding `start`, unless the tile is unowned or already `seen`.
fn component(
    state: &GameState,
    board: &dyn Board,
    start: TileId,
    seen: &mut [bool],
) -> Option<Territory> {
    let owner = state.tile(start).owner?;
    if seen[start.index()] {
        return None;
    }
    let mut tiles = Vec::new();
    let mut queue = vec![start];
    seen[start.index()] = true;
    while let Some(id) = queue.pop() {
        tiles.push(id);
        for &j in board.neighbors(id) {
            if !seen[j.index()] && state.tiles[j.index()].owner == Some(owner) {
                seen[j.index()] = true;
                queue.push(j);
            }
        }
    }
    tiles.sort_unstable();
    let capital = tiles
        .iter()
        .copied()
        .find(|t| state.tile(*t).cover == Cover::Capital);
    Some(Territory {
        owner,
        capital,
        tiles,
    })
}

/// The territory containing `id`, if the tile is owned.
pub(crate) fn territory_of(state: &GameState, board: &dyn Board, id: TileId) -> Option<Territory> {
    if id.index() >= state.tiles.len() {
        return None;
    }
    component(state, board, id, &mut vec![false; state.tiles.len()])
}

// --- crates/cl-rules/src/apply.rs -------------------------------------------------------------

/// Every territory of the board, summarised, and which one each tile belongs to.
struct TerritoryIndex {
    of: Vec<Option<usize>>,
    summaries: Vec<TerritorySummary>,
}

impl TerritoryIndex {
    fn new(state: &GameState, board: &dyn Board) -> Self {
        let mut of = vec![None; state.tiles.len()];
        let mut summaries = Vec::new();
        for (i, territory) in territories(state, board).into_iter().enumerate() {
            for &id in &territory.tiles {
                of[id.index()] = Some(i);
            }
            summaries.push(TerritorySummary::of_territory(state, &territory));
        }
        Self { of, summaries }
    }

    fn get(&self, id: TileId) -> Option<TerritorySummary> {
        let i = (*self.of.get(id.index())?)?;
        Some(self.summaries[i])
    }
}

/// Applies `cmd` for the current faction. On `Err` the state is unchanged.
pub(crate) fn apply(
    state: &mut GameState,
    board: &dyn Board,
    cmd: Command,
) -> Result<Vec<Event>, RuleError> {
    if state.winner.is_some() {
        return Err(RuleError::GameOver);
    }
    match cmd {
        Command::EndTurn => Ok(end_turn(state, board)),
        Command::MoveUnit { from, to } => move_unit(state, board, from, to),
        Command::BuildField { at } => checked_buy(state, board, at, Request::Field),
        Command::BuildTown { at } => checked_buy(state, board, at, Request::Town),
        Command::RecruitPawn { at } => checked_buy(state, board, at, Request::Pawn),
        Command::Upgrade { at } => checked_buy(state, board, at, Request::Upgrade),
    }
}

fn checked_buy(
    state: &mut GameState,
    board: &dyn Board,
    at: TileId,
    request: Request,
) -> Result<Vec<Event>, RuleError> {
    let index = TerritoryIndex::new(state, board);
    let order = purchase(state, || index.get(at), at, request)?;
    Ok(buy(state, order))
}

fn end_turn(state: &mut GameState, board: &dyn Board) -> Vec<Event> {
    let mut events = Vec::new();
    let ending = state.current;
    for territory in territories(state, board)
        .into_iter()
        .filter(|t| t.owner == ending)
    {
        let Some(capital) = territory.capital else {
            continue;
        };
        let mut income = Treasury::default();
        for &id in &territory.tiles {
            match state.tile(id).cover {
                Cover::None => income.wheat += EMPTY_WHEAT,
                Cover::Capital => {
                    income.wheat += CAPITAL_WHEAT;
                    income.gold += CAPITAL_GOLD;
                }
                Cover::Field => income.wheat += FIELD_WHEAT,
                Cover::Forest | Cover::Town => {}
            }
        }
        let treasury = state.treasuries.entry(capital).or_default();
        treasury.gold += income.gold;
        treasury.wheat += income.wheat;
        *state.stats.all_time_gold.entry(ending).or_default() += income.gold;
        events.push(Event::TreasuryChanged {
            capital,
            gold: income.gold,
            wheat: income.wheat,
        });
        events.extend(pay_upkeep(state, &territory, capital));
        events.extend(feed_towns(state, &territory, capital));
    }

    let living = state.living_factions();
    let order = if living.is_empty() {
        state.settings.factions.clone()
    } else {
        living
    };
    let pos = order.iter().position(|f| *f == ending).unwrap_or(0);
    let next = order[(pos + 1) % order.len()];
    let completes_round = (pos + 1) % order.len() == 0;
    if completes_round {
        events.extend(grow_forests(state, board));
    }
    let victory = check_victory(state, ending);
    if completes_round {
        state.turn += 1;
        state.stats.turns = state.turn;
    }
    if let Some(victory) = victory {
        events.push(victory);
        return events;
    }
    state.current = next;
    for tile in &mut state.tiles {
        if let Some(u) = tile.unit.as_mut()
            && u.owner == next
        {
            u.acted = false;
        }
    }
    events.push(Event::TurnStarted {
        faction: next,
        turn: state.turn,
    });
    events
}

// --- crates/cl-rules/src/legal.rs -------------------------------------------------------------

/// Every command `apply` accepts from the current faction in this state, each once.
pub(crate) fn legal_commands(state: &GameState, board: &dyn Board) -> Vec<Command> {
    if state.winner.is_some() {
        return Vec::new();
    }
    let index = TerritoryIndex::new(state, board);
    let mut out = Vec::new();
    for at in state.ids() {
        out.extend(
            reachable(state, board, at)
                .into_iter()
                .map(|(to, _)| Command::MoveUnit { from: at, to }),
        );
        for request in Request::ALL {
            if purchase(state, || index.get(at), at, request).is_ok() {
                out.push(request.command(at));
            }
        }
    }
    out.push(Command::EndTurn);
    out
}

/// The gold `command` costs the current faction now.
pub(crate) fn price(state: &GameState, board: &dyn Board, command: Command) -> Option<i64> {
    let (request, at) = Request::of(command)?;
    let index = TerritoryIndex::new(state, board);
    match purchase(state, || index.get(at), at, request) {
        Ok(order) => Some(order.cost),
        Err(RuleError::CannotAfford { needed, .. }) => Some(needed),
        Err(_) => None,
    }
}

// --- crates/cl-rules/src/movement.rs ----------------------------------------------------------

/// Tiles the unit on `from` may move to this turn, with the fewest steps that reach each.
pub(crate) fn reachable(state: &GameState, board: &dyn Board, from: TileId) -> Vec<(TileId, u32)> {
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
            capture::entry(state, unit, from, to)
                .ok()
                .map(|_| (to, steps))
        })
        .collect()
}

fn move_unit(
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

/// The tiles a move from `from` to `to` crosses, both ends included, in order.
pub(crate) fn move_path(
    board: &dyn Board,
    from: TileId,
    to: TileId,
    own: impl Fn(TileId) -> bool,
) -> Option<Vec<TileId>> {
    if from.index() >= board.tile_count() || to.index() >= board.tile_count() {
        return None;
    }
    let walk = Walk::from(board, from, own);
    let (steps, _) = walk.reach[to.index()]?;
    let mut path = vec![to];
    let mut here = to;
    while here != from {
        let (_, via) = walk.reach[here.index()]?;
        path.push(via);
        here = via;
    }
    path.reverse();
    debug_assert_eq!(path.len() as u32, steps + 1, "one tile per step");
    Some(path)
}

/// One breadth-first search of R-UNIT-04 from a tile: per tile, the fewest steps that reach it
/// and the tile that step came from. Both [`reachable`] and [`move_path`] read it, so the range
/// and the way drawn can never disagree.
struct Walk {
    /// `(steps, previous tile)` per tile id; `None` out of range and for the start itself.
    reach: Vec<Option<(u32, TileId)>>,
}

impl Walk {
    /// The walk from `from`, at most `MOVE_RANGE_OWN` steps through `own` tiles and then one
    /// step onto any other tile.
    fn from(board: &dyn Board, from: TileId, own: impl Fn(TileId) -> bool) -> Self {
        let n = board.tile_count();
        // Breadth-first through the territory: tiles leave the queue in non-decreasing step
        // order, so the first step count written for a tile is its minimum.
        let mut inside: Vec<Option<(u32, TileId)>> = vec![None; n];
        let mut claim: Vec<Option<(u32, TileId)>> = vec![None; n];
        inside[from.index()] = Some((0, from));
        let mut queue = VecDeque::from([from]);
        while let Some(id) = queue.pop_front() {
            let (walked, _) = inside[id.index()].expect("queued tiles have a step count");
            for &next in board.neighbors(id) {
                let k = next.index();
                if own(next) {
                    if inside[k].is_none() && walked < MOVE_RANGE_OWN {
                        inside[k] = Some((walked + 1, id));
                        queue.push_back(next);
                    }
                } else if claim[k].is_none() {
                    claim[k] = Some((walked + MOVE_RANGE_CLAIM, id));
                }
            }
        }
        let reach = (0..n)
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
            .collect();
        Self { reach }
    }
}

// --- crates/cl-rules/src/territory.rs ---------------------------------------------------------

fn settle_claim(
    state: &mut GameState,
    board: &dyn Board,
    at: TileId,
    previous: Option<Faction>,
    captured: bool,
) -> Vec<Event> {
    let mut events = if captured {
        capture_capital(state, board, at, previous)
    } else {
        match previous {
            Some(owner) => split(state, board, at, owner, Heir::Kept),
            None => Vec::new(),
        }
    };
    events.extend(join(state, board, at));
    events
}

fn join(state: &mut GameState, board: &dyn Board, at: TileId) -> Vec<Event> {
    let Some(territory) = territory_of(state, board, at) else {
        return Vec::new();
    };
    let capitals: Vec<TileId> = territory
        .tiles
        .iter()
        .copied()
        .filter(|&t| state.tile(t).cover == Cover::Capital)
        .collect();
    match capitals[..] {
        [] => relocate(state, board, &territory, Treasury::default(), None).1,
        [_] => Vec::new(),
        _ => merge(state, board, &territory, &capitals, at),
    }
}

/// R-CAP-04 and R-CAP-05: keeps one of `capitals` in `territory`, which `at` has just joined.
fn merge(
    state: &mut GameState,
    board: &dyn Board,
    territory: &Territory,
    capitals: &[TileId],
    at: TileId,
) -> Vec<Event> {
    let distance = steps_within(board, &territory.tiles, at, None);
    let size = component_sizes(board, &territory.tiles, at);
    let local = |id: TileId| {
        territory
            .tiles
            .binary_search(&id)
            .expect("capitals are in the territory")
    };
    let stays = capitals
        .iter()
        .copied()
        .min_by_key(|&c| {
            let k = local(c);
            (
                distance[k].expect("the territory is connected"),
                // A capital always records its founding turn; one that does not counts as
                // founded at the start of the match, like the capitals of a level.
                state.tile(c).capital_born.unwrap_or(0),
                std::cmp::Reverse(size[k]),
                c,
            )
        })
        .expect("several capitals");
    let mut events = Vec::new();
    for &gone in capitals.iter().filter(|&&c| c != stays) {
        let treasury = state.treasuries.get(&gone).copied().unwrap_or_default();
        events.extend(transfer(state, gone, stays, treasury));
        state.treasuries.remove(&gone);
        let tile = state.tile_mut(gone);
        tile.cover = Cover::None;
        tile.capital_born = None;
        events.push(Event::CoverChanged {
            tile: gone,
            from: Cover::Capital,
            to: Cover::None,
        });
    }
    events
}

/// Steps from `from` to each of `tiles` (ascending ids), walking through `tiles` only and never
/// through `blocked`; `None` where unreachable.
fn steps_within(
    board: &dyn Board,
    tiles: &[TileId],
    from: TileId,
    blocked: Option<TileId>,
) -> Vec<Option<u32>> {
    let mut steps = vec![None; tiles.len()];
    let Ok(start) = tiles.binary_search(&from) else {
        return steps;
    };
    steps[start] = Some(0);
    let mut queue = VecDeque::from([from]);
    while let Some(id) = queue.pop_front() {
        let walked = steps[tiles
            .binary_search(&id)
            .expect("queued tiles are in the set")]
        .expect("queued tiles have a step count");
        for &next in board.neighbors(id) {
            if Some(next) == blocked {
                continue;
            }
            if let Ok(k) = tiles.binary_search(&next)
                && steps[k].is_none()
            {
                steps[k] = Some(walked + 1);
                queue.push_back(next);
            }
        }
    }
    steps
}

/// For each of `tiles` (ascending ids), the size of the territory it belonged to before `at`
/// joined them: its connected component of `tiles` without `at`. Zero for `at` itself.
fn component_sizes(board: &dyn Board, tiles: &[TileId], at: TileId) -> Vec<usize> {
    let mut size = vec![0; tiles.len()];
    for (k, &id) in tiles.iter().enumerate() {
        if id == at || size[k] != 0 {
            continue;
        }
        let reach = steps_within(board, tiles, id, Some(at));
        let members: Vec<usize> = (0..tiles.len()).filter(|&j| reach[j].is_some()).collect();
        for &j in &members {
            size[j] = members.len();
        }
    }
    size
}

#[cfg(test)]
mod tests {
    use proptest::prelude::*;

    use cl_model::{GraphBoard, Terrain, UnitKind};

    use super::*;
    use crate::Settings;
    use crate::support::{
        MAX_SIDE, MAX_TILES, PROBE_IDS, Setup, Step, arb_setup, arb_step, hex_patch,
    };
    use crate::territory::{join, join_is_settled, split_is_settled};

    /// Games per run. Each step applies a few hundred commands twice, so this is a fraction of
    /// the invariant test's games for a similar time.
    const CASES: u32 = 48;

    /// Commands per game, as in the invariant test.
    const STEPS: std::ops::RangeInclusive<usize> = 150..=300;

    /// The commands compared on every step: every purchase on every tile id the probes name,
    /// every move of each unit of the current faction to every such id, the listed commands and
    /// `EndTurn`. Moves of other units are refused at the first check, which #149 did not touch.
    fn candidates(state: &GameState, legal: &[Command]) -> Vec<Command> {
        let mut out = legal.to_vec();
        for a in 0..PROBE_IDS {
            let at = TileId(a);
            out.extend(Request::ALL.map(|r| r.command(at)));
            let ours = state
                .tiles
                .get(at.index())
                .and_then(|t| t.unit)
                .is_some_and(|u| u.owner == state.current);
            if ours {
                out.extend((0..PROBE_IDS).map(|b| Command::MoveUnit {
                    from: at,
                    to: TileId(b),
                }));
            }
        }
        out.push(Command::EndTurn);
        out
    }

    /// Compares every changed entry point with its oracle on `state`.
    fn compare(state: &GameState, board: &dyn Board, step: usize) -> Result<(), TestCaseError> {
        let legal = crate::legal_commands(state, board);
        prop_assert_eq!(&legal, &legal_commands(state, board), "step {}", step);
        prop_assert_eq!(
            crate::territories(state, board),
            territories(state, board),
            "step {}",
            step
        );
        for id in (0..PROBE_IDS).map(TileId) {
            prop_assert_eq!(
                crate::territory_of(state, board, id),
                territory_of(state, board, id),
                "step {}, tile {}",
                step,
                id
            );
            if id.index() < state.tiles.len() {
                prop_assert_eq!(
                    crate::reachable(state, board, id),
                    reachable(state, board, id),
                    "step {}, from {}",
                    step,
                    id
                );
            }
            // Every unit's paths, walked through its owner's land, as a view draws them.
            if let Some(unit) = state.tiles.get(id.index()).and_then(|t| t.unit) {
                let own = |t: TileId| state.tile(t).owner == Some(unit.owner);
                for to in (0..PROBE_IDS).map(TileId) {
                    prop_assert_eq!(
                        crate::move_path(board, id, to, own),
                        move_path(board, id, to, own),
                        "step {}, path {} → {}",
                        step,
                        id,
                        to
                    );
                }
            }
        }
        for cmd in candidates(state, &legal) {
            prop_assert_eq!(
                crate::price(state, board, cmd),
                price(state, board, cmd),
                "step {}, {:?}",
                step,
                cmd
            );
            let (mut new, mut old) = (state.clone(), state.clone());
            prop_assert_eq!(
                crate::apply(&mut new, board, cmd),
                apply(&mut old, board, cmd),
                "step {}, {:?}",
                step,
                cmd
            );
            prop_assert!(new == old, "step {step}, {cmd:?}: the states differ");
        }
        Ok(())
    }

    /// Plays `steps` from `setup`, comparing before every step and after the last.
    fn play(setup: &Setup, steps: &[Step]) -> Result<(), TestCaseError> {
        let (board, mut state) = setup.build();
        for (i, step) in steps.iter().enumerate() {
            compare(&state, &board, i)?;
            let legal = crate::legal_commands(&state, &board);
            let cmd = if legal.is_empty() {
                Command::EndTurn
            } else {
                step.command(&legal)
            };
            let mut old = state.clone();
            let played = crate::apply(&mut state, &board, cmd);
            prop_assert_eq!(&played, &apply(&mut old, &board, cmd), "step {}", i);
            prop_assert!(state == old, "step {i}, {cmd:?}: the states differ");
        }
        compare(&state, &board, steps.len())
    }

    proptest! {
        #![proptest_config(ProptestConfig::with_cases(CASES))]

        /// #149: on random games of the invariant test's generators, the current `apply`,
        /// `legal_commands`, `price`, `reachable`, `move_path`, `territories` and
        /// `territory_of` give exactly what the implementation before #149 gives, state and
        /// events alike, for every legal command, every purchase and every move of the current
        /// faction's units.
        #[test]
        fn the_current_implementation_gives_the_results_of_the_old_one(
            setup in arb_setup(),
            steps in prop::collection::vec(arb_step(), STEPS),
        ) {
            play(&setup, &steps)?;
        }
    }

    /// Any position on a small hex board, sound or not: owners, covers, capitals (none, one or
    /// several per territory), units of any faction anywhere, treasuries and whose turn it is.
    /// Commands never leave most of these behind, which is the point: the shortcuts of #149
    /// must hold on every state, not only on the ones play reaches.
    fn arb_any_state() -> impl Strategy<Value = (GraphBoard, GameState)> {
        let factions = [Faction::Red, Faction::Yellow, Faction::Green];
        let kinds = [UnitKind::Pawn, UnitKind::Warrior, UnitKind::Knight];
        let covers = [
            Cover::None,
            Cover::None,
            Cover::None,
            Cover::Town,
            Cover::Field,
            Cover::Forest,
            Cover::Capital,
        ];
        (
            (3..=MAX_SIDE, 3..=MAX_SIDE, any::<bool>()),
            prop::collection::vec(
                (
                    prop::bool::weighted(0.15),
                    0..=factions.len(),
                    0..covers.len(),
                    prop::option::weighted(0.4, (0..kinds.len(), 0..factions.len(), any::<bool>())),
                    (-5i64..30, -5i64..30, prop::option::of(0u32..4)),
                ),
                MAX_TILES,
            ),
            0..factions.len(),
            any::<u32>(),
        )
            .prop_map(move |((width, height, wrap), tiles, current, seed)| {
                let board = hex_patch(width, height, wrap);
                let n = board.tile_count();
                let settings = Settings {
                    factions: factions.to_vec(),
                    ..Settings::default()
                };
                let world = cl_model::WorldSnapshot {
                    frequency: 2,
                    seed: 0,
                    tiles: vec![cl_model::TileState::land(); n],
                };
                let mut state = GameState::new(&world, settings, seed);
                state.current = factions[current];
                for (i, &(sea, owner, cover, unit, (gold, wheat, born))) in
                    tiles.iter().take(n).enumerate()
                {
                    let id = TileId(i as u32);
                    let tile = state.tile_mut(id);
                    if sea {
                        tile.terrain = Terrain::Sea;
                        continue;
                    }
                    tile.owner = factions.get(owner).copied();
                    tile.cover = covers[cover];
                    tile.unit = unit.map(|(k, f, acted)| Unit {
                        kind: kinds[k],
                        owner: factions[f],
                        born: 0,
                        acted,
                    });
                    if tile.cover == Cover::Capital {
                        tile.capital_born = born;
                        state.treasuries.insert(id, Treasury { gold, wheat });
                    }
                }
                (board, state)
            })
    }

    proptest! {
        #![proptest_config(ProptestConfig::with_cases(256))]

        /// #149 on arbitrary positions: every query and every candidate command gives what the
        /// old implementation gives.
        #[test]
        fn the_current_implementation_gives_the_old_results_on_any_position(
            (board, state) in arb_any_state(),
        ) {
            compare(&state, &board, 0)?;
        }

        /// #149: the purchase summaries count what the old index counted, for the territory of
        /// one tile and for every territory of one faction; with several capitals the lowest id
        /// pays, as `territories` reports it.
        #[test]
        fn territory_summaries_match_the_old_index((board, state) in arb_any_state()) {
            let old = TerritoryIndex::new(&state, &board);
            for faction in [Faction::Red, Faction::Yellow, Faction::Green] {
                let index = crate::apply::TerritoryIndex::new(&state, &board, faction);
                for id in (0..PROBE_IDS).map(TileId) {
                    let owned = state.tiles.get(id.index()).is_some_and(|t| t.owner == Some(faction));
                    let expected = if owned { old.get(id) } else { None };
                    prop_assert_eq!(index.get(id), expected, "{:?} at {}", faction, id);
                }
            }
            for id in (0..PROBE_IDS).map(TileId) {
                prop_assert_eq!(TerritorySummary::of(&state, &board, id), old.get(id), "at {}", id);
            }
        }

        /// #149: where the shortcuts of `settle_claim` skip R-CAP-03 or R-CAP-04/05, running
        /// them would have changed nothing, events or state. `at` has just been claimed: it is
        /// not `owner`'s for the split, and owned for the join.
        #[test]
        fn skipped_splits_and_joins_would_change_nothing((board, state) in arb_any_state()) {
            for at in state.ids() {
                for owner in [Faction::Red, Faction::Yellow, Faction::Green] {
                    if state.tile(at).owner == Some(owner)
                        || !split_is_settled(&state, &board, at, owner)
                    {
                        continue;
                    }
                    let mut after = state.clone();
                    prop_assert_eq!(split(&mut after, &board, at, owner, Heir::Kept), vec![]);
                    prop_assert!(after == state, "split of {:?} at {} changed the state", owner, at);
                }
                if state.tile(at).owner.is_some() && join_is_settled(&state, &board, at) {
                    let mut after = state.clone();
                    prop_assert_eq!(join(&mut after, &board, at), vec![]);
                    prop_assert!(after == state, "join at {} changed the state", at);
                }
            }
        }
    }
}
