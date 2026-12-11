//! The game HUD: whose turn it is, the selected territory's treasury, the selected tile, and the
//! action buttons.
//!
//! Nothing here knows a rule. The app fills [`GameView`] from the rules each time the match
//! changes: which buttons are on comes from `cl_rules::legal_commands` (undo from
//! `cl_session::Session::can_undo`), and every cost from `cl_rules::price`. This module turns that
//! into labels and lays it out; a press comes back as [`crate::HudAction::Game`] for the app to
//! turn into a command.

use cl_model::{Cover, Faction, TileId, UnitKind};
use egui::{
    Align, Align2, Color32, FontId, Id, Layout, Margin, Order, Pos2, Rect, Response, RichText,
    Sense, Stroke, Ui, Vec2, pos2, vec2,
};

use crate::{BODY_PX, EDGE, HudAction, TITLE_SPACING, TOGGLE, label, panel, theme};

/// What a game button asks for. Declaration order is the order of the action bar.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum GameAction {
    /// Build a field on the selected tile (R-BLD-02).
    BuildField,
    /// Build a town on the selected tile (R-BLD-01).
    BuildTown,
    /// Recruit a pawn on the selected tile (R-UNIT-01).
    Recruit,
    /// Upgrade the unit on the selected tile (R-UNIT-08, R-UNIT-09).
    Upgrade,
    /// Take back the last command of this turn (R-TURN-03).
    Undo,
    /// Finish the turn (R-TURN-02).
    EndTurn,
}

impl GameAction {
    /// Every action, in the bar's order.
    pub const ALL: [GameAction; 6] = [
        GameAction::BuildField,
        GameAction::BuildTown,
        GameAction::Recruit,
        GameAction::Upgrade,
        GameAction::Undo,
        GameAction::EndTurn,
    ];

    /// The purchases, which act on the selected tile and carry a price.
    pub const PURCHASES: [GameAction; 4] = [
        GameAction::BuildField,
        GameAction::BuildTown,
        GameAction::Recruit,
        GameAction::Upgrade,
    ];

    /// The button's title.
    pub fn label(self) -> &'static str {
        match self {
            GameAction::BuildField => "Field",
            GameAction::BuildTown => "Town",
            GameAction::Recruit => "Recruit",
            GameAction::Upgrade => "Upgrade",
            GameAction::Undo => "Undo",
            GameAction::EndTurn => "End turn",
        }
    }

    /// The button's tooltip.
    pub fn hint(self) -> &'static str {
        match self {
            GameAction::BuildField => "Build a field on the selected tile: +2 wheat a turn",
            GameAction::BuildTown => "Build a town on the selected tile: +2 gold, −3 wheat a turn",
            GameAction::Recruit => "Recruit a pawn on the selected tile",
            GameAction::Upgrade => "Upgrade the unit on the selected tile: pawn → warrior → knight",
            GameAction::Undo => "Take back the last move of this turn",
            GameAction::EndTurn => "Collect income, pay upkeep and pass the turn",
        }
    }

    /// Whether the action spends gold, so its button shows a price.
    pub fn is_purchase(self) -> bool {
        Self::PURCHASES.contains(&self)
    }
}

/// One button as the app derived it from the rules.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ActionSlot {
    /// What the button asks for.
    pub action: GameAction,
    /// The command it stands for is legal now.
    pub enabled: bool,
    /// The gold it costs on the selected tile, affordable or not; `None` when the tile does not
    /// take it at all, and for actions that cost nothing.
    pub cost: Option<i64>,
}

/// A territory's treasury: the selected tile's, paid into its capital.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TreasuryLine {
    /// The territory's faction.
    pub owner: Faction,
    /// Gold in the capital's treasury; negative when in debt.
    pub gold: i64,
    /// Wheat in it.
    pub wheat: i64,
}

/// A unit on the selected tile.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct UnitLine {
    /// Its rank.
    pub kind: UnitKind,
    /// Its faction.
    pub owner: Faction,
    /// It has a legal move or upgrade left (R-UI-01).
    pub ready: bool,
}

