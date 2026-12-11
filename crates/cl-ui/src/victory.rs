//! The victory screen (R-STAT-01): who won and by which rule, the match's statistics per faction,
//! and the way out (the next campaign level or a retry when the app offers one, replay, new match).
//! The app fills [`VictoryInfo`] from the decided game state; everything here is presentation.

use cl_model::Faction;
use egui::{Align, Align2, Color32, Layout, Margin, Order, RichText, Sense, Stroke, Ui, vec2};

use crate::{BODY_PX, EDGE, hud_area, label, panel, theme};

/// Height of the buttons, and the least side of any control on the panel: a fingertip's
/// target on a phone, the size of the painting rail's buttons.
pub const TOUCH: f32 = 40.0;
/// The panel is never wider than this; on a phone it takes the screen less both gutters.
const PANEL_MAX_W: f32 = 340.0;
/// Padding inside the panel's border, as the readout's.
const PAD: i8 = 12;
/// Width of the panel's border line, on each side.
const BORDER: f32 = 1.0;
/// The winner's line: larger than the body so it reads first, still monospace.
const HEADLINE_PX: f32 = 16.0;
/// Side of the colour swatch before a faction's name.
const SWATCH: f32 = 9.0;
/// Gap between the swatch and the name, and between the buttons.
const GAP: f32 = 8.0;
/// Vertical gap between the panel's blocks: title, winner, statistics, buttons.
const BLOCK_GAP: f32 = 10.0;
/// The table's `gap`: columns, rows.
const TABLE_GAP: [f32; 2] = [14.0, 4.0];
/// Opacity of the scrim over the planet and the HUD while the screen is up: the page background,
/// dark enough that the panel reads first, light enough that the final board shows through.
const SCRIM_ALPHA: u8 = 160;

/// The victory rule that decided the match.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VictoryCondition {
    /// R-VIC-01: no rival owns a capital any more.
    LastCapital,
    /// R-VIC-02: the winner held at least `percent` of the land for `turns` consecutive own turns.
    Majority {
        /// Share of the land, in percent.
        percent: u8,
        /// Consecutive own turns.
        turns: u8,
    },
}

impl VictoryCondition {
    /// The sentence under the winner's name.
    pub fn describe(self) -> String {
        match self {
            VictoryCondition::LastCapital => "Last capital standing".to_owned(),
            VictoryCondition::Majority { percent, turns } => format!(
                "Held at least {percent}% of the land for {turns} own {}",
                if turns == 1 { "turn" } else { "turns" }
            ),
        }
    }
}

/// One faction's line of the statistics table.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FactionTally {
    /// The faction.
    pub faction: Faction,
    /// Its colour, `#rrggbb` as bytes: the tunics and banners of the planet.
    pub tint: [u8; 3],
    /// Units it killed.
    pub killed: u32,
    /// Units it lost, to combat or starvation.
    pub lost: u32,
    /// Gold it earned over the match.
    pub gold: i64,
}

impl FactionTally {
    /// The numeric cells in the table's column order (`KILLED`, `LOST`, `GOLD`).
    pub fn cells(&self) -> [String; 3] {
        [
            self.killed.to_string(),
            self.lost.to_string(),
            self.gold.to_string(),
        ]
    }
}

/// The step the screen offers after REPLAY and NEW MATCH, at the end of the button row
/// (`docs/design/menus.md`, *Campaign progress*).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NextStep {
    /// A human won a campaign level that is not the last: start the following one.
    NextLevel,
    /// The humans lost: start the same level again.
    Retry,
}

impl NextStep {
    /// Button text.
    pub fn label(self) -> &'static str {
        match self {
            NextStep::NextLevel => "Next level",
            NextStep::Retry => "Retry",
        }
    }

    /// What pressing its button asks for.
    pub fn action(self) -> VictoryAction {
        match self {
            NextStep::NextLevel => VictoryAction::NextLevel,
            NextStep::Retry => VictoryAction::Retry,
        }
    }
}

/// Everything the victory screen shows.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VictoryInfo {
    /// The faction that won.
    pub winner: Faction,
    /// The rule it won by.
    pub condition: VictoryCondition,
    /// Completed full rounds.
    pub turns: u32,
    /// One line per faction, in turn order.
    pub factions: Vec<FactionTally>,
    /// The third button, after the other two, if the app offers one.
    pub next: Option<NextStep>,
}

impl VictoryInfo {
    /// The winner's line, e.g. `Red wins`.
    pub fn headline(&self) -> String {
        format!("{} wins", self.winner.name())
    }
}

