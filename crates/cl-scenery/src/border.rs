//! Territory, prototype `coverLift`, `rebuildBorder`, `paintTile` and `setRing`: the outline around
//! claimed land, the warm shift on claimed ground, and the hover ring.
//!
//! A claimed tile is outlined only along edges whose neighbour has a different owner (or none), so
//! a connected territory reads as one shape with no seam inside it. The outline is a ribbon inset
//! into the tile by one texture pixel, so it stays locked to the art grid at every zoom level and
//! world size.

use cl_hexsphere::{Frames, HexSphere};
use cl_model::world::RADIUS;
use cl_model::{Cover, MeshData, TileId, WorldSnapshot};
use cl_noise::vec::{V3, add, dot, len, mul, norm, sub};

use crate::capitals::CASTLE_TOP_MAX_WP;
use crate::terrain::Terrain;

/// The tallest thing a wood grows, in world pixels; the outline clears it.
pub const FOREST_TOP_PX: f64 = 15.0;
/// The tallest chimney in a village, in world pixels; the outline clears it.
pub const HOUSE_TOP_PX: f64 = 14.0;
/// Headroom between the tallest cover and the outline, in world pixels.
pub const COVER_CLEAR_PX: f64 = 1.5;
/// Outline height over farmland, in world pixels: the tallest crop stands 1.5.
pub const FIELD_LIFT_PX: f64 = 2.4;
/// Outline height over bare ground, as a fraction of [`RADIUS`]: just clear of the facet plane.
pub const BARE_LIFT: f64 = 0.0016;
/// The hover ring stands this much higher than the outline, so it is drawn over it.
pub const RING_OVER_BORDER: f64 = 1.15;
/// The hover ring's least height above the shell, as a fraction of the tile's radius.
pub const RING_MIN_LIFT: f64 = 0.004;
/// How far the outline is inset, in texels of the tile. As in the prototype, the inset is measured
/// along the slant from the facet centre up to the lifted edge, so over tall cover the ribbon is a
/// little narrower in plan than over bare ground.
pub const BORDER_TEXELS: f64 = 1.0;
/// The outline's colour, `0xRRGGBB`, drawn unlit.
pub const TERRITORY_COLOR: u32 = 0x00f2_b45c;
/// The hover ring's colour, `0xRRGGBB`, drawn unlit.
pub const HOVER_COLOR: u32 = 0x0058_c2b0;
/// The warm shift a claimed tile's ground takes, multiplied into its vertex colours, so a large
/// territory reads at a glance without the outline having to carry it alone.
pub const TERRITORY_TINT: [f64; 3] = [1.30, 1.00, 0.52];

/// The prototype's `coverLift`: how far an outline has to rise above `tile`'s facet to clear
/// whatever stands on it. Farmland is 1.5 world px and the tallest tree 15, so a single constant
/// would either bury the outline in the crowns or leave it hovering over bare grass.
///
/// A capital clears its castle's highest possible point, [`CASTLE_TOP_MAX_WP`] in global world
/// pixels (the castle is built in `frames.px`, not in the tile's texels), plus the usual
/// headroom. The prototype has no capitals, so no prototype outline changes.
///
/// # Panics
/// If `tile` is out of range for `snapshot` or `frames`.
pub fn cover_lift(frames: &Frames, snapshot: &WorldSnapshot, tile: TileId) -> f64 {
    let texel = frames.tiles[tile.index()].texel;
    match snapshot.tile(tile).cover {
        Cover::Forest => texel * (FOREST_TOP_PX + COVER_CLEAR_PX),
        Cover::Town => texel * (HOUSE_TOP_PX + COVER_CLEAR_PX),
        Cover::Capital => frames.px * CASTLE_TOP_MAX_WP + texel * COVER_CLEAR_PX,
        Cover::Field => texel * FIELD_LIFT_PX,
        Cover::None => BARE_LIFT * RADIUS,
    }
}

