//! The debug panel's edits (hex-planet.html 2619–2700): what a tap does in each click mode, and the
//! two clears.
//!
//! Each edit only changes a [`WorldSnapshot`]. The caller takes [`crate::Dirty::between`] the old
//! and the new snapshot and hands both to [`crate::Planet::update`], which runs exactly the rebuild
//! routines the prototype's `toggleTerritory`, `toggleCover`, `toggleTerrain`, `clearTerritory` and
//! `clearCover` run.

use cl_model::{Cover, Faction, Terrain, TileId, WorldSnapshot};
use cl_ui::ClickMode;

/// The faction a debug claim goes to: the prototype's single owner, `0`.
pub const CLAIMANT: Faction = Faction::Red;

/// `true` for the tiles the debug edits may touch. A capital is the seat of a match's territory and
/// is placed only by a level or a session; the prototype has no such cover, so its tools leave it
/// alone rather than leave a seat without an owner.
fn editable(snapshot: &WorldSnapshot, tile: TileId) -> bool {
    snapshot
        .tiles
        .get(tile.index())
        .is_some_and(|t| t.cover != Cover::Capital)
}

/// One tap in `mode` on `tile`: the prototype's `endPointer` dispatch. Taps outside the world, on a
/// capital, or that the mode refuses (a claim or a cover on sea) change nothing.
pub fn tap(snapshot: &mut WorldSnapshot, tile: TileId, mode: ClickMode) {
    if !editable(snapshot, tile) {
        return;
    }
    let t = snapshot.tile_mut(tile);
    match mode.cover() {
        // `toggleTerritory`: only land can be claimed.
        None if mode == ClickMode::Claim => {
            if t.terrain.is_land() {
                t.owner = match t.owner {
                    None => Some(CLAIMANT),
                    Some(_) => None,
                };
            }
        }
        // `toggleTerrain`: sinking releases claim and cover, and nothing stands in the sea.
        None => {
            if t.terrain.is_land() {
                t.terrain = Terrain::Sea;
                t.owner = None;
                t.cover = Cover::None;
                t.unit = None;
                t.can_build = false;
            } else {
                t.terrain = Terrain::Land;
            }
        }
        // `toggleCover`: nothing grows on water; laying the cover a tile already has lifts it.
        Some(kind) => {
            if t.terrain.is_land() {
                t.cover = if t.cover == kind { Cover::None } else { kind };
            }
        }
    }
}

/// `clearTerritory`: every claim released, capitals aside.
pub fn clear_territory(snapshot: &mut WorldSnapshot) {
    for t in &mut snapshot.tiles {
        if t.cover != Cover::Capital {
            t.owner = None;
        }
    }
}

/// `clearCover`: every cover lifted, capitals aside.
pub fn clear_cover(snapshot: &mut WorldSnapshot) {
    for t in &mut snapshot.tiles {
        if t.cover != Cover::Capital {
            t.cover = Cover::None;
        }
    }
}

#[cfg(test)]
#[allow(clippy::pedantic)]
mod tests {
    use super::*;
    use crate::{Dirty, World};

    const N: u8 = 4;
    const SEED: u32 = 31676;

    fn world() -> World {
        World::generate(N, SEED)
    }

    fn first(s: &WorldSnapshot, land: bool) -> TileId {
        s.ids()
            .find(|&i| s.tile(i).terrain.is_land() == land && s.tile(i).cover == Cover::None)
            .expect("such a tile")
    }

    /// Applies `edit` to the world the way the app does, and checks the result against a world
    /// built from scratch from the same snapshot.
    fn apply(w: &mut World, edit: impl FnOnce(&mut WorldSnapshot)) {
        let mut next = w.snapshot.clone();
        edit(&mut next);
        let dirty = Dirty::between(&w.snapshot, &next);
        w.update(next.clone(), &dirty);
        assert_eq!(*w, World::build(w.sphere.clone(), next));
    }

    #[test]
    fn claim_toggles_land() {
        let mut w = world();
        let t = first(&w.snapshot, true);
        apply(&mut w, |s| tap(s, t, ClickMode::Claim));
        assert_eq!(w.snapshot.tile(t).owner, Some(CLAIMANT));
        assert_eq!(w.readout().territory, 1);
        apply(&mut w, |s| tap(s, t, ClickMode::Claim));
        assert_eq!(w.snapshot.tile(t).owner, None);
    }

    #[test]
    fn sea_cannot_be_claimed_or_covered() {
        let w = world();
        let sea = first(&w.snapshot, false);
        for mode in [
            ClickMode::Claim,
            ClickMode::Fields,
            ClickMode::Forest,
            ClickMode::Houses,
        ] {
            let mut s = w.snapshot.clone();
            tap(&mut s, sea, mode);
            assert_eq!(s, w.snapshot, "{mode:?} on sea");
        }
    }

    #[test]
    fn cover_toggles_and_a_different_kind_replaces_it() {
        let mut w = world();
        let t = first(&w.snapshot, true);
        apply(&mut w, |s| tap(s, t, ClickMode::Forest));
        assert_eq!(w.snapshot.tile(t).cover, Cover::Forest);
        apply(&mut w, |s| tap(s, t, ClickMode::Houses));
        assert_eq!(w.snapshot.tile(t).cover, Cover::Town);
        assert!(w.readout().town.is_some());
        apply(&mut w, |s| tap(s, t, ClickMode::Houses));
        assert_eq!(w.snapshot.tile(t).cover, Cover::None);
    }

