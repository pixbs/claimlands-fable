//! R-VIC-01 / R-VIC-02: the victory check. Runs once per `EndTurn`, after the ending faction's
//! economy (and forest growth, R-FOR-03) and before the turn passes (R-TURN-02).

use cl_model::Faction;

use crate::command::Event;
use crate::state::{GameState, VictoryRule};

/// R-VIC-02: `owned / land >= percent / 100`, compared in integers so no share is ever rounded.
/// A board without land has no majority.
fn holds_majority(owned: usize, land: usize, percent: u8) -> bool {
    land > 0 && (owned as u64) * 100 >= u64::from(percent) * land as u64
}

/// Decides whether the match ends with `ending`'s `EndTurn`, sets `state.winner` and returns the
/// `Victory` event when it does.
///
/// First the bookkeeping of R-VIC-02: `majority_streak[ending]` counts the consecutive own turns at
/// whose end `ending` owned at least `percent` of the land tiles while still owning a capital. It
/// grows by one when that holds and is removed (reset to zero) when it does not; other factions'
/// streaks are untouched, because a streak is sampled only at its owner's own `EndTurn`.
///
/// Then the winner: R-VIC-01 first — when exactly one faction in play still owns a capital, it
/// wins — and otherwise R-VIC-02, when `ending`'s streak has reached `turns`. A match where no
/// faction owns a capital has no R-VIC-01 winner. Only `ending` can win by R-VIC-02 here, so two
/// factions that both hold a majority (possible when `percent <= 50`) cannot win together: the
/// first to complete its streak at its own `EndTurn` wins and the match stops there.
pub(crate) fn check_victory(state: &mut GameState, ending: Faction) -> Option<Event> {
    let living = state.living_factions();
    let VictoryRule::Majority { percent, turns } = state.settings.victory;
    let land = state.land_count();
    let owned = state
        .tiles
        .iter()
        .filter(|t| t.terrain.is_land() && t.owner == Some(ending))
        .count();
    let streak = if living.contains(&ending) && holds_majority(owned, land, percent) {
        let streak = state
            .majority_streak
            .get(&ending)
            .copied()
            .unwrap_or(0)
            .saturating_add(1);
        state.majority_streak.insert(ending, streak);
        streak
    } else {
        state.majority_streak.remove(&ending);
        0
    };

    let winner = match living.as_slice() {
        [only] => Some(*only),
        _ => (streak > 0 && streak >= turns).then_some(ending),
    }?;
    state.winner = Some(winner);
    Some(Event::Victory { faction: winner })
}

#[cfg(test)]
#[allow(clippy::pedantic)]
mod tests {
    use cl_model::{Cover, Faction, GraphBoard, Terrain, TileId, TileState, WorldSnapshot};

    use super::*;
    use crate::apply::apply;
    use crate::command::{Command, RuleError};
    use crate::state::Settings;

    /// The flower with every tile land and unowned, `factions` in play and the given majority rule.
    fn flower(factions: &[Faction], percent: u8, turns: u8) -> (GraphBoard, GameState) {
        let world = WorldSnapshot {
            frequency: 2,
            seed: 0,
            tiles: vec![TileState::land(); 7],
        };
        let settings = Settings {
            factions: factions.to_vec(),
            victory: VictoryRule::Majority { percent, turns },
            ..Settings::default()
        };
        (GraphBoard::flower(), GameState::new(&world, settings, 3))
    }

    /// Gives `tiles` to `owner`; the first one becomes its capital with an empty treasury, so
    /// the economy has nothing to pay and no unit can starve.
    fn give(state: &mut GameState, owner: Faction, tiles: &[u32]) {
        for (i, &t) in tiles.iter().enumerate() {
            let tile = state.tile_mut(TileId(t));
            tile.owner = Some(owner);
            if i == 0 {
                tile.cover = Cover::Capital;
                tile.capital_born = Some(0);
            }
        }
        state
            .treasuries
            .insert(TileId(tiles[0]), Default::default());
    }

