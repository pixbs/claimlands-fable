//! The game state: tiles, treasuries, settings, statistics.

use std::collections::BTreeMap;
use std::ops::ControlFlow;

use cl_model::{
    Board, Cover, Faction, Terrain, TileId, TileState, UnitKind, UnitView, WorldSnapshot,
};
use cl_noise::Mulberry32;
use serde::{Deserialize, Serialize};

/// A unit standing on a tile.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Unit {
    /// Class.
    pub kind: UnitKind,
    /// Faction that owns it.
    pub owner: Faction,
    /// Turn number it was created on (R-UNIT-03 starves the oldest first).
    pub born: u32,
    /// `true` once it has moved or upgraded this turn.
    pub acted: bool,
}

/// One tile of the game.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Tile {
    /// Land or sea.
    pub terrain: Terrain,
    /// What stands on the tile.
    pub cover: Cover,
    /// Faction whose territory includes the tile.
    pub owner: Option<Faction>,
    /// Unit on the tile.
    pub unit: Option<Unit>,
    /// Turn number the capital on this tile was founded on, if it is a capital (R-CAP-04 ties).
    pub capital_born: Option<u32>,
}

impl Tile {
    /// `true` when land with no unit.
    pub fn is_free_land(&self) -> bool {
        self.terrain.is_land() && self.unit.is_none()
    }
}

/// Gold and wheat of one territory, kept on its capital tile.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct Treasury {
    /// Gold.
    pub gold: i64,
    /// Wheat.
    pub wheat: i64,
}

/// How a match is won, beyond eliminating every rival capital (R-VIC-01).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum VictoryRule {
    /// R-VIC-02: own at least `percent` of the land for `turns` consecutive own turns.
    Majority {
        /// Land share in percent.
        percent: u8,
        /// Consecutive turns the share must hold.
        turns: u8,
    },
}

/// Match settings that rules read.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Settings {
    /// Factions in play, in turn order.
    pub factions: Vec<Faction>,
    /// R-FOR-03: chance in percent that a forest tile seeds an adjacent empty tile each full round;
    /// 100 and above always seed.
    pub forest_percent: u8,
    /// Victory rule.
    pub victory: VictoryRule,
    /// Starting treasury of every capital.
    pub starting_treasury: Treasury,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            factions: vec![Faction::Red, Faction::Yellow],
            forest_percent: 10,
            victory: VictoryRule::Majority {
                percent: 60,
                turns: 3,
            },
            starting_treasury: Treasury { gold: 5, wheat: 5 },
        }
    }
}

/// Running totals shown on the victory screen (R-STAT-01).
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct Stats {
    /// Completed full rounds; the round a match is won in counts only when the winning
    /// `EndTurn` is the last of it.
    pub turns: u32,
    /// Units killed by each faction.
    pub killed: BTreeMap<Faction, u32>,
    /// Units each faction lost, to combat or starvation.
    pub lost: BTreeMap<Faction, u32>,
    /// Gold each faction has earned over the match.
    pub all_time_gold: BTreeMap<Faction, i64>,
}

/// A connected group of same-owner tiles with its capital and treasury (R-CAP-*).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Territory {
    /// Owner.
    pub owner: Faction,
    /// Capital tile, if the group currently has one.
    pub capital: Option<TileId>,
    /// Member tiles in ascending id order.
    pub tiles: Vec<TileId>,
}

impl Territory {
    /// Tiles carrying `cover`.
    pub fn count_cover(&self, state: &GameState, cover: Cover) -> usize {
        self.tiles
            .iter()
            .filter(|t| state.tile(**t).cover == cover)
            .count()
    }

    /// Units of the owner standing in the territory, filtered by kind.
    pub fn count_units(&self, state: &GameState, keep: impl Fn(UnitKind) -> bool) -> usize {
        self.tiles
            .iter()
            .filter(|t| state.tile(**t).unit.is_some_and(|u| keep(u.kind)))
            .count()
    }
}

