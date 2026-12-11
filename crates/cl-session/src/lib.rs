//! One running match: players, turn flow, undo within a turn, command log and replay.
#![forbid(unsafe_code)]

use cl_ai::{Policy, Profile, policy_for};
use cl_hexsphere::HexSphere;
use cl_level::{Level, LevelError, Victory};
use cl_model::{Faction, WorldSnapshot};
use cl_rules::{Command, Event, GameState, RuleError, Settings, VictoryRule, apply};
use serde::{Deserialize, Serialize};

mod replay;
mod text;

pub use replay::{KEYFRAME_GAP, Replay, STALL_MICROS, Speed};
pub use text::{
    MAX_COMMAND_LINE_BYTES, MAX_COMMANDS, RECORDING_TAG, RecordingError, RecordingErrorKind,
    command_line,
};

/// Most commands an AI faction issues in one turn before the session ends the turn for it, so an
/// AI turn ends whatever the policy does. Every command but `EndTurn` spends gold or a unit's
/// action, so a turn is finite anyway; the cap keeps a very rich faction from stalling the app.
pub const MAX_AI_COMMANDS_PER_TURN: usize = 1000;

/// Who controls a faction.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PlayerKind {
    /// A person at the screen.
    Human,
    /// A computer opponent with this profile.
    Ai(Profile),
}

/// Everything needed to reproduce a match: the level line and every accepted command.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Recording {
    /// Level as a line.
    pub level: String,
    /// Accepted commands with the faction that issued them.
    pub commands: Vec<(Faction, Command)>,
}

/// Why a session could not start or replay.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum SessionError {
    /// The level line is invalid.
    #[error("level: {0}")]
    Level(#[from] LevelError),
    /// A recorded command belongs to a faction whose turn it is not.
    #[error("replay: command {index} is {}'s, but it is {}'s turn", found.name(), expected.name())]
    OutOfTurn {
        /// Position in the recording.
        index: usize,
        /// Faction whose turn it is.
        expected: Faction,
        /// Faction the recording gives the command to.
        found: Faction,
    },
    /// The recording holds more than [`MAX_COMMANDS`] commands, the cap
    /// [`Recording::parse`] applies to text too.
    #[error("replay: the recording holds {len} commands, at most {MAX_COMMANDS}")]
    TooLong {
        /// Commands in the recording.
        len: usize,
    },
    /// A recorded command was refused on replay.
    #[error("replay: command {index} ({command:?}) refused: {error}")]
    Replay {
        /// Position in the recording.
        index: usize,
        /// The command.
        command: Command,
        /// Why the rules refused it.
        error: RuleError,
    },
}

/// A running match.
pub struct Session {
    level: Level,
    sphere: HexSphere,
    state: GameState,
    turn_start: GameState,
    since_turn_start: Vec<Command>,
    log: Vec<(Faction, Command)>,
    policies: Vec<(Faction, Box<dyn Policy>)>,
    /// Changes to the log so far: see [`Session::revision`].
    revision: u64,
}

impl Session {
    /// Starts a match from a level.
    pub fn start(level: Level) -> Result<Session, SessionError> {
        let world = level.to_snapshot()?;
        let sphere = HexSphere::build(level.frequency);
        let settings = Settings {
            factions: level.factions(),
            forest_percent: level.forest_percent,
            victory: match level.victory {
                Victory::Majority { percent, turns } => VictoryRule::Majority { percent, turns },
            },
            ..Settings::default()
        };
        let state = GameState::new(&world, settings, level.seed);
        let policies = level
            .factions()
            .into_iter()
            .filter_map(|f| level.ai_for(f).map(|a| (f, a)))
            .map(|(f, a)| {
                let profile = Profile {
                    hostility: a.hostility,
                    intelligence: a.intelligence,
                };
                (
                    f,
                    policy_for(profile, level.seed.wrapping_add(f.index() as u32)),
                )
            })
            .collect();
        Ok(Session {
            turn_start: state.clone(),
            state,
            level,
            sphere,
            since_turn_start: Vec::new(),
            log: Vec::new(),
            policies,
            revision: 0,
        })
    }

    /// Replays a recording; fails on the first refused command, or before any when it holds more
    /// than [`MAX_COMMANDS`].
    pub fn replay(recording: &Recording) -> Result<Session, SessionError> {
        let level = Level::parse(&recording.level)?;
        let mut session = Session::start(level)?;
        session.apply_recorded(&recording.commands, |_, _| {})?;
        Ok(session)
    }

