//! The tier-2 position value: what a position is worth to one faction, in the points of
//! [`crate::weights`].
//!
//! [`Model`] holds the parts of a position that only a claim or a capture changes — the faction's
//! territories, how far each of its tiles is from a tile it could claim, and which of its tiles
//! rival units can reach next turn — so the policy builds it once per decision and again only for
//! the commands that [`reshape`](reshapes) it. [`value`] reads the rest from the state.

use std::collections::VecDeque;

use cl_model::{Board, Cover, Faction, TileId, UnitKind};
use cl_rules::constants::{
    CAPITAL_GOLD, CAPITAL_WHEAT, EMPTY_WHEAT, FIELD_WHEAT, KNIGHT_UPKEEP_GOLD, KNIGHT_UPKEEP_WHEAT,
    MOVE_RANGE_OWN, PAWN_UPKEEP_WHEAT, TOWN_GOLD, TOWN_WHEAT, WARRIOR_UPKEEP_WHEAT,
};
use cl_rules::{Command, GameState, Territory, enters_buildings, takes_unit, territories};

use crate::weights;

/// What only a change of owner can change, seen from `faction`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Model {
    /// The faction the position is valued for.
    faction: Faction,
    /// Its territories.
    territories: Vec<Territory>,
    /// Per tile: the index in `territories` of the territory holding it.
    territory_of: Vec<Option<usize>>,
    /// Per tile: steps through the faction's territory from the tile to the nearest own tile that
    /// borders land of another owner or of none. `None` off the territory and in territories
    /// with no such border.
    border_steps: Vec<Option<u32>>,
    /// Per tile: the strongest rival warrior or knight that could end a move there on its next
    /// turn, range alone (R-UNIT-04). Rival pawns take nothing and enter no building, so they
    /// threaten nothing the value counts.
    threat: Vec<Option<UnitKind>>,
}

impl Model {
    /// The model of `state` for `faction`.
    pub(crate) fn new(state: &GameState, board: &dyn Board, faction: Faction) -> Self {
        let territories: Vec<Territory> = territories(state, board)
            .into_iter()
            .filter(|t| t.owner == faction)
            .collect();
        let mut territory_of = vec![None; state.tiles.len()];
        for (i, territory) in territories.iter().enumerate() {
            for id in &territory.tiles {
                territory_of[id.index()] = Some(i);
            }
        }
        Self {
            faction,
            territories,
            territory_of,
            border_steps: border_steps(state, board, faction),
            threat: threat(state, board, faction),
        }
    }
}

/// `true` when `cmd` may change a tile's owner or a rival's unit, and so the [`Model`] and the
/// rivals' terms: a move onto a tile the mover's faction does not own (R-UNIT-10) or onto a
/// rival's unit (R-UNIT-06, R-UNIT-07). Every other command leaves both as they are: purchases
/// change an own cover, unit or treasury, and a move inside the territory changes an own unit's
/// place and at most clears a forest (R-FOR-02).
pub(crate) fn reshapes(state: &GameState, cmd: Command) -> bool {
    match cmd {
        Command::MoveUnit { to, .. } => {
            let tile = state.tile(to);
            tile.owner != Some(state.current) || tile.unit.is_some_and(|u| u.owner != state.current)
        }
        _ => false,
    }
}

/// What decides the score of a command that does not reshape the [`Model`], beyond the command
/// itself: two such commands of the same class lead to positions of equal [`value`]. The policy
/// scores one command per class and gives the rest the same score.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum Class {
    /// A field or town on an empty tile: only the territory's forecast changes.
    Build {
        /// `true` for a field, `false` for a town.
        field: bool,
        /// The territory that pays.
        territory: usize,
    },
    /// A pawn recruited on a free tile.
    Recruit {
        /// The territory that pays and feeds it.
        territory: usize,
        /// The tile's [`Spot`].
        spot: Spot,
    },
    /// A unit moved onto a tile of its own faction.
    Step {
        /// The tile it leaves.
        from: TileId,
        /// The territory it ends in, which feeds it. A unit stands outside its territories only
        /// after one dissolved under it (R-CAP-02), and may then step into either of two.
        territory: Option<usize>,
        /// The destination's [`Spot`] for the unit.
        spot: Spot,
        /// The destination is a forest the move clears (R-FOR-02).
        forest: bool,
        /// The destination is its territory's capital (the one that pays, `Territory::capital`),
        /// which a warrior or knight there guards. Until merging lands (R-CAP-04) a territory
        /// can hold more than one capital tile.
        capital: bool,
    },
}

