//! The game as a pure state machine. `apply` validates a `Command` against a `GameState` on a
//! `Board`, mutates the state only when every precondition holds, and returns the `Event`s that
//! describe the change. Rule ids (`R-ECO-03`) refer to `docs/design/rules.md`.
#![forbid(unsafe_code)]

mod apply;
mod capital;
mod capture;
mod command;
pub mod constants;
mod feeding;
mod forest;
mod legal;
mod movement;
#[cfg(test)]
mod reference;
mod state;
mod territory;
mod upkeep;
mod victory;

/// Random starting positions and command streams, shared with `tests/invariants.rs`.
#[cfg(test)]
#[path = "../tests/support/mod.rs"]
mod support;

pub use apply::apply;
pub use capture::{enters_buildings, takes_unit};
pub use command::{Command, DeathCause, Event, RuleError};
pub use legal::{Availability, availability, legal_commands, price};
pub use movement::{move_path, reachable};
pub use state::{
    GameState, Settings, Stats, Territory, Tile, Treasury, Unit, VictoryRule, territories,
    territory_of,
};

#[cfg(test)]
#[allow(clippy::pedantic)]
mod tests {
    use cl_model::{
        Cover, Faction, GraphBoard, Terrain, TileId, TileState, UnitKind, WorldSnapshot,
    };

    use super::*;

    /// Seven land tiles: Red owns the centre (capital) and ring tiles 1–3, Yellow owns 4–6 with a
    /// capital on 5.
    fn two_player_flower() -> (GraphBoard, GameState) {
        let board = GraphBoard::flower();
        let mut world = WorldSnapshot {
            frequency: 2,
            seed: 0,
            tiles: vec![TileState::land(); 7],
        };
        for i in 0..=3 {
            world.tiles[i].owner = Some(Faction::Red);
        }
        for i in 4..=6 {
            world.tiles[i].owner = Some(Faction::Yellow);
        }
        world.tiles[0].cover = Cover::Capital;
        world.tiles[5].cover = Cover::Capital;
        let state = GameState::new(&world, Settings::default(), 7);
        (board, state)
    }

    #[test]
    fn territories_follow_ownership() {
        let (board, state) = two_player_flower();
        let t = territories(&state, &board);
        assert_eq!(t.len(), 2);
        assert_eq!(t[0].owner, Faction::Red);
        assert_eq!(t[0].capital, Some(TileId(0)));
        assert_eq!(t[0].tiles, vec![TileId(0), TileId(1), TileId(2), TileId(3)]);
        assert_eq!(t[1].capital, Some(TileId(5)));
    }

    #[test]
    fn r_eco_01_02_03_end_turn_income() {
        let (board, mut state) = two_player_flower();
        state.tile_mut(TileId(1)).cover = Cover::Field;
        let events = apply(&mut state, &board, Command::EndTurn).unwrap();
        // capital +1/+1, field +2 wheat, two empty tiles +1 wheat each
        assert!(events.contains(&Event::TreasuryChanged {
            capital: TileId(0),
            gold: 1,
            wheat: 5
        }));
        assert_eq!(
            state.treasuries[&TileId(0)],
            Treasury { gold: 6, wheat: 10 }
        );
        assert_eq!(
            state.treasuries[&TileId(5)],
            Treasury { gold: 5, wheat: 5 },
            "yellow earns on its own turn"
        );
        assert_eq!(state.current, Faction::Yellow);
        assert_eq!(state.turn, 0);
        apply(&mut state, &board, Command::EndTurn).unwrap();
        assert_eq!((state.current, state.turn), (Faction::Red, 1));
    }

