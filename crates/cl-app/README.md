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
| `World` | One world on the CPU: tiling, snapshot, frames, atlas, every mesh; the debug edits (`tap`, `clear_territory`, `clear_cover`) and the tap pick, each edit returning a `Rebuild` | ported |
| `Planet`, `Shared`, `Layers` | A `World` on the GPU, re-uploaded in part by `Planet::apply(Rebuild)`; the strips and the sky every world shares; the `Air` / `Clouds` / `Edges` switches | ported |
| World cache and prewarm | `rebuild(n)`, `warmWorlds`, `regenTerrain`: every size kept once built, the rest built one a frame in the background | ported |
| `Backdrop` | The space pass: vignette and stars, rebuilt when the target size changes, drawn before the depth clear | ported |
| `Camera`, `Trackball` | fov 38°, distance 1.35–6 from 3.3; trackball spin, flick inertia, wheel and pinch | ported |
| `start()` (wasm) | Installs panic and log hooks, appends the canvas, spawns the event loop | ported |
| `android_main` | `GameActivity` entry via `android-activity` | compiled by `mobile.yml` |
| `claimlands_main` | iOS entry called from the Xcode project's `main.m` | compiled by `mobile.yml` |
| Tap picking | prototype section 6: a ray through the tap against the ground fans and walls, front faces only | ported (brute force until #17) |
| Territory outline and hover ring | `rebuildBorder`, `setRing`: `cl_scenery::build_border` and `hover_ring` drawn by `Planet` | ported |
| `Clocks`, `Stepper`, `Surf`, `Drift`, `Tick` | section 8: surf every 140 ms, star flicker every 110 ms, cloud drift in whole texels, reduced motion | ported |
| Cloud decks: one shell, one material per deck; `Planet::set_camera_distance` opens the see-through hole | section 5 (`buildClouds`), the see-through half of `stepSky` | ported |
| `Halo`, `placement` | `makeGlow`'s quad and its per-frame parking | ported |
| `Planet::set_surf_frame`, `Planet::set_sky_offset`, `Backdrop::flicker` | where the clocks land in the scene | ported |
| Scene sync from `cl-session` events | section 5 | issue M3 |

## Invariants
- The frame is drawn only on `RedrawRequested`; nothing blocks the event loop on the web.
- Physical → logical → target size follows `cl_render::target_size` with `setPixelRatio(1)` semantics:
  one CSS pixel is one logical pixel before the pixel scale.
- Platform code is confined to `platform.rs`, and the only clock in the game is `time::now_ms`:
  `performance.now()` on the web, where `std::time::Instant` panics.
- Dragging spins the planet, never the camera, which stays on `+z` looking at the origin. That is
  what makes the gesture read as a trackball, and it keeps the lights fixed in world space.
- Edits, taps and HUD actions are applied inside a redraw, where the GPU is at hand, so a frame
  never shows a world half rebuilt. The slider's size change therefore lands at most once a frame,
  as the prototype's `requestAnimationFrame` throttle has it. A tap that follows a click on the HUD
  is applied after that frame's HUD actions, so `Claim` then a tile claims the tile.
- Whether a press or release belongs to the HUD or the planet is hit-tested at the event's own
  position against the HUD's last layout (`cl_ui::covers`), not taken from egui-winit, whose answer
  uses egui's pointer from the last pass: a touch on a button has no hover before it and would
  otherwise also tap the tile under the button.
- The background prewarm builds one size a frame only while no pointer is held, as the
  prototype's `requestIdleCallback` does; a build at the largest sizes takes a few hundred
  milliseconds.
- "New continents" draws its seeds from a `Mulberry32` stream seeded with the opening world's seed
  rather than from `Math.random()`, so the rerolls of a session replay.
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
The world's edits are unit tested against the prototype's rules (sea is never claimed or covered,
sinking releases claim and cover, laying the same cover lifts it, the clears), and an edited world
is compared field by field with one built from scratch from the same snapshot. Picking is tested by
a ray through every tile, misses, back faces and a cliff face; tap detection, the order of taps
against HUD input, the prewarm order and the reroll seeds are unit tested too. The clocks are unit tested by replaying frame times: the surf and flicker cadence at 60 and 120 Hz,
the strict gate, the first-frame step, the drift rate, whole-texel offsets, the stall cap, the wrap,
and reduced motion. The camera and trackball are unit tested: the zoom range and its wheel and
pinch ratios, the basis
`spinBy` reads out of the camera, that the planet stays inside the depth range across the whole zoom
range, and that a flick decays to a stop without the orientation drifting off unit length. The rest
is reviewed on the preview against `/reference/`. Compiles for `wasm32-unknown-unknown`, `aarch64-linux-android` and `aarch64-apple-ios` in CI; behaviour is
reviewed on the web preview and, from M1, by the screenshot regression test.

## Non-goals
Rules, generation, meshes, textures, GPU pipelines beyond wiring them together.
