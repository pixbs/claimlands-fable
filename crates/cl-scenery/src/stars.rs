//! Availability stars, R-UI-01 and R-UI-02: the approved token of `reference/designs/star.js`.
//!
//! A carved five-point star with clipped tips, two broad facets rising to a centre boss and a
//! one-pixel rim, in muted gold. It stands over a unit that can still act and over a capital whose
//! territory can afford something; the snapshot carries both flags, so the view decides nothing.
//!
//! The star's mount follows the camera and the star turns about its own vertical once every
//! [`STAR_PERIOD_S`] seconds on top of that: `cameraQuaternion * rotationY(t * 2π / 8)`. It is not a
//! billboard — at each quarter turn it is seen edge-on, which is what makes it read as a turning
//! object rather than a sticker. The clock is the app's; nothing here reads time or draws random
//! numbers, so stars never disturb generation.

use cl_hexsphere::Frames;
use cl_model::{Cover, MeshData, TileId, TileState, WorldSnapshot, hex_rgb};
use cl_noise::js;
use cl_noise::vec::{V3, add, cross, mul, norm, sub};

use crate::capitals::Capitals;
use crate::units::{PawnLook, Stand, Tri, UNIT_CLEARANCE_WP, UnitLook, rot_y, subject_top, tone};

/// Points of the star.
pub const STAR_POINTS: usize = 5;
/// Distance from the star's centre to the middle of each clipped tip, in world pixels.
pub const STAR_RADIUS_WP: f64 = 3.0;
/// Distance from the centre to each inner corner, in world pixels.
pub const STAR_INNER_WP: f64 = 1.55;
/// Half the width of each clipped tip, in world pixels: a sharp point would vanish at this scale.
pub const STAR_CLIP_WP: f64 = 0.45;
/// Half the rim's depth, in world pixels: the edge is one pixel deep.
pub const STAR_RIM_WP: f64 = 0.5;
/// How far each facet's centre stands out from the star's plane, in world pixels.
pub const STAR_BOSS_WP: f64 = 1.0;
/// One full turn about the star's vertical, in seconds.
pub const STAR_PERIOD_S: f64 = 8.0;
/// Front facets: plain, and the lit one on the far side of each tip.
pub const STAR_FRONT: [&str; 2] = ["#c5a557", "#dbbd69"];
/// Back facets, a shade darker than the front, in the same pattern.
pub const STAR_BACK: [&str; 2] = ["#b59448", "#c9aa59"];
/// The rim.
pub const STAR_EDGE: &str = "#9f7b38";

/// The app's star clock: seconds into the current turn, kept within one period so a long session
/// loses no precision. It only moves when told to, and never under reduced motion, where the star
/// holds the angle it had.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct StarClock {
    seconds: f64,
}

impl StarClock {
    /// Seconds into the current turn, in `0..STAR_PERIOD_S`.
    pub fn seconds(&self) -> f64 {
        self.seconds
    }

    /// Moves the clock on by `dt` seconds, unless `reduced_motion` is set. Steps that are not a
    /// finite positive time are ignored, so a stalled or rewound frame clock cannot spin the star
    /// backwards.
    pub fn advance(&mut self, dt: f64, reduced_motion: bool) {
        if reduced_motion || !dt.is_finite() || dt <= 0.0 {
            return;
        }
        self.seconds = (self.seconds + dt).rem_euclid(STAR_PERIOD_S);
    }
}

/// The star's turn about its own vertical at `seconds`, in radians, `0..2π`. A time that is not
/// finite reads as the start of a turn, so a broken frame clock cannot put NaN into the mesh.
pub fn star_spin(seconds: f64) -> f64 {
    if !seconds.is_finite() {
        return 0.0;
    }
    seconds.rem_euclid(STAR_PERIOD_S) / STAR_PERIOD_S * std::f64::consts::TAU
}