    #[test]
    fn r_eco_04_end_turn_feeds_towns_after_income() {
        let (board, mut state) = two_player_flower();
        for i in 1..=3 {
            state.tile_mut(TileId(i)).cover = Cover::Town;
        }
        state.tile_mut(TileId(4)).cover = Cover::Town;
        // The capital's +1 wheat brings Red to 7 wheat for its 3 towns.
        state.treasuries.get_mut(&TileId(0)).unwrap().wheat = 6;
        let events = apply(&mut state, &board, Command::EndTurn).unwrap();
        assert_eq!(
            events,
            vec![
                Event::TreasuryChanged {
                    capital: TileId(0),
                    gold: 1,
                    wheat: 1
                },
                Event::TreasuryChanged {
                    capital: TileId(0),
                    gold: 4,
                    wheat: -6
                },
                Event::TownUnfed { tile: TileId(3) },
                Event::TurnStarted {
                    faction: Faction::Yellow,
                    turn: 0
                },
            ]
        );
        assert_eq!(
            state.treasuries[&TileId(0)],
            Treasury { gold: 10, wheat: 1 }
        );
        assert_eq!(
            state.stats.all_time_gold[&Faction::Red],
            5,
            "capital gold plus town gold"
        );
        assert_eq!(
            state.treasuries[&TileId(5)],
            Treasury { gold: 5, wheat: 5 },
            "yellow's town eats on yellow's turn"
        );
        apply(&mut state, &board, Command::EndTurn).unwrap();
        assert_eq!(
            state.treasuries[&TileId(5)],
            Treasury { gold: 8, wheat: 4 },
            "income +1/+2, then one town fed +2/-3"
        );
        assert_eq!(state.stats.all_time_gold[&Faction::Yellow], 3);
    }

    proptest::proptest! {
        /// R-ECO-04 on any town layout and treasury: `min(towns, wheat / 3)` towns eat, the
        /// fed ones are the lowest ids, and every gold piece they yield is counted.
        #[test]
        fn r_eco_04_feeds_lowest_ids_while_wheat_lasts(
            towns in proptest::collection::vec(proptest::bool::ANY, 3),
            wheat in -10i64..40,
            gold in 0i64..20,
        ) {
            let (board, mut state) = two_player_flower();
            let town_ids: Vec<TileId> = (1..=3u32)
                .filter(|&i| towns[i as usize - 1])
                .map(TileId)
                .collect();
            for &id in &town_ids {
                state.tile_mut(id).cover = Cover::Town;
            }
            let empty = 3 - town_ids.len() as i64;
            *state.treasuries.get_mut(&TileId(0)).unwrap() = Treasury { gold, wheat };
            let events = apply(&mut state, &board, Command::EndTurn).unwrap();

            let after_income = wheat + constants::CAPITAL_WHEAT + empty * constants::EMPTY_WHEAT;
            let fed = (town_ids.len() as i64).min(after_income.max(0) / constants::TOWN_WHEAT);
            let town_gold = fed * constants::TOWN_GOLD;
            proptest::prop_assert_eq!(
                state.treasuries[&TileId(0)],
                Treasury {
                    gold: gold + constants::CAPITAL_GOLD + town_gold,
                    wheat: after_income - fed * constants::TOWN_WHEAT,
                }
            );
            proptest::prop_assert_eq!(
                state.stats.all_time_gold[&Faction::Red],
                constants::CAPITAL_GOLD + town_gold
            );
            let unfed: Vec<TileId> = events
                .iter()
                .filter_map(|e| match e {
                    Event::TownUnfed { tile } => Some(*tile),
                    _ => None,
                })
                .collect();
            proptest::prop_assert_eq!(&unfed[..], &town_ids[fed as usize..]);
        }
    }

    #[test]
    fn r_bld_02_field_cost_grows_per_field_in_territory() {
        let (board, mut state) = two_player_flower();
        assert!(apply(&mut state, &board, Command::BuildField { at: TileId(1) }).is_ok());
        assert!(apply(&mut state, &board, Command::BuildField { at: TileId(2) }).is_ok());
        assert_eq!(state.treasuries[&TileId(0)].gold, 5 - 1 - 2);
        let before = state.clone();
        assert_eq!(
            apply(&mut state, &board, Command::BuildField { at: TileId(1) }),
            Err(RuleError::NotEmpty(TileId(1)))
        );
        assert_eq!(
            apply(&mut state, &board, Command::BuildField { at: TileId(4) }),
            Err(RuleError::NotOwned(TileId(4)))
        );
        assert_eq!(state, before, "refused commands leave the state untouched");
    }

