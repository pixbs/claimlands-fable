//! Human turn input end to end on a real `Session`: every path a tap, a key or a game button can
//! take through `Game`, and a whole match against the computer opponent played through the same
//! entry points, headless.

#![allow(clippy::pedantic)]

use std::collections::BTreeSet;

use cl_app::game::{Game, Played};
use cl_level::Level;
use cl_model::{Cover, Faction, TileId, UnitKind};
use cl_rules::{Command, Event, GameState, legal_commands, reachable};
use cl_session::Session;
use cl_ui::GameAction;
use proptest::prelude::*;

/// Red (human): capital 0 plus tiles 1-3; Yellow (computer, tier 0): capital 5 plus 4 and 6.
/// Every land tile is owned. Frequency 2, 42 tiles.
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

/// The commands the faction on turn may give now.
fn legal(game: &Game) -> Vec<Command> {
    legal_commands(state(game), game.session().board())
}

/// Recruits a pawn on `at` through the recruit button.
fn recruit(game: &mut Game, at: u32) {
    game.select(Some(t(at)));
    assert!(matches!(
        game.act(GameAction::Recruit),
        Some(Played::Command(Command::RecruitPawn { .. }, _))
    ));
}

#[test]
fn a_tap_selects_a_tile_and_a_second_tap_on_it_or_on_space_clears_it() {
    let mut game = tiny();
    assert_eq!(game.tap(Some(t(1))), None, "a selection plays nothing");
    assert_eq!(game.selected(), Some(t(1)));
    assert!(game.reach().is_empty(), "no unit there");
    assert_eq!(game.view().tile.unwrap().id, t(1));
    assert_eq!(game.view().treasury.unwrap().owner, Faction::Red);
    game.tap(Some(t(1)));
    assert_eq!(game.selected(), None);
    game.tap(Some(t(5)));
    assert_eq!(game.view().treasury.unwrap().owner, Faction::Yellow);
    game.tap(None);
    assert_eq!(game.selected(), None);
    game.tap(Some(t(42)));
    assert_eq!(game.selected(), None, "nothing beyond the board");
}

#[test]
fn r_unit_01_a_recruited_pawn_is_selected_with_its_range() {
    let mut game = tiny();
    recruit(&mut game, 1);
    assert_eq!(game.selected(), Some(t(1)));
    assert!(!game.reach().is_empty());
    assert_eq!(game.reach(), &reach_of(&game, t(1)));
}

#[test]
fn r_unit_04_a_tap_on_a_reachable_tile_moves_the_selected_unit() {
    let mut game = tiny();
    recruit(&mut game, 1);
    game.tap(None);
    game.tap(Some(t(1)));
    // Every ringed tile is a legal move and every legal move of the unit is ringed.
    let moves: BTreeSet<TileId> = legal(&game)
        .into_iter()
        .filter_map(|c| match c {
            Command::MoveUnit { from, to } if from == t(1) => Some(to),
            _ => None,
        })
        .collect();
    assert_eq!(game.reach(), &moves);
    // A claim of one of Yellow's empty tiles.
    let to = *game
        .reach()
        .iter()
        .find(|&&to| state(&game).tile(to).owner == Some(Faction::Yellow))
        .expect("the pawn can claim a tile");
    let Some(Played::Command(cmd, events)) = game.tap(Some(to)) else {
        panic!("the tap moves the unit");
    };
    assert_eq!(cmd, Command::MoveUnit { from: t(1), to });
    assert!(events.contains(&Event::UnitMoved { from: t(1), to }));
    assert_eq!(state(&game).tile(to).owner, Some(Faction::Red));
    // The selection follows the unit, which has used its move.
    assert_eq!(game.selected(), Some(to));
    assert!(game.reach().is_empty());
}

#[test]
fn r_unit_04_a_tap_outside_the_range_selects_that_tile_and_moves_nothing() {
    let mut game = tiny();
    recruit(&mut game, 1);
    let before = state(&game).clone();
    let far = (0..42)
        .map(t)
        .find(|&x| x != t(1) && !game.reach().contains(&x))
        .unwrap();
    assert_eq!(game.tap(Some(far)), None);
    assert_eq!(state(&game), &before);
    assert_eq!(game.selected(), Some(far));
    assert!(game.reach().is_empty());
}

#[test]
fn r_bld_01_and_r_bld_02_build_through_the_buttons() {
    let mut game = tiny();
    game.tap(Some(t(2)));
    assert!(game.act(GameAction::BuildField).is_some());
    assert_eq!(state(&game).tile(t(2)).cover, Cover::Field);
    game.tap(Some(t(3)));
    let Some(Played::Command(_, events)) = game.act(GameAction::BuildTown) else {
        panic!("the town button builds");
    };
    assert!(events.contains(&Event::CoverChanged {
        tile: t(3),
        from: Cover::None,
        to: Cover::Town
    }));
}