    /// Applies recorded commands in order, checking each is its faction's turn, and hands
    /// `turn_started` the index of the next command and the state after every `EndTurn`. More
    /// than [`MAX_COMMANDS`] are refused before the first is applied.
    fn apply_recorded(
        &mut self,
        commands: &[(Faction, Command)],
        mut turn_started: impl FnMut(usize, &GameState),
    ) -> Result<(), SessionError> {
        if commands.len() > MAX_COMMANDS {
            return Err(SessionError::TooLong {
                len: commands.len(),
            });
        }
        for (index, &(faction, command)) in commands.iter().enumerate() {
            if self.state.current != faction {
                return Err(SessionError::OutOfTurn {
                    index,
                    expected: self.state.current,
                    found: faction,
                });
            }
            self.apply(command).map_err(|error| SessionError::Replay {
                index,
                command,
                error,
            })?;
            if command == Command::EndTurn {
                turn_started(index + 1, &self.state);
            }
        }
        Ok(())
    }

    /// Puts the match back at the start of a turn: `turn_start` is the state then and `log` every
    /// command before it. What [`Session::undo`] does inside one turn, for any turn.
    ///
    /// `log` and the current log are prefixes of one match, so only the tail where they differ in
    /// length is touched: a step across a turn boundary costs a state copy, not a log copy.
    fn rewind(&mut self, turn_start: GameState, log: &[(Faction, Command)]) {
        let shared = self.log.len().min(log.len());
        debug_assert_eq!(
            self.log[..shared],
            log[..shared],
            "rewinding within the same match"
        );
        self.log.truncate(shared);
        self.log.extend_from_slice(&log[shared..]);
        self.state = turn_start.clone();
        self.turn_start = turn_start;
        self.since_turn_start.clear();
        self.revision += 1;
    }

    /// The level the match runs on.
    pub fn level(&self) -> &Level {
        &self.level
    }

    /// Current rules state.
    pub fn state(&self) -> &GameState {
        &self.state
    }

    /// The board.
    pub fn board(&self) -> &HexSphere {
        &self.sphere
    }

    /// Who controls the faction whose turn it is.
    pub fn current_player(&self) -> PlayerKind {
        self.level
            .ai_for(self.state.current)
            .map_or(PlayerKind::Human, |a| {
                PlayerKind::Ai(Profile {
                    hostility: a.hostility,
                    intelligence: a.intelligence,
                })
            })
    }

    /// Applies a command for the current faction and logs it when accepted.
    pub fn apply(&mut self, command: Command) -> Result<Vec<Event>, RuleError> {
        let faction = self.state.current;
        let events = apply(&mut self.state, &self.sphere, command)?;
        self.log.push((faction, command));
        self.revision += 1;
        if command == Command::EndTurn {
            self.turn_start = self.state.clone();
            self.since_turn_start.clear();
        } else {
            self.since_turn_start.push(command);
        }
        Ok(events)
    }

    /// Undoes the last command of the current turn; `None` when the turn has no commands yet.
    pub fn undo(&mut self) -> Option<Command> {
        let undone = self.since_turn_start.pop()?;
        self.log.pop();
        self.revision += 1;
        self.state = self.turn_start.clone();
        for &cmd in &self.since_turn_start {
            apply(&mut self.state, &self.sphere, cmd).expect("previously accepted commands replay");
        }
        Some(undone)
    }

    /// Whether [`Session::undo`] has a command of the current turn to take back (R-TURN-03).
    pub fn can_undo(&self) -> bool {
        !self.since_turn_start.is_empty()
    }

    /// Lets the current AI faction play its whole turn and returns the events. Returns `None`,
    /// changing nothing, when no AI faction is up: a human's turn, or the match is over.
    ///
    /// The turn always ends: the policy is asked for at most [`MAX_AI_COMMANDS_PER_TURN`]
    /// commands, and if it has not ended the turn by then, or proposes a command the rules
    /// refuse, the session ends the turn for it. Only a command that ends the match leaves the
    /// turn unended, because the rules then accept nothing more.
    pub fn play_ai(&mut self) -> Option<Vec<Event>> {
        if self.state.winner.is_some() {
            return None;
        }
        let faction = self.state.current;
        let idx = self.policies.iter().position(|(f, _)| *f == faction)?;
        let mut events = Vec::new();
        for _ in 0..MAX_AI_COMMANDS_PER_TURN {
            let cmd = self.policies[idx].1.choose(&self.state, &self.sphere);
            match self.apply(cmd) {
                Ok(e) => events.extend(e),
                Err(_) => break,
            }
            if cmd == Command::EndTurn || self.state.winner.is_some() {
                return Some(events);
            }
        }
        events.extend(
            self.apply(Command::EndTurn)
                .expect("ending a turn is legal while the match goes on"),
        );
        Some(events)
    }