    #[test]
    fn r_bld_01_town_needs_two_gold_plus_towns() {
        let (board, mut state) = two_player_flower();
        assert!(apply(&mut state, &board, Command::BuildTown { at: TileId(1) }).is_ok());
        assert!(apply(&mut state, &board, Command::BuildTown { at: TileId(2) }).is_ok());
        assert_eq!(state.treasuries[&TileId(0)].gold, 0);
        assert_eq!(
            apply(&mut state, &board, Command::BuildTown { at: TileId(3) }),
            Err(RuleError::CannotAfford {
                needed: 4,
                available: 0
            })
        );
    }

    #[test]
    fn r_unit_01_08_09_recruit_and_upgrade_costs() {
        let (board, mut state) = two_player_flower();
        state.treasuries.get_mut(&TileId(0)).unwrap().gold = 20;
        apply(&mut state, &board, Command::RecruitPawn { at: TileId(1) }).unwrap();
        apply(&mut state, &board, Command::RecruitPawn { at: TileId(2) }).unwrap();
        assert_eq!(state.treasuries[&TileId(0)].gold, 20 - 1 - 2);
        assert_eq!(
            apply(&mut state, &board, Command::RecruitPawn { at: TileId(2) }),
            Err(RuleError::Occupied(TileId(2)))
        );
        apply(&mut state, &board, Command::Upgrade { at: TileId(1) }).unwrap();
        assert_eq!(state.tile(TileId(1)).unit.unwrap().kind, UnitKind::Warrior);
        assert_eq!(state.treasuries[&TileId(0)].gold, 17 - 1);
        assert_eq!(
            apply(&mut state, &board, Command::Upgrade { at: TileId(1) }),
            Err(RuleError::AlreadyActed(TileId(1)))
        );
        apply(&mut state, &board, Command::Upgrade { at: TileId(2) }).unwrap();
        assert_eq!(
            state.treasuries[&TileId(0)].gold,
            16 - 2,
            "second warrior costs 1 + 1 veteran"
        );
        apply(&mut state, &board, Command::EndTurn).unwrap();
        apply(&mut state, &board, Command::EndTurn).unwrap();
        apply(&mut state, &board, Command::Upgrade { at: TileId(1) }).unwrap();
        assert_eq!(state.tile(TileId(1)).unit.unwrap().kind, UnitKind::Knight);
    }

    #[test]
    fn sea_and_foreign_tiles_are_refused_and_game_over_blocks_everything() {
        let (board, mut state) = two_player_flower();
        state.tile_mut(TileId(3)).terrain = Terrain::Sea;
        state.tile_mut(TileId(3)).owner = None;
        assert_eq!(
            apply(&mut state, &board, Command::BuildField { at: TileId(3) }),
            Err(RuleError::NotLand(TileId(3)))
        );
        assert_eq!(
            apply(&mut state, &board, Command::BuildField { at: TileId(99) }),
            Err(RuleError::NoSuchTile(TileId(99)))
        );
        state.winner = Some(Faction::Red);
        assert_eq!(
            apply(&mut state, &board, Command::EndTurn),
            Err(RuleError::GameOver)
        );
    }

    #[test]
    fn snapshot_marks_actionable_units_and_capitals() {
        let (board, mut state) = two_player_flower();
        apply(&mut state, &board, Command::RecruitPawn { at: TileId(1) }).unwrap();
        let snap = state.snapshot(&board, 2, 0);
        assert!(
            snap.tiles.iter().all(|t| t.validate().is_ok()),
            "the flower is not a sphere, so only per-tile rules apply"
        );
        assert!(snap.tiles[1].unit.unwrap().can_act);
        assert!(snap.tiles[0].can_build);
        assert!(!snap.tiles[5].can_build, "not yellow's turn");
    }

