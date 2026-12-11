# Visuals

The prototype `reference/hex-planet.html` defines the look. This page lists what the renderer must
reproduce and where each part lives. Numbers live in `fixtures/constants.json` (every top-level
constant of the prototype) and in the crate that ports them; tests compare the two.

## Presentation pipeline

| Step | Prototype | Port |
|---|---|---|
| Render size | `round(w / pixelScale)` × `round(h / pixelScale)` CSS pixels, `setPixelRatio(1)`, `antialias: false`, canvas upscaled with `image-rendering: pixelated` | `cl-render`: `Rgba8Unorm` target of that size, blitted to the swapchain with nearest sampling |
| Colour space | `LinearEncoding`, no tone mapping: hex values reach the screen unchanged | blit converts sRGB→linear once when the swapchain is sRGB so the hardware encode restores raw values |
| Pass 1 | orthographic space pass: vignette plane (15×15 vertex colours) and pixel-snapped star quads, depth off | `cl-scenery::build_space`, drawn unlit in clip space through `FLAG_SCREEN` |
| Depth clear | `renderer.clearDepth()` between passes | separate render pass |
| Pass 2 | perspective camera fov 38°, near 0.1, far 50, on +z at distance 1.35–6 (start 3.3), planet rotates | `cl-app` camera, `cl-render` pipelines |
| Lights | ambient `#b9c6ff` × 0.66; directional `#fff2d8` × 0.52 from `normalize(1.1, 0.9, 1.4)` in world space | Lambert material uniforms |
| Lambert | `out = diffuse × (ambient + saturate(dot(n, l)) × sun)`; `diffuse = material colour × vertex colour × texel`; flat normals per triangle | WGSL in `cl-render` (M1) |

## Materials

| Mesh | Material | Details |
|---|---|---|
| vignette and stars | unlit, vertex colours, clip space, depth off | one material for both; each star quad is inset 0.22 inside its own render pixel |
| ground | Lambert, atlas map, vertex colours | nearest, no mipmaps; owner tint ×(1.30, 1.00, 0.52) |
| cliff walls | Lambert, cliff strip repeating | `RepeatWrapping` both axes |
| surf | Lambert, foam sheet, `alphaTest 0.5`, double-sided, render order 1 | 8 frames, offset stepped every 140 ms |
| edges (debug) | unlit `#1b2c22`, double-sided | ribbons inset half a world pixel |
| fields | Lambert, field strip, vertex colour (shade 0.94–1.06) | `RepeatWrapping` u, clamp v |
| posts, forest, houses | Lambert, vertex colours | flat shading, per-facet jitter |
| capitals | Lambert, vertex colours | flat shading; banner colour per owner, rewritten in place on capture |
| clouds ×3 | Lambert, deck tint, Bayer alpha, `alphaTest 0.03`, double-sided, render order k | see-through hole in the fragment shader |
| atmosphere | unlit `#c3e3f6`, reversed winding | rim only |
| halo | unlit radial gradient, transparent, no depth write, render order −1, linear filter | quad behind the planet scaled to the atmosphere |
| territory border | unlit `#f2b45c`, double-sided, polygon offset −2/−2, render order 1 | ribbons inset one texel, lifted per cover |
| hover ring | line loop `#58c2b0` | above the tile's cover |
| selection ring (game) | line list `#58c2b0` | the hover ring's corners around the selected tile, so it stays ringed when the pointer leaves it; not in the prototype |
| range rings (game) | line list `#ece4d4` | the hover ring's corners around every tile the selected unit can move to; not in the prototype |

## Clocks and interaction