#[test]
fn r_unit_08_upgrade_uses_the_move_and_empties_the_range() {
    let mut game = tiny();
    recruit(&mut game, 1);
    assert!(game.view().slot(GameAction::Upgrade).enabled);
    assert!(game.act(GameAction::Upgrade).is_some());
    assert_eq!(
        state(&game).tile(t(1)).unit.unwrap().kind,
        UnitKind::Warrior
    );
    assert!(game.reach().is_empty(), "the upgrade used the move");
}

#[test]
fn nothing_outside_the_legal_commands_is_applied() {
    let mut game = tiny();
    let before = state(&game).clone();
    // Nothing selected, Yellow's tile, the sea: every purchase is off.
    for tile in [None, Some(t(5)), Some(t(30))] {
        game.select(tile);
        for a in GameAction::PURCHASES {
            assert_eq!(game.act(a), None, "{a:?} on {tile:?}");
        }
    }
    assert_eq!(game.act(GameAction::Undo), None, "nothing to undo");
    // No unit selected: a tap anywhere only selects.
    for x in 0..42 {
        game.select(Some(t(1)));
        assert_eq!(game.tap(Some(t(x))), None);
    }
    assert_eq!(state(&game), &before);
    assert!(game.session().recording().commands.is_empty());
}

#[test]
fn r_turn_03_undo_takes_back_each_command_of_the_turn() {
    let mut game = tiny();
    let mut states = vec![state(&game).clone()];
    recruit(&mut game, 1);
    states.push(state(&game).clone());
    let to = *game.reach().iter().next().unwrap();
    game.tap(Some(to)).unwrap();
    states.push(state(&game).clone());
    game.tap(Some(t(2)));
    game.act(GameAction::BuildField).unwrap();
    for expected in states.iter().rev() {
        assert!(matches!(game.act(GameAction::Undo), Some(Played::Undo(_))));
        assert_eq!(state(&game), expected);
    }
    assert!(!game.view().slot(GameAction::Undo).enabled);
    assert_eq!(game.act(GameAction::Undo), None);
}

#[test]
fn r_turn_03_undoing_a_move_selects_the_unit_where_it_went_back_to() {
    let mut game = tiny();
    recruit(&mut game, 1);
    let to = *game.reach().iter().next().unwrap();
    game.tap(Some(to)).unwrap();
    assert_eq!(game.selected(), Some(to));
    game.act(GameAction::Undo).unwrap();
    assert_eq!(game.selected(), Some(t(1)));
    assert_eq!(game.reach(), &reach_of(&game, t(1)), "its move is back");
    // With another tile selected, an undo leaves the selection alone.
    game.tap(Some(to)).unwrap();
    game.tap(Some(t(3)));
    game.act(GameAction::Undo).unwrap();
    assert_eq!(game.selected(), Some(t(3)));
}

#[test]
fn r_turn_02_end_turn_hands_over_to_the_opponent_and_back() {
    let mut game = tiny();
    recruit(&mut game, 1);
    let Some(Played::Command(_, events)) = game.act(GameAction::EndTurn) else {
        panic!("end turn is on");
    };
    assert_eq!(
        events.last(),
        Some(&Event::TurnStarted {
            faction: Faction::Yellow,
            turn: 0
        })
    );
    // The opponent's turn: no button is on, the pawn has no range, a tap moves nothing.
    assert!(!game.view().human);
    assert!(game.reach().is_empty());
    for a in GameAction::ALL {
        assert_eq!(game.act(a), None, "{a:?}");
    }
    let before = state(&game).clone();
    for x in 0..42 {
        assert_eq!(game.tap(Some(t(x))), None);
    }
    assert_eq!(state(&game), &before);
    // The opponent plays its whole turn; the human is up again with the pawn's move back.
    game.select(Some(t(1)));
    let events = game.advance().unwrap();
    assert_eq!(
        events.last(),
        Some(&Event::TurnStarted {
            faction: Faction::Red,
            turn: 1
        })
    );
    assert!(game.view().human);
    assert_eq!(game.advance(), None, "no opponent is to move");
    assert!(!game.reach().is_empty());
    assert_eq!(game.reach(), &reach_of(&game, t(1)));
    assert!(!game.view().slot(GameAction::Undo).enabled, "a new turn");
}