/// The table's column headings, faction name first.
pub const COLUMNS: [&str; 4] = ["Faction", "Killed", "Lost", "Gold"];

/// What the player asked for on the victory screen.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VictoryAction {
    /// Watch the match that just ended.
    Replay,
    /// Leave this match for a new one.
    NewMatch,
    /// Start the next campaign level ([`NextStep::NextLevel`]).
    NextLevel,
    /// Start the same level again ([`NextStep::Retry`]).
    Retry,
}

fn tint(rgb: [u8; 3]) -> Color32 {
    Color32::from_rgb(rgb[0], rgb[1], rgb[2])
}

/// A faction's swatch and then `text` in `color`.
fn swatched(ui: &mut Ui, rgb: [u8; 3], text: &str, size: f32, color: Color32) {
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = GAP;
        let (rect, _) = ui.allocate_exact_size(vec2(SWATCH, SWATCH), Sense::hover());
        ui.painter().rect(
            rect,
            0.0,
            tint(rgb),
            Stroke::new(1.0, theme::LINE),
            egui::StrokeKind::Inside,
        );
        ui.label(RichText::new(text).size(size).color(color));
    });
}

/// A `.btn` [`TOUCH`] points tall and `width` wide: a line border that brightens on hover, the
/// label centred. Allocated at its exact size so every layout pass, egui's sizing pass included,
/// sees the same height.
fn touch_button(ui: &mut Ui, text: &str, width: f32) -> bool {
    let (rect, response) = ui.allocate_exact_size(vec2(width, TOUCH), Sense::click());
    // Named as a button for assistive technology, as egui's own buttons are.
    response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, text));
    let (line, ink) = if response.is_pointer_button_down_on() {
        (theme::GOLD, theme::GOLD)
    } else if response.hovered() {
        (theme::MUTED, theme::TEXT)
    } else {
        (theme::LINE, theme::TEXT)
    };
    let painter = ui.painter();
    painter.rect_stroke(rect, 0.0, Stroke::new(1.0, line), egui::StrokeKind::Inside);
    painter.text(
        rect.center(),
        Align2::CENTER_CENTER,
        text.to_uppercase(),
        egui::FontId::monospace(BODY_PX),
        ink,
    );
    response.clicked()
}

/// The panel's outer width on a screen `screen_w` points wide: 340 points or the screen less
/// both gutters, whichever is smaller.
pub fn panel_width(screen_w: f32) -> f32 {
    (screen_w - 2.0 * EDGE).clamp(0.0, PANEL_MAX_W)
}

/// Draws the victory panel in the middle of the screen and returns what the player picked this
/// frame. The panel scrolls when the screen is too short for it, so it fits any phone. A scrim
/// over the whole screen keeps the planet and the HUD from taking a tap while it is up.
pub fn victory_ui(ctx: &egui::Context, info: &VictoryInfo) -> Option<VictoryAction> {
    let screen = ctx.content_rect();
    // The frame's border and padding sit outside the content.
    let frame = 2.0 * (f32::from(PAD) + BORDER);
    let inner_w = (panel_width(screen.width()) - frame).max(0.0);
    let inner_h = (screen.height() - 2.0 * EDGE - frame).max(0.0);
    let mut picked = None;
    let scrim = hud_area("victory-scrim")
        .order(Order::Foreground)
        .fixed_pos(screen.min)
        .show(ctx, |ui| {
            let (rect, _) = ui.allocate_exact_size(screen.size(), Sense::click_and_drag());
            ui.painter().rect_filled(
                rect,
                0.0,
                Color32::from_rgba_unmultiplied(
                    theme::DEEP.r(),
                    theme::DEEP.g(),
                    theme::DEEP.b(),
                    SCRIM_ALPHA,
                ),
            );
        });
    let panel_area = hud_area("victory")
        .order(Order::Foreground)
        .anchor(Align2::CENTER_CENTER, vec2(0.0, 0.0))
        .show(ctx, |ui| {
            panel().inner_margin(Margin::same(PAD)).show(ui, |ui| {
                ui.set_width(inner_w);
                // An area offers its content last frame's size; the scroll area must see the
                // screen's height instead, or it would never grow past its first layout.
                ui.set_max_height(inner_h);
                egui::ScrollArea::vertical()
                    .max_height(inner_h)
                    .show(ui, |ui| {
                        ui.set_width(inner_w);
                        picked = contents(ui, info, inner_w);
                    });
            });
        });
    // Above the HUD, which shares the foreground order, the panel above its scrim.
    ctx.move_to_top(scrim.response.layer_id);
    ctx.move_to_top(panel_area.response.layer_id);
    picked
}