    fn end_turn(state: &mut GameState, board: &GraphBoard) -> Vec<Event> {
        apply(state, board, Command::EndTurn).unwrap()
    }

    fn victories(events: &[Event]) -> Vec<Faction> {
        events
            .iter()
            .filter_map(|e| match e {
                Event::Victory { faction } => Some(*faction),
                _ => None,
            })
            .collect()
    }

    #[test]
    fn r_vic_02_majority_compares_in_integers() {
        // 3 of 5 is exactly 60 %; 59 of 100 is not.
        assert!(holds_majority(3, 5, 60));
        assert!(!holds_majority(2, 5, 60));
        assert!(holds_majority(60, 100, 60));
        assert!(!holds_majority(59, 100, 60));
        // 2 of 3 is 66.67 %: 67 % fails although a float rounded to whole percent would pass.
        assert!(holds_majority(2, 3, 66));
        assert!(!holds_majority(2, 3, 67));
        // 4 of 7 (57.14 %) misses 58 %; 5 of 7 (71.43 %) reaches 71 % but not 72 %.
        assert!(!holds_majority(4, 7, 58));
        assert!(holds_majority(5, 7, 71));
        assert!(!holds_majority(5, 7, 72));
        assert!(holds_majority(7, 7, 100));
        assert!(!holds_majority(6, 7, 100));
        // No land: no majority, whatever the percent.
        assert!(!holds_majority(0, 0, 0));
        assert!(!holds_majority(0, 0, 60));
        // Large boards do not overflow.
        assert!(holds_majority(usize::MAX / 200, usize::MAX / 200, 100));
    }

    #[test]
    fn r_vic_02_streak_counts_own_turns_and_wins_on_the_last() {
        let (board, mut state) = flower(&[Faction::Red, Faction::Yellow], 60, 3);
        give(&mut state, Faction::Red, &[0, 1, 2, 3, 4]); // 5 of 7 = 71 %
        give(&mut state, Faction::Yellow, &[5]);
        for round in 1..=2u8 {
            assert!(victories(&end_turn(&mut state, &board)).is_empty());
            assert_eq!(state.majority_streak.get(&Faction::Red), Some(&round));
            // Yellow's own turn does not advance Red's streak.
            assert!(victories(&end_turn(&mut state, &board)).is_empty());
            assert_eq!(state.majority_streak.get(&Faction::Red), Some(&round));
            assert_eq!(state.majority_streak.get(&Faction::Yellow), None);
        }
        let events = end_turn(&mut state, &board);
        assert_eq!(victories(&events), vec![Faction::Red]);
        assert_eq!(
            events.last(),
            Some(&Event::Victory {
                faction: Faction::Red
            })
        );
        assert_eq!(state.winner, Some(Faction::Red));
        assert_eq!(state.majority_streak.get(&Faction::Red), Some(&3));
        // The match ends on Red's turn: no `TurnStarted`, the turn does not pass, and the round
        // Red did not finish is not counted.
        assert!(
            !events
                .iter()
                .any(|e| matches!(e, Event::TurnStarted { .. }))
        );
        assert_eq!(state.current, Faction::Red);
        assert_eq!(state.turn, 2);
        assert_eq!(state.stats.turns, 2);
    }

