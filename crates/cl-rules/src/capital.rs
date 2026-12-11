//! Capital capture and relocation: R-CAP-01, R-CAP-02.
//!
//! [`capture_capital`] runs when an enemy unit has entered a capital. [`relocate`] is the
//! R-CAP-02 placement on its own, for any territory that has lost its capital; split handling
//! (R-CAP-03) reuses it for the part that leaves the capital behind.

use std::collections::VecDeque;

use cl_model::{Board, Cover, Faction, TileId};

use crate::command::Event;
use crate::constants::CAPTURE_GOLD_PERCENT;
use crate::state::{GameState, Territory, Treasury, territories, territory_of};

/// R-CAP-02: the covers a new capital may replace, most preferred first. Forests never host one.
const SITE_PREFERENCE: [Cover; 3] = [Cover::None, Cover::Town, Cover::Field];

/// Denominator of [`CAPTURE_GOLD_PERCENT`].
const PERCENT: i64 = 100;

/// R-CAP-01: the attacker's share of a captured treasury holding `gold`: `floor(gold × 25 %)`.
/// A treasury in debt yields nothing rather than passing the debt on. Computed without the
/// intermediate product, so no treasury can overflow it.
pub(crate) fn capture_share(gold: i64) -> i64 {
    let gold = gold.max(0);
    gold / PERCENT * CAPTURE_GOLD_PERCENT + gold % PERCENT * CAPTURE_GOLD_PERCENT / PERCENT
}

/// R-CAP-01 and R-CAP-02: the capital on `at` has just been entered by an enemy unit, which
/// already stands there and has claimed the tile (R-UNIT-10); `victim` owned it before.
///
/// In order: the attacker's territory receives [`capture_share`] of the captured treasury (only
/// if it has a capital to hold it), `at` becomes an empty tile, and each part of the victim's
/// territory that touched `at` is resolved by R-CAP-02, largest first (ties: the lowest tile
/// id). The first part that keeps a capital inherits the rest of the treasury: it pools it into
/// a capital it already has, or founds one with `CapitalMoved { from: Some(at) }`. Later parts
/// found theirs with an empty treasury and `CapitalMoved { from: None }`; parts of forest only
/// dissolve. With no part left the rest of the treasury is lost.
pub(crate) fn capture_capital(
    state: &mut GameState,
    board: &dyn Board,
    at: TileId,
    victim: Option<Faction>,
) -> Vec<Event> {
    debug_assert_eq!(
        state.tile(at).cover,
        Cover::Capital,
        "{at} is not a capital"
    );
    debug_assert_ne!(
        state.tile(at).owner,
        victim,
        "{at} was not taken from its owner"
    );
    let mut events = Vec::new();
    let mut rest = state.treasuries.remove(&at).unwrap_or_default();

    let loot = capture_share(rest.gold);
    let attacker_capital = territory_of(state, board, at).and_then(|t| {
        t.tiles
            .into_iter()
            .find(|&id| id != at && state.tile(id).cover == Cover::Capital)
    });
    if loot > 0
        && let Some(capital) = attacker_capital
    {
        rest.gold -= loot;
        state.treasuries.entry(capital).or_default().gold += loot;
        events.push(Event::TreasuryChanged {
            capital: at,
            gold: -loot,
            wheat: 0,
        });
        events.push(Event::TreasuryChanged {
            capital,
            gold: loot,
            wheat: 0,
        });
    }

    let tile = state.tile_mut(at);
    tile.cover = Cover::None;
    tile.capital_born = None;
    events.push(Event::CoverChanged {
        tile: at,
        from: Cover::Capital,
        to: Cover::None,
    });

    let Some(victim) = victim else {
        return events;
    };
    let around = board.neighbors(at);
    let mut parts: Vec<Territory> = territories(state, board)
        .into_iter()
        .filter(|t| t.owner == victim && around.iter().any(|n| t.tiles.binary_search(n).is_ok()))
        .collect();
    // Territories are never empty, so `tiles[0]` is the part's lowest id.
    parts.sort_by(|a, b| {
        b.tiles
            .len()
            .cmp(&a.tiles.len())
            .then(a.tiles[0].cmp(&b.tiles[0]))
    });
    let mut inheritance = Some(rest);
    for part in parts {
        if let Some(capital) = part.capital {
            // A capital already stands in the part (two territories joined without R-CAP-04
            // choosing between their capitals): the treasury pools there (R-CAP-05).
            if let Some(rest) = inheritance.take() {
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
            }
            continue;
        }
        // TODO(#29): R-CAP-03 shares the treasury among the parts of a split territory.
        let (treasury, from) = match inheritance {
            Some(rest) => (rest, Some(at)),
            None => (Treasury::default(), None),
        };
        let (site, relocated) = relocate(state, board, &part, treasury, from);
        if site.is_some() {
            inheritance = None;
        }
        events.extend(relocated);
    }
    events
}

