//! Human turn input end to end on a real `Session`: every path a tap, a key or the HUD can take
//! through `Game`, and whole matches against the computer opponent played through the same entry
//! points, headless.

#![allow(clippy::pedantic)]

use std::collections::BTreeSet;

use cl_app::{Action, Game, Order, Refusal, Selection};
use cl_level::Level;
use cl_model::{Cover, Faction, TileId, UnitKind};
use cl_rules::{Command, Event, GameState, reachable, territory_of};
use cl_session::{Recording, Session};
use proptest::prelude::*;

/// Red (human): capital 0 plus tiles 1-3; Yellow (computer, tier 0): capital 5 plus 4 and 6.
/// Frequency 2, 42 tiles.
const TINY: &str =
    "CL1;n=2;seed=0;players=2;human=R;ai=Y:h0,i0;tiles=0-6L,0-3N,0CR,1-3ER,5CY,4EY,6EY";

fn tiny() -> Game {
    Game::start(Level::parse(TINY).unwrap()).unwrap()
}

fn t(id: u32) -> TileId {
    TileId(id)
}

fn state(game: &Game) -> &GameState {
    game.session().state()
}

/// The destinations `cl_rules::reachable` lists for the unit on `from`.
fn reach_of(game: &Game, from: TileId) -> BTreeSet<TileId> {
    reachable(state(game), game.session().board(), from)
        .into_iter()
        .map(|(to, _)| to)
        .collect()
}

#[test]
fn a_tap_selects_a_tile_and_its_territory_and_a_second_tap_clears_it() {
    let mut game = tiny();
    assert_eq!(game.tap(Some(t(1))), Ok(vec![]));
    assert_eq!(
        game.selection(),
        &Selection {
            tile: Some(t(1)),
            unit: None,
            reach: BTreeSet::new(),
        }
    );
    let view = game.view();
    let territory = view.territory.unwrap();
    assert_eq!(territory.owner, Faction::Red);
    assert_eq!(territory.capital, Some(t(0)));
    assert_eq!(territory.tiles, 4);
    assert_eq!(
        territory.treasury,
        state(&game).treasuries.get(&t(0)).copied()
    );
    // The selected tile again clears the selection; so does space.
    game.tap(Some(t(1))).unwrap();
    assert_eq!(game.selection(), &Selection::default());
    game.tap(Some(t(5))).unwrap();
    assert_eq!(game.view().territory.unwrap().owner, Faction::Yellow);
    game.tap(None).unwrap();
    assert_eq!(game.selection(), &Selection::default());
    // Sea, unowned land and ids beyond the board.
    game.tap(Some(t(30))).unwrap();
    assert_eq!(game.selection().tile, Some(t(30)));
    assert_eq!(game.view().territory, None);
    game.tap(Some(t(42))).unwrap();
    assert_eq!(game.selection(), &Selection::default());
}

#[test]
fn r_unit_01_recruit_through_dispatch_and_the_unit_is_selected_with_its_reach() {
    let mut game = tiny();
    game.tap(Some(t(1))).unwrap();
    assert!(
        game.view()
            .actions
            .contains(&Command::RecruitPawn { at: t(1) })
    );
    let events = game.dispatch(Order::Act(Action::Recruit)).unwrap();
    assert!(events.contains(&Event::UnitCreated {
        tile: t(1),
        kind: UnitKind::Pawn
    }));
    // The tile stays selected and now holds a unit of the mover's, which brings its range.
    let sel = game.selection();
    assert_eq!(sel.tile, Some(t(1)));
    assert_eq!(sel.unit, Some(t(1)));
    assert!(!sel.reach.is_empty());
    assert_eq!(sel.reach, reach_of(&game, t(1)));
}

