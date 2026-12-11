//! The two shells built from the tiling alone: the atmosphere rim and the cloud deck shell, plus
//! the stack of decks that ride the second one.

use cl_hexsphere::{Frames, HexSphere};
use cl_model::MeshData;
use cl_model::world::{ATMO_PX, CLOUD_LIFT_PX, CLOUD_PX, RADIUS};
use cl_noise::js::{cos, hypot2, sin};
use cl_noise::vec::{add, mul, norm};
use cl_pixelart::CLOUD_DECKS;

/// A mesh on a sphere shell, with the radius the app needs for the halo and the deck spacing.
#[derive(Debug, Clone, PartialEq)]
pub struct Shell {
    /// Shell radius in world units.
    pub radius: f64,
    /// The mesh.
    pub mesh: MeshData,
}

/// The atmosphere: the same tiling `ATMO_PX` above the land shell, built with its winding
/// reversed. The near half becomes back-facing and is culled, so it never hides the planet, while
/// the far half shows as a rim beyond the silhouette. Unlit and untextured: one flat tone.
pub fn build_atmosphere(sphere: &HexSphere, px: f64) -> Shell {
    let rad = RADIUS + ATMO_PX * px;
    let mut mesh = MeshData::default();
    for t in &sphere.tiles {
        let mut mid = [0.0, 0.0, 0.0];
        for &p in &t.corners {
            mid = add(mid, p);
        }
        let mid = mul(mid, rad / t.sides() as f64);
        let nn = mul(norm(mid), -1.0); // normals point inward, like the faces
        for k in 0..t.sides() {
            let a = mul(t.corners[k], rad);
            let b = mul(t.corners[(k + 1) % t.sides()], rad);
            // b before a: this is the inversion
            mesh.push_vertex(mid, nn);
            mesh.push_vertex(b, nn);
            mesh.push_vertex(a, nn);
        }
    }
    Shell { radius: rad, mesh }
}

/// One shell shared by every cloud deck, `ATMO_PX + CLOUD_PX` above the land, mapped
/// cylindrically and equal-area in latitude (`v` tracks the sine, not the angle) so a texture
/// offset equals a rotation of the sky and one texel covers one world pixel everywhere. Tiles on
/// the axis have no longitude and take a single flat sample.
pub fn build_cloud_shell(sphere: &HexSphere, frames: &Frames, px: f64) -> Shell {
    let rad = RADIUS + (ATMO_PX + CLOUD_PX) * px;
    let tau = 2.0 * std::f64::consts::PI;
    let lon = |n: [f64; 3]| libm::atan2(n[2], n[0]) / tau + 0.5;
    let lat = |n: [f64; 3]| 0.5 + 0.5 * n[1];
    let mut mesh = MeshData::default();
    for (t, frame) in sphere.tiles.iter().zip(&frames.tiles) {
        let mut mid = [0.0, 0.0, 0.0];
        for &p in &t.corners {
            mid = add(mid, p);
        }
        let nc = norm(mid);
        let mid = mul(nc, rad);
        let polar = hypot2(nc[0], nc[2]) < sin(frame.unit_circum * 1.05);
        let u0 = lon(nc);
        let u_of = |n: [f64; 3]| {
            if polar {
                return u0;
            }
            let mut u = lon(n);
            while u - u0 > 0.5 {
                u -= 1.0;
            }
            while u0 - u > 0.5 {
                u += 1.0;
            }
            u
        };
        let v_of = |n: [f64; 3]| if polar { lat(nc) } else { lat(n) };
        let uc = [u0, lat(nc)];
        for k in 0..t.sides() {
            let ca = t.corners[k];
            let cb = t.corners[(k + 1) % t.sides()];
            mesh.push_vertex(mid, nc);
            mesh.push_vertex(mul(ca, rad), nc);
            mesh.push_vertex(mul(cb, rad), nc);
            mesh.uvs.extend([
                uc[0] as f32,
                uc[1] as f32,
                u_of(ca) as f32,
                v_of(ca) as f32,
                u_of(cb) as f32,
                v_of(cb) as f32,
            ]);
        }
    }
    Shell { radius: rad, mesh }
}

/// Resting outer angle of the see-through hole, in radians. The camera's distance drives the cap
/// from here (its own issue); at rest the hole is shut and these only seed the uniform.
pub const HOLE_REST_OUT: f64 = 0.7;
/// Resting inner angle of the see-through hole, in radians.
pub const HOLE_REST_IN: f64 = 0.3;
/// How far the hole is open at rest: 1 is shut, so the cap has no effect until something opens it.
pub const HOLE_REST_OPEN: f64 = 1.0;