/// The selected tile.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SelectedTile {
    /// Its id.
    pub id: TileId,
    /// Land rather than sea.
    pub land: bool,
    /// What stands on it.
    pub cover: Cover,
    /// Its faction, if claimed.
    pub owner: Option<Faction>,
    /// The unit on it.
    pub unit: Option<UnitLine>,
}

/// Everything the game HUD shows, derived by the app from the session.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GameView {
    /// The faction whose turn it is.
    pub faction: Faction,
    /// The rules' turn counter, from 0; the HUD counts from 1.
    pub turn: u32,
    /// The faction on turn is played at this screen rather than by the computer.
    pub human: bool,
    /// The winner, once the match is over.
    pub winner: Option<Faction>,
    /// Banner colour of each faction as RGB bytes, by `Faction::index`.
    pub tints: [[u8; 3]; 4],
    /// The selected tile's territory, when it has a capital.
    pub treasury: Option<TreasuryLine>,
    /// The selected tile.
    pub tile: Option<SelectedTile>,
    /// The buttons, in [`GameAction::ALL`] order.
    pub slots: [ActionSlot; 6],
}

impl GameView {
    /// The button for `action`.
    pub fn slot(&self, action: GameAction) -> ActionSlot {
        self.slots
            .iter()
            .copied()
            .find(|s| s.action == action)
            .unwrap_or(ActionSlot {
                action,
                enabled: false,
                cost: None,
            })
    }
}

/// The game part of the HUD: nothing, an offer to start a match, or the running match.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub enum MatchInfo {
    /// No game HUD.
    #[default]
    None,
    /// No match is running; a button starts one on the level with this title.
    Ready(String),
    /// A match is running.
    Playing(Box<GameView>),
}

/// The title and the second line of a button.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ButtonText {
    /// What the button does.
    pub title: &'static str,
    /// Its price, `—` for a purchase the selected tile does not take, empty otherwise.
    pub detail: String,
}

/// The text of a slot's button.
pub fn button_text(slot: &ActionSlot) -> ButtonText {
    let detail = match (slot.action.is_purchase(), slot.cost) {
        (true, Some(gold)) => format!("{gold} gold"),
        (true, None) => "—".to_owned(),
        (false, _) => String::new(),
    };
    ButtonText {
        title: slot.action.label(),
        detail,
    }
}

/// The headline: the faction on turn and the turn, counted from 1.
pub fn headline(view: &GameView) -> String {
    format!(
        "{} · turn {}",
        view.faction.name(),
        view.turn.saturating_add(1)
    )
}

/// What the match is waiting for.
pub fn status(view: &GameView) -> String {
    match view.winner {
        Some(w) => format!("{} wins", w.name()),
        None if view.human => "your move".to_owned(),
        None => "computer is playing".to_owned(),
    }
}

/// The treasury row: gold and wheat of the selected territory.
pub fn treasury_text(t: &TreasuryLine) -> [(&'static str, String); 2] {
    [("Gold", t.gold.to_string()), ("Wheat", t.wheat.to_string())]
}

/// The selected-tile line, or the prompt to select one.
pub fn tile_text(tile: Option<&SelectedTile>) -> String {
    let Some(t) = tile else {
        return "tap a tile to select it".to_owned();
    };
    if !t.land {
        return format!("#{} · sea", t.id.0);
    }
    let mut parts = vec![format!("#{}", t.id.0)];
    parts.push(cover_name(t.cover).to_owned());
    parts.push(t.owner.map_or("unclaimed", Faction::name).to_owned());
    if let Some(u) = t.unit {
        let mut unit = format!("{} {}", u.owner.name(), unit_name(u.kind));
        if u.ready {
            unit.push_str(" (ready)");
        }
        parts.push(unit);
    }
    parts.join(" · ")
}

fn cover_name(cover: Cover) -> &'static str {
    match cover {
        Cover::None => "empty",
        Cover::Field => "field",
        Cover::Forest => "forest",
        Cover::Town => "town",
        Cover::Capital => "capital",
    }
}

