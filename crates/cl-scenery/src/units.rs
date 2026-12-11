//! Unit markers: the original Pawn A, Pawn B, Warrior and Knight of the approved reference pack
//! (`reference/designs/pawn-a.js`, `pawn-b.js`, `warrior.js`, `knight.js`, helpers in `kit.js`).
//!
//! A figure is built in its own model space, in world pixels, standing on `y = 0` and facing `+z`,
//! exactly as the reference builders return their group. Placement then lifts it clear of whatever
//! cover the tile carries — the reference keeps a two-pixel gap above a wood or a village rather
//! than shrinking the figure to fit — and stands it square to the tile's facet.
//!
//! The cover heights here are upper bounds derived from the cover builders' own constants, not
//! measurements of one world: a unit then stands at the same height on every tile of a kind, and a
//! test builds the covers over many seeds to hold each bound against what is actually grown.

use cl_hexsphere::Frames;
use cl_model::{Cover, Faction, MeshData, TileId, TileState, UnitKind, WorldSnapshot, hex_rgb};
use cl_noise::js;
use cl_noise::vec::{V3, add, cross, dot, len, mul, norm, sub};
use cl_pixelart::palette::FIELD_CROPS;

use crate::fields::POST_TALL;
use crate::forest::{TREE_H_PX, TREE_MAX, TREE_SINK_PX};
use crate::houses::{
    CHIM_RISE_MAX, HOUSE_OPEN, HOUSE_ROOF, HOUSE_SINK, HOUSE_SPAN_MAX, HOUSE_WALLS, ROOF_LIP,
    ROOF_OVER, WALL_MAX,
};
use crate::zones::ring_normal;

/// Gap between the top of a tile's cover and the underside of a unit, in world pixels. The same
/// gap separates a unit's top from the star's lowest reach above it.
pub const UNIT_CLEARANCE_WP: f64 = 2.0;
/// Height of Pawn A, in world pixels: its hair cap ends at 7.
pub const PAWN_A_TOP_WP: f64 = 7.0;
/// Height of Pawn B, in world pixels: the sloping crown of its hat ends at 8.4.
pub const PAWN_B_TOP_WP: f64 = 8.4;
/// Height of the Warrior, in world pixels: its helmet ends at 7.
pub const WARRIOR_TOP_WP: f64 = 7.0;
/// Height of the Knight, in world pixels: the pole and the pennant's top edge end at 9.8.
pub const KNIGHT_TOP_WP: f64 = 9.8;
/// Highest a capital reaches, in world pixels. Every family's keep is at most 8 high and is the
/// tallest building (`capital-layout.js`), the banner pole stands on its one-pixel merlon course and
/// is at most 5 long, so the pole top is at most `8 + 1 + 5`: the castle builder's own
/// [`CASTLE_TOP_MAX_WP`](crate::CASTLE_TOP_MAX_WP), tested tight there. The star and a unit over a
/// capital are anchored to this bound so they never cut through the banner.
pub const CAPITAL_TOP_WP: f64 = crate::capitals::CASTLE_TOP_MAX_WP;
/// Faction colours of the unit tunics, the warrior's shield, the knight's crest and pennant, in
/// [`Faction::ALL`] order: the four faction choices of the reference pack's pages
/// (`reference/designs/*.html`), blue being its default. The capital banners use the same four.
pub const FACTION_TINTS: [&str; 4] = ["#b44e36", "#d7b543", "#4c813a", "#4c92b2"];
/// Skin of a pawn's head.
pub const UNIT_SKIN: &str = "#e2c599";
/// Helmets of the warrior and the knight.
pub const UNIT_METAL: &str = "#bac2ba";
/// The knight's pennant pole: the prototype's wood.
pub const UNIT_WOOD: &str = "#665034";
/// How far a decal panel stands off the surface it sits on, in world pixels: enough to keep it out
/// of the depth fight, too little to read as a feature.
pub const UNIT_DECAL_WP: f64 = 0.02;
/// How far the warrior's kite shield turns in toward the body about its vertical axis, in degrees.
pub const SHIELD_TURN_DEG: f64 = 20.0;

/// Per-tree height roll in `build_forest`: `0.90 + h5 * 0.20` reaches this at most.
const TREE_SPREAD_MAX: f64 = 1.10;
/// The emergent tree of a stand is this much taller than its roll (`build_forest`).
const TREE_EMERGENT: f64 = 1.35;
/// A chimney stands out from the ridge by this share of the roof's half-width (`chimney`).
const CHIM_OFFSET: f64 = 0.45;

/// The two approved looks of the pawn kind. They are one unit class drawn two ways, not two ranks.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum PawnLook {
    /// Bare head with a hair cap.
    #[default]
    A,
    /// Broad flat brim under a sloping crown.
    B,
}

/// How units are drawn: the pawn look and one tint per faction.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct UnitLook {
    /// Which of the two pawns stands for the pawn kind.
    pub pawn: PawnLook,
    /// Faction colours in [`Faction::ALL`] order. Changing one changes no geometry.
    pub tints: [[u8; 3]; 4],
}