/// Height of the star's centre above the tile's ground, in world pixels, or `None` when the tile
/// shows no star. A star shows over a unit that can act (R-UI-01) and over a capital that can build
/// (R-UI-02). Its centre stands [`UNIT_CLEARANCE_WP`] plus its radius above the subject's top,
/// rounded up to a whole pixel. A unit standing on its own capital is the top of that stack, so
/// either flag puts the one star above the unit.
///
/// `castle_top` is the pole top of the castle standing on the tile ([`Capitals::top`]), which the
/// pack counts as the subject: the star clears that castle's own banner by
/// [`UNIT_CLEARANCE_WP`]. Without it a capital falls back to the bound every castle stays under,
/// [`CAPITAL_TOP_WP`](crate::CAPITAL_TOP_WP).
pub fn star_lift(tile: &TileState, pawn: PawnLook, castle_top: Option<f64>) -> Option<f64> {
    let shows = tile.can_build || tile.unit.is_some_and(|u| u.can_act);
    if !shows {
        return None;
    }
    let top = match castle_top {
        Some(castle) if tile.unit.is_none() && tile.cover == Cover::Capital => Some(castle),
        _ => subject_top(tile, pawn),
    };
    top.map(|top| top.ceil() + UNIT_CLEARANCE_WP + STAR_RADIUS_WP)
}

/// Where the stars of one snapshot stand, worked out once per change of the snapshot so that the
/// per-frame turn ([`StarPlaces::pose`]) only rotates and copies.
///
/// The placement depends on the snapshot's availability flags, its units and covers, the frames and
/// the castles; the pose on the camera and the clock alone. An app rebuilds this when a rule event
/// touches a unit, a cover, an owner or the availability, and poses it every frame.
#[derive(Debug, Clone, PartialEq)]
pub struct StarPlaces {
    /// One `(tile, centre)` per star, in tile order; the centre is in planet space.
    centres: Vec<(TileId, V3)>,
    /// World pixels to planet units.
    px: f64,
    /// The star in its own frame, built once.
    model: Vec<Tri>,
}

impl StarPlaces {
    /// The stars of `snapshot`: one over each tile whose [`star_lift`] is `Some`. `capitals` are the
    /// castles built for the same snapshot, whose real pole tops the capital stars clear; `None`
    /// falls back to the castle bound.
    ///
    /// # Panics
    /// When `frames` and `snapshot` disagree on the tile count.
    pub fn place(
        snapshot: &WorldSnapshot,
        frames: &Frames,
        look: &UnitLook,
        capitals: Option<&Capitals>,
    ) -> Self {
        assert_eq!(
            frames.tiles.len(),
            snapshot.tiles.len(),
            "one frame per tile"
        );
        let centres = snapshot
            .ids()
            .zip(&snapshot.tiles)
            .filter_map(|(id, tile)| {
                let castle_top = capitals.and_then(|c| c.top(id));
                let lift = star_lift(tile, look.pawn, castle_top)?;
                let stand = Stand::on(frames, id);
                Some((id, add(stand.g, mul(stand.up, lift * frames.px))))
            })
            .collect();
        Self {
            centres,
            px: frames.px,
            model: star(),
        }
    }