fn unit_name(kind: UnitKind) -> &'static str {
    match kind {
        UnitKind::Pawn => "pawn",
        UnitKind::Warrior => "warrior",
        UnitKind::Knight => "knight",
    }
}

/// The action bar's rows for a bar at most `width` points wide: one row when every button fits,
/// otherwise the purchases above undo and end turn.
pub fn bar_rows(width: f32) -> Vec<Vec<GameAction>> {
    let all: f32 = GameAction::ALL
        .iter()
        .map(|&a| button_width(a))
        .sum::<f32>()
        + BAR_GAP * (GameAction::ALL.len() - 1) as f32
        + 2.0 * BAR_PAD;
    if width >= all {
        vec![GameAction::ALL.to_vec()]
    } else {
        vec![
            GameAction::PURCHASES.to_vec(),
            vec![GameAction::Undo, GameAction::EndTurn],
        ]
    }
}

/// Width of an action button: wide enough for its title in the bar's type, and at least
/// [`MIN_TOUCH`] square.
pub fn button_width(action: GameAction) -> f32 {
    match action {
        GameAction::EndTurn => END_TURN_W,
        _ => ACTION_W,
    }
}

/// The smallest side of any game control, so a fingertip hits it (`docs/design/visuals.md`).
pub const MIN_TOUCH: f32 = 40.0;
/// Height of every game button: a title line and a price line inside the touch minimum.
pub const ACTION_H: f32 = 44.0;
/// Width of a purchase and of undo: `RECRUIT` and `UPGRADE` at the label size with its spacing.
pub const ACTION_W: f32 = 62.0;
/// Width of end turn, the widest title.
pub const END_TURN_W: f32 = 84.0;
/// Gap between buttons.
pub(crate) const BAR_GAP: f32 = 6.0;
/// Inner margin of the bar and status panels.
pub(crate) const BAR_PAD: f32 = 8.0;

/// Gap between the status panel and a debug panel it gives way to.
const STATUS_GAP: f32 = 8.0;
/// Spacing in the status panel: between a chip and its words, and between its lines.
const STATUS_SPACING: Vec2 = vec2(6.0, 4.0);
/// Width of a panel's border line.
const FRAME_LINE: f32 = 1.0;
/// Side of the faction colour chip beside a name.
const CHIP: f32 = 9.0;
/// Width of the button that starts a match: room for a campaign level's title at the body size.
const PLAY_W: f32 = 132.0;
/// Type size of a button's title over its price: between the label and body sizes, so the
/// longest title fits [`ACTION_W`].
const BUTTON_TITLE_PX: f32 = 10.0;
/// How much of its colour a disabled button keeps.
pub(crate) const DISABLED_ALPHA: f32 = 0.45;

/// Area of the status panel.
pub(crate) fn status_id() -> Id {
    Id::unique("game-status")
}

/// Area of the action bar.
pub(crate) fn bar_id() -> Id {
    Id::unique("game-bar")
}

/// Draws the game HUD for `info`. `above` is the top of the lowest debug panel and `below` the
/// rect of the highest one this frame, when they are open, so the game panels sit clear of them.
pub(crate) fn game_ui(
    ctx: &egui::Context,
    info: &MatchInfo,
    above: Option<f32>,
    below: Option<Rect>,
    actions: &mut Vec<HudAction>,
) {
    let screen = ctx.content_rect();
    match info {
        MatchInfo::None => {}
        MatchInfo::Ready(title) => {
            let size = vec2(PLAY_W, ACTION_H);
            let placed = place(screen, None, size, above, below);
            if let Some(bar) = placed.bar {
                play_ui(ctx, title, bar.min, actions);
            }
        }
        MatchInfo::Playing(view) => {
            let rows = bar_rows(screen.width() - 2.0 * EDGE);
            // Its height is known from its last frame; before that it is placed as a line.
            let status_size = ctx
                .memory(|m| m.area_rect(status_id()))
                .map_or(vec2(status_max_width(screen), 0.0), |r| r.size());
            let placed = place(screen, Some(status_size), bar_size(&rows), above, below);
            if let Some(status) = placed.status {
                status_ui(ctx, view, status.top(), status_max_width(screen));
            }
            if let Some(bar) = placed.bar {
                bar_ui(ctx, view, &rows, bar.min, actions);
            }
        }
    }
}

