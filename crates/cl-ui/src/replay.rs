//! The replay viewer's controls: transport buttons, a scrubber, the autoplay rate, and the text box
//! a recording is copied from and pasted into. A recording too long for the box to lay out within a
//! frame's budget is shown as a summary instead (#146).

use cl_model::Faction;

use crate::theme;

/// Rows of the recording text box: enough to see the tag, the level and a few commands.
const TEXT_ROWS: usize = 4;
/// Tallest the text box grows, in points, before it scrolls: about eight lines.
const TEXT_MAX_HEIGHT: f32 = 120.0;
/// Width of the panel in points; the text box and the scrubber fill it.
const PANEL_WIDTH: f32 = 360.0;
/// Longest text, in bytes, the panel lays out in its editable box; a longer one is kept whole in
/// the buffer but shown as [`summary_line`] (#146). egui lays a text out in full whenever it
/// changes or the panel opens, in two or three passes in that frame, about 0.12 ms a KiB a pass.
/// Measured in a release build on a four-core container, the frame after the text changes, median
/// of 21 (`crates/cl-app/tests/replay_text.rs` re-measures the limit): 8 KiB 2.0 ms, 12 KiB
/// 2.8–3.0 ms, 14 KiB 3.6 ms, 16 KiB 4.4 ms. 12 KiB, about 900 commands of a real match, keeps
/// that frame within the 4 ms budget with room to spare.
pub const MAX_EDIT_BYTES: usize = 12 * KIB;
/// The editable box's widget id, for its focus and cursor.
const TEXT_ID: &str = "replay-text";
/// Bytes in a KiB, for the summary's size.
const KIB: usize = 1024;
/// Gap between the panel and the screen's bottom-right corner, matching the HUD's corner margin;
/// that corner keeps it clear of the debug controls on the bottom left.
const MARGIN: f32 = 12.0;

/// The loaded recording as the controls show it; the app fills it each frame.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ReplayInfo {
    /// Commands applied so far.
    pub position: usize,
    /// Commands in the recording.
    pub len: usize,
    /// Whether autoplay is running.
    pub playing: bool,
    /// Full rounds completed at the current position.
    pub turn: u32,
    /// Faction to move at the current position.
    pub faction: Option<Faction>,
    /// The command that led here, as its recording line; `None` at the start.
    pub last: Option<String>,
    /// Labels of the autoplay rates on offer, slowest first.
    pub speeds: Vec<String>,
    /// Index into `speeds` of the current rate.
    pub speed: usize,
}

/// What the app should do after a replay control was used.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ReplayAction {
    /// Back to the starting world.
    ToStart,
    /// Take back one command.
    StepBack,
    /// Start or stop autoplay.
    TogglePlay,
    /// Apply one command.
    StepForward,
    /// Jump past the last command.
    ToEnd,
    /// Jump to this many commands applied.
    Seek(usize),
    /// Use the rate at this index of [`ReplayInfo::speeds`].
    SetSpeed(usize),
    /// Parse this text and view it.
    Load(String),
    /// Read the system clipboard into the text box and load it.
    Paste,
    /// Load the built-in example match.
    Sample,
}

/// What the app learnt of the text in the panel's buffer when it read it, for the summary of a
/// text over [`MAX_EDIT_BYTES`]: the panel cannot parse a recording itself.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TextSummary {
    /// Commands in the recording the text parses to.
    pub commands: usize,
    /// Full rounds completed at its end; `None` when it parses but does not replay.
    pub turns: Option<u32>,
}

/// The replay window's own state: open or not, the recording text, and the last message for the
/// player.
#[derive(Debug, Default)]
pub struct ReplayPanel {
    /// Whether the window is shown.
    pub open: bool,
    /// The recording text being edited, pasted, or offered for copying, whole even when only its
    /// summary is shown.
    text: String,
    /// What the app knows of `text`; cleared whenever the text changes without the app reading it.
    summary: Option<TextSummary>,
    /// The outcome of the last load or clipboard operation, such as a parse error.
    pub message: Option<String>,
}