/// What [`value`] reads about the tile a unit ends on.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) struct Spot {
    /// A rival unit could take the unit there next turn.
    threatened: bool,
    /// Steps beyond reach of a claim (see [`crate::weights::IDLE_STEP`]).
    idle: u32,
}

impl Model {
    fn spot(&self, at: TileId, kind: UnitKind) -> Spot {
        Spot {
            threatened: self.threat[at.index()].is_some_and(|k| takes_unit(k, kind)),
            idle: self.idle_steps(at),
        }
    }

    fn idle_steps(&self, at: TileId) -> u32 {
        self.border_steps[at.index()].map_or(0, |s| s.saturating_sub(MOVE_RANGE_OWN))
    }

    /// The [`Class`] of `cmd` in `state`, which this model describes; `None` for commands scored
    /// on their own: those that [`reshape`](reshapes) the model, upgrades and `EndTurn`.
    pub(crate) fn class(&self, state: &GameState, cmd: Command) -> Option<Class> {
        if reshapes(state, cmd) {
            return None;
        }
        let territory = |at: TileId| self.territory_of[at.index()];
        match cmd {
            Command::BuildField { at } | Command::BuildTown { at } => Some(Class::Build {
                field: matches!(cmd, Command::BuildField { .. }),
                territory: territory(at)?,
            }),
            Command::RecruitPawn { at } => Some(Class::Recruit {
                territory: territory(at)?,
                spot: self.spot(at, UnitKind::Pawn),
            }),
            Command::MoveUnit { from, to } => {
                let unit = state.tile(from).unit?;
                let tile = state.tile(to);
                Some(Class::Step {
                    from,
                    territory: territory(to),
                    spot: self.spot(to, unit.kind),
                    forest: tile.cover == Cover::Forest,
                    capital: territory(to).and_then(|i| self.territories[i].capital) == Some(to),
                })
            }
            Command::Upgrade { .. } | Command::EndTurn => None,
        }
    }
}

/// The value of `state` for the model's faction at `hostility`: its own terms at
/// [`weights::NEUTRAL_HOSTILITY`] against its rivals' terms at `hostility`, so hostility 0
/// ignores what rivals lose and 100 counts it twice.
pub(crate) fn value(state: &GameState, model: &Model, hostility: u8) -> i64 {
    combine(own(state, model), rivals(state, model.faction), hostility)
}

/// [`value`] from its two parts.
pub(crate) fn combine(own: i64, rivals: i64, hostility: u8) -> i64 {
    own * weights::NEUTRAL_HOSTILITY - rivals * i64::from(hostility)
}

/// The faction's own terms: land, economy, units, threats, idle units.
pub(crate) fn own(state: &GameState, model: &Model) -> i64 {
    let me = model.faction;
    let mut points = 0;
    for territory in &model.territories {
        points += weights::TILE * count(territory.tiles.len());
        if let Some(capital) = territory.capital {
            let forecast = Forecast::new(state, territory, capital);
            points += weights::treasury_gold(forecast.gold)
                + weights::WHEAT * forecast.wheat
                + weights::GOLD_INCOME * forecast.gold_income
                + weights::WHEAT_INCOME * forecast.wheat_income.max(0)
                + weights::WHEAT_DRAIN * forecast.wheat_income.min(0)
                - weights::DEFICIT * forecast.deficit;
            let tile = state.tile(capital);
            let enterable = model.threat[capital.index()].filter(|&k| enters_buildings(k));
            if let Some(attacker) = enterable
                && tile.unit.is_none_or(|u| takes_unit(attacker, u.kind))
            {
                points -= weights::capital_exposed(forecast.gold);
            }
        }
    }
    for (id, tile) in state.ids().zip(&state.tiles) {
        let Some(unit) = tile.unit.filter(|u| u.owner == me) else {
            continue;
        };
        let worth = weights::unit(unit.kind);
        let spot = model.spot(id, unit.kind);
        points += worth - weights::IDLE_STEP * i64::from(spot.idle);
        if spot.threatened {
            points -= worth * weights::THREATENED_PERCENT / 100;
        }
    }
    points
}

