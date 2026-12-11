//! Who may enter what, and what a unit takes on the way in: R-UNIT-05, R-UNIT-06, R-UNIT-07,
//! R-STAT-01 (killed and lost).
//!
//! The matrix answers for a destination alone, range aside: [`entry`] says whether a unit may end
//! its move there and which enemy unit, if any, it takes; [`take`] removes that unit and books
//! the kill. Movement (`crate::movement`) owns range and claiming; what entering an enemy capital
//! does is R-CAP-01's.

use cl_model::{Cover, Faction, TileId, UnitKind};

use crate::command::{DeathCause, Event, RuleError};
use crate::state::{GameState, Unit};

/// R-UNIT-06 and R-UNIT-07: whether a unit of kind `attacker` may take an enemy unit of kind
/// `defender`. A pawn takes nothing, a warrior takes pawns, a knight takes any unit.
pub(crate) const fn takes_unit(attacker: UnitKind, defender: UnitKind) -> bool {
    match attacker {
        UnitKind::Pawn => false,
        UnitKind::Warrior => matches!(defender, UnitKind::Pawn),
        UnitKind::Knight => true,
    }
}

/// R-UNIT-05 and R-UNIT-06: whether a unit of kind `kind` may enter a town or capital outside its
/// own territory. A pawn may not; a warrior may, and a knight may whatever a warrior may.
pub(crate) const fn enters_buildings(kind: UnitKind) -> bool {
    !matches!(kind, UnitKind::Pawn)
}

/// Whether `unit` may end its move on `to`, range aside, and the enemy unit it takes there.
///
/// - Sea is never entered.
/// - A tile with a unit of the mover's own faction is never entered (R-UNIT-04, R-UNIT-06).
/// - A tile with an enemy unit is entered only when the mover takes it ([`takes_unit`]).
/// - A town or capital outside the mover's territory is entered only by warriors and knights
///   ([`enters_buildings`]); inside it, any unit may stand on any land tile (R-UNIT-05).
///
/// Both checks apply to one tile: a warrior may take a pawn that stands on an enemy town.
pub(crate) fn entry(
    state: &GameState,
    unit: Unit,
    from: TileId,
    to: TileId,
) -> Result<Option<Unit>, RuleError> {
    let tile = state.tile(to);
    if !tile.terrain.is_land() {
        return Err(RuleError::NotLand(to));
    }
    let victim = match tile.unit {
        Some(other) if other.owner == unit.owner => return Err(RuleError::Occupied(to)),
        Some(other) if !takes_unit(unit.kind, other.kind) => {
            return Err(RuleError::Forbidden { from, to });
        }
        other => other,
    };
    let foreign_building = tile.owner != Some(unit.owner) && tile.cover.is_building();
    if foreign_building && !enters_buildings(unit.kind) {
        return Err(RuleError::Forbidden { from, to });
    }
    Ok(victim)
}

/// Removes `victim` from `at`, taken by a unit of `taker`: counts the kill for `taker` and the
/// loss for the victim's faction (R-STAT-01) and reports `UnitDied { cause: Captured }`.
pub(crate) fn take(state: &mut GameState, taker: Faction, at: TileId, victim: Unit) -> Event {
    debug_assert_eq!(
        state.tile(at).unit,
        Some(victim),
        "the victim stands on {at}"
    );
    debug_assert_ne!(taker, victim.owner, "a faction never takes its own unit");
    state.tile_mut(at).unit = None;
    *state.stats.killed.entry(taker).or_default() += 1;
    *state.stats.lost.entry(victim.owner).or_default() += 1;
    Event::UnitDied {
        tile: at,
        kind: victim.kind,
        cause: DeathCause::Captured,
    }
}

/// Whether entering `to` captures an enemy capital, which R-CAP-01 resolves.
pub(crate) fn enters_enemy_capital(state: &GameState, unit: Unit, to: TileId) -> bool {
    let tile = state.tile(to);
    tile.cover == Cover::Capital && tile.owner != Some(unit.owner)
}

#[cfg(test)]
#[allow(clippy::pedantic)]
mod tests {
    use super::*;

    const KINDS: [UnitKind; 3] = [UnitKind::Pawn, UnitKind::Warrior, UnitKind::Knight];

    #[test]
    fn r_unit_06_07_take_matrix() {
        let table: Vec<(UnitKind, UnitKind, bool)> = KINDS
            .iter()
            .flat_map(|&a| KINDS.iter().map(move |&d| (a, d, takes_unit(a, d))))
            .collect();
        assert_eq!(
            table,
            vec![
                (UnitKind::Pawn, UnitKind::Pawn, false),
                (UnitKind::Pawn, UnitKind::Warrior, false),
                (UnitKind::Pawn, UnitKind::Knight, false),
                (UnitKind::Warrior, UnitKind::Pawn, true),
                (UnitKind::Warrior, UnitKind::Warrior, false),
                (UnitKind::Warrior, UnitKind::Knight, false),
                (UnitKind::Knight, UnitKind::Pawn, true),
                (UnitKind::Knight, UnitKind::Warrior, true),
                (UnitKind::Knight, UnitKind::Knight, true),
            ]
        );
    }

    #[test]
    fn r_unit_06_07_only_warriors_and_knights_enter_foreign_buildings() {
        assert!(!enters_buildings(UnitKind::Pawn));
        assert!(enters_buildings(UnitKind::Warrior));
        assert!(enters_buildings(UnitKind::Knight));
    }

    #[test]
    fn r_unit_07_a_knight_may_do_whatever_a_warrior_may() {
        for d in KINDS {
            assert!(!takes_unit(UnitKind::Warrior, d) || takes_unit(UnitKind::Knight, d));
            assert!(!takes_unit(UnitKind::Pawn, d) || takes_unit(UnitKind::Warrior, d));
        }
    }
}
