//! The text form of a [`Recording`]: what the replay viewer copies to and pastes from the
//! clipboard. The grammar is in `docs/design/level-format.md` under "Recording text".

use std::fmt;

use cl_level::{Level, LevelError};
use cl_model::{Faction, TileId};
use cl_rules::Command;

use crate::Recording;

/// First line of every recording text. The digit versions the command syntax on its own, as `CL1`
/// versions the level line inside it.
pub const RECORDING_TAG: &str = "CLR1";

/// Most commands a recording may hold. One cap for every path that reads a recording back:
/// [`Recording::parse`] (the replay viewer's paste, and the autosave when CONTINUE resumes it),
/// [`crate::Session::replay`] and [`crate::Replay::load`]. A recording the game saved is therefore
/// always one a person can paste back, and the reverse (decision on #140).
///
/// Measured with the tier-1 opponent, a 200-round match on the four-faction campaign maps holds
/// 11 895 to 13 362 commands, 166 to 189 KB of text: about 14 bytes a command. The cap is about
/// fifteen times the longest of those, near round 3 000 of such a match, so only a pathological
/// match reaches it. A match-shaped recording at the cap is 2 772 133 bytes of ASCII text, about
/// 2.8 M characters. That fits the web build's 5 MB `localStorage` quota in browsers that count
/// it in characters (Chrome, Firefox), but not in WebKit (Safari, and so every iOS browser), which
/// counts UTF-16 bytes, about 2.5 M characters: there the autosave stops fitting near 180 000
/// commands, and reporting the refused write is the autosave's job (#139). A native release build
/// replays a recording at the cap in under a second (about 0.7 s on a four-core container;
/// `tests/recording_cap.rs`, an ignored test). The cap still bounds what a pasted page of noise
/// that happens to parse can make the viewer replay and keep.
pub const MAX_COMMANDS: usize = 200_000;

/// Longest line one command takes in recording text, line end included: a move between the two
/// largest tile ids the grammar admits, `R move 4294967295 4294967295`, plus the two-byte `\r\n`
/// a clipboard may put in place of `\n`. Every other command line is shorter. Bounds the bytes of
/// a recording that holds [`MAX_COMMANDS`] commands.
pub const MAX_COMMAND_LINE_BYTES: usize = "R move 4294967295 4294967295\r\n".len();

/// Longest stretch of a rejected token an error message quotes; a pasted page of noise should not
/// turn into a page of error.
const QUOTE_CHARS: usize = 24;

/// Why a text is not a recording. Lines count from 1, blank lines included, so the number matches
/// what an editor shows.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("line {line}: {kind}")]
pub struct RecordingError {
    /// Line of the text the problem is on.
    pub line: usize,
    /// What is wrong there.
    pub kind: RecordingErrorKind,
}

/// What is wrong with one line of a recording text.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum RecordingErrorKind {
    /// Nothing but whitespace.
    #[error("the text is empty")]
    Empty,
    /// The first line is not [`RECORDING_TAG`].
    #[error("a recording starts with {RECORDING_TAG}, found {0:?}")]
    Tag(String),
    /// The tag is not followed by a level line.
    #[error("the level line is missing")]
    MissingLevel,
    /// The level line does not parse.
    #[error("level: {0}")]
    Level(LevelError),
    /// A command line does not start with a faction letter.
    #[error("expected a faction letter (R, Y, G or B), found {0:?}")]
    Faction(String),
    /// A faction letter with nothing after it.
    #[error("the command is missing")]
    MissingCommand,
    /// The command word is not one of the known verbs.
    #[error("unknown command {0:?}; expected end, field, town, recruit, upgrade or move")]
    Verb(String),
    /// The command has the wrong number of tile ids.
    #[error("{verb} takes {expected} tile id(s), found {found}")]
    Arity {
        /// Command word.
        verb: &'static str,
        /// Tile ids it takes.
        expected: usize,
        /// Tile ids on the line.
        found: usize,
    },
    /// A tile id is not a decimal number that fits a tile id.
    #[error("{0:?} is not a tile id")]
    Tile(String),
    /// More commands than [`MAX_COMMANDS`]; the line is the first one past the limit.
    #[error("a recording holds at most {MAX_COMMANDS} commands")]
    TooLong,
}

