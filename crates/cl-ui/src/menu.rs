//! The main menu, the campaign list, the custom-level field and the settings screen.
//!
//! [`Menu`] is the view-model: plain state and transitions with no egui in them, unit tested
//! here. [`Menu::ui`] draws it. The menu never parses a level or starts a match: it hands the app
//! a [`MenuAction`], and the app answers with [`Menu::started`] or [`Menu::reject`], so `cl-ui`
//! stays free of the game crates (`docs/design/menus.md`).

use egui::{Align2, Button, Color32, Key, Rect, RichText, Stroke, pos2, vec2};

use crate::screen::Screen;
use crate::{BODY_PX, EDGE, PIXEL_SCALES, TOGGLE, TOOL, TOOL_GAP, hud_area, label, panel, theme};

/// Smallest side of anything the player taps: the painting rail's 40 px buttons, which is also the
/// usual minimum for a finger.
pub const TOUCH: f32 = TOOL;
/// Distance of the menu panel from the screen edge, the same as every HUD panel.
pub const GUTTER: f32 = EDGE;
/// Widest the menu panel grows, so the level list stays one glance wide on a desktop screen.
pub const PANEL_MAX_WIDTH: f32 = 360.0;
/// Border of the panel and the buttons: the prototype's 1 px lines.
const BORDER: f32 = 1.0;
/// Width of the focus ring: the prototype's `:focus-visible` outline is 2 px of teal.
const FOCUS_RING: f32 = 2.0;
/// Inner padding of the panel, the prototype's `#readout` side padding.
const PADDING: f32 = 12.0;
/// Space between stacked controls, the painting rail's gap.
const GAP: f32 = TOOL_GAP;
/// Shown when PLAY is pressed with an empty field.
pub const EMPTY_LEVEL: &str = "paste a level string first";
/// Longest level string the field holds, in characters. The longest real level, every tile of
/// the largest planet written out with terrain, cover, owner and unit, is about 12 000; the cap
/// keeps a paste of noise from being laid out and parsed every time it changes.
pub const MAX_LEVEL_CHARS: usize = 1 << 16;
/// Longest error the menu shows, in characters. Level errors quote the offending text, which can
/// be as long as the field: past this the middle of the message is cut, keeping the field it
/// names at the start and the reason at the end.
pub const MAX_ERROR_CHARS: usize = 160;
/// Marks a won campaign level in its row, between the number and the title. A glyph of the
/// monospace font itself, so a marked row keeps the columns of an unmarked one (the font has no
/// check mark).
pub const WON_MARK: char = '●';
/// Main-menu entries with a match in memory, and without one.
const MAIN_ITEMS: [MainItem; 4] = [
    MainItem::Continue,
    MainItem::Campaign,
    MainItem::CustomLevel,
    MainItem::Settings,
];

/// Where keyboard focus goes this frame.
#[derive(Debug, Clone, Copy)]
struct Focus {
    /// The screen opened this frame.
    entered: bool,
    /// Put focus on the screen's first control.
    first: bool,
}

/// One row of the campaign list.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LevelEntry {
    /// Position in the campaign from 0; the list shows `index + 1`.
    pub index: usize,
    /// Level title.
    pub title: String,
    /// Difficulty label, e.g. `Easy`.
    pub difficulty: String,
    /// The player has won this level as it is now (`docs/design/menus.md`, *Campaign progress*).
    pub won: bool,
}

/// The level the player chose to start.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LevelChoice {
    /// A campaign level by its index in the list.
    Campaign(usize),
    /// A level string the player pasted or typed, trimmed.
    Custom(String),
}

/// What the app should do after a menu interaction.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MenuAction {
    /// Nothing.
    None,
    /// Build a match from this level, then call [`Menu::started`] or [`Menu::reject`].
    Start(LevelChoice),
    /// Read the system clipboard and hand the text to [`Menu::paste`].
    Paste,
    /// Change the pixel scale.
    SetPixelScale(u32),
}

/// An entry of the main menu.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MainItem {
    /// Resume the match in memory.
    Continue,
    /// Open the campaign list.
    Campaign,
    /// Open the level-string field.
    CustomLevel,
    /// Open the settings.
    Settings,
}

impl MainItem {
    /// Button text.
    pub fn label(self) -> &'static str {
        match self {
            MainItem::Continue => "CONTINUE",
            MainItem::Campaign => "CAMPAIGN",
            MainItem::CustomLevel => "CUSTOM LEVEL",
            MainItem::Settings => "SETTINGS",
        }
    }
}

/// The menu's state: the screen, the campaign rows, the custom field and its error.
#[derive(Debug, Clone)]
pub struct Menu {
    screen: Screen,
    levels: Vec<LevelEntry>,
    /// The list's row texts, laid out once from `levels`.
    rows: Vec<String>,
    can_continue: bool,
    custom: String,
    error: Option<String>,
    /// The screen drawn last frame, so keyboard focus can follow a change of screen.
    drawn: Option<Screen>,
}

impl Menu {
    /// A menu on the title screen with no match to continue.
    pub fn new(levels: Vec<LevelEntry>) -> Self {
        Self {
            screen: Screen::MainMenu,
            rows: level_rows(&levels),
            levels,
            can_continue: false,
            custom: String::new(),
            error: None,
            drawn: None,
        }
    }

    /// The screen to show.
    pub fn screen(&self) -> Screen {
        self.screen
    }

    /// The campaign rows.
    pub fn levels(&self) -> &[LevelEntry] {
        &self.levels
    }

