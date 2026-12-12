//! egui HUD, menus, victory screen and debug panel in the prototype's theme.
#![forbid(unsafe_code)]

mod game;
pub mod icons;
mod info;
pub mod menu;
mod notice;
pub mod replay;
pub mod screen;
pub mod theme;
mod victory;

use cl_model::world::{MAX_FREQUENCY, MIN_FREQUENCY};
use egui::{
    Align, Align2, Color32, CornerRadius, Frame, Id, Key, Layout, Margin, Order, Rect, RichText,
    Sense, Stroke, Ui, pos2, vec2,
};

pub use game::{
    ACTION_H, ActionSlot, ButtonText, GameAction, GameView, MIN_TOUCH, MatchInfo, SelectedTile,
    TreasuryLine, UnitLine, bar_rows, button_text, button_width, headline, status, tile_text,
    treasury_text,
};
pub use menu::{LevelChoice, LevelEntry, MainItem, Menu, MenuAction};
pub use screen::Screen;

pub use info::{
    ClickMode, FieldCount, HudAction, HudInfo, PIXEL_SCALES, Readout, Settings, Span, TileLine,
    TownCount, WoodCount, cover_label, tile_line, tiles_label,
};
pub use notice::{
    FADE_MS, Fact, MAX_NOTICES, MAX_STEP_MS, NOTICE_MS, Notice, Notices, ShownNotice, group,
    opacity,
};
pub use replay::{ReplayAction, ReplayInfo, ReplayPanel, TextSummary};
pub use victory::{
    COLUMNS, FactionTally, TOUCH, VictoryAction, VictoryCondition, VictoryInfo, panel_width,
    victory_ui,
};

/// Gap between every panel and the edge of the screen (`top:12px; left:12px` …).
const EDGE: f32 = 12.0;
/// Side of the debug toggle and of its icon.
const TOGGLE: f32 = 28.0;
const TOGGLE_ICON: f32 = 12.0;
/// Side of a painting-rail button, of its icon, and the gap between buttons.
const TOOL: f32 = 40.0;
const TOOL_ICON: f32 = 22.0;
const TOOL_GAP: f32 = 8.0;
/// Type sizes: labels, values and buttons, the hint.
const LABEL_PX: f32 = 9.0;
const BODY_PX: f32 = 11.0;
const HINT_PX: f32 = 10.0;
/// `.lbl { letter-spacing: .18em }` and the title's `.2em`, in points.
const LABEL_SPACING: f32 = LABEL_PX * 0.18;
const TITLE_SPACING: f32 = BODY_PX * 0.2;
/// `#readout { padding: … 12px }`, left and right.
const READOUT_PAD_X: i8 = 12;
/// `#readout { min-width: 150px }`.
const READOUT_MIN_W: f32 = 150.0;
/// The stats grid's `gap: 2px 14px`.
const STATS_GAP: [f32; 2] = [14.0, 2.0];
/// `margin-top: 7px` of the stats and of the tile line.
const BLOCK_GAP: f32 = 7.0;
/// `#controls { gap: 14px 22px }` and `.ctrl { gap: 8px }`.
const CONTROLS_GAP: [f32; 2] = [22.0, 14.0];
const CTRL_GAP: f32 = 8.0;
/// `padding: 4px 9px` of segment and plain buttons.
const BUTTON_PAD: [f32; 2] = [9.0, 4.0];
/// The size slider: `width: 150px; height: 16px`, a 2 px track and an 8 × 14 thumb.
const SLIDER_W: f32 = 150.0;
const SLIDER_H: f32 = 16.0;
const TRACK_H: f32 = 2.0;
const THUMB_W: f32 = 8.0;
const THUMB_H: f32 = 14.0;
/// `#freq-out { min-width: 62px }`, so the panel does not jump as the count grows a digit.
const FREQ_OUT_W: f32 = 62.0;
/// At or below this width the hint is dropped (`@media (max-width: 640px)`).
const NARROW: f32 = 640.0;
/// The hint at the end of the controls.
const HINT: &str = "drag to rotate · scroll to zoom · click a tile";
/// `#hint { letter-spacing: .06em }`.
const HINT_SPACING: f32 = 0.06;

/// The slider value under a pointer `x` points from the track's left edge. The thumb's centre
/// travels between half a thumb from either end, as a range input's does.
pub fn slider_value(x: f32, min: u8, max: u8) -> u8 {
    let travel = SLIDER_W - THUMB_W;
    let f = ((x - THUMB_W / 2.0) / travel).clamp(0.0, 1.0);
    let span = f32::from(max.saturating_sub(min));
    // `f * span` lies in `0..=span`, so the rounded step fits the range it came from.
    min.saturating_add((f * span).round() as u8)
}

/// Where the thumb's centre sits for `value`, in points from the track's left edge.
pub fn slider_x(value: u8, min: u8, max: u8) -> f32 {
    let f =
        f32::from(value.clamp(min, max.max(min)) - min) / f32::from(max.saturating_sub(min).max(1));
    THUMB_W / 2.0 + f * (SLIDER_W - THUMB_W)
}

/// One of the HUD's areas. It shows in full on the frame it appears, as the prototype's DOM panels
/// do: egui's fade-in would run on egui's clock, the page's `performance.now()`, and a clock that
/// stands still (the screenshot harness freezes it) would hold the HUD at a fraction of its
/// opacity for good (#127).
pub(crate) fn hud_area(name: &'static str) -> egui::Area {
    hud_area_with(Id::unique(name))
}

/// [`hud_area`] under an id built at run time, for areas of which there are several.
pub(crate) fn hud_area_with(id: Id) -> egui::Area {
    egui::Area::new(id).fade_in(false)
}

/// The panels' look: translucent fill, one-pixel line, square corners.
fn panel() -> Frame {
    Frame::new()
        .fill(theme::PANEL)
        .stroke(Stroke::new(1.0, theme::LINE))
        .corner_radius(CornerRadius::ZERO)
}

/// A `.lbl`: small, spaced, upper case, muted.
fn label(text: &str) -> RichText {
    RichText::new(text.to_uppercase())
        .size(LABEL_PX)
        .extra_letter_spacing(LABEL_SPACING)
        .color(theme::MUTED)
}

