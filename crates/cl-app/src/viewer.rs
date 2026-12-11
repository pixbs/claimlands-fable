//! The replay viewer between the HUD and the scene: turns [`ReplayAction`]s into calls on
//! [`Replay`], fills the HUD's [`ReplayInfo`], and hands the redraw the world to show.

use std::cell::RefCell;
use std::rc::Rc;

use cl_hexsphere::HexSphere;
use cl_model::WorldSnapshot;
use cl_rules::{Event, GameState};
use cl_session::{Recording, Replay, Speed, command_line};
use cl_ui::{ReplayAction, ReplayInfo, ReplayPanel, TextSummary};

/// Microseconds in a millisecond, for handing the frame clock to [`Replay::tick`].
const MICROS_PER_MS: f64 = 1000.0;

/// A line end as a clipboard may hand it back, the longer of `\n` and `\r\n`.
const LINE_END_BYTES: usize = "\r\n".len();

/// Bytes the canonical level line of a recording can add to the level string it was started
/// from, which the menu holds to [`cl_ui::menu::MAX_LEVEL_CHARS`]: the scalar fields the string
/// left to their defaults, written out (`;seed=1;players=2;human=R;land=42;forest=10` and the
/// victory rule, 65 bytes from `CL1;n=2`), and the omitted hostility and intelligence of each AI
/// player (`h50,i1` after an empty `ai=Y:`, 6 bytes for each of at most three, as one faction is
/// human). The most a string can gain is 73 bytes (`CL1;n=2;players=4;ai=Y:;ai=G:;ai=B:`);
/// rounded up to leave room.
const CANONICAL_LEVEL_GROWTH: usize = 256;

/// Largest clipboard text PASTE takes, in bytes, derived from the recording cap so the two cannot
/// disagree (#140): every recording the game writes fits, even with each line end turned into
/// `\r\n`. That is the tag line, the longest level line (the menu's longest level string grown
/// to its canonical form), and [`cl_session::MAX_COMMANDS`] command lines of
/// [`cl_session::MAX_COMMAND_LINE_BYTES`] each:
/// `(4 + 2) + (65 536 + 256 + 2) + 200 000 × 30 = 6 065 800` bytes, about 5.8 MiB. Anything
/// bigger is not a recording, and putting it in the text box would stall every frame that lays the
/// box out.
pub const MAX_PASTE_BYTES: usize = cl_session::RECORDING_TAG.len()
    + LINE_END_BYTES
    + cl_ui::menu::MAX_LEVEL_CHARS
    + CANONICAL_LEVEL_GROWTH
    + LINE_END_BYTES
    + cl_session::MAX_COMMANDS * cl_session::MAX_COMMAND_LINE_BYTES;

/// Where the clipboard answers: the text a read found, or why a read or a write failed, as a
/// message for the player. On the web both finish after the frame that asked, so the answer waits
/// here for a later frame.
pub type ClipboardSlot = Rc<RefCell<Option<Result<String, String>>>>;

/// The replay viewer's state outside the HUD.
#[derive(Default)]
pub struct Viewer {
    replay: Option<Replay>,
    /// The autoplay rate, kept across loads so the player sets it once.
    speed: Speed,
    pasted: ClipboardSlot,
    /// The position last handed to the scene; `None` until a loaded recording is shown, and again
    /// after a load or [`Self::reshow`]. Positions of one recording are states of one match, so
    /// an unchanged position needs no new snapshot.
    shown: Option<usize>,
    /// The rules state at [`Self::shown`], kept so the commands autoplay applies after it can be
    /// applied again for their events.
    shown_state: Option<GameState>,
    /// A control moved the replay since the scene last took a change: the next change is a jump.
    jumped: bool,
    /// The events of the last change [`Self::take_change`] handed out, when autoplay played it.
    played: Option<Vec<Event>>,
}

/// `0.5/s`: an autoplay rate as the HUD labels it.
fn speed_label(speed: Speed) -> String {
    format!("{}/s", speed.commands_per_second())
}

impl Viewer {
    /// The recording being viewed, if any.
    pub fn replay(&self) -> Option<&Replay> {
        self.replay.as_ref()
    }

    /// Where a clipboard read requested for [`ReplayAction::Paste`] should put its result.
    pub fn clipboard_slot(&self) -> ClipboardSlot {
        self.pasted.clone()
    }

