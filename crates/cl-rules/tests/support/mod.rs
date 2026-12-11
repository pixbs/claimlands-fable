//! Random starting positions and command streams for the property tests of `cl-rules`.
//!
//! Shared by `tests/invariants.rs` and the equivalence test of `src/reference.rs`, which
//! includes this file as a module of the crate's own unit tests. Paths to the crate's items go
//! through `crate::`, so they resolve in both: to the crate itself there, and to the names the
//! integration test's root imports from `cl_rules` here.
#![allow(clippy::pedantic, dead_code)]

use std::collections::VecDeque;

use cl_model::{
    Board, Cover, Faction, GraphBoard, Terrain, TileId, TileState, UnitKind, WorldSnapshot,
};
use proptest::prelude::*;
use proptest::sample::Index;

use crate::{Command, GameState, Settings, Treasury, VictoryRule};

/// Widest and tallest board side. 6 × 6 = 36 tiles is large enough for territories to touch,
/// split and surround one another, and small enough that a game reaches every rule within a few
/// hundred commands.
pub(crate) const MAX_SIDE: u32 = 6;

/// Tiles of the largest board.
pub(crate) const MAX_TILES: usize = (MAX_SIDE * MAX_SIDE) as usize;

/// Tile ids a probe may name: a few beyond the largest board, so `NoSuchTile` is exercised.
pub(crate) const PROBE_IDS: u32 = MAX_TILES as u32 + 4;

/// Largest starting territory, in tiles.
pub(crate) const MAX_START_TILES: usize = 8;

/// A `width × height` patch of hexagons in axial coordinates; tile `q + width·r` sits at
/// `(q, r)`. With `wrap` both edges wrap round, so there is no rim, as on the sphere.
pub(crate) fn hex_patch(width: u32, height: u32, wrap: bool) -> GraphBoard {
    let mut edges = Vec::new();
    for r in 0..height {
        for q in 0..width {
            // Three of the six directions; the other three are the same edges seen from the far
            // tile.
            for (dq, dr) in [(1i64, 0i64), (0, 1), (1, -1)] {
                let (nq, nr) = (i64::from(q) + dq, i64::from(r) + dr);
                let inside =
                    (0..i64::from(width)).contains(&nq) && (0..i64::from(height)).contains(&nr);
                if inside || wrap {
                    let nq = nq.rem_euclid(i64::from(width)) as u32;
                    let nr = nr.rem_euclid(i64::from(height)) as u32;
                    edges.push((q + width * r, nq + width * nr));
                }
            }
        }
    }
    GraphBoard::from_edges((width * height) as usize, &edges)
}

/// The random choices behind one starting position; [`Setup::build`] turns them into a board
/// and a state that satisfies every invariant.
#[derive(Debug, Clone)]
pub(crate) struct Setup {
    width: u32,
    height: u32,
    /// Sides at least 3 wrap without repeating a neighbour.
    wrap: bool,
    /// Per tile: sea. Tile 0 is always land, so the first faction always finds a seed.
    sea: Vec<bool>,
    /// Per faction in play: which free land tile seeds its territory, and how many tiles the
    /// territory grows to.
    factions: Vec<(Index, usize)>,
    /// Per tile: cover selector for land that is not a capital.
    covers: Vec<u8>,
    /// Per tile: the kind of the unit standing there. On owned land it belongs to the owner; on
    /// unowned land, for about one tile in four, it is a stray of a faction in play, as a
    /// dissolved territory leaves them (R-CAP-02), so that claims from outside a territory occur.
    units: Vec<Option<UnitKind>>,
    /// Per faction: starting gold and wheat.
    treasuries: Vec<(i64, i64)>,
    /// R-VIC-02 majority: percent of the land and consecutive own turns. Varied so that both
    /// victory rules end some games, and most games run long enough to reach the other rules.
    victory: (u8, u8),
    /// R-FOR-03 chance in percent: the level default half the time, else 20–100 so that forests
    /// often grow within a game of a few rounds.
    forest_percent: u8,
    /// Match RNG seed (R-CAP-02 ties, R-FOR-03).
    seed: u32,
}

