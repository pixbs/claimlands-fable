//! Entry points per platform. Everything above this module is target-agnostic.

use winit::window::WindowAttributes;

/// Window attributes shared by every platform.
#[allow(dead_code)]
fn attributes() -> WindowAttributes {
    WindowAttributes::default().with_title("Claim Lands")
}

#[allow(unused_imports)]
use crate::App;

/// Whether the player has asked the system for less motion. Read once at start-up, as the
/// prototype reads `matchMedia('(prefers-reduced-motion: reduce)')` once.
#[cfg(target_arch = "wasm32")]
pub(crate) fn prefers_reduced_motion() -> bool {
    web_sys::window()
        .and_then(|w| {
            w.match_media("(prefers-reduced-motion: reduce)")
                .ok()
                .flatten()
        })
        .is_some_and(|m| m.matches())
}

/// Off outside the web: Android and iOS keep their reduce-motion switches behind platform APIs this
/// shell does not call yet (#45), so they animate.
#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn prefers_reduced_motion() -> bool {
    false
}

/// Reads the system clipboard into `slot` for the replay viewer's PASTE. The web's Clipboard API
/// answers asynchronously, so the text lands on a later frame; it is missing outside a secure
/// context, and the browser may ask the player first.
#[cfg(target_arch = "wasm32")]
pub(crate) fn read_clipboard(_state: &mut egui_winit::State, slot: &crate::viewer::ClipboardSlot) {
    let Some(clipboard) = web_clipboard() else {
        *slot.borrow_mut() = Some(Err(NO_WEB_CLIPBOARD.into()));
        return;
    };
    let read = wasm_bindgen_futures::JsFuture::from(clipboard.read_text());
    let slot = slot.clone();
    wasm_bindgen_futures::spawn_local(async move {
        let result = read
            .await
            .map(|text| text.as_string().unwrap_or_default())
            .map_err(|e| format!("the browser refused the clipboard: {e:?}"));
        *slot.borrow_mut() = Some(result);
    });
}

/// Reads the clipboard through egui-winit, which holds its own in-app clipboard where the platform
/// offers none to it (Android and iOS).
#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn read_clipboard(state: &mut egui_winit::State, slot: &crate::viewer::ClipboardSlot) {
    *slot.borrow_mut() = Some(
        state
            .clipboard_text()
            .ok_or_else(|| "the clipboard holds no text".to_owned()),
    );
}

/// Hands text egui copied to the browser's clipboard. egui-winit has no web clipboard of its own,
/// so without this a copy would never leave the page. A failure is reported through `slot`.
#[cfg(target_arch = "wasm32")]
pub(crate) fn write_clipboard(text: &str, slot: &crate::viewer::ClipboardSlot) {
    let Some(clipboard) = web_clipboard() else {
        *slot.borrow_mut() = Some(Err(NO_WEB_CLIPBOARD.into()));
        return;
    };
    let write = wasm_bindgen_futures::JsFuture::from(clipboard.write_text(text));
    let slot = slot.clone();
    wasm_bindgen_futures::spawn_local(async move {
        if let Err(e) = write.await {
            *slot.borrow_mut() = Some(Err(format!("the browser refused the clipboard: {e:?}")));
        }
    });
}

/// Elsewhere egui-winit delivers egui's copies itself.
#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn write_clipboard(_text: &str, _slot: &crate::viewer::ClipboardSlot) {}

/// Why the web has no clipboard to offer.
#[cfg(target_arch = "wasm32")]
const NO_WEB_CLIPBOARD: &str = "no clipboard here: the page needs https or localhost";

/// `navigator.clipboard`, which is `undefined` outside a secure context.
#[cfg(target_arch = "wasm32")]
fn web_clipboard() -> Option<web_sys::Clipboard> {
    let clipboard = web_sys::window()?.navigator().clipboard();
    (!clipboard.is_undefined()).then_some(clipboard)
}

/// Web: install hooks, append a full-window canvas to the document and spawn the event loop.
#[cfg(target_arch = "wasm32")]
#[wasm_bindgen::prelude::wasm_bindgen(start)]
pub fn start() {
    use winit::platform::web::{EventLoopExtWebSys, WindowAttributesExtWebSys};
    console_error_panic_hook::set_once();
    let _ = console_log::init_with_level(log::Level::Info);
    let event_loop = winit::event_loop::EventLoop::new().expect("event loop");
    let attrs = attributes().with_append(true).with_prevent_default(true);
    event_loop.spawn_app(App::new(attrs));
}

/// Android: the `GameActivity` entry point.
#[cfg(target_os = "android")]
#[unsafe(no_mangle)]
fn android_main(android_app: android_activity::AndroidApp) {
    use winit::platform::android::EventLoopBuilderExtAndroid;
    android_logger::init_once(
        android_logger::Config::default().with_max_level(log::LevelFilter::Info),
    );
    let event_loop = winit::event_loop::EventLoop::builder()
        .with_android_app(android_app)
        .build()
        .expect("event loop");
    let mut app = App::new(attributes());
    event_loop.run_app(&mut app).expect("event loop");
}

/// iOS: called from the Xcode project's `main.m`; never returns.
#[cfg(target_os = "ios")]
#[unsafe(no_mangle)]
pub extern "C" fn claimlands_main() {
    let event_loop = winit::event_loop::EventLoop::new().expect("event loop");
    let mut app = App::new(attributes());
    event_loop.run_app(&mut app).expect("event loop");
}