/// The prototype's `rebuildBorder`: one ribbon per claimed tile edge whose neighbour has another
/// owner, two triangles each, positions only (the material is unlit). Empty when nothing is
/// claimed.
///
/// # Panics
/// If `snapshot`, `frames` and `sphere` disagree on the tile count.
pub fn build_border(sphere: &HexSphere, frames: &Frames, snapshot: &WorldSnapshot) -> MeshData {
    assert_eq!(
        snapshot.tiles.len(),
        sphere.len(),
        "one tile state per tile"
    );
    assert_eq!(frames.tiles.len(), sphere.len(), "one frame per tile");
    let mut out = MeshData::default();
    for (t, frame) in sphere.tiles.iter().zip(&frames.tiles) {
        let Some(owner) = snapshot.tile(t.id).owner else {
            continue;
        };
        // Clear of the facet plane, and of anything growing on the tile.
        let off = mul(frame.normal, cover_lift(frames, snapshot, t.id));
        let rad = frame.radius;
        let mid = frame.mid;
        let width = BORDER_TEXELS * frame.texel;
        let sides = t.sides();
        for k in 0..sides {
            if snapshot.tile(t.edge_neighbors[k]).owner == Some(owner) {
                continue; // shared edge, no outline
            }
            let a = add(mul(t.corners[k], rad), off);
            let b = add(mul(t.corners[(k + 1) % sides], rad), off);
            let bd = norm(sub(b, a));
            let bv = sub(mid, a);
            // Each edge is inset by its own apothem: one scale for the whole tile is exact only
            // for a regular polygon, and tiles near the pentagons are not.
            let ap = len(sub(bv, mul(bd, dot(bv, bd))));
            let s = (ap - width) / ap;
            let ai = add(mid, add(mul(sub(a, mid), s), mul(off, 1.0 - s)));
            let bi = add(mid, add(mul(sub(b, mid), s), mul(off, 1.0 - s)));
            for p in [a, b, bi, a, bi, ai] {
                out.positions
                    .extend([p[0] as f32, p[1] as f32, p[2] as f32]);
            }
        }
    }
    out
}

/// The prototype's `paintTile`: `tile`'s ground takes [`TERRITORY_TINT`] if it is claimed and goes
/// back to plain white if not. Writes the ground's vertex colours in place through `vertex_start`
/// and `vertex_count`, so a territory change needs no rebuild of the terrain; call it for each tile
/// whose owner changed.
///
/// # Panics
/// If `tile` is out of range for `terrain` or `snapshot`.
pub fn paint_tile(terrain: &mut Terrain, snapshot: &WorldSnapshot, tile: TileId) {
    let rgb = territory_tint(snapshot.tile(tile).owner.is_some());
    let start = terrain.vertex_start[tile.index()] * 3;
    let end = start + terrain.vertex_count[tile.index()] * 3;
    for c in terrain.mesh.colors[start..end].as_chunks_mut::<3>().0 {
        *c = rgb;
    }
}

/// [`paint_tile`] for every tile, as after [`crate::build_terrain`], whose ground comes out white.
///
/// # Panics
/// If `terrain` was not built from a snapshot with as many tiles as `snapshot`.
pub fn paint_territory(terrain: &mut Terrain, snapshot: &WorldSnapshot) {
    assert_eq!(
        terrain.vertex_start.len(),
        snapshot.tiles.len(),
        "terrain built for this world"
    );
    for tile in snapshot.ids() {
        paint_tile(terrain, snapshot, tile);
    }
}

/// The ground's vertex colour for a tile, claimed or not. The terrain's own tint is white, so this
/// is [`TERRITORY_TINT`] or white, rounded to `f32` as the prototype's colour attribute stores it.
pub fn territory_tint(owned: bool) -> [f32; 3] {
    if owned {
        TERRITORY_TINT.map(|c| c as f32)
    } else {
        [1.0; 3]
    }
}

/// The prototype's `setRing`: the hover ring's corners for `tile`, one per side, in order, to be
/// drawn as a closed line loop. It sits on the tile's own shell, lifted above its cover and above
/// the territory outline.
///
/// # Panics
/// If `tile` is out of range for `sphere`, `frames` or `snapshot`.
pub fn hover_ring(
    sphere: &HexSphere,
    frames: &Frames,
    snapshot: &WorldSnapshot,
    tile: TileId,
) -> Vec<[f32; 3]> {
    let t = &sphere.tiles[tile.index()];
    let rad = frames.tiles[tile.index()].radius;
    let lift = (cover_lift(frames, snapshot, tile) * RING_OVER_BORDER).max(rad * RING_MIN_LIFT);
    t.corners
        .iter()
        .map(|&c| {
            let p: V3 = mul(c, rad + lift);
            [p[0] as f32, p[1] as f32, p[2] as f32]
        })
        .collect()
}

#[cfg(test)]
#[allow(clippy::pedantic)]
mod tests {
    use super::*;
    use cl_hexsphere::compute_tile_frames;
    use cl_model::{Faction, TileState};