/// The resting cap as the deck's shader wants it: cosine of the outer angle, cosine of the inner,
/// and how far the hole is open. What the prototype seeds the uniform with before the first frame
/// drives it; [`hole_at`] takes over from there.
pub fn hole_rest() -> [f64; 3] {
    [cos(HOLE_REST_OUT), cos(HOLE_REST_IN), HOLE_REST_OPEN]
}

/// Camera distance at which the see-through opening begins.
pub const SEE_FAR: f64 = 6.0;
/// Camera distance at which it is fully open. The window sits almost at full zoom-out on purpose:
/// the camera opens at 3.3 and closes at 1.35, so a window of 3.0 to 1.7 meant the effect had not
/// begun at the distance the app starts on.
pub const SEE_NEAR: f64 = 5.0;
/// How far open the hole goes: the alpha every deck texel is multiplied by at the centre.
pub const SEE_MIN: f64 = 0.02;
/// Angular radius of the opening at [`SEE_FAR`], in degrees.
pub const HOLE_DEG_FAR: f64 = 24.0;
/// Angular radius at [`SEE_NEAR`], in degrees.
pub const HOLE_DEG_NEAR: f64 = 64.0;
/// Inner share of the opening that clears fully; the rest is the dithered rim.
pub const HOLE_CORE: f64 = 0.40;

/// The see-through cap for a camera distance: cosine of the outer angle, cosine of the inner, and
/// how far the hole is open (1 shut).
///
/// Scrolling in opens a *hole* in the weather over whatever the camera points at rather than
/// thinning the whole sky. The opening widens and deepens together as the camera closes in, and
/// because the dither lives in the texture at one texel per world pixel, its rim breaks into
/// world-pixel speckle on its own: the further from the centre, the fewer ranks are knocked out.
///
/// The fade is linear, not squared, because squaring held it off until the very last of the travel.
pub fn hole_at(camera_distance: f64) -> [f64; 3] {
    let near = ((SEE_FAR - camera_distance) / (SEE_FAR - SEE_NEAR)).clamp(0.0, 1.0);
    let open = 1.0 - (1.0 - SEE_MIN) * near;
    let rad = (HOLE_DEG_FAR + (HOLE_DEG_NEAR - HOLE_DEG_FAR) * near) * std::f64::consts::PI / 180.0;
    [cos(rad), cos(rad * HOLE_CORE), open]
}

/// Where one cloud deck sits on the shared shell. The decks differ only in how far they are scaled
/// out, the tint they are drawn in, and the order they are drawn in — the geometry is the same
/// shell for all three, as it is in the prototype.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Deck {
    /// Factor the shared shell is scaled by, so deck `k` sits `k * CLOUD_LIFT_PX` above the first.
    pub scale: f64,
    /// Tint the deck is drawn in; the texture itself is white.
    pub tone: &'static str,
    /// The prototype's `renderOrder`: decks are drawn low to high.
    pub render_order: i32,
}

/// The cloud stack: one shell and the three decks that ride it, outermost tint last.
#[derive(Debug, Clone, PartialEq)]
pub struct Clouds {
    /// The shell every deck is drawn from.
    pub shell: Shell,
    /// The decks, parallel to `cl_pixelart::CLOUD_DECKS`.
    pub decks: [Deck; 3],
}

/// The cloud stack for a world. Scaling one shell rather than building three keeps the decks
/// exactly concentric and uploads a third of the geometry; the prototype shares its geometry the
/// same way.
pub fn build_clouds(sphere: &HexSphere, frames: &Frames, px: f64) -> Clouds {
    let shell = build_cloud_shell(sphere, frames, px);
    let decks = std::array::from_fn(|k| Deck {
        scale: (shell.radius + k as f64 * CLOUD_LIFT_PX * px) / shell.radius,
        tone: CLOUD_DECKS[k].tone,
        render_order: k as i32,
    });
    Clouds { shell, decks }
}

#[cfg(test)]
#[allow(clippy::pedantic)]
mod tests {
    use cl_hexsphere::compute_tile_frames;

    use super::*;

