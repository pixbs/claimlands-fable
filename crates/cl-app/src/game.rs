//! One match in the app: the session, the selected tile, and the game HUD's view of them.
//!
//! The HUD's buttons are derived here and only here, from the rules: a button is on exactly when
//! the command it stands for is in [`legal_commands`] (undo: [`Session::can_undo`]), and the price
//! it shows is [`price`]. A press comes back as a [`GameAction`], which [`command`] maps to the
//! same command, so what a button promised is what it does.
//!
//! The planet's half of the input is here too. [`Game::tap`] selects a tile; on a unit of the
//! human's that can still move it also yields the unit's range, [`Game::reach`], which is exactly
//! the destinations of its legal `MoveUnit`s, and a tap on one of those moves it there. Keys go
//! through [`Game::act`] like the buttons. Nothing the human does reaches the session by another
//! path, so no command outside `legal_commands` is ever applied for the human.
//!
//! Every batch the session accepts here — a command of the human's or a computer's whole turn —
//! also leaves its notices (R-UI-03) in [`Game::notices`]: the batch's events read against the board
//! before it ([`crate::notices`]) and grouped by [`cl_ui::group`]. An undo takes back the notices of
//! the command it undoes; a computer's turn holds its notices back until the camera has shown it.

use std::collections::BTreeSet;

use cl_level::Level;
use cl_model::{Faction, TileId, hex_rgb};
use cl_rules::{Command, Event, legal_commands, price, territory_of};
use cl_scenery::FACTION_TINTS;
use cl_session::{PlayerKind, Session, SessionError};
use cl_ui::{ActionSlot, GameAction, GameView, Notices, SelectedTile, TreasuryLine, UnitLine};

use crate::notices::{Before, facts};

/// The command a game button stands for with `selected` as the selected tile. `None` for undo,
/// which is the session's rather than the rules', and for a purchase with no tile selected.
pub fn command(action: GameAction, selected: Option<TileId>) -> Option<Command> {
    match action {
        GameAction::BuildField => selected.map(|at| Command::BuildField { at }),
        GameAction::BuildTown => selected.map(|at| Command::BuildTown { at }),
        GameAction::Recruit => selected.map(|at| Command::RecruitPawn { at }),
        GameAction::Upgrade => selected.map(|at| Command::Upgrade { at }),
        GameAction::EndTurn => Some(Command::EndTurn),
        GameAction::Undo => None,
    }
}

/// What a game button did.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Played {
    /// The rules accepted the command and reported these changes.
    Command(Command, Vec<Event>),
    /// The session took back this command.
    Undo(Command),
}

/// A running match and what the HUD shows of it.
pub struct Game {
    session: Session,
    selected: Option<TileId>,
    /// Where the unit on the selected tile can move now: the destinations of its legal
    /// `MoveUnit`s, empty when no unit of the human's on turn stands there or it has acted.
    reach: BTreeSet<TileId>,
    /// `legal_commands` of the current state, empty while the computer plays: worked out once per
    /// change of the match, not once per selection.
    legal: Vec<Command>,
    view: GameView,
    /// The notices on screen (R-UI-03).
    notices: Notices,
    /// The tag of each command of the human's this turn, the last on top: the session's undo
    /// stack, so an undo knows which notices to take back.
    own: Vec<u64>,
    /// The tag the next command of the human's gets.
    next_tag: u64,
    /// The notices of the computer's last turn, held back until the camera has shown that turn
    /// ([`Game::show_held`]): pushed at once they would tell its outcome before the planet does,
    /// and could be gone before the turn has finished playing out.
    held: Vec<cl_ui::Notice>,
}

impl Game {
    /// A match on `level`, nothing selected.
    pub fn start(level: Level) -> Result<Self, SessionError> {
        Session::start(level).map(Self::new)
    }

    /// The match `session` plays, nothing selected: how the menu's start (`App::start_level`)
    /// hands a session to the HUD.
    pub fn new(session: Session) -> Self {
        let legal = legal_for(&session);
        let view = derive(&session, None, &legal);
        Self {
            session,
            selected: None,
            reach: BTreeSet::new(),
            legal,
            view,
            notices: Notices::default(),
            own: Vec::new(),
            next_tag: 0,
            held: Vec::new(),
        }
    }

