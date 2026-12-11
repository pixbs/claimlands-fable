//! Tile picking, prototype section 6 (`pickTile`, hex-planet.html 2893–2901): a ray against the
//! ground fans and the cliff wedges, nearest hit first, resolved through `face_tile` / `wall_tile`.
//!
//! The prototype hands the work to three r128's `Raycaster.intersectObjects([mesh, walls])`. This
//! module ports the parts of it that decide the answer:
//!
//! - positions are the `f32` vertex data, widened to `f64` exactly as `fromBufferAttribute` does;
//! - both materials are `FrontSide`, so a triangle is hit only from the side its winding faces
//!   (`Ray.intersectTriangle` with back-face culling);
//! - each mesh is skipped first when the ray misses its bounding sphere (`Mesh.raycast`), which
//!   changes no answer, only the cost;
//! - hits are ordered by distance with a stable sort, so on a tie the ground beats the walls and
//!   an earlier triangle beats a later one.

use cl_model::{MeshData, TileId};
use cl_noise::vec::{V3, add, cross, dot, mul, sub};

use crate::Terrain;

/// A ray in planet space: the camera ray after the planet's rotation is undone.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Ray {
    /// Where the ray starts. Hits behind it do not count.
    pub origin: V3,
    /// Unit direction, or zero for a ray that hits nothing. A direction of any other length gives
    /// the same tile, short of rounding on a triangle border: only signs and distances decide.
    pub direction: V3,
}

impl Ray {
    /// A ray from `origin` along `direction`, normalised like three's `Vector3.normalize`, which
    /// `Ray.applyMatrix4` applies when it moves the ray into the planet's space. A zero direction
    /// stays zero and the ray hits nothing.
    pub fn new(origin: V3, direction: V3) -> Self {
        let length = dot(direction, direction).sqrt();
        // `this.length() || 1`: zero and NaN both divide by one.
        let length = if length == 0.0 || length.is_nan() {
            1.0
        } else {
            length
        };
        // `divideScalar` multiplies by the reciprocal.
        Self {
            origin,
            direction: mul(direction, 1.0 / length),
        }
    }

    /// The point `t` along the ray: three's `Ray.at`.
    fn at(&self, t: f64) -> V3 {
        add(mul(self.direction, t), self.origin)
    }

    /// Squared distance from the ray to `p`; the origin's distance for a point behind it. Three's
    /// `Ray.distanceSqToPoint`.
    fn distance_sq_to_point(&self, p: V3) -> f64 {
        let along = dot(sub(p, self.origin), self.direction);
        let closest = if along < 0.0 {
            self.origin
        } else {
            self.at(along)
        };
        let d = sub(closest, p);
        dot(d, d)
    }

    /// The distance along the ray to the front face of triangle `abc`, or `None` when the ray
    /// misses it, meets it from behind, or meets it behind the origin. Three's
    /// `Ray.intersectTriangle(a, b, c, true)`, which returns the point; the distance is taken from
    /// that point as `Mesh.raycast` does.
    fn front_hit(&self, a: V3, b: V3, c: V3) -> Option<f64> {
        let edge1 = sub(b, a);
        let edge2 = sub(c, a);
        let normal = cross(edge1, edge2);
        // A positive product is the back face; zero is a ray parallel to the plane, and NaN fails
        // both of three's comparisons too.
        let ddn = dot(self.direction, normal);
        if ddn >= 0.0 || ddn.is_nan() {
            return None;
        }
        let ddn = -ddn;
        let diff = sub(self.origin, a);
        let dd_qxe2 = -dot(self.direction, cross(diff, edge2));
        if dd_qxe2 < 0.0 {
            return None;
        }
        let dd_e1xq = -dot(self.direction, cross(edge1, diff));
        if dd_e1xq < 0.0 || dd_qxe2 + dd_e1xq > ddn {
            return None;
        }
        let qdn = dot(diff, normal);
        if qdn < 0.0 {
            return None;
        }
        let d = sub(self.at(qdn / ddn), self.origin);
        Some(dot(d, d).sqrt())
    }
}

