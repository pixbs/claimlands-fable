//! `apply`: validate, then mutate. Every command is checked in full before the state is touched,
//! so a refused command leaves the state exactly as it was. The checks of the purchases (build,
//! recruit, upgrade) live in [`purchase`], which [`crate::legal_commands`] calls too, so the
//! enumeration of legal commands and `apply` cannot disagree.

use cl_model::{Board, Cover, Faction, TileId, UnitKind};

use crate::command::{Command, Event, RuleError};
use crate::constants::{
    CAPITAL_GOLD, CAPITAL_WHEAT, EMPTY_WHEAT, FIELD_BASE_COST, FIELD_WHEAT,
    KNIGHT_UPGRADE_BASE_COST, KNIGHT_UPGRADE_STEP, PAWN_BASE_COST, TOWN_BASE_COST,
    WARRIOR_UPGRADE_BASE_COST,
};
use crate::feeding::feed_towns;
use crate::forest::grow_forests;
use crate::movement::move_unit;
use crate::state::{GameState, Treasury, Unit, flood, territories};
use crate::upkeep::pay_upkeep;
use crate::victory::check_victory;

/// Applies `cmd` for the current faction. On `Err` the state is unchanged.
pub fn apply(
    state: &mut GameState,
    board: &dyn Board,
    cmd: Command,
) -> Result<Vec<Event>, RuleError> {
    if state.winner.is_some() {
        return Err(RuleError::GameOver);
    }
    match cmd {
        Command::EndTurn => Ok(end_turn(state, board)),
        Command::MoveUnit { from, to } => move_unit(state, board, from, to),
        Command::BuildField { at } => checked_buy(state, board, at, Request::Field),
        Command::BuildTown { at } => checked_buy(state, board, at, Request::Town),
        Command::RecruitPawn { at } => checked_buy(state, board, at, Request::Pawn),
        Command::Upgrade { at } => checked_buy(state, board, at, Request::Upgrade),
    }
}

/// R-BLD-01, R-BLD-02, R-UNIT-01, R-UNIT-08, R-UNIT-09: [`purchase`], then [`buy`].
fn checked_buy(
    state: &mut GameState,
    board: &dyn Board,
    at: TileId,
    request: Request,
) -> Result<Vec<Event>, RuleError> {
    let order = purchase(
        state,
        || TerritorySummary::of(state, board, at),
        at,
        request,
    )?;
    Ok(buy(state, order))
}

pub(crate) fn check_tile(state: &GameState, id: TileId) -> Result<(), RuleError> {
    if id.index() >= state.tiles.len() {
        return Err(RuleError::NoSuchTile(id));
    }
    if !state.tile(id).terrain.is_land() {
        return Err(RuleError::NotLand(id));
    }
    Ok(())
}

/// What the purchase rules read about one territory, counted once per command (or once per
/// enumeration) instead of once per tile.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct TerritorySummary {
    /// The capital that pays, if the territory has one: its lowest-id capital, as
    /// [`crate::territories`] reports it.
    pub(crate) capital: Option<TileId>,
    /// Towns in the territory (R-BLD-01).
    towns: i64,
    /// Fields in the territory (R-BLD-02).
    fields: i64,
    /// Units standing in the territory, any kind (R-UNIT-01).
    units: i64,
    /// Warriors and knights (R-UNIT-08).
    veterans: i64,
    /// Knights (R-UNIT-09).
    knights: i64,
}

impl TerritorySummary {
    /// Counts the territory holding `start`, an owned tile not yet marked in `seen`, marking
    /// its tiles in `seen` and handing each to `visit`. Neither collects nor sorts the tiles: a
    /// purchase reads only these counts.
    fn flood(
        state: &GameState,
        board: &dyn Board,
        start: TileId,
        seen: &mut [bool],
        mut visit: impl FnMut(TileId),
    ) -> Self {
        let mut summary = Self {
            capital: None,
            towns: 0,
            fields: 0,
            units: 0,
            veterans: 0,
            knights: 0,
        };
        flood(state, board, start, seen, |id| {
            visit(id);
            let tile = state.tile(id);
            match tile.cover {
                Cover::Town => summary.towns += 1,
                Cover::Field => summary.fields += 1,
                Cover::Capital if summary.capital.is_none_or(|c| id < c) => {
                    summary.capital = Some(id);
                }
                Cover::Capital | Cover::None | Cover::Forest => {}
            }
            if let Some(unit) = tile.unit {
                summary.units += 1;
                if unit.kind != UnitKind::Pawn {
                    summary.veterans += 1;
                }
                if unit.kind == UnitKind::Knight {
                    summary.knights += 1;
                }
            }
        });
        summary
    }

