//! Territory split and merge: R-CAP-03, R-CAP-04, R-CAP-05.
//!
//! A claim changes the owner of one tile, which can cut the previous owner's territory into
//! parts and join territories of the mover. [`settle_claim`] runs after every claim and restores
//! the invariant that every territory touching the claimed tile has exactly one capital: the
//! previous owner's parts are resolved by [`split`], the mover's territory by [`join`].

use std::collections::VecDeque;
use std::ops::ControlFlow;

use cl_model::{Board, Cover, Faction, TileId};

use crate::capital::{can_host, capture_capital, relocate};
use crate::command::Event;
use crate::state::{GameState, Territory, Treasury, component, flood_until, territory_of};

/// Where the treasury shared among the parts of a split territory comes from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Heir {
    /// The claimed tile was the capital (R-CAP-01). What is left of its treasury after the
    /// attacker's share goes to the first part, in size order, that keeps a capital.
    Captured(Treasury),
    /// The claimed tile was another tile: the part that still holds the capital is the heir and
    /// shares its own treasury.
    Kept,
}

/// Everything a claim of `at` sets off once the mover's unit stands there and owns it
/// (R-UNIT-10): R-CAP-01 if `at` held an enemy capital (`captured`), otherwise R-CAP-03 for the
/// territory of `previous`, the tile's former owner; then R-CAP-04 and R-CAP-05 for the
/// mover's territory around `at`.
///
/// Most claims change no capital: the former owner's land around `at` stays in one piece with
/// its capital, and the mover's territory still has exactly one. [`split_is_settled`] and
/// [`join_is_settled`] recognise those claims with a walk that collects nothing and stops as
/// soon as it can, so [`split`] and [`join`] run only where they have work to do and the
/// result is the same as running them every time.
pub(crate) fn settle_claim(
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
            Some(owner) if !split_is_settled(state, board, at, owner) => {
                split(state, board, at, owner, Heir::Kept)
            }
            Some(_) | None => Vec::new(),
        }
    };
    if !join_is_settled(state, board, at) {
        events.extend(join(state, board, at));
    }
    events
}

/// Whether `split(state, board, at, owner, Heir::Kept)` would change nothing: the tiles of
/// `owner` around `at` are none, or they lie in one territory that holds a capital.
///
/// Neighbours of `at` that touch one another, directly or through other such neighbours, are in
/// one territory without a walk; that settles the common claim at the edge of a territory. The
/// walk from the first neighbour then stops as soon as it has met a capital and every other
/// neighbour, and walks the whole territory only when the claim did cut it.
pub(crate) fn split_is_settled(
    state: &GameState,
    board: &dyn Board,
    at: TileId,
    owner: Faction,
) -> bool {
    let around: Vec<TileId> = board
        .neighbors(at)
        .iter()
        .copied()
        .filter(|&n| state.tile(n).owner == Some(owner))
        .collect();
    let Some(&first) = around.first() else {
        return true;
    };
    // Grow the set of neighbours known to share `first`'s territory through direct contacts.
    let mut joined = vec![first];
    let mut next = 0;
    while let Some(&id) = joined.get(next) {
        next += 1;
        for &other in &around {
            if !joined.contains(&other) && board.neighbors(id).contains(&other) {
                joined.push(other);
            }
        }
    }
    let mut pending = around.len() - joined.len();
    let mut capital = false;
    let mut seen = vec![false; state.tiles.len()];
    let walked = flood_until(state, board, first, &mut seen, |id| {
        capital |= state.tile(id).cover == Cover::Capital;
        if !joined.contains(&id) && around.contains(&id) {
            pending -= 1;
        }
        if capital && pending == 0 {
            ControlFlow::Break(())
        } else {
            ControlFlow::Continue(())
        }
    });
    walked.is_break()
}

/// Whether `join(state, board, at)` would change nothing: `at` is unowned, or its territory
/// holds exactly one capital. Walks that territory, collecting nothing and stopping at a
/// second capital.
pub(crate) fn join_is_settled(state: &GameState, board: &dyn Board, at: TileId) -> bool {
    if state.tile(at).owner.is_none() {
        return true;
    }
    let mut capitals = 0;
    let mut seen = vec![false; state.tiles.len()];
    let walked = flood_until(state, board, at, &mut seen, |id| {
        if state.tile(id).cover == Cover::Capital {
            capitals += 1;
        }
        if capitals > 1 {
            ControlFlow::Break(())
        } else {
            ControlFlow::Continue(())
        }
    });
    walked.is_continue() && capitals == 1
}

