//! Reading the system clipboard, so a level string copied elsewhere can be pasted into the menu.
//!
//! egui-winit is built without its clipboard feature, and on the web its paste shortcut only sees
//! text copied inside the game: winit cancels the browser's own `paste` event along with the key's
//! default action. So on the web the shortcut and the PASTE button both ask
//! `navigator.clipboard.readText()`, which answers asynchronously; the result waits in a [`Pasted`]
//! queue until the next frame hands it to egui or to the menu. Android and iOS have no clipboard
//! binding in winit yet, so a request there reports [`UNAVAILABLE`] and the PASTE button is hidden.

use std::cell::RefCell;
use std::rc::Rc;

use winit::keyboard::{Key, KeyCode, ModifiersState, NamedKey, PhysicalKey};

/// Whether this platform can read the system clipboard.
pub(crate) const AVAILABLE: bool = cfg!(target_arch = "wasm32");

/// The message a request gets where the clipboard cannot be read.
pub(crate) const UNAVAILABLE: &str = "clipboard: not available on this device";

/// Where text read from the clipboard goes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum PasteInto {
    /// The focused egui text field, at its cursor: the paste shortcut.
    Focused,
    /// The menu's level-string field, replacing its text: the PASTE button.
    CustomLevel,
}

/// Finished clipboard reads in the order they completed: the text, or why it could not be read.
pub(crate) type Pasted = Rc<RefCell<Vec<(PasteInto, Result<String, String>)>>>;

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

/// Starts reading the clipboard; the result lands in `done`.
#[cfg(target_arch = "wasm32")]
pub(crate) fn read(into: PasteInto, done: &Pasted) {
    use wasm_bindgen::JsCast;
    use wasm_bindgen_futures::js_sys;

    // `navigator.clipboard` is undefined outside a secure context; calling into it would throw.
    let clipboard = web_sys::window()
        .map(|w| w.navigator().clipboard())
        .filter(|c| !c.is_undefined());
    let Some(clipboard) = clipboard else {
        done.borrow_mut().push((into, Err(UNAVAILABLE.to_owned())));
        return;
    };
    let promise = clipboard.read_text();
    let done = done.clone();
    wasm_bindgen_futures::spawn_local(async move {
        let result = wasm_bindgen_futures::JsFuture::from(promise)
            .await
            .map(|text| text.as_string().unwrap_or_default())
            .map_err(|e| {
                let why = e
                    .dyn_ref::<js_sys::Error>()
                    .map_or_else(|| format!("{e:?}"), |e| String::from(e.message()));
                format!("clipboard: {why}")
            });
        done.borrow_mut().push((into, result));
    });
}

/// Starts reading the clipboard; the result lands in `done`. Nothing to read here.
#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn read(into: PasteInto, done: &Pasted) {
    done.borrow_mut().push((into, Err(UNAVAILABLE.to_owned())));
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

    #[test]
    #[cfg(not(target_arch = "wasm32"))]
    fn a_read_where_there_is_no_clipboard_reports_why() {
        let done = Pasted::default();
        read(PasteInto::CustomLevel, &done);
        assert_eq!(
            done.borrow().as_slice(),
            [(PasteInto::CustomLevel, Err(UNAVAILABLE.to_owned()))]
        );
    }
}
