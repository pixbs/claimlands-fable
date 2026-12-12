//! Tier 3: tier 2's best commands checked one ply deeper, against the next rival's best greedy
//! reply, with an opening book for the first rounds (`docs/design/ai.md`).

use std::collections::BTreeSet;

use cl_model::{Board, Faction, TileId};
use cl_rules::{Command, GameState, apply};

use crate::eval::{Model, combine, reshapes, value};
use crate::greedy::{Greedy, MAX_GREEDY_COMMANDS_PER_TURN};
use crate::{Policy, Profile, TurnStream, is_attack, weights};

/// Commands of distinct tier-2 score that tier 3 looks one ply deeper at in a step, best score
/// first. It looks further, one score at a time, only while none of them is worth playing.
pub const LOOKAHEAD_CANDIDATES: usize = 3;

/// Commands the next rival plays in the reply tier 3 looks at: its best tier-2 command, then its
/// best in the position that leaves, and so on, stopping early when nothing scores above ending
/// its turn. With one command a candidate can look good by blocking that single command while the
/// rival's other units would still act (`docs/design/ai.md`, "Tier 3 in detail").
pub const REPLY_COMMANDS: usize = 3;

/// Outlooks (positions valued one ply deeper) tier 3 may compute in one turn, the position before
/// a step included. Once they are spent, or [`MAX_VALUATIONS_PER_TURN`] is, the rest of the turn is
/// tier 2's: work per turn is capped by counts, never by a clock, so play stays deterministic.
/// Sized for the turn budget in `docs/design/ai.md`.
pub const MAX_OUTLOOKS_PER_TURN: usize = 40;

/// Positions tier 3 may model (a `Model` of territories, border distances and rival reach, the
/// bulk of the work) for its outlooks in one turn; no outlook starts once they are spent. An
/// outlook models the position it values, and each reply command models the position before it
/// and one position per tile the rival could claim or take, so an outlook against a rival with
/// many units on a long border costs far more than one against a rival far away. Sized for the
/// turn budget in `docs/design/ai.md`.
pub const MAX_VALUATIONS_PER_TURN: usize = 600;

/// Rounds, from the first, that the opening book plays (`GameState::turn` below this).
pub const BOOK_ROUNDS: u32 = 4;

/// Tier 3: [`Greedy`]'s scores, a one-ply lookahead over the next rival's best greedy reply for
/// the best of them, and an opening book.
///
/// Every step starts from [`Greedy::scores`]. As in tier 2, only commands scoring above zero are
/// candidates (only attacks at hostility 100, whenever one is legal), and with none the turn ends.
///
/// In the first [`BOOK_ROUNDS`] rounds the opening book plays: tier 2's choice among the
/// candidates that are not upgrades. Every pawn keeps its move for a claim (an upgrade uses it,
/// R-UNIT-08), and the gold goes to pawns, towns and fields while the land is free.
///
/// Afterwards the policy takes one command of each of the [`LOOKAHEAD_CANDIDATES`] best distinct
/// scores (among equal scores, the one tier 2's draw picks) and values each by its *outlook*: the
/// position after the command, this turn ended and the next faction's reply of up to
/// [`REPLY_COMMANDS`] best tier-2 commands, all played on a copy with `cl_rules::apply`, valued as
/// tier 2 values positions plus every land tile once more ([`weights::OUTLOOK_TILE`]); a turn end
/// that wins is [`weights::MATCH_WON`]. The command whose outlook gains most over the outlook of
/// ending the turn now is played, ties going to the better tier-2 score. While every command
/// looked at loses against ending the turn, the next scores are looked at one by one; if all lose,
/// the turn ends.
///
/// Work is bounded per turn: at most [`MAX_OUTLOOKS_PER_TURN`] outlooks, after which the rest of
/// the turn is played as tier 2, and at most [`MAX_GREEDY_COMMANDS_PER_TURN`] commands.
///
/// Hostility means what it means for tier 2: it weights what rivals lose in every value, at 0 no
/// attack is a candidate, and at 100 only attacks are while one is legal, one played whatever it
/// scores. The rival's reply is modelled at [`weights::NEUTRAL_HOSTILITY`]: the policy does not
/// know its rivals' profiles.
///
/// Ties go to the turn's own [`cl_noise::Mulberry32`], restarted each turn as in
/// [`crate::RandomLegal`]; outlooks run the rules on copies and the rival's reply draws nothing,
/// so the match generator is never touched and a choice depends only on the seed, the state and
/// the commands already chosen this turn.
#[derive(Debug, Clone)]
pub struct Lookahead {
    stream: TurnStream,
    /// Scores the policy's own commands.
    greedy: Greedy,
    /// Scores the rival's reply.
    rival: Greedy,
    /// The position the policy moved to last and its outlook, so that the next step need not
    /// value it again. A pure cache: it never changes a choice.
    last: Option<(GameState, i64)>,
    /// Profile the policy was built from.
    pub profile: Profile,
}