/// R-CAP-02: founds the capital of `part`, a territory without one, and gives it `treasury`.
///
/// The site is the empty tile with the least maximal graph distance to the part's tiles,
/// walking through the part only; with no empty tile, the best town; with no town, the best
/// field. Equally good sites are drawn from `state.rng`, one draw per tie and none otherwise. The
/// capital records the current turn as its founding turn (R-CAP-04 ties).
///
/// Returns the site and emits `CapitalMoved { from, to }` and the site's `CoverChanged`. With
/// no site at all (only forests) the territory dissolves instead: every tile becomes unowned
/// with an `OwnerChanged`, the treasury is lost, units stay where they stand, and the site is
/// `None`.
pub(crate) fn relocate(
    state: &mut GameState,
    board: &dyn Board,
    part: &Territory,
    treasury: Treasury,
    from: Option<TileId>,
) -> (Option<TileId>, Vec<Event>) {
    debug_assert_eq!(part.capital, None, "the part already has a capital");
    let sites = centre_sites(state, board, &part.tiles);
    match draw(state, &sites) {
        Some(site) => (Some(site), found(state, site, treasury, from)),
        None => (None, dissolve(state, part)),
    }
}

/// Puts a capital founded this turn on `site` with `treasury`.
fn found(
    state: &mut GameState,
    site: TileId,
    treasury: Treasury,
    from: Option<TileId>,
) -> Vec<Event> {
    let turn = state.turn;
    let tile = state.tile_mut(site);
    let before = tile.cover;
    tile.cover = Cover::Capital;
    tile.capital_born = Some(turn);
    state.treasuries.insert(site, treasury);
    vec![
        Event::CapitalMoved { from, to: site },
        Event::CoverChanged {
            tile: site,
            from: before,
            to: Cover::Capital,
        },
    ]
}

/// R-CAP-02 candidates among `tiles`: those of the most preferred cover present whose
/// eccentricity within `tiles` is least, in ascending id order. Empty when no tile may host a
/// capital.
fn centre_sites(state: &GameState, board: &dyn Board, tiles: &[TileId]) -> Vec<TileId> {
    let Some(candidates) = SITE_PREFERENCE
        .iter()
        .map(|&cover| {
            tiles
                .iter()
                .copied()
                .filter(|&id| state.tile(id).cover == cover)
                .collect::<Vec<_>>()
        })
        .find(|c| !c.is_empty())
    else {
        return Vec::new();
    };
    // Board id → position in `tiles`, so each search works on arrays of the part's size.
    let mut local = vec![None; state.tiles.len()];
    for (i, &id) in tiles.iter().enumerate() {
        local[id.index()] = Some(i);
    }
    let mut best = u32::MAX;
    let mut sites = Vec::new();
    for site in candidates {
        let Some(reach) = eccentricity(board, tiles, &local, site, best) else {
            continue;
        };
        if reach < best {
            best = reach;
            sites.clear();
        }
        sites.push(site);
    }
    sites
}

/// The greatest number of steps from `from` to any of `tiles`, walking through `tiles` only;
/// `u32::MAX` if some tile cannot be reached that way. `None` as soon as it is known to exceed
/// `bound`, which spares finishing searches from sites that cannot win.
fn eccentricity(
    board: &dyn Board,
    tiles: &[TileId],
    local: &[Option<usize>],
    from: TileId,
    bound: u32,
) -> Option<u32> {
    let mut steps: Vec<Option<u32>> = vec![None; tiles.len()];
    let start = local[from.index()].expect("the site is one of the tiles");
    steps[start] = Some(0);
    let mut queue = VecDeque::from([from]);
    let mut farthest = 0;
    let mut seen = 1;
    // Breadth first: tiles leave the queue in non-decreasing step order, so the last one is
    // the farthest and the bound can be checked as each leaves.
    while let Some(id) = queue.pop_front() {
        let walked = steps[local[id.index()].expect("queued tiles are in the part")]
            .expect("queued tiles have a step count");
        if walked > bound {
            return None;
        }
        farthest = walked;
        for &next in board.neighbors(id) {
            if let Some(k) = local[next.index()]
                && steps[k].is_none()
            {
                steps[k] = Some(walked + 1);
                seen += 1;
                queue.push_back(next);
            }
        }
    }
    let reach = if seen == tiles.len() {
        farthest
    } else {
        u32::MAX
    };
    (reach <= bound).then_some(reach)
}

