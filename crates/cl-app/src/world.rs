//! One world on the CPU: the tiling, its state, and every mesh and texture built from them, plus
//! the debug panel's edits (hex-planet.html 2606–2700) and the tap pick (2886–2901).
//!
//! The edits keep the prototype's rebuild granularity: a claim retints the claimed tile, a cover
//! change repaints the tile and rebuilds every cover mesh, a level change recomputes the frames,
//! refreshes the atlas around the tile and rebuilds the surface and the cover on it. Each returns
//! a [`Rebuild`] naming what changed, which is what the GPU side re-uploads.

use cl_hexsphere::{Frames, HexSphere, compute_tile_frames, tiles_around};
use cl_model::{Cover, Faction, MeshData, TileId, WorldSnapshot};
use cl_pixelart::{Atlas, build_terrain_atlas};
use cl_scenery::{
    Clouds, Fields, Forest, Houses, Shell, Terrain, build_atmosphere, build_border, build_clouds,
    build_fields, build_forest, build_houses, build_terrain, hover_ring, paint_territory,
    paint_tile,
};
use cl_ui::{ClickMode, FieldCount, Readout, TileLine, TownCount, WoodCount};
use glam::Vec3;

/// The faction a debug claim goes to: the prototype's single owner, `0`.
pub const CLAIMANT: Faction = Faction::Red;
/// Below this a ray runs parallel to the triangle, or meets it from behind.
const PICK_EPS: f32 = 1e-9;

/// The seed a size opens on when nothing rerolled it: the prototype's `n * 7919`.
pub fn default_seed(n: u8) -> u32 {
    u32::from(n) * 7919
}

/// What an edit changed, and so what has to be uploaded again.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Rebuild {
    /// Ground vertex colours (the territory tint).
    pub tint: bool,
    /// The ground atlas texture.
    pub atlas: bool,
    /// The surface meshes: ground, walls, surf and edges.
    pub terrain: bool,
    /// The cover meshes: fields, posts, woods and villages.
    pub cover: bool,
}

impl Rebuild {
    /// `true` when nothing changed.
    pub fn is_empty(self) -> bool {
        self == Self::default()
    }
}

/// A world and everything built from it.
pub struct World {
    /// The tiling.
    pub sphere: HexSphere,
    /// What stands on it.
    pub snapshot: WorldSnapshot,
    /// Per-tile frames at the current levels.
    pub frames: Frames,
    /// The ground atlas.
    pub atlas: Atlas,
    /// The surface meshes, the ground's colours carrying the territory tint.
    pub terrain: Terrain,
    /// The farmland, where any grows.
    pub fields: Option<Fields>,
    /// The woods, where any grow.
    pub forest: Option<Forest>,
    /// The villages, where any stand.
    pub houses: Option<Houses>,
    /// The atmosphere shell.
    pub air: Shell,
    /// The cloud shell and its decks.
    pub clouds: Clouds,
    /// Tiles a pawn crosses to circle the planet.
    pub around: u32,
    /// Pentagon count, always twelve.
    pub pentagons: usize,
}

/// `true` for the tiles the debug edits may touch. A capital is the seat of a match's territory and
/// is placed only by a level or a session; the prototype has no such cover, so its tools leave it
/// alone rather than leave a seat without an owner.
fn editable(snapshot: &WorldSnapshot, tile: TileId) -> bool {
    snapshot.tiles[tile.index()].cover != Cover::Capital
}

impl World {
    /// The prototype's `makeWorld`: continents and cover for `(n, seed)`, then every mesh.
    pub fn generate(n: u8, seed: u32) -> Self {
        Self::from_snapshot(cl_worldgen::generate_world(n, seed))
    }

    /// Builds every mesh for an existing snapshot.
    pub fn from_snapshot(snapshot: WorldSnapshot) -> Self {
        let sphere = HexSphere::build(snapshot.frequency);
        let seed = f64::from(snapshot.seed);
        let frames = compute_tile_frames(&sphere, &snapshot.levels());
        let atlas = build_terrain_atlas(&sphere, &frames, &snapshot, seed);
        let terrain = build_terrain(&sphere, &frames, &snapshot, &atlas);
        let air = build_atmosphere(&sphere, frames.px);
        let clouds = build_clouds(&sphere, &frames, frames.px);
        let around = tiles_around(&sphere);
        let pentagons = sphere.pentagons().len();
        let mut world = Self {
            sphere,
            snapshot,
            frames,
            atlas,
            terrain,
            fields: None,
            forest: None,
            houses: None,
            air,
            clouds,
            around,
            pentagons,
        };
        world.build_cover();
        world.paint_all();
        world
    }