/// A command looked at one ply deeper.
#[derive(Debug)]
struct Looked {
    cmd: Command,
    /// Its outlook less the outlook of ending the turn now.
    gain: i64,
    /// The position it leads to.
    next: GameState,
    /// That position's outlook.
    outlook: i64,
}

impl Lookahead {
    /// A tier-3 policy whose tie-breaking generators derive from `seed`.
    pub fn new(profile: Profile, seed: u32) -> Self {
        let neutral = Profile {
            hostility: weights::NEUTRAL_HOSTILITY as u8,
            intelligence: 2,
        };
        Self {
            stream: TurnStream::new(seed),
            greedy: Greedy::new(profile, seed),
            rival: Greedy::new(neutral, seed),
            last: None,
            profile,
        }
    }

    /// The outlook of `state`, a position in the turn of `me`: the value for `me` after it ends
    /// the turn and the next faction replies, plus the land counted once more; or
    /// [`weights::MATCH_WON`] when ending the turn wins the match.
    ///
    /// Also returns the positions it modelled, which [`MAX_VALUATIONS_PER_TURN`] counts.
    fn outlook(&self, state: &GameState, board: &dyn Board, me: Faction) -> (i64, usize) {
        let mut next = state.clone();
        apply(&mut next, board, Command::EndTurn)
            .expect("ending a turn is legal while the match goes on");
        if next.winner.is_some() {
            // Only the faction ending its turn can win then: R-VIC-02 checks only it, and under
            // R-VIC-01 it is the one faction left with a capital, as no rival acted in its turn.
            return (weights::MATCH_WON, 0);
        }
        let mut valuations = 1;
        for _ in 0..REPLY_COMMANDS {
            let (reply, modelled) = best_reply(&self.rival, &next, board);
            valuations += modelled;
            let Some(reply) = reply else {
                break;
            };
            // `Greedy::scores` lists only commands that `apply` accepted on a copy.
            apply(&mut next, board, reply).expect("a scored reply is legal");
        }
        let hostility = self.profile.hostility;
        let (mine, theirs) = land(&next, me);
        let outlook = value(&next, &Model::new(&next, board, me), hostility)
            + combine(
                weights::OUTLOOK_TILE * mine,
                weights::OUTLOOK_TILE * theirs,
                hostility,
            );
        (outlook, valuations)
    }

    /// [`Lookahead::outlook`], charged to the turn's budget.
    fn charged_outlook(&mut self, state: &GameState, board: &dyn Board, of: &GameState) -> i64 {
        let (outlook, valuations) = self.outlook(of, board, state.current);
        let turn = self.stream.get(state);
        turn.outlooks += 1;
        turn.valuations += valuations;
        outlook
    }

    /// Whether the turn's budget allows `outlooks` more outlooks.
    fn affords(&mut self, state: &GameState, outlooks: usize) -> bool {
        let turn = self.stream.get(state);
        turn.outlooks + outlooks <= MAX_OUTLOOKS_PER_TURN
            && turn.valuations < MAX_VALUATIONS_PER_TURN
    }

