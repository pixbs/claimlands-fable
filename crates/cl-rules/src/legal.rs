//! Legal-command enumeration for the AI tiers (`docs/design/ai.md`) and the availability stars
//! (R-UI-01, R-UI-02), and the price of a purchase for the HUD's buttons.
//!
//! Nothing here restates a rule. Purchases are checked by the same `purchase` function `apply`
//! runs, and moves come from [`reachable`], the search `apply` validates moves with, so the list
//! follows every rule that lands in those two places.

use std::collections::BTreeSet;

use cl_model::{Board, TileId};

use crate::apply::{Request, TerritoryIndex, TerritorySummary, purchase};
use crate::command::{Command, RuleError};
use crate::movement::reachable;
use crate::state::GameState;

/// Every command `apply` accepts from the current faction in this state, each once.
///
/// The order is deterministic: tiles in ascending id; on each tile first the unit's moves
/// (destinations in ascending id), then `Upgrade`, `RecruitPawn`, `BuildField` and `BuildTown`;
/// `EndTurn` last. Empty once the match is over, because `apply` then refuses everything.
///
/// Cost: one territory pass, a constant-time check per tile and purchase, and one bounded search
/// per unit that can still move, `O(tiles × (1 + movable units))`.
pub fn legal_commands(state: &GameState, board: &dyn Board) -> Vec<Command> {
    enumerate(state, board)
        .into_iter()
        .map(|legal| legal.command)
        .collect()
}

/// The gold `command` costs the current faction now: what `apply` takes from the paying
/// treasury for it, whether or not that treasury holds as much (R-BLD-01, R-BLD-02, R-UNIT-01,
/// R-UNIT-08, R-UNIT-09).
///
/// `None` when `command` is not a purchase (a move, `EndTurn`) or fails a check other than its
/// cost: the tile, the unit on it, the territory. The price comes from the same `purchase` check
/// `apply` runs, so a view can show it on a button that is off only because the territory cannot
/// pay. Whether the command is legal is [`legal_commands`]' answer, not this one's: the match
/// being over is not checked here.
pub fn price(state: &GameState, board: &dyn Board, command: Command) -> Option<i64> {
    let (request, at) = Request::of(command)?;
    match purchase(
        state,
        || TerritorySummary::of(state, board, at),
        at,
        request,
    ) {
        Ok(order) => Some(order.cost),
        Err(RuleError::CannotAfford { needed, .. }) => Some(needed),
        Err(_) => None,
    }
}

/// What the availability stars show for the current faction, derived from [`legal_commands`].
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Availability {
    /// R-UI-01: tiles of the units with at least one legal `MoveUnit` or `Upgrade`.
    pub units: BTreeSet<TileId>,
    /// R-UI-02: capitals whose territory has at least one legal `RecruitPawn`, `BuildField` or
    /// `BuildTown`.
    pub capitals: BTreeSet<TileId>,
}

/// The units and capitals of the current faction that can still do something this turn.
pub fn availability(state: &GameState, board: &dyn Board) -> Availability {
    let mut out = Availability::default();
    for legal in enumerate(state, board) {
        match legal.command {
            Command::MoveUnit { from: at, .. } | Command::Upgrade { at } => {
                out.units.insert(at);
            }
            Command::RecruitPawn { .. }
            | Command::BuildField { .. }
            | Command::BuildTown { .. } => {
                out.capitals.extend(legal.payer);
            }
            Command::EndTurn => {}
        }
    }
    out
}

/// A legal command and, for a purchase, the capital that pays for it.
struct Legal {
    command: Command,
    payer: Option<TileId>,
}

fn enumerate(state: &GameState, board: &dyn Board) -> Vec<Legal> {
    if state.winner.is_some() {
        return Vec::new();
    }
    // `purchase` asks only about tiles of the current faction.
    let index = TerritoryIndex::new(state, board, state.current);
    let mut out = Vec::new();
    for at in state.ids() {
        // Empty at once unless a unit of the current faction that has not acted stands here.
        out.extend(
            reachable(state, board, at)
                .into_iter()
                .map(|(to, _)| Legal {
                    command: Command::MoveUnit { from: at, to },
                    payer: None,
                }),
        );
        // `purchase` refuses every tile outside the current faction's territories.
        let Some(territory) = index.get(at) else {
            continue;
        };
        for request in Request::ALL {
            if let Ok(order) = purchase(state, || Some(territory), at, request) {
                out.push(Legal {
                    command: request.command(at),
                    payer: Some(order.capital),
                });
            }
        }
    }
    out.push(Legal {
        command: Command::EndTurn,
        payer: None,
    });
    out
}