/// R-CAP-03: `owner` has just lost `at`; resolves each of its territories that touched `at`.
///
/// The parts are taken largest first (ties: the lowest tile id), which fixes the order of the
/// R-CAP-02 draws. The heir is chosen by `heir`. Every other part without a capital that can
/// host one is a new part: it founds its capital by R-CAP-02 and receives
/// [`proportional_share`] of the heir's gold and wheat, with `total` the tiles of the heir and
/// the new parts together; the heir keeps the rest, rounding included. A part that cannot host a
/// capital dissolves (R-CAP-02) and takes no share, so a split never loses gold or wheat. A part
/// that already has a capital of its own (only in a state that broke the invariant before the
/// command) keeps it and its treasury.
///
/// Each share moves as a pair of `TreasuryChanged` events, debit from the heir's capital and
/// credit to the new one, after the new part's `CapitalMoved { from: None }` and `CoverChanged`.
pub(crate) fn split(
    state: &mut GameState,
    board: &dyn Board,
    at: TileId,
    owner: Faction,
    heir: Heir,
) -> Vec<Event> {
    let around = board.neighbors(at);
    let mut seen = vec![false; state.tiles.len()];
    let mut parts: Vec<Territory> = around
        .iter()
        .filter(|&&n| state.tile(n).owner == Some(owner))
        .filter_map(|&n| component(state, board, n, &mut seen))
        .collect();
    // Territories are never empty, so `tiles[0]` is the part's lowest id.
    parts.sort_by(|a, b| {
        b.tiles
            .len()
            .cmp(&a.tiles.len())
            .then(a.tiles[0].cmp(&b.tiles[0]))
    });
    let heir_index = match heir {
        Heir::Captured(_) => parts
            .iter()
            .position(|p| p.capital.is_some() || can_host(state, &p.tiles)),
        Heir::Kept => parts.iter().position(|p| p.capital.is_some()),
    };
    let is_new: Vec<bool> = parts
        .iter()
        .enumerate()
        .map(|(i, p)| {
            heir_index.is_some_and(|h| h != i) && p.capital.is_none() && can_host(state, &p.tiles)
        })
        .collect();
    let total: usize = parts
        .iter()
        .enumerate()
        .filter(|&(i, _)| is_new[i] || heir_index == Some(i))
        .map(|(_, p)| p.tiles.len())
        .sum();
    let pool = match heir {
        Heir::Captured(rest) => rest,
        Heir::Kept => heir_index
            .and_then(|h| parts[h].capital)
            .and_then(|c| state.treasuries.get(&c).copied())
            .unwrap_or_default(),
    };

    let mut events = Vec::new();
    // In the `Kept` case the heir's capital is known up front; in the `Captured` case the heir
    // is the first part that keeps a capital, so it is settled before any new part.
    let mut heir_capital = match heir {
        Heir::Kept => heir_index.and_then(|h| parts[h].capital),
        Heir::Captured(_) => None,
    };
    for (i, part) in parts.iter().enumerate() {
        if heir_index == Some(i) {
            if let Heir::Captured(rest) = heir {
                heir_capital = inherit(state, board, part, rest, at, &mut events);
            }
            continue;
        }
        if part.capital.is_some() {
            continue;
        }
        let (site, founded) = relocate(state, board, part, Treasury::default(), None);
        events.extend(founded);
        if !is_new[i] {
            // No heir to share from (the territory had no capital), or a part of forest only,
            // which `relocate` has just dissolved.
            continue;
        }
        let site = site.expect("a new part can host a capital");
        let from = heir_capital.expect("a new part exists only beside an heir with a capital");
        let share = Treasury {
            gold: proportional_share(pool.gold, part.tiles.len(), total),
            wheat: proportional_share(pool.wheat, part.tiles.len(), total),
        };
        events.extend(transfer(state, from, site, share));
    }
    events
}

/// The heir of a captured capital receives `rest`: pooled into a capital the part already has
/// (R-CAP-05), or with a capital founded by R-CAP-02 that takes over the treasury of `at`
/// (`CapitalMoved { from: Some(at) }`). Returns the heir's capital.
fn inherit(
    state: &mut GameState,
    board: &dyn Board,
    part: &Territory,
    rest: Treasury,
    at: TileId,
    events: &mut Vec<Event>,
) -> Option<TileId> {
    if let Some(capital) = part.capital {
        let pool = state.treasuries.entry(capital).or_default();
        pool.gold += rest.gold;
        pool.wheat += rest.wheat;
        if rest != Treasury::default() {
            events.push(Event::TreasuryChanged {
                capital,
                gold: rest.gold,
                wheat: rest.wheat,
            });
        }
        return Some(capital);
    }
    let (site, founded) = relocate(state, board, part, rest, Some(at));
    events.extend(founded);
    site
}

/// Moves `amount` from the treasury on `from` to the one on `to`, reported as a debit and a
/// credit. Nothing moves and nothing is reported for an empty amount.
pub(crate) fn transfer(
    state: &mut GameState,
    from: TileId,
    to: TileId,
    amount: Treasury,
) -> Vec<Event> {
    if amount == Treasury::default() {
        return Vec::new();
    }
    let source = state.treasuries.entry(from).or_default();
    source.gold -= amount.gold;
    source.wheat -= amount.wheat;
    let target = state.treasuries.entry(to).or_default();
    target.gold += amount.gold;
    target.wheat += amount.wheat;
    vec![
        Event::TreasuryChanged {
            capital: from,
            gold: -amount.gold,
            wheat: -amount.wheat,
        },
        Event::TreasuryChanged {
            capital: to,
            gold: amount.gold,
            wheat: amount.wheat,
        },
    ]
}

/// R-CAP-03: the share of `amount` a new part of `part` tiles receives out of `total`:
/// `floor(amount × part / total)`. A debt is shared the same way by magnitude, so the new part's
/// share of it also rounds toward zero and the remainder stays with the old part either way.
///
/// The product is never formed: with `amount = q × total + r`, the share is
/// `q × part + floor(r × part / total)`, where `q × part ≤ amount` and `r × part < total²`
/// both fit in `u64` for any `i64` amount and any tile count of a `u32`-indexed board.
///
/// # Panics
/// If `total` is zero or smaller than `part`, or a count exceeds `u32`.
pub(crate) fn proportional_share(amount: i64, part: usize, total: usize) -> i64 {
    assert!(part <= total && total > 0, "{part} of {total} tiles");
    let part = u64::from(u32::try_from(part).expect("tile counts fit a u32"));
    let total = u64::from(u32::try_from(total).expect("tile counts fit a u32"));
    let magnitude = amount.unsigned_abs();
    let share = magnitude / total * part + magnitude % total * part / total;
    if amount < 0 {
        0i64.checked_sub_unsigned(share)
    } else {
        i64::try_from(share).ok()
    }
    .expect("the share is at most the amount")
}