/// The tile under `ray`: the nearest front-facing ground or wall triangle, resolved through
/// [`Terrain::face_tile`] or [`Terrain::wall_tile`], so a cliff answers with the tile on top of it.
/// `None` when the ray misses the planet, and for a ray with a non-finite component, which three
/// would answer with an arbitrary triangle at a NaN distance.
pub fn pick(ray: &Ray, terrain: &Terrain) -> Option<TileId> {
    if !ray
        .origin
        .iter()
        .chain(&ray.direction)
        .all(|v| v.is_finite())
    {
        return None;
    }
    let ground = nearest(ray, &terrain.mesh);
    let wall = nearest(ray, &terrain.walls);
    match (ground, wall) {
        // Strictly nearer: on a tie the stable sort keeps the ground, which was intersected first.
        (Some(g), Some(w)) if w.0 < g.0 => Some(w.1),
        (Some(g), _) => Some(g.1),
        (None, w) => w.map(|w| w.1),
    }
}

/// The nearest front-facing hit on `mesh` as `(distance, tile)`, after the bounding-sphere test.
fn nearest(ray: &Ray, mesh: &MeshData) -> Option<(f64, TileId)> {
    let (centre, radius) = bounding_sphere(&mesh.positions)?;
    if ray.distance_sq_to_point(centre) > radius * radius {
        return None;
    }
    let mut best: Option<(f64, TileId)> = None;
    for (tri, &tile) in mesh
        .positions
        .as_chunks::<9>()
        .0
        .iter()
        .zip(&mesh.face_tile)
    {
        let a = vertex(tri, 0);
        let b = vertex(tri, 1);
        let c = vertex(tri, 2);
        if let Some(d) = ray.front_hit(a, b, c)
            && best.is_none_or(|(bd, _)| d < bd)
        {
            best = Some((d, tile));
        }
    }
    best
}

/// Vertex `k` of a triangle's nine floats, widened to `f64`.
fn vertex(tri: &[f32; 9], k: usize) -> V3 {
    [
        f64::from(tri[3 * k]),
        f64::from(tri[3 * k + 1]),
        f64::from(tri[3 * k + 2]),
    ]
}

/// Three's `computeBoundingSphere`: centred on the bounding box, reaching the farthest vertex.
/// `None` for a mesh with no vertices.
fn bounding_sphere(positions: &[f32]) -> Option<(V3, f64)> {
    let mut points = positions
        .as_chunks::<3>()
        .0
        .iter()
        .map(|p| [f64::from(p[0]), f64::from(p[1]), f64::from(p[2])]);
    let first = points.next()?;
    let (lo, hi) = points.clone().fold((first, first), |(lo, hi), p| {
        (
            [lo[0].min(p[0]), lo[1].min(p[1]), lo[2].min(p[2])],
            [hi[0].max(p[0]), hi[1].max(p[1]), hi[2].max(p[2])],
        )
    });
    let centre = mul(add(lo, hi), 0.5);
    let reach = |p: V3| {
        let d = sub(p, centre);
        dot(d, d)
    };
    let far = points.fold(reach(first), |far, p| far.max(reach(p)));
    Some((centre, far.sqrt()))
}

#[cfg(test)]
#[allow(clippy::pedantic)]
mod tests {
    use super::*;

    const UP: V3 = [0.0, 0.0, 1.0];

    /// One counter-clockwise (seen from +z) triangle around the origin in the plane `z = h`.
    fn plate(h: f64, tile: u32) -> MeshData {
        let mut m = MeshData::default();
        for p in [[-1.0, -1.0, h], [1.0, -1.0, h], [0.0, 1.0, h]] {
            m.push_vertex(p, UP);
        }
        m.face_tile.push(TileId(tile));
        m
    }

    fn terrain(mesh: MeshData, walls: MeshData) -> Terrain {
        Terrain {
            mesh,
            walls,
            ..Terrain::default()
        }
    }

    fn down_from(x: f64, y: f64) -> Ray {
        Ray::new([x, y, 5.0], [0.0, 0.0, -1.0])
    }

    #[test]
    fn a_ray_through_the_front_face_finds_its_tile() {
        let t = terrain(plate(0.0, 7), MeshData::default());
        assert_eq!(pick(&down_from(0.0, 0.0), &t), Some(TileId(7)));
        assert_eq!(pick(&down_from(3.0, 0.0), &t), None, "outside the triangle");
    }

    #[test]
    fn a_back_face_is_not_hit() {
        let t = terrain(plate(0.0, 7), MeshData::default());
        let up = Ray::new([0.0, 0.0, -5.0], UP);
        assert_eq!(
            pick(&up, &t),
            None,
            "FrontSide material culls the back face"
        );
    }

    #[test]
    fn a_triangle_behind_the_origin_is_not_hit() {
        let t = terrain(plate(0.0, 7), MeshData::default());
        let below = Ray::new([0.0, 0.0, -1.0], [0.0, 0.0, -1.0]);
        assert_eq!(pick(&below, &t), None);
    }

