//! The paste shortcut on the web, so a level string copied elsewhere reaches the menu's field.
//!
//! egui-winit is built without its clipboard feature, and on the web its paste shortcut only sees
//! text copied inside the game: winit cancels the browser's own `paste` event along with the key's
//! default action. So on the web the app spots the shortcut itself and reads the system clipboard
//! through [`crate::platform::read_clipboard`], as the menu's and the replay viewer's PASTE buttons
//! do; the text reaches egui as a paste on a later frame.

use winit::keyboard::{Key, KeyCode, ModifiersState, NamedKey, PhysicalKey};

/// Whether the app reads the clipboard for the paste shortcut itself: on the web, where egui-winit
/// would paste only its in-game clipboard. Elsewhere egui-winit handles the shortcut.
pub(crate) const INTERCEPT_SHORTCUT: bool = cfg!(target_arch = "wasm32");

/// Whether a key press is the paste shortcut: the Paste key, or V with exactly one of Ctrl and
/// Cmd. Both are accepted on every platform because the web build cannot tell a Mac from a PC at
/// compile time. The physical key counts too, so layouts without a Latin V still paste.
pub(crate) fn is_paste_shortcut(
    logical: &Key,
    physical: PhysicalKey,
    modifiers: ModifiersState,
) -> bool {
    if matches!(logical, Key::Named(NamedKey::Paste)) {
        return true;
    }
    let command_only = (modifiers.control_key() != modifiers.super_key())
        && !modifiers.alt_key()
        && !modifiers.shift_key();
    let v = matches!(logical, Key::Character(c) if c.eq_ignore_ascii_case("v"))
        || physical == PhysicalKey::Code(KeyCode::KeyV);
    command_only && v
}

#[cfg(test)]
#[allow(clippy::pedantic)]
mod tests {
    use super::*;

    fn v() -> Key {
        Key::Character("v".into())
    }

    #[test]
    fn ctrl_or_cmd_v_pastes() {
        let code = PhysicalKey::Code(KeyCode::KeyV);
        assert!(is_paste_shortcut(&v(), code, ModifiersState::CONTROL));
        assert!(is_paste_shortcut(&v(), code, ModifiersState::SUPER));
        assert!(is_paste_shortcut(
            &Key::Character("V".into()),
            code,
            ModifiersState::CONTROL
        ));
        assert!(is_paste_shortcut(
            &Key::Named(NamedKey::Paste),
            PhysicalKey::Code(KeyCode::Paste),
            ModifiersState::empty()
        ));
    }

    #[test]
    fn a_non_latin_layout_pastes_by_the_physical_key() {
        let cyrillic = Key::Character("м".into());
        assert!(is_paste_shortcut(
            &cyrillic,
            PhysicalKey::Code(KeyCode::KeyV),
            ModifiersState::CONTROL
        ));
    }

    #[test]
    fn other_combinations_do_not_paste() {
        let code = PhysicalKey::Code(KeyCode::KeyV);
        assert!(
            !is_paste_shortcut(&v(), code, ModifiersState::empty()),
            "plain v"
        );
        assert!(!is_paste_shortcut(
            &v(),
            code,
            ModifiersState::CONTROL | ModifiersState::SHIFT
        ));
        assert!(!is_paste_shortcut(
            &v(),
            code,
            ModifiersState::CONTROL | ModifiersState::ALT
        ));
        assert!(!is_paste_shortcut(
            &v(),
            code,
            ModifiersState::CONTROL | ModifiersState::SUPER
        ));
        assert!(!is_paste_shortcut(
            &Key::Character("c".into()),
            PhysicalKey::Code(KeyCode::KeyC),
            ModifiersState::CONTROL
        ));
    }
}