    /// Advances autoplay to the frame time `now_ms`, in milliseconds on the app's one clock. Every
    /// frame truncates that clock to whole microseconds the same way, and [`Replay::tick`] only
    /// takes differences of it, so the truncation never accumulates.
    pub fn tick(&mut self, now_ms: f64) {
        if let Some(r) = &mut self.replay {
            r.tick((now_ms * MICROS_PER_MS) as u64);
        }
    }

    /// The controls' readout; `None` while nothing is loaded.
    pub fn info(&self) -> Option<ReplayInfo> {
        let r = self.replay.as_ref()?;
        let state = r.state();
        Some(ReplayInfo {
            position: r.position(),
            len: r.len(),
            playing: r.is_playing(),
            turn: state.turn,
            faction: Some(state.current),
            last: r.last().map(|(f, c)| command_line(f, &c)),
            speeds: Speed::PRESETS.iter().copied().map(speed_label).collect(),
            speed: Speed::PRESETS
                .iter()
                .position(|&s| s == r.speed())
                .unwrap_or_default(),
        })
    }

    /// The replay's world and its tiling when it changed since this last returned it, so the scene
    /// follows the replay and is otherwise left alone: the size slider and the click modes can
    /// still change what is on screen between two moves of the replay. `None` when nothing moved
    /// or nothing is loaded.
    ///
    /// [`Self::take_played`] then says whether autoplay played the change, and with which events.
    pub fn take_change(&mut self) -> Option<(HexSphere, WorldSnapshot)> {
        let jumped = std::mem::take(&mut self.jumped);
        let r = self.replay.as_ref()?;
        let position = r.position();
        if self.shown == Some(position) {
            return None;
        }
        self.played = match (self.shown, self.shown_state.take()) {
            (Some(from), Some(state)) if !jumped && from < position => {
                replayed(state, r, from, position)
            }
            _ => None,
        };
        self.shown = Some(position);
        self.shown_state = Some(r.state().clone());
        Some((r.session().board().clone(), r.snapshot()))
    }

    /// The events behind the change [`Self::take_change`] last handed out, when autoplay played
    /// it: the scene animates those and jumps for every other change (a load, a seek, a step, a
    /// change of world). `None` after it was taken once.
    pub fn take_played(&mut self) -> Option<Vec<Event>> {
        self.played.take()
    }

    /// Hands the current position to the scene again on the next [`Self::take_change`], after the
    /// scene went back to the live world.
    pub fn reshow(&mut self) {
        self.shown = None;
        self.shown_state = None;
    }

    /// Stops autoplay, as when the viewer is closed.
    pub fn pause(&mut self) {
        self.with_replay(Replay::pause);
    }

    /// Picks up a finished clipboard read: the text goes into the panel's buffer and is loaded.
    pub fn poll_clipboard(&mut self, panel: &mut ReplayPanel) {
        let Some(result) = self.pasted.borrow_mut().take() else {
            return;
        };
        match result {
            Ok(text) => self.load_text(text, panel),
            Err(message) => panel.message = Some(message),
        }
    }

    /// Carries out a control. [`ReplayAction::Paste`] is the caller's: only the platform can read
    /// the clipboard, into [`Self::clipboard_slot`].
    pub fn act(&mut self, action: ReplayAction, panel: &mut ReplayPanel) {
        // Every control but the rate can move the replay (play starts over from the end), and
        // what a control moves is a jump; the scene animates only what autoplay plays.
        if !matches!(action, ReplayAction::SetSpeed(_) | ReplayAction::Paste) {
            self.jumped = true;
        }
        match action {
            ReplayAction::Load(text) => self.load_text(text, panel),
            ReplayAction::Sample => self.load(crate::sample::recording(), panel),
            ReplayAction::Paste => {}
            ReplayAction::SetSpeed(i) => {
                if let Some(&s) = Speed::PRESETS.get(i) {
                    self.speed = s;
                    self.with_replay(|r| r.set_speed(s));
                }
            }
            ReplayAction::ToStart => self.with_replay(|r| r.seek(0)),
            ReplayAction::StepBack => self.with_replay(|r| {
                r.step_back();
            }),
            ReplayAction::TogglePlay => self.with_replay(Replay::toggle),
            ReplayAction::StepForward => self.with_replay(|r| {
                r.step_forward();
            }),
            ReplayAction::ToEnd => self.with_replay(|r| r.seek(r.len())),
            ReplayAction::Seek(n) => self.with_replay(|r| r.seek(n)),
        }
    }