/// The buttons of the bottom row, left to right: REPLAY, NEW MATCH, and the next step last, where
/// the eye ends the row, when the app offers one. One row keeps the panel short enough for a
/// phone in landscape.
pub fn buttons(info: &VictoryInfo) -> Vec<(&'static str, VictoryAction)> {
    let mut row = vec![
        ("Replay", VictoryAction::Replay),
        ("New match", VictoryAction::NewMatch),
    ];
    row.extend(info.next.map(|step| (step.label(), step.action())));
    row
}

/// Width of each of `count` buttons sharing a row `width` wide, [`GAP`] apart.
pub fn button_width(width: f32, count: usize) -> f32 {
    let count = count.max(1) as f32;
    ((width - (count - 1.0) * GAP) / count).max(0.0)
}

fn contents(ui: &mut Ui, info: &VictoryInfo, width: f32) -> Option<VictoryAction> {
    ui.spacing_mut().item_spacing.y = 0.0;
    ui.label(label("Victory"));
    ui.add_space(BLOCK_GAP);
    let headline = info.headline();
    match info.factions.iter().find(|t| t.faction == info.winner) {
        Some(tally) => swatched(ui, tally.tint, &headline, HEADLINE_PX, theme::GOLD),
        None => {
            ui.label(RichText::new(headline).size(HEADLINE_PX).color(theme::GOLD));
        }
    }
    ui.label(
        RichText::new(info.condition.describe())
            .size(BODY_PX)
            .color(theme::TEXT),
    );
    ui.add_space(BLOCK_GAP);
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = GAP;
        ui.label(label("Turns"));
        ui.label(
            RichText::new(info.turns.to_string())
                .size(BODY_PX)
                .color(theme::GOLD),
        );
    });
    ui.add_space(BLOCK_GAP);
    let columns = COLUMNS.len() as f32;
    egui::Grid::new("victory-stats")
        .num_columns(COLUMNS.len())
        .spacing(TABLE_GAP)
        // Equal columns across the panel, so the numbers do not crowd the names.
        .min_col_width(((width - (columns - 1.0) * TABLE_GAP[0]) / columns).max(0.0))
        .show(ui, |ui| {
            for (i, c) in COLUMNS.iter().enumerate() {
                if i == 0 {
                    ui.label(label(c));
                } else {
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        ui.label(label(c));
                    });
                }
            }
            ui.end_row();
            for tally in &info.factions {
                let color = if tally.faction == info.winner {
                    theme::TEXT
                } else {
                    theme::MUTED
                };
                swatched(ui, tally.tint, tally.faction.name(), BODY_PX, color);
                for cell in tally.cells() {
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        ui.label(RichText::new(cell).size(BODY_PX).color(theme::GOLD));
                    });
                }
                ui.end_row();
            }
        });
    ui.add_space(BLOCK_GAP);
    let buttons = buttons(info);
    let each = button_width(width, buttons.len());
    let mut picked = None;
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = GAP;
        for (text, action) in buttons {
            if touch_button(ui, text, each) {
                picked = Some(action);
            }
        }
    });
    picked
}

#[cfg(test)]
#[allow(clippy::pedantic)]
mod tests {
    use super::*;
    use egui::{Event, Id, PointerButton, Pos2, RawInput, Rect, Shape, pos2};

    const PHONE: Rect = Rect::from_min_max(Pos2::ZERO, pos2(390.0, 844.0));
    const DESKTOP: Rect = Rect::from_min_max(Pos2::ZERO, pos2(1280.0, 800.0));
    /// The smallest phone, and phones in landscape.
    const SMALL: Rect = Rect::from_min_max(Pos2::ZERO, pos2(320.0, 568.0));
    const LANDSCAPE: Rect = Rect::from_min_max(Pos2::ZERO, pos2(844.0, 390.0));
    const SMALL_LANDSCAPE: Rect = Rect::from_min_max(Pos2::ZERO, pos2(568.0, 320.0));

