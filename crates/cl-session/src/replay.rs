//! The replay viewer's controller: a [`Recording`] played forward and back, one command at a
//! time or on its own at a chosen speed.
//!
//! Forward is [`Session::apply`]. Back is [`Session::undo`], which rebuilds the state from the
//! start of the turn; when the step back crosses an `EndTurn`, the same rebuild starts from an
//! earlier turn's start instead. The load, which already replays the whole recording to validate
//! it, keeps a turn start at least every [`KEYFRAME_GAP`] commands, so no step or seek replays more
//! than that many commands plus one turn's, and a recording of a thousand empty turns does not keep
//! a thousand copies of the board.

use std::num::NonZeroU64;

use cl_level::Level;
use cl_model::{Faction, WorldSnapshot};
use cl_rules::{Command, GameState};

use crate::{Recording, Session, SessionError};

/// Microseconds in a second, for converting autoplay rates.
const MICROS_PER_SECOND: u64 = 1_000_000;

/// Fewest commands between two kept turn starts. A turn start is kept when at least this many
/// commands came since the last one kept, which bounds both the copies of the state held (one per
/// this many commands) and the commands a rebuild replays (this many plus the turn being rebuilt).
pub const KEYFRAME_GAP: usize = 32;

/// Longest gap between two autoplay ticks that counts in full, in microseconds. A longer gap is a
/// stall, not playback (a hidden browser tab stops drawing frames, a debugger halts the app), and
/// counts as this much: coming back to the tab resumes the replay instead of jumping to its end.
/// No frame of a running app comes near it, so the rate does not depend on the frame rate.
pub const STALL_MICROS: u64 = MICROS_PER_SECOND;

/// How fast autoplay runs, as the time between two commands. Whole microseconds, so the steps due
/// after a stretch of time do not depend on how that stretch was cut into frames.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Speed(NonZeroU64);

impl Speed {
    /// One command every `micros` microseconds.
    pub const fn from_interval_micros(micros: NonZeroU64) -> Speed {
        Speed(micros)
    }

    /// `per_second` commands a second; `None` for zero or when it rounds below a microsecond.
    pub const fn per_second(per_second: u64) -> Option<Speed> {
        if per_second == 0 {
            return None;
        }
        match NonZeroU64::new(MICROS_PER_SECOND / per_second) {
            Some(us) => Some(Speed(us)),
            None => None,
        }
    }

    /// The time between two commands, in microseconds.
    pub const fn interval_micros(self) -> u64 {
        self.0.get()
    }

    /// Commands per second, for a label.
    pub fn commands_per_second(self) -> f64 {
        MICROS_PER_SECOND as f64 / self.0.get() as f64
    }

    /// The rates the viewer offers: half a command a second for following every move, up to eight
    /// for skimming a long match.
    pub const PRESETS: [Speed; 5] = [
        Speed(NonZeroU64::new(2 * MICROS_PER_SECOND).unwrap()),
        Speed(NonZeroU64::new(MICROS_PER_SECOND).unwrap()),
        Speed(NonZeroU64::new(MICROS_PER_SECOND / 2).unwrap()),
        Speed(NonZeroU64::new(MICROS_PER_SECOND / 4).unwrap()),
        Speed(NonZeroU64::new(MICROS_PER_SECOND / 8).unwrap()),
    ];

    /// Two commands a second: a build lands and the next one follows before attention drifts.
    pub const DEFAULT: Speed = Speed::PRESETS[2];
}

impl Default for Speed {
    fn default() -> Self {
        Speed::DEFAULT
    }
}

/// A recording loaded for viewing, positioned between two of its commands.
///
/// The position counts the commands applied: `0` is the level's starting world, `len()` the end
/// of the recording. Every method keeps the session's state equal to replaying the first
/// `position()` commands from the start.
pub struct Replay {
    recording: Recording,
    session: Session,
    /// `(index of a turn's first command, state before it)` for the turns kept as keyframes, in
    /// order: the first is `(0, starting state)`, then each turn start at least [`KEYFRAME_GAP`]
    /// commands after the one kept before it. The last may sit at `len()`, after a final `EndTurn`.
    turn_starts: Vec<(usize, GameState)>,
    /// Full rounds completed at the end of the recording, read off the load's replay.
    turns: u32,
    position: usize,
    playing: bool,
    speed: Speed,
    /// The time of the last autoplay tick; `None` until the first tick after play starts.
    clock: Option<u64>,
    /// Microseconds banked toward the next autoplay step; always below the speed's interval.
    carry: u64,
}

