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
| `policy_for(profile, seed)` | The policy implementing a tier: 0 → `Passive`, 1 and up → `RandomLegal` until tiers 2 and 3 land |
| `Passive` | Tier 0: always ends the turn |
| `RandomLegal::new(profile, seed)` | Tier 1: a uniform pick among the legal commands; attacks with probability `hostility / 100` when one is legal (`docs/design/ai.md`) |

## Invariants
- Every returned command is legal for the current faction (tests apply it and assert `Ok`).
- Same state, profile and seed → same command on every platform; randomness is `cl_noise::Mulberry32`.
- A policy's generator is its own, restarted each turn from (seed, turn, faction); it never touches
  `GameState::rng`, and a choice does not depend on earlier turns.
- When nothing is legal (the match is over) a policy returns `EndTurn`, which the rules refuse; the
  caller stops there (`Session::play_ai` returns `None`).
- No policy inspects anything the rules would not let it act on.

## Testing
Legality of every command a policy emits over scripted multi-turn duels; determinism across two
runs and independence from earlier turns; ending the turn when only `EndTurn` is legal or the match
is over; hostility 0 and 100; every legal command reachable; uniform picks and the attack rate
checked by chi-square over thousands of draws; distinct streams for every seat and turn. Whole tier-1 matches on random levels
run in `cl-session/tests/ai_match.rs`. Behaviour tests of later tiers arrive with them (issues M5).

## Non-goals
Turn orchestration (`cl-session`), rule evaluation (`cl-rules`), difficulty curves of the campaign (level data).
