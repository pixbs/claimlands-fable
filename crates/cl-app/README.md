# cl-app

## Purpose
The application shell that every platform boots into: a winit event loop, the `cl-render` GPU
context, the egui layer, the planet scene, camera, input and animation clocks. It is a
library with three entry points (`start` for the web, `android_main`, `claimlands_main` for iOS) and
no desktop binary. Local runs use the web build.

## Public API
| Item | Role | Status |
|---|---|---|
| `App` (`winit::application::ApplicationHandler`) | Window, GPU init (async on the web), resize, redraw, input, egui events | ported |
| `Planet` | The ported builders assembled once and drawn every frame, the cloud decks and the territory outline included; `Planet::update` re-uploads only what a change rebuilt | ported |
| Units and availability stars: `World::units`, `World::stars` (`cl_scenery::StarPlaces`), `Planet::set_stars`, `StarPose`, `Camera::orientation`, `Trackball::rotation_to_planet` | The unit figures in the decided look (`UnitLook::default()`: pawn A, the four faction tints), and one star over each unit that can act and each capital that can build (R-UI-01, R-UI-02), turned for the camera every frame | ported |
| `World`, `Rebuilt` | The CPU side of the planet: snapshot, frames, atlas, terrain (tinted where claimed), cover, the capital castles, the territory outline, the units and the star placement. `World::update` runs only the planned builders and reports which parts it replaced | ported |
| `Dirty`, `Build` | Tiles whose level, cover or owner changed, and whether the units or the availability flags did, from rule `Event`s, direct calls (sculpting has no event) or `Dirty::between` two snapshots (undo); `Dirty::plan` lists the prototype's routines for them | ported |
| `game::Game`, `game::command`, `game::derive` | One match: the `cl_session::Session`, the selected tile and the game HUD's `GameView`, whose buttons are on exactly when their command is in `cl_rules::legal_commands` (undo: `Session::can_undo`) and whose prices are `cl_rules::price`. `command` maps a `GameAction` to that same command; `Game::act` refuses a button that is off; `Game::advance` lets the computer play one turn. `App::start_level` hands each started session to `Game::new` | new |
| `Game::tap`, `Game::reach`, `game::Played` | The planet's half of the input: a tap selects a tile, and with it the range of the human's unit standing there (the destinations of its legal `MoveUnit`s); a tap on the range moves the unit and the selection follows it; a tap on the selected tile or on space deselects. Undoing a move puts the selection back on the unit | new |
| `edits` | The debug panel's edits as snapshot changes (`tap` per `ClickMode`, `clear_territory`, `clear_cover`); the app applies them through `Dirty::between` and `Planet::update` | ported |
| `Shared`, `Layers` | The strips and the sky every world shares, built once; the `Air` / `Clouds` / `Edges` switches | ported |
| World cache and prewarm | `rebuild(n)`, `warmWorlds`, `regenTerrain`: every size kept once built, the rest built one a frame in the background | ported |
| `Backdrop` | The space pass: vignette and stars, rebuilt when the target size changes, drawn before the depth clear | ported |
| `Camera`, `Trackball` | fov 38°, distance 1.35–6 from 3.3; trackball spin, flick inertia, wheel and pinch | ported |
| `start()` (wasm) | Installs panic and log hooks, appends the canvas, spawns the event loop with `WebStorage` | ported |
| `android_main` | `GameActivity` entry via `android-activity`; saves in the internal data path | compiled by `mobile.yml` |
| `claimlands_main` | iOS entry called from the Xcode project's `main.m`; saves in `Library/Application Support` | compiled by `mobile.yml` |
| `App::new(attributes, storage)` | The app on a platform's `save::Storage`: a saved match found there is offered as CONTINUE, the won campaign levels are marked in the list, and the kept pixel size is the one the GPU starts at | done |
| `save::Storage`, `StorageError`, `MATCH_SLOT` | The storage seam: `load`, `store` and `clear` of one named text slot | done |
| `save::SharedStorage` | One storage behind several owners (the autosave and the progress record), each writing through its own clone | new |
| `progress::{ProgressStore, Progress, LevelKey, PROGRESS_SLOT, PROGRESS_VERSION}`, `progress::{level_hash, campaign_index, human_won}` | Campaign progress and the pixel size in the `progress` slot, as the versioned `CLP1` text (`docs/design/menus.md`, *Campaign progress*): `ProgressStore::load` at start-up (an unreadable, corrupt or unknown-version record counts as nothing won, with one log line), `track` whenever the match may have changed, which records a campaign level a human won (keyed by its index and the FNV-1a hash of its canonical string) and returns its index, `set_pixel_scale` on change; a refused write is logged once until a write succeeds | new |
| `save::{WebStorage, FileStorage, MemoryStorage}` | `localStorage` with its errors returned, never thrown (wasm); one file per slot with atomic writes (native); slots in memory shared between clones (tests, and a platform with no data directory) | done |
| `save::Autosave`, `save::resume` | The match in play kept in `MATCH_SLOT` as its `CLR1` recording: `restore` at start-up (discarding with a logged reason a save that does not parse, replay, or is decided), `begin` for a new or resumed match, `track` whenever the session may have changed, which writes only when `Session::revision` moved and clears the slot on victory; a refused write empties the slot (no older save comes back as the match) and is logged once until a write succeeds | done |
| Tap picking and the hover ring | prototype section 6 through `cl_scenery::pick`; `setRing` as `Planet::set_hover`, a teal line strip around the hovered tile | ported |
| `Clocks`, `Stepper`, `Surf`, `Drift`, `Tick` | section 8: surf every 140 ms, star flicker every 110 ms, cloud drift in whole texels, reduced motion; and the availability stars' `StarClock` (`Tick::spin`) | ported |
| `Pacer`, `Transition`, `Frame` | the pause while backgrounded or hidden: suspend, resume and occlusion; the clocks advance only on drawn frames, and `Frame::shown_ms` is the frame time with the pauses taken out, for the camera follow | done |
| Reduced motion per platform (`platform::ReducedMotion`) | `prefers-reduced-motion` on the web, *Remove animations* on Android, *Reduce Motion* on iOS | done |
| Cloud decks: one shell, one material per deck; `Planet::set_camera_distance` opens the see-through hole | section 5 (`buildClouds`), the see-through half of `stepSky` | ported |
| `App::observe(&session, &events)` | Takes a command's events; the one that decides the match (R-VIC-01/02) opens the victory screen on the session's statistics and keeps its recording for `REPLAY`, which loads it into the replay viewer. `App::show_scripted_victory` does it for the web build's `?victory` | new |
| `victory` | `victory_info(&GameState)`, the screen's pure view model (every `Stats` field destructured, so a new one fails to compile until shown); `next_step(campaign, &session)`, the NEXT LEVEL or RETRY the screen offers and the `LevelChoice` it starts through `App::start_level`; `decides(&events)`; `scripted_victory()`, a real R-VIC-01 win on `SCRIPTED_LEVEL`; `asks_for_scripted_victory(query)` | new |
| `Halo`, `placement` | `makeGlow`'s quad and its per-frame parking | ported |
| `Planet::set_surf_frame`, `Planet::set_sky_offset`, `Backdrop::flicker` | where the clocks land in the scene | ported |
| `Viewer` | Replay viewer glue (opened from the debug panels' `REPLAY` toggle): `ReplayAction`s to `cl_session::Replay`, the `ReplayInfo` readout, autoplay on the frame clock, and each move of the replay handed to the scene once; `Viewer::take_played` gives the events of a change autoplay played. A loaded or pasted text goes into the panel's buffer with its command count when it parses and its turn count (`Replay::turns`) when it replays, for the summary of a recording too long to edit (#146) | done |
| Replay scene update | A move of the replay goes through `Dirty::between` and `Planet::update` on the world built for its size, so a step either way rebuilds only what it touched; what autoplay plays is animated (`Planet::animate`), every control jumps; a recording on another seed replaces that size's world and is shown, as "New continents" does | done |
| `sample::recording()` | The SAMPLE match: Red and Yellow building, recruiting and walking a unit out each turn on the opening planet, scripted while the AI tiers are passive | done |
| Replay clipboard | Web: egui's copies go to `navigator.clipboard.writeText` and PASTE reads `readText`, both answering through a slot polled each frame. Android and iOS: egui-winit's in-app clipboard, the only one it has there | done |
| `Follow`, `App::watch`, `App::following`, `follow::{focus, stops, aim, glide_ms, fit, Rot, Arc, Window}` | R-TURN-04: the camera follows another faction's moves to the sub-camera point; `Follow::watch` returns, per event, the `Window` in which the camera shows it | ported |
| Match animation | Every command played in a match and every computer turn reaches the scene through `Planet::animate`: the world moves to the session's snapshot at once and the units the events touched are animated on the way there, in step with the camera follow; an undo jumps | new |
| `motion::{Motion, Player, Frame, Shown, Spot, stand}`, `Planet::animate`, `Planet::set_motion`, `Planet::finish_motion`, `Planet::animating` | Units in motion (`docs/design/visuals.md`, *Units in motion*): a timeline planned from rule events (walk along `cl_rules::move_path`, recruit drop, upgrade hop, death sink, a taken unit going down under its taker), posed every frame into one reused mesh beside the static units, which leave the actors' tiles out; stars ride with their unit | new |
| `World::rings`, `Planet::set_marks` | The selection ring and the range preview, one line list each | game |
| `camera::planet_ray` | The tap's ray: from the camera's eye through the tapped point, carried into the planet's frame by the inverse of its orientation | ported |
| Menu wiring | `cl_ui::Menu` drawn every frame, the HUD and the replay window only on `Screen::Game`; `App::start_level`, the one way a match starts, parses and starts a `LevelChoice` through `cl-level`/`cl-session` (`start.rs`), and the session's world replaces the cached world of its size; a replay on screen is closed first. While a menu is open the replay viewer counts as closed | done |
| Paste shortcut | On the web Ctrl/Cmd+V reads the system clipboard through `platform::read_clipboard` and reaches egui as a paste (`clipboard.rs`); the menu's PASTE uses the same read | done |

## Playing a match
A match starts from the menu (`App::start_level`).
Every human input goes through `Game`, and only two methods of it change the match: `Game::tap`
for the planet and `Game::act(GameAction)` for the game buttons and the keys. Both apply a command
only when it is in `cl_rules::legal_commands`. In the app, `App::act` holds button and key presses
while the camera follows an opponent (`App::following`) and while the match is paused (a menu,
the replay viewer or its world on screen), then brings the planet up to date and tells the camera.

| Input | Effect |
|---|---|
| tap a tile | select it; on a unit of the human's with a move left, select the unit and ring its range |
| tap a ringed tile | `MoveUnit` there; the selection follows the unit |
| tap the selected tile, tap space | deselect |
| `Escape` | the main menu, which pauses the match (#134) |
| `R`, `F`, `T`, `U`, or the game buttons | `RecruitPawn`, `BuildField`, `BuildTown`, `Upgrade` on the selected tile |
| `Backspace`, `Ctrl`/`Cmd`+`Z` | undo the last command of the turn (R-TURN-03) |
| `Enter` | end the turn; the opponents then play one turn a frame, each once the camera has followed the one before, and the human is up again |

## Invariants
- The frame is drawn only on `RedrawRequested`; nothing blocks the event loop on the web.
- Physical → logical → target size follows `cl_render::target_size` with `setPixelRatio(1)` semantics:
  one CSS pixel is one logical pixel before the pixel scale.
- Platform code is confined to `platform.rs`, and the only clock in the game is `time::now_ms`:
  `performance.now()` on the web, where `std::time::Instant` panics.
- Dragging spins the planet, never the camera, which stays on `+z` looking at the origin. That is
  what makes the gesture read as a trackball, and it keeps the lights fixed in world space.
- The app holds at most one `Session`. Starting a level replaces it, and the level's world
  replaces the cached world of its size and goes on screen. A saved match restored at start-up
  waits beside it until CONTINUE puts it on screen; the title screen shows the default world either
  way.
- The session in play is saved after every frame and when the app is paused or suspended, by
  `Autosave::track`, which writes only when the session's revision moved: any code that applies a
  command, undoes or plays an AI turn on the session of `App::game` is saved without calling the autosave
  itself. A replay on screen is never saved. Menu actions, like HUD actions, are
  applied after the frame is submitted. While a menu is open the planet behind it still spins and
  zooms, but a tap on it edits nothing.
- Edits, taps and HUD actions are applied inside a redraw, where the GPU is at hand, so a frame
  never shows a world half rebuilt. The slider's size change therefore lands at most once a frame,
  as the prototype's `requestAnimationFrame` throttle has it. A tap that follows a click on the HUD
  is applied after that frame's HUD actions, so `Claim` then a tile claims the tile.
- Whether a press or release belongs to the HUD or the planet is hit-tested at the event's own
  position against the HUD's last layout (`cl_ui::covers`, the layout egui hit-tests the click
  against too), not taken from egui-winit, whose answer uses egui's pointer from the last pass: a
  touch on a button has no hover before it and would otherwise also tap the tile under the button.
  The pointer stays egui's while it held it at the last pass (a slider drag, a button held down)
  only until a release arrives, and the cursor is followed through every move, so a release, a move
  and a tap on the planet that all come before the next frame still tap the planet.
- Every press and release reaches egui, in order, whatever the app does with it, so a click whose
  press and release land in the same frame activates its button: on the menu, with or without a
  match, on the game HUD and on the victory screen. The frame's UI runs in `App::ui_pass`, which
  collects what each egui pass asks for: egui runs a frame twice when a pass lays out something it
  must measure first, and only the first pass sees the input, so the second must not wipe out its
  click.
- In a match a tap selects a tile (or moves the selected unit) and never paints it, the selected
  tile and its unit's range are ringed, and the debug panel's world tools are off (and ignored if
  they arrive): the planet of the match's size is the match's world, brought up to date after every
  command, undo and computer turn through `Dirty::between`. The computer plays one whole turn a
  frame. While a menu is open, or the replay viewer (or its world still on screen), the match is
  inert: no tap, key or button reaches it, the computer does not play, no ring is drawn and the
  game HUD is hidden; CONTINUE, or closing the viewer, puts the match back.
- A finished match keeps its victory screen up whenever it is on screen: the screen opens on the
  frame after the deciding command, the human's or the computer's, and comes back when the replay
  its `REPLAY` opened is closed or the match is continued from the menu. `NEW MATCH` leaves the
  match for the main menu, without CONTINUE; `NEXT LEVEL` and `RETRY` start their level through
  `App::start_level`, like a pick from the list.
- A campaign level a human wins is recorded in the same step that saves the match (every frame,
  and on pause or suspend), before the autosave clears the decided match, and marked in the
  campaign list at once. The pixel size is written whenever it changes.
- The background prewarm builds one size a frame only while no pointer is held, as the
  prototype's `requestIdleCallback` does; a build at the largest sizes takes a few hundred
  milliseconds.
- "New continents" draws its seeds from a `Mulberry32` stream seeded with the opening world's seed
  rather than from `Math.random()`, so the rerolls of a session replay.
- The replay advances on the paced clock (`Frame::shown_ms`, which stands still while the app is
  paused), truncated to whole microseconds each frame;
  `Replay::tick` takes differences of that one clock, so the truncation never accumulates and
  autoplay keeps its rate at any frame rate.
- The scene follows the replay only while the viewer is open, and only when the replay moves. While
  a replay is on screen, click-mode edits, "New continents" and the clear buttons do nothing: the
  live world is not touched. Closing the viewer (or the debug panels it rides with) pauses autoplay
  and puts back every world the replay drew on and the size that was on show; opening it again
  shows the replay where it was left.
- PASTE refuses a clipboard over `MAX_PASTE_BYTES` before it reaches the text box. The limit is
  derived from `cl_session::MAX_COMMANDS` (#140): every recording the game writes fits, even with
  `\r\n` line ends (tested at exactly the cap with the longest command lines).
- The redraw loop is continuous, as the prototype's `requestAnimationFrame` is: the clocks step and
  a flick decays with time.
- The animation clocks (`clocks.rs`) never read the time: the redraw hands them the frame's
  `now_ms`, once per frame, so their output is a function of the frame times alone. Stepped clocks
  fire on the first frame strictly past their period and count the next period from that frame,
  as the prototype's do. Reduced motion holds drift, flicker, surf and the
  availability stars' turn still; the stars keep the angle they had.
- The reduce-motion switch is the system's: `prefers-reduced-motion: reduce` on the web, read every
  frame from a `MediaQueryList` the browser keeps current; on Android an animator duration scale of
  0 (*Remove animations*), read through JNI; on iOS `UIAccessibilityIsReduceMotionEnabled()`. Android
  and iOS read it again whenever the app resumes or gains focus, which every way of flipping the
  switch causes. Where it cannot be read the game animates. Flipped on mid-game, it holds the surf,
  the stars and the sky where they are rather than snapping them to their start-up stills.
- While the app is suspended (Android's window destroyed, iOS resigning active, the web's
  back-forward cache) or occluded (a hidden tab via `document.visibilitychange`, a canvas scrolled
  away, iOS in the background), the redraw draws nothing and asks for no other frame, so the loop
  and all GPU work stop. Coming back asks for one redraw; the clocks are not re-timed, and the stall
  cap moves the sky on by at most 0.1 s while the surf and stars step once. The camera follow is
  timed on the shown clock instead, which stands still while paused, so a glide resumes where it
  stood; it also takes the reduce-motion switch for every stop queued after it changes. A page
  restored from the back-forward cache asks `document.hidden` whether it is visible: winit drops
  the `visibilitychange` that arrives while it still counts the page as suspended.
- A frame whose swapchain image is not ready (a timeout, the first frame on a new surface) is
  skipped and the next one asked for; without any surface the loop waits for the next resume.
- Android releases the GPU surface on suspend and attaches a new one to the window on resume,
  keeping the device, the format and everything uploaded; iOS and the web keep their surface.
- The cloud decks share one uploaded shell; their scale rides the model matrix, which the shader
  already takes to be a rotation and a uniform scale. They draw last, being the outermost shells,
  and the depth buffer is what separates them — the order only settles ties between decks.
- The see-through hole tracks the camera's distance, not a clock, so it is set every frame beside
  the model rather than on the animation clocks. The camera stays on `+z`, so the opening always
  faces the viewer and only its width and depth change.
- An update reaches the same state as a rebuild from scratch. The plan is the prototype's
  (hex-planet.html 2617–2700), merged over a batch:

  | Change | Routines, in order |
  |---|---|
  | owner | `paintTile` on the tile, `rebuildBorder` |
  | cover | `ground.repaint` of the tile and its ring, `refreshCover`, `rebuildBorder` |
  | level | `computeTileFrames`, `ground.refresh` around the tile, `buildMesh`, `paintTile` on every owned tile, `refreshCover`, `rebuildBorder` |

  The castles, which the prototype does not have, follow `cl_scenery::capital_refresh` of the
  snapshot before and after: a capital appearing, vanishing or changing level rebuilds them, an
  owner change only recolours the banners in place.

  Units and the availability stars, which the prototype does not have either, run last:

  | Change | Rebuilt |
  |---|---|
  | level, cover or owner; `UnitCreated`, `UnitUpgraded`, `UnitMoved`, `UnitDied` | `build_units`, then `StarPlaces::place` |
  | `TurnStarted`, `TreasuryChanged` (who can act, which capital can afford something) | `StarPlaces::place` |

  The stars are placed after the castles, whose pole tops the capital stars clear, and again
  whenever the castles are rebuilt. Like the castles, they also follow the snapshot itself: a
  treasury change can flip `can_build` or `can_act` on tiles no event names, so any tile whose
  unit, cover or availability flag differs places them again whatever the plan says. `Dirty::between` tells a unit that came, went, moved, changed
  rank or changed hands (units and stars) from a change of `can_act` or `can_build` alone (stars).
  Hungry towns and victory dirty nothing here. The atmosphere and the cloud decks sit at fixed
  heights and are never rebuilt.
- The units and the stars are drawn like the castles: flat vertex colour through the
  back-face-culled Lambert material, in the same pass, depth test and model matrix, right after the
  cover, so the planet's limb, the clouds and the see-through hole cover them exactly as they cover
  a castle. The star mesh is posed every frame for the camera's orientation in the planet's frame
  (`Trackball::rotation_to_planet` of `Camera::orientation`) and the star clock: posed into one
  CPU mesh that keeps its allocations and rewritten into the uploaded buffer in place
  (`Renderer::rewrite_mesh`), and skipped when neither the mount nor the clock moved. Only a new
  placement uploads a new buffer.
- The camera follow (`follow.rs`) is a pure function of the events, the board and the orientation
  it starts from, planned in `f64` with `cl_noise::js` and `libm`. It turns the planet like a drag
  does and owns the orientation only while it plays: the human's own moves never feed it, a press
  on the planet interrupts it, and its last frame lands exactly on the last stop. Its total time
  per faction's turn is bounded by `TURN_BUDGET_MS`. It plans on the board of the planet on screen.
  The match drives it through `App::play_game`, which also animates the units: every order and
  every opponent turn hands it their events, and the human's next turn is held while
  `App::following` is true, so a turn that ends mid-glide does not hand the planet over mid-glide.
- Every human command goes through `Game::tap` or `Game::act`, which apply a command only when it
  is in `cl_rules::legal_commands` for the state at hand; the range preview is exactly the selected
  unit's legal `MoveUnit` destinations. An input that plays nothing changes nothing.
- An opponent's turn is played only while the camera is not following, and the human's orders are
  held while it is, so a turn never starts mid-glide. A press on the planet still stops the follow
  at once (R-TURN-04), so a tap is never held.
- Units in motion (`motion.rs`) are presentation only. The snapshot, the cover, the territory and
  the stars move to the new state the moment a change is shown; a `Motion` only redraws the figures
  of the units its events touched, from where they stood, while the static unit mesh
  (`cl_scenery::build_units_except`) leaves their resting tiles out. The plan is a pure function of
  the snapshot before, the snapshot after, the board, the events and the follow's windows; the
  timeline starts on the first frame that poses it, on the shown clock, and never reaches the game
  state. Any other change of the world (an edit, an undo, a replay seek, closing the replay, a new
  world, a size switch) shows the end at once; so does a new animated change, which finishes the
  running one first, and reduced motion, at once or the moment it is switched on. A turn the camera follows plays each act
  inside the window the camera shows its tile in, so the turn's animation ends with the follow's
  budget. Posing allocates nothing once the meshes have grown: the actor mesh is rewritten in place
  while its vertex count holds and uploaded anew only when a figure appears, goes or changes rank;
  the star mesh likewise when a star is left out or comes back.
- A frame is two passes into one target: the backdrop clears the colour and writes no depth, then
  the depth clear starts the planet, so nothing behind the planet can ever occlude it.
- The halo belongs to the planet's pass rather than to the backdrop's: the trackball never reaches
  it, so the world spins underneath a halo that stays put, but it is drawn after the depth clear
  like the rest of the scene. It is parked behind the planet and scaled by the ratio of the camera's
  two distances, which keeps it the same multiple of the atmosphere at every zoom.

## Testing
`start.rs` is unit tested: every campaign level starts a session on its own world, an index past
the campaign is refused, a valid pasted string starts, and an invalid one yields the `LevelError`
message without the session's prefix. The paste shortcut is unit tested for Ctrl, Cmd, the Paste
key, a non-Latin layout and the combinations that must not paste.
The replay glue (`viewer.rs`) is unit tested without a GPU: loading and its errors, every control,
autoplay on frame times, that each move is handed to the scene once, that autoplay hands the scene
the rules' own events and every control jumps, the clipboard round trip through the paste slot, and
the summary each load leaves in the panel, and the size refusal on every load (PASTE, LOAD, a keyboard paste). The sample match is tested to replay and to build,
recruit and move for both sides. `tests/replay_text.rs` pastes the longest recording at the cap
through the viewer, with PASTE and with the keyboard into the box, and times the replay panel's
frames against a 4 ms budget, and re-measures the
editable box at its limit; it runs only in release
(`cargo test --release -p cl-app --test replay_text -- --nocapture`).
The animation timeline (`motion.rs`) is unit tested on real rule events without a GPU: a move walks
the rules' path tile by tile and never between tiles off it, every height is whole pixels and never
below the floor of the tile under the figure, the posed mesh equals `build_units` of the snapshot
before at the start and after at the end and is the same figure moved a whole number of pixels
mid-step, a taken unit stands until the taker arrives and then sinks (in a batch of several
commands, the taker waits for its victim to arrive first), the recruit drop and the
upgrade hop with its change of rank at the top, a move and a starvation chained, followed acts
inside their windows and shrunk to fit (`r_turn_04_*`), a path the territory does not allow jumping
instead of cutting across, stars riding with their unit and hidden before a recruit drops in, a new
command finishing the running animation, reduced motion, and that the same events give the same
motion.

The autosave is unit tested in `save.rs`: the storage contract on `MemoryStorage` and on a
`FileStorage` in a temporary directory (empty slots, overwrites, clears, refused slot names), a
write interrupted before its rename and one that cannot create its temporary file (both keep the
previous save), a file that is not UTF-8, a write after each change and only then, a decided match
clearing the slot, a refused write (a full storage) dropping the older save while the match plays
on, corrupt and truncated saves discarded, and a storage that refuses everything. `app.rs` tests
that a save is offered as CONTINUE without being put on screen, that a corrupt one is discarded,
that the scripted victory panel does not resume one, and that a replay on screen holds the writes
back. `tests/autosave.rs` is the property test: random matches on every campaign level, saved and
restored after every command, undo and end of turn, give the same state, recording, players, turn
and snapshot, and keep playing the same. The web storage runs in headless Chromium
(`docs/testing.md`, "Browser checks").
Campaign progress is unit tested in `progress.rs`: the FNV-1a test vectors, the record's round trip
and every way it can be refused (another format or version, unknown entries, signs, out-of-range
and malformed numbers, a repeated pixel size), parsing noise without a panic, property tests that any record round-trips and any text parses or
is refused without a panic, a campaign match resumed from its save and won later counting, every
shipped level reading back as itself after a save, a win surviving a
restart on `MemoryStorage` and on files, a changed level under the same index not counting, losses,
custom levels and running matches recording nothing, and a failing storage for each failure path —
a corrupt or unknown-version record, an unreadable slot and a refused write — each logging exactly
one line (read through the test logger in `test_log.rs`). `app.rs` tests that a win marks the row
and offers NEXT LEVEL for the following level, that the last level and custom levels offer none,
that a loss offers RETRY of the same level (a custom one by its string), that the pixel size and a
saved match share the storage and survive a restart, and that a shipped campaign level's mark comes
back after one.
The camera follow is unit tested (`r_turn_04_*`): which events are followed and which are not, that
`aim` lands every tile of a sphere on the sub-camera point along the shortest arc, the antipodal
and zero-length cases, that a glide stays on one great circle, the pause, reduced motion, the turn
budget for one batch, for one command at a time and per faction, queueing mid-glide, interruption,
late frames and a backwards clock, and that the same events give the same path.
The clocks are unit tested by replaying frame times: the surf and flicker cadence at 60 and 120 Hz,
the strict gate, the first-frame step, the drift rate, whole-texel offsets, the stall cap, the wrap,
and reduced motion. The pacer is unit tested with a fake clock through every lifecycle transition
(suspend, resume, occlusion, both at once, repeats), that nothing advances while paused, that coming
back moves the sky by at most the cap and steps once, and reduced motion switched on and off
mid-game; the platform reads of the switch are reviewed on device. The camera and trackball are
unit tested: the zoom range and its wheel and pinch ratios, the basis `spinBy` reads out of the camera, that the planet stays inside the depth
range across the whole zoom range, and that a flick decays to a stop without the orientation
drifting off unit length, and that a rotation brought into the planet's frame turns back with the
planet. The star clock is tested to turn with frame time, wrap each period, ignore a clock that
stood still, and hold under reduced motion. `Dirty` is unit tested per `Event` variant and per
batch, and `Dirty::between` on unit and availability changes. `World` is
tested against `World::build` of the same snapshot: each cover kind, sinking and raising a tile,
rule events from a `cl-session` match, an undo through `Dirty::between`, a claim retinting only its
own tile and a terrain rebuild keeping every claim's tint, a capital built, captured (banner only)
and razed, units and stars of four factions (every unit drawn, the stars exactly on the tiles that
`can_act` or `can_build`), a move, an upgrade, a recruit and a turn handed on, 600 steps of a
seeded random match through the rules with only events to go on, a village whose neighbours are sunk and
raised around it, and a property test over random batches of level, cover and owner edits, half of
them near one coast so that a village's bare earth, a moved coastline and a re-cut zone overlap. The debug edits are
tested through `Dirty::between` and `World::update` against `World::build` (claim, cover, sinking
and raising, the clears, capitals left alone, sea refused), and picking by a ray onto every tile.
Tap detection, the order of taps against HUD input, the match's keys, the prewarm order and the
reroll seeds are unit tested in the app. The input path is tested from winit events through
`App::pointer_event` and egui's queue to `App::ui_pass`, without a window or GPU: clicks and taps
whose press and release share a frame on CONTINUE (over a match, and for a saved one), a campaign level with and without a match,
END TURN and the victory screen's buttons, a frame egui runs twice, a click on the planet with no
panel under it, a tap on the planet right after a held button is released, and a held slider
keeping the pointer until its release. Picking is tested by turning a tile under the screen's
centre and off to one side and tapping where it lands. `tests/human_turn.rs` drives `Game` on real
sessions: selection and its territory, recruit, move by tap, fields and towns, upgrade, undo of each
step (R-TURN-03), end turn through the opponent and back (R-TURN-02), nothing outside the legal list
applied, a property test over random taps, buttons and opponent turns (only legal commands applied,
an input that plays nothing changes nothing, the range equals the legal moves, the recording
replays), and a whole campaign match won against the tier-0 opponent through the same entry
points. The rings are tested against the hover ring. The victory view model is tested with a distinct value per `Stats` field and
faction, with factions missing from or added by the statistics, on a scripted R-VIC-01 win through
`cl-session` and an R-VIC-02 win through `cl-rules`; the app opens the screen on the deciding
events only, `NEW MATCH` closes it, and `REPLAY` opens the viewer on the match's recording at its
first command. The GPU half of `Planet::update` and the rest are reviewed on the preview against `/reference/`.
Compiles for `wasm32-unknown-unknown`, `aarch64-linux-android` and `aarch64-apple-ios` in CI;
behaviour is reviewed on the web preview and, from M1, by the screenshot regression test.

## Non-goals
Rules, generation, meshes, textures, GPU pipelines beyond wiring them together.
