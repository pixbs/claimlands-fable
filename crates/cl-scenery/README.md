# cl-scenery

## Purpose
Everything visible on and around the planet as plain `MeshData`, computed from a `WorldSnapshot`,
the hex sphere and its frames. Each builder is a pure function; the app decides when to rebuild
which one. Ported from prototype sections 4, 4b, 4c, 4d, the cloud shell, the atmosphere, the
territory outline and the space pass, plus the capital castle, the unit markers and the
availability star of the approved reference pack (`reference/designs/`, #57), which the prototype
does not have.

## Public API
| Builder | Prototype | Status |
|---|---|---|
| `build_atmosphere(&sphere, px)` | `buildAtmosphere` | ported |
| `build_cloud_shell(&sphere, &frames, px)` | `buildCloudShell` | ported |
| `build_clouds(&sphere, &frames, px)` -> `Clouds` (the shared shell plus a `Deck` per cloud layer: scale, tone, draw order), `hole_rest()`, `hole_at(camera_distance)` | `buildClouds`, the see-through half of `stepSky` | ported |
| `build_terrain(&sphere, &frames, &snapshot, &atlas)` -> `Terrain` (fans, cliff wedges, surf, edge ribbons, `face_tile`, `wall_tile`, `vertex_start`/`vertex_count`) | `buildMesh` | ported |
| `build_fields(&sphere, &frames, &snapshot, px)` -> `Option<Fields>` (surface, posts, zone/parcel/fence counts) | `buildFields` | ported |
| `build_forest(&sphere, &frames, &snapshot, px, seed)` -> `Option<Forest>` (crowns and understory discs in one mesh, plus zone, tile and crown counts) | `buildForest` | ported |
| `cover_zones`, `zone_frame`, `ZoneFrame::{to2, to3, to2e, to3e}`, `ring_normal` | `coverZones`, `zoneFrame`, `ringNormal` | ported |
| `poly`: `clip_half`, `clip_to_hull`, `trim_convex`, `dedupe`, `mitre_offset`, `parcel_split`, `poly_area`, `poly_thickness`, `hull_at` | the 2D convex polygon kit | ported |
| `build_houses(&sphere, &frames, &snapshot, px, seed)` -> `Option<Houses>` (every house and wing in one mesh, plus zone, tile, house and wing counts) | `buildHouses` | ported |
| `build_capitals(&sphere, &frames, &snapshot, px)` -> `Option<Capitals>` (one mesh, and per castle its tile, plan, seed variant, banner vertex range, base and up); `Capitals::retint(&snapshot)`, `Capitals::top(tile)` (pole top, for the star), `capital_refresh(&before, &after)` -> `CapitalRefresh` | `capital.js` (design pack) | ported |
| `generate(seed, Selection)` -> `Option<Plan>`, `validate`, `inside`, `overlap`, `castle_hash`; `castle_parts(&plan)` -> `Vec<Part>`; `capital_plan`, `capital_seed`, `banner_tone`, `CASTLE_TOP_MAX_WP` (14 WP, the highest pole top) | `capital-layout.js`, the part list of `capital.js` | ported |
| `build_units(&snapshot, &frames, &look)` -> `MeshData`: every unit figure, `face_tile` per triangle; `build_units_except(…, except)` leaves out the tiles an animation draws itself; `Figure::new(kind, &look, owner)` and `Figure::place(&mut mesh, &stand, lift, px, tile)`, which `build_units` itself uses, and `Stand::on(&frames, id)` / `Stand::at(point, normal)` for a figure anywhere on its way; `UnitLook` (pawn look A/B, faction tints), `cover_top`, `unit_floor`, `unit_height`, `subject_top` | `reference/designs/pawn-a.js`, `pawn-b.js`, `warrior.js`, `knight.js` | ported |
| `build_stars(&snapshot, &frames, &look, capitals, mount, seconds)` -> `MeshData`: one star per R-UI-01/R-UI-02 tile, turned for one frame; the same split in two for a per-frame turn: `StarPlaces::place(&snapshot, &frames, &look, capitals)` once per change, then `StarPlaces::pose(mount, seconds, &mut mesh)` every frame into a reused mesh (same vertex count for every pose, `vertex_count`, `tiles`), or `StarPlaces::pose_with(…, shift)` to move single stars with their unit or leave them out; `StarClock`, `star_spin`, `star_lift` | `reference/designs/star.js` | ported |
| `build_border(&sphere, &frames, &snapshot)` (outline ribbons, positions only), `cover_lift(&frames, &snapshot, tile)`, `hover_ring(&sphere, &frames, &snapshot, tile)` -> one `[f32; 3]` per corner for a line loop, `paint_tile(&mut terrain, &snapshot, tile)` (one tile whose owner changed) / `paint_territory(&mut terrain, &snapshot)` (every tile, after a terrain rebuild) / `territory_tint(owned)`, `TERRITORY_COLOR`, `HOVER_COLOR` | `rebuildBorder`, `coverLift`, `setRing`, `paintTile` | ported |
| `build_space(w, h)` -> `Space` (vignette, star quads, `Star` list), `step_stars(&mut colors, &list, t)` | `buildSpace`, `stepStars` | ported |
| `pick(&Ray, &terrain)` -> `Option<TileId>`, `Ray::new(origin, direction)` (planet space) | `pickTile`: `Raycaster.intersectObjects([mesh, walls])`, then `faceTile` / `wallTile` | ported |
| `Shell` | radius plus mesh, for shells whose radius the app needs | ported |

## Invariants
- Builders read `WorldSnapshot`, never `GameState`.
- Positions are `f64` until the final `f32` push; triangle order is the prototype's, so the
  `sha256_f32` of a builder's output equals the fixture's.
- Every mesh passes `MeshData::validate()`. The edge ribbons carry positions only: they are drawn
  unlit and need no normals.
- Corner displacement along a coast is a property of the corner, not of the tile asking for it, so
  both tiles meeting there place the wedge foot at the same point and the coastline cannot crack.
- Cover is laid out per zone and only then cut along the hex borders, so a field straddling a tile
  border keeps one crop, one furrow direction and one texture phase and shows no seam.
- Cover vertices are lifted along the ray through the point, never along a tile normal: two facets
  agree on their shared edge, so both tiles land on the identical vertex. Lifting along each tile's
  own normal left a step of about 0.22 px at every seam.
- A wood is the exception to the cutting: crowns are never clipped to their tile, so the treeline
  spills past the hex border and the silhouette stays organic. A house is the same: it stands
  wherever its plot centre lands and keeps its full footprint.
- A village takes its wall tone per zone and its plot grid from the zone frame, so a settlement
  spanning several tiles is one street layout in one material rather than a tile's worth each.
- The cloud decks share one shell and differ only by a uniform scale, so they stay exactly
  concentric however the shell is built and the GPU holds the geometry once. Deck `k` stands
  `k * CLOUD_LIFT_PX` above the first.
- The see-through hole rests shut (`HOLE_REST_OPEN` is 1), so a deck costs its fragment nothing
  until something opens the cap. Its cosines go through `cl_noise::js::cos`, not `libm`, because
  the prototype's values come from V8's `Math.cos`.
- `hole_at` tracks the camera's distance, not a clock: the opening widens and deepens together as
  the camera closes in. Its window (6.0 down to 5.0) sits almost at full zoom-out on purpose — the
  camera opens at 3.3, so the hole is already open on the first frame. A deck with the hole left
  shut reads as a solid blanket, which is what the prototype shows only at the top of the range.
- A claimed tile is outlined only where its neighbour has a different owner (or none), so one
  faction's connected land reads as one shape; where two factions meet, both draw their side. The
  outline rides `cover_lift` above the facet, the hover ring 15 % higher still (at least 0.4 % of
  the radius). A capital lifts over its castle: `CASTLE_TOP_MAX_WP` world pixels (in the global `px`,
  which outgrows a small tile's texel) plus the usual 1.5 texels of headroom.
- Territory never rebuilds the terrain: `paint_tile` rewrites one tile's ground vertex colours in
  place through `vertex_start` / `vertex_count`, and only the border mesh is rebuilt. A rebuilt
  terrain comes out white, so `paint_territory` repaints every tile after it.
- Units and stars come from the supplemental reference pack, not the frozen prototype, so they have
  no fixtures; their dimensions are the pack's world-pixel numbers, scaled by `frames.px` and stood
  square to the tile's facet, facing the `+y` pole.
- A unit stands at `ceil(cover_top) + 2` world pixels whatever the cover. `cover_top` is an upper
  bound read off the cover builders' constants, not a measurement of one world, so every unit on a
  kind of cover stands at the same height and never cuts into a crown, a chimney or a fence post
  of its own tile. A crown spilling over from a neighbouring wood is not counted, as in the pack.
- The star's centre is `ceil(subject_top) + 2 + 3` world pixels up, where the subject is the unit
  if one stands there (a unit on its own capital tops the stack, so one star shows for either flag)
  and otherwise the capital's own castle: its real pole top from `Capitals::top`, or, without
  built castles, `CAPITAL_TOP_WP`, which is the castle builder's tight `CASTLE_TOP_MAX_WP` (14 WP).
- The star is the one builder that takes the camera: `mount * rotationY(seconds * 2π / 8)`, rebuilt
  per frame. Nothing in it reads a clock or a random stream; the app owns `StarClock`, which holds
  still under reduced motion.
- Picking answers what three r128's raycaster answers: `f32` positions widened to `f64`,
  front faces only (both materials are `FrontSide`), nearest hit by distance, and on a tie the
  ground before the walls and the earlier triangle before the later. A cliff resolves to the tile
  on top. The bounding-sphere test only saves work.
- The backdrop is the one builder in clip space rather than world space, and the one whose input is
  the render target rather than the world: its stars are quads snapped to the render-pixel lattice,
  so a new target size means a new star field. The prototype's plane is indexed and `MeshData` is
  not, so the vignette's 15 × 15 grid is expanded into the same plain triangle list as everything
  else; the fixture is compared through the plane's index.

- A castle's plan is a function of the world seed, the tile id and the tile's outline, never of the
  owner, the turn or a clock. An owner change rewrites the banner's vertex colours in place
  (`Capitals::retint`) and leaves every position untouched; a capital appearing, vanishing or
  changing level rebuilds the mesh (`capital_refresh` says which).
- The castle generator is the reference's bit for bit (FNV-1a over UTF-16, Mulberry32, draw order,
  64 retries, family choice). The game's seed contract sits outside it: a capital tries
  `"<seed>:<tile>"`, then `"<seed>:<tile>:1"`, … and keeps the first plan whose footprints stand
  0.5 WP inside its own tile outline, because the planet's hexagons are not the reference's
  regular hex (the apothem falls to about 7.2 WP next to a pentagon, against 9.8).
- Castle dimensions are world pixels times the global `px`, like every other cover, and its `x`
  axis points at the tile's first corner before the plan's 60-degree turn, so the reference
  hex's corners land on the tile's corners.
- Every castle face is wound outward and the pennant is emitted once per side, so the castles draw
  with the back-face-culled Lambert material; the reference's `DoubleSide` is not needed.
- Stray forest bushes never root on a capital tile, where they would grow through a castle wall;
  crowns rooted in the wood still spill over the border as in the prototype.
- The capital's star is `build_stars`' star, given the castles: its centre stands
  `ceil(pole top) + 2 + 3` WP over the facet, two pixels of air over that castle's own banner.

## Testing
`tests/fixtures.rs` compares each ported builder with `fixtures/scenery/*.json`: vertex counts, the
exact `sha256` of the little-endian `f32` bytes, and the first 64 floats for readable diffs.
Farmland, the wood and the villages also have their zone, parcel, fence, tile, crown, house and wing
counts pinned, and their constants are checked against `fixtures/constants.json`. The cloud stack is
pinned against `fixtures/scenery/clouds-n8.json` — shell radius, tile count, and per deck the scale
to the bit, the draw order, the tint, `alphaTest`, the sides and the resting hole angles. `uFocus`
is not compared: the harness's `Vector3` shim drops its arguments, so the fixture records `(0,0,0)`
where the prototype passes `(0,0,1)`, and pinning it would pin the shim. The backdrop is compared
float for float at both fixture sizes — vignette, star quads, the whole `Star` list, and the star
colours after two flicker steps. The territory outline is pinned against `n4-s31676-border.json`
(exact hash, plus `coverLift` for every tile to the bit) and the hover ring against
`n4-s31676-ring.json` (a pentagon and a wooded tile). A test checks the fixture's `owned` list
against that world's land: the prototype keeps one world per frequency, so a harness that builds
another n = 4 world last would otherwise take them in the wrong world unnoticed. The polygon kit and the zone machinery carry unit tests on hand-made
shapes, where the expected answer can be read off by hand.
`src/shells.rs` also checks the cloud shell against the sky it carries: every tile's deck texel,
read through the shell's `v` and the texture's upload order, must be the image row generated at
that tile's latitude. The shell and the sky each match their fixtures alone; this is the check that
they meet the right way up.
Units and stars are tested on counts and placement: each figure's approved height and triangle
count, Pawn A's cap meeting the skin at 6 without overlap, the shield's inward 20-degree turn, a
unit's floor and top over every cover, the cover bounds against forests, villages and farmland
grown for 24 seeds at three frequencies, the capital star's anchor, R-UI-01/R-UI-02 visibility, and
the star's orientation at 0, 2, 4 and 8 seconds on two camera mounts, and a pose into a used mesh
equal to a fresh `build_stars` without reallocating; `Figure::place` on `Stand::on` together with
`build_units_except` equal to `build_units`, `Stand::at` of a tile's own point and normal equal to
`Stand::on`, and `pose_with` moving or leaving out single stars and equal to `pose` with no shift.
`tests/pick.rs` picks on the three fixture worlds, whose geometry it first pins to the prototype's
hashes: a ray down through every tile centre returns that tile, a ray square onto every cliff
triangle returns the tile above it, and 4000 camera rays per world agree with an independent
plane-then-inside intersection; rays from the centre or facing away pick nothing. It also holds a pick at n = 12 with a coast on half the edges under
1 ms. The harness stubs three's `Raycaster`, so there is no pick fixture; parity rests on the
pinned geometry and on `pick.rs` following `Ray.intersectTriangle` and `Mesh.raycast` step for
step, with the culling, tie and degenerate cases unit-tested.

`tests/designs.rs` compares the capital port with `fixtures/designs/capital.json`, extracted from
the design pack by `reference/harness/designs.mjs`: 284 complete plans over every family selection
and seeds that exercise the UTF-16 hash, family and attempt for 1,000 seeds per selection, and the
viewer's own list of boxes and pennant for 40 castles, all compared exactly. Unit tests in
`capitals.rs` place castles on every tile of `n = 4` and `n = 8` worlds and check that each stands on
its facet, 0.5 WP inside its own outline, below its pole top, with `build_stars`' capital star at `ceil(pole top) + 5`; that retint
touches only banner vertices; that `capital_refresh` names the right work; and they pin the mesh
hash of six castles covering every family, a pentagon and fallen-back seed variants.

## Non-goals
GPU resources, materials and shaders (`cl-render`), gameplay.