    fn info() -> VictoryInfo {
        let tally = |faction: Faction, tint, killed, lost, gold| FactionTally {
            faction,
            tint,
            killed,
            lost,
            gold,
        };
        VictoryInfo {
            winner: Faction::Yellow,
            condition: VictoryCondition::Majority {
                percent: 60,
                turns: 3,
            },
            turns: 17,
            factions: vec![
                tally(Faction::Red, [0xb4, 0x4e, 0x36], 2, 9, 41),
                tally(Faction::Yellow, [0xd7, 0xb5, 0x43], 12, 3, 1234),
                tally(Faction::Green, [0x4c, 0x81, 0x3a], 0, 0, 7),
                tally(Faction::Blue, [0x4c, 0x92, 0xb2], 5, 7, 99),
            ],
            next: None,
        }
    }

    /// [`info`] with `next` offered.
    fn info_with(next: NextStep) -> VictoryInfo {
        VictoryInfo {
            next: Some(next),
            ..info()
        }
    }

    fn context() -> egui::Context {
        let ctx = egui::Context::default();
        theme::apply(&ctx);
        ctx
    }

    fn frame(
        ctx: &egui::Context,
        screen: Rect,
        info: &VictoryInfo,
        events: Vec<Event>,
    ) -> Option<VictoryAction> {
        let input = RawInput {
            screen_rect: Some(screen),
            events,
            ..RawInput::default()
        };
        let mut picked = None;
        let mut output = ctx.run_ui(input, |ctx| picked = victory_ui(ctx, info));
        output.textures_delta.clear();
        picked
    }

    /// Lays the panel out until it settles and returns its outer rectangle.
    fn settle(ctx: &egui::Context, screen: Rect, info: &VictoryInfo) -> Rect {
        for _ in 0..3 {
            assert_eq!(frame(ctx, screen, info, vec![]), None, "idle frames act");
        }
        ctx.memory(|m| m.area_rect(Id::unique("victory")))
            .expect("the panel is laid out")
    }

    fn click(
        ctx: &egui::Context,
        screen: Rect,
        info: &VictoryInfo,
        at: Pos2,
    ) -> Option<VictoryAction> {
        let button = |pressed| Event::PointerButton {
            pos: at,
            button: PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::NONE,
        };
        let a = frame(
            ctx,
            screen,
            info,
            vec![Event::PointerMoved(at), button(true)],
        );
        let b = frame(ctx, screen, info, vec![button(false)]);
        // Lift the pointer away so the next click starts fresh.
        frame(ctx, screen, info, vec![Event::PointerGone]);
        a.or(b)
    }

    #[test]
    fn r_stat_01_the_condition_names_the_rule_that_won() {
        assert_eq!(
            VictoryCondition::LastCapital.describe(),
            "Last capital standing"
        );
        assert_eq!(
            VictoryCondition::Majority {
                percent: 60,
                turns: 3
            }
            .describe(),
            "Held at least 60% of the land for 3 own turns"
        );
        assert_eq!(
            VictoryCondition::Majority {
                percent: 75,
                turns: 1
            }
            .describe(),
            "Held at least 75% of the land for 1 own turn"
        );
    }

    #[test]
    fn r_stat_01_headline_and_cells_carry_the_numbers() {
        let info = info();
        assert_eq!(info.headline(), "Yellow wins");
        assert_eq!(info.factions[1].cells(), ["12", "3", "1234"]);
        let debt = FactionTally {
            gold: -4,
            ..info.factions[0]
        };
        assert_eq!(debt.cells()[2], "-4");
        assert_eq!(COLUMNS, ["Faction", "Killed", "Lost", "Gold"]);
    }

    #[test]
    fn the_next_step_ends_the_button_row() {
        let actions =
            |info: &VictoryInfo| buttons(info).into_iter().map(|b| b.1).collect::<Vec<_>>();
        assert_eq!(
            actions(&info()),
            [VictoryAction::Replay, VictoryAction::NewMatch]
        );
        assert_eq!(
            actions(&info_with(NextStep::NextLevel)),
            [
                VictoryAction::Replay,
                VictoryAction::NewMatch,
                VictoryAction::NextLevel
            ]
        );
        assert_eq!(
            buttons(&info_with(NextStep::Retry))[2],
            ("Retry", VictoryAction::Retry)
        );
        assert_eq!(button_width(100.0, 2), (100.0 - GAP) / 2.0);
        assert_eq!(button_width(100.0, 3), (100.0 - 2.0 * GAP) / 3.0);
        assert_eq!(button_width(4.0, 3), 0.0, "never negative");
    }