    /// How many campaign levels are won, for the list's `N of M won` line.
    pub fn won_count(&self) -> usize {
        self.levels.iter().filter(|l| l.won).count()
    }

    /// Marks campaign level `index` as won, as the app does when the player wins it. An index the
    /// list does not have is ignored.
    pub fn mark_won(&mut self, index: usize) {
        let mut changed = false;
        for level in self
            .levels
            .iter_mut()
            .filter(|l| l.index == index && !l.won)
        {
            level.won = true;
            changed = true;
        }
        if changed {
            self.rows = level_rows(&self.levels);
        }
    }

    /// Whether a match is in memory for CONTINUE to resume.
    pub fn can_continue(&self) -> bool {
        self.can_continue
    }

    /// The text in the custom-level field.
    pub fn custom_text(&self) -> &str {
        &self.custom
    }

    /// The error to show on the current screen, if the last start or paste failed.
    pub fn error(&self) -> Option<&str> {
        self.error.as_deref()
    }

    /// The main menu's entries, top to bottom: CONTINUE only while a match is in memory.
    pub fn main_items(&self) -> &'static [MainItem] {
        if self.can_continue {
            &MAIN_ITEMS
        } else {
            &MAIN_ITEMS[1..]
        }
    }

    /// Activates a main-menu entry. CONTINUE without a match is ignored.
    pub fn choose(&mut self, item: MainItem) {
        let next = match item {
            MainItem::Continue if self.can_continue => Screen::Game,
            MainItem::Continue => return,
            MainItem::Campaign => Screen::LevelSelect,
            MainItem::CustomLevel => Screen::CustomLevel,
            MainItem::Settings => Screen::Settings,
        };
        self.go(next);
    }

    /// One step back, as Escape and the BACK buttons do: a sub-screen returns to the main menu,
    /// the game opens it, and the main menu resumes the match when there is one.
    pub fn back(&mut self) {
        let next = match self.screen {
            Screen::LevelSelect | Screen::CustomLevel | Screen::Settings | Screen::Game => {
                Screen::MainMenu
            }
            Screen::MainMenu if self.can_continue => Screen::Game,
            Screen::MainMenu => return,
        };
        self.go(next);
    }

    /// Asks to start campaign level `index`; out of range does nothing.
    pub fn pick(&self, index: usize) -> MenuAction {
        if index < self.levels.len() {
            MenuAction::Start(LevelChoice::Campaign(index))
        } else {
            MenuAction::None
        }
    }

    /// Replaces the custom field's text, as typing does, and clears a stale error.
    pub fn set_custom_text(&mut self, text: impl Into<String>) {
        self.custom = text.into();
        self.error = None;
    }

    /// Puts clipboard text into the custom field. A level is one line, so surrounding whitespace
    /// and line breaks a copy picked up are dropped. Text longer than [`MAX_LEVEL_CHARS`] is
    /// refused with a message and the field keeps what it had.
    pub fn paste(&mut self, text: &str) {
        let text = text.trim();
        match too_long(text) {
            Some(message) => self.error = Some(message),
            None => self.set_custom_text(text),
        }
    }

    /// Asks to start the level in the custom field. An empty field shows [`EMPTY_LEVEL`] instead,
    /// and one longer than [`MAX_LEVEL_CHARS`] says so; anything else goes to the app, which
    /// validates it with `cl-level`.
    pub fn submit_custom(&mut self) -> MenuAction {
        let text = self.custom.trim();
        if text.is_empty() {
            self.error = Some(EMPTY_LEVEL.to_owned());
            MenuAction::None
        } else if let Some(message) = too_long(text) {
            self.error = Some(message);
            MenuAction::None
        } else {
            MenuAction::Start(LevelChoice::Custom(text.to_owned()))
        }
    }

    /// The app could not do what was asked; `message` is shown on the current screen until the
    /// player edits the field or changes screen, cut to [`MAX_ERROR_CHARS`].
    pub fn reject(&mut self, message: impl Into<String>) {
        self.error = Some(elide(message.into(), MAX_ERROR_CHARS));
    }

    /// The app found a saved match to resume: CONTINUE is offered, and the screen stays where it
    /// is. Choosing it (or Escape on the title screen) shows [`Screen::Game`], which is when the
    /// app puts the saved match on screen.
    pub fn restored(&mut self) {
        self.can_continue = true;
    }

    /// The app started the requested match: the menu closes and CONTINUE becomes available.
    pub fn started(&mut self) {
        self.can_continue = true;
        self.go(Screen::Game);
    }

    /// Closes the menus onto the game screen, as when the app shows something over the match (the
    /// victory screen). CONTINUE stays as it was.
    pub fn close(&mut self) {
        self.go(Screen::Game);
    }

    /// The match in memory is over: the main menu opens, without CONTINUE.
    pub fn ended(&mut self) {
        self.can_continue = false;
        self.go(Screen::MainMenu);
    }

    fn go(&mut self, screen: Screen) {
        self.screen = screen;
        self.error = None;
    }

    /// Draws the current screen and returns what the app should do. `pixel_scale` is the scale in
    /// use, which the settings screen marks as selected.
    pub fn ui(&mut self, ctx: &egui::Context, pixel_scale: u32) -> MenuAction {
        if ctx.input(|i| i.key_pressed(Key::Escape)) {
            self.back();
        }
        // Keyboard focus follows the player into a new screen, and Tab or an arrow key with
        // nothing focused starts on the first control, so the menu works without a pointer.
        let had_focus = ctx.memory(|m| m.focused().is_some());
        let navigating = ctx.input(|i| {
            i.key_pressed(Key::Tab) || i.key_pressed(Key::ArrowDown) || i.key_pressed(Key::ArrowUp)
        });
        let entered = self.drawn != Some(self.screen);
        self.drawn = Some(self.screen);
        let focus = Focus {
            entered,
            first: (entered && had_focus) || (!had_focus && navigating),
        };

        if self.screen == Screen::Game {
            self.game_ui(ctx);
            return MenuAction::None;
        }
        let rect = panel_rect(ctx.content_rect());
        let mut action = MenuAction::None;
        // One area per screen: an area is laid out within the size it had last frame, so sharing
        // one would hold a long screen to the height of a short one.
        let name = match self.screen {
            Screen::MainMenu => "menu-main",
            Screen::LevelSelect => "menu-levels",
            Screen::CustomLevel => "menu-custom",
            Screen::Settings => "menu-settings",
            Screen::Game => return MenuAction::None,
        };
        hud_area(name)
            .fixed_pos(rect.center())
            .pivot(Align2::CENTER_CENTER)
            .constrain_to(rect)
            .show(ctx, |ui| {
                button_visuals(ui, Color32::TRANSPARENT);
                panel().inner_margin(PADDING).show(ui, |ui| {
                    let inner = rect.shrink(PADDING + BORDER);
                    ui.set_width(inner.width());
                    // The scroll area may use the whole panel height whatever the area's
                    // size last frame, and shrinks to its content below that.
                    egui::ScrollArea::vertical()
                        .min_scrolled_height(inner.height())
                        .max_height(inner.height())
                        .auto_shrink([false, true])
                        .show(ui, |ui| {
                            ui.spacing_mut().item_spacing = vec2(GAP, GAP);
                            action = self.screen_ui(ui, pixel_scale, focus);
                        });
                });
            });
        action
    }

    fn screen_ui(&mut self, ui: &mut egui::Ui, pixel_scale: u32, focus: Focus) -> MenuAction {
        ui.label(
            RichText::new("CLAIM LANDS")
                .size(BODY_PX)
                .color(theme::TEXT),
        );
        let subtitle = match self.screen {
            Screen::LevelSelect => "CAMPAIGN",
            Screen::CustomLevel => "CUSTOM LEVEL",
            Screen::Settings => "SETTINGS",
            Screen::MainMenu | Screen::Game => "",
        };
        if !subtitle.is_empty() {
            ui.label(label(subtitle));
        }
        if self.screen == Screen::LevelSelect {
            ui.label(label(&won_line(self.won_count(), self.levels.len())));
        }
        ui.add_space(GAP);
        match self.screen {
            Screen::MainMenu => {
                for (i, &item) in self.main_items().iter().enumerate() {
                    let r = wide_button(ui, item.label());
                    if focus.first && i == 0 {
                        r.request_focus();
                    }
                    if r.clicked() {
                        self.choose(item);
                    }
                }
                MenuAction::None
            }
            Screen::LevelSelect => self.level_select_ui(ui, focus.first),
            Screen::CustomLevel => self.custom_level_ui(ui, focus.entered),
            Screen::Settings => self.settings_ui(ui, pixel_scale, focus.first),
            Screen::Game => MenuAction::None,
        }
    }

    fn level_select_ui(&mut self, ui: &mut egui::Ui, focus_first: bool) -> MenuAction {
        let mut action = MenuAction::None;
        for (row, text) in self.rows.iter().enumerate() {
            let r = wide_button(ui, text);
            if focus_first && row == 0 {
                r.request_focus();
            }
            if r.clicked() {
                action = self.pick(self.levels[row].index);
            }
        }
        self.error_ui(ui);
        self.back_ui(ui);
        action
    }

    fn custom_level_ui(&mut self, ui: &mut egui::Ui, entered: bool) -> MenuAction {
        let mut action = MenuAction::None;
        ui.label(label("LEVEL STRING"));
        let field = ui.add(
            egui::TextEdit::singleline(&mut self.custom)
                .char_limit(MAX_LEVEL_CHARS)
                .hint_text("CL1;n=8;...")
                .font(egui::FontId::monospace(BODY_PX))
                .text_color(theme::TEXT)
                .margin(vec2(GAP, (TOUCH - BODY_PX) / 2.0))
                .desired_width(f32::INFINITY),
        );
        // Typing goes straight into the field: it takes focus whenever the screen opens.
        if entered {
            field.request_focus();
        }
        if field.changed() {
            self.error = None;
        }
        let submitted = field.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter));
        ui.horizontal(|ui| {
            let half = (ui.available_width() - GAP) / 2.0;
            if ui
                .add_sized([half, TOUCH], Button::new(text_of("PASTE")))
                .clicked()
            {
                action = MenuAction::Paste;
            }
            if ui
                .add_sized([half, TOUCH], Button::new(text_of("PLAY")))
                .clicked()
            {
                action = self.submit_custom();
            }
        });
        if submitted {
            // Enter takes focus from a single-line field; give it back so a rejected string can
            // be corrected straight away.
            field.request_focus();
            action = self.submit_custom();
        }
        self.error_ui(ui);
        self.back_ui(ui);
        action
    }

    fn settings_ui(
        &mut self,
        ui: &mut egui::Ui,
        pixel_scale: u32,
        focus_first: bool,
    ) -> MenuAction {
        let mut action = MenuAction::None;
        ui.label(label("PIXEL SIZE"));
        ui.horizontal(|ui| {
            for s in PIXEL_SCALES {
                let r = ui.add_sized(
                    [TOUCH, TOUCH],
                    Button::new(text_of(&format!("{s}×"))).selected(s == pixel_scale),
                );
                if focus_first && s == PIXEL_SCALES[0] {
                    r.request_focus();
                }
                if r.clicked() {
                    action = pixel_scale_action(pixel_scale, s);
                }
            }
        });
        self.back_ui(ui);
        action
    }

    fn error_ui(&self, ui: &mut egui::Ui) {
        if let Some(e) = &self.error {
            ui.label(label("ERROR"));
            ui.label(RichText::new(e.as_str()).size(BODY_PX).color(theme::GOLD));
        }
    }

    fn back_ui(&mut self, ui: &mut egui::Ui) {
        ui.add_space(GAP);
        if wide_button(ui, "BACK").clicked() {
            self.back();
        }
    }

    /// In a match: one button under the debug toggle that opens the main menu. Left of the toggle
    /// is where the REPLAY button appears with the debug panels.
    fn game_ui(&mut self, ctx: &egui::Context) {
        hud_area("menu-button")
            .anchor(Align2::RIGHT_TOP, vec2(-GUTTER, GUTTER + TOGGLE + GAP))
            .show(ctx, |ui| {
                // Over the planet the button carries the panel fill, as the prototype's `#dbg` does.
                button_visuals(ui, theme::PANEL);
                if ui
                    .add(Button::new(text_of("MENU")).min_size(vec2(TOUCH, TOUCH)))
                    .clicked()
                {
                    self.back();
                }
            });
    }
}

