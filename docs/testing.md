# Testing

## Layers

| Layer | Tool | Where | Catches |
|---|---|---|---|
| Unit tests per rule or function | `#[test]`, names carry rule ids (`r_eco_03_*`) | `crates/*/src` | logic errors |
| Fixture tests | JSON/PNG under `fixtures/`, extracted from the prototype | `crates/*/tests/fixtures.rs` | any deviation from the prototype |
| Property tests | `proptest` | `cl-level`, `cl-rules` (`tests/invariants.rs`: random games checked after every command), `cl-session` | invariants under random input (round trips, transactional `apply`, rule invariants, replay, whole AI matches); a failing case is saved in the crate's `proptest-regressions/` and committed with the fix |
| Snapshot tests | `insta` | scripted matches, level parses | regressions in behaviour that has no oracle |
| Compile targets | CI: host, `wasm32`, Android, iOS | `.github/workflows` | platform breakage |
| Visual regression | `cargo xtask screenshot --check`: headless render vs `fixtures/baseline/*.png` | CI `screenshot regression` | accidental look changes |
| Browser checks | `cargo xtask screenshot` (every mode) then drives the page: `xtask/screenshot/autosave.mjs` | CI `screenshot regression` | web-only behaviour unit tests cannot reach (`localStorage`) |
| Coverage floor | `cargo llvm-cov` on `cl-rules`, 80 % lines now, raised as rules land | CI | untested rules |

`cargo xtask check` runs the local layers; CI runs the same commands. The screenshot needs a browser
and the web bundle, so it is its own command rather than part of `check`.

## Fixtures

`reference/harness/extract.mjs` runs the frozen prototype in Node and writes `fixtures/`:

| Directory | Content | Compared how |
|---|---|---|
| `noise/` | hash, noise, fBm, mulberry32 vectors; JavaScript semantics table; V8 transcendentals | bit-exact |
| `hexsphere/` | per frequency: counts, pentagons, neighbours, corner tiles, coordinates (`n ≤ 6` in full), quantised hashes | exact |
| `worldgen/` | levels and cover per tile for three worlds | exact |
| `pixelart/` | PNGs of every texture the prototype draws, plus sampler settings | texel-exact |
| `scenery/` | per builder: attribute lengths, `sha256` of the `f32` bytes, first 64 floats, a stride sample | exact hash |
| `constants.json` | every top-level prototype constant | exact |
| `designs/` | capital plans and castle parts from the approved design pack (`reference/harness/designs.mjs`) | exact |

Rules: never edit fixtures by hand; regenerate with `cargo xtask fixtures` only when the harness
changed; a fixture diff in a PR needs the `visual-change` label and a reason. The reference file is
frozen; its SHA-256 is recorded in `fixtures/index.json`.

## Tolerances

There are none. Every fixture comparison is exact: a single differing bit fails. Transcendentals
were the last exception — `libm` (musl lineage) rounds `sin`, `cos` and `pow` differently from V8's
fdlibm for about 1 % of arguments, which reached `hash2` and the strips built on it — and
`cl_noise::js::{sin, cos, pow}` now reproduces V8 bit for bit, so those rows are exact too. A new
tolerance needs a reason in the PR and a constant named after what it covers. The screenshot
comparison below is not a fixture comparison: it renders through a browser, and its two tolerances
are named and explained there.

## Visual regression

`cargo xtask screenshot` serves `dist/` on a free local port and runs `xtask/screenshot/shoot.mjs`,
which renders each view in headless Chromium and writes `target/screenshot/actual/<view>.png`.
`--check` compares every view with `fixtures/baseline/<view>.png`; `--update` replaces the baselines.

What makes the render repeatable:

| Pinned | How |
|---|---|
| Browser | Playwright `1.63.0` in `xtask/screenshot/package.json`, which installs Chromium `153.0.8010.12`; that version is pinned beside it (`config.chromium`) and the script refuses any other, because a machine can hold a different build under the same revision name |
| GPU | SwiftShader everywhere, even on machines with a GPU: it is the WebGPU adapter (`--use-webgpu-adapter=swiftshader`), the compositor runs on its Vulkan with no window-system surface (`--enable-features=Vulkan --use-vulkan=swiftshader --disable-vulkan-surface`), and ANGLE stays on it for GL (`--use-angle=swiftshader`). The GL compositor has no shared-image backing for a WebGPU swap chain in headless Chromium, so without the Vulkan one the device is destroyed on the first frame and the capture is blank. The script also fails if the page has no WebGPU adapter rather than let wgpu fall back |
| Size | a 960 × 600 viewport at device pixel ratio 1, so a 320 × 200 target at the default pixel scale; `prefers-reduced-motion: no-preference`, which the animation clocks read |
| Clock | `performance.now()` frozen at 0 before the page loads: it is the game's only clock (`cl-app` `time::now_ms`), so the surf, the star flicker and every later animation stand still |
| World and camera | the app's default world (`n = 8`, seed `8 × 7919`) and camera behind the main menu, which the app opens on; no input for `planet`, twenty wheel notches in (clamped at the closest distance) for `close`, with the pointer left of the menu panel so the wheel reaches the planet |
| Frame | captured once three captures in a row, two animation frames apart, are byte-identical |
| Presentation | a capture of a single colour fails the run: it means the browser composited no WebGPU frame (a missing flag or another Chromium build), and it must not reach a comparison or a baseline |