    /// The tiles that show a star, in tile order.
    pub fn tiles(&self) -> impl Iterator<Item = TileId> + '_ {
        self.centres.iter().map(|&(id, _)| id)
    }

    /// Number of stars.
    pub fn len(&self) -> usize {
        self.centres.len()
    }

    /// `true` when no tile shows a star.
    pub fn is_empty(&self) -> bool {
        self.centres.is_empty()
    }

    /// Vertices of the posed mesh: the same for every pose, so a mesh uploaded once can be
    /// rewritten in place every frame.
    pub fn vertex_count(&self) -> usize {
        self.centres.len() * self.model.len() * 3
    }

    /// Writes every star, oriented for one frame, into `mesh`, replacing what it held but keeping
    /// its allocations, so posing every frame into the same mesh allocates nothing after the first.
    ///
    /// `mount` is the camera's orientation as a quaternion `[x, y, z, w]` expressed in the frame
    /// the mesh is drawn in — the planet's, so the app passes the inverse of the planet's rotation
    /// times the camera's. `seconds` is the [`StarClock`]. The mesh is flat-shaded,
    /// vertex-coloured, closed and wound outward for a back-face-culled Lambert material, with one
    /// `face_tile` entry per triangle and no uvs.
    ///
    /// # Panics
    /// When `mount` is not a finite non-zero quaternion.
    pub fn pose(&self, mount: [f64; 4], seconds: f64, mesh: &mut MeshData) {
        self.pose_with(mount, seconds, mesh, |_| Some([0.0; 3]));
    }

    /// [`StarPlaces::pose`], each star moved by `shift` of its tile, in world units, or left out
    /// where `shift` gives `None`: a star rides with its unit while an animation carries the unit
    /// from where it was to the tile the star belongs to, and is not shown while that unit is not.
    /// Leaving stars out changes the vertex count; moving them does not.
    ///
    /// # Panics
    /// When `mount` is not a finite non-zero quaternion.
    pub fn pose_with(
        &self,
        mount: [f64; 4],
        seconds: f64,
        mesh: &mut MeshData,
        shift: impl Fn(TileId) -> Option<V3>,
    ) {
        let spin = star_spin(seconds);
        // The whole turn, mount after spin, as the images of the star's three axes.
        let basis = [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]];
        let [mx, my, mz] = basis.map(|a| rotate(mount, a));
        let [ax, ay, az] = basis.map(|a| {
            let r = rot_y(a, spin);
            add(mul(mx, r[0]), add(mul(my, r[1]), mul(mz, r[2])))
        });
        let turn = |v: V3| add(mul(ax, v[0]), add(mul(ay, v[1]), mul(az, v[2])));
        mesh.positions.clear();
        mesh.normals.clear();
        mesh.uvs.clear();
        mesh.colors.clear();
        mesh.face_tile.clear();
        for &(id, centre) in &self.centres {
            let Some(by) = shift(id) else { continue };
            let centre = add(centre, by);
            for t in &self.model {
                let n = turn(t.n);
                for p in t.p {
                    mesh.push_vertex(add(centre, mul(turn(p), self.px)), n);
                    mesh.colors.extend(t.c.map(|v| v as f32));
                }
                mesh.face_tile.push(id);
            }
        }
    }
}

/// Every star of a snapshot as one mesh, oriented for one frame: [`StarPlaces::place`] then
/// [`StarPlaces::pose`] into a new mesh. Empty when no tile shows a star.
///
/// # Panics
/// When `frames` and `snapshot` disagree on the tile count, or `mount` is not a finite non-zero
/// quaternion.
pub fn build_stars(
    snapshot: &WorldSnapshot,
    frames: &Frames,
    look: &UnitLook,
    capitals: Option<&Capitals>,
    mount: [f64; 4],
    seconds: f64,
) -> MeshData {
    let mut mesh = MeshData::default();
    StarPlaces::place(snapshot, frames, look, capitals).pose(mount, seconds, &mut mesh);
    mesh
}

/// `v` rotated by the quaternion `q = [x, y, z, w]`, normalised first.
fn rotate(q: [f64; 4], v: V3) -> V3 {
    let m = (q[0] * q[0] + q[1] * q[1] + q[2] * q[2] + q[3] * q[3]).sqrt();
    assert!(
        m.is_finite() && m > 0.0,
        "the star mount must be a finite non-zero quaternion, got {q:?}"
    );
    let u = [q[0] / m, q[1] / m, q[2] / m];
    let w = q[3] / m;
    // v + 2w (u × v) + 2 u × (u × v)
    let uv = cross(u, v);
    add(v, add(mul(uv, 2.0 * w), mul(cross(u, uv), 2.0)))
}