#[test]
fn r_unit_04_a_tap_on_a_reachable_tile_moves_the_selected_unit() {
    let mut game = tiny();
    game.dispatch(Order::Command(Command::RecruitPawn { at: t(1) }))
        .unwrap();
    game.select(None);
    game.tap(Some(t(1))).unwrap();
    let reach = game.selection().reach.clone();
    // Every highlighted tile is a legal move and every legal move is highlighted.
    let legal: BTreeSet<TileId> = game
        .legal()
        .iter()
        .filter_map(|c| match *c {
            Command::MoveUnit { from, to } if from == t(1) => Some(to),
            _ => None,
        })
        .collect();
    assert_eq!(reach, legal);
    // A claim outside the territory: the move takes one of Yellow's empty tiles (every land tile
    // of this level is owned).
    let to = *reach
        .iter()
        .find(|&&to| state(&game).tile(to).owner == Some(Faction::Yellow))
        .expect("the pawn can claim a tile");
    let events = game.tap(Some(to)).unwrap();
    assert!(events.contains(&Event::UnitMoved { from: t(1), to }));
    assert_eq!(state(&game).tile(to).owner, Some(Faction::Red));
    // The selection follows the unit, which has used its move.
    let sel = game.selection();
    assert_eq!((sel.tile, sel.unit), (Some(to), Some(to)));
    assert!(sel.reach.is_empty());
    assert!(game.legal().iter().all(|c| !matches!(
        c,
        Command::MoveUnit { from, .. } if *from == to
    )));
}

#[test]
fn r_unit_04_a_tap_outside_the_range_selects_that_tile_and_moves_nothing() {
    let mut game = tiny();
    game.dispatch(Order::Command(Command::RecruitPawn { at: t(1) }))
        .unwrap();
    let before = state(&game).clone();
    let far = (0..42)
        .map(t)
        .find(|&x| x != t(1) && !game.selection().reach.contains(&x))
        .unwrap();
    assert_eq!(game.tap(Some(far)), Ok(vec![]));
    assert_eq!(state(&game), &before);
    assert_eq!(game.selection().tile, Some(far));
    assert_eq!(game.selection().unit, None);
}

#[test]
fn r_bld_01_and_r_bld_02_build_through_dispatch() {
    let mut game = tiny();
    game.tap(Some(t(2))).unwrap();
    game.dispatch(Order::Act(Action::Field)).unwrap();
    assert_eq!(state(&game).tile(t(2)).cover, Cover::Field);
    game.tap(Some(t(3))).unwrap();
    let events = game.dispatch(Order::Act(Action::Town)).unwrap();
    assert!(events.contains(&Event::CoverChanged {
        tile: t(3),
        from: Cover::None,
        to: Cover::Town
    }));
    assert_eq!(state(&game).tile(t(3)).cover, Cover::Town);
    // Both tiles are built: nothing more to buy on either.
    assert!(
        game.view()
            .actions
            .iter()
            .all(|c| matches!(c, Command::RecruitPawn { .. } | Command::Upgrade { .. }))
    );
}

#[test]
fn r_unit_08_upgrade_through_dispatch_uses_the_move() {
    let mut game = tiny();
    game.tap(Some(t(1))).unwrap();
    game.dispatch(Order::Act(Action::Recruit)).unwrap();
    assert!(game.view().actions.contains(&Command::Upgrade { at: t(1) }));
    game.dispatch(Order::Act(Action::Upgrade)).unwrap();
    let unit = state(&game).tile(t(1)).unit.unwrap();
    assert_eq!(unit.kind, UnitKind::Warrior);
    assert!(
        game.selection().reach.is_empty(),
        "the upgrade used the move"
    );
}

#[test]
fn only_legal_commands_are_applied() {
    let mut game = tiny();
    let before = state(&game).clone();
    let refused = [
        // Yellow's tile, no unit to move, sea, and a tile beyond the board.
        (
            Order::Command(Command::BuildTown { at: t(5) }),
            Refusal::Illegal(Command::BuildTown { at: t(5) }),
        ),
        (
            Order::Command(Command::MoveUnit {
                from: t(1),
                to: t(2),
            }),
            Refusal::Illegal(Command::MoveUnit {
                from: t(1),
                to: t(2),
            }),
        ),
        (
            Order::Command(Command::RecruitPawn { at: t(30) }),
            Refusal::Illegal(Command::RecruitPawn { at: t(30) }),
        ),
        (
            Order::Command(Command::BuildField { at: t(99) }),
            Refusal::Illegal(Command::BuildField { at: t(99) }),
        ),
        (Order::Act(Action::Recruit), Refusal::NothingSelected),
        (Order::Act(Action::Upgrade), Refusal::NothingSelected),
        (Order::Undo, Refusal::NothingToUndo),
    ];
    for (order, refusal) in refused {
        assert_eq!(game.dispatch(order), Err(refusal), "{order:?}");
        assert_eq!(state(&game), &before, "{order:?} changed nothing");
    }
    // A selected tile with no unit has nothing to upgrade.
    game.tap(Some(t(1))).unwrap();
    assert_eq!(
        game.dispatch(Order::Act(Action::Upgrade)),
        Err(Refusal::NothingSelected)
    );
    assert!(game.session().recording().commands.is_empty());
}