/// `12 / 40`: commands applied out of the total.
pub fn progress(info: &ReplayInfo) -> String {
    format!("{} / {}", info.position, info.len)
}

/// `TURN 3 · RED`: the round and the faction to move.
pub fn turn_line(info: &ReplayInfo) -> String {
    match info.faction {
        Some(f) => format!("TURN {} · {}", info.turn, f.name().to_uppercase()),
        None => format!("TURN {}", info.turn),
    }
}

/// Size of a recording text in KiB, rounded up so a text just over [`MAX_EDIT_BYTES`] never reads
/// as the limit itself.
pub fn kib(bytes: usize) -> usize {
    bytes.div_ceil(KIB)
}

/// `RECORDING · 2708 KiB · 200000 COMMANDS · 3125 TURNS`: what stands in for a text over
/// [`MAX_EDIT_BYTES`]. Commands and turns appear only as far as the app could read them.
pub fn summary_line(bytes: usize, summary: Option<TextSummary>) -> String {
    let counts = match summary {
        None => String::new(),
        Some(TextSummary {
            commands,
            turns: None,
        }) => format!(" · {commands} COMMANDS"),
        Some(TextSummary {
            commands,
            turns: Some(turns),
        }) => format!(" · {commands} COMMANDS · {turns} TURNS"),
    };
    format!("RECORDING · {} KiB{counts}", kib(bytes))
}

/// The play button's label for the current state.
pub fn play_label(info: &ReplayInfo) -> &'static str {
    if info.playing { "PAUSE" } else { "PLAY" }
}

impl ReplayPanel {
    /// The recording text in the buffer, whole.
    pub fn text(&self) -> &str {
        &self.text
    }

    /// What the app said of the text when it put it in the buffer.
    pub fn summary(&self) -> Option<TextSummary> {
        self.summary
    }

    /// Puts `text` in the buffer with what the app knows of it: `None` when it does not parse.
    pub fn set_text(&mut self, text: String, summary: Option<TextSummary>) {
        self.text = text;
        self.summary = summary;
    }

    /// Whether the text is too long for the editable box and is shown as its summary.
    pub fn summarised(&self) -> bool {
        self.text.len() > MAX_EDIT_BYTES
    }

    /// Draws the window when open. `info` is `None` while no recording is loaded, which leaves only
    /// the text box and its buttons.
    pub fn ui(&mut self, ctx: &egui::Context, info: Option<&ReplayInfo>) -> Option<ReplayAction> {
        if !self.open {
            return None;
        }
        let mut action = None;
        egui::Window::new("replay")
            .title_bar(false)
            .resizable(false)
            .anchor(egui::Align2::RIGHT_BOTTOM, egui::vec2(-MARGIN, -MARGIN))
            .show(ctx, |ui| {
                ui.set_width(PANEL_WIDTH);
                ui.label(egui::RichText::new("REPLAY").size(11.0).color(theme::TEXT));
                if let Some(info) = info {
                    action = transport(ui, info);
                }
                ui.add_space(6.0);
                let pasted = if self.summarised() {
                    self.summary_ui(ui);
                    None
                } else {
                    self.text_box(ui)
                };
                ui.horizontal(|ui| {
                    let has_text = !self.text.trim().is_empty();
                    if ui
                        .add_enabled(has_text, egui::Button::new("COPY"))
                        .clicked()
                    {
                        ui.ctx().copy_text(self.text.clone());
                        self.message = Some("copied".into());
                    }
                    if self.summarised() && ui.button("CLEAR").clicked() {
                        self.set_text(String::new(), None);
                        self.message = None;
                    }
                    if ui.button("PASTE").clicked() {
                        action = Some(ReplayAction::Paste);
                    }
                    if ui
                        .add_enabled(has_text, egui::Button::new("LOAD"))
                        .clicked()
                    {
                        action = Some(ReplayAction::Load(self.text.clone()));
                    }
                    if ui.button("SAMPLE").clicked() {
                        action = Some(ReplayAction::Sample);
                    }
                });
                if let Some(m) = &self.message {
                    ui.label(egui::RichText::new(m).size(9.0).color(theme::GOLD));
                }
                action = pasted.or(action.take());
            });
        action
    }