/// The star in its own frame, in world pixels, centred on the origin, its face toward `+z` and its
/// first point toward `+y`.
fn star() -> Vec<Tri> {
    let mut ring: Vec<[f64; 2]> = Vec::with_capacity(STAR_POINTS * 3);
    let step = std::f64::consts::TAU / STAR_POINTS as f64;
    for i in 0..STAR_POINTS {
        let a = std::f64::consts::FRAC_PI_2 + i as f64 * step;
        let n = [js::cos(a), js::sin(a)];
        let t = [-n[1], n[0]];
        let b = a + step / 2.0;
        let tip = |s: f64| {
            [
                n[0] * STAR_RADIUS_WP + s * t[0] * STAR_CLIP_WP,
                n[1] * STAR_RADIUS_WP + s * t[1] * STAR_CLIP_WP,
            ]
        };
        ring.push(tip(-1.0));
        ring.push(tip(1.0));
        ring.push([js::cos(b) * STAR_INNER_WP, js::sin(b) * STAR_INNER_WP]);
    }
    let front = STAR_FRONT.map(|h| tone(hex_rgb(h)));
    let back = STAR_BACK.map(|h| tone(hex_rgb(h)));
    let edge = tone(hex_rgb(STAR_EDGE));
    let mut tris = Vec::with_capacity(ring.len() * 4);
    let mut tri = |p: [V3; 3], c: [f64; 3]| {
        let n = norm(cross(sub(p[1], p[0]), sub(p[2], p[0])));
        tris.push(Tri { p, n, c });
    };
    let at = |q: [f64; 2], z: f64| [q[0], q[1], z];
    for i in 0..ring.len() {
        let (a, b) = (ring[i], ring[(i + 1) % ring.len()]);
        // The facet running from a tip's far corner to the next inner corner catches the light.
        let lit = usize::from(i % 3 == 1);
        tri(
            [
                [0.0, 0.0, STAR_BOSS_WP],
                at(a, STAR_RIM_WP),
                at(b, STAR_RIM_WP),
            ],
            front[lit],
        );
        tri(
            [
                [0.0, 0.0, -STAR_BOSS_WP],
                at(b, -STAR_RIM_WP),
                at(a, -STAR_RIM_WP),
            ],
            back[lit],
        );
        let quad = [
            at(a, STAR_RIM_WP),
            at(a, -STAR_RIM_WP),
            at(b, -STAR_RIM_WP),
            at(b, STAR_RIM_WP),
        ];
        tri([quad[0], quad[1], quad[2]], edge);
        tri([quad[0], quad[2], quad[3]], edge);
    }
    tris
}

/// Mean of a set of points.
#[cfg(test)]
fn centre_of(points: &[V3]) -> V3 {
    let mut s = [0.0; 3];
    for p in points {
        s = add(s, *p);
    }
    mul(s, 1.0 / points.len() as f64)
}

#[cfg(test)]
#[allow(clippy::pedantic)]
mod tests {
    use super::*;
    use cl_hexsphere::{HexSphere, compute_tile_frames};
    use cl_model::{Cover, Faction, TileId, UnitKind, UnitView};
    use cl_noise::vec::{dot, len};

    use crate::units::{CAPITAL_TOP_WP, unit_floor, unit_height};

    const IDENTITY: [f64; 4] = [0.0, 0.0, 0.0, 1.0];

    fn land(frequency: u8) -> (HexSphere, WorldSnapshot) {
        let sphere = HexSphere::build(frequency);
        let snapshot = WorldSnapshot {
            frequency,
            seed: 1,
            tiles: vec![TileState::land(); sphere.len()],
        };
        (sphere, snapshot)
    }

    fn unit(kind: UnitKind, can_act: bool) -> Option<UnitView> {
        Some(UnitView {
            kind,
            owner: Faction::Yellow,
            can_act,
        })
    }

    fn capital(can_build: bool) -> TileState {
        TileState {
            cover: Cover::Capital,
            owner: Some(Faction::Yellow),
            can_build,
            ..TileState::land()
        }
    }

    /// Vertices of the star over tile `id`, as `f64`.
    fn star_points(mesh: &MeshData, id: usize) -> Vec<V3> {
        mesh.positions
            .as_chunks::<9>()
            .0
            .iter()
            .zip(&mesh.face_tile)
            .filter(|(_, t)| **t == TileId(id as u32))
            .flat_map(|(tri, _)| {
                tri.as_chunks::<3>()
                    .0
                    .iter()
                    .map(|v| [f64::from(v[0]), f64::from(v[1]), f64::from(v[2])])
                    .collect::<Vec<_>>()
            })
            .collect()
    }