    fn land(frequency: u8) -> (HexSphere, WorldSnapshot, Frames) {
        let sphere = HexSphere::build(frequency);
        let snapshot = WorldSnapshot {
            frequency,
            seed: 1,
            tiles: vec![TileState::land(); sphere.len()],
        };
        let frames = compute_tile_frames(&sphere, &snapshot.levels());
        (sphere, snapshot, frames)
    }

    fn edges(mesh: &MeshData) -> usize {
        mesh.triangle_count() / 2
    }

    #[test]
    fn nothing_claimed_draws_no_outline() {
        let (sphere, snapshot, frames) = land(3);
        let mesh = build_border(&sphere, &frames, &snapshot);
        assert!(mesh.is_empty());
        assert!(mesh.validate().is_ok());
    }

    #[test]
    fn a_lone_claimed_tile_is_outlined_on_every_side() {
        for id in [0, 17] {
            let (sphere, mut snapshot, frames) = land(3);
            snapshot.tiles[id].owner = Some(Faction::Red);
            let mesh = build_border(&sphere, &frames, &snapshot);
            assert_eq!(edges(&mesh), sphere.tiles[id].sides(), "tile {id}");
            assert!(mesh.validate().is_ok());
        }
    }

    #[test]
    fn a_shared_edge_of_one_owner_carries_no_outline() {
        let (sphere, mut snapshot, frames) = land(3);
        let a = TileId(20);
        let b = sphere.tiles[a.index()].edge_neighbors[0];
        snapshot.tile_mut(a).owner = Some(Faction::Red);
        snapshot.tile_mut(b).owner = Some(Faction::Red);
        let total = sphere.tiles[a.index()].sides() + sphere.tiles[b.index()].sides();
        assert_eq!(edges(&build_border(&sphere, &frames, &snapshot)), total - 2);
        // Two owners meeting both draw their side of the border.
        snapshot.tile_mut(b).owner = Some(Faction::Blue);
        assert_eq!(edges(&build_border(&sphere, &frames, &snapshot)), total);
    }

    #[test]
    fn a_whole_claimed_planet_has_no_border() {
        let (sphere, mut snapshot, frames) = land(2);
        for t in &mut snapshot.tiles {
            t.owner = Some(Faction::Green);
        }
        assert!(build_border(&sphere, &frames, &snapshot).is_empty());
    }

    #[test]
    fn the_ribbon_is_one_texel_from_the_lifted_edge_and_rides_at_the_cover_lift() {
        for cover in [Cover::None, Cover::Forest] {
            let (sphere, mut snapshot, frames) = land(4);
            let id = TileId(30);
            snapshot.tile_mut(id).owner = Some(Faction::Yellow);
            snapshot.tile_mut(id).cover = cover;
            let frame = frames.tiles[id.index()];
            let lift = cover_lift(&frames, &snapshot, id);
            let mesh = build_border(&sphere, &frames, &snapshot);
            let v = |i: usize| -> V3 {
                let p = &mesh.positions[i * 3..i * 3 + 3];
                [f64::from(p[0]), f64::from(p[1]), f64::from(p[2])]
            };
            for e in 0..edges(&mesh) {
                // Vertices of one edge: a, b, bi, a, bi, ai.
                let (a, b, ai) = (v(e * 6), v(e * 6 + 1), v(e * 6 + 5));
                let d = norm(sub(b, a));
                let across = |p: V3| {
                    let w = sub(p, a);
                    len(sub(w, mul(d, dot(w, d))))
                };
                // The inset is one texel of the distance from the facet centre up to the lifted
                // edge, applied by scaling about the lifted centre, so measured from that centre
                // it shrinks by the ratio of the two distances.
                let lifted = add(frame.mid, mul(frame.normal, lift));
                let want = BORDER_TEXELS * frame.texel * across(lifted) / across(frame.mid);
                let got = across(ai);
                assert!(
                    (got - want).abs() < 1e-6,
                    "{cover:?} edge {e}: {got} vs {want}"
                );
                // The outer edge is the tile's own edge, raised by the cover lift.
                let t = &sphere.tiles[id.index()];
                let k = (0..t.sides())
                    .find(|&k| {
                        let c = add(mul(t.corners[k], frame.radius), mul(frame.normal, lift));
                        len(sub(c, a)) < 1e-6
                    })
                    .expect("outer vertex on a lifted corner");
                let next = add(
                    mul(t.corners[(k + 1) % t.sides()], frame.radius),
                    mul(frame.normal, lift),
                );
                assert!(len(sub(next, b)) < 1e-6, "edge {e} runs corner to corner");
            }
        }
    }