Comparison, from `xtask/src/screenshot.rs`: a pixel differs when any channel moves by more than
`RASTER_CHANNEL_SLACK` (2 of 255), and a view fails when more than `RASTER_PIXEL_SHARE` (0.005 %, under
four world pixels) of its pixels differ. Both tolerances cover the one residue the pinning leaves:
SwiftShader compiles shaders for the CPU it runs on, so another x86-64 model may round a colour or
put a triangle-edge pixel on the other side. Any palette, lighting or geometry change moves far
more: the unit tests in that file fail a six-unit shift of one colour over a small island, and
moving the vignette's core colour (`cl-scenery` `SKY_CORE`) by six units of blue fails `planet` with
120 321 pixels marked. On one machine, repeated renders are byte-identical. The committed baselines are CI's own renders.

CI (`ci.yml`, job `screenshot regression`) renders the `web` job's bundle, uploads `baseline/`,
`actual/` and `diff/` (differing pixels in magenta over a dimmed render) as the `screenshot`
artifact, and posts a summary with the artifact link on the PR.

Updating baselines — only when the look is meant to change:

```bash
npm ci --prefix xtask/screenshot                                          # once
npx --prefix xtask/screenshot playwright install chromium-headless-shell  # once
cargo xtask web
cargo xtask screenshot --update
```

Or download the `screenshot` artifact of the failing CI run and copy its `actual/*.png` into
`fixtures/baseline/`. Commit the PNGs (GitHub shows the before and after side by side) and label the
PR `visual-change`: `policy` fails a PR that touches `fixtures/baseline/` without that label.

A PR that changes what the web build renders (scene, HUD, panels, default camera or world) updates
the baselines in the same PR. Render them only after merging current `main` into the branch, and
render again after every later merge of `main`: a baseline rendered on a branch that lacks another
merged change does not match `main` once both land, even when each PR was green on its own. That is
how #104 left `main` red: its baselines predated #106 (#123). Never resolve PNG conflicts by hand;
take either side, merge, and re-render on top.

## Browser checks

After the screenshots, `cargo xtask screenshot` runs `xtask/screenshot/autosave.mjs` against the
same served bundle, in the same pinned Chromium (`xtask/screenshot/browser.mjs` holds the launch
both scripts share). It drives the menu with the keyboard alone and reads `localStorage` and the
console:

| Check | Expects |
|---|---|
| New match | starting campaign level 1 saves its recording (tag and level line) at once |
| Reload and CONTINUE | a three-command match written with CRLF line ends is offered after a reload (`autosave: a match to continue (3 commands, Red to move; read in … ms)`), and continuing it saves it back in the game's own form, so the resumed match holds those commands; another reload keeps it |
| Corrupt saves | a truncated level line, a damaged command and a refused command are each discarded with the reason in the log, the slot is emptied, and the title screen's first entry is CAMPAIGN again |
| No storage | with the `localStorage` getter throwing `SecurityError` (site data blocked), and with `setItem` throwing `QuotaExceededError` (a full origin), a match starts and runs; the log says why nothing is saved, and nothing is thrown |

Each check opens its own browser context, so no save outlives it. The screenshot views also each
open a fresh context: a save left in a profile never reaches the baselines, and the app shows the
default world on its title screen whether or not a save exists (a saved match goes on screen only
when continued).

## Writing tests

- Name rule tests after the rule id: `fn r_bld_02_field_cost_grows_per_field()`.
- Rules tests use `GraphBoard::flower()` (seven tiles) or another tiny graph; no sphere needed.
- Fixture tests report all mismatches, not the first, and include the input in the message.
- A refused command must leave the state untouched: assert `state == before`.
- Snapshot updates go through `cargo insta review`; the diff is part of the PR.
