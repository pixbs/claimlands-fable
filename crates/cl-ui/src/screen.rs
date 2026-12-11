//! Which screen the app is showing. Every full-screen state of the UI is one variant here, so the
//! app dispatches on a single value and a new screen (the in-game HUD, the replay viewer, the
//! victory screen) joins by adding a variant rather than another flag.

/// The screen the app shows.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum Screen {
    /// The title menu: continue, campaign, custom level, settings.
    #[default]
    MainMenu,
    /// The campaign list.
    LevelSelect,
    /// The field for a pasted level string.
    CustomLevel,
    /// Player settings.
    Settings,
    /// A match in play; the menus are closed.
    Game,
}

impl Screen {
    /// Whether this is one of the menu screens, which draw over the planet and take the input.
    pub fn is_menu(self) -> bool {
        !matches!(self, Screen::Game)
    }
}

#[cfg(test)]
#[allow(clippy::pedantic)]
mod tests {
    use super::*;

    #[test]
    fn only_the_game_is_not_a_menu() {
        for s in [
            Screen::MainMenu,
            Screen::LevelSelect,
            Screen::CustomLevel,
            Screen::Settings,
        ] {
            assert!(s.is_menu(), "{s:?}");
        }
        assert!(!Screen::Game.is_menu());
        assert_eq!(Screen::default(), Screen::MainMenu);
    }
}
