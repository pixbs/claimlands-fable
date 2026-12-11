//! Capitals: one procedurally composed castle per capital tile, a port of the approved design in
//! `reference/designs/capital.js` (decided in #57). The prototype has no capital; this is a
//! deliberate addition to it, drawn in the prototype's flat-shaded vertex-colour style.
//!
//! A castle is built in two steps. [`castle_parts`] turns a [`Plan`] into the reference's exact
//! list of boxes and the one pennant, in world pixels on the castle's own plane; the fixture pins
//! that list against the reference viewer. [`build_capitals`] then turns every part into triangles
//! in the tile's frame, scaled by the world pixel. The plan is a function of the world seed, the
//! tile id and the tile's outline, so an owner change only recolours the banner and never moves a
//! stone.

use std::ops::Range;

use cl_hexsphere::{Frames, HexSphere, facet_plane};
use cl_model::{Cover, Faction, MeshData, TileId, WorldSnapshot, hex_rgb};
use cl_noise::js;
use cl_noise::vec::{V3, add, cross, dot, mul, norm, sub};

use crate::castle::{CASTLE_INSET, Plan, Selection, WALL_WP, generate};
use crate::zones::ring_normal;

/// Walls, towers, merlons and the gate lintel.
pub const CASTLE_STONE: &str = "#e7ddc8";
/// The recessed roof inside the battlements.
pub const CASTLE_RECESS: &str = "#a99b7e";
/// Windows and the keep door.
pub const CASTLE_OPENING: &str = "#453227";
/// The banner pole.
pub const CASTLE_POLE: &str = "#665034";
/// Banner cloth per faction, indexed by [`Faction::index`]: red, yellow, green, blue. These are the
/// reference viewer's banner choices, the same four the units wear; the prototype has no faction
/// colours of its own.
pub const BANNER_TONES: [&str; 4] = crate::units::FACTION_TINTS;
/// Banner of a capital that has no owner, which a valid snapshot never holds: the reference's
/// default blue, so a broken snapshot still draws rather than panics.
pub const BANNER_UNOWNED: &str = "#4c92b2";
/// Thickness of the decal boxes (roof recess, windows, door) and how far they stand off the
/// surface they sit on, in world pixels. Large enough to keep them out of the wall's depth, small
/// enough to read as paint.
pub const CASTLE_EPS: f64 = 0.015;
/// A merlon is a cube this size, a window this square, and a lintel at least this tall, in world
/// pixels.
pub const MERLON_WP: f64 = 1.0;
/// Thickness of the banner pole, in world pixels.
pub const POLE_WP: f64 = 1.0;
/// The keep door is this square, in world pixels.
pub const DOOR_WP: f64 = 2.0;
/// Clear height under the gate lintel, in world pixels.
pub const GATE_HEADROOM: f64 = 2.0;
/// Lowest window sill, in world pixels: low buildings still show a window above the door line.
pub const WINDOW_SILL_MIN: f64 = 2.0;
/// How far a window sits below the roof line, in world pixels.
pub const WINDOW_DROP: f64 = 3.0;
/// Pitch of merlons along a battlement, in world pixels: one merlon, one gap.
pub const MERLON_PITCH: f64 = 2.0;
/// The banner outline before it is mirrored to its side of the pole: a 4 × 3 WP pennant with a
/// notch cut 1 WP into its fly end, hanging down from the pole top.
pub const PENNANT: [[f64; 2]; 5] = [
    [0.0, 0.0],
    [4.0, 0.0],
    [3.0, -1.5],
    [4.0, -3.0],
    [0.0, -3.0],
];
/// Highest point any castle reaches, the pole top, in world pixels above its facet: the tallest
/// keep is 8 WP in every family, the pole stands 1 WP above it and is at most 5 WP long. The units
/// and availability stars over a capital stand on this bound (`CAPITAL_TOP_WP`), so every capital
/// carries them at one height.
pub const CASTLE_TOP_MAX_WP: f64 = 14.0;

/// Seed strings a capital tile tries, in order, for a plan that fits its own outline.
pub const TILE_FIT_TRIES: u32 = 64;

/// How far a window test probes beyond a wall to see whether a neighbour covers it, in world
/// pixels, and the slack it allows the neighbour's edge. Both are the reference's.
const PROBE: f64 = 0.2;
const PROBE_SLACK: f64 = 0.01;
/// Merlon loops compare running half-pixel sums against their ends; this keeps the last merlon.
const LOOP_SLACK: f64 = 0.001;

/// The material a part is drawn in.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Tone {
    /// [`CASTLE_STONE`].
    Stone,
    /// [`CASTLE_RECESS`].
    Recess,
    /// [`CASTLE_OPENING`].
    Opening,
    /// [`CASTLE_POLE`].
    Pole,
    /// The owner's entry in [`BANNER_TONES`].
    Banner,
}

/// One piece of a castle, in world pixels on the castle plane before its turn.
#[derive(Debug, Clone, PartialEq)]
pub enum Part {
    /// An axis-aligned box: `at` is its centre, `size` its extent along `x`, `y`, `z`.
    Box {
        /// Centre.
        at: [f64; 3],
        /// Extent.
        size: [f64; 3],
        /// Material.
        tone: Tone,
    },
    /// The banner: [`PENNANT`] mirrored to the side it flies to, flat in the `x`–`y` plane,
    /// translated to `at`, seen from both sides and drawn in [`Tone::Banner`].
    Pennant {
        /// Translation: the pole's edge at the pole top.
        at: [f64; 3],
        /// The outline, corner for corner with [`PENNANT`].
        points: [[f64; 2]; 5],
    },
}

/// One castle as placed on the planet.
#[derive(Debug, Clone, PartialEq)]
pub struct Castle {
    /// The capital tile it stands on.
    pub tile: TileId,
    /// Its composition.
    pub plan: Plan,
    /// The [`capital_seed`] variant that composed it.
    pub variant: u32,
    /// The banner's vertices in [`Capitals::surface`]: the only ones a retint touches.
    pub banner: Range<usize>,
    /// Ground point at the tile centre, on the facet.
    pub base: V3,
    /// Away from the planet: the facet normal.
    pub up: V3,
}