    /// [`Lookahead::outlook`] of `state` for the faction to move, counted against the turn's
    /// budget unless the cache holds it.
    fn outlook_now(&mut self, state: &GameState, board: &dyn Board) -> i64 {
        if let Some((cached, outlook)) = &self.last
            && cached == state
        {
            return *outlook;
        }
        self.charged_outlook(state, board, state)
    }

    /// One command of a group of equal tier-2 score: the only one, or the one the turn's
    /// generator draws, as tier 2 draws among its tied best.
    fn draw(&mut self, state: &GameState, group: &[Command]) -> Command {
        if group.len() == 1 {
            return group[0];
        }
        let rng = &mut self.stream.get(state).rng;
        // `next_f64` is below 1, so the index truncates to at most `group.len() - 1`.
        group[(rng.next_f64() * group.len() as f64) as usize]
    }

    /// The opening book's step: tier 2's choice among the candidates that are not upgrades;
    /// `None` ends the turn.
    fn book(&mut self, state: &GameState, groups: &[Vec<Command>]) -> Option<Command> {
        let group = groups.iter().find_map(|group| {
            let kept: Vec<Command> = group
                .iter()
                .copied()
                .filter(|cmd| !matches!(cmd, Command::Upgrade { .. }))
                .collect();
            (!kept.is_empty()).then_some(kept)
        })?;
        Some(self.draw(state, &group))
    }

    /// The lookahead step over the candidate groups, best tier-2 score first; `None` ends the
    /// turn.
    fn search(
        &mut self,
        state: &GameState,
        board: &dyn Board,
        groups: &[Vec<Command>],
        must_attack: bool,
    ) -> Option<Command> {
        let mut now = None;
        let mut best: Option<Looked> = None;
        for (looked, group) in groups.iter().enumerate() {
            let cmd = self.draw(state, group);
            if !self.affords(state, 1 + usize::from(now.is_none())) {
                // Out of budget: tier 2 from here on, but a command already found worth playing
                // is kept.
                return Some(best.filter(|b| b.gain >= 0).map_or(cmd, |b| b.cmd));
            }
            let now = *now.get_or_insert_with(|| self.outlook_now(state, board));
            let mut next = state.clone();
            apply(&mut next, board, cmd).expect("a scored command is legal");
            let outlook = self.charged_outlook(state, board, &next);
            let gain = outlook - now;
            if best.as_ref().is_none_or(|b| gain > b.gain) {
                best = Some(Looked {
                    cmd,
                    gain,
                    next,
                    outlook,
                });
            }
            if looked + 1 >= LOOKAHEAD_CANDIDATES && best.as_ref().is_some_and(|b| b.gain >= 0) {
                break;
            }
        }
        let best = best.filter(|b| b.gain >= 0 || must_attack)?;
        self.last = Some((best.next, best.outlook));
        Some(best.cmd)
    }
}

impl Policy for Lookahead {
    fn choose(&mut self, state: &GameState, board: &dyn Board) -> Command {
        if state.winner.is_some() || self.stream.get(state).commands >= MAX_GREEDY_COMMANDS_PER_TURN
        {
            return Command::EndTurn;
        }
        let scores = self.greedy.scores(state, board);
        // At hostility 100 the candidates are attacks only, whenever one is legal, and one is
        // played whatever it scores.
        let must_attack =
            self.profile.hostility >= 100 && scores.iter().any(|&(c, _)| is_attack(state, c));
        let groups = groups(
            scores
                .into_iter()
                .filter(|&(_, s)| s > 0 || must_attack)
                .collect(),
        );
        let chosen = if groups.is_empty() {
            None
        } else if state.turn < BOOK_ROUNDS {
            self.book(state, &groups)
        } else {
            self.search(state, board, &groups, must_attack)
        };
        let Some(cmd) = chosen else {
            return Command::EndTurn;
        };
        self.stream.get(state).commands += 1;
        cmd
    }
}

