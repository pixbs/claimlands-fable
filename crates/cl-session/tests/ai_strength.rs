//! Tier 2 against tier 1 and tier 3 against tier 2 on a fixed campaign level, whole matches
//! replayed without the AI, and the time a tier-2 or tier-3 turn takes on the largest campaign level
//! (`docs/design/ai.md`).
#![allow(clippy::pedantic, clippy::print_stdout)]

use std::time::{Duration, Instant};

use cl_ai::{Greedy, Lookahead, Policy, Profile, RandomLegal};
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
        2 => Box::new(Greedy::new(profile, seed)),
        _ => Box::new(Lookahead::new(profile, seed)),
    }
}

/// What became of the matches of a strength test, seen from the stronger tier's seat.
#[derive(Debug, Default)]
struct Tally {
    wins: u32,
    losses: u32,
    /// Undecided after [`ROUNDS`] rounds, with more land than the other seat, with less, or
    /// with as much.
    ahead: u32,
    behind: u32,
    level: u32,
    /// Rounds each match lasted.
    rounds: Vec<u32>,
}

/// [`MATCHES`] matches of tier `strong` against tier `weak` on `level`, `strong` taking each
/// seat in half of them so that moving first favours neither tier; every match must replay from
/// its recording alone (R-STAT-02).
fn duel(level: &Level, strong: u8, weak: u8) -> Tally {
    let mut tally = Tally::default();
    for m in 0..MATCHES {
        let seat = Faction::ALL[(m % 2) as usize];
        let seeds = (2 * m, 2 * m + 1);
        let mut seats: Vec<Box<dyn Policy>> = vec![tier(weak, seeds.0), tier(weak, seeds.1)];
        seats[seat.index()] = tier(strong, seeds.0);
        let (winner, recording) = play(level, &mut seats);
        let replayed = Session::replay(&recording).unwrap();
        assert_eq!(replayed.recording(), recording, "R-STAT-02");
        assert_eq!(replayed.state().winner, winner, "R-STAT-02");
        let land = |f: Faction| {
            let tiles = &replayed.state().tiles;
            tiles.iter().filter(|t| t.owner == Some(f)).count()
        };
        let other = Faction::ALL[1 - seat.index()];
        match winner {
            Some(f) if f == seat => tally.wins += 1,
            Some(_) => tally.losses += 1,
            None => match land(seat).cmp(&land(other)) {
                std::cmp::Ordering::Greater => tally.ahead += 1,
                std::cmp::Ordering::Less => tally.behind += 1,
                std::cmp::Ordering::Equal => tally.level += 1,
            },
        }
        tally.rounds.push(replayed.state().turn);
    }
    tally
}

#[test]
fn tier_2_beats_tier_1_in_four_matches_of_five_and_every_match_replays() {
    let tally = duel(&campaign("Salt Marsh"), 2, 1);
    println!("tier 2 against tier 1: {tally:?}");
    assert!(
        tally.wins * 5 >= MATCHES * 4,
        "tier 2 won {} of {MATCHES} matches",
        tally.wins
    );
}

#[test]
fn tier_3_beats_tier_2_in_three_matches_of_five_and_every_match_replays() {
    let tally = duel(&campaign("Salt Marsh"), 3, 2);
    println!("tier 3 against tier 2: {tally:?}");
    assert!(
        tally.wins * 5 >= MATCHES * 3,
        "tier 3 won {} of {MATCHES} matches",
        tally.wins
    );
}

/// Plays tier `intelligence` on every seat of the largest campaign level (frequency 8, four
/// factions) at the level's hostility and returns the slowest turn. Timing depends on the
/// machine; the budget it is checked against lives in `docs/design/ai.md`.
fn slowest_turn_on_the_largest_campaign_level(intelligence: u8) -> Duration {
    let level = campaign("Last Stand");
    let mut seats: Vec<Box<dyn Policy>> = (0..4)
        .map(|i| {
            let ai = level.ai_for(Faction::ALL[i]);
            let profile = Profile {
                hostility: ai.map_or(90, |a| a.hostility),
                intelligence,
            };
            cl_ai::policy_for(profile, i as u32)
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
        "tier {intelligence}, {turns} turns, winner {:?}: slowest {slowest:?}, mean {:?}, most \
         commands in a turn {most}",
        session.state().winner,
        total / turns
    );
    slowest
}

/// Reports the slowest tier-2 turn on Last Stand. Run with
/// `cargo test --release -p cl-session --test ai_strength -- --ignored --nocapture`.
#[test]
#[ignore = "measures time; run in release by hand"]
fn tier_2_turn_time_on_the_largest_campaign_level() {
    slowest_turn_on_the_largest_campaign_level(2);
}

/// The slowest tier-3 turn on Last Stand, which the campaign plays at tier 3, must stay within
/// the 200 ms budget of `docs/design/ai.md` in a release build. Run as the tier-2 one.
#[test]
#[ignore = "measures time; run in release by hand"]
fn tier_3_turn_time_on_the_largest_campaign_level() {
    let slowest = slowest_turn_on_the_largest_campaign_level(3);
    if !cfg!(debug_assertions) {
        assert!(
            slowest < Duration::from_millis(200),
            "a tier-3 turn took {slowest:?}"
        );
    }
}