/// Every castle of one world in a single mesh.
#[derive(Debug, Clone, PartialEq)]
pub struct Capitals {
    /// Stone, openings, poles and banners, flat-shaded with vertex colours and no texture.
    pub surface: MeshData,
    /// One entry per capital tile, in tile id order.
    pub castles: Vec<Castle>,
}

/// What a snapshot change asks of the capital mesh.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CapitalRefresh {
    /// Nothing a castle shows changed.
    Keep,
    /// Only owners changed: [`Capitals::retint`] the banners, keep the geometry.
    Retint,
    /// A capital appeared, vanished or moved with its ground: [`build_capitals`] again.
    Rebuild,
}

/// The layout seed of the capital on `tile`, try `variant`: `"<seed>:<tile>"` first, then
/// `"<seed>:<tile>:<variant>"`. Owner, turn and time are deliberately absent, so a castle keeps
/// its shape for the whole match.
pub fn capital_seed(world_seed: u32, tile: TileId, variant: u32) -> String {
    if variant == 0 {
        format!("{world_seed}:{}", tile.0)
    } else {
        format!("{world_seed}:{}:{variant}", tile.0)
    }
}

/// The reference's castle, part by part, in the order `capital.js` adds them: every building,
/// every wall, the gate lintel and its merlons, the keep door, then the pole and its pennant.
pub fn castle_parts(plan: &Plan) -> Vec<Part> {
    let mut out = Vec::new();
    let mut part = |x: f64, y: f64, z: f64, w: f64, h: f64, d: f64, tone: Tone| {
        if w > 0.0 && h > 0.0 && d > 0.0 {
            out.push(Part::Box {
                at: [x, y + h / 2.0, z],
                size: [w, h, d],
                tone,
            });
        }
    };
    let eps = CASTLE_EPS;
    let solids: Vec<_> = plan
        .buildings
        .iter()
        .map(|b| b.block)
        .chain(plan.walls.iter().copied())
        .collect();
    // Whether something other than building `except` stands at `(x, z)` up to height `y`, so a
    // window there would open into it.
    let occupied = |x: f64, z: f64, y: f64, except: usize| {
        solids.iter().enumerate().any(|(i, b)| {
            i != except
                && (x - b.x).abs() < b.w / 2.0 + PROBE_SLACK
                && (z - b.z).abs() < b.d / 2.0 + PROBE_SLACK
                && b.h + MERLON_WP > y
        })
    };

    for (bi, b) in plan.buildings.iter().map(|b| b.block).enumerate() {
        part(b.x, 0.0, b.z, b.w, b.h, b.d, Tone::Stone);
        // The recess fills the roof inside the ring of merlons.
        part(
            b.x,
            b.h + eps,
            b.z,
            b.w - 2.0 * MERLON_WP,
            eps,
            b.d - 2.0 * MERLON_WP,
            Tone::Recess,
        );
        // Battlements: merlons every other pixel along the front and back, then down the sides
        // between the corners those already hold.
        let ex = (b.w - MERLON_WP) / 2.0;
        let ez = (b.d - MERLON_WP) / 2.0;
        let mut x = -ex;
        while x <= ex + LOOP_SLACK {
            for s in [-1.0, 1.0] {
                let m = MERLON_WP;
                part(b.x + x, b.h, b.z + s * ez, m, m, m, Tone::Stone);
            }
            x += MERLON_PITCH;
        }
        let mut z = -ez + MERLON_PITCH;
        while z < ez - LOOP_SLACK {
            for s in [-1.0, 1.0] {
                let m = MERLON_WP;
                part(b.x + s * ex, b.h, b.z + z, m, m, m, Tone::Stone);
            }
            z += MERLON_PITCH;
        }
        let wy = WINDOW_SILL_MIN.max(b.h - WINDOW_DROP);
        for s in [-1.0, 1.0] {
            if !occupied(b.x + s * (b.w / 2.0 + PROBE), b.z, wy, bi) {
                part(
                    b.x + s * (b.w / 2.0 + eps),
                    wy,
                    b.z,
                    eps,
                    MERLON_WP,
                    MERLON_WP,
                    Tone::Opening,
                );
            }
            if !occupied(b.x, b.z + s * (b.d / 2.0 + PROBE), wy, bi) {
                part(
                    b.x,
                    wy,
                    b.z + s * (b.d / 2.0 + eps),
                    MERLON_WP,
                    MERLON_WP,
                    eps,
                    Tone::Opening,
                );
            }
        }
    }
    for w in &plan.walls {
        part(w.x, 0.0, w.z, w.w, w.h, w.d, Tone::Stone);
        let horizontal = w.w > w.d;
        let length = if horizontal { w.w } else { w.d };
        // One merlon per pitch, centred on the wall; never fewer than one.
        let count = ((length + MERLON_WP) / MERLON_PITCH).floor().max(1.0) as u32;
        for i in 0..count {
            let t = (f64::from(i) - f64::from(count - 1) / 2.0) * MERLON_PITCH;
            let (dx, dz) = if horizontal { (t, 0.0) } else { (0.0, t) };
            let m = MERLON_WP;
            part(w.x + dx, w.h, w.z + dz, m, m, m, Tone::Stone);
        }
    }
    if let Some(g) = plan.gate {
        // The lintel spans the opening above the headroom; a merlon stands over each jamb.
        part(
            g.x,
            GATE_HEADROOM,
            g.z,
            g.gap,
            (g.h - GATE_HEADROOM).max(MERLON_WP),
            WALL_WP,
            Tone::Stone,
        );
        // Over the jambs, one merlon either side of the opening's middle.
        for dx in [-1.0, 1.0] {
            let m = MERLON_WP;
            part(
                g.x + dx,
                (GATE_HEADROOM + MERLON_WP).max(g.h),
                g.z,
                m,
                m,
                m,
                Tone::Stone,
            );
        }
    }
    let k = plan.keep().block;
    part(
        k.x,
        eps,
        k.z + k.d / 2.0 + eps,
        DOOR_WP,
        DOOR_WP,
        eps,
        Tone::Opening,
    );
    let f = plan.flag;
    part(f.x, f.y, f.z, POLE_WP, f.pole, POLE_WP, Tone::Pole);
    out.push(Part::Pennant {
        at: [f.x + f.direction * (POLE_WP / 2.0), f.top(), f.z],
        points: PENNANT.map(|p| [p[0] * f.direction, p[1]]),
    });
    out
}

