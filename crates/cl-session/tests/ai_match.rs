//! Whole matches between AI players of tiers 1 to 3 on random levels: every command is legal, every
//! AI turn ends, and a match is a pure function of its level.
#![allow(clippy::pedantic)]

use cl_ai::{Policy, Profile, policy_for};
use cl_hexsphere::HexSphere;
use cl_level::{AiSpec, Level, TileDiff};
use cl_model::{Board, Cover, Faction, TileId, UnitKind};
use cl_rules::Command;
use cl_session::{MAX_AI_COMMANDS_PER_TURN, PlayerKind, Recording, Session};
use proptest::prelude::*;

/// Rounds a match may last before the test stops it.
const ROUNDS: u32 = 20;

/// Profile of the human seat, which the tests also hand to a tier-1 policy.
const RED: Profile = Profile {
    hostility: 50,
    intelligence: 1,
};

/// A generated planet with one capital per faction on a land tile, its free land neighbours as
/// territory and a pawn on the first of them. Red is human; the others are AIs with the given
/// hostilities, of tier `1 + hostility % 3`. `None` when the planet has too little land.
fn level(
    frequency: u8,
    seed: u32,
    players: u8,
    picks: &[usize],
    hostility: &[u8],
) -> Option<Level> {
    let mut level = Level {
        frequency,
        seed,
        players,
        humans: vec![Faction::Red],
        ai: (1..usize::from(players))
            .map(|i| AiSpec {
                faction: Faction::ALL[i],
                hostility: hostility[i],
                intelligence: 1 + (hostility[i] % 3),
            })
            .collect(),
        ..Level::default()
    };
    let world = level.to_snapshot().ok()?;
    let sphere = HexSphere::build(frequency);
    let mut land: Vec<u32> = (0..world.tiles.len() as u32)
        .filter(|&t| world.tiles[t as usize].terrain.is_land())
        .collect();
    let mut owner = vec![None; world.tiles.len()];
    let mut diffs = Vec::new();
    let diff = |at: u32| TileDiff {
        from: at,
        to: at,
        terrain: None,
        cover: None,
        owner: None,
        unit: None,
    };
    for (i, &faction) in Faction::ALL[..usize::from(players)].iter().enumerate() {
        land.retain(|&t| owner[t as usize].is_none());
        if land.is_empty() {
            return None;
        }
        let capital = land[picks[i] % land.len()];
        owner[capital as usize] = Some(faction);
        diffs.push(TileDiff {
            cover: Some(Cover::Capital),
            owner: Some(Some(faction)),
            ..diff(capital)
        });
        let mut pawn = true;
        for &n in sphere.neighbors(TileId(capital)) {
            if world.tiles[n.index()].terrain.is_land() && owner[n.index()].is_none() {
                owner[n.index()] = Some(faction);
                diffs.push(TileDiff {
                    owner: Some(Some(faction)),
                    unit: std::mem::take(&mut pawn).then_some(UnitKind::Pawn),
                    ..diff(n.0)
                });
            }
        }
    }
    level.tiles = diffs;
    Some(level)
}

/// The policy each seat plays with: Red's stands in for the human, the AI seats get what
/// `Session::start` builds for them.
fn policies(level: &Level) -> Vec<Box<dyn Policy>> {
    Faction::ALL
        .iter()
        .map(|&f| {
            let profile = level.ai_for(f).map_or(RED, |a| Profile {
                hostility: a.hostility,
                intelligence: a.intelligence,
            });
            policy_for(profile, level.seed.wrapping_add(f.index() as u32))
        })
        .collect()
}

fn over(session: &Session) -> bool {
    session.state().winner.is_some() || session.state().turn >= ROUNDS
}

/// Plays every seat command by command through `Session::apply`, asserting each is accepted.
fn play_by_hand(level: &Level) -> Recording {
    let mut session = Session::start(level.clone()).unwrap();
    let mut seats = policies(level);
    let mut steps = 0;
    while !over(&session) {
        let faction = session.state().current;
        let cmd = seats[faction.index()].choose(session.state(), session.board());
        if let Err(e) = session.apply(cmd) {
            panic!("{faction:?} chose {cmd:?}, refused: {e}");
        }
        steps += 1;
        assert!(steps < 100_000, "the match does not progress");
    }
    session.recording()
}