    /// The summary of `territory`, counted from its tile list: what the index summarised before
    /// #149, kept for the oracle of `crate::reference`.
    #[cfg(test)]
    pub(crate) fn of_territory(state: &GameState, territory: &crate::Territory) -> Self {
        let count = |n: usize| i64::try_from(n).expect("tile counts fit in i64");
        Self {
            capital: territory.capital,
            towns: count(territory.count_cover(state, Cover::Town)),
            fields: count(territory.count_cover(state, Cover::Field)),
            units: count(territory.count_units(state, |_| true)),
            veterans: count(territory.count_units(state, |k| k != UnitKind::Pawn)),
            knights: count(territory.count_units(state, |k| k == UnitKind::Knight)),
        }
    }

    /// The territory holding `at`, summarised; `None` for unowned tiles and ids beyond the
    /// board. Floods that territory only, so one purchase costs its own territory, not the
    /// board.
    pub(crate) fn of(state: &GameState, board: &dyn Board, at: TileId) -> Option<Self> {
        state.tiles.get(at.index())?.owner?;
        let mut seen = vec![false; state.tiles.len()];
        Some(Self::flood(state, board, at, &mut seen, |_| {}))
    }
}

/// Marks a tile outside every territory of a [`TerritoryIndex`].
const NO_TERRITORY: u32 = u32::MAX;

/// The territories of one faction, summarised, and which one each of its tiles belongs to.
/// Built in one pass over that faction's tiles, so asking about every tile of the board stays
/// linear and the other factions' land costs nothing.
#[derive(Debug, Clone)]
pub(crate) struct TerritoryIndex {
    /// Per tile id: the position of its territory in `summaries`, or [`NO_TERRITORY`].
    of: Vec<u32>,
    summaries: Vec<TerritorySummary>,
}

impl TerritoryIndex {
    /// Every territory of `owner`.
    pub(crate) fn new(state: &GameState, board: &dyn Board, owner: Faction) -> Self {
        let n = state.tiles.len();
        let mut seen = vec![false; n];
        let mut of = vec![NO_TERRITORY; n];
        let mut summaries = Vec::new();
        for start in state.ids() {
            if seen[start.index()] || state.tile(start).owner != Some(owner) {
                continue;
            }
            let i = u32::try_from(summaries.len()).expect("territories fit a u32");
            summaries.push(TerritorySummary::flood(
                state,
                board,
                start,
                &mut seen,
                |id| of[id.index()] = i,
            ));
        }
        Self { of, summaries }
    }

    /// The territory of a tile of the index's faction; `None` for other tiles and ids beyond
    /// the board.
    pub(crate) fn get(&self, id: TileId) -> Option<TerritorySummary> {
        let &i = self.of.get(id.index())?;
        (i != NO_TERRITORY).then(|| self.summaries[i as usize])
    }
}

/// The commands that spend a territory's gold on one tile.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Request {
    /// `Command::Upgrade` (R-UNIT-08, R-UNIT-09).
    Upgrade,
    /// `Command::RecruitPawn` (R-UNIT-01).
    Pawn,
    /// `Command::BuildField` (R-BLD-02).
    Field,
    /// `Command::BuildTown` (R-BLD-01).
    Town,
}

impl Request {
    /// Every request, in the order [`crate::legal_commands`] lists them on a tile.
    pub(crate) const ALL: [Request; 4] = [
        Request::Upgrade,
        Request::Pawn,
        Request::Field,
        Request::Town,
    ];