/// What a pixel-size button does: switch to `wanted` unless it is already in use or not offered.
pub fn pixel_scale_action(current: u32, wanted: u32) -> MenuAction {
    if wanted != current && PIXEL_SCALES.contains(&wanted) {
        MenuAction::SetPixelScale(wanted)
    } else {
        MenuAction::None
    }
}

/// The refusal for a level string over [`MAX_LEVEL_CHARS`], or `None` when it fits.
fn too_long(text: &str) -> Option<String> {
    let chars = text.chars().count();
    (chars > MAX_LEVEL_CHARS)
        .then(|| format!("level string too long: {chars} characters, at most {MAX_LEVEL_CHARS}"))
}

/// `message` cut to at most `max` characters by replacing its middle with `…`, so both the start
/// (the field) and the end (the reason) stay readable.
pub fn elide(message: String, max: usize) -> String {
    let chars = message.chars().count();
    if chars <= max {
        return message;
    }
    let keep = max.saturating_sub(1);
    let head = keep - keep / 3;
    let tail = keep / 3;
    let mut out: String = message.chars().take(head).collect();
    out.push('…');
    out.extend(message.chars().skip(chars - tail));
    out
}

/// The level list's progress line, e.g. `3 of 10 won`.
pub fn won_line(won: usize, total: usize) -> String {
    format!("{won} of {total} won")
}