/// Plays the AI seats through `Session::play_ai` and Red through `Session::apply`.
fn play_with_play_ai(level: &Level) -> Recording {
    let mut session = Session::start(level.clone()).unwrap();
    let mut red = policies(level).swap_remove(0);
    while !over(&session) {
        let (turn, faction) = (session.state().turn, session.state().current);
        match session.current_player() {
            PlayerKind::Human => {
                let cmd = red.choose(session.state(), session.board());
                session.apply(cmd).unwrap();
            }
            PlayerKind::Ai(_) => {
                let before = session.recording().commands.len();
                session.play_ai().expect("an AI faction is up");
                let issued = session.recording().commands.len() - before;
                assert!((1..=MAX_AI_COMMANDS_PER_TURN + 1).contains(&issued));
                let ended = (session.state().turn, session.state().current) != (turn, faction);
                assert!(
                    ended || session.state().winner.is_some(),
                    "the AI turn of {faction:?} did not end"
                );
            }
        }
    }
    session.recording()
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(32))]

    #[test]
    fn tier_1_matches_are_legal_end_every_turn_and_replay(
        frequency in 2u8..=4,
        seed in 1u32..,
        players in 2u8..=4,
        picks in prop::collection::vec(any::<usize>(), 4),
        hostility in prop::collection::vec(0u8..=100, 4),
    ) {
        let level = level(frequency, seed, players, &picks, &hostility);
        prop_assume!(level.is_some());
        let level = level.unwrap();

        let by_hand = play_by_hand(&level);
        let with_play_ai = play_with_play_ai(&level);
        // `play_ai` ends a turn on its own only when the policy fails it; the hand-driven match
        // would have panicked there, so equal logs mean every AI command was the policy's own.
        prop_assert_eq!(&with_play_ai, &by_hand);
        prop_assert_eq!(&play_with_play_ai(&level), &with_play_ai, "same level, same match");

        let replayed = Session::replay(&with_play_ai).unwrap();
        prop_assert_eq!(replayed.recording(), with_play_ai.clone());
        let mut live = Session::start(level.clone()).unwrap();
        for &(_, cmd) in &with_play_ai.commands {
            live.apply(cmd).unwrap();
        }
        prop_assert_eq!(replayed.state(), live.state());
    }

    #[test]
    fn tier_2_matches_are_legal_end_every_turn_and_replay(
        frequency in 2u8..=4,
        seed in 1u32..,
        players in 2u8..=4,
        picks in prop::collection::vec(any::<usize>(), 4),
        hostility in prop::collection::vec(0u8..=100, 4),
    ) {
        let level = level(frequency, seed, players, &picks, &hostility);
        prop_assume!(level.is_some());
        let mut level = level.unwrap();
        for ai in &mut level.ai {
            ai.intelligence = 2;
        }

        let by_hand = play_by_hand(&level);
        prop_assert_eq!(&play_with_play_ai(&level), &by_hand);
        // R-STAT-02: the recording alone, without any AI, reproduces the match.
        let replayed = Session::replay(&by_hand).unwrap();
        prop_assert_eq!(replayed.recording(), by_hand);
    }
}

#[test]
fn a_session_rebuilt_from_a_recording_plays_on_like_the_original() {
    let level = (1..)
        .find_map(|seed| level(3, seed, 3, &[5, 17, 40, 0], &[30, 60, 90, 0]))
        .unwrap();
    let mut original = Session::start(level.clone()).unwrap();
    let mut red = policies(&level).swap_remove(0);
    let turn = |session: &mut Session, red: &mut Box<dyn Policy>| match session.current_player() {
        _ if session.state().winner.is_some() => {}
        PlayerKind::Human => loop {
            let cmd = red.choose(session.state(), session.board());
            session.apply(cmd).unwrap();
            if cmd == Command::EndTurn {
                break;
            }
        },
        PlayerKind::Ai(_) => {
            session.play_ai().unwrap();
        }
    };
    for _ in 0..9 {
        turn(&mut original, &mut red);
    }
    let mut rebuilt = Session::replay(&original.recording()).unwrap();
    let mut red_rebuilt = policies(&level).swap_remove(0);
    for _ in 0..9 {
        turn(&mut original, &mut red);
        turn(&mut rebuilt, &mut red_rebuilt);
    }
    assert_eq!(rebuilt.recording(), original.recording());
    assert_eq!(rebuilt.state(), original.state());
}