/// The prototype's `segment`: a row of buttons inside one border, the current one gold. Returns
/// the value picked this frame, if it differs from `current`.
fn segment<T: Copy + PartialEq>(ui: &mut Ui, items: &[(&str, T)], current: T) -> Option<T> {
    let mut picked = None;
    panel().fill(Color32::TRANSPARENT).show(ui, |ui| {
        ui.spacing_mut().item_spacing.x = 0.0;
        ui.spacing_mut().button_padding = BUTTON_PAD.into();
        ui.horizontal(|ui| {
            for (i, (text, value)) in items.iter().enumerate() {
                let on = *value == current;
                let (fill, ink) = if on {
                    (theme::GOLD, theme::INK)
                } else {
                    (Color32::TRANSPARENT, theme::MUTED)
                };
                let mut rich = RichText::new(*text).size(BODY_PX);
                // Pressed text is fixed; the rest takes the theme's hover colour.
                if on {
                    rich = rich.color(ink);
                }
                let r = ui.add(
                    egui::Button::new(rich)
                        .fill(fill)
                        .stroke(Stroke::NONE)
                        .corner_radius(CornerRadius::ZERO),
                );
                if i + 1 < items.len() {
                    // `border-right: 1px solid var(--line)` between buttons.
                    let x = r.rect.right();
                    ui.painter()
                        .vline(x, r.rect.y_range(), Stroke::new(1.0, theme::LINE));
                }
                if r.clicked() && !on {
                    picked = Some(*value);
                }
            }
        });
    });
    picked
}

/// An `Off / On` segment.
fn toggle(ui: &mut Ui, on: bool) -> Option<bool> {
    segment(ui, &[("Off", false), ("On", true)], on)
}

/// A `.btn`.
fn button(ui: &mut Ui, text: &str) -> bool {
    ui.scope(|ui| {
        ui.spacing_mut().button_padding = BUTTON_PAD.into();
        ui.add(
            egui::Button::new(RichText::new(text).size(BODY_PX))
                .fill(Color32::TRANSPARENT)
                .corner_radius(CornerRadius::ZERO),
        )
        .clicked()
    })
    .inner
}

/// Lays out one group of the controls the way the prototype's `flex-wrap: wrap` does: a group that
/// would not fit the rest of the row starts the next one. egui learns a group's width only by
/// laying it out, so the width from the previous frame decides; the first frame lays everything on
/// one row and the second settles.
fn flow<R>(ui: &mut Ui, key: &str, add: impl FnOnce(&mut Ui) -> R) -> R {
    let id = ui.scope_id().with(("flow", key));
    let width = ui.data(|d| d.get_temp::<f32>(id)).unwrap_or(0.0);
    if ui.available_size_before_wrap().x < width {
        ui.end_row();
    }
    let response = ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = CTRL_GAP;
        add(ui)
    });
    let width = response.response.rect.width();
    ui.data_mut(|d| d.insert_temp(id, width));
    response.inner
}

/// One `.ctrl`: a label and its widget, eight points apart.
fn ctrl<R>(ui: &mut Ui, name: &str, add: impl FnOnce(&mut Ui) -> R) -> R {
    flow(ui, name, |ui| {
        ui.label(label(name));
        add(ui)
    })
}

/// The hint, pushed to the end of whichever row it lands on (`margin-left: auto`).
fn hint(ui: &mut Ui) {
    let id = ui.scope_id().with("hint");
    let width = ui.data(|d| d.get_temp::<f32>(id)).unwrap_or(0.0);
    if ui.available_size_before_wrap().x < width {
        ui.end_row();
    }
    let room = ui.available_size_before_wrap().x.max(width);
    let text = RichText::new(HINT)
        .size(HINT_PX)
        .extra_letter_spacing(HINT_PX * HINT_SPACING)
        .color(theme::MUTED);
    let inner = ui.allocate_ui_with_layout(
        vec2(room, SLIDER_H),
        Layout::right_to_left(Align::Center),
        |ui| ui.label(text).rect.width(),
    );
    ui.data_mut(|d| d.insert_temp(id, inner.inner));
}

/// The size slider: a 2 px track and a gold 8 × 14 thumb. Dragging, clicking and the arrow keys
/// move it one frequency at a time. Returns the new value when it changed.
fn size_slider(ui: &mut Ui, value: u8) -> Option<u8> {
    let (rect, response) =
        ui.allocate_exact_size(vec2(SLIDER_W, SLIDER_H), Sense::click_and_drag());
    let response = response.on_hover_text("Hex size — drag right for more, smaller tiles");
    let mut next = value;
    if let Some(p) = response.interact_pointer_pos() {
        next = slider_value(p.x - rect.left(), MIN_FREQUENCY, MAX_FREQUENCY);
    }
    if response.has_focus() {
        ui.input(|i| {
            if i.key_pressed(Key::ArrowLeft) || i.key_pressed(Key::ArrowDown) {
                next = next.saturating_sub(1).max(MIN_FREQUENCY);
            }
            if i.key_pressed(Key::ArrowRight) || i.key_pressed(Key::ArrowUp) {
                next = (next + 1).min(MAX_FREQUENCY);
            }
        });
    }
    let painter = ui.painter();
    let mid = rect.center().y;
    painter.rect_filled(
        Rect::from_min_max(
            pos2(rect.left(), mid - TRACK_H / 2.0),
            pos2(rect.right(), mid + TRACK_H / 2.0),
        ),
        0.0,
        theme::LINE,
    );
    let cx = rect.left() + slider_x(next, MIN_FREQUENCY, MAX_FREQUENCY);
    painter.rect_filled(
        Rect::from_center_size(pos2(cx, mid), vec2(THUMB_W, THUMB_H)),
        0.0,
        theme::GOLD,
    );
    if response.has_focus() {
        painter.rect_stroke(
            rect.expand(3.0),
            0.0,
            Stroke::new(2.0, theme::TEAL),
            egui::StrokeKind::Outside,
        );
    }
    (next != value).then_some(next)
}

/// A square icon button: the debug toggle and the painting rail. Pressed is gold with dark ink,
/// otherwise the panel fill with a muted icon that brightens on hover.
fn icon_button(
    ui: &mut Ui,
    side: f32,
    icon_side: f32,
    icon: &[icons::Block],
    on: bool,
) -> egui::Response {
    let (rect, response) = ui.allocate_exact_size(vec2(side, side), Sense::click());
    let (fill, line, ink) = if on {
        (theme::GOLD, theme::GOLD, theme::INK)
    } else if response.hovered() {
        (theme::PANEL, theme::MUTED, theme::TEXT)
    } else {
        (theme::PANEL, theme::LINE, theme::MUTED)
    };
    let painter = ui.painter();
    painter.rect(
        rect,
        0.0,
        fill,
        Stroke::new(1.0, line),
        egui::StrokeKind::Inside,
    );
    let icon_rect = Rect::from_center_size(rect.center(), vec2(icon_side, icon_side));
    icons::paint(painter, icon_rect, icon, ink);
    response
}

/// Whether `pos` lies on one of the HUD's panels or buttons as they were laid out in the last pass.
/// The app asks this of a press as it arrives, before the pass that would bring egui's own pointer
/// up to date. The HUD is drawn only in areas; the background layer under them is the bare screen,
/// which belongs to the planet.
pub fn covers(ctx: &egui::Context, pos: egui::Pos2) -> bool {
    ctx.layer_id_at(pos)
        .is_some_and(|layer| layer.order != Order::Background)
}