    /// The notices on screen, for the HUD.
    pub fn notices(&self) -> &Notices {
        &self.notices
    }

    /// The notices on screen, for the frame clock to age.
    pub fn notices_mut(&mut self) -> &mut Notices {
        &mut self.notices
    }

    /// Puts the held notices of the computer's last turn on screen: the app calls it once the
    /// camera has finished showing that turn.
    pub fn show_held(&mut self) {
        if !self.held.is_empty() {
            self.notices.push(std::mem::take(&mut self.held), None);
        }
    }

    /// The session, for the planet and the camera.
    pub fn session(&self) -> &Session {
        &self.session
    }

    /// The session, changed behind the HUD's back: tests only.
    #[cfg(test)]
    pub(crate) fn session_mut(&mut self) -> &mut Session {
        &mut self.session
    }

    /// The selected tile.
    pub fn selected(&self) -> Option<TileId> {
        self.selected
    }

    /// The range of the unit on the selected tile: where a tap moves it. The range preview draws
    /// these.
    pub fn reach(&self) -> &BTreeSet<TileId> {
        &self.reach
    }

    /// Selects `tile`, or nothing; an id beyond the board selects nothing.
    pub fn select(&mut self, tile: Option<TileId>) {
        let tiles = self.session.state().tiles.len();
        self.selected = tile.filter(|t| t.index() < tiles);
        self.reach = reach_of(&self.legal, self.selected);
        self.view = derive(&self.session, self.selected, &self.legal);
    }

    /// A tap on the planet: on `tile`, or on space for `None`.
    ///
    /// A tap on a tile of [`Game::reach`] moves the selected unit there (R-UNIT-04) and selects
    /// the tile it lands on. A tap on the selected tile, or on space, clears the selection. Any
    /// other tap selects the tile tapped. Returns what was played, if anything.
    pub fn tap(&mut self, tile: Option<TileId>) -> Option<Played> {
        match (self.selected, tile) {
            (Some(from), Some(to)) if self.reach.contains(&to) => {
                let cmd = Command::MoveUnit { from, to };
                // The range is drawn from `legal`, so this holds; it is checked again because
                // nothing reaches the session for the human without passing this gate.
                if !self.legal.contains(&cmd) {
                    return None;
                }
                let events = self.play(cmd)?;
                self.selected = Some(to);
                self.refresh();
                Some(Played::Command(cmd, events))
            }
            (Some(selected), Some(t)) if selected == t => {
                self.select(None);
                None
            }
            _ => {
                self.select(tile);
                None
            }
        }
    }

    /// What the game HUD shows.
    pub fn view(&self) -> &GameView {
        &self.view
    }

    /// Carries out a button press. Does nothing for a button that is off, so a press that raced
    /// a change of the match cannot issue a command the button no longer stands for.
    pub fn act(&mut self, action: GameAction) -> Option<Played> {
        if !self.view.slot(action).enabled {
            return None;
        }
        let played = match action {
            GameAction::Undo => {
                let undone = self.session.undo();
                if undone.is_some()
                    && let Some(tag) = self.own.pop()
                {
                    self.notices.retract(tag);
                }
                // A unit whose move is taken back stays selected, where it went back to.
                if let Some(Command::MoveUnit { from, to }) = undone
                    && self.selected == Some(to)
                {
                    self.selected = Some(from);
                }
                undone.map(Played::Undo)
            }
            _ => {
                let cmd = command(action, self.selected)?;
                self.play(cmd).map(|events| Played::Command(cmd, events))
            }
        };
        self.refresh();
        played
    }

    /// Lets the computer play one whole turn when it is on turn and the match goes on. Returns
    /// that turn's events; `None` when a human is up or the match is over. The turn's notices, its
    /// summary among them, are held until [`Game::show_held`]; those of an earlier turn still held
    /// go on screen first.
    pub fn advance(&mut self) -> Option<Vec<Event>> {
        let before = Before::of(self.session.state());
        let events = self.session.play_ai()?;
        self.show_held();
        let facts = facts(&before, &events, &self.session.state().living_factions());
        // Each opponent's turn ends with its summary.
        self.held = cl_ui::group(before.mover(), true, &facts);
        self.refresh();
        Some(events)
    }