| Thing | Value |
|---|---|
| Surf animation | 140 ms per frame, 8 frames |
| Star flicker | stepped every 110 ms, levels 1.0 / 0.82 / 0.58 / 0.82, 38 % of stars |
| Cloud drift | 0.0016 turns per second, whole texels |
| See-through | opens from distance 6 to 5, hole 24°→64°, core 40 %, `opacity = 1 − 0.98 × t` |
| Drag | trackball in camera space, `0.0055` rad per pixel, inertia ×0.94 per frame |
| Zoom | wheel ×1.09 per notch, pinch ratio, clamped to 1.35–6 |
| Tap | under 6 px of movement picks the tile under the pointer (cliffs resolve to the tile above) |
| Tap in a match | selects the tile (its territory in the readout) and, on a unit of the faction a human moves, the unit and its range; a tap on a ranged tile moves the unit there; a tap on the selected tile or on space deselects |
| Keys in a match | `Enter` ends the turn, `Backspace` or `Ctrl`/`Cmd`+`Z` undoes, `R` `F` `T` `U` recruit, field, town and upgrade on the selection |
| Idle drift (optional) | 0.0009 rad per frame |
| Reduced motion | drift, flicker and surf stop; see-through still follows zoom; the camera follow jumps instead of gliding |
| Camera follow (R-TURN-04) | the planet turns along the shortest arc that brings the acted tile to the sub-camera point; glide 250 ms + 650 ms × angle / π, smoothstep; 450 ms rest per stop; at most 8 s per turn, every glide and rest scaled by one factor when more is queued |
| Game HUD | every control at least 40 × 40 px (`cl_ui::MIN_TOUCH`); buttons 44 px high; the status panel centred at the top, the action bar centred at the bottom, both inside the safe area (`egui::Context::content_rect`) and clear of the open debug panels, which they give way to on screens too short for both |

The stepped clocks (surf, flicker) fire on the first frame *strictly more* than their period after
the previous step, and the next period counts from that frame — the prototype's
`now - at > PERIOD` gate, not a free-running `floor(t / period)`. At 60 Hz that is a surf step every
ninth frame and a flicker step every seventh. The drift adds `0.0016 × min(0.1 s, dt)` turns a frame
and shows `round(phase × 928) / 928` as the sky's texture offset (`cl_app::clocks`).

The prototype has no turns, so the camera follow is decided here. It turns the planet, never the
camera, as a drag does (`spinBy` premultiplies the orientation, `hex-planet.html` 2904–2911), so the
lights stay fixed and the HUD needs no new projection. A tile straight behind the planet has no
shortest arc and comes round about the camera's up. A stop on the tile already under the camera
only rests. Moves reported while a follow plays queue behind it; the turn's budget is shared by
every command of that turn and reset by `TurnStarted`.

The prototype has no units and no turns, so the selection and the range preview are decided here
and kept minimal: rings like the hover ring, teal for the selected tile (the territory outline
under it is already gold) and the HUD's text colour for the range, drawn as one line list each.
The range is exactly the destinations of the unit's legal `MoveUnit` commands, so every
ringed tile is a move the rules accept. While the camera follows an opponent the human's orders are
held; the next opponent plays only once the follow of the one before has stopped.

Reduced motion follows the system's switch. The web reads `prefers-reduced-motion: reduce`, as the
prototype does, but every frame rather than once, so a change applies at once. Android reads
*Remove animations* (an animator duration scale of 0) and iOS *Reduce Motion*, each again whenever
the app resumes or gains focus. Neither can be flipped without the app losing focus, so this follows
every change without observers that would need Java or Objective-C classes. Where the switch cannot
be read, the game animates.