/// The top-left readout, the bottom controls, the painting rail and the debug toggle, mirroring
/// the prototype's `#readout`, `#controls`, `#tools` and `#dbg`.
#[derive(Debug, Default)]
pub struct Hud {
    /// Whether the instrumentation panels are open. They start hidden, as in the prototype.
    pub debug: bool,
    /// The replay viewer's window, opened by the toggle beside the debug one.
    pub replay: ReplayPanel,
}

impl Hud {
    /// Draws the HUD and returns what the app should apply, in the order the controls were used.
    ///
    /// In a match the painting rail is hidden and the debug panel's world tools are off: a tap
    /// selects a tile instead of painting it, and the match's world is not the sandbox's to edit.
    /// The game panels give way to the open debug panels, which are drawn first so their places
    /// this frame are known, and are hidden while the replay window is open: the scene then shows
    /// the replay's world, not the match's.
    pub fn ui(&mut self, ctx: &egui::Context, info: &HudInfo) -> Vec<HudAction> {
        let mut actions = Vec::new();
        let playing = matches!(info.game, MatchInfo::Playing(_));
        self.toggle_ui(ctx);
        if !playing {
            rail_ui(ctx, info.settings.mode, &mut actions);
        }
        let (mut above, mut below) = (None, None);
        if self.debug {
            readout_ui(ctx, info);
            controls_ui(ctx, info, playing, &mut actions);
            ctx.memory(|m| {
                below = m.area_rect(readout_id());
                above = m.area_rect(controls_id()).map(|r| r.top());
            });
        }
        if !self.replay_open()
            && let Some((view, placed)) = game::game_ui(ctx, &info.game, above, below, &mut actions)
        {
            let screen = ctx.content_rect();
            let room = notice::Room::between(screen, placed.status, placed.bar, above);
            // The corner toggles and the readout stay clear: the stack stops above whichever it
            // would meet. The MENU button under the toggles, drawn after the HUD, is passed by
            // narrowing the notices to its last place.
            let (avoid, beside): (Vec<Rect>, Vec<Rect>) = ctx.memory(|m| {
                (
                    [m.area_rect(toggle_id()), below]
                        .into_iter()
                        .flatten()
                        .collect(),
                    m.area_rect(menu::button_id()).into_iter().collect(),
                )
            });
            notice::notices_ui(
                ctx,
                view,
                &info.notices,
                room,
                &avoid,
                &beside,
                &mut actions,
            );
        }
        actions
    }

    /// Whether the replay window is on screen: its toggle is on and the debug panels it rides
    /// with are open. Closing either closes the viewer.
    pub fn replay_open(&self) -> bool {
        self.debug && self.replay.open
    }

    /// Draws the replay window when [`Hud::replay_open`], in the same pass as [`Hud::ui`]. `info`
    /// is `None` while no recording is loaded. Kept apart from [`HudAction`], which stays a plain
    /// copyable value while a replay action can carry a whole recording's text.
    pub fn replay_ui(
        &mut self,
        ctx: &egui::Context,
        info: Option<&ReplayInfo>,
    ) -> Option<ReplayAction> {
        if !self.replay_open() {
            return None;
        }
        self.replay.ui(ctx, info)
    }

    fn toggle_ui(&mut self, ctx: &egui::Context) {
        hud_area(TOGGLE_AREA)
            .order(Order::Foreground)
            .anchor(Align2::RIGHT_TOP, vec2(-EDGE, EDGE))
            .show(ctx, |ui| {
                ui.horizontal(|ui| {
                    // The replay toggle rides with the debug panels: the prototype has no such
                    // button, so the default screen keeps its exact look.
                    if self.debug {
                        let replay = egui::Button::selectable(self.replay.open, "REPLAY")
                            .min_size(vec2(TOGGLE, TOGGLE));
                        if ui.add(replay).on_hover_text("Replay viewer").clicked() {
                            self.replay.open = !self.replay.open;
                        }
                    }
                    let response = icon_button(ui, TOGGLE, TOGGLE_ICON, &icons::MENU, self.debug)
                        .on_hover_text("Debug panel");
                    if response.clicked() {
                        self.debug = !self.debug;
                    }
                });
            });
    }
}

/// The painting rail: always on screen, beside both panels rather than under them.
fn rail_ui(ctx: &egui::Context, mode: ClickMode, actions: &mut Vec<HudAction>) {
    hud_area("tools")
        .order(Order::Foreground)
        .anchor(Align2::LEFT_CENTER, vec2(EDGE, 0.0))
        .show(ctx, |ui| {
            ui.spacing_mut().item_spacing.y = TOOL_GAP;
            for m in ClickMode::RAIL {
                let icon: &[icons::Block] = match m {
                    ClickMode::Fields => &icons::FIELDS,
                    ClickMode::Forest => &icons::FOREST,
                    _ => &icons::TOWN,
                };
                let response =
                    icon_button(ui, TOOL, TOOL_ICON, icon, m == mode).on_hover_text(m.rail_title());
                // Pressing the mode that is already on keeps it on: the rail picks, it does not
                // toggle.
                if response.clicked() && m != mode {
                    actions.push(HudAction::SetMode(m));
                }
            }
        });
}

/// Area of the debug toggle, and of the replay toggle beside it.
fn toggle_id() -> Id {
    Id::unique(TOGGLE_AREA)
}
const TOGGLE_AREA: &str = "debug-toggle";

/// Area of the debug readout.
fn readout_id() -> Id {
    Id::unique(READOUT_AREA)
}
const READOUT_AREA: &str = "readout";

/// Area of the debug controls.
fn controls_id() -> Id {
    Id::unique(CONTROLS_AREA)
}
const CONTROLS_AREA: &str = "controls";