    /// What the view reads.
    pub fn snapshot(&self) -> WorldSnapshot {
        self.state
            .snapshot(&self.sphere, self.level.frequency, self.level.seed)
    }

    /// Counts the changes to the match: every accepted command, every undo and every rewind adds
    /// one, and nothing else does. While a session's revision stands still its
    /// [`Session::recording`] is unchanged, so a caller that keeps the match somewhere (the app's
    /// autosave) compares two numbers instead of two recordings. Revisions of different sessions
    /// say nothing about each other.
    pub fn revision(&self) -> u64 {
        self.revision
    }

    /// The match so far.
    pub fn recording(&self) -> Recording {
        Recording {
            level: self.level.to_string(),
            commands: self.log.clone(),
        }
    }
}

#[cfg(test)]
#[allow(clippy::pedantic)]
mod tests {
    use cl_model::TileId;

    use super::*;

    fn tiny() -> Session {
        // Red: capital 0 plus tiles 1-3; Yellow (AI): capital 5 plus 4 and 6. Frequency 2 (42 tiles).
        let level = Level::parse(
            "CL1;n=2;seed=0;players=2;human=R;ai=Y:h0,i0;tiles=0-6L,0-3N,0CR,1-3ER,5CY,4EY,6EY",
        )
        .unwrap();
        Session::start(level).unwrap()
    }

    #[test]
    fn undo_restores_the_previous_state() {
        let mut s = tiny();
        let before = s.state().clone();
        assert!(!s.can_undo());
        s.apply(Command::BuildField { at: TileId(1) }).unwrap();
        assert!(s.can_undo());
        assert_ne!(s.state(), &before);
        assert_eq!(s.undo(), Some(Command::BuildField { at: TileId(1) }));
        assert_eq!(s.state(), &before);
        assert!(!s.can_undo());
        assert_eq!(s.undo(), None);
    }

    #[test]
    fn r_turn_03_nothing_to_undo_once_the_turn_has_ended() {
        let mut s = tiny();
        s.apply(Command::BuildField { at: TileId(1) }).unwrap();
        s.apply(Command::EndTurn).unwrap();
        assert!(!s.can_undo(), "EndTurn closes the turn");
        s.play_ai().unwrap();
        assert!(!s.can_undo(), "the AI's turn is not the human's to undo");
        assert_eq!(s.undo(), None);
    }

    #[test]
    fn replay_reproduces_the_match() {
        let mut s = tiny();
        s.apply(Command::BuildField { at: TileId(1) }).unwrap();
        s.apply(Command::EndTurn).unwrap();
        // The turn is over: its commands can no longer be taken back.
        assert!(!s.can_undo());
        assert_eq!(
            s.current_player(),
            PlayerKind::Ai(Profile {
                hostility: 0,
                intelligence: 0
            })
        );
        s.play_ai().unwrap();
        assert_eq!(s.state().current, Faction::Red);
        let rec = s.recording();
        let json = serde_json::to_string(&rec).unwrap();
        let back: Recording = serde_json::from_str(&json).unwrap();
        let replayed = Session::replay(&back).unwrap();
        assert_eq!(replayed.state(), s.state());
        assert_eq!(replayed.snapshot(), s.snapshot());
    }

    /// Proposes a command the rules always refuse: building on a sea tile.
    struct Broken;

    impl Policy for Broken {
        fn choose(&mut self, _: &GameState, _: &dyn cl_model::Board) -> Command {
            Command::BuildField { at: TileId(41) }
        }
    }

    #[test]
    fn play_ai_returns_none_while_a_human_is_up() {
        let mut s = tiny();
        let before = s.state().clone();
        assert_eq!(s.play_ai(), None);
        assert_eq!(s.state(), &before);
        assert!(s.recording().commands.is_empty());
    }