/// `token`, cut to [`QUOTE_CHARS`] characters with an ellipsis when longer.
fn quote(token: &str) -> String {
    match token.char_indices().nth(QUOTE_CHARS) {
        Some((cut, _)) => format!("{}…", &token[..cut]),
        None => token.to_owned(),
    }
}

/// The command words, in the order [`fmt_command`] writes them.
fn verb(command: &Command) -> &'static str {
    match command {
        Command::EndTurn => "end",
        Command::BuildField { .. } => "field",
        Command::BuildTown { .. } => "town",
        Command::RecruitPawn { .. } => "recruit",
        Command::Upgrade { .. } => "upgrade",
        Command::MoveUnit { .. } => "move",
    }
}

/// One recorded command as its line, without the newline: `R field 12`, `Y move 3 4`, `B end`.
pub fn command_line(faction: Faction, command: &Command) -> String {
    let head = format!("{} {}", faction.letter(), verb(command));
    match *command {
        Command::EndTurn => head,
        Command::BuildField { at }
        | Command::BuildTown { at }
        | Command::RecruitPawn { at }
        | Command::Upgrade { at } => format!("{head} {}", at.0),
        Command::MoveUnit { from, to } => format!("{head} {} {}", from.0, to.0),
    }
}

/// A tile id: decimal digits only (no sign, no spaces) that fit a `u32`.
fn tile(token: &str) -> Result<TileId, RecordingErrorKind> {
    if token.is_empty() || !token.bytes().all(|b| b.is_ascii_digit()) {
        return Err(RecordingErrorKind::Tile(quote(token)));
    }
    token
        .parse()
        .map(TileId)
        .map_err(|_| RecordingErrorKind::Tile(quote(token)))
}

/// One command line, already known not to be blank.
fn parse_command(line: &str) -> Result<(Faction, Command), RecordingErrorKind> {
    let mut words = line.split_whitespace();
    let letter = words.next().unwrap_or_default();
    let mut chars = letter.chars();
    let faction = match (chars.next(), chars.next()) {
        (Some(c), None) => Faction::from_letter(c),
        _ => None,
    }
    .ok_or_else(|| RecordingErrorKind::Faction(quote(letter)))?;
    let word = words.next().ok_or(RecordingErrorKind::MissingCommand)?;
    let args: Vec<&str> = words.collect();
    let (verb, expected): (&'static str, usize) = match word {
        "end" => ("end", 0),
        "field" => ("field", 1),
        "town" => ("town", 1),
        "recruit" => ("recruit", 1),
        "upgrade" => ("upgrade", 1),
        "move" => ("move", 2),
        other => return Err(RecordingErrorKind::Verb(quote(other))),
    };
    if args.len() != expected {
        return Err(RecordingErrorKind::Arity {
            verb,
            expected,
            found: args.len(),
        });
    }
    let ids = args
        .iter()
        .map(|a| tile(a))
        .collect::<Result<Vec<_>, _>>()?;
    let command = match (verb, ids.as_slice()) {
        ("field", &[at]) => Command::BuildField { at },
        ("town", &[at]) => Command::BuildTown { at },
        ("recruit", &[at]) => Command::RecruitPawn { at },
        ("upgrade", &[at]) => Command::Upgrade { at },
        ("move", &[from, to]) => Command::MoveUnit { from, to },
        ("end", []) => Command::EndTurn,
        _ => unreachable!("the arity check above admits only these shapes"),
    };
    Ok((faction, command))
}

