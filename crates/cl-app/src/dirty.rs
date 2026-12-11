//! What a batch of changes dirtied, and which of the prototype's rebuild routines that runs.
//!
//! The prototype never rebuilds the world wholesale after an edit. Each edit runs a fixed set of
//! routines (hex-planet.html 2617–2700): `toggleTerritory` tints the tile and rebuilds the outline,
//! `toggleCover` repaints the tile's cell, reparcels every cover zone and rebuilds the outline,
//! `toggleTerrain` recomputes the frames, refreshes the coast around the tile, rebuilds the terrain
//! mesh, re-tints the territory, reparcels the cover and rebuilds the outline. [`Dirty`] collects
//! the tiles a batch of [`Event`]s touched and [`Dirty::plan`] turns them into exactly that list.
//!
//! Units and the availability stars are the game's, not the prototype's. They follow the same
//! plan: a unit event, or any change of level, cover or owner (a unit stands on its tile's cover
//! top), rebuilds the unit mesh and places the stars again; a new turn or a treasury change can
//! only move the availability flags, so it places the stars again and leaves the units alone.

use std::collections::BTreeSet;

use cl_model::{TileId, WorldSnapshot};
use cl_rules::Event;

/// One of the prototype's rebuild routines. [`Dirty::plan`] lists them in the order
/// `toggleTerrain` and `toggleCover` run them, which is also an order where each reads only what
/// the ones before it already brought up to date.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Build {
    /// `computeTileFrames`: a level moved, so the radii and wall heights follow.
    Frames,
    /// `ground.refresh(t)`: the coastline moved at `t`, so every cell within the sea shelf's fade
    /// of it is repainted from recomputed coast fields.
    Refresh(TileId),
    /// `ground.repaint(tiles)`: the cells of these tiles and one ring around them, because a
    /// village's bare earth spills across its border.
    Repaint(Vec<TileId>),
    /// `buildMesh`: ground fans, cliff walls, surf and edges.
    Terrain,
    /// `paintTile` on each of these tiles: the territory's warm shift on the ground vertex colours.
    Tint(Vec<TileId>),
    /// `refreshCover`: farmland, woods and villages. A parcel belongs to a zone, not a tile, so one
    /// tile's change re-cuts the whole zone and the builders run over the whole world.
    Cover,
    /// `rebuildBorder`: the territory outline, which also rides at the height of the cover below.
    Border,
    /// `build_units`: every unit figure, standing on its tile's cover top.
    Units,
    /// `StarPlaces::place`: which tiles show an availability star (R-UI-01, R-UI-02), and how high.
    /// Last, because a capital's star clears its castle's own pole top.
    Stars,
}

/// Tiles whose level, cover or owner changed since the scene was last brought up to date, and
/// whether the units or the availability stars did.
///
/// Sets, not lists: a tile that changed twice in a batch is rebuilt once, and iteration is in tile
/// order, so the plan does not depend on the order the events arrived in.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Dirty {
    levels: BTreeSet<TileId>,
    covers: BTreeSet<TileId>,
    owners: BTreeSet<TileId>,
    /// A unit appeared, changed rank, moved or died, or the ground under one may have moved.
    units: bool,
    /// Which units can act or which capitals can build may have changed.
    stars: bool,
}