impl Default for UnitLook {
    fn default() -> Self {
        Self {
            pawn: PawnLook::default(),
            tints: FACTION_TINTS.map(hex_rgb),
        }
    }
}

impl UnitLook {
    /// Tint of one faction.
    pub fn tint(&self, faction: Faction) -> [u8; 3] {
        self.tints[faction.index()]
    }
}

/// Highest point of a cover kind above its tile's ground, in world pixels.
///
/// | Cover | Tallest part |
/// |---|---|
/// | none | the ground itself |
/// | field | a fence post, or the highest crop where that is taller |
/// | forest | an emergent tree at full size and full roll, less its sink |
/// | town | a chimney at full rise on the widest, tallest house, less the house sink |
/// | capital | [`CAPITAL_TOP_WP`] |
pub fn cover_top(cover: Cover) -> f64 {
    match cover {
        Cover::None => 0.0,
        Cover::Field => FIELD_CROPS.iter().map(|c| c.h).fold(POST_TALL, f64::max),
        Cover::Forest => TREE_H_PX * TREE_MAX * TREE_SPREAD_MAX * TREE_EMERGENT - TREE_SINK_PX,
        Cover::Town => {
            // `building`: the top of the roof slab sits at `et`, its ridge at `et + w`, and a
            // chimney at `CHIM_OFFSET * w` off the ridge rises `rise` above the pitch there.
            let w = HOUSE_SPAN_MAX / 2.0 + ROOF_OVER;
            let et = WALL_MAX - ROOF_OVER + ROOF_LIP * std::f64::consts::SQRT_2;
            let ridge = et + w;
            let chimney = et + w * (1.0 - CHIM_OFFSET) + CHIM_RISE_MAX;
            ridge.max(chimney) - HOUSE_SINK
        }
        Cover::Capital => CAPITAL_TOP_WP,
    }
}

/// Height of a unit's underside above its tile's ground, in world pixels: the cover top rounded up
/// to a whole pixel, plus [`UNIT_CLEARANCE_WP`]. Rounding first keeps every unit on the pixel grid.
pub fn unit_floor(cover: Cover) -> f64 {
    cover_top(cover).ceil() + UNIT_CLEARANCE_WP
}

/// Height of one unit figure, in world pixels.
pub fn unit_height(kind: UnitKind, pawn: PawnLook) -> f64 {
    match (kind, pawn) {
        (UnitKind::Pawn, PawnLook::A) => PAWN_A_TOP_WP,
        (UnitKind::Pawn, PawnLook::B) => PAWN_B_TOP_WP,
        (UnitKind::Warrior, _) => WARRIOR_TOP_WP,
        (UnitKind::Knight, _) => KNIGHT_TOP_WP,
    }
}

/// Top of everything a star could stand over on this tile, in world pixels above the ground: the
/// unit when there is one, which already stands clear of the cover, otherwise a capital, otherwise
/// nothing.
pub fn subject_top(tile: &TileState, pawn: PawnLook) -> Option<f64> {
    match tile.unit {
        Some(u) => Some(unit_floor(tile.cover) + unit_height(u.kind, pawn)),
        None if tile.cover == Cover::Capital => Some(CAPITAL_TOP_WP),
        None => None,
    }
}

/// The units of a snapshot as one mesh: flat-shaded, vertex-coloured, wound outward for a
/// back-face-culled Lambert material, one `face_tile` entry per triangle. Flat parts (the shield,
/// its band and the pennant) are emitted once per side. Empty when no unit stands anywhere.
///
/// # Panics
/// When `frames` and `snapshot` disagree on the tile count.
pub fn build_units(snapshot: &WorldSnapshot, frames: &Frames, look: &UnitLook) -> MeshData {
    build_units_except(snapshot, frames, look, |_| false)
}

/// [`build_units`] without the units on the tiles `except` names: an animation draws those
/// itself while it moves them ([`Figure::place`]), and every other unit is exactly where
/// [`build_units`] puts it.
///
/// # Panics
/// When `frames` and `snapshot` disagree on the tile count.
pub fn build_units_except(
    snapshot: &WorldSnapshot,
    frames: &Frames,
    look: &UnitLook,
    except: impl Fn(TileId) -> bool,
) -> MeshData {
    assert_eq!(
        frames.tiles.len(),
        snapshot.tiles.len(),
        "one frame per tile"
    );
    let mut mesh = MeshData::default();
    for (id, tile) in snapshot.ids().zip(&snapshot.tiles) {
        let Some(unit) = tile.unit else { continue };
        if except(id) {
            continue;
        }
        Figure::new(unit.kind, look, unit.owner).place(
            &mut mesh,
            &Stand::on(frames, id),
            unit_floor(tile.cover),
            frames.px,
            id,
        );
    }
    mesh
}

/// One unit figure in its owner's colour, built once in model space and placed as often as
/// needed: [`build_units`] places each where it stands, an animation wherever it is on its way.
#[derive(Debug, Clone, PartialEq)]
pub struct Figure {
    tris: Vec<Tri>,
}