    #[test]
    fn cover_lift_clears_the_tallest_cover() {
        let (_, mut snapshot, frames) = land(4);
        let id = TileId(5);
        let texel = frames.tiles[id.index()].texel;
        let mut at = |cover| {
            snapshot.tile_mut(id).cover = cover;
            cover_lift(&frames, &snapshot, id)
        };
        assert_eq!(at(Cover::None), BARE_LIFT * RADIUS);
        assert_eq!(at(Cover::Field), texel * FIELD_LIFT_PX);
        assert_eq!(at(Cover::Forest), texel * 16.5);
        assert_eq!(at(Cover::Town), texel * 15.5);
        assert_eq!(
            at(Cover::Capital),
            frames.px * CASTLE_TOP_MAX_WP + texel * COVER_CLEAR_PX
        );
        assert!(at(Cover::Forest) > at(Cover::Town));
        assert!(at(Cover::Town) > at(Cover::Field));
    }

    #[test]
    fn the_hover_ring_has_a_corner_per_side_above_the_outline() {
        let (sphere, mut snapshot, frames) = land(4);
        for id in [TileId(0), TileId(50)] {
            for cover in [Cover::None, Cover::Forest] {
                snapshot.tile_mut(id).cover = cover;
                let ring = hover_ring(&sphere, &frames, &snapshot, id);
                let t = &sphere.tiles[id.index()];
                assert_eq!(ring.len(), t.sides());
                let frame = frames.tiles[id.index()];
                let lift = cover_lift(&frames, &snapshot, id);
                for (p, c) in ring.iter().zip(&t.corners) {
                    let p = [f64::from(p[0]), f64::from(p[1]), f64::from(p[2])];
                    // On the ray through the corner, and higher than the outline at that corner.
                    assert!(len(sub(norm(p), *c)) < 1e-6);
                    assert!(len(p) > len(add(mul(*c, frame.radius), mul(frame.normal, lift))));
                    assert!(len(p) >= frame.radius * (1.0 + RING_MIN_LIFT) - 1e-6);
                }
            }
        }
    }

    #[test]
    fn painting_tints_claimed_ground_and_restores_the_rest() {
        use cl_pixelart::build_terrain_atlas;
        let (sphere, mut snapshot, frames) = land(2);
        let atlas = build_terrain_atlas(&sphere, &frames, &snapshot, 1.0);
        let mut terrain = crate::build_terrain(&sphere, &frames, &snapshot, &atlas);
        let plain = terrain.mesh.colors.clone();
        snapshot.tiles[3].owner = Some(Faction::Red);
        paint_territory(&mut terrain, &snapshot);
        let warm = territory_tint(true);
        assert_eq!(warm, [1.3f32, 1.0, 0.52]);
        for (i, c) in terrain.mesh.colors.as_chunks::<3>().0.iter().enumerate() {
            let tile = terrain.mesh.face_tile[i / 3];
            let want = territory_tint(tile.index() == 3);
            assert_eq!(*c, want, "vertex {i} of tile {}", tile.0);
        }
        snapshot.tiles[3].owner = None;
        paint_territory(&mut terrain, &snapshot);
        assert_eq!(terrain.mesh.colors, plain);
    }

    #[test]
    fn painting_one_tile_leaves_the_others_alone() {
        use cl_pixelart::build_terrain_atlas;
        let (sphere, mut snapshot, frames) = land(2);
        let atlas = build_terrain_atlas(&sphere, &frames, &snapshot, 1.0);
        let mut terrain = crate::build_terrain(&sphere, &frames, &snapshot, &atlas);
        // Claimed in the snapshot but only tile 7 repainted: the rest keep their colours.
        snapshot.tiles[7].owner = Some(Faction::Blue);
        snapshot.tiles[8].owner = Some(Faction::Blue);
        paint_tile(&mut terrain, &snapshot, TileId(7));
        let mut warm = 0;
        for (i, c) in terrain.mesh.colors.as_chunks::<3>().0.iter().enumerate() {
            let tile = terrain.mesh.face_tile[i / 3];
            assert_eq!(*c, territory_tint(tile.index() == 7), "vertex {i}");
            warm += usize::from(tile.index() == 7);
        }
        assert_eq!(warm, terrain.vertex_count[7]);
        // Repainting everything picks up tile 8 too and agrees with tile-by-tile painting.
        paint_tile(&mut terrain, &snapshot, TileId(8));
        let by_tile = terrain.mesh.colors.clone();
        paint_territory(&mut terrain, &snapshot);
        assert_eq!(terrain.mesh.colors, by_tile);
    }
}