    #[test]
    fn each_next_step_names_its_button_and_its_action() {
        assert_eq!(NextStep::NextLevel.label(), "Next level");
        assert_eq!(NextStep::NextLevel.action(), VictoryAction::NextLevel);
        assert_eq!(NextStep::Retry.label(), "Retry");
        assert_eq!(NextStep::Retry.action(), VictoryAction::Retry);
    }

    #[test]
    fn the_panel_is_never_wider_than_the_screen_less_its_gutters() {
        assert_eq!(panel_width(1280.0), PANEL_MAX_W);
        assert_eq!(panel_width(390.0), PANEL_MAX_W);
        assert_eq!(panel_width(320.0), 320.0 - 2.0 * EDGE);
        assert_eq!(panel_width(10.0), 0.0);
    }

    #[test]
    fn the_panel_fits_every_screen_and_its_buttons_are_touch_sized() {
        for info in [
            info(),
            info_with(NextStep::NextLevel),
            info_with(NextStep::Retry),
        ] {
            panel_fits_every_screen(&info);
        }
    }

    fn panel_fits_every_screen(info: &VictoryInfo) {
        let info = info.clone();
        for screen in [DESKTOP, PHONE, SMALL, LANDSCAPE, SMALL_LANDSCAPE] {
            let ctx = context();
            let rect = settle(&ctx, screen, &info);
            assert!(
                screen.shrink(EDGE - 0.5).contains_rect(rect),
                "{rect:?} leaves {screen:?} or its gutters"
            );
            assert!(
                (rect.width() - panel_width(screen.width())).abs() <= 1.0,
                "{rect:?} on {screen:?}"
            );
            assert!(crate::covers(&ctx, rect.center()), "{screen:?}");
            for corner in [screen.left_top(), screen.right_bottom() - vec2(1.0, 1.0)] {
                assert!(
                    crate::covers(&ctx, corner),
                    "the scrim takes {corner:?} on {screen:?}"
                );
            }
            // The button row is the last block, inside the padding and the border.
            let inner = rect.shrink(f32::from(PAD) + BORDER);
            let row = buttons(&info);
            let each = button_width(inner.width(), row.len());
            assert!(
                each >= TOUCH,
                "buttons at least as wide as tall on {screen:?}"
            );
            assert!(
                rect.height() < screen.height() - 2.0 * EDGE,
                "the whole panel shows without scrolling on {screen:?}: {rect:?}"
            );
            for (i, (text, action)) in row.iter().enumerate() {
                let left = inner.left() + i as f32 * (each + GAP);
                // Both edges, the top and the bottom of each button take a tap: 40 points tall
                // at least.
                for x in [left + 1.0, left + each / 2.0, left + each - 1.0] {
                    for y in [inner.bottom() - 1.0, inner.bottom() - TOUCH + 1.0] {
                        assert_eq!(
                            click(&ctx, screen, &info, pos2(x, y)),
                            Some(*action),
                            "{text} at {x}, {y} on {screen:?}"
                        );
                    }
                }
                if i + 1 < row.len() {
                    // The gap between two buttons does nothing.
                    assert_eq!(
                        click(
                            &ctx,
                            screen,
                            &info,
                            pos2(left + each + GAP / 2.0, inner.bottom() - TOUCH / 2.0)
                        ),
                        None,
                        "after {text} on {screen:?}"
                    );
                }
            }
            // Just above the buttons is the table, which does nothing.
            assert_eq!(
                click(
                    &ctx,
                    screen,
                    &info,
                    pos2(inner.left() + each / 2.0, inner.bottom() - TOUCH - 3.0)
                ),
                None,
                "{screen:?}"
            );
            assert_eq!(
                click(
                    &ctx,
                    screen,
                    &info,
                    pos2(screen.left() + 2.0, screen.top() + 2.0)
                ),
                None,
                "off the panel on {screen:?}"
            );
        }
    }

    #[test]
    fn the_screen_is_drawn_at_full_strength_from_its_first_frame() {
        // As the HUD's panels: egui's clock is the page's `performance.now()`, which the
        // screenshot harness freezes, so a fade-in keyed on it would leave the screen faint
        // there. Every frame here is at the same instant; the first is egui's invisible sizing
        // pass, and from the next one on the scrim, the panel and its text are at full strength.
        for info in [
            info(),
            info_with(NextStep::NextLevel),
            info_with(NextStep::Retry),
        ] {
            drawn_at_full_strength(&info);
        }
    }

