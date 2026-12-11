//! Boards, positions and random states for the policy tests.
#![allow(clippy::pedantic)]

use cl_model::{Cover, Faction, GraphBoard, Terrain, TileId, TileState, UnitKind, WorldSnapshot};
use cl_rules::{Command, GameState, Settings, Tile, Treasury, Unit, VictoryRule};
use proptest::prelude::*;

/// `n` tiles in a row, each the neighbour of the next: distances are plain differences of ids.
pub(crate) fn line(n: u32) -> GraphBoard {
    let edges: Vec<(u32, u32)> = (1..n).map(|i| (i - 1, i)).collect();
    GraphBoard::from_edges(n as usize, &edges)
}

/// A `w × w` rhombus of hexagons wrapped at both edges: six neighbours per tile, no rim, as on
/// the sphere.
pub(crate) fn torus(w: u32) -> GraphBoard {
    let id = |q: u32, r: u32| (q % w) + w * (r % w);
    let mut edges = Vec::new();
    for r in 0..w {
        for q in 0..w {
            edges.push((id(q, r), id(q + 1, r)));
            edges.push((id(q, r), id(q, r + 1)));
            edges.push((id(q, r), id(q + 1, r + w - 1)));
        }
    }
    GraphBoard::from_edges((w * w) as usize, &edges)
}

/// Unowned bare land on `tiles` tiles, Red to move against Yellow (and Green when `three`). Only
/// owning every tile would win, so no test match ends by itself.
pub(crate) fn land(tiles: usize, three: bool) -> GameState {
    let world = WorldSnapshot {
        frequency: 2,
        seed: 0,
        tiles: vec![TileState::land(); tiles],
    };
    let mut factions = vec![Faction::Red, Faction::Yellow];
    if three {
        factions.push(Faction::Green);
    }
    let settings = Settings {
        factions,
        victory: VictoryRule::Majority {
            percent: 100,
            turns: u8::MAX,
        },
        ..Settings::default()
    };
    GameState::new(&world, settings, 1)
}

/// Gives `tiles` to `faction`.
pub(crate) fn own(state: &mut GameState, faction: Faction, tiles: impl IntoIterator<Item = u32>) {
    for t in tiles {
        state.tile_mut(TileId(t)).owner = Some(faction);
    }
}

/// Makes `at` a capital holding `gold` and `wheat`.
pub(crate) fn capital(state: &mut GameState, at: u32, gold: i64, wheat: i64) {
    let tile = state.tile_mut(TileId(at));
    tile.cover = Cover::Capital;
    tile.capital_born = Some(0);
    state
        .treasuries
        .insert(TileId(at), Treasury { gold, wheat });
}

/// Puts a unit of `owner` that has not acted on `at`.
pub(crate) fn put(state: &mut GameState, at: u32, kind: UnitKind, owner: Faction) {
    state.tile_mut(TileId(at)).unit = Some(Unit {
        kind,
        owner,
        born: 0,
        acted: false,
    });
}

pub(crate) fn mv(from: u32, to: u32) -> Command {
    Command::MoveUnit {
        from: TileId(from),
        to: TileId(to),
    }
}

/// Side of the torus random states live on.
pub(crate) const SIDE: u32 = 6;

fn arb_faction() -> impl Strategy<Value = Faction> {
    prop_oneof![
        Just(Faction::Red),
        Just(Faction::Yellow),
        Just(Faction::Green)
    ]
}

fn arb_tile() -> impl Strategy<Value = Tile> {
    let owner = prop::option::weighted(0.8, arb_faction());
    let cover = prop_oneof![
        4 => Just(Cover::None),
        1 => Just(Cover::Field),
        1 => Just(Cover::Forest),
        1 => Just(Cover::Town),
        1 => Just(Cover::Capital)
    ];
    let kind = prop_oneof![
        Just(UnitKind::Pawn),
        Just(UnitKind::Warrior),
        Just(UnitKind::Knight)
    ];
    let unit = prop::option::weighted(0.35, (kind, arb_faction(), prop::bool::weighted(0.2)));
    (prop::bool::weighted(0.9), owner, cover, unit).prop_map(|(is_land, owner, cover, unit)| {
        if !is_land {
            return Tile {
                terrain: Terrain::Sea,
                cover: Cover::None,
                owner: None,
                unit: None,
                capital_born: None,
            };
        }
        let cover = if cover == Cover::Capital && owner.is_none() {
            Cover::None
        } else {
            cover
        };
        Tile {
            terrain: Terrain::Land,
            cover,
            owner,
            unit: unit.map(|(kind, owner, acted)| Unit {
                kind,
                owner,
                born: 0,
                acted,
            }),
            capital_born: (cover == Cover::Capital).then_some(0),
        }
    })
}

/// A random three-faction position on the [`SIDE`]-torus, any faction to move: territories with
/// zero, one or several capitals, treasuries in debt or rich, units of every kind.
pub(crate) fn arb_state() -> impl Strategy<Value = GameState> {
    let n = (SIDE * SIDE) as usize;
    (
        prop::collection::vec(arb_tile(), n),
        prop::collection::vec((-3i64..30, -3i64..30), n),
        arb_faction(),
    )
        .prop_map(move |(tiles, treasuries, current)| {
            let mut state = land(n, true);
            state.tiles = tiles;
            state.treasuries = state
                .ids()
                .filter(|&id| state.tile(id).cover == Cover::Capital)
                .map(|id| {
                    let (gold, wheat) = treasuries[id.index()];
                    (id, Treasury { gold, wheat })
                })
                .collect();
            state.current = current;
            state
        })
}