    /// The editable box. A long match scrolls inside it rather than pushing the controls off
    /// screen. A paste from the keyboard that would take the text past [`MAX_EDIT_BYTES`] never
    /// reaches the box, which would lay the whole of it out in this frame: it is handed back as a
    /// [`ReplayAction::Load`] of the text it would make, as PASTE loads the clipboard.
    fn text_box(&mut self, ui: &mut egui::Ui) -> Option<ReplayAction> {
        let id = egui::Id::unique(TEXT_ID);
        let action = self.take_long_paste(ui, id).map(ReplayAction::Load);
        egui::ScrollArea::vertical()
            .id_salt("replay-text-scroll")
            .max_height(TEXT_MAX_HEIGHT)
            .show(ui, |ui| {
                let edit = ui.add(
                    egui::TextEdit::multiline(&mut self.text)
                        .id(id)
                        .desired_rows(TEXT_ROWS)
                        .desired_width(f32::INFINITY)
                        .font(egui::TextStyle::Monospace)
                        .hint_text("CLR1 recording text"),
                );
                // An edited text is no longer the one the app read.
                if edit.changed() {
                    self.summary = None;
                }
            });
        action
    }

    /// Takes the first paste event bound for the focused box `id` if the text it would make, the
    /// paste replacing the selection, is over [`MAX_EDIT_BYTES`]; that text. Later pastes of the
    /// frame go with it, as the text they would land in is replaced.
    fn take_long_paste(&self, ui: &egui::Ui, id: egui::Id) -> Option<String> {
        if !ui.memory(|m| m.has_focus(id)) {
            return None;
        }
        let selection = egui::TextEdit::load_state(ui.ctx(), id)
            .and_then(|state| state.cursor.char_range())
            .map(|range| (range.primary.index.0, range.secondary.index.0));
        let (start, end) = selection.map_or((self.text.len(), self.text.len()), |(a, b)| {
            (self.byte_at(a.min(b)), self.byte_at(a.max(b)))
        });
        ui.input_mut(|input| {
            let long = input.events.iter().find_map(|event| match event {
                egui::Event::Paste(pasted)
                    if self.text.len() - (end - start) + pasted.len() > MAX_EDIT_BYTES =>
                {
                    Some(format!(
                        "{}{pasted}{}",
                        &self.text[..start],
                        &self.text[end..]
                    ))
                }
                _ => None,
            })?;
            input
                .events
                .retain(|event| !matches!(event, egui::Event::Paste(_)));
            Some(long)
        })
    }

    /// Byte offset of the character at `index` in the buffer, or its end past the last one.
    fn byte_at(&self, index: usize) -> usize {
        self.text
            .char_indices()
            .nth(index)
            .map_or(self.text.len(), |(byte, _)| byte)
    }

    /// What stands in for a text too long to lay out: its size and counts, read-only.
    fn summary_ui(&self, ui: &mut egui::Ui) {
        ui.label(
            egui::RichText::new(summary_line(self.text.len(), self.summary))
                .size(11.0)
                .color(theme::TEXT),
        );
        ui.label(
            egui::RichText::new(format!(
                "over {} KiB: too long to edit here",
                kib(MAX_EDIT_BYTES)
            ))
            .size(9.0)
            .color(theme::MUTED),
        );
    }
}