    #[test]
    fn r_vic_02_streak_resets_when_the_majority_is_lost_at_an_own_turn_end() {
        let (board, mut state) = flower(&[Faction::Red, Faction::Yellow], 60, 3);
        give(&mut state, Faction::Red, &[0, 1, 2, 3, 4]);
        give(&mut state, Faction::Yellow, &[5]);
        end_turn(&mut state, &board); // Red 1
        end_turn(&mut state, &board); // Yellow
        end_turn(&mut state, &board); // Red 2
        assert_eq!(state.majority_streak.get(&Faction::Red), Some(&2));
        end_turn(&mut state, &board); // Yellow
        // Red ends its next turn with 4 of 7 tiles (57 %): the streak resets.
        state.tile_mut(TileId(4)).owner = None;
        assert!(victories(&end_turn(&mut state, &board)).is_empty());
        assert_eq!(state.majority_streak.get(&Faction::Red), None);
        end_turn(&mut state, &board); // Yellow
        // Back above the line: the count restarts from one, so two more turns are not enough.
        state.tile_mut(TileId(4)).owner = Some(Faction::Red);
        for expected in 1..=2u8 {
            assert!(victories(&end_turn(&mut state, &board)).is_empty());
            assert_eq!(state.majority_streak.get(&Faction::Red), Some(&expected));
            end_turn(&mut state, &board);
        }
        assert_eq!(victories(&end_turn(&mut state, &board)), vec![Faction::Red]);
    }

    #[test]
    fn r_vic_02_a_dip_during_a_rival_turn_does_not_break_the_streak() {
        let (board, mut state) = flower(&[Faction::Red, Faction::Yellow], 60, 2);
        give(&mut state, Faction::Red, &[0, 1, 2, 3, 4]);
        give(&mut state, Faction::Yellow, &[5]);
        end_turn(&mut state, &board); // Red 1
        // Yellow holds tile 4 during its own turn, then loses it again before Red's turn ends.
        state.tile_mut(TileId(4)).owner = Some(Faction::Yellow);
        end_turn(&mut state, &board);
        state.tile_mut(TileId(4)).owner = Some(Faction::Red);
        assert_eq!(victories(&end_turn(&mut state, &board)), vec![Faction::Red]);
    }

    #[test]
    fn r_vic_02_exact_threshold_counts_and_one_tile_less_does_not() {
        // 10 land tiles in a path; 60 % is exactly 6 tiles.
        let edges: Vec<(u32, u32)> = (0..9).map(|i| (i, i + 1)).collect();
        let board = GraphBoard::from_edges(10, &edges);
        let world = WorldSnapshot {
            frequency: 2,
            seed: 0,
            tiles: vec![TileState::land(); 10],
        };
        let settings = Settings {
            victory: VictoryRule::Majority {
                percent: 60,
                turns: 1,
            },
            ..Settings::default()
        };
        let mut state = GameState::new(&world, settings, 1);
        give(&mut state, Faction::Red, &[0, 1, 2, 3, 4]);
        give(&mut state, Faction::Yellow, &[9]);
        assert!(victories(&end_turn(&mut state, &board)).is_empty());
        end_turn(&mut state, &board);
        state.tile_mut(TileId(5)).owner = Some(Faction::Red);
        assert_eq!(victories(&end_turn(&mut state, &board)), vec![Faction::Red]);
    }

    #[test]
    fn r_vic_02_sea_tiles_do_not_count_as_land() {
        // Tiles 5 and 6 are sea: Red's 3 of the 5 land tiles are 60 %.
        let (board, mut state) = flower(&[Faction::Red, Faction::Yellow], 60, 1);
        for t in [5, 6] {
            state.tile_mut(TileId(t)).terrain = Terrain::Sea;
        }
        give(&mut state, Faction::Red, &[0, 1, 2]);
        give(&mut state, Faction::Yellow, &[3]);
        assert_eq!(victories(&end_turn(&mut state, &board)), vec![Faction::Red]);
    }