impl Figure {
    /// The figure of `kind` in `look`, tinted for `owner`.
    pub fn new(kind: UnitKind, look: &UnitLook, owner: Faction) -> Self {
        Self {
            tris: figure(kind, look.pawn, look.tint(owner)),
        }
    }

    /// Triangles of the figure, each emitted once by [`Figure::place`].
    pub fn triangles(&self) -> usize {
        self.tris.len()
    }

    /// Appends the figure upright on `stand`, its underside `lift` world pixels above the stand's
    /// ground point, scaled by `px` world units per world pixel, every triangle tagged `tile`.
    pub fn place(&self, mesh: &mut MeshData, stand: &Stand, lift: f64, px: f64, tile: TileId) {
        for t in &self.tris {
            stand.push(mesh, t, [0.0, lift, 0.0], px, tile);
        }
    }
}

/// One flat-shaded triangle in model space, in world pixels.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct Tri {
    /// Corners, wound so `n` is their front.
    pub p: [V3; 3],
    /// Outward unit normal.
    pub n: V3,
    /// Linear colour, `0..1`.
    pub c: [f64; 3],
}

/// An upright frame a unit stands in: ground point, right, up and forward, orthonormal and
/// right-handed. Model `+z` points toward the planet's `+y` pole, square to the ground, so
/// neighbouring units face one way wherever they stand.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Stand {
    /// The ground point the figure stands on.
    pub g: V3,
    /// Model `+x`.
    pub x: V3,
    /// Model `+y`: the ground's normal.
    pub up: V3,
    /// Model `+z`: toward the planet's `+y` pole.
    pub z: V3,
}

impl Stand {
    /// The frame standing on the centre of tile `id`'s facet.
    pub fn on(frames: &Frames, id: TileId) -> Self {
        let tf = &frames.tiles[id.index()];
        Self::at(tf.mid, tf.normal)
    }

    /// The frame standing on the point `g` of ground whose normal is `normal` (any length).
    pub fn at(g: V3, normal: V3) -> Self {
        let up = norm(normal);
        let flat = |a: V3| sub(a, mul(up, dot(a, up)));
        let mut fwd = flat([0.0, 1.0, 0.0]);
        if len(fwd) < 1e-6 {
            // A tile on the pole itself has no direction toward it; any fixed axis will do.
            fwd = flat([0.0, 0.0, 1.0]);
        }
        let z = norm(fwd);
        Self {
            g,
            x: cross(up, z),
            up,
            z,
        }
    }

    /// `v` in model axes, as a world direction.
    pub fn dir(&self, v: V3) -> V3 {
        add(
            mul(self.x, v[0]),
            add(mul(self.up, v[1]), mul(self.z, v[2])),
        )
    }

    /// Appends `t`, offset by `at` and scaled by `px`, in this frame.
    fn push(&self, mesh: &mut MeshData, t: &Tri, at: V3, px: f64, id: TileId) {
        let n = self.dir(t.n);
        for p in t.p {
            mesh.push_vertex(add(self.g, self.dir(mul(add(p, at), px))), n);
            mesh.colors.extend(t.c.map(|v| v as f32));
        }
        mesh.face_tile.push(id);
    }
}

/// Colour bytes as linear `0..1` colour, passed through raw as the prototype's
/// `LinearEncoding` does.
pub(crate) fn tone(c: [u8; 3]) -> [f64; 3] {
    c.map(|v| f64::from(v) / 255.0)
}

/// Rotation about model `+y` by `a`, three.js `rotation.y`: `+x` turns toward `-z`.
pub(crate) fn rot_y(v: V3, a: f64) -> V3 {
    let (s, c) = (js::sin(a), js::cos(a));
    [v[0] * c + v[2] * s, v[1], -v[0] * s + v[2] * c]
}

/// The reference kit: solids and flat shapes appended as triangles.
#[derive(Default)]
struct Kit {
    tris: Vec<Tri>,
}

impl Kit {
    /// One convex polygon as a fan, its winding turned to face `out`.
    fn face(&mut self, ring: &[V3], c: [f64; 3], out: V3) {
        let n = ring_normal(ring);
        let flip = dot(n, out) < 0.0;
        let n = norm(if flip { mul(n, -1.0) } else { n });
        let at = |i: usize| ring[if flip { ring.len() - 1 - i } else { i }];
        for i in 1..ring.len() - 1 {
            self.tris.push(Tri {
                p: [at(0), at(i), at(i + 1)],
                n,
                c,
            });
        }
    }

    /// A convex prism between two rings of equal length: both caps and every side, each facing
    /// away from the solid's centre.
    fn prism(&mut self, lo: &[V3], hi: &[V3], c: [f64; 3]) {
        let mid = centroid(lo.iter().chain(hi));
        let out = |ring: &[V3]| sub(centroid(ring.iter()), mid);
        let up = out(hi);
        let down = out(lo);
        self.face(hi, c, up);
        self.face(lo, c, down);
        for i in 0..lo.len() {
            let j = (i + 1) % lo.len();
            let side = [lo[i], lo[j], hi[j], hi[i]];
            self.face(&side, c, out(&side));
        }
    }