/// R-CAP-04, R-CAP-05 and R-CAP-02 for the mover's territory around `at`, which the mover has
/// just claimed. With several capitals (the claim joined territories), the one closest to `at`
/// stays, walking through the territory; ties go to the capital founded earlier, then to the
/// larger of the territories that joined, then to the lower tile id. Every other capital
/// becomes an empty tile and pools its treasury into the one that stays (a debit and a credit
/// `TreasuryChanged`, then the `CoverChanged`), in tile order. A territory without a capital
/// (a unit that stood outside its territory claimed a tile) founds one by R-CAP-02 with an
/// empty treasury.
pub(crate) fn join(state: &mut GameState, board: &dyn Board, at: TileId) -> Vec<Event> {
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
    let local = Local::new(state.tiles.len(), &territory.tiles);
    let distance = steps_within(board, &local, at, None);
    let size = component_sizes(board, &local, &territory.tiles, at);
    let local = |id: TileId| local.get(id).expect("capitals are in the territory");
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

/// Board id → position in a set of tiles, so searches over the set work on arrays of its size
/// and look a tile up in constant time.
struct Local {
    /// Per board id: the position in the set, or `u32::MAX` outside it.
    at: Vec<u32>,
    /// Tiles in the set.
    len: usize,
}

impl Local {
    fn new(board_tiles: usize, tiles: &[TileId]) -> Self {
        let mut at = vec![u32::MAX; board_tiles];
        for (k, &id) in tiles.iter().enumerate() {
            at[id.index()] = u32::try_from(k).expect("tile counts fit a u32");
        }
        Self {
            at,
            len: tiles.len(),
        }
    }

    /// The position of `id` in the set; `None` outside it.
    fn get(&self, id: TileId) -> Option<usize> {
        let &k = self.at.get(id.index())?;
        (k != u32::MAX).then_some(k as usize)
    }
}

/// Steps from `from` to each tile of the set `local` (by position), walking through the set
/// only and never through `blocked`; `None` where unreachable.
fn steps_within(
    board: &dyn Board,
    local: &Local,
    from: TileId,
    blocked: Option<TileId>,
) -> Vec<Option<u32>> {
    let mut steps = vec![None; local.len];
    let Some(start) = local.get(from) else {
        return steps;
    };
    steps[start] = Some(0);
    let mut queue = VecDeque::from([from]);
    while let Some(id) = queue.pop_front() {
        let walked = steps[local.get(id).expect("queued tiles are in the set")]
            .expect("queued tiles have a step count");
        for &next in board.neighbors(id) {
            if Some(next) == blocked {
                continue;
            }
            if let Some(k) = local.get(next)
                && steps[k].is_none()
            {
                steps[k] = Some(walked + 1);
                queue.push_back(next);
            }
        }
    }
    steps
}

/// For each of `tiles` (ascending ids, the set `local`), the size of the territory it belonged
/// to before `at` joined them: its connected component of `tiles` without `at`. Zero for `at`
/// itself.
fn component_sizes(board: &dyn Board, local: &Local, tiles: &[TileId], at: TileId) -> Vec<usize> {
    let mut size = vec![0; tiles.len()];
    for (k, &id) in tiles.iter().enumerate() {
        if id == at || size[k] != 0 {
            continue;
        }
        let reach = steps_within(board, local, id, Some(at));
        let members: Vec<usize> = (0..tiles.len()).filter(|&j| reach[j].is_some()).collect();
        for &j in &members {
            size[j] = members.len();
        }
    }
    size
}

#[cfg(test)]
#[allow(clippy::pedantic)]
mod tests {
    use cl_model::{GraphBoard, TileState, UnitKind, WorldSnapshot};
    use proptest::prelude::*;

    use super::*;
    use crate::{Command, Settings, Unit, apply, territories};

    /// `labels[0] – labels[1] – … – labels[n-1]`: a line whose tile ids run in any order.
    fn chain(labels: &[u32]) -> GraphBoard {
        let edges: Vec<(u32, u32)> = labels.windows(2).map(|w| (w[0], w[1])).collect();
        GraphBoard::from_edges(labels.len(), &edges)
    }

    /// `0 – 1 – … – (n-1)`.
    fn line(n: u32) -> GraphBoard {
        chain(&(0..n).collect::<Vec<_>>())
    }

    /// A hexagon of the given radius in axial coordinates, ids row by row.
    fn hex(radius: i32) -> GraphBoard {
        let mut cells = Vec::new();
        for r in -radius..=radius {
            for q in -radius..=radius {
                if (q + r).abs() <= radius {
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

    /// Unowned bare land on every tile of `board`, no treasuries; Red to move.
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

    fn capital(state: &mut GameState, at: u32, born: u32, gold: i64, wheat: i64) {
        let tile = state.tile_mut(TileId(at));
        tile.cover = Cover::Capital;
        tile.capital_born = Some(born);
        state
            .treasuries
            .insert(TileId(at), Treasury { gold, wheat });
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

    fn capitals(state: &GameState) -> Vec<TileId> {
        state
            .ids()
            .filter(|&i| state.tile(i).cover == Cover::Capital)
            .collect()
    }

    fn treasury(gold: i64, wheat: i64) -> Treasury {
        Treasury { gold, wheat }
    }

    /// Every territory has exactly one capital, every capital is owned, and treasuries sit on
    /// capitals and nowhere else.
    fn one_capital_each(state: &GameState, board: &GraphBoard) -> Result<(), String> {
        for t in territories(state, board) {
            if t.count_cover(state, Cover::Capital) != 1 {
                return Err(format!("{t:?}"));
            }
        }
        let caps = capitals(state);
        if let Some(c) = caps.iter().find(|&&c| state.tile(c).owner.is_none()) {
            return Err(format!("unowned capital on {c}"));
        }
        let keys: Vec<TileId> = state.treasuries.keys().copied().collect();
        if keys != caps {
            return Err(format!("treasuries on {keys:?}, capitals on {caps:?}"));
        }
        Ok(())
    }

    fn totals(state: &GameState) -> (i64, i64) {
        state
            .treasuries
            .values()
            .fold((0, 0), |(g, w), t| (g + t.gold, w + t.wheat))
    }

    #[test]
    fn r_cap_03_shares_round_down_with_the_remainder_for_the_old_part() {
        for (amount, part, total, share) in [
            (15, 5, 15, 5),
            (15, 5, 16, 4),
            (0, 3, 7, 0),
            (10, 1, 3, 3),
            (10, 2, 3, 6),
            (1, 1, 2, 0),
            (7, 7, 7, 7),
            (-10, 1, 3, -3),
            (-1, 1, 2, 0),
            (i64::MAX, 1, 2, i64::MAX / 2),
            (i64::MAX, 3, 4, 6_917_529_027_641_081_855),
            (i64::MIN, 1, 2, i64::MIN / 2),
            (i64::MIN, 1, 1, i64::MIN),
            (
                i64::MAX,
                u32::MAX as usize - 1,
                u32::MAX as usize,
                9_223_372_034_707_292_158,
            ),
        ] {
            assert_eq!(
                proportional_share(amount, part, total),
                share,
                "{amount} × {part} / {total}"
            );
        }
    }

    proptest! {
        /// R-CAP-03 against exact arithmetic: the share is `floor(|amount| × part / total)`
        /// with the amount's sign, for any `i64`.
        #[test]
        fn r_cap_03_share_matches_wide_arithmetic(
            amount in any::<i64>(),
            (part, total) in (1usize..10_000).prop_flat_map(|t| (0..=t, Just(t))),
        ) {
            let exact = i128::from(amount).abs() * part as i128 / total as i128;
            let exact = if amount < 0 { -exact } else { exact };
            prop_assert_eq!(i128::from(proportional_share(amount, part, total)), exact);
        }
    }

    /// The example of R-CAP-03: Yellow owns the line 0..=15 with its capital on 4 and 15 gold,
    /// 15 wheat. Red's pawn on 16, hanging off tile 10, claims 10 and cuts Yellow into 0..=9
    /// (ten tiles, with the capital) and 11..=15 (five tiles).
    #[test]
    fn r_cap_03_the_sixteen_tile_example_splits_ten_five() {
        let mut edges: Vec<(u32, u32)> = (1..16).map(|i| (i - 1, i)).collect();
        edges.push((10, 16));
        let board = GraphBoard::from_edges(17, &edges);
        let mut state = land(&board);
        own(&mut state, Faction::Yellow, &(0..16).collect::<Vec<_>>());
        own(&mut state, Faction::Red, &[16]);
        capital(&mut state, 4, 0, 15, 15);
        capital(&mut state, 16, 0, 5, 5);
        put(&mut state, 16, UnitKind::Pawn, Faction::Red);
        state.turn = 2;
        let rng = state.rng.clone();
        let events = apply(&mut state, &board, mv(16, 10)).unwrap();
        assert_eq!(
            events,
            vec![
                Event::UnitMoved {
                    from: TileId(16),
                    to: TileId(10)
                },
                Event::OwnerChanged {
                    tile: TileId(10),
                    from: Some(Faction::Yellow),
                    to: Some(Faction::Red)
                },
                // 11..=15 is centred on 13, two steps from either end.
                Event::CapitalMoved {
                    from: None,
                    to: TileId(13)
                },
                Event::CoverChanged {
                    tile: TileId(13),
                    from: Cover::None,
                    to: Cover::Capital
                },
                Event::TreasuryChanged {
                    capital: TileId(4),
                    gold: -5,
                    wheat: -5
                },
                Event::TreasuryChanged {
                    capital: TileId(13),
                    gold: 5,
                    wheat: 5
                },
            ]
        );
        assert_eq!(state.treasuries[&TileId(4)], treasury(10, 10));
        assert_eq!(state.treasuries[&TileId(13)], treasury(5, 5));
        assert_eq!(state.treasuries[&TileId(16)], treasury(5, 5));
        assert_eq!(state.tile(TileId(13)).capital_born, Some(2));
        assert_eq!(state.rng, rng, "a unique centre needs no draw");
        one_capital_each(&state, &board).unwrap();
    }

    /// Yellow owns a star: arms 1–2, 3–4–5 and 6 hang off the hub 0, where its capital is not.
    /// Red's pawn on 7 claims the hub.
    ///
    /// ```text
    ///   2 – 1 – 0 – 3 – 4 – 5
    ///          / \
    ///         6   7
    /// ```
    fn star() -> (GraphBoard, GameState) {
        let board =
            GraphBoard::from_edges(8, &[(0, 1), (1, 2), (0, 3), (3, 4), (4, 5), (0, 6), (0, 7)]);
        let mut state = land(&board);
        own(&mut state, Faction::Yellow, &[0, 1, 2, 3, 4, 5, 6]);
        own(&mut state, Faction::Red, &[7]);
        capital(&mut state, 7, 0, 0, 0);
        put(&mut state, 7, UnitKind::Pawn, Faction::Red);
        (board, state)
    }

    #[test]
    fn r_cap_03_three_parts_share_by_size_and_the_capital_part_keeps_the_rest() {
        let (board, mut state) = star();
        capital(&mut state, 6, 0, 10, 7);
        let rng = state.rng.clone();
        apply(&mut state, &board, mv(7, 0)).unwrap();
        // Parts: 3–4–5 (founds on 4), 1–2 (a tie: one draw), 6 (the heir). Total 3 + 2 + 1.
        let mut draw = rng.clone();
        let short = if draw.next_f64() < 0.5 { 1 } else { 2 };
        assert_eq!(state.rng, draw);
        assert_eq!(capitals(&state), {
            let mut c = vec![TileId(4), TileId(6), TileId(7), TileId(short)];
            c.sort();
            c
        });
        // gold: floor(10×3/6) = 5, floor(10×2/6) = 3, the heir keeps 2;
        // wheat: floor(7×3/6) = 3, floor(7×2/6) = 2, the heir keeps 2.
        assert_eq!(state.treasuries[&TileId(4)], treasury(5, 3));
        assert_eq!(state.treasuries[&TileId(short)], treasury(3, 2));
        assert_eq!(state.treasuries[&TileId(6)], treasury(2, 2));
        one_capital_each(&state, &board).unwrap();
    }

    #[test]
    fn r_cap_03_a_part_of_forest_dissolves_and_takes_no_share() {
        let (board, mut state) = star();
        capital(&mut state, 1, 0, 9, 9);
        for t in [3, 4, 5] {
            state.tile_mut(TileId(t)).cover = Cover::Forest;
        }
        let events = apply(&mut state, &board, mv(7, 0)).unwrap();
        assert!(
            [3, 4, 5]
                .iter()
                .all(|&t| state.tile(TileId(t)).owner.is_none())
        );
        // Total 2 (heir 1–2) + 1 (tile 6): 6 gets floor(9/3) = 3.
        assert_eq!(state.treasuries[&TileId(6)], treasury(3, 3));
        assert_eq!(state.treasuries[&TileId(1)], treasury(6, 6));
        assert_eq!(totals(&state), (9, 9), "nothing lost to the forest");
        assert!(events.contains(&Event::OwnerChanged {
            tile: TileId(4),
            from: Some(Faction::Yellow),
            to: None
        }));
        one_capital_each(&state, &board).unwrap();
    }

    #[test]
    fn r_cap_03_an_empty_treasury_moves_nothing_and_reports_no_transfer() {
        let (board, mut state) = star();
        capital(&mut state, 6, 0, 0, 0);
        let events = apply(&mut state, &board, mv(7, 0)).unwrap();
        assert!(
            !events
                .iter()
                .any(|e| matches!(e, Event::TreasuryChanged { .. })),
            "{events:?}"
        );
        assert_eq!(capitals(&state).len(), 4);
        one_capital_each(&state, &board).unwrap();
    }

    #[test]
    fn r_cap_03_a_debt_is_shared_by_magnitude() {
        let (board, mut state) = star();
        capital(&mut state, 6, 0, -10, -7);
        apply(&mut state, &board, mv(7, 0)).unwrap();
        assert_eq!(state.treasuries[&TileId(4)], treasury(-5, -3));
        assert_eq!(state.treasuries[&TileId(6)].gold, -2);
        assert_eq!(totals(&state), (-10, -7));
    }

    #[test]
    fn r_cap_03_a_claim_that_does_not_split_changes_no_capital() {
        // The star with one more edge 5–7: Red claims the end of the arm 3–4–5 instead of the
        // hub, and Yellow's territory stays in one piece.
        let board = GraphBoard::from_edges(
            8,
            &[
                (0, 1),
                (1, 2),
                (0, 3),
                (3, 4),
                (4, 5),
                (0, 6),
                (0, 7),
                (5, 7),
            ],
        );
        let (_, mut state) = star();
        capital(&mut state, 0, 0, 4, 4);
        let before = state.clone();
        let events = apply(&mut state, &board, mv(7, 5)).unwrap();
        assert_eq!(events.len(), 2, "the move and the claim only: {events:?}");
        assert_eq!(state.treasuries, before.treasuries);
        assert_eq!(capitals(&state), capitals(&before));
        assert_eq!(state.rng, before.rng);
    }

    /// R-CAP-01 with R-CAP-03: the parts of a captured territory share what the attacker left.
    #[test]
    fn r_cap_01_03_a_captured_capital_is_shared_among_the_parts() {
        let (board, mut state) = star();
        capital(&mut state, 0, 0, 40, 12);
        put(&mut state, 7, UnitKind::Warrior, Faction::Red);
        apply(&mut state, &board, mv(7, 0)).unwrap();
        // Red takes 10 gold; 30 gold and 12 wheat are left for 3 + 2 + 1 tiles.
        // 1–2 gets floor(30×2/6) = 10, floor(12×2/6) = 4; 6 gets 5 and 2; 3–4–5 (on 4) the rest.
        assert_eq!(state.treasuries[&TileId(7)], treasury(10, 0));
        assert_eq!(state.treasuries[&TileId(4)], treasury(15, 6));
        assert_eq!(state.treasuries[&TileId(6)], treasury(5, 2));
        let short = capitals(&state)
            .into_iter()
            .find(|c| [1, 2].contains(&c.0))
            .unwrap();
        assert_eq!(state.treasuries[&short], treasury(10, 4));
        assert_eq!(totals(&state), (40, 12));
        one_capital_each(&state, &board).unwrap();
    }

    /// Red owns the tiles `a` and `b` of a chain of `labels`; the tile between them is
    /// unowned.
    fn two_reds(labels: &[u32], a: &[u32], b: &[u32]) -> (GraphBoard, GameState) {
        let board = chain(labels);
        let mut state = land(&board);
        own(&mut state, Faction::Red, a);
        own(&mut state, Faction::Red, b);
        (board, state)
    }

    #[test]
    fn r_cap_04_the_capital_closest_to_the_claimed_tile_stays() {
        // 0 1 2 [3] 4 5: A = 0..=2 with its capital on 0, three steps from 3, founded first, the
        // larger territory and the lower id; B = 4, 5 with its capital on 4, one step from 3.
        // Distance decides before every tie-break.
        let (board, mut state) = two_reds(&[0, 1, 2, 3, 4, 5], &[0, 1, 2], &[4, 5]);
        capital(&mut state, 0, 0, 7, 3);
        capital(&mut state, 4, 5, 2, 1);
        put(&mut state, 2, UnitKind::Pawn, Faction::Red);
        state.turn = 5;
        let events = apply(&mut state, &board, mv(2, 3)).unwrap();
        assert_eq!(
            events[2..],
            [
                Event::TreasuryChanged {
                    capital: TileId(0),
                    gold: -7,
                    wheat: -3
                },
                Event::TreasuryChanged {
                    capital: TileId(4),
                    gold: 7,
                    wheat: 3
                },
                Event::CoverChanged {
                    tile: TileId(0),
                    from: Cover::Capital,
                    to: Cover::None
                },
            ],
            "{events:?}"
        );
        assert_eq!(capitals(&state), vec![TileId(4)]);
        assert_eq!(state.treasuries[&TileId(4)], treasury(9, 4), "R-CAP-05");
        assert_eq!(state.treasuries.len(), 1);
        assert_eq!(state.tile(TileId(0)).capital_born, None);
        assert_eq!(state.tile(TileId(4)).capital_born, Some(5));
    }

    #[test]
    fn r_cap_04_distance_walks_through_the_territory() {
        // A ring 0..=7 with a chord 4–0. Red owns 1..=3 (capital 1, founded first) and 5..=7
        // (capital 6); its pawn on 3 claims 4. Across the board both capitals are two steps from
        // 4 (4-0-1, 4-5-6) and the earlier one would stay; through the territory, which does
        // not include 0, the capital on 1 is three steps away (4-3-2-1) and 6 stays.
        let board = GraphBoard::from_edges(
            8,
            &[
                (0, 1),
                (1, 2),
                (2, 3),
                (3, 4),
                (4, 5),
                (5, 6),
                (6, 7),
                (7, 0),
                (4, 0),
            ],
        );
        let mut state = land(&board);
        own(&mut state, Faction::Red, &[1, 2, 3, 5, 6, 7]);
        capital(&mut state, 1, 0, 1, 1);
        capital(&mut state, 6, 1, 1, 1);
        put(&mut state, 3, UnitKind::Pawn, Faction::Red);
        state.turn = 1;
        apply(&mut state, &board, mv(3, 4)).unwrap();
        assert_eq!(capitals(&state), vec![TileId(6)]);
    }

    #[test]
    fn r_cap_04_equal_distance_keeps_the_capital_founded_earlier() {
        // 0 1 2 [3] 4 5: capitals 1 (founded on turn 4, the larger territory, the lower id) and
        // 5 (founded on turn 2), both two steps from 3.
        let (board, mut state) = two_reds(&[0, 1, 2, 3, 4, 5], &[0, 1, 2], &[4, 5]);
        capital(&mut state, 1, 4, 1, 0);
        capital(&mut state, 5, 2, 1, 0);
        put(&mut state, 2, UnitKind::Pawn, Faction::Red);
        state.turn = 4;
        apply(&mut state, &board, mv(2, 3)).unwrap();
        assert_eq!(capitals(&state), vec![TileId(5)]);
        assert_eq!(state.treasuries[&TileId(5)], treasury(2, 0));
    }

    #[test]
    fn r_cap_04_same_founding_turn_keeps_the_larger_territory() {
        // 0 1 2 [3] 4 5 6: A = 1, 2 (capital 2, the lower id), B = 4..=6 (capital 4); both
        // capitals one step from 3 and founded on turn 0. B is larger.
        let (board, mut state) = two_reds(&[0, 1, 2, 3, 4, 5, 6], &[1, 2], &[4, 5, 6]);
        capital(&mut state, 2, 0, 0, 0);
        capital(&mut state, 4, 0, 0, 0);
        put(&mut state, 1, UnitKind::Pawn, Faction::Red);
        apply(&mut state, &board, mv(1, 3)).unwrap();
        assert_eq!(capitals(&state), vec![TileId(4)]);
    }

    #[test]
    fn r_cap_04_all_else_equal_keeps_the_lower_tile_id() {
        // Labels 4 5 6 [3] 0 1 2: equal distance, turn and size; the pawn comes from the side
        // with the higher ids, and the capital on 1 stays.
        let (board, mut state) = two_reds(&[4, 5, 6, 3, 0, 1, 2], &[4, 5, 6], &[0, 1, 2]);
        capital(&mut state, 5, 0, 3, 3);
        capital(&mut state, 1, 0, 4, 4);
        put(&mut state, 6, UnitKind::Pawn, Faction::Red);
        apply(&mut state, &board, mv(6, 3)).unwrap();
        assert_eq!(capitals(&state), vec![TileId(1)]);
        assert_eq!(state.treasuries[&TileId(1)], treasury(7, 7));

        // Plain ids: the pawn now comes from the side of the lower ids, and 1 still stays.
        let (board, mut state) = two_reds(&[0, 1, 2, 3, 4, 5, 6], &[0, 1, 2], &[4, 5, 6]);
        capital(&mut state, 1, 0, 3, 3);
        capital(&mut state, 5, 0, 4, 4);
        put(&mut state, 4, UnitKind::Pawn, Faction::Red);
        apply(&mut state, &board, mv(4, 3)).unwrap();
        assert_eq!(capitals(&state), vec![TileId(1)]);
    }

    #[test]
    fn r_cap_04_05_three_territories_merge_into_one_and_pool_everything() {
        // A hub 0 with three Red arms: 1–4 (capital 4), 2–5 (capital 5), 3–6 (capital 6).
        let board = GraphBoard::from_edges(7, &[(0, 1), (0, 2), (0, 3), (1, 4), (2, 5), (3, 6)]);
        let mut state = land(&board);
        own(&mut state, Faction::Red, &[1, 2, 3, 4, 5, 6]);
        capital(&mut state, 4, 3, 1, 2);
        capital(&mut state, 5, 1, 10, 20);
        capital(&mut state, 6, 1, 100, 200);
        put(&mut state, 1, UnitKind::Pawn, Faction::Red);
        let events = apply(&mut state, &board, mv(1, 0)).unwrap();
        // All two steps from 0; 5 and 6 founded on turn 1; same size; 5 has the lower id.
        assert_eq!(capitals(&state), vec![TileId(5)]);
        assert_eq!(state.treasuries[&TileId(5)], treasury(111, 222));
        assert_eq!(state.treasuries.len(), 1);
        let cleared: Vec<TileId> = events
            .iter()
            .filter_map(|e| match e {
                Event::CoverChanged {
                    tile,
                    to: Cover::None,
                    ..
                } => Some(*tile),
                _ => None,
            })
            .collect();
        assert_eq!(cleared, vec![TileId(4), TileId(6)], "in tile order");
    }

    #[test]
    fn r_cap_02_a_unit_outside_its_territory_founds_a_capital_on_its_claim() {
        // Red's pawn stands on unowned 1 (its territory dissolved) and claims 2.
        let board = line(4);
        let mut state = land(&board);
        own(&mut state, Faction::Red, &[0]);
        capital(&mut state, 0, 0, 5, 5);
        put(&mut state, 1, UnitKind::Pawn, Faction::Red);
        state.turn = 3;
        let events = apply(&mut state, &board, mv(1, 2)).unwrap();
        assert_eq!(
            events[2..],
            [
                Event::CapitalMoved {
                    from: None,
                    to: TileId(2)
                },
                Event::CoverChanged {
                    tile: TileId(2),
                    from: Cover::None,
                    to: Cover::Capital
                },
            ]
        );
        assert_eq!(state.treasuries[&TileId(2)], Treasury::default());
        assert_eq!(state.tile(TileId(2)).capital_born, Some(3));
        one_capital_each(&state, &board).unwrap();
    }

    #[test]
    fn r_cap_01_02_a_unit_left_on_dissolved_land_founds_a_capital_with_its_next_claim() {
        // 0 [1] 2 3 4 … 7 8: Red's capital on 0, Red's warrior on 0. Yellow owns 1 (its capital),
        // 2 and 3 (forest, a Yellow pawn on 3) and, apart, 7 and 8 (capital 8). The warrior takes
        // 1; the forest part cannot host a capital and dissolves under the pawn (R-CAP-02). On
        // Yellow's turn the pawn claims 4 from unowned land, which founds a capital there.
        let board = line(9);
        let mut state = land(&board);
        own(&mut state, Faction::Red, &[0]);
        own(&mut state, Faction::Yellow, &[1, 2, 3, 7, 8]);
        capital(&mut state, 0, 0, 10, 10);
        capital(&mut state, 1, 0, 4, 4);
        capital(&mut state, 8, 0, 10, 10);
        for t in [2, 3] {
            state.tile_mut(TileId(t)).cover = Cover::Forest;
        }
        put(&mut state, 0, UnitKind::Warrior, Faction::Red);
        put(&mut state, 3, UnitKind::Pawn, Faction::Yellow);
        state.turn = 1;

        apply(&mut state, &board, mv(0, 1)).unwrap();
        for t in [2, 3] {
            assert_eq!(
                state.tile(TileId(t)).owner,
                None,
                "the forest part dissolved"
            );
        }
        assert!(state.tile(TileId(3)).unit.is_some(), "the pawn stays");
        one_capital_each(&state, &board).unwrap();

        apply(&mut state, &board, Command::EndTurn).unwrap();
        assert_eq!(state.current, Faction::Yellow);
        assert!(
            crate::legal_commands(&state, &board).contains(&mv(3, 4)),
            "the stranded pawn may claim"
        );
        let events = apply(&mut state, &board, mv(3, 4)).unwrap();
        assert!(events.contains(&Event::CapitalMoved {
            from: None,
            to: TileId(4)
        }));
        assert_eq!(state.tile(TileId(4)).cover, Cover::Capital);
        assert_eq!(state.treasuries[&TileId(4)], Treasury::default());
        one_capital_each(&state, &board).unwrap();

        // Claiming the forest 2 next to it joins nothing and founds nothing more.
        apply(&mut state, &board, Command::EndTurn).unwrap();
        apply(&mut state, &board, Command::EndTurn).unwrap();
        apply(&mut state, &board, mv(4, 3)).unwrap();
        one_capital_each(&state, &board).unwrap();
        assert_eq!(state.tile(TileId(4)).cover, Cover::Capital);
    }

    #[test]
    fn r_cap_04_a_capture_that_joins_two_territories_keeps_one_capital() {
        // 0 1 [2] 3 4: Red owns 0, 1 (capital 0) and 3, 4 (capital 4); Yellow's capital on 2
        // with 8 gold. Red's warrior on 1 takes it: 2 gold of loot, then the merge.
        let board = line(5);
        let mut state = land(&board);
        own(&mut state, Faction::Red, &[0, 1, 3, 4]);
        own(&mut state, Faction::Yellow, &[2]);
        capital(&mut state, 0, 1, 1, 1);
        capital(&mut state, 4, 0, 1, 1);
        capital(&mut state, 2, 0, 8, 8);
        put(&mut state, 1, UnitKind::Warrior, Faction::Red);
        apply(&mut state, &board, mv(1, 2)).unwrap();
        // 0 and 4 are both two steps from 2; 4 was founded earlier.
        assert_eq!(capitals(&state), vec![TileId(4)]);
        assert_eq!(state.treasuries[&TileId(4)], treasury(4, 2));
        assert_eq!(state.living_factions(), vec![Faction::Red]);
        one_capital_each(&state, &board).unwrap();
    }

    /// A valid start on `hex(3)`: random owners and covers, then one capital per territory on
    /// its lowest non-forest tile (a territory of forest only gives up its first forest), with
    /// a random treasury, and random units.
    fn arb_world() -> impl Strategy<Value = (GameState, GraphBoard)> {
        let n = 37;
        (
            proptest::collection::vec((0u8..3, 0u8..6), n),
            proptest::collection::vec(proptest::option::weighted(0.3, (0u8..3, 0u8..2)), n),
            proptest::collection::vec((0i64..60, 0i64..60), n),
            any::<u32>(),
        )
            .prop_map(|(layout, units, money, seed)| {
                let board = hex(3);
                let world = WorldSnapshot {
                    frequency: 2,
                    seed: 0,
                    tiles: vec![TileState::land(); board.tile_count()],
                };
                let mut state = GameState::new(&world, Settings::default(), seed);
                for (i, &(owner, c)) in layout.iter().enumerate() {
                    let tile = state.tile_mut(TileId(i as u32));
                    tile.owner = [None, Some(Faction::Red), Some(Faction::Yellow)][owner as usize];
                    tile.cover = [
                        Cover::None,
                        Cover::None,
                        Cover::None,
                        Cover::Town,
                        Cover::Field,
                        Cover::Forest,
                    ][c as usize];
                }
                for t in territories(&state, &board) {
                    let site = t
                        .tiles
                        .iter()
                        .copied()
                        .find(|&id| state.tile(id).cover != Cover::Forest)
                        .unwrap_or(t.tiles[0]);
                    let (gold, wheat) = money[site.index()];
                    let tile = state.tile_mut(site);
                    tile.cover = Cover::Capital;
                    tile.capital_born = Some(0);
                    state.treasuries.insert(site, Treasury { gold, wheat });
                }
                let kinds = [UnitKind::Pawn, UnitKind::Warrior, UnitKind::Knight];
                for (i, slot) in units.iter().enumerate() {
                    if let Some((k, f)) = slot {
                        state.tile_mut(TileId(i as u32)).unit = Some(Unit {
                            kind: kinds[*k as usize],
                            owner: [Faction::Red, Faction::Yellow][*f as usize],
                            born: 0,
                            acted: false,
                        });
                    }
                }
                (state, board)
            })
    }

    /// The `pick`-th legal move of the current faction, in tile order, if it has any.
    fn nth_move(state: &GameState, board: &GraphBoard, pick: usize) -> Option<Command> {
        let moves: Vec<Command> = state
            .ids()
            .flat_map(|from| {
                crate::reachable(state, board, from)
                    .into_iter()
                    .map(move |(to, _)| Command::MoveUnit { from, to })
            })
            .collect();
        (!moves.is_empty()).then(|| moves[pick % moves.len()])
    }

    proptest! {
        #![proptest_config(ProptestConfig::with_cases(64))]

        /// R-CAP-02..05: from a valid start, random legal moves (claims, splits, merges, takes
        /// and capital captures) interleaved with recruits, upgrades and turn ends leave every
        /// territory with exactly one capital after every command, keep treasuries on capitals
        /// only, and conserve gold and wheat over every move that does not capture a capital.
        #[test]
        fn r_cap_02_03_04_05_every_territory_has_one_capital_after_every_command(
            (mut state, board) in arb_world(),
            script in proptest::collection::vec((0u8..10, any::<usize>()), 1..60),
        ) {
            one_capital_each(&state, &board).map_err(TestCaseError::fail)?;
            for (kind, pick) in script {
                let ids: Vec<TileId> = state.ids().collect();
                let at = ids[pick % ids.len()];
                let cmd = match kind {
                    0 => Command::EndTurn,
                    1 => Command::RecruitPawn { at },
                    2 => Command::Upgrade { at },
                    _ => nth_move(&state, &board, pick).unwrap_or(Command::EndTurn),
                };
                let before = state.clone();
                let result = apply(&mut state, &board, cmd);
                if result.is_err() {
                    prop_assert_eq!(&state, &before, "{:?} refused", cmd);
                    continue;
                }
                one_capital_each(&state, &board)
                    .map_err(|e| TestCaseError::fail(format!("after {cmd:?}: {e}")))?;
                // Splits and merges change capitals and treasuries, which the purchase checks
                // read: every command `legal_commands` lists is still accepted.
                for legal in crate::legal_commands(&state, &board) {
                    let mut probe = state.clone();
                    prop_assert!(
                        apply(&mut probe, &board, legal).is_ok(),
                        "after {:?}: {:?} listed but refused", cmd, legal
                    );
                }
                if let Command::MoveUnit { to, .. } = cmd {
                    let captured = before.tile(to).cover == Cover::Capital;
                    if !captured {
                        prop_assert_eq!(totals(&state), totals(&before), "{:?}", cmd);
                    }
                }
            }
        }

        /// `territory_of` floods only the tile's own territory and finds exactly the one
        /// `territories` lists for it; unowned tiles and ids beyond the board have none.
        #[test]
        fn territory_of_finds_the_listed_territory_of_every_tile((state, board) in arb_world()) {
            let all = territories(&state, &board);
            for id in state.ids() {
                let listed = all.iter().find(|t| t.tiles.binary_search(&id).is_ok()).cloned();
                prop_assert_eq!(territory_of(&state, &board, id), listed, "{:?}", id);
            }
            prop_assert_eq!(territory_of(&state, &board, TileId(state.tiles.len() as u32)), None);
        }

        /// R-CAP-03 conservation on its own: on a random valid world, any tile handed to the
        /// other faction splits its owner's territory without creating or losing gold or wheat,
        /// for treasuries of any size, and every part keeps exactly one capital.
        #[test]
        fn r_cap_03_a_split_conserves_gold_and_wheat(
            (mut state, board) in arb_world(),
            pick in any::<usize>(),
            gold in any::<i64>(),
            wheat in any::<i64>(),
        ) {
            let candidates: Vec<TileId> = state
                .ids()
                .filter(|&t| state.tile(t).owner.is_some() && state.tile(t).cover != Cover::Capital)
                .collect();
            prop_assume!(!candidates.is_empty());
            let at = candidates[pick % candidates.len()];
            let owner = state.tile(at).owner.unwrap();
            let cap = territory_of(&state, &board, at).unwrap().capital.unwrap();
            // One huge treasury; the others are emptied so the sums cannot overflow.
            for t in state.treasuries.values_mut() {
                *t = Treasury::default();
            }
            state.treasuries.insert(cap, Treasury { gold, wheat });
            let other = if owner == Faction::Red { Faction::Yellow } else { Faction::Red };
            state.tile_mut(at).owner = Some(other);
            state.tile_mut(at).unit = None;
            split(&mut state, &board, at, owner, Heir::Kept);
            let (g, w) = state
                .treasuries
                .values()
                .fold((0i128, 0i128), |(g, w), t| (g + i128::from(t.gold), w + i128::from(t.wheat)));
            prop_assert_eq!((g, w), (i128::from(gold), i128::from(wheat)));
            for t in territories(&state, &board).into_iter().filter(|t| t.owner == owner) {
                prop_assert_eq!(t.count_cover(&state, Cover::Capital), 1, "{:?}", t);
            }
            for (&c, t) in &state.treasuries {
                if c != cap {
                    // Every new part's share has the sign of the pool and never exceeds it.
                    prop_assert!(i128::from(t.gold).abs() <= i128::from(gold).abs());
                    prop_assert!(t.gold == 0 || (t.gold < 0) == (gold < 0));
                }
            }
        }
    }
}
