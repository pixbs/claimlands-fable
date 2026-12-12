//! The winit application: window, asynchronous GPU start-up, resize, redraw and the egui layer.

use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet};
use std::rc::Rc;
use std::sync::Arc;

use cl_level::{CampaignLevel, Level};
use cl_model::TileId;
use cl_model::world::{MAX_FREQUENCY, MIN_FREQUENCY};
use cl_noise::Mulberry32;
use cl_render::{Gpu, Renderer, SceneUniform};
use cl_rules::Event;
use cl_session::{Recording, Session};
use cl_ui::{
    GameAction, Hud, HudAction, HudInfo, LevelChoice, MatchInfo, Menu, MenuAction, ReplayAction,
    ReplayInfo, Screen, Settings, VictoryAction, VictoryInfo,
};
use winit::application::ApplicationHandler;
use winit::event::{ElementState, MouseButton, MouseScrollDelta, TouchPhase, WindowEvent};
use winit::event_loop::ActiveEventLoop;
use winit::keyboard::{Key, ModifiersState, NamedKey};
use winit::window::{Window, WindowAttributes, WindowId};

use crate::camera::{Camera, TAP_SLOP, Trackball, planet_ray, spread};
use crate::dirty::Dirty;
use crate::follow::Follow;
use crate::game::{Game, Played};
use crate::lifecycle::{Pacer, Transition};
use crate::planet::{Layers, Planet, Shared, StarPose};
use crate::platform::{ReducedMotion, SURFACE_DIES_ON_SUSPEND};
use crate::progress::ProgressStore;
use crate::save::{Autosave, SharedStorage, Storage};
use crate::space::Backdrop;
use crate::start::{level_entries, start_match};
use crate::time::now_ms;
use crate::viewer::{ClipboardSlot, Viewer};
use crate::world::World;

/// The prototype's clear colour behind the space pass ([`cl_scenery::SKY_RIM`]), as raw 0–1 values.
const CLEAR: [f64; 3] = [3.0 / 255.0, 2.0 / 255.0, 9.0 / 255.0];
/// Pointer id of the mouse; touches carry their own.
const MOUSE: u64 = u64::MAX;
/// The size the app opens on (`freq = 8`).
const START_FREQUENCY: u8 = 8;
/// "New continents" draws seeds below this, as the prototype's `Math.floor(Math.random() * 1e9)`.
const REROLL_RANGE: f64 = 1e9;

/// The seed a size opens on when nothing rerolled it: the prototype's `n * 7919`.
fn default_seed(n: u8) -> u32 {
    u32::from(n) * 7919
}

/// The next seed "New continents" grows a world from. The prototype draws it from
/// `Math.random()`; here it comes from a [`Mulberry32`] stream, so a session's rerolls replay.
fn reroll_seed(stream: &mut Mulberry32) -> u32 {
    // `next_f64` is below 1, so the product is below `REROLL_RANGE`, which fits a `u32`.
    (stream.next_f64() * REROLL_RANGE).floor() as u32
}

/// The sizes still to build in the background once `active` is on screen, smallest first: the
/// prototype's `warmWorlds` queue.
fn warm_queue(active: u8) -> Vec<u8> {
    (MIN_FREQUENCY..=MAX_FREQUENCY)
        .filter(|&n| n != active)
        .rev()
        .collect()
}

/// The size to configure the surface with once the GPU is ready, given what the window reported
/// when it was created and what it reports now.
///
/// On the web the canvas has no layout when the window is created, so the first of those is
/// `0 × 0`, and the `Resized` carrying the real size arrives while [`Gpu::new`] is still awaiting
/// the adapter — with no GPU to hand it to. winit then stays quiet until the window changes size
/// again, so reading the window once more at the end of start-up is what keeps the surface off
/// `1 × 1`. The size at creation only stands in while the window still has none of its own.
fn startup_size(at_creation: (u32, u32), now: (u32, u32)) -> (u32, u32) {
    if now.0 > 0 && now.1 > 0 {
        now
    } else {
        at_creation
    }
}

/// Moves `planet` to `snapshot`, animating `events` on the way unless `reduced` motion asks for
/// every change at once.
fn animate(
    renderer: &mut Renderer,
    gpu: &Gpu,
    planet: &mut Planet,
    snapshot: cl_model::WorldSnapshot,
    events: &[Event],
    windows: &[Option<crate::follow::Window>],
    reduced: bool,
) {
    if reduced {
        let dirty = Dirty::between(&planet.world().snapshot, &snapshot);
        planet.update(renderer, &gpu.device, &gpu.queue, snapshot, &dirty);
    } else {
        planet.animate(renderer, &gpu.device, &gpu.queue, snapshot, events, windows);
    }
}

/// The match's keys: `Enter` ends the turn; `Backspace` or `Ctrl`/`Cmd`+`Z` undoes; `R`, `F`, `T`,
/// `U` recruit, build a field, build a town and upgrade on the selected tile. Each is a game
/// button's [`GameAction`], so it goes through [`Game::act`] and is off exactly when that button
/// is. `Escape` is the menu's (it opens the main menu over the match), and any other combination
/// with `Ctrl`, `Cmd` or `Alt` is not the match's. A key egui takes, for a focused field or button,
/// never gets here.
fn key_action(key: &Key, modifiers: ModifiersState) -> Option<GameAction> {
    let chord = modifiers.control_key() || modifiers.super_key();
    if modifiers.alt_key() {
        return None;
    }
    match key {
        Key::Named(NamedKey::Enter) if !chord => Some(GameAction::EndTurn),
        Key::Named(NamedKey::Backspace) if !chord => Some(GameAction::Undo),
        Key::Character(c) => {
            let c = c.to_lowercase();
            if chord {
                return (c == "z").then_some(GameAction::Undo);
            }
            let action = match c.as_str() {
                "r" => GameAction::Recruit,
                "f" => GameAction::BuildField,
                "t" => GameAction::BuildTown,
                "u" => GameAction::Upgrade,
                _ => return None,
            };
            Some(action)
        }
        _ => None,
    }
}

/// Whether `event` is one [`App::pointer_event`] handles: the pointer, never the keyboard or the
/// wheel.
fn is_pointer_event(event: &WindowEvent) -> bool {
    matches!(
        event,
        WindowEvent::CursorMoved { .. }
            | WindowEvent::CursorLeft { .. }
            | WindowEvent::MouseInput { .. }
            | WindowEvent::Touch(_)
    )
}

/// egui's window and GPU side: the event translation bound to one window, and the renderer bound
/// to one surface format. The context they serve is [`App::ui`], which exists from the start.
struct EguiLayer {
    state: egui_winit::State,
    renderer: egui_wgpu::Renderer,
}

/// What the HUD, the replay window, the victory screen and the menu asked for in one frame, in the
/// order the app carries it out.
///
/// egui may run a frame's UI more than once: a pass that lays out something new, such as a grid,
/// asks for its output to be discarded and the frame to be run again. Only the first pass sees the
/// frame's input, so a click that landed in that frame is reported by the first pass alone. Every
/// pass therefore adds to this rather than replacing it, or the second pass would wipe out the
/// click. What a pass reports without new input (a slider still held) is a setting to the value it
/// already has, which is harmless to apply twice.
#[derive(Debug, Default, PartialEq)]
struct UiOutcome {
    actions: Vec<HudAction>,
    replay: Vec<ReplayAction>,
    victory: Vec<VictoryAction>,
    menu: Vec<MenuAction>,
}

/// Application state shared with the asynchronous GPU start-up on the web.
pub struct App {
    window: Option<Arc<Window>>,
    gpu: Rc<RefCell<Option<Gpu>>>,
    /// The egui context of the HUD and the menus. It exists before the window does, so the layout
    /// a pointer event is routed by and the frame's UI pass never wait on the window or the GPU.
    ui: egui::Context,
    egui: Option<EguiLayer>,
    hud: Hud,
    settings: Settings,
    menu: Menu,
    /// The campaign, parsed once: the menu lists it and a pick starts from it.
    campaign: Vec<CampaignLevel>,
    /// The match in play, kept while the menu is open so CONTINUE can resume it. While it runs, a
    /// tap selects a tile instead of painting it and the planet on show is the match's world.
    game: Option<Game>,
    /// The saved match found at start-up, put on screen when the player continues it; dropped
    /// when another match starts first.
    resumable: Option<Session>,
    /// Keeps the session of `game` in the platform's storage.
    autosave: Autosave,
    /// The won campaign levels and the pixel size, in the same storage.
    progress: ProgressStore,
    attributes: WindowAttributes,
    renderer: Option<Renderer>,
    shared: Option<Rc<Shared>>,
    /// Every world built so far, by frequency, kept so the size slider never stalls on a size it
    /// has shown before. A `BTreeMap` so nothing depends on hash order.
    planets: BTreeMap<u8, Planet>,
    /// The frequency on show.
    active: u8,
    /// Sizes still to build in the background, popped from the back one per frame.
    warm: Vec<u8>,
    /// Where "New continents" draws its seeds from.
    reroll: Mulberry32,
    halo: Option<crate::glow::Halo>,
    backdrop: Option<Backdrop>,
    camera: Camera,
    trackball: Trackball,
    pacer: Pacer,
    motion: ReducedMotion,
    follow: Follow,
    /// The time of the frame drawn last, on the clock that stands still while the app is paused:
    /// what the camera and the animations are timed against between two frames.
    shown_ms: f64,
    /// The surf's frame, kept here rather than per world: every cached size shows the same surf,
    /// so a size brought back on screen does not show the frame it was left at.
    surf_frame: u32,
    input: Input,
    cursor: (f32, f32),
    /// Taps since the last frame, applied in the frame that follows.
    taps: Vec<Tap>,
    /// egui took a press or release that its next pass has yet to see, so a HUD action may be
    /// waiting on it.
    hud_input: bool,
    /// egui held the pointer at its last pass (a slider being dragged, a button held down) and no
    /// release has come since: until one does, the pointer is egui's wherever it goes.
    ui_holds_pointer: bool,
    /// The cursor moved since the hover was last picked.
    hover_stale: bool,
    /// The cursor is over the window rather than outside it.
    cursor_in: bool,
    /// The tile under the mouse, and the last tile tapped.
    hovered: Option<TileId>,
    picked: Option<TileId>,
    /// What the keys pressed since the last frame ask of the match, applied in the frame that
    /// follows, where the GPU is at hand.
    keys: Vec<GameAction>,
    modifiers: ModifiersState,
    /// Where a read for the menu's PASTE lands.
    menu_paste: ClipboardSlot,
    /// Where a read for the paste shortcut lands, to be typed into the focused field.
    shortcut_paste: ClipboardSlot,
    /// The victory screen of the match that just ended, with that match's recording, on show until
    /// the player leaves it. It opens by itself when the match reports its winner, and in a match
    /// it is up whenever the finished match is on screen (`show_match_victory`).
    victory: Option<Finished>,
    /// The replay viewer: the loaded recording, its autoplay and its clipboard traffic.
    viewer: Viewer,
    /// The worlds a replay on screen replaced, put back when the viewer closes; `None` while no
    /// replay is on screen.
    live: Option<Live>,
}

/// What the scene showed before a replay took it over.
struct Live {
    /// The size on show.
    active: u8,
    /// Each size the replay drew on, with the world it had then; `None` for a size not built yet.
    worlds: BTreeMap<u8, Option<cl_model::WorldSnapshot>>,
}

/// A decided match as the victory screen shows it.
struct Finished {
    /// What the screen draws.
    info: VictoryInfo,
    /// The whole match, for `REPLAY`.
    recording: Recording,
    /// The level the next step's button starts (`NEXT LEVEL`, `RETRY`), when one is offered.
    next: Option<LevelChoice>,
}

impl Finished {
    /// The victory screen of `session`, played on a level of `campaign` or not, or `None` while
    /// its match runs.
    fn of(session: &Session, campaign: &[CampaignLevel]) -> Option<Finished> {
        let mut info = crate::victory::victory_info(session.state())?;
        let next = crate::victory::next_step(campaign, session);
        info.next = next.as_ref().map(|(step, _)| *step);
        Some(Finished {
            info,
            recording: session.recording(),
            next: next.map(|(_, choice)| choice),
        })
    }
}

/// A tap waiting for the next frame.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Tap {
    /// Where, in logical pixels.
    at: (f32, f32),
    /// It came after a press or release the HUD took, which egui only acts on in the frame's egui
    /// pass. The tap waits for that pass, so a click on `Claim` followed at once by a tap on a
    /// tile claims the tile, as the prototype's DOM handlers, run in order, have it.
    after_hud: bool,
}

/// Pointers currently down, and what the gesture they are making has done so far.
#[derive(Debug, Default)]
struct Input {
    /// Id and last position of every pointer down, in insertion order.
    pointers: Vec<(u64, (f32, f32))>,
    dragging: bool,
    /// Total travel of the gesture: under [`TAP_SLOP`] it was a tap.
    moved: f32,
    /// Finger spread and camera distance when a pinch began.
    pinch_start: f32,
    cam_start: f32,
}

impl Input {
    fn press(&mut self, id: u64, at: (f32, f32), camera_distance: f32) {
        if let Some(p) = self.pointers.iter_mut().find(|p| p.0 == id) {
            p.1 = at;
        } else {
            self.pointers.push((id, at));
        }
        if self.pointers.len() == 2 {
            self.pinch_start = spread(self.pointers[0].1, self.pointers[1].1);
            self.cam_start = camera_distance;
        }
        self.dragging = true;
        self.moved = 0.0;
    }

    /// The movement of pointer `id`, or `None` when it is not down.
    fn moved_to(&mut self, id: u64, at: (f32, f32)) -> Option<(f32, f32)> {
        let p = self.pointers.iter_mut().find(|p| p.0 == id)?;
        let delta = (at.0 - p.1.0, at.1 - p.1.1);
        p.1 = at;
        self.moved += delta.0.abs() + delta.1.abs();
        Some(delta)
    }