/// The readout: title, stats grid and tile line.
fn readout_ui(ctx: &egui::Context, info: &HudInfo) {
    hud_area(READOUT_AREA)
        .anchor(Align2::LEFT_TOP, vec2(EDGE, EDGE))
        .show(ctx, |ui| {
            let frame = panel()
                .inner_margin(Margin {
                    left: READOUT_PAD_X,
                    right: READOUT_PAD_X,
                    top: 9,
                    bottom: 10,
                })
                .show(ui, |ui| {
                    ui.set_min_width(READOUT_MIN_W);
                    ui.spacing_mut().item_spacing.y = 0.0;
                    // A row is one line of text, as the prototype's are: nothing here is a
                    // control, and egui would otherwise hold each row to a button's height.
                    ui.spacing_mut().interact_size.y = 0.0;
                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = 0.0;
                        ui.label(
                            RichText::new("CLAIM LANDS")
                                .size(BODY_PX)
                                .extra_letter_spacing(TITLE_SPACING)
                                .color(theme::TEXT),
                        );
                        ui.label(
                            RichText::new(format!(" / {}", info.build))
                                .size(BODY_PX)
                                .color(theme::MUTED),
                        );
                    });
                    ui.add_space(BLOCK_GAP);
                    egui::Grid::new("stats")
                        .num_columns(2)
                        .spacing(STATS_GAP)
                        .show(ui, |ui| {
                            let row = |ui: &mut Ui, k: &str, v: String| {
                                ui.label(label(k));
                                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                    ui.label(RichText::new(v).size(BODY_PX).color(theme::GOLD));
                                });
                                ui.end_row();
                            };
                            for (k, v) in info.readout.rows() {
                                row(ui, k, v);
                            }
                            // Not in the prototype: which world this is and how big the render
                            // target came out, the two numbers a screenshot needs to be reproduced.
                            row(ui, "Seed", format!("{} @ n{}", info.seed, info.frequency));
                            row(ui, "Target", format!("{}x{}", info.target.0, info.target.1));
                        });
                    ui.add_space(BLOCK_GAP);
                    let rule = ui.cursor().top();
                    ui.add_space(BLOCK_GAP);
                    // One line, never wrapped: the panel widens to it, as a shrink-to-fit box
                    // does.
                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = 0.0;
                        for span in tile_line(info.tile.as_ref()) {
                            let color = if span.muted {
                                theme::MUTED
                            } else {
                                theme::TEAL
                            };
                            ui.label(RichText::new(span.text).size(BODY_PX).color(color));
                        }
                    });
                    rule
                });
            // `border-top` of the tile line, across the panel's final width inside its padding.
            let inside = frame
                .response
                .rect
                .shrink2(vec2(f32::from(READOUT_PAD_X) + 1.0, 0.0));
            ui.painter()
                .hline(inside.x_range(), frame.inner, Stroke::new(1.0, theme::LINE));
        });
}

/// The bottom controls: size, pixel size, the four toggles, the click mode and the three resets.
/// During a match (`playing`) the size, the click mode and the resets are shown but off.
fn controls_ui(ctx: &egui::Context, info: &HudInfo, playing: bool, actions: &mut Vec<HudAction>) {
    let screen = ctx.content_rect();
    let s = info.settings;
    hud_area(CONTROLS_AREA)
        .anchor(Align2::LEFT_BOTTOM, vec2(EDGE, -EDGE))
        .show(ctx, |ui| {
            panel()
                .inner_margin(Margin::symmetric(12, 10))
                .show(ui, |ui| {
                    // `left: 12px; right: 12px`: the panel spans the screen less both gutters, its
                    // border and its padding.
                    let width = (screen.width() - 2.0 * EDGE - 2.0 * 12.0 - 2.0).max(0.0);
                    ui.set_width(width);
                    ui.spacing_mut().item_spacing = CONTROLS_GAP.into();
                    ui.horizontal_wrapped(|ui| {
                        ctrl(ui, "Hex size", |ui| {
                            ui.add_enabled_ui(!playing, |ui| {
                                let mut shown = info.frequency;
                                if let Some(n) = size_slider(ui, info.frequency) {
                                    shown = n;
                                    actions.push(HudAction::SetFrequency(n));
                                }
                                ui.allocate_ui(vec2(FREQ_OUT_W, SLIDER_H), |ui| {
                                    ui.spacing_mut().item_spacing.x = 0.0;
                                    ui.label(
                                        RichText::new(tiles_label(shown))
                                            .size(BODY_PX)
                                            .color(theme::GOLD),
                                    );
                                    ui.label(
                                        RichText::new(" tiles").size(BODY_PX).color(theme::MUTED),
                                    );
                                });
                            });
                        });
                        ctrl(ui, "Pixel size", |ui| {
                            let items: Vec<(String, u32)> =
                                PIXEL_SCALES.iter().map(|&p| (format!("{p}×"), p)).collect();
                            let items: Vec<(&str, u32)> =
                                items.iter().map(|(t, p)| (t.as_str(), *p)).collect();
                            if let Some(p) = segment(ui, &items, s.pixel_scale) {
                                actions.push(HudAction::SetPixelScale(p));
                            }
                        });
                        let toggles: [(&str, bool, fn(bool) -> HudAction); 4] = [
                            ("Air", s.air, HudAction::SetAir),
                            ("Clouds", s.clouds, HudAction::SetClouds),
                            ("Edges", s.edges, HudAction::SetEdges),
                            ("Drift", s.drift, HudAction::SetDrift),
                        ];
                        for (name, on, make) in toggles {
                            ctrl(ui, name, |ui| {
                                if let Some(v) = toggle(ui, on) {
                                    actions.push(make(v));
                                }
                            });
                        }
                        ctrl(ui, "Click", |ui| {
                            ui.add_enabled_ui(!playing, |ui| {
                                let items: Vec<(&str, ClickMode)> =
                                    ClickMode::ALL.iter().map(|&m| (m.label(), m)).collect();
                                if let Some(m) = segment(ui, &items, s.mode) {
                                    actions.push(HudAction::SetMode(m));
                                }
                            });
                        });
                        flow(ui, "resets", |ui| {
                            ui.add_enabled_ui(!playing, |ui| {
                                if button(ui, "New continents") {
                                    actions.push(HudAction::NewContinents);
                                }
                                if button(ui, "Clear territory") {
                                    actions.push(HudAction::ClearTerritory);
                                }
                                if button(ui, "Clear cover") {
                                    actions.push(HudAction::ClearCover);
                                }
                            });
                        });
                        if screen.width() > NARROW {
                            hint(ui);
                        }
                    });
                });
        });
}

#[cfg(test)]
#[allow(clippy::pedantic)]
mod tests {
    use super::*;
    use egui::{Event, PointerButton, Pos2, RawInput, Shape};

    const SCREEN: Rect = Rect::from_min_max(Pos2::ZERO, pos2(1000.0, 700.0));

    /// One frame with `events`, returning the HUD's actions.
    fn frame(
        ctx: &egui::Context,
        hud: &mut Hud,
        info: &HudInfo,
        events: Vec<Event>,
    ) -> Vec<HudAction> {
        let input = RawInput {
            screen_rect: Some(SCREEN),
            events,
            ..RawInput::default()
        };
        let mut actions = Vec::new();
        let mut output = ctx.run_ui(input, |ctx| actions = hud.ui(ctx, info));
        // No renderer takes the font atlas here.
        output.textures_delta.clear();
        actions
    }

    /// A left click at `at`, after two quiet frames so every area has been sized and placed.
    fn click(ctx: &egui::Context, hud: &mut Hud, info: &HudInfo, at: Pos2) -> Vec<HudAction> {
        let mut actions = Vec::new();
        for _ in 0..2 {
            actions.extend(frame(ctx, hud, info, vec![]));
        }
        let button = |pressed| Event::PointerButton {
            pos: at,
            button: PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::NONE,
        };
        actions.extend(frame(
            ctx,
            hud,
            info,
            vec![Event::PointerMoved(at), button(true)],
        ));
        actions.extend(frame(ctx, hud, info, vec![button(false)]));
        actions
    }