    #[test]
    fn r_vic_02_two_majorities_in_one_round_the_first_to_complete_wins() {
        // At 50 % both factions hold a majority on a board split evenly; their streaks run side
        // by side and Red, earlier in the round, completes its two turns first.
        let edges: Vec<(u32, u32)> = (0..3).map(|i| (i, i + 1)).collect();
        let board = GraphBoard::from_edges(4, &edges);
        let world = WorldSnapshot {
            frequency: 2,
            seed: 0,
            tiles: vec![TileState::land(); 4],
        };
        let settings = Settings {
            victory: VictoryRule::Majority {
                percent: 50,
                turns: 2,
            },
            ..Settings::default()
        };
        let mut state = GameState::new(&world, settings, 1);
        give(&mut state, Faction::Red, &[0, 1]);
        give(&mut state, Faction::Yellow, &[3, 2]);
        assert!(victories(&end_turn(&mut state, &board)).is_empty());
        assert!(victories(&end_turn(&mut state, &board)).is_empty());
        assert_eq!(state.majority_streak.get(&Faction::Red), Some(&1));
        assert_eq!(state.majority_streak.get(&Faction::Yellow), Some(&1));
        let events = end_turn(&mut state, &board);
        assert_eq!(victories(&events), vec![Faction::Red]);
        assert_eq!(state.winner, Some(Faction::Red));
        // Yellow's streak, one short, stays as it was, and Yellow can no longer end a turn.
        assert_eq!(state.majority_streak.get(&Faction::Yellow), Some(&1));
        let before = state.clone();
        assert_eq!(
            apply(&mut state, &board, Command::EndTurn),
            Err(RuleError::GameOver)
        );
        assert_eq!(state, before);
    }

    #[test]
    fn r_vic_02_a_faction_without_a_capital_cannot_win_by_majority() {
        let (board, mut state) = flower(&[Faction::Red, Faction::Yellow, Faction::Green], 60, 1);
        give(&mut state, Faction::Red, &[0]);
        give(&mut state, Faction::Yellow, &[1]);
        for t in 2..=6 {
            state.tile_mut(TileId(t)).owner = Some(Faction::Green);
        }
        // Green owns 5 of 7 tiles but no capital; ending its turn starts no streak.
        state.current = Faction::Green;
        assert!(victories(&end_turn(&mut state, &board)).is_empty());
        assert_eq!(state.majority_streak.get(&Faction::Green), None);
        assert_eq!(state.winner, None);
    }

    #[test]
    fn r_vic_02_four_players_each_keep_their_own_streak() {
        let all = [Faction::Red, Faction::Yellow, Faction::Green, Faction::Blue];
        let (board, mut state) = flower(&all, 50, 3);
        give(&mut state, Faction::Red, &[0, 1, 2]);
        give(&mut state, Faction::Yellow, &[4]);
        give(&mut state, Faction::Green, &[5]);
        give(&mut state, Faction::Blue, &[6]);
        // Red holds 3 of 7 (43 %), short of 50 %, for one round.
        for f in all {
            assert_eq!(state.current, f);
            assert!(victories(&end_turn(&mut state, &board)).is_empty());
        }
        assert!(state.majority_streak.is_empty());
        // Red claims tile 3 (4 of 7) and keeps it: rounds 2 and 3 grow the streak, round 4 wins.
        state.tile_mut(TileId(3)).owner = Some(Faction::Red);
        for round in 1..=2u8 {
            for f in all {
                assert!(victories(&end_turn(&mut state, &board)).is_empty());
                if f == Faction::Red {
                    assert_eq!(state.majority_streak.get(&Faction::Red), Some(&round));
                }
            }
        }
        assert_eq!(
            state.majority_streak.keys().copied().collect::<Vec<_>>(),
            vec![Faction::Red]
        );
        assert_eq!(victories(&end_turn(&mut state, &board)), vec![Faction::Red]);
        assert_eq!(state.stats.turns, 3);
    }

    #[test]
    fn r_vic_01_last_faction_with_a_capital_wins_at_its_end_turn() {
        let (board, mut state) = flower(&[Faction::Red, Faction::Yellow], 100, 3);
        give(&mut state, Faction::Red, &[0, 1]);
        give(&mut state, Faction::Yellow, &[4, 5]);
        // Yellow's last capital is gone by the end of Red's turn (set directly here; the capture
        // itself is tested separately): Red wins as it ends the turn.
        state.tile_mut(TileId(4)).cover = Cover::None;
        state.treasuries.remove(&TileId(4));
        let events = end_turn(&mut state, &board);
        assert_eq!(victories(&events), vec![Faction::Red]);
        assert_eq!(state.winner, Some(Faction::Red));
        assert_eq!(state.current, Faction::Red);
        assert!(
            !events
                .iter()
                .any(|e| matches!(e, Event::TurnStarted { .. }))
        );
    }