impl Replay {
    /// Loads a recording, positioned at its start and paused. Replays it once to the end on the
    /// way, so a recording that does not replay is refused here, with the first bad command, and
    /// never half-way through viewing. A recording over [`crate::MAX_COMMANDS`] is refused before
    /// any replaying, as [`Recording::parse`] refuses its text.
    pub fn load(recording: Recording) -> Result<Replay, SessionError> {
        let level = Level::parse(&recording.level)?;
        let mut session = Session::start(level)?;
        let mut turn_starts = vec![(0, session.state.clone())];
        session.apply_recorded(&recording.commands, |index, state| {
            let (kept, _) = turn_starts[turn_starts.len() - 1];
            if index - kept >= KEYFRAME_GAP {
                turn_starts.push((index, state.clone()));
            }
        })?;
        let turns = session.state.turn;
        let (_, start) = &turn_starts[0];
        session.rewind(start.clone(), &[]);
        Ok(Replay {
            recording,
            session,
            turn_starts,
            turns,
            position: 0,
            playing: false,
            speed: Speed::DEFAULT,
            clock: None,
            carry: 0,
        })
    }

    /// The recording being viewed.
    pub fn recording(&self) -> &Recording {
        &self.recording
    }

    /// The match as it stands at the current position.
    pub fn session(&self) -> &Session {
        &self.session
    }

    /// What the view draws at the current position.
    pub fn snapshot(&self) -> WorldSnapshot {
        self.session.snapshot()
    }

    /// Rules state at the current position.
    pub fn state(&self) -> &GameState {
        self.session.state()
    }

    /// Commands applied so far.
    pub fn position(&self) -> usize {
        self.position
    }

    /// Commands in the recording.
    pub fn len(&self) -> usize {
        self.recording.commands.len()
    }

    /// Full rounds completed at the end of the recording: the turn [`Self::state`] reads after
    /// every command, known without seeking there.
    pub fn turns(&self) -> u32 {
        self.turns
    }

    /// Whether the recording has no commands at all.
    pub fn is_empty(&self) -> bool {
        self.recording.commands.is_empty()
    }

    /// Whether no command has been applied.
    pub fn at_start(&self) -> bool {
        self.position == 0
    }

    /// Whether every command has been applied.
    pub fn at_end(&self) -> bool {
        self.position == self.len()
    }

    /// The command that led to the current position, with its faction.
    pub fn last(&self) -> Option<(Faction, Command)> {
        self.position
            .checked_sub(1)
            .map(|i| self.recording.commands[i])
    }

    /// The command a step forward applies, with its faction.
    pub fn next(&self) -> Option<(Faction, Command)> {
        self.recording.commands.get(self.position).copied()
    }

    /// Whether autoplay is running.
    pub fn is_playing(&self) -> bool {
        self.playing
    }

    /// The autoplay rate.
    pub fn speed(&self) -> Speed {
        self.speed
    }

    /// Applies the next command and pauses. `false`, changing nothing, at the end.
    pub fn step_forward(&mut self) -> bool {
        if self.at_end() {
            return false;
        }
        self.pause();
        self.advance_to(self.position + 1);
        true
    }

    /// Takes back the last command and pauses. `false`, changing nothing, at the start.
    ///
    /// Within a turn this is [`Session::undo`]. Right after an `EndTurn` there is nothing to undo
    /// in the new turn, so the previous turn is rebuilt the same way, from the kept turn start at
    /// or before it.
    pub fn step_back(&mut self) -> bool {
        if self.at_start() {
            return false;
        }
        self.pause();
        match self.session.undo() {
            Some(undone) => {
                self.position -= 1;
                debug_assert_eq!(
                    Some(undone),
                    self.next().map(|(_, c)| c),
                    "the session's turn log follows the recording"
                );
            }
            None => self.rebuild(self.position - 1),
        }
        true
    }

    /// Moves to `position`, clamped to `0..=len()`. Autoplay keeps running from there unless the
    /// position is the end; the time banked toward the next step is dropped.
    pub fn seek(&mut self, position: usize) {
        self.advance_to(position.min(self.len()));
        self.carry = 0;
        self.clock = None;
        if self.at_end() {
            self.pause();
        }
    }

    /// Starts autoplay. From the end it starts over from the beginning, as a media player does.
    /// An empty recording has nothing to play and stays paused.
    pub fn play(&mut self) {
        if self.is_empty() {
            return;
        }
        if self.at_end() {
            self.advance_to(0);
        }
        self.playing = true;
        self.clock = None;
        self.carry = 0;
    }