    fn context() -> egui::Context {
        let ctx = egui::Context::default();
        theme::apply(&ctx);
        ctx
    }

    /// One frame at `time` seconds on egui's clock, returning every shape the HUD painted.
    fn painted(ctx: &egui::Context, hud: &mut Hud, info: &HudInfo, time: f64) -> Vec<Shape> {
        let input = RawInput {
            screen_rect: Some(SCREEN),
            time: Some(time),
            ..RawInput::default()
        };
        let mut output = ctx.run_ui(input, |ctx| {
            hud.ui(ctx, info);
        });
        output.textures_delta.clear();
        fn flatten(shape: Shape, out: &mut Vec<Shape>) {
            match shape {
                Shape::Vec(shapes) => shapes.into_iter().for_each(|s| flatten(s, out)),
                other => out.push(other),
            }
        }
        let mut shapes = Vec::new();
        for clipped in output.shapes {
            flatten(clipped.shape, &mut shapes);
        }
        shapes
    }

    /// Asserts that every shape is painted at the theme's own strength: no fill, line or text
    /// scaled down by an area's opacity.
    fn assert_full_strength(shapes: &[Shape], when: &str) {
        assert_full_strength_with(shapes, &[], when);
    }

    /// [`assert_full_strength`], with `extra` colours the shapes may also be painted in.
    fn assert_full_strength_with(shapes: &[Shape], extra: &[Color32], when: &str) {
        let inks = [theme::MUTED, theme::INK, theme::TEXT];
        let icon_alphas = [1.0, icons::FIELD_BACK, icons::SECOND];
        let mut palette = vec![
            Color32::TRANSPARENT,
            theme::PANEL,
            theme::LINE,
            theme::MUTED,
            theme::TEXT,
            theme::GOLD,
            theme::INK,
        ];
        for ink in inks {
            palette.extend(icon_alphas.map(|a| ink.gamma_multiply(a)));
        }
        palette.extend_from_slice(extra);
        for shape in shapes {
            match shape {
                Shape::Rect(r) => {
                    assert!(
                        palette.contains(&r.fill),
                        "{when}: fill {:?} in {r:?}",
                        r.fill
                    );
                    assert!(
                        palette.contains(&r.stroke.color),
                        "{when}: line {:?} in {r:?}",
                        r.stroke.color
                    );
                }
                Shape::Text(t) => {
                    assert_eq!(t.opacity_factor, 1.0, "{when}: text {:?}", t.galley.text());
                }
                Shape::LineSegment { stroke, .. } => {
                    assert!(palette.contains(&stroke.color), "{when}: line {stroke:?}");
                }
                _ => {}
            }
        }
    }

    /// How many rectangles are filled with the panel colour.
    fn panels(shapes: &[Shape]) -> usize {
        shapes
            .iter()
            .filter(|s| matches!(s, Shape::Rect(r) if r.fill == theme::PANEL))
            .count()
    }

    #[test]
    fn the_hud_is_drawn_at_full_strength_from_its_first_frame() {
        // The prototype's panels are DOM boxes that show at once. egui's clock is the page's
        // `performance.now()`, which the screenshot harness freezes, so a fade-in keyed on it
        // would never finish there; every frame here is at the same instant. An area's first
        // frame is egui's invisible sizing pass; from the next one on it must be at full strength.
        let ctx = context();
        let mut hud = Hud::default();
        let info = HudInfo::default();
        let mut shapes = Vec::new();
        for n in 0..3 {
            shapes = painted(&ctx, &mut hud, &info, 0.0);
            assert_full_strength(&shapes, &format!("closed, frame {n}"));
        }
        // The toggle and two of the rail's buttons; the third is pressed, in gold.
        assert_eq!(panels(&shapes), 3, "{shapes:?}");
        hud.debug = true;
        for n in 0..3 {
            shapes = painted(&ctx, &mut hud, &info, 0.0);
            assert_full_strength(&shapes, &format!("open, frame {n}"));
        }
        // The readout and the controls join the rail; the open toggle turns gold.
        assert_eq!(panels(&shapes), 4, "{shapes:?}");
    }

    #[test]
    fn the_panels_start_hidden_and_the_toggle_opens_and_closes_them() {
        let ctx = context();
        let mut hud = Hud::default();
        let info = HudInfo::default();
        assert!(!hud.debug, "instrumentation is hidden until asked for");
        // The toggle is 28 points square, 12 in from the top right corner.
        let toggle = pos2(SCREEN.right() - EDGE - TOGGLE / 2.0, EDGE + TOGGLE / 2.0);
        let actions = click(&ctx, &mut hud, &info, toggle);
        assert!(hud.debug);
        assert!(
            actions.is_empty(),
            "opening the panel is the HUD's own state: {actions:?}"
        );
        click(&ctx, &mut hud, &info, toggle);
        assert!(!hud.debug);
    }

    #[test]
    fn an_open_panel_draws_without_acting() {
        let ctx = context();
        let mut hud = Hud {
            debug: true,
            ..Hud::default()
        };
        let info = HudInfo {
            tile: Some(TileLine {
                id: cl_model::TileId(5),
                land: true,
                pentagon: false,
                cover: cl_model::Cover::Forest,
                claimed: true,
            }),
            frequency: 8,
            ..HudInfo::default()
        };
        for _ in 0..3 {
            assert!(frame(&ctx, &mut hud, &info, vec![]).is_empty());
        }
    }

    #[test]
    fn r_stat_02_the_replay_viewer_closes_with_the_debug_panels() {
        let mut hud = Hud::default();
        hud.replay.open = true;
        assert!(!hud.replay_open(), "the toggle rides with the debug panels");
        hud.debug = true;
        assert!(hud.replay_open());
        let ctx = context();
        hud.debug = false;
        let mut output = ctx.run_ui(RawInput::default(), |ctx| {
            assert_eq!(hud.replay_ui(ctx, None), None);
        });
        output.textures_delta.clear();
        assert!(
            !covers(&ctx, pos2(SCREEN.right() - 40.0, SCREEN.bottom() - 40.0)),
            "nothing drawn"
        );
    }

