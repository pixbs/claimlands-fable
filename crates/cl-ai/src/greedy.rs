//! Tier 2: the legal command whose result is worth most now (`docs/design/ai.md`).

use std::collections::BTreeMap;

use cl_model::{Board, TileId};
use cl_rules::{Command, GameState, apply, legal_commands};

use crate::eval::{Class, Model, combine, own, reshapes, rivals, value};
use crate::{Policy, Profile, TurnStream, is_attack};

/// Most commands tier 2 issues in one turn before it ends the turn. Every command but `EndTurn`
/// spends gold or a unit's move, so a turn is finite anyway; the cap bounds the time a turn takes
/// on the largest boards (`docs/design/ai.md`, "Budget").
pub const MAX_GREEDY_COMMANDS_PER_TURN: usize = 64;

/// Tier 2: scores every legal command by the value of the position it leads to and plays the
/// best, one command at a time, until no command beats ending the turn.
///
/// A command's score is the value of the state `apply` leaves minus the value of the state now
/// ([`crate::weights`] lists the terms: land, the forecast of the next income, units, own units
/// and capitals rivals can reach, idle units, and — weighted by hostility — what rivals lose).
/// Ending the turn scores zero, so the turn ends when no command scores above zero, after
/// [`MAX_GREEDY_COMMANDS_PER_TURN`] commands, or once the match is over.
///
/// Hostility also filters: at 0 the policy never attacks (a move onto another faction's unit or
/// capital), at 100 it plays the best attack whenever one is legal, whatever it scores.
///
/// Ties go to the turn's own [`cl_noise::Mulberry32`], restarted each turn as in
/// [`crate::RandomLegal`], so choices are deterministic and depend only on the current turn.
#[derive(Debug, Clone)]
pub struct Greedy {
    stream: TurnStream,
    /// Profile the policy was built from.
    pub profile: Profile,
}

impl Greedy {
    /// A tier-2 policy whose tie-breaking generators derive from `seed`.
    pub fn new(profile: Profile, seed: u32) -> Self {
        Self {
            stream: TurnStream::new(seed),
            profile,
        }
    }

    /// Every legal command but `EndTurn` that hostility allows, with its score, in the order of
    /// [`legal_commands`]. Empty when only `EndTurn` is left or the match is over.
    ///
    /// Commands of one class (a field or town in one territory, a pawn on equivalent tiles, a unit
    /// stepping onto equivalent tiles of its territory) lead to positions of equal value, so only
    /// the first of each class is applied and the rest take its score. Moves that claim a tile or
    /// take a rival unit share one model per destination. A property test compares this with
    /// applying and valuing every command from scratch.
    pub fn scores(&self, state: &GameState, board: &dyn Board) -> Vec<(Command, i64)> {
        self.score_with(state, board, true)
    }

    /// [`Greedy::scores`] with every command applied and its result valued from scratch.
    #[cfg(test)]
    fn exact_scores(&self, state: &GameState, board: &dyn Board) -> Vec<(Command, i64)> {
        self.score_with(state, board, false)
    }

    fn score_with(
        &self,
        state: &GameState,
        board: &dyn Board,
        by_class: bool,
    ) -> Vec<(Command, i64)> {
        let hostility = self.profile.hostility;
        let legal = legal_commands(state, board);
        let attack_wanted = hostility >= 100 && legal.iter().any(|&c| is_attack(state, c));
        let me = state.current;
        let model = Model::new(state, board, me);
        let rivals_now = rivals(state, me);
        let now = combine(own(state, &model), rivals_now, hostility);
        let mut by_class_score: BTreeMap<Class, i64> = BTreeMap::new();
        let mut by_destination: BTreeMap<TileId, (Model, i64)> = BTreeMap::new();
        let mut out = Vec::new();
        for cmd in legal {
            let attack = is_attack(state, cmd);
            if cmd == Command::EndTurn || (hostility == 0 && attack) || (attack_wanted && !attack) {
                continue;
            }
            let class = if by_class {
                model.class(state, cmd)
            } else {
                None
            };
            if let Some(&score) = class.as_ref().and_then(|c| by_class_score.get(c)) {
                out.push((cmd, score));
                continue;
            }
            let mut next = state.clone();
            // `legal_commands` lists only commands `apply` accepts; skipping a refusal keeps the
            // policy legal even if the two ever disagreed.
            if apply(&mut next, board, cmd).is_err() {
                continue;
            }
            // A command that leaves owners as they are leaves the model and the rivals' terms as
            // they are too. A command that reshapes them is a move, and which unit moves does not
            // change the owners, covers and rival units it leaves: those depend on the destination
            // alone, so its model and rivals' terms are built once per destination (both tested
            // against the full valuation `exact_scores` runs).
            let after = match cmd {
                _ if !by_class => value(&next, &Model::new(&next, board, me), hostility),
                Command::MoveUnit { to, .. } if reshapes(state, cmd) => {
                    let (reshaped, rivals_after) = by_destination
                        .entry(to)
                        .or_insert_with(|| (Model::new(&next, board, me), rivals(&next, me)));
                    combine(own(&next, reshaped), *rivals_after, hostility)
                }
                _ => combine(own(&next, &model), rivals_now, hostility),
            };
            let score = after - now;
            if let Some(class) = class {
                by_class_score.insert(class, score);
            }
            out.push((cmd, score));
        }
        out
    }
}

