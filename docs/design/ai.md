# AI opponents

`crates/cl-ai`. A level assigns each AI faction a `Profile { hostility 0–100, intelligence 0–3 }`.
`policy_for(profile, seed)` returns the tier's `Policy`; `Session::play_ai` runs it until it returns
`EndTurn`, and ends the turn itself if the policy has not after `MAX_AI_COMMANDS_PER_TURN` commands
or proposes a refused one. Policies are deterministic for a seed, so replays never need the AI.

## Tiers

| Tier | Name | Behaviour | Status |
|---|---|---|---|
| 0 | Passive | ends the turn | done |
| 1 | Random legal | enumerates legal commands (`cl_rules::legal_commands`), picks uniformly (hostility below), ends the turn when it draws `EndTurn` or when nothing else remains | done (`cl_ai::RandomLegal`) |
| 2 | Greedy | scores each legal command by immediate value: income delta, tiles claimed, units threatened, capital safety; hostility weights capture and attack terms | done (`cl_ai::Greedy`) |
| 3 | Lookahead | greedy with one-ply search over the opponent's best reply and a small opening book for expansion | open; plays as tier 2 until then |

### Tier 1 in detail

Every step splits the legal commands into attacks — a `MoveUnit` onto a tile holding another
faction's unit or capital — and the rest, which always contains `EndTurn`. If an attack is legal,
the policy takes a uniformly chosen one with probability `hostility / 100`; otherwise it takes a
uniformly chosen command from the rest. `EndTurn` is one of those, so a turn ends with probability
`1/n` per step among `n` non-attacking commands, and for certain once only `EndTurn` is left.

Randomness: the policy owns a `Mulberry32`, restarted at the start of each of its faction's turns
from the policy seed (`cl-session` passes the level seed plus the faction index), the turn number
and the faction. It never draws from `GameState::rng`, so the AI does not shift forest growth or
capital relocation, and replays — which run no AI — reproduce that generator exactly. Because the
stream restarts every turn, a session rebuilt from a recording at a turn boundary plays on exactly
as the original would have.

### Tier 2 in detail

Every step lists the legal commands, applies each to a copy of the state (`cl_rules::apply`, so
every rule, present and future, is in the result) and scores it: the value of the position it
leads to minus the value of the position now. The best command is played if it scores above zero,
which is what ending the turn scores; otherwise the turn ends. After each command the list is built
again from the new state. The turn also ends after `MAX_GREEDY_COMMANDS_PER_TURN` (64) commands and,
with nothing legal, once the match is over.

The value of a position for the faction to move is its own terms at weight 50 minus its rivals'
terms at weight `hostility`, all integers (`cl_ai::weights`, ten points to a gold):

| Term | Points | Why |
|---|---|---|
| Treasury gold | 10 per gold up to a reserve of 10 per territory, 2 per gold beyond | Gold has to be spent to matter; with gold at full price beyond the reserve tier 2 hoards it (won 45 of 50 instead of 48) |
| Projected gold income | 80 per gold a turn (8 turns of it) | Capital, fed towns, less knight upkeep, forecast as `EndTurn` would pay it (R-ECO, R-UNIT-02) |
| Projected wheat surplus | 20 per wheat a turn | Wheat becomes gold only through towns that also cost gold; the forecast already counts the towns it feeds |
| Projected wheat shortfall | 80 per wheat a turn | The store drains and units or towns go hungry later: no town or unit the land cannot feed for good |
| Treasury wheat | 1 per wheat | Stored wheat only buffers upkeep and feeding; no command changes it within a turn, so it decides nothing until a lookahead tier values positions after a turn end |
| Upkeep the next turn end would lack | 100 per wheat or gold | R-UNIT-03 starves units then: above any unit's value for a turn |
| Land owned | 20 per tile | Each tile counts towards the land majority (R-VIC-02), on top of its wheat |
| Units | pawn 80, warrior 160, knight 280 | A pawn is two turns of the claims it makes; each rank adds what it newly takes (R-UNIT-06, R-UNIT-07); tuned on the strength test |
| Unit a rival can take next turn | minus half its value | The rival may or may not take it; without this term tier 2 won 43 of 50 |
| Capital a rival warrior or knight can enter next turn | minus 150 plus the gold share R-CAP-01 hands over | A warrior or knight on the capital keeps a warrior out |
| Idle unit | minus 10 per step beyond the 4 that reach a tile it could claim next turn | Walks units from the interior to the border; without it tier 2 won 45 of 50 |
| Rivals: land, units, treasury gold | as the own terms | What a capture takes from a rival is worth what it adds to the attacker |
| Rivals: capitals | 300 per capital a rival owns | Eliminating a rival (its last territory dissolves, R-CAP-02) leads to R-VIC-01; a capture that only moves a capital changes nothing here |

"Next turn" threats use the rules' range (R-UNIT-04) and capture matrix (`cl_rules::takes_unit`,
`cl_rules::enters_buildings`) for every rival warrior and knight; rival pawns take nothing.

Hostility, besides weighting the rivals' terms: at 0 attacks (as in tier 1) are never candidates, and
at 100 only attacks are while one is legal, played even when they score below zero.

Ties go to the policy's own `Mulberry32`, restarted every turn exactly as tier 1's is, so tier 2 is
deterministic, never draws from `GameState::rng` and plays on identically from a rebuilt session.

