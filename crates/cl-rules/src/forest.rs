//! R-FOR-03: forest growth, once per full round.

use cl_model::{Board, Cover, TileId};

use crate::command::Event;
use crate::state::GameState;

/// `true` when a forest may seed `id`: bare land without a unit, owned or not (#51).
fn can_seed(state: &GameState, id: TileId) -> bool {
    let tile = state.tile(id);
    tile.cover == Cover::None && tile.is_free_land()
}

/// R-FOR-03: every tile that is forest when growth starts rolls `state.rng` once; below
/// `settings.forest_percent` it turns one random seedable neighbour into forest (a second roll
/// picks among them in the board's neighbour order). Tiles are visited in id order and a tile
/// seeded this round does not seed until the next one, so the result depends only on the state.
pub(crate) fn grow_forests(state: &mut GameState, board: &dyn Board) -> Vec<Event> {
    // `next_f64` is `k / 2^32` for an integer `k`, so `k * 100 / 2^32` is exact in an f64 and the
    // comparison with the integer percent has no rounding: the chance is exactly `percent / 100`.
    let percent = f64::from(state.settings.forest_percent);
    let forests: Vec<TileId> = state
        .ids()
        .filter(|&id| state.tile(id).cover == Cover::Forest)
        .collect();
    let mut events = Vec::new();
    for forest in forests {
        if state.rng.next_f64() * 100.0 >= percent {
            continue;
        }
        let targets: Vec<TileId> = board
            .neighbors(forest)
            .iter()
            .copied()
            .filter(|&n| can_seed(state, n))
            .collect();
        if targets.is_empty() {
            continue;
        }
        let pick = targets[(state.rng.next_f64() * targets.len() as f64) as usize];
        state.tile_mut(pick).cover = Cover::Forest;
        events.push(Event::CoverChanged {
            tile: pick,
            from: Cover::None,
            to: Cover::Forest,
        });
    }
    events
}

#[cfg(test)]
#[allow(clippy::pedantic)]
mod tests {
    use cl_model::{Faction, GraphBoard, Terrain, TileState, UnitKind, UnitView, WorldSnapshot};
    use proptest::prelude::*;

    use super::*;
    use crate::{Command, Settings, Unit, apply};

    /// The flower with a forest in the centre and every ring tile bare and unowned.
    fn forest_flower(percent: u8, seed: u32) -> (GraphBoard, GameState) {
        let mut world = WorldSnapshot {
            frequency: 2,
            seed: 0,
            tiles: vec![TileState::land(); 7],
        };
        world.tiles[0].cover = Cover::Forest;
        let settings = Settings {
            forest_percent: percent,
            ..Settings::default()
        };
        (GraphBoard::flower(), GameState::new(&world, settings, seed))
    }

    fn forest_count(state: &GameState) -> usize {
        state
            .tiles
            .iter()
            .filter(|t| t.cover == Cover::Forest)
            .count()
    }

    #[test]
    fn r_for_03_certain_growth_seeds_exactly_one_neighbour() {
        let (board, mut state) = forest_flower(100, 1);
        let events = grow_forests(&mut state, &board);
        assert_eq!(events.len(), 1);
        let Event::CoverChanged { tile, from, to } = events[0] else {
            panic!("expected a cover change, got {events:?}");
        };
        assert_eq!((from, to), (Cover::None, Cover::Forest));
        assert!(board.neighbors(TileId(0)).contains(&tile));
        assert_eq!(state.tile(tile).cover, Cover::Forest);
        assert_eq!(forest_count(&state), 2);
    }

    #[test]
    fn r_for_03_zero_percent_never_grows() {
        let (board, mut state) = forest_flower(0, 1);
        for _ in 0..50 {
            assert!(grow_forests(&mut state, &board).is_empty());
        }
        assert_eq!(forest_count(&state), 1);
    }

    #[test]
    fn r_for_03_default_chance_is_ten_percent_under_a_fixed_seed() {
        let (board, mut state) = forest_flower(Settings::default().forest_percent, 2024);
        assert_eq!(state.settings.forest_percent, 10);
        let trials = 10_000;
        let mut grown = 0;
        for _ in 0..trials {
            grown += grow_forests(&mut state, &board).len();
            for id in 1..7 {
                state.tile_mut(TileId(id)).cover = Cover::None;
            }
        }
        // Binomial(10 000, 0.1) has a standard deviation of 30; the window is about ±4σ.
        assert!(
            (880..=1120).contains(&grown),
            "{grown} seeds in {trials} rounds"
        );
    }

    #[test]
    fn r_for_03_new_forests_wait_for_the_next_round() {
        let (board, mut state) = forest_flower(100, 3);
        assert_eq!(grow_forests(&mut state, &board).len(), 1);
        assert_eq!(
            grow_forests(&mut state, &board).len(),
            2,
            "both forests seed in round two"
        );
        assert_eq!(forest_count(&state), 4);
    }