    /// The prototype's `refreshCover`: every cover mesh from scratch, since one changed tile moves
    /// the centre and the cut lines of the whole zone it belongs to.
    fn build_cover(&mut self) {
        let seed = f64::from(self.snapshot.seed);
        let px = self.frames.px;
        self.fields = build_fields(&self.sphere, &self.frames, &self.snapshot, px);
        self.forest = build_forest(&self.sphere, &self.frames, &self.snapshot, px, seed);
        self.houses = build_houses(&self.sphere, &self.frames, &self.snapshot, px, seed);
    }

    /// The prototype's `paintTile` for one tile whose owner changed.
    fn paint(&mut self, tile: TileId) {
        paint_tile(&mut self.terrain, &self.snapshot, tile);
    }

    /// `paintTile` for every tile, after the terrain was built afresh with white ground.
    fn paint_all(&mut self) {
        paint_territory(&mut self.terrain, &self.snapshot);
    }

    /// One tap in `mode` on `tile`: the prototype's `endPointer` dispatch.
    pub fn tap(&mut self, tile: TileId, mode: ClickMode) -> Rebuild {
        if tile.index() >= self.snapshot.tiles.len() || !editable(&self.snapshot, tile) {
            return Rebuild::default();
        }
        match mode {
            ClickMode::Claim => self.toggle_territory(tile),
            ClickMode::Sculpt => self.toggle_terrain(tile),
            ClickMode::Fields | ClickMode::Forest | ClickMode::Houses => {
                let kind = mode.cover().expect("painting modes lay a cover");
                self.toggle_cover(tile, kind)
            }
        }
    }

    /// `toggleTerritory`: only land can be claimed.
    fn toggle_territory(&mut self, tile: TileId) -> Rebuild {
        let t = &mut self.snapshot.tiles[tile.index()];
        if !t.terrain.is_land() {
            return Rebuild::default();
        }
        t.owner = match t.owner {
            None => Some(CLAIMANT),
            Some(_) => None,
        };
        self.paint(tile);
        Rebuild {
            tint: true,
            ..Rebuild::default()
        }
    }

    /// `toggleTerrain`: sinking releases claim and cover. Raising or lowering a tile changes which
    /// walls exist all around it, so the surface is rebuilt whole, and the radii moved, so the
    /// cover follows; territory elsewhere survives.
    fn toggle_terrain(&mut self, tile: TileId) -> Rebuild {
        let t = &mut self.snapshot.tiles[tile.index()];
        if t.terrain.is_land() {
            t.terrain = cl_model::Terrain::Sea;
            t.owner = None;
            t.cover = Cover::None;
        } else {
            t.terrain = cl_model::Terrain::Land;
        }
        self.frames = compute_tile_frames(&self.sphere, &self.snapshot.levels());
        self.atlas
            .refresh(&self.sphere, &self.frames, &self.snapshot, tile);
        self.terrain = build_terrain(&self.sphere, &self.frames, &self.snapshot, &self.atlas);
        self.paint_all();
        self.build_cover();
        Rebuild {
            tint: true,
            atlas: true,
            terrain: true,
            cover: true,
        }
    }

    /// `toggleCover`: nothing grows on water; laying the cover a tile already has lifts it.
    fn toggle_cover(&mut self, tile: TileId, kind: Cover) -> Rebuild {
        let t = &mut self.snapshot.tiles[tile.index()];
        if !t.terrain.is_land() {
            return Rebuild::default();
        }
        t.cover = if t.cover == kind { Cover::None } else { kind };
        // Villages lay bare earth, so the tile and the ring the earth may spill into repaint.
        self.atlas
            .repaint(&self.sphere, &self.frames, &self.snapshot, &[tile]);
        self.build_cover();
        Rebuild {
            atlas: true,
            cover: true,
            ..Rebuild::default()
        }
    }

    /// `clearTerritory`: every claim released.
    pub fn clear_territory(&mut self) -> Rebuild {
        let mut changed = false;
        for i in 0..self.snapshot.tiles.len() {
            let id = TileId(i as u32);
            if self.snapshot.tiles[i].owner.is_some() && editable(&self.snapshot, id) {
                self.snapshot.tiles[i].owner = None;
                self.paint(id);
                changed = true;
            }
        }
        Rebuild {
            tint: changed,
            ..Rebuild::default()
        }
    }

