//! The rule events of one batch — a command of the human's or a whole computer turn — as the
//! [`Fact`]s the HUD's notices are grouped from (R-UI-03, `cl_ui::group`).
//!
//! An event names tiles, not factions. [`Before`] keeps, per tile, the owner, the cover and the
//! faction of the unit standing there as they were before the batch; [`facts`] walks the events in
//! the order the rules emitted them and keeps that picture up to date, so each event is read
//! against the board as it stood when the event happened. A unit taken in combat is reported
//! before its taker moves in (R-UNIT-06), and a capital changes hands before its cover goes
//! (R-CAP-01), so the victim and the capital are still there to be read.

use cl_model::{Cover, Faction, TileId};
use cl_rules::{DeathCause, Event, GameState};
use cl_ui::Fact;

/// What one tile held, as far as the notices care.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Spot {
    owner: Option<Faction>,
    cover: Cover,
    unit: Option<Faction>,
}

/// The board before a batch: each tile's owner, cover and unit, the faction about to play and the
/// factions that still own a capital.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Before {
    spots: Vec<Spot>,
    mover: Faction,
    living: Vec<Faction>,
}

impl Before {
    /// `state` as the batch about to be played finds it.
    pub fn of(state: &GameState) -> Self {
        Self {
            spots: state
                .tiles
                .iter()
                .map(|t| Spot {
                    owner: t.owner,
                    cover: t.cover,
                    unit: t.unit.map(|u| u.owner),
                })
                .collect(),
            mover: state.current,
            living: state.living_factions(),
        }
    }

    /// The faction that plays the batch.
    pub fn mover(&self) -> Faction {
        self.mover
    }
}

/// The facts of `events`, which the batch played from `before` reported, in their order; then a
/// [`Fact::Eliminated`] for each faction that owned a capital before and is not among `living`,
/// the factions that own one after it. Events about a tile beyond the board are skipped.
pub fn facts(before: &Before, events: &[Event], living: &[Faction]) -> Vec<Fact> {
    let mut spots = before.spots.clone();
    let mut facts = Vec::new();
    for event in events {
        match *event {
            Event::OwnerChanged { tile, from, to } => {
                let Some(spot) = spots.get_mut(tile.index()) else {
                    continue;
                };
                if spot.cover == Cover::Capital
                    && let (Some(from), Some(by)) = (from, to)
                    && from != by
                {
                    facts.push(Fact::CapitalTaken { tile, by, from });
                }
                spot.owner = to;
                facts.push(Fact::Claimed { tile, from, to });
            }
            Event::CoverChanged { tile, to, .. } => {
                if let Some(spot) = spots.get_mut(tile.index()) {
                    spot.cover = to;
                }
            }
            Event::UnitCreated { tile, .. } => {
                if let Some(spot) = spots.get_mut(tile.index()) {
                    spot.unit = Some(before.mover);
                    facts.push(Fact::UnitRecruited {
                        tile,
                        faction: before.mover,
                    });
                }
            }
            Event::UnitMoved { from, to } => {
                let unit = spots.get_mut(from.index()).and_then(|s| s.unit.take());
                if let Some(spot) = spots.get_mut(to.index()) {
                    spot.unit = unit;
                }
            }
            Event::UnitDied { tile, cause, .. } => {
                if let Some(faction) = spots.get_mut(tile.index()).and_then(|s| s.unit.take()) {
                    facts.push(Fact::UnitLost {
                        tile,
                        faction,
                        starved: cause == DeathCause::Starved,
                    });
                }
            }
            Event::TownUnfed { tile } => {
                if let Some(faction) = owner(&spots, tile) {
                    facts.push(Fact::TownUnfed { tile, faction });
                }
            }
            Event::CapitalMoved { from, to } => {
                if let Some(faction) = owner(&spots, to) {
                    facts.push(Fact::CapitalMoved {
                        tile: to,
                        faction,
                        moved: from.is_some(),
                    });
                }
            }
            Event::Victory { faction } => facts.push(Fact::Victory { faction }),
            Event::TurnStarted { .. }
            | Event::TreasuryChanged { .. }
            | Event::UnitUpgraded { .. } => {}
        }
    }
    facts.extend(
        before
            .living
            .iter()
            .filter(|f| !living.contains(f))
            .map(|&faction| Fact::Eliminated { faction }),
    );
    facts
}

/// The owner of `tile` in `spots`, if the tile is on the board and owned.
fn owner(spots: &[Spot], tile: TileId) -> Option<Faction> {
    spots.get(tile.index()).and_then(|s| s.owner)
}

#[cfg(test)]
#[allow(clippy::pedantic)]
mod tests {
    use cl_model::UnitKind;
    use cl_rules::Unit;

    use super::*;

    /// Seven land tiles: Red owns 0–2 with its capital on 0 and a pawn on 2; Yellow owns 3–5 with
    /// its capital on 3, a town on 4 and a warrior on 5; tile 6 is nobody's. Red is up.
    fn state() -> GameState {
        let level = cl_level::Level::parse(
            "CL1;n=2;seed=0;players=2;human=R;ai=Y:h0,i0;tiles=0-6L,0-6N,0CR,1-2ER,3CY,4TY,5EY",
        )
        .unwrap();
        let mut state = cl_session::Session::start(level).unwrap().state().clone();
        state.tile_mut(TileId(2)).unit = Some(Unit {
            kind: UnitKind::Pawn,
            owner: Faction::Red,
            born: 0,
            acted: false,
        });
        state.tile_mut(TileId(5)).unit = Some(Unit {
            kind: UnitKind::Warrior,
            owner: Faction::Yellow,
            born: 0,
            acted: false,
        });
        state
    }