#[test]
fn r_turn_03_undo_takes_back_each_command_of_the_turn() {
    let mut game = tiny();
    assert!(!game.view().can_undo);
    let mut states = vec![state(&game).clone()];
    game.tap(Some(t(1))).unwrap();
    game.dispatch(Order::Act(Action::Recruit)).unwrap();
    states.push(state(&game).clone());
    let to = *game.selection().reach.iter().next().unwrap();
    game.tap(Some(to)).unwrap();
    states.push(state(&game).clone());
    game.tap(Some(t(2))).unwrap();
    game.dispatch(Order::Act(Action::Field)).unwrap();
    assert!(game.view().can_undo);
    // Each undo lands on the state before the command it takes back; the selection stays put and
    // is brought up to date (the pawn is back on 1 with its move after the second undo).
    for expected in states.iter().rev() {
        assert_eq!(game.dispatch(Order::Undo), Ok(vec![]));
        assert_eq!(state(&game), expected);
    }
    assert!(!game.view().can_undo);
    assert_eq!(game.dispatch(Order::Undo), Err(Refusal::NothingToUndo));
    game.tap(Some(t(1))).unwrap();
    assert_eq!(game.selection().unit, None, "the recruit was undone too");
}

#[test]
fn r_turn_03_undoing_a_move_selects_the_unit_where_it_went_back_to() {
    let mut game = tiny();
    game.tap(Some(t(1))).unwrap();
    game.dispatch(Order::Act(Action::Recruit)).unwrap();
    let to = *game.selection().reach.iter().next().unwrap();
    game.tap(Some(to)).unwrap();
    assert_eq!(game.selection().tile, Some(to));
    game.dispatch(Order::Undo).unwrap();
    let sel = game.selection();
    assert_eq!((sel.tile, sel.unit), (Some(t(1)), Some(t(1))));
    assert_eq!(sel.reach, reach_of(&game, t(1)), "its move is back");
    // With another tile selected, an undo leaves the selection alone.
    game.tap(Some(to)).unwrap();
    game.tap(Some(t(3))).unwrap();
    game.dispatch(Order::Undo).unwrap();
    assert_eq!(game.selection().tile, Some(t(3)));
}

#[test]
fn r_turn_02_end_turn_hands_over_to_the_opponent_and_back() {
    let mut game = tiny();
    game.tap(Some(t(1))).unwrap();
    game.dispatch(Order::Act(Action::Recruit)).unwrap();
    assert!(game.view().can_end_turn);
    let events = game.dispatch(Order::EndTurn).unwrap();
    assert_eq!(
        events.last(),
        Some(&Event::TurnStarted {
            faction: Faction::Yellow,
            turn: 0
        })
    );
    // The opponent's turn: nothing the human orders is carried out, the selection keeps its tile
    // for the readout but no unit, and nothing is legal for the human.
    assert!(game.ai_to_move() && !game.human_to_move());
    let view = game.view();
    assert!(!view.human && !view.can_end_turn && !view.can_undo);
    assert_eq!(view.faction, Faction::Yellow);
    assert_eq!(game.selection().tile, Some(t(1)));
    assert_eq!(game.selection().unit, None);
    assert!(game.legal().is_empty());
    for order in [
        Order::EndTurn,
        Order::Undo,
        Order::Act(Action::Field),
        Order::Command(Command::EndTurn),
    ] {
        assert_eq!(game.dispatch(order), Err(Refusal::NotYourTurn));
    }
    game.tap(Some(t(1))).unwrap();
    game.tap(Some(t(1))).unwrap();
    assert_eq!(game.selection().unit, None);
    // The opponent plays its whole turn; the human is up again, with the pawn's move back.
    let events = game.step_ai().unwrap();
    assert_eq!(
        events.last(),
        Some(&Event::TurnStarted {
            faction: Faction::Red,
            turn: 1
        })
    );
    assert!(game.human_to_move());
    assert_eq!(game.step_ai(), None, "no opponent is to move");
    assert_eq!(game.selection().unit, Some(t(1)));
    assert_eq!(game.selection().reach, reach_of(&game, t(1)));
    // The last turn's commands are history.
    assert_eq!(game.dispatch(Order::Undo), Err(Refusal::NothingToUndo));
}