/// The banner colour of a capital owned by `owner`.
pub fn banner_tone(owner: Option<Faction>) -> &'static str {
    owner.map_or(BANNER_UNOWNED, |f| BANNER_TONES[f.index()])
}

fn rgb(hex: &str) -> [f32; 3] {
    let c = hex_rgb(hex);
    [
        f32::from(c[0]) / 255.0,
        f32::from(c[1]) / 255.0,
        f32::from(c[2]) / 255.0,
    ]
}

/// A castle's orthonormal frame on its tile: `ax` and `az` are the plan's `x` and `z` after its
/// turn, `up` is the facet normal, and `px` is one world pixel.
struct Frame {
    base: V3,
    ax: V3,
    up: V3,
    az: V3,
    px: f64,
}

impl Frame {
    fn at(&self, p: [f64; 3]) -> V3 {
        add(
            self.base,
            mul(
                add(
                    mul(self.ax, p[0]),
                    add(mul(self.up, p[1]), mul(self.az, p[2])),
                ),
                self.px,
            ),
        )
    }

    /// Appends one flat polygon as a fan, wound so it faces `out`.
    fn face(mesh: &mut MeshData, ring: &[V3], c: [f32; 3], out: V3) {
        let n = ring_normal(ring);
        let flip = dot(n, out) < 0.0;
        let n = if flip { mul(n, -1.0) } else { n };
        // Reversed as ring[0], ring[n-1], …, ring[1]: the fan keeps its apex, which a concave
        // outline (the pennant's notch) needs at its reflex corner.
        let at = |i: usize| {
            ring[if flip {
                (ring.len() - i) % ring.len()
            } else {
                i
            }]
        };
        for i in 1..ring.len() - 1 {
            for p in [at(0), at(i), at(i + 1)] {
                mesh.push_vertex(p, n);
                mesh.colors.extend(c);
            }
        }
    }

    fn part(&self, mesh: &mut MeshData, part: &Part, tone: impl Fn(Tone) -> [f32; 3]) {
        match part {
            Part::Box { at, size, tone: t } => {
                let c = tone(*t);
                let h = [size[0] / 2.0, size[1] / 2.0, size[2] / 2.0];
                let q = |sx: f64, sy: f64, sz: f64| {
                    self.at([at[0] + sx * h[0], at[1] + sy * h[1], at[2] + sz * h[2]])
                };
                // BoxGeometry's face order: +x, -x, +y, -y, +z, -z.
                for (axis, s) in [
                    (0, 1.0),
                    (0, -1.0),
                    (1, 1.0),
                    (1, -1.0),
                    (2, 1.0),
                    (2, -1.0),
                ] {
                    let ring = match axis {
                        0 => [
                            q(s, -1.0, -1.0),
                            q(s, 1.0, -1.0),
                            q(s, 1.0, 1.0),
                            q(s, -1.0, 1.0),
                        ],
                        1 => [
                            q(-1.0, s, -1.0),
                            q(1.0, s, -1.0),
                            q(1.0, s, 1.0),
                            q(-1.0, s, 1.0),
                        ],
                        _ => [
                            q(-1.0, -1.0, s),
                            q(1.0, -1.0, s),
                            q(1.0, 1.0, s),
                            q(-1.0, 1.0, s),
                        ],
                    };
                    let out = mul([self.ax, self.up, self.az][axis], s);
                    Self::face(mesh, &ring, c, out);
                }
            }
            Part::Pennant { at, points } => {
                let c = tone(Tone::Banner);
                // The notch corner is the outline's one reflex corner and sees every other corner,
                // so a fan from it is a valid triangulation; a fan from anywhere else covers the
                // notch.
                let reflex = 2;
                let ring: Vec<V3> = (0..points.len())
                    .map(|i| {
                        let p = points[(reflex + i) % points.len()];
                        self.at([at[0] + p[0], at[1] + p[1], at[2]])
                    })
                    .collect();
                for s in [1.0, -1.0] {
                    Self::face(mesh, &ring, c, mul(self.az, s));
                }
            }
        }
    }
}

/// Where a castle stands on its tile: the facet point under the tile centre, the facet normal, and
/// the tile's first-corner axis `e1` with `e3 = e1 × up` completing a right-handed frame, the
/// reference's `x`, `y`, `z`. The reference hex is symmetric about its `x` axis, so with `x` on `e1`
/// its corners fall on the tile's corners.
struct Site {
    base: V3,
    up: V3,
    e1: V3,
    e3: V3,
    /// The tile's own outline on the facet, in world pixels along `(e1, e3)`.
    hull: Vec<[f64; 2]>,
}

fn site(sphere: &HexSphere, frames: &Frames, id: TileId, px: f64) -> Site {
    let t = sphere.tile(id);
    let tf = &frames.tiles[id.index()];
    let plane = facet_plane(t, tf);
    let base = mul(t.center, plane.d * tf.radius / dot(t.center, plane.n));
    let up = tf.normal;
    let e1 = norm(sub(t.e1, mul(up, dot(t.e1, up))));
    let e3 = cross(e1, up);
    let hull = t
        .corners
        .iter()
        .map(|&c| {
            let d = sub(mul(c, tf.radius), base);
            [dot(d, e1) / px, dot(d, e3) / px]
        })
        .collect();
    Site {
        base,
        up,
        e1,
        e3,
        hull,
    }
}

/// `(cos, sin)` of a plan's turn. three.js `rotation.y` maps `(x, z)` to
/// `(x cos + z sin, -x sin + z cos)`.
fn turn(plan: &Plan) -> (f64, f64) {
    (js::cos(plan.angle), js::sin(plan.angle))
}

