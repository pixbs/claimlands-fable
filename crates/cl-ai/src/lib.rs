//! AI players: a `Profile` selects a `Policy`; a policy returns the next legal `Command`.
#![forbid(unsafe_code)]

use cl_model::{Board, Cover, Faction};
use cl_noise::Mulberry32;
use cl_rules::{Command, GameState, legal_commands};
use serde::{Deserialize, Serialize};

mod eval;
mod greedy;
mod lookahead;
pub mod weights;

#[cfg(test)]
mod testkit;

pub use greedy::{Greedy, MAX_GREEDY_COMMANDS_PER_TURN};
pub use lookahead::{
    BOOK_ROUNDS, LOOKAHEAD_CANDIDATES, Lookahead, MAX_OUTLOOKS_PER_TURN, MAX_VALUATIONS_PER_TURN,
    REPLY_COMMANDS,
};

/// Difficulty knobs, as the level string defines them.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Profile {
    /// 0 = never attacks, 100 = attacks at every chance.
    pub hostility: u8,
    /// 0 = passes, 1 = random legal, 2 = greedy, 3 = lookahead; above 3 plays as 3.
    pub intelligence: u8,
}

/// Picks commands for one faction.
pub trait Policy {
    /// The next command for the current faction; `Command::EndTurn` when done, and also when the
    /// match is over and nothing is legal any more.
    fn choose(&mut self, state: &GameState, board: &dyn Board) -> Command;
}

/// Tier 0: ends the turn immediately.
#[derive(Debug, Clone)]
pub struct Passive {
    /// Profile the policy was built from.
    pub profile: Profile,
}

impl Policy for Passive {
    fn choose(&mut self, _state: &GameState, _board: &dyn Board) -> Command {
        Command::EndTurn
    }
}

/// Tier 1: a random command from [`legal_commands`], which always ends with `EndTurn`.
///
/// Each step splits the legal commands into attacks (a move onto another faction's unit or
/// capital) and the rest, which always holds `EndTurn`. When there is an attack, the policy takes
/// one with probability `hostility / 100`; otherwise, and whenever no attack is legal, it takes a
/// command from the rest. Both picks are uniform. Hostility 0 therefore never attacks and 100
/// attacks whenever it can (`docs/design/ai.md`). The turn ends when `EndTurn` is drawn, so
/// with probability `1 / n` per step among `n` non-attacking commands, and for certain once only
/// `EndTurn` remains.
///
/// The randomness is the policy's own: a [`Mulberry32`] restarted at the beginning of each of the
/// faction's turns from the policy seed, the turn number and the faction. It never draws from
/// `GameState::rng`, so the AI does not shift forest growth or capital relocation, and a replay,
/// which runs no AI, reproduces that generator exactly. Because the stream restarts every turn, a
/// choice depends only on the seed, the state and the commands already chosen this turn, not on
/// earlier turns: a session rebuilt from a recording at a turn boundary plays on exactly like the
/// original.
#[derive(Debug, Clone)]
pub struct RandomLegal {
    stream: TurnStream,
    /// Profile the policy was built from.
    pub profile: Profile,
}

impl RandomLegal {
    /// A tier-1 policy whose generators derive from `seed`.
    pub fn new(profile: Profile, seed: u32) -> Self {
        Self {
            stream: TurnStream::new(seed),
            profile,
        }
    }
}

/// A policy's own randomness and bookkeeping for the turn in progress, restarted when a new turn
/// of a faction begins: the generator is seeded from the policy seed, the turn number and the
/// faction (`turn_seed`), so a choice never depends on earlier turns.
#[derive(Debug, Clone)]
struct TurnStream {
    seed: u32,
    turn: Option<Turn>,
}

/// One turn of one faction.
#[derive(Debug, Clone)]
struct Turn {
    /// `(turn, faction)` the stream was started for.
    key: (u32, Faction),
    /// The turn's generator.
    rng: Mulberry32,
    /// Commands chosen so far this turn (tiers 2 and 3 cap them).
    commands: usize,
    /// Outlooks valued so far this turn (tier 3 caps them).
    outlooks: usize,
    /// Positions modelled for those outlooks so far this turn (tier 3 caps them).
    valuations: usize,
}

impl TurnStream {
    fn new(seed: u32) -> Self {
        Self { seed, turn: None }
    }

