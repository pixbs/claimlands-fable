//! R-UNIT-02 / R-UNIT-03: unit upkeep and starvation. Runs during `EndTurn` for each territory
//! of the ending faction, after its income and before town feeding (R-ECO-04), because wheat
//! feeds units before towns (R-ECO-05).

use cl_model::{TileId, UnitKind};

use crate::command::{DeathCause, Event};
use crate::constants::{
    KNIGHT_UPKEEP_GOLD, KNIGHT_UPKEEP_WHEAT, PAWN_UPKEEP_WHEAT, WARRIOR_UPKEEP_WHEAT,
};
use crate::state::{GameState, Territory, Treasury};

/// R-UNIT-02: what one unit costs its territory per turn.
fn upkeep(kind: UnitKind) -> Treasury {
    match kind {
        UnitKind::Pawn => Treasury {
            gold: 0,
            wheat: PAWN_UPKEEP_WHEAT,
        },
        UnitKind::Warrior => Treasury {
            gold: 0,
            wheat: WARRIOR_UPKEEP_WHEAT,
        },
        UnitKind::Knight => Treasury {
            gold: KNIGHT_UPKEEP_GOLD,
            wheat: KNIGHT_UPKEEP_WHEAT,
        },
    }
}

/// R-UNIT-03: the order in which a starving territory loses its units, lowest first.
fn starvation_rank(kind: UnitKind) -> u8 {
    match kind {
        UnitKind::Knight => 0,
        UnitKind::Warrior => 1,
        UnitKind::Pawn => 2,
    }
}

/// R-UNIT-02 / R-UNIT-03: the territory pays its units' upkeep from its treasury. While the
/// treasury cannot cover the whole bill, units starve in R-UNIT-03 order — knights, then
/// warriors, then pawns; oldest (`born`) first within a kind, lower tile id first among units
/// born on the same turn — and each death is counted in `Stats::lost`. Emits one `UnitDied` per
/// starved unit, then one `TreasuryChanged` for the bill actually paid (none when nothing is due).
pub(crate) fn pay_upkeep(
    state: &mut GameState,
    territory: &Territory,
    capital: TileId,
) -> Vec<Event> {
    let mut events = Vec::new();
    let owner = territory.owner;
    let mut army: Vec<(TileId, UnitKind, u32)> = territory
        .tiles
        .iter()
        .filter_map(|&id| {
            state
                .tile(id)
                .unit
                .filter(|u| u.owner == owner)
                .map(|u| (id, u.kind, u.born))
        })
        .collect();
    army.sort_unstable_by_key(|&(id, kind, born)| (starvation_rank(kind), born, id));

    let available = state.treasuries.get(&capital).copied().unwrap_or_default();
    let mut due = Treasury::default();
    for &(_, kind, _) in &army {
        let cost = upkeep(kind);
        due.gold += cost.gold;
        due.wheat += cost.wheat;
    }
    let mut starved = 0;
    for &(id, kind, _) in &army {
        if due.gold <= available.gold && due.wheat <= available.wheat {
            break;
        }
        state.tile_mut(id).unit = None;
        let cost = upkeep(kind);
        due.gold -= cost.gold;
        due.wheat -= cost.wheat;
        starved += 1;
        events.push(Event::UnitDied {
            tile: id,
            kind,
            cause: DeathCause::Starved,
        });
    }
    if starved > 0 {
        *state.stats.lost.entry(owner).or_default() += starved;
    }
    if due != Treasury::default() {
        let treasury = state.treasuries.entry(capital).or_default();
        treasury.gold -= due.gold;
        treasury.wheat -= due.wheat;
        events.push(Event::TreasuryChanged {
            capital,
            gold: -due.gold,
            wheat: -due.wheat,
        });
    }
    events
}
