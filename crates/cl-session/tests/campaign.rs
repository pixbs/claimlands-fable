//! Every campaign level starts a match: one capital per faction holding the starting treasury,
//! Red to move as the human, every other faction an AI with the level's profile, and a full round
//! of play (human ends the turn, each AI plays its turn) is accepted and replays.
#![allow(clippy::pedantic)]

use cl_ai::Profile;
use cl_level::Level;
use cl_model::{Cover, Faction};
use cl_rules::Command;
use cl_session::{PlayerKind, Session};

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