    /// The turn in progress, restarted when `state` is in a new turn or another faction's.
    fn get(&mut self, state: &GameState) -> &mut Turn {
        let key = (state.turn, state.current);
        if self.turn.as_ref().is_none_or(|t| t.key != key) {
            self.turn = Some(Turn {
                key,
                rng: Mulberry32::from_i32(turn_seed(self.seed, state.turn, state.current)),
                commands: 0,
                outlooks: 0,
                valuations: 0,
            });
        }
        self.turn.as_mut().expect("set above")
    }
}

impl Policy for RandomLegal {
    fn choose(&mut self, state: &GameState, board: &dyn Board) -> Command {
        let (attacks, rest): (Vec<Command>, Vec<Command>) = legal_commands(state, board)
            .into_iter()
            .partition(|&cmd| is_attack(state, cmd));
        if rest.is_empty() {
            // Only when the match is over: otherwise `EndTurn` is legal and never an attack.
            return Command::EndTurn;
        }
        let hostility = f64::from(self.profile.hostility) / 100.0;
        let rng = &mut self.stream.get(state).rng;
        let pool = if !attacks.is_empty() && rng.next_f64() < hostility {
            attacks
        } else {
            rest
        };
        // `next_f64` is below 1, so the index truncates to at most `pool.len() - 1`.
        pool[(rng.next_f64() * pool.len() as f64) as usize]
    }
}

/// Seed of the stream for one turn of one faction. Every Mulberry32 seed walks the same 2³² cycle
/// from a different point; the odd multipliers send neighbouring turns and factions to unrelated
/// points of it.
fn turn_seed(seed: u32, turn: u32, faction: Faction) -> i32 {
    (seed ^ turn.wrapping_mul(0x9E37_79B9) ^ (faction.index() as u32).wrapping_mul(0x85EB_CA6B))
        as i32
}

/// `true` for a move onto a tile holding another faction's unit or capital: what the hostility
/// knob governs (`docs/design/ai.md`).
fn is_attack(state: &GameState, cmd: Command) -> bool {
    let Command::MoveUnit { to, .. } = cmd else {
        return false;
    };
    let tile = state.tile(to);
    let enemy = |owner: Faction| owner != state.current;
    tile.unit.is_some_and(|u| enemy(u.owner))
        || (tile.cover == Cover::Capital && tile.owner.is_some_and(enemy))
}

/// The policy for a profile: intelligence 0 is [`Passive`], 1 [`RandomLegal`], 2 [`Greedy`] and
/// 3 or above [`Lookahead`]. `seed` should differ per faction; `cl-session` passes the level seed
/// plus the faction index.
pub fn policy_for(profile: Profile, seed: u32) -> Box<dyn Policy> {
    match profile.intelligence {
        0 => Box::new(Passive { profile }),
        1 => Box::new(RandomLegal::new(profile, seed)),
        2 => Box::new(Greedy::new(profile, seed)),
        _ => Box::new(Lookahead::new(profile, seed)),
    }
}

#[cfg(test)]
#[allow(clippy::pedantic)]
mod tests {
    use std::collections::BTreeSet;

    use cl_model::{GraphBoard, TileId, TileState, UnitKind, WorldSnapshot};
    use cl_rules::{Settings, Treasury, Unit, VictoryRule, apply};

    use super::*;

    const TIER_1: Profile = Profile {
        hostility: 50,
        intelligence: 1,
    };

    fn profile(hostility: u8, intelligence: u8) -> Profile {
        Profile {
            hostility,
            intelligence,
        }
    }

    /// Flower board, all land. Red: capital 0 and tiles 1–3 with a pawn on 1. Yellow: capital 5
    /// and tiles 4 and 6 with a pawn on 4. Both start with `gold`. Only taking every rival
    /// capital (R-VIC-01) or the whole board wins, so matches last.
    fn duel(gold: i64) -> (GraphBoard, GameState) {
        let board = GraphBoard::flower();
        let world = WorldSnapshot {
            frequency: 2,
            seed: 0,
            tiles: vec![TileState::land(); 7],
        };
        let settings = Settings {
            victory: VictoryRule::Majority {
                percent: 100,
                turns: u8::MAX,
            },
            ..Settings::default()
        };
        let mut state = GameState::new(&world, settings, 1);
        for (t, f) in [(0, Faction::Red), (1, Faction::Red), (2, Faction::Red)]
            .into_iter()
            .chain([(3, Faction::Red), (4, Faction::Yellow)])
            .chain([(5, Faction::Yellow), (6, Faction::Yellow)])
        {
            state.tile_mut(TileId(t)).owner = Some(f);
        }
        for at in [0, 5] {
            let tile = state.tile_mut(TileId(at));
            tile.cover = Cover::Capital;
            tile.capital_born = Some(0);
            state
                .treasuries
                .insert(TileId(at), Treasury { gold, wheat: 5 });
        }
        for (at, f) in [(1, Faction::Red), (4, Faction::Yellow)] {
            put(&mut state, at, UnitKind::Pawn, f);
        }
        (board, state)
    }