impl Policy for Greedy {
    fn choose(&mut self, state: &GameState, board: &dyn Board) -> Command {
        if state.winner.is_some() || self.stream.get(state).commands >= MAX_GREEDY_COMMANDS_PER_TURN
        {
            return Command::EndTurn;
        }
        let scores = self.scores(state, board);
        let Some(best) = scores.iter().map(|&(_, s)| s).max() else {
            return Command::EndTurn;
        };
        // At hostility 100 the candidates are attacks only, whenever one is legal, and one is
        // played whatever it scores.
        let must_attack =
            self.profile.hostility >= 100 && scores.iter().any(|&(c, _)| is_attack(state, c));
        if best <= 0 && !must_attack {
            return Command::EndTurn;
        }
        let tied: Vec<Command> = scores
            .into_iter()
            .filter(|&(_, s)| s == best)
            .map(|(c, _)| c)
            .collect();
        let turn = self.stream.get(state);
        turn.commands += 1;
        if tied.len() == 1 {
            return tied[0];
        }
        // `next_f64` is below 1, so the index truncates to at most `tied.len() - 1`.
        tied[(turn.rng.next_f64() * tied.len() as f64) as usize]
    }
}

#[cfg(test)]
#[allow(clippy::pedantic)]
mod tests {
    use std::collections::BTreeSet;

    use cl_model::{Cover, Faction, GraphBoard, TileId, UnitKind};
    use proptest::prelude::*;

    use super::*;
    use crate::testkit::{SIDE, arb_state, capital, land, line, mv, own, put, torus};
    use crate::weights;

    fn greedy(hostility: u8) -> Greedy {
        Greedy::new(
            Profile {
                hostility,
                intelligence: 2,
            },
            7,
        )
    }

    fn score(scores: &[(Command, i64)], cmd: Command) -> Option<i64> {
        scores.iter().find(|&&(c, _)| c == cmd).map(|&(_, s)| s)
    }

    /// A row of `n` tiles; Red owns `0..=last` with its capital on 0.
    fn red_row(n: u32, last: u32, gold: i64, wheat: i64) -> (GraphBoard, GameState) {
        let mut state = land(n as usize, false);
        own(&mut state, Faction::Red, 0..=last);
        capital(&mut state, 0, gold, wheat);
        (line(n), state)
    }

    /// What `points` of own value add to a score.
    fn own_points(points: i64) -> i64 {
        points * weights::NEUTRAL_HOSTILITY
    }

    #[test]
    fn tier_2_claims_a_free_tile_and_then_ends_the_turn() {
        // Tiles claimed: the pawn on 3 can claim 4; moves inside the territory change nothing.
        let (board, mut state) = red_row(10, 3, 0, 10);
        put(&mut state, 3, UnitKind::Pawn, Faction::Red);
        let scores = greedy(50).scores(&state, &board);
        assert_eq!(
            score(&scores, mv(3, 4)),
            Some(own_points(weights::TILE + weights::WHEAT_INCOME))
        );
        for to in 0..3 {
            assert_eq!(score(&scores, mv(3, to)), Some(0));
        }
        let mut policy = greedy(50);
        let cmd = policy.choose(&state, &board);
        assert_eq!(cmd, mv(3, 4));
        apply(&mut state, &board, cmd).unwrap();
        assert_eq!(policy.choose(&state, &board), Command::EndTurn);
    }

