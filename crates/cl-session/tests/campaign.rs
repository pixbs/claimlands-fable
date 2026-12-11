//! Every campaign level starts a match: one capital per faction holding the starting treasury,
//! Red to move as the human, every other faction an AI with the level's profile, and a full round
//! of play (human ends the turn, each AI plays its turn) is accepted and replays.
#![allow(clippy::pedantic)]

use cl_ai::{Profile, policy_for};
use cl_level::Level;
use cl_model::{Cover, Faction};
use cl_rules::Command;
use cl_session::{MAX_AI_COMMANDS_PER_TURN, PlayerKind, Session};

#[test]
fn every_campaign_level_loads_and_starts() {
    for c in Level::campaign() {
        let name = &c.title;
        let mut session = Session::start(c.level.clone()).unwrap();
        let state = session.state();
        assert_eq!(state.living_factions(), c.level.factions(), "{name}");
        assert_eq!(state.treasuries.len(), c.level.factions().len(), "{name}");
        for f in c.level.factions() {
            let caps: Vec<_> = state
                .ids()
                .filter(|&id| {
                    let t = state.tile(id);
                    t.cover == Cover::Capital && t.owner == Some(f)
                })
                .collect();
            assert_eq!(caps.len(), 1, "{name}: {f:?} capitals {caps:?}");
            assert_eq!(
                state.treasuries.get(&caps[0]),
                Some(&state.settings.starting_treasury),
                "{name}: {f:?} treasury"
            );
        }
        assert_eq!(state.current, Faction::Red, "{name}");
        assert_eq!(session.current_player(), PlayerKind::Human, "{name}");

        session.apply(Command::EndTurn).unwrap();
        for f in c.level.factions().into_iter().skip(1) {
            assert_eq!(session.state().current, f, "{name}");
            let ai = c.level.ai_for(f).unwrap();
            assert_eq!(
                session.current_player(),
                PlayerKind::Ai(Profile {
                    hostility: ai.hostility,
                    intelligence: ai.intelligence,
                }),
                "{name}: {f:?}"
            );
            session.play_ai().unwrap();
        }
        assert_eq!(
            session.state().current,
            Faction::Red,
            "{name}: round complete"
        );
        let replayed = Session::replay(&session.recording()).unwrap();
        assert_eq!(replayed.state(), session.state(), "{name}: replay");
    }
}

/// Rounds of play per campaign level in `every_campaign_level_plays_rounds_of_its_ai`: long
/// enough for captures on the largest planets, short enough for a debug build.
const CAMPAIGN_ROUNDS: u32 = 12;

#[test]
fn every_campaign_level_plays_rounds_of_its_ai() {
    // The AI factions play the level's profiles (tier 1 on the first levels, tier 2 from Salt
    // Marsh on); Red plays as a tier-1 policy. On the real campaign planets every command is accepted,
    // every AI turn ends within the cap, and the match replays.
    for c in Level::campaign() {
        let name = &c.title;
        let mut session = Session::start(c.level.clone()).unwrap();
        let red_profile = Profile {
            hostility: 50,
            intelligence: 1,
        };
        let mut red = policy_for(red_profile, c.level.seed);
        while session.state().winner.is_none() && session.state().turn < CAMPAIGN_ROUNDS {
            let (turn, faction) = (session.state().turn, session.state().current);
            match session.current_player() {
                PlayerKind::Human => loop {
                    let cmd = red.choose(session.state(), session.board());
                    session
                        .apply(cmd)
                        .unwrap_or_else(|e| panic!("{name}: {cmd:?} refused: {e}"));
                    if cmd == Command::EndTurn || session.state().winner.is_some() {
                        break;
                    }
                },
                PlayerKind::Ai(_) => {
                    let before = session.recording().commands.len();
                    session.play_ai().expect("an AI faction is up");
                    let issued = session.recording().commands.len() - before;
                    assert!(issued <= MAX_AI_COMMANDS_PER_TURN + 1, "{name}: {issued}");
                    assert!(
                        session.state().winner.is_some()
                            || (session.state().turn, session.state().current) != (turn, faction),
                        "{name}: the turn of {faction:?} did not end"
                    );
                }
            }
        }
        let replayed = Session::replay(&session.recording()).unwrap();
        assert_eq!(replayed.state(), session.state(), "{name}: replay");
    }
}