    /// Lifts pointer `id`. Returns where it was if the gesture was a tap: the only pointer down,
    /// having travelled less than [`TAP_SLOP`] in all.
    fn release(&mut self, id: u64) -> Option<(f32, f32)> {
        let at = self.pointers.iter().find(|p| p.0 == id).map(|p| p.1);
        let tap = at.filter(|_| self.pointers.len() == 1 && self.moved < TAP_SLOP);
        self.pointers.retain(|p| p.0 != id);
        if self.pointers.is_empty() {
            self.dragging = false;
        }
        self.pinch_start = 0.0;
        tap
    }
}

impl App {
    /// An app showing the default world (`n = 8`, the prototype's default seed for that size),
    /// keeping its match, its campaign progress and its pixel size in `storage`. A saved match
    /// found there is offered as CONTINUE, the won levels are marked in the campaign list, and the
    /// kept pixel size is the one the first frame is drawn at; the title screen shows the default
    /// world either way.
    pub fn new(attributes: WindowAttributes, storage: Box<dyn Storage>) -> Self {
        let motion = ReducedMotion::new();
        let campaign = Level::campaign();
        let ui = egui::Context::default();
        cl_ui::theme::apply(&ui);
        let storage = SharedStorage::new(storage);
        let mut autosave = Autosave::new(Box::new(storage.clone()));
        let resumable = autosave.restore();
        let progress = ProgressStore::load(Box::new(storage));
        let mut settings = Settings::default();
        if let Some(scale) = progress.progress().pixel_scale() {
            settings.pixel_scale = scale;
        }
        let mut menu = Menu::new(level_entries(&campaign, progress.progress()));
        if resumable.is_some() {
            menu.restored();
        }
        Self {
            window: None,
            gpu: Rc::new(RefCell::new(None)),
            ui,
            egui: None,
            hud: Hud::default(),
            settings,
            menu,
            campaign,
            game: None,
            resumable,
            autosave,
            progress,
            attributes,
            renderer: None,
            shared: None,
            planets: BTreeMap::new(),
            active: START_FREQUENCY,
            warm: warm_queue(START_FREQUENCY),
            reroll: Mulberry32::new(f64::from(default_seed(START_FREQUENCY))),
            halo: None,
            backdrop: None,
            camera: Camera::default(),
            trackball: Trackball::default(),
            // Timed from here, as the prototype times its sky from the script's start rather than
            // from its first frame.
            pacer: Pacer::new(now_ms(), motion.get()),
            follow: Follow::new(motion.get()),
            motion,
            shown_ms: 0.0,
            surf_frame: 0,
            input: Input::default(),
            cursor: (0.0, 0.0),
            taps: Vec::new(),
            hud_input: false,
            ui_holds_pointer: false,
            hover_stale: false,
            cursor_in: false,
            hovered: None,
            picked: None,
            keys: Vec::new(),
            modifiers: ModifiersState::empty(),
            menu_paste: ClipboardSlot::default(),
            shortcut_paste: ClipboardSlot::default(),
            viewer: Viewer::default(),
            live: None,
            victory: None,
        }
    }

    /// Takes the events of a command `session` applied. The command that decides the match
    /// (R-VIC-01/02) opens the victory screen on the session's statistics and recording.
    pub fn observe(&mut self, session: &Session, events: &[Event]) {
        if crate::victory::decides(events) {
            self.victory = Finished::of(session, &self.campaign);
            if self.victory.is_some() {
                // The screen is drawn over the match, like the HUD, so a menu in front gives way.
                self.menu.close();
            }
        }
    }

    /// Plays [`crate::victory::scripted_victory`] and shows its victory screen: the web build's
    /// `?victory` opens the panel this way while the game has no match loop of its own. The planet
    /// on screen stays the one the app opened on.
    ///
    /// A saved match is left in storage but not offered: the panel closes the menu, which would
    /// otherwise count as continuing it and put it on screen under a match it has nothing to do
    /// with.
    pub fn show_scripted_victory(&mut self) {
        if self.resumable.take().is_some() {
            self.menu.ended();
        }
        let (session, events) = crate::victory::scripted_victory();
        self.observe(&session, &events);
    }

    /// Carries out what the victory screen asked for. Every button leaves the screen. `NEXT LEVEL`
    /// and `RETRY` return the level to start, which the caller hands to [`App::start_level`], the
    /// one way a match starts.
    #[must_use]
    fn apply_victory_action(&mut self, action: VictoryAction) -> Option<LevelChoice> {
        let finished = self.victory.take()?;
        match action {
            // The replay viewer lives behind the debug panels; it loads the match through its own
            // text form, as a pasted recording would, and opens on its first command.
            VictoryAction::Replay => {
                self.hud.debug = true;
                self.hud.replay.open = true;
                self.viewer.act(
                    ReplayAction::Load(finished.recording.to_string()),
                    &mut self.hud.replay,
                );
            }
            // The decided match is over: the main menu sets up the next, without CONTINUE.
            VictoryAction::NewMatch => {
                self.game = None;
                self.menu.ended();
            }
            // Only the step the screen offered: a stray action of the other kind does nothing.
            VictoryAction::NextLevel | VictoryAction::Retry => {
                if finished.info.next.map(cl_ui::NextStep::action) == Some(action) {
                    return finished.next;
                }
            }
        }
        None
    }

    /// Hands the camera the events of one command or one whole turn (R-TURN-04). `by_human` is
    /// true when a human at this screen made them: the camera then stays where the human put it.
    /// The tiles are looked up on the board of the planet on screen; before the GPU has built one
    /// there is nothing to turn, and the events are dropped.
    pub fn watch(&mut self, events: &[Event], by_human: bool) {
        let Some(planet) = self.planets.get(&self.active) else {
            return;
        };
        self.follow.watch(
            events,
            &planet.world().sphere,
            by_human,
            self.trackball.orientation,
            self.shown_ms,
        );
    }

    /// Shows a command the match just played, or a computer's whole turn: the planet moves to the
    /// session's snapshot at once, and the units `events` touched walk, drop, hop and sink on the
    /// way there ([`crate::motion`]) while everything else is there at once. The camera follows
    /// as [`App::watch`] does, and each animation plays while the camera shows its tile, so an
    /// opponent's turn stays within the follow's budget (R-TURN-04). A command played while
    /// earlier animations still run finishes them first; under reduced motion every change shows
    /// at once. An undo has no events, so nothing animates and the planet jumps.
    fn play_game(&mut self, gpu: &Gpu, events: &[Event], by_human: bool) {
        let Some(game) = &self.game else { return };
        let snapshot = game.session().snapshot();
        let (Some(renderer), Some(planet)) = (
            self.renderer.as_mut(),
            self.planets.get_mut(&snapshot.frequency),
        ) else {
            return;
        };
        let windows = self.follow.watch(
            events,
            &planet.world().sphere,
            by_human,
            self.trackball.orientation,
            self.shown_ms,
        );
        animate(
            renderer,
            gpu,
            planet,
            snapshot,
            events,
            &windows,
            self.motion.get(),
        );
    }

    /// Whether the camera is still following moves handed to [`App::watch`]. The session loop can
    /// hold the human's next turn until this is false, so a turn never starts mid-glide.
    pub fn following(&self) -> bool {
        self.follow.busy()
    }

    /// What the HUD shows, for a render target of `target` texels.
    fn hud_info(&self, target: (u32, u32)) -> HudInfo {
        let world = self.planets.get(&self.active).map(Planet::world);
        // In a match the readout's tile is the selection, which a tap can also clear.
        let picked = match &self.game {
            Some(game) => game.selected(),
            None => self.picked,
        };
        HudInfo {
            readout: world.map(World::readout).unwrap_or_default(),
            tile: world
                .zip(self.hovered.or(picked))
                .and_then(|(w, t)| w.tile_line(t)),
            frequency: self.active,
            seed: world.map_or(0, |w| w.snapshot.seed),
            target,
            build: crate::BUILD,
            settings: self.settings,
            game: match &self.game {
                Some(game) => MatchInfo::Playing(Box::new(game.view().clone())),
                None => MatchInfo::None,
            },
        }
    }

    fn ensure_egui(&mut self, window: &Window, gpu: &Gpu) {
        if self.egui.is_some() {
            return;
        }
        let mut state = egui_winit::State::new(
            self.ui.clone(),
            egui::ViewportId::ROOT,
            window,
            Some(window.scale_factor() as f32),
            None,
            None,
        );
        // The window reports its focus once, when it is created, and the GPU start-up that comes
        // before this layer exists swallows that event. Without it egui takes the window to be
        // unfocused and draws no keyboard focus, so the menu would look dead to the keyboard.
        state.egui_input_mut().focused = window.has_focus();
        let renderer = egui_wgpu::Renderer::new(
            &gpu.device,
            gpu.surface_format(),
            egui_wgpu::RendererOptions::default(),
        );
        self.egui = Some(EguiLayer { state, renderer });
    }

    /// Physical pixels to the logical (CSS) pixels the prototype measures drags in.
    fn to_logical(&self, x: f64, y: f64) -> (f32, f32) {
        let scale = self.window.as_ref().map_or(1.0, |w| w.scale_factor());
        ((x / scale) as f32, (y / scale) as f32)
    }

    /// Whether a logical-pixel position is on one of the HUD's panels or buttons, hit-tested
    /// against where they were laid out last frame. egui's own idea of the pointer is only brought
    /// up to date by the next pass, which is too late for an event that arrives now: a touch lands
    /// with no hover before it, and a quick click can arrive before the frame that would have seen
    /// the pointer move.
    fn over_hud(&self, at: (f32, f32)) -> bool {
        cl_ui::covers(&self.ui, egui::pos2(at.0, at.1))
    }

    fn pointer_pressed(&mut self, id: u64, at: (f32, f32)) {
        self.input.press(id, at, self.camera.distance());
        self.trackball.hold();
        // Here as well as at the frame: a tap can be pressed and released between two frames.
        self.follow.interrupt();
    }

    /// One pointer moved. Two pointers down is a pinch; one is a drag.
    fn pointer_moved(&mut self, id: u64, at: (f32, f32)) {
        if id == MOUSE {
            self.cursor = at;
        }
        if !self.input.dragging {
            return;
        }
        let Some((dx, dy)) = self.input.moved_to(id, at) else {
            return;
        };
        if self.input.pointers.len() == 2 {
            let now = spread(self.input.pointers[0].1, self.input.pointers[1].1);
            self.camera
                .pinch(self.input.cam_start, self.input.pinch_start, now);
        } else {
            self.trackball.drag(dx, dy);
        }
    }

    /// The app's side of a pointer event — a cursor move or exit, a mouse button, a touch — which
    /// egui-winit has already queued for the frame's UI pass.
    ///
    /// Whether the event is the HUD's is decided here, as it arrives, and not by egui-winit: its
    /// answer comes from egui's pointer as of the last pass, and several events can come between
    /// two passes. A touch lands with no hover before it, a quick click can come before the frame
    /// that would have seen the pointer move, and a release can come in the same frame as the next
    /// press, so that answer can be stale either way: a tap on a button would also edit the tile
    /// under it, and a tap on the planet just after a click on a panel would be lost. A press or a
    /// release is the HUD's when it lands on a panel as laid out last frame, which is also what
    /// egui hit-tests it against, or while egui holds the pointer (a slider drag) until its
    /// release. The cursor is followed whoever takes a move, so a press is routed by where it is
    /// now.
    ///
    /// A press the HUD takes reaches only egui, which acts on it in the next UI pass together with
    /// its release, even when both came within one frame.
    fn pointer_event(&mut self, event: &WindowEvent) {
        match event {
            WindowEvent::CursorMoved { position, .. } => {
                self.cursor = self.to_logical(position.x, position.y);
                self.cursor_in = true;
            }
            WindowEvent::CursorLeft { .. } => {
                self.cursor_in = false;
                self.hover_stale = true;
                return;
            }
            _ => {}
        }
        let at = match event {
            WindowEvent::MouseInput { .. } => Some(self.cursor),
            WindowEvent::Touch(touch) if touch.phase != TouchPhase::Moved => {
                Some(self.to_logical(touch.location.x, touch.location.y))
            }
            _ => None,
        };
        let held = self.ui_holds_pointer;
        let released = match event {
            WindowEvent::MouseInput {
                state: ElementState::Released,
                button: MouseButton::Left,
                ..
            } => Some(MOUSE),
            WindowEvent::Touch(touch)
                if matches!(touch.phase, TouchPhase::Ended | TouchPhase::Cancelled) =>
            {
                Some(touch.id)
            }
            _ => None,
        };
        if released.is_some() {
            self.ui_holds_pointer = false;
        }
        let consumed = held || at.is_some_and(|at| self.over_hud(at));
        if consumed {
            if matches!(
                event,
                WindowEvent::MouseInput { .. } | WindowEvent::Touch(_)
            ) {
                self.hud_input = true;
            }
            // A gesture that began on the planet still ends when its pointer lifts over a panel;
            // only the tap it might have been is egui's.
            if let Some(id) = released {
                self.input.release(id);
            }
            return;
        }
        match *event {
            WindowEvent::CursorMoved { .. } => {
                self.hover_stale = true;
                self.pointer_moved(MOUSE, self.cursor);
            }
            WindowEvent::MouseInput {
                state,
                button: MouseButton::Left,
                ..
            } => match state {
                ElementState::Pressed => self.pointer_pressed(MOUSE, self.cursor),
                ElementState::Released => {
                    let tap = self.input.release(MOUSE);
                    self.queue_tap(tap);
                    self.hover_stale = true;
                }
            },
            WindowEvent::Touch(touch) => {
                let at = self.to_logical(touch.location.x, touch.location.y);
                let id = touch.id;
                match touch.phase {
                    TouchPhase::Started => self.pointer_pressed(id, at),
                    TouchPhase::Moved => self.pointer_moved(id, at),
                    TouchPhase::Ended => {
                        let tap = self.input.release(id);
                        self.queue_tap(tap);
                    }
                    // A cancelled touch is never a tap (`pointercancel`).
                    TouchPhase::Cancelled => {
                        self.input.release(id);
                    }
                }
            }
            _ => {}
        }
    }