    /// Applies a command of the human's and leaves its notices, tagged so an undo of it takes them
    /// back (an end of turn, which cannot be undone, leaves them untagged). `None` when the rules
    /// refuse it.
    fn play(&mut self, cmd: Command) -> Option<Vec<Event>> {
        let before = Before::of(self.session.state());
        let events = self.session.apply(cmd).ok()?;
        // As the session's undo stack: an end of turn cannot be taken back and starts afresh.
        let tag = (cmd != Command::EndTurn).then(|| {
            let tag = self.next_tag;
            self.next_tag = self.next_tag.wrapping_add(1);
            tag
        });
        match tag {
            Some(tag) => self.own.push(tag),
            None => self.own.clear(),
        }
        let facts = facts(&before, &events, &self.session.state().living_factions());
        self.notices
            .push(cl_ui::group(before.mover(), false, &facts), tag);
        Some(events)
    }

    fn refresh(&mut self) {
        self.legal = legal_for(&self.session);
        self.reach = reach_of(&self.legal, self.selected);
        self.view = derive(&self.session, self.selected, &self.legal);
    }
}

/// The destinations of the legal moves of the unit on `selected`.
fn reach_of(legal: &[Command], selected: Option<TileId>) -> BTreeSet<TileId> {
    legal
        .iter()
        .filter_map(|c| match *c {
            Command::MoveUnit { from, to } if Some(from) == selected => Some(to),
            _ => None,
        })
        .collect()
}

/// Whether the faction on turn is played at this screen.
fn human_on_turn(session: &Session) -> bool {
    session.current_player() == PlayerKind::Human
}

/// The commands the human on turn may give; none while the computer plays.
fn legal_for(session: &Session) -> Vec<Command> {
    if human_on_turn(session) {
        legal_commands(session.state(), session.board())
    } else {
        Vec::new()
    }
}

/// The game HUD's view of `session` with `selected` selected. `legal` is [`legal_commands`] of
/// this state while a human is on turn, and empty while the computer plays.
pub fn derive(session: &Session, selected: Option<TileId>, legal: &[Command]) -> GameView {
    let state = session.state();
    let board = session.board();
    let human = human_on_turn(session);
    let slots = GameAction::ALL.map(|action| {
        let cmd = command(action, selected);
        let enabled = match action {
            // Undo is the session's: a command of this turn to take back, while the match goes
            // on and the human is on turn.
            GameAction::Undo => human && state.winner.is_none() && session.can_undo(),
            _ => cmd.is_some_and(|c| legal.contains(&c)),
        };
        // No price on a button nobody can press: while the computer plays, or once the match is
        // over (`price` leaves that to `legal_commands`).
        let cost = cmd
            .filter(|_| human && state.winner.is_none())
            .and_then(|c| price(state, board, c));
        ActionSlot {
            action,
            enabled,
            cost,
        }
    });
    let treasury = selected
        .and_then(|t| territory_of(state, board, t))
        .and_then(|territory| {
            let capital = territory.capital?;
            let t = state.treasuries.get(&capital).copied().unwrap_or_default();
            Some(TreasuryLine {
                owner: territory.owner,
                gold: t.gold,
                wheat: t.wheat,
            })
        });
    let tile = selected.map(|id| {
        let t = state.tile(id);
        // R-UI-01: a unit is ready while it is the subject of a legal move or upgrade.
        let ready = legal.iter().any(|c| match *c {
            Command::MoveUnit { from, .. } => from == id,
            Command::Upgrade { at } => at == id,
            _ => false,
        });
        SelectedTile {
            id,
            land: t.terrain.is_land(),
            cover: t.cover,
            owner: t.owner,
            unit: t.unit.map(|u| UnitLine {
                kind: u.kind,
                owner: u.owner,
                ready,
            }),
        }
    });
    GameView {
        faction: state.current,
        turn: state.turn,
        human,
        winner: state.winner,
        tints: Faction::ALL.map(|f| hex_rgb(FACTION_TINTS[f.index()])),
        treasury,
        tile,
        slots,
    }
}