/// How far the nearest footprint corner of `plan` stands inside `hull`, in world pixels; negative
/// when a building or wall crosses the outline.
fn fit_margin(plan: &Plan, hull: &[[f64; 2]]) -> f64 {
    let (c, s) = turn(plan);
    // Signed area: the outline's winding decides which side of each edge is inward.
    let area: f64 = (0..hull.len())
        .map(|k| {
            let (a, b) = (hull[k], hull[(k + 1) % hull.len()]);
            a[0] * b[1] - b[0] * a[1]
        })
        .sum();
    let side = area.signum();
    let mut worst = f64::INFINITY;
    for b in plan.buildings.iter().map(|b| &b.block).chain(&plan.walls) {
        for x in [b.x - b.w / 2.0, b.x + b.w / 2.0] {
            for z in [b.z - b.d / 2.0, b.z + b.d / 2.0] {
                let q = [x * c + z * s, -x * s + z * c];
                for k in 0..hull.len() {
                    let (a, e) = (hull[k], hull[(k + 1) % hull.len()]);
                    let edge = [e[0] - a[0], e[1] - a[1]];
                    let cross = edge[0] * (q[1] - a[1]) - edge[1] * (q[0] - a[0]);
                    worst =
                        worst.min(side * cross / (edge[0] * edge[0] + edge[1] * edge[1]).sqrt());
                }
            }
        }
    }
    worst
}

/// The plan of the capital on `tile` and the [`capital_seed`] variant that composed it.
///
/// The reference keeps every footprint [`CASTLE_INSET`] inside a regular hex, but the planet's
/// hexagons are not regular: near a pentagon a tile's apothem shrinks to about 7.2 world pixels
/// against the reference's 9.8, and a pentagon has one corner fewer. So the tile tries seed variants
/// in order and keeps the first plan that also stands [`CASTLE_INSET`] inside its own outline.
/// Each variant runs the reference generator unchanged. Should none of [`TILE_FIT_TRIES`] fit, the
/// plan that crosses the outline least stands. `None` only if no variant composes at all.
pub fn capital_plan(
    sphere: &HexSphere,
    frames: &Frames,
    world_seed: u32,
    tile: TileId,
    px: f64,
) -> Option<(Plan, u32)> {
    let hull = site(sphere, frames, tile, px).hull;
    let mut best: Option<(f64, Plan, u32)> = None;
    for variant in 0..TILE_FIT_TRIES {
        let Some(plan) = generate(&capital_seed(world_seed, tile, variant), Selection::Mixed)
        else {
            continue;
        };
        let margin = fit_margin(&plan, &hull);
        if margin >= CASTLE_INSET {
            return Some((plan, variant));
        }
        if best.as_ref().is_none_or(|b| margin > b.0) {
            best = Some((margin, plan, variant));
        }
    }
    best.map(|(_, plan, variant)| (plan, variant))
}

/// Castles for every capital of the world. `None` where the world has no capital at all.
///
/// `px` is one world pixel, `frames.px` in practice. Each castle stands on its tile's facet at the
/// tile centre, its plan's `x` axis toward the tile's first corner before the plan's own turn.
///
/// # Panics
/// If `snapshot`, `sphere` and `frames` disagree on the tile count.
pub fn build_capitals(
    sphere: &HexSphere,
    frames: &Frames,
    snapshot: &WorldSnapshot,
    px: f64,
) -> Option<Capitals> {
    assert_eq!(
        snapshot.tiles.len(),
        sphere.len(),
        "one tile state per tile"
    );
    assert_eq!(frames.tiles.len(), sphere.len(), "one frame per tile");
    let stone = rgb(CASTLE_STONE);
    let recess = rgb(CASTLE_RECESS);
    let opening = rgb(CASTLE_OPENING);
    let pole = rgb(CASTLE_POLE);

    let mut surface = MeshData::default();
    let mut castles = Vec::new();
    for id in snapshot.ids() {
        let state = snapshot.tile(id);
        if state.cover != Cover::Capital {
            continue;
        }
        let Some((plan, variant)) = capital_plan(sphere, frames, snapshot.seed, id, px) else {
            continue;
        };
        let at = site(sphere, frames, id, px);
        let (c, s) = turn(&plan);
        let frame = Frame {
            base: at.base,
            ax: sub(mul(at.e1, c), mul(at.e3, s)),
            up: at.up,
            az: add(mul(at.e1, s), mul(at.e3, c)),
            px,
        };
        let banner_rgb = rgb(banner_tone(state.owner));
        let mut banner = 0..0;
        for part in castle_parts(&plan) {
            let start = surface.vertex_count();
            frame.part(&mut surface, &part, |tone| match tone {
                Tone::Stone => stone,
                Tone::Recess => recess,
                Tone::Opening => opening,
                Tone::Pole => pole,
                Tone::Banner => banner_rgb,
            });
            if matches!(part, Part::Pennant { .. }) {
                banner = start..surface.vertex_count();
            }
        }
        castles.push(Castle {
            tile: id,
            plan,
            variant,
            banner,
            base: at.base,
            up: at.up,
        });
    }
    if castles.is_empty() {
        return None;
    }
    Some(Capitals { surface, castles })
}

impl Capitals {
    /// Top of the castle on `tile`, its pole top in world pixels above the facet; `None` where no
    /// castle stands. The availability star over the capital clears this (#34, `build_stars`).
    pub fn top(&self, tile: TileId) -> Option<f64> {
        self.castles
            .binary_search_by_key(&tile, |c| c.tile)
            .ok()
            .map(|i| self.castles[i].plan.flag.top())
    }

    /// Recolours every banner for the owners in `snapshot`. Positions, normals and every other
    /// colour stay as built.
    ///
    /// # Panics
    /// If `snapshot` has fewer tiles than a castle's id, which means it is another world.
    pub fn retint(&mut self, snapshot: &WorldSnapshot) {
        for castle in &self.castles {
            let c = rgb(banner_tone(snapshot.tile(castle.tile).owner));
            for v in castle.banner.clone() {
                self.surface.colors[v * 3..v * 3 + 3].copy_from_slice(&c);
            }
        }
    }
}