    #[test]
    fn pose_with_moves_or_leaves_out_single_stars_and_no_shift_is_pose() {
        let (sphere, mut snapshot) = land(3);
        let (a, b) = (TileId(4), TileId(30));
        snapshot.tile_mut(a).unit = unit(UnitKind::Pawn, true);
        snapshot.tile_mut(b).unit = unit(UnitKind::Knight, true);
        let frames = compute_tile_frames(&sphere, &snapshot.levels());
        let places = StarPlaces::place(&snapshot, &frames, &UnitLook::default(), None);
        let mount = [0.1, -0.3, 0.2, 0.9];
        let mut plain = MeshData::default();
        places.pose(mount, 2.5, &mut plain);
        let mut same = MeshData::default();
        places.pose_with(mount, 2.5, &mut same, |_| Some([0.0; 3]));
        assert_eq!(same, plain);

        let by = [0.25, -0.5, 1.0];
        let mut moved = MeshData::default();
        places.pose_with(mount, 2.5, &mut moved, |t| {
            Some(if t == a { by } else { [0.0; 3] })
        });
        assert_eq!(moved.vertex_count(), plain.vertex_count());
        for (p, q) in star_points(&moved, a.index())
            .iter()
            .zip(star_points(&plain, a.index()))
        {
            assert!(len(sub(*p, add(q, by))) < 1e-5, "{p:?} vs {q:?}");
        }
        assert_eq!(
            star_points(&moved, b.index()),
            star_points(&plain, b.index())
        );

        let mut hidden = MeshData::default();
        places.pose_with(mount, 2.5, &mut hidden, |t| (t != a).then_some([0.0; 3]));
        assert!(star_points(&hidden, a.index()).is_empty());
        assert_eq!(
            star_points(&hidden, b.index()),
            star_points(&plain, b.index())
        );
        assert_eq!(hidden.vertex_count() * 2, plain.vertex_count());
    }

    #[test]
    fn the_star_is_a_closed_five_point_token_with_clipped_tips_and_a_one_pixel_rim() {
        let tris = star();
        assert_eq!(
            tris.len(),
            STAR_POINTS * 3 * 4,
            "15 corners, four triangles each"
        );
        let tip = (STAR_RADIUS_WP * STAR_RADIUS_WP + STAR_CLIP_WP * STAR_CLIP_WP).sqrt();
        let mut reach: f64 = 0.0;
        for t in &tris {
            for p in t.p {
                reach = reach.max((p[0] * p[0] + p[1] * p[1]).sqrt());
                assert!(p[2].abs() <= STAR_BOSS_WP);
            }
            // A closed solid around its centre: every face looks away from it.
            let c = centre_of(&t.p);
            assert!(dot(t.n, c) > 0.0, "{:?} faces inward", t.p);
        }
        assert!((reach - tip).abs() < 1e-12, "{reach} vs {tip}");
        // The rim is exactly one pixel deep.
        let edge = tone(hex_rgb(STAR_EDGE));
        for t in tris.iter().filter(|t| t.c == edge) {
            assert!(t.p.iter().all(|p| (p[2].abs() - STAR_RIM_WP).abs() < 1e-15));
            assert!(t.n[2].abs() < 1e-12, "the rim stands square to the face");
        }
        // The first point is straight up.
        let top = tris
            .iter()
            .flat_map(|t| t.p)
            .fold([0.0, f64::NEG_INFINITY, 0.0], |a, p| {
                if p[1] > a[1] { p } else { a }
            });
        assert!(top[1] > STAR_RADIUS_WP - 0.1 && top[0].abs() <= STAR_CLIP_WP + 1e-12);
    }

    #[test]
    fn r_ui_01_a_unit_shows_a_star_only_while_it_can_act() {
        for kind in [UnitKind::Pawn, UnitKind::Warrior, UnitKind::Knight] {
            for cover in [Cover::None, Cover::Field, Cover::Forest, Cover::Town] {
                let mut tile = TileState {
                    cover,
                    unit: unit(kind, false),
                    ..TileState::land()
                };
                assert_eq!(
                    star_lift(&tile, PawnLook::A, None),
                    None,
                    "{kind:?} on {cover:?}"
                );
                tile.unit = unit(kind, true);
                let top = unit_floor(cover) + unit_height(kind, PawnLook::A);
                let want = top.ceil() + UNIT_CLEARANCE_WP + STAR_RADIUS_WP;
                assert_eq!(
                    star_lift(&tile, PawnLook::A, None),
                    Some(want),
                    "{kind:?} {cover:?}"
                );
            }
        }
        // Pawn B is taller and its top is not on a whole pixel: the star rounds up past the hat.
        let tile = TileState {
            unit: unit(UnitKind::Pawn, true),
            ..TileState::land()
        };
        assert_eq!(star_lift(&tile, PawnLook::B, None), Some(11.0 + 2.0 + 3.0));
        // The knight's pennant counts: 2 + 9.8 rounds up to 12.
        let knight = TileState {
            unit: unit(UnitKind::Knight, true),
            ..TileState::land()
        };
        assert_eq!(
            star_lift(&knight, PawnLook::A, None),
            Some(12.0 + 2.0 + 3.0)
        );
    }

