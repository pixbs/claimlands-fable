//! The replay viewer's controls: transport buttons, a scrubber, the autoplay rate, and the text box
//! a recording is copied from and pasted into.

use cl_model::Faction;

use crate::theme;

/// Rows of the recording text box: enough to see the tag, the level and a few commands.
const TEXT_ROWS: usize = 4;
/// Tallest the text box grows, in points, before it scrolls: about eight lines.
const TEXT_MAX_HEIGHT: f32 = 120.0;
/// Width of the panel in points; the text box and the scrubber fill it.
const PANEL_WIDTH: f32 = 360.0;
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

/// The replay window's own state: open or not, the text box, and the last message for the player.
#[derive(Debug, Default)]
pub struct ReplayPanel {
    /// Whether the window is shown.
    pub open: bool,
    /// The recording text being edited, pasted, or offered for copying.
    pub text: String,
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

/// The play button's label for the current state.
pub fn play_label(info: &ReplayInfo) -> &'static str {
    if info.playing { "PAUSE" } else { "PLAY" }
}

impl ReplayPanel {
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
                // A long match scrolls inside the box rather than pushing the controls off screen.
                egui::ScrollArea::vertical()
                    .id_salt("replay-text-scroll")
                    .max_height(TEXT_MAX_HEIGHT)
                    .show(ui, |ui| {
                        ui.add(
                            egui::TextEdit::multiline(&mut self.text)
                                .id_salt("replay-text")
                                .desired_rows(TEXT_ROWS)
                                .desired_width(f32::INFINITY)
                                .font(egui::TextStyle::Monospace)
                                .hint_text("CLR1 recording text"),
                        );
                    });
                ui.horizontal(|ui| {
                    let has_text = !self.text.trim().is_empty();
                    if ui
                        .add_enabled(has_text, egui::Button::new("COPY"))
                        .clicked()
                    {
                        ui.ctx().copy_text(self.text.clone());
                        self.message = Some("copied".into());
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
            });
        action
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
            text: "CLR1".into(),
            message: Some("line 2: the level line is missing".into()),
        };
        assert_eq!(run(&mut panel, None), None);
        assert_eq!(run(&mut panel, Some(&info())), None);
        let empty = ReplayInfo {
            position: 0,
            len: 0,
            ..info()
        };
        assert_eq!(run(&mut panel, Some(&empty)), None);
    }
}