    /// Builds the renderer, the shared textures and the opening world, once the GPU exists.
    fn ensure_scene(&mut self, gpu: &Gpu) {
        if self.renderer.is_some() {
            return;
        }
        let mut renderer = Renderer::new(&gpu.device, &gpu.queue, gpu.target_format());
        // The sky is sized and seeded from the first world that asks, which is this one, and then
        // shared by every size and every reroll.
        self.shared = Some(Rc::new(Shared::new(
            &renderer,
            &gpu.device,
            &gpu.queue,
            default_seed(self.active),
        )));
        let (w, h) = gpu.target_extent();
        self.backdrop = Some(Backdrop::new(&mut renderer, &gpu.device, w, h));
        self.renderer = Some(renderer);
        self.show(gpu, self.active);
    }

    /// Builds and uploads the world of size `n` grown from `seed`, replacing any cached one.
    fn build(&mut self, gpu: &Gpu, n: u8, seed: u32) {
        let (Some(renderer), Some(shared)) = (self.renderer.as_mut(), self.shared.as_ref()) else {
            return;
        };
        let planet = Planet::new(
            renderer,
            &gpu.device,
            &gpu.queue,
            Rc::clone(shared),
            World::generate(n, seed),
        );
        self.planets.insert(n, planet);
    }

    /// The prototype's `rebuild(n)`: shows the world of size `n`, building it if no cached one
    /// exists, and forgets the hovered and picked tiles, which belonged to the old tiling.
    fn show(&mut self, gpu: &Gpu, n: u8) {
        let n = n.clamp(MIN_FREQUENCY, MAX_FREQUENCY);
        // The world going off screen shows the end of its animation: brought back, it is still.
        if n != self.active
            && let (Some(renderer), Some(old)) =
                (self.renderer.as_mut(), self.planets.get_mut(&self.active))
        {
            old.finish_motion(renderer, &gpu.device);
        }
        if !self.planets.contains_key(&n) {
            self.build(gpu, n, default_seed(n));
        }
        self.active = n;
        self.hovered = None;
        self.picked = None;
        if let Some(air) = self.planets.get(&n).map(|p| p.air_radius) {
            self.fit_halo(gpu, air);
        }
    }

    /// Sizes the halo to an atmosphere of radius `air`, building it the first time.
    fn fit_halo(&mut self, gpu: &Gpu, air: f64) {
        let renderer = self
            .renderer
            .as_mut()
            .expect("the scene exists before a world is shown");
        match &mut self.halo {
            Some(halo) => halo.set_air_radius(air),
            // The halo is sized against the atmosphere, so it is built once a shell is known.
            None => {
                self.halo = Some(crate::glow::Halo::new(
                    renderer,
                    &gpu.device,
                    &gpu.queue,
                    air,
                ));
            }
        }
    }

    /// Puts a started or resumed match on screen: its world replaces the cached one of its size,
    /// which is then shown, and the session is kept for CONTINUE and replaces the save.
    fn install(&mut self, gpu: &Gpu, session: Session) {
        self.autosave.begin(&session);
        self.progress.begin();
        let n = session.level().frequency;
        if let (Some(renderer), Some(shared)) = (self.renderer.as_mut(), self.shared.as_ref()) {
            let world = World::build(session.board().clone(), session.snapshot());
            let planet = Planet::new(renderer, &gpu.device, &gpu.queue, Rc::clone(shared), world);
            self.planets.insert(n, planet);
        }
        self.show(gpu, n);
        self.game = Some(Game::new(session));
        // Keys and moves queued for the match left behind mean nothing in this one, and a follow
        // still turning would hold this match's first orders.
        self.keys.clear();
        self.follow.interrupt();
    }

    /// Does what the menu asked once the frame is out.
    fn apply_menu(&mut self, gpu: &mut Gpu, action: MenuAction) {
        match action {
            MenuAction::None => {}
            MenuAction::SetPixelScale(s) => {
                self.apply_actions(gpu, vec![HudAction::SetPixelScale(s)])
            }
            MenuAction::Paste => {
                if let Some(egui) = self.egui.as_mut() {
                    crate::platform::read_clipboard(&mut egui.state, &self.menu_paste);
                }
            }
            MenuAction::Start(choice) => self.start_level(gpu, &choice),
        }
    }

    /// The one way a match starts: builds the session for `choice` through `cl-level` and
    /// `cl-session`, puts its world on screen and closes the menu, or shows on the menu why the
    /// level was refused. A replay on screen is closed first and its worlds put back, so neither
    /// its playback nor its later restore can overwrite the new match's world.
    pub(crate) fn start_level(&mut self, gpu: &Gpu, choice: &LevelChoice) {
        match start_match(&self.campaign, choice) {
            Ok(session) => {
                // A new match replaces the saved one, which can no longer be continued.
                self.resumable = None;
                self.victory = None;
                self.close_replay(gpu);
                self.install(gpu, session);
                self.menu.started();
            }
            Err(message) => self.menu.reject(message),
        }
    }

    /// Closes the replay window, as its toggle does, and hands the scene back to the live world
    /// now rather than on the next frame.
    fn close_replay(&mut self, gpu: &Gpu) {
        self.hud.replay.open = false;
        self.viewer.pause();
        if self.live.is_some() {
            self.leave_replay(gpu);
            self.viewer.reshow();
        }
    }

    /// Hands finished clipboard reads on: the shortcut's to egui as a paste into the focused
    /// field, the menu's PASTE to the level-string field.
    fn deliver_pasted(&mut self, input: &mut egui::RawInput) {
        match self.shortcut_paste.borrow_mut().take() {
            Some(Ok(text)) => input.events.push(egui::Event::Paste(text)),
            Some(Err(e)) => log::warn!("{e}"),
            None => {}
        }
        match self.menu_paste.borrow_mut().take() {
            Some(Ok(text)) => self.menu.paste(&text),
            Some(Err(e)) => self.menu.reject(e),
            None => {}
        }
    }

    /// The prototype's `regenTerrain`: the current size regrown from a new seed. Its edits do not
    /// survive.
    fn reroll(&mut self, gpu: &Gpu) {
        // A replay on screen holds the world, as it does for edits.
        if self.live.is_some() {
            return;
        }
        let seed = reroll_seed(&mut self.reroll);
        self.build(gpu, self.active, seed);
        self.show(gpu, self.active);
    }

    /// The tile under a logical-pixel position, if any.
    fn pick(&self, gpu: &Gpu, at: (f32, f32)) -> Option<TileId> {
        let planet = self.planets.get(&self.active)?;
        let (tw, th) = gpu.target_extent();
        let size = self.window.as_ref().map_or((1.0, 1.0), |w| {
            let s = w.inner_size().to_logical::<f32>(w.scale_factor());
            (s.width, s.height)
        });
        let (origin, dir) = planet_ray(
            &self.camera,
            &self.trackball,
            tw as f32 / th as f32,
            size,
            at,
        );
        planet.world().pick(origin, dir)
    }

    /// The prototype's `endPointer` for a tap: the click mode's edit on the tile under it, which
    /// then becomes the picked tile. A tap on space clears the pick. In a match the tap goes to
    /// [`Game::tap`] instead: it selects, moves or deselects. Applies the taps that came before
    /// any HUD input (`after_hud` false), or those that came after it, before and after the egui
    /// pass respectively.
    fn apply_taps(&mut self, gpu: &Gpu, after_hud: bool) {
        let mode = self.settings.mode;
        for Tap { at, .. } in self.take_taps(after_hud) {
            let tile = self.pick(gpu, at);
            let paused = self.paused();
            if let Some(game) = self.game.as_mut() {
                // Inert while the match is paused: under a menu or a replay the tile is not the match's.
                // The press that began this tap already stopped the follow, so it never waits on
                // that.
                if !paused && let Some(Played::Command(_, events)) = game.tap(tile) {
                    self.played(gpu, &events);
                }
            } else if let Some(t) = tile {
                self.edit(gpu, |s| crate::edits::tap(s, t, mode));
            }
            // The tile line shows the tapped tile until the mouse moves again, as `endPointer`'s
            // `writeTileLine(t)` has it.
            self.picked = tile;
            self.hovered = None;
            self.hover_stale = false;
        }
    }

    /// Removes and returns the queued taps that came after HUD input, or those that did not.
    fn take_taps(&mut self, after_hud: bool) -> Vec<Tap> {
        let (now, later) = std::mem::take(&mut self.taps)
            .into_iter()
            .partition(|t| t.after_hud == after_hud);
        self.taps = later;
        now
    }

    /// Queues a tap for the next frame, noting whether HUD input came before it. While a menu is
    /// open the planet behind it can still be spun, but a tap edits nothing.
    fn queue_tap(&mut self, tap: Option<(f32, f32)>) {
        if self.menu.screen().is_menu() {
            return;
        }
        if let Some(at) = tap {
            self.taps.push(Tap {
                at,
                after_hud: self.hud_input,
            });
        }
    }

    /// Runs `edit` on the snapshot of the world on show, then rebuilds and uploads what the
    /// tiles it changed reach.
    ///
    /// Nothing changes while a replay is on screen: the world shown is the recording's, and the
    /// live world it replaced comes back untouched when the viewer closes.
    fn edit(&mut self, gpu: &Gpu, edit: impl FnOnce(&mut cl_model::WorldSnapshot)) {
        if self.live.is_some() {
            return;
        }
        let (Some(renderer), Some(planet)) =
            (self.renderer.as_mut(), self.planets.get_mut(&self.active))
        else {
            return;
        };
        let mut next = planet.world().snapshot.clone();
        edit(&mut next);
        let dirty = Dirty::between(&planet.world().snapshot, &next);
        if !dirty.is_clean() {
            planet.update(renderer, &gpu.device, &gpu.queue, next, &dirty);
        }
    }

    /// Whether the match, if one runs, stands still: a menu is open (CONTINUE resumes it), or the
    /// replay viewer or its world is on screen. Meanwhile the computer does not play, taps do not
    /// select, the game HUD's presses are ignored and its ring leaves the selected tile; the HUD
    /// itself is hidden, since the screen shows a menu or the replay's world.
    fn paused(&self) -> bool {
        self.menu.screen().is_menu() || self.hud.replay_open() || self.live.is_some()
    }

    /// Keeps a finished match's victory screen up whenever the match is on screen: it opens on the
    /// frame after the deciding command (the human's or the computer's), and comes back when the
    /// replay its `REPLAY` opened is closed or a menu gives way to the match again, so only
    /// `NEW MATCH` leaves a finished match.
    fn show_match_victory(&mut self) {
        if self.victory.is_some() || self.paused() {
            return;
        }
        self.victory = self
            .game
            .as_ref()
            .and_then(|g| Finished::of(g.session(), &self.campaign));
    }

    /// A game button or key: [`Game::act`], then the planet and the camera brought up to date.
    /// Held while the camera still follows an opponent's moves, so the human's turn never starts
    /// mid-glide (R-TURN-04), and inert while the match is paused (a menu or a replay on screen).
    fn act(&mut self, gpu: &Gpu, action: GameAction) {
        if let Some(events) = self.play(action) {
            self.played(gpu, &events);
        }
    }

    /// The match's side of [`App::act`]: the events of what `action` played, or `None` when it
    /// was held, inert or refused. An undo has no events; the snapshots' difference is what it
    /// changed.
    fn play(&mut self, action: GameAction) -> Option<Vec<Event>> {
        if self.follow.busy() || self.paused() {
            return None;
        }
        match self.game.as_mut()?.act(action)? {
            Played::Command(_, events) => Some(events),
            Played::Undo(_) => Some(Vec::new()),
        }
    }

    /// Lets the next computer opponent take its turn once the camera has followed the last one
    /// (R-TURN-04), so each turn is watched on its own and the human's turn comes back only when
    /// the planet is still. Held while the match is paused.
    fn step_opponents(&mut self, gpu: &Gpu) {
        if self.follow.busy() || self.paused() {
            return;
        }
        if let Some(events) = self.game.as_mut().and_then(Game::advance) {
            self.play_game(gpu, &events, false);
        }
    }

    /// Applies the keys pressed since the last frame.
    fn apply_keys(&mut self, gpu: &Gpu) {
        for action in std::mem::take(&mut self.keys) {
            self.act(gpu, action);
        }
    }

    /// After the human played: the planet brought up to the session with the units animated, and
    /// the camera told, which for the human's own commands only stops whatever it was following.
    /// An undo has no events, so it animates nothing and jumps.
    fn played(&mut self, gpu: &Gpu, events: &[Event]) {
        self.play_game(gpu, events, true);
    }

    /// Brings the match's planet up to the session after a command, an undo or a computer turn,
    /// rebuilding only the tiles [`Dirty::between`] finds changed. An undo has no events, so the
    /// snapshots' difference is what every change goes by.
    fn sync_game(&mut self, gpu: &Gpu) {
        let Some(game) = &self.game else { return };
        let snapshot = game.session().snapshot();
        let (Some(renderer), Some(planet)) = (
            self.renderer.as_mut(),
            self.planets.get_mut(&snapshot.frequency),
        ) else {
            return;
        };
        let dirty = Dirty::between(&planet.world().snapshot, &snapshot);
        if !dirty.is_clean() {
            planet.update(renderer, &gpu.device, &gpu.queue, snapshot, &dirty);
        }
    }

