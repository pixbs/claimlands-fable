//! Tier 2 against tier 1 on a fixed campaign level, whole matches replayed without the AI, and the
//! time a tier-2 turn takes on the largest campaign level (`docs/design/ai.md`).
#![allow(clippy::pedantic, clippy::print_stdout)]

use std::time::{Duration, Instant};

use cl_ai::{Greedy, Policy, Profile, RandomLegal};
use cl_level::Level;
use cl_model::Faction;
use cl_rules::Command;
use cl_session::{Recording, Session};

/// Matches of the strength test.
const MATCHES: u32 = 50;

/// Rounds after which an undecided match counts as not won.
const ROUNDS: u32 = 80;

/// Both seats play at the same hostility, so only the tier differs.
const HOSTILITY: u8 = 50;

fn campaign(title: &str) -> Level {
    Level::campaign()
        .into_iter()
        .find(|c| c.title == title)
        .unwrap_or_else(|| panic!("no campaign level {title}"))
        .level
}

/// One match of `seats` (indexed by faction) on `level`, every command through `Session::apply`;
/// returns the winner, if any within [`ROUNDS`], and the recording.
fn play(level: &Level, seats: &mut [Box<dyn Policy>]) -> (Option<Faction>, Recording) {
    let mut session = Session::start(level.clone()).unwrap();
    while session.state().winner.is_none() && session.state().turn < ROUNDS {
        let faction = session.state().current;
        let cmd = seats[faction.index()].choose(session.state(), session.board());
        if let Err(e) = session.apply(cmd) {
            panic!("{faction:?} chose {cmd:?}, refused: {e}");
        }
    }
    (session.state().winner, session.recording())
}

fn tier(intelligence: u8, seed: u32) -> Box<dyn Policy> {
    let profile = Profile {
        hostility: HOSTILITY,
        intelligence,
    };
    match intelligence {
        1 => Box::new(RandomLegal::new(profile, seed)),
        _ => Box::new(Greedy::new(profile, seed)),
    }
}

#[test]
fn tier_2_beats_tier_1_in_four_matches_of_five_and_every_match_replays() {
    let level = campaign("Salt Marsh");
    let (mut wins, mut losses) = (0, 0);
    let mut rounds = Vec::new();
    for m in 0..MATCHES {
        // Tier 2 takes each seat in half the matches, so moving first favours neither tier.
        let greedy = Faction::ALL[(m % 2) as usize];
        let seeds = (2 * m, 2 * m + 1);
        let mut seats: Vec<Box<dyn Policy>> = vec![tier(1, seeds.0), tier(1, seeds.1)];
        seats[greedy.index()] = tier(2, seeds.0);
        let (winner, recording) = play(&level, &mut seats);
        match winner {
            Some(f) if f == greedy => wins += 1,
            Some(_) => losses += 1,
            None => {}
        }
        let replayed = Session::replay(&recording).unwrap();
        rounds.push(replayed.state().turn);
        assert_eq!(replayed.recording(), recording, "R-STAT-02");
        assert_eq!(replayed.state().winner, winner, "R-STAT-02");
    }
    println!("tier 2 won {wins} and lost {losses} of {MATCHES}; rounds {rounds:?}");
    assert!(
        wins * 5 >= MATCHES * 4,
        "tier 2 won {wins} of {MATCHES} matches"
    );
}

/// Plays tier 2 on every seat of the largest campaign level (frequency 8, four factions) and
/// reports the slowest turn. Timing depends on the machine, so this only reports; the budget it
/// is checked against lives in `docs/design/ai.md`. Run with
/// `cargo test --release -p cl-session --test ai_strength -- --ignored --nocapture`.
#[test]
#[ignore = "measures time; run in release by hand"]
fn tier_2_turn_time_on_the_largest_campaign_level() {
    let level = campaign("Last Stand");
    let mut seats: Vec<Box<dyn Policy>> = (0..4)
        .map(|i| {
            let ai = level.ai_for(Faction::ALL[i]);
            let profile = Profile {
                hostility: ai.map_or(90, |a| a.hostility),
                intelligence: 2,
            };
            Box::new(Greedy::new(profile, i as u32)) as Box<dyn Policy>
        })
        .collect();
    let mut session = Session::start(level).unwrap();
    let (mut slowest, mut total, mut turns, mut most) = (Duration::ZERO, Duration::ZERO, 0, 0);
    while session.state().winner.is_none() && session.state().turn < 40 {
        let faction = session.state().current;
        let start = Instant::now();
        let mut issued = 0;
        loop {
            let cmd = seats[faction.index()].choose(session.state(), session.board());
            session.apply(cmd).unwrap();
            issued += 1;
            if cmd == Command::EndTurn || session.state().winner.is_some() {
                break;
            }
        }
        let took = start.elapsed();
        slowest = slowest.max(took);
        total += took;
        turns += 1;
        most = most.max(issued);
    }
    println!(
        "{turns} turns, winner {:?}: slowest {slowest:?}, mean {:?}, most commands in a turn {most}",
        session.state().winner,
        total / turns
    );
}

/// Rounds of each timed match against tier-1 players: as many as the every-seat measurement, by
/// when territories are large and borders long.
const TIMED_ROUNDS: u32 = 40;

/// Timed matches per hostility: tier 2 takes each of the four seats in four matches, with its
/// own seed each time.
const TIMED_MATCHES: u32 = 16;

/// Plays tier 2 against three tier-1 players on the largest campaign level at hostility 0, 50 and
/// 100, all seats at the same hostility, and reports the slowest tier-2 turn of each. Timing
/// depends on the machine, so this only reports; the budget lives in `docs/design/ai.md`. Run
/// with `cargo test --release -p cl-session --test ai_strength -- --ignored --nocapture`.
#[test]
#[ignore = "measures time; run in release by hand"]
fn tier_2_turn_time_against_tier_1_on_the_largest_campaign_level() {
    let level = campaign("Last Stand");
    for hostility in [0, 50, 100] {
        let mut slowest = Duration::ZERO;
        for m in 0..TIMED_MATCHES {
            let greedy = Faction::ALL[(m % 4) as usize];
            let profile = |intelligence| Profile {
                hostility,
                intelligence,
            };
            let mut seats: Vec<Box<dyn Policy>> = (0..4)
                .map(|i| Box::new(RandomLegal::new(profile(1), 4 * m + i)) as Box<dyn Policy>)
                .collect();
            seats[greedy.index()] = Box::new(Greedy::new(profile(2), m));
            let mut session = Session::start(level.clone()).unwrap();
            while session.state().winner.is_none() && session.state().turn < TIMED_ROUNDS {
                let faction = session.state().current;
                let start = Instant::now();
                loop {
                    let cmd = seats[faction.index()].choose(session.state(), session.board());
                    session.apply(cmd).unwrap();
                    if cmd == Command::EndTurn || session.state().winner.is_some() {
                        break;
                    }
                }
                if faction == greedy {
                    slowest = slowest.max(start.elapsed());
                }
            }
        }
        println!("tier 2 against tier 1 at hostility {hostility}: slowest turn {slowest:?}");
    }
}