    /// Runs `f` on the loaded recording; a control with nothing loaded does nothing.
    fn with_replay(&mut self, f: impl FnOnce(&mut Replay)) {
        if let Some(r) = &mut self.replay {
            f(r);
        }
    }

    /// Puts `text` in the panel's buffer, parses it and views it; on failure the previous
    /// recording stays and the error goes to the panel. The buffer keeps the text whether or not it
    /// loads, with its command count when it parses, for the summary of a text too long to edit;
    /// only a text over [`MAX_PASTE_BYTES`] is refused before it reaches the buffer, whether PASTE
    /// read it or it was pasted from the keyboard into the box.
    fn load_text(&mut self, text: String, panel: &mut ReplayPanel) {
        if text.len() > MAX_PASTE_BYTES {
            panel.message = Some(format!(
                "the clipboard holds {} KiB; a recording is at most {} KiB",
                text.len() / 1024,
                MAX_PASTE_BYTES / 1024
            ));
            return;
        }
        match Recording::parse(&text) {
            Ok(rec) => {
                let commands = rec.commands.len();
                panel.set_text(
                    text,
                    Some(TextSummary {
                        commands,
                        turns: None,
                    }),
                );
                self.load(rec, panel);
            }
            Err(e) => {
                panel.set_text(text, None);
                panel.message = Some(e.to_string());
            }
        }
    }

    /// Views `recording` from its start, or reports why it does not replay. A loaded recording is
    /// written back to the box in its canonical form, ready to copy.
    fn load(&mut self, recording: Recording, panel: &mut ReplayPanel) {
        match Replay::load(recording) {
            Ok(mut r) => {
                r.set_speed(self.speed);
                panel.set_text(
                    r.recording().to_string(),
                    Some(TextSummary {
                        commands: r.len(),
                        turns: Some(r.turns()),
                    }),
                );
                panel.message = Some(format!("loaded {} commands", r.len()));
                self.replay = Some(r);
                // A fresh load is shown even when its start looks like the last world shown.
                self.shown = None;
                self.shown_state = None;
            }
            Err(e) => panel.message = Some(e.to_string()),
        }
    }
}

/// The events of the recorded commands `from..to` of `replay`, applied again to `state`, the
/// rules state at `from`; `None` if one of them no longer applies, which a recording that loaded
/// never does.
fn replayed(mut state: GameState, replay: &Replay, from: usize, to: usize) -> Option<Vec<Event>> {
    let board = replay.session().board();
    let mut events = Vec::new();
    for &(_, command) in &replay.recording().commands[from..to] {
        events.extend(cl_rules::apply(&mut state, board, command).ok()?);
    }
    Some(events)
}

#[cfg(test)]
#[allow(clippy::pedantic)]
mod tests {
    use cl_model::{Faction, TileId};
    use cl_rules::Command;
    use cl_session::{RecordingError, RecordingErrorKind};
    use proptest::prelude::*;

    use super::*;

    const TINY: &str =
        "CL1;n=2;seed=0;players=2;human=R;ai=Y:h0,i0;tiles=0-6L,0-3N,0CR,1-3ER,5CY,4EY,6EY";

    fn text() -> String {
        format!("CLR1\n{TINY}\nR field 1\nR end\nY end\n")
    }

    fn loaded() -> (Viewer, ReplayPanel) {
        let mut v = Viewer::default();
        let mut p = ReplayPanel::default();
        v.act(ReplayAction::Load(text()), &mut p);
        (v, p)
    }

    #[test]
    fn r_stat_02_loading_text_views_it_from_the_start() {
        let (v, p) = loaded();
        let info = v.info().unwrap();
        assert_eq!((info.position, info.len, info.playing), (0, 3, false));
        assert_eq!(info.faction, Some(Faction::Red));
        assert_eq!(info.last, None);
        assert_eq!(info.speeds[info.speed], "2/s");
        assert_eq!(p.message.as_deref(), Some("loaded 3 commands"));
        assert_eq!(p.text(), text());
        assert_eq!(
            p.summary(),
            Some(TextSummary {
                commands: 3,
                turns: Some(1),
            })
        );
    }