    /// Brings the scene to the replay's world when the replay moved. On the world already built for
    /// its size the change goes through [`Planet::update`] with the tiles [`Dirty::between`] finds,
    /// the path an undo takes, so a step either way rebuilds only what it touched. A recording on
    /// another world (seed) replaces that size's world, as "New continents" does, and is shown.
    fn sync_replay(&mut self, gpu: &Gpu) {
        let Some((sphere, snapshot)) = self.viewer.take_change() else {
            return;
        };
        let n = snapshot.frequency;
        let before = self.planets.get(&n).map(|p| p.world().snapshot.clone());
        let live = self.live.get_or_insert_with(|| Live {
            active: self.active,
            worlds: BTreeMap::new(),
        });
        live.worlds.entry(n).or_insert(before);
        let same_world = self
            .planets
            .get(&n)
            .is_some_and(|p| p.world().snapshot.seed == snapshot.seed);
        if !same_world {
            // A world built afresh has nothing to animate from.
            self.viewer.take_played();
            let (Some(renderer), Some(shared)) = (self.renderer.as_mut(), self.shared.as_ref())
            else {
                return;
            };
            let planet = Planet::new(
                renderer,
                &gpu.device,
                &gpu.queue,
                Rc::clone(shared),
                World::build(sphere, snapshot),
            );
            self.planets.insert(n, planet);
            self.show(gpu, n);
            return;
        }
        if n != self.active {
            self.show(gpu, n);
        }
        let (Some(renderer), Some(planet)) = (self.renderer.as_mut(), self.planets.get_mut(&n))
        else {
            return;
        };
        // Autoplay animates what it plays, as a match would show it; any other move of the
        // replay jumps. The camera stays where the viewer put it.
        match self.viewer.take_played() {
            Some(events) => {
                let windows = vec![None; events.len()];
                animate(
                    renderer,
                    gpu,
                    planet,
                    snapshot,
                    &events,
                    &windows,
                    self.motion.get(),
                );
            }
            None => {
                let dirty = Dirty::between(&planet.world().snapshot, &snapshot);
                if !dirty.is_clean() || planet.animating() {
                    planet.update(renderer, &gpu.device, &gpu.queue, snapshot, &dirty);
                }
            }
        }
    }

    /// Puts back what the replay replaced, once the viewer is closed: each world it drew on, by
    /// the same [`Dirty::between`] path when the seed is the same and rebuilt when not, and the
    /// size that was on show.
    fn leave_replay(&mut self, gpu: &Gpu) {
        let Some(live) = self.live.take() else {
            return;
        };
        for (n, world) in live.worlds {
            let Some(world) = world else {
                // Built for the replay alone; the slider builds it afresh when it is asked for.
                self.planets.remove(&n);
                continue;
            };
            let Some(renderer) = self.renderer.as_mut() else {
                return;
            };
            match self.planets.get_mut(&n) {
                Some(planet) if planet.world().snapshot.seed == world.seed => {
                    // The replay's figures on their way are not the live world's: they go even
                    // when the live world looks the same.
                    planet.finish_motion(renderer, &gpu.device);
                    let dirty = Dirty::between(&planet.world().snapshot, &world);
                    if !dirty.is_clean() {
                        planet.update(renderer, &gpu.device, &gpu.queue, world, &dirty);
                    }
                }
                current => {
                    let sphere = match current {
                        Some(planet) => planet.world().sphere.clone(),
                        None => cl_hexsphere::HexSphere::build(n),
                    };
                    let Some(shared) = self.shared.as_ref() else {
                        return;
                    };
                    let planet = Planet::new(
                        renderer,
                        &gpu.device,
                        &gpu.queue,
                        Rc::clone(shared),
                        World::build(sphere, world),
                    );
                    self.planets.insert(n, planet);
                }
            }
        }
        self.show(gpu, live.active);
    }

    /// Carries out a replay control. PASTE needs the platform's clipboard, which egui-winit holds
    /// natively; everything else is the viewer's.
    fn replay_action(&mut self, action: ReplayAction) {
        match action {
            ReplayAction::Paste => {
                if let Some(egui) = self.egui.as_mut() {
                    crate::platform::read_clipboard(&mut egui.state, &self.viewer.clipboard_slot());
                }
            }
            action => self.viewer.act(action, &mut self.hud.replay),
        }
    }

    /// Picks the hovered tile again after the mouse moved. Over a panel, or outside the window,
    /// nothing is hovered — the prototype's `pointerleave` — and the readout falls back to the
    /// picked tile.
    ///
    /// While a pointer holds the planet the hover stays as it was, as the prototype's `pointermove`
    /// returns early for a drag; the release marks it stale again.
    fn update_hover(&mut self, gpu: &Gpu, over_ui: bool) {
        if !self.hover_stale || self.input.dragging {
            return;
        }
        self.hover_stale = false;
        self.hovered = if self.cursor_in && !over_ui {
            self.pick(gpu, self.cursor)
        } else {
            None
        };
    }

    /// Builds one more size in the background, as the prototype's idle callback does.
    fn warm_one(&mut self, gpu: &Gpu) {
        while let Some(n) = self.warm.pop() {
            if !self.planets.contains_key(&n) {
                self.build(gpu, n, default_seed(n));
                return;
            }
        }
    }

    /// Applies a HUD action that only changes a setting, and keeps a new pixel size in the progress
    /// record so the next start draws its first frame at it. `false` for any other action.
    fn change_setting(&mut self, action: HudAction) -> bool {
        if !self.settings.apply(action) {
            return false;
        }
        if let HudAction::SetPixelScale(s) = action {
            self.progress.set_pixel_scale(s);
        }
        true
    }

    /// Carries out what the HUD asked for this frame.
    fn apply_actions(&mut self, gpu: &mut Gpu, actions: Vec<HudAction>) {
        for action in actions {
            if self.change_setting(action) {
                if let HudAction::SetPixelScale(s) = action {
                    gpu.set_pixel_scale(s);
                }
                continue;
            }
            match action {
                // The HUD hides the game panels over a replay; a press that raced the window
                // opening must not act on a match the screen does not show.
                HudAction::Game(_) if self.paused() => {}
                HudAction::Game(a) => self.act(gpu, a),
                // The world tools are the sandbox's; the HUD turns them off during a match, and a
                // stray one must not swap the match's world for another.
                HudAction::SetFrequency(_)
                | HudAction::NewContinents
                | HudAction::ClearTerritory
                | HudAction::ClearCover
                    if self.game.is_some() => {}
                HudAction::SetFrequency(n) => self.show(gpu, n),
                HudAction::NewContinents => self.reroll(gpu),
                HudAction::ClearTerritory => self.edit(gpu, crate::edits::clear_territory),
                HudAction::ClearCover => self.edit(gpu, crate::edits::clear_cover),
                // Settings, already applied by `Settings::apply` above.
                HudAction::SetPixelScale(_)
                | HudAction::SetAir(_)
                | HudAction::SetClouds(_)
                | HudAction::SetEdges(_)
                | HudAction::SetDrift(_)
                | HudAction::SetMode(_) => {}
            }
        }
    }

    /// Runs the frame's UI on `raw_input`: the HUD, the replay window and the victory screen over
    /// a match or the sandbox, and the menu unless the victory screen is up. Returns egui's output
    /// and what every pass asked for ([`UiOutcome`]). The press and release of a click that came
    /// within one frame both arrive here, in order, and egui reports the click in this one pass.
    fn ui_pass(
        &mut self,
        raw_input: egui::RawInput,
        info: &HudInfo,
        replay_info: Option<&ReplayInfo>,
    ) -> (egui::FullOutput, UiOutcome) {
        let (hud, menu) = (&mut self.hud, &mut self.menu);
        let victory = self.victory.as_ref();
        let mut outcome = UiOutcome::default();
        let output = self.ui.run_ui(raw_input, |ctx| {
            if menu.screen() == Screen::Game {
                outcome.actions.extend(hud.ui(ctx, info));
                outcome.replay.extend(hud.replay_ui(ctx, replay_info));
                outcome
                    .victory
                    .extend(victory.and_then(|v| cl_ui::victory_ui(ctx, &v.info)));
            }
            // The victory screen is left only by its own buttons: its scrim covers the MENU
            // button, and Escape must not hide it either.
            if victory.is_none() {
                match menu.ui(ctx, info.settings.pixel_scale) {
                    MenuAction::None => {}
                    action => outcome.menu.push(action),
                }
            }
        });
        // The presses and releases the HUD took have now been seen by egui, and whether it holds
        // the pointer is known again.
        self.hud_input = false;
        self.ui_holds_pointer = self.ui.egui_is_using_pointer();
        (output, outcome)
    }

    /// Carries out what the frame's UI asked for, in the order the panels were drawn.
    fn apply_outcome(&mut self, gpu: &mut Gpu, outcome: UiOutcome) {
        self.apply_actions(gpu, outcome.actions);
        for action in outcome.replay {
            self.replay_action(action);
        }
        for action in outcome.victory {
            if let Some(choice) = self.apply_victory_action(action) {
                self.start_level(gpu, &choice);
            }
        }
        for action in outcome.menu {
            self.apply_menu(gpu, action);
        }
    }