    fn place(state: &mut GameState, at: u32, kind: UnitKind, owner: Faction, born: u32) {
        state.tile_mut(TileId(at)).unit = Some(Unit {
            kind,
            owner,
            born,
            acted: false,
        });
    }

    fn set_treasury(state: &mut GameState, capital: u32, gold: i64, wheat: i64) {
        state
            .treasuries
            .insert(TileId(capital), Treasury { gold, wheat });
    }

    #[test]
    fn r_unit_02_upkeep_per_unit_kind() {
        let (board, mut state) = two_player_flower();
        place(&mut state, 1, UnitKind::Pawn, Faction::Red, 0);
        place(&mut state, 2, UnitKind::Warrior, Faction::Red, 0);
        place(&mut state, 3, UnitKind::Knight, Faction::Red, 0);
        set_treasury(&mut state, 0, 3, 6);
        let events = apply(&mut state, &board, Command::EndTurn).unwrap();
        // income: capital +1 gold +1 wheat, three empty tiles +3 wheat
        // upkeep: pawn 1 + warrior 2 + knight 2 wheat, knight 1 gold
        assert_eq!(
            events,
            vec![
                Event::TreasuryChanged {
                    capital: TileId(0),
                    gold: 1,
                    wheat: 4
                },
                Event::TreasuryChanged {
                    capital: TileId(0),
                    gold: -1,
                    wheat: -5
                },
                Event::TurnStarted {
                    faction: Faction::Yellow,
                    turn: 0
                },
            ]
        );
        assert_eq!(state.treasuries[&TileId(0)], Treasury { gold: 3, wheat: 5 });
        assert!((1..=3).all(|i| state.tile(TileId(i)).unit.is_some()));
        assert_eq!(state.stats.lost.get(&Faction::Red), None);
    }

    #[test]
    fn r_unit_02_exact_wheat_pays_without_losses() {
        let (board, mut state) = two_player_flower();
        for i in 0..=3 {
            place(&mut state, i, UnitKind::Warrior, Faction::Red, 0);
        }
        // 4 wheat of income + 4 in store = the 8 the warriors eat
        set_treasury(&mut state, 0, 0, 4);
        let events = apply(&mut state, &board, Command::EndTurn).unwrap();
        assert!(!events.iter().any(|e| matches!(e, Event::UnitDied { .. })));
        assert_eq!(state.treasuries[&TileId(0)], Treasury { gold: 1, wheat: 0 });
    }

    #[test]
    fn r_unit_02_only_the_ending_faction_pays() {
        let (board, mut state) = two_player_flower();
        place(&mut state, 4, UnitKind::Knight, Faction::Yellow, 0);
        set_treasury(&mut state, 5, 0, 0);
        apply(&mut state, &board, Command::EndTurn).unwrap();
        assert_eq!(state.treasuries[&TileId(5)], Treasury { gold: 0, wheat: 0 });
        assert!(
            state.tile(TileId(4)).unit.is_some(),
            "red's turn end spares yellow"
        );
        // yellow: capital +1/+1, two empty tiles +2 wheat (the knight stands on one); knight 1 gold 2 wheat
        apply(&mut state, &board, Command::EndTurn).unwrap();
        assert_eq!(state.treasuries[&TileId(5)], Treasury { gold: 0, wheat: 1 });
        assert!(state.tile(TileId(4)).unit.is_some());
    }