/// Where the game panels go this frame: the status panel centred at the top, the action bar (or
/// the play button) centred at the bottom.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct Placement {
    /// The status panel, or `None` when it has no room.
    pub(crate) status: Option<Rect>,
    /// The action bar, or `None` when it has no room.
    pub(crate) bar: Option<Rect>,
}

/// Places the game panels on `screen` clear of the open debug panels: the status panel under the
/// readout (`below`) when they would meet, the bar above the controls (whose top is `above`). A
/// panel that cannot sit clear of them is left out until the debug panel closes, which is the case
/// only on screens too short for both, such as a phone held sideways. `status` is the status
/// panel's size as last laid out, unknown before its first frame; `None` lays out no status panel.
pub(crate) fn place(
    screen: Rect,
    status: Option<Vec2>,
    bar: Vec2,
    above: Option<f32>,
    below: Option<Rect>,
) -> Placement {
    let clear = |r: Rect| below.is_none_or(|b| !b.expand(STATUS_GAP).intersects(r));
    let floor = above.map_or(screen.bottom() - EDGE, |top| {
        (top - STATUS_GAP).min(screen.bottom() - EDGE)
    });
    let bar_rect = Rect::from_min_size(pos2(screen.center().x - bar.x / 2.0, floor - bar.y), bar);
    let bar = (bar_rect.top() >= screen.top() + EDGE && clear(bar_rect)).then_some(bar_rect);
    let status = status.map(|size| {
        let at = |top: f32| Rect::from_min_size(pos2(screen.center().x - size.x / 2.0, top), size);
        let top = at(screen.top() + EDGE);
        if clear(top) {
            top
        } else {
            at(below.map_or(top.top(), |b| b.bottom() + STATUS_GAP))
        }
    });
    let status = status.filter(|r| {
        let limit = bar.map_or(floor, |b| b.top() - STATUS_GAP);
        r.bottom() <= limit
    });
    Placement { status, bar }
}

/// The size of the action bar laid out in `rows`, frame included.
pub(crate) fn bar_size(rows: &[Vec<GameAction>]) -> Vec2 {
    let width = rows.iter().map(|r| row_width(r)).fold(0.0, f32::max);
    let n = rows.len() as f32;
    vec2(
        width + 2.0 * (BAR_PAD + FRAME_LINE),
        n * ACTION_H + (n - 1.0).max(0.0) * BAR_GAP + 2.0 * (BAR_PAD + FRAME_LINE),
    )
}

/// The width of one row of buttons.
fn row_width(row: &[GameAction]) -> f32 {
    row.iter().map(|&a| button_width(a)).sum::<f32>() + BAR_GAP * row.len().saturating_sub(1) as f32
}

/// The widest the status panel grows: clear of the debug toggle in the top right corner and of
/// its mirror image on the left.
fn status_max_width(screen: Rect) -> f32 {
    (screen.width() - 2.0 * (2.0 * EDGE + TOGGLE)).max(MIN_TOUCH)
}

fn faction_tint(view: &GameView, faction: Faction) -> Color32 {
    let [r, g, b] = view.tints[faction.index()];
    Color32::from_rgb(r, g, b)
}

/// A faction's colour square, on the text's baseline.
fn chip(ui: &mut Ui, color: Color32) {
    let (rect, _) = ui.allocate_exact_size(vec2(CHIP, CHIP), Sense::hover());
    ui.painter().rect(
        rect,
        0.0,
        color,
        Stroke::new(1.0, theme::LINE),
        egui::StrokeKind::Inside,
    );
}