    /// Stops autoplay where it is.
    pub fn pause(&mut self) {
        self.playing = false;
        self.clock = None;
        self.carry = 0;
    }

    /// Plays when paused, pauses when playing.
    pub fn toggle(&mut self) {
        if self.playing {
            self.pause();
        } else {
            self.play();
        }
    }

    /// Sets the autoplay rate. The next step is a whole new interval away.
    pub fn set_speed(&mut self, speed: Speed) {
        self.speed = speed;
        self.carry = 0;
    }

    /// Advances autoplay to the time `now`, in microseconds on any clock that does not go back,
    /// and returns how many commands it applied. The first tick after play starts only reads the
    /// clock. Steps fall due every interval of the time since then, however the frames divide it,
    /// so a slow frame applies several commands and a fast one may apply none. A gap longer than
    /// [`STALL_MICROS`] counts as that long, and a clock that goes back as no time passing.
    /// Autoplay stops at the end.
    pub fn tick(&mut self, now: u64) -> usize {
        if !self.playing {
            return 0;
        }
        let Some(last) = self.clock.replace(now) else {
            return 0;
        };
        let interval = self.speed.interval_micros();
        let elapsed = now.saturating_sub(last).min(STALL_MICROS);
        self.carry = self.carry.saturating_add(elapsed);
        let due = self.carry / interval;
        self.carry %= interval;
        let remaining = self.len() - self.position;
        let steps = usize::try_from(due).map_or(remaining, |d| d.min(remaining));
        self.advance_to(self.position + steps);
        if self.at_end() {
            self.pause();
        }
        steps
    }

    /// Moves to `target` (at most `len()`): forward by applying the commands in between when no
    /// kept turn start lies between the two, otherwise by rebuilding from the last one before it.
    fn advance_to(&mut self, target: usize) {
        let (start, _) = self.turn_starts[self.turn_of(target)];
        if target >= self.position && start <= self.position {
            self.apply_until(target);
        } else {
            self.rebuild(target);
        }
    }

    /// The entry of [`Self::turn_starts`] to rebuild `target` from: the latest kept start at or
    /// before it.
    fn turn_of(&self, target: usize) -> usize {
        // The first entry is at 0, so at least one entry is at or before any target.
        self.turn_starts.partition_point(|(i, _)| *i <= target) - 1
    }

    /// Rebuilds the state at `target` from the kept turn start before it, as [`Session::undo`]
    /// does from the start of the turn.
    fn rebuild(&mut self, target: usize) {
        let (start, state) = &self.turn_starts[self.turn_of(target)];
        self.session
            .rewind(state.clone(), &self.recording.commands[..*start]);
        self.position = *start;
        self.apply_until(target);
    }

    /// Applies the recorded commands from the current position up to `target`.
    fn apply_until(&mut self, target: usize) {
        while self.position < target {
            let (_, command) = self.recording.commands[self.position];
            self.session
                .apply(command)
                .expect("a recording that loaded replays every command");
            self.position += 1;
        }
    }
}

#[cfg(test)]
#[allow(clippy::pedantic)]
mod tests {
    use cl_model::TileId;
    use proptest::prelude::*;

    use super::*;

    /// Red: capital 0 plus tiles 1-3; Yellow: capital 5 plus 4 and 6. Frequency 2 (42 tiles).
    const TINY: &str =
        "CL1;n=2;seed=0;players=2;human=R;ai=Y:h0,i0;tiles=0-6L,0-3N,0CR,1-3ER,5CY,4EY,6EY";

    /// Three turns with builds in two of them, so stepping crosses turns in both directions.
    fn match_recording() -> Recording {
        let field = |t| Command::BuildField { at: TileId(t) };
        Recording {
            level: TINY.to_owned(),
            commands: vec![
                (Faction::Red, field(1)),
                (Faction::Red, field(2)),
                (Faction::Red, Command::EndTurn),
                (Faction::Yellow, Command::EndTurn),
                (Faction::Red, Command::BuildTown { at: TileId(3) }),
                (Faction::Red, Command::EndTurn),
                (Faction::Yellow, field(4)),
            ],
        }
    }

    /// The state after the first `n` commands, by a fresh replay: the reference every position is
    /// checked against.
    fn reference(rec: &Recording, n: usize) -> GameState {
        let prefix = Recording {
            level: rec.level.clone(),
            commands: rec.commands[..n].to_vec(),
        };
        Session::replay(&prefix).unwrap().state().clone()
    }