    #[test]
    fn r_unit_06_a_taken_unit_costs_its_old_territory_no_upkeep_and_counts_once() {
        let (board, mut state) = two_player_flower();
        place(&mut state, 3, UnitKind::Knight, Faction::Red, 0);
        place(&mut state, 4, UnitKind::Knight, Faction::Yellow, 0);
        set_treasury(&mut state, 0, 10, 10);
        set_treasury(&mut state, 5, 0, 0);
        let move_events = apply(
            &mut state,
            &board,
            Command::MoveUnit {
                from: TileId(3),
                to: TileId(4),
            },
        )
        .unwrap();
        assert_eq!(
            move_events[0],
            Event::UnitDied {
                tile: TileId(4),
                kind: UnitKind::Knight,
                cause: DeathCause::Captured
            }
        );
        apply(&mut state, &board, Command::EndTurn).unwrap();
        let events = apply(&mut state, &board, Command::EndTurn).unwrap();
        // yellow keeps 5 and 6: capital +1 gold +1 wheat, tile 6 +1 wheat; the taken knight
        // would have eaten 1 gold and 2 wheat and starved on an empty treasury
        assert!(!events.iter().any(|e| matches!(e, Event::UnitDied { .. })));
        assert_eq!(state.treasuries[&TileId(5)], Treasury { gold: 1, wheat: 2 });
        assert_eq!(state.stats.killed.get(&Faction::Red), Some(&1));
        assert_eq!(state.stats.lost.get(&Faction::Yellow), Some(&1));
        assert_eq!(state.stats.lost.get(&Faction::Red), None);
    }

    #[test]
    fn r_unit_03_mixed_army_with_a_deficit_of_three_wheat() {
        let (board, mut state) = two_player_flower();
        place(&mut state, 0, UnitKind::Pawn, Faction::Red, 0);
        place(&mut state, 1, UnitKind::Warrior, Faction::Red, 1);
        place(&mut state, 2, UnitKind::Warrior, Faction::Red, 0);
        place(&mut state, 3, UnitKind::Knight, Faction::Red, 2);
        state.stats.lost.insert(Faction::Red, 1);
        // income 1 gold 4 wheat; the army eats 7 wheat and 1 gold: 3 wheat short
        set_treasury(&mut state, 0, 0, 0);
        let events = apply(&mut state, &board, Command::EndTurn).unwrap();
        assert_eq!(
            events,
            vec![
                Event::TreasuryChanged {
                    capital: TileId(0),
                    gold: 1,
                    wheat: 4
                },
                Event::UnitDied {
                    tile: TileId(3),
                    kind: UnitKind::Knight,
                    cause: DeathCause::Starved
                },
                Event::UnitDied {
                    tile: TileId(2),
                    kind: UnitKind::Warrior,
                    cause: DeathCause::Starved
                },
                Event::TreasuryChanged {
                    capital: TileId(0),
                    gold: 0,
                    wheat: -3
                },
                Event::TurnStarted {
                    faction: Faction::Yellow,
                    turn: 0
                },
            ],
            "the knight dies first, then the older warrior; the bill falls to 3 wheat"
        );
        assert_eq!(state.tile(TileId(3)).unit, None);
        assert_eq!(state.tile(TileId(2)).unit, None);
        assert_eq!(state.tile(TileId(1)).unit.unwrap().kind, UnitKind::Warrior);
        assert_eq!(state.tile(TileId(0)).unit.unwrap().kind, UnitKind::Pawn);
        assert_eq!(state.treasuries[&TileId(0)], Treasury { gold: 1, wheat: 1 });
        assert_eq!(
            state.stats.lost[&Faction::Red],
            3,
            "added to earlier losses"
        );
        assert_eq!(state.stats.lost.get(&Faction::Yellow), None);
    }

    #[test]
    fn r_unit_03_knight_gold_shortfall_kills_the_oldest_knight() {
        let (board, mut state) = two_player_flower();
        place(&mut state, 1, UnitKind::Knight, Faction::Red, 3);
        place(&mut state, 2, UnitKind::Knight, Faction::Red, 1);
        place(&mut state, 3, UnitKind::Pawn, Faction::Red, 0);
        // plenty of wheat, but income leaves 1 gold for two knights
        set_treasury(&mut state, 0, 0, 50);
        let events = apply(&mut state, &board, Command::EndTurn).unwrap();
        let died: Vec<_> = events
            .iter()
            .filter(|e| matches!(e, Event::UnitDied { .. }))
            .collect();
        assert_eq!(
            died,
            vec![&Event::UnitDied {
                tile: TileId(2),
                kind: UnitKind::Knight,
                cause: DeathCause::Starved
            }]
        );
        assert_eq!(
            state.treasuries[&TileId(0)],
            Treasury {
                gold: 0,
                wheat: 50 + 4 - 3
            }
        );
        assert_eq!(state.stats.lost[&Faction::Red], 1);
    }