impl Dirty {
    /// The tiles a batch of events touched.
    pub fn from_events<'a>(events: impl IntoIterator<Item = &'a Event>) -> Self {
        let mut dirty = Self::default();
        for event in events {
            dirty.record(event);
        }
        dirty
    }

    /// Every tile whose level, cover or owner differs between `old` and `new`, and whether any unit
    /// or availability flag does. For changes that arrive without events: an undo or a replay
    /// restores a state rather than stepping to it.
    ///
    /// # Panics
    /// If the snapshots are of different worlds (frequency or seed): that is a new world, not an
    /// update of this one.
    pub fn between(old: &WorldSnapshot, new: &WorldSnapshot) -> Self {
        assert!(
            old.frequency == new.frequency && old.seed == new.seed,
            "an update keeps the world: n={} seed={} became n={} seed={}",
            old.frequency,
            old.seed,
            new.frequency,
            new.seed
        );
        let mut dirty = Self::default();
        for (id, (a, b)) in new.ids().zip(old.tiles.iter().zip(&new.tiles)) {
            if a.terrain != b.terrain {
                dirty.level_changed(id);
            }
            if a.cover != b.cover {
                dirty.cover_changed(id);
            }
            if a.owner != b.owner {
                dirty.owner_changed(id);
            }
            if a.unit.map(|u| (u.kind, u.owner)) != b.unit.map(|u| (u.kind, u.owner)) {
                dirty.unit_changed();
            }
            if a.unit.map(|u| u.can_act) != b.unit.map(|u| u.can_act) || a.can_build != b.can_build
            {
                dirty.availability_changed();
            }
        }
        dirty
    }

    /// Adds what one event touched.
    pub fn record(&mut self, event: &Event) {
        match *event {
            Event::OwnerChanged { tile, .. } => self.owner_changed(tile),
            Event::CoverChanged { tile, .. } => self.cover_changed(tile),
            // The rules also report both covers as `CoverChanged`; recording them here as well
            // costs nothing, because the sets absorb the repeat.
            Event::CapitalMoved { from, to } => {
                if let Some(from) = from {
                    self.cover_changed(from);
                }
                self.cover_changed(to);
            }
            Event::UnitCreated { .. }
            | Event::UnitUpgraded { .. }
            | Event::UnitMoved { .. }
            | Event::UnitDied { .. } => self.unit_changed(),
            // A new turn hands the units' actions to the next faction and its capitals' purses; a
            // treasury change can make a capital able or unable to afford something. A star can
            // also change on a tile no event names (a purchase spends gold another upgrade needed,
            // a move frees a neighbour's way), so `World::update` also places the stars again
            // whenever the snapshot's `can_act` / `can_build` differ, whatever this records.
            Event::TurnStarted { .. } | Event::TreasuryChanged { .. } => {
                self.availability_changed();
            }
            // Hungry towns and victory are the HUD's alone.
            Event::TownUnfed { .. } | Event::Victory { .. } => {}
        }
    }

    /// A tile rose to land or sank to sea. No rule changes a level, so this has no event: the
    /// sculpting tool calls it directly. Units and stars stand on the tile's level, so they follow
    /// it.
    pub fn level_changed(&mut self, tile: TileId) {
        self.levels.insert(tile);
        self.unit_changed();
    }

    /// A tile's cover changed. A unit stands on its cover's top and a capital's star over its
    /// castle, so units and stars follow.
    pub fn cover_changed(&mut self, tile: TileId) {
        self.covers.insert(tile);
        self.unit_changed();
    }

    /// A tile's owner changed. A capture moves units and changes which capitals can build, so
    /// units and stars follow.
    pub fn owner_changed(&mut self, tile: TileId) {
        self.owners.insert(tile);
        self.unit_changed();
    }

    /// A unit appeared, changed rank, moved or died. Its star goes with it, so the stars follow.
    pub fn unit_changed(&mut self) {
        self.units = true;
        self.availability_changed();
    }

    /// Which units can act or which capitals can build may have changed: the stars are placed
    /// again, and nothing else is rebuilt.
    pub fn availability_changed(&mut self) {
        self.stars = true;
    }

    /// `true` when nothing has to be rebuilt.
    pub fn is_clean(&self) -> bool {
        self.levels.is_empty()
            && self.covers.is_empty()
            && self.owners.is_empty()
            && !self.units
            && !self.stars
    }

    /// The routines the prototype would run for these changes, once each, in its order. `snapshot`
    /// is the world after the changes: a rebuilt terrain mesh comes back untinted, so every tile
    /// owned in it is tinted again, as `toggleTerrain` does.
    pub fn plan(&self, snapshot: &WorldSnapshot) -> Vec<Build> {
        let mut plan = Vec::new();
        let terrain = !self.levels.is_empty();
        if terrain {
            plan.push(Build::Frames);
            plan.extend(self.levels.iter().copied().map(Build::Refresh));
        }
        if !self.covers.is_empty() {
            plan.push(Build::Repaint(self.covers.iter().copied().collect()));
        }
        if terrain {
            plan.push(Build::Terrain);
        }
        let tint: Vec<TileId> = if terrain {
            snapshot
                .ids()
                .filter(|&id| snapshot.tile(id).owner.is_some())
                .collect()
        } else {
            self.owners.iter().copied().collect()
        };
        if !tint.is_empty() {
            plan.push(Build::Tint(tint));
        }
        if terrain || !self.covers.is_empty() {
            plan.push(Build::Cover);
        }
        if terrain || !self.covers.is_empty() || !self.owners.is_empty() {
            plan.push(Build::Border);
        }
        if self.units {
            plan.push(Build::Units);
        }
        if self.stars {
            plan.push(Build::Stars);
        }
        plan
    }
}

#[cfg(test)]
#[allow(clippy::pedantic)]
mod tests {
    use cl_model::{Cover, Faction, Terrain, TileState, UnitKind, UnitView};
    use cl_rules::DeathCause;

    use super::*;

