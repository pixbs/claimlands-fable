# cl-ai

## Purpose
Computer opponents. A `Profile` (hostility 0–100, intelligence tier 0–3) selects a `Policy`; a policy
reads the `GameState` and `Board` and returns the next `Command`. Policies only ever return commands
`cl-rules` accepts, and they are deterministic for a given seed, so a replay of AI moves needs no AI.

## Public API
| Item | Role |
|---|---|
| `Profile` | Level-defined difficulty knobs |
| `Policy` | `choose(&mut self, &GameState, &dyn Board) -> Command`; returns `EndTurn` when nothing else is wanted |
| `policy_for(profile, seed)` | The policy implementing a tier: 0 → `Passive`, 1 → `RandomLegal`, 2 and 3 → `Greedy` until tier 3 lands |
| `Passive` | Tier 0: always ends the turn |
| `RandomLegal::new(profile, seed)` | Tier 1: a uniform pick among the legal commands; attacks with probability `hostility / 100` when one is legal (`docs/design/ai.md`) |
| `Greedy::new(profile, seed)` | Tier 2: plays the legal command whose result is worth most, until none beats ending the turn; hostility weights what rivals lose, 0 never attacks, 100 always attacks when it can |
| `Greedy::scores` | Every candidate command with its score, the way `choose` sees it |
| `MAX_GREEDY_COMMANDS_PER_TURN` | Tier 2 ends its turn after this many commands |
| `weights` | Every tier-2 scoring weight, in points (ten to a gold), each with its reason |

## Invariants
- Every returned command is legal for the current faction (tests apply it and assert `Ok`).
- Same state, profile and seed → same command on every platform; randomness is `cl_noise::Mulberry32`,
  and tier-2 scores are integers, so ties are exact.
- A policy's generator is its own, restarted each turn from (seed, turn, faction); it never touches
  `GameState::rng`, and a choice does not depend on earlier turns.
- When nothing is legal (the match is over) a policy returns `EndTurn`, which the rules refuse; the
  caller stops there (`Session::play_ai` returns `None`).
- Tier 2 values a command by `cl_rules::apply` on a copy of the state. It skips work only where the
  result is provably equal: commands that change no owner and no rival unit keep the model (territories,
  border distances, rival reach) and the rivals' terms, moves that do change them share one model per
  destination, and commands of one class (a build in one territory, a recruit or a step onto an
  equivalent tile) score alike. Property tests check these shortcuts against valuing every command
  from scratch.
- Tier 2's forecast of the next turn end equals what `EndTurn` pays whenever no unit starves, and its
  map of rival reach equals `cl_rules::reachable` for every rival warrior and knight (property tests).
- No policy inspects anything the rules would not let it act on.

## Testing
Legality of every command a policy emits over scripted multi-turn duels and random positions;
determinism across two runs and independence from earlier turns; ending the turn when only `EndTurn`
is legal, when nothing scores above it, after the command cap, or once the match is over; hostility 0
and 100. For tier 1, every legal command reachable, uniform picks and the attack rate checked by
chi-square over thousands of draws, and distinct streams for every seat and turn. For tier 2, one
constructed position per scoring term in which that term decides (claims, towns, upkeep shortfall,
threatened units, capital guard, idle units, captures by hostility, eliminating a rival),
tie-breaking, and the equivalence property tests above. Whole matches on random levels and tier 2
against tier 1 run in `cl-session/tests/ai_match.rs` and `cl-session/tests/ai_strength.rs`.

## Non-goals
Turn orchestration (`cl-session`), rule evaluation (`cl-rules`), difficulty curves of the campaign (level data).