/// What the capital mesh needs after the world went from `before` to `after`.
///
/// A castle depends on the world seed, its tile id and its tile's level (which sets the shell it
/// stands on); its banner depends on the owner. Nothing else in the snapshot reaches it.
pub fn capital_refresh(before: &WorldSnapshot, after: &WorldSnapshot) -> CapitalRefresh {
    if before.seed != after.seed
        || before.frequency != after.frequency
        || before.tiles.len() != after.tiles.len()
    {
        return CapitalRefresh::Rebuild;
    }
    let mut retint = false;
    for (a, b) in before.tiles.iter().zip(&after.tiles) {
        let (ca, cb) = (a.cover == Cover::Capital, b.cover == Cover::Capital);
        if ca != cb || (ca && a.terrain != b.terrain) {
            return CapitalRefresh::Rebuild;
        }
        retint |= ca && a.owner != b.owner;
    }
    if retint {
        CapitalRefresh::Retint
    } else {
        CapitalRefresh::Keep
    }
}

#[cfg(test)]
#[allow(clippy::pedantic)]
mod tests {
    use super::*;
    use crate::castle::{Family, Role};
    use cl_hexsphere::compute_tile_frames;
    use cl_model::{Terrain, TileState};
    use cl_noise::vec::len;

    /// A land world of frequency `n` with a capital on every tile in `capitals`, owners cycling
    /// through the factions.
    fn world(n: u8, seed: u32, capitals: &[u32]) -> (HexSphere, Frames, WorldSnapshot) {
        let sphere = HexSphere::build(n);
        let mut snap = WorldSnapshot::new(n, seed);
        for t in &mut snap.tiles {
            *t = TileState::land();
        }
        for (i, &id) in capitals.iter().enumerate() {
            let t = snap.tile_mut(TileId(id));
            t.cover = Cover::Capital;
            t.owner = Faction::from_index(i % 4);
        }
        let frames = compute_tile_frames(&sphere, &snap.levels());
        (sphere, frames, snap)
    }

    fn all(n: u8) -> Vec<u32> {
        (0..cl_model::world::tile_count(n) as u32).collect()
    }

    fn vertex(m: &MeshData, i: usize) -> V3 {
        let p = &m.positions[i * 3..i * 3 + 3];
        [f64::from(p[0]), f64::from(p[1]), f64::from(p[2])]
    }

    fn triangles(parts: &[Part]) -> usize {
        parts
            .iter()
            .map(|p| match p {
                Part::Box { .. } => 12,
                Part::Pennant { points, .. } => 2 * (points.len() - 2),
            })
            .sum()
    }

    #[test]
    fn one_castle_per_capital_tile_in_id_order() {
        assert!(
            build_capitals(
                &HexSphere::build(3),
                &world(3, 9, &[]).1,
                &world(3, 9, &[]).2,
                0.01
            )
            .is_none()
        );
        let (sphere, frames, snap) = world(4, 31676, &[40, 3, 17]);
        let caps = build_capitals(&sphere, &frames, &snap, frames.px).unwrap();
        assert!(caps.surface.validate().is_ok());
        let ids: Vec<u32> = caps.castles.iter().map(|c| c.tile.0).collect();
        assert_eq!(ids, [3, 17, 40]);
        let mut tris = 0;
        for c in &caps.castles {
            let plan = generate(&capital_seed(31676, c.tile, c.variant), Selection::Mixed).unwrap();
            assert_eq!(c.plan, plan, "tile {}", c.tile.0);
            assert_eq!(
                capital_plan(&sphere, &frames, 31676, c.tile, frames.px),
                Some((plan.clone(), c.variant))
            );
            tris += triangles(&castle_parts(&plan));
            // Both faces of the pennant, three triangles each.
            assert_eq!(c.banner.len(), 18, "tile {}", c.tile.0);
        }
        assert_eq!(caps.surface.triangle_count(), tris);
        assert_eq!(caps.surface.colors.len(), caps.surface.positions.len());
        assert!(caps.surface.uvs.is_empty() && caps.surface.face_tile.is_empty());
    }

    #[test]
    fn layout_depends_on_world_seed_and_tile_only() {
        assert_eq!(capital_seed(63352, TileId(117), 0), "63352:117");
        assert_eq!(capital_seed(63352, TileId(117), 3), "63352:117:3");
        let (sphere, frames, snap) = world(4, 31676, &[3, 17]);
        let a = build_capitals(&sphere, &frames, &snap, frames.px).unwrap();
        assert_eq!(
            a,
            build_capitals(&sphere, &frames, &snap, frames.px).unwrap()
        );
        // Other owners and other affordability: the same stones in the same places.
        let mut other = snap.clone();
        other.tile_mut(TileId(3)).owner = Some(Faction::Green);
        other.tile_mut(TileId(17)).can_build = true;
        let b = build_capitals(&sphere, &frames, &other, frames.px).unwrap();
        assert_eq!(a.surface.positions, b.surface.positions);
        assert_eq!(a.surface.normals, b.surface.normals);
        // Another world seed composes other castles.
        let mut reseeded = snap.clone();
        reseeded.seed = 1234;
        let c = build_capitals(&sphere, &frames, &reseeded, frames.px).unwrap();
        assert_ne!(a.castles[0].plan, c.castles[0].plan);
    }

    #[test]
    fn every_family_appears_across_a_world() {
        let (sphere, frames, snap) = world(8, 63352, &all(8));
        let caps = build_capitals(&sphere, &frames, &snap, frames.px).unwrap();
        assert_eq!(caps.castles.len(), sphere.len(), "every seed composes");
        for f in [Family::A, Family::B, Family::C] {
            let k = caps.castles.iter().filter(|c| c.plan.family == f).count();
            assert!(
                k > sphere.len() / 6,
                "family {f:?} on {k} of {} tiles",
                sphere.len()
            );
        }
    }

    /// Height of `p` above the facet and its position on the tile plane, in world pixels.
    fn local(c: &Castle, e1: V3, e3: V3, px: f64, p: V3) -> (f64, [f64; 2]) {
        let d = sub(p, c.base);
        (dot(d, c.up) / px, [dot(d, e1) / px, dot(d, e3) / px])
    }