/// The rivals' terms: their land, units, gold and capitals. Only a command that
/// [`reshapes`] the model can change them: every other one touches only the mover's own tiles,
/// units and treasuries.
pub(crate) fn rivals(state: &GameState, me: Faction) -> i64 {
    let rival = |owner: Option<Faction>| owner.is_some_and(|f| f != me);
    let mut points = 0;
    for tile in &state.tiles {
        if rival(tile.owner) {
            points += weights::TILE;
            if tile.cover == Cover::Capital {
                points += weights::RIVAL_CAPITAL;
            }
        }
        if let Some(unit) = tile.unit.filter(|u| u.owner != me) {
            points += weights::unit(unit.kind);
        }
    }
    for (capital, treasury) in &state.treasuries {
        if rival(state.tile(*capital).owner) {
            points += weights::treasury_gold(treasury.gold);
        }
    }
    points
}

/// The next `EndTurn` of one territory as the policy foresees it (R-TURN-02): income, upkeep and
/// town feeding, ignoring which unit would starve.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Forecast {
    /// Gold in the treasury now.
    gold: i64,
    /// Wheat in the treasury now.
    wheat: i64,
    /// Gold the turn end adds: capital income and fed towns, less knight upkeep.
    gold_income: i64,
    /// Wheat the turn end adds: tile income, less upkeep and what fed towns eat.
    wheat_income: i64,
    /// Wheat and gold the upkeep would lack.
    deficit: i64,
}

impl Forecast {
    fn new(state: &GameState, territory: &Territory, capital: TileId) -> Self {
        let treasury = state.treasuries.get(&capital).copied().unwrap_or_default();
        let (mut gold_income, mut wheat_income, mut towns) = (0, 0, 0);
        for &id in &territory.tiles {
            let tile = state.tile(id);
            match tile.cover {
                Cover::None => wheat_income += EMPTY_WHEAT,
                Cover::Capital => {
                    wheat_income += CAPITAL_WHEAT;
                    gold_income += CAPITAL_GOLD;
                }
                Cover::Field => wheat_income += FIELD_WHEAT,
                Cover::Town => towns += 1,
                Cover::Forest => {}
            }
            // R-UNIT-02: units of the owner standing in the territory.
            match tile
                .unit
                .filter(|u| u.owner == territory.owner)
                .map(|u| u.kind)
            {
                Some(UnitKind::Pawn) => wheat_income -= PAWN_UPKEEP_WHEAT,
                Some(UnitKind::Warrior) => wheat_income -= WARRIOR_UPKEEP_WHEAT,
                Some(UnitKind::Knight) => {
                    wheat_income -= KNIGHT_UPKEEP_WHEAT;
                    gold_income -= KNIGHT_UPKEEP_GOLD;
                }
                None => {}
            }
        }
        let wheat_left = treasury.wheat + wheat_income;
        let gold_left = treasury.gold + gold_income;
        let deficit = (-wheat_left).max(0) + (-gold_left).max(0);
        // R-ECO-04, R-ECO-05: whole towns from the wheat the units leave.
        let fed = (wheat_left.max(0) / TOWN_WHEAT).min(towns);
        Self {
            gold: treasury.gold,
            wheat: treasury.wheat,
            gold_income: gold_income + TOWN_GOLD * fed,
            wheat_income: wheat_income - TOWN_WHEAT * fed,
            deficit,
        }
    }
}

fn count(n: usize) -> i64 {
    i64::try_from(n).expect("tile counts fit in i64")
}

/// [`Model::border_steps`]: a breadth-first search through the faction's tiles from every own
/// tile next to land it does not own.
fn border_steps(state: &GameState, board: &dyn Board, faction: Faction) -> Vec<Option<u32>> {
    let own = |id: TileId| state.tile(id).owner == Some(faction);
    let mut steps = vec![None; state.tiles.len()];
    let mut queue = VecDeque::new();
    for id in state.ids().filter(|&id| own(id)) {
        let border = board
            .neighbors(id)
            .iter()
            .any(|&n| !own(n) && state.tile(n).terrain.is_land());
        if border {
            steps[id.index()] = Some(0);
            queue.push_back(id);
        }
    }
    while let Some(id) = queue.pop_front() {
        let next = steps[id.index()].expect("queued tiles have a step count") + 1;
        for &n in board.neighbors(id) {
            if own(n) && steps[n.index()].is_none() {
                steps[n.index()] = Some(next);
                queue.push_back(n);
            }
        }
    }
    steps
}