impl Recording {
    /// Reads the text [`Recording`]'s `Display` writes. Accepts what a clipboard does to text on
    /// the way: `\r\n` line ends, blank lines, and whitespace around lines and words. The level
    /// line must parse as a [`Level`], and at most [`MAX_COMMANDS`] commands follow it; whether
    /// the commands are legal is for [`crate::Replay::load`] to find out, since that needs the
    /// rules.
    pub fn parse(text: &str) -> Result<Recording, RecordingError> {
        let mut lines = text
            .lines()
            .enumerate()
            .map(|(i, l)| (i + 1, l.trim()))
            .filter(|(_, l)| !l.is_empty());
        let err = |line, kind| RecordingError { line, kind };
        let (line, tag) = lines.next().ok_or(err(1, RecordingErrorKind::Empty))?;
        if tag != RECORDING_TAG {
            return Err(err(line, RecordingErrorKind::Tag(quote(tag))));
        }
        let (line, level) = lines
            .next()
            .ok_or(err(line, RecordingErrorKind::MissingLevel))?;
        Level::parse(level).map_err(|e| err(line, RecordingErrorKind::Level(e)))?;
        let commands = lines
            .enumerate()
            .map(|(i, (line, l))| {
                if i >= MAX_COMMANDS {
                    return Err(err(line, RecordingErrorKind::TooLong));
                }
                parse_command(l).map_err(|kind| err(line, kind))
            })
            .collect::<Result<Vec<_>, _>>()?;
        Ok(Recording {
            level: level.to_owned(),
            commands,
        })
    }
}

/// The tag, the level line, then one command per line, every line ending in `\n`.
impl fmt::Display for Recording {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        writeln!(f, "{RECORDING_TAG}")?;
        writeln!(f, "{}", self.level)?;
        for (faction, command) in &self.commands {
            writeln!(f, "{}", command_line(*faction, command))?;
        }
        Ok(())
    }
}

#[cfg(test)]
#[allow(clippy::pedantic)]
mod tests {
    use proptest::prelude::*;

    use super::*;

    /// Valid level lines of different shapes; the text format stores the line verbatim.
    const LEVELS: [&str; 3] = [
        "CL1;n=2;seed=0;players=2;human=R;ai=Y:h0,i0;tiles=0-6L,0-3N,0CR,1-3ER,5CY,4EY,6EY",
        "CL1;n=3;seed=7;players=4;human=RB",
        "CL1;name=duel;n=2;seed=1;players=3;human=G;victory=majority:70,2",
    ];

    fn sample() -> Recording {
        Recording {
            level: LEVELS[0].to_owned(),
            commands: vec![
                (Faction::Red, Command::BuildField { at: TileId(1) }),
                (Faction::Red, Command::EndTurn),
                (
                    Faction::Yellow,
                    Command::MoveUnit {
                        from: TileId(4),
                        to: TileId(u32::MAX),
                    },
                ),
                (Faction::Yellow, Command::EndTurn),
            ],
        }
    }

    fn command() -> impl Strategy<Value = Command> {
        let id = any::<u32>().prop_map(TileId);
        prop_oneof![
            Just(Command::EndTurn),
            id.clone().prop_map(|at| Command::BuildField { at }),
            id.clone().prop_map(|at| Command::BuildTown { at }),
            id.clone().prop_map(|at| Command::RecruitPawn { at }),
            id.clone().prop_map(|at| Command::Upgrade { at }),
            (id.clone(), id).prop_map(|(from, to)| Command::MoveUnit { from, to }),
        ]
    }

    fn recording() -> impl Strategy<Value = Recording> {
        (
            0..LEVELS.len(),
            prop::collection::vec((0..4usize, command()), 0..40),
        )
            .prop_map(|(l, cmds)| Recording {
                level: LEVELS[l].to_owned(),
                commands: cmds
                    .into_iter()
                    .map(|(f, c)| (Faction::from_index(f).unwrap(), c))
                    .collect(),
            })
    }

    #[test]
    fn r_stat_02_text_lists_the_tag_the_level_and_one_command_per_line() {
        let text = sample().to_string();
        assert_eq!(
            text,
            format!(
                "CLR1\n{}\nR field 1\nR end\nY move 4 4294967295\nY end\n",
                LEVELS[0]
            )
        );
    }

