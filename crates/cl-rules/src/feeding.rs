//! R-ECO-04: town feeding. Runs during `EndTurn` for each territory of the ending faction, after
//! its income; unit upkeep (R-UNIT-02/03) belongs between the two, because wheat feeds units
//! before towns (R-ECO-05).

use cl_model::{Cover, TileId};

use crate::command::Event;
use crate::constants::{TOWN_GOLD, TOWN_WHEAT};
use crate::state::{GameState, Territory};

/// Feeds the towns of `territory` from the treasury on `capital`. Towns are fed whole, in
/// tile-id order, while the treasury holds at least [`TOWN_WHEAT`]; each fed town eats
/// [`TOWN_WHEAT`] and yields [`TOWN_GOLD`], which also counts towards the owner's all-time gold
/// (R-STAT-01). An unfed town yields nothing.
///
/// Emits one `TreasuryChanged` with the net change when at least one town was fed, then one
/// `TownUnfed` per hungry town in tile-id order. A territory without towns emits nothing.
pub(crate) fn feed_towns(
    state: &mut GameState,
    territory: &Territory,
    capital: TileId,
) -> Vec<Event> {
    let towns: Vec<TileId> = territory
        .tiles
        .iter()
        .copied()
        .filter(|&id| state.tile(id).cover == Cover::Town)
        .collect();
    let treasury = state.treasuries.entry(capital).or_default();
    let mut fed: i64 = 0;
    let mut unfed = Vec::new();
    for town in towns {
        if treasury.wheat >= TOWN_WHEAT {
            treasury.wheat -= TOWN_WHEAT;
            treasury.gold += TOWN_GOLD;
            fed += 1;
        } else {
            unfed.push(town);
        }
    }
    let mut events = Vec::with_capacity(unfed.len() + 1);
    if fed > 0 {
        let gold = fed * TOWN_GOLD;
        *state
            .stats
            .all_time_gold
            .entry(territory.owner)
            .or_default() += gold;
        events.push(Event::TreasuryChanged {
            capital,
            gold,
            wheat: -fed * TOWN_WHEAT,
        });
    }
    events.extend(unfed.into_iter().map(|tile| Event::TownUnfed { tile }));
    events
}

#[cfg(test)]
#[allow(clippy::pedantic)]
mod tests {
    use cl_model::{Faction, GraphBoard, TileState, WorldSnapshot};

    use super::*;
    use crate::state::{Settings, Treasury, territory_of};

    /// The flower, all Red, capital in the centre, towns on `towns`, treasury `wheat`/0 gold.
    fn red_flower(towns: &[u32], wheat: i64) -> (GraphBoard, GameState) {
        let board = GraphBoard::flower();
        let mut world = WorldSnapshot {
            frequency: 2,
            seed: 0,
            tiles: vec![TileState::land(); 7],
        };
        for t in &mut world.tiles {
            t.owner = Some(Faction::Red);
        }
        world.tiles[0].cover = Cover::Capital;
        for &i in towns {
            world.tiles[i as usize].cover = Cover::Town;
        }
        let settings = Settings {
            starting_treasury: Treasury { gold: 0, wheat },
            ..Settings::default()
        };
        (board, GameState::new(&world, settings, 1))
    }

    fn feed(board: &GraphBoard, state: &mut GameState) -> Vec<Event> {
        let territory = territory_of(state, board, TileId(0)).unwrap();
        feed_towns(state, &territory, TileId(0))
    }

    #[test]
    fn r_eco_04_three_towns_seven_wheat_feeds_two() {
        let (board, mut state) = red_flower(&[2, 4, 6], 7);
        let events = feed(&board, &mut state);
        assert_eq!(
            events,
            vec![
                Event::TreasuryChanged {
                    capital: TileId(0),
                    gold: 4,
                    wheat: -6
                },
                Event::TownUnfed { tile: TileId(6) },
            ],
            "the two lowest ids eat, the highest goes hungry"
        );
        assert_eq!(state.treasuries[&TileId(0)], Treasury { gold: 4, wheat: 1 });
        assert_eq!(state.stats.all_time_gold[&Faction::Red], 4);
    }

    #[test]
    fn r_eco_04_exact_wheat_feeds_every_town() {
        let (board, mut state) = red_flower(&[1, 2, 3], 9);
        let events = feed(&board, &mut state);
        assert_eq!(
            events,
            vec![Event::TreasuryChanged {
                capital: TileId(0),
                gold: 6,
                wheat: -9
            }]
        );
        assert_eq!(state.treasuries[&TileId(0)], Treasury { gold: 6, wheat: 0 });
    }

    #[test]
    fn r_eco_04_short_of_one_town_feeds_none_and_keeps_the_wheat() {
        let (board, mut state) = red_flower(&[3, 5], 2);
        let events = feed(&board, &mut state);
        assert_eq!(
            events,
            vec![
                Event::TownUnfed { tile: TileId(3) },
                Event::TownUnfed { tile: TileId(5) },
            ]
        );
        assert_eq!(state.treasuries[&TileId(0)], Treasury { gold: 0, wheat: 2 });
        assert!(
            !state.stats.all_time_gold.contains_key(&Faction::Red),
            "no gold earned, no entry"
        );
    }

    #[test]
    fn r_eco_04_negative_wheat_feeds_nothing() {
        let (board, mut state) = red_flower(&[1], -4);
        let events = feed(&board, &mut state);
        assert_eq!(events, vec![Event::TownUnfed { tile: TileId(1) }]);
        assert_eq!(
            state.treasuries[&TileId(0)],
            Treasury { gold: 0, wheat: -4 }
        );
    }

    #[test]
    fn r_eco_04_no_towns_no_events() {
        let (board, mut state) = red_flower(&[], 30);
        let before = state.clone();
        assert!(feed(&board, &mut state).is_empty());
        assert_eq!(state, before);
    }
}