/// The top status panel at `top`: faction and turn, the selected territory's treasury, the
/// selected tile.
fn status_ui(ctx: &egui::Context, view: &GameView, top: f32, max_w: f32) {
    let screen = ctx.content_rect();
    crate::hud_area(status_id())
        .order(Order::Foreground)
        .anchor(Align2::CENTER_TOP, vec2(0.0, top - screen.top()))
        .show(ctx, |ui| {
            panel()
                .inner_margin(Margin::same(BAR_PAD as i8))
                .show(ui, |ui| {
                    ui.set_max_width(max_w);
                    ui.spacing_mut().item_spacing = STATUS_SPACING;
                    // Rows of text, not controls: one line high each, as the readout's are.
                    ui.spacing_mut().interact_size.y = 0.0;
                    ui.horizontal(|ui| {
                        chip(ui, faction_tint(view, view.faction));
                        ui.label(
                            RichText::new(headline(view).to_uppercase())
                                .size(BODY_PX)
                                .extra_letter_spacing(TITLE_SPACING)
                                .color(theme::TEXT),
                        );
                        let color = if view.human || view.winner.is_some() {
                            theme::GOLD
                        } else {
                            theme::MUTED
                        };
                        ui.label(RichText::new(status(view)).size(BODY_PX).color(color));
                    });
                    if let Some(t) = &view.treasury {
                        ui.horizontal(|ui| {
                            chip(ui, faction_tint(view, t.owner));
                            for (k, v) in treasury_text(t) {
                                ui.label(label(k));
                                ui.label(RichText::new(v).size(BODY_PX).color(theme::GOLD));
                            }
                        });
                    }
                    let color = if view.tile.is_some() {
                        theme::TEAL
                    } else {
                        theme::MUTED
                    };
                    ui.label(
                        RichText::new(tile_text(view.tile.as_ref()))
                            .size(BODY_PX)
                            .color(color),
                    );
                });
        });
}

/// The action bar at `at`: the purchases on the selected tile, undo and end turn, in `rows`.
fn bar_ui(
    ctx: &egui::Context,
    view: &GameView,
    rows: &[Vec<GameAction>],
    at: Pos2,
    actions: &mut Vec<HudAction>,
) {
    let width = rows.iter().map(|r| row_width(r)).fold(0.0, f32::max);
    crate::hud_area(bar_id())
        .order(Order::Foreground)
        .fixed_pos(at)
        .show(ctx, |ui| {
            panel()
                .inner_margin(Margin::same(BAR_PAD as i8))
                .show(ui, |ui| {
                    ui.set_width(width);
                    ui.spacing_mut().item_spacing = vec2(BAR_GAP, BAR_GAP);
                    ui.vertical_centered(|ui| {
                        for row in rows {
                            ui.allocate_ui_with_layout(
                                vec2(row_width(row), ACTION_H),
                                Layout::left_to_right(Align::Center),
                                |ui| {
                                    for &action in row {
                                        let slot = view.slot(action);
                                        let text = button_text(&slot);
                                        let response = game_button(
                                            ui,
                                            button_width(action),
                                            text.title,
                                            &text.detail,
                                            slot.enabled,
                                            action == GameAction::EndTurn,
                                        )
                                        .on_hover_text(action.hint());
                                        if slot.enabled && response.clicked() {
                                            actions.push(HudAction::Game(action));
                                        }
                                    }
                                },
                            );
                        }
                    });
                });
        });
}

/// The offer to start a match at `at`, where the action bar will be.
fn play_ui(ctx: &egui::Context, title: &str, at: Pos2, actions: &mut Vec<HudAction>) {
    crate::hud_area(bar_id())
        .order(Order::Foreground)
        .fixed_pos(at)
        .show(ctx, |ui| {
            let response = game_button(ui, PLAY_W, "Play", title, true, true)
                .on_hover_text("Start a match on this level");
            if response.clicked() {
                actions.push(HudAction::StartMatch);
            }
        });
}