    #[test]
    fn tier_2_builds_a_town_only_where_its_wheat_is() {
        // Income: nine tiles grow 9 wheat, enough to feed a town for good: +2 gold a turn.
        let (board, state) = red_row(12, 8, 2, 0);
        let scores = greedy(50).scores(&state, &board);
        let town = score(&scores, Command::BuildTown { at: TileId(4) }).unwrap();
        assert_eq!(
            town,
            own_points(2 * weights::GOLD_INCOME - 4 * weights::WHEAT_INCOME - 2 * weights::GOLD)
        );
        let best = scores.iter().map(|&(_, s)| s).max().unwrap();
        assert_eq!(best, town, "{scores:?}");
        let mut policy = greedy(50);
        assert!(matches!(
            policy.choose(&state, &board),
            Command::BuildTown { .. }
        ));
        // Two tiles grow 1 wheat once one is a town: it would starve, and it costs a wheat.
        let (board, state) = red_row(12, 1, 2, 0);
        let town = score(
            &greedy(50).scores(&state, &board),
            Command::BuildTown { at: TileId(1) },
        );
        assert!(town.unwrap() < 0, "{town:?}");
    }

    #[test]
    fn tier_2_does_not_recruit_a_pawn_its_territory_cannot_feed() {
        // The capital, two empty tiles and a forest grow 3 wheat; three pawns eat 3. A fourth
        // pawn drains a wheat a turn; with no wheat in store the upkeep also falls a wheat short
        // (R-UNIT-03).
        let recruit = |wheat: i64| {
            let (board, mut state) = red_row(6, 3, 10, wheat);
            state.tile_mut(TileId(3)).cover = Cover::Forest;
            for at in 1..=3 {
                put(&mut state, at, UnitKind::Pawn, Faction::Red);
                state.tile_mut(TileId(at)).unit.as_mut().unwrap().acted = true;
            }
            score(
                &greedy(50).scores(&state, &board),
                Command::RecruitPawn { at: TileId(0) },
            )
            .unwrap()
        };
        assert_eq!(recruit(0), recruit(5) - own_points(weights::DEFICIT));
        assert!(recruit(0) < 0);
        // With wheat in store nothing starves yet, but the lasting shortfall of a wheat a turn
        // outweighs the pawn: it is worth its value less the 4 gold it costs (one plus one per
        // unit in the territory, R-UNIT-01) less the drain.
        let cost = weights::treasury_gold(10) - weights::treasury_gold(6);
        assert_eq!(
            recruit(5),
            own_points(weights::unit(UnitKind::Pawn) - cost - weights::WHEAT_DRAIN)
        );
    }

    #[test]
    fn tier_2_moves_a_threatened_unit_out_of_reach() {
        // Units threatened: Yellow's warrior on 7 can take the pawn on 6 next turn, and nothing
        // else of Red's.
        let (board, mut state) = red_row(14, 6, 0, 20);
        own(&mut state, Faction::Yellow, 7..=12);
        capital(&mut state, 12, 0, 0);
        put(&mut state, 6, UnitKind::Pawn, Faction::Red);
        put(&mut state, 7, UnitKind::Warrior, Faction::Yellow);
        let scores = greedy(50).scores(&state, &board);
        let safe = own_points(weights::unit(UnitKind::Pawn) * weights::THREATENED_PERCENT / 100);
        for to in 2..=5 {
            assert_eq!(score(&scores, mv(6, to)), Some(safe), "to {to}");
        }
        // A warrior there is safe from the warrior, so it stays.
        put(&mut state, 6, UnitKind::Warrior, Faction::Red);
        let policy = greedy(50);
        assert!(
            policy
                .scores(&state, &board)
                .iter()
                .all(|&(c, s)| s <= 0 || matches!(c, Command::Upgrade { .. })),
        );
    }

    #[test]
    fn tier_2_guards_a_capital_a_rival_warrior_can_reach() {
        // Capital safety: Yellow's warrior on 3 can enter Red's capital on 2. A Red warrior on
        // it keeps the warrior out (R-UNIT-06); a pawn would only be taken.
        let board = line(9);
        let mut state = land(9, false);
        own(&mut state, Faction::Red, 0..=2);
        capital(&mut state, 2, 8, 10);
        own(&mut state, Faction::Yellow, 3..=8);
        capital(&mut state, 8, 0, 0);
        put(&mut state, 3, UnitKind::Warrior, Faction::Yellow);
        put(&mut state, 0, UnitKind::Warrior, Faction::Red);
        let scores = greedy(50).scores(&state, &board);
        assert_eq!(
            score(&scores, mv(0, 2)),
            Some(own_points(weights::capital_exposed(8)))
        );
        assert_eq!(score(&scores, mv(0, 1)), Some(0));
        put(&mut state, 0, UnitKind::Pawn, Faction::Red);
        let scores = greedy(50).scores(&state, &board);
        assert!(score(&scores, mv(0, 2)).unwrap() < 0, "{scores:?}");
    }

