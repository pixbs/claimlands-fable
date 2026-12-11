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
| 2 | Greedy | scores each legal command by immediate value: income delta, tiles claimed, units threatened, capital safety; hostility weights capture and attack terms | open; plays as tier 1 until then |
| 3 | Lookahead | greedy with one-ply search over the opponent's best reply and a small opening book for expansion | open; plays as tier 1 until then |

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

## Hostility

Scales the weight of aggressive terms (entering enemy tiles, taking units, threatening capitals)
against expansion and economy terms. 0 never attacks a unit or capital; 100 always prefers the
attack when it is legal. Tier 1, which has no scores, turns it into the chance of attacking when
an attack is legal (above).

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