#[cfg(test)]
#[allow(clippy::pedantic)]
mod tests {
    use cl_model::{Cover, UnitKind};
    use cl_noise::Mulberry32;
    use cl_rules::{GameState, apply};

    use super::*;

    /// Red (human): capital 0 with tiles 1–3; Yellow (computer, tier 0): capital 5 with 4 and 6.
    /// Frequency 2, so 42 tiles.
    fn tiny() -> Game {
        let level = Level::parse(
            "CL1;n=2;seed=0;players=2;human=R;ai=Y:h0,i0;tiles=0-6L,0-3N,0CR,1-3ER,5CY,4EY,6EY",
        )
        .unwrap();
        Game::start(level).unwrap()
    }

    fn accepted(state: &GameState, game: &Game, cmd: Command) -> bool {
        apply(&mut state.clone(), game.session().board(), cmd).is_ok()
    }

    /// The contract on one position and one selection: a button is on exactly when its command
    /// is legal (undo: when the session can undo), every enabled command is accepted by `apply`,
    /// and the price is the rules' price.
    fn check(game: &Game, selected: Option<TileId>) {
        let session = game.session();
        let state = session.state();
        let legal = legal_for(session);
        let view = derive(session, selected, &legal);
        for slot in view.slots {
            match slot.action {
                GameAction::Undo => {
                    assert_eq!(
                        slot.enabled,
                        view.human && state.winner.is_none() && session.can_undo()
                    );
                }
                action => {
                    let cmd = command(action, selected);
                    let legal_now = cmd.is_some_and(|c| legal.contains(&c));
                    assert_eq!(slot.enabled, legal_now, "{action:?} on {selected:?}");
                    if slot.enabled {
                        assert!(
                            accepted(state, game, cmd.unwrap()),
                            "{action:?} on {selected:?} is on but refused"
                        );
                    }
                    let expected = cmd
                        .filter(|_| view.human && state.winner.is_none())
                        .and_then(|c| price(state, session.board(), c));
                    assert_eq!(slot.cost, expected, "{action:?} on {selected:?}");
                }
            }
        }
    }

    #[test]
    fn command_maps_each_button_to_its_command_on_the_selected_tile() {
        let at = TileId(3);
        let s = Some(at);
        assert_eq!(
            command(GameAction::BuildField, s),
            Some(Command::BuildField { at })
        );
        assert_eq!(
            command(GameAction::BuildTown, s),
            Some(Command::BuildTown { at })
        );
        assert_eq!(
            command(GameAction::Recruit, s),
            Some(Command::RecruitPawn { at })
        );
        assert_eq!(
            command(GameAction::Upgrade, s),
            Some(Command::Upgrade { at })
        );
        assert_eq!(command(GameAction::EndTurn, s), Some(Command::EndTurn));
        assert_eq!(command(GameAction::EndTurn, None), Some(Command::EndTurn));
        assert_eq!(
            command(GameAction::Undo, s),
            None,
            "the session's, not a command"
        );
        for a in GameAction::PURCHASES {
            assert_eq!(command(a, None), None, "{a:?} needs a tile");
        }
    }

    #[test]
    fn r_bld_02_a_field_button_builds_and_shows_the_rules_price() {
        let mut game = tiny();
        // Nothing selected: only end turn.
        let on: Vec<_> = game
            .view()
            .slots
            .iter()
            .filter(|s| s.enabled)
            .map(|s| s.action)
            .collect();
        assert_eq!(on, [GameAction::EndTurn]);
        game.select(Some(TileId(1)));
        let field = game.view().slot(GameAction::BuildField);
        assert!(field.enabled);
        assert_eq!(field.cost, Some(1), "R-BLD-02: 1 gold, no field yet");
        let before = game.session().state().treasuries[&TileId(0)].gold;
        let played = game.act(GameAction::BuildField).unwrap();
        assert!(matches!(
            played,
            Played::Command(Command::BuildField { at: TileId(1) }, _)
        ));
        let state = game.session().state();
        assert_eq!(state.tile(TileId(1)).cover, Cover::Field);
        assert_eq!(state.treasuries[&TileId(0)].gold, before - 1);
        // The tile is no longer empty; the next field elsewhere costs one more.
        assert!(!game.view().slot(GameAction::BuildField).enabled);
        assert_eq!(game.view().slot(GameAction::BuildField).cost, None);
        game.select(Some(TileId(2)));
        assert_eq!(game.view().slot(GameAction::BuildField).cost, Some(2));
    }