/// The next faction's best tier-2 command in `state`, if one scores above ending its turn; among
/// equals the first in the order of `cl_rules::legal_commands`, so no randomness is drawn. Also
/// returns the positions [`Greedy::scores`] modelled for it: the position itself and one per tile
/// a scored move claims or takes on.
fn best_reply(rival: &Greedy, state: &GameState, board: &dyn Board) -> (Option<Command>, usize) {
    let scores = rival.scores(state, board);
    let destinations: BTreeSet<TileId> = scores
        .iter()
        .filter_map(|&(cmd, _)| match cmd {
            Command::MoveUnit { to, .. } if reshapes(state, cmd) => Some(to),
            _ => None,
        })
        .collect();
    let mut best: Option<(Command, i64)> = None;
    for (cmd, score) in scores {
        if score > 0 && best.is_none_or(|(_, b)| score > b) {
            best = Some((cmd, score));
        }
    }
    (best.map(|(cmd, _)| cmd), 1 + destinations.len())
}

/// Commands grouped by equal tier-2 score, best score first; within a group in the order of
/// `cl_rules::legal_commands`.
fn groups(mut scored: Vec<(Command, i64)>) -> Vec<Vec<Command>> {
    // A stable sort keeps the order of `legal_commands` among equal scores.
    scored.sort_by_key(|&(_, s)| std::cmp::Reverse(s));
    let mut out: Vec<(i64, Vec<Command>)> = Vec::new();
    for (cmd, score) in scored {
        match out.last_mut() {
            Some((s, group)) if *s == score => group.push(cmd),
            _ => out.push((score, vec![cmd])),
        }
    }
    out.into_iter().map(|(_, group)| group).collect()
}

/// Land tiles owned by `me`, and by its rivals together.
fn land(state: &GameState, me: Faction) -> (i64, i64) {
    let (mut mine, mut theirs) = (0, 0);
    for tile in &state.tiles {
        match tile.owner {
            Some(f) if f == me => mine += 1,
            Some(_) => theirs += 1,
            None => {}
        }
    }
    (mine, theirs)
}

#[cfg(test)]
#[allow(clippy::pedantic)]
mod tests {
    use cl_model::{GraphBoard, TileId, UnitKind};
    use cl_rules::legal_commands;
    use proptest::prelude::*;

    use super::*;
    use crate::testkit::{SIDE, arb_state, capital, land, line, mv, own, put, torus};

    fn profile(hostility: u8) -> Profile {
        Profile {
            hostility,
            intelligence: 3,
        }
    }

    fn tier_3(hostility: u8) -> Lookahead {
        Lookahead::new(profile(hostility), 7)
    }

    fn tier_2(hostility: u8) -> Greedy {
        Greedy::new(
            Profile {
                hostility,
                intelligence: 2,
            },
            7,
        )
    }

    /// Red owns 0–3 of a row of 14 with its capital on 0 and a warrior on 3; Yellow owns 4–12
    /// with its capital on 12 and a pawn on 4, which the warrior can take. Yellow's knight on 9
    /// cannot reach the warrior on 3 (six steps), but can retake tile 4 (five steps). Past the
    /// opening book.
    fn exposed_capture(knight: bool) -> (GraphBoard, GameState) {
        let mut state = land(14, false);
        own(&mut state, Faction::Red, 0..=3);
        capital(&mut state, 0, 0, 20);
        own(&mut state, Faction::Yellow, 4..=12);
        capital(&mut state, 12, 0, 20);
        put(&mut state, 3, UnitKind::Warrior, Faction::Red);
        put(&mut state, 4, UnitKind::Pawn, Faction::Yellow);
        if knight {
            put(&mut state, 9, UnitKind::Knight, Faction::Yellow);
        }
        state.turn = BOOK_ROUNDS;
        (line(14), state)
    }

    #[test]
    fn tier_3_declines_a_capture_the_rival_retakes_that_tier_2_plays() {
        let (board, state) = exposed_capture(true);
        assert_eq!(tier_2(50).choose(&state, &board), mv(3, 4));
        let cmd = tier_3(50).choose(&state, &board);
        assert_ne!(cmd, mv(3, 4));
        assert!(legal_commands(&state, &board).contains(&cmd));
    }