/// The text of each campaign row: number, [`WON_MARK`] or a space, title and difficulty in aligned
/// columns. The type is monospace, so padding every title to the longest one lines the
/// difficulties up.
pub fn level_rows(levels: &[LevelEntry]) -> Vec<String> {
    let title_width = levels
        .iter()
        .map(|l| l.title.chars().count())
        .max()
        .unwrap_or(0);
    let difficulty_width = levels
        .iter()
        .map(|l| l.difficulty.chars().count())
        .max()
        .unwrap_or(0);
    levels
        .iter()
        .map(|l| {
            format!(
                "{:02} {} {:<title_width$}  {:>difficulty_width$}",
                l.index + 1,
                if l.won { WON_MARK } else { ' ' },
                l.title,
                l.difficulty
            )
        })
        .collect()
}

/// Where the menu panel may go inside the safe content area: a gutter on every side, the top row
/// left to the corner buttons, at most [`PANEL_MAX_WIDTH`] wide and centred. Never negative, even
/// on a screen smaller than the gutters.
pub fn panel_rect(content: Rect) -> Rect {
    let top = content.top() + GUTTER + TOUCH + GUTTER;
    let bottom = (content.bottom() - GUTTER).max(top);
    let left = content.left() + GUTTER;
    let right = (content.right() - GUTTER).max(left);
    let width = (right - left).min(PANEL_MAX_WIDTH);
    let x = left + (right - left - width) / 2.0;
    Rect::from_min_max(pos2(x, top), pos2(x + width, bottom))
}

/// Buttons as the prototype's `.btn`: `fill` at rest and under the pointer, a line border that
/// brightens on hover, and the teal focus ring for keyboard focus. egui draws a focused or pressed
/// widget with its `active` visuals, so the ring also marks a press.
fn button_visuals(ui: &mut egui::Ui, fill: Color32) {
    let w = &mut ui.visuals_mut().widgets;
    w.inactive.weak_bg_fill = fill;
    w.hovered.weak_bg_fill = fill;
    w.active.weak_bg_fill = fill;
    w.active.bg_stroke = Stroke::new(FOCUS_RING, theme::TEAL);
    w.active.fg_stroke = Stroke::new(BORDER, theme::TEXT);
}

fn text_of(text: &str) -> RichText {
    RichText::new(text).size(BODY_PX)
}

fn wide_button(ui: &mut egui::Ui, text: &str) -> egui::Response {
    ui.add_sized([ui.available_width(), TOUCH], Button::new(text_of(text)))
}

#[cfg(test)]
#[allow(clippy::pedantic)]
mod tests {
    use super::*;