/// A game button: a title and a second line in a box at least [`MIN_TOUCH`] high. A disabled
/// button takes no clicks and fades; the primary one (end turn, play) is gold while enabled.
fn game_button(
    ui: &mut Ui,
    width: f32,
    title: &str,
    detail: &str,
    enabled: bool,
    primary: bool,
) -> Response {
    let sense = if enabled {
        Sense::click()
    } else {
        Sense::hover()
    };
    let (rect, response) = ui.allocate_exact_size(vec2(width, ACTION_H), sense);
    let hovered = enabled && response.hovered();
    let (fill, line, ink, detail_ink) = match (enabled, primary) {
        (false, _) => (
            theme::PANEL,
            theme::LINE,
            theme::MUTED.gamma_multiply(DISABLED_ALPHA),
            theme::MUTED.gamma_multiply(DISABLED_ALPHA),
        ),
        (true, true) => (theme::GOLD, theme::GOLD, theme::INK, theme::INK),
        (true, false) => (theme::PANEL, theme::LINE, theme::TEXT, theme::GOLD),
    };
    let line = if hovered { theme::TEXT } else { line };
    let painter = ui.painter();
    painter.rect(
        rect,
        0.0,
        fill,
        Stroke::new(1.0, line),
        egui::StrokeKind::Inside,
    );
    let title = title.to_uppercase();
    if detail.is_empty() {
        painter.text(
            rect.center(),
            Align2::CENTER_CENTER,
            title,
            FontId::monospace(BODY_PX),
            ink,
        );
    } else {
        let third = rect.height() / 3.0;
        painter.text(
            pos2(rect.center().x, rect.top() + third),
            Align2::CENTER_CENTER,
            title,
            FontId::monospace(BUTTON_TITLE_PX),
            ink,
        );
        painter.text(
            pos2(rect.center().x, rect.bottom() - third),
            Align2::CENTER_CENTER,
            detail,
            FontId::monospace(BODY_PX),
            detail_ink,
        );
    }
    response
}

#[cfg(test)]
#[allow(clippy::pedantic)]
mod tests {
    use super::*;

    fn slot(action: GameAction, enabled: bool, cost: Option<i64>) -> ActionSlot {
        ActionSlot {
            action,
            enabled,
            cost,
        }
    }

    pub(crate) fn view() -> GameView {
        GameView {
            faction: Faction::Red,
            turn: 0,
            human: true,
            winner: None,
            tints: [
                [0xb4, 0x4e, 0x36],
                [0xd7, 0xb5, 0x43],
                [0x4c, 0x81, 0x3a],
                [0x4c, 0x92, 0xb2],
            ],
            treasury: None,
            tile: None,
            slots: GameAction::ALL.map(|a| slot(a, false, None)),
        }
    }

    #[test]
    fn purchases_show_their_price_whether_enabled_or_not() {
        for a in GameAction::PURCHASES {
            assert_eq!(
                button_text(&slot(a, true, Some(3))),
                ButtonText {
                    title: a.label(),
                    detail: "3 gold".into()
                }
            );
            assert_eq!(
                button_text(&slot(a, false, Some(12))).detail,
                "12 gold",
                "unaffordable: the price says how far off"
            );
            assert_eq!(
                button_text(&slot(a, false, None)).detail,
                "—",
                "the tile does not take it"
            );
        }
    }

    #[test]
    fn undo_and_end_turn_carry_no_price() {
        for a in [GameAction::Undo, GameAction::EndTurn] {
            assert!(!a.is_purchase());
            assert_eq!(button_text(&slot(a, true, None)).detail, "");
            assert_eq!(button_text(&slot(a, true, Some(1))).detail, "");
        }
    }

    #[test]
    fn labels_name_every_action_once() {
        let labels: Vec<_> = GameAction::ALL.iter().map(|a| a.label()).collect();
        assert_eq!(
            labels,
            ["Field", "Town", "Recruit", "Upgrade", "Undo", "End turn"]
        );
        for a in GameAction::ALL {
            assert!(!a.hint().is_empty());
        }
    }

    #[test]
    fn headline_counts_turns_from_one() {
        let mut v = view();
        assert_eq!(headline(&v), "Red · turn 1");
        v.faction = Faction::Yellow;
        v.turn = 6;
        assert_eq!(headline(&v), "Yellow · turn 7");
    }

    #[test]
    fn status_follows_who_plays_and_the_winner() {
        let mut v = view();
        assert_eq!(status(&v), "your move");
        v.human = false;
        assert_eq!(status(&v), "computer is playing");
        v.winner = Some(Faction::Green);
        assert_eq!(status(&v), "Green wins");
        v.human = true;
        assert_eq!(status(&v), "Green wins");
    }