/// Buttons, scrubber, position and rate for a loaded recording.
fn transport(ui: &mut egui::Ui, info: &ReplayInfo) -> Option<ReplayAction> {
    let mut action = None;
    let at_start = info.position == 0;
    let at_end = info.position >= info.len;
    ui.horizontal(|ui| {
        let buttons = [
            (!at_start, "|<", ReplayAction::ToStart),
            (!at_start, "<", ReplayAction::StepBack),
            (info.len > 0, play_label(info), ReplayAction::TogglePlay),
            (!at_end, ">", ReplayAction::StepForward),
            (!at_end, ">|", ReplayAction::ToEnd),
        ];
        for (enabled, label, a) in buttons {
            if ui.add_enabled(enabled, egui::Button::new(label)).clicked() {
                action = Some(a);
            }
        }
        ui.label(
            egui::RichText::new(progress(info))
                .size(11.0)
                .color(theme::GOLD),
        );
    });
    let mut position = info.position;
    let slider = egui::Slider::new(&mut position, 0..=info.len)
        .show_value(false)
        .trailing_fill(true)
        .integer();
    ui.style_mut().spacing.slider_width = ui.available_width();
    // The theme leaves idle widgets unfilled, which would hide the scrubber's track entirely.
    ui.visuals_mut().widgets.inactive.bg_fill = theme::LINE;
    if ui.add_enabled(info.len > 0, slider).changed() && position != info.position {
        action = Some(ReplayAction::Seek(position));
    }
    ui.horizontal(|ui| {
        ui.label(
            egui::RichText::new(turn_line(info))
                .size(9.0)
                .color(theme::MUTED),
        );
        if let Some(last) = &info.last {
            ui.label(egui::RichText::new(last).size(11.0).color(theme::TEXT));
        }
    });
    ui.horizontal(|ui| {
        ui.label(egui::RichText::new("SPEED").size(9.0).color(theme::MUTED));
        for (i, label) in info.speeds.iter().enumerate() {
            let selected = i == info.speed;
            if ui.selectable_label(selected, label).clicked() && !selected {
                action = Some(ReplayAction::SetSpeed(i));
            }
        }
    });
    action
}

#[cfg(test)]
#[allow(clippy::pedantic)]
mod tests {
    use super::*;

    fn info() -> ReplayInfo {
        ReplayInfo {
            position: 12,
            len: 40,
            playing: false,
            turn: 3,
            faction: Some(Faction::Red),
            last: Some("R field 17".into()),
            speeds: vec!["0.5/s".into(), "1/s".into(), "2/s".into()],
            speed: 2,
        }
    }

    #[test]
    fn readouts_name_position_turn_and_faction() {
        let i = info();
        assert_eq!(progress(&i), "12 / 40");
        assert_eq!(turn_line(&i), "TURN 3 · RED");
        assert_eq!(
            turn_line(&ReplayInfo {
                faction: None,
                ..i.clone()
            }),
            "TURN 3"
        );
        assert_eq!(play_label(&i), "PLAY");
        assert_eq!(play_label(&ReplayInfo { playing: true, ..i }), "PAUSE");
    }

    /// Lays the panel out headless for a few frames; nothing is clicked, so nothing is returned.
    fn run(panel: &mut ReplayPanel, info: Option<&ReplayInfo>) -> Option<ReplayAction> {
        let ctx = egui::Context::default();
        theme::apply(&ctx);
        let mut action = None;
        for _ in 0..2 {
            let mut output = ctx.run_ui(egui::RawInput::default(), |ctx| {
                action = action.take().or(panel.ui(ctx, info));
            });
            // No renderer here to hand the font atlas to.
            output.textures_delta.clear();
        }
        action
    }

    #[test]
    fn a_closed_panel_draws_nothing() {
        let mut panel = ReplayPanel::default();
        assert_eq!(run(&mut panel, Some(&info())), None);
    }

    #[test]
    fn the_panel_lays_out_with_and_without_a_recording() {
        let mut panel = ReplayPanel {
            open: true,
            message: Some("line 2: the level line is missing".into()),
            ..ReplayPanel::default()
        };
        panel.set_text("CLR1".into(), None);
        assert_eq!(run(&mut panel, None), None);
        assert_eq!(run(&mut panel, Some(&info())), None);
        let empty = ReplayInfo {
            position: 0,
            len: 0,
            ..info()
        };
        assert_eq!(run(&mut panel, Some(&empty)), None);
    }

    const SCREEN: egui::Rect =
        egui::Rect::from_min_max(egui::Pos2::ZERO, egui::pos2(1280.0, 800.0));