    /// `clearCover`: every cover lifted, and the grass given back where villages stood.
    pub fn clear_cover(&mut self) -> Rebuild {
        let mut built = Vec::new();
        let mut changed = false;
        for i in 0..self.snapshot.tiles.len() {
            let id = TileId(i as u32);
            let cover = self.snapshot.tiles[i].cover;
            if cover == Cover::None || !editable(&self.snapshot, id) {
                continue;
            }
            if cover.is_building() {
                built.push(id);
            }
            self.snapshot.tiles[i].cover = Cover::None;
            changed = true;
        }
        if !built.is_empty() {
            self.atlas
                .repaint(&self.sphere, &self.frames, &self.snapshot, &built);
        }
        if changed {
            self.build_cover();
        }
        Rebuild {
            atlas: !built.is_empty(),
            cover: changed,
            ..Rebuild::default()
        }
    }

    /// The territory outline: the prototype's `rebuildBorder`, run after every edit, since a claim
    /// moves its edges, and a cover change or a level change moves the height it rides at.
    pub fn border(&self) -> MeshData {
        build_border(&self.sphere, &self.frames, &self.snapshot)
    }

    /// The hover ring around `tile` (`setRing`) as a closed line strip: its corners in order, the
    /// first repeated at the end, since the prototype's `LineLoop` closes itself and a strip does
    /// not. `None` for an id outside this world.
    pub fn ring(&self, tile: TileId) -> Option<MeshData> {
        if tile.index() >= self.snapshot.tiles.len() {
            return None;
        }
        let corners = hover_ring(&self.sphere, &self.frames, &self.snapshot, tile);
        let mut mesh = MeshData::default();
        for p in corners.iter().chain(corners.first()) {
            mesh.positions.extend(p);
        }
        Some(mesh)
    }

    /// The readout's statistics: the prototype's `updateStats`.
    pub fn readout(&self) -> Readout {
        let tiles = &self.snapshot.tiles;
        Readout {
            tiles: tiles.len(),
            pentagons: self.pentagons,
            around: self.around,
            land: tiles.iter().filter(|t| t.terrain.is_land()).count(),
            fields: self.fields.as_ref().map(|f| FieldCount {
                tiles: f.tiles,
                parcels: f.parcels,
                fences: f.fences,
            }),
            wood: self.forest.as_ref().map(|w| WoodCount {
                tiles: w.tiles,
                crowns: w.crowns,
            }),
            town: self.houses.as_ref().map(|h| TownCount {
                tiles: h.tiles,
                houses: h.houses,
            }),
            territory: tiles.iter().filter(|t| t.owner.is_some()).count(),
        }
    }

    /// What the readout says about `tile`, or `None` for an id outside this world.
    pub fn tile_line(&self, tile: TileId) -> Option<TileLine> {
        let t = self.snapshot.tiles.get(tile.index())?;
        Some(TileLine {
            id: tile,
            land: t.terrain.is_land(),
            pentagon: self.sphere.tile(tile).is_pentagon(),
            cover: t.cover,
            claimed: t.owner.is_some(),
        })
    }

    /// The tile a ray in planet space first meets, if any: the prototype's `pickTile`. The ground
    /// fans and the cliff walls are both pickable, a wall resolving to the tile on top of it, and
    /// only faces turned toward the ray count, as three.js' raycast of a front-sided material does.
    // TODO(#17): replace with the bounded picker in cl-scenery once it lands.
    pub fn pick(&self, origin: Vec3, dir: Vec3) -> Option<TileId> {
        let mut best: Option<(f32, TileId)> = None;
        let meshes = [
            (&self.terrain.mesh.positions, self.terrain.face_tile()),
            (&self.terrain.walls.positions, self.terrain.wall_tile()),
        ];
        for (positions, owners) in meshes {
            for (tri, owner) in positions.as_chunks::<9>().0.iter().zip(owners) {
                let v = |k: usize| Vec3::new(tri[k * 3], tri[k * 3 + 1], tri[k * 3 + 2]);
                if let Some(d) = hit(origin, dir, v(0), v(1), v(2))
                    && best.is_none_or(|(b, _)| d < b)
                {
                    best = Some((d, *owner));
                }
            }
        }
        best.map(|(_, t)| t)
    }
}