    #[test]
    fn treasury_shows_gold_and_wheat_debt_included() {
        let t = TreasuryLine {
            owner: Faction::Blue,
            gold: -2,
            wheat: 7,
        };
        assert_eq!(
            treasury_text(&t),
            [("Gold", "-2".to_owned()), ("Wheat", "7".to_owned())]
        );
    }

    #[test]
    fn tile_text_describes_the_selection() {
        assert_eq!(tile_text(None), "tap a tile to select it");
        let mut t = SelectedTile {
            id: TileId(102),
            land: false,
            cover: Cover::None,
            owner: None,
            unit: None,
        };
        assert_eq!(tile_text(Some(&t)), "#102 · sea");
        t.land = true;
        assert_eq!(tile_text(Some(&t)), "#102 · empty · unclaimed");
        t.cover = Cover::Capital;
        t.owner = Some(Faction::Red);
        t.unit = Some(UnitLine {
            kind: UnitKind::Warrior,
            owner: Faction::Red,
            ready: true,
        });
        assert_eq!(
            tile_text(Some(&t)),
            "#102 · capital · Red · Red warrior (ready)"
        );
        t.unit = Some(UnitLine {
            kind: UnitKind::Knight,
            owner: Faction::Yellow,
            ready: false,
        });
        assert_eq!(tile_text(Some(&t)), "#102 · capital · Red · Yellow knight");
    }

    #[test]
    fn the_bar_takes_one_row_when_it_fits_and_two_on_a_phone() {
        let one: f32 = GameAction::ALL
            .iter()
            .map(|&a| button_width(a))
            .sum::<f32>()
            + 5.0 * BAR_GAP
            + 2.0 * BAR_PAD;
        assert_eq!(bar_rows(one), vec![GameAction::ALL.to_vec()]);
        // A 390-point phone less both gutters.
        let rows = bar_rows(390.0 - 24.0);
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[0], GameAction::PURCHASES);
        assert_eq!(rows[1], [GameAction::Undo, GameAction::EndTurn]);
        for row in rows {
            let w: f32 = row.iter().map(|&a| button_width(a)).sum::<f32>()
                + BAR_GAP * (row.len() - 1) as f32
                + 2.0 * BAR_PAD;
            assert!(w <= 390.0 - 24.0, "{row:?} is {w} wide");
        }
    }

    #[test]
    fn place_moves_the_status_under_the_readout_and_gives_way_when_there_is_no_room() {
        let screen = Rect::from_min_size(pos2(0.0, 0.0), vec2(390.0, 844.0));
        let status = vec2(250.0, 60.0);
        let bar = vec2(300.0, 110.0);
        let free = place(screen, Some(status), bar, None, None);
        assert_eq!(free.status.unwrap().top(), EDGE);
        assert_eq!(free.bar.unwrap().bottom(), screen.bottom() - EDGE);
        // The readout in the top left and the controls along the bottom.
        let readout = Rect::from_min_size(pos2(EDGE, EDGE), vec2(260.0, 230.0));
        let placed = place(screen, Some(status), bar, Some(600.0), Some(readout));
        assert_eq!(placed.status.unwrap().top(), readout.bottom() + STATUS_GAP);
        assert_eq!(placed.bar.unwrap().bottom(), 600.0 - STATUS_GAP);
        // Too short for all of it: the bar would run into the readout, the status into the bar.
        let cramped = place(screen, Some(status), bar, Some(300.0), Some(readout));
        assert_eq!(
            cramped,
            Placement {
                status: None,
                bar: None
            }
        );
        // No status panel asked for: the play button alone.
        assert_eq!(place(screen, None, bar, None, None).status, None);
    }

    #[test]
    fn every_game_control_is_touch_sized() {
        const { assert!(ACTION_H >= MIN_TOUCH) };
        for a in GameAction::ALL {
            assert!(button_width(a) >= MIN_TOUCH, "{a:?}");
        }
    }
}