    fn entries() -> Vec<LevelEntry> {
        [
            ("Quiet Shore", "Easy"),
            ("Two Rivers", "Normal"),
            ("Last Stand", "Brutal"),
        ]
        .into_iter()
        .enumerate()
        .map(|(index, (title, difficulty))| LevelEntry {
            index,
            title: title.to_owned(),
            difficulty: difficulty.to_owned(),
            won: false,
        })
        .collect()
    }

    fn menu() -> Menu {
        Menu::new(entries())
    }

    #[test]
    fn the_menu_opens_on_the_title_screen_without_continue() {
        let m = menu();
        assert_eq!(m.screen(), Screen::MainMenu);
        assert!(!m.can_continue());
        assert_eq!(
            m.main_items(),
            [
                MainItem::Campaign,
                MainItem::CustomLevel,
                MainItem::Settings
            ]
        );
    }

    #[test]
    fn each_main_item_opens_its_screen() {
        for (item, screen) in [
            (MainItem::Campaign, Screen::LevelSelect),
            (MainItem::CustomLevel, Screen::CustomLevel),
            (MainItem::Settings, Screen::Settings),
        ] {
            let mut m = menu();
            m.choose(item);
            assert_eq!(m.screen(), screen, "{item:?}");
            m.back();
            assert_eq!(m.screen(), Screen::MainMenu, "back from {screen:?}");
        }
    }

    #[test]
    fn continue_needs_a_match_in_memory() {
        let mut m = menu();
        m.choose(MainItem::Continue);
        assert_eq!(m.screen(), Screen::MainMenu);
        m.back();
        assert_eq!(m.screen(), Screen::MainMenu, "nothing to go back to");
    }

    #[test]
    fn a_campaign_level_is_started_from_the_list() {
        let mut m = menu();
        m.choose(MainItem::Campaign);
        assert_eq!(m.pick(2), MenuAction::Start(LevelChoice::Campaign(2)));
        assert_eq!(m.pick(3), MenuAction::None, "past the end of the list");
        m.started();
        assert_eq!(m.screen(), Screen::Game);
        assert!(m.can_continue());
    }

    #[test]
    fn a_started_match_can_be_left_and_resumed() {
        let mut m = menu();
        m.started();
        m.back();
        assert_eq!(m.screen(), Screen::MainMenu, "the game opens the menu");
        assert_eq!(m.main_items()[0], MainItem::Continue);
        m.choose(MainItem::Continue);
        assert_eq!(m.screen(), Screen::Game);
        m.back();
        m.back();
        assert_eq!(m.screen(), Screen::Game, "back on the title screen resumes");
    }

    #[test]
    fn a_restored_match_offers_continue_on_the_title_screen() {
        let mut m = menu();
        m.restored();
        assert_eq!(m.screen(), Screen::MainMenu, "the menu stays up");
        assert!(m.can_continue());
        assert_eq!(m.main_items()[0], MainItem::Continue);
        m.choose(MainItem::Continue);
        assert_eq!(m.screen(), Screen::Game);
        let mut m = menu();
        m.restored();
        m.back();
        assert_eq!(m.screen(), Screen::Game, "Escape resumes it too");
    }

    #[test]
    fn a_custom_level_is_submitted_trimmed() {
        let mut m = menu();
        m.choose(MainItem::CustomLevel);
        m.set_custom_text("  CL1;n=4\n");
        assert_eq!(
            m.submit_custom(),
            MenuAction::Start(LevelChoice::Custom("CL1;n=4".to_owned()))
        );
        assert_eq!(m.error(), None);
    }

    #[test]
    fn an_empty_custom_level_is_refused_without_asking_the_app() {
        for text in ["", "   ", "\n\t"] {
            let mut m = menu();
            m.choose(MainItem::CustomLevel);
            m.set_custom_text(text);
            assert_eq!(m.submit_custom(), MenuAction::None, "{text:?}");
            assert_eq!(m.error(), Some(EMPTY_LEVEL), "{text:?}");
            assert_eq!(m.screen(), Screen::CustomLevel);
        }
    }

    #[test]
    fn a_rejected_level_shows_the_message_until_the_field_changes() {
        let mut m = menu();
        m.choose(MainItem::CustomLevel);
        m.set_custom_text("CL1;n=99");
        let _ = m.submit_custom();
        m.reject("n=\"99\": expected 2 to 12");
        assert_eq!(
            m.screen(),
            Screen::CustomLevel,
            "the player stays to fix it"
        );
        assert_eq!(m.error(), Some("n=\"99\": expected 2 to 12"));
        assert!(!m.can_continue(), "a refused level starts nothing");
        m.set_custom_text("CL1;n=9");
        assert_eq!(m.error(), None, "editing clears the error");
        m.reject("again");
        m.back();
        assert_eq!(m.error(), None, "leaving the screen clears the error");
        m.choose(MainItem::CustomLevel);
        assert_eq!(m.custom_text(), "CL1;n=9", "the text survives a round trip");
    }

    #[test]
    fn pasting_replaces_the_field_with_one_trimmed_line() {
        let mut m = menu();
        m.choose(MainItem::CustomLevel);
        m.set_custom_text("old");
        m.reject("stale");
        m.paste("\r\nCL1;n=8;seed=3\r\n");
        assert_eq!(m.custom_text(), "CL1;n=8;seed=3");
        assert_eq!(m.error(), None);
    }

