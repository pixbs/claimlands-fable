//! Entry points per platform. Everything above this module is target-agnostic.

use winit::event_loop::ActiveEventLoop;
use winit::window::WindowAttributes;

/// Window attributes shared by every platform.
#[allow(dead_code)]
fn attributes() -> WindowAttributes {
    WindowAttributes::default().with_title("Claim Lands")
}

#[allow(unused_imports)]
use crate::App;

/// The system's reduce-motion switch, as the game last saw it.
///
/// | Platform | Switch | Read |
/// |---|---|---|
/// | web | `prefers-reduced-motion: reduce` | every frame, from a `MediaQueryList` the browser keeps current |
/// | Android | *Remove animations*: `Settings.Global.ANIMATOR_DURATION_SCALE` is 0 | on resume and on focus |
/// | iOS | *Reduce Motion*: `UIAccessibilityIsReduceMotionEnabled()` | at start-up, on resume and on focus |
///
/// Android and iOS post their changes to observers this shell would need Java or Objective-C
/// classes to receive, but neither switch can be flipped without the game losing focus (the
/// Settings app, the notification shade, Control Center), and reading it again when focus comes
/// back is what keeps it current. Anywhere the switch cannot be read the game animates.
pub(crate) struct ReducedMotion {
    #[cfg(target_arch = "wasm32")]
    query: Option<web_sys::MediaQueryList>,
    #[cfg(not(target_arch = "wasm32"))]
    reduced: bool,
}

impl ReducedMotion {
    /// The switch as it stands at start-up (on Android, from the first resume: there is no
    /// activity to ask before it).
    pub(crate) fn new() -> Self {
        #[cfg(target_arch = "wasm32")]
        return Self {
            query: web_sys::window().and_then(|w| {
                w.match_media("(prefers-reduced-motion: reduce)")
                    .ok()
                    .flatten()
            }),
        };
        #[cfg(not(target_arch = "wasm32"))]
        Self {
            reduced: system::at_start(),
        }
    }

    /// Whether the player has asked for less motion.
    pub(crate) fn get(&self) -> bool {
        #[cfg(target_arch = "wasm32")]
        return self.query.as_ref().is_some_and(|q| q.matches());
        #[cfg(not(target_arch = "wasm32"))]
        self.reduced
    }

    /// Reads the switch again: the game has just come back to the foreground or gained focus.
    /// Nothing to do on the web, whose query is never stale.
    #[cfg_attr(target_arch = "wasm32", allow(clippy::unused_self))]
    pub(crate) fn refresh(&mut self, event_loop: &ActiveEventLoop) {
        #[cfg(target_arch = "wasm32")]
        let _ = event_loop;
        #[cfg(not(target_arch = "wasm32"))]
        {
            self.reduced = system::read(event_loop);
        }
    }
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

/// Whether the page is hidden, where the platform can say outside winit's events: the web's
/// `document.hidden`. `None` elsewhere, where winit's `Occluded` events are the whole story.
pub(crate) fn page_hidden() -> Option<bool> {
    #[cfg(target_arch = "wasm32")]
    return web_sys::window()
        .and_then(|w| w.document())
        .map(|d| d.hidden());
    #[cfg(not(target_arch = "wasm32"))]
    None
}

/// Android: *Remove animations* (Settings → Accessibility) sets the animator duration scale to 0,
/// as does choosing *Animation off* in the developer options. A scale above 0 only slows or speeds
/// the system's animations, so the game keeps its own.
#[cfg(target_os = "android")]
mod system {
    use jni::objects::{JObject, JString};
    use jni::{JavaVM, jni_sig, jni_str};
    use winit::event_loop::ActiveEventLoop;
    use winit::platform::android::ActiveEventLoopExtAndroid;

    pub(super) fn at_start() -> bool {
        false
    }

    pub(super) fn read(event_loop: &ActiveEventLoop) -> bool {
        match animator_duration_scale(event_loop.android_app()) {
            Ok(scale) => super::removes_animations(scale),
            Err(e) => {
                log::warn!("cannot read the animator duration scale, animating: {e}");
                false
            }
        }
    }

    /// `Settings.Global.getFloat(activity.getContentResolver(), "animator_duration_scale", 1f)`.
    fn animator_duration_scale(app: &android_activity::AndroidApp) -> jni::errors::Result<f32> {
        let activity = app.activity_as_ptr() as jni::sys::jobject;
        // SAFETY: `vm_as_ptr` is the process's Java VM, valid for its whole life. Taken from the
        // app rather than `JavaVM::singleton`, which `android-activity` fills only while it shares
        // this `jni` version.
        let vm = unsafe { JavaVM::from_raw(app.vm_as_ptr().cast()) };
        vm.attach_current_thread(|env| {
            // SAFETY: `activity_as_ptr` is a global reference that `android-activity` holds for
            // as long as the activity lives, which outlives this call on its main loop thread.
            let activity = unsafe { env.as_cast_raw::<JObject<'_>>(&activity)? };
            let resolver = env
                .call_method(
                    &activity,
                    jni_str!("getContentResolver"),
                    jni_sig!("()Landroid/content/ContentResolver;"),
                    &[],
                )?
                .l()?;
            let name = JString::from_jni_str(env, jni_str!("animator_duration_scale"))?;
            env.call_static_method(
                jni_str!("android/provider/Settings$Global"),
                jni_str!("getFloat"),
                jni_sig!("(Landroid/content/ContentResolver;Ljava/lang/String;F)F"),
                &[(&resolver).into(), (&name).into(), 1.0f32.into()],
            )?
            .f()
        })
    }
}

/// iOS: *Reduce Motion* (Settings → Accessibility → Motion), a plain C function of UIKit.
#[cfg(target_os = "ios")]
mod system {
    use winit::event_loop::ActiveEventLoop;