    #[test]
    fn the_hud_covers_its_panels_and_buttons_and_nothing_else() {
        let ctx = context();
        let mut hud = Hud::default();
        let info = HudInfo::default();
        for _ in 0..2 {
            frame(&ctx, &mut hud, &info, vec![]);
        }
        let toggle = pos2(SCREEN.right() - EDGE - TOGGLE / 2.0, EDGE + TOGGLE / 2.0);
        let rail = pos2(EDGE + TOOL / 2.0, SCREEN.center().y);
        let readout = pos2(EDGE + 20.0, EDGE + 20.0);
        let controls = pos2(SCREEN.center().x, SCREEN.bottom() - EDGE - 5.0);
        assert!(covers(&ctx, toggle));
        assert!(covers(&ctx, rail));
        assert!(!covers(&ctx, SCREEN.center()), "the planet");
        assert!(!covers(&ctx, readout), "closed panels cover nothing");
        assert!(!covers(&ctx, controls));
        hud.debug = true;
        for _ in 0..2 {
            frame(&ctx, &mut hud, &info, vec![]);
        }
        assert!(covers(&ctx, readout));
        assert!(covers(&ctx, controls));
        assert!(!covers(&ctx, SCREEN.center()));
    }

    #[test]
    fn the_rail_picks_its_mode_and_ignores_the_current_one() {
        let ctx = context();
        let mut hud = Hud::default();
        let info = HudInfo::default();
        assert_eq!(info.settings.mode, ClickMode::Houses);
        // Three 40-point buttons 8 apart, centred on the left edge.
        let height = 3.0 * TOOL + 2.0 * TOOL_GAP;
        let top = SCREEN.center().y - height / 2.0;
        let centre = |k: f32| pos2(EDGE + TOOL / 2.0, top + k * (TOOL + TOOL_GAP) + TOOL / 2.0);
        assert_eq!(
            click(&ctx, &mut hud, &info, centre(0.0)),
            [HudAction::SetMode(ClickMode::Fields)]
        );
        assert_eq!(
            click(&ctx, &mut hud, &info, centre(1.0)),
            [HudAction::SetMode(ClickMode::Forest)]
        );
        assert!(
            click(&ctx, &mut hud, &info, centre(2.0)).is_empty(),
            "houses is already the mode"
        );
    }

    fn playing(slots: [ActionSlot; 6]) -> HudInfo {
        HudInfo {
            game: MatchInfo::Playing(Box::new(GameView {
                faction: cl_model::Faction::Red,
                turn: 2,
                human: true,
                winner: None,
                tints: [[180, 78, 54], [215, 181, 67], [76, 129, 58], [76, 146, 178]],
                treasury: Some(TreasuryLine {
                    owner: cl_model::Faction::Red,
                    gold: 4,
                    wheat: 9,
                }),
                tile: None,
                slots,
            })),
            ..HudInfo::default()
        }
    }

    fn slots(enabled: &[GameAction]) -> [ActionSlot; 6] {
        GameAction::ALL.map(|action| ActionSlot {
            action,
            enabled: enabled.contains(&action),
            cost: action.is_purchase().then_some(2),
        })
    }

    /// The rect of a laid-out area, after two quiet frames on `screen`.
    fn area(ctx: &egui::Context, hud: &mut Hud, info: &HudInfo, screen: Rect, id: Id) -> Rect {
        for _ in 0..3 {
            let input = RawInput {
                screen_rect: Some(screen),
                ..RawInput::default()
            };
            let mut output = ctx.run_ui(input, |ctx| {
                hud.ui(ctx, info);
            });
            output.textures_delta.clear();
        }
        ctx.memory(|m| m.area_rect(id)).expect("laid out")
    }

    /// The centre of the button for `action` in a one-row bar on [`SCREEN`].
    fn bar_button(ctx: &egui::Context, hud: &mut Hud, info: &HudInfo, action: GameAction) -> Pos2 {
        let bar = area(ctx, hud, info, SCREEN, game::bar_id());
        let mut x = bar.left() + game::BAR_PAD + 1.0;
        for a in GameAction::ALL {
            if a == action {
                return pos2(x + button_width(a) / 2.0, bar.center().y);
            }
            x += button_width(a) + game::BAR_GAP;
        }
        unreachable!()
    }

    #[test]
    fn enabled_game_buttons_emit_their_action_and_disabled_ones_nothing() {
        let ctx = context();
        let mut hud = Hud::default();
        let info = playing(slots(&[GameAction::BuildField, GameAction::EndTurn]));
        for action in GameAction::ALL {
            let at = bar_button(&ctx, &mut hud, &info, action);
            assert!(covers(&ctx, at), "{action:?} belongs to the HUD, on or off");
            let got = click(&ctx, &mut hud, &info, at);
            if matches!(action, GameAction::BuildField | GameAction::EndTurn) {
                assert_eq!(got, [HudAction::Game(action)], "{action:?}");
            } else {
                assert!(got.is_empty(), "{action:?} is off: {got:?}");
            }
        }
    }

    #[test]
    fn in_a_match_the_rail_is_hidden_and_the_world_tools_are_off() {
        let ctx = context();
        let mut hud = Hud {
            debug: true,
            ..Hud::default()
        };
        let info = playing(slots(&GameAction::ALL));
        let rail = pos2(EDGE + TOOL / 2.0, SCREEN.center().y);
        area(&ctx, &mut hud, &info, SCREEN, game::bar_id());
        assert!(!covers(&ctx, rail), "no painting in a match");
        // The resets sit at the start of the controls' last row: a click there does nothing.
        let controls = ctx.memory(|m| m.area_rect(controls_id())).unwrap();
        for x in (0..40).map(|i| controls.left() + 20.0 + i as f32 * 20.0) {
            let got = click(&ctx, &mut hud, &info, pos2(x, controls.bottom() - 18.0));
            assert!(
                got.iter().all(|a| !matches!(
                    a,
                    HudAction::NewContinents
                        | HudAction::ClearTerritory
                        | HudAction::ClearCover
                        | HudAction::SetFrequency(_)
                        | HudAction::SetMode(_)
                )),
                "{got:?} at {x}"
            );
        }
    }

    /// The rect of an area drawn in the last frame: the game's are in the foreground, the debug
    /// panels in the middle.
    fn shown(ctx: &egui::Context, id: Id) -> Option<Rect> {
        let order = if id == readout_id() || id == controls_id() {
            Order::Middle
        } else {
            Order::Foreground
        };
        let layer = egui::LayerId::new(order, id);
        ctx.memory(|m| {
            m.areas()
                .visible_last_frame(&layer)
                .then(|| m.area_rect(id))
                .flatten()
        })
    }