    /// One frame on `ctx` with these input events: the action and what egui asked of the platform.
    fn frame(
        ctx: &egui::Context,
        panel: &mut ReplayPanel,
        events: Vec<egui::Event>,
    ) -> (Option<ReplayAction>, egui::FullOutput) {
        let input = egui::RawInput {
            screen_rect: Some(SCREEN),
            events,
            ..egui::RawInput::default()
        };
        let mut action = None;
        let mut output = ctx.run_ui(input, |ctx| action = panel.ui(ctx, Some(&info())));
        output.textures_delta.clear();
        (action, output)
    }

    /// Every text painted in a frame.
    fn painted(output: &egui::FullOutput) -> Vec<(String, egui::Rect)> {
        output
            .shapes
            .iter()
            .filter_map(|clipped| match &clipped.shape {
                egui::Shape::Text(t) => {
                    Some((t.galley.text().to_owned(), t.visual_bounding_rect()))
                }
                _ => None,
            })
            .collect()
    }

    /// An open panel holding `text`, laid out until it settles, and what its last frame painted.
    fn settled(
        text: &str,
        summary: Option<TextSummary>,
    ) -> (egui::Context, ReplayPanel, Vec<(String, egui::Rect)>) {
        let ctx = egui::Context::default();
        theme::apply(&ctx);
        let mut panel = ReplayPanel {
            open: true,
            ..ReplayPanel::default()
        };
        panel.set_text(text.to_owned(), summary);
        let mut last = vec![];
        for _ in 0..3 {
            let (action, output) = frame(&ctx, &mut panel, vec![]);
            assert_eq!(action, None, "idle frames act");
            last = painted(&output);
        }
        (ctx, panel, last)
    }

    /// Centre of the painted text `label`.
    fn at(painted: &[(String, egui::Rect)], label: &str) -> egui::Pos2 {
        painted
            .iter()
            .find(|(t, _)| t == label)
            .unwrap_or_else(|| panic!("{label} is not painted"))
            .1
            .center()
    }