    #[test]
    fn tier_2_walks_an_idle_unit_towards_the_border() {
        // Idle units: the pawn on 0 is 15 steps from the border tile 15; four steps closer cost
        // four idle steps less.
        let (board, mut state) = red_row(20, 15, 0, 30);
        put(&mut state, 0, UnitKind::Pawn, Faction::Red);
        let scores = greedy(50).scores(&state, &board);
        for to in 1..=4 {
            assert_eq!(
                score(&scores, mv(0, to)),
                Some(own_points(i64::from(to) * weights::IDLE_STEP))
            );
        }
        assert_eq!(greedy(50).choose(&state, &board), mv(0, 4));
    }

    /// Red's warrior on 3 can take Yellow's pawn on 4; Red has nothing else worth doing.
    fn capture() -> (GraphBoard, GameState, Command) {
        let (board, mut state) = red_row(10, 3, 0, 20);
        own(&mut state, Faction::Yellow, 4..=8);
        capital(&mut state, 8, 0, 0);
        put(&mut state, 3, UnitKind::Warrior, Faction::Red);
        put(&mut state, 4, UnitKind::Pawn, Faction::Yellow);
        (board, state, mv(3, 4))
    }

    #[test]
    fn tier_2_hostility_weights_what_a_capture_takes_from_the_rival() {
        let (board, state, take) = capture();
        let at = |h| score(&greedy(h).scores(&state, &board), take).unwrap();
        let rival_loss = weights::TILE + weights::unit(UnitKind::Pawn);
        for h in [1, 20, 50, 80, 99] {
            assert_eq!(
                at(h) - at(1),
                (i64::from(h) - 1) * rival_loss,
                "hostility {h}"
            );
        }
        assert!(at(1) > 0);
    }

    #[test]
    fn tier_2_counts_the_gold_a_capital_capture_takes_from_the_rival() {
        // Red's warrior on 3 can take Yellow's capital on 4, which moves into 5–8 (R-CAP-02);
        // the capture hands Red a quarter of Yellow's gold (R-CAP-01). What Yellow loses beyond
        // the tile is that gold, weighted by hostility.
        let take = |gold: i64, hostility: u8| {
            let (board, mut state) = red_row(10, 3, 0, 20);
            own(&mut state, Faction::Yellow, 4..=8);
            capital(&mut state, 4, gold, 0);
            put(&mut state, 3, UnitKind::Warrior, Faction::Red);
            score(&greedy(hostility).scores(&state, &board), mv(3, 4)).unwrap()
        };
        let share = 40 * cl_rules::constants::CAPTURE_GOLD_PERCENT / 100;
        let gold_lost = weights::treasury_gold(40) - weights::treasury_gold(40 - share);
        for h in [1, 50, 100] {
            assert_eq!(
                (take(40, h) - take(0, h)) - (take(40, 1) - take(0, 1)),
                (i64::from(h) - 1) * gold_lost,
                "hostility {h}"
            );
        }
    }

    #[test]
    fn tier_2_with_hostility_0_never_attacks() {
        let (board, state, take) = capture();
        let mut policy = greedy(0);
        let scores = policy.scores(&state, &board);
        assert!(
            scores.iter().all(|&(c, _)| !is_attack(&state, c)),
            "{scores:?}"
        );
        assert!(scores.iter().any(|&(c, _)| c == mv(3, 2)));
        assert_ne!(policy.choose(&state, &board), take);
    }

    #[test]
    fn tier_2_with_hostility_100_always_plays_an_attack_when_one_is_legal() {
        // With gold for a town, too, only attacks are candidates.
        let (board, mut state, take) = capture();
        state.treasuries.get_mut(&TileId(0)).unwrap().gold = 30;
        let scores = greedy(100).scores(&state, &board);
        assert!(!scores.is_empty());
        assert!(
            scores.iter().all(|&(c, _)| is_attack(&state, c)),
            "{scores:?}"
        );
        assert_eq!(greedy(100).choose(&state, &board), take);
    }

    #[test]
    fn tier_2_values_eliminating_a_rival_above_moving_its_capital() {
        // Yellow's only territory is its capital on 4: taking it dissolves Yellow (R-CAP-02).
        // With two more tiles the capital moves instead, and only a tile changes hands.
        let take = |last: u32| {
            let (board, mut state) = red_row(8, 3, 0, 20);
            own(&mut state, Faction::Yellow, 4..=last);
            capital(&mut state, 4, 0, 0);
            put(&mut state, 3, UnitKind::Warrior, Faction::Red);
            score(&greedy(50).scores(&state, &board), mv(3, 4)).unwrap()
        };
        assert_eq!(take(4) - take(6), weights::RIVAL_CAPITAL * i64::from(50u8));
    }