    #[test]
    fn the_game_panels_never_overlap_the_debug_panels() {
        let phone = Rect::from_min_size(Pos2::ZERO, vec2(390.0, 844.0));
        let small = Rect::from_min_size(Pos2::ZERO, vec2(360.0, 740.0));
        let sideways = Rect::from_min_size(Pos2::ZERO, vec2(844.0, 390.0));
        let desktop = Rect::from_min_size(Pos2::ZERO, vec2(1280.0, 800.0));
        for screen in [SCREEN, phone, small, desktop, sideways] {
            for debug in [false, true] {
                let ctx = context();
                let mut hud = Hud {
                    debug,
                    ..Hud::default()
                };
                let info = playing(slots(&GameAction::ALL));
                area(&ctx, &mut hud, &info, screen, game::bar_id());
                let bar = shown(&ctx, game::bar_id());
                let status = shown(&ctx, game::status_id());
                if !debug || screen != sideways {
                    assert!(bar.is_some() && status.is_some(), "{screen:?} {debug}");
                }
                let content = screen.shrink(EDGE - 0.5);
                // The toggle, and beside it the replay toggle while the debug panels are open.
                let toggle = shown(&ctx, toggle_id()).unwrap();
                let mut panels = vec![toggle];
                if debug {
                    panels.extend([readout_id(), controls_id()].map(|id| shown(&ctx, id).unwrap()));
                }
                for game in [bar, status].into_iter().flatten() {
                    assert!(
                        content.contains_rect(game),
                        "{screen:?}: {game:?} off screen"
                    );
                    for panel in &panels {
                        assert!(!panel.intersects(game), "{screen:?}: {game:?} on {panel:?}");
                    }
                }
                if let (Some(bar), Some(status)) = (bar, status) {
                    assert!(!bar.intersects(status), "{screen:?}");
                }
            }
        }
    }

    #[test]
    fn the_game_hud_is_drawn_at_full_strength_from_its_first_frame() {
        // As the debug panels (#127): the status panel and the bar show in full on a clock that
        // stands still, with the debug panels open or closed.
        let match_info = playing(slots(&[GameAction::BuildField, GameAction::EndTurn]));
        let MatchInfo::Playing(view) = &match_info.game else {
            unreachable!()
        };
        let mut extra: Vec<Color32> = view
            .tints
            .iter()
            .map(|&[r, g, b]| Color32::from_rgb(r, g, b))
            .collect();
        extra.push(theme::MUTED.gamma_multiply(game::DISABLED_ALPHA));
        // In a match the debug panel's world tools are drawn off, at egui's disabled strength.
        let off = context().global_style().visuals.disabled_alpha();
        let tools = [
            theme::LINE,
            theme::GOLD,
            theme::MUTED,
            theme::TEXT,
            theme::INK,
        ];
        extra.extend(tools.map(|c| c.gamma_multiply(off)));
        for debug in [false, true] {
            let ctx = context();
            let mut hud = Hud {
                debug,
                ..Hud::default()
            };
            for n in 0..3 {
                let shapes = painted(&ctx, &mut hud, &match_info, 0.0);
                assert_full_strength_with(&shapes, &extra, &format!("debug {debug}, frame {n}"));
            }
            assert!(shown(&ctx, game::bar_id()).is_some(), "debug {debug}");
            assert!(shown(&ctx, game::status_id()).is_some(), "debug {debug}");
        }
    }

    #[test]
    fn r_stat_02_the_game_panels_give_way_to_the_replay_window() {
        // A replay on screen shows the replay's world, not the match's: nothing of the match may
        // be read or pressed over it.
        let ctx = context();
        let mut hud = Hud {
            debug: true,
            ..Hud::default()
        };
        let info = playing(slots(&GameAction::ALL));
        let end_turn = bar_button(&ctx, &mut hud, &info, GameAction::EndTurn);
        assert_eq!(
            click(&ctx, &mut hud, &info, end_turn),
            [HudAction::Game(GameAction::EndTurn)]
        );
        hud.replay.open = true;
        let got = click(&ctx, &mut hud, &info, end_turn);
        assert!(got.is_empty(), "{got:?}");
        assert_eq!(shown(&ctx, game::bar_id()), None);
        assert_eq!(shown(&ctx, game::status_id()), None);
    }

    /// [`playing`] with `n` notices on screen, newest first: the even ones name a tile, the odd
    /// ones do not, and every line is long enough to fill a phone's width.
    fn with_notices(n: usize) -> HudInfo {
        let mut info = playing(slots(&GameAction::ALL));
        info.notices = (0..n)
            .map(|i| ShownNotice {
                notice: Notice {
                    faction: cl_model::Faction::ALL[i % 4],
                    text: format!(
                        "{} took Yellow's capital and a long way of saying so {i}",
                        cl_model::Faction::ALL[i % 4].name()
                    ),
                    tile: (i % 2 == 0).then_some(cl_model::TileId(i as u32)),
                },
                opacity: 1.0,
            })
            .collect();
        info
    }

    #[test]
    fn r_ui_03_notices_are_drawn_at_full_strength_on_a_frozen_clock() {
        // A notice shows in full the frame it appears and stays so while the frame clock stands
        // still (#136); only its own age, never egui's clock, fades it.
        let info = with_notices(MAX_NOTICES);
        let MatchInfo::Playing(view) = &info.game else {
            unreachable!()
        };
        let mut extra: Vec<Color32> = view
            .tints
            .iter()
            .map(|&[r, g, b]| Color32::from_rgb(r, g, b))
            .collect();
        extra.push(theme::MUTED.gamma_multiply(game::DISABLED_ALPHA));
        let ctx = context();
        let mut hud = Hud::default();
        for n in 0..3 {
            let shapes = painted(&ctx, &mut hud, &info, 0.0);
            assert_full_strength_with(&shapes, &extra, &format!("frame {n}"));
        }
        for slot in 0..MAX_NOTICES {
            assert!(
                shown(&ctx, notice::slot_id(slot)).is_some(),
                "notice {slot}"
            );
        }
    }

    #[test]
    fn r_ui_03_a_tap_on_a_notice_is_the_notices_and_centres_the_tile_it_names() {
        let ctx = context();
        let mut hud = Hud::default();
        let info = with_notices(2);
        area(&ctx, &mut hud, &info, SCREEN, notice::slot_id(1));
        let first = shown(&ctx, notice::slot_id(0)).unwrap();
        let second = shown(&ctx, notice::slot_id(1)).unwrap();
        assert!(covers(&ctx, first.center()) && covers(&ctx, second.center()));
        // Along the whole touch height.
        for y in [first.top() + 1.0, first.center().y, first.bottom() - 1.0] {
            assert_eq!(
                click(&ctx, &mut hud, &info, pos2(first.center().x, y)),
                [HudAction::Centre(cl_model::TileId(0))]
            );
        }
        // A notice without a tile takes the tap and does nothing with it.
        assert!(click(&ctx, &mut hud, &info, second.center()).is_empty());
        // Beside the stack the planet is bare.
        assert!(!covers(&ctx, pos2(SCREEN.left() + 80.0, first.center().y)));
    }