/// Distance along `dir` at which the ray from `origin` meets the triangle `a b c` from its front
/// (counter-clockwise) side, by Möller–Trumbore.
fn hit(origin: Vec3, dir: Vec3, a: Vec3, b: Vec3, c: Vec3) -> Option<f32> {
    let e1 = b - a;
    let e2 = c - a;
    let p = dir.cross(e2);
    // `e1 · (d × e2) = -d · (e1 × e2)`: positive exactly when the ray faces the front.
    let det = e1.dot(p);
    if det <= PICK_EPS {
        return None;
    }
    let s = origin - a;
    let u = s.dot(p) / det;
    if !(0.0..=1.0).contains(&u) {
        return None;
    }
    let q = s.cross(e1);
    let v = dir.dot(q) / det;
    if v < 0.0 || u + v > 1.0 {
        return None;
    }
    let t = e2.dot(q) / det;
    (t > 0.0).then_some(t)
}

#[cfg(test)]
#[allow(clippy::pedantic)]
mod tests {
    use super::*;
    use cl_model::Terrain;
    use cl_scenery::territory_tint;

    fn owned() -> [f32; 3] {
        territory_tint(true)
    }

    fn bare() -> [f32; 3] {
        territory_tint(false)
    }

    const N: u8 = 4;
    const SEED: u32 = 31676;

    fn world() -> World {
        World::generate(N, SEED)
    }

    fn first(w: &World, land: bool) -> TileId {
        let i = w
            .snapshot
            .tiles
            .iter()
            .position(|t| t.terrain.is_land() == land && t.cover == Cover::None)
            .expect("such a tile");
        TileId(i as u32)
    }

    /// A ray from far outside straight at the middle of one of `tile`'s fan triangles. Not at
    /// the tile's centre: that is the vertex every fan triangle shares, where a ray can slip
    /// between them by rounding, in three.js as here.
    fn ray_at(w: &World, tile: TileId) -> (Vec3, Vec3) {
        let v = w.terrain.vertex_start[tile.index()];
        let p = &w.terrain.mesh.positions[v * 3..v * 3 + 9];
        let centre = Vec3::new(p[0] + p[3] + p[6], p[1] + p[4] + p[7], p[2] + p[5] + p[8]) / 3.0;
        let dir = centre.normalize();
        (dir * 5.0, -dir)
    }

    fn tint_of(w: &World, tile: TileId) -> [f32; 3] {
        let v = w.terrain.vertex_start[tile.index()];
        let c = &w.terrain.mesh.colors;
        [c[v * 3], c[v * 3 + 1], c[v * 3 + 2]]
    }

    #[test]
    fn default_seed_is_the_prototypes() {
        assert_eq!(default_seed(8), 63352);
        assert_eq!(default_seed(2), 15838);
    }

    #[test]
    fn readout_counts_the_world() {
        let w = world();
        let r = w.readout();
        assert_eq!(r.tiles, 162);
        assert_eq!(r.pentagons, 12);
        assert_eq!(r.around, tiles_around(&w.sphere));
        let land = w
            .snapshot
            .tiles
            .iter()
            .filter(|t| t.terrain.is_land())
            .count();
        assert_eq!(r.land, land);
        assert_eq!(r.territory, 0);
        assert_eq!(
            r.fields.map(|f| f.tiles),
            w.fields.as_ref().map(|f| f.tiles)
        );
        assert_eq!(
            r.wood.map(|f| f.crowns),
            w.forest.as_ref().map(|f| f.crowns)
        );
        assert_eq!(
            r.town.map(|f| f.houses),
            w.houses.as_ref().map(|f| f.houses)
        );
    }

    #[test]
    fn a_ray_through_a_tile_picks_that_tile() {
        let w = world();
        for i in 0..w.snapshot.tiles.len() as u32 {
            let (o, d) = ray_at(&w, TileId(i));
            assert_eq!(w.pick(o, d), Some(TileId(i)), "ray through #{i}");
        }
    }

    #[test]
    fn a_ray_that_misses_the_planet_picks_nothing() {
        let w = world();
        assert_eq!(w.pick(Vec3::new(0.0, 3.0, 5.0), Vec3::NEG_Z), None);
        // Pointing away from the planet.
        assert_eq!(w.pick(Vec3::new(0.0, 0.0, 5.0), Vec3::Z), None);
    }