Speed: the policy builds the parts of the value that only a change of owner can change (territories,
distances to the border, rival reach) once per step, and again only for commands that claim a tile or
take a rival unit — once per destination, since which unit moves there does not change the owners,
covers and rival units the move leaves. Commands of one class — a field or town in one territory, a pawn on tiles equally
threatened and equally far from the border, a unit stepping onto equivalent tiles — lead to positions
of equal value, so one per class is applied. Property tests compare both shortcuts with valuing every
command from scratch.

Strength: against tier 1 on Salt Marsh (both at hostility 50, each tier on each seat in half the
matches, 80 rounds at most) tier 2 wins 48 of 50 matches and loses one; the other was undecided
after 80 rounds (`cl-session/tests/ai_strength.rs`, which requires 40). The win counts in the table
come from the same test with one term removed. Without the wheat shortfall it wins 45; without the
capital term it wins 49, as tier 1 seldom threatens a capital. Constructed positions test both.

### Budget

A whole tier-2 turn on Last Stand (frequency 8, 642 tiles, four factions) should take at most 50 ms
in the web build, so playing it on the main thread stalls the view for at most three frames. Release
builds with forest growth (R-FOR-03) and territory split and merge (R-CAP-02..05), `wasm32` measured
under Node, over three runs each, before and after #149 made claims and purchases in `cl_rules::apply`
cheaper:

| Match on Last Stand | Slowest turn, native | Slowest turn, `wasm32` |
|---|---|---|
| Tier 2 on every seat at the level's hostility (40 rounds) | 12 → 10 ms | 16–18 → 14 ms |
| Tier 2 against three tier-1 players, hostility 0 | 63 → 42–43 ms | 76–79 → 49–51 ms |
| The same at hostility 50 | 18–19 → 15 ms | 22–23 → 18–19 ms |
| The same at hostility 100 | 9 → 6–7 ms | 12–13 → 8–10 ms |

Against tier-1 players, tier 2 takes each seat in four of sixteen matches of 40 rounds, every seat
at the same hostility. The campaign plays Last Stand at tier 3 and hostility 90, inside the budget.
Hostility 0 is the slowest: tier 2 considers every claim along long borders, and each claim that
cuts a rival territory runs R-CAP-02 placement. Its slowest turn, set by one of the sixteen matches,
measured 49.9–50.5 ms in `wasm32`, so it can exceed the budget by a fraction of a millisecond.
Natively, over 32 matches each, every other hostility from 10 to 100 in steps of 10 stays at or
below 35 ms. Over the match that holds that turn, `cl_rules::apply` and `cl_rules::legal_commands`
take under a third of the instructions and `cl_ai::eval` most of the rest (`Model::new` alone a
third, a whole-board `cl_rules::territories` included), so the remaining margin has to come from the
valuation, not the rules. #149 halved the instructions `cl_rules` spends per turn without changing a
result: purchases count only their own territory, `legal_commands` indexes only the current faction,
the move search keeps one byte per tile, and a claim walks the territories around it only as far as
it takes to see that no capital changes. Re-measure the native rows with `cargo test --release -p
cl-session --test ai_strength -- --ignored --nocapture`; the `wasm32` rows run the same matches as a
`wasm32-wasip1` binary under Node's WASI, since the test harness's dependencies do not build there.

## Hostility

Scales the weight of aggressive terms (entering enemy tiles, taking units, threatening capitals)
against expansion and economy terms. 0 never attacks a unit or capital; 100 always prefers the
attack when it is legal. Tier 1, which has no scores, turns it into the chance of attacking when
an attack is legal; tier 2 weights what rivals lose by it (both above).

## Campaign curve (M4/M5)

Levels raise intelligence before hostility: a smarter but calm opponent teaches the economy; a
hostile one tests it. The first levels use tier 1 at hostility 20–40.

Status: decided. The campaign (`Level::campaign()`, files in `crates/cl-level/levels/`) has ten
levels. Every AI of a level shares one profile. From one level to the next, players, intelligence and
hostility never fall and at least one rises; hostility stays at 40 or below until intelligence reaches
tier 3.

| # | Title | `n` | Players | Intelligence | Hostility | Difficulty |
|---|---|---|---|---|---|---|
| 1 | Quiet Shore | 6 | 2 | 1 | 20 | Easy |
| 2 | Green Hills | 6 | 2 | 1 | 30 | Easy |
| 3 | Two Rivers | 6 | 2 | 1 | 40 | Easy |
| 4 | Salt Marsh | 7 | 2 | 2 | 40 | Normal |
| 5 | Three Crowns | 7 | 3 | 2 | 40 | Normal |
| 6 | Iron Coast | 7 | 3 | 3 | 40 | Hard |
| 7 | Broken Isles | 7 | 3 | 3 | 50 | Hard |
| 8 | Four Winds | 8 | 4 | 3 | 50 | Hard |
| 9 | Red Tide | 8 | 4 | 3 | 70 | Brutal |
| 10 | Last Stand | 8 | 4 | 3 | 90 | Brutal |

## Difficulty label

Status: decided. `Level::difficulty()` labels any level from its strongest opponents (highest
intelligence and highest hostility among the AI factions in play, defaults filled in); a level with
no AI faction has no label.

| Label | Highest intelligence | Highest hostility |
|---|---|---|
| Easy | 0–1 | any |
| Normal | 2 | any |
| Hard | 3 | below 60 |
| Brutal | 3 | 60 or more |