    /// `kit.box`: centred on `x`, `z`, standing on `y`.
    #[allow(clippy::too_many_arguments)]
    fn cube(&mut self, x: f64, y: f64, z: f64, w: f64, h: f64, d: f64, c: [f64; 3]) {
        self.tapered(x, y, z, w, d, w, d, h, c);
    }

    /// `kit.tapered`: a box whose footprint shrinks from `w0 × d0` to `w1 × d1` over `h`.
    #[allow(clippy::too_many_arguments)]
    fn tapered(
        &mut self,
        x: f64,
        y: f64,
        z: f64,
        w0: f64,
        d0: f64,
        w1: f64,
        d1: f64,
        h: f64,
        c: [f64; 3],
    ) {
        let ring = |w: f64, d: f64, yy: f64| -> Vec<V3> {
            [[-1.0, -1.0], [1.0, -1.0], [1.0, 1.0], [-1.0, 1.0]]
                .iter()
                .map(|s| [x + s[0] * w / 2.0, yy, z + s[1] * d / 2.0])
                .collect()
        };
        self.prism(&ring(w0, d0, y), &ring(w1, d1, y + h), c);
    }

    /// `kit.cutBox`: a box with its four vertical edges chamfered by `cut`.
    #[allow(clippy::too_many_arguments)]
    fn cut_box(&mut self, x: f64, y: f64, z: f64, w: f64, h: f64, d: f64, cut: f64, c: [f64; 3]) {
        let (hw, hd) = (w / 2.0, d / 2.0);
        let outline = [
            [-hw + cut, -hd],
            [hw - cut, -hd],
            [hw, -hd + cut],
            [hw, hd - cut],
            [hw - cut, hd],
            [-hw + cut, hd],
            [-hw, hd - cut],
            [-hw, -hd + cut],
        ];
        let ring =
            |yy: f64| -> Vec<V3> { outline.iter().map(|p| [x + p[0], yy, z + p[1]]).collect() };
        self.prism(&ring(y), &ring(y + h), c);
    }

    /// `kit.flat`: a plane shape drawn in its own `xy` plane, placed by `place`, emitted once
    /// facing its local `+z` and once facing `-z` so it shows from both sides under culling.
    fn flat(&mut self, shape: &[[f64; 2]], c: [f64; 3], place: impl Fn(V3) -> V3) {
        let ring: Vec<V3> = shape.iter().map(|p| place([p[0], p[1], 0.0])).collect();
        let front = sub(place([0.0, 0.0, 1.0]), place([0.0, 0.0, 0.0]));
        self.face(&ring, c, front);
        self.face(&ring, c, mul(front, -1.0));
    }
}

/// Mean of a set of points.
fn centroid<'a>(pts: impl Iterator<Item = &'a V3>) -> V3 {
    let mut s = [0.0; 3];
    let mut n = 0.0;
    for p in pts {
        s = add(s, *p);
        n += 1.0;
    }
    mul(s, 1.0 / n)
}

/// One unit figure in model space: world pixels, standing on `y = 0`, facing `+z`.
pub(crate) fn figure(kind: UnitKind, pawn: PawnLook, tint: [u8; 3]) -> Vec<Tri> {
    let faction = tone(tint);
    let dark = tone(hex_rgb(HOUSE_OPEN));
    let roof = tone(hex_rgb(HOUSE_ROOF[0]));
    let roof_dark = tone(hex_rgb(HOUSE_ROOF[1]));
    let wall = tone(hex_rgb(HOUSE_WALLS[0]));
    let skin = tone(hex_rgb(UNIT_SKIN));
    let metal = tone(hex_rgb(UNIT_METAL));
    let wood = tone(hex_rgb(UNIT_WOOD));
    let dec = UNIT_DECAL_WP;

    let mut k = Kit::default();
    // Every figure shares the bevelled base and the tapering tunic.
    k.cut_box(0.0, 0.0, 0.0, 5.6, 1.0, 4.2, 1.0, dark);
    k.tapered(0.0, 1.0, 0.0, 4.2, 3.5, 2.8, 2.8, 3.2, faction);
    match (kind, pawn) {
        (UnitKind::Pawn, PawnLook::A) => {
            k.cut_box(0.0, 4.2, 0.0, 2.8, 1.8, 2.8, 0.6, skin);
            // The skin ends at y = 6, where the cap begins: the two shells meet, never overlap.
            k.cut_box(0.0, 6.0, 0.0, 2.8, 1.0, 2.8, 0.6, roof_dark);
            k.cube(0.0, 4.2, -1.4 - dec, 1.6, 1.8, dec, roof_dark);
        }
        (UnitKind::Pawn, PawnLook::B) => {
            k.cut_box(0.0, 4.2, 0.0, 2.8, 2.8, 2.8, 0.6, skin);
            k.tapered(0.0, 6.4, 0.0, 5.6, 4.2, 5.6, 4.2, 0.4, roof_dark);
            k.tapered(0.0, 6.8, 0.0, 3.5, 3.0, 2.0, 1.8, 1.6, roof);
        }
        (UnitKind::Warrior, _) => {
            k.cut_box(0.0, 4.2, 0.0, 2.8, 2.8, 2.8, 0.6, metal);
            let turn = SHIELD_TURN_DEG.to_radians();
            let shield = move |p: V3| add(rot_y(p, turn), [-2.5, 3.0, 2.3]);
            k.flat(
                &[
                    [-1.4, 2.1],
                    [1.4, 2.1],
                    [1.4, -0.7],
                    [0.0, -2.1],
                    [-1.4, -0.7],
                ],
                faction,
                shield,
            );
            // The band is the shield's child, floated three decals off its face.
            k.flat(
                &[
                    [-0.5, 1.4],
                    [0.5, 1.4],
                    [0.5, -0.5],
                    [0.0, -1.2],
                    [-0.5, -0.5],
                ],
                wall,
                move |p: V3| shield(add(p, [0.0, 0.0, dec * 3.0])),
            );
            k.cube(0.0, 5.2, 1.4 + dec, 2.8, 1.0, dec, dark);
        }
        (UnitKind::Knight, _) => {
            k.cut_box(0.0, 4.2, 0.0, 2.8, 2.8, 2.8, 0.6, metal);
            k.cube(0.0, 5.2, 1.4 + dec, 2.8, 1.0, dec, dark);
            k.cube(0.0, 7.0, -0.2, 1.0, 1.0, 1.8, faction);
            k.cube(2.1, 1.0, 0.0, 1.0, 8.8, 1.0, wood);
            k.flat(
                &[
                    [0.0, 0.0],
                    [2.8, -0.5],
                    [1.8, -1.4],
                    [2.8, -2.8],
                    [0.0, -2.8],
                ],
                faction,
                |p: V3| add(p, [2.6, 9.8, 0.0]),
            );
        }
    }
    k.tris
}