    fn put(state: &mut GameState, at: u32, kind: UnitKind, owner: Faction) {
        state.tile_mut(TileId(at)).unit = Some(Unit {
            kind,
            owner,
            born: 0,
            acted: false,
        });
    }

    /// Plays `turns` whole turns with one policy per faction, or until a faction wins, asserting
    /// every command is accepted; returns the commands in order.
    fn play(
        board: &GraphBoard,
        state: &mut GameState,
        policies: &mut [Box<dyn Policy>],
        turns: usize,
    ) -> Vec<Command> {
        let mut log = Vec::new();
        for _ in 0..turns {
            while state.winner.is_none() {
                let cmd = policies[state.current.index()].choose(state, board);
                assert!(
                    legal_commands(state, board).contains(&cmd),
                    "{cmd:?} is not listed as legal"
                );
                apply(state, board, cmd).unwrap_or_else(|e| panic!("{cmd:?} refused: {e}"));
                log.push(cmd);
                if cmd == Command::EndTurn {
                    break;
                }
            }
        }
        log
    }

    #[test]
    fn passive_policy_only_emits_legal_commands() {
        let (board, mut state) = duel(5);
        let mut policy = policy_for(profile(50, 0), 3);
        for _ in 0..4 {
            let cmd = policy.choose(&state, &board);
            assert_eq!(cmd, Command::EndTurn);
            assert!(apply(&mut state, &board, cmd).is_ok());
        }
        assert_eq!(state.turn, 2);
    }

    #[test]
    fn random_legal_only_emits_legal_commands_over_many_turns() {
        for seed in 0..40 {
            let (board, mut state) = duel(6);
            let mut policies: Vec<Box<dyn Policy>> = vec![
                policy_for(profile(seed as u8 * 2, 1), seed),
                policy_for(profile(100 - seed as u8 * 2, 1), seed + 1),
            ];
            play(&board, &mut state, &mut policies, 20);
        }
    }

    #[test]
    fn random_legal_is_deterministic_for_a_seed() {
        let run = |seed| {
            let (board, mut state) = duel(6);
            let mut policies: Vec<Box<dyn Policy>> = vec![
                Box::new(RandomLegal::new(TIER_1, seed)),
                Box::new(RandomLegal::new(TIER_1, seed + 1)),
            ];
            let log = play(&board, &mut state, &mut policies, 12);
            (log, state)
        };
        assert_eq!(run(9), run(9));
        let distinct: BTreeSet<_> = (0..8).map(|s| format!("{:?}", run(s).0)).collect();
        assert!(distinct.len() > 1, "the seed must change the play");
    }

    #[test]
    fn random_legal_choices_depend_only_on_the_current_turn() {
        // A policy that played the first turns and a fresh one with the same seed choose the
        // same commands from the same turn on, as a session rebuilt from a recording would.
        let (board, mut state) = duel(6);
        let mut policies: Vec<Box<dyn Policy>> = vec![
            Box::new(RandomLegal::new(TIER_1, 4)),
            Box::new(RandomLegal::new(TIER_1, 5)),
        ];
        play(&board, &mut state, &mut policies, 5);
        assert_eq!(state.winner, None, "the match must still run");
        let mut fresh: Vec<Box<dyn Policy>> = vec![
            Box::new(RandomLegal::new(TIER_1, 4)),
            Box::new(RandomLegal::new(TIER_1, 5)),
        ];
        let mut copy = state.clone();
        let continued = play(&board, &mut state, &mut policies, 6);
        let restarted = play(&board, &mut copy, &mut fresh, 6);
        assert!(
            continued.len() > 6,
            "the turns must hold more than `EndTurn`"
        );
        assert_eq!(continued, restarted);
        assert_eq!(state, copy);
    }

    #[test]
    fn random_legal_ends_the_turn_when_nothing_else_is_legal() {
        // No gold and no unit: Red can only end the turn.
        let (board, mut state) = duel(0);
        state.tile_mut(TileId(1)).unit = None;
        assert_eq!(legal_commands(&state, &board), vec![Command::EndTurn]);
        for seed in 0..20 {
            let mut policy = RandomLegal::new(profile(100, 1), seed);
            assert_eq!(policy.choose(&state, &board), Command::EndTurn);
        }
    }