    #[test]
    fn castles_stand_on_their_facet_inset_inside_their_tile() {
        for n in [4u8, 8] {
            let (sphere, frames, snap) = world(n, 31676, &all(n));
            let px = frames.px;
            let caps = build_capitals(&sphere, &frames, &snap, px).unwrap();
            let mut start = 0;
            let mut worst = f64::INFINITY;
            for c in &caps.castles {
                let parts = castle_parts(&c.plan);
                let count = triangles(&parts) * 3;
                let range = start..start + count;
                start += count;
                let t = sphere.tile(c.tile);
                let tf = &frames.tiles[c.tile.index()];
                let e1 = norm(sub(t.e1, mul(c.up, dot(t.e1, c.up))));
                let e3 = cross(e1, c.up);
                let hull: Vec<[f64; 2]> = t
                    .corners
                    .iter()
                    .map(|&q| local(c, e1, e3, px, mul(q, tf.radius)).1)
                    .collect();
                let top = c.plan.flag.top();
                for v in range {
                    let (h, q) = local(c, e1, e3, px, vertex(&caps.surface, v));
                    assert!(
                        h > -1e-3 && h < top + 1e-3,
                        "n{n} tile {}: height {h}",
                        c.tile.0
                    );
                    if c.banner.contains(&v) {
                        continue; // cloth flies; the footprint rule is for what stands on the ground
                    }
                    for k in 0..hull.len() {
                        let a = hull[k];
                        let b = hull[(k + 1) % hull.len()];
                        let edge = [b[0] - a[0], b[1] - a[1]];
                        let l = (edge[0] * edge[0] + edge[1] * edge[1]).sqrt();
                        // Corners run counter-clockwise from outside; e3 points the other way
                        // round, so inward is to the right of each edge here.
                        let inward = (edge[0] * (q[1] - a[1]) - edge[1] * (q[0] - a[0])) / -l;
                        worst = worst.min(inward);
                    }
                }
            }
            assert_eq!(start, caps.surface.vertex_count());
            // Window and door decals stand up to 1.5 CASTLE_EPS proud of their wall.
            assert!(
                worst >= CASTLE_INSET - 2.0 * CASTLE_EPS,
                "n{n}: a castle vertex stands only {worst} WP inside its tile"
            );
        }
    }

    #[test]
    fn squeezed_tiles_fall_back_to_a_seed_variant_that_fits() {
        let (sphere, frames, snap) = world(8, 63352, &all(8));
        let caps = build_capitals(&sphere, &frames, &snap, frames.px).unwrap();
        let moved: Vec<&Castle> = caps.castles.iter().filter(|c| c.variant > 0).collect();
        assert!(
            !moved.is_empty() && moved.len() < caps.castles.len() / 4,
            "{} moved",
            moved.len()
        );
        for c in moved {
            let hull = site(&sphere, &frames, c.tile, frames.px).hull;
            let first = generate(&capital_seed(63352, c.tile, 0), Selection::Mixed).unwrap();
            assert!(
                fit_margin(&first, &hull) < CASTLE_INSET,
                "tile {}",
                c.tile.0
            );
            assert!(
                fit_margin(&c.plan, &hull) >= CASTLE_INSET,
                "tile {}",
                c.tile.0
            );
            for v in 1..c.variant {
                let p = generate(&capital_seed(63352, c.tile, v), Selection::Mixed).unwrap();
                assert!(
                    fit_margin(&p, &hull) < CASTLE_INSET,
                    "tile {} variant {v}",
                    c.tile.0
                );
            }
        }
    }

    #[test]
    fn every_tile_of_every_frequency_finds_a_fitting_variant() {
        for n in cl_model::world::MIN_FREQUENCY..=cl_model::world::MAX_FREQUENCY {
            let sphere = HexSphere::build(n);
            let frames = compute_tile_frames(&sphere, &vec![0; sphere.len()]);
            for t in &sphere.tiles {
                let (plan, _) = capital_plan(&sphere, &frames, 63352, t.id, frames.px)
                    .unwrap_or_else(|| panic!("n{n} tile {}: no plan", t.id.0));
                let hull = site(&sphere, &frames, t.id, frames.px).hull;
                assert!(
                    fit_margin(&plan, &hull) >= CASTLE_INSET,
                    "n{n} tile {}",
                    t.id.0
                );
            }
        }
    }

    #[test]
    fn fit_margin_measures_against_the_outline() {
        // The reference hex itself, corners on the x axis: the generator's own rule.
        let hull: Vec<[f64; 2]> = (0..6)
            .map(|i| {
                let a = f64::from(i) * std::f64::consts::PI / 3.0;
                [
                    crate::castle::CASTLE_R * js::cos(a),
                    crate::castle::CASTLE_R * js::sin(a),
                ]
            })
            .collect();
        let mut reversed = hull.clone();
        reversed.reverse();
        for seed in 0..50 {
            let plan = generate(&seed.to_string(), Selection::Mixed).unwrap();
            let m = fit_margin(&plan, &hull);
            assert!(m >= CASTLE_INSET - 1e-9, "{seed}: {m}");
            assert!(
                (m - fit_margin(&plan, &reversed)).abs() < 1e-12,
                "winding does not matter"
            );
        }
    }

    #[test]
    fn r_ui_02_the_capital_star_clears_its_own_castle_by_two_pixels() {
        use crate::stars::{STAR_RADIUS_WP, build_stars, star_lift};
        use crate::units::{PawnLook, UNIT_CLEARANCE_WP, UnitLook};
        let (sphere, frames, mut snap) = world(4, 31676, &all(4));
        let px = frames.px;
        let caps = build_capitals(&sphere, &frames, &snap, px).unwrap();
        let mut start = 0;
        let mut heights = std::collections::BTreeSet::new();
        for c in &caps.castles {
            let count = triangles(&castle_parts(&c.plan)) * 3;
            let top = (start..start + count)
                .map(|v| dot(sub(vertex(&caps.surface, v), c.base), c.up) / px)
                .fold(f64::NEG_INFINITY, f64::max);
            start += count;
            assert!((top - c.plan.flag.top()).abs() < 1e-3, "tile {}", c.tile.0);
            assert_eq!(caps.top(c.tile), Some(c.plan.flag.top()));
            let tile = snap.tile_mut(c.tile);
            tile.can_build = true;
            let lift = star_lift(tile, PawnLook::A, caps.top(c.tile)).expect("a star shows");
            // The pack's rule against this castle's own pole: ceil(top) + 2 + 3.
            assert_eq!(lift, c.plan.flag.top().ceil() + 5.0, "tile {}", c.tile.0);
            assert!(lift - STAR_RADIUS_WP >= top + UNIT_CLEARANCE_WP - 1e-3);
            heights.insert(lift as i64);
        }
        assert!(
            heights.len() > 1,
            "castles of different heights carry stars at different heights"
        );
        // `build_stars` puts each star there, on the tile's axis.
        let mesh = build_stars(
            &snap,
            &frames,
            &UnitLook::default(),
            Some(&caps),
            [0.0, 0.0, 0.0, 1.0],
            0.0,
        );
        for c in caps.castles.iter().take(8) {
            let tf = &frames.tiles[c.tile.index()];
            let verts: Vec<V3> = (0..mesh.vertex_count())
                .filter(|&v| mesh.face_tile[v / 3] == c.tile)
                .map(|v| vertex(&mesh, v))
                .collect();
            let centre = mul(
                verts.iter().fold([0.0; 3], |a, &p| add(a, p)),
                1.0 / verts.len() as f64,
            );
            let h = dot(sub(centre, tf.mid), norm(tf.normal)) / px;
            assert!(
                (h - (c.plan.flag.top().ceil() + 5.0)).abs() < 1e-6,
                "tile {}: {h}",
                c.tile.0
            );
        }
        assert_eq!(caps.top(TileId(u32::MAX)), None);
    }

