//! Tile picking on the prototype's own worlds: rays through tile centres, rays onto cliff faces,
//! random camera rays against an independent intersection, and the cost at n = 12.
#![allow(clippy::pedantic)]

use std::fs;
use std::path::PathBuf;
use std::time::Instant;

use cl_hexsphere::{Frames, HexSphere, compute_tile_frames};
use cl_model::{Cover, MeshData, Terrain as TerrainKind, TileId, TileState, WorldSnapshot};
use cl_noise::Mulberry32;
use cl_noise::vec::{V3, add, cross, dot, len, mul, norm, sub};
use cl_pixelart::build_terrain_atlas;
use cl_scenery::{Ray, Terrain, build_terrain, pick};
use serde_json::Value;
use sha2::{Digest, Sha256};

/// The prototype worlds with a terrain fixture.
const WORLDS: [&str; 3] = ["n4-s31676", "n4-s1234", "n8-s63352"];

/// Where the prototype's camera starts, in planet radii from the centre (`camDist`).
const CAMERA_DISTANCE: f64 = 3.3;

/// How far off a cliff face its test ray starts, in world pixels: close enough that no other
/// wedge of a concave bay can stand between the origin and the face.
const CLIFF_STANDOFF_PX: f64 = 0.25;

/// Random camera rays per world compared with the reference intersection.
const RANDOM_RAYS: usize = 4000;

/// The issue's budget for one pick at n = 12.
const PICK_BUDGET_MS: f64 = 1.0;

/// Timed passes over the n = 12 rays; the fastest counts.
const TIMING_PASSES: usize = 5;

fn fixture(rel: &str) -> Value {
    let path: PathBuf = [env!("CARGO_MANIFEST_DIR"), "..", "..", "fixtures", rel]
        .iter()
        .collect();
    serde_json::from_str(&fs::read_to_string(&path).unwrap()).unwrap()
}

/// A prototype world from `fixtures/worldgen`, its frames and its terrain.
fn world(tag: &str) -> (HexSphere, WorldSnapshot, Frames, Terrain) {
    let v = fixture(&format!("worldgen/{tag}.json"));
    let frequency = v["n"].as_u64().unwrap() as u8;
    let seed = v["seed"].as_u64().unwrap() as u32;
    let tiles = v["level"]
        .as_array()
        .unwrap()
        .iter()
        .zip(v["cover"].as_array().unwrap())
        .map(|(level, cover)| TileState {
            terrain: TerrainKind::from_level(level.as_i64().unwrap() as i32),
            cover: match cover.as_str() {
                None => Cover::None,
                Some("houses") => Cover::Town,
                Some("forest") => Cover::Forest,
                Some("fields") => Cover::Field,
                Some(other) => panic!("unknown cover {other}"),
            },
            ..TileState::default()
        })
        .collect();
    let snapshot = WorldSnapshot {
        frequency,
        seed,
        tiles,
    };
    built(HexSphere::build(frequency), snapshot)
}

fn built(
    sphere: HexSphere,
    snapshot: WorldSnapshot,
) -> (HexSphere, WorldSnapshot, Frames, Terrain) {
    let frames = compute_tile_frames(&sphere, &snapshot.levels());
    let atlas = build_terrain_atlas(&sphere, &frames, &snapshot, f64::from(snapshot.seed));
    let terrain = build_terrain(&sphere, &frames, &snapshot, &atlas);
    (sphere, snapshot, frames, terrain)
}

fn sha256_f32(values: &[f32]) -> String {
    let mut h = Sha256::new();
    for v in values {
        h.update(v.to_le_bytes());
    }
    hex::encode(h.finalize())
}

fn vertex(m: &MeshData, i: usize) -> V3 {
    let p = &m.positions[3 * i..3 * i + 3];
    [f64::from(p[0]), f64::from(p[1]), f64::from(p[2])]
}

/// The geometry under test is the prototype's to the bit, so a ray that finds the right triangle
/// here finds the triangle the prototype's raycaster finds.
#[test]
fn the_picked_geometry_is_the_prototypes() {
    for tag in WORLDS {
        let (_, _, _, terrain) = world(tag);
        let f = fixture(&format!("scenery/{tag}-terrain.json"));
        for (name, mesh) in [("mesh", &terrain.mesh), ("walls", &terrain.walls)] {
            assert_eq!(
                sha256_f32(&mesh.positions),
                f[name]["position"]["sha256_f32"].as_str().unwrap(),
                "{tag} {name} positions"
            );
        }
        assert_eq!(
            terrain.face_tile().len(),
            f["faceTileLen"].as_u64().unwrap() as usize
        );
        assert_eq!(
            terrain.wall_tile().len(),
            f["wallTileLen"].as_u64().unwrap() as usize
        );
    }
}