    #[test]
    fn policy_for_plays_intelligence_3_with_the_lookahead() {
        let (board, state) = exposed_capture(true);
        let choose = |intelligence| {
            let profile = Profile {
                hostility: 50,
                intelligence,
            };
            crate::policy_for(profile, 7).choose(&state, &board)
        };
        assert_eq!(choose(2), mv(3, 4));
        assert_ne!(choose(3), mv(3, 4));
    }

    #[test]
    fn tier_3_plays_a_capture_the_rival_cannot_answer() {
        let (board, state) = exposed_capture(false);
        assert_eq!(tier_3(50).choose(&state, &board), mv(3, 4));
    }

    #[test]
    fn outlook_of_a_turn_end_that_wins_is_match_won() {
        // Yellow has no capital left: Red's turn end wins (R-VIC-01).
        let (board, mut state) = exposed_capture(false);
        state.tile_mut(TileId(12)).cover = cl_model::Cover::None;
        state.treasuries.remove(&TileId(12));
        let policy = tier_3(50);
        assert_eq!(
            policy.outlook(&state, &board, Faction::Red),
            (weights::MATCH_WON, 0)
        );
    }

    #[test]
    fn outlook_counts_the_rival_reply_and_the_land_once_more() {
        // Without a Yellow unit or gold the reply is empty: the outlook is the value after the
        // turn end plus the land term.
        let mut state = land(10, false);
        own(&mut state, Faction::Red, 0..=3);
        capital(&mut state, 0, 0, 20);
        own(&mut state, Faction::Yellow, 7..=9);
        capital(&mut state, 9, 0, 20);
        state.turn = BOOK_ROUNDS;
        let board = line(10);
        let mut ended = state.clone();
        apply(&mut ended, &board, Command::EndTurn).unwrap();
        let hostility = 30;
        let expected = value(&ended, &Model::new(&ended, &board, Faction::Red), hostility)
            + combine(
                weights::OUTLOOK_TILE * 4,
                weights::OUTLOOK_TILE * 3,
                hostility,
            );
        let (outlook, valuations) = tier_3(hostility).outlook(&state, &board, Faction::Red);
        assert_eq!(outlook, expected);
        // The value of the end and Yellow's empty scoring.
        assert_eq!(valuations, 2);
    }

    #[test]
    fn the_opening_book_never_upgrades_and_otherwise_plays_as_tier_2() {
        // Yellow's warrior on 7 can take Red's pawn on 6; tier 2 upgrades it to a warrior,
        // which the warrior cannot take (R-UNIT-06).
        let mut state = land(14, false);
        own(&mut state, Faction::Red, 0..=6);
        capital(&mut state, 0, 1, 20);
        own(&mut state, Faction::Yellow, 7..=12);
        capital(&mut state, 12, 0, 0);
        put(&mut state, 6, UnitKind::Pawn, Faction::Red);
        put(&mut state, 7, UnitKind::Warrior, Faction::Yellow);
        let board = line(14);
        assert_eq!(
            tier_2(50).choose(&state, &board),
            Command::Upgrade { at: TileId(6) }
        );
        for turn in 0..BOOK_ROUNDS {
            state.turn = turn;
            let cmd = tier_3(50).choose(&state, &board);
            assert!(!matches!(cmd, Command::Upgrade { .. }), "{cmd:?}");
            // The best of what is left: walking the pawn out of the warrior's reach.
            assert!(
                matches!(cmd, Command::MoveUnit { from: TileId(6), to } if to.0 <= 5),
                "{cmd:?}"
            );
        }
    }

    #[test]
    fn tier_3_plays_as_tier_2_once_its_budget_is_spent() {
        let (board, state) = exposed_capture(true);
        for spent in [
            (MAX_OUTLOOKS_PER_TURN, 0),
            (MAX_OUTLOOKS_PER_TURN - 1, 0),
            (0, MAX_VALUATIONS_PER_TURN),
        ] {
            let mut policy = tier_3(50);
            let turn = policy.stream.get(&state);
            (turn.outlooks, turn.valuations) = spent;
            assert_eq!(policy.choose(&state, &board), mv(3, 4), "{spent:?}");
            assert_eq!(policy.stream.get(&state).outlooks, spent.0, "{spent:?}");
        }
    }

