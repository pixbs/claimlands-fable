//! From a menu choice to a running match: the campaign rows the menu lists, and the session a
//! chosen level builds. `cl-ui` only names the level; parsing and validation happen here, through
//! `cl-level` and `cl-session`, so the menu accepts exactly what the level editor accepts.

use cl_level::{CampaignLevel, Level};
use cl_session::{Session, SessionError};
use cl_ui::{LevelChoice, LevelEntry};

/// The menu's rows for the campaign, in play order.
pub(crate) fn level_entries(campaign: &[CampaignLevel]) -> Vec<LevelEntry> {
    campaign
        .iter()
        .map(|c| LevelEntry {
            index: c.index,
            title: c.title.clone(),
            difficulty: c.difficulty.label().to_owned(),
        })
        .collect()
}

/// Builds the match the menu asked for, or the message the menu shows instead: a pasted level is
/// parsed and its world built, and an invalid one yields `cl-level`'s error, which names the field.
pub(crate) fn start_match(
    campaign: &[CampaignLevel],
    choice: &LevelChoice,
) -> Result<Session, String> {
    let level = match choice {
        LevelChoice::Campaign(index) => campaign
            .iter()
            .find(|c| c.index == *index)
            .map(|c| c.level.clone())
            .ok_or_else(|| format!("no campaign level {}", index + 1))?,
        LevelChoice::Custom(text) => Level::parse(text).map_err(|e| e.to_string())?,
    };
    Session::start(level).map_err(|e| match e {
        // The level's own message already names the field; the wrapper's prefix adds nothing.
        SessionError::Level(e) => e.to_string(),
        e @ (SessionError::Replay { .. } | SessionError::OutOfTurn { .. }) => e.to_string(),
    })
}

#[cfg(test)]
#[allow(clippy::pedantic)]
mod tests {
    use super::*;

    #[test]
    fn the_menu_lists_every_campaign_level_in_order() {
        let campaign = Level::campaign();
        let entries = level_entries(&campaign);
        assert_eq!(entries.len(), cl_level::CAMPAIGN_LEN);
        for (i, (e, c)) in entries.iter().zip(&campaign).enumerate() {
            assert_eq!(e.index, i);
            assert_eq!(e.title, c.title);
            assert_eq!(e.difficulty, c.difficulty.label());
        }
        assert_eq!(entries[0].title, "Quiet Shore");
    }

    #[test]
    fn every_campaign_level_starts_a_match_on_its_own_world() {
        let campaign = Level::campaign();
        for c in &campaign {
            let session = start_match(&campaign, &LevelChoice::Campaign(c.index))
                .unwrap_or_else(|e| panic!("level {}: {e}", c.index + 1));
            assert_eq!(session.level(), &c.level, "level {}", c.index + 1);
            // The planet is rebuilt from these two, so they must describe the same sphere.
            let world = session.snapshot();
            assert_eq!(world.frequency, c.level.frequency, "level {}", c.index + 1);
            assert_eq!(world.seed, c.level.seed, "level {}", c.index + 1);
            assert_eq!(
                world.tiles.len(),
                session.board().len(),
                "level {}",
                c.index + 1
            );
        }
    }

    #[test]
    fn a_campaign_index_past_the_end_is_refused() {
        let campaign = Level::campaign();
        let e = start_match(&campaign, &LevelChoice::Campaign(campaign.len())).err();
        assert_eq!(e.as_deref(), Some("no campaign level 11"));
    }

    #[test]
    fn a_valid_custom_level_starts_a_match() {
        let text = "CL1;n=4;seed=7;players=2;tiles=7LCR,8LCY";
        let session = start_match(&[], &LevelChoice::Custom(text.to_owned()))
            .unwrap_or_else(|e| panic!("{text}: {e}"));
        assert_eq!(session.level(), &Level::parse(text).expect("valid"));
    }

    #[test]
    fn an_invalid_custom_level_shows_the_level_error_unwrapped() {
        for (text, field) in [
            ("hello", "version"),
            ("CL1;n=99", "n"),
            ("CL1;n=8;bogus=1", "bogus"),
            ("CL1;n=8;tiles=12LL", "tiles"),
            ("CL1;n=4;tiles=5LC", "tiles"),
        ] {
            let message = start_match(&[], &LevelChoice::Custom(text.to_owned()))
                .err()
                .unwrap_or_else(|| panic!("{text} should be refused"));
            let expected = Level::parse(text)
                .and_then(|l| l.to_snapshot().map(|_| ()))
                .expect_err(text)
                .to_string();
            assert_eq!(message, expected, "{text}");
            assert!(message.contains(field), "{text}: {message}");
            assert!(!message.starts_with("level: "), "{text}: {message}");
        }
    }
}