/// [`Model::threat`]: for every rival warrior and knight, the tiles R-UNIT-04 lets it reach on
/// its owner's next turn — up to `MOVE_RANGE_OWN` steps through its owner's tiles, then one step
/// onto a tile of another owner — keeping the strongest kind per tile. Only tiles the rival does
/// not own are marked, which covers every tile of `faction`.
fn threat(state: &GameState, board: &dyn Board, faction: Faction) -> Vec<Option<UnitKind>> {
    let n = state.tiles.len();
    let mut best: Vec<Option<UnitKind>> = vec![None; n];
    // `walked[i] == stamp` marks a tile the current search has walked through; the stamp changes
    // per search, so the buffer is never cleared.
    let mut walked = vec![0u32; n];
    let mut queue = VecDeque::new();
    let mut stamp = 0;
    for start in state.ids() {
        let Some(unit) = state.tile(start).unit else {
            continue;
        };
        if unit.owner == faction || unit.kind == UnitKind::Pawn {
            continue;
        }
        stamp += 1;
        let theirs = |id: TileId| state.tile(id).owner == Some(unit.owner);
        walked[start.index()] = stamp;
        queue.push_back((start, 0));
        while let Some((id, steps)) = queue.pop_front() {
            for &next in board.neighbors(id) {
                if theirs(next) {
                    if walked[next.index()] != stamp && steps < MOVE_RANGE_OWN {
                        walked[next.index()] = stamp;
                        queue.push_back((next, steps + 1));
                    }
                } else if next != start {
                    // The claim step (`MOVE_RANGE_CLAIM`, one tile) off the walked tiles; a unit
                    // never moves onto its own tile.
                    let slot = &mut best[next.index()];
                    *slot = (*slot).max(Some(unit.kind));
                }
            }
        }
    }
    best
}

#[cfg(test)]
#[allow(clippy::pedantic)]
mod tests {
    use cl_model::GraphBoard;
    use cl_rules::{apply, legal_commands, reachable};
    use proptest::prelude::*;

    use super::*;
    use crate::testkit::{SIDE, arb_state, capital, land, line, own, put, torus};

    /// The threat map from the rules' own move search: every rival warrior and knight moved as
    /// if it were its owner's turn, alone on a copy of `state` without `faction`'s buildings, so
    /// that only range decides (R-UNIT-04).
    fn threat_by_reachable(
        state: &GameState,
        board: &GraphBoard,
        faction: Faction,
    ) -> Vec<Option<UnitKind>> {
        let mut probe = state.clone();
        probe.winner = None;
        for tile in &mut probe.tiles {
            tile.unit = None;
            if tile.owner == Some(faction) {
                tile.cover = Cover::None;
            }
        }
        let mut best = vec![None; state.tiles.len()];
        for from in state.ids() {
            let Some(unit) = state.tile(from).unit else {
                continue;
            };
            if unit.owner == faction || unit.kind == UnitKind::Pawn {
                continue;
            }
            let mut turn = probe.clone();
            turn.current = unit.owner;
            turn.tile_mut(from).unit = Some(cl_rules::Unit {
                acted: false,
                ..unit
            });
            for (to, _) in reachable(&turn, board, from) {
                best[to.index()] = best[to.index()].max(Some(unit.kind));
            }
        }
        best
    }