    /// Presses and releases at `pos`; the action and the platform output of both frames.
    fn click(
        ctx: &egui::Context,
        panel: &mut ReplayPanel,
        pos: egui::Pos2,
    ) -> (Option<ReplayAction>, Vec<egui::OutputCommand>) {
        let button = |pressed| egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::NONE,
        };
        let (a, down) = frame(
            ctx,
            panel,
            vec![egui::Event::PointerMoved(pos), button(true)],
        );
        let (b, up) = frame(ctx, panel, vec![button(false)]);
        let mut commands = down.platform_output.commands;
        commands.extend(up.platform_output.commands);
        (a.or(b), commands)
    }

    /// Clicks the button labelled `label` where the panel last laid it out: the panel is anchored
    /// to the bottom, so a new message line moves every button.
    fn press(
        ctx: &egui::Context,
        panel: &mut ReplayPanel,
        label: &str,
    ) -> (Option<ReplayAction>, Vec<egui::OutputCommand>) {
        let (_, output) = frame(ctx, panel, vec![]);
        click(ctx, panel, at(&painted(&output), label))
    }

    /// A recording-shaped text of exactly `bytes` bytes: the tag, a level and command lines.
    fn recording_text(bytes: usize) -> String {
        let mut text = String::from("CLR1\nCL1;n=2\n");
        let mut i = 0;
        while text.len() < bytes {
            text.push_str(&format!("R field {i}\n"));
            i += 1;
        }
        text.truncate(bytes);
        text
    }

    const SUMMARY: TextSummary = TextSummary {
        commands: 200_000,
        turns: Some(3125),
    };

    #[test]
    fn the_summary_names_size_commands_and_turns() {
        assert_eq!(kib(0), 0);
        assert_eq!(kib(1), 1);
        assert_eq!(kib(MAX_EDIT_BYTES), 12);
        assert_eq!(kib(MAX_EDIT_BYTES + 1), 13, "never reads as the limit");
        assert_eq!(
            summary_line(2_772_133, Some(SUMMARY)),
            "RECORDING · 2708 KiB · 200000 COMMANDS · 3125 TURNS"
        );
        let parsed = TextSummary {
            turns: None,
            ..SUMMARY
        };
        assert_eq!(
            summary_line(20_000, Some(parsed)),
            "RECORDING · 20 KiB · 200000 COMMANDS"
        );
        assert_eq!(summary_line(20_000, None), "RECORDING · 20 KiB");
    }

    #[test]
    fn the_box_gives_way_to_the_summary_just_past_the_limit() {
        let at_limit = recording_text(MAX_EDIT_BYTES);
        let (_, panel, shown) = settled(&at_limit, Some(SUMMARY));
        assert!(!panel.summarised());
        assert!(
            shown.iter().any(|(t, _)| t == &at_limit),
            "the box lays the text out"
        );
        assert!(
            !shown
                .iter()
                .any(|(t, _)| t.starts_with("RECORDING") || t == "CLEAR")
        );

        let over = recording_text(MAX_EDIT_BYTES + 1);
        let (_, panel, shown) = settled(&over, Some(SUMMARY));
        assert!(panel.summarised());
        assert_eq!(panel.text(), over, "kept whole");
        assert!(
            !shown.iter().any(|(t, _)| t.contains("CL1;n=2")),
            "no line of the text is laid out"
        );
        let summary = summary_line(over.len(), Some(SUMMARY));
        for label in [
            summary.as_str(),
            "over 12 KiB: too long to edit here",
            "COPY",
            "CLEAR",
            "PASTE",
            "LOAD",
            "SAMPLE",
        ] {
            at(&shown, label);
        }
    }

    #[test]
    fn copy_and_load_of_a_summarised_recording_take_the_exact_text() {
        // Line ends of both kinds and a non-ASCII byte, all carried through untouched.
        let text = format!("{}\r\nR end · ✓\n", recording_text(3 * MAX_EDIT_BYTES));
        let (ctx, mut panel, _) = settled(&text, Some(SUMMARY));
        let (action, commands) = press(&ctx, &mut panel, "COPY");
        assert_eq!(action, None);
        assert_eq!(commands, [egui::OutputCommand::CopyText(text.clone())]);
        assert_eq!(panel.message.as_deref(), Some("copied"));
        let (action, _) = press(&ctx, &mut panel, "LOAD");
        assert_eq!(action, Some(ReplayAction::Load(text.clone())));
        let (action, _) = press(&ctx, &mut panel, "PASTE");
        assert_eq!(action, Some(ReplayAction::Paste));
        assert_eq!(panel.text(), text, "nothing changed the buffer");
        assert_eq!(panel.summary(), Some(SUMMARY));
    }

    #[test]
    fn clear_empties_a_summarised_buffer_back_to_the_box() {
        let (ctx, mut panel, _) = settled(&recording_text(MAX_EDIT_BYTES + 1), Some(SUMMARY));
        panel.message = Some("loaded 200000 commands".into());
        let (action, _) = press(&ctx, &mut panel, "CLEAR");
        assert_eq!(action, None);
        assert_eq!((panel.text(), panel.summary()), ("", None));
        assert_eq!(panel.message, None);
        assert!(!panel.summarised());
        let (_, output) = frame(&ctx, &mut panel, vec![]);
        assert!(!painted(&output).iter().any(|(t, _)| t == "CLEAR"));
    }

    #[test]
    fn typing_past_the_limit_drops_the_summary_it_no_longer_matches() {
        let text = recording_text(MAX_EDIT_BYTES);
        let (ctx, mut panel, shown) = settled(&text, Some(SUMMARY));
        // Focus the box on its first line, then type one character at the cursor.
        let (_, area) = shown
            .iter()
            .find(|(t, _)| t == &text)
            .expect("the box is laid out");
        click(&ctx, &mut panel, area.left_top() + egui::vec2(8.0, 4.0));
        frame(&ctx, &mut panel, vec![egui::Event::Text("x".into())]);
        assert_eq!(panel.text().len(), MAX_EDIT_BYTES + 1);
        assert_eq!(panel.summary(), None, "the edited text was never read");
        assert!(panel.summarised());
        let (_, output) = frame(&ctx, &mut panel, vec![]);
        at(&painted(&output), &summary_line(MAX_EDIT_BYTES + 1, None));
    }

    /// The box holding `text`, focused with the characters `start..end` selected.
    fn focused(text: &str, start: usize, end: usize) -> (egui::Context, ReplayPanel) {
        let (ctx, mut panel, _) = settled(text, None);
        let id = egui::Id::unique(TEXT_ID);
        ctx.memory_mut(|m| m.request_focus(id));
        let mut state = egui::text_edit::TextEditState::load(&ctx, id).unwrap_or_default();
        state
            .cursor
            .set_char_range(Some(egui::text::CCursorRange::two(
                egui::text::CCursor::new(start),
                egui::text::CCursor::new(end),
            )));
        state.store(&ctx, id);
        frame(&ctx, &mut panel, vec![]);
        assert!(ctx.memory(|m| m.has_focus(id)), "the box takes the focus");
        (ctx, panel)
    }

    #[test]
    fn a_keyboard_paste_past_the_limit_loads_instead_of_reaching_the_box() {
        // One non-ASCII character first, so a character offset is not a byte offset.
        let text = format!("✓{}", recording_text(1000));
        let chars = text.chars().count();
        let (ctx, mut panel) = focused(&text, 1, 6);
        let pasted = recording_text(40 * MAX_EDIT_BYTES);
        let (action, output) = frame(
            &ctx,
            &mut panel,
            vec![
                egui::Event::Paste(pasted.clone()),
                egui::Event::Paste("y".into()),
            ],
        );
        let spliced = format!("✓{pasted}{}", &text["✓CLR1\n".len()..]);
        assert_eq!(
            action,
            Some(ReplayAction::Load(spliced)),
            "the selection is replaced"
        );
        assert_eq!(panel.text(), text, "the box is left for the app to fill");
        assert!(
            !painted(&output).iter().any(|(t, _)| t.len() > text.len()),
            "nothing longer than the box's text is laid out"
        );
        // With no cursor kept, the paste lands at the end.
        let (ctx, mut panel) = focused(&text, chars, chars);
        let id = egui::Id::unique(TEXT_ID);
        ctx.data_mut(|d| d.remove::<egui::text_edit::TextEditState>(id));
        let (action, _) = frame(&ctx, &mut panel, vec![egui::Event::Paste(pasted.clone())]);
        assert_eq!(action, Some(ReplayAction::Load(format!("{text}{pasted}"))));
    }

    #[test]
    fn a_keyboard_paste_that_fits_goes_into_the_box() {
        let text = recording_text(MAX_EDIT_BYTES - 4);
        let (ctx, mut panel) = focused(&text, 0, 0);
        let (action, _) = frame(&ctx, &mut panel, vec![egui::Event::Paste("abcd".into())]);
        assert_eq!(action, None);
        assert_eq!(panel.text(), format!("abcd{text}"));
        assert!(!panel.summarised(), "exactly at the limit");
        // One byte more would cross it, replacing a one-character selection keeps it at the limit.
        let (ctx, mut panel) = focused(panel.text(), 0, 1);
        let (action, _) = frame(&ctx, &mut panel, vec![egui::Event::Paste("xy".into())]);
        assert_eq!(action, Some(ReplayAction::Load(format!("xybcd{text}"))));
        let (action, _) = frame(&ctx, &mut panel, vec![egui::Event::Paste("z".into())]);
        assert_eq!(action, None);
        assert_eq!(panel.text().len(), MAX_EDIT_BYTES);
        assert!(panel.text().starts_with("zbcd"));
    }

    #[test]
    fn a_paste_reaches_the_box_only_when_it_has_the_focus() {
        let (ctx, mut panel, _) = settled("CLR1\n", None);
        let pasted = recording_text(2 * MAX_EDIT_BYTES);
        let (action, _) = frame(&ctx, &mut panel, vec![egui::Event::Paste(pasted)]);
        assert_eq!((action, panel.text()), (None, "CLR1\n"));
    }
}
