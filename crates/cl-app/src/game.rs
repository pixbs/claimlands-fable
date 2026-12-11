//! A match as the human plays it: the [`Session`], what the human has selected, and the one entry
//! point every human command goes through.
//!
//! Nothing here touches the GPU or the window, so the whole of human turn input — selecting a
//! tile, a unit and its reachable tiles, moving, recruiting and building, undoing, ending the turn
//! and handing over to the computer opponents — runs headless in tests exactly as it runs in the
//! app. The app only adds what needs a screen: picking the tile under a tap, keeping the planet in
//! step with [`Game::session`], drawing the selection, and holding the human's input while the
//! camera still follows an opponent (R-TURN-04).
//!
//! The HUD reads [`Game::view`] and acts through [`Game::dispatch`]; it never calls the session
//! itself, so the guarantee below holds whatever the HUD offers.
//!
//! Only commands from [`legal_commands`] are ever applied for the human: a command outside the list
//! is refused before it reaches the rules.

use std::collections::BTreeSet;

use cl_level::Level;
use cl_model::{Faction, TileId};
use cl_rules::{Command, Event, RuleError, Treasury, legal_commands, territory_of};
use cl_session::{PlayerKind, Session, SessionError};

/// What the human has selected.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Selection {
    /// The tile last tapped, whose territory the readout shows.
    pub tile: Option<TileId>,
    /// The selected tile again when it holds a unit of the faction a human is moving: the unit the
    /// next tap on one of [`Selection::reach`] moves, and the one [`Action::Upgrade`] upgrades.
    pub unit: Option<TileId>,
    /// Where that unit can move now: the destinations of its legal `MoveUnit`s, empty once it has
    /// acted. The range preview draws these.
    pub reach: BTreeSet<TileId>,
}

/// A purchase on the selected tile, for a HUD button or a key that does not name the tile itself.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Action {
    /// `RecruitPawn` on the selected tile (R-UNIT-01).
    Recruit,
    /// `BuildField` on the selected tile (R-BLD-02).
    Field,
    /// `BuildTown` on the selected tile (R-BLD-01).
    Town,
    /// `Upgrade` of the selected unit (R-UNIT-08, R-UNIT-09).
    Upgrade,
}

impl Action {
    /// The command this action stands for on tile `at`.
    pub fn command(self, at: TileId) -> Command {
        match self {
            Action::Recruit => Command::RecruitPawn { at },
            Action::Field => Command::BuildField { at },
            Action::Town => Command::BuildTown { at },
            Action::Upgrade => Command::Upgrade { at },
        }
    }
}

/// Something the human asks of the match, from a tap, a key or the HUD.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Order {
    /// A command as the rules take it; `Command::EndTurn` is the same as [`Order::EndTurn`].
    Command(Command),
    /// A purchase on the selected tile.
    Act(Action),
    /// Take back the last command of this turn (R-TURN-03).
    Undo,
    /// Finish the human's turn (R-TURN-02); the computer opponents move next.
    EndTurn,
}

/// Why an order was not carried out. The match is unchanged when one is returned.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Refusal {
    /// A faction has won.
    Over,
    /// A computer opponent is to move.
    NotYourTurn,
    /// The camera is still following an opponent's moves; the human's turn starts when it stops.
    Busy,
    /// No match is running. Only the app returns this (and [`Refusal::Busy`]); a [`Game`] always
    /// is one.
    NoMatch,
    /// [`Order::Act`] with no tile (or, for an upgrade, no unit of the mover's) selected.
    NothingSelected,
    /// The command is not among this turn's legal commands.
    Illegal(Command),
    /// The turn has no command to take back.
    NothingToUndo,
    /// The rules refused a listed command. `legal_commands` and `apply` share their checks, so
    /// this means the two have drifted apart.
    Rule(RuleError),
}

/// One territory as the readout shows it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TerritoryView {
    /// Its faction.
    pub owner: Faction,
    /// Its capital, if it has one.
    pub capital: Option<TileId>,
    /// Number of tiles.
    pub tiles: usize,
    /// Gold and wheat; `None` without a capital, which holds the treasury.
    pub treasury: Option<Treasury>,
}

/// Everything the HUD needs about the match, built fresh from the session and the selection.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GameView {
    /// Faction to move.
    pub faction: Faction,
    /// Full rounds played.
    pub turn: u32,
    /// The winner, once there is one.
    pub winner: Option<Faction>,
    /// A human is to move and the match is not over.
    pub human: bool,
    /// What is selected.
    pub selection: Selection,
    /// The selected tile's territory, if it is owned.
    pub territory: Option<TerritoryView>,
    /// The legal `Upgrade`, `RecruitPawn`, `BuildField` and `BuildTown` on the selected tile, in
    /// `legal_commands` order: the HUD's action buttons.
    pub actions: Vec<Command>,
    /// [`Order::Undo`] would take a command back.
    pub can_undo: bool,
    /// [`Order::EndTurn`] would be accepted.
    pub can_end_turn: bool,
}

/// A running match and the human's selection in it.
pub struct Game {
    session: Session,
    selection: Selection,
    /// `legal_commands` for the faction to move while a human moves it, empty otherwise. Rebuilt
    /// after every change to the session.
    legal: Vec<Command>,
}

impl Game {
    /// Starts a match on `level`.
    pub fn start(level: Level) -> Result<Game, SessionError> {
        let mut game = Game {
            session: Session::start(level)?,
            selection: Selection::default(),
            legal: Vec::new(),
        };
        game.refresh();
        Ok(game)
    }

    /// The match.
    pub fn session(&self) -> &Session {
        &self.session
    }

    /// What is selected.
    pub fn selection(&self) -> &Selection {
        &self.selection
    }

