//! The planet's CPU side: the snapshot, and every texture and mesh built from it, kept up to date by
//! running only the routines a [`Dirty`] plan names.

use cl_hexsphere::{Frames, HexSphere, compute_tile_frames, tiles_around};
use cl_model::{MeshData, TileId, WorldSnapshot};
use cl_pixelart::{Atlas, build_terrain_atlas};
use cl_scenery::{
    CapitalRefresh, Capitals, Fields, Forest, Houses, Ray, StarPlaces, Terrain, UnitLook,
    build_border, build_capitals, build_fields, build_forest, build_houses, build_terrain,
    build_units, capital_refresh, hover_ring, paint_territory, paint_tile, pick,
};
use cl_ui::{FieldCount, Readout, TileLine, TownCount, WoodCount};

use crate::dirty::{Build, Dirty};

/// The world and what is built from it, before anything reaches the GPU.
#[derive(Debug, Clone, PartialEq)]
pub struct World {
    /// The tiling.
    pub sphere: HexSphere,
    /// What stands on it.
    pub snapshot: WorldSnapshot,
    /// Per-tile frames for the snapshot's levels.
    pub frames: Frames,
    /// The ground atlas.
    pub atlas: Atlas,
    /// The surface meshes, the ground tinted where it is claimed.
    pub terrain: Terrain,
    /// The farmland, where any grows.
    pub fields: Option<Fields>,
    /// The woods, where any grow.
    pub forest: Option<Forest>,
    /// The villages, where any stand.
    pub houses: Option<Houses>,
    /// The castles, one per capital.
    pub capitals: Option<Capitals>,
    /// The territory outline; empty when nothing is claimed.
    pub border: MeshData,
    /// Every unit figure in its owner's colour; empty when no unit stands anywhere.
    pub units: MeshData,
    /// Where the availability stars stand (R-UI-01, R-UI-02). The mesh is posed for the camera
    /// every frame ([`crate::Planet::set_stars`]); only the placement follows the snapshot.
    pub stars: StarPlaces,
    /// Tiles a pawn crosses to circle the planet: the readout's `Around`. A property of the tiling,
    /// so no update changes it.
    pub around: u32,
}

/// Which built parts an update replaced, so the caller uploads those and nothing else.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Rebuilt {
    /// Texels of the ground atlas.
    pub atlas: bool,
    /// The terrain meshes.
    pub terrain: bool,
    /// Only the ground's vertex colours, retinted in place; implied by `terrain`.
    pub tint: bool,
    /// Farmland, woods and villages.
    pub cover: bool,
    /// The territory outline.
    pub border: bool,
    /// The castles: rebuilt, or only their banners recoloured.
    pub capitals: bool,
    /// The unit figures.
    pub units: bool,
    /// The star placement, so the star mesh changes size.
    pub stars: bool,
}

/// The decided unit look (docs/design/visuals.md, #34): pawn A and the four faction tints.
pub(crate) fn look() -> UnitLook {
    UnitLook::default()
}

/// The world seed as the builders take it.
fn seed_of(snapshot: &WorldSnapshot) -> f64 {
    f64::from(snapshot.seed)
}

impl World {
    /// Builds everything for `snapshot` from scratch.
    ///
    /// # Panics
    /// If `snapshot` does not have one tile state per tile of `sphere`.
    pub fn build(sphere: HexSphere, snapshot: WorldSnapshot) -> Self {
        let seed = seed_of(&snapshot);
        let frames = compute_tile_frames(&sphere, &snapshot.levels());
        let atlas = build_terrain_atlas(&sphere, &frames, &snapshot, seed);
        let mut terrain = build_terrain(&sphere, &frames, &snapshot, &atlas);
        // The ground comes out white; claimed tiles take the warm shift, as the prototype's
        // `toggleTerrain` paints them again after every `buildMesh`.
        paint_territory(&mut terrain, &snapshot);
        let (fields, forest, houses) = cover(&sphere, &frames, &snapshot);
        let border = build_border(&sphere, &frames, &snapshot);
        let capitals = build_capitals(&sphere, &frames, &snapshot, frames.px);
        let units = build_units(&snapshot, &frames, &look());
        let stars = StarPlaces::place(&snapshot, &frames, &look(), capitals.as_ref());
        let around = tiles_around(&sphere);
        Self {
            sphere,
            snapshot,
            frames,
            atlas,
            terrain,
            fields,
            forest,
            houses,
            capitals,
            border,
            units,
            stars,
            around,
        }
    }