    #[test]
    fn random_legal_ends_the_turn_once_the_match_is_over() {
        let (board, mut state) = duel(6);
        state.winner = Some(Faction::Red);
        assert!(legal_commands(&state, &board).is_empty());
        let mut policy = RandomLegal::new(TIER_1, 0);
        assert_eq!(policy.choose(&state, &board), Command::EndTurn);
    }

    #[test]
    fn random_legal_draws_every_legal_command() {
        let (board, state) = duel(6);
        let legal: BTreeSet<_> = legal_commands(&state, &board)
            .into_iter()
            .map(|c| format!("{c:?}"))
            .collect();
        let drawn: BTreeSet<_> = (0..400)
            .map(|seed| {
                let mut policy = RandomLegal::new(profile(0, 1), seed);
                format!("{:?}", policy.choose(&state, &board))
            })
            .collect();
        assert_eq!(drawn, legal);
    }

    /// Pearson's chi-square of `counts` against equal expected frequencies.
    fn chi_square(counts: &[usize]) -> f64 {
        let total: usize = counts.iter().sum();
        let expected = total as f64 / counts.len() as f64;
        counts
            .iter()
            .map(|&c| {
                let d = c as f64 - expected;
                d * d / expected
            })
            .sum()
    }

    /// Upper bound for a chi-square statistic with `dof` degrees of freedom that a fair draw
    /// exceeds with probability far below 0.1 %: the mean plus six standard deviations.
    fn chi_square_bound(dof: usize) -> f64 {
        dof as f64 + 6.0 * (2.0 * dof as f64).sqrt()
    }

    /// Draws `n` choices from one turn's stream of `policy` (the state never changes, so the
    /// stream runs on) and counts how often each command of `pool` came up.
    fn histogram(
        policy: &mut RandomLegal,
        state: &GameState,
        board: &GraphBoard,
        pool: &[Command],
        n: usize,
    ) -> Vec<usize> {
        let mut counts = vec![0; pool.len()];
        for _ in 0..n {
            let cmd = policy.choose(state, board);
            let i = pool.iter().position(|&c| c == cmd);
            counts[i.unwrap_or_else(|| panic!("{cmd:?} is not in the pool"))] += 1;
        }
        counts
    }

    #[test]
    fn random_legal_picks_uniformly_among_the_legal_commands() {
        // No attack is legal at the start of the duel, so every hostility draws from all of them.
        let (board, state) = duel(6);
        let legal = legal_commands(&state, &board);
        assert!(legal.len() > 5 && !legal.iter().any(|&c| is_attack(&state, c)));
        for (seed, hostility) in [(1, 0), (2, 37), (3, 100)] {
            let mut policy = RandomLegal::new(profile(hostility, 1), seed);
            let counts = histogram(&mut policy, &state, &board, &legal, 200 * legal.len());
            let chi = chi_square(&counts);
            assert!(
                chi < chi_square_bound(legal.len() - 1),
                "hostility {hostility}: chi-square {chi:.1} for {counts:?}"
            );
        }
        // The first draw of fresh policies, one per seed, is uniform too.
        let mut counts = vec![0; legal.len()];
        for seed in 0..(200 * legal.len()) as u32 {
            let cmd = RandomLegal::new(profile(0, 1), seed).choose(&state, &board);
            counts[legal.iter().position(|&c| c == cmd).unwrap()] += 1;
        }
        let chi = chi_square(&counts);
        assert!(
            chi < chi_square_bound(legal.len() - 1),
            "first draws: {chi:.1} for {counts:?}"
        );
    }

    #[test]
    fn random_legal_attacks_at_the_hostility_rate_and_uniformly_within_each_pool() {
        let (board, state, _) = with_attack();
        let (attacks, rest): (Vec<_>, Vec<_>) = legal_commands(&state, &board)
            .into_iter()
            .partition(|&c| is_attack(&state, c));
        assert!(!attacks.is_empty() && rest.len() > 5);
        let all: Vec<_> = attacks.iter().chain(&rest).copied().collect();
        let n = 20_000;
        let mut policy = RandomLegal::new(profile(30, 1), 11);
        let counts = histogram(&mut policy, &state, &board, &all, n);
        let (hits, misses) = counts.split_at(attacks.len());
        let rate = hits.iter().sum::<usize>() as f64 / n as f64;
        // Six standard deviations of a binomial share of 20 000 draws at 0.3 is about 0.02.
        assert!((rate - 0.3).abs() < 0.02, "attack rate {rate}");
        if hits.len() > 1 {
            assert!(
                chi_square(hits) < chi_square_bound(hits.len() - 1),
                "{hits:?}"
            );
        }
        assert!(
            chi_square(misses) < chi_square_bound(misses.len() - 1),
            "{misses:?}"
        );
    }