#[cfg(test)]
#[allow(clippy::pedantic)]
mod tests {
    use super::*;
    use cl_hexsphere::{HexSphere, compute_tile_frames};
    use cl_model::UnitView;

    use crate::{build_fields, build_forest, build_houses};

    const KINDS: [(UnitKind, PawnLook); 4] = [
        (UnitKind::Pawn, PawnLook::A),
        (UnitKind::Pawn, PawnLook::B),
        (UnitKind::Warrior, PawnLook::A),
        (UnitKind::Knight, PawnLook::A),
    ];

    fn land(frequency: u8) -> (HexSphere, WorldSnapshot) {
        let sphere = HexSphere::build(frequency);
        let snapshot = WorldSnapshot {
            frequency,
            seed: 1,
            tiles: vec![TileState::land(); sphere.len()],
        };
        (sphere, snapshot)
    }

    fn unit(kind: UnitKind, owner: Faction, can_act: bool) -> Option<UnitView> {
        Some(UnitView {
            kind,
            owner,
            can_act,
        })
    }

    fn bounds(tris: &[Tri]) -> (V3, V3) {
        let mut lo = [f64::INFINITY; 3];
        let mut hi = [f64::NEG_INFINITY; 3];
        for t in tris {
            for p in t.p {
                for k in 0..3 {
                    lo[k] = lo[k].min(p[k]);
                    hi[k] = hi[k].max(p[k]);
                }
            }
        }
        (lo, hi)
    }

    #[test]
    fn figures_keep_their_approved_heights_and_triangle_counts() {
        // base 28 + tunic 12, then: head 28 + cap 28 + rear hair 12; head 28 + brim 12 + crown
        // 12; helmet 28 + shield 3×2 + band 3×2 + visor 12; helmet 28 + visor 12 + crest 12 +
        // pole 12 + pennant 3×2.
        let expect = [(7.0, 108), (8.4, 92), (7.0, 92), (9.8, 110)];
        for ((kind, pawn), (top, count)) in KINDS.into_iter().zip(expect) {
            let tris = figure(kind, pawn, [1, 2, 3]);
            let (lo, hi) = bounds(&tris);
            assert_eq!(tris.len(), count, "{kind:?} {pawn:?}");
            assert!(
                (hi[1] - top).abs() < 1e-12,
                "{kind:?} {pawn:?} top {}",
                hi[1]
            );
            assert_eq!(unit_height(kind, pawn), top, "{kind:?} {pawn:?}");
            assert_eq!(lo[1], 0.0, "{kind:?} {pawn:?} stands on y = 0");
        }
    }

    #[test]
    fn every_figure_triangle_is_well_formed_and_its_normal_matches_its_winding() {
        for (kind, pawn) in KINDS {
            for t in figure(kind, pawn, [9, 9, 9]) {
                let w = cross(sub(t.p[1], t.p[0]), sub(t.p[2], t.p[0]));
                assert!(len(w) > 1e-9, "{kind:?} {pawn:?} degenerate {:?}", t.p);
                assert!((len(t.n) - 1.0).abs() < 1e-12);
                assert!(
                    dot(norm(w), t.n) > 1.0 - 1e-9,
                    "{kind:?} {pawn:?} normal against winding {:?}",
                    t.p
                );
            }
        }
    }