Status: decided (#45). The prototype never sees the switch change. Switched on mid-game, the game
holds the surf, the stars and the sky where they are, because snapping them back to their start-up
stills would itself be a movement. Switched off, they carry on from there. The drift kept taking the
time, so it does not jump.

The game draws nothing while it is backgrounded or hidden: Android suspended, iOS inactive or in
the background, a hidden tab or a canvas out of view on the web. The redraw loop stops, and with it
all GPU work. On return the clocks carry on from the stall the prototype's hidden tab already
produces: the drift moves by at most 0.1 s and the surf and stars step once. The camera follow runs
on a clock with the pauses taken out, so a glide resumes where it stood. Android gets a new GPU
surface on resume; the device and everything uploaded to it are kept.

## Debug panel

Hidden behind the `≡` button (top right), as in the prototype; the painting rail (Fields, Forest,
Town) stays on screen at the left. The controls keep the prototype's ranges, defaults and effects
(hex-planet.html 138–173, 2975–3053):

| Control | Range, default | Effect |
|---|---|---|
| Hex size | 2–12, 8 | shows the world of that size; every size is kept once built and the rest are built one a frame in the background |
| Pixel size | 1× 2× 3× 4×, 3× | screen pixels per render texel |
| Air | Off / On, On | atmosphere shell and halo |
| Clouds | Off / On, On | the three cloud decks |
| Edges | Off / On, Off | the debug edge ribbons |
| Drift | Off / On, Off | idle spin once a flick has died |
| Click | Claim, Sculpt, Fields, Forest, Houses; Houses | what a tap on a tile does |
| New continents | — | regrows the current size from a new seed; its edits are lost |
| Clear territory / Clear cover | — | releases every claim / lifts every cover |

Decided where the prototype gives no answer:

| Gap | Decision | Status |
|---|---|---|
| Seed of "New continents" | drawn from a `Mulberry32` stream seeded with the opening world's seed, `floor(r × 1e9)`, instead of `Math.random()`, so a session's rerolls replay | decided |
| Capitals | the debug edits leave a capital tile untouched; the prototype has no capitals, and releasing one would leave a seat without an owner | decided |
| Claim owner | the claimant is `Faction::Red`, the prototype's owner `0` | decided |
| Readout extras | `Seed` and `Target` rows follow the prototype's nine, to reproduce a screenshot | decided |

## Victory screen (#37, decided)

The prototype has no match, so nothing here ports; the panel uses its theme (`cl_ui::theme`). It
opens by itself when the command that decides the match (R-VIC-01/02) is applied, centred on the
screen over a dimmed planet, and shows:

| Block | Content |
|---|---|
| Title | `VICTORY` in the label style |
| Winner | the winner's colour swatch and `<Faction> wins`, gold, 16 px |
| Condition | R-VIC-01: `Last capital standing`; R-VIC-02: `Held at least <percent>% of the land for <turns> own turns`, with the level's numbers |
| Turns | `Stats::turns`, completed rounds (R-STAT-01) |
| Table | one row per faction: swatch and name, `KILLED`, `LOST`, `GOLD` (all-time), four equal columns; the winner's name in the text colour, the others muted |
| Buttons | `REPLAY` and `NEW MATCH`, side by side |

| Question | Decision | Why |
|---|---|---|
| Which rule won | read off the final state: R-VIC-01 when the winner is the only faction in play that owns a capital, R-VIC-02 otherwise | R-VIC-01 is checked first and a won state never changes, so the state alone settles it; `Event::Victory` carries only the faction |
| Rows of the table | the factions in play and every faction a statistic names, in turn order; a missing entry shows `0` | an eliminated faction keeps its row, and no statistic is dropped |
| Faction colours | the swatches use `cl_scenery::FACTION_TINTS`, the tunic and banner colours; all text stays in the theme's colours | one colour per faction across planet and UI; the tints are too dark for text on the panel |
| Size | at most 340 px wide, the screen less the 12 px gutters on a phone; buttons 40 px tall and at least as wide; the panel scrolls when the screen is shorter than it | touch targets of 40 px, as the painting rail's; fits a 320 × 568 phone in both orientations without scrolling |
| Leaving | no close button; both buttons leave the screen. `NEW MATCH` goes to the main menu once #40 lands. `REPLAY` loads the match's recording (R-STAT-02) into the replay viewer (#44), which opens with the debug panels it lives behind, at the first command | a finished match has nothing else to do. In a match (#33) the screen is up whenever the finished match is on screen, so closing the replay brings it back, and only `NEW MATCH` leaves the match |
| Behind the panel | a scrim of the page background at 160/255 covers the whole screen: the final board shows through, and no tap or drag reaches the planet or the HUD (`cl_ui::covers` reports the whole screen) | the match is over, so a tap has nothing to do; on a phone the panel would otherwise sit over half the painting rail |
| Before the game loop | the web build's `?victory` query plays a scripted match (`cl_app::victory::SCRIPTED_LEVEL`) to a real R-VIC-01 win and opens its screen over the opening planet | the panel can be reviewed in a browser and on a phone before a match can be played |

## Event notices (R-UI-03, #155, decided)

The prototype has no match, so notices are the game's own. They tell the player what a command or an
opponent's turn did, so a capture or a famine never has to be read off the map. `cl-app` reads each
batch of rule events — one command of the human's, or one computer's whole turn — against the board
as it stood when each event happened (`cl_app::notices`), and `cl_ui::group` turns the resulting
facts into notices. Every notice starts with the name of the faction it is about and shows that
faction's colour chip (`cl_scenery::FACTION_TINTS`); the text stays in the theme's colours.

| Kind | Read from | Line | A tap shows |
|---|---|---|---|
| Turn summary | each computer turn: net tiles gained (`OwnerChanged`) and `UnitCreated` | `Blue: +4 tiles, 2 units recruited`; `Blue: −1 tile`; `Blue: no change` | — |
| Starvation | `TownUnfed`, `UnitDied { cause: Starved }` | `Red cannot feed 2 towns`, `… 1 unit`, `… 2 towns and 1 unit` | the last starved unit, else the last hungry town |
| Units lost | `UnitDied { cause: Captured }`, per faction that lost them | `Green lost 3 units` | the last loss |
| Territory split | `CapitalMoved { from: None }` of a faction other than the one playing | `Yellow's territory split` | the new capital |
| Capital moved | `CapitalMoved { from: Some }` | `Red's capital moved` | the new capital |
| Capital taken | `OwnerChanged` of a capital tile | `Blue took Red's capital` | the captured tile |
| Faction out | it owned a capital before the batch and none after | `Green is out` | — |
| Victory | `Victory` | `Blue wins`, until the victory screen opens over the match on the next frame and names the winner itself | — |

| Question | Decision | Why |
|---|---|---|
| Grouping | per batch, each kind once per faction (a capture once per taker and victim), counting what repeats; factions in turn order | one line per fact a player cares about, however busy the turn |
| What is left out | treasury, cover and forest changes, moves, upgrades, merges of the mover's own territories, and a capital the mover founds for a new territory of its own | too frequent, or the mover's own doing, which the player just watched |
| Capture and move | a captured capital makes both lines, `Blue took Red's capital` on the captured tile and `Red's capital moved` on the new one (R-CAP-02) | each names a different tile to show |
| Split | a part of a faction other than the mover founding its capital (R-CAP-03); a part that dissolves (R-CAP-02) is covered by `is out` when it was the last | the mover's claims never split its own lands, so a founding elsewhere is always a split |
| Order in a batch | summary, starvation, losses, splits, capital moves, captures, faction out, victory: least telling first | the stack drops its oldest first, so a busy turn sheds its summary before a capture |
| Place | a stack under the status panel, centred, newest on top, `6` px apart; each at least 40 px high (`cl_ui::MIN_TOUCH`), taller when its line wraps, and no wider than the status panel may grow; it stops above the action bar or the open debug controls, and before the toggles or the readout, leaving out the older notices that do not fit | the top band reads first; nothing covers a button, and a finger can tap a notice |
| How many | at most 4 (`cl_ui::MAX_NOTICES`); a new one pushes the oldest out | a glance, not a log; the stack never grows over a long match |
| Timing | 4 s at full strength (`NOTICE_MS`), then a 0.6 s fade (`FADE_MS`), on the frame clock with the app's pauses taken out (`Frame::shown_ms`), never the wall clock; one frame ages a notice by at most 0.1 s (`MAX_STEP_MS`), like the sky's drift | a stall or a frozen clock (the screenshot harness) can neither skip a notice nor dim it: on a clock that stands still a notice stays at full strength |
| A computer's turn | its notices are held while the camera follows the turn (R-TURN-04) and go on screen once it has finished, before the next opponent plays | pushed at once they would tell a capture before the planet shows it, and a turn followed for up to 8 s would outlast them |
| Reduced motion | no fade: full strength for the same 4.6 s, then gone | the system's setting, as for the clocks and the follow |
| Paused | under a menu or the replay viewer the stack is hidden and does not age; under the victory screen too | the screen shows something else; nothing may cover the victory screen. A replay makes no notices: the viewer has its own readout |
| Tap | a tap on a notice is the notice's and never reaches the planet; on one that names a tile it turns the planet to bring that tile under the camera, one glide along the shortest arc with no rest (`Follow::centre`; a jump under reduced motion), cutting short whatever the follow still played | camera follow (#36), at the player's request |
| Undo | taking back a command takes back that command's notices; notices of earlier commands and of opponents' turns stay | an undone capture did not happen |

## Fidelity checks

- Fixtures: every texture as PNG, every mesh as exact `f32` hashes (`docs/testing.md`).
- Preview: each PR deploys the game with the prototype at `/reference/` for A/B at the same seed.
- Visual regression: `cargo xtask screenshot --check` renders the web build headless at a fixed seed,
  camera and clock and compares it with `fixtures/baseline/` (`docs/testing.md`).

## Approved supplemental designs

The capital decision in #57 is a procedurally composed castle with a faction-coloured flat banner.
Its seeded families are A (single keep), B (twin gate) and C (four-tower courtyard). The approved
unit markers are the original Pawn A, Pawn B, Warrior with inward kite shield and Knight with
pennant. Pawn A/B are appearance alternatives for one unit kind. Availability uses a five-point
star rotating about local Y every 8 seconds on a camera-oriented mount.

The [reference pack](../../reference/designs/README.md) records separate executable pages, source,
palette, world-pixel dimensions and placement rules. It excludes the later compact figurines and
fixed castle compositions. These supplemental designs extend the frozen prototype with new game
objects; they do not revise its scenery or fixtures. Issue #34 owns Rust units/stars, #72 owns
Rust procedural capital meshes, and #11 remains the exact prototype village port.

### Capital castles (#72, decided)

`cl-scenery::build_capitals` ports the design pack's castle. These choices were left open by the
pack and are decided here:

| Question | Decision | Why |
|---|---|---|
| Seed string | `"<world seed>:<tile id>"`, then `"<world seed>:<tile id>:<k>"` for `k = 1..63` until a plan stands 0.5 WP inside the tile's own outline; if none does, the one crossing it least | The planet's hexagons are irregular (apothem 7.2–9.8 WP at `n = 12`) and twelve tiles are pentagons; the reference only guarantees its regular hex. For world seed 63352 every tile of every frequency `n = 2…12` fits; most take the first string. The reference generator runs unchanged for each string. |
| Banner colours | Red `#b44e36`, Yellow `#d7b543`, Green `#4c813a`, Blue `#4c92b2` (the reference viewer's choices); an unowned capital flies the blue | The prototype has no faction colours. |
| Orientation | Plan `x` along the tile's first corner, `y` along the facet normal, `z = x × y`, then the plan's turn | Right-handed, so castles are not mirrored; the reference hex's corners fall on the tile's corners. |
| Star anchor | The #34 star (`build_stars`, given the `Capitals`), on the tile axis, centre `ceil(pole top) + 5` WP above the facet, the pole top from `Capitals::top` | The pack's rule: the subject top includes the castle pole, then 2 WP clearance plus the 3-WP radius. Without castles it falls back to the 14-WP bound. |
| Forest next to a capital | Stray bushes never root on a capital tile; crowns rooted in the wood keep the prototype's spill over the hex border, as they do over villages | A castle fills its tile to 0.5 WP of the border, so a stray there grows through a wall. The prototype has no capitals, so its woods and fixtures are unchanged. |
| Territory outline over a capital | `14 px + 1.5 texels` above the facet (`CASTLE_TOP_MAX_WP`) instead of the village's `15.5 texels` | The castle is built in the global world pixel; on small tiles a texel is shorter, and a village lift sank up to 3 WP below a tall pole. |
| Ground paint | Not drawn by the castle mesh | The pack paints the entrance path into its viewer's ground texture; the game's ground atlas already walks a capital tile bare like a village. |

### Units and stars in the game (decided, #34)

The reference pack settles the figures and the star; these choices settle what it leaves to the
game. `cl-scenery/src/units.rs` and `stars.rs` hold the constants.

| Question | Decision | Why |
|---|---|---|
| Which pawn look | `UnitLook::pawn`, A by default, one look for every pawn | Pawn A/B are one unit kind; the snapshot has no per-unit look, and a look rolled per tile would change a pawn's hat whenever it moves |
| Faction colours | `FACTION_TINTS`: red `#b44e36`, yellow `#d7b543`, green `#4c813a`, blue `#4c92b2`; a parameter in `UnitLook::tints` | the four faction choices of the reference pack's pages, blue its default; the capital banners fly the same four |
| Cover top under a unit | an upper bound per cover kind from the cover builders' constants: none 0, field 3, forest 15.432, town 8.439, capital 14 WP | every unit on a kind of cover stands at one height, and the 2-WP gap holds against the tallest crown or chimney the builders can grow on the unit's own tile; a test grows each cover for 24 seeds at three frequencies against it |
| Capital top | the castle's own pole top for the star (`Capitals::top`); `CAPITAL_TOP_WP` = `CASTLE_TOP_MAX_WP` = 14 for a unit's floor and when no castles are given: keep at most 8, one merlon course, pole at most 5 | the star clears its own castle's banner as the pack places it; the bound keeps every unit on a capital at one height and is tested tight over 2,000 seeds per family |
| Unit facing | model `+z` toward the planet's `+y` pole, square to the tile's facet | neighbouring units face one way instead of a per-tile random heading |
| Unit and capital on one tile | one star, above the unit, shown for either flag | the unit stands over the castle; two stars would stack into each other |
| Star mount | `build_stars` takes the camera's orientation in the planet's frame as a quaternion and rebuilds the star mesh per frame | the planet turns under a fixed camera, so the mount must be expressed in the frame the mesh is drawn in |
| Reduced motion | `StarClock::advance` does not move under reduced motion; the star keeps its last angle | matches the pack's viewer, which pauses the spin rather than hiding the star |

The app draws both (#130) like the castles: flat vertex colour through the back-face-culled Lambert
material in the world pass, so depth, lighting and the pixel-scaled target are the castles' own.
The unit mesh is rebuilt and the stars placed again only when a rule event or an edit reaches them
(`cl-app` `Dirty`); the star mesh is then posed every frame for the camera and `StarClock`
(`StarPlaces::pose`), rewriting its buffer in place.

### Units in motion (decided, #143)

The prototype has no units, so how they move is the game's decision. The rules apply every command
at once and so does the scene: territory, cover, stars and the HUD show the new state on the frame
the command is played, and input, legality, autosave and replay never wait. Only the figures of the
units a command touched lag behind for a moment, drawn by `cl-app` `motion.rs` from the rule events
while the static unit mesh leaves their tiles out. The constants live there.

| Question | Decision | Why |
|---|---|---|
| Path of a move | the walk the rules measured: `cl_rules::move_path`, the same breadth-first search as `reachable`, through the mover's own tiles and one step out | a straight chord would cross tiles the move never entered; reading the rules' own search keeps the drawn way and the legal range from ever disagreeing |
| Step | `STEP_MS` = 150 ms per tile, each step starting and ending at rest on a tile centre (smoothstep); the longest move (4 + 1 steps) takes 750 ms | reads as tile by tile rather than a slide, and a human's own move is over before the next tap |
| Height on the way | each tile's decided floor (`unit_floor`, #34); before crossing into a higher tile the figure rises to its floor by the border, after crossing into a lower one it settles once over it | over every tile the figure is at least that tile's floor, so it never cuts a crown, a roof or a castle |
| Facing on the way | the #34 facing, square to the ground under the figure: the normal blended between the two tiles' facets | the static rule, applied continuously, so a figure neither turns at a border nor faces anywhere new |
| Pixel lattice | heights in whole world pixels (`cl_noise::js::round`); each step travels a whole number of world pixels along the line between the two centres, lifted by whole pixels where that line runs below the curved ground (at most 1.5 WP, on `n = 2`) | the static units stand on whole-pixel floors; whole-pixel motion moves a figure pixel by pixel instead of shimmering between them |
| Recruit | `RECRUIT_MS` = 240 ms: the figure drops onto its floor from `RECRUIT_DROP_WP` = 8 WP above, accelerating | a piece set down on the board; no scaling, which would resample the pixel figure, and nothing rises through the cover |
| Upgrade | `UPGRADE_MS` = 300 ms: a hop of `UPGRADE_HOP_WP` = 4 WP, the rank changing at the top | the change of rank happens out of the cover and reads as one event; the figure lands as what it now is |
| Death | `DEATH_MS` = 300 ms: the figure sinks by its floor and its own height, accelerating, out of sight | the ground and the cover hide it as it goes, no fade (the pixel look has no translucency) |
| Capture | the taken unit (`UnitDied { cause: Captured }`, reported before the taker's `UnitMoved`) stands until the taker arrives, then sinks under it | the rules' event order, shown: the taker removes it by arriving, not before |
| Stars | a star whose unit is on its way rides with the figure; a recruit's star waits until the recruit drops in | the star belongs to the unit, and a star over an empty tile would point at nothing |
| Selection and range | the selection ring and the range preview mark the tile the state has the unit on (a moved unit's destination) from the frame the move is played | they show where the next tap acts, and input never waits for a figure to arrive |
| Interruption | a new command shows the end of the running animations at once, then animates its own; any other change of the world (an edit, an undo, a replay seek, closing the replay, a new world) jumps. Within one batch of several commands (a replay frame that played more than one) a unit arriving on or dropping onto a tile waits until the figure that was there has left it or gone down, and a taker until its victim has arrived | state is never behind, so finishing early loses nothing, and a fast player is never slowed down |
| Opponent turns | each act plays inside the window the camera follow (R-TURN-04) shows its tile in, from the start of the glide to the end of the pause, shortened to fit; at full speed a stop's window is its glide (250–900 ms, none for a tile already under the camera) and the 450-ms pause, so a move plays whole unless the turn is busy | the animation ends with the follow's per-turn budget (8 s), so a busy turn plays faster, never longer; units that starve at the end of the turn go down after its last stop |
| Replay | autoplay animates what it plays; seeking, stepping and loading jump | autoplay is watching a match; a seek is navigation |
| Reduced motion | no animation: every change shows at once, and switching it on mid-animation shows the end | the system's setting, as the clocks and the follow take it |