    fn redraw(&mut self) {
        let Some(window) = self.window.clone() else {
            return;
        };
        let gpu_cell = self.gpu.clone();
        let mut guard = gpu_cell.borrow_mut();
        let Some(gpu) = guard.as_mut() else { return };
        // Paused — backgrounded or hidden — the frame is not drawn and no other is asked for, so
        // the loop stops here until the app comes back. Inertia, idle drift, the camera follow and
        // the animation clocks all advance below, so one redraw is one frame, timed by this one
        // reading of the clock.
        let reduced = self.motion.get();
        let Some(paced) = self.pacer.frame(now_ms(), reduced) else {
            return;
        };
        let tick = paced.tick;
        self.shown_ms = paced.shown_ms;
        self.follow.set_reduced(reduced);
        self.ensure_egui(&window, gpu);
        self.ensure_scene(gpu);
        self.viewer.poll_clipboard(&mut self.hud.replay);
        // A menu hides the replay window, and a hidden viewer counts as closed: the live world is
        // what the menu is drawn over, and what a level started from it replaces.
        if self.hud.replay_open() && self.menu.screen() == Screen::Game {
            // Autoplay runs on the clock that stands still while the app is paused, as the follow
            // does, so a replay left playing in a hidden tab resumes where it stood.
            self.viewer.tick(paced.shown_ms);
            self.sync_replay(gpu);
        } else {
            // A closed viewer does not play, and hands the scene back to the live world; on
            // opening again it shows the replay where it was left.
            self.viewer.pause();
            if self.live.is_some() {
                self.leave_replay(gpu);
                self.viewer.reshow();
                self.sync_game(gpu);
            }
        }
        let replay_info = self.viewer.info();
        self.show_match_victory();
        self.apply_taps(gpu, false);
        self.apply_keys(gpu);
        self.step_opponents(gpu);
        let over_ui = self.over_hud(self.cursor);
        self.update_hover(gpu, over_ui);
        let info = self.hud_info(gpu.target_extent());

        if self.input.dragging {
            // A finger or button on the planet takes it back from the follow, where it is.
            self.follow.interrupt();
        }
        // The follow glides against the clock, so it takes the one that stood still while paused:
        // a glide cut off by the app going away resumes where it stood rather than snapping on.
        if let Some(orientation) = self.follow.step(paced.shown_ms) {
            self.trackball.orientation = orientation;
            self.trackball.hold();
        } else if !self.input.dragging {
            // Inertia and idle drift run only while no pointer holds the planet, as the
            // prototype's `if (!dragging)` has it.
            self.trackball.step(self.settings.drift);
        }
        if let Some(frame) = tick.surf {
            self.surf_frame = frame;
        }
        let (tw, th) = gpu.target_extent();
        let aspect = tw as f32 / th as f32;
        if let Some(renderer) = &self.renderer {
            renderer.set_scene(
                &gpu.queue,
                &SceneUniform {
                    view_proj: self.camera.view_proj(aspect),
                    ..SceneUniform::default()
                },
            );
        }
        let paused = self.paused();
        if let (Some(planet), Some(renderer)) =
            (self.planets.get_mut(&self.active), self.renderer.as_mut())
        {
            // The ring follows the mouse only, never the picked tile, as the prototype's does.
            planet.set_hover(renderer, &gpu.device, self.hovered);
            // In a match the selected tile and its unit's range are ringed; nothing is while a
            // replay holds the scene.
            let empty = BTreeSet::new();
            let (selected, reach) = match &self.game {
                Some(game) if !paused => (game.selected(), game.reach()),
                _ => (None, &empty),
            };
            planet.set_marks(renderer, &gpu.device, selected, reach);
            planet.set_surf_frame(&gpu.queue, self.surf_frame);
            planet.set_sky_offset(&gpu.queue, tick.sky);
            planet.set_model(&gpu.queue, self.trackball.model());
            planet.set_camera_distance(&gpu.queue, self.camera.distance());
            // Units on their way are posed before the stars, which ride with them.
            planet.set_motion(renderer, &gpu.device, &gpu.queue, paced.shown_ms, reduced);
            // The stars face the camera from the planet's frame and turn on the star clock.
            let mount = self
                .trackball
                .rotation_to_planet(self.camera.orientation())
                .to_array()
                .map(f64::from);
            planet.set_stars(
                renderer,
                &gpu.device,
                &gpu.queue,
                StarPose {
                    mount,
                    seconds: tick.spin,
                },
            );
        }
        if let Some(halo) = &mut self.halo {
            // No model matrix from the trackball: the halo belongs to the scene, not the planet.
            halo.set_camera_distance(&gpu.queue, self.camera.distance());
        }
        if let (Some(renderer), Some(backdrop)) = (&self.renderer, &mut self.backdrop) {
            backdrop.resize(renderer, &gpu.device, tw, th);
            if let Some(t) = tick.stars {
                backdrop.flicker(renderer, &gpu.queue, t);
            }
        }
        let layers = Layers {
            air: self.settings.air,
            clouds: self.settings.clouds,
            edges: self.settings.edges,
        };

        let Some(mut frame) = gpu.frame() else {
            // A swapchain image that was not ready (a timeout, or the surface reconfigured on the
            // first frame after a resume) skips this frame only: the loop asks for the next one.
            // Without a surface at all it stops until the next resume attaches one. The taps,
            // keys and computer turn applied above are saved all the same.
            self.keep_saved();
            if gpu.has_surface() {
                window.request_redraw();
            }
            return;
        };
        {
            // The backdrop clears the colour and writes no depth, exactly as the prototype's
            // `renderer.clear()` and its space pass do. The clear is what shows through where the
            // vignette's own triangles have not covered a texel yet.
            let mut pass = frame.scene_pass(Some(CLEAR), false);
            if let (Some(renderer), Some(backdrop)) = (&self.renderer, &self.backdrop) {
                backdrop.draw(renderer, &mut pass);
            }
        }
        {
            // Then the depth clear, so the planet is never occluded by what is behind it. The halo
            // belongs to this scene rather than to the space pass — the prototype gives it
            // `renderOrder = -1`, so it goes down first here and, writing no depth, never occludes
            // the planet that follows.
            let mut pass = frame.scene_pass(None, true);
            if let Some(renderer) = &self.renderer {
                // The halo is part of the air: the `Air` toggle hides both.
                if let Some(halo) = self.halo.as_ref().filter(|_| layers.air) {
                    halo.draw(renderer, &mut pass);
                }
                if let Some(planet) = self.planets.get(&self.active) {
                    planet.draw(renderer, &mut pass, layers);
                }
            }
        }
        frame.blit();

        let mut raw_input = self
            .egui
            .as_mut()
            .expect("created above")
            .state
            .take_egui_input(&window);
        if crate::clipboard::INTERCEPT_SHORTCUT {
            // Text egui-winit pastes comes from its in-game fallback clipboard, not the system's;
            // the shortcut asked the system clipboard instead (`window_event`).
            raw_input
                .events
                .retain(|e| !matches!(e, egui::Event::Paste(_)));
        }
        self.deliver_pasted(&mut raw_input);
        let (output, outcome) = self.ui_pass(raw_input, &info, replay_info.as_ref());
        let egui = self.egui.as_mut().expect("created above");
        for command in &output.platform_output.commands {
            if let egui::OutputCommand::CopyText(text) = command {
                crate::platform::write_clipboard(text, &self.viewer.clipboard_slot());
            }
        }
        egui.state
            .handle_platform_output(&window, output.platform_output);
        let clipped = self.ui.tessellate(output.shapes, output.pixels_per_point);
        let (w, h) = gpu.surface_size();
        let screen = egui_wgpu::ScreenDescriptor {
            size_in_pixels: [w, h],
            pixels_per_point: output.pixels_per_point,
        };
        for (id, deltas) in &output.textures_delta.set {
            for delta in deltas {
                egui.renderer
                    .update_texture(&gpu.device, &gpu.queue, *id, delta);
            }
        }
        let extra = egui.renderer.update_buffers(
            &gpu.device,
            &gpu.queue,
            frame.encoder(),
            &clipped,
            &screen,
        );
        {
            let view = frame.surface_view().clone();
            let mut pass = frame
                .encoder()
                .begin_render_pass(&wgpu::RenderPassDescriptor {
                    label: Some("egui"),
                    color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                        view: &view,
                        depth_slice: None,
                        resolve_target: None,
                        ops: wgpu::Operations {
                            load: wgpu::LoadOp::Load,
                            store: wgpu::StoreOp::Store,
                        },
                    })],
                    depth_stencil_attachment: None,
                    timestamp_writes: None,
                    occlusion_query_set: None,
                    multiview_mask: None,
                })
                .forget_lifetime();
            egui.renderer.render(&mut pass, &clipped, &screen);
        }
        for id in &output.textures_delta.free {
            egui.renderer.free_texture(id);
        }
        gpu.queue.submit(extra);
        frame.finish();

        self.apply_outcome(gpu, outcome);
        // CONTINUE (or Escape) on the title screen opened the game: the saved match goes on
        // screen, as a started one does.
        if self.menu.screen() == Screen::Game
            && let Some(session) = self.resumable.take()
        {
            self.close_replay(gpu);
            self.install(gpu, session);
        }
        self.apply_taps(gpu, true);
        // Sizes not yet shown are built in the background, one a frame and only once the opening
        // world is on screen, so the slider never waits on a size it has not seen. Like the
        // prototype's `requestIdleCallback`, only while nothing is being dragged: a build takes a
        // frame's worth of time and more at the larger sizes.
        let busy = self.input.dragging || self.ui.egui_is_using_pointer();
        if !busy {
            self.warm_one(gpu);
        }
        self.keep_saved();
        // The surf steps and a flick decays on a clock, so the loop runs continuously, as the
        // prototype's requestAnimationFrame does.
        window.request_redraw();
    }

    /// Writes the match in play if it changed since it was last saved, and records a campaign
    /// level a human has just won, marking it in the campaign list: run after every frame's
    /// commands, and when the app is paused, which on Android and iOS can be the last moment
    /// before the system kills it. A replay on screen is never saved: it plays its own session,
    /// and the live one is saved again once the replay hands the scene back.
    fn keep_saved(&mut self) {
        if self.live.is_some() {
            return;
        }
        if let Some(game) = &self.game {
            // The win first: the autosave clears a decided match from storage.
            if let Some(index) = self.progress.track(&self.campaign, game.session()) {
                self.menu.mark_won(index);
            }
            self.autosave.track(game.session());
        }
    }

    /// Follows a lifecycle change: going away saves the match, coming back re-reads the
    /// reduce-motion switch, which may have been flipped meanwhile, and restarts the redraw loop
    /// the pause stopped.
    fn transition(&mut self, change: Transition, event_loop: &ActiveEventLoop) {
        if change == Transition::Paused {
            self.keep_saved();
        }
        if change == Transition::Resumed {
            self.motion.refresh(event_loop);
            if let Some(w) = &self.window {
                w.request_redraw();
            }
        }
    }

    /// Gives the GPU a swapchain on the window again after a suspend released it.
    fn reattach_surface(&mut self) {
        let Some(window) = self.window.clone() else {
            return;
        };
        let mut gpu = self.gpu.borrow_mut();
        let Some(gpu) = gpu.as_mut() else { return };
        if gpu.has_surface() {
            return;
        }
        let size = window.inner_size();
        if let Err(e) = gpu.attach_surface(
            window.clone(),
            size.width,
            size.height,
            window.scale_factor(),
        ) {
            // Frames are skipped until the next resume tries again.
            log::error!("surface lost after resume: {e}");
        }
    }
}

impl ApplicationHandler for App {
    fn resumed(&mut self, event_loop: &ActiveEventLoop) {
        if self.window.is_some() {
            self.reattach_surface();
            // The web drops the `visibilitychange` of a page coming back from the back-forward
            // cache (it lands before the page counts as resumed), so the page is asked directly.
            if let Some(hidden) = crate::platform::page_hidden() {
                self.pacer.occlude(hidden);
            }
            let change = self.pacer.resume();
            self.transition(change, event_loop);
            return;
        }
        // Before the first frame: Android has no activity to ask any earlier.
        self.motion.refresh(event_loop);
        let window = Arc::new(
            event_loop
                .create_window(self.attributes.clone())
                .expect("window"),
        );
        let size = window.inner_size();
        let scale = window.scale_factor();
        self.window = Some(window.clone());
        let slot = self.gpu.clone();
        // The kept pixel size, so the first frame is drawn at it.
        let pixel_scale = self.settings.pixel_scale;
        let init = async move {
            match Gpu::new(window.clone(), size.width, size.height, scale, pixel_scale).await {
                Ok(mut gpu) => {
                    // A `Resized` that arrived while this future was awaiting the adapter found
                    // no GPU to resize; asking the window again is what catches it.
                    let started_at = (size.width, size.height);
                    let latest = window.inner_size();
                    let size = startup_size(started_at, (latest.width, latest.height));
                    if size != started_at {
                        gpu.resize(size.0, size.1, window.scale_factor());
                    }
                    *slot.borrow_mut() = Some(gpu);
                    window.request_redraw();
                }
                Err(e) => log::error!("GPU start-up failed: {e}"),
            }
        };
        #[cfg(target_arch = "wasm32")]
        wasm_bindgen_futures::spawn_local(init);
        #[cfg(not(target_arch = "wasm32"))]
        pollster::block_on(init);
    }

    fn suspended(&mut self, _event_loop: &ActiveEventLoop) {
        self.pacer.suspend();
        // Android and iOS may kill a suspended app without another word.
        self.keep_saved();
        // Android destroys the native window right after this returns.
        if SURFACE_DIES_ON_SUSPEND && let Some(gpu) = self.gpu.borrow_mut().as_mut() {
            gpu.release_surface();
        }
    }

    fn window_event(&mut self, event_loop: &ActiveEventLoop, _id: WindowId, event: WindowEvent) {
        match &event {
            WindowEvent::ModifiersChanged(m) => self.modifiers = m.state(),
            WindowEvent::KeyboardInput { event: key, .. }
                if crate::clipboard::INTERCEPT_SHORTCUT
                    && key.state == ElementState::Pressed
                    && crate::clipboard::is_paste_shortcut(
                        &key.logical_key,
                        key.physical_key,
                        self.modifiers,
                    )
                    && self.ui.egui_wants_keyboard_input() =>
            {
                if let Some(egui) = self.egui.as_mut() {
                    crate::platform::read_clipboard(&mut egui.state, &self.shortcut_paste);
                }
            }
            _ => {}
        }
        let mut egui_consumed = false;
        if let (Some(window), Some(egui)) = (self.window.as_ref(), self.egui.as_mut()) {
            // egui-winit queues the event for the frame's UI pass whatever the app does with it.
            let response = egui.state.on_window_event(window, &event);
            // egui asks for a repaint after every event, `RedrawRequested` included, so honouring
            // it while paused would keep the loop going by itself.
            if response.repaint && self.pacer.running() {
                window.request_redraw();
            }
            egui_consumed = response.consumed;
        }
        // The pointer is routed by the app itself (`pointer_event`); egui-winit's verdict on it
        // is as of the last pass.
        if is_pointer_event(&event) {
            self.pointer_event(&event);
            return;
        }
        if egui_consumed {
            return;
        }
        match event {
            WindowEvent::CloseRequested => event_loop.exit(),
            WindowEvent::Resized(size) => {
                let scale = self.window.as_ref().map_or(1.0, |w| w.scale_factor());
                if let Some(gpu) = self.gpu.borrow_mut().as_mut() {
                    gpu.resize(size.width, size.height, scale);
                }
                if let Some(w) = &self.window {
                    w.request_redraw();
                }
            }
            WindowEvent::ScaleFactorChanged { scale_factor, .. } => {
                let size = self.window.as_ref().map(|w| w.inner_size());
                if let (Some(gpu), Some(size)) = (self.gpu.borrow_mut().as_mut(), size) {
                    gpu.resize(size.width, size.height, scale_factor);
                }
            }
            WindowEvent::MouseWheel { delta, .. } => {
                // Only the sign counts, as in the prototype, and winit's positive y is a scroll
                // away from the user where the DOM's is toward it.
                let y = match delta {
                    MouseScrollDelta::LineDelta(_, y) => y,
                    MouseScrollDelta::PixelDelta(p) => p.y as f32,
                };
                self.camera.wheel(-y);
            }
            WindowEvent::ModifiersChanged(modifiers) => self.modifiers = modifiers.state(),
            WindowEvent::KeyboardInput { event, .. } => {
                if self.game.is_some()
                    && event.state == ElementState::Pressed
                    && !event.repeat
                    && let Some(action) = key_action(&event.logical_key, self.modifiers)
                {
                    self.keys.push(action);
                }
            }
            WindowEvent::Occluded(occluded) => {
                let change = self.pacer.occlude(occluded);
                self.transition(change, event_loop);
            }
            WindowEvent::Focused(true) => self.motion.refresh(event_loop),
            WindowEvent::RedrawRequested => self.redraw(),
            _ => {}
        }
    }
}

#[cfg(test)]
#[allow(clippy::pedantic)]
mod tests {
    use super::*;
    use egui::{Pos2, Role, pos2};
    use winit::dpi::PhysicalPosition;
    use winit::event::{DeviceId, Touch};

    /// The window the input tests lay the UI out in, in logical pixels at a scale factor of 1.
    const SCREEN: egui::Rect = egui::Rect::from_min_max(Pos2::ZERO, pos2(1280.0, 800.0));
    /// The render target behind it, in texels, at the default pixel scale of 3.
    const TARGET: (u32, u32) = (427, 267);

    /// The app as `window_event` and `redraw` feed it, without a window or a GPU: every winit event
    /// goes to egui as egui-winit queues it for the frame (a mouse at a scale factor of 1) and then
    /// to [`App::pointer_event`], and [`Driver::frame`] runs the frame's UI pass on what was queued.
    struct Driver {
        app: App,
        /// What egui-winit has queued for the next pass.
        queued: Vec<egui::Event>,
        /// egui-winit's idea of where the mouse is.
        mouse: Option<Pos2>,
        /// How many passes egui ran in the last frame.
        passes: usize,
    }

    impl Driver {
        /// A freshly opened app on its main menu, laid out once.
        fn new() -> Self {
            Self::with_storage(MemoryStorage::default())
        }