    #[test]
    fn the_tint_recolours_without_moving_a_vertex() {
        for (kind, pawn) in KINDS {
            let a = figure(kind, pawn, [255, 0, 0]);
            let b = figure(kind, pawn, [0, 0, 255]);
            assert_eq!(a.len(), b.len());
            let mut tinted = 0;
            for (x, y) in a.iter().zip(&b) {
                assert_eq!((x.p, x.n), (y.p, y.n), "{kind:?} {pawn:?}");
                if x.c != y.c {
                    assert_eq!((x.c, y.c), ([1.0, 0.0, 0.0], [0.0, 0.0, 1.0]));
                    tinted += 1;
                }
            }
            assert!(
                tinted >= 12,
                "{kind:?} {pawn:?}: at least the tunic takes the tint"
            );
        }
    }

    #[test]
    fn faction_tints_are_the_reference_pages_faction_choices() {
        // Every unit page of the pack offers the same four `<option value="#rrggbb">Name</option>`.
        let pages = [
            include_str!("../../../reference/designs/pawn-a.html"),
            include_str!("../../../reference/designs/pawn-b.html"),
            include_str!("../../../reference/designs/warrior.html"),
            include_str!("../../../reference/designs/knight.html"),
        ];
        for page in pages {
            let choices: Vec<(&str, &str)> = page
                .split("<option value=\"")
                .skip(1)
                .filter(|rest| rest.starts_with('#'))
                .map(|rest| {
                    let (hex, rest) = rest.split_once("\">").unwrap();
                    (hex, rest.split_once('<').unwrap().0)
                })
                .collect();
            assert_eq!(choices.len(), 4, "{choices:?}");
            for (hex, name) in choices {
                let faction = Faction::ALL
                    .into_iter()
                    .find(|f| format!("{f:?}") == name)
                    .unwrap_or_else(|| panic!("no faction named {name}"));
                assert_eq!(FACTION_TINTS[faction.index()], hex, "{name}");
            }
        }
        assert_eq!(UnitLook::default().tint(Faction::Blue), hex_rgb("#4c92b2"));
    }

    #[test]
    fn pawn_a_hair_cap_starts_where_the_skin_ends_without_overlapping_it() {
        let skin = tone(hex_rgb(UNIT_SKIN));
        let hair = tone(hex_rgb(HOUSE_ROOF[1]));
        let tris = figure(UnitKind::Pawn, PawnLook::A, [0, 0, 0]);
        let of = |c: [f64; 3]| -> Vec<Tri> { tris.iter().copied().filter(|t| t.c == c).collect() };
        let (_, skin_hi) = bounds(&of(skin));
        // The cap sits over the head's footprint; the rear hair plane hangs behind it.
        let behind = |t: &Tri| t.p.iter().all(|p| p[2] < -1.4 - 1e-9);
        let (cap, rear): (Vec<Tri>, Vec<Tri>) = of(hair).into_iter().partition(|t| !behind(t));
        let (cap_lo, cap_hi) = bounds(&cap);
        assert!(
            (skin_hi[1] - 6.0).abs() < 1e-12,
            "skin ends at {}",
            skin_hi[1]
        );
        assert!(
            (cap_lo[1] - 6.0).abs() < 1e-12,
            "cap starts at {}",
            cap_lo[1]
        );
        assert!((cap_hi[1] - 7.0).abs() < 1e-12, "cap ends at {}", cap_hi[1]);
        // The rear plane is a decal thick and floats a half decal behind the head's back face, so
        // the two never share a surface.
        let (rear_lo, rear_hi) = bounds(&rear);
        let dec = UNIT_DECAL_WP;
        assert!(
            (rear_hi[2] - (-1.4 - dec / 2.0)).abs() < 1e-12,
            "{rear_hi:?}"
        );
        assert!(
            (rear_lo[2] - (-1.4 - 1.5 * dec)).abs() < 1e-12,
            "{rear_lo:?}"
        );
        assert_eq!(rear.len(), 12);
    }

    #[test]
    fn the_warrior_shield_turns_twenty_degrees_in_toward_the_body() {
        let faction = [10, 20, 30];
        let tris = figure(UnitKind::Warrior, PawnLook::A, faction);
        // The shield is the faction-coloured plane left of the body; its front faces +z turned
        // by +20 degrees about y, which points it toward +x, the body's side.
        let front = rot_y([0.0, 0.0, 1.0], SHIELD_TURN_DEG.to_radians());
        let shield: Vec<&Tri> = tris
            .iter()
            .filter(|t| t.c == tone(faction) && t.p.iter().all(|p| p[2] > 1.8))
            .collect();
        assert_eq!(shield.len(), 6, "three triangles per side");
        let facing: Vec<&&Tri> = shield.iter().filter(|t| dot(t.n, front) > 0.999).collect();
        assert_eq!(facing.len(), 3);
        assert!(front[0] > 0.3 && front[2] > 0.9, "{front:?} turns inward");
        // The band rides three decals in front of the shield's plane.
        let band = tone(hex_rgb(HOUSE_WALLS[0]));
        for t in tris.iter().filter(|t| t.c == band) {
            for p in t.p {
                let off = dot(sub(p, [-2.5, 3.0, 2.3]), front);
                assert!(
                    (off - 3.0 * UNIT_DECAL_WP).abs() < 1e-12,
                    "band offset {off}"
                );
            }
        }
    }