    #[test]
    fn a_paste_over_the_limit_is_refused_and_the_field_kept() {
        let mut m = menu();
        m.choose(MainItem::CustomLevel);
        m.set_custom_text("CL1;n=4");
        let huge = "x".repeat(MAX_LEVEL_CHARS + 1);
        m.paste(&huge);
        assert_eq!(m.custom_text(), "CL1;n=4");
        let e = m.error().expect("refused");
        assert!(e.starts_with("level string too long"), "{e}");
        m.paste(&"x".repeat(MAX_LEVEL_CHARS));
        assert_eq!(
            m.custom_text().len(),
            MAX_LEVEL_CHARS,
            "exactly the limit fits"
        );
        assert_eq!(m.error(), None);
        m.set_custom_text(huge);
        assert_eq!(m.submit_custom(), MenuAction::None, "typed past the limit");
        assert!(m.error().is_some());
    }

    #[test]
    fn a_long_rejection_keeps_its_start_and_its_reason() {
        let mut m = menu();
        m.choose(MainItem::CustomLevel);
        let quoted = "x".repeat(5_000_000);
        m.reject(format!("tiles: entry {quoted:?}: terrain given twice"));
        let e = m.error().expect("shown");
        assert_eq!(e.chars().count(), MAX_ERROR_CHARS);
        assert!(e.starts_with("tiles: entry \"xxx"), "{e}");
        assert!(e.ends_with("terrain given twice"), "{e}");
        assert!(e.contains('…'));
        assert_eq!(elide("short".to_owned(), MAX_ERROR_CHARS), "short");
        assert_eq!(elide("abcdef".to_owned(), 4), "ab…f");
        assert_eq!(elide("é".repeat(10), 4), "éé…é", "cuts on characters");
    }

    #[test]
    fn an_ended_match_returns_to_the_menu_without_continue() {
        let mut m = menu();
        m.close();
        assert_eq!(m.screen(), Screen::Game);
        assert!(!m.can_continue(), "closing the menus starts nothing");
        m.started();
        m.back();
        m.close();
        assert_eq!(m.screen(), Screen::Game);
        assert!(m.can_continue(), "closing keeps the match");
        m.ended();
        assert_eq!(m.screen(), Screen::MainMenu);
        assert!(!m.can_continue());
        m.back();
        assert_eq!(m.screen(), Screen::MainMenu, "nothing to resume");
    }

    #[test]
    fn starting_clears_an_error_and_closes_the_menu() {
        let mut m = menu();
        m.choose(MainItem::Campaign);
        m.reject("clipboard: denied");
        m.started();
        assert_eq!(m.error(), None);
        assert_eq!(m.screen(), Screen::Game);
    }

    #[test]
    fn pixel_size_buttons_change_only_to_another_offered_scale() {
        assert_eq!(pixel_scale_action(3, 1), MenuAction::SetPixelScale(1));
        assert_eq!(pixel_scale_action(3, 4), MenuAction::SetPixelScale(4));
        assert_eq!(pixel_scale_action(3, 3), MenuAction::None, "already in use");
        assert_eq!(pixel_scale_action(3, 0), MenuAction::None, "not offered");
        assert_eq!(pixel_scale_action(3, 5), MenuAction::None, "not offered");
    }

    #[test]
    fn level_rows_number_from_one_and_align_the_difficulties() {
        let rows = level_rows(&entries());
        assert_eq!(
            rows,
            [
                "01   Quiet Shore    Easy",
                "02   Two Rivers   Normal",
                "03   Last Stand   Brutal",
            ]
        );
        let widths: Vec<_> = rows.iter().map(|r| r.chars().count()).collect();
        assert!(widths.windows(2).all(|w| w[0] == w[1]), "{rows:?}");
        assert!(level_rows(&[]).is_empty());
    }

    #[test]
    fn a_won_level_shows_its_mark_and_counts_in_the_header() {
        let mut levels = entries();
        levels[2].won = true;
        let mut m = Menu::new(levels);
        assert_eq!(m.won_count(), 1);
        assert_eq!(won_line(m.won_count(), m.levels().len()), "1 of 3 won");
        assert_eq!(m.rows[2], "03 ● Last Stand   Brutal");
        assert_eq!(m.rows[0], "01   Quiet Shore    Easy");
        m.mark_won(0);
        assert!(m.levels()[0].won);
        assert_eq!(
            m.rows[0], "01 ● Quiet Shore    Easy",
            "the row is laid out again"
        );
        assert_eq!(m.won_count(), 2);
        m.mark_won(0);
        m.mark_won(7);
        assert_eq!(m.won_count(), 2, "again, or past the list: nothing");
        let widths: Vec<_> = m.rows.iter().map(|r| r.chars().count()).collect();
        assert!(widths.windows(2).all(|w| w[0] == w[1]), "{:?}", m.rows);
        assert_eq!(won_line(0, 10), "0 of 10 won");
    }

    #[test]
    fn the_won_mark_is_one_column_of_the_monospace_font() {
        // A glyph from a fallback font would be another width and shift the marked rows.
        let ctx = egui::Context::default();
        let mut output = ctx.run_ui(egui::RawInput::default(), |_| {});
        output.textures_delta.clear();
        ctx.fonts_mut(|fonts| {
            let font = egui::FontId::monospace(BODY_PX);
            assert!(fonts.has_glyph(&font, WON_MARK));
            assert_eq!(
                fonts.glyph_width(&font, WON_MARK),
                fonts.glyph_width(&font, '0')
            );
        });
    }