    fn both() -> Vec<Faction> {
        vec![Faction::Red, Faction::Yellow]
    }

    #[test]
    fn r_ui_03_a_capture_names_the_capitals_owner_before_the_cover_goes() {
        let before = Before::of(&state());
        let events = [
            Event::UnitMoved {
                from: TileId(2),
                to: TileId(3),
            },
            Event::OwnerChanged {
                tile: TileId(3),
                from: Some(Faction::Yellow),
                to: Some(Faction::Red),
            },
            Event::CoverChanged {
                tile: TileId(3),
                from: Cover::Capital,
                to: Cover::None,
            },
            Event::CapitalMoved {
                from: Some(TileId(3)),
                to: TileId(4),
            },
            Event::CoverChanged {
                tile: TileId(4),
                from: Cover::Town,
                to: Cover::Capital,
            },
        ];
        assert_eq!(
            facts(&before, &events, &both()),
            vec![
                Fact::CapitalTaken {
                    tile: TileId(3),
                    by: Faction::Red,
                    from: Faction::Yellow,
                },
                Fact::Claimed {
                    tile: TileId(3),
                    from: Some(Faction::Yellow),
                    to: Some(Faction::Red),
                },
                Fact::CapitalMoved {
                    tile: TileId(4),
                    faction: Faction::Yellow,
                    moved: true,
                },
            ]
        );
    }

    #[test]
    fn r_ui_03_a_merge_that_empties_a_capital_is_no_capture() {
        let before = Before::of(&state());
        // Red's own capital emptied by a merge (R-CAP-04): the tile never changes hands.
        let events = [Event::CoverChanged {
            tile: TileId(0),
            from: Cover::Capital,
            to: Cover::None,
        }];
        assert_eq!(facts(&before, &events, &both()), vec![]);
        // A claim of a tile that is no longer a capital is a plain claim.
        let events = [
            Event::CoverChanged {
                tile: TileId(3),
                from: Cover::Capital,
                to: Cover::None,
            },
            Event::OwnerChanged {
                tile: TileId(3),
                from: Some(Faction::Yellow),
                to: Some(Faction::Red),
            },
        ];
        assert_eq!(
            facts(&before, &events, &both()),
            vec![Fact::Claimed {
                tile: TileId(3),
                from: Some(Faction::Yellow),
                to: Some(Faction::Red),
            }]
        );
    }

    #[test]
    fn r_ui_03_a_taken_unit_is_its_owners_loss_and_a_recruit_the_movers() {
        let before = Before::of(&state());
        let events = [
            Event::UnitDied {
                tile: TileId(5),
                kind: UnitKind::Warrior,
                cause: DeathCause::Captured,
            },
            Event::UnitMoved {
                from: TileId(2),
                to: TileId(5),
            },
            Event::UnitCreated {
                tile: TileId(1),
                kind: UnitKind::Pawn,
            },
            // The recruit starves at the end of the turn: still Red's, wherever it went.
            Event::UnitMoved {
                from: TileId(1),
                to: TileId(6),
            },
            Event::UnitDied {
                tile: TileId(6),
                kind: UnitKind::Pawn,
                cause: DeathCause::Starved,
            },
        ];
        assert_eq!(
            facts(&before, &events, &both()),
            vec![
                Fact::UnitLost {
                    tile: TileId(5),
                    faction: Faction::Yellow,
                    starved: false,
                },
                Fact::UnitRecruited {
                    tile: TileId(1),
                    faction: Faction::Red,
                },
                Fact::UnitLost {
                    tile: TileId(6),
                    faction: Faction::Red,
                    starved: true,
                },
            ]
        );
    }

    #[test]
    fn r_ui_03_hunger_splits_and_the_end_of_a_faction_are_read_off_the_board() {
        let before = Before::of(&state());
        assert_eq!(before.mover(), Faction::Red);
        let events = [
            Event::TownUnfed { tile: TileId(4) },
            Event::CapitalMoved {
                from: None,
                to: TileId(5),
            },
            Event::Victory {
                faction: Faction::Red,
            },
            // Nothing on an unowned tile, nothing beyond the board.
            Event::TownUnfed { tile: TileId(6) },
            Event::TownUnfed { tile: TileId(99) },
            Event::UnitDied {
                tile: TileId(99),
                kind: UnitKind::Pawn,
                cause: DeathCause::Starved,
            },
            Event::CapitalMoved {
                from: None,
                to: TileId(99),
            },
        ];
        assert_eq!(
            facts(&before, &events, &[Faction::Red]),
            vec![
                Fact::TownUnfed {
                    tile: TileId(4),
                    faction: Faction::Yellow,
                },
                Fact::CapitalMoved {
                    tile: TileId(5),
                    faction: Faction::Yellow,
                    moved: false,
                },
                Fact::Victory {
                    faction: Faction::Red,
                },
                Fact::Eliminated {
                    faction: Faction::Yellow,
                },
            ]
        );
    }

    #[test]
    fn r_ui_03_bookkeeping_makes_no_fact() {
        let before = Before::of(&state());
        let events = [
            Event::TurnStarted {
                faction: Faction::Yellow,
                turn: 0,
            },
            Event::TreasuryChanged {
                capital: TileId(0),
                gold: 3,
                wheat: 2,
            },
            Event::UnitUpgraded {
                tile: TileId(2),
                kind: UnitKind::Warrior,
            },
            Event::CoverChanged {
                tile: TileId(1),
                from: Cover::None,
                to: Cover::Field,
            },
        ];
        assert_eq!(facts(&before, &events, &both()), vec![]);
    }
}