    #[test]
    fn r_vic_01_capturing_the_last_rival_capital_wins_at_end_turn() {
        // Yellow's only territory is its capital on 4. Red's knight takes it (R-CAP-01); with no
        // tile left for a new capital the territory dissolves (R-CAP-02) and Yellow is out.
        let (board, mut state) = flower(&[Faction::Red, Faction::Yellow], 100, 3);
        give(&mut state, Faction::Red, &[0, 1]);
        give(&mut state, Faction::Yellow, &[4]);
        state.tile_mut(TileId(1)).unit = Some(crate::state::Unit {
            kind: cl_model::UnitKind::Knight,
            owner: Faction::Red,
            born: 0,
            acted: false,
        });
        apply(
            &mut state,
            &board,
            Command::MoveUnit {
                from: TileId(1),
                to: TileId(4),
            },
        )
        .unwrap();
        // The capture alone decides nothing: the check runs at `EndTurn`.
        assert_eq!(state.winner, None);
        assert_eq!(state.living_factions(), vec![Faction::Red]);
        let events = end_turn(&mut state, &board);
        assert_eq!(victories(&events), vec![Faction::Red]);
        assert_eq!(state.winner, Some(Faction::Red));
    }

    #[test]
    fn r_vic_01_a_win_on_the_last_turn_of_a_round_counts_the_round() {
        let (board, mut state) = flower(&[Faction::Red, Faction::Yellow], 100, 3);
        give(&mut state, Faction::Red, &[0, 1]);
        give(&mut state, Faction::Yellow, &[4, 5]);
        end_turn(&mut state, &board);
        // Yellow, last in the round, takes Red's only capital.
        state.tile_mut(TileId(0)).cover = Cover::None;
        let events = end_turn(&mut state, &board);
        assert_eq!(victories(&events), vec![Faction::Yellow]);
        assert_eq!(state.current, Faction::Yellow);
        assert_eq!(state.turn, 1);
        assert_eq!(state.stats.turns, 1);
    }

    #[test]
    fn r_vic_01_needs_every_rival_eliminated_in_a_four_player_game() {
        let all = [Faction::Red, Faction::Yellow, Faction::Green, Faction::Blue];
        let (board, mut state) = flower(&all, 100, 1);
        give(&mut state, Faction::Red, &[0]);
        give(&mut state, Faction::Yellow, &[1]);
        give(&mut state, Faction::Green, &[3]);
        give(&mut state, Faction::Blue, &[5]);
        // Red eliminates Yellow mid-round: the match goes on and Yellow is skipped.
        state.tile_mut(TileId(1)).cover = Cover::None;
        let events = end_turn(&mut state, &board);
        assert!(victories(&events).is_empty());
        assert_eq!(state.current, Faction::Green);
        // Green eliminates Blue, the last faction of the round: still two capitals left.
        state.tile_mut(TileId(5)).cover = Cover::None;
        let events = end_turn(&mut state, &board);
        assert!(victories(&events).is_empty());
        assert_eq!(state.current, Faction::Red);
        assert_eq!(state.turn, 1);
        // Red takes Green's capital and wins at once.
        state.tile_mut(TileId(3)).cover = Cover::None;
        assert_eq!(victories(&end_turn(&mut state, &board)), vec![Faction::Red]);
    }

