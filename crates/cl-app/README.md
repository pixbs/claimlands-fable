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
| `Planet` | The ported builders assembled once and drawn every frame, the cloud decks included | ported |
| `Backdrop` | The space pass: vignette and stars, rebuilt when the target size changes, drawn before the depth clear | ported |
| `Camera`, `Trackball` | fov 38°, distance 1.35–6 from 3.3; trackball spin, flick inertia, wheel and pinch | ported |
| `start()` (wasm) | Installs panic and log hooks, appends the canvas, spawns the event loop | ported |
| `android_main` | `GameActivity` entry via `android-activity` | compiled by `mobile.yml` |
| `claimlands_main` | iOS entry called from the Xcode project's `main.m` | compiled by `mobile.yml` |
| Tap picking and the hover ring | prototype section 6 | issue M1 |
| `Clocks`, `Stepper`, `Surf`, `Drift`, `Tick` | section 8: surf every 140 ms, star flicker every 110 ms, cloud drift in whole texels, reduced motion | ported |
| Cloud decks: one shell, one material per deck; `Planet::set_camera_distance` opens the see-through hole | section 5 (`buildClouds`), the see-through half of `stepSky` | ported |
| `Halo`, `placement` | `makeGlow`'s quad and its per-frame parking | ported |
| `Planet::set_surf_frame`, `Planet::set_sky_offset`, `Backdrop::flicker` | where the clocks land in the scene | ported |
| `Viewer` | Replay viewer glue: HUD actions to `cl_session::Replay`, the HUD readout, autoplay on the frame clock, the world to show | done |
| `sample::recording()` | The SAMPLE match: Red and Yellow building on the opening planet, scripted while the AI tiers are passive | done |
| Replay scene update | The planet (and the halo, if the frequency changed) is rebuilt from the replay's snapshot whenever it differs from the one shown | done |
| Clipboard | Web: egui's copies go to `navigator.clipboard.writeText`, PASTE reads `readText`. Android and iOS: egui-winit's in-app clipboard, the only one it has there | done |
| Scene sync from `cl-session` events (dirty regions instead of a rebuild) | section 5 | issue M3 |

## Invariants
- The frame is drawn only on `RedrawRequested`; nothing blocks the event loop on the web.
- Physical → logical → target size follows `cl_render::target_size` with `setPixelRatio(1)` semantics:
  one CSS pixel is one logical pixel before the pixel scale.
- Platform code is confined to `platform.rs`, and the only clock in the game is `time::now_ms`:
  `performance.now()` on the web, where `std::time::Instant` panics.
- Dragging spins the planet, never the camera, which stays on `+z` looking at the origin. That is
  what makes the gesture read as a trackball, and it keeps the lights fixed in world space.
- The replay advances on the same frame clock as the animation, converted to whole microseconds
  each frame; `Replay::tick` takes differences of that one clock, so the rounding never
  accumulates and autoplay keeps its rate at any frame rate.
- The scene follows the replay by whole rebuilds: correct for any jump, at the cost of one planet
  build per visible change. Incremental updates arrive with the scene sync of M3.
- The redraw loop is continuous, as the prototype's `requestAnimationFrame` is: the clocks step and
  a flick decays with time.
- The animation clocks (`clocks.rs`) never read the time: the redraw hands them the frame's
  `now_ms`, once per frame, so their output is a function of the frame times alone. Stepped clocks
  fire on the first frame strictly past their period and count the next period from that frame,
  as the prototype's do. Reduced motion is read once at start-up (`prefers-reduced-motion` on the
  web; Android and iOS always animate until #45) and holds drift, flicker and surf still.
- The cloud decks share one uploaded shell; their scale rides the model matrix, which the shader
  already takes to be a rotation and a uniform scale. They draw last, being the outermost shells,
  and the depth buffer is what separates them — the order only settles ties between decks.
- The see-through hole tracks the camera's distance, not a clock, so it is set every frame beside
  the model rather than on the animation clocks. The camera stays on `+z`, so the opening always
  faces the viewer and only its width and depth change.
- A frame is two passes into one target: the backdrop clears the colour and writes no depth, then
  the depth clear starts the planet, so nothing behind the planet can ever occlude it.
- The halo belongs to the planet's pass rather than to the backdrop's: the trackball never reaches
  it, so the world spins underneath a halo that stays put, but it is drawn after the depth clear
  like the rest of the scene. It is parked behind the planet and scaled by the ratio of the camera's
  two distances, which keeps it the same multiple of the atmosphere at every zoom.

## Testing
The replay glue (`viewer.rs`) is unit tested without a GPU: loading and its errors, every control,
autoplay on frame times, and the clipboard round trip through the paste slot. The sample match is
tested to replay and to build for both sides. The clocks are unit tested by replaying frame times: the surf and flicker cadence at 60 and 120 Hz,
the strict gate, the first-frame step, the drift rate, whole-texel offsets, the stall cap, the wrap,
and reduced motion. The camera and trackball are unit tested: the zoom range and its wheel and
pinch ratios, the basis
`spinBy` reads out of the camera, that the planet stays inside the depth range across the whole zoom
range, and that a flick decays to a stop without the orientation drifting off unit length. The rest
is reviewed on the preview against `/reference/`. Compiles for `wasm32-unknown-unknown`, `aarch64-linux-android` and `aarch64-apple-ios` in CI; behaviour is
reviewed on the web preview and, from M1, by the screenshot regression test.

## Non-goals
Rules, generation, meshes, textures, GPU pipelines beyond wiring them together.