    const T: TileId = TileId(3);
    const U: TileId = TileId(7);

    /// Eight tiles of land, unowned unless stated.
    fn snapshot(owned: &[TileId]) -> WorldSnapshot {
        let mut s = WorldSnapshot {
            frequency: 2,
            seed: 1,
            tiles: vec![TileState::land(); 8],
        };
        for &id in owned {
            s.tile_mut(id).owner = Some(Faction::Red);
        }
        s
    }

    fn plan_of(event: Event) -> Vec<Build> {
        Dirty::from_events(&[event]).plan(&snapshot(&[]))
    }

    #[test]
    fn owner_changed_tints_the_tile_and_rebuilds_the_border_units_and_stars() {
        let e = Event::OwnerChanged {
            tile: T,
            from: None,
            to: Some(Faction::Red),
        };
        assert_eq!(
            plan_of(e),
            vec![
                Build::Tint(vec![T]),
                Build::Border,
                Build::Units,
                Build::Stars
            ],
            "{e:?}"
        );
    }

    #[test]
    fn cover_changed_repaints_the_tile_refreshes_cover_and_rebuilds_the_border_units_and_stars() {
        let e = Event::CoverChanged {
            tile: T,
            from: Cover::None,
            to: Cover::Town,
        };
        assert_eq!(
            plan_of(e),
            vec![
                Build::Repaint(vec![T]),
                Build::Cover,
                Build::Border,
                Build::Units,
                Build::Stars
            ],
            "{e:?}"
        );
    }

    #[test]
    fn capital_moved_dirties_both_covers() {
        let e = Event::CapitalMoved {
            from: Some(U),
            to: T,
        };
        assert_eq!(
            plan_of(e),
            vec![
                Build::Repaint(vec![T, U]),
                Build::Cover,
                Build::Border,
                Build::Units,
                Build::Stars
            ],
            "{e:?}"
        );
        let founded = Event::CapitalMoved { from: None, to: T };
        assert_eq!(
            plan_of(founded),
            vec![
                Build::Repaint(vec![T]),
                Build::Cover,
                Build::Border,
                Build::Units,
                Build::Stars
            ],
            "{founded:?}"
        );
    }

    #[test]
    fn unit_events_rebuild_the_units_and_place_the_stars_again() {
        let events = [
            Event::UnitCreated {
                tile: T,
                kind: UnitKind::Pawn,
            },
            Event::UnitUpgraded {
                tile: T,
                kind: UnitKind::Warrior,
            },
            Event::UnitMoved { from: T, to: U },
            Event::UnitDied {
                tile: T,
                kind: UnitKind::Knight,
                cause: DeathCause::Starved,
            },
        ];
        for e in events {
            let dirty = Dirty::from_events(&[e]);
            assert!(!dirty.is_clean(), "{e:?}");
            assert_eq!(plan_of(e), vec![Build::Units, Build::Stars], "{e:?}");
        }
    }

    #[test]
    fn a_new_turn_or_a_treasury_change_places_only_the_stars_again() {
        let events = [
            Event::TurnStarted {
                faction: Faction::Red,
                turn: 1,
            },
            Event::TreasuryChanged {
                capital: T,
                gold: 3,
                wheat: -1,
            },
        ];
        for e in events {
            let dirty = Dirty::from_events(&[e]);
            assert!(!dirty.is_clean(), "{e:?}");
            assert_eq!(plan_of(e), vec![Build::Stars], "{e:?}");
        }
    }

    #[test]
    fn hungry_towns_and_victory_dirty_nothing() {
        let quiet = [
            Event::TownUnfed { tile: T },
            Event::Victory {
                faction: Faction::Yellow,
            },
        ];
        for e in quiet {
            let dirty = Dirty::from_events(&[e]);
            assert!(dirty.is_clean(), "{e:?}");
            assert_eq!(dirty.plan(&snapshot(&[])), vec![], "{e:?}");
        }
    }

    #[test]
    fn a_level_change_runs_every_terrain_routine_and_retints_the_whole_territory() {
        let mut dirty = Dirty::default();
        dirty.level_changed(T);
        assert_eq!(
            dirty.plan(&snapshot(&[TileId(0), U])),
            vec![
                Build::Frames,
                Build::Refresh(T),
                Build::Terrain,
                Build::Tint(vec![TileId(0), U]),
                Build::Cover,
                Build::Border,
                Build::Units,
                Build::Stars,
            ]
        );
        // Nothing owned: no tint, the rest unchanged.
        assert_eq!(
            dirty.plan(&snapshot(&[])),
            vec![
                Build::Frames,
                Build::Refresh(T),
                Build::Terrain,
                Build::Cover,
                Build::Border,
                Build::Units,
                Build::Stars,
            ]
        );
    }