    #[test]
    fn r_stat_02_a_bad_load_keeps_the_recording_and_says_why() {
        let (mut v, mut p) = loaded();
        v.act(ReplayAction::StepForward, &mut p);
        v.act(ReplayAction::Load("CLR1\n".into()), &mut p);
        assert_eq!(
            p.message.as_deref(),
            Some("line 1: the level line is missing")
        );
        assert_eq!(v.info().unwrap().position, 1, "the old recording stays");
        // The buffer keeps what was loaded, and says only as much of it as was read.
        assert_eq!((p.text(), p.summary()), ("CLR1\n", None));
        let refused = format!("CLR1\n{TINY}\nY end\n");
        v.act(ReplayAction::Load(refused.clone()), &mut p);
        assert_eq!(
            p.message.as_deref(),
            Some("replay: command 0 is Yellow's, but it is Red's turn")
        );
        assert_eq!(p.text(), refused);
        assert_eq!(
            p.summary(),
            Some(TextSummary {
                commands: 1,
                turns: None,
            }),
            "it parses, so its commands are counted, but it never replays to a turn"
        );
    }

    #[test]
    fn r_stat_02_controls_drive_the_replay() {
        let (mut v, mut p) = loaded();
        let (_, start) = v.take_change().expect("a load is shown");
        assert_eq!(v.take_change(), None, "nothing moved since");
        v.act(ReplayAction::StepForward, &mut p);
        assert_eq!(v.info().unwrap().last.as_deref(), Some("R field 1"));
        let (_, field) = v.take_change().expect("the field shows");
        assert_ne!(field, start);
        v.act(ReplayAction::ToEnd, &mut p);
        assert_eq!(v.info().unwrap().position, 3);
        v.act(ReplayAction::StepBack, &mut p);
        assert_eq!(v.info().unwrap().position, 2);
        v.act(ReplayAction::Seek(1), &mut p);
        assert_eq!(v.info().unwrap().position, 1);
        v.act(ReplayAction::ToStart, &mut p);
        assert_eq!(v.info().unwrap().position, 0);
        assert_eq!(v.take_change().map(|(_, w)| w), Some(start));
        v.act(ReplayAction::SetSpeed(0), &mut p);
        v.act(ReplayAction::SetSpeed(99), &mut p);
        v.act(ReplayAction::TogglePlay, &mut p);
        v.tick(0.0);
        v.tick(1000.0);
        v.tick(1999.9994);
        assert_eq!(v.info().unwrap().position, 0, "half a command a second");
        v.tick(2000.0);
        let info = v.info().unwrap();
        assert_eq!((info.position, info.speed, info.playing), (1, 0, true));
        // The rate outlives the recording it was set on, and a reload is shown again.
        v.take_change();
        v.act(ReplayAction::Load(text()), &mut p);
        assert_eq!(v.info().unwrap().speed, 0);
        assert!(v.take_change().is_some());
    }

    #[test]
    fn r_stat_02_autoplay_hands_the_scene_its_events_and_every_control_jumps() {
        let (mut v, mut p) = loaded();
        assert!(v.take_change().is_some());
        assert_eq!(v.take_played(), None, "a load jumps");
        v.act(ReplayAction::TogglePlay, &mut p);
        v.tick(0.0);
        assert!(
            v.take_change().is_none(),
            "the first tick only reads the clock"
        );
        // Two commands a second: the field at 500 ms, as the rules report it.
        v.tick(500.0);
        assert!(v.take_change().is_some());
        let r = v.replay().unwrap();
        let mut state = Replay::load(r.recording().clone()).unwrap().state().clone();
        let (_, field) = r.recording().commands[0];
        let expected = cl_rules::apply(&mut state, r.session().board(), field).unwrap();
        assert!(!expected.is_empty());
        assert_eq!(v.take_played(), Some(expected));
        assert_eq!(v.take_played(), None, "taken once");
        // A slow frame plays two at once: both commands' events, in order.
        v.tick(1500.0);
        assert!(v.take_change().is_some());
        let both = v.take_played().unwrap();
        assert_eq!(
            both.iter()
                .filter(|e| matches!(e, Event::TurnStarted { .. }))
                .count(),
            2
        );
        // The controls jump: a step, a seek, a restart from the end.
        v.act(ReplayAction::StepBack, &mut p);
        assert!(v.take_change().is_some());
        assert_eq!(v.take_played(), None);
        v.act(ReplayAction::StepForward, &mut p);
        assert!(v.take_change().is_some());
        assert_eq!(v.take_played(), None);
        v.act(ReplayAction::TogglePlay, &mut p);
        assert!(v.take_change().is_some(), "play from the end starts over");
        assert_eq!(v.take_played(), None);
        // Shown again after the live world came back: a jump too.
        v.tick(0.0);
        v.tick(500.0);
        v.reshow();
        assert!(v.take_change().is_some());
        assert_eq!(v.take_played(), None);
    }