    fn assert_at(replay: &Replay, n: usize) {
        assert_eq!(replay.position(), n);
        assert_eq!(
            replay.state(),
            &reference(replay.recording(), n),
            "state at {n}"
        );
        assert_eq!(
            replay.session().recording().commands,
            replay.recording().commands[..n],
            "session log at {n}"
        );
    }

    fn second() -> u64 {
        MICROS_PER_SECOND
    }

    #[test]
    fn r_stat_02_load_starts_paused_at_the_starting_world() {
        let replay = Replay::load(match_recording()).unwrap();
        assert_at(&replay, 0);
        assert!(!replay.is_playing());
        assert_eq!(replay.len(), 7);
        assert_eq!(replay.last(), None);
        assert_eq!(
            replay.next(),
            Some((Faction::Red, Command::BuildField { at: TileId(1) }))
        );
    }

    #[test]
    fn r_stat_02_stepping_forward_then_back_visits_every_position_exactly() {
        let rec = match_recording();
        let mut replay = Replay::load(rec.clone()).unwrap();
        for n in 1..=rec.commands.len() {
            assert!(replay.step_forward());
            assert_at(&replay, n);
            assert_eq!(replay.last(), Some(rec.commands[n - 1]));
        }
        assert!(replay.at_end());
        assert!(!replay.step_forward(), "nothing past the last command");
        assert_at(&replay, rec.commands.len());
        for n in (0..rec.commands.len()).rev() {
            assert!(replay.step_back());
            assert_at(&replay, n);
        }
        assert!(replay.at_start());
        assert!(!replay.step_back(), "nothing before the first command");
        assert_at(&replay, 0);
    }

    #[test]
    fn r_stat_02_step_back_within_a_turn_is_the_sessions_undo() {
        let mut replay = Replay::load(match_recording()).unwrap();
        replay.seek(2);
        let mut session = Session::replay(&Recording {
            level: TINY.to_owned(),
            commands: match_recording().commands[..2].to_vec(),
        })
        .unwrap();
        session.undo().unwrap();
        replay.step_back();
        assert_eq!(replay.state(), session.state());
    }

    #[test]
    fn r_stat_02_seeking_lands_exactly_and_stepping_continues_from_there() {
        let rec = match_recording();
        let len = rec.commands.len();
        for from in 0..=len {
            for to in 0..=len {
                let mut replay = Replay::load(rec.clone()).unwrap();
                replay.seek(from);
                assert_at(&replay, from);
                replay.seek(to);
                assert_at(&replay, to);
                if replay.step_back() {
                    assert_at(&replay, to - 1);
                    assert!(replay.step_forward());
                }
                assert_at(&replay, to);
                if replay.step_forward() {
                    assert_at(&replay, to + 1);
                }
            }
        }
    }

    #[test]
    fn r_stat_02_seek_past_the_end_clamps() {
        let mut replay = Replay::load(match_recording()).unwrap();
        replay.seek(usize::MAX);
        assert_at(&replay, 7);
    }

    #[test]
    fn r_stat_02_an_empty_recording_has_nowhere_to_go() {
        let mut replay = Replay::load(Recording {
            level: TINY.to_owned(),
            commands: Vec::new(),
        })
        .unwrap();
        assert!(replay.is_empty() && replay.at_start() && replay.at_end());
        assert!(!replay.step_forward());
        assert!(!replay.step_back());
        replay.seek(3);
        replay.play();
        assert!(!replay.is_playing());
        assert_eq!(replay.tick(0), 0);
        assert_eq!(replay.tick(10 * second()), 0);
        assert_at(&replay, 0);
    }

    #[test]
    fn r_stat_02_a_recording_ending_on_end_turn_steps_back_across_it() {
        let mut rec = match_recording();
        rec.commands.truncate(6);
        let mut replay = Replay::load(rec).unwrap();
        replay.seek(6);
        assert!(replay.step_back());
        assert_at(&replay, 5);
        assert!(replay.step_back());
        assert_at(&replay, 4);
    }