/// The complete state of a match. Change it only through [`crate::apply`].
#[derive(Debug, Clone, PartialEq)]
pub struct GameState {
    /// Full rounds completed; starts at 0.
    pub turn: u32,
    /// Faction whose turn it is.
    pub current: Faction,
    /// Tiles indexed by id.
    pub tiles: Vec<Tile>,
    /// Treasury per capital tile.
    pub treasuries: BTreeMap<TileId, Treasury>,
    /// Match settings.
    pub settings: Settings,
    /// Running totals.
    pub stats: Stats,
    /// Set by the `EndTurn` that decides the match (R-VIC-01/02); from then on `apply` refuses
    /// every command with `RuleError::GameOver` and leaves the state unchanged.
    pub winner: Option<Faction>,
    /// Gameplay randomness (forest growth, capital relocation ties).
    pub rng: Mulberry32,
    /// R-VIC-02, per faction: consecutive own turns at whose end the faction owned at least
    /// `percent` of the land and a capital. Updated only at the faction's own `EndTurn`; a faction
    /// without a running streak has no entry.
    pub majority_streak: BTreeMap<Faction, u8>,
}

impl GameState {
    /// Starts a match from a snapshot: tiles copy over, every `Capital` receives the starting
    /// treasury, and `Red` (or the first faction in play) moves first.
    pub fn new(world: &WorldSnapshot, settings: Settings, seed: u32) -> Self {
        let tiles: Vec<Tile> = world
            .tiles
            .iter()
            .map(|t| Tile {
                terrain: t.terrain,
                cover: t.cover,
                owner: t.owner,
                unit: t.unit.map(|u| Unit {
                    kind: u.kind,
                    owner: u.owner,
                    born: 0,
                    acted: false,
                }),
                capital_born: (t.cover == Cover::Capital).then_some(0),
            })
            .collect();
        let treasuries = tiles
            .iter()
            .enumerate()
            .filter(|(_, t)| t.cover == Cover::Capital)
            .map(|(i, _)| (TileId(i as u32), settings.starting_treasury))
            .collect();
        let current = settings.factions.first().copied().unwrap_or(Faction::Red);
        Self {
            turn: 0,
            current,
            tiles,
            treasuries,
            settings,
            stats: Stats::default(),
            winner: None,
            rng: Mulberry32::new(f64::from(seed)),
            majority_streak: BTreeMap::new(),
        }
    }

    /// Tile by id.
    pub fn tile(&self, id: TileId) -> &Tile {
        &self.tiles[id.index()]
    }

    /// Mutable tile by id.
    pub fn tile_mut(&mut self, id: TileId) -> &mut Tile {
        &mut self.tiles[id.index()]
    }

    /// Every tile id in order.
    pub fn ids(&self) -> impl Iterator<Item = TileId> + '_ {
        (0..self.tiles.len()).map(|i| TileId(i as u32))
    }

    /// Land tiles.
    pub fn land_count(&self) -> usize {
        self.tiles.iter().filter(|t| t.terrain.is_land()).count()
    }

    /// Land tiles owned by `faction`.
    pub fn owned_count(&self, faction: Faction) -> usize {
        self.tiles
            .iter()
            .filter(|t| t.owner == Some(faction))
            .count()
    }

    /// Factions that still own a capital, in turn order.
    pub fn living_factions(&self) -> Vec<Faction> {
        self.settings
            .factions
            .iter()
            .copied()
            .filter(|f| {
                self.tiles
                    .iter()
                    .any(|t| t.cover == Cover::Capital && t.owner == Some(*f))
            })
            .collect()
    }

    /// What the view needs; `frequency` and `seed` come from the level. The availability stars
    /// are exact: `can_act` marks a unit with a legal move or upgrade (R-UI-01) and `can_build`
    /// a capital whose territory has a legal recruit or build (R-UI-02), both from
    /// [`crate::availability`].
    pub fn snapshot(&self, board: &dyn Board, frequency: u8, seed: u32) -> WorldSnapshot {
        let available = crate::availability(self, board);
        WorldSnapshot {
            frequency,
            seed,
            tiles: self
                .ids()
                .map(|id| {
                    let t = self.tile(id);
                    TileState {
                        terrain: t.terrain,
                        cover: t.cover,
                        owner: t.owner,
                        unit: t.unit.map(|u| UnitView {
                            kind: u.kind,
                            owner: u.owner,
                            can_act: available.units.contains(&id),
                        }),
                        can_build: available.capitals.contains(&id),
                    }
                })
                .collect(),
        }
    }
}