#[test]
fn r_turn_02_end_turn_as_a_command_is_the_same_order() {
    let mut a = tiny();
    let mut b = tiny();
    assert_eq!(
        a.dispatch(Order::EndTurn),
        b.dispatch(Order::Command(Command::EndTurn))
    );
    assert_eq!(state(&a), state(&b));
}

/// Plays the human's side of a match through `Game` only: captures first, then claims toward the
/// opponent, warriors to take towns and capitals, pawns on the front and fields to feed them.
/// Every command comes from `Game::legal`.
fn play_turn(game: &mut Game, human: Faction) {
    for _ in 0..200 {
        let s = state(game);
        let board = game.session().board();
        let enemy: Vec<TileId> = s
            .ids()
            .filter(|&id| s.tile(id).owner.is_some_and(|f| f != human))
            .collect();
        let toward = |id: TileId| -> f64 {
            let c = board.tiles[id.index()].center;
            enemy
                .iter()
                .map(|e| {
                    let d = board.tiles[e.index()].center;
                    c[0] * d[0] + c[1] * d[1] + c[2] * d[2]
                })
                .fold(f64::MIN, f64::max)
        };
        let mine = |id: TileId| territory_of(s, board, id);
        let gold = |id: TileId| {
            mine(id)
                .and_then(|t| t.capital)
                .and_then(|c| s.treasuries.get(&c))
                .copied()
                .unwrap_or_default()
        };
        let units =
            |id: TileId, keep: fn(UnitKind) -> bool| mine(id).map_or(0, |t| t.count_units(s, keep));
        let score = |c: &Command| -> Option<f64> {
            match *c {
                Command::MoveUnit { from, to } => {
                    let target = s.tile(to);
                    match target.owner {
                        Some(f) if f != human => {
                            let cover = match target.cover {
                                Cover::Capital => 600.0,
                                Cover::Town => 300.0,
                                _ => 0.0,
                            };
                            Some(2000.0 + cover)
                        }
                        None => Some(1000.0 + toward(to)),
                        Some(_) => {
                            let gain = toward(to) - toward(from);
                            (gain > 1e-9).then_some(100.0 + gain)
                        }
                    }
                }
                Command::Upgrade { at } => {
                    let pawn = s.tile(at).unit.is_some_and(|u| u.kind == UnitKind::Pawn);
                    let warriors = units(at, |k| k != UnitKind::Pawn);
                    (pawn && warriors < 3 && gold(at).gold >= 4).then_some(1500.0)
                }
                Command::RecruitPawn { at } => {
                    let fed = gold(at).wheat > 2 * units(at, |_| true) as i64;
                    (units(at, |_| true) < 6 && fed).then_some(300.0 + toward(at))
                }
                Command::BuildField { at } => {
                    (gold(at).wheat <= 2 * units(at, |_| true) as i64 + 2).then_some(200.0)
                }
                Command::BuildTown { .. } | Command::EndTurn => None,
            }
        };
        let best = game
            .legal()
            .iter()
            .filter_map(|c| score(c).map(|v| (v, *c)))
            .max_by(|a, b| a.0.total_cmp(&b.0));
        let Some((_, command)) = best else { break };
        assert!(game.legal().contains(&command));
        game.dispatch(Order::Command(command))
            .unwrap_or_else(|r| panic!("{command:?} from the legal list refused: {r:?}"));
    }
    game.dispatch(Order::EndTurn).unwrap();
}

/// What a headless match came to.
struct Played {
    game: Game,
    rounds: u32,
}