    #[test]
    fn r_stat_02_load_rejects_a_recording_that_does_not_replay() {
        let mut rec = match_recording();
        rec.commands[4] = (Faction::Red, Command::BuildTown { at: TileId(40) });
        match Replay::load(rec) {
            Err(SessionError::Replay { index: 4, .. }) => {}
            Err(e) => panic!("wrong error: {e}"),
            Ok(_) => panic!("accepted an illegal command"),
        }
        let mut rec = match_recording();
        rec.commands[3].0 = Faction::Red;
        match Replay::load(rec) {
            Err(SessionError::OutOfTurn {
                index: 3,
                expected: Faction::Yellow,
                found: Faction::Red,
            }) => {}
            Err(e) => panic!("wrong error: {e}"),
            Ok(_) => panic!("accepted a command out of turn"),
        }
        let rec = Recording {
            level: "CL1;n=99".into(),
            commands: Vec::new(),
        };
        assert!(matches!(Replay::load(rec), Err(SessionError::Level(_))));
    }

    #[test]
    fn r_stat_02_load_refuses_more_than_max_commands_before_replaying() {
        let mut rec = match_recording();
        let len = crate::MAX_COMMANDS + 1;
        // Illegal from the first command on: the length is checked before any is applied.
        rec.commands = vec![(Faction::Yellow, Command::EndTurn); len];
        match Replay::load(rec.clone()) {
            Err(e @ SessionError::TooLong { .. }) => {
                assert_eq!(e, SessionError::TooLong { len });
                assert_eq!(
                    e.to_string(),
                    format!("replay: the recording holds {len} commands, at most 200000")
                );
            }
            Err(e) => panic!("wrong error: {e}"),
            Ok(_) => panic!("accepted an over-long recording"),
        }
        assert_eq!(
            Session::replay(&rec).err(),
            Some(SessionError::TooLong { len })
        );
    }

    #[test]
    fn r_stat_02_autoplay_steps_once_per_interval() {
        let mut replay = Replay::load(match_recording()).unwrap();
        replay.set_speed(Speed::per_second(2).unwrap());
        replay.play();
        assert!(replay.is_playing());
        assert_eq!(replay.tick(1_000), 0, "the first tick only reads the clock");
        assert_eq!(replay.tick(1_000 + 499_999), 0);
        assert_eq!(replay.tick(1_000 + 500_000), 1);
        assert_at(&replay, 1);
        assert_eq!(replay.tick(1_000 + 1_700_000), 2, "a slow frame catches up");
        assert_at(&replay, 3);
        replay.pause();
        assert_eq!(replay.tick(100 * second()), 0, "paused");
        assert_at(&replay, 3);
    }

    #[test]
    fn r_stat_02_autoplay_stops_at_the_end_and_play_starts_over() {
        let mut replay = Replay::load(match_recording()).unwrap();
        replay.play();
        replay.tick(0);
        let steps: usize = (1..=10).map(|s| replay.tick(s * second())).sum();
        assert_eq!(steps, 7);
        assert!(replay.at_end() && !replay.is_playing());
        replay.play();
        assert!(replay.is_playing());
        assert_at(&replay, 0);
    }

    #[test]
    fn r_stat_02_a_stall_counts_as_one_second() {
        let mut replay = Replay::load(match_recording()).unwrap();
        replay.set_speed(Speed::per_second(4).unwrap());
        replay.play();
        replay.tick(0);
        assert_eq!(replay.tick(3600 * second()), 4, "an hour in a hidden tab");
        assert!(replay.is_playing());
        assert_at(&replay, 4);
        assert_eq!(
            replay.tick(3600 * second() + 250_000),
            1,
            "and on from there"
        );
    }

    /// `turns` rounds of two factions where every turn is a lone `EndTurn`, then a field: the
    /// shape that would keep one board per command if every turn start were kept.
    fn empty_turns(turns: usize) -> Recording {
        let mut commands = Vec::new();
        for _ in 0..turns {
            commands.push((Faction::Red, Command::EndTurn));
            commands.push((Faction::Yellow, Command::EndTurn));
        }
        commands.push((Faction::Red, Command::BuildField { at: TileId(1) }));
        Recording {
            level: TINY.to_owned(),
            commands,
        }
    }

    #[test]
    fn r_stat_02_turns_is_the_round_at_the_end_wherever_the_replay_stands() {
        for rec in [match_recording(), empty_turns(0), empty_turns(200)] {
            let len = rec.commands.len();
            let mut replay = Replay::load(rec.clone()).unwrap();
            let end = reference(&rec, len).turn;
            assert_eq!(replay.turns(), end, "at the start");
            replay.seek(len);
            assert_eq!(replay.state().turn, end);
            assert_eq!(replay.turns(), end, "at the end");
            replay.seek(len / 2);
            assert_eq!(replay.turns(), end, "half-way");
        }
        assert!(Replay::load(empty_turns(200)).unwrap().turns() > 0);
    }