/// One of `sites`: the only one, or a draw from `state.rng` among several. `None` if empty.
fn draw(state: &mut GameState, sites: &[TileId]) -> Option<TileId> {
    match sites {
        [] => None,
        [only] => Some(*only),
        _ => {
            // `next_f64` lies in [0, 1), so the index is below the length; `min` only guards
            // the contract.
            let i = (state.rng.next_f64() * sites.len() as f64) as usize;
            Some(sites[i.min(sites.len() - 1)])
        }
    }
}

/// R-CAP-02: a territory that cannot host a capital becomes unowned land.
fn dissolve(state: &mut GameState, part: &Territory) -> Vec<Event> {
    part.tiles
        .iter()
        .map(|&tile| {
            state.tile_mut(tile).owner = None;
            Event::OwnerChanged {
                tile,
                from: Some(part.owner),
                to: None,
            }
        })
        .collect()
}

#[cfg(test)]
#[allow(clippy::pedantic)]
mod tests {
    use cl_model::{GraphBoard, TileState, UnitKind, WorldSnapshot};
    use cl_noise::Mulberry32;
    use proptest::prelude::*;

    use super::*;
    use crate::{Settings, Unit};

    /// `0 – 1 – 2 – … – (n-1)`.
    fn line(n: u32) -> GraphBoard {
        let edges: Vec<(u32, u32)> = (1..n).map(|i| (i - 1, i)).collect();
        GraphBoard::from_edges(n as usize, &edges)
    }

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

    /// Unowned bare land on every tile of `board`, no treasuries; Red to move.
    fn land(board: &GraphBoard, seed: u32) -> GameState {
        let world = WorldSnapshot {
            frequency: 2,
            seed: 0,
            tiles: vec![TileState::land(); board.tile_count()],
        };
        GameState::new(&world, Settings::default(), seed)
    }

    fn own(state: &mut GameState, faction: Faction, tiles: &[u32]) {
        for &t in tiles {
            state.tile_mut(TileId(t)).owner = Some(faction);
        }
    }

    fn cover(state: &mut GameState, cover: Cover, tiles: &[u32]) {
        for &t in tiles {
            state.tile_mut(TileId(t)).cover = cover;
        }
    }

    fn capital(state: &mut GameState, at: u32, gold: i64, wheat: i64) {
        let tile = state.tile_mut(TileId(at));
        tile.cover = Cover::Capital;
        tile.capital_born = Some(0);
        state
            .treasuries
            .insert(TileId(at), Treasury { gold, wheat });
    }

    /// What `move_unit` has done by the time it hands over: a red unit stands on `at` and Red
    /// owns it. Returns the previous owner.
    fn enter(state: &mut GameState, at: u32) -> Option<Faction> {
        let tile = state.tile_mut(TileId(at));
        let previous = tile.owner;
        tile.owner = Some(Faction::Red);
        tile.unit = Some(Unit {
            kind: UnitKind::Warrior,
            owner: Faction::Red,
            born: 0,
            acted: true,
        });
        previous
    }

    fn capture(state: &mut GameState, board: &GraphBoard, at: u32) -> Vec<Event> {
        let victim = enter(state, at);
        capture_capital(state, board, TileId(at), victim)
    }

    fn capitals(state: &GameState) -> Vec<TileId> {
        state
            .ids()
            .filter(|&i| state.tile(i).cover == Cover::Capital)
            .collect()
    }

    /// Red: 0 with its capital on 0. Yellow: 1..=7 with its capital on 1, on `line(8)`.
    fn yellow_line() -> (GraphBoard, GameState) {
        let board = line(8);
        let mut state = land(&board, 7);
        own(&mut state, Faction::Red, &[0]);
        own(&mut state, Faction::Yellow, &[1, 2, 3, 4, 5, 6, 7]);
        capital(&mut state, 0, 5, 5);
        capital(&mut state, 1, 10, 6);
        (board, state)
    }