    #[test]
    fn tier_3_keeps_a_command_worth_playing_when_its_budget_runs_out_mid_step() {
        // With gold for a field and a pawn there are more scores than the budget left lets the
        // policy look at; the safe capture it looked at first is kept.
        let (board, mut state) = exposed_capture(false);
        state.treasuries.get_mut(&TileId(0)).unwrap().gold = 5;
        let candidates: Vec<_> = tier_2(50)
            .scores(&state, &board)
            .into_iter()
            .filter(|&(_, s)| s > 0)
            .collect();
        let groups = groups(candidates);
        assert!(groups.len() >= 3, "{groups:?}");
        assert_eq!(groups[0], vec![mv(3, 4)]);
        let mut policy = tier_3(50);
        policy.stream.get(&state).outlooks = MAX_OUTLOOKS_PER_TURN - 3;
        assert_eq!(policy.choose(&state, &board), mv(3, 4));
        assert_eq!(policy.stream.get(&state).outlooks, MAX_OUTLOOKS_PER_TURN);
    }

    #[test]
    fn tier_3_outlooks_per_turn_stay_within_the_budget() {
        // A rich territory of 300 tiles recruits and builds for longer than the budget lasts;
        // the rest of the turn is tier 2's, up to the command cap.
        let mut state = land(302, false);
        own(&mut state, Faction::Red, 0..=299);
        capital(&mut state, 0, 100_000, 100_000);
        own(&mut state, Faction::Yellow, [301]);
        capital(&mut state, 301, 0, 0);
        state.turn = BOOK_ROUNDS;
        let board = line(302);
        let mut policy = tier_3(50);
        let mut issued = 0;
        loop {
            let cmd = policy.choose(&state, &board);
            let turn = policy.stream.get(&state);
            assert!(turn.outlooks <= MAX_OUTLOOKS_PER_TURN);
            if cmd == Command::EndTurn {
                assert_eq!(turn.outlooks, MAX_OUTLOOKS_PER_TURN, "the budget binds");
                break;
            }
            apply(&mut state, &board, cmd).unwrap();
            issued += 1;
        }
        assert_eq!(issued, MAX_GREEDY_COMMANDS_PER_TURN);
    }

    #[test]
    fn tier_3_ends_the_turn_when_nothing_beats_it_and_once_the_match_is_over() {
        // Only moves inside a territory with no border and no rival: all score zero.
        let board = line(4);
        let mut state = land(4, false);
        own(&mut state, Faction::Red, 0..=3);
        capital(&mut state, 0, 0, 10);
        put(&mut state, 1, UnitKind::Pawn, Faction::Red);
        state.turn = BOOK_ROUNDS;
        let mut policy = tier_3(50);
        assert_eq!(policy.choose(&state, &board), Command::EndTurn);
        state.winner = Some(Faction::Red);
        assert_eq!(policy.choose(&state, &board), Command::EndTurn);
    }

    /// Plays whole turns of `policies` (one per faction of [`exposed_capture`]'s duel, with
    /// gold to spend) from `state`, returning the commands.
    fn play(
        board: &GraphBoard,
        state: &mut GameState,
        policies: &mut [Lookahead],
        turns: usize,
    ) -> Vec<Command> {
        let mut log = Vec::new();
        for _ in 0..turns {
            while state.winner.is_none() {
                let cmd = policies[state.current.index()].choose(state, board);
                apply(state, board, cmd).unwrap_or_else(|e| panic!("{cmd:?} refused: {e}"));
                log.push(cmd);
                if cmd == Command::EndTurn {
                    break;
                }
            }
        }
        log
    }

    fn duel() -> (GraphBoard, GameState) {
        let board = torus(SIDE);
        let mut state = land((SIDE * SIDE) as usize, false);
        own(&mut state, Faction::Red, [0, 1, 6, 7]);
        capital(&mut state, 0, 12, 10);
        own(&mut state, Faction::Yellow, [21, 22, 27, 28]);
        capital(&mut state, 28, 12, 10);
        (board, state)
    }