    #[test]
    fn no_castle_rises_above_the_published_bound() {
        let mut highest = 0.0f64;
        for sel in [
            Selection::Only(Family::A),
            Selection::Only(Family::B),
            Selection::Only(Family::C),
            Selection::Mixed,
        ] {
            for seed in 0..2000 {
                let plan = generate(&seed.to_string(), sel).unwrap();
                highest = highest.max(plan.flag.top());
                for p in castle_parts(&plan) {
                    if let Part::Box { at, size, .. } = p {
                        assert!(at[1] + size[1] / 2.0 <= plan.flag.top(), "{seed}: {at:?}");
                    }
                }
            }
        }
        // The bound is reached, so it is tight as well as safe.
        assert_eq!(highest, CASTLE_TOP_MAX_WP);
    }

    #[test]
    fn the_territory_outline_clears_every_castle() {
        // On small tiles a texel is shorter than the global world pixel the castle is built in, so
        // the village's 14 + 1.5 texels would sink the outline below a tall pole.
        for n in cl_model::world::MIN_FREQUENCY..=cl_model::world::MAX_FREQUENCY {
            let (sphere, frames, snap) = world(n, 63352, &all(n));
            let caps = build_capitals(&sphere, &frames, &snap, frames.px).unwrap();
            for c in &caps.castles {
                let lift = crate::cover_lift(&frames, &snap, c.tile) / frames.px;
                assert!(
                    lift >= c.plan.flag.top() + 1.0,
                    "n{n} tile {}: outline at {lift} WP, pole top {}",
                    c.tile.0,
                    c.plan.flag.top()
                );
            }
        }
    }

    #[test]
    fn retint_recolours_only_the_banner() {
        let (sphere, frames, snap) = world(4, 31676, &[3, 17, 40]);
        let mut caps = build_capitals(&sphere, &frames, &snap, frames.px).unwrap();
        let before = caps.clone();
        let mut after = snap.clone();
        after.tile_mut(TileId(17)).owner = Some(Faction::Blue);
        assert_eq!(capital_refresh(&snap, &after), CapitalRefresh::Retint);
        caps.retint(&after);
        assert_eq!(
            caps,
            build_capitals(&sphere, &frames, &after, frames.px).unwrap()
        );
        assert_eq!(caps.surface.positions, before.surface.positions);
        let changed: Vec<usize> = (0..caps.surface.vertex_count())
            .filter(|&v| {
                caps.surface.colors[v * 3..v * 3 + 3] != before.surface.colors[v * 3..v * 3 + 3]
            })
            .collect();
        assert_eq!(changed, caps.castles[1].banner.clone().collect::<Vec<_>>());
        let blue = rgb(BANNER_TONES[Faction::Blue.index()]);
        assert_eq!(
            &caps.surface.colors[changed[0] * 3..changed[0] * 3 + 3],
            &blue
        );
    }

    #[test]
    fn seeded_geometry_is_pinned_for_every_family() {
        use sha2::{Digest, Sha256};
        let (sphere, frames, snap) = world(8, 63352, &[0, 2, 7, 8, 11, 117]);
        let caps = build_capitals(&sphere, &frames, &snap, frames.px).unwrap();
        let summary: Vec<String> = caps
            .castles
            .iter()
            .map(|c| {
                format!(
                    "{}:{}{}v{}t{}",
                    c.tile.0,
                    c.plan.family.letter(),
                    c.plan.attempt,
                    c.variant,
                    triangles(&castle_parts(&c.plan))
                )
            })
            .collect();
        let bytes: Vec<u8> = caps
            .surface
            .positions
            .iter()
            .chain(&caps.surface.normals)
            .chain(&caps.surface.colors)
            .flat_map(|v| v.to_le_bytes())
            .collect();
        let hash = hex::encode(Sha256::digest(&bytes));
        // Every family, a pentagon and fallen-back variants, pinned so any change to the
        // composition or the geometry shows up here. Tile 0 is a pentagon; 7 and 8 are squeezed hexagons that needed a seed variant.
        assert!(sphere.tile(TileId(0)).is_pentagon());
        assert_eq!(
            summary,
            [
                "0:A0v1t198",
                "2:C0v0t786",
                "7:B0v1t618",
                "8:A0v9t330",
                "11:B0v0t474",
                "117:A0v0t330"
            ]
        );
        assert_eq!(
            hash,
            "a3df26f640a35bb0bb5f96435435af9710ef6c5fcccd1d9b3cfc8fcfd3893f20"
        );
    }