/// Connected same-owner components over `board`, each with its capital if it has one. Tiles
/// are visited in id order and neighbours in board order, so the result is deterministic.
///
/// One pass labels every owned tile with its territory, a second lists each territory's tiles
/// by walking the ids in order, so the lists come out ascending without sorting.
pub fn territories(state: &GameState, board: &dyn Board) -> Vec<Territory> {
    let n = state.tiles.len();
    debug_assert_eq!(
        n,
        board.tile_count(),
        "state and board disagree on tile count"
    );
    let mut seen = vec![false; n];
    // Per tile id: the territory's position in `sizes`; `u32::MAX` for unowned tiles.
    let mut label = vec![u32::MAX; n];
    let mut sizes: Vec<usize> = Vec::new();
    for start in state.ids() {
        if seen[start.index()] || state.tile(start).owner.is_none() {
            continue;
        }
        let i = u32::try_from(sizes.len()).expect("territories fit a u32");
        let mut size = 0;
        flood(state, board, start, &mut seen, |id| {
            label[id.index()] = i;
            size += 1;
        });
        sizes.push(size);
    }
    let mut out: Vec<Territory> = sizes
        .iter()
        .map(|&size| Territory {
            // Overwritten below by the owner of the territory's first tile.
            owner: Faction::Red,
            capital: None,
            tiles: Vec::with_capacity(size),
        })
        .collect();
    for id in state.ids() {
        let Some(territory) = out.get_mut(label[id.index()] as usize) else {
            continue;
        };
        let tile = state.tile(id);
        if territory.tiles.is_empty() {
            territory.owner = tile.owner.expect("labelled tiles are owned");
        }
        if territory.capital.is_none() && tile.cover == Cover::Capital {
            territory.capital = Some(id);
        }
        territory.tiles.push(id);
    }
    out
}

/// Visits the territory holding `start`, an owned tile not yet marked in `seen`: marks each of
/// its tiles in `seen` and hands it to `visit`. The order is a depth-first walk in board
/// neighbour order; callers that need ascending ids sort or scan.
pub(crate) fn flood(
    state: &GameState,
    board: &dyn Board,
    start: TileId,
    seen: &mut [bool],
    mut visit: impl FnMut(TileId),
) {
    let finished = flood_until(state, board, start, seen, |id| {
        visit(id);
        ControlFlow::Continue(())
    });
    debug_assert!(finished.is_continue(), "nothing stops the walk");
}

/// [`flood`] with a `visit` that may stop the walk: `Break` once it does, leaving the rest of
/// the territory unvisited and unmarked except for tiles already queued.
pub(crate) fn flood_until(
    state: &GameState,
    board: &dyn Board,
    start: TileId,
    seen: &mut [bool],
    mut visit: impl FnMut(TileId) -> ControlFlow<()>,
) -> ControlFlow<()> {
    let owner = state.tile(start).owner;
    debug_assert!(owner.is_some(), "{start} is unowned");
    debug_assert!(!seen[start.index()], "{start} was visited before");
    let mut stack = vec![start];
    seen[start.index()] = true;
    while let Some(id) = stack.pop() {
        visit(id)?;
        for &next in board.neighbors(id) {
            if !seen[next.index()] && state.tile(next).owner == owner {
                seen[next.index()] = true;
                stack.push(next);
            }
        }
    }
    ControlFlow::Continue(())
}

/// The territory holding `start`, unless the tile is unowned or already `seen`; marks its tiles
/// as seen.
pub(crate) fn component(
    state: &GameState,
    board: &dyn Board,
    start: TileId,
    seen: &mut [bool],
) -> Option<Territory> {
    let owner = state.tile(start).owner?;
    if seen[start.index()] {
        return None;
    }
    let mut tiles = Vec::new();
    flood(state, board, start, seen, |id| tiles.push(id));
    tiles.sort_unstable();
    let capital = tiles
        .iter()
        .copied()
        .find(|t| state.tile(*t).cover == Cover::Capital);
    Some(Territory {
        owner,
        capital,
        tiles,
    })
}

/// The territory containing `id`, if the tile is owned.
pub fn territory_of(state: &GameState, board: &dyn Board, id: TileId) -> Option<Territory> {
    if id.index() >= state.tiles.len() {
        return None;
    }
    component(state, board, id, &mut vec![false; state.tiles.len()])
}