    /// This turn's legal commands while a human is to move; empty otherwise.
    pub fn legal(&self) -> &[Command] {
        &self.legal
    }

    /// A human is to move and the match is not over.
    pub fn human_to_move(&self) -> bool {
        self.session.state().winner.is_none() && self.session.current_player() == PlayerKind::Human
    }

    /// A computer opponent is to move and the match is not over.
    pub fn ai_to_move(&self) -> bool {
        self.session.state().winner.is_none()
            && matches!(self.session.current_player(), PlayerKind::Ai(_))
    }

    /// A tap on `tile`, or on space for `None`.
    ///
    /// With a unit selected, a tap on one of its reachable tiles moves it there through
    /// [`Game::dispatch`] and selects the tile it lands on. A tap on the selected tile, or on
    /// space, clears the selection. Any other tap selects the tile tapped.
    pub fn tap(&mut self, tile: Option<TileId>) -> Result<Vec<Event>, Refusal> {
        match (self.selection.unit, tile) {
            (Some(from), Some(to)) if self.selection.reach.contains(&to) => {
                self.dispatch(Order::Command(Command::MoveUnit { from, to }))
            }
            (_, Some(t)) if self.selection.tile == Some(t) => {
                self.select(None);
                Ok(Vec::new())
            }
            _ => {
                self.select(tile);
                Ok(Vec::new())
            }
        }
    }

    /// Selects `tile`, or nothing for `None` or an id beyond the board. A unit of the faction a
    /// human is moving is selected with it, and so are the tiles that unit can reach.
    pub fn select(&mut self, tile: Option<TileId>) {
        let state = self.session.state();
        let tile = tile.filter(|t| t.index() < state.tiles.len());
        let unit = tile.filter(|&t| {
            self.human_to_move() && state.tile(t).unit.is_some_and(|u| u.owner == state.current)
        });
        let reach = unit.map_or_else(BTreeSet::new, |at| {
            self.legal
                .iter()
                .filter_map(|c| match *c {
                    Command::MoveUnit { from, to } if from == at => Some(to),
                    _ => None,
                })
                .collect()
        });
        self.selection = Selection { tile, unit, reach };
    }

    /// Carries out one order for the human. Every human command, from a tap, a key or the HUD,
    /// comes through here.
    ///
    /// Refused unless a human is to move. A command is applied only when it is in
    /// [`Game::legal`]. A move selects the tile the unit lands on, and undoing it while that tile is
    /// selected selects the tile the unit went back to; every other order leaves the selection on
    /// the same tile, brought up to date. Returns the rules' events, which are
    /// empty for an undo: the caller compares snapshots to see what it changed.
    pub fn dispatch(&mut self, order: Order) -> Result<Vec<Event>, Refusal> {
        if self.session.state().winner.is_some() {
            return Err(Refusal::Over);
        }
        if !self.human_to_move() {
            return Err(Refusal::NotYourTurn);
        }
        let command = match order {
            Order::Undo => {
                let undone = self.session.undo().ok_or(Refusal::NothingToUndo)?;
                // The selection follows a unit whose move was taken back.
                if let Command::MoveUnit { from, to } = undone
                    && self.selection.tile == Some(to)
                {
                    self.selection.tile = Some(from);
                }
                self.refresh();
                return Ok(Vec::new());
            }
            Order::EndTurn => Command::EndTurn,
            Order::Command(c) => c,
            Order::Act(action) => {
                let at = match action {
                    Action::Upgrade => self.selection.unit,
                    Action::Recruit | Action::Field | Action::Town => self.selection.tile,
                };
                action.command(at.ok_or(Refusal::NothingSelected)?)
            }
        };
        if !self.legal.contains(&command) {
            return Err(Refusal::Illegal(command));
        }
        let events = self.session.apply(command).map_err(Refusal::Rule)?;
        if let Command::MoveUnit { to, .. } = command {
            self.selection.tile = Some(to);
        }
        self.refresh();
        Ok(events)
    }

    /// Lets the computer opponent to move play its whole turn (`Session::play_ai`). `None` when no
    /// opponent is to move. The app calls it once the camera has finished following the turn
    /// before, so each opponent's turn is watched on its own.
    pub fn step_ai(&mut self) -> Option<Vec<Event>> {
        if !self.ai_to_move() {
            return None;
        }
        let events = self.session.play_ai()?;
        self.refresh();
        Some(events)
    }

    /// What the HUD shows.
    pub fn view(&self) -> GameView {
        let state = self.session.state();
        let territory = self
            .selection
            .tile
            .and_then(|t| territory_of(state, self.session.board(), t))
            .map(|t| TerritoryView {
                owner: t.owner,
                capital: t.capital,
                tiles: t.tiles.len(),
                treasury: t.capital.and_then(|c| state.treasuries.get(&c)).copied(),
            });
        let actions = self
            .legal
            .iter()
            .filter(|c| match **c {
                Command::Upgrade { at } => Some(at) == self.selection.unit,
                Command::RecruitPawn { at }
                | Command::BuildField { at }
                | Command::BuildTown { at } => Some(at) == self.selection.tile,
                Command::MoveUnit { .. } | Command::EndTurn => false,
            })
            .copied()
            .collect();
        let human = self.human_to_move();
        GameView {
            faction: state.current,
            turn: state.turn,
            winner: state.winner,
            human,
            selection: self.selection.clone(),
            territory,
            actions,
            can_undo: human && self.session.can_undo(),
            can_end_turn: self.legal.contains(&Command::EndTurn),
        }
    }

    /// Rebuilds the legal list and re-selects the selected tile against the new state.
    fn refresh(&mut self) {
        self.legal = if self.human_to_move() {
            legal_commands(self.session.state(), self.session.board())
        } else {
            Vec::new()
        };
        self.select(self.selection.tile);
    }
}