#[cfg(test)]
#[allow(clippy::pedantic)]
mod tests {
    use std::collections::BTreeSet;
    use std::time::{Duration, Instant};

    use cl_model::{
        Cover, Faction, GraphBoard, Terrain, TileState, UnitKind, WorldSnapshot,
        world::MAX_FREQUENCY,
    };
    use proptest::prelude::*;

    use super::*;
    use crate::{Event, Settings, Tile, Treasury, Unit, apply};

    /// A `w × w` rhombus of hexagons in axial coordinates, wrapped at both edges: every tile has
    /// six neighbours and there is no rim, as on the sphere. Tile `q + w·r` sits at `(q, r)`.
    fn torus(w: u32) -> GraphBoard {
        assert!(w >= 3, "smaller tori repeat neighbours");
        let id = |q: u32, r: u32| (q % w) + w * (r % w);
        let mut edges = Vec::new();
        for r in 0..w {
            for q in 0..w {
                // Three of the six directions; the other three are the same edges seen from the
                // far tile.
                edges.push((id(q, r), id(q + 1, r)));
                edges.push((id(q, r), id(q, r + 1)));
                edges.push((id(q, r), id(q + 1, r + w - 1)));
            }
        }
        GraphBoard::from_edges((w * w) as usize, &edges)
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

    fn capital(state: &mut GameState, at: u32, gold: i64) {
        state.tile_mut(TileId(at)).cover = Cover::Capital;
        state.tile_mut(TileId(at)).capital_born = Some(0);
        state
            .treasuries
            .insert(TileId(at), Treasury { gold, wheat: 0 });
    }

    fn mv(from: u32, to: u32) -> Command {
        Command::MoveUnit {
            from: TileId(from),
            to: TileId(to),
        }
    }

    fn set(ids: &[u32]) -> BTreeSet<TileId> {
        ids.iter().map(|&i| TileId(i)).collect()
    }

    /// Every command over the board's tiles and a few ids beyond it.
    fn every_command(state: &GameState) -> Vec<Command> {
        let n = state.tiles.len() as u32 + 2;
        let mut all = vec![Command::EndTurn];
        for a in 0..n {
            let at = TileId(a);
            all.extend([
                Command::Upgrade { at },
                Command::RecruitPawn { at },
                Command::BuildField { at },
                Command::BuildTown { at },
            ]);
            all.extend((0..n).map(|b| mv(a, b)));
        }
        all
    }

    fn accepted(state: &GameState, board: &GraphBoard, cmd: Command) -> bool {
        apply(&mut state.clone(), board, cmd).is_ok()
    }

    #[test]
    fn legal_commands_lists_moves_then_purchases_per_tile_and_end_turn_last() {
        // Red: capital 0 with 4 gold, pawn on 1 (tiles 0–2). Yellow: 4–6 with capital 5 and a
        // pawn on 4, which Red cannot command.
        let board = GraphBoard::flower();
        let mut state = land(&board);
        own(&mut state, Faction::Red, &[0, 1, 2]);
        own(&mut state, Faction::Yellow, &[4, 5, 6]);
        capital(&mut state, 0, 4);
        capital(&mut state, 5, 9);
        put(&mut state, 1, UnitKind::Pawn, Faction::Red);
        put(&mut state, 4, UnitKind::Pawn, Faction::Yellow);
        state.tile_mut(TileId(2)).cover = Cover::Field;
        let at = TileId;
        assert_eq!(
            legal_commands(&state, &board),
            vec![
                // Tile 0, the capital: recruit only (2 gold: one unit in the territory).
                Command::RecruitPawn { at: at(0) },
                // Tile 1: moves to the own capital and field and claims of the free tiles 3
                // and 6 (Yellow's 4 holds a pawn, 5 is its capital), then the upgrade (1 gold);
                // no recruit on the pawn, but a field (2) or town (2) may go up under it.
                mv(1, 0),
                mv(1, 2),
                mv(1, 3),
                mv(1, 6),
                Command::Upgrade { at: at(1) },
                Command::BuildField { at: at(1) },
                Command::BuildTown { at: at(1) },
                // Tile 2: a field, so no build; the recruit costs 2.
                Command::RecruitPawn { at: at(2) },
                Command::EndTurn,
            ]
        );
        assert_eq!(
            availability(&state, &board),
            Availability {
                units: set(&[1]),
                capitals: set(&[0]),
            }
        );
    }

    #[test]
    fn legal_commands_include_takes_and_capital_captures() {
        // Red owns 0 with a capital. Yellow owns 1–4: a town on 1, its capital on 2, a pawn on
        // 3 and a warrior on 4. Tiles 5 and 6 are free unowned land.
        let board = GraphBoard::flower();
        let mut state = land(&board);
        own(&mut state, Faction::Red, &[0]);
        own(&mut state, Faction::Yellow, &[1, 2, 3, 4]);
        capital(&mut state, 0, 0);
        capital(&mut state, 2, 0);
        state.tile_mut(TileId(1)).cover = Cover::Town;
        put(&mut state, 3, UnitKind::Pawn, Faction::Yellow);
        put(&mut state, 4, UnitKind::Warrior, Faction::Yellow);
        let moves = |state: &GameState| -> Vec<Command> {
            legal_commands(state, &board)
                .into_iter()
                .filter(|c| matches!(c, Command::MoveUnit { .. }))
                .collect()
        };

        put(&mut state, 0, UnitKind::Pawn, Faction::Red);
        assert_eq!(
            moves(&state),
            vec![mv(0, 5), mv(0, 6)],
            "a pawn takes nothing"
        );

        // R-UNIT-06 and R-CAP-01: a warrior enters the town and the capital and takes the
        // pawn, never the warrior.
        state.tile_mut(TileId(0)).unit.as_mut().unwrap().kind = UnitKind::Warrior;
        assert_eq!(
            moves(&state),
            vec![mv(0, 1), mv(0, 2), mv(0, 3), mv(0, 5), mv(0, 6)]
        );
        // R-UNIT-07: a knight takes any enemy unit.
        state.tile_mut(TileId(0)).unit.as_mut().unwrap().kind = UnitKind::Knight;
        assert_eq!(
            moves(&state),
            vec![mv(0, 1), mv(0, 2), mv(0, 3), mv(0, 4), mv(0, 5), mv(0, 6)]
        );
        for cmd in moves(&state) {
            assert!(accepted(&state, &board, cmd), "{cmd:?}");
        }
    }

    #[test]
    fn legal_commands_build_on_empty_tiles_only_while_affordable() {
        let board = GraphBoard::flower();
        let mut state = land(&board);
        own(&mut state, Faction::Red, &[0, 1]);
        capital(&mut state, 0, 2);
        let at = TileId(1);
        assert_eq!(
            legal_commands(&state, &board),
            vec![
                Command::RecruitPawn { at: TileId(0) },
                Command::RecruitPawn { at },
                Command::BuildField { at },
                Command::BuildTown { at },
                Command::EndTurn,
            ],
            "2 gold: a pawn (1), a field (1) or a town (2)"
        );
        state.treasuries.get_mut(&TileId(0)).unwrap().gold = 1;
        assert!(!legal_commands(&state, &board).contains(&Command::BuildTown { at }));
        state.treasuries.get_mut(&TileId(0)).unwrap().gold = 0;
        assert_eq!(legal_commands(&state, &board), vec![Command::EndTurn]);
    }

    #[test]
    fn legal_commands_is_empty_once_the_match_is_over() {
        let board = GraphBoard::flower();
        let mut state = land(&board);
        own(&mut state, Faction::Red, &[0, 1]);
        capital(&mut state, 0, 9);
        put(&mut state, 1, UnitKind::Pawn, Faction::Red);
        assert!(legal_commands(&state, &board).len() > 1);
        state.winner = Some(Faction::Red);
        assert!(legal_commands(&state, &board).is_empty());
        assert_eq!(availability(&state, &board), Availability::default());
        assert!(
            state
                .snapshot(&board, 2, 0)
                .tiles
                .iter()
                .all(|t| !t.can_build && t.unit.is_none_or(|u| !u.can_act))
        );
    }

    #[test]
    fn legal_commands_end_with_a_victory_won_through_the_list() {
        // R-VIC-01 played from the list: Red's knight takes Yellow's only capital, Red ends the
        // turn and wins; from then on nothing is listed and `apply` refuses every command.
        let board = GraphBoard::flower();
        let mut state = land(&board);
        own(&mut state, Faction::Red, &[0, 1]);
        own(&mut state, Faction::Yellow, &[4]);
        capital(&mut state, 0, 9);
        capital(&mut state, 4, 9);
        put(&mut state, 1, UnitKind::Knight, Faction::Red);
        let capture = mv(1, 4);
        assert!(legal_commands(&state, &board).contains(&capture));
        apply(&mut state, &board, capture).unwrap();
        assert_eq!(state.winner, None, "the check runs at EndTurn");
        assert!(legal_commands(&state, &board).contains(&Command::EndTurn));
        apply(&mut state, &board, Command::EndTurn).unwrap();
        assert_eq!(state.winner, Some(Faction::Red));

        assert!(legal_commands(&state, &board).is_empty());
        assert_eq!(availability(&state, &board), Availability::default());
        for cmd in every_command(&state) {
            assert_eq!(
                apply(&mut state.clone(), &board, cmd),
                Err(RuleError::GameOver),
                "{cmd:?}"
            );
        }
    }

    #[test]
    fn legal_commands_skip_a_territory_without_a_capital() {
        let board = GraphBoard::flower();
        let mut state = land(&board);
        own(&mut state, Faction::Red, &[1, 2]);
        put(&mut state, 1, UnitKind::Pawn, Faction::Red);
        let legal = legal_commands(&state, &board);
        assert!(
            legal
                .iter()
                .all(|c| matches!(c, Command::MoveUnit { .. } | Command::EndTurn)),
            "nobody pays for a purchase: {legal:?}"
        );
        assert_eq!(availability(&state, &board).units, set(&[1]));
    }

    #[test]
    fn r_ui_01_a_unit_shows_the_star_while_it_has_a_legal_move_or_upgrade() {
        // Line 0–1–2–3 with sea beyond: Red owns 0–2, capital on 0 with no gold.
        let board = GraphBoard::from_edges(4, &[(0, 1), (1, 2), (2, 3)]);
        let mut state = land(&board);
        state.tile_mut(TileId(3)).terrain = Terrain::Sea;
        own(&mut state, Faction::Red, &[0, 1, 2]);
        capital(&mut state, 0, 0);
        put(&mut state, 0, UnitKind::Knight, Faction::Red);
        put(&mut state, 1, UnitKind::Warrior, Faction::Red);
        put(&mut state, 2, UnitKind::Pawn, Faction::Red);
        // Every own tile is taken and the only other tile is sea: nobody can move, and with no
        // gold nobody can upgrade, although none has acted yet.
        assert_eq!(legal_commands(&state, &board), vec![Command::EndTurn]);
        assert!(availability(&state, &board).units.is_empty());
        let snap = state.snapshot(&board, 2, 0);
        assert!(snap.tiles[..3].iter().all(|t| !t.unit.unwrap().can_act));

        // The pawn's upgrade costs 1 + 2 veterans = 3 gold, the warrior's 2 + 2 per knight = 4;
        // the knight is at the top rank.
        state.treasuries.get_mut(&TileId(0)).unwrap().gold = 3;
        assert_eq!(availability(&state, &board).units, set(&[2]));
        state.treasuries.get_mut(&TileId(0)).unwrap().gold = 4;
        assert_eq!(availability(&state, &board).units, set(&[1, 2]));

        // A free tile gives everybody a move; an acted unit loses its star.
        state.tile_mut(TileId(1)).unit = None;
        state.treasuries.get_mut(&TileId(0)).unwrap().gold = 0;
        assert_eq!(availability(&state, &board).units, set(&[0, 2]));
        state.tile_mut(TileId(2)).unit.as_mut().unwrap().acted = true;
        let snap = state.snapshot(&board, 2, 0);
        assert!(snap.tiles[0].unit.unwrap().can_act);
        assert!(!snap.tiles[2].unit.unwrap().can_act, "acted");
    }

    #[test]
    fn r_ui_02_a_capital_shows_the_star_while_its_territory_can_recruit_or_build() {
        let board = GraphBoard::flower();
        let mut state = land(&board);
        own(&mut state, Faction::Red, &[0, 1, 2, 3]);
        own(&mut state, Faction::Yellow, &[4, 5, 6]);
        capital(&mut state, 0, 1);
        capital(&mut state, 5, 9);
        assert_eq!(availability(&state, &board).capitals, set(&[0]));
        let snap = state.snapshot(&board, 2, 0);
        assert!(snap.tiles[0].can_build);
        assert!(!snap.tiles[5].can_build, "not Yellow's turn");

        // Units on every red tile: a pawn costs 5 now, and nothing is empty to build on except
        // under the units. Fields on the empty tiles leave only the units' upgrades.
        for t in 0..=3 {
            put(&mut state, t, UnitKind::Knight, Faction::Red);
        }
        for t in 1..=3 {
            state.tile_mut(TileId(t)).cover = Cover::Field;
        }
        state.treasuries.get_mut(&TileId(0)).unwrap().gold = 4;
        assert!(
            availability(&state, &board).capitals.is_empty(),
            "no free tile"
        );
        state.tile_mut(TileId(3)).cover = Cover::None;
        assert_eq!(
            availability(&state, &board).capitals,
            set(&[0]),
            "a town costs 2, a field 1 + 2 fields = 3"
        );
        state.treasuries.get_mut(&TileId(0)).unwrap().gold = 1;
        assert!(availability(&state, &board).capitals.is_empty());

        // The star moves with the turn.
        apply(&mut state, &board, Command::EndTurn).unwrap();
        assert_eq!(availability(&state, &board).capitals, set(&[5]));
    }

    #[test]
    fn r_bld_01_r_bld_02_r_unit_01_08_09_price_is_the_cost_affordable_or_not() {
        // Red: capital 0, a town on 2, a field on 3, a warrior on 1 and a pawn on 2; tile 4 is
        // empty and free. Yellow owns 5 and 6 with its capital on 5.
        let board = GraphBoard::flower();
        let mut state = land(&board);
        own(&mut state, Faction::Red, &[0, 1, 2, 3, 4]);
        own(&mut state, Faction::Yellow, &[5, 6]);
        capital(&mut state, 0, 0);
        capital(&mut state, 5, 9);
        state.tile_mut(TileId(2)).cover = Cover::Town;
        state.tile_mut(TileId(3)).cover = Cover::Field;
        put(&mut state, 1, UnitKind::Warrior, Faction::Red);
        put(&mut state, 2, UnitKind::Pawn, Faction::Red);
        let at = TileId;
        let price = |state: &GameState, cmd| price(state, &board, cmd);
        // No gold at all: every price is still known.
        assert_eq!(price(&state, Command::BuildTown { at: at(4) }), Some(3));
        assert_eq!(price(&state, Command::BuildField { at: at(4) }), Some(2));
        assert_eq!(price(&state, Command::RecruitPawn { at: at(4) }), Some(3));
        assert_eq!(price(&state, Command::Upgrade { at: at(2) }), Some(2));
        assert_eq!(price(&state, Command::Upgrade { at: at(1) }), Some(2));
        assert!(
            legal_commands(&state, &board)
                .iter()
                .all(|c| Request::of(*c).is_none()),
            "nothing is affordable"
        );
        // Checks other than the cost still apply.
        assert_eq!(
            price(&state, Command::BuildTown { at: at(3) }),
            None,
            "a field"
        );
        assert_eq!(
            price(&state, Command::RecruitPawn { at: at(1) }),
            None,
            "a unit"
        );
        assert_eq!(
            price(&state, Command::Upgrade { at: at(4) }),
            None,
            "no unit"
        );
        assert_eq!(
            price(&state, Command::BuildField { at: at(6) }),
            None,
            "Yellow's"
        );
        assert_eq!(
            price(&state, Command::BuildField { at: at(9) }),
            None,
            "no tile"
        );
        assert_eq!(price(&state, Command::EndTurn), None);
        assert_eq!(price(&state, mv(1, 4)), None);
        // With the gold, the price is what `apply` takes.
        state.treasuries.get_mut(&TileId(0)).unwrap().gold = 3;
        let cmd = Command::BuildTown { at: at(4) };
        let events = apply(&mut state, &board, cmd).unwrap();
        assert_eq!(
            events[0],
            Event::TreasuryChanged {
                capital: at(0),
                gold: -3,
                wheat: 0
            }
        );
        assert_eq!(
            price(&state, Command::BuildTown { at: at(4) }),
            None,
            "built"
        );
    }

    #[test]
    fn legal_commands_on_the_largest_board_stay_small_and_fast() {
        // As many tiles as the largest sphere (10n² + 2 at n = 12), half of them red with a
        // non-acted unit on every other red tile and gold for everything.
        let f = u32::from(MAX_FREQUENCY);
        let sphere_tiles = 10 * f * f + 2;
        let w = (1..).find(|w| w * w >= sphere_tiles).unwrap();
        let board = torus(w);
        let n = board.tile_count() as u32;
        let mut state = land(&board);
        let red: Vec<u32> = (0..n / 2).collect();
        own(&mut state, Faction::Red, &red);
        own(&mut state, Faction::Yellow, &(n / 2..n).collect::<Vec<_>>());
        capital(&mut state, 0, 1_000_000);
        capital(&mut state, n - 1, 1_000_000);
        let mut units = 0;
        for &t in red.iter().skip(1).step_by(2) {
            put(&mut state, t, UnitKind::Warrior, Faction::Red);
            units += 1;
        }

        let started = Instant::now();
        let legal = legal_commands(&state, &board);
        let took = started.elapsed();

        // Within five steps a hexagonal grid holds 1 + 3·5·6 = 91 tiles; each unit moves to at
        // most 90 of them; every tile takes at most four purchases.
        let bound = units * 90 + 4 * n as usize + 1;
        assert!(
            legal.len() <= bound,
            "{} commands > {bound} on {n} tiles",
            legal.len()
        );
        assert!(
            legal.len() > units * 6,
            "every warrior has room: {}",
            legal.len()
        );
        // Generous enough for an unoptimised, instrumented build; a quadratic enumeration over
        // tiles × units × tiles would take far longer.
        assert!(
            took < Duration::from_secs(1),
            "{took:?} for {} commands",
            legal.len()
        );
    }

    fn arb_tile() -> impl Strategy<Value = Tile> {
        let faction = || prop_oneof![Just(Faction::Red), Just(Faction::Yellow)];
        let owner = prop::option::weighted(0.75, faction());
        let cover = prop_oneof![
            3 => Just(Cover::None),
            1 => Just(Cover::Field),
            1 => Just(Cover::Forest),
            1 => Just(Cover::Town),
            1 => Just(Cover::Capital)
        ];
        let kind = prop_oneof![
            Just(UnitKind::Pawn),
            Just(UnitKind::Warrior),
            Just(UnitKind::Knight)
        ];
        let unit = prop::option::weighted(0.4, (kind, faction(), prop::bool::weighted(0.2)));
        (prop::bool::weighted(0.9), owner, cover, unit).prop_map(|(is_land, owner, cover, unit)| {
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
        })
    }

    const SIDE: u32 = 5;

    /// A random position on a 5 × 5 torus: tiles, a treasury (or none) on each capital, and
    /// either faction to move.
    fn arb_state() -> impl Strategy<Value = GameState> {
        let n = (SIDE * SIDE) as usize;
        (
            prop::collection::vec(arb_tile(), n),
            prop::collection::vec(prop::option::weighted(0.9, -2i64..12), n),
            any::<bool>(),
        )
            .prop_map(|(tiles, gold, yellow)| {
                let mut state = land(&torus(SIDE));
                state.tiles = tiles;
                state.treasuries = state
                    .ids()
                    .filter(|&id| state.tile(id).cover == Cover::Capital)
                    .filter_map(|id| gold[id.index()].map(|gold| (id, Treasury { gold, wheat: 3 })))
                    .collect();
                if yellow {
                    state.current = Faction::Yellow;
                }
                state
            })
    }

    /// A command with any variant and tile ids from the board and a little beyond it, legal or
    /// not.
    fn arb_probe() -> impl Strategy<Value = Command> {
        let id = || (0..SIDE * SIDE + 3).prop_map(TileId);
        prop_oneof![
            Just(Command::EndTurn),
            (id(), id()).prop_map(|(from, to)| Command::MoveUnit { from, to }),
            id().prop_map(|at| Command::RecruitPawn { at }),
            id().prop_map(|at| Command::Upgrade { at }),
            id().prop_map(|at| Command::BuildTown { at }),
            id().prop_map(|at| Command::BuildField { at }),
        ]
    }

    /// The two halves of the contract on one state, plus the derived availability.
    fn check(
        state: &GameState,
        board: &GraphBoard,
        probes: &[Command],
    ) -> Result<(), TestCaseError> {
        let legal = legal_commands(state, board);
        let listed: BTreeSet<String> = legal.iter().map(|c| format!("{c:?}")).collect();
        prop_assert_eq!(listed.len(), legal.len(), "no command twice: {:?}", legal);
        for &cmd in &legal {
            let mut after = state.clone();
            let result = apply(&mut after, board, cmd);
            prop_assert!(result.is_ok(), "{:?} listed but refused: {:?}", cmd, result);
        }
        for &cmd in probes {
            if accepted(state, board, cmd) {
                prop_assert!(legal.contains(&cmd), "{:?} accepted but not listed", cmd);
            }
        }
        let available = availability(state, board);
        let mut units = BTreeSet::new();
        let mut capitals = BTreeSet::new();
        // `purchase` asks only about tiles of the current faction.
        let index = TerritoryIndex::new(state, board, state.current);
        for &cmd in &legal {
            match cmd {
                Command::MoveUnit { from: at, .. } | Command::Upgrade { at } => {
                    units.insert(at);
                }
                Command::RecruitPawn { at }
                | Command::BuildField { at }
                | Command::BuildTown { at } => {
                    capitals.insert(index.get(at).and_then(|t| t.capital).unwrap());
                }
                Command::EndTurn => {}
            }
        }
        prop_assert_eq!(&available.units, &units);
        prop_assert_eq!(&available.capitals, &capitals);
        for id in &capitals {
            prop_assert_eq!(state.tile(*id).owner, Some(state.current));
        }
        // The snapshot's stars are exactly the availability (R-UI-01, R-UI-02).
        let snap = state.snapshot(board, 2, 0);
        for (id, tile) in state.ids().zip(&snap.tiles) {
            prop_assert_eq!(tile.can_build, available.capitals.contains(&id), "{:?}", id);
            prop_assert_eq!(
                tile.unit.is_some_and(|u| u.can_act),
                available.units.contains(&id),
                "{:?}",
                id
            );
        }
        Ok(())
    }

    proptest! {
        #![proptest_config(ProptestConfig::with_cases(128))]

        /// Every listed command is accepted by `apply`, and every command `apply` accepts from a
        /// random probe is listed.
        #[test]
        fn legal_commands_are_exactly_what_apply_accepts_on_random_probes(
            state in arb_state(),
            probes in prop::collection::vec(arb_probe(), 64),
        ) {
            check(&state, &torus(SIDE), &probes)?;
        }

        /// `price` is the gold `apply` takes for an accepted purchase and the gold it asks for
        /// when it refuses one as unaffordable; `None` for everything else.
        #[test]
        fn price_matches_what_apply_takes_or_asks(
            state in arb_state(),
            probes in prop::collection::vec(arb_probe(), 64),
        ) {
            let board = torus(SIDE);
            for cmd in probes {
                let mut after = state.clone();
                let expected = match apply(&mut after, &board, cmd) {
                    Ok(events) if Request::of(cmd).is_some() => match events[0] {
                        Event::TreasuryChanged { gold, .. } => Some(-gold),
                        other => panic!("a purchase pays first: {other:?}"),
                    },
                    Err(RuleError::CannotAfford { needed, .. }) => Some(needed),
                    Ok(_) | Err(_) => None,
                };
                prop_assert_eq!(price(&state, &board, cmd), expected, "{:?}", cmd);
            }
        }

        /// The same on every command over the board, not only a sample.
        #[test]
        fn legal_commands_are_exactly_what_apply_accepts_over_every_command(state in arb_state()) {
            let probes = every_command(&state);
            check(&state, &torus(SIDE), &probes)?;
        }

        /// Along a game played from the list (picks by random index), at every step and for
        /// both factions.
        #[test]
        fn legal_commands_stay_exact_along_a_played_game(
            state in arb_state(),
            picks in prop::collection::vec(any::<prop::sample::Index>(), 1..40),
            probes in prop::collection::vec(arb_probe(), 32),
        ) {
            let board = torus(SIDE);
            let mut state = state;
            for pick in picks {
                check(&state, &board, &probes)?;
                let legal = legal_commands(&state, &board);
                if legal.is_empty() {
                    break;
                }
                let cmd = *pick.get(&legal);
                apply(&mut state, &board, cmd).unwrap();
            }
            check(&state, &board, &probes)?;
        }
    }
}