    /// The request a purchase command makes, and its tile; `None` for moves and `EndTurn`.
    pub(crate) fn of(command: Command) -> Option<(Request, TileId)> {
        match command {
            Command::Upgrade { at } => Some((Request::Upgrade, at)),
            Command::RecruitPawn { at } => Some((Request::Pawn, at)),
            Command::BuildField { at } => Some((Request::Field, at)),
            Command::BuildTown { at } => Some((Request::Town, at)),
            Command::MoveUnit { .. } | Command::EndTurn => None,
        }
    }

    /// The command that makes this request on `at`.
    pub(crate) fn command(self, at: TileId) -> Command {
        match self {
            Request::Upgrade => Command::Upgrade { at },
            Request::Pawn => Command::RecruitPawn { at },
            Request::Field => Command::BuildField { at },
            Request::Town => Command::BuildTown { at },
        }
    }
}

/// What an accepted purchase produces.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Goods {
    /// A town or field (R-BLD-01, R-BLD-02).
    Cover(Cover),
    /// A pawn (R-UNIT-01).
    Pawn,
    /// The new rank of the unit on the tile (R-UNIT-08, R-UNIT-09).
    Rank(UnitKind),
}

/// A purchase that passed every check: what to make where, and who pays how much.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Purchase {
    at: TileId,
    goods: Goods,
    /// Capital of the paying territory.
    pub(crate) capital: TileId,
    /// Gold taken from the capital's treasury.
    pub(crate) cost: i64,
}

/// Checks a purchase on `at` for the current faction without touching the state; `apply`
/// carries out exactly the purchases this accepts. `territory` summarises the territory of `at`
/// in `state` (`None` if the tile has none); it is asked only once `at` is known to be a land
/// tile of the current faction. The match being over is `apply`'s check, not this one's.
pub(crate) fn purchase(
    state: &GameState,
    territory: impl FnOnce() -> Option<TerritorySummary>,
    at: TileId,
    request: Request,
) -> Result<Purchase, RuleError> {
    check_tile(state, at)?;
    if state.tile(at).owner != Some(state.current) {
        return Err(RuleError::NotOwned(at));
    }
    let territory = territory().ok_or(RuleError::NotOwned(at))?;
    let capital = territory.capital.ok_or(RuleError::NoCapital(at))?;
    let (goods, cost) = match request {
        // R-BLD-01 / R-BLD-02: on an owned empty tile; each building of the kind already in the
        // territory adds one gold.
        Request::Town | Request::Field => {
            if state.tile(at).cover != Cover::None {
                return Err(RuleError::NotEmpty(at));
            }
            if request == Request::Town {
                (Goods::Cover(Cover::Town), TOWN_BASE_COST + territory.towns)
            } else {
                (
                    Goods::Cover(Cover::Field),
                    FIELD_BASE_COST + territory.fields,
                )
            }
        }
        // R-UNIT-01: on an owned free land tile; each unit already in the territory adds one.
        Request::Pawn => {
            if state.tile(at).unit.is_some() {
                return Err(RuleError::Occupied(at));
            }
            (Goods::Pawn, PAWN_BASE_COST + territory.units)
        }
        // R-UNIT-08 / R-UNIT-09: one rank up; needs the unit's action.
        Request::Upgrade => {
            let unit = state
                .tile(at)
                .unit
                .filter(|u| u.owner == state.current)
                .ok_or(RuleError::NoUnit(at))?;
            if unit.acted {
                return Err(RuleError::AlreadyActed(at));
            }
            match unit.kind {
                UnitKind::Pawn => (
                    Goods::Rank(UnitKind::Warrior),
                    WARRIOR_UPGRADE_BASE_COST + territory.veterans,
                ),
                UnitKind::Warrior => (
                    Goods::Rank(UnitKind::Knight),
                    KNIGHT_UPGRADE_BASE_COST + KNIGHT_UPGRADE_STEP * territory.knights,
                ),
                UnitKind::Knight => return Err(RuleError::MaxRank(at)),
            }
        }
    };
    let available = state.treasuries.get(&capital).map_or(0, |t| t.gold);
    if available < cost {
        return Err(RuleError::CannotAfford {
            needed: cost,
            available,
        });
    }
    Ok(Purchase {
        at,
        goods,
        capital,
        cost,
    })
}