/// Plays the human's side of a match through `Game` only, taps for moves and buttons for the
/// rest: captures first, then claims toward the opponent, warriors to take towns and capitals,
/// pawns on the front and fields to feed them.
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
        let mine = |id: TileId| cl_rules::territory_of(s, board, id);
        let treasury = |id: TileId| {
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
                        Some(f) if f != human => Some(
                            2000.0
                                + match target.cover {
                                    Cover::Capital => 600.0,
                                    Cover::Town => 300.0,
                                    _ => 0.0,
                                },
                        ),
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
                    (pawn && warriors < 3 && treasury(at).gold >= 4).then_some(1500.0)
                }
                Command::RecruitPawn { at } => {
                    let fed = treasury(at).wheat > 2 * units(at, |_| true) as i64;
                    (units(at, |_| true) < 6 && fed).then_some(300.0 + toward(at))
                }
                Command::BuildField { at } => {
                    (treasury(at).wheat <= 2 * units(at, |_| true) as i64 + 2).then_some(200.0)
                }
                Command::BuildTown { .. } | Command::EndTurn => None,
            }
        };
        let best = legal(game)
            .into_iter()
            .filter_map(|c| score(&c).map(|v| (v, c)))
            .max_by(|a, b| a.0.total_cmp(&b.0));
        let Some((_, command)) = best else { break };
        let (at, button) = match command {
            Command::MoveUnit { from, to } => {
                game.select(Some(from));
                let played = game.tap(Some(to));
                assert!(
                    matches!(played, Some(Played::Command(c, _)) if c == command),
                    "{command:?} by tap: {played:?}"
                );
                continue;
            }
            Command::Upgrade { at } => (at, GameAction::Upgrade),
            Command::RecruitPawn { at } => (at, GameAction::Recruit),
            Command::BuildField { at } => (at, GameAction::BuildField),
            Command::BuildTown { .. } | Command::EndTurn => unreachable!("never scored"),
        };
        game.select(Some(at));
        let played = game.act(button);
        assert!(
            matches!(played, Some(Played::Command(c, _)) if c == command),
            "{command:?} by {button:?}: {played:?}"
        );
    }
    assert!(game.act(GameAction::EndTurn).is_some());
}

#[test]
fn a_whole_campaign_match_is_won_against_the_tier_0_opponent() {
    // The first campaign level, which the menu lists first.
    let level = Level::campaign()
        .into_iter()
        .next()
        .expect("the campaign has levels")
        .level;
    assert!(
        level
            .factions()
            .iter()
            .all(|&f| level.ai_for(f).is_none_or(|a| a.intelligence <= 1)),
        "the opening level plays against the lowest tier"
    );
    let mut game = Game::start(level).unwrap();
    let human = state(&game).current;
    let before = state(&game).owned_count(human);
    while state(&game).winner.is_none() && state(&game).turn < 60 {
        if game.view().human {
            play_turn(&mut game, human);
        }
        while game.advance().is_some() {}
    }
    let s = state(&game);
    assert_eq!(
        s.winner,
        Some(human),
        "after {} rounds: Red {} tiles, Yellow {}",
        s.turn,
        s.owned_count(Faction::Red),
        s.owned_count(Faction::Yellow)
    );
    assert!(s.owned_count(human) > before);
    // Once it is won, nothing more is played.
    for a in GameAction::ALL {
        assert_eq!(game.act(a), None, "{a:?}");
    }
    assert_eq!(game.advance(), None);
    // Every command went through the rules and the match replays from its recording.
    let replayed = Session::replay(&game.session().recording()).unwrap();
    assert_eq!(replayed.state(), state(&game));
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(64))]

    /// Taps, buttons and opponent turns in any order: every command applied for the human was
    /// legal when it was applied, a tap or press that plays nothing changes nothing, the range is
    /// exactly the selected unit's legal moves, and the recording replays to the same state.
    #[test]
    fn any_input_applies_only_legal_commands(
        inputs in prop::collection::vec((0u8..4, 0u32..44, 0usize..6), 1..80),
    ) {
        let mut game = tiny();
        for (kind, tile, button) in inputs {
            let before = state(&game).clone();
            let legal_before = if game.view().human { legal(&game) } else { Vec::new() };
            let played = match kind {
                0 | 1 => game.tap((tile < 42).then_some(t(tile))),
                2 => game.act(GameAction::ALL[button]),
                _ => {
                    game.advance();
                    continue;
                }
            };
            match played {
                Some(Played::Command(cmd, _)) => {
                    prop_assert!(legal_before.contains(&cmd), "{:?} was not legal", cmd);
                }
                Some(Played::Undo(_)) => {}
                None => prop_assert_eq!(state(&game), &before),
            }
            let moves: BTreeSet<TileId> = if game.view().human {
                legal(&game)
                    .into_iter()
                    .filter_map(|c| match c {
                        Command::MoveUnit { from, to } if Some(from) == game.selected() => {
                            Some(to)
                        }
                        _ => None,
                    })
                    .collect()
            } else {
                BTreeSet::new()
            };
            prop_assert_eq!(game.reach(), &moves);
        }
        let replayed = Session::replay(&game.session().recording()).unwrap();
        prop_assert_eq!(replayed.state(), state(&game));
    }
}

#[test]
fn r_ui_01_a_moved_unit_is_no_longer_ready() {
    let mut game = tiny();
    recruit(&mut game, 1);
    assert!(game.view().tile.unwrap().unit.unwrap().ready);
    let to = *game.reach().iter().next().unwrap();
    game.tap(Some(to)).unwrap();
    let unit = game.view().tile.unwrap().unit.unwrap();
    assert!(!unit.ready, "it moved: no move or upgrade left");
}