    #[test]
    fn r_turn_03_undo_is_on_after_a_command_and_takes_it_back() {
        let mut game = tiny();
        assert!(!game.view().slot(GameAction::Undo).enabled);
        assert_eq!(game.act(GameAction::Undo), None, "nothing to undo");
        let before = game.session().state().clone();
        game.select(Some(TileId(2)));
        game.act(GameAction::Recruit).unwrap();
        assert!(game.view().slot(GameAction::Undo).enabled);
        assert_eq!(
            game.act(GameAction::Undo),
            Some(Played::Undo(Command::RecruitPawn { at: TileId(2) }))
        );
        assert_eq!(game.session().state(), &before);
        assert!(!game.view().slot(GameAction::Undo).enabled);
    }

    #[test]
    fn r_turn_02_end_turn_hands_over_and_the_computer_plays_its_turn() {
        let mut game = tiny();
        game.select(Some(TileId(1)));
        let played = game.act(GameAction::EndTurn).unwrap();
        assert!(matches!(played, Played::Command(Command::EndTurn, _)));
        let view = game.view();
        assert_eq!(view.faction, Faction::Yellow);
        assert!(!view.human);
        assert!(
            view.slots.iter().all(|s| !s.enabled && s.cost.is_none()),
            "nothing to press while the computer plays: {:?}",
            view.slots
        );
        assert_eq!(game.act(GameAction::EndTurn), None, "off, so ignored");
        assert!(game.advance().is_some());
        assert_eq!(game.view().faction, Faction::Red);
        assert_eq!(game.view().turn, 1);
        assert!(game.view().human);
        assert_eq!(game.advance(), None, "the human is up");
        assert!(!game.view().slot(GameAction::Undo).enabled, "a new turn");
    }

    #[test]
    fn a_disabled_button_does_nothing() {
        let mut game = tiny();
        // Yellow's tile: nothing Red can buy there.
        game.select(Some(TileId(4)));
        let before = game.session().state().clone();
        for a in GameAction::PURCHASES {
            assert!(!game.view().slot(a).enabled, "{a:?}");
            assert_eq!(game.act(a), None);
        }
        assert_eq!(game.session().state(), &before);
    }

    #[test]
    fn the_view_reads_the_selected_territory_and_tile() {
        let mut game = tiny();
        assert_eq!(game.view().treasury, None);
        assert_eq!(game.view().tile, None);
        game.select(Some(TileId(5)));
        let start = game.session().state().treasuries[&TileId(5)];
        assert_eq!(
            game.view().treasury,
            Some(TreasuryLine {
                owner: Faction::Yellow,
                gold: start.gold,
                wheat: start.wheat,
            }),
            "any territory's treasury, the enemy's too"
        );
        let tile = game.view().tile.unwrap();
        assert_eq!(tile.cover, Cover::Capital);
        assert_eq!(tile.owner, Some(Faction::Yellow));
        // A recruited pawn is ready: it has a legal move (R-UI-01).
        game.select(Some(TileId(2)));
        game.act(GameAction::Recruit).unwrap();
        let unit = game.view().tile.unwrap().unit.unwrap();
        assert_eq!((unit.kind, unit.owner), (UnitKind::Pawn, Faction::Red));
        assert!(unit.ready);
        // Sea, and nothing beyond the board.
        game.select(Some(TileId(20)));
        assert!(!game.view().tile.unwrap().land);
        assert_eq!(game.view().treasury, None);
        game.select(Some(TileId(42)));
        assert_eq!(game.selected(), None);
        assert_eq!(game.view().tile, None);
    }