    #[link(name = "UIKit", kind = "framework")]
    unsafe extern "C" {
        /// Returns `BOOL`: one byte, `bool` on arm64 and `signed char` elsewhere, so it is taken
        /// as a byte and compared with zero.
        safe fn UIAccessibilityIsReduceMotionEnabled() -> u8;
    }

    pub(super) fn at_start() -> bool {
        UIAccessibilityIsReduceMotionEnabled() != 0
    }

    pub(super) fn read(_event_loop: &ActiveEventLoop) -> bool {
        at_start()
    }
}

/// Hosts without a switch (the unit tests' desktop) animate.
#[cfg(not(any(target_arch = "wasm32", target_os = "android", target_os = "ios")))]
mod system {
    use winit::event_loop::ActiveEventLoop;

    pub(super) fn at_start() -> bool {
        false
    }

    pub(super) fn read(_event_loop: &ActiveEventLoop) -> bool {
        false
    }
}

/// Whether an animator duration scale means the player removed animations. Only 0 does: Android
/// offers 0.5× to 10× as speeds, and *Remove animations* writes 0.
#[cfg(any(target_os = "android", test))]
fn removes_animations(scale: f32) -> bool {
    scale <= 0.0
}

/// Whether the GPU surface dies with a suspend. Android destroys the native window when the app
/// leaves the screen, and a surface must not outlive it; iOS keeps its layer and the web its canvas
/// across a suspend, so their surfaces are kept, and the web's WebGL context with it.
pub(crate) const SURFACE_DIES_ON_SUSPEND: bool = cfg!(target_os = "android");

/// Web: install hooks, append a full-window canvas to the document and spawn the event loop.
#[cfg(target_arch = "wasm32")]
#[wasm_bindgen::prelude::wasm_bindgen(start)]
pub fn start() {
    use winit::platform::web::{EventLoopExtWebSys, WindowAttributesExtWebSys};
    console_error_panic_hook::set_once();
    let _ = console_log::init_with_level(log::Level::Info);
    let event_loop = winit::event_loop::EventLoop::new().expect("event loop");
    let attrs = attributes().with_append(true).with_prevent_default(true);
    let mut app = App::new(attrs, Box::new(crate::save::WebStorage));
    let query = web_sys::window()
        .and_then(|w| w.location().search().ok())
        .unwrap_or_default();
    if crate::victory::asks_for_scripted_victory(&query) {
        app.show_scripted_victory();
    }
    event_loop.spawn_app(app);
}

/// Android: the `GameActivity` entry point.
#[cfg(target_os = "android")]
#[unsafe(no_mangle)]
fn android_main(android_app: android_activity::AndroidApp) {
    use winit::platform::android::EventLoopBuilderExtAndroid;
    android_logger::init_once(
        android_logger::Config::default().with_max_level(log::LevelFilter::Info),
    );
    // The app's private files directory (`Context.getFilesDir`): no permission needed, and
    // removed with the app.
    let storage: Box<dyn crate::save::Storage> = match android_app.internal_data_path() {
        Some(dir) => Box::new(crate::save::FileStorage::new(dir)),
        None => {
            log::warn!("autosave: no internal data path, the match is kept in memory only");
            Box::new(crate::save::MemoryStorage::default())
        }
    };
    let event_loop = winit::event_loop::EventLoop::builder()
        .with_android_app(android_app)
        .build()
        .expect("event loop");
    let mut app = App::new(attributes(), storage);
    event_loop.run_app(&mut app).expect("event loop");
}

/// iOS: called from the Xcode project's `main.m`; never returns.
#[cfg(target_os = "ios")]
#[unsafe(no_mangle)]
pub extern "C" fn claimlands_main() {
    // `HOME` is the app's sandbox container; `Library/Application Support` in it is where Apple
    // puts files an app keeps for itself (backed up, never shown in the Files app). It does not
    // exist until the first write creates it.
    let storage: Box<dyn crate::save::Storage> = match std::env::var_os("HOME") {
        Some(home) => Box::new(crate::save::FileStorage::new(
            std::path::Path::new(&home).join("Library/Application Support"),
        )),
        None => {
            log::warn!("autosave: no HOME, the match is kept in memory only");
            Box::new(crate::save::MemoryStorage::default())
        }
    };
    let event_loop = winit::event_loop::EventLoop::new().expect("event loop");
    let mut app = App::new(attributes(), storage);
    event_loop.run_app(&mut app).expect("event loop");
}

#[cfg(test)]
#[allow(clippy::pedantic)]
mod tests {
    use super::*;

    #[test]
    fn only_an_animator_scale_of_zero_removes_animations() {
        assert!(removes_animations(0.0));
        for scale in [0.5, 1.0, 1.5, 2.0, 5.0, 10.0] {
            assert!(!removes_animations(scale), "{scale}");
        }
    }

    #[test]
    fn the_desktop_has_no_switch_and_animates() {
        assert!(!ReducedMotion::new().get());
    }
}