        /// A freshly opened app on its main menu, keeping its match in `storage`, laid out once.
        fn with_storage(storage: MemoryStorage) -> Self {
            let mut driver = Self {
                app: App::new(WindowAttributes::default(), Box::new(storage)),
                queued: Vec::new(),
                mouse: None,
                passes: 0,
            };
            driver.frame();
            driver
        }

        /// One window event, as `window_event` hands it on.
        fn send(&mut self, event: WindowEvent) {
            match &event {
                WindowEvent::CursorMoved { position, .. } => {
                    let at = pos2(position.x as f32, position.y as f32);
                    self.mouse = Some(at);
                    self.queued.push(egui::Event::PointerMoved(at));
                }
                WindowEvent::MouseInput { state, .. } => {
                    let pos = self.mouse.expect("the mouse moved onto the window first");
                    self.queued.push(egui::Event::PointerButton {
                        pos,
                        button: egui::PointerButton::Primary,
                        pressed: *state == ElementState::Pressed,
                        modifiers: egui::Modifiers::NONE,
                    });
                }
                WindowEvent::Touch(touch) => {
                    // egui-winit turns the first finger into the mouse pointer as well.
                    let pos = pos2(touch.location.x as f32, touch.location.y as f32);
                    self.queued.push(egui::Event::PointerMoved(pos));
                    match touch.phase {
                        TouchPhase::Started | TouchPhase::Ended => {
                            self.queued.push(egui::Event::PointerButton {
                                pos,
                                button: egui::PointerButton::Primary,
                                pressed: touch.phase == TouchPhase::Started,
                                modifiers: egui::Modifiers::NONE,
                            });
                        }
                        TouchPhase::Moved | TouchPhase::Cancelled => {}
                    }
                    if matches!(touch.phase, TouchPhase::Ended | TouchPhase::Cancelled) {
                        self.queued.push(egui::Event::PointerGone);
                    }
                }
                _ => panic!("not a pointer event: {event:?}"),
            }
            self.app.pointer_event(&event);
        }

        fn mouse_to(&mut self, at: Pos2) {
            self.send(WindowEvent::CursorMoved {
                device_id: DeviceId::dummy(),
                position: PhysicalPosition::new(f64::from(at.x), f64::from(at.y)),
            });
        }

        fn button(&mut self, state: ElementState) {
            self.send(WindowEvent::MouseInput {
                device_id: DeviceId::dummy(),
                state,
                button: MouseButton::Left,
            });
        }

        fn touch(&mut self, phase: TouchPhase, at: Pos2) {
            self.send(WindowEvent::Touch(Touch {
                device_id: DeviceId::dummy(),
                phase,
                location: PhysicalPosition::new(f64::from(at.x), f64::from(at.y)),
                force: None,
                id: 0,
            }));
        }

        /// A mouse click on `at`: the move there, the press and the release all before the next
        /// frame, as a quick click on a slow frame arrives. Then that frame's UI pass.
        fn click(&mut self, at: Pos2) -> UiOutcome {
            self.mouse_to(at);
            self.button(ElementState::Pressed);
            self.button(ElementState::Released);
            self.frame()
        }

        /// A tap on `at` started and ended before the next frame, then that frame's UI pass.
        fn tap(&mut self, at: Pos2) -> UiOutcome {
            self.touch(TouchPhase::Started, at);
            self.touch(TouchPhase::Ended, at);
            self.frame()
        }

        /// One frame's UI pass on what was queued since the last, as `redraw` runs it.
        fn frame(&mut self) -> UiOutcome {
            let raw = egui::RawInput {
                screen_rect: Some(SCREEN),
                events: std::mem::take(&mut self.queued),
                ..egui::RawInput::default()
            };
            let info = self.app.hud_info(TARGET);
            let replay = self.app.viewer.info();
            let (mut output, outcome) = self.app.ui_pass(raw, &info, replay.as_ref());
            self.passes = output.platform_output.num_completed_passes;
            // No renderer takes the font atlas here.
            output.textures_delta.clear();
            outcome
        }

        /// The middle of the button labelled `label` as the last frame laid it out, which is what
        /// a click is hit-tested against.
        fn find(&self, label: &str) -> Pos2 {
            self.find_where(|l| l == label).unwrap_or_else(|| {
                panic!(
                    "no button {label:?} on screen (egui records button labels only with \
                         debug assertions on)"
                )
            })
        }

        fn find_where(&self, matches: impl Fn(&str) -> bool) -> Option<Pos2> {
            self.app.ui.viewport(|vp| {
                let widgets = &vp.prev_pass.widgets;
                widgets
                    .layers()
                    .flat_map(|(_, rects)| rects)
                    .find(|w| {
                        widgets.info(w.id).is_some_and(|info| {
                            info.role == Role::Button && info.label.as_deref().is_some_and(&matches)
                        })
                    })
                    .map(|w| w.interact_rect.center())
            })
        }

        /// Starts Quiet Shore as `App::start_level` does, less the planet, which needs the GPU,
        /// and lays the match's HUD out.
        fn start_quiet_shore(&mut self) {
            let session = start_match(&self.app.campaign, &LevelChoice::Campaign(0)).unwrap();
            assert_eq!(session.level().name.as_deref(), Some("Quiet_Shore"));
            self.app.game = Some(Game::new(session));
            self.app.menu.started();
            self.settle();
        }

        /// Two frames: enough for a panel shown for the first time, which egui sizes in an invisible
        /// pass that takes no clicks before it draws it.
        fn settle(&mut self) {
            self.frame();
            self.frame();
        }

        /// The faction on turn and the turn counter of the match.
        fn turn(&self) -> (cl_model::Faction, u32) {
            let view = self.app.game.as_ref().expect("a match").view();
            (view.faction, view.turn)
        }
    }

    /// egui records the names of buttons only while it shows its interactive-widget overlay, and
    /// only in a build with debug assertions, as the test profile is; [`Driver::find`] reads them.
    fn label_buttons(driver: &mut Driver) {
        driver
            .app
            .ui
            .global_style_mut(|s| s.debug.show_interactive_widgets = true);
        driver.frame();
    }

    fn driver() -> Driver {
        let mut driver = Driver::new();
        label_buttons(&mut driver);
        driver
    }

    #[test]
    fn a_click_within_one_frame_starts_a_campaign_level_from_the_main_menu() {
        let mut d = driver();
        assert!(d.app.game.is_none());
        let campaign = d.find("CAMPAIGN");
        assert_eq!(d.click(campaign), UiOutcome::default());
        assert_eq!(d.app.menu.screen(), Screen::LevelSelect);
        d.settle();
        let quiet_shore = d
            .find_where(|l| l.contains("Quiet Shore"))
            .expect("the campaign lists Quiet Shore");
        let outcome = d.click(quiet_shore);
        assert_eq!(
            outcome.menu,
            [MenuAction::Start(LevelChoice::Campaign(0))],
            "{outcome:?}"
        );
    }

    #[test]
    fn a_click_within_one_frame_on_continue_resumes_the_match() {
        let mut d = driver();
        d.start_quiet_shore();
        assert!(!d.app.paused());
        let menu = d.find("MENU");
        assert_eq!(d.click(menu), UiOutcome::default());
        assert_eq!(d.app.menu.screen(), Screen::MainMenu);
        assert!(d.app.paused(), "the menu holds the match");
        // The menu is on screen from the next frame: the first moment it can be clicked.
        d.frame();
        let resume = d.find("CONTINUE");
        assert_eq!(d.click(resume), UiOutcome::default());
        assert_eq!(d.app.menu.screen(), Screen::Game);
        assert!(!d.app.paused(), "the match runs again");
    }

    #[test]
    fn a_click_within_one_frame_on_continue_resumes_a_saved_match() {
        // No match is installed: CONTINUE on the title screen offers the saved one, which the
        // frame puts on screen once the menu has closed (`redraw`, which needs the GPU).
        let saved = tiny().recording().to_string();
        let mut storage = MemoryStorage::default();
        storage.store(MATCH_SLOT, &saved).unwrap();
        let mut d = Driver::with_storage(storage);
        label_buttons(&mut d);
        assert!(d.app.game.is_none());
        assert!(d.app.resumable.is_some());
        let resume = d.find("CONTINUE");
        assert_eq!(d.click(resume), UiOutcome::default());
        assert_eq!(d.app.menu.screen(), Screen::Game, "the menu closed");
        assert!(
            d.app.resumable.is_some(),
            "the saved match goes on screen next"
        );
    }

    #[test]
    fn a_click_within_one_frame_starts_a_level_over_a_match() {
        let mut d = driver();
        d.start_quiet_shore();
        let menu = d.find("MENU");
        d.click(menu);
        d.frame();
        let campaign = d.find("CAMPAIGN");
        d.click(campaign);
        assert_eq!(d.app.menu.screen(), Screen::LevelSelect);
        d.settle();
        let second = d
            .find_where(|l| l.contains("Green Hills"))
            .expect("the campaign lists Green Hills");
        let outcome = d.click(second);
        assert_eq!(
            outcome.menu,
            [MenuAction::Start(LevelChoice::Campaign(1))],
            "{outcome:?}"
        );
    }

    #[test]
    fn a_click_within_one_frame_on_end_turn_passes_the_turn() {
        let mut d = driver();
        d.start_quiet_shore();
        let (faction, turn) = d.turn();
        let end_turn = d.find(GameAction::EndTurn.label());
        let outcome = d.click(end_turn);
        assert_eq!(
            outcome.actions,
            [HudAction::Game(GameAction::EndTurn)],
            "{outcome:?}"
        );
        assert!(
            d.app.taps.is_empty(),
            "the tile under the button is not tapped"
        );
        // `apply_actions` hands it to `act`, which brings the planet up to date after `play`.
        assert!(d.app.play(GameAction::EndTurn).is_some());
        assert_ne!(d.turn(), (faction, turn), "the turn passed");
    }

    #[test]
    fn a_tap_within_one_frame_on_end_turn_passes_the_turn() {
        let mut d = driver();
        d.start_quiet_shore();
        let end_turn = d.find(GameAction::EndTurn.label());
        let outcome = d.tap(end_turn);
        assert_eq!(
            outcome.actions,
            [HudAction::Game(GameAction::EndTurn)],
            "{outcome:?}"
        );
        assert!(
            d.app.taps.is_empty(),
            "the tile under the button is not tapped"
        );
    }

    #[test]
    fn a_click_within_one_frame_leaves_the_victory_screen() {
        for (label, action) in [
            ("New match", VictoryAction::NewMatch),
            ("Replay", VictoryAction::Replay),
        ] {
            let mut d = driver();
            d.start_quiet_shore();
            d.app.show_scripted_victory();
            d.settle();
            let button = d.find(label);
            let outcome = d.click(button);
            assert_eq!(outcome.victory, [action], "{label}: {outcome:?}");
            assert!(
                outcome.menu.is_empty() && outcome.actions.is_empty(),
                "{label}"
            );
            assert_eq!(d.app.apply_victory_action(action), None, "{label}");
            assert!(d.app.victory.is_none(), "{label}");
        }
    }

    #[test]
    fn a_click_within_one_frame_on_next_level_or_retry_names_the_level_to_start() {
        use crate::test_levels::{LOSABLE, WINNABLE, campaign_of, decided};
        for (played, label, action, choice) in [
            (
                WINNABLE,
                "Next level",
                VictoryAction::NextLevel,
                LevelChoice::Campaign(1),
            ),
            (
                LOSABLE,
                "Retry",
                VictoryAction::Retry,
                LevelChoice::Campaign(1),
            ),
        ] {
            let mut d = driver();
            d.app.campaign = campaign_of(&[WINNABLE, LOSABLE]);
            d.app.game = Some(Game::new(decided(played)));
            d.app.menu.started();
            d.app.show_match_victory();
            d.settle();
            let button = d.find(label);
            let outcome = d.click(button);
            assert_eq!(outcome.victory, [action], "{label}: {outcome:?}");
            assert_eq!(d.app.apply_victory_action(action), Some(choice), "{label}");
            assert!(d.app.victory.is_none(), "{label}");
        }
    }

    /// Has egui run the next frame twice, as it does when a pass lays out something it must
    /// measure first (a grid shown for the first time, a window sizing itself).
    struct RunNextFrameTwice(Arc<std::sync::atomic::AtomicBool>);

    impl egui::Plugin for RunNextFrameTwice {
        fn debug_name(&self) -> &'static str {
            "run next frame twice"
        }