    #[test]
    fn r_stat_02_turn_starts_are_kept_sparsely() {
        let rec = empty_turns(200);
        let len = rec.commands.len();
        let replay = Replay::load(rec).unwrap();
        assert_eq!(replay.turn_starts.len(), len / KEYFRAME_GAP + 1);
        assert!(
            replay
                .turn_starts
                .windows(2)
                .all(|w| w[1].0 - w[0].0 >= KEYFRAME_GAP)
        );
    }

    #[test]
    fn r_stat_02_long_recordings_step_and_seek_exactly() {
        let rec = empty_turns(50);
        let len = rec.commands.len();
        let mut replay = Replay::load(rec.clone()).unwrap();
        replay.seek(len);
        assert_at(&replay, len);
        for n in (0..len).rev() {
            assert!(replay.step_back());
            assert_eq!(replay.state(), &reference(&rec, n), "state at {n}");
        }
        for to in [len, 1, 64, 63, 33, 32, 31, 0, 97] {
            replay.seek(to);
            assert_at(&replay, to);
        }
    }

    #[test]
    fn r_stat_02_a_clock_going_back_is_no_time() {
        let mut replay = Replay::load(match_recording()).unwrap();
        replay.play();
        replay.tick(10 * second());
        assert_eq!(replay.tick(second()), 0);
        assert_eq!(replay.tick(second() + 499_999), 0);
        assert_eq!(replay.tick(second() + 500_000), 1);
    }

    #[test]
    fn r_stat_02_stepping_pauses_and_seeking_keeps_playing() {
        let mut replay = Replay::load(match_recording()).unwrap();
        replay.play();
        replay.seek(3);
        assert!(replay.is_playing());
        replay.tick(0);
        assert_eq!(replay.tick(499_999), 0, "seeking restarts the interval");
        replay.step_forward();
        assert!(!replay.is_playing());
        replay.toggle();
        assert!(replay.is_playing());
        replay.step_back();
        assert!(!replay.is_playing());
        replay.toggle();
        replay.seek(7);
        assert!(!replay.is_playing(), "seeking to the end stops autoplay");
    }

    #[test]
    fn r_stat_02_speed_presets_run_slow_to_fast() {
        assert!(Speed::PRESETS.windows(2).all(|w| w[0] > w[1]));
        assert_eq!(Speed::PRESETS[0].commands_per_second(), 0.5);
        assert_eq!(Speed::DEFAULT.commands_per_second(), 2.0);
        assert_eq!(Speed::per_second(0), None);
        assert_eq!(Speed::per_second(2_000_000), None);
        assert_eq!(
            Speed::per_second(4),
            Some(Speed::from_interval_micros(
                NonZeroU64::new(250_000).unwrap()
            ))
        );
    }

    proptest! {
        #[test]
        fn r_stat_02_autoplay_does_not_depend_on_the_frame_rate(
            start in 0u64..1_000_000_000,
            frames in prop::collection::vec(0u64..400_000, 0..200),
            preset in 0..Speed::PRESETS.len(),
        ) {
            let speed = Speed::PRESETS[preset];
            let mut replay = Replay::load(match_recording()).unwrap();
            replay.set_speed(speed);
            replay.play();
            replay.tick(start);
            let mut now = start;
            for dt in &frames {
                now += dt;
                replay.tick(now);
            }
            let due = usize::try_from((now - start) / speed.interval_micros()).unwrap();
            let expected = due.min(replay.len());
            prop_assert_eq!(replay.position(), expected);
            prop_assert_eq!(replay.state(), &reference(replay.recording(), expected));
        }

        #[test]
        fn r_stat_02_any_walk_of_steps_and_seeks_stays_exact(
            moves in prop::collection::vec((0u8..3, 0usize..10), 0..40),
        ) {
            let rec = match_recording();
            let mut replay = Replay::load(rec.clone()).unwrap();
            for (kind, to) in moves {
                match kind {
                    0 => { replay.step_forward(); }
                    1 => { replay.step_back(); }
                    _ => replay.seek(to),
                }
                let n = replay.position();
                prop_assert_eq!(replay.state(), &reference(&rec, n));
                prop_assert_eq!(&replay.session().recording().commands[..], &rec.commands[..n]);
            }
        }
    }
}