    #[test]
    fn r_stat_02_an_empty_match_is_the_tag_and_the_level() {
        let rec = Recording {
            level: LEVELS[1].to_owned(),
            commands: Vec::new(),
        };
        assert_eq!(rec.to_string(), format!("CLR1\n{}\n", LEVELS[1]));
        assert_eq!(Recording::parse(&rec.to_string()), Ok(rec));
    }

    #[test]
    fn r_stat_02_clipboard_damage_is_tolerated() {
        let text = format!(
            "\r\n  CLR1 \r\n\r\n{}\r\n  R   field\t1 \r\n\nR end\r\nY move 4 4294967295\nY end",
            LEVELS[0]
        );
        assert_eq!(Recording::parse(&text), Ok(sample()));
    }

    #[test]
    fn r_stat_02_malformed_text_names_the_line_and_the_problem() {
        let level = LEVELS[0];
        let cases: Vec<(String, usize, RecordingErrorKind)> = vec![
            (String::new(), 1, RecordingErrorKind::Empty),
            (" \n\t\n".into(), 1, RecordingErrorKind::Empty),
            (
                format!("CLR2\n{level}\n"),
                1,
                RecordingErrorKind::Tag("CLR2".into()),
            ),
            (
                format!("{level}\n"),
                1,
                RecordingErrorKind::Tag("CL1;n=2;seed=0;players=2…".into()),
            ),
            ("\nCLR1\n".into(), 2, RecordingErrorKind::MissingLevel),
            (
                format!("CLR1\n{level}\nR end\nr end\n"),
                4,
                RecordingErrorKind::Faction("r".into()),
            ),
            (
                format!("CLR1\n{level}\nRY end\n"),
                3,
                RecordingErrorKind::Faction("RY".into()),
            ),
            (
                format!("CLR1\n{level}\nN end\n"),
                3,
                RecordingErrorKind::Faction("N".into()),
            ),
            (
                format!("CLR1\n{level}\nR\n"),
                3,
                RecordingErrorKind::MissingCommand,
            ),
            (
                format!("CLR1\n{level}\nR fly 3\n"),
                3,
                RecordingErrorKind::Verb("fly".into()),
            ),
            (
                format!("CLR1\n{level}\nR End\n"),
                3,
                RecordingErrorKind::Verb("End".into()),
            ),
            (
                format!("CLR1\n{level}\nR end 3\n"),
                3,
                RecordingErrorKind::Arity {
                    verb: "end",
                    expected: 0,
                    found: 1,
                },
            ),
            (
                format!("CLR1\n{level}\nR field\n"),
                3,
                RecordingErrorKind::Arity {
                    verb: "field",
                    expected: 1,
                    found: 0,
                },
            ),
            (
                format!("CLR1\n{level}\nR move 1\n"),
                3,
                RecordingErrorKind::Arity {
                    verb: "move",
                    expected: 2,
                    found: 1,
                },
            ),
            (
                format!("CLR1\n{level}\nR town -1\n"),
                3,
                RecordingErrorKind::Tile("-1".into()),
            ),
            (
                format!("CLR1\n{level}\nR town +1\n"),
                3,
                RecordingErrorKind::Tile("+1".into()),
            ),
            (
                format!("CLR1\n{level}\nR town 4294967296\n"),
                3,
                RecordingErrorKind::Tile("4294967296".into()),
            ),
            (
                format!("CLR1\n{level}\nR recruit ١\n"),
                3,
                RecordingErrorKind::Tile("١".into()),
            ),
        ];
        for (text, line, kind) in cases {
            assert_eq!(
                Recording::parse(&text),
                Err(RecordingError { line, kind }),
                "input {text:?}"
            );
        }
    }

    #[test]
    fn r_stat_02_a_bad_level_line_is_reported_with_the_level_error() {
        let err = Recording::parse("CLR1\nCL1;n=99\nR end\n").unwrap_err();
        assert_eq!(err.line, 2);
        assert!(matches!(err.kind, RecordingErrorKind::Level(_)), "{err:?}");
        assert!(err.to_string().starts_with("line 2: level: "), "{err}");
    }