    #[test]
    fn level_rows_pad_by_characters_not_bytes() {
        let levels = vec![
            LevelEntry {
                index: 9,
                title: "Ödland".to_owned(),
                difficulty: "Hard".to_owned(),
                won: false,
            },
            LevelEntry {
                index: 10,
                title: "Isles".to_owned(),
                difficulty: "Easy".to_owned(),
                won: true,
            },
        ];
        assert_eq!(
            level_rows(&levels),
            ["10   Ödland  Hard", "11 ● Isles   Easy"]
        );
    }

    /// Runs one frame of the menu on a 390 × 844 screen with `events` as the input.
    fn frame(ctx: &egui::Context, m: &mut Menu, events: Vec<egui::Event>) -> MenuAction {
        let input = egui::RawInput {
            screen_rect: Some(Rect::from_min_size(pos2(0.0, 0.0), vec2(390.0, 844.0))),
            events,
            ..Default::default()
        };
        let mut action = MenuAction::None;
        let mut output = ctx.run_ui(input, |ui| action = m.ui(ui.ctx(), 3));
        // No renderer here to upload the font atlas to.
        output.textures_delta.clear();
        action
    }

    fn key(key: Key) -> Vec<egui::Event> {
        [true, false]
            .map(|pressed| egui::Event::Key {
                key,
                physical_key: None,
                pressed,
                repeat: false,
                modifiers: egui::Modifiers::NONE,
            })
            .to_vec()
    }

    #[test]
    fn every_screen_paints_at_full_strength_on_a_held_clock() {
        // The screenshot harness freezes egui's clock (#127): an area that faded in would stay
        // half drawn. Every fill and line must be a theme colour as it is, every text unfaded.
        let ctx = egui::Context::default();
        theme::apply(&ctx);
        let field = ctx.global_style().visuals.text_edit_bg_color();
        let palette = [
            Color32::TRANSPARENT,
            theme::PANEL,
            theme::LINE,
            theme::MUTED,
            theme::TEXT,
            theme::GOLD,
            theme::TEAL,
            theme::INK,
            field,
        ];
        let mut levels = entries();
        levels[1].won = true;
        let mut m = Menu::new(levels);
        m.started();
        for screen in [
            Screen::MainMenu,
            Screen::LevelSelect,
            Screen::CustomLevel,
            Screen::Settings,
            Screen::Game,
        ] {
            m.back();
            match screen {
                Screen::LevelSelect => m.choose(MainItem::Campaign),
                Screen::CustomLevel => m.choose(MainItem::CustomLevel),
                Screen::Settings => m.choose(MainItem::Settings),
                Screen::Game => m.choose(MainItem::Continue),
                Screen::MainMenu => {}
            }
            assert_eq!(m.screen(), screen);
            for n in 0..3 {
                let input = egui::RawInput {
                    screen_rect: Some(Rect::from_min_size(pos2(0.0, 0.0), vec2(390.0, 844.0))),
                    time: Some(0.0),
                    ..Default::default()
                };
                let mut output = ctx.run_ui(input, |ui| {
                    let _ = m.ui(ui.ctx(), 3);
                });
                output.textures_delta.clear();
                let mut panels = 0;
                for shape in output.shapes.iter().map(|c| &c.shape) {
                    match shape {
                        egui::Shape::Rect(r) => {
                            assert!(palette.contains(&r.fill), "{screen:?} {n}: fill {r:?}");
                            assert!(
                                palette.contains(&r.stroke.color),
                                "{screen:?} {n}: line {r:?}"
                            );
                            panels += usize::from(r.fill == theme::PANEL);
                        }
                        egui::Shape::Text(t) => {
                            assert_eq!(
                                t.opacity_factor,
                                1.0,
                                "{screen:?} {n}: {}",
                                t.galley.text()
                            );
                        }
                        _ => {}
                    }
                }
                // A new area spends its first frame on an invisible sizing pass.
                assert!(
                    n == 0 || panels > 0,
                    "{screen:?} {n}: no panel-filled shape"
                );
            }
        }
    }

    #[test]
    fn every_control_on_every_screen_is_touch_sized() {
        let ctx = egui::Context::default();
        theme::apply(&ctx);
        // Text can be selected, so it senses a press; it is no control. The buttons and the
        // level-string field are what is left.
        ctx.all_styles_mut(|s| s.interaction.selectable_labels = false);
        let mut levels = entries();
        levels[0].won = true;
        let mut m = Menu::new(levels);
        m.started();
        for (item, screen) in [
            (None, Screen::MainMenu),
            (Some(MainItem::Campaign), Screen::LevelSelect),
            (Some(MainItem::CustomLevel), Screen::CustomLevel),
            (Some(MainItem::Settings), Screen::Settings),
            (Some(MainItem::Continue), Screen::Game),
        ] {
            m.back();
            if let Some(item) = item {
                m.choose(item);
            }
            assert_eq!(m.screen(), screen);
            for _ in 0..3 {
                frame(&ctx, &mut m, vec![]);
            }
            let controls: Vec<Rect> = ctx.viewport(|v| {
                v.prev_pass
                    .widgets
                    .layers()
                    .flat_map(|(_, widgets)| widgets.iter())
                    .filter(|w| w.visible && w.enabled && w.sense.senses_click())
                    .map(|w| w.interact_rect)
                    .collect()
            });
            assert!(!controls.is_empty(), "{screen:?}: no controls");
            for r in controls {
                assert!(
                    r.width() >= TOUCH - 0.5 && r.height() >= TOUCH - 0.5,
                    "{screen:?}: {r:?} is under {TOUCH} px"
                );
            }
        }
    }