    #[test]
    fn a_batch_runs_each_routine_once_in_the_prototypes_order() {
        let events = [
            Event::CoverChanged {
                tile: U,
                from: Cover::None,
                to: Cover::Field,
            },
            Event::OwnerChanged {
                tile: U,
                from: None,
                to: Some(Faction::Red),
            },
            Event::CoverChanged {
                tile: T,
                from: Cover::Forest,
                to: Cover::None,
            },
            Event::OwnerChanged {
                tile: T,
                from: None,
                to: Some(Faction::Red),
            },
            Event::CoverChanged {
                tile: U,
                from: Cover::Field,
                to: Cover::Town,
            },
        ];
        let dirty = Dirty::from_events(&events);
        assert_eq!(
            dirty.plan(&snapshot(&[T, U])),
            vec![
                Build::Repaint(vec![T, U]),
                Build::Tint(vec![T, U]),
                Build::Cover,
                Build::Border,
                Build::Units,
                Build::Stars,
            ]
        );
        // The arrival order does not matter.
        let mut reversed = events;
        reversed.reverse();
        assert_eq!(Dirty::from_events(&reversed), dirty);
    }

    #[test]
    fn levels_tint_through_the_new_snapshot_not_the_owner_events() {
        // A tile that sank lost its owner: it is in the owner set but not tinted, because the
        // rebuilt mesh already shows it unowned.
        let mut dirty = Dirty::default();
        dirty.level_changed(T);
        dirty.owner_changed(T);
        dirty.cover_changed(T);
        assert_eq!(
            dirty.plan(&snapshot(&[U])),
            vec![
                Build::Frames,
                Build::Refresh(T),
                Build::Repaint(vec![T]),
                Build::Terrain,
                Build::Tint(vec![U]),
                Build::Cover,
                Build::Border,
                Build::Units,
                Build::Stars,
            ]
        );
    }

    #[test]
    fn between_finds_every_kind_of_change() {
        let old = snapshot(&[]);
        let mut new = old.clone();
        new.tile_mut(TileId(1)).terrain = Terrain::Sea;
        new.tile_mut(T).cover = Cover::Forest;
        new.tile_mut(U).owner = Some(Faction::Red);

        let mut expected = Dirty::default();
        expected.level_changed(TileId(1));
        expected.cover_changed(T);
        expected.owner_changed(U);
        assert_eq!(Dirty::between(&old, &new), expected);
        assert!(Dirty::between(&old, &old).is_clean());
    }

    #[test]
    fn between_tells_a_unit_change_from_an_availability_change() {
        let pawn = |can_act| {
            Some(UnitView {
                kind: UnitKind::Pawn,
                owner: Faction::Red,
                can_act,
            })
        };
        let mut old = snapshot(&[]);
        old.tile_mut(T).unit = pawn(true);
        let only_stars = vec![Build::Stars];
        let units_and_stars = vec![Build::Units, Build::Stars];
        let plan = |edit: &dyn Fn(&mut WorldSnapshot)| {
            let mut new = old.clone();
            edit(&mut new);
            Dirty::between(&old, &new).plan(&new)
        };
        // The availability flags only move the stars.
        assert_eq!(plan(&|s| s.tile_mut(T).unit = pawn(false)), only_stars);
        assert_eq!(
            plan(&|s| {
                let t = s.tile_mut(U);
                t.cover = Cover::Capital;
                t.can_build = true;
            })
            .last(),
            Some(&Build::Stars)
        );
        assert_eq!(
            plan(&|s| s.tile_mut(U).can_build = true),
            only_stars,
            "the flag alone"
        );
        // A unit that came, went, moved, changed rank or changed hands rebuilds the units too.
        assert_eq!(plan(&|s| s.tile_mut(T).unit = None), units_and_stars);
        assert_eq!(plan(&|s| s.tile_mut(U).unit = pawn(false)), units_and_stars);
        assert_eq!(
            plan(&|s| s.tile_mut(T).unit.as_mut().unwrap().kind = UnitKind::Knight),
            units_and_stars
        );
        assert_eq!(
            plan(&|s| s.tile_mut(T).unit.as_mut().unwrap().owner = Faction::Blue),
            units_and_stars
        );
    }

    #[test]
    #[should_panic(expected = "an update keeps the world")]
    fn between_refuses_a_different_world() {
        let old = snapshot(&[]);
        let mut new = old.clone();
        new.seed = 2;
        let _ = Dirty::between(&old, &new);
    }
}