    #[test]
    fn r_unit_03_units_born_together_starve_in_tile_order() {
        let (board, mut state) = two_player_flower();
        for i in 0..=3 {
            place(&mut state, i, UnitKind::Warrior, Faction::Red, 4);
        }
        // income 4 wheat, store 1: 5 wheat for 8 eaten; two warriors must go
        set_treasury(&mut state, 0, 0, 1);
        let events = apply(&mut state, &board, Command::EndTurn).unwrap();
        let died: Vec<TileId> = events
            .iter()
            .filter_map(|e| match e {
                Event::UnitDied { tile, .. } => Some(*tile),
                _ => None,
            })
            .collect();
        assert_eq!(died, vec![TileId(0), TileId(1)]);
        assert_eq!(state.treasuries[&TileId(0)].wheat, 1);
    }

    #[test]
    fn r_eco_05_units_eat_before_towns() {
        let (board, mut state) = two_player_flower();
        state.tile_mut(TileId(2)).cover = Cover::Town;
        state.tile_mut(TileId(3)).cover = Cover::Town;
        place(&mut state, 1, UnitKind::Warrior, Faction::Red, 0);
        place(&mut state, 2, UnitKind::Warrior, Faction::Red, 0);
        // income: capital 1 + one empty tile 1 = 2 wheat; store 2: exactly the 4 the warriors eat
        set_treasury(&mut state, 0, 0, 2);
        let events = apply(&mut state, &board, Command::EndTurn).unwrap();
        assert!(
            !events.iter().any(|e| matches!(e, Event::UnitDied { .. })),
            "towns never take wheat the units need"
        );
        assert_eq!(state.treasuries[&TileId(0)].wheat, 0);
    }

    #[test]
    fn r_eco_05_starvation_then_towns_eat_the_remaining_wheat() {
        let (board, mut state) = two_player_flower();
        state.tile_mut(TileId(2)).cover = Cover::Town;
        state.tile_mut(TileId(3)).cover = Cover::Town;
        place(&mut state, 1, UnitKind::Knight, Faction::Red, 0);
        place(&mut state, 2, UnitKind::Knight, Faction::Red, 1);
        place(&mut state, 3, UnitKind::Pawn, Faction::Red, 0);
        // income: capital 1 gold 1 wheat, tile 1 one wheat -> 1 gold, 8 wheat.
        // upkeep: two knights need 2 gold, so the older knight starves; the rest eat 1 gold, 3 wheat.
        // feeding: 5 wheat left feeds town 2 (+2 gold, -3 wheat); town 3 goes hungry.
        // Fed first, both towns would eat 6 of the 8 wheat and starve the units instead.
        set_treasury(&mut state, 0, 0, 6);
        let events = apply(&mut state, &board, Command::EndTurn).unwrap();
        assert_eq!(
            events,
            vec![
                Event::TreasuryChanged {
                    capital: TileId(0),
                    gold: 1,
                    wheat: 2
                },
                Event::UnitDied {
                    tile: TileId(1),
                    kind: UnitKind::Knight,
                    cause: DeathCause::Starved
                },
                Event::TreasuryChanged {
                    capital: TileId(0),
                    gold: -1,
                    wheat: -3
                },
                Event::TreasuryChanged {
                    capital: TileId(0),
                    gold: 2,
                    wheat: -3
                },
                Event::TownUnfed { tile: TileId(3) },
                Event::TurnStarted {
                    faction: Faction::Yellow,
                    turn: 0
                },
            ]
        );
        assert_eq!(state.treasuries[&TileId(0)], Treasury { gold: 2, wheat: 2 });
        assert_eq!(state.stats.lost[&Faction::Red], 1);
        assert_eq!(state.stats.all_time_gold[&Faction::Red], 3);
    }