    #[test]
    fn cover_tops_follow_the_cover_builders_constants() {
        assert_eq!(cover_top(Cover::None), 0.0);
        assert_eq!(cover_top(Cover::Field), POST_TALL);
        assert!((cover_top(Cover::Forest) - (7.0 * 1.6 * 1.1 * 1.35 - 1.2)).abs() < 1e-12);
        let town = 4.2 - 1.0 + std::f64::consts::SQRT_2 + 3.5 * 0.55 + 2.5 - 0.6;
        assert!((cover_top(Cover::Town) - town).abs() < 1e-12);
        assert_eq!(cover_top(Cover::Capital), 14.0);
        let floors = [
            Cover::None,
            Cover::Field,
            Cover::Forest,
            Cover::Town,
            Cover::Capital,
        ]
        .map(unit_floor);
        assert_eq!(floors, [2.0, 5.0, 18.0, 11.0, 16.0]);
    }

    /// Highest vertex of `mesh` above tile 0's facet, in world pixels.
    fn top_over(mesh: &MeshData, frames: &Frames) -> f64 {
        let tf = &frames.tiles[0];
        let n = norm(tf.normal);
        mesh.positions
            .as_chunks::<3>()
            .0
            .iter()
            .map(|v| {
                let p = [f64::from(v[0]), f64::from(v[1]), f64::from(v[2])];
                dot(sub(p, tf.mid), n) / frames.px
            })
            .fold(f64::NEG_INFINITY, f64::max)
    }

    #[test]
    fn units_clear_every_grown_cover_by_at_least_the_clearance() {
        // The rounded-up bound, not the bound itself, is what a unit stands on, so that is what
        // the grown cover has to stay under for the two-pixel gap to hold.
        for frequency in [4u8, 8, 12] {
            for seed in 1..=24u32 {
                for cover in [Cover::Field, Cover::Forest, Cover::Town] {
                    let (sphere, mut snapshot) = land(frequency);
                    snapshot.seed = seed;
                    snapshot.tiles[0].cover = cover;
                    let frames = compute_tile_frames(&sphere, &snapshot.levels());
                    let s = f64::from(seed);
                    let meshes: Vec<MeshData> = match cover {
                        Cover::Field => build_fields(&sphere, &frames, &snapshot, frames.px)
                            .map(|f| vec![f.surface, f.posts])
                            .unwrap_or_default(),
                        Cover::Forest => build_forest(&sphere, &frames, &snapshot, frames.px, s)
                            .map(|f| vec![f.surface])
                            .unwrap_or_default(),
                        _ => build_houses(&sphere, &frames, &snapshot, frames.px, s)
                            .map(|h| vec![h.surface])
                            .unwrap_or_default(),
                    };
                    for m in &meshes {
                        let top = top_over(m, &frames);
                        assert!(
                            top <= unit_floor(cover) - UNIT_CLEARANCE_WP,
                            "n={frequency} seed={seed} {cover:?}: cover reaches {top} WP"
                        );
                    }
                }
            }
        }
    }

    #[test]
    fn build_units_places_one_figure_per_unit_on_its_tile_above_its_cover() {
        let (sphere, mut snapshot) = land(4);
        let frames = compute_tile_frames(&sphere, &snapshot.levels());
        let look = UnitLook::default();
        assert!(build_units(&snapshot, &frames, &look).is_empty());

        let cases = [
            (3, Cover::None, UnitKind::Pawn),
            (17, Cover::Forest, UnitKind::Warrior),
            (40, Cover::Town, UnitKind::Knight),
            (61, Cover::Field, UnitKind::Pawn),
        ];
        for &(i, cover, kind) in &cases {
            snapshot.tiles[i].cover = cover;
            snapshot.tiles[i].owner = Some(Faction::Green);
            snapshot.tiles[i].unit = unit(kind, Faction::Green, false);
        }
        let mesh = build_units(&snapshot, &frames, &look);
        assert!(mesh.validate().is_ok(), "{:?}", mesh.validate());
        assert_eq!(mesh.colors.len(), mesh.positions.len());
        let expect: usize = cases
            .iter()
            .map(|&(_, _, k)| figure(k, look.pawn, [0, 0, 0]).len())
            .sum();
        assert_eq!(mesh.triangle_count(), expect);

        for &(i, cover, kind) in &cases {
            let tf = &frames.tiles[i];
            let n = norm(tf.normal);
            let mut lo = f64::INFINITY;
            let mut hi = f64::NEG_INFINITY;
            let mut far: f64 = 0.0;
            for (tri, &owner) in mesh
                .positions
                .as_chunks::<9>()
                .0
                .iter()
                .zip(&mesh.face_tile)
            {
                if owner != TileId(i as u32) {
                    continue;
                }
                for v in tri.as_chunks::<3>().0 {
                    let p = [f64::from(v[0]), f64::from(v[1]), f64::from(v[2])];
                    let h = dot(sub(p, tf.mid), n) / frames.px;
                    lo = lo.min(h);
                    hi = hi.max(h);
                    far = far.max(len(sub(sub(p, tf.mid), mul(n, h * frames.px))) / frames.px);
                }
            }
            let floor = unit_floor(cover);
            // Positions are stored as f32 around a unit-radius planet: about 1e-5 WP of rounding.
            let f32_slack = 1e-3;
            assert!(
                (lo - floor).abs() < f32_slack,
                "tile {i}: bottom {lo} vs {floor}"
            );
            let top = floor + unit_height(kind, look.pawn);
            assert!((hi - top).abs() < f32_slack, "tile {i}: top {hi} vs {top}");
            assert!(
                far < 6.0,
                "tile {i}: the figure stays over its tile centre, {far} WP"
            );
        }
    }