    #[test]
    fn r_ui_02_a_capital_shows_a_star_over_its_banner_only_while_it_can_build() {
        assert_eq!(star_lift(&capital(false), PawnLook::A, None), None);
        assert_eq!(
            star_lift(&capital(true), PawnLook::A, None),
            Some(CAPITAL_TOP_WP + UNIT_CLEARANCE_WP + STAR_RADIUS_WP)
        );
        // A unit on its own capital tops the stack: one star above the unit, for either flag.
        let floor = unit_floor(Cover::Capital);
        let over_unit = floor + unit_height(UnitKind::Warrior, PawnLook::A) + 2.0 + 3.0;
        for (can_build, can_act) in [(true, false), (false, true), (true, true)] {
            let mut tile = capital(can_build);
            tile.unit = unit(UnitKind::Warrior, can_act);
            assert_eq!(star_lift(&tile, PawnLook::A, None), Some(over_unit));
        }
        let mut idle = capital(false);
        idle.unit = unit(UnitKind::Warrior, false);
        assert_eq!(star_lift(&idle, PawnLook::A, None), None);
    }

    #[test]
    fn r_ui_02_the_capital_star_is_anchored_over_the_capital_tile_centre() {
        let (sphere, mut snapshot) = land(6);
        let id = 77;
        snapshot.tiles[id] = capital(true);
        let frames = compute_tile_frames(&sphere, &snapshot.levels());
        let mesh = build_stars(
            &snapshot,
            &frames,
            &UnitLook::default(),
            None,
            IDENTITY,
            0.0,
        );
        assert!(mesh.validate().is_ok(), "{:?}", mesh.validate());
        assert_eq!(mesh.triangle_count(), 60);
        let tf = &frames.tiles[id];
        let want = add(tf.mid, mul(norm(tf.normal), 19.0 * frames.px));
        let got = centre_of(&star_points(&mesh, id));
        assert!(len(sub(got, want)) < 1e-6, "{got:?} vs {want:?}");
    }

    #[test]
    fn stars_follow_the_snapshot_flags_one_per_showing_tile() {
        let (sphere, mut snapshot) = land(4);
        let frames = compute_tile_frames(&sphere, &snapshot.levels());
        let look = UnitLook::default();
        assert!(build_stars(&snapshot, &frames, &look, None, IDENTITY, 1.0).is_empty());
        snapshot.tiles[2].unit = unit(UnitKind::Pawn, true);
        snapshot.tiles[9].unit = unit(UnitKind::Knight, false);
        snapshot.tiles[30] = capital(true);
        snapshot.tiles[31] = capital(false);
        snapshot.tiles[50].cover = Cover::Town;
        snapshot.tiles[50].unit = unit(UnitKind::Warrior, true);
        let mesh = build_stars(&snapshot, &frames, &look, None, IDENTITY, 1.0);
        assert!(mesh.validate().is_ok());
        assert_eq!(mesh.colors.len(), mesh.positions.len());
        let mut tiles: Vec<u32> = mesh.face_tile.iter().map(|t| t.0).collect();
        tiles.dedup();
        assert_eq!(tiles, [2, 30, 50]);
        for &id in &[2usize, 30, 50] {
            let tf = &frames.tiles[id];
            let lift = star_lift(&snapshot.tiles[id], look.pawn, None).unwrap();
            let want = add(tf.mid, mul(norm(tf.normal), lift * frames.px));
            let got = centre_of(&star_points(&mesh, id));
            assert!(len(sub(got, want)) < 1e-6, "tile {id}");
        }
    }