/// Carries out a purchase that [`purchase`] accepted on this state: pays, then builds, recruits
/// or upgrades. An upgraded unit has used its action.
pub(crate) fn buy(state: &mut GameState, order: Purchase) -> Vec<Event> {
    let Purchase {
        at,
        goods,
        capital,
        cost,
    } = order;
    state.treasuries.entry(capital).or_default().gold -= cost;
    let paid = Event::TreasuryChanged {
        capital,
        gold: -cost,
        wheat: 0,
    };
    let made = match goods {
        Goods::Cover(cover) => {
            state.tile_mut(at).cover = cover;
            Event::CoverChanged {
                tile: at,
                from: Cover::None,
                to: cover,
            }
        }
        Goods::Pawn => {
            let unit = Unit {
                kind: UnitKind::Pawn,
                owner: state.current,
                born: state.turn,
                acted: false,
            };
            state.tile_mut(at).unit = Some(unit);
            Event::UnitCreated {
                tile: at,
                kind: UnitKind::Pawn,
            }
        }
        Goods::Rank(next) => {
            let unit = state
                .tile_mut(at)
                .unit
                .as_mut()
                .expect("purchase checked the unit");
            unit.kind = next;
            unit.acted = true;
            Event::UnitUpgraded {
                tile: at,
                kind: next,
            }
        }
    };
    vec![paid, made]
}

/// R-TURN-02: for each territory of the faction that ends its turn, income (R-ECO-01..03), then
/// unit upkeep and starvation (R-UNIT-02/03), then town feeding (R-ECO-04) from the wheat the
/// units left, because wheat feeds units before towns (R-ECO-05). The `EndTurn` that completes a
/// full round then grows forests (R-FOR-03). Then the victory check (R-VIC-01/02), which sees the
/// board as the turn leaves it, forests included. A full round increments `turn`. Finally the next
/// living faction moves, unless the check named a winner: then the match ends on the winner's
/// `Victory` event, without `TurnStarted`, and `current` stays the faction that ended the turn. A
/// territory without a capital has no treasury and skips the economy until R-CAP-02 guarantees
/// one.
fn end_turn(state: &mut GameState, board: &dyn Board) -> Vec<Event> {
    let mut events = Vec::new();
    let ending = state.current;
    for territory in territories(state, board)
        .into_iter()
        .filter(|t| t.owner == ending)
    {
        let Some(capital) = territory.capital else {
            continue;
        };
        let mut income = Treasury::default();
        for &id in &territory.tiles {
            match state.tile(id).cover {
                Cover::None => income.wheat += EMPTY_WHEAT,
                Cover::Capital => {
                    income.wheat += CAPITAL_WHEAT;
                    income.gold += CAPITAL_GOLD;
                }
                Cover::Field => income.wheat += FIELD_WHEAT,
                Cover::Forest | Cover::Town => {}
            }
        }
        let treasury = state.treasuries.entry(capital).or_default();
        treasury.gold += income.gold;
        treasury.wheat += income.wheat;
        *state.stats.all_time_gold.entry(ending).or_default() += income.gold;
        events.push(Event::TreasuryChanged {
            capital,
            gold: income.gold,
            wheat: income.wheat,
        });
        events.extend(pay_upkeep(state, &territory, capital));
        events.extend(feed_towns(state, &territory, capital));
    }

    let living = state.living_factions();
    let order = if living.is_empty() {
        state.settings.factions.clone()
    } else {
        living
    };
    let pos = order.iter().position(|f| *f == ending).unwrap_or(0);
    let next = order[(pos + 1) % order.len()];
    let completes_round = (pos + 1) % order.len() == 0;
    if completes_round {
        events.extend(grow_forests(state, board));
    }
    let victory = check_victory(state, ending);
    if completes_round {
        state.turn += 1;
        state.stats.turns = state.turn;
    }
    if let Some(victory) = victory {
        events.push(victory);
        return events;
    }
    state.current = next;
    for tile in &mut state.tiles {
        if let Some(u) = tile.unit.as_mut()
            && u.owner == next
        {
            u.acted = false;
        }
    }
    events.push(Event::TurnStarted {
        faction: next,
        turn: state.turn,
    });
    events
}