    #[test]
    fn the_level_list_says_how_many_levels_are_won() {
        let ctx = egui::Context::default();
        theme::apply(&ctx);
        let mut levels = entries();
        levels[1].won = true;
        let mut m = Menu::new(levels);
        m.choose(MainItem::Campaign);
        let texts = |ctx: &egui::Context, m: &mut Menu| {
            let input = egui::RawInput {
                screen_rect: Some(Rect::from_min_size(pos2(0.0, 0.0), vec2(390.0, 844.0))),
                ..Default::default()
            };
            let mut output = ctx.run_ui(input, |ui| {
                let _ = m.ui(ui.ctx(), 3);
            });
            output.textures_delta.clear();
            output
                .shapes
                .into_iter()
                .filter_map(|c| match c.shape {
                    egui::Shape::Text(t) => Some(t.galley.text().to_owned()),
                    _ => None,
                })
                .collect::<Vec<_>>()
        };
        texts(&ctx, &mut m);
        let shown = texts(&ctx, &mut m);
        assert!(shown.iter().any(|t| t == "1 OF 3 WON"), "{shown:?}");
        assert!(
            shown.iter().any(|t| t == "02 ● Two Rivers   Normal"),
            "{shown:?}"
        );
        m.mark_won(2);
        let shown = texts(&ctx, &mut m);
        assert!(shown.iter().any(|t| t == "2 OF 3 WON"), "{shown:?}");
        m.back();
        texts(&ctx, &mut m);
        let shown = texts(&ctx, &mut m);
        assert!(
            !shown.iter().any(|t| t.ends_with(" WON")),
            "only the list: {shown:?}"
        );
    }

    #[test]
    fn the_menu_is_driven_by_the_keyboard_alone() {
        let ctx = egui::Context::default();
        theme::apply(&ctx);
        let mut m = menu();
        frame(&ctx, &mut m, vec![]);
        frame(&ctx, &mut m, key(Key::Tab));
        frame(&ctx, &mut m, vec![]);
        let focused = ctx.memory(|mem| mem.focused());
        assert!(focused.is_some(), "Tab focuses a control");
        frame(&ctx, &mut m, key(Key::Enter));
        frame(&ctx, &mut m, vec![]);
        assert_eq!(m.screen(), Screen::LevelSelect, "Enter on the first entry");
        frame(&ctx, &mut m, vec![]);
        assert!(
            ctx.memory(|mem| mem.focused()).is_some(),
            "focus follows into the new screen"
        );
        let mut started = MenuAction::None;
        for _ in 0..3 {
            let a = frame(&ctx, &mut m, key(Key::Enter));
            if a != MenuAction::None {
                started = a;
            }
        }
        assert_eq!(started, MenuAction::Start(LevelChoice::Campaign(0)));
        frame(&ctx, &mut m, key(Key::Escape));
        assert_eq!(m.screen(), Screen::MainMenu, "Escape goes back");
    }

    #[test]
    fn typing_and_enter_submit_the_custom_level() {
        let ctx = egui::Context::default();
        let mut m = menu();
        m.choose(MainItem::CustomLevel);
        frame(&ctx, &mut m, vec![]);
        frame(&ctx, &mut m, vec![egui::Event::Text("CL1;n=4".to_owned())]);
        assert_eq!(m.custom_text(), "CL1;n=4", "the field has focus on entry");
        let mut action = MenuAction::None;
        for _ in 0..2 {
            let a = frame(&ctx, &mut m, key(Key::Enter));
            if a != MenuAction::None {
                action = a;
            }
        }
        assert_eq!(
            action,
            MenuAction::Start(LevelChoice::Custom("CL1;n=4".to_owned()))
        );
    }

    #[test]
    fn the_panel_fits_a_desktop_window_centred_and_capped() {
        let r = panel_rect(Rect::from_min_size(pos2(0.0, 0.0), vec2(1280.0, 800.0)));
        assert_eq!(r.width(), PANEL_MAX_WIDTH);
        assert_eq!(r.center().x, 640.0);
        assert_eq!(
            r.top(),
            GUTTER + TOUCH + GUTTER,
            "clear of the corner buttons"
        );
        assert_eq!(r.bottom(), 800.0 - GUTTER);
    }

    #[test]
    fn the_panel_fits_a_phone_inside_its_safe_area() {
        // iPhone 12-class portrait screen with the notch and home indicator taken out.
        let content = Rect::from_min_max(pos2(0.0, 47.0), pos2(390.0, 810.0));
        let r = panel_rect(content);
        assert!(content.contains_rect(r), "{r:?} outside {content:?}");
        assert!(r.left() >= GUTTER && r.right() <= 390.0 - GUTTER, "{r:?}");
        assert_eq!(r.center().x, 195.0);
        assert_eq!(r.top(), 47.0 + GUTTER + TOUCH + GUTTER);
        assert!(
            r.width() >= TOUCH * 4.0 + GAP * 3.0 + 2.0 * PADDING,
            "settings row fits"
        );
    }

    #[test]
    fn the_panel_takes_the_full_width_of_a_narrow_phone() {
        let r = panel_rect(Rect::from_min_size(pos2(0.0, 0.0), vec2(320.0, 568.0)));
        assert_eq!((r.left(), r.right()), (GUTTER, 320.0 - GUTTER));
    }

    #[test]
    fn the_panel_never_inverts_on_a_tiny_screen() {
        let r = panel_rect(Rect::from_min_size(pos2(0.0, 0.0), vec2(10.0, 20.0)));
        assert!(r.width() >= 0.0 && r.height() >= 0.0, "{r:?}");
    }
}