    #[test]
    fn the_star_turns_once_every_eight_seconds_on_a_camera_mount() {
        let (sphere, mut snapshot) = land(3);
        let id = 4;
        snapshot.tiles[id].unit = unit(UnitKind::Pawn, true);
        let frames = compute_tile_frames(&sphere, &snapshot.levels());
        let px = frames.px;
        let look = UnitLook::default();
        // Camera turned 30 degrees about x and 50 about y.
        let qx = [js::sin(0.2618), 0.0, 0.0, js::cos(0.2618)];
        let qy = [0.0, js::sin(0.4363), 0.0, js::cos(0.4363)];
        let mul_q = |a: [f64; 4], b: [f64; 4]| {
            [
                a[3] * b[0] + a[0] * b[3] + a[1] * b[2] - a[2] * b[1],
                a[3] * b[1] - a[0] * b[2] + a[1] * b[3] + a[2] * b[0],
                a[3] * b[2] + a[0] * b[1] - a[1] * b[0] + a[2] * b[3],
                a[3] * b[3] - a[0] * b[0] - a[1] * b[1] - a[2] * b[2],
            ]
        };
        for mount in [IDENTITY, mul_q(qy, qx)] {
            let cam_back = rotate(mount, [0.0, 0.0, 1.0]);
            let cam_right = rotate(mount, [1.0, 0.0, 0.0]);
            let cam_up = rotate(mount, [0.0, 1.0, 0.0]);
            let lift = star_lift(&snapshot.tiles[id], look.pawn, None).unwrap();
            let tf = &frames.tiles[id];
            let centre = add(tf.mid, mul(norm(tf.normal), lift * px));
            let probe = |t: f64| {
                let mesh = build_stars(&snapshot, &frames, &look, None, mount, t);
                let pts = star_points(&mesh, id);
                // The front boss is the vertex furthest along the star's face; the top tip's two
                // corners are the furthest along its first point.
                let boss = pts
                    .iter()
                    .copied()
                    .filter(|p| (len(sub(*p, centre)) / px - STAR_BOSS_WP).abs() < 1e-4)
                    .collect::<Vec<_>>();
                let up = pts
                    .iter()
                    .copied()
                    .max_by(|a, b| {
                        dot(sub(*a, centre), cam_up).total_cmp(&dot(sub(*b, centre), cam_up))
                    })
                    .unwrap();
                (boss, up)
            };
            for (t, face) in [
                (0.0, cam_back),
                (2.0, cam_right),
                (4.0, mul(cam_back, -1.0)),
                (8.0, cam_back),
            ] {
                let (boss, up) = probe(t);
                assert_eq!(boss.len(), 2 * 15, "t={t}: the two bosses, once per facet");
                // Both bosses lie on the face axis, one on each side.
                let along: Vec<f64> = boss
                    .iter()
                    .map(|p| dot(norm(sub(*p, centre)), face))
                    .collect();
                assert!(
                    along.iter().all(|d| (d.abs() - 1.0).abs() < 1e-4),
                    "t={t}: {along:?}"
                );
                let front = boss
                    .iter()
                    .copied()
                    .max_by(|a, b| {
                        dot(sub(*a, centre), face).total_cmp(&dot(sub(*b, centre), face))
                    })
                    .unwrap();
                let fz = dot(norm(sub(front, centre)), face);
                assert!((fz - 1.0).abs() < 1e-4, "t={t}: face {fz}");
                // Turning about its own vertical never tips the star: its first point stays up.
                let rise = dot(sub(up, centre), cam_up) / px;
                assert!((rise - STAR_RADIUS_WP).abs() < 1e-3, "t={t}: up {rise}");
            }
            // At a quarter turn the face is edge-on to the camera.
            let (boss, _) = probe(2.0);
            for p in &boss {
                assert!(dot(norm(sub(*p, centre)), cam_back).abs() < 1e-4);
            }
        }
    }