    #[test]
    fn only_front_faces_are_hit() {
        // From inside the planet every fan faces away, so nothing is hit.
        let w = world();
        assert_eq!(w.pick(Vec3::ZERO, Vec3::Z), None);
        assert_eq!(
            hit(
                Vec3::new(0.2, 0.2, 1.0),
                Vec3::NEG_Z,
                Vec3::ZERO,
                Vec3::X,
                Vec3::Y
            ),
            Some(1.0)
        );
        assert_eq!(
            hit(
                Vec3::new(0.2, 0.2, 1.0),
                Vec3::NEG_Z,
                Vec3::ZERO,
                Vec3::Y,
                Vec3::X
            ),
            None,
            "clockwise from the ray's side"
        );
    }

    #[test]
    fn a_cliff_resolves_to_the_tile_on_top() {
        // Aim at the middle of a wall triangle along its inward normal: the hit is on the wall,
        // and the wall belongs to the land tile above it.
        let w = world();
        let walls = &w.terrain.walls;
        assert!(!walls.is_empty(), "the test world has coasts");
        let tri = &walls.positions[..9];
        let v = |k: usize| Vec3::new(tri[k * 3], tri[k * 3 + 1], tri[k * 3 + 2]);
        let (a, b, c) = (v(0), v(1), v(2));
        let centre = (a + b + c) / 3.0;
        let n = (b - a).cross(c - a).normalize();
        let got = w.pick(centre + n * 0.01, -n);
        let owner = w.terrain.wall_tile()[0];
        assert_eq!(got, Some(owner));
        assert!(w.snapshot.tile(owner).terrain.is_land());
    }

    #[test]
    fn claim_toggles_land_and_retints_it() {
        let mut w = world();
        let t = first(&w, true);
        assert_eq!(tint_of(&w, t), bare());
        let r = w.tap(t, ClickMode::Claim);
        assert_eq!(
            r,
            Rebuild {
                tint: true,
                ..Rebuild::default()
            }
        );
        assert_eq!(w.snapshot.tile(t).owner, Some(CLAIMANT));
        assert_eq!(tint_of(&w, t), owned());
        assert_eq!(w.readout().territory, 1);
        w.tap(t, ClickMode::Claim);
        assert_eq!(w.snapshot.tile(t).owner, None);
        assert_eq!(tint_of(&w, t), bare());
    }

    #[test]
    fn sea_cannot_be_claimed_or_covered() {
        let mut w = world();
        let s = first(&w, false);
        let before = w.snapshot.clone();
        for mode in [
            ClickMode::Claim,
            ClickMode::Fields,
            ClickMode::Forest,
            ClickMode::Houses,
        ] {
            assert!(w.tap(s, mode).is_empty(), "{mode:?} on sea");
        }
        assert_eq!(w.snapshot, before);
    }

    #[test]
    fn cover_toggles_and_a_different_kind_replaces_it() {
        let mut w = world();
        let t = first(&w, true);
        let r = w.tap(t, ClickMode::Forest);
        assert!(r.atlas && r.cover && !r.terrain);
        assert_eq!(w.snapshot.tile(t).cover, Cover::Forest);
        w.tap(t, ClickMode::Houses);
        assert_eq!(w.snapshot.tile(t).cover, Cover::Town);
        assert!(w.readout().town.is_some());
        w.tap(t, ClickMode::Houses);
        assert_eq!(w.snapshot.tile(t).cover, Cover::None);
    }

    #[test]
    fn sinking_releases_claim_and_cover_and_raising_gives_bare_land() {
        let mut w = world();
        let t = first(&w, true);
        w.tap(t, ClickMode::Claim);
        w.tap(t, ClickMode::Fields);
        let other = w
            .snapshot
            .ids()
            .find(|&i| i != t && w.snapshot.tile(i).terrain.is_land())
            .unwrap();
        w.tap(other, ClickMode::Claim);
        let r = w.tap(t, ClickMode::Sculpt);
        assert_eq!(
            r,
            Rebuild {
                tint: true,
                atlas: true,
                terrain: true,
                cover: true
            }
        );
        let s = w.snapshot.tile(t);
        assert_eq!(
            (s.terrain, s.owner, s.cover),
            (Terrain::Sea, None, Cover::None)
        );
        // Territory elsewhere survives the rebuild, tint included.
        assert_eq!(w.snapshot.tile(other).owner, Some(CLAIMANT));
        assert_eq!(tint_of(&w, other), owned());
        assert_eq!(
            w.frames,
            compute_tile_frames(&w.sphere, &w.snapshot.levels())
        );
        w.tap(t, ClickMode::Sculpt);
        let s = w.snapshot.tile(t);
        assert_eq!(
            (s.terrain, s.owner, s.cover),
            (Terrain::Land, None, Cover::None)
        );
        assert!(w.snapshot.validate().is_ok());
    }

