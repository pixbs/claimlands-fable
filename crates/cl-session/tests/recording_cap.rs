//! A recording at the cap replays fast enough natively that one cap serves the autosave and the
//! paste (#140). Building and replaying 200 000 commands takes about ten seconds in release and
//! far longer in a debug build, so the test is ignored by default; run it in release:
//!
//! ```text
//! cargo test --release -p cl-session --test recording_cap -- --ignored --nocapture
//! ```
//!
//! Measured on a four-core container: 2 772 133 bytes of text (13.9 a command), parsed in 15 ms,
//! `Session::replay` in 0.70 s and `Replay::load` in 0.78 s.
#![allow(clippy::pedantic, clippy::print_stdout)]

use std::time::{Duration, Instant};

use cl_level::Level;
use cl_rules::{Command, legal_commands};
use cl_session::{MAX_COMMANDS, Recording, Replay, Session};

/// What "under a second" is held to, on a release build.
const REPLAY_BUDGET: Duration = Duration::from_millis(1000);

/// Commands each faction issues per turn before ending it, about what the tier-1 opponent makes
/// (a 200-round four-faction match holds up to 13 362 commands, 16.7 per faction-turn).
const MOVES_PER_TURN: usize = 16;

/// Step through the legal-command list: a prime, so successive picks spread over the list.
const PICK_STRIDE: usize = 7919;

/// A legal recording of exactly [`MAX_COMMANDS`] commands on the first four-faction campaign
/// level, shaped like a real match: every faction makes up to [`MOVES_PER_TURN`] legal moves,
/// purchases and upgrades a turn, picked deterministically from [`cl_rules::legal_commands`],
/// then ends its turn.
fn recording_at_the_cap() -> Recording {
    let level = Level::campaign()
        .into_iter()
        .find(|c| c.level.players == 4)
        .expect("a four-faction campaign level")
        .level;
    let mut session = Session::start(level).unwrap();
    let (mut len, mut picks) = (0, 0usize);
    while len < MAX_COMMANDS {
        assert!(
            session.state().winner.is_none(),
            "the match ended after {len} commands"
        );
        for _ in 0..MOVES_PER_TURN.min(MAX_COMMANDS - len - 1) {
            let legal: Vec<Command> = legal_commands(session.state(), session.board())
                .into_iter()
                .filter(|&c| c != Command::EndTurn)
                .collect();
            if legal.is_empty() {
                break;
            }
            picks += 1;
            session
                .apply(legal[picks * PICK_STRIDE % legal.len()])
                .unwrap();
            len += 1;
        }
        session.apply(Command::EndTurn).unwrap();
        len += 1;
    }
    let recording = session.recording();
    assert_eq!(recording.commands.len(), MAX_COMMANDS);
    recording
}

#[test]
#[ignore = "builds and replays 200 000 commands; run in release, see the module doc"]
fn r_stat_02_a_recording_at_the_cap_replays_under_a_second() {
    let recording = recording_at_the_cap();
    let text = recording.to_string();
    println!(
        "{} commands, {} bytes of text ({:.1} bytes a command)",
        recording.commands.len(),
        text.len(),
        text.len() as f64 / recording.commands.len() as f64
    );

    let start = Instant::now();
    let parsed = Recording::parse(&text).unwrap();
    println!("Recording::parse: {:?}", start.elapsed());
    assert_eq!(parsed, recording);

    let start = Instant::now();
    let session = Session::replay(&parsed).unwrap();
    let replay_time = start.elapsed();
    println!("Session::replay: {replay_time:?}");
    assert_eq!(session.recording(), recording);

    let start = Instant::now();
    let replay = Replay::load(parsed).unwrap();
    let load_time = start.elapsed();
    println!("Replay::load: {load_time:?}");
    assert_eq!(replay.len(), MAX_COMMANDS);

    assert!(
        replay_time < REPLAY_BUDGET,
        "Session::replay took {replay_time:?}"
    );
    assert!(load_time < REPLAY_BUDGET, "Replay::load took {load_time:?}");
}