    #[test]
    fn r_stat_02_a_recording_round_trips_through_the_clipboard() {
        let (v, mut p) = loaded();
        // COPY hands the box to the clipboard; PASTE brings the clipboard back and loads it.
        let copied = p.text().to_owned();
        let mut other = Viewer::default();
        *other.clipboard_slot().borrow_mut() = Some(Ok(copied));
        p.set_text(String::new(), None);
        other.poll_clipboard(&mut p);
        assert_eq!(
            other.replay().unwrap().recording(),
            v.replay().unwrap().recording()
        );
        *other.clipboard_slot().borrow_mut() = Some(Err("no clipboard".into()));
        other.poll_clipboard(&mut p);
        assert_eq!(p.message.as_deref(), Some("no clipboard"));
        other.poll_clipboard(&mut p);
        assert_eq!(p.message.as_deref(), Some("no clipboard"), "read once");
        // A clipboard too big to be a recording is refused before it reaches the box.
        let huge = format!("{}{}", p.text(), " ".repeat(MAX_PASTE_BYTES));
        let huge_kib = huge.len() / 1024;
        *other.clipboard_slot().borrow_mut() = Some(Ok(huge.clone()));
        p.set_text("kept".into(), None);
        other.poll_clipboard(&mut p);
        assert_eq!(p.text(), "kept");
        assert_eq!(
            p.message.as_deref(),
            Some(
                format!(
                    "the clipboard holds {} KiB; a recording is at most {} KiB",
                    huge_kib,
                    MAX_PASTE_BYTES / 1024
                )
                .as_str()
            )
        );
        // The same text pasted from the keyboard into the box comes as a LOAD, refused alike.
        p.message = None;
        let loaded = other.replay().unwrap().recording().clone();
        other.act(ReplayAction::Load(huge), &mut p);
        assert_eq!(p.text(), "kept");
        assert!(
            p.message
                .as_deref()
                .is_some_and(|m| m.starts_with("the clipboard holds ")),
            "{:?}",
            p.message
        );
        assert_eq!(
            other.replay().unwrap().recording(),
            &loaded,
            "the old one stays"
        );
    }

    /// The longest level string the menu takes, written so its canonical form grows the most: the
    /// AI profiles and most scalar fields left to their defaults, padded with the name.
    fn longest_level() -> String {
        let head = "CL1;n=12;players=4;ai=Y:;ai=G:;ai=B:;name=";
        let text = format!(
            "{head}{}",
            "a".repeat(cl_ui::menu::MAX_LEVEL_CHARS - head.len())
        );
        assert_eq!(text.chars().count(), cl_ui::menu::MAX_LEVEL_CHARS);
        cl_level::Level::parse(&text).unwrap().to_string()
    }

    #[test]
    fn r_stat_02_the_canonical_level_grows_at_most_canonical_level_growth() {
        for typed in ["CL1;n=2", "CL1;n=2;players=4;ai=Y:;ai=G:;ai=B:"] {
            let level = cl_level::Level::parse(typed).unwrap();
            let grown = level.to_string().len() - typed.len();
            assert!(grown <= CANONICAL_LEVEL_GROWTH, "{typed}: {grown}");
        }
        let most = "CL1;n=2;players=4;ai=Y:;ai=G:;ai=B:";
        assert_eq!(
            cl_level::Level::parse(most).unwrap().to_string().len() - most.len(),
            73
        );
        let level = longest_level();
        assert!(level.len() > cl_ui::menu::MAX_LEVEL_CHARS);
        assert!(level.len() <= cl_ui::menu::MAX_LEVEL_CHARS + CANONICAL_LEVEL_GROWTH);
    }

