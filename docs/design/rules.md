# Rules

Every rule has an id. Tests carry the id in their names; issues cite it; `crates/cl-rules/src/constants.rs`
names each number after it. Status: **done** (implemented and tested), **open** (backlog issue), or
**decided** (a default chosen for a gap in the original spec; a *Design question* issue tracks it).

## Board and factions

| Id | Rule | Status |
|---|---|---|
| R-TURN-01 | Turn order is Red, Yellow, Green, Blue among factions that still own a capital. | done |
| R-TURN-02 | `EndTurn` pays the ending faction's income (R-ECO), then applies upkeep (R-UNIT-02/03), town feeding (R-ECO-04), forest growth (R-FOR-03) and the victory check (R-VIC), then passes the turn; a full round increments the turn counter. The economy stages run per territory of the ending faction; a territory without a capital has no treasury and skips them. | done; decided (capital-less territories skip; the victory check runs after forest growth, and a winning `EndTurn` passes no turn) |
| R-TURN-03 | Any command of the current turn can be undone until `EndTurn`; undo replays from the turn start (`cl-session`). | done |
| R-TURN-04 | The camera of a watching human follows the acting faction's moves: each tile a move acts on glides to the point under the camera, then rests there. The human's own moves never move the camera, and a press on the planet stops the follow where it is. End-of-turn bookkeeping (income, upkeep, starvation, forest growth) is not followed. One faction's turn holds the camera for at most 8 s; a busier turn plays faster. | done (`cl_app::follow`; the units' animations play inside the same stops, `cl_app::motion`); decided (which events are followed, timings, budget) |

## Economy (per territory, paid into its capital's treasury)

| Id | Rule | Status |
|---|---|---|
| R-ECO-01 | Owned empty tile: +1 wheat per turn. | done |
| R-ECO-02 | Capital: +1 wheat, +1 gold per turn. | done |
| R-ECO-03 | Field: +2 wheat per turn. | done |
| R-ECO-04 | Town: +2 gold, −3 wheat per turn. Towns are fed whole, in tile-id order, after units, until the wheat runs out; an unfed town yields no gold. Example: 3 towns and 7 wheat → 2 towns fed, 4 gold, 6 wheat eaten. Town gold counts towards all-time gold (R-STAT-01); each unfed town is reported as `Event::TownUnfed`. | done |
| R-ECO-05 | Wheat feeds units before towns. | done (upkeep runs before town feeding) |
| R-ECO-06 | Forest: nothing. | done (no income branch) |

## Building (within the acting faction's territory, paid by that territory)

| Id | Rule | Status |
|---|---|---|
| R-BLD-01 | Town on an owned empty tile: 2 gold + 1 per town already in the territory. | done |
| R-BLD-02 | Field on an owned empty tile: 1 gold + 1 per field already in the territory. | done |
| R-BLD-03 | A town or field entered by an enemy unit becomes empty. "Enemy" is any unit of another faction than the tile's owner, so a unit claiming an unowned field or town clears it too; an own field or town keeps its cover. | done, decided (unowned counts as enemy) |

## Forest