    #[test]
    fn sinking_releases_claim_and_cover_and_raising_gives_bare_land() {
        let mut w = world();
        let t = first(&w.snapshot, true);
        apply(&mut w, |s| tap(s, t, ClickMode::Claim));
        apply(&mut w, |s| tap(s, t, ClickMode::Fields));
        let other = w
            .snapshot
            .ids()
            .find(|&i| i != t && w.snapshot.tile(i).terrain.is_land())
            .unwrap();
        apply(&mut w, |s| tap(s, other, ClickMode::Claim));
        apply(&mut w, |s| tap(s, t, ClickMode::Sculpt));
        let s = w.snapshot.tile(t);
        assert_eq!(
            (s.terrain, s.owner, s.cover),
            (Terrain::Sea, None, Cover::None)
        );
        assert_eq!(w.snapshot.tile(other).owner, Some(CLAIMANT));
        apply(&mut w, |s| tap(s, t, ClickMode::Sculpt));
        let s = w.snapshot.tile(t);
        assert_eq!(
            (s.terrain, s.owner, s.cover),
            (Terrain::Land, None, Cover::None)
        );
        assert!(w.snapshot.validate().is_ok());
    }

    #[test]
    fn clearing_resets_territory_and_cover() {
        let mut w = world();
        let t = first(&w.snapshot, true);
        apply(&mut w, |s| tap(s, t, ClickMode::Claim));
        apply(&mut w, |s| tap(s, t, ClickMode::Houses));
        apply(&mut w, clear_territory);
        assert_eq!(w.readout().territory, 0);
        apply(&mut w, clear_cover);
        assert!(w.snapshot.tiles.iter().all(|t| t.cover == Cover::None));
        let r = w.readout();
        assert_eq!((r.fields, r.wood, r.town), (None, None, None));
    }

    #[test]
    fn capitals_are_left_alone() {
        let mut s = world().snapshot;
        let t = first(&s, true);
        let tile = s.tile_mut(t);
        tile.cover = Cover::Capital;
        tile.owner = Some(Faction::Blue);
        let before = s.clone();
        for mode in ClickMode::ALL {
            tap(&mut s, t, mode);
        }
        clear_territory(&mut s);
        clear_cover(&mut s);
        assert_eq!(s.tile(t), before.tile(t));
        assert!(s.validate().is_ok());
    }

    #[test]
    fn edits_around_a_capital_keep_its_castle_up_to_date() {
        // A capital placed by a level, then every debug tool used on its neighbours: the castle is
        // rebuilt or kept exactly as a world built from scratch would have it.
        let mut w = world();
        let t = first(&w.snapshot, true);
        apply(&mut w, |s| {
            let tile = s.tile_mut(t);
            tile.cover = Cover::Capital;
            tile.owner = Some(Faction::Blue);
        });
        let castle = w.capitals.clone().expect("the capital's castle stands");
        let ring = w.sphere.tiles[t.index()].neighbors.clone();
        for mode in [
            ClickMode::Forest,
            ClickMode::Houses,
            ClickMode::Fields,
            ClickMode::Claim,
        ] {
            apply(&mut w, |s| tap(s, ring[0], mode));
            apply(&mut w, |s| tap(s, ring[0], mode));
        }
        apply(&mut w, |s| tap(s, ring[1], ClickMode::Sculpt));
        apply(&mut w, |s| tap(s, ring[1], ClickMode::Sculpt));
        apply(&mut w, |s| clear_cover(s));
        // Nothing done beside it moved a stone of the castle.
        assert_eq!(w.capitals, Some(castle));
    }

    #[test]
    fn out_of_range_taps_are_ignored() {
        let w = world();
        let mut s = w.snapshot.clone();
        tap(&mut s, TileId(10_000), ClickMode::Claim);
        assert_eq!(s, w.snapshot);
        assert_eq!(w.tile_line(TileId(10_000)), None);
    }

    #[test]
    fn readout_and_tile_line_describe_the_world() {
        let w = world();
        let r = w.readout();
        assert_eq!(r.tiles, 162);
        assert_eq!(r.pentagons, 12);
        assert_eq!(r.around, cl_hexsphere::tiles_around(&w.sphere));
        assert_eq!(
            r.land,
            w.snapshot
                .tiles
                .iter()
                .filter(|t| t.terrain.is_land())
                .count()
        );
        let p = w.sphere.pentagons()[0];
        assert!(w.tile_line(p).unwrap().pentagon);
        let t = first(&w.snapshot, true);
        let line = w.tile_line(t).unwrap();
        assert!(line.land && !line.claimed && line.cover == Cover::None);
    }

    #[test]
    fn the_hover_ring_closes_on_its_first_corner() {
        let w = world();
        for t in [w.sphere.pentagons()[0], first(&w.snapshot, true)] {
            let ring = w.ring(t).unwrap();
            let sides = w.sphere.tile(t).corners.len();
            assert_eq!(ring.positions.len(), (sides + 1) * 3, "#{}", t.0);
            assert_eq!(ring.positions[..3], ring.positions[sides * 3..]);
        }
        assert_eq!(w.ring(TileId(10_000)), None);
    }

    #[test]
    fn a_ray_down_onto_a_tile_picks_it() {
        let w = world();
        for i in 0..w.snapshot.tiles.len() as u32 {
            // Through the middle of the tile's first fan triangle, from well outside the planet.
            let v = w.terrain.vertex_start[i as usize] * 3;
            let p = &w.terrain.mesh.positions[v..v + 9];
            let mid =
                glam::Vec3::new(p[0] + p[3] + p[6], p[1] + p[4] + p[7], p[2] + p[5] + p[8]) / 3.0;
            let dir = mid.normalize();
            assert_eq!(w.pick(dir * 5.0, -dir), Some(TileId(i)), "#{i}");
        }
        assert_eq!(
            w.pick(glam::Vec3::new(0.0, 3.0, 5.0), glam::Vec3::NEG_Z),
            None
        );
    }
}