    #[test]
    fn r_stat_02_a_recording_at_the_cap_fits_the_paste_limit() {
        let longest = command_line(
            Faction::Blue,
            &Command::MoveUnit {
                from: TileId(u32::MAX),
                to: TileId(u32::MAX),
            },
        );
        assert_eq!(longest.len() + 2, cl_session::MAX_COMMAND_LINE_BYTES);
        // The longest recording: longest level, MAX_COMMANDS of the longest command line, and
        // every line end turned into `\r\n` on the way through a clipboard.
        let full = format!(
            "{}\r\n{}\r\n{}",
            cl_session::RECORDING_TAG,
            longest_level(),
            format!("{longest}\r\n").repeat(cl_session::MAX_COMMANDS)
        );
        assert!(full.len() <= MAX_PASTE_BYTES, "{} bytes", full.len());
        assert_eq!(
            Recording::parse(&full).unwrap().commands.len(),
            cl_session::MAX_COMMANDS
        );
        // PASTE takes it: past the size check it is parsed and replayed, and the first command
        // (Blue's, on Red's turn) is what refuses it.
        let mut v = Viewer::default();
        let mut p = ReplayPanel::default();
        *v.clipboard_slot().borrow_mut() = Some(Ok(full.clone()));
        v.poll_clipboard(&mut p);
        let message = p.message.clone().unwrap();
        assert!(
            message.starts_with("replay: command 0 is Blue's"),
            "{message}"
        );
        // Far too long to edit, it stays whole in the buffer behind its summary.
        assert_eq!(p.text(), full);
        assert!(p.summarised());
        assert_eq!(
            p.summary(),
            Some(TextSummary {
                commands: cl_session::MAX_COMMANDS,
                turns: None,
            })
        );
        // One command more is refused by the parser, on the line past the cap.
        let over = format!("{full}{longest}\r\n");
        assert_eq!(
            Recording::parse(&over),
            Err(RecordingError {
                line: cl_session::MAX_COMMANDS + 3,
                kind: RecordingErrorKind::TooLong,
            })
        );
    }

    #[test]
    fn r_stat_02_the_scene_is_handed_each_position_once() {
        let (mut v, mut p) = loaded();
        assert!(v.take_change().is_some());
        v.act(ReplayAction::StepForward, &mut p);
        v.act(ReplayAction::StepBack, &mut p);
        assert_eq!(v.take_change(), None, "back where the scene already is");
        v.reshow();
        assert!(
            v.take_change().is_some(),
            "shown again after the live world"
        );
        v.act(ReplayAction::TogglePlay, &mut p);
        v.pause();
        assert!(!v.info().unwrap().playing);
    }

    /// One line of a pasted recording: mostly the grammar's own words and plausible tile ids, so
    /// that many texts parse and reach the rules, with some junk among them.
    fn line() -> impl Strategy<Value = String> {
        let word = prop_oneof![
            Just("R".to_owned()),
            Just("Y".to_owned()),
            Just("G".to_owned()),
            Just("end".to_owned()),
            Just("field".to_owned()),
            Just("town".to_owned()),
            Just("recruit".to_owned()),
            Just("upgrade".to_owned()),
            Just("move".to_owned()),
            (0u32..50).prop_map(|t| t.to_string()),
            any::<u32>().prop_map(|t| t.to_string()),
            "[ -~]{0,6}",
        ];
        prop::collection::vec(word, 0..5).prop_map(|w| w.join(" "))
    }

    proptest! {
        #![proptest_config(ProptestConfig::with_cases(512))]
        #[test]
        fn r_stat_02_any_pasted_text_loads_or_says_why(
            lines in prop::collection::vec(line(), 0..30),
            level in prop_oneof![Just(TINY.to_owned()), "[ -~]{0,30}"],
            steps in prop::collection::vec(0u8..4, 0..20),
        ) {
            // The PASTE path end to end: the slot, the parser, the load and then the controls.
            let mut v = Viewer::default();
            let mut p = ReplayPanel::default();
            let text = format!("CLR1\n{level}\n{}", lines.join("\n"));
            *v.clipboard_slot().borrow_mut() = Some(Ok(text));
            v.poll_clipboard(&mut p);
            prop_assert!(p.message.is_some(), "a paste always reports");
            for s in steps {
                let action = match s {
                    0 => ReplayAction::StepForward,
                    1 => ReplayAction::StepBack,
                    2 => ReplayAction::ToEnd,
                    _ => ReplayAction::ToStart,
                };
                v.act(action, &mut p);
                v.take_change();
            }
        }
    }

    #[test]
    fn controls_without_a_recording_do_nothing() {
        let mut v = Viewer::default();
        let mut p = ReplayPanel::default();
        for a in [
            ReplayAction::ToStart,
            ReplayAction::StepBack,
            ReplayAction::TogglePlay,
            ReplayAction::StepForward,
            ReplayAction::ToEnd,
            ReplayAction::Seek(3),
            ReplayAction::SetSpeed(1),
            ReplayAction::Paste,
        ] {
            v.act(a, &mut p);
        }
        assert!(v.info().is_none());
        assert_eq!(v.take_change(), None);
    }
}