    #[test]
    fn r_for_03_only_bare_unoccupied_land_is_seeded() {
        let (board, mut state) = forest_flower(100, 5);
        state.tile_mut(TileId(1)).cover = Cover::Field;
        state.tile_mut(TileId(2)).cover = Cover::Town;
        state.tile_mut(TileId(3)).cover = Cover::Capital;
        state.tile_mut(TileId(4)).terrain = Terrain::Sea;
        state.tile_mut(TileId(5)).unit = Some(Unit {
            kind: UnitKind::Pawn,
            owner: Faction::Red,
            born: 0,
            acted: false,
        });
        state.tile_mut(TileId(6)).owner = Some(Faction::Yellow);
        let events = grow_forests(&mut state, &board);
        assert_eq!(
            events,
            vec![Event::CoverChanged {
                tile: TileId(6),
                from: Cover::None,
                to: Cover::Forest
            }],
            "the owned empty tile is the only target (#51)"
        );
        assert_eq!(state.tile(TileId(6)).owner, Some(Faction::Yellow));
        assert!(
            grow_forests(&mut state, &board).is_empty(),
            "nothing left to seed"
        );
    }

    #[test]
    fn r_for_03_replays_reproduce_growth_under_a_seed() {
        let run = |seed| {
            let (board, mut state) = forest_flower(50, seed);
            let events: Vec<Event> = (0..40)
                .flat_map(|_| apply(&mut state, &board, Command::EndTurn).unwrap())
                .collect();
            (events, state)
        };
        assert_eq!(run(11), run(11));
        assert_ne!(run(11).0, run(12).0, "another seed grows differently");
    }

    #[test]
    fn r_for_03_end_turn_grows_once_per_full_round() {
        let (board, mut state) = forest_flower(100, 9);
        let first = apply(&mut state, &board, Command::EndTurn).unwrap();
        assert!(
            !first
                .iter()
                .any(|e| matches!(e, Event::CoverChanged { .. })),
            "red's turn ends mid-round"
        );
        assert_eq!(forest_count(&state), 1);
        let second = apply(&mut state, &board, Command::EndTurn).unwrap();
        let grown = second
            .iter()
            .position(|e| matches!(e, Event::CoverChanged { .. }))
            .expect("the round ends with growth");
        let started = second
            .iter()
            .position(|e| matches!(e, Event::TurnStarted { .. }))
            .unwrap();
        assert!(grown < started, "growth happens before the turn passes");
        assert_eq!(forest_count(&state), 2);
        assert_eq!(state.turn, 1);
    }

    /// A random graph of up to twelve tiles with random terrain, covers, owners, units and
    /// growth chance.
    fn arb_match() -> impl Strategy<Value = (GraphBoard, GameState)> {
        (2usize..=12).prop_flat_map(|n| {
            let edge = (0..n as u32, 0..n as u32).prop_filter("no loops", |(a, b)| a != b);
            let tile = (0u8..6, 0u8..3, any::<bool>());
            (
                proptest::collection::vec(edge, 0..=3 * n),
                proptest::collection::vec(tile, n),
                0u8..=100,
                any::<u32>(),
            )
                .prop_map(move |(edges, tiles, percent, seed)| {
                    let mut world = WorldSnapshot {
                        frequency: 2,
                        seed: 0,
                        tiles: vec![TileState::land(); n],
                    };
                    for (t, &(cover, owner, unit)) in world.tiles.iter_mut().zip(&tiles) {
                        match cover {
                            0 => t.terrain = Terrain::Sea,
                            1 => t.cover = Cover::Forest,
                            2 => t.cover = Cover::Field,
                            3 => t.cover = Cover::Town,
                            4 => t.cover = Cover::Capital,
                            _ => {}
                        }
                        if t.terrain.is_land() {
                            t.owner =
                                [None, Some(Faction::Red), Some(Faction::Yellow)][owner as usize];
                            if unit {
                                t.unit = Some(UnitView {
                                    kind: UnitKind::Pawn,
                                    owner: Faction::Red,
                                    can_act: false,
                                });
                            }
                        }
                    }
                    let settings = Settings {
                        forest_percent: percent,
                        ..Settings::default()
                    };
                    (
                        GraphBoard::from_edges(n, &edges),
                        GameState::new(&world, settings, seed),
                    )
                })
        })
    }

    proptest! {
        #[test]
        fn r_for_03_growth_only_turns_seedable_neighbours_into_forest(
            (board, state) in arb_match(),
        ) {
            let before = state.clone();
            let mut after = state.clone();
            let events = grow_forests(&mut after, &board);
            let mut again = state.clone();
            prop_assert_eq!(&grow_forests(&mut again, &board), &events, "deterministic");
            prop_assert_eq!(&again, &after);
            for id in before.ids() {
                let (b, a) = (before.tile(id), after.tile(id));
                prop_assert_eq!(a.terrain, b.terrain);
                prop_assert_eq!(a.owner, b.owner);
                prop_assert_eq!(a.unit, b.unit);
                if a.cover != b.cover {
                    prop_assert!(can_seed(&before, id), "{:?} was not seedable", id);
                    prop_assert_eq!(a.cover, Cover::Forest);
                    prop_assert!(
                        board
                            .neighbors(id)
                            .iter()
                            .any(|&n| before.tile(n).cover == Cover::Forest),
                        "{:?} has no forest neighbour", id
                    );
                    let grown = Event::CoverChanged {
                        tile: id,
                        from: Cover::None,
                        to: Cover::Forest,
                    };
                    prop_assert!(events.contains(&grown), "no event for {:?}", id);
                }
            }
            prop_assert!(events.len() <= forest_count(&before), "at most one seed per forest");
            prop_assert_eq!(forest_count(&after), forest_count(&before) + events.len());
        }
    }
}