    #[test]
    fn the_hole_opens_as_the_camera_closes_in() {
        // Shut beyond the window, fully open at and inside it.
        assert_eq!(hole_at(SEE_FAR)[2], 1.0);
        assert_eq!(hole_at(SEE_FAR + 1.0)[2], 1.0);
        assert!((hole_at(SEE_NEAR)[2] - SEE_MIN).abs() < 1e-12);
        // The app opens at 3.3, inside the window, so the hole is open on the first frame — which
        // is the whole point of putting the window up at 6.0 to 5.0.
        assert!((hole_at(3.3)[2] - SEE_MIN).abs() < 1e-12);
        assert!((hole_at(1.35)[2] - SEE_MIN).abs() < 1e-12);

        // Widening and deepening move together, and the core is always inside the rim. `cos` falls
        // as the angle grows, so a wider hole has the *smaller* outer cosine.
        let (far, near) = (hole_at(SEE_FAR), hole_at(SEE_NEAR));
        assert!(near[0] < far[0], "the opening widens: {near:?} vs {far:?}");
        assert!(near[2] < far[2], "and deepens");
        for d in [SEE_FAR, 5.5, SEE_NEAR, 3.3, 1.35] {
            let h = hole_at(d);
            assert!(h[1] > h[0], "core inside rim at {d}: {h:?}");
            assert!((SEE_MIN..=1.0).contains(&h[2]), "open in range at {d}");
        }
        // Halfway through the window is halfway through the fade: it is linear, not squared.
        let mid = hole_at((SEE_FAR + SEE_NEAR) / 2.0);
        assert!((mid[2] - (1.0 - (1.0 - SEE_MIN) * 0.5)).abs() < 1e-12);
    }

    #[test]
    fn each_deck_texel_is_drawn_at_the_latitude_it_was_generated_for() {
        // The shell maps latitude to `v` (north at 1), the sky generates image row `j` at the
        // latitude whose sine is `2 (j + 0.5) / H - 1`, and the texture's upload order decides
        // which image row the GPU reads at a given `v`. All three have to agree, or the weather
        // comes out mirrored north to south while the shell and the field are each right alone.
        let sphere = HexSphere::build(4);
        let frames = compute_tile_frames(&sphere, &vec![0; sphere.len()]);
        let shell = build_cloud_shell(&sphere, &frames, frames.px);
        let sky = cl_pixelart::make_cloud_sky(cl_pixelart::sky_seed(31676));
        let h = sky.height as usize;
        let stride = sky.width as usize * 4;
        let (mut checked, mut edges) = (0, 0);
        for deck in &sky.decks {
            let rows = deck.upload_rows();
            // Every third vertex is a fan's centre, which sits on the tile's own direction.
            for (pos, uv) in shell.mesh.positions.chunks(9).zip(shell.mesh.uvs.chunks(6)) {
                let n = norm([f64::from(pos[0]), f64::from(pos[1]), f64::from(pos[2])]);
                let sampled = ((f64::from(uv[1]) * h as f64).floor() as usize).min(h - 1);
                // Image row `j` is generated at sine `2 (j + 0.5) / H - 1`, so it covers the band
                // of sines `2 j / H - 1 .. 2 (j + 1) / H - 1`. A direction on a band's edge is
                // shared by two rows and either may be read, so it proves nothing either way.
                let band = (n[1] + 1.0) / 2.0 * h as f64;
                if (band - cl_noise::js::round(band)).abs() < 1e-4 {
                    edges += 1;
                    continue;
                }
                let generated = band.floor() as usize;
                assert_eq!(
                    &rows[sampled * stride..(sampled + 1) * stride],
                    &deck.image.data[generated * stride..(generated + 1) * stride],
                    "direction {n:?} samples upload row {sampled}, generated as image row \
                     {generated}"
                );
                checked += 1;
            }
        }
        // One fan centre per triangle, for every deck. The tiling is icosahedral, so whole rings of
        // tiles sit at sines such as ±1/2 and the poles, which fall on band edges; most do not.
        assert_eq!(
            checked + edges,
            sky.decks.len() * shell.mesh.vertex_count() / 3
        );
        assert!(edges * 4 < checked, "{edges} on an edge, {checked} checked");
    }

    #[test]
    fn shells_are_valid_and_sized() {
        let sphere = HexSphere::build(2);
        let frames = compute_tile_frames(&sphere, &vec![0; sphere.len()]);
        let air = build_atmosphere(&sphere, frames.px);
        assert!(air.mesh.validate().is_ok());
        assert_eq!(air.mesh.vertex_count(), 42 * 6 * 3 - 12 * 3);
        let clouds = build_cloud_shell(&sphere, &frames, frames.px);
        assert!(clouds.mesh.validate().is_ok());
        assert!(clouds.radius > air.radius);
        assert_eq!(clouds.mesh.uvs.len(), clouds.mesh.vertex_count() * 2);
    }
}