        fn on_end_pass(&mut self, ui: &mut egui::Ui) {
            if self.0.swap(false, std::sync::atomic::Ordering::Relaxed) {
                ui.ctx().request_discard("measured something new");
            }
        }
    }

    #[test]
    fn a_click_in_a_frame_egui_runs_twice_still_acts() {
        // Only the first pass sees the frame's input, so only it reports the click.
        let twice = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let mut d = driver();
        d.app.ui.add_plugin(RunNextFrameTwice(Arc::clone(&twice)));
        d.start_quiet_shore();
        let end_turn = d.find(GameAction::EndTurn.label());
        twice.store(true, std::sync::atomic::Ordering::Relaxed);
        let outcome = d.click(end_turn);
        assert_eq!(d.passes, 2, "the frame ran twice");
        assert_eq!(
            outcome.actions,
            [HudAction::Game(GameAction::EndTurn)],
            "{outcome:?}"
        );

        let menu = d.find("MENU");
        d.click(menu);
        d.frame();
        let campaign = d.find("CAMPAIGN");
        d.click(campaign);
        d.settle();
        let quiet_shore = d.find_where(|l| l.contains("Quiet Shore")).unwrap();
        twice.store(true, std::sync::atomic::Ordering::Relaxed);
        let outcome = d.click(quiet_shore);
        assert_eq!(d.passes, 2, "the frame ran twice");
        assert_eq!(
            outcome.menu,
            [MenuAction::Start(LevelChoice::Campaign(0))],
            "{outcome:?}"
        );
    }

    #[test]
    fn a_click_on_the_planet_with_no_ui_under_it_is_a_tap() {
        let mut d = driver();
        d.start_quiet_shore();
        let planet = SCREEN.center();
        assert!(!d.app.over_hud((planet.x, planet.y)), "no panel there");
        assert_eq!(d.click(planet), UiOutcome::default());
        assert_eq!(
            d.app.taps,
            [Tap {
                at: (planet.x, planet.y),
                after_hud: false
            }]
        );
        d.app.taps.clear();
        assert_eq!(d.tap(planet), UiOutcome::default());
        assert_eq!(d.app.taps.len(), 1, "a finger taps as the mouse does");
        // A press held on the planet over a frame is still the planet's: the move drags it.
        d.app.taps.clear();
        d.mouse_to(planet);
        d.button(ElementState::Pressed);
        d.frame();
        assert!(!d.app.ui_holds_pointer, "egui holds nothing");
        d.mouse_to(planet + egui::vec2(40.0, 0.0));
        assert!(d.app.input.dragging);
        assert!(d.app.input.moved >= 40.0, "the planet is dragged");
        d.button(ElementState::Released);
        assert!(d.app.taps.is_empty(), "a drag is no tap");
    }

    #[test]
    fn a_tap_on_the_planet_right_after_a_held_button_is_released_is_not_lost() {
        // egui holds the pointer from the pass that saw the press on END TURN. The release, the
        // move to the planet and a click there all come before the next pass, so egui's own idea
        // of the pointer is still the held button.
        let mut d = driver();
        d.start_quiet_shore();
        let end_turn = d.find(GameAction::EndTurn.label());
        d.mouse_to(end_turn);
        d.button(ElementState::Pressed);
        d.frame();
        assert!(d.app.ui.egui_is_using_pointer(), "the button is held");
        d.button(ElementState::Released);
        let planet = SCREEN.center();
        d.mouse_to(planet);
        d.button(ElementState::Pressed);
        d.button(ElementState::Released);
        assert_eq!(d.app.cursor, (planet.x, planet.y));
        let outcome = d.frame();
        assert_eq!(outcome.actions, [HudAction::Game(GameAction::EndTurn)]);
        assert_eq!(
            d.app.taps,
            [Tap {
                at: (planet.x, planet.y),
                after_hud: true
            }],
            "the tap waits for the END TURN it came after"
        );
    }

    #[test]
    fn a_drag_on_a_held_slider_stays_the_sliders_until_its_release() {
        let mut d = driver();
        d.app.menu.started();
        d.app.hud.debug = true;
        d.frame();
        d.frame();
        // The size slider, a press on it held while the pointer leaves for the planet.
        let slider = d
            .app
            .ui
            .viewport(|vp| {
                vp.prev_pass
                    .widgets
                    .layers()
                    .flat_map(|(_, rects)| rects)
                    .find(|w| w.sense.senses_drag() && w.rect.width() > 2.0 * w.rect.height())
                    .map(|w| w.interact_rect.center())
            })
            .expect("a slider on the debug panel");
        d.mouse_to(slider);
        d.button(ElementState::Pressed);
        d.frame();
        assert!(d.app.ui.egui_is_using_pointer());
        d.mouse_to(SCREEN.center());
        assert!(!d.app.input.dragging, "the planet is not dragged");
        d.button(ElementState::Released);
        assert!(d.app.taps.is_empty(), "the release is the slider's");
        d.frame();
        // Free again: the next click on the planet is a tap.
        d.click(SCREEN.center());
        assert_eq!(d.app.taps.len(), 1);
    }

    use crate::save::{MATCH_SLOT, MemoryStorage};

    /// Red (human) and Yellow (passive AI) on 42 tiles.
    const TINY: &str =
        "CL1;n=2;seed=0;players=2;human=R;ai=Y:h0,i0;tiles=0-6L,0-3N,0CR,1-3ER,5CY,4EY,6EY";

    fn tiny() -> Session {
        Session::start(Level::parse(TINY).unwrap()).unwrap()
    }

    #[test]
    fn a_saved_match_is_offered_as_continue_and_left_in_place_until_resumed() {
        let mut saved = tiny();
        saved
            .apply(cl_rules::Command::BuildField { at: TileId(1) })
            .unwrap();
        let text = saved.recording().to_string();
        let mut storage = MemoryStorage::default();
        storage.store(MATCH_SLOT, &text).unwrap();
        let app = App::new(WindowAttributes::default(), Box::new(storage.clone()));
        assert!(app.menu.can_continue());
        assert_eq!(app.menu.screen(), Screen::MainMenu);
        assert!(app.game.is_none(), "on screen only once continued");
        assert_eq!(
            app.resumable.as_ref().map(Session::state),
            Some(saved.state())
        );
        assert_eq!(storage.load(MATCH_SLOT), Ok(Some(text)));
    }

    #[test]
    fn the_scripted_victory_leaves_a_save_in_storage_and_does_not_resume_it() {
        let mut saved = tiny();
        saved
            .apply(cl_rules::Command::BuildField { at: TileId(1) })
            .unwrap();
        let text = saved.recording().to_string();
        let mut storage = MemoryStorage::default();
        storage.store(MATCH_SLOT, &text).unwrap();
        let mut app = App::new(WindowAttributes::default(), Box::new(storage.clone()));
        app.show_scripted_victory();
        assert!(app.victory.is_some());
        // The panel closed the menu; a resumable match would now be put on screen.
        assert_eq!(app.menu.screen(), Screen::Game);
        assert!(app.resumable.is_none());
        assert!(!app.menu.can_continue());
        assert_eq!(storage.load(MATCH_SLOT), Ok(Some(text)));
    }

    #[test]
    fn a_corrupt_save_offers_nothing_and_is_discarded() {
        let mut storage = MemoryStorage::default();
        storage.store(MATCH_SLOT, "CLR1\nnot a level\n").unwrap();
        let app = App::new(WindowAttributes::default(), Box::new(storage.clone()));
        assert!(!app.menu.can_continue());
        assert!(app.resumable.is_none());
        assert_eq!(storage.load(MATCH_SLOT), Ok(None));
        let empty = App::new(
            WindowAttributes::default(),
            Box::new(MemoryStorage::default()),
        );
        assert!(!empty.menu.can_continue(), "no save, no CONTINUE");
    }

    #[test]
    fn the_match_in_play_is_saved_as_it_changes_but_not_under_a_replay() {
        let storage = MemoryStorage::default();
        let mut app = App::new(WindowAttributes::default(), Box::new(storage.clone()));
        let session = tiny();
        app.autosave.begin(&session);
        app.game = Some(Game::new(session));
        let saved = || storage.load(MATCH_SLOT).unwrap().unwrap();
        let field = cl_rules::Command::BuildField { at: TileId(1) };
        app.game
            .as_mut()
            .unwrap()
            .session_mut()
            .apply(field)
            .unwrap();
        app.keep_saved();
        assert_eq!(
            saved(),
            app.game.as_ref().unwrap().session().recording().to_string()
        );
        // A replay holds the scene: nothing is written while it does.
        app.live = Some(Live {
            active: START_FREQUENCY,
            worlds: BTreeMap::new(),
        });
        let before = saved();
        app.game.as_mut().unwrap().session_mut().undo().unwrap();
        app.keep_saved();
        assert_eq!(saved(), before);
        // Handed back, the live match is saved as it now stands.
        app.live = None;
        app.keep_saved();
        assert_eq!(
            saved(),
            app.game.as_ref().unwrap().session().recording().to_string()
        );
        assert_ne!(saved(), before);
    }

    /// An app on `storage` whose campaign is `lines`, as `App::new` would set it up for them.
    fn app_with_campaign(storage: &MemoryStorage, lines: &[&str]) -> App {
        let mut app = App::new(WindowAttributes::default(), Box::new(storage.clone()));
        app.campaign = crate::test_levels::campaign_of(lines);
        app.menu = Menu::new(level_entries(&app.campaign, app.progress.progress()));
        app
    }

    /// Puts `session` in play as `install` does, without a GPU.
    fn play(app: &mut App, session: Session) {
        app.autosave.begin(&session);
        app.progress.begin();
        app.game = Some(Game::new(session));
        app.menu.started();
    }

    #[test]
    fn campaign_progress_a_won_level_is_marked_and_offers_the_next_one() {
        use crate::test_levels::{LOSABLE, WINNABLE, decided};
        let storage = MemoryStorage::default();
        let mut app = app_with_campaign(&storage, &[WINNABLE, LOSABLE]);
        assert_eq!(app.menu.won_count(), 0);
        play(&mut app, decided(WINNABLE));
        app.keep_saved();
        assert!(app.menu.levels()[0].won, "the row is marked at once");
        assert_eq!(app.menu.won_count(), 1);
        app.show_match_victory();
        assert_eq!(
            app.victory.as_ref().unwrap().info.next,
            Some(cl_ui::NextStep::NextLevel)
        );
        assert_eq!(
            app.apply_victory_action(VictoryAction::NextLevel),
            Some(LevelChoice::Campaign(1)),
            "NEXT LEVEL starts the following level through `start_level`"
        );
        assert!(app.victory.is_none());
        // A restart on the same storage: the record is read back and the row marked.
        let back = app_with_campaign(&storage, &[WINNABLE, LOSABLE]);
        assert!(back.menu.levels()[0].won);
        assert!(!back.menu.levels()[1].won);
        // The campaign file changed under the same index: not won any more.
        let changed = WINNABLE.replace("seed=0", "seed=1");
        let edited = app_with_campaign(&storage, &[&changed, LOSABLE]);
        assert_eq!(edited.menu.won_count(), 0);
    }

    #[test]
    fn campaign_progress_the_last_level_and_custom_levels_offer_no_next_level() {
        use crate::test_levels::{LOSABLE, WINNABLE, decided};
        let storage = MemoryStorage::default();
        let mut app = app_with_campaign(&storage, &[LOSABLE, WINNABLE]);
        play(&mut app, decided(WINNABLE));
        app.keep_saved();
        assert!(app.menu.levels()[1].won, "the last level is still recorded");
        app.show_match_victory();
        assert_eq!(app.victory.as_ref().unwrap().info.next, None);
        assert_eq!(app.apply_victory_action(VictoryAction::NextLevel), None);
        // A custom level, won: nothing recorded, no next level.
        let custom = WINNABLE.replace("name=Won", "name=Mine");
        let mut app = app_with_campaign(&MemoryStorage::default(), &[WINNABLE, LOSABLE]);
        play(&mut app, decided(&custom));
        app.keep_saved();
        assert_eq!(app.menu.won_count(), 0);
        app.show_match_victory();
        assert_eq!(app.victory.as_ref().unwrap().info.next, None);
        // The scripted `?victory` match is no campaign level either.
        let mut app = App::new(
            WindowAttributes::default(),
            Box::new(MemoryStorage::default()),
        );
        app.show_scripted_victory();
        assert_eq!(app.victory.as_ref().unwrap().info.next, None);
    }

    #[test]
    fn campaign_progress_retry_restarts_the_level_after_a_loss() {
        use crate::test_levels::{LOSABLE, WINNABLE, decided};
        let storage = MemoryStorage::default();
        let mut app = app_with_campaign(&storage, &[WINNABLE, LOSABLE]);
        play(&mut app, decided(LOSABLE));
        app.keep_saved();
        assert_eq!(app.menu.won_count(), 0, "a loss records nothing");
        assert_eq!(storage.load(crate::progress::PROGRESS_SLOT), Ok(None));
        app.show_match_victory();
        assert_eq!(
            app.victory.as_ref().unwrap().info.next,
            Some(cl_ui::NextStep::Retry)
        );
        assert_eq!(
            app.apply_victory_action(VictoryAction::NextLevel),
            None,
            "a step the screen does not offer"
        );
        app.show_match_victory();
        assert_eq!(
            app.apply_victory_action(VictoryAction::Retry),
            Some(LevelChoice::Campaign(1))
        );
        // A custom level lost is retried from its canonical string.
        let custom = LOSABLE.replace("name=Lost", "name=Mine");
        play(&mut app, decided(&custom));
        app.show_match_victory();
        let Some(LevelChoice::Custom(text)) = app.apply_victory_action(VictoryAction::Retry) else {
            panic!("a custom retry");
        };
        assert_eq!(Level::parse(&text).unwrap(), Level::parse(&custom).unwrap());
        assert!(
            start_match(&app.campaign, &LevelChoice::Custom(text)).is_ok(),
            "the retry starts"
        );
    }

    #[test]
    fn the_pixel_size_persists_across_a_restart() {
        let storage = MemoryStorage::default();
        let mut app = App::new(WindowAttributes::default(), Box::new(storage.clone()));
        assert_eq!(app.settings.pixel_scale, Settings::default().pixel_scale);
        assert!(app.change_setting(HudAction::SetPixelScale(1)));
        assert!(app.change_setting(HudAction::SetAir(false)));
        assert!(!app.change_setting(HudAction::NewContinents));
        let back = App::new(WindowAttributes::default(), Box::new(storage.clone()));
        assert_eq!(back.settings.pixel_scale, 1, "read before the first frame");
        assert!(back.settings.air, "only the pixel size is kept");
        // The progress record and the saved match share the storage without touching each other.
        let mut saved = tiny();
        saved
            .apply(cl_rules::Command::BuildField { at: TileId(1) })
            .unwrap();
        storage
            .clone()
            .store(MATCH_SLOT, &saved.recording().to_string())
            .unwrap();
        let both = App::new(WindowAttributes::default(), Box::new(storage.clone()));
        assert_eq!(both.settings.pixel_scale, 1);
        assert!(both.menu.can_continue());
    }

    #[test]
    fn a_corrupt_progress_record_starts_with_nothing_won_and_one_log_line() {
        let mut storage = MemoryStorage::default();
        storage
            .store(
                crate::progress::PROGRESS_SLOT,
                "CLP7
pixel 1
",
            )
            .unwrap();
        let (app, lines) = crate::test_log::capture(|| {
            App::new(WindowAttributes::default(), Box::new(storage.clone()))
        });
        let progress_lines: Vec<_> = lines.iter().filter(|l| l.contains("progress")).collect();
        assert_eq!(progress_lines.len(), 1, "{lines:?}");
        assert_eq!(app.menu.won_count(), 0);
        assert_eq!(app.settings.pixel_scale, Settings::default().pixel_scale);
    }

    #[test]
    fn a_won_level_of_the_shipped_campaign_is_marked_after_a_restart() {
        let campaign = Level::campaign();
        let mut progress = crate::progress::Progress::default();
        progress.win(crate::progress::LevelKey::of(3, &campaign[3].level));
        let mut storage = MemoryStorage::default();
        storage
            .store(crate::progress::PROGRESS_SLOT, &progress.to_string())
            .unwrap();
        let app = App::new(WindowAttributes::default(), Box::new(storage));
        let won: Vec<_> = app
            .menu
            .levels()
            .iter()
            .filter(|l| l.won)
            .map(|l| l.index)
            .collect();
        assert_eq!(won, [3]);
    }

    fn moved(to: u32) -> Event {
        Event::UnitMoved {
            from: TileId(0),
            to: TileId(to),
        }
    }

    #[test]
    fn r_turn_04_watch_before_any_planet_drops_the_moves() {
        let mut app = App::new(
            WindowAttributes::default(),
            Box::new(MemoryStorage::default()),
        );
        app.watch(&[moved(3)], false);
        assert!(!app.following());
    }

    #[test]
    fn r_turn_04_a_press_stops_the_follow_even_with_no_frame_before_the_release() {
        let mut app = App::new(
            WindowAttributes::default(),
            Box::new(MemoryStorage::default()),
        );
        let sphere = cl_hexsphere::HexSphere::build(4);
        app.follow
            .watch(&[moved(40)], &sphere, false, app.trackball.orientation, 0.0);
        assert!(app.following());
        let before = app.trackball.orientation;
        // A tap: pressed and released between two frames.
        app.pointer_pressed(MOUSE, (10.0, 10.0));
        app.input.release(MOUSE);
        assert!(!app.following());
        assert_eq!(app.follow.step(0.0), None);
        assert_eq!(app.trackball.orientation, before);
    }

    #[test]
    fn a_resize_during_gpu_start_up_is_not_lost() {
        // The web: no canvas layout when the window is created, the real size delivered while the
        // GPU was still starting. Taking the creation size here is what left the surface at 1x1.
        assert_eq!(startup_size((0, 0), (1350, 1270)), (1350, 1270));
        // Any platform: a resize that landed mid-start-up wins over the size at creation.
        assert_eq!(startup_size((1280, 720), (1000, 700)), (1000, 700));
        // A window that still reports nothing keeps what it was created at rather than collapsing.
        assert_eq!(startup_size((1280, 720), (0, 0)), (1280, 720));
        assert_eq!(startup_size((1280, 720), (1000, 0)), (1280, 720));
    }

    #[test]
    fn a_short_single_press_is_a_tap() {
        let mut input = Input::default();
        input.press(MOUSE, (10.0, 10.0), 3.3);
        input.moved_to(MOUSE, (12.0, 13.0));
        assert_eq!(input.release(MOUSE), Some((12.0, 13.0)), "5 px of travel");
        assert!(!input.dragging);

        input.press(MOUSE, (10.0, 10.0), 3.3);
        input.moved_to(MOUSE, (13.0, 13.0));
        assert_eq!(input.release(MOUSE), None, "6 px of travel is a drag");

        // A pinch is no tap: the first finger up leaves another down, and the travel the pinch
        // took counts against the last one, as the prototype's `moved` does.
        input.press(1, (0.0, 0.0), 3.3);
        input.press(2, (50.0, 0.0), 3.3);
        input.moved_to(2, (90.0, 0.0));
        assert_eq!(input.release(2), None, "another finger is still down");
        assert_eq!(input.release(1), None, "the pinch travelled 40 px");
        // A release of a pointer that never went down, as when egui took the press.
        assert_eq!(input.release(MOUSE), None);
    }

    #[test]
    fn a_tap_on_the_planet_behind_a_menu_edits_nothing() {
        let mut app = App::new(
            WindowAttributes::default(),
            Box::new(MemoryStorage::default()),
        );
        assert!(
            app.menu.screen().is_menu(),
            "the app opens on the main menu"
        );
        app.queue_tap(Some((1.0, 1.0)));
        assert!(app.taps.is_empty());
        app.menu.started();
        app.queue_tap(Some((1.0, 1.0)));
        assert_eq!(app.taps.len(), 1, "in a match the tap is queued");
        app.menu.back();
        app.queue_tap(Some((2.0, 2.0)));
        assert_eq!(app.taps.len(), 1, "the paused menu takes no taps either");
    }

    #[test]
    fn r_stat_01_the_victory_screen_opens_when_the_match_is_decided() {
        let mut app = App::new(
            WindowAttributes::default(),
            Box::new(MemoryStorage::default()),
        );
        let shown = |app: &App| app.victory.as_ref().map(|f| f.info.clone());
        assert_eq!(shown(&app), None, "no match has ended");
        let level = Level::parse(crate::victory::SCRIPTED_LEVEL).unwrap();
        let mut session = Session::start(level).unwrap();
        // An ordinary turn leaves the screen closed.
        let events = session.apply(cl_rules::Command::EndTurn).unwrap();
        app.observe(&session, &events);
        assert_eq!(shown(&app), None);
        // The deciding `EndTurn` opens it on the final state, with the match's recording.
        let (won, events) = crate::victory::scripted_victory();
        app.observe(&won, &events);
        assert_eq!(shown(&app), crate::victory::victory_info(won.state()));
        assert!(shown(&app).is_some());
        assert_eq!(app.victory.as_ref().unwrap().recording, won.recording());
        assert_eq!(
            app.menu.screen(),
            Screen::Game,
            "the screen shows over the match, not behind a menu"
        );
        // A new match leaves the screen for the main menu, where the ended match cannot be
        // continued.
        assert_eq!(app.apply_victory_action(VictoryAction::NewMatch), None);
        assert_eq!(shown(&app), None);
        assert!(!app.hud.debug, "a new match opens no panel");
        assert_eq!(app.menu.screen(), Screen::MainMenu);
        assert!(!app.menu.can_continue());
        assert!(app.game.is_none());
        app.show_scripted_victory();
        assert_eq!(shown(&app), crate::victory::victory_info(won.state()));
    }

    #[test]
    fn r_stat_01_a_won_match_keeps_its_victory_screen_until_new_match() {
        // Red alone owns a capital, so the human's first `EndTurn` decides the match (R-VIC-01).
        let level =
            Level::parse("CL1;n=2;seed=0;players=2;human=R;ai=Y:h0,i0;tiles=0-6L,0-3N,0CR,1-3ER")
                .unwrap();
        let mut app = App::new(
            WindowAttributes::default(),
            Box::new(MemoryStorage::default()),
        );
        // As `App::install` does for a level the menu started.
        app.game = Some(Game::start(level).unwrap());
        app.menu.started();
        app.show_match_victory();
        assert!(app.victory.is_none(), "the match runs");
        let game = app.game.as_mut().unwrap();
        game.act(GameAction::EndTurn).unwrap();
        let (info, recording) = (
            crate::victory::victory_info(game.session().state()),
            game.session().recording(),
        );
        assert!(info.is_some());
        app.show_match_victory();
        let finished = app
            .victory
            .as_ref()
            .expect("the next frame shows the screen");
        assert_eq!(Some(&finished.info), info.as_ref());
        assert_eq!(finished.recording, recording);
        // REPLAY opens the viewer over the match; closing it brings the screen back.
        assert_eq!(app.apply_victory_action(VictoryAction::Replay), None);
        app.show_match_victory();
        assert!(app.victory.is_none(), "the replay is on screen");
        app.hud.replay.open = false;
        app.show_match_victory();
        assert!(app.victory.is_some(), "back on the finished match");
        // A menu over the finished match hides the screen; CONTINUE brings it back.
        app.victory = None;
        app.menu.back();
        assert!(app.menu.screen().is_menu());
        app.show_match_victory();
        assert!(app.victory.is_none(), "the menu is in front");
        app.menu.started();
        app.show_match_victory();
        assert!(app.victory.is_some());
        // NEW MATCH leaves the match for the main menu.
        assert_eq!(app.apply_victory_action(VictoryAction::NewMatch), None);
        app.show_match_victory();
        assert!(app.game.is_none() && app.victory.is_none());
        assert_eq!(app.menu.screen(), Screen::MainMenu);
    }

    #[test]
    fn r_stat_02_replay_on_the_victory_screen_opens_the_viewer_on_the_match() {
        let mut app = App::new(
            WindowAttributes::default(),
            Box::new(MemoryStorage::default()),
        );
        app.show_scripted_victory();
        let (won, _) = crate::victory::scripted_victory();
        assert_eq!(app.apply_victory_action(VictoryAction::Replay), None);
        assert!(app.victory.is_none(), "the viewer replaces the screen");
        assert!(app.hud.replay_open(), "the viewer window is on screen");
        let replay = app.viewer.replay().expect("the match is loaded");
        assert_eq!(replay.recording(), &won.recording());
        assert_eq!(replay.len(), won.recording().commands.len());
        assert_eq!(
            replay.position(),
            0,
            "the viewer starts at the first command"
        );
        assert_eq!(
            app.menu.screen(),
            Screen::Game,
            "the viewer is drawn in play"
        );
        // Without a screen on show, a stray action does nothing.
        assert_eq!(app.apply_victory_action(VictoryAction::Replay), None);
        assert_eq!(app.viewer.replay().unwrap().position(), 0);
    }

    #[test]
    fn a_tap_after_hud_input_waits_for_the_hud() {
        let mut app = App::new(
            WindowAttributes::default(),
            Box::new(MemoryStorage::default()),
        );
        // Taps reach the planet only with the menus closed.
        app.menu.started();
        app.queue_tap(Some((1.0, 1.0)));
        app.queue_tap(None);
        // A click the HUD took, then a tap: the tap must see what the click changed.
        app.hud_input = true;
        app.queue_tap(Some((2.0, 2.0)));
        assert_eq!(
            app.take_taps(false),
            [Tap {
                at: (1.0, 1.0),
                after_hud: false
            }]
        );
        assert_eq!(
            app.take_taps(true),
            [Tap {
                at: (2.0, 2.0),
                after_hud: true
            }]
        );
        assert!(app.taps.is_empty());
    }

    #[test]
    fn the_match_keys_map_to_the_game_buttons() {
        let none = ModifiersState::empty();
        let ch = |c: &str| Key::Character(c.into());
        let act = Some;
        // Escape opens the menu; it is not the match's.
        assert_eq!(key_action(&Key::Named(NamedKey::Escape), none), None);
        assert_eq!(
            key_action(&Key::Named(NamedKey::Enter), none),
            act(GameAction::EndTurn)
        );
        assert_eq!(
            key_action(&Key::Named(NamedKey::Backspace), none),
            act(GameAction::Undo)
        );
        assert_eq!(
            key_action(&ch("z"), ModifiersState::CONTROL),
            act(GameAction::Undo)
        );
        assert_eq!(
            key_action(&ch("Z"), ModifiersState::SUPER),
            act(GameAction::Undo)
        );
        for (c, action) in [
            ("r", GameAction::Recruit),
            ("F", GameAction::BuildField),
            ("t", GameAction::BuildTown),
            ("u", GameAction::Upgrade),
        ] {
            assert_eq!(key_action(&ch(c), none), act(action), "{c}");
            // A browser or system shortcut is not the match's.
            assert_eq!(
                key_action(&ch(c), ModifiersState::CONTROL),
                None,
                "ctrl {c}"
            );
        }
        assert_eq!(key_action(&ch("z"), none), None);
        assert_eq!(key_action(&ch("z"), ModifiersState::ALT), None);
        assert_eq!(
            key_action(&Key::Named(NamedKey::Enter), ModifiersState::CONTROL),
            None
        );
        assert_eq!(key_action(&Key::Named(NamedKey::Tab), none), None);
    }

    #[test]
    fn every_other_size_is_warmed_smallest_first() {
        let mut q = warm_queue(8);
        assert_eq!(q.len(), 10);
        assert!(!q.contains(&8));
        let order: Vec<u8> = std::iter::from_fn(|| q.pop()).collect();
        assert_eq!(order, [2, 3, 4, 5, 6, 7, 9, 10, 11, 12]);
    }

    #[test]
    fn rerolls_replay_and_stay_in_the_prototypes_range() {
        let seed = f64::from(default_seed(START_FREQUENCY));
        let mut a = Mulberry32::new(seed);
        let mut b = Mulberry32::new(seed);
        let first: Vec<u32> = (0..64).map(|_| reroll_seed(&mut a)).collect();
        let second: Vec<u32> = (0..64).map(|_| reroll_seed(&mut b)).collect();
        assert_eq!(first, second);
        assert!(first.iter().all(|&s| f64::from(s) < REROLL_RANGE));
        assert!(first.windows(2).any(|w| w[0] != w[1]), "{first:?}");
    }

    #[test]
    fn the_clear_is_the_rim_of_the_sky() {
        let rim = cl_model::hex_rgb(cl_scenery::SKY_RIM);
        assert_eq!(CLEAR, rim.map(|c| f64::from(c) / 255.0));
    }
}
