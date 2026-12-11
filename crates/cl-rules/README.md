# cl-rules

## Purpose
The whole game as a pure state machine: `apply(&mut state, board, command)` either rejects the
command with a `RuleError` and leaves the state untouched, or mutates it and returns the `Event`s
that describe what changed. Nothing here knows about geometry beyond the `Board` adjacency trait,
time, threads, rendering or input, which is what makes every rule testable on a seven-tile board in
microseconds. Rule identifiers (`R-ECO-03`) in `docs/design/rules.md` name each rule; tests carry
the same identifiers.

## Public API
| Item | Role |
|---|---|
| `GameState` | Tiles, treasuries per capital, settings, stats (R-STAT-01), turn and current faction, `winner` and per-faction `majority_streak` (R-VIC-01/02); `GameState::new(&snapshot, settings, seed)` |
| `Command` | `MoveUnit`, `RecruitPawn`, `Upgrade`, `BuildTown`, `BuildField`, `EndTurn` |
| `Event` | What a command changed, in order; the view layer marks dirty regions from these (`TownUnfed` marks a town that went hungry under R-ECO-04; `UnitDied { cause: Captured }` precedes the taker's `UnitMoved`; `CapitalMoved` re-keys a treasury under R-CAP-02; gold and wheat moving between treasuries under R-CAP-01, R-CAP-03 and R-CAP-05 arrive as a debit and a credit `TreasuryChanged`) |
| `RuleError` | Why a command was refused; `GameOver` once a winner is set; `NotYetImplemented(rule id)` for rules still on the backlog |
| `apply` | The only entry point that changes a state |
| `reachable(&state, board, from)` | Legal `MoveUnit` destinations of the unit on `from` with their step counts (R-UNIT-04..07), takes included; `apply` accepts exactly these |
| `move_path(board, from, to, own)` | The tiles a move crosses, ends included, on the same search `reachable` measures (R-UNIT-04): one tile per step, every tile between the ends the mover's own; for a view that draws the move tile by tile |
| `takes_unit(attacker, defender)`, `enters_buildings(kind)` | The capture matrix of R-UNIT-05..07 for a destination alone, range aside: which unit kind takes which, and which kinds enter a foreign town or capital. For the AI's threat estimates |
| `territories(&state, board)` | Connected same-owner components with their capital, recomputed on demand |
| `legal_commands(&state, board)` | Every command `apply` accepts from the current faction, in a fixed order (tiles ascending; per tile moves, `Upgrade`, `RecruitPawn`, `BuildField`, `BuildTown`; `EndTurn` last); empty once the match is over. For the AI tiers and the UI |
| `availability(&state, board)` | `Availability { units, capitals }`: units with a legal move or upgrade (R-UI-01) and capitals whose territory has a legal recruit or build (R-UI-02), derived from `legal_commands` |
| `price(&state, board, cmd)` | The gold a build, recruit or upgrade costs now, affordable or not (`None` for moves, `EndTurn` and purchases another check refuses); from the same check `apply` runs, so the HUD shows costs without restating them |
| `state.snapshot(board, frequency, seed)` | The `WorldSnapshot` the view reads; `can_act` and `can_build` come from `availability` |
| `constants` | Every tunable number of the rules, named after its rule id |

## Invariants
- `apply` is transactional: on `Err` the state is unchanged (checked by tests that compare before and after).
- `apply` accepts `MoveUnit { from, to }` exactly when `to` is in `reachable(&state, board, from)` (property test against an exhaustive path search), and `move_path` gives every listed destination a walk of exactly its step count through the mover's own tiles (same property test).
- `legal_commands` lists exactly the commands `apply` accepts, each once (property tests on random positions: every listed command is accepted; every accepted command of a random probe, and of the exhaustive command set, is listed). It reuses `apply`'s purchase checks and `reachable`, so it follows new rules without changes of its own.
- `price` is the gold `apply` takes for an accepted purchase and the `needed` of its `CannotAfford` refusal (property test on random positions and probes).
- `legal_commands` is linear in tiles per movable unit: one pass over the current faction's territories, constant-time purchase checks per tile, one bounded search per unit; a test bounds size and time on a board as large as the largest sphere.
- `apply` costs the territories a command touches, not the board: a purchase counts its own territory, a move searches its unit's range, and a claim walks the territories around the claimed tile only as far as it takes to see that no capital changes; split and merge run in full only where they have work to do. `src/reference.rs` keeps the implementation before #149 as a test oracle, and property tests require identical results (below).
- Every owned tile belongs to exactly one territory, and every territory has exactly one capital after every command, given it had one before (property test over random command sequences). A claim that splits a territory founds a capital in each part that lost it and shares the treasury by tile count (R-CAP-02, R-CAP-03); one that joins territories keeps the capital closest to the claimed tile and pools the treasuries (R-CAP-04, R-CAP-05); a territory that cannot host a capital dissolves.
- A claim never creates gold or wheat, and destroys them only when a captured capital leaves no part of its territory able to inherit its treasury (R-CAP-01); a claim that captures no capital conserves both (property test).
- Treasuries are keyed by capital tile: a capital that moves takes its treasury with it (`Event::CapitalMoved`).
- Sea tiles never carry cover, owner or unit.
- Covers change at `EndTurn` only where forests grow (R-FOR-03): at the end of a round, onto bare land without a unit next to a forest.
- Units stand on their own faction's land, or on unowned land where a dissolved territory left them (R-CAP-02); never on a rival's tile.
- No treasury goes into debt: purchases check the gold, upkeep starves units rather than overdraw (R-UNIT-03), towns eat only the wheat left (R-ECO-04).
- A move never creates or destroys gold or wheat: capture shares (R-CAP-01), split shares (R-CAP-03) and pooled treasuries (R-CAP-05) only move them; only a captured treasury whose territory keeps no capital loses its rest.
- The events of a command describe it completely: folding them over the previous state gives the new owners, covers, units and treasuries.
- `EndTurn` runs the economy per territory of the ending faction in rule order: income (R-ECO-01..03), then upkeep with starvation (R-UNIT-02/03), then town feeding (R-ECO-04) from the wheat the units left (R-ECO-05). Events follow that order: income `TreasuryChanged`, `UnitDied { cause: Starved }` per starved unit, upkeep `TreasuryChanged`, feeding `TreasuryChanged` and `TownUnfed` per hungry town; then the victory check (R-VIC-01/02), and finally `TurnStarted` — or, when the check names a winner, `Victory` as the last event and no `TurnStarted`.
- At most one `Victory` is ever emitted; once `state.winner` is set it never changes and `apply` refuses every command with `RuleError::GameOver`, the state unchanged (property test over random boards).
- `majority_streak` changes only at its own faction's `EndTurn` (R-VIC-02).
- Determinism: same state + same command → same events and state on every platform (`cl_noise::Mulberry32` is the only randomness).
- Forest growth (R-FOR-03) runs in the `EndTurn` that completes a round, draws from `state.rng` in tile-id order, and only ever turns bare land without a unit into forest.

## Testing
Unit tests per rule id on `GraphBoard::flower()` and small graphs. `tests/invariants.rs` plays
random games on small hex boards (sea, rim or wrap, two to four factions, a few stray units on
unowned land as dissolutions leave them) from `legal_commands`,
`EndTurn` and random probes, and after every command checks the invariants above with their rule
ids (victory included: who wins by which rule, streaks, nothing accepted after the match):
listed commands are accepted and accepted ones listed, refusals leave the state unchanged,
the events fold to the new state, and replaying the log reproduces every state and event
(R-STAT-02). The generators of starting positions and command streams live in
`tests/support/mod.rs`, shared with the crate's own unit tests. Each run draws new games; failing cases are saved in
`proptest-regressions/invariants.txt` and replayed first. One capital per territory is checked after every
command, splits and merges included, and a move must conserve the gold and wheat of all
treasuries except what a captured treasury without an heir loses. A second test plays 64 games
from a fixed seed and asserts floors on what they reach (captures, capital captures, merges, new
capitals, moves of stray units, dissolutions, starvation, fed and unfed towns, forest growth, both victories), so a
generator that stops reaching a rule fails. `insta` snapshots of scripted games once the move
rules land.

`src/reference.rs` holds the code of `apply`, `legal_commands`, `price`, `reachable`,
`move_path`, `territories` and `territory_of` as they were before #149 made them cheaper. Its
property tests play random games from the same generators and compare, before every step, the
current and the old results of all seven (`move_path` for every unit to every tile) for every legal command, every purchase on every tile and every move of
the current faction's units, events and resulting states alike; a second set does the same on
arbitrary positions (several capitals or none in a territory, units anywhere), checks the
purchase summaries against the old index, and checks that every split or merge `settle_claim`
skips would have changed nothing.

## Non-goals
Turn orchestration, undo, replays (`cl-session`), AI (`cl-ai`), level parsing (`cl-level`).