    #[test]
    fn tier_2_ends_the_turn_when_nothing_beats_it_and_once_the_match_is_over() {
        // Only moves inside a territory with no border and no rival: all score zero.
        let board = line(4);
        let mut state = land(4, false);
        own(&mut state, Faction::Red, 0..=3);
        capital(&mut state, 0, 0, 10);
        put(&mut state, 1, UnitKind::Pawn, Faction::Red);
        let mut policy = greedy(50);
        assert!(policy.scores(&state, &board).iter().all(|&(_, s)| s == 0));
        assert_eq!(policy.choose(&state, &board), Command::EndTurn);
        state.winner = Some(Faction::Red);
        assert_eq!(policy.choose(&state, &board), Command::EndTurn);
    }

    #[test]
    fn tier_2_breaks_ties_with_its_own_stream() {
        // One gold: a pawn on any of the tiles 4–8, which border-steps and threats do not tell
        // apart, beats a field.
        let (board, state) = red_row(12, 8, 1, 0);
        let pick = |seed| {
            let mut policy = Greedy::new(
                Profile {
                    hostility: 50,
                    intelligence: 2,
                },
                seed,
            );
            policy.choose(&state, &board)
        };
        let picks: BTreeSet<_> = (0..40).map(|s| format!("{:?}", pick(s))).collect();
        let expected: BTreeSet<_> = (4..=8)
            .map(|at| format!("{:?}", Command::RecruitPawn { at: TileId(at) }))
            .collect();
        assert_eq!(picks, expected);
        assert_eq!(pick(3), pick(3));
        assert_eq!(
            state.rng,
            land(12, false).rng,
            "the match generator is untouched"
        );
    }

    #[test]
    fn tier_2_issues_at_most_its_cap_of_commands_per_turn() {
        // A rich territory of 300 tiles would recruit and build for longer than the cap.
        // Yellow keeps a capital on 301, so the turn end decides nothing (R-VIC-01).
        let (board, mut state) = red_row(302, 299, 100_000, 100_000);
        own(&mut state, Faction::Yellow, [301]);
        capital(&mut state, 301, 0, 0);
        let mut policy = greedy(50);
        let mut issued = 0;
        loop {
            let cmd = policy.choose(&state, &board);
            apply(&mut state, &board, cmd).unwrap();
            if cmd == Command::EndTurn {
                break;
            }
            issued += 1;
        }
        assert_eq!(issued, MAX_GREEDY_COMMANDS_PER_TURN);
        // The count starts again with the faction's next turn, after Yellow's.
        apply(&mut state, &board, Command::EndTurn).unwrap();
        assert_eq!(state.current, Faction::Red);
        assert_ne!(policy.choose(&state, &board), Command::EndTurn);
    }

    proptest! {
        #![proptest_config(ProptestConfig::with_cases(128))]

        #[test]
        fn scores_by_class_equal_scores_of_every_command_applied(
            state in arb_state(),
            hostility in prop_oneof![Just(0u8), Just(50), Just(100), 0u8..=100],
        ) {
            let board = torus(SIDE);
            let policy = greedy(hostility);
            prop_assert_eq!(policy.scores(&state, &board), policy.exact_scores(&state, &board));
        }

        #[test]
        fn tier_2_only_chooses_legal_commands_that_hostility_allows(
            state in arb_state(),
            hostility in prop_oneof![Just(0u8), Just(100), 0u8..=100],
        ) {
            let board = torus(SIDE);
            let mut state = state;
            let mut policy = greedy(hostility);
            // One whole turn of the faction to move.
            for _ in 0..=MAX_GREEDY_COMMANDS_PER_TURN {
                let legal = legal_commands(&state, &board);
                let cmd = policy.choose(&state, &board);
                if legal.is_empty() {
                    prop_assert_eq!(cmd, Command::EndTurn);
                    break;
                }
                prop_assert!(legal.contains(&cmd), "{:?} not legal", cmd);
                let attacks: Vec<_> = legal.iter().filter(|&&c| is_attack(&state, c)).collect();
                if hostility == 0 {
                    prop_assert!(!is_attack(&state, cmd));
                }
                if hostility == 100 && !attacks.is_empty() {
                    prop_assert!(is_attack(&state, cmd), "{:?} with attacks {:?}", cmd, attacks);
                }
                apply(&mut state, &board, cmd).unwrap();
                if cmd == Command::EndTurn {
                    break;
                }
            }
        }
    }
}