    /// The prototype's `makeWorld(n, seed)`: continents and cover for `(n, seed)`, then everything
    /// built from them.
    pub fn generate(n: u8, seed: u32) -> Self {
        Self::build(HexSphere::build(n), cl_worldgen::generate_world(n, seed))
    }

    /// The readout's statistics: the prototype's `updateStats`.
    pub fn readout(&self) -> Readout {
        let tiles = &self.snapshot.tiles;
        Readout {
            tiles: tiles.len(),
            pentagons: self.sphere.pentagons().len(),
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

    /// The hover ring around `tile` (`setRing`) as a closed line strip: its corners in order and
    /// the first again at the end, since the prototype's `LineLoop` closes itself and a strip does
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

    /// Closed rings around `tiles` as separate segments, two vertices each, to be drawn as a line
    /// list: the selection and the range preview, every ring in one draw. Each ring is the hover
    /// ring's ([`World::ring`]), so it rides at the same height over the tile's cover. Ids outside
    /// this world are skipped.
    pub fn rings(&self, tiles: impl IntoIterator<Item = TileId>) -> MeshData {
        let mut mesh = MeshData::default();
        for tile in tiles {
            if tile.index() >= self.snapshot.tiles.len() {
                continue;
            }
            let corners = hover_ring(&self.sphere, &self.frames, &self.snapshot, tile);
            for (i, a) in corners.iter().enumerate() {
                let b = corners[(i + 1) % corners.len()];
                mesh.positions.extend(a);
                mesh.positions.extend(b);
            }
        }
        mesh
    }

    /// The tile a ray in planet space meets first, ground or cliff: the prototype's `pickTile`.
    pub fn pick(&self, origin: glam::Vec3, direction: glam::Vec3) -> Option<TileId> {
        let wide = |v: glam::Vec3| [f64::from(v.x), f64::from(v.y), f64::from(v.z)];
        pick(&Ray::new(wide(origin), wide(direction)), &self.terrain)
    }

    /// Moves to `snapshot`, running only the routines `dirty` plans. The result equals
    /// [`World::build`] of `snapshot` as long as `dirty` names every tile that changed.
    ///
    /// # Panics
    /// If `snapshot` is of another world (frequency or seed): the atlas style and every cover
    /// builder are keyed on both, so that is a new world, not an update.
    pub fn update(&mut self, snapshot: WorldSnapshot, dirty: &Dirty) -> Rebuilt {
        assert!(
            snapshot.frequency == self.snapshot.frequency && snapshot.seed == self.snapshot.seed,
            "an update keeps the world: n={} seed={} became n={} seed={}",
            self.snapshot.frequency,
            self.snapshot.seed,
            snapshot.frequency,
            snapshot.seed
        );
        let before = std::mem::replace(&mut self.snapshot, snapshot);
        let mut rebuilt = Rebuilt::default();
        let mut place_stars = false;
        for build in dirty.plan(&self.snapshot) {
            match build {
                Build::Frames => {
                    self.frames = compute_tile_frames(&self.sphere, &self.snapshot.levels());
                }
                Build::Refresh(tile) => {
                    self.atlas
                        .refresh(&self.sphere, &self.frames, &self.snapshot, tile);
                    rebuilt.atlas = true;
                }
                Build::Repaint(tiles) => {
                    self.atlas
                        .repaint(&self.sphere, &self.frames, &self.snapshot, &tiles);
                    rebuilt.atlas = true;
                }
                Build::Terrain => {
                    self.terrain =
                        build_terrain(&self.sphere, &self.frames, &self.snapshot, &self.atlas);
                    rebuilt.terrain = true;
                }
                Build::Cover => {
                    (self.fields, self.forest, self.houses) =
                        cover(&self.sphere, &self.frames, &self.snapshot);
                    rebuilt.cover = true;
                }
                Build::Tint(tiles) => {
                    for tile in tiles {
                        paint_tile(&mut self.terrain, &self.snapshot, tile);
                    }
                    rebuilt.tint = true;
                }
                Build::Border => {
                    self.border = build_border(&self.sphere, &self.frames, &self.snapshot);
                    rebuilt.border = true;
                }
                Build::Units => {
                    self.units = build_units(&self.snapshot, &self.frames, &look());
                    rebuilt.units = true;
                }
                // Placed below, once the castles whose pole tops the capital stars clear are
                // up to date.
                Build::Stars => place_stars = true,
            }
        }
        // Castles follow the snapshot itself, not the dirty plan: a castle depends only on its
        // own tile's cover, level and owner, which `capital_refresh` compares directly.
        match capital_refresh(&before, &self.snapshot) {
            CapitalRefresh::Keep => {}
            CapitalRefresh::Retint => {
                if let Some(c) = &mut self.capitals {
                    c.retint(&self.snapshot);
                }
                rebuilt.capitals = true;
            }
            CapitalRefresh::Rebuild => {
                self.capitals =
                    build_capitals(&self.sphere, &self.frames, &self.snapshot, self.frames.px);
                rebuilt.capitals = true;
                // A rebuilt castle can stand taller or lower, and its star with it.
                place_stars = true;
            }
        }
        // The stars, like the castles, also follow the snapshot itself: a treasury change can flip
        // a flag on tiles no event names, so any tile whose star could differ places them again,
        // whatever the plan says.
        if place_stars || availability_changed(&before, &self.snapshot) {
            self.stars = StarPlaces::place(
                &self.snapshot,
                &self.frames,
                &look(),
                self.capitals.as_ref(),
            );
            rebuilt.stars = true;
        }
        rebuilt
    }
}

/// Whether anything a star reads on its own tile differs between two snapshots of one world: the
/// availability flags, the unit (whose top a star clears) or the cover (a capital's castle). The
/// level is not here; a level change always comes through [`Dirty::level_changed`].
fn availability_changed(before: &WorldSnapshot, after: &WorldSnapshot) -> bool {
    before
        .tiles
        .iter()
        .zip(&after.tiles)
        .any(|(a, b)| (a.unit, a.can_build, a.cover) != (b.unit, b.can_build, b.cover))
}

/// The prototype's `refreshCover`: every cover layer, rebuilt whole. Each builder returns `None`
/// where the world has none of its cover.
fn cover(
    sphere: &HexSphere,
    frames: &Frames,
    snapshot: &WorldSnapshot,
) -> (Option<Fields>, Option<Forest>, Option<Houses>) {
    let seed = seed_of(snapshot);
    (
        build_fields(sphere, frames, snapshot, frames.px),
        build_forest(sphere, frames, snapshot, frames.px, seed),
        build_houses(sphere, frames, snapshot, frames.px, seed),
    )
}

#[cfg(test)]
#[allow(clippy::pedantic)]
mod tests {
    use cl_level::Level;
    use cl_model::{Cover, Faction, TileId};
    use cl_noise::Mulberry32;
    use cl_rules::{Command, Event, GameState, reachable};
    use cl_session::Session;
    use cl_worldgen::generate_world;
    use proptest::prelude::*;

    use super::*;

    /// Frequency of the generated test worlds: big enough for coasts, woods and several zones.
    const N: u8 = 4;
    /// A seed whose continents leave both land and sea on an `N` sphere.
    const SEED: u32 = 31676;

    fn generated() -> World {
        World::build(HexSphere::build(N), generate_world(N, SEED))
    }

    /// Names every part that differs, so a failure says which builder fell behind.
    fn assert_same(incremental: &World, full: &World, context: &str) {
        let mut wrong = Vec::new();
        if incremental.snapshot != full.snapshot {
            wrong.push("snapshot");
        }
        if incremental.frames != full.frames {
            wrong.push("frames");
        }
        if incremental.atlas != full.atlas {
            wrong.push("atlas");
        }
        if incremental.terrain != full.terrain {
            wrong.push("terrain");
        }
        if incremental.fields != full.fields {
            wrong.push("fields");
        }
        if incremental.forest != full.forest {
            wrong.push("forest");
        }
        if incremental.houses != full.houses {
            wrong.push("houses");
        }
        if incremental.border != full.border {
            wrong.push("border");
        }
        if incremental.capitals != full.capitals {
            wrong.push("capitals");
        }
        if incremental.units != full.units {
            wrong.push("units");
        }
        if incremental.stars != full.stars {
            wrong.push("stars");
        }
        assert!(
            wrong.is_empty(),
            "{context}: {wrong:?} differ from a full rebuild"
        );
    }

    /// Applies `edit` to the world's snapshot, updates with the tiles it reports, and checks the
    /// result against a rebuild from scratch.
    fn check(world: &mut World, edit: impl FnOnce(&mut WorldSnapshot, &mut Dirty), context: &str) {
        let mut snapshot = world.snapshot.clone();
        let mut dirty = Dirty::default();
        edit(&mut snapshot, &mut dirty);
        world.update(snapshot.clone(), &dirty);
        assert_same(
            world,
            &World::build(world.sphere.clone(), snapshot),
            context,
        );
    }

    fn first(world: &World, pred: impl Fn(&cl_model::TileState) -> bool) -> TileId {
        world
            .snapshot
            .ids()
            .find(|&id| pred(world.snapshot.tile(id)))
            .expect("the test world has such a tile")
    }

    /// The prototype's `toggleTerrain`: sinking releases claim and cover.
    fn toggle_level(s: &mut WorldSnapshot, d: &mut Dirty, t: TileId) {
        let tile = s.tile_mut(t);
        if tile.terrain.is_land() {
            tile.terrain = cl_model::Terrain::Sea;
            if tile.owner.take().is_some() {
                d.owner_changed(t);
            }
            if tile.cover != Cover::None {
                tile.cover = Cover::None;
                d.cover_changed(t);
            }
            tile.unit = None;
            tile.can_build = false;
        } else {
            tile.terrain = cl_model::Terrain::Land;
        }
        d.level_changed(t);
    }

    #[test]
    fn a_new_village_repaints_and_recovers_like_a_full_rebuild() {
        let mut w = generated();
        let t = first(&w, |s| s.terrain.is_land() && s.cover == Cover::None);
        check(
            &mut w,
            |s, d| {
                s.tile_mut(t).cover = Cover::Town;
                d.cover_changed(t);
            },
            &format!("town on {t}"),
        );
        assert!(w.houses.is_some(), "the village is built on {t}");
        check(
            &mut w,
            |s, d| {
                s.tile_mut(t).cover = Cover::None;
                d.cover_changed(t);
            },
            &format!("town razed on {t}"),
        );
    }

    #[test]
    fn every_cover_kind_matches_a_full_rebuild() {
        let mut w = generated();
        let t = first(&w, |s| s.terrain.is_land());
        for cover in [
            Cover::Field,
            Cover::Forest,
            Cover::Town,
            Cover::Capital,
            Cover::None,
        ] {
            check(
                &mut w,
                |s, d| {
                    s.tile_mut(t).cover = cover;
                    d.cover_changed(t);
                },
                &format!("{cover:?} on {t}"),
            );
        }
    }

    #[test]
    fn sinking_and_raising_a_tile_matches_a_full_rebuild() {
        let mut w = generated();
        let t = first(&w, |s| s.terrain.is_land() && s.cover != Cover::None);
        check(&mut w, |s, d| toggle_level(s, d, t), &format!("sink {t}"));
        check(&mut w, |s, d| toggle_level(s, d, t), &format!("raise {t}"));
    }

    #[test]
    fn an_owner_change_retints_its_tile_and_rebuilds_only_the_outline() {
        let mut w = generated();
        let before = w.clone();
        let t = first(&w, |s| s.terrain.is_land());
        let mut s = w.snapshot.clone();
        s.tile_mut(t).owner = Some(Faction::Red);
        let mut d = Dirty::default();
        d.owner_changed(t);
        let rebuilt = w.update(s.clone(), &d);
        assert_eq!(
            rebuilt,
            Rebuilt {
                tint: true,
                border: true,
                units: true,
                stars: true,
                ..Rebuilt::default()
            },
            "owner of {t}"
        );
        assert_eq!(w.atlas, before.atlas, "owner of {t}");
        assert_eq!(w.terrain.mesh.positions, before.terrain.mesh.positions);
        // Only the claimed tile's ground changed colour, to the warm shift.
        let start = w.terrain.vertex_start[t.index()] * 3;
        let end = start + w.terrain.vertex_count[t.index()] * 3;
        let changed: Vec<usize> = (0..w.terrain.mesh.colors.len())
            .filter(|&i| w.terrain.mesh.colors[i] != before.terrain.mesh.colors[i])
            .collect();
        assert!(!changed.is_empty(), "{t} is tinted");
        assert!(changed.iter().all(|i| (start..end).contains(i)), "{t} only");
        assert!(
            before.border.is_empty() && !w.border.is_empty(),
            "{t} is outlined"
        );
        assert_same(&w, &World::build(w.sphere.clone(), s.clone()), "claim");
        // And released again: back to the world it started as.
        s.tile_mut(t).owner = None;
        w.update(s, &d);
        assert_same(&w, &before, "release");
    }

    #[test]
    fn a_capital_is_built_retinted_on_capture_and_razed_like_a_full_rebuild() {
        let mut w = generated();
        assert!(w.capitals.is_none(), "the generated world has no capital");
        let t = first(&w, |s| s.terrain.is_land() && s.cover == Cover::None);
        check(
            &mut w,
            |s, d| {
                let tile = s.tile_mut(t);
                tile.cover = Cover::Capital;
                tile.owner = Some(Faction::Red);
                d.cover_changed(t);
                d.owner_changed(t);
            },
            &format!("capital on {t}"),
        );
        let built = w.capitals.clone().expect("the castle stands");
        // Capture: the banner changes colour, no stone moves, and the castles report a rebuild.
        let mut s = w.snapshot.clone();
        s.tile_mut(t).owner = Some(Faction::Blue);
        let mut d = Dirty::default();
        d.owner_changed(t);
        let rebuilt = w.update(s.clone(), &d);
        assert!(
            rebuilt.capitals && !rebuilt.cover,
            "capture of {t}: {rebuilt:?}"
        );
        let after = w.capitals.as_ref().unwrap();
        assert_eq!(after.surface.positions, built.surface.positions);
        assert_ne!(after.surface.colors, built.surface.colors);
        assert_same(&w, &World::build(w.sphere.clone(), s), "capture");
        check(
            &mut w,
            |s, d| {
                s.tile_mut(t).cover = Cover::None;
                d.cover_changed(t);
            },
            &format!("capital razed on {t}"),
        );
        assert!(w.capitals.is_none());
    }

    #[test]
    fn claimed_ground_is_retinted_after_a_terrain_rebuild() {
        let mut w = generated();
        let claimed = first(&w, |s| s.terrain.is_land());
        let mut s = w.snapshot.clone();
        s.tile_mut(claimed).owner = Some(Faction::Red);
        let mut d = Dirty::default();
        d.owner_changed(claimed);
        w.update(s, &d);
        // Sinking a tile elsewhere rebuilds the terrain white; the claim must come back.
        let other = first(&w, |s| s.terrain.is_land() && s.owner.is_none());
        check(
            &mut w,
            |s, d| toggle_level(s, d, other),
            &format!("sink {other}"),
        );
        assert_ne!(
            w.terrain.mesh.colors[w.terrain.vertex_start[claimed.index()] * 3..][..3],
            [1.0, 1.0, 1.0],
            "{claimed} keeps its tint"
        );
    }

    #[test]
    fn an_update_reports_what_it_replaced() {
        let mut w = generated();
        let t = first(&w, |s| s.terrain.is_land());
        let mut s = w.snapshot.clone();
        s.tile_mut(t).cover = Cover::Forest;
        let mut d = Dirty::default();
        d.cover_changed(t);
        assert_eq!(
            w.update(s.clone(), &d),
            Rebuilt {
                atlas: true,
                cover: true,
                border: true,
                units: true,
                stars: true,
                ..Rebuilt::default()
            }
        );
        let mut d = Dirty::default();
        toggle_level(&mut s, &mut d, t);
        assert_eq!(
            w.update(s, &d),
            Rebuilt {
                atlas: true,
                terrain: true,
                cover: true,
                border: true,
                units: true,
                stars: true,
                ..Rebuilt::default()
            }
        );
        assert_eq!(
            w.update(w.snapshot.clone(), &Dirty::default()),
            Rebuilt::default()
        );
    }

    #[test]
    fn availability_that_no_event_names_still_moves_the_stars() {
        let session = Session::start(Level::parse(ARMIES).unwrap()).unwrap();
        let mut w = World::build(session.board().clone(), session.snapshot());
        let mut s = w.snapshot.clone();
        // Red's capital can no longer build and Yellow's pawn can act, with no event to say so.
        s.tile_mut(TileId(0)).can_build = false;
        s.tile_mut(TileId(6)).unit.as_mut().unwrap().can_act = true;
        let rebuilt = w.update(s.clone(), &Dirty::default());
        assert_eq!(
            rebuilt,
            Rebuilt {
                stars: true,
                ..Rebuilt::default()
            }
        );
        assert_same(
            &w,
            &World::build(w.sphere.clone(), s),
            "silent availability",
        );
        assert!(!w.stars.tiles().any(|t| t == TileId(0)));
        assert!(w.stars.tiles().any(|t| t == TileId(6)));
    }

    #[test]
    #[should_panic(expected = "an update keeps the world")]
    fn an_update_refuses_another_world() {
        let mut w = generated();
        let other = generate_world(N, SEED + 1);
        w.update(other, &Dirty::default());
    }

    /// Red: capital 0 plus tiles 1-3; Yellow: capital 5 plus 4 and 6. Frequency 2 (42 tiles).
    const TINY: &str =
        "CL1;n=2;seed=0;players=2;human=R;ai=Y:h0,i0;tiles=0-6L,0-3N,0CR,1-3ER,5CY,4EY,6EY";

    #[test]
    fn rule_events_bring_the_world_up_to_date() {
        let mut session = Session::start(Level::parse(TINY).unwrap()).unwrap();
        let mut w = World::build(session.board().clone(), session.snapshot());
        let commands = [
            Command::BuildField { at: TileId(1) },
            Command::BuildTown { at: TileId(2) },
            Command::EndTurn,
        ];
        for command in commands {
            let events = session.apply(command).unwrap();
            w.update(session.snapshot(), &Dirty::from_events(&events));
            assert_same(
                &w,
                &World::build(session.board().clone(), session.snapshot()),
                &format!("after {command:?}"),
            );
        }
    }

    #[test]
    fn an_undo_is_brought_up_to_date_by_the_snapshot_difference() {
        let mut session = Session::start(Level::parse(TINY).unwrap()).unwrap();
        let mut w = World::build(session.board().clone(), session.snapshot());
        let events = session.apply(Command::BuildTown { at: TileId(3) }).unwrap();
        w.update(session.snapshot(), &Dirty::from_events(&events));
        session.undo().unwrap();
        let before = w.snapshot.clone();
        w.update(
            session.snapshot(),
            &Dirty::between(&before, &session.snapshot()),
        );
        assert_same(
            &w,
            &World::build(session.board().clone(), session.snapshot()),
            "undo",
        );
    }

    #[test]
    fn rings_close_every_tile_in_one_line_list() {
        let w = generated();
        let hexagon = first(&w, |_| true);
        let tiles = [hexagon, TileId(1), TileId(u32::MAX)];
        let mesh = w.rings(tiles);
        let corners: usize = tiles[..2]
            .iter()
            .map(|&t| w.sphere.tile(t).corners.len())
            .sum();
        // Two vertices per side, every side of every tile on the board; the id beyond it skipped.
        assert_eq!(mesh.vertex_count(), 2 * corners);
        // Each ring is the hover ring's corners, closed back to its first.
        let ring = w.ring(hexagon).unwrap();
        let sides = w.sphere.tile(hexagon).corners.len();
        for i in 0..sides {
            assert_eq!(
                mesh.positions[i * 6..i * 6 + 3],
                ring.positions[i * 3..i * 3 + 3]
            );
            assert_eq!(
                mesh.positions[i * 6 + 3..i * 6 + 6],
                ring.positions[(i + 1) * 3..(i + 1) * 3 + 3]
            );
        }
    }

    /// Four factions on a frequency-2 world, each with a capital and every kind of unit between
    /// them, on every kind of cover a unit can stand on. Red moves first.
    const ARMIES: &str = "CL1;n=2;seed=0;players=4;human=RYGB;\
        tiles=0-41L,0-41N,0CR,1ER,2ERp,3FRw,4OGk,5CY,6EYp,7EYk,8FYw,10CG,11EGp,12FGk,\
        20CB,21EBp,22FBw,23TBk";

    /// The tiles that show a star in `snapshot`: a unit that can act, or a capital that can build.
    fn available(snapshot: &WorldSnapshot) -> Vec<TileId> {
        snapshot
            .ids()
            .filter(|&id| {
                let t = snapshot.tile(id);
                t.can_build || t.unit.is_some_and(|u| u.can_act)
            })
            .collect()
    }

    #[test]
    fn r_ui_01_r_ui_02_units_are_drawn_and_the_stars_stand_over_what_can_act_or_build() {
        let session = Session::start(Level::parse(ARMIES).unwrap()).unwrap();
        let snapshot = session.snapshot();
        let w = World::build(session.board().clone(), snapshot.clone());
        // Every unit is drawn, and nothing else is.
        let mut drawn: Vec<TileId> = w.units.face_tile.clone();
        drawn.dedup();
        let standing: Vec<TileId> = snapshot
            .ids()
            .filter(|&id| snapshot.tile(id).unit.is_some())
            .collect();
        assert_eq!(drawn, standing);
        assert!(!w.units.is_empty());
        w.units.validate().unwrap();
        // Red's units and its capital show stars; the other factions wait for their turns.
        let stars: Vec<TileId> = w.stars.tiles().collect();
        assert_eq!(stars, available(&snapshot));
        assert!(stars.contains(&TileId(0)), "Red's capital can build");
        assert!(stars.contains(&TileId(2)) && stars.contains(&TileId(3)));
        assert!(!stars.contains(&TileId(5)) && !stars.contains(&TileId(6)));
        let mut mesh = MeshData::default();
        w.stars.pose([0.0, 0.0, 0.0, 1.0], 1.0, &mut mesh);
        assert!(!mesh.is_empty());
        assert_eq!(mesh.vertex_count(), w.stars.vertex_count());
        mesh.validate().unwrap();
    }

    #[test]
    fn unit_and_turn_events_bring_the_units_and_stars_up_to_date() {
        let mut session = Session::start(Level::parse(ARMIES).unwrap()).unwrap();
        let mut w = World::build(session.board().clone(), session.snapshot());
        let commands = [
            // A pawn moves, a warrior is promoted, a pawn is recruited, then the turn passes.
            Command::MoveUnit {
                from: TileId(2),
                to: TileId(1),
            },
            Command::Upgrade { at: TileId(3) },
            Command::RecruitPawn { at: TileId(2) },
            Command::EndTurn,
        ];
        for command in commands {
            let events = session
                .apply(command)
                .unwrap_or_else(|e| panic!("{command:?}: {e}"));
            w.update(session.snapshot(), &Dirty::from_events(&events));
            assert_same(
                &w,
                &World::build(session.board().clone(), session.snapshot()),
                &format!("after {command:?}"),
            );
            assert_eq!(
                w.stars.tiles().collect::<Vec<_>>(),
                available(&w.snapshot),
                "after {command:?}"
            );
        }
        // The turn passed to Yellow, whose units now carry the stars.
        assert!(w.stars.tiles().any(|t| t == TileId(5)));
    }

    /// One legal-looking command for the faction to move, drawn from `stream`: a move to a tile the
    /// unit can reach, a recruit, an upgrade, a field or a town on an own tile, or the end of the
    /// turn. The rules may still refuse it (a purse too thin); the caller skips those.
    fn random_command(state: &GameState, board: &HexSphere, stream: &mut Mulberry32) -> Command {
        let mut pick = |n: usize| (stream.next_f64() * n as f64) as usize;
        let own: Vec<TileId> = state
            .ids()
            .filter(|&id| state.tile(id).owner == Some(state.current))
            .collect();
        let ready: Vec<TileId> = own
            .iter()
            .copied()
            .filter(|&id| state.tile(id).unit.is_some_and(|u| !u.acted))
            .collect();
        match pick(8) {
            0..=3 if !ready.is_empty() => {
                let from = ready[pick(ready.len())];
                let reach = reachable(state, board, from);
                match reach.get(pick(reach.len().max(1))) {
                    Some(&(to, _)) => Command::MoveUnit { from, to },
                    None => Command::EndTurn,
                }
            }
            4 if !own.is_empty() => Command::RecruitPawn {
                at: own[pick(own.len())],
            },
            5 if !ready.is_empty() => Command::Upgrade {
                at: ready[pick(ready.len())],
            },
            6 if !own.is_empty() => Command::BuildField {
                at: own[pick(own.len())],
            },
            _ => Command::EndTurn,
        }
    }

    #[test]
    fn a_long_seeded_match_keeps_units_and_stars_up_to_date_by_events_alone() {
        let mut session = Session::start(Level::parse(ARMIES).unwrap()).unwrap();
        let mut w = World::build(session.board().clone(), session.snapshot());
        let mut stream = Mulberry32::new(2024.0);
        let mut seen = Vec::new();
        for step in 0..600 {
            let command = random_command(session.state(), session.board(), &mut stream);
            let Ok(events) = session.apply(command) else {
                continue;
            };
            seen.extend(events.iter().map(std::mem::discriminant));
            w.update(session.snapshot(), &Dirty::from_events(&events));
            assert_eq!(w.snapshot, session.snapshot());
            let full = World::build(session.board().clone(), session.snapshot());
            assert_eq!(w.units, full.units, "units after step {step}: {command:?}");
            assert_eq!(w.stars, full.stars, "stars after step {step}: {command:?}");
        }
        // The match went through every kind of event that moves a unit or a star.
        let kinds = [
            Event::UnitCreated {
                tile: TileId(0),
                kind: cl_model::UnitKind::Pawn,
            },
            Event::UnitUpgraded {
                tile: TileId(0),
                kind: cl_model::UnitKind::Pawn,
            },
            Event::UnitMoved {
                from: TileId(0),
                to: TileId(0),
            },
            Event::TurnStarted {
                faction: Faction::Red,
                turn: 0,
            },
            Event::TreasuryChanged {
                capital: TileId(0),
                gold: 0,
                wheat: 0,
            },
            Event::OwnerChanged {
                tile: TileId(0),
                from: None,
                to: None,
            },
        ];
        for k in &kinds {
            assert!(seen.contains(&std::mem::discriminant(k)), "no {k:?}");
        }
    }

    /// A coastal land tile and every tile within two steps of it. Random tiles of the whole world
    /// rarely touch, so most of the property test's edits land here, where a village's bare earth,
    /// a moved coastline and a re-cut zone all overlap.
    fn neighbourhood(w: &World) -> Vec<TileId> {
        let coast = w
            .snapshot
            .ids()
            .find(|&id| {
                w.snapshot.tile(id).terrain.is_land()
                    && w.sphere.tiles[id.index()]
                        .neighbors
                        .iter()
                        .any(|&j| !w.snapshot.tile(j).terrain.is_land())
            })
            .expect("the test world has a coast");
        let mut pool = vec![coast];
        let mut ring = vec![coast];
        for _ in 0..2 {
            let mut next = Vec::new();
            for &id in &ring {
                for &j in &w.sphere.tiles[id.index()].neighbors {
                    if !pool.contains(&j) {
                        pool.push(j);
                        next.push(j);
                    }
                }
            }
            ring = next;
        }
        pool
    }

    #[test]
    fn levels_and_covers_beside_each_other_match_a_full_rebuild() {
        let mut w = generated();
        let pool = neighbourhood(&w);
        let centre = pool[0];
        let neighbours = w.sphere.tiles[centre.index()].neighbors.clone();
        // A village beside the coast, then each neighbour sunk and raised around it, one at a
        // time and then together with the village razed in the same batch.
        check(
            &mut w,
            |s, d| {
                s.tile_mut(centre).cover = Cover::Town;
                d.cover_changed(centre);
            },
            &format!("town on {centre}"),
        );
        for &n in &neighbours {
            check(&mut w, |s, d| toggle_level(s, d, n), &format!("toggle {n}"));
            check(
                &mut w,
                |s, d| toggle_level(s, d, n),
                &format!("toggle {n} back"),
            );
        }
        check(
            &mut w,
            |s, d| {
                for &n in &neighbours {
                    toggle_level(s, d, n);
                }
                s.tile_mut(centre).cover = Cover::None;
                d.cover_changed(centre);
            },
            "every neighbour toggled and the town razed in one batch",
        );
    }

    /// One edit of the debug panel's click modes. Even indices pick from the
    /// [`neighbourhood`], odd ones from the whole world.
    #[derive(Debug, Clone, Copy)]
    enum Edit {
        Level(usize),
        Cover(usize, Cover),
        Owner(usize),
    }

    fn edit() -> impl Strategy<Value = Edit> {
        let cover = prop_oneof![
            Just(Cover::None),
            Just(Cover::Field),
            Just(Cover::Forest),
            Just(Cover::Town),
            Just(Cover::Capital),
        ];
        prop_oneof![
            any::<usize>().prop_map(Edit::Level),
            (any::<usize>(), cover).prop_map(|(i, c)| Edit::Cover(i, c)),
            any::<usize>().prop_map(Edit::Owner),
        ]
    }

    /// Applies an edit as the prototype's tools do: covers and owners only on land.
    fn apply_edit(s: &mut WorldSnapshot, d: &mut Dirty, pool: &[TileId], e: Edit) {
        let count = s.tiles.len();
        let pick = |i: usize| {
            if i.is_multiple_of(2) {
                pool[(i / 2) % pool.len()]
            } else {
                TileId(((i / 2) % count) as u32)
            }
        };
        match e {
            Edit::Level(i) => {
                let t = pick(i);
                toggle_level(s, d, t);
            }
            Edit::Cover(i, cover) => {
                let t = pick(i);
                if s.tile(t).terrain.is_land() {
                    s.tile_mut(t).cover = cover;
                    d.cover_changed(t);
                }
            }
            Edit::Owner(i) => {
                let t = pick(i);
                if s.tile(t).terrain.is_land() {
                    let tile = s.tile_mut(t);
                    tile.owner = match tile.owner {
                        None => Some(Faction::Red),
                        Some(_) => None,
                    };
                    d.owner_changed(t);
                }
            }
        }
    }

    proptest! {
        // Each case builds two worlds per batch; a handful of cases covers the interactions.
        #![proptest_config(ProptestConfig::with_cases(12))]

        #[test]
        fn incremental_updates_equal_a_full_rebuild(
            batches in prop::collection::vec(prop::collection::vec(edit(), 1..5), 1..4)
        ) {
            let mut w = generated();
            let pool = neighbourhood(&w);
            for batch in &batches {
                let mut s = w.snapshot.clone();
                let mut d = Dirty::default();
                for &e in batch {
                    apply_edit(&mut s, &mut d, &pool, e);
                }
                w.update(s.clone(), &d);
                assert_same(&w, &World::build(w.sphere.clone(), s), &format!("{batch:?}"));
            }
        }
    }
}