    #[test]
    fn r_vic_01_a_rival_left_alone_wins_even_when_the_ending_faction_lost_its_capital() {
        // The ending faction owns no capital (no play reaches this today; the check is defensive):
        // the only faction with a capital wins.
        let (board, mut state) = flower(&[Faction::Red, Faction::Yellow], 60, 3);
        give(&mut state, Faction::Red, &[0, 1]);
        give(&mut state, Faction::Yellow, &[5]);
        state.tile_mut(TileId(0)).cover = Cover::None;
        assert_eq!(
            victories(&end_turn(&mut state, &board)),
            vec![Faction::Yellow]
        );
        assert_eq!(state.winner, Some(Faction::Yellow));
    }

    #[test]
    fn r_vic_01_no_capital_left_anywhere_has_no_winner() {
        let (board, mut state) = flower(&[Faction::Red, Faction::Yellow], 60, 1);
        for t in 0..=6 {
            state.tile_mut(TileId(t)).owner = Some(Faction::Red);
        }
        assert!(victories(&end_turn(&mut state, &board)).is_empty());
        assert_eq!(state.winner, None);
    }

    #[test]
    fn r_vic_01_takes_precedence_over_a_majority_win() {
        // Yellow alone owns a capital, Red the ending faction completes a majority streak: the
        // R-VIC-01 winner is reported, once.
        let (board, mut state) = flower(&[Faction::Red, Faction::Yellow], 50, 1);
        give(&mut state, Faction::Red, &[0, 1, 2, 3]);
        give(&mut state, Faction::Yellow, &[5]);
        state.tile_mut(TileId(0)).cover = Cover::None;
        let events = end_turn(&mut state, &board);
        assert_eq!(victories(&events), vec![Faction::Yellow]);
    }

    #[test]
    fn r_vic_01_02_game_over_refuses_every_command_and_keeps_the_state() {
        let (board, mut state) = flower(&[Faction::Red, Faction::Yellow], 60, 1);
        give(&mut state, Faction::Red, &[0, 1, 2, 3, 4]);
        give(&mut state, Faction::Yellow, &[5]);
        state.treasuries.insert(
            TileId(0),
            crate::state::Treasury {
                gold: 100,
                wheat: 100,
            },
        );
        state.tile_mut(TileId(1)).unit = Some(crate::state::Unit {
            kind: cl_model::UnitKind::Pawn,
            owner: Faction::Red,
            born: 0,
            acted: false,
        });
        assert_eq!(victories(&end_turn(&mut state, &board)), vec![Faction::Red]);
        let before = state.clone();
        for cmd in [
            Command::EndTurn,
            Command::BuildField { at: TileId(2) },
            Command::BuildTown { at: TileId(2) },
            Command::RecruitPawn { at: TileId(3) },
            Command::Upgrade { at: TileId(1) },
            Command::MoveUnit {
                from: TileId(1),
                to: TileId(2),
            },
        ] {
            assert_eq!(apply(&mut state, &board, cmd), Err(RuleError::GameOver));
            assert_eq!(state, before);
        }
        assert!(crate::reachable(&state, &board, TileId(1)).is_empty());
    }

    /// A 5 × 5 hex lattice (each tile touches right, down and down-right), all land and unowned,
    /// with one capital per faction in play in the corners and the centre, each funded so units
    /// can be recruited and upgraded.
    fn lattice(players: usize, percent: u8, turns: u8) -> (GraphBoard, GameState) {
        const SIDE: u32 = 5;
        let mut edges = Vec::new();
        for r in 0..SIDE {
            for c in 0..SIDE {
                let id = r * SIDE + c;
                if c + 1 < SIDE {
                    edges.push((id, id + 1));
                }
                if r + 1 < SIDE {
                    edges.push((id, id + SIDE));
                    if c + 1 < SIDE {
                        edges.push((id, id + SIDE + 1));
                    }
                }
            }
        }
        let n = (SIDE * SIDE) as usize;
        let board = GraphBoard::from_edges(n, &edges);
        let world = WorldSnapshot {
            frequency: 2,
            seed: 0,
            tiles: vec![TileState::land(); n],
        };
        let all = [Faction::Red, Faction::Yellow, Faction::Green, Faction::Blue];
        let settings = Settings {
            factions: all[..players].to_vec(),
            victory: VictoryRule::Majority { percent, turns },
            ..Settings::default()
        };
        let mut state = GameState::new(&world, settings, 7);
        for (f, (capital, next)) in all[..players]
            .iter()
            .zip([(0, 1), (24, 23), (4, 3), (20, 21)])
        {
            give(&mut state, *f, &[capital, next]);
            state.treasuries.insert(
                TileId(capital),
                crate::state::Treasury {
                    gold: 60,
                    wheat: 30,
                },
            );
        }
        (board, state)
    }