    #[test]
    fn r_turn_02_territory_without_capital_skips_the_economy() {
        let (board, mut state) = two_player_flower();
        // Green holds a capital on 6, so Yellow is not the last faction with one (R-VIC-01).
        state.settings.factions.push(Faction::Green);
        state.tile_mut(TileId(6)).owner = Some(Faction::Green);
        state.tile_mut(TileId(6)).cover = Cover::Capital;
        state.tile_mut(TileId(0)).cover = Cover::None;
        place(&mut state, 1, UnitKind::Knight, Faction::Red, 0);
        let before = state.treasuries.clone();
        let events = apply(&mut state, &board, Command::EndTurn).unwrap();
        assert!(
            events
                .iter()
                .all(|e| matches!(e, Event::TurnStarted { .. })),
            "no income, upkeep or starvation without a treasury: {events:?}"
        );
        assert_eq!(state.treasuries, before);
        assert!(state.tile(TileId(1)).unit.is_some());
    }

    proptest::proptest! {
        /// R-UNIT-02 / R-UNIT-03 for any army and store: the dead are exactly the shortest prefix
        /// of the starvation order whose survivors the treasury can pay, the treasury never goes
        /// negative, and `Stats.lost` counts every death.
        #[test]
        fn r_unit_03_starvation_is_the_minimal_prefix(
            army in proptest::collection::vec(proptest::option::of((0u8..3, 0u32..4)), 4),
            gold in 0i64..6,
            wheat in 0i64..12,
        ) {
            let (board, mut state) = two_player_flower();
            let kinds = [UnitKind::Pawn, UnitKind::Warrior, UnitKind::Knight];
            for (i, slot) in army.iter().enumerate() {
                if let Some((k, born)) = slot {
                    place(&mut state, i as u32, kinds[*k as usize], Faction::Red, *born);
                }
            }
            set_treasury(&mut state, 0, gold, wheat);
            let start = state.clone();
            let events = apply(&mut state, &board, Command::EndTurn).unwrap();

            let bill = |units: &[(UnitKind, u32, u32)]| {
                units.iter().fold((0i64, 0i64), |(g, w), (k, _, _)| match k {
                    UnitKind::Pawn => (g, w + 1),
                    UnitKind::Warrior => (g, w + 2),
                    UnitKind::Knight => (g + 1, w + 2),
                })
            };
            let rank = |k: UnitKind| match k {
                UnitKind::Knight => 0,
                UnitKind::Warrior => 1,
                UnitKind::Pawn => 2,
            };
            let mut order: Vec<(UnitKind, u32, u32)> = (0..4u32)
                .filter_map(|i| start.tile(TileId(i)).unit.map(|u| (u.kind, u.born, i)))
                .collect();
            order.sort_by_key(|&(k, born, id)| (rank(k), born, id));
            // income: capital 1 gold 1 wheat, every other tile is empty land: 1 wheat
            let (have_g, have_w) = (gold + 1, wheat + 4);
            let fits = |units: &[(UnitKind, u32, u32)]| {
                let (g, w) = bill(units);
                g <= have_g && w <= have_w
            };
            let dead = (0..=order.len()).find(|&n| fits(&order[n..])).unwrap();

            let died: Vec<TileId> = events
                .iter()
                .filter_map(|e| match e {
                    Event::UnitDied { tile, cause: DeathCause::Starved, .. } => Some(*tile),
                    _ => None,
                })
                .collect();
            let expected: Vec<TileId> = order[..dead].iter().map(|&(_, _, id)| TileId(id)).collect();
            proptest::prop_assert_eq!(&died, &expected);
            for &(_, _, id) in &order[dead..] {
                proptest::prop_assert!(state.tile(TileId(id)).unit.is_some());
            }
            let (g, w) = bill(&order[dead..]);
            proptest::prop_assert_eq!(
                state.treasuries[&TileId(0)],
                Treasury { gold: have_g - g, wheat: have_w - w }
            );
            proptest::prop_assert_eq!(
                state.stats.lost.get(&Faction::Red).copied().unwrap_or(0),
                dead as u32
            );
        }
    }