    #[test]
    fn edits_match_a_world_built_from_scratch() {
        // The incremental rebuilds land exactly where a full build of the edited snapshot does.
        let mut w = world();
        let land = first(&w, true);
        let sea = first(&w, false);
        w.tap(land, ClickMode::Houses);
        w.tap(sea, ClickMode::Sculpt);
        w.tap(land, ClickMode::Claim);
        let fresh = World::from_snapshot(w.snapshot.clone());
        assert_eq!(w.frames, fresh.frames);
        assert_eq!(w.terrain.mesh, fresh.terrain.mesh);
        assert_eq!(w.terrain.walls, fresh.terrain.walls);
        assert_eq!(w.atlas.texture, fresh.atlas.texture);
        assert_eq!(w.readout(), fresh.readout());
    }

    #[test]
    fn clearing_resets_territory_and_cover() {
        let mut w = world();
        let t = first(&w, true);
        w.tap(t, ClickMode::Claim);
        w.tap(t, ClickMode::Houses);
        let r = w.clear_territory();
        assert!(r.tint);
        assert_eq!(w.readout().territory, 0);
        assert_eq!(tint_of(&w, t), bare());
        assert!(w.clear_territory().is_empty(), "nothing left to release");

        let r = w.clear_cover();
        assert!(r.atlas && r.cover, "a village stood, so the grass repaints");
        assert!(w.snapshot.tiles.iter().all(|t| t.cover == Cover::None));
        let r = w.readout();
        assert_eq!((r.fields, r.wood, r.town), (None, None, None));
        assert!(w.clear_cover().is_empty(), "nothing left to lift");
        assert_eq!(
            w.atlas.texture,
            World::from_snapshot(w.snapshot.clone()).atlas.texture
        );
    }

    #[test]
    fn capitals_are_left_alone() {
        let mut w = world();
        let t = first(&w, true);
        let tile = w.snapshot.tile_mut(t);
        tile.cover = Cover::Capital;
        tile.owner = Some(Faction::Blue);
        let before = w.snapshot.clone();
        for mode in ClickMode::ALL {
            assert!(w.tap(t, mode).is_empty(), "{mode:?}");
        }
        w.clear_territory();
        w.clear_cover();
        assert_eq!(w.snapshot.tile(t), before.tile(t));
        assert!(w.snapshot.validate().is_ok());
    }

    #[test]
    fn the_border_follows_claims() {
        let mut w = world();
        assert!(w.border().is_empty(), "nothing claimed");
        let t = first(&w, true);
        w.tap(t, ClickMode::Claim);
        let border = w.border();
        // A lone tile is outlined on every side, two triangles a side.
        let sides = w.sphere.tile(t).sides();
        assert_eq!(border.triangle_count(), sides * 2);
        w.clear_territory();
        assert!(w.border().is_empty());
    }

    #[test]
    fn the_ring_closes_around_its_tile() {
        let w = world();
        let t = first(&w, true);
        let ring = w.ring(t).unwrap();
        let sides = w.sphere.tile(t).sides();
        assert_eq!(ring.vertex_count(), sides + 1);
        assert_eq!(ring.positions[..3], ring.positions[sides * 3..]);
        assert_eq!(w.ring(TileId(10_000)), None);
    }

    #[test]
    fn out_of_range_taps_are_ignored() {
        let mut w = world();
        assert!(w.tap(TileId(10_000), ClickMode::Claim).is_empty());
        assert_eq!(w.tile_line(TileId(10_000)), None);
    }

    #[test]
    fn tile_line_describes_the_tile() {
        let w = world();
        let p = w.sphere.pentagons()[0];
        let line = w.tile_line(p).unwrap();
        assert!(line.pentagon);
        assert_eq!(line.id, p);
        let t = first(&w, true);
        let line = w.tile_line(t).unwrap();
        assert!(line.land && !line.claimed);
        assert_eq!(line.cover, Cover::None);
    }
}