/// Straight down onto the centre of every tile, from well outside the planet.
#[test]
fn a_ray_through_a_tile_centre_picks_that_tile() {
    for tag in WORLDS {
        let (sphere, _, frames, terrain) = world(tag);
        for t in &sphere.tiles {
            let mid = frames.tiles[t.id.index()].mid;
            let ray = Ray::new(mul(mid, CAMERA_DISTANCE), mul(mid, -1.0));
            assert_eq!(pick(&ray, &terrain), Some(t.id), "{tag} tile {}", t.id);
        }
    }
}

/// Every cliff face, hit square on from just off the face over the water: the answer is the tile
/// on top of the cliff — a tile standing above one of its edge neighbours — never the lower tile
/// the wedge leans out over.
#[test]
fn a_ray_onto_a_cliff_picks_the_tile_above() {
    for tag in WORLDS {
        let (sphere, snapshot, frames, terrain) = world(tag);
        let level = snapshot.levels();
        assert!(terrain.walls.triangle_count() > 0, "{tag} has a coast");
        for tri in 0..terrain.walls.triangle_count() {
            let [a, b, c] = [0, 1, 2].map(|k| vertex(&terrain.walls, 3 * tri + k));
            let facing = norm(cross(sub(b, a), sub(c, a)));
            let centroid = mul(add(add(a, b), c), 1.0 / 3.0);
            let origin = add(centroid, mul(facing, CLIFF_STANDOFF_PX * frames.px));
            let ray = Ray::new(origin, mul(facing, -1.0));
            let above = terrain.wall_tile()[tri];
            assert_eq!(
                pick(&ray, &terrain),
                Some(above),
                "{tag} wall triangle {tri}"
            );
            let lowest_neighbour = sphere
                .tile(above)
                .edge_neighbors
                .iter()
                .map(|n| level[n.index()])
                .min()
                .unwrap();
            assert!(
                lowest_neighbour < level[above.index()],
                "{tag} wall triangle {tri}: tile {above} stands above a neighbour"
            );
        }
    }
}

/// An independent intersection: the plane first, then the point inside all three edges, nearest
/// front face first, the ground before the walls on a tie.
fn reference_pick(origin: V3, dir: V3, terrain: &Terrain) -> Option<(f64, TileId)> {
    let mut best: Option<(f64, TileId)> = None;
    for mesh in [&terrain.mesh, &terrain.walls] {
        for tri in 0..mesh.triangle_count() {
            let [a, b, c] = [0, 1, 2].map(|k| vertex(mesh, 3 * tri + k));
            let n = cross(sub(b, a), sub(c, a));
            let facing = dot(dir, n);
            if facing >= 0.0 {
                continue;
            }
            let t = dot(sub(a, origin), n) / facing;
            if t < 0.0 {
                continue;
            }
            let p = add(origin, mul(dir, t));
            let inside = [(a, b), (b, c), (c, a)]
                .iter()
                .all(|&(u, v)| dot(cross(sub(v, u), sub(p, u)), n) >= 0.0);
            if inside && best.is_none_or(|(d, _)| t < d) {
                best = Some((t, mesh.face_tile[tri]));
            }
        }
    }
    best
}

/// The distance from `p` to the nearest triangle edge in `terrain`, for telling a genuine
/// disagreement from a hit that grazes the border between two triangles.
fn edge_distance(p: V3, terrain: &Terrain) -> f64 {
    let mut best = f64::INFINITY;
    for mesh in [&terrain.mesh, &terrain.walls] {
        for tri in 0..mesh.triangle_count() {
            let [a, b, c] = [0, 1, 2].map(|k| vertex(mesh, 3 * tri + k));
            for (u, v) in [(a, b), (b, c), (c, a)] {
                let e = sub(v, u);
                let s = (dot(sub(p, u), e) / dot(e, e)).clamp(0.0, 1.0);
                best = best.min(len(sub(p, add(u, mul(e, s)))));
            }
        }
    }
    best
}