    fn drawn_at_full_strength(info: &VictoryInfo) {
        let ctx = context();
        let scrim = Color32::from_rgba_unmultiplied(
            theme::DEEP.r(),
            theme::DEEP.g(),
            theme::DEEP.b(),
            SCRIM_ALPHA,
        );
        let mut palette = vec![
            Color32::TRANSPARENT,
            scrim,
            theme::PANEL,
            theme::LINE,
            theme::MUTED,
            theme::TEXT,
            theme::GOLD,
        ];
        palette.extend(info.factions.iter().map(|t| tint(t.tint)));
        fn flatten(shape: Shape, out: &mut Vec<Shape>) {
            match shape {
                Shape::Vec(shapes) => shapes.into_iter().for_each(|s| flatten(s, out)),
                other => out.push(other),
            }
        }
        for n in 0..4 {
            let input = RawInput {
                screen_rect: Some(DESKTOP),
                time: Some(0.0),
                ..RawInput::default()
            };
            let mut output = ctx.run_ui(input, |ctx| {
                victory_ui(ctx, info);
            });
            output.textures_delta.clear();
            if n == 0 {
                continue;
            }
            let mut shapes = Vec::new();
            for clipped in output.shapes {
                flatten(clipped.shape, &mut shapes);
            }
            let mut scrims = 0;
            let mut texts = 0;
            for shape in &shapes {
                match shape {
                    Shape::Rect(r) => {
                        assert!(palette.contains(&r.fill), "frame {n}: fill in {r:?}");
                        assert!(
                            palette.contains(&r.stroke.color),
                            "frame {n}: line in {r:?}"
                        );
                        scrims += usize::from(r.fill == scrim);
                    }
                    Shape::Text(t) => {
                        texts += 1;
                        assert_eq!(
                            t.opacity_factor,
                            1.0,
                            "frame {n}: text {:?}",
                            t.galley.text()
                        );
                        if let Some(c) = t.override_text_color {
                            assert!(palette.contains(&c), "frame {n}: ink {c:?}");
                        }
                    }
                    _ => {}
                }
            }
            assert!(scrims > 0, "frame {n}: no scrim in {shapes:?}");
            assert!(texts > 0, "frame {n}: no text in {shapes:?}");
            if let Some(step) = info.next {
                let label = step.label().to_uppercase();
                assert!(
                    shapes
                        .iter()
                        .any(|s| matches!(s, Shape::Text(t) if t.galley.text() == label)),
                    "frame {n}: no {label} button"
                );
            }
        }
    }

    #[test]
    fn the_hud_under_the_screen_takes_no_tap() {
        let info = info();
        let ctx = context();
        let mut hud = crate::Hud::default();
        let hud_info = crate::HudInfo::default();
        let mut run = |events: Vec<Event>| {
            let input = RawInput {
                screen_rect: Some(PHONE),
                events,
                ..RawInput::default()
            };
            let mut out = (Vec::new(), None);
            let mut output = ctx.run_ui(input, |ctx| {
                out.0 = hud.ui(ctx, &hud_info);
                out.1 = victory_ui(ctx, &info);
            });
            output.textures_delta.clear();
            out
        };
        for _ in 0..3 {
            run(vec![]);
        }
        // The debug toggle (top right) and the painting rail (left middle) as the HUD lays them.
        let toggle = pos2(PHONE.right() - EDGE - 14.0, EDGE + 14.0);
        let rail = pos2(EDGE + 20.0, PHONE.center().y - 48.0);
        for at in [toggle, rail] {
            let button = |pressed| Event::PointerButton {
                pos: at,
                button: PointerButton::Primary,
                pressed,
                modifiers: egui::Modifiers::NONE,
            };
            let (a, v) = run(vec![Event::PointerMoved(at), button(true)]);
            let (b, w) = run(vec![button(false)]);
            assert!(a.is_empty() && b.is_empty(), "the HUD acted at {at:?}");
            assert_eq!(v.or(w), None, "{at:?}");
        }
        assert!(!hud.debug, "the toggle stayed closed under the scrim");
    }

    #[test]
    fn a_short_screen_scrolls_the_panel_instead_of_cutting_it() {
        let info = info();
        let tiny = Rect::from_min_max(Pos2::ZERO, pos2(320.0, 200.0));
        let ctx = context();
        let rect = settle(&ctx, tiny, &info);
        assert!(
            tiny.shrink(EDGE - 0.5).contains_rect(rect),
            "{rect:?} leaves {tiny:?}"
        );
        assert!(
            rect.height() >= tiny.height() - 2.0 * EDGE - 1.0,
            "the panel takes the whole height and scrolls: {rect:?}"
        );
    }
}