    #[test]
    fn play_ai_ends_the_turn_when_the_policy_proposes_a_refused_command() {
        let mut s = tiny();
        s.apply(Command::EndTurn).unwrap();
        s.policies[0].1 = Box::new(Broken);
        let events = s.play_ai().unwrap();
        assert!(events.contains(&Event::TurnStarted {
            faction: Faction::Red,
            turn: 1
        }));
        assert_eq!(
            s.recording().commands,
            vec![
                (Faction::Red, Command::EndTurn),
                (Faction::Yellow, Command::EndTurn)
            ]
        );
    }

    #[test]
    fn play_ai_runs_a_tier_1_turn_to_its_end() {
        let level = Level::parse(
            "CL1;n=2;seed=0;players=2;human=R;ai=Y:h50,i1;tiles=0-6L,0-3N,0CR,1-3ER,5CY,4EY,6EY,4p",
        )
        .unwrap();
        let mut s = Session::start(level).unwrap();
        s.apply(Command::EndTurn).unwrap();
        s.play_ai().unwrap();
        assert_eq!(s.state().current, Faction::Red);
        let log = s.recording().commands;
        assert_eq!(log.last(), Some(&(Faction::Yellow, Command::EndTurn)));
        assert!(log[1..].iter().all(|&(f, _)| f == Faction::Yellow));
    }

    #[test]
    fn r_vic_02_a_won_match_cannot_be_undone_and_replays_to_the_same_winner() {
        // Red owns 4 of the 7 land tiles; at 50 % for one turn it wins as it ends its first turn.
        let level = Level::parse(
            "CL1;n=2;seed=0;players=2;human=R;ai=Y:h0,i0;victory=majority:50,1;\
             tiles=0-6L,0-3N,0CR,1-3ER,5CY,4EY,6EY",
        )
        .unwrap();
        let mut s = Session::start(level).unwrap();
        s.apply(Command::BuildField { at: TileId(1) }).unwrap();
        let events = s.apply(Command::EndTurn).unwrap();
        assert_eq!(
            events.last(),
            Some(&Event::Victory {
                faction: Faction::Red
            })
        );
        assert_eq!(s.state().winner, Some(Faction::Red));
        // The winning `EndTurn` closed the turn: nothing is left to undo, and no command or AI
        // turn is accepted afterwards.
        let won = s.state().clone();
        assert_eq!(s.undo(), None);
        assert_eq!(
            s.apply(Command::BuildField { at: TileId(2) }),
            Err(RuleError::GameOver)
        );
        assert_eq!(s.play_ai(), None);
        assert_eq!(s.state(), &won);
        assert_eq!(s.recording().commands.len(), 2);
        let replayed = Session::replay(&s.recording()).unwrap();
        assert_eq!(replayed.state(), &won);
    }

    #[test]
    fn play_ai_does_nothing_once_the_match_is_over() {
        let mut s = tiny();
        s.apply(Command::EndTurn).unwrap();
        // Yellow (AI) is up; a decided match accepts no command, so the AI does not move.
        s.state.winner = Some(Faction::Yellow);
        let before = s.state().clone();
        let log = s.recording().commands.len();
        assert_eq!(s.play_ai(), None);
        assert_eq!(s.state(), &before);
        assert_eq!(s.recording().commands.len(), log);
    }

    #[test]
    fn the_revision_moves_with_every_change_to_the_log_and_only_then() {
        let mut s = tiny();
        assert_eq!(s.revision(), 0);
        s.apply(Command::BuildField { at: TileId(1) }).unwrap();
        assert_eq!(s.revision(), 1);
        // Refused: the field is already built; the log and the revision stay.
        assert!(s.apply(Command::BuildField { at: TileId(1) }).is_err());
        assert_eq!(s.revision(), 1);
        s.undo().unwrap();
        assert_eq!(s.revision(), 2, "an undo changes the recording");
        assert_eq!(s.undo(), None);
        assert_eq!(s.revision(), 2, "nothing to undo changes nothing");
        // The same command again: the recording is what it was at revision 1, under a new number.
        s.apply(Command::BuildField { at: TileId(1) }).unwrap();
        s.apply(Command::EndTurn).unwrap();
        assert_eq!(s.revision(), 4);
        s.play_ai().unwrap();
        assert_eq!(s.revision(), 5, "the AI's `EndTurn`");
        assert_eq!(s.play_ai(), None);
        assert_eq!(s.revision(), 5);
    }
}