/// Camera rays as the prototype casts them — from the starting camera distance, at any point of
/// the planet including the limb — agree with the reference intersection.
#[test]
fn camera_rays_agree_with_an_independent_intersection() {
    for tag in WORLDS {
        let (_, _, frames, terrain) = world(tag);
        let mut rng = Mulberry32::new(17.0);
        let mut unit = || {
            let v = [
                rng.next_f64() * 2.0 - 1.0,
                rng.next_f64() * 2.0 - 1.0,
                rng.next_f64() * 2.0 - 1.0,
            ];
            norm(v)
        };
        let mut hits = 0;
        for i in 0..RANDOM_RAYS {
            let eye = mul(unit(), CAMERA_DISTANCE);
            // Aim at a point inside a ball a little wider than the planet, so some rays miss.
            let target = mul(unit(), 1.2 * (i as f64 / RANDOM_RAYS as f64));
            let dir = norm(sub(target, eye));
            let ray = Ray::new(eye, dir);
            let got = pick(&ray, &terrain);
            let want = reference_pick(ray.origin, ray.direction, &terrain);
            hits += usize::from(got.is_some());
            if got == want.map(|w| w.1) {
                continue;
            }
            // Only a ray grazing a triangle border may resolve to the triangle on the other side.
            let (t, _) = want.expect("the reference hits whenever the pick does");
            let p = add(ray.origin, mul(ray.direction, t));
            assert!(
                edge_distance(p, &terrain) < 1e-9 * frames.px,
                "{tag} ray {i} from {eye:?} along {dir:?}: picked {got:?}, reference {want:?}"
            );
        }
        assert!(hits > RANDOM_RAYS / 2, "{tag}: {hits} rays hit the planet");
        assert!(hits < RANDOM_RAYS, "{tag}: some rays pass the planet");
    }
}

/// n = 12 with a coast at nearly every edge, so the walls are as many as they get: a pick stays
/// under the issue's budget.
#[test]
fn a_pick_at_n12_takes_under_a_millisecond() {
    let sphere = HexSphere::build(12);
    let mut rng = Mulberry32::new(12.0);
    let tiles = sphere
        .tiles
        .iter()
        .map(|_| TileState {
            terrain: if rng.next_f64() < 0.5 {
                TerrainKind::Land
            } else {
                TerrainKind::Sea
            },
            ..TileState::default()
        })
        .collect();
    let snapshot = WorldSnapshot {
        frequency: 12,
        seed: 12,
        tiles,
    };
    let (sphere, _, frames, terrain) = built(sphere, snapshot);

    let rays: Vec<Ray> = sphere
        .tiles
        .iter()
        .step_by(7)
        .map(|t| {
            let mid = frames.tiles[t.id.index()].mid;
            Ray::new(mul(mid, CAMERA_DISTANCE), mul(mid, -1.0))
        })
        .collect();
    // The best of a few passes, so a busy test machine measures the code and not its neighbours.
    let mut per_pick_ms = f64::INFINITY;
    for _ in 0..TIMING_PASSES {
        let start = Instant::now();
        let mut found = 0;
        for ray in &rays {
            found += usize::from(pick(ray, &terrain).is_some());
        }
        per_pick_ms = per_pick_ms.min(start.elapsed().as_secs_f64() * 1e3 / rays.len() as f64);
        assert_eq!(found, rays.len(), "every ray at a tile centre hits");
    }
    assert!(
        per_pick_ms < PICK_BUDGET_MS,
        "{per_pick_ms:.3} ms per pick over {} picks, {} ground and {} wall triangles",
        rays.len(),
        terrain.mesh.triangle_count(),
        terrain.walls.triangle_count()
    );
}

/// A ray cast from the planet's centre meets the ground and the cliffs from behind, and one cast
/// away from the planet meets nothing: neither picks a tile, as with three's front-side culling.
#[test]
fn rays_from_inside_or_facing_away_pick_nothing() {
    for tag in WORLDS {
        let (sphere, _, frames, terrain) = world(tag);
        for t in &sphere.tiles {
            let mid = frames.tiles[t.id.index()].mid;
            let outward = Ray::new([0.0; 3], mid);
            assert_eq!(
                pick(&outward, &terrain),
                None,
                "{tag} tile {} from inside",
                t.id
            );
            let away = Ray::new(mul(mid, CAMERA_DISTANCE), mid);
            assert_eq!(
                pick(&away, &terrain),
                None,
                "{tag} tile {} facing away",
                t.id
            );
        }
    }
}