    #[test]
    fn r_stat_02_error_messages_read_as_sentences() {
        let err = Recording::parse(&format!("CLR1\n{}\nR fly\n", LEVELS[0])).unwrap_err();
        assert_eq!(
            err.to_string(),
            "line 3: unknown command \"fly\"; expected end, field, town, recruit, upgrade or move"
        );
        let long = "x".repeat(1000);
        let err = Recording::parse(&long).unwrap_err().to_string();
        assert_eq!(
            err,
            format!(
                "line 1: a recording starts with CLR1, found \"{}…\"",
                "x".repeat(24)
            )
        );
    }

    #[test]
    fn r_stat_02_a_recording_holds_at_most_max_commands() {
        let full = format!("CLR1\n{}\n{}", LEVELS[0], "R end\n".repeat(MAX_COMMANDS));
        assert_eq!(
            Recording::parse(&full).unwrap().commands.len(),
            MAX_COMMANDS
        );
        let over = format!("{full}\nY end\nY end\n");
        assert_eq!(
            Recording::parse(&over),
            Err(RecordingError {
                line: MAX_COMMANDS + 4,
                kind: RecordingErrorKind::TooLong,
            })
        );
    }

    #[test]
    fn r_stat_02_no_command_line_is_longer_than_max_command_line_bytes() {
        // Each command kind once, at its widest. The `match` names every variant with no
        // wildcard, so a new `Command` variant does not compile until it joins the chain.
        let big = TileId(u32::MAX);
        let after = |previous: &Option<Command>| -> Option<Option<Command>> {
            let next = match previous {
                None => Command::EndTurn,
                Some(Command::EndTurn) => Command::BuildField { at: big },
                Some(Command::BuildField { .. }) => Command::BuildTown { at: big },
                Some(Command::BuildTown { .. }) => Command::RecruitPawn { at: big },
                Some(Command::RecruitPawn { .. }) => Command::Upgrade { at: big },
                Some(Command::Upgrade { .. }) => Command::MoveUnit { from: big, to: big },
                Some(Command::MoveUnit { .. }) => return None,
            };
            Some(Some(next))
        };
        let commands: Vec<Command> = std::iter::successors(Some(None), after).flatten().collect();
        assert_eq!(commands.len(), 6);
        let longest = Faction::ALL
            .iter()
            .flat_map(|&f| commands.iter().map(move |c| command_line(f, c)))
            .map(|line| line.len() + "\r\n".len())
            .max();
        assert_eq!(longest, Some(MAX_COMMAND_LINE_BYTES));
        let line = command_line(Faction::Blue, &commands[5]);
        assert!(matches!(
            Recording::parse(&format!("CLR1\n{}\n{line}\r\n", LEVELS[0])),
            Ok(r) if r.commands == [(Faction::Blue, commands[5])]
        ));
    }

    proptest! {
        #[test]
        fn r_stat_02_text_round_trips_exactly(rec in recording()) {
            let text = rec.to_string();
            prop_assert_eq!(Recording::parse(&text), Ok(rec.clone()));
            // What a Windows clipboard hands back reads the same.
            let crlf = text.replace('\n', "\r\n");
            prop_assert_eq!(Recording::parse(&crlf), Ok(rec));
        }

        #[test]
        fn r_stat_02_any_text_parses_or_fails_without_panicking(text in "\\PC{0,200}") {
            let _ = Recording::parse(&text);
        }

        #[test]
        fn r_stat_02_damaged_recordings_fail_cleanly(
            rec in recording(),
            cut in any::<prop::sample::Index>(),
            junk in "[ -~]{0,8}",
        ) {
            // Splice printable junk into a valid text at a character boundary: the result parses or
            // fails, and any failure names a line that exists.
            let text = rec.to_string();
            let bounds: Vec<usize> = text.char_indices().map(|(i, _)| i).collect();
            let at = bounds[cut.index(bounds.len())];
            let damaged = format!("{}{}{}", &text[..at], junk, &text[at..]);
            if let Err(e) = Recording::parse(&damaged) {
                prop_assert!(e.line >= 1 && e.line <= damaged.lines().count().max(1), "{e}");
            }
        }
    }
}