    #[test]
    fn a_figure_placed_on_its_tile_is_what_build_units_draws_and_except_leaves_it_out() {
        let (sphere, mut snapshot) = land(3);
        let look = UnitLook::default();
        let a = TileId(5);
        let b = TileId(17);
        snapshot.tile_mut(a).unit = unit(UnitKind::Warrior, Faction::Green, true);
        snapshot.tile_mut(a).cover = Cover::Forest;
        snapshot.tile_mut(b).unit = unit(UnitKind::Knight, Faction::Red, false);
        let frames = compute_tile_frames(&sphere, &snapshot.levels());
        let all = build_units(&snapshot, &frames, &look);
        // One figure by hand, the other through `except`: together exactly the full build.
        let mut by_hand = build_units_except(&snapshot, &frames, &look, |t| t == a);
        let without_a = by_hand.clone();
        let figure = Figure::new(UnitKind::Warrior, &look, Faction::Green);
        let mut alone = MeshData::default();
        figure.place(
            &mut alone,
            &Stand::on(&frames, a),
            unit_floor(Cover::Forest),
            frames.px,
            a,
        );
        assert_eq!(alone.face_tile.len(), figure.triangles());
        assert!(alone.face_tile.iter().all(|&t| t == a));
        // `build_units` walks the tiles in order, so the figure on `a` comes first.
        let mut expected = alone.clone();
        expected.positions.extend(&without_a.positions);
        expected.normals.extend(&without_a.normals);
        expected.colors.extend(&without_a.colors);
        expected.face_tile.extend(&without_a.face_tile);
        assert_eq!(expected, all);
        assert!(!without_a.face_tile.contains(&a));
        // Leaving nothing out is the full build.
        by_hand = build_units_except(&snapshot, &frames, &look, |_| false);
        assert_eq!(by_hand, all);
        assert_eq!(
            build_units_except(&snapshot, &frames, &look, |_| true),
            MeshData::default()
        );
    }

    #[test]
    fn a_stand_at_a_tiles_own_point_and_normal_is_the_stand_on_it() {
        let (sphere, snapshot) = land(4);
        let frames = compute_tile_frames(&sphere, &snapshot.levels());
        for id in snapshot.ids() {
            let tf = &frames.tiles[id.index()];
            assert_eq!(Stand::at(tf.mid, tf.normal), Stand::on(&frames, id), "{id}");
            // The normal's length does not matter.
            let long = Stand::at(tf.mid, mul(tf.normal, 3.0));
            let on = Stand::on(&frames, id);
            for (p, q) in [(long.up, on.up), (long.z, on.z), (long.x, on.x)] {
                assert!(len(sub(p, q)) < 1e-12, "{id}");
            }
        }
    }

    #[test]
    fn the_stand_is_orthonormal_right_handed_and_faces_the_pole_even_on_it() {
        let (sphere, snapshot) = land(5);
        let frames = compute_tile_frames(&sphere, &snapshot.levels());
        for id in snapshot.ids() {
            let s = Stand::on(&frames, id);
            for (a, b) in [(s.x, s.up), (s.up, s.z), (s.z, s.x)] {
                assert!(dot(a, b).abs() < 1e-12, "{id}");
            }
            for a in [s.x, s.up, s.z] {
                assert!((len(a) - 1.0).abs() < 1e-12, "{id}");
            }
            assert!(len(sub(cross(s.x, s.up), s.z)) < 1e-12, "{id} right-handed");
            assert!(
                dot(s.up, frames.tiles[id.index()].mid) > 0.0,
                "{id} up points out"
            );
        }
    }

    #[test]
    fn the_look_picks_which_pawn_is_drawn() {
        let (sphere, mut snapshot) = land(3);
        snapshot.tiles[5].unit = unit(UnitKind::Pawn, Faction::Red, true);
        let frames = compute_tile_frames(&sphere, &snapshot.levels());
        let a = build_units(&snapshot, &frames, &UnitLook::default());
        let b = build_units(
            &snapshot,
            &frames,
            &UnitLook {
                pawn: PawnLook::B,
                ..UnitLook::default()
            },
        );
        assert_eq!(a.triangle_count(), 108);
        assert_eq!(b.triangle_count(), 92);
        assert!(a.face_tile.iter().all(|&t| t == TileId(5)));
    }
}