    /// Picks a command from a random tag and two random numbers. Most tags choose among the
    /// current faction's own options (a listed move, an own tile to build or recruit on) so play
    /// advances to captures and eliminations; tag 7 sends arbitrary tiles to exercise refusals.
    fn command(state: &GameState, board: &GraphBoard, tag: u8, a: u32, b: u32) -> Command {
        let own: Vec<TileId> = state
            .ids()
            .filter(|&t| state.tile(t).owner == Some(state.current))
            .collect();
        let pick = |n: u32| own.get(n as usize % own.len().max(1)).copied();
        let moves: Vec<Command> = own
            .iter()
            .flat_map(|&from| {
                crate::reachable(state, board, from)
                    .into_iter()
                    .map(move |(to, _)| Command::MoveUnit { from, to })
            })
            .collect();
        let tile = |c: fn(TileId) -> Command| pick(a).map_or(Command::EndTurn, c);
        match tag % 10 {
            0..=3 if !moves.is_empty() => moves[a as usize % moves.len()],
            0..=4 => tile(|at| Command::RecruitPawn { at }),
            5 => tile(|at| Command::Upgrade { at }),
            6 => tile(|at| Command::BuildField { at }),
            7 => match b % 3 {
                0 => Command::MoveUnit {
                    from: TileId(a),
                    to: TileId(b),
                },
                1 => Command::BuildTown { at: TileId(a) },
                _ => Command::Upgrade { at: TileId(b) },
            },
            _ => Command::EndTurn,
        }
    }

    proptest::proptest! {
        #![proptest_config(proptest::prelude::ProptestConfig::with_cases(256))]

        /// R-VIC-01 / R-VIC-02 through real play: over random command sequences, at most one
        /// `Victory` is ever reported, only by an `EndTurn` and as its last event; the winner
        /// never changes once set; only the ending faction's `majority_streak` changes, and only
        /// at `EndTurn`; after the win every command is refused with the state unchanged.
        #[test]
        fn r_vic_01_02_random_commands_never_produce_two_winners(
            players in 2usize..=4,
            // Half the cases make the majority unreachable short of total conquest, so matches
            // also run long enough to end by elimination (R-VIC-01).
            percent in proptest::prop_oneof![1u8..=100, proptest::strategy::Just(100u8)],
            turns in 1u8..=3,
            cmds in proptest::collection::vec((0u8..10, 0u32..1000, 0u32..26), 1..600),
        ) {
            let (board, mut state) = lattice(players, percent, turns);
            let mut victories_seen = 0;
            for (tag, a, b) in cmds {
                let cmd = command(&state, &board, tag, a, b);
                let before = state.clone();
                match apply(&mut state, &board, cmd) {
                    Ok(events) => {
                        proptest::prop_assert!(before.winner.is_none());
                        let won = victories(&events);
                        victories_seen += won.len();
                        proptest::prop_assert!(victories_seen <= 1);
                        if cmd != Command::EndTurn {
                            proptest::prop_assert!(won.is_empty());
                            proptest::prop_assert_eq!(&state.majority_streak, &before.majority_streak);
                            proptest::prop_assert_eq!(state.winner, None);
                            continue;
                        }
                        for f in &state.settings.factions {
                            if *f != before.current {
                                proptest::prop_assert_eq!(
                                    state.majority_streak.get(f),
                                    before.majority_streak.get(f)
                                );
                            }
                        }
                        match won.first() {
                            Some(&w) => {
                                proptest::prop_assert_eq!(state.winner, Some(w));
                                proptest::prop_assert_eq!(events.last(), Some(&Event::Victory { faction: w }));
                                let passed = events.iter().any(|e| matches!(e, Event::TurnStarted { .. }));
                                proptest::prop_assert!(!passed);
                                proptest::prop_assert_eq!(state.current, before.current);
                                let streak = state.majority_streak.get(&w).copied().unwrap_or(0);
                                proptest::prop_assert!(
                                    state.living_factions() == vec![w]
                                        || (w == before.current && streak >= turns)
                                );
                            }
                            None => {
                                proptest::prop_assert_eq!(state.winner, None);
                                proptest::prop_assert!(state.living_factions().len() != 1);
                            }
                        }
                    }
                    Err(e) => {
                        proptest::prop_assert_eq!(&state, &before);
                        if before.winner.is_some() {
                            proptest::prop_assert_eq!(e, RuleError::GameOver);
                        } else {
                            proptest::prop_assert_ne!(e, RuleError::GameOver);
                        }
                    }
                }
            }
        }
    }