    #[test]
    fn r_vic_01_once_the_match_is_won_nothing_is_on_and_nothing_is_priced() {
        // Red alone owns a capital, so its first `EndTurn` wins (R-VIC-01) and passes no turn.
        let level =
            Level::parse("CL1;n=2;seed=0;players=2;human=R;ai=Y:h0,i0;tiles=0-6L,0-3N,0CR,1-3ER")
                .unwrap();
        let mut game = Game::start(level).unwrap();
        game.select(Some(TileId(1)));
        assert_eq!(game.view().slot(GameAction::BuildField).cost, Some(1));
        game.act(GameAction::EndTurn).unwrap();
        let view = game.view();
        assert_eq!(view.winner, Some(Faction::Red));
        assert!(
            view.slots.iter().all(|s| !s.enabled && s.cost.is_none()),
            "{:?}",
            view.slots
        );
        assert_eq!(game.advance(), None, "nobody plays on");
        check(&game, Some(TileId(1)));
    }

    #[test]
    fn the_tints_are_the_banner_colours() {
        let game = tiny();
        assert_eq!(game.view().tints[0], [0xb4, 0x4e, 0x36]);
        assert_eq!(game.view().tints[3], [0x4c, 0x92, 0xb2]);
    }

    /// Along matches played by random legal commands on the first campaign level and the tiny
    /// one, every button on every tile is on exactly when its command is legal, and every
    /// enabled command is accepted by `apply`.
    #[test]
    fn every_enabled_button_is_accepted_by_apply_along_played_matches() {
        for (seed, mut game) in [
            (1.0, tiny()),
            (2.0, Game::start(first_campaign_level()).unwrap()),
        ] {
            let mut rng = Mulberry32::new(seed);
            let tiles = game.session().state().tiles.len();
            for _ in 0..40 {
                if game.advance().is_some() {
                    continue;
                }
                if game.session().state().winner.is_some() {
                    break;
                }
                check(&game, None);
                for t in 0..tiles {
                    check(&game, Some(TileId(t as u32)));
                }
                // Play on: a random legal command through a button when one stands for it,
                // otherwise (a move) by tapping the unit and then its destination.
                let legal = legal_for(game.session());
                let pick = legal[(rng.next_f64() * legal.len() as f64) as usize];
                let button = GameAction::ALL.into_iter().find(|&a| {
                    a != GameAction::Undo && command(a, pick_tile(pick)).is_some_and(|c| c == pick)
                });
                match button {
                    Some(a) => {
                        game.select(pick_tile(pick));
                        assert!(game.act(a).is_some(), "{a:?} for {pick:?}");
                    }
                    None => {
                        let Command::MoveUnit { from, to } = pick else {
                            unreachable!("every other command has a button")
                        };
                        game.select(Some(from));
                        assert!(game.reach().contains(&to), "{pick:?} is in the range");
                        assert!(game.tap(Some(to)).is_some(), "{pick:?}");
                    }
                }
            }
        }
    }

    fn notice_texts(game: &Game) -> Vec<String> {
        game.notices()
            .shown(false)
            .into_iter()
            .map(|s| s.notice.text)
            .collect()
    }

    #[test]
    fn r_ui_03_a_capture_leaves_its_notices_and_an_undo_takes_them_back() {
        // `tiny` with a Red warrior on 3, beside Yellow's capital on 5.
        let level = Level::parse(
            "CL1;n=2;seed=0;players=2;human=R;ai=Y:h0,i0;tiles=0-6L,0-3N,0CR,1-3ER,5CY,4EY,6EY,3w",
        )
        .unwrap();
        let mut game = Game::start(level).unwrap();
        game.select(Some(TileId(1)));
        game.act(GameAction::BuildField).unwrap();
        assert!(game.notices().is_empty(), "a field is no news");
        game.select(Some(TileId(3)));
        assert!(game.reach().contains(&TileId(5)));
        assert!(game.tap(Some(TileId(5))).is_some());
        assert_eq!(
            notice_texts(&game),
            ["Red took Yellow's capital", "Yellow's capital moved"]
        );
        let shown = game.notices().shown(false);
        assert_eq!(shown[0].notice.tile, Some(TileId(5)));
        assert_eq!(shown[0].notice.faction, Faction::Red);
        // Yellow's only part left beside 5 is tile 4, where its capital went (R-CAP-02).
        assert_eq!(shown[1].notice.tile, Some(TileId(4)));
        assert_eq!(shown[1].notice.faction, Faction::Yellow);
        // Taking the capture back takes its notice with it; the field's undo has none to take.
        game.act(GameAction::Undo).unwrap();
        assert!(game.notices().is_empty());
        game.act(GameAction::Undo).unwrap();
        assert!(game.notices().is_empty());
        assert_eq!(game.act(GameAction::Undo), None);
    }