    #[test]
    fn pennant_keeps_its_notch_on_both_sides() {
        // 4 × 3 less the notch triangle (1 × 3) at the fly end. A fan started off the reflex
        // corner also covers the notch and comes out 3 WP² larger.
        let (sphere, frames, snap) = world(4, 31676, &all(4));
        let px = frames.px;
        let caps = build_capitals(&sphere, &frames, &snap, px).unwrap();
        let mut directions = std::collections::BTreeSet::new();
        for c in &caps.castles {
            directions.insert(c.plan.flag.direction as i32);
            let mut sides = Vec::new();
            for face in [c.banner.start, c.banner.start + 9] {
                let mut area = 0.0;
                let mut normal = [0.0; 3];
                for t in (face..face + 9).step_by(3) {
                    let a = vertex(&caps.surface, t);
                    let n = cross(
                        sub(vertex(&caps.surface, t + 1), a),
                        sub(vertex(&caps.surface, t + 2), a),
                    );
                    area += len(n) / 2.0 / (px * px);
                    let s = &caps.surface.normals[t * 3..t * 3 + 3];
                    normal = [f64::from(s[0]), f64::from(s[1]), f64::from(s[2])];
                    assert!(
                        dot(n, normal) > 0.0,
                        "tile {}: triangle {t} wound against its normal",
                        c.tile.0
                    );
                }
                assert!(
                    (area - 10.5).abs() < 1e-3,
                    "tile {}: pennant side of {area} WP²",
                    c.tile.0
                );
                sides.push(normal);
            }
            assert!(
                dot(sides[0], sides[1]) < -0.999,
                "tile {}: the two sides face apart",
                c.tile.0
            );
        }
        assert_eq!(directions.len(), 2, "both flying directions covered");
    }

    #[test]
    fn banner_tone_follows_faction_order() {
        for f in Faction::ALL {
            assert_eq!(banner_tone(Some(f)), BANNER_TONES[f.index()]);
        }
        assert_eq!(banner_tone(None), BANNER_UNOWNED);
    }

    #[test]
    fn refresh_names_the_least_work_that_covers_the_change() {
        let (_, _, snap) = world(3, 9, &[1, 5]);
        assert_eq!(capital_refresh(&snap, &snap), CapitalRefresh::Keep);
        // Other tiles' cover and owners and a capital's affordability do not reach the castles.
        let mut quiet = snap.clone();
        quiet.tile_mut(TileId(2)).cover = Cover::Town;
        quiet.tile_mut(TileId(2)).owner = Some(Faction::Red);
        quiet.tile_mut(TileId(1)).can_build = true;
        assert_eq!(capital_refresh(&snap, &quiet), CapitalRefresh::Keep);
        let mut lost = snap.clone();
        lost.tile_mut(TileId(5)).cover = Cover::None;
        assert_eq!(capital_refresh(&snap, &lost), CapitalRefresh::Rebuild);
        assert_eq!(capital_refresh(&lost, &snap), CapitalRefresh::Rebuild);
        let mut sunk = snap.clone();
        sunk.tile_mut(TileId(5)).terrain = Terrain::Sea;
        assert_eq!(capital_refresh(&snap, &sunk), CapitalRefresh::Rebuild);
        let mut reseeded = snap.clone();
        reseeded.seed += 1;
        assert_eq!(capital_refresh(&snap, &reseeded), CapitalRefresh::Rebuild);
        let mut taken = snap.clone();
        taken.tile_mut(TileId(1)).owner = Some(Faction::Green);
        assert_eq!(capital_refresh(&snap, &taken), CapitalRefresh::Retint);
    }

    #[test]
    fn pixel_dimensions_follow_the_design() {
        for seed in 0..300 {
            for sel in [
                Selection::Only(Family::A),
                Selection::Only(Family::B),
                Selection::Only(Family::C),
            ] {
                let plan = generate(&seed.to_string(), sel).unwrap();
                let keep = plan.keep().block;
                for (i, b) in plan.buildings.iter().enumerate() {
                    assert!(
                        i == plan.keep || b.block.h < keep.h,
                        "{seed} {sel:?}: keep is tallest"
                    );
                    assert_eq!(b.role == Role::Keep, i == plan.keep);
                }
                let parts = castle_parts(&plan);
                let mut doors = 0;
                let mut lintels = 0;
                for p in &parts {
                    match p {
                        Part::Box {
                            size,
                            tone: Tone::Opening,
                            at,
                        } => {
                            // Openings are decals: one axis is CASTLE_EPS thick, the face square.
                            let face: Vec<f64> =
                                size.iter().copied().filter(|&s| s != CASTLE_EPS).collect();
                            assert_eq!(face.len(), 2, "{seed}: {size:?}");
                            if face == [DOOR_WP, DOOR_WP] {
                                doors += 1;
                                assert!(
                                    (at[1] - size[1] / 2.0 - CASTLE_EPS).abs() < 1e-12,
                                    "door on the ground"
                                );
                            } else {
                                assert_eq!(face, [MERLON_WP, MERLON_WP], "{seed}: window {size:?}");
                            }
                        }
                        Part::Box {
                            size,
                            tone: Tone::Stone,
                            at,
                        } if size[1] == 1.0 && size[0] == 1.0 && size[2] == 1.0 => {
                            // A merlon sits on top of something, never on the ground.
                            assert!(at[1] - 0.5 >= 1.0, "{seed}: merlon at {at:?}");
                        }
                        Part::Box {
                            size,
                            tone: Tone::Stone,
                            at,
                        } if plan.gate.is_some_and(|g| {
                            size[0] == g.gap
                                && at[2] == g.z
                                && at[1] - size[1] / 2.0 == GATE_HEADROOM
                        }) =>
                        {
                            lintels += 1;
                        }
                        Part::Pennant { points, .. } => {
                            let xs = points.iter().map(|p| p[0].abs());
                            let ys = points.iter().map(|p| p[1]);
                            assert_eq!(xs.fold(0.0, f64::max), 4.0, "pennant 4 WP long");
                            assert_eq!(ys.fold(0.0, f64::min), -3.0, "pennant 3 WP tall");
                        }
                        _ => {}
                    }
                }
                assert_eq!(doors, 1, "{seed} {sel:?}");
                assert_eq!(lintels, usize::from(plan.gate.is_some()), "{seed} {sel:?}");
                if let Some(g) = plan.gate {
                    assert_eq!(g.gap, 3.0);
                    // The path runs out through the opening, at least its own width clear.
                    let out = plan.path.last().unwrap();
                    assert_eq!(out.x, g.x);
                    assert!(out.w >= 2.0 && out.w <= g.gap);
                }
                assert!(plan.flag.pole == 4.0 || plan.flag.pole == 5.0);
            }
        }
    }
}