    #[test]
    fn tier_3_is_deterministic_and_depends_only_on_the_current_turn() {
        let fresh = || vec![tier_3(50), Lookahead::new(profile(70), 8)];
        let (board, mut state) = duel();
        let mut policies = fresh();
        let opening = play(&board, &mut state, &mut policies, 2 * BOOK_ROUNDS as usize + 2);
        assert!(state.winner.is_none() && state.turn > BOOK_ROUNDS);
        let (board2, mut again) = duel();
        assert_eq!(play(&board2, &mut again, &mut fresh(), opening_turns(&opening)), opening);
        // A policy that played so far and a fresh one choose alike from here on.
        let mut copy = state.clone();
        let continued = play(&board, &mut state, &mut policies, 6);
        let restarted = play(&board, &mut copy, &mut fresh(), 6);
        assert!(continued.len() > 6, "the turns must hold more than `EndTurn`");
        assert_eq!(continued, restarted);
        assert_eq!(state, copy);
    }

    /// Turns `log` spans.
    fn opening_turns(log: &[Command]) -> usize {
        log.iter().filter(|&&c| c == Command::EndTurn).count()
    }

    #[test]
    fn the_cache_never_changes_a_choice() {
        let (board, mut state) = duel();
        let mut policies = [tier_3(50), tier_3(50)];
        play(&board, &mut state, &mut policies, 2 * BOOK_ROUNDS as usize);
        for _ in 0..6 {
            let mut cached = tier_3(50);
            let mut uncached = tier_3(50);
            let mut copy = state.clone();
            let mut saved = 0;
            loop {
                // Without the cache every step values the position it starts from again; a
                // fresh budget for both keeps that extra work from changing what is affordable.
                for (policy, at) in [(&mut cached, &state), (&mut uncached, &copy)] {
                    let turn = policy.stream.get(at);
                    (turn.outlooks, turn.valuations) = (0, 0);
                }
                let a = cached.choose(&state, &board);
                uncached.last = None;
                let b = uncached.choose(&copy, &board);
                assert_eq!(a, b);
                saved += uncached.stream.get(&copy).outlooks - cached.stream.get(&state).outlooks;
                apply(&mut state, &board, a).unwrap();
                apply(&mut copy, &board, b).unwrap();
                if a == Command::EndTurn {
                    break;
                }
            }
            assert!(saved > 0, "the cache was used");
        }
    }

    proptest! {
        #![proptest_config(ProptestConfig::with_cases(96))]

        #[test]
        fn tier_3_only_chooses_legal_commands_that_hostility_allows(
            state in arb_state(),
            hostility in prop_oneof![Just(0u8), Just(100), 0u8..=100],
            book in any::<bool>(),
        ) {
            let board = torus(SIDE);
            let mut state = state;
            state.turn = if book { 0 } else { BOOK_ROUNDS };
            let mut policy = tier_3(hostility);
            for _ in 0..=MAX_GREEDY_COMMANDS_PER_TURN {
                let legal = legal_commands(&state, &board);
                let cmd = policy.choose(&state, &board);
                if legal.is_empty() {
                    prop_assert_eq!(cmd, Command::EndTurn);
                    break;
                }
                prop_assert!(legal.contains(&cmd), "{:?} not legal", cmd);
                let attack_legal = legal.iter().any(|&c| is_attack(&state, c));
                if hostility == 0 {
                    prop_assert!(!is_attack(&state, cmd));
                }
                if hostility == 100 && attack_legal {
                    prop_assert!(is_attack(&state, cmd), "{:?}", cmd);
                }
                if book {
                    prop_assert!(!matches!(cmd, Command::Upgrade { .. }), "{:?}", cmd);
                }
                prop_assert!(policy.stream.get(&state).outlooks <= MAX_OUTLOOKS_PER_TURN);
                apply(&mut state, &board, cmd).unwrap();
                if cmd == Command::EndTurn {
                    break;
                }
            }
        }
    }
}