/// Plays `level` until a faction wins, the human is the only faction left with a capital, or
/// `cap` rounds pass, handing every opponent turn to `Game::step_ai` as the app does.
fn play_match(level: Level, cap: u32) -> Played {
    let mut game = Game::start(level).unwrap();
    let human = state(&game).current;
    while state(&game).winner.is_none()
        && state(&game).living_factions() != [human]
        && state(&game).turn < cap
    {
        if game.human_to_move() {
            play_turn(&mut game, human);
        }
        while game.step_ai().is_some() {}
    }
    let rounds = state(&game).turn;
    Played { game, rounds }
}

#[test]
fn a_whole_campaign_match_is_won_against_the_tier_0_opponent() {
    let first = Level::campaign().into_iter().next().unwrap();
    assert!(
        first
            .level
            .factions()
            .iter()
            .all(|&f| first.level.ai_for(f).is_none_or(|a| a.intelligence <= 1)),
        "the opening level plays against the lowest tier"
    );
    let land = |g: &Game, f| state(g).owned_count(f);
    let start = Game::start(first.level.clone()).unwrap();
    let before = land(&start, Faction::Red);
    let Played { game, rounds } = play_match(first.level, 60);
    let s = state(&game);
    // The match is the human's: by the level's land majority (R-VIC-02) or by taking the
    // opponent's last capital (R-VIC-01), whichever the rules see first.
    assert_eq!(
        s.winner,
        Some(Faction::Red),
        "after {rounds} rounds: Red {} tiles, Yellow {}",
        land(&game, Faction::Red),
        land(&game, Faction::Yellow)
    );
    assert!(land(&game, Faction::Red) > before);
    assert!(rounds < 60, "won before the cap");
    // Once it is won, nothing more is played.
    let mut game = game;
    let view = game.view();
    assert!(!view.human && !view.can_end_turn && !view.can_undo);
    assert_eq!(game.dispatch(Order::EndTurn), Err(Refusal::Over));
    assert_eq!(game.step_ai(), None);
    let s = state(&game);
    // Every command went through the rules and the match replays from its recording.
    let recording: Recording = game.session().recording();
    let replayed = Session::replay(&recording).unwrap();
    assert_eq!(replayed.state(), s);
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(64))]

    /// Taps and orders in any order: nothing outside the legal list is ever applied, a refusal
    /// changes nothing, the range is exactly the selected unit's legal moves, and the recording
    /// replays to the same state.
    #[test]
    fn any_input_applies_only_legal_commands(
        inputs in prop::collection::vec((0u8..8, 0u32..44, 0u32..44), 1..60),
    ) {
        let mut game = tiny();
        for (kind, a, b) in inputs {
            let before = state(&game).clone();
            let legal = game.legal().to_vec();
            let order = match kind {
                0 | 1 => {
                    let tile = (a < 42).then_some(t(a));
                    let result = game.tap(tile);
                    prop_assert!(result.is_ok());
                    continue;
                }
                2 => Order::Command(Command::MoveUnit { from: t(a), to: t(b) }),
                3 => Order::Act(match b % 4 {
                    0 => Action::Recruit,
                    1 => Action::Field,
                    2 => Action::Town,
                    _ => Action::Upgrade,
                }),
                4 => Order::Undo,
                5 => Order::Command(Command::RecruitPawn { at: t(a) }),
                6 => Order::Command(Command::BuildField { at: t(a) }),
                _ => {
                    if a % 8 == 0 {
                        Order::EndTurn
                    } else {
                        game.step_ai();
                        continue;
                    }
                }
            };
            let log = game.session().recording().commands.len();
            match game.dispatch(order) {
                Ok(_) if order == Order::Undo => {
                    prop_assert_eq!(game.session().recording().commands.len(), log - 1);
                }
                Ok(_) => {
                    let (_, applied) = *game.session().recording().commands.last().unwrap();
                    prop_assert!(legal.contains(&applied), "{:?} was not legal", applied);
                }
                Err(_) => prop_assert_eq!(state(&game), &before),
            }
            let sel = game.selection().clone();
            let moves: BTreeSet<TileId> = game
                .legal()
                .iter()
                .filter_map(|c| match *c {
                    Command::MoveUnit { from, to } if Some(from) == sel.unit => Some(to),
                    _ => None,
                })
                .collect();
            prop_assert_eq!(&sel.reach, &moves);
        }
        let replayed = Session::replay(&game.session().recording()).unwrap();
        prop_assert_eq!(replayed.state(), state(&game));
    }
}