| Id | Rule | Status |
|---|---|---|
| R-FOR-01 | A forest tile yields nothing and cannot be built on. | done |
| R-FOR-02 | A unit entering a forest tile clears it to empty, inside or outside its territory. | done |
| R-FOR-03 | Once per full round (in the `EndTurn` that completes it, before the turn counter advances), each forest tile has an `N %` chance (level default 10) to seed one random adjacent empty tile, owned or not; never fields, towns, capitals, sea or a tile with a unit. Forests are visited in tile-id order, each rolls the match RNG once and, on success, rolls again to pick among its seedable neighbours; a tile seeded this round seeds from the next round on. | done, decided (owned tiles included, #51; occupied tiles and roll order, #27) |

## Units

| Id | Rule | Status |
|---|---|---|
| R-UNIT-01 | Recruit a pawn on an owned land tile without a unit: 1 gold + 1 per unit already in the territory (any kind). | done |
| R-UNIT-02 | Upkeep per turn, paid by the ending faction's territories after income: pawn 1 wheat; warrior 2 wheat; knight 2 wheat + 1 gold. | done |
| R-UNIT-03 | When a territory cannot pay upkeep, units die until it can: knights first, then warriors, then pawns; oldest first within a kind, lower tile id first among units born on the same turn. Each death counts as a loss (R-STAT-01). Example: knight, two warriors and a pawn eat 7 wheat and 1 gold; with 4 wheat the knight and the older warrior die and 3 wheat is paid. | done, decided (order, tie by tile id) |
| R-UNIT-04 | One move per turn: up to 4 steps through the unit's own territory plus 1 step into any other tile, which becomes owned. A unit cannot end on a tile with another unit. Every tile between start and destination belongs to the unit's faction; units on the way do not block. An own destination is at most 4 steps away, a claimed one at most 5. An upgrade uses the move (R-UNIT-08). `reachable(state, board, from)` lists the legal destinations with their step counts. | done, decided (pass through own units) |
| R-UNIT-05 | A pawn may enter empty, forest and field tiles only. The restriction applies outside the unit's territory; inside it, any unit may end on any land tile without a unit (towns and the capital included), as a recruit may (R-UNIT-01). | done, decided (own tiles unrestricted) |
| R-UNIT-06 | A warrior may also enter enemy towns and capitals and take enemy pawns; never a warrior or knight, never a tile with an allied unit. There are no alliances: "allied" means the mover's own faction, and an enemy town is any town outside the mover's territory, owned by another faction or by nobody (as in R-BLD-03). A taken unit dies (`Event::UnitDied { cause: Captured }`, reported before the `UnitMoved` of the taker) and counts for R-STAT-01; the taker then claims the tile as any mover does (R-UNIT-10, R-BLD-03). A unit on a town is taken and the town razed in the same move. | done, decided (allies, event order) |
| R-UNIT-07 | A knight may take any enemy unit, and may enter whatever a warrior may. | done, decided (knight includes warrior) |
| R-UNIT-08 | Upgrade pawn → warrior: 1 gold + 1 per warrior or knight in the territory; needs and consumes the unit's move. | done |
| R-UNIT-09 | Upgrade warrior → knight: 2 gold + 2 per knight in the territory; needs and consumes the move. | done |
| R-UNIT-10 | Entering a tile claims it for the unit's owner (R-BLD-03, R-FOR-02, R-CAP-01 apply). | done |

## Capitals and territories

| Id | Rule | Status |
|---|---|---|
| R-CAP-01 | An enemy unit entering a capital turns it into an empty tile; the attacker's territory receives 25 % of its gold (floor). A treasury in debt yields nothing; an attacker territory without a capital receives nothing. The captured gold does not count as earned (R-STAT-01). The rest of the treasury, wheat included, stays with the territory at its new capital (R-CAP-02). If the capture splits the territory, its parts are resolved largest first (ties: the lowest tile id) and the first that keeps a capital inherits the rest; R-CAP-03 shares it among the parts. | done, decided (debt, no capital, all-time gold, split heir) |
| R-CAP-02 | Every territory has exactly one capital. When one is lost, a new capital appears on the empty tile closest to the territory's centre (least maximal graph distance, ties by seeded RNG); with no empty tile, a town; with none, a field; with none, the territory is dissolved and its tiles become unowned. Distances walk through the territory's own tiles. A tie takes one draw from the match RNG (`GameState::rng`, index `floor(r × ties)` over the tied tiles in id order); a unique site takes none. The new capital's founding turn is the current turn. A dissolved territory loses its treasury; its units stay where they stand. A territory that has no capital after a claim (a unit standing outside its territory claims a tile) founds one the same way, with an empty treasury. | done, decided (centre metric, distance through the territory, draw, dissolution, capital-less claims) |
| R-CAP-03 | When a territory is split, the part without a capital gets one by R-CAP-02, and gold and wheat are divided in proportion to tile counts: the new part gets `floor(amount × newTiles / totalTiles)`, the old part keeps the rest. Example: 16 tiles, 15 gold, 15 wheat, split 10/5 → new part 5/5, old part 10/10. `totalTiles` counts the old part and every new part; a part that dissolves (R-CAP-02) takes no share, so a split never loses gold or wheat. A debt is shared by magnitude, so its share also rounds toward zero. Parts found their capitals largest first (ties: the lowest tile id); each share is reported as a `TreasuryChanged` debit on the old capital and a credit on the new one. | done, decided (rounding, dissolving parts, debt, order) |
| R-CAP-04 | When two territories of one faction merge, the capital closest to the captured tile stays; the other becomes empty. Tie: the capital founded earlier stays; if founded the same turn, the larger territory's; if equal, the lower tile id. The captured tile is the one the claim took; distance walks through the merged territory. A claim that joins three or more territories keeps one capital by the same order. | done, decided (tie-break, distance through the territory, several territories) |
| R-CAP-05 | Merged territories pool their treasuries. Each capital that becomes empty reports its treasury as a `TreasuryChanged` debit and a credit on the capital that stays, then its `CoverChanged`. | done, decided (events) |

## Victory and statistics

| Id | Rule | Status |
|---|---|---|
| R-VIC-01 | A faction wins when no rival owns a capital. Checked at every `EndTurn` (R-TURN-02), after the economy and forest growth: when exactly one faction in play owns a capital, it wins — usually the faction ending its turn, which eliminated the last rival during it (a captured capital moves under R-CAP-02, so a faction is out only when its last territory dissolves). A rival eliminated mid-round only drops out of the turn order. With no capital left anywhere there is no winner. R-VIC-01 is checked before R-VIC-02. | done, decided (checked at `EndTurn`, not on capture) |
| R-VIC-02 | A faction wins when it has owned at least `percent` of the land for `turns` consecutive own turns (level default 60 %, 3 turns). The share is sampled at the end of each own `EndTurn`: owned land tiles × 100 ≥ `percent` × land tiles, in integers (sea never counts; a board without land has no majority). A faction without a capital has no majority. `majority_streak` counts per faction, grows by one at each own `EndTurn` that holds the share and resets when one does not; changes during rivals' turns do not matter. The faction ending its turn wins when its streak reaches `turns`; only it is checked, so of two factions holding the share (possible when `percent` ≤ 50) the first to complete its streak in turn order wins. Once a winner is set the match is over: the winning `EndTurn` emits `Victory` as its last event and no `TurnStarted`, and every later command is refused with `RuleError::GameOver`, the state unchanged. | done, decided (defaults; sampled at own turn end; ties by turn order) |
| R-STAT-01 | Track turns, units killed and lost per faction, all-time gold per faction; the victory screen shows them. `turns` counts completed rounds (the winning `EndTurn` counts its round only when it completes it). All-time gold adds every gold credit of `EndTurn` once — capital income and fed-town gold — and never subtracts spending or upkeep; captured gold is not earned (R-CAP-01). A taken unit counts once as killed for the taker's faction and once as lost for its own; a starved unit is a loss for its faction and nobody's kill. | done (gold, turns, captures, starvation losses; victory screen `cl_ui::victory_ui`, opened by `cl-app`, `docs/design/visuals.md`) |
| R-STAT-02 | A match is a level string plus its command log; replaying it reproduces the final state without AI. | done |

## Availability indicators

| Id | Rule | Status |
|---|---|---|
| R-UI-01 | A unit with a move or upgrade left shows a rotating star. "Left" means legal now: the unit is the subject of at least one `MoveUnit` or `Upgrade` in `legal_commands`, so a unit that has not acted but is boxed in and cannot afford its upgrade shows none. | `can_act` in snapshot done, decided (legal, not merely unused; `cl_rules::availability`); star mesh done (`cl-scenery::build_stars`); drawing in the app open |
| R-UI-02 | A capital whose territory can afford any action shows the same star. "Action" means a legal `RecruitPawn`, `BuildField` or `BuildTown` in the territory (cost, free tile and empty tile all count); upgrades belong to the unit's star (R-UI-01). | `can_build` done, decided (recruit or build, exact; `cl_rules::availability`); star mesh done (`cl-scenery::build_stars`); drawing in the app open |
| R-UI-03 | What a command of the human's, or a computer's whole turn, changed is told in short notices at the top of the game HUD: a capital taken or moved, a territory split, units lost in combat, towns and units a faction cannot feed, a faction out, the winner, and a summary of each opponent's turn. Kinds, wording and timing: `docs/design/visuals.md` (Event notices). | done (`cl_ui::group`, `cl_ui::Notices`, `cl_app::notices`), decided (kinds, grouping, wording, timing, undo) |