    #[test]
    fn r_ui_03_notices_stay_in_the_safe_area_and_clear_of_the_hud() {
        let phone = Rect::from_min_size(Pos2::ZERO, vec2(390.0, 844.0));
        let small = Rect::from_min_size(Pos2::ZERO, vec2(360.0, 740.0));
        let sideways = Rect::from_min_size(Pos2::ZERO, vec2(844.0, 390.0));
        let desktop = Rect::from_min_size(Pos2::ZERO, vec2(1280.0, 800.0));
        // A notch and a home indicator on the phone, a notch at the side when it lies down.
        let insets = |top, left, bottom| {
            egui::SafeAreaInsets(egui::epaint::MarginF32 {
                left,
                right: 0.0,
                top,
                bottom,
            })
        };
        let cases = [
            (SCREEN, insets(0.0, 0.0, 0.0)),
            (desktop, insets(0.0, 0.0, 0.0)),
            (phone, insets(47.0, 0.0, 34.0)),
            (small, insets(24.0, 0.0, 0.0)),
            (sideways, insets(0.0, 47.0, 21.0)),
        ];
        for (screen, safe) in cases {
            for debug in [false, true] {
                let ctx = context();
                let mut hud = Hud {
                    debug,
                    ..Hud::default()
                };
                let info = with_notices(MAX_NOTICES);
                // The match's MENU button, drawn after the HUD as the app does.
                let mut menu = menu::Menu::new(Vec::new());
                menu.started();
                for _ in 0..3 {
                    let input = RawInput {
                        screen_rect: Some(screen),
                        safe_area_insets: Some(safe),
                        ..RawInput::default()
                    };
                    let mut output = ctx.run_ui(input, |ctx| {
                        hud.ui(ctx, &info);
                        menu.ui(ctx, 1);
                    });
                    output.textures_delta.clear();
                }
                let content = ctx.content_rect();
                let notices: Vec<Rect> = (0..MAX_NOTICES)
                    .map_while(|slot| shown(&ctx, notice::slot_id(slot)))
                    .collect();
                if !debug && screen != sideways {
                    assert_eq!(notices.len(), MAX_NOTICES, "{screen:?}: room for every one");
                }
                if !debug {
                    assert!(!notices.is_empty(), "{screen:?}: room for the newest");
                }
                let mut panels: Vec<Rect> = [toggle_id(), game::status_id(), game::bar_id()]
                    .into_iter()
                    .filter_map(|id| shown(&ctx, id))
                    .collect();
                panels.extend(ctx.memory(|m| m.area_rect(menu::button_id())));
                if debug {
                    panels.extend([readout_id(), controls_id()].map(|id| shown(&ctx, id).unwrap()));
                }
                for (i, n) in notices.iter().enumerate() {
                    assert!(
                        content.contains_rect(*n),
                        "{screen:?}: {n:?} outside {content:?}"
                    );
                    assert!(n.height() >= MIN_TOUCH && n.width() >= MIN_TOUCH, "{n:?}");
                    for panel in &panels {
                        assert!(
                            !panel.intersects(*n),
                            "{screen:?} {debug}: {n:?} on {panel:?}"
                        );
                    }
                    for other in &notices[i + 1..] {
                        assert!(!other.intersects(*n), "{screen:?}: notices overlap");
                    }
                }
            }
        }
    }

    #[test]
    fn r_ui_03_notices_pass_the_menu_button_on_a_small_phone() {
        // A short status panel, as before the first selection: the newest notice then stands
        // beside the MENU button, whose label makes it wider than the toggle above it.
        let screen = Rect::from_min_size(Pos2::ZERO, vec2(360.0, 740.0));
        let mut info = with_notices(MAX_NOTICES);
        if let MatchInfo::Playing(view) = &mut info.game {
            view.treasury = None;
        }
        let ctx = context();
        let mut hud = Hud::default();
        let mut menu = menu::Menu::new(Vec::new());
        menu.started();
        for _ in 0..3 {
            let input = RawInput {
                screen_rect: Some(screen),
                ..RawInput::default()
            };
            let mut output = ctx.run_ui(input, |ctx| {
                hud.ui(ctx, &info);
                menu.ui(ctx, 1);
            });
            output.textures_delta.clear();
        }
        let button = ctx
            .memory(|m| m.area_rect(menu::button_id()))
            .expect("the MENU button");
        let first = shown(&ctx, notice::slot_id(0)).expect("the newest notice");
        assert!(
            first.top() < button.bottom(),
            "{first:?} beside {button:?}: the case this test is for"
        );
        for slot in 0..MAX_NOTICES {
            if let Some(n) = shown(&ctx, notice::slot_id(slot)) {
                assert!(!n.intersects(button), "{n:?} on the MENU button {button:?}");
            }
        }
    }

    #[test]
    fn r_ui_03_no_notice_without_a_match_or_over_the_replay() {
        let ctx = context();
        let mut hud = Hud {
            debug: true,
            ..Hud::default()
        };
        let mut info = with_notices(1);
        area(&ctx, &mut hud, &info, SCREEN, notice::slot_id(0));
        hud.replay.open = true;
        area(&ctx, &mut hud, &info, SCREEN, game::status_id());
        assert_eq!(
            shown(&ctx, notice::slot_id(0)),
            None,
            "the replay has its own readout"
        );
        hud.replay.open = false;
        info.game = MatchInfo::None;
        area(&ctx, &mut hud, &info, SCREEN, game::status_id());
        assert_eq!(shown(&ctx, notice::slot_id(0)), None);
    }

    #[test]
    fn the_bar_is_laid_out_at_the_size_it_was_placed_with() {
        for screen in [SCREEN, Rect::from_min_size(Pos2::ZERO, vec2(390.0, 844.0))] {
            let ctx = context();
            let mut hud = Hud::default();
            let info = playing(slots(&[]));
            let bar = area(&ctx, &mut hud, &info, screen, game::bar_id());
            let rows = bar_rows(screen.width() - 2.0 * EDGE);
            let expected = game::bar_size(&rows);
            assert!(
                (bar.size() - expected).length() < 0.5,
                "{bar:?} vs {expected:?}"
            );
            assert!((bar.bottom() - (screen.bottom() - EDGE)).abs() < 0.5);
            assert!((bar.center().x - screen.center().x).abs() < 0.5);
        }
    }

    #[test]
    fn the_slider_maps_the_track_to_every_size() {
        let (lo, hi) = (MIN_FREQUENCY, MAX_FREQUENCY);
        assert_eq!(slider_value(0.0, lo, hi), lo);
        assert_eq!(slider_value(-50.0, lo, hi), lo);
        assert_eq!(slider_value(SLIDER_W, lo, hi), hi);
        assert_eq!(slider_value(SLIDER_W + 50.0, lo, hi), hi);
        for n in lo..=hi {
            let x = slider_x(n, lo, hi);
            assert!((0.0..=SLIDER_W).contains(&x), "{n} at {x}");
            assert_eq!(
                slider_value(x, lo, hi),
                n,
                "the thumb of {n} reads back as {n}"
            );
        }
        assert_eq!(slider_x(lo, lo, hi), THUMB_W / 2.0);
        assert_eq!(slider_x(hi, lo, hi), SLIDER_W - THUMB_W / 2.0);
    }
}