    /// Sum of the gold that `EndTurn` events credited to `capital`'s treasury (spending and
    /// upkeep, which are negative, excluded).
    fn credited_gold(events: &[Event], capital: TileId) -> i64 {
        events
            .iter()
            .filter_map(|e| match *e {
                Event::TreasuryChanged {
                    capital: c, gold, ..
                } if c == capital && gold > 0 => Some(gold),
                _ => None,
            })
            .sum()
    }

    #[test]
    fn r_stat_01_all_time_gold_counts_income_and_town_gold_once() {
        let (board, mut state) = two_player_flower();
        state.tile_mut(TileId(1)).cover = Cover::Town;
        state.tile_mut(TileId(4)).cover = Cover::Town;
        set_treasury(&mut state, 0, 20, 20);
        set_treasury(&mut state, 5, 20, 20);
        place(&mut state, 2, UnitKind::Knight, Faction::Red, 0);
        let mut credited = std::collections::BTreeMap::new();
        for _ in 0..6 {
            // Spending never lowers all-time gold.
            apply(&mut state, &board, Command::BuildField { at: TileId(3) }).ok();
            let ending = state.current;
            let capital = if ending == Faction::Red { 0 } else { 5 };
            let events = apply(&mut state, &board, Command::EndTurn).unwrap();
            *credited.entry(ending).or_insert(0) += credited_gold(&events, TileId(capital));
        }
        // Per round: capital 1 gold + fed town 2 gold, for each faction, over three rounds.
        assert_eq!(credited[&Faction::Red], 9);
        assert_eq!(credited[&Faction::Yellow], 9);
        assert_eq!(state.stats.all_time_gold, credited);
        assert_eq!(state.stats.turns, 3);
        assert_eq!(state.turn, 3);
    }

    #[test]
    fn r_stat_01_starvation_is_a_loss_and_nobody_s_kill() {
        let (board, mut state) = two_player_flower();
        set_treasury(&mut state, 0, 0, 0);
        place(&mut state, 1, UnitKind::Knight, Faction::Red, 0);
        place(&mut state, 2, UnitKind::Knight, Faction::Red, 0);
        apply(&mut state, &board, Command::EndTurn).unwrap();
        // Income is 1 gold and 3 wheat: one knight starves, the other is paid.
        assert_eq!(state.stats.lost.get(&Faction::Red), Some(&1));
        assert!(state.stats.killed.is_empty());
        assert_eq!(state.stats.lost.get(&Faction::Yellow), None);
        // Yellow's turn does not touch Red's count; Red's next turn pays again without loss.
        apply(&mut state, &board, Command::EndTurn).unwrap();
        apply(&mut state, &board, Command::EndTurn).unwrap();
        assert_eq!(state.stats.lost.get(&Faction::Red), Some(&1));
        assert!(state.stats.killed.is_empty());
    }

    #[test]
    fn r_stat_01_turns_count_completed_rounds_only() {
        let (board, mut state) = two_player_flower();
        assert_eq!(state.stats.turns, 0);
        apply(&mut state, &board, Command::EndTurn).unwrap();
        assert_eq!(state.stats.turns, 0);
        apply(&mut state, &board, Command::EndTurn).unwrap();
        assert_eq!(state.stats.turns, 1);
        // A refused command changes no statistic.
        let before = state.stats.clone();
        assert!(apply(&mut state, &board, Command::BuildTown { at: TileId(5) }).is_err());
        assert_eq!(state.stats, before);
    }
}