    #[test]
    fn the_star_angle_is_periodic_and_zero_and_eight_seconds_build_the_same_mesh() {
        assert_eq!(star_spin(0.0), 0.0);
        assert_eq!(star_spin(8.0), 0.0);
        assert!((star_spin(2.0) - std::f64::consts::FRAC_PI_2).abs() < 1e-15);
        assert!((star_spin(-2.0) - 3.0 * std::f64::consts::FRAC_PI_2).abs() < 1e-15);
        for bad in [f64::NAN, f64::INFINITY, f64::NEG_INFINITY] {
            assert_eq!(star_spin(bad), 0.0, "{bad}");
        }
        let (sphere, mut snapshot) = land(3);
        snapshot.tiles[0].unit = unit(UnitKind::Pawn, true);
        let frames = compute_tile_frames(&sphere, &snapshot.levels());
        let look = UnitLook::default();
        let a = build_stars(&snapshot, &frames, &look, None, IDENTITY, 0.0);
        let b = build_stars(&snapshot, &frames, &look, None, IDENTITY, 8.0);
        assert_eq!(a, b);
    }

    #[test]
    fn the_clock_wraps_ignores_bad_steps_and_stands_still_under_reduced_motion() {
        let mut c = StarClock::default();
        c.advance(3.0, false);
        assert_eq!(c.seconds(), 3.0);
        c.advance(1.0, true);
        assert_eq!(c.seconds(), 3.0, "reduced motion holds the angle");
        c.advance(6.5, false);
        assert_eq!(c.seconds(), 1.5, "wraps at the period");
        for bad in [-1.0, 0.0, f64::NAN, f64::INFINITY] {
            c.advance(bad, false);
            assert_eq!(c.seconds(), 1.5, "{bad} ignored");
        }
    }

    #[test]
    fn stars_draw_no_generation_randomness_the_world_seed_changes_nothing() {
        let (sphere, mut snapshot) = land(4);
        snapshot.tiles[11].unit = unit(UnitKind::Knight, true);
        snapshot.tiles[12] = capital(true);
        let frames = compute_tile_frames(&sphere, &snapshot.levels());
        let look = UnitLook::default();
        let a = build_stars(&snapshot, &frames, &look, None, IDENTITY, 2.5);
        snapshot.seed = 987_654;
        let b = build_stars(&snapshot, &frames, &look, None, IDENTITY, 2.5);
        assert_eq!(a, b);
    }

    #[test]
    fn posing_into_a_used_mesh_replaces_it_and_matches_a_fresh_build() {
        let (sphere, mut snapshot) = land(4);
        snapshot.tiles[3].unit = unit(UnitKind::Pawn, true);
        snapshot.tiles[9].unit = unit(UnitKind::Warrior, false);
        snapshot.tiles[12] = capital(true);
        let frames = compute_tile_frames(&sphere, &snapshot.levels());
        let look = UnitLook::default();
        let places = StarPlaces::place(&snapshot, &frames, &look, None);
        assert_eq!(places.tiles().collect::<Vec<_>>(), [TileId(3), TileId(12)]);
        assert_eq!(places.len(), 2);
        assert!(!places.is_empty());
        let mount = [0.1, -0.4, 0.2, 0.9];
        // A mesh left over from another pose, and from something else entirely.
        let mut mesh = build_stars(&snapshot, &frames, &look, None, IDENTITY, 1.0);
        mesh.uvs.extend([0.5, 0.5]);
        let capacity = mesh.positions.capacity();
        places.pose(mount, 5.25, &mut mesh);
        assert_eq!(
            mesh,
            build_stars(&snapshot, &frames, &look, None, mount, 5.25)
        );
        assert_eq!(mesh.vertex_count(), places.vertex_count());
        assert_eq!(mesh.positions.capacity(), capacity, "no reallocation");
        mesh.validate().unwrap();
        // No star anywhere: an empty mesh, however full it was.
        let none = StarPlaces::place(&land(4).1, &frames, &look, None);
        assert!(none.is_empty());
        none.pose(mount, 0.0, &mut mesh);
        assert!(mesh.is_empty() && mesh.face_tile.is_empty() && mesh.colors.is_empty());
        assert_eq!(none.vertex_count(), 0);
    }

    #[test]
    #[should_panic(expected = "finite non-zero quaternion")]
    fn a_zero_mount_is_refused() {
        let (sphere, mut snapshot) = land(3);
        snapshot.tiles[0].unit = unit(UnitKind::Pawn, true);
        let frames = compute_tile_frames(&sphere, &snapshot.levels());
        build_stars(
            &snapshot,
            &frames,
            &UnitLook::default(),
            None,
            [0.0; 4],
            0.0,
        );
    }
}