    proptest::proptest! {
        #![proptest_config(proptest::prelude::ProptestConfig::with_cases(256))]

        /// R-VIC-01 / R-VIC-02: over random ownership changes between turns, at most one
        /// `Victory` is ever reported; the winner it names is the faction `winner` holds from
        /// then on, it is a faction in play, and every later command is refused with the state
        /// unchanged.
        #[test]
        fn r_vic_01_02_winner_once_set_is_stable_and_unique(
            players in 2usize..=4,
            percent in 1u8..=100,
            turns in 1u8..=4,
            steps in proptest::collection::vec(
                (0u32..7, proptest::option::of(0usize..4), proptest::bool::weighted(0.1)),
                1..60,
            ),
        ) {
            let all = [Faction::Red, Faction::Yellow, Faction::Green, Faction::Blue];
            let (board, mut state) = flower(&all[..players], percent, turns);
            // Each faction starts with one ring tile as its capital.
            for (i, f) in all[..players].iter().enumerate() {
                give(&mut state, *f, &[1 + i as u32]);
            }
            let mut winner = None;
            for (tile, owner, raze) in steps {
                // Between turns, the board changes as captures and claims would change it.
                let t = state.tile_mut(TileId(tile));
                if t.cover != Cover::Capital || raze {
                    t.owner = owner.filter(|o| *o < players).map(|o| all[o]);
                    t.cover = Cover::None;
                    t.capital_born = None;
                }
                let before = state.clone();
                match apply(&mut state, &board, Command::EndTurn) {
                    Ok(events) => {
                        proptest::prop_assert!(winner.is_none());
                        let won = victories(&events);
                        proptest::prop_assert!(won.len() <= 1);
                        if let Some(&w) = won.first() {
                            proptest::prop_assert!(all[..players].contains(&w));
                            // The winner meets R-VIC-01 or, as the ending faction, R-VIC-02.
                            let streak = state.majority_streak.get(&w).copied().unwrap_or(0);
                            proptest::prop_assert!(
                                state.living_factions() == vec![w]
                                    || (w == before.current && streak >= turns)
                            );
                            proptest::prop_assert_eq!(events.last(), Some(&Event::Victory { faction: w }));
                            winner = Some(w);
                        }
                        proptest::prop_assert_eq!(state.winner, winner);
                    }
                    Err(e) => {
                        proptest::prop_assert_eq!(e, RuleError::GameOver);
                        proptest::prop_assert!(winner.is_some());
                        proptest::prop_assert_eq!(&state, &before);
                    }
                }
            }
        }
    }
}