    proptest! {
        #![proptest_config(ProptestConfig::with_cases(256))]

        #[test]
        fn threat_marks_exactly_what_rival_units_reach_on_their_turn(state in arb_state()) {
            let board = torus(SIDE);
            for faction in [Faction::Red, Faction::Yellow, Faction::Green] {
                let model = Model::new(&state, &board, faction);
                let expected = threat_by_reachable(&state, &board, faction);
                for id in state.ids().filter(|&id| state.tile(id).owner == Some(faction)) {
                    prop_assert_eq!(model.threat[id.index()], expected[id.index()], "{:?}", id);
                }
            }
        }

        #[test]
        fn forecast_is_what_end_turn_pays_when_nothing_starves(state in arb_state()) {
            let board = torus(SIDE);
            prop_assume!(state.winner.is_none());
            let model = Model::new(&state, &board, state.current);
            let mut ended = state.clone();
            apply(&mut ended, &board, Command::EndTurn).unwrap();
            for territory in &model.territories {
                let Some(capital) = territory.capital else { continue };
                let forecast = Forecast::new(&state, territory, capital);
                if forecast.deficit > 0 {
                    continue;
                }
                let before = state.treasuries.get(&capital).copied().unwrap_or_default();
                let after = ended.treasuries[&capital];
                prop_assert_eq!(after.gold - before.gold, forecast.gold_income);
                prop_assert_eq!(after.wheat - before.wheat, forecast.wheat_income);
            }
        }

        #[test]
        fn commands_that_keep_every_owner_keep_the_model_and_the_rivals_terms(
            state in arb_state()
        ) {
            let board = torus(SIDE);
            let me = state.current;
            let model = Model::new(&state, &board, me);
            for cmd in legal_commands(&state, &board) {
                if reshapes(&state, cmd) || cmd == Command::EndTurn {
                    continue;
                }
                let mut next = state.clone();
                apply(&mut next, &board, cmd).unwrap();
                let owners = |s: &GameState| s.tiles.iter().map(|t| t.owner).collect::<Vec<_>>();
                prop_assert_eq!(owners(&next), owners(&state), "{:?}", cmd);
                prop_assert_eq!(&Model::new(&next, &board, me), &model, "{:?}", cmd);
                prop_assert_eq!(rivals(&next, me), rivals(&state, me), "{:?}", cmd);
            }
        }
    }

    #[test]
    fn border_steps_walk_the_territory_from_tiles_next_to_foreign_land() {
        // Red owns 0–5 of a row of 8; 6 is free land, 7 sea. Tile 5 borders 6.
        let board = line(8);
        let mut state = land(8, false);
        own(&mut state, Faction::Red, 0..=5);
        state.tile_mut(TileId(7)).terrain = cl_model::Terrain::Sea;
        let steps = border_steps(&state, &board, Faction::Red);
        let expected: Vec<Option<u32>> = vec![
            Some(5),
            Some(4),
            Some(3),
            Some(2),
            Some(1),
            Some(0),
            None,
            None,
        ];
        assert_eq!(steps, expected);
        // A territory bordered only by sea has no border: nothing is idle there.
        own(&mut state, Faction::Red, [6]);
        assert!(
            border_steps(&state, &board, Faction::Red)
                .iter()
                .all(Option::is_none)
        );
    }

    #[test]
    fn forecast_feeds_whole_towns_after_upkeep_and_reports_the_shortfall() {
        // Red: capital 0, town 1, field 2, empty 3, a warrior on 3; wheat income 1 + 2 + 1 = 4,
        // upkeep 2. With 4 wheat in stock, 6 wheat are left: the town eats 3 and yields 2 gold.
        let board = line(4);
        let mut state = land(4, false);
        own(&mut state, Faction::Red, 0..=3);
        capital(&mut state, 0, 3, 4);
        state.tile_mut(TileId(1)).cover = Cover::Town;
        state.tile_mut(TileId(2)).cover = Cover::Field;
        put(&mut state, 3, UnitKind::Warrior, Faction::Red);
        let model = Model::new(&state, &board, Faction::Red);
        let forecast = Forecast::new(&state, &model.territories[0], TileId(0));
        assert_eq!(
            forecast,
            Forecast {
                gold: 3,
                wheat: 4,
                gold_income: CAPITAL_GOLD + TOWN_GOLD,
                wheat_income: 4 - WARRIOR_UPKEEP_WHEAT - TOWN_WHEAT,
                deficit: 0,
            }
        );
        // A knight instead eats a gold too; with no gold and no wheat the turn end lacks both.
        put(&mut state, 3, UnitKind::Knight, Faction::Red);
        state.treasuries.insert(
            TileId(0),
            cl_rules::Treasury {
                gold: -2,
                wheat: -3,
            },
        );
        let forecast = Forecast::new(&state, &model.territories[0], TileId(0));
        assert_eq!(forecast.gold_income, CAPITAL_GOLD - KNIGHT_UPKEEP_GOLD);
        assert_eq!(forecast.wheat_income, 4 - KNIGHT_UPKEEP_WHEAT);
        // Gold: -2 + 0 = -2; wheat: -3 + 2 = -1.
        assert_eq!(forecast.deficit, 3, "two gold and one wheat short");
    }
}