    #[test]
    fn turn_streams_differ_between_factions_and_turns() {
        // `cl-session` seeds faction `f` with `level seed + f`; no two seats nor two turns of
        // one seat may share a stream, or opponents would mirror each other's draws.
        for level_seed in [0u32, 1, 392, 0x9E37_79B9, u32::MAX - 2] {
            let mut seen = BTreeSet::new();
            for turn in 0..500 {
                for faction in Faction::ALL {
                    let seed = level_seed.wrapping_add(faction.index() as u32);
                    assert!(
                        seen.insert(turn_seed(seed, turn, faction)),
                        "level seed {level_seed}: turn {turn} of {faction:?} repeats a stream"
                    );
                }
            }
        }
    }

    /// [`duel`] plus a Red knight on 3, which borders Yellow's pawn on 4 and can take it.
    fn with_attack() -> (GraphBoard, GameState, Command) {
        let (board, mut state) = duel(6);
        put(&mut state, 3, UnitKind::Knight, Faction::Red);
        let attack = Command::MoveUnit {
            from: TileId(3),
            to: TileId(4),
        };
        assert!(legal_commands(&state, &board).contains(&attack));
        (board, state, attack)
    }

    #[test]
    fn random_legal_with_hostility_0_never_attacks() {
        let (board, state, _) = with_attack();
        for seed in 0..200 {
            let mut policy = RandomLegal::new(profile(0, 1), seed);
            let cmd = policy.choose(&state, &board);
            assert!(!is_attack(&state, cmd), "seed {seed}: {cmd:?}");
        }
    }

    #[test]
    fn random_legal_with_hostility_100_always_attacks_when_it_can() {
        let (board, state, _) = with_attack();
        for seed in 0..200 {
            let mut policy = RandomLegal::new(profile(100, 1), seed);
            let cmd = policy.choose(&state, &board);
            assert!(is_attack(&state, cmd), "seed {seed}: {cmd:?}");
        }
    }

    #[test]
    fn attacks_are_moves_onto_enemy_units_or_capitals() {
        let (_, mut state, attack) = with_attack();
        assert!(is_attack(&state, attack));
        let onto_capital = Command::MoveUnit {
            from: TileId(0),
            to: TileId(5),
        };
        assert!(is_attack(&state, onto_capital));
        // An empty enemy tile, an own tile and anything but a move are not attacks.
        state.tile_mut(TileId(4)).unit = None;
        assert!(!is_attack(&state, attack));
        let own = Command::MoveUnit {
            from: TileId(1),
            to: TileId(2),
        };
        assert!(!is_attack(&state, own));
        assert!(!is_attack(&state, Command::EndTurn));
        assert!(!is_attack(&state, Command::RecruitPawn { at: TileId(5) }));
    }

    #[test]
    fn policy_for_maps_tiers_to_passive_random_legal_greedy_and_lookahead() {
        let (board, state, _) = with_attack();
        let p = |intelligence| profile(30, intelligence);
        let chosen = |policy: &mut dyn Policy| policy.choose(&state, &board);
        assert_eq!(chosen(&mut *policy_for(p(0), 1)), Command::EndTurn);
        for seed in 0..20 {
            assert_eq!(
                chosen(&mut *policy_for(p(1), seed)),
                chosen(&mut RandomLegal::new(p(1), seed)),
            );
            assert_eq!(
                chosen(&mut *policy_for(p(2), seed)),
                chosen(&mut Greedy::new(p(2), seed)),
            );
            for intelligence in [3, 4, u8::MAX] {
                let mut tier_3 = state.clone();
                tier_3.turn = BOOK_ROUNDS;
                assert_eq!(
                    policy_for(p(intelligence), seed).choose(&tier_3, &board),
                    Lookahead::new(p(intelligence), seed).choose(&tier_3, &board),
                    "tier {intelligence}"
                );
            }
        }
        // Tier 1 and tier 2 do not play alike here.
        let random: BTreeSet<_> = (0..20)
            .map(|seed| format!("{:?}", chosen(&mut *policy_for(p(1), seed))))
            .collect();
        assert!(random.len() > 1);
    }
}