    #[test]
    fn r_ui_03_an_undo_after_another_command_keeps_the_older_notices() {
        let level = Level::parse(
            "CL1;n=2;seed=0;players=2;human=R;ai=Y:h0,i0;tiles=0-6L,0-3N,0CR,1-3ER,5CY,4EY,6EY,3w",
        )
        .unwrap();
        let mut game = Game::start(level).unwrap();
        game.select(Some(TileId(3)));
        game.tap(Some(TileId(5))).unwrap();
        game.select(Some(TileId(2)));
        game.act(GameAction::BuildField).unwrap();
        game.act(GameAction::Undo).unwrap();
        assert_eq!(
            notice_texts(&game),
            ["Red took Yellow's capital", "Yellow's capital moved"],
            "the field's undo leaves the capture's notices"
        );
    }

    #[test]
    fn r_ui_03_each_opponent_turn_leaves_its_summary() {
        let mut game = tiny();
        game.act(GameAction::EndTurn).unwrap();
        assert!(
            notice_texts(&game).iter().all(|t| !t.starts_with("Red:")),
            "the human's own turn has no summary"
        );
        let human = notice_texts(&game);
        game.advance().unwrap();
        assert_eq!(
            notice_texts(&game),
            human,
            "held while the camera shows the turn"
        );
        game.show_held();
        let shown = game.notices().shown(false);
        let summary = &shown[0].notice;
        assert_eq!(summary.faction, Faction::Yellow);
        assert!(summary.text.starts_with("Yellow: "), "{summary:?}");
        // An end of turn cannot be undone, and nothing of it is taken back by a later undo.
        let before = notice_texts(&game);
        game.select(Some(TileId(1)));
        game.act(GameAction::BuildField).unwrap();
        game.act(GameAction::Undo).unwrap();
        assert_eq!(notice_texts(&game), before);
        // Shown once: nothing is left held to show again.
        game.show_held();
        assert_eq!(notice_texts(&game), before);
    }

    #[test]
    fn r_ui_03_a_long_match_keeps_at_most_four_notices() {
        let mut game = Game::start(first_campaign_level()).unwrap();
        // 200 rounds of a human who only ends turns, the camera done after every computer turn.
        for _ in 0..200 * game.session().state().settings.factions.len() {
            game.show_held();
            if game.advance().is_none() {
                if game.session().state().winner.is_some() {
                    break;
                }
                game.act(GameAction::EndTurn).unwrap();
            }
            assert!(game.notices().len() <= cl_ui::MAX_NOTICES);
            // One turn held at most: each kind once per faction, a summary, a winner.
            assert!(game.held.len() <= 7 * Faction::ALL.len() + 1);
            game.notices_mut().advance(16.0);
        }
        assert!(!game.notices().is_empty());
    }

    fn first_campaign_level() -> Level {
        Level::campaign().into_iter().next().unwrap().level
    }

    #[test]
    fn the_first_campaign_level_opens_on_the_human() {
        assert!(
            Game::start(first_campaign_level()).unwrap().view().human,
            "Red, the human, opens"
        );
    }

    fn pick_tile(cmd: Command) -> Option<TileId> {
        match cmd {
            Command::BuildField { at }
            | Command::BuildTown { at }
            | Command::RecruitPawn { at }
            | Command::Upgrade { at } => Some(at),
            Command::MoveUnit { from, .. } => Some(from),
            Command::EndTurn => None,
        }
    }
}