impl Setup {
    pub(crate) fn build(&self) -> (GraphBoard, GameState) {
        let board = hex_patch(self.width, self.height, self.wrap);
        let n = board.tile_count();
        let mut tiles: Vec<TileState> = (0..n)
            .map(|i| {
                if self.sea[i] && i != 0 {
                    TileState {
                        terrain: Terrain::Sea,
                        ..TileState::land()
                    }
                } else {
                    TileState::land()
                }
            })
            .collect();

        // One territory per faction, grown breadth first from its seed over unowned land, with
        // the capital on the seed.
        let mut placed = Vec::new();
        for (i, &(seed, size)) in self.factions.iter().enumerate() {
            let faction = Faction::ALL[i];
            let free: Vec<usize> = (0..n)
                .filter(|&k| tiles[k].terrain.is_land() && tiles[k].owner.is_none())
                .collect();
            if free.is_empty() {
                break;
            }
            let start = *seed.get(&free);
            tiles[start].owner = Some(faction);
            tiles[start].cover = Cover::Capital;
            let mut grown = 1;
            let mut queue = VecDeque::from([start]);
            while let Some(k) = queue.pop_front() {
                for &next in board.neighbors(TileId(k as u32)) {
                    let t = &mut tiles[next.index()];
                    if grown < size && t.terrain.is_land() && t.owner.is_none() {
                        t.owner = Some(faction);
                        grown += 1;
                        queue.push_back(next.index());
                    }
                }
            }
            placed.push(faction);
        }

        for (k, tile) in tiles.iter_mut().enumerate() {
            if !tile.terrain.is_land() || tile.cover == Cover::Capital {
                continue;
            }
            tile.cover = match self.covers[k] % 8 {
                0..=4 => Cover::None,
                5 => Cover::Forest,
                6 => Cover::Field,
                _ => Cover::Town,
            };
            let stray = (self.covers[k] / 8) as usize;
            let owner = match tile.owner {
                Some(owner) => Some(owner),
                None if stray.is_multiple_of(4) => Some(placed[stray / 4 % placed.len()]),
                None => None,
            };
            if let (Some(owner), Some(kind)) = (owner, self.units[k]) {
                tile.unit = Some(cl_model::UnitView {
                    kind,
                    owner,
                    can_act: false,
                });
            }
        }

        let world = WorldSnapshot {
            frequency: 2,
            seed: 0,
            tiles,
        };
        let (percent, turns) = self.victory;
        let settings = Settings {
            factions: placed,
            victory: VictoryRule::Majority { percent, turns },
            forest_percent: self.forest_percent,
            ..Settings::default()
        };
        let mut state = GameState::new(&world, settings, self.seed);
        for id in state.treasuries.keys().copied().collect::<Vec<_>>() {
            let owner = state.tile(id).owner.expect("capitals are owned");
            let (gold, wheat) = self.treasuries[owner.index()];
            state.treasuries.insert(id, Treasury { gold, wheat });
        }
        (board, state)
    }
}

pub(crate) fn arb_setup() -> impl Strategy<Value = Setup> {
    (3..=MAX_SIDE, 3..=MAX_SIDE, any::<bool>(), 2..=4usize).prop_flat_map(
        |(width, height, wrap, players)| {
            (
                prop::collection::vec(prop::bool::weighted(0.2), MAX_TILES),
                prop::collection::vec((any::<Index>(), 1..=MAX_START_TILES), players),
                prop::collection::vec(any::<u8>(), MAX_TILES),
                prop::collection::vec(
                    prop::option::weighted(
                        0.3,
                        prop::sample::select(vec![
                            UnitKind::Pawn,
                            UnitKind::Warrior,
                            UnitKind::Knight,
                        ]),
                    ),
                    MAX_TILES,
                ),
                prop::collection::vec((0..=20i64, 0..=20i64), 4),
                // Round percents half the time, so that a faction often owns exactly the
                // share (R-VIC-02 compares with `>=`).
                (
                    prop_oneof![prop::sample::select(vec![50u8, 60, 75, 80]), 50..=100u8,],
                    1..=4u8,
                ),
                (
                    prop_oneof![Just(Settings::default().forest_percent), 20..=100u8],
                    any::<u32>(),
                ),
            )
                .prop_map(
                    move |(
                        sea,
                        factions,
                        covers,
                        units,
                        treasuries,
                        victory,
                        (forest_percent, seed),
                    )| Setup {
                        width,
                        height,
                        wrap,
                        sea,
                        factions,
                        covers,
                        units,
                        treasuries,
                        victory,
                        forest_percent,
                        seed,
                    },
                )
        },
    )
}

/// One move of the driver.
#[derive(Debug, Clone)]
pub(crate) enum Step {
    /// A command other than `EndTurn` from `legal_commands`, picked by index; `EndTurn` when it
    /// is the only one.
    Legal(Index),
    /// `EndTurn`.
    EndTurn,
    /// Any command on any tile id, mostly refused.
    Probe(Command),
}

pub(crate) fn arb_probe() -> impl Strategy<Value = Command> {
    let id = (0..PROBE_IDS).prop_map(TileId);
    prop_oneof![
        (id.clone(), id.clone()).prop_map(|(from, to)| Command::MoveUnit { from, to }),
        id.clone().prop_map(|at| Command::RecruitPawn { at }),
        id.clone().prop_map(|at| Command::Upgrade { at }),
        id.clone().prop_map(|at| Command::BuildTown { at }),
        id.prop_map(|at| Command::BuildField { at }),
    ]
}

pub(crate) fn arb_step() -> impl Strategy<Value = Step> {
    prop_oneof![
        14 => any::<Index>().prop_map(Step::Legal),
        3 => Just(Step::EndTurn),
        3 => arb_probe().prop_map(Step::Probe),
    ]
}

impl Step {
    /// The command this step plays in a running match, given the commands `legal_commands`
    /// lists there.
    pub(crate) fn command(&self, legal: &[Command]) -> Command {
        match self {
            Step::Legal(pick) => {
                let actions: Vec<Command> = legal
                    .iter()
                    .copied()
                    .filter(|c| *c != Command::EndTurn)
                    .collect();
                if actions.is_empty() {
                    Command::EndTurn
                } else {
                    *pick.get(&actions)
                }
            }
            Step::EndTurn => Command::EndTurn,
            Step::Probe(cmd) => *cmd,
        }
    }
}