    #[test]
    fn r_cap_01_share_is_a_quarter_of_the_gold_rounded_down() {
        for (gold, share) in [
            (0, 0),
            (1, 0),
            (3, 0),
            (4, 1),
            (7, 1),
            (8, 2),
            (99, 24),
            (100, 25),
            (103, 25),
            (-1, 0),
            (-40, 0),
            (i64::MIN, 0),
            (i64::MAX, i64::MAX / 4),
        ] {
            assert_eq!(capture_share(gold), share, "{gold} gold");
        }
    }

    #[test]
    fn r_cap_01_02_capture_pays_the_attacker_and_moves_the_capital_to_the_centre() {
        let (board, mut state) = yellow_line();
        state.turn = 3;
        let rng = state.rng.clone();
        let events = capture(&mut state, &board, 1);
        // Yellow keeps 2..=7, whose centre is 4 or 5 (three steps to either end): a tie.
        let mut draw = rng.clone();
        let centre = if draw.next_f64() < 0.5 { 4 } else { 5 };
        assert_eq!(
            events,
            vec![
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
                    to: TileId(centre)
                },
                Event::CoverChanged {
                    tile: TileId(centre),
                    from: Cover::None,
                    to: Cover::Capital
                },
            ]
        );
        assert_eq!(state.rng, draw, "one draw for the tie");
        assert_eq!(capitals(&state), vec![TileId(0), TileId(centre)]);
        assert_eq!(state.treasuries.len(), 2, "no treasury left on 1");
        assert_eq!(state.treasuries[&TileId(0)], Treasury { gold: 7, wheat: 5 });
        assert_eq!(
            state.treasuries[&TileId(centre)],
            Treasury { gold: 8, wheat: 6 },
            "wheat stays with the territory"
        );
        let new = state.tile(TileId(centre));
        assert_eq!(
            (new.owner, new.capital_born),
            (Some(Faction::Yellow), Some(3))
        );
        let old = state.tile(TileId(1));
        assert_eq!(
            (old.owner, old.cover, old.capital_born),
            (Some(Faction::Red), Cover::None, None)
        );
        assert!(
            state.stats.all_time_gold.is_empty(),
            "captured gold changes hands; nobody earned it"
        );
    }

    #[test]
    fn r_cap_01_small_treasury_yields_nothing_and_emits_no_payment() {
        let (board, mut state) = yellow_line();
        state.treasuries.get_mut(&TileId(1)).unwrap().gold = 3;
        let events = capture(&mut state, &board, 1);
        assert!(
            !events
                .iter()
                .any(|e| matches!(e, Event::TreasuryChanged { .. })),
            "{events:?}"
        );
        assert_eq!(state.treasuries[&TileId(0)].gold, 5);
        let moved: Vec<Treasury> = state
            .treasuries
            .iter()
            .filter(|(id, _)| **id != TileId(0))
            .map(|(_, t)| *t)
            .collect();
        assert_eq!(moved, vec![Treasury { gold: 3, wheat: 6 }]);
    }

    #[test]
    fn r_cap_01_a_treasury_in_debt_keeps_its_debt() {
        let (board, mut state) = yellow_line();
        state.treasuries.get_mut(&TileId(1)).unwrap().gold = -9;
        capture(&mut state, &board, 1);
        assert_eq!(state.treasuries[&TileId(0)].gold, 5);
        let yellow: Vec<i64> = state
            .treasuries
            .iter()
            .filter(|(id, _)| **id != TileId(0))
            .map(|(_, t)| t.gold)
            .collect();
        assert_eq!(yellow, vec![-9]);
    }

    #[test]
    fn r_cap_01_an_attacker_territory_without_capital_receives_nothing() {
        let (board, mut state) = yellow_line();
        state.tile_mut(TileId(0)).cover = Cover::None;
        state.treasuries.remove(&TileId(0));
        let events = capture(&mut state, &board, 1);
        assert!(
            !events
                .iter()
                .any(|e| matches!(e, Event::TreasuryChanged { .. })),
            "{events:?}"
        );
        assert_eq!(
            state.treasuries.values().copied().collect::<Vec<_>>(),
            vec![Treasury { gold: 10, wheat: 6 }],
            "the victim keeps the whole treasury"
        );
    }

    #[test]
    fn r_cap_01_a_single_tile_territory_vanishes_with_its_treasury() {
        let board = line(2);
        let mut state = land(&board, 7);
        own(&mut state, Faction::Red, &[0]);
        own(&mut state, Faction::Yellow, &[1]);
        capital(&mut state, 0, 5, 5);
        capital(&mut state, 1, 8, 8);
        let events = capture(&mut state, &board, 1);
        assert_eq!(
            events.len(),
            3,
            "payment and the cleared capital: {events:?}"
        );
        assert_eq!(capitals(&state), vec![TileId(0)]);
        assert_eq!(
            state.treasuries.keys().copied().collect::<Vec<_>>(),
            vec![TileId(0)]
        );
        assert_eq!(state.treasuries[&TileId(0)].gold, 7);
        assert_eq!(state.living_factions(), vec![Faction::Red]);
    }

    #[test]
    fn r_cap_02_least_maximal_distance_wins_without_a_draw() {
        // Yellow keeps 2..=8 on line(9): only 5 reaches both ends in three steps.
        let board = line(9);
        let mut state = land(&board, 7);
        own(&mut state, Faction::Red, &[0]);
        own(&mut state, Faction::Yellow, &[1, 2, 3, 4, 5, 6, 7, 8]);
        capital(&mut state, 0, 5, 5);
        capital(&mut state, 1, 5, 5);
        let rng = state.rng.clone();
        capture(&mut state, &board, 1);
        assert_eq!(capitals(&state), vec![TileId(0), TileId(5)]);
        assert_eq!(state.rng, rng, "no tie, no draw");
    }

    #[test]
    fn r_cap_02_distance_walks_through_the_territory_not_across_the_board() {
        // On hex19 Yellow keeps the ring 0-1-2-6-11-15-18-17-16-12-7-3 minus the captured 3,
        // an arc of 11 tiles around the unowned centre. Across the board 1 and 17 are close
        // to everything; through the arc the middle tile 15 is the only centre.
        let board = hex19();
        let mut state = land(&board, 7);
        own(&mut state, Faction::Red, &[4]);
        own(
            &mut state,
            Faction::Yellow,
            &[0, 1, 2, 6, 11, 15, 18, 17, 16, 12, 7, 3],
        );
        capital(&mut state, 4, 5, 5);
        capital(&mut state, 3, 5, 5);
        let rng = state.rng.clone();
        capture(&mut state, &board, 3);
        assert_eq!(capitals(&state), vec![TileId(4), TileId(15)]);
        assert_eq!(state.rng, rng);
    }

    #[test]
    fn r_cap_02_an_empty_tile_beats_a_more_central_building() {
        let (board, mut state) = yellow_line();
        cover(&mut state, Cover::Town, &[3, 4, 5, 6]);
        cover(&mut state, Cover::Field, &[2]);
        capture(&mut state, &board, 1);
        assert_eq!(capitals(&state), vec![TileId(0), TileId(7)]);
    }

    #[test]
    fn r_cap_02_without_empty_tiles_a_town_then_a_field_hosts_the_capital() {
        let (board, mut state) = yellow_line();
        cover(&mut state, Cover::Field, &[2, 3, 4, 5, 6]);
        cover(&mut state, Cover::Town, &[7]);
        let events = capture(&mut state, &board, 1);
        assert_eq!(capitals(&state), vec![TileId(0), TileId(7)]);
        assert!(events.contains(&Event::CoverChanged {
            tile: TileId(7),
            from: Cover::Town,
            to: Cover::Capital
        }));

        let (board, mut state) = yellow_line();
        cover(&mut state, Cover::Forest, &[2, 3, 4, 6, 7]);
        cover(&mut state, Cover::Field, &[5]);
        let events = capture(&mut state, &board, 1);
        assert_eq!(capitals(&state), vec![TileId(0), TileId(5)]);
        assert!(events.contains(&Event::CoverChanged {
            tile: TileId(5),
            from: Cover::Field,
            to: Cover::Capital
        }));
    }

    #[test]
    fn r_cap_02_a_territory_of_forests_dissolves() {
        let (board, mut state) = yellow_line();
        cover(&mut state, Cover::Forest, &[2, 3, 4, 5, 6, 7]);
        state.tile_mut(TileId(4)).unit = Some(Unit {
            kind: UnitKind::Pawn,
            owner: Faction::Yellow,
            born: 0,
            acted: false,
        });
        let events = capture(&mut state, &board, 1);
        let dissolved: Vec<Event> = (2..=7)
            .map(|t| Event::OwnerChanged {
                tile: TileId(t),
                from: Some(Faction::Yellow),
                to: None,
            })
            .collect();
        assert_eq!(events[3..], dissolved[..], "{events:?}");
        assert_eq!(events.len(), 3 + 6);
        assert_eq!(state.owned_count(Faction::Yellow), 0);
        assert_eq!(capitals(&state), vec![TileId(0)]);
        assert_eq!(
            state.treasuries.keys().copied().collect::<Vec<_>>(),
            vec![TileId(0)],
            "the dissolved treasury is gone"
        );
        assert!(
            (2..=7).all(|t| state.tile(TileId(t)).cover == Cover::Forest),
            "forests stay"
        );
        assert_eq!(
            state.tile(TileId(4)).unit.map(|u| u.owner),
            Some(Faction::Yellow),
            "units stay where they stand"
        );
    }

    #[test]
    fn r_cap_02_ties_are_drawn_from_the_state_rng_and_every_tie_can_win() {
        // Yellow keeps 2..=7 on line(8): 4 and 5 tie.
        let mut seen = Vec::new();
        for seed in 0..64 {
            let (board, mut state) = yellow_line();
            state.rng = Mulberry32::new(f64::from(seed));
            let mut expected = state.rng.clone();
            let pick = if expected.next_f64() < 0.5 { 4 } else { 5 };
            capture(&mut state, &board, 1);
            assert_eq!(
                capitals(&state),
                vec![TileId(0), TileId(pick)],
                "seed {seed}"
            );
            assert_eq!(state.rng, expected, "seed {seed}");
            seen.push(pick);
        }
        assert!(seen.contains(&4) && seen.contains(&5), "{seen:?}");
    }

    /// Red on 6 next to Yellow's capital 0, which joins the arms 1–3 and 2–4–5.
    ///
    /// ```text
    ///   3 – 1 – 0 – 2 – 4 – 5
    ///           |
    ///           6
    /// ```
    fn yellow_cross() -> (GraphBoard, GameState) {
        let board = GraphBoard::from_edges(7, &[(0, 1), (1, 3), (0, 2), (2, 4), (4, 5), (0, 6)]);
        let mut state = land(&board, 7);
        own(&mut state, Faction::Red, &[6]);
        own(&mut state, Faction::Yellow, &[0, 1, 2, 3, 4, 5]);
        capital(&mut state, 6, 5, 5);
        capital(&mut state, 0, 12, 9);
        (board, state)
    }

    #[test]
    fn r_cap_01_02_a_split_capture_founds_a_capital_in_every_part_and_the_largest_inherits() {
        let (board, mut state) = yellow_cross();
        let mut expected_rng = state.rng.clone();
        let short = if expected_rng.next_f64() < 0.5 { 1 } else { 3 };
        let events = capture(&mut state, &board, 0);
        assert_eq!(
            events[3..],
            [
                Event::CapitalMoved {
                    from: Some(TileId(0)),
                    to: TileId(4)
                },
                Event::CoverChanged {
                    tile: TileId(4),
                    from: Cover::None,
                    to: Cover::Capital
                },
                Event::CapitalMoved {
                    from: None,
                    to: TileId(short)
                },
                Event::CoverChanged {
                    tile: TileId(short),
                    from: Cover::None,
                    to: Cover::Capital
                },
            ],
            "{events:?}"
        );
        assert_eq!(state.treasuries[&TileId(6)], Treasury { gold: 8, wheat: 5 });
        assert_eq!(state.treasuries[&TileId(4)], Treasury { gold: 9, wheat: 9 });
        assert_eq!(state.treasuries[&TileId(short)], Treasury::default());
        assert_eq!(
            state.rng, expected_rng,
            "only the two-tile arm needed a draw"
        );
        let t = territories(&state, &board);
        assert_eq!(t.len(), 3);
        for territory in &t {
            assert_eq!(
                territory.count_cover(&state, Cover::Capital),
                1,
                "{territory:?}"
            );
        }
    }

    #[test]
    fn r_cap_01_a_forest_part_dissolves_and_the_next_part_inherits() {
        let (board, mut state) = yellow_cross();
        cover(&mut state, Cover::Forest, &[2, 4, 5]);
        let events = capture(&mut state, &board, 0);
        let mut moved = events.iter().filter_map(|e| match e {
            Event::CapitalMoved { from, to } => Some((*from, *to)),
            _ => None,
        });
        let (from, heir) = moved.next().unwrap();
        assert_eq!(moved.next(), None, "{events:?}");
        assert_eq!(from, Some(TileId(0)));
        assert!([1, 3].contains(&heir.0), "{events:?}");
        assert_eq!(state.treasuries[&heir], Treasury { gold: 9, wheat: 9 });
        assert!(
            [2, 4, 5]
                .iter()
                .all(|&t| state.tile(TileId(t)).owner.is_none()),
            "the forest arm dissolved"
        );
    }

    #[test]
    fn r_cap_01_equal_parts_leave_the_treasury_with_the_lowest_tile_id() {
        // Arms 1–3 and 2–4 are both two tiles long.
        let (board, mut state) = yellow_cross();
        state.tile_mut(TileId(5)).owner = None;
        let events = capture(&mut state, &board, 0);
        let heir = events
            .iter()
            .find_map(|e| match e {
                Event::CapitalMoved { from: Some(_), to } => Some(*to),
                _ => None,
            })
            .unwrap();
        assert!([1, 3].contains(&heir.0), "{events:?}");
        assert_eq!(state.treasuries[&heir], Treasury { gold: 9, wheat: 9 });
    }

    #[test]
    fn r_cap_01_a_part_with_a_capital_of_its_own_pools_the_rest() {
        // Two Yellow capitals in one territory: R-CAP-04 has not chosen between them yet.
        let (board, mut state) = yellow_cross();
        capital(&mut state, 5, 1, 1);
        let rng = state.rng.clone();
        let events = capture(&mut state, &board, 0);
        assert!(events.contains(&Event::TreasuryChanged {
            capital: TileId(5),
            gold: 9,
            wheat: 9
        }));
        assert_eq!(
            state.treasuries[&TileId(5)],
            Treasury {
                gold: 10,
                wheat: 10
            }
        );
        assert_eq!(
            capitals(&state).len(),
            3,
            "Red's, the pooled one on 5 and a new one on the short arm"
        );
        assert_ne!(state.rng, rng, "the short arm still draws between 1 and 3");
    }

    #[test]
    fn r_cap_01_an_unowned_capital_is_cleared_without_successor() {
        let (board, mut state) = yellow_line();
        state.tile_mut(TileId(1)).owner = None;
        let events = capture(&mut state, &board, 1);
        assert_eq!(
            events.last(),
            Some(&Event::CoverChanged {
                tile: TileId(1),
                from: Cover::Capital,
                to: Cover::None
            })
        );
        assert_eq!(capitals(&state), vec![TileId(0)]);
    }

    /// Steps between every pair of `tiles`, walking through `tiles` only (Floyd–Warshall).
    fn brute_eccentricities(board: &GraphBoard, tiles: &[TileId]) -> Vec<u32> {
        let k = tiles.len();
        let inf = u32::MAX / 2;
        let mut d = vec![vec![inf; k]; k];
        for i in 0..k {
            d[i][i] = 0;
            for j in 0..k {
                if board.neighbors(tiles[i]).contains(&tiles[j]) {
                    d[i][j] = 1;
                }
            }
        }
        for m in 0..k {
            for i in 0..k {
                for j in 0..k {
                    d[i][j] = d[i][j].min(d[i][m] + d[m][j]);
                }
            }
        }
        d.iter().map(|row| *row.iter().max().unwrap()).collect()
    }

    proptest! {
        /// R-CAP-02 on random hex19 layouts: every capital-less territory gets one capital on
        /// a tile of the most preferred cover present with the least eccentricity, keyed with
        /// the treasury it was given, or dissolves exactly when only forests remain.
        #[test]
        fn r_cap_02_relocation_matches_an_exhaustive_search(
            layout in proptest::collection::vec((0u8..3, 0u8..4), 19),
            seed in any::<u32>(),
        ) {
            let board = hex19();
            let mut state = land(&board, seed);
            for (i, &(owner, c)) in layout.iter().enumerate() {
                let tile = state.tile_mut(TileId(i as u32));
                tile.owner = [None, Some(Faction::Red), Some(Faction::Yellow)][owner as usize];
                tile.cover = [Cover::None, Cover::Town, Cover::Field, Cover::Forest][c as usize];
            }
            for part in territories(&state, &board) {
                let mut after = state.clone();
                let treasury = Treasury { gold: 4, wheat: 2 };
                let (founded, events) = relocate(&mut after, &board, &part, treasury, None);
                let best_cover = SITE_PREFERENCE
                    .iter()
                    .copied()
                    .find(|&c| part.tiles.iter().any(|&t| state.tile(t).cover == c));
                let Some(best_cover) = best_cover else {
                    prop_assert_eq!(founded, None);
                    prop_assert!(part.tiles.iter().all(|&t| after.tile(t).owner.is_none()));
                    prop_assert_eq!(events.len(), part.tiles.len());
                    prop_assert!(after.treasuries.is_empty());
                    continue;
                };
                let ecc = brute_eccentricities(&board, &part.tiles);
                let least = part
                    .tiles
                    .iter()
                    .zip(&ecc)
                    .filter(|(t, _)| state.tile(**t).cover == best_cover)
                    .map(|(_, e)| *e)
                    .min()
                    .unwrap();
                let new: Vec<usize> = (0..part.tiles.len())
                    .filter(|&i| after.tile(part.tiles[i]).cover == Cover::Capital)
                    .collect();
                prop_assert_eq!(new.len(), 1, "{:?}", part);
                let site = part.tiles[new[0]];
                prop_assert_eq!(founded, Some(site));
                prop_assert_eq!(state.tile(site).cover, best_cover);
                prop_assert_eq!(ecc[new[0]], least, "{:?} → {}", part, site);
                // One draw exactly when several sites tie, indexing them in id order.
                let tied: Vec<TileId> = part
                    .tiles
                    .iter()
                    .zip(&ecc)
                    .filter(|(t, e)| state.tile(**t).cover == best_cover && **e == least)
                    .map(|(t, _)| *t)
                    .collect();
                let mut rng = state.rng.clone();
                if tied.len() > 1 {
                    let i = (rng.next_f64() * tied.len() as f64) as usize;
                    prop_assert_eq!(site, tied[i], "{:?}", tied);
                }
                prop_assert_eq!(&after.rng, &rng, "{} tied sites", tied.len());
                prop_assert_eq!(after.treasuries.get(&site), Some(&treasury));
                prop_assert_eq!(
                    &events,
                    &vec![
                        Event::CapitalMoved { from: None, to: site },
                        Event::CoverChanged { tile: site, from: best_cover, to: Cover::Capital },
                    ]
                );
                let changed: Vec<TileId> =
                    after.ids().filter(|&i| after.tile(i) != state.tile(i)).collect();
                prop_assert_eq!(changed, vec![site]);
            }
        }

        /// R-CAP-01 on random hex19 layouts around a Yellow capital on the centre: gold is
        /// conserved, the attacker gains exactly the share, every part of the captured
        /// territory ends with exactly one capital or dissolves, and treasuries sit on capitals
        /// only.
        #[test]
        fn r_cap_01_capture_conserves_gold_and_leaves_one_capital_per_part(
            layout in proptest::collection::vec((0u8..2, 0u8..4), 19),
            gold in -20i64..200,
            seed in any::<u32>(),
        ) {
            let board = hex19();
            let mut state = land(&board, seed);
            for (i, &(owner, c)) in layout.iter().enumerate() {
                let tile = state.tile_mut(TileId(i as u32));
                tile.owner = [None, Some(Faction::Yellow)][owner as usize];
                tile.cover = [Cover::None, Cover::Town, Cover::Field, Cover::Forest][c as usize];
            }
            own(&mut state, Faction::Red, &[4]);
            capital(&mut state, 4, 5, 5);
            own(&mut state, Faction::Yellow, &[9]);
            capital(&mut state, 9, gold, 3);
            let total = |s: &GameState| s.treasuries.values().map(|t| t.gold).sum::<i64>();
            let before = state.clone();
            let region = territory_of(&before, &board, TileId(9)).unwrap().tiles;
            capture(&mut state, &board, 9);

            prop_assert_eq!(
                state.treasuries[&TileId(4)].gold,
                5 + capture_share(gold)
            );
            let yellow = territories(&state, &board)
                .into_iter()
                .filter(|t| t.owner == Faction::Yellow && region.contains(&t.tiles[0]))
                .collect::<Vec<_>>();
            for t in &yellow {
                prop_assert_eq!(t.count_cover(&state, Cover::Capital), 1, "{:?}", t);
            }
            if yellow.is_empty() {
                prop_assert_eq!(total(&state), 5 + capture_share(gold));
            } else {
                prop_assert_eq!(total(&state), total(&before), "the first part to keep a capital inherits");
            }
            for &k in state.treasuries.keys() {
                prop_assert_eq!(state.tile(k).cover, Cover::Capital, "treasury on {}", k);
            }
        }
    }
}
