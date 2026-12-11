//! Save → restore equality: a match saved after any command, undo or end of turn comes back with
//! the same state, recording, players and turn, and keeps playing the same way.

use cl_app::save::{Autosave, MATCH_SLOT, MemoryStorage, Storage};
use cl_level::Level;
use cl_noise::Mulberry32;
use cl_rules::legal_commands;
use cl_session::{PlayerKind, Session};
use proptest::prelude::*;

/// One step of a random match: the computer opponents' turns as the session plays them, and for a
/// human an undo now and then or one of the legal commands, `EndTurn` among them.
fn step(session: &mut Session, rng: &mut Mulberry32) {
    if session.current_player() != PlayerKind::Human {
        session
            .play_ai()
            .expect("an undecided match lets the AI move");
        return;
    }
    if rng.next_f64() < 0.15 && session.undo().is_some() {
        return;
    }
    let legal = legal_commands(session.state(), session.board());
    let pick = (rng.next_f64() * legal.len() as f64) as usize;
    session
        .apply(legal[pick])
        .expect("a listed command is accepted");
}

/// Asserts that the slot holds `session` exactly as it stands.
fn assert_restores(storage: &MemoryStorage, session: &Session) {
    let restored = Autosave::new(Box::new(storage.clone()))
        .restore()
        .expect("an undecided match is offered");
    assert_eq!(restored.state(), session.state());
    assert_eq!(restored.recording(), session.recording());
    assert_eq!(restored.current_player(), session.current_player());
    assert_eq!(restored.state().turn, session.state().turn);
    assert_eq!(restored.snapshot(), session.snapshot());
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(24))]

    #[test]
    fn a_saved_match_restores_to_the_same_state_after_every_change(
        level in 0..cl_level::CAMPAIGN_LEN,
        seed in any::<u32>(),
        steps in 1usize..40,
    ) {
        let campaign = Level::campaign();
        let storage = MemoryStorage::default();
        let mut autosave = Autosave::new(Box::new(storage.clone()));
        let mut session = Session::start(campaign[level].level.clone()).unwrap();
        autosave.begin(&session);
        assert_restores(&storage, &session);
        let mut rng = Mulberry32::new(f64::from(seed));
        for _ in 0..steps {
            if session.state().winner.is_some() {
                break;
            }
            step(&mut session, &mut rng);
            autosave.track(&session);
            if session.state().winner.is_some() {
                prop_assert_eq!(storage.load(MATCH_SLOT).unwrap(), None);
            } else {
                assert_restores(&storage, &session);
            }
        }
        // The restored match goes on as the original does: an undo takes back the same command,
        // and the next random steps keep the two equal.
        if session.state().winner.is_none() {
            let mut restored = Autosave::new(Box::new(storage.clone())).restore().unwrap();
            prop_assert_eq!(restored.undo(), session.undo());
            prop_assert_eq!(restored.state(), session.state());
            let mut a = Mulberry32::new(f64::from(seed ^ 0x5eed));
            let mut b = Mulberry32::new(f64::from(seed ^ 0x5eed));
            for _ in 0..8 {
                if session.state().winner.is_some() {
                    break;
                }
                step(&mut session, &mut a);
                step(&mut restored, &mut b);
                prop_assert_eq!(restored.state(), session.state());
            }
        }
    }
}