    #[test]
    fn the_nearest_hit_wins_across_both_meshes() {
        let mut ground = plate(0.0, 1);
        let upper = plate(1.0, 2);
        ground.positions.extend(&upper.positions);
        ground.normals.extend(&upper.normals);
        ground.face_tile.extend(&upper.face_tile);
        let t = terrain(ground.clone(), plate(0.5, 3));
        assert_eq!(pick(&down_from(0.0, 0.0), &t), Some(TileId(2)));
        let t = terrain(plate(0.0, 1), plate(0.5, 3));
        assert_eq!(
            pick(&down_from(0.0, 0.0), &t),
            Some(TileId(3)),
            "a nearer wall beats the ground"
        );
    }

    #[test]
    fn a_tie_goes_to_the_ground_then_to_the_earlier_triangle() {
        let t = terrain(plate(0.0, 1), plate(0.0, 2));
        assert_eq!(pick(&down_from(0.0, 0.0), &t), Some(TileId(1)));
        let mut twice = plate(0.0, 4);
        let again = plate(0.0, 5);
        twice.positions.extend(&again.positions);
        twice.normals.extend(&again.normals);
        twice.face_tile.extend(&again.face_tile);
        let t = terrain(MeshData::default(), twice);
        assert_eq!(pick(&down_from(0.0, 0.0), &t), Some(TileId(4)));
    }

    #[test]
    fn a_degenerate_ray_or_empty_terrain_hits_nothing() {
        let t = terrain(plate(0.0, 7), MeshData::default());
        let still = Ray::new([0.0, 0.0, 5.0], [0.0, 0.0, 0.0]);
        assert_eq!(still.direction, [0.0, 0.0, 0.0]);
        assert_eq!(pick(&still, &t), None);
        assert_eq!(pick(&down_from(0.0, 0.0), &Terrain::default()), None);
    }

    #[test]
    fn a_non_finite_ray_hits_nothing() {
        let t = terrain(plate(0.0, 7), MeshData::default());
        for bad in [f64::NAN, f64::INFINITY] {
            let from = Ray::new([0.0, 0.0, bad], [0.0, 0.0, -1.0]);
            assert_eq!(pick(&from, &t), None, "origin z = {bad}");
            let along = Ray::new([0.0, 0.0, 5.0], [0.0, bad, -1.0]);
            assert_eq!(pick(&along, &t), None, "direction y = {bad}");
        }
        let nan = Ray {
            origin: [0.0, 0.0, 5.0],
            direction: [f64::NAN; 3],
        };
        assert_eq!(
            nan.front_hit([-1.0, -1.0, 0.0], [1.0, -1.0, 0.0], [0.0, 1.0, 0.0]),
            None
        );
    }

    #[test]
    fn a_ray_parallel_to_the_plane_misses() {
        let t = terrain(plate(0.0, 7), MeshData::default());
        let grazing = Ray::new([-5.0, 0.0, 0.0], [1.0, 0.0, 0.0]);
        assert_eq!(pick(&grazing, &t), None);
    }

    #[test]
    fn the_direction_is_normalised() {
        let r = Ray::new([0.0; 3], [0.0, 0.0, -2.0]);
        assert_eq!(r.direction, [0.0, 0.0, -1.0]);
        let r = Ray::new([0.0; 3], [0.0, 3.0, 4.0]);
        assert_eq!(
            r.direction,
            [0.0, 3.0 * 0.2, 4.0 * 0.2],
            "times the reciprocal"
        );
    }

    #[test]
    fn the_bounding_sphere_holds_every_vertex() {
        let m = plate(2.0, 0);
        let (c, r) = bounding_sphere(&m.positions).unwrap();
        assert_eq!(c, [0.0, 0.0, 2.0]);
        for p in m.positions.as_chunks::<3>().0 {
            let d = sub([p[0] as f64, p[1] as f64, p[2] as f64], c);
            assert!(dot(d, d).sqrt() <= r);
        }
        assert_eq!(bounding_sphere(&[]), None);
    }

    #[test]
    fn a_ray_missing_the_bounding_sphere_skips_the_mesh() {
        let t = terrain(plate(0.0, 7), MeshData::default());
        let wide = Ray::new([10.0, 10.0, 5.0], [0.0, 0.0, -1.0]);
        assert_eq!(nearest(&wide, &t.mesh), None);
    }
}
