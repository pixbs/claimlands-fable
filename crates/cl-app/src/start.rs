//! From a menu choice to a running match: the campaign rows the menu lists, and the session a
//! chosen level builds. `cl-ui` only names the level; parsing and validation happen here, through
//! `cl-level` and `cl-session`, so the menu accepts exactly what the level editor accepts.

use cl_level::{CampaignLevel, Level};
use cl_session::{Session, SessionError};
use cl_ui::{LevelChoice, LevelEntry};

use crate::progress::Progress;

/// The menu's rows for the campaign, in play order, each marked won when `progress` has it won.
pub(crate) fn level_entries(campaign: &[CampaignLevel], progress: &Progress) -> Vec<LevelEntry> {
    campaign
        .iter()
        .map(|c| LevelEntry {
            index: c.index,
            title: c.title.clone(),
            difficulty: c.difficulty.label().to_owned(),
            won: progress.is_won(c),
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
        e => e.to_string(),
    })
}

#[cfg(test)]
#[allow(clippy::pedantic)]
mod tests {
    use super::*;
    use crate::progress::LevelKey;

    #[test]
    fn the_menu_lists_every_campaign_level_in_order() {
        let campaign = Level::campaign();
        let entries = level_entries(&campaign, &Progress::default());
        assert_eq!(entries.len(), cl_level::CAMPAIGN_LEN);
        for (i, (e, c)) in entries.iter().zip(&campaign).enumerate() {
            assert_eq!(e.index, i);
            assert_eq!(e.title, c.title);
            assert_eq!(e.difficulty, c.difficulty.label());
            assert!(!e.won);
        }
        assert_eq!(entries[0].title, "Quiet Shore");
    }

    #[test]
    fn a_row_is_marked_won_only_for_the_level_as_it_is() {
        let campaign = Level::campaign();
        let mut progress = Progress::default();
        progress.win(LevelKey::of(2, &campaign[2].level));
        // A record of level 5 as it was before an edit: its hash no longer matches.
        progress.win(LevelKey {
            index: 4,
            hash: crate::progress::level_hash(&campaign[4].level) ^ 1,
        });
        let won: Vec<usize> = level_entries(&campaign, &progress)
            .iter()
            .filter(|e| e.won)
            .map(|e| e.index)
            .collect();
        assert_eq!(won, [2]);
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

    #[test]
    fn the_longest_real_level_fits_the_field() {
        // Every tile of the largest planet written out with terrain, cover, owner and unit, and
        // every other key at its longest.
        let n = cl_model::world::MAX_FREQUENCY;
        let tiles: Vec<String> = (0..cl_model::world::tile_count(n))
            .map(|t| format!("{t}LCRk"))
            .collect();
        let text = format!(
            "CL1;name=the_longest-level.name;n={n};seed=4294967295;players=4;human=R;\
             ai=Y:h100,i3;ai=G:h100,i3;ai=B:h100,i3;land=100;forest=100;\
             victory=majority:100,100;tiles={}",
            tiles.join(",")
        );
        assert!(
            text.chars().count() <= cl_ui::menu::MAX_LEVEL_CHARS,
            "{} characters",
            text.len()
        );
        assert!(start_match(&[], &LevelChoice::Custom(text)).is_ok());
    }

    #[test]
    fn noise_in_the_field_is_refused_without_a_panic() {
        // Fragments of real levels strung together at random, so the noise gets past the
        // version and into every key, range and letter check.
        let parts = [
            "CL1",
            ";",
            "=",
            ",",
            "-",
            ":",
            "n=",
            "seed=",
            "players=",
            "human=",
            "ai=",
            "land=",
            "forest=",
            "victory=majority:",
            "tiles=",
            "name=",
            "0",
            "2",
            "12",
            "100",
            "1441",
            "4294967295",
            "99999999999",
            "L",
            "S",
            "C",
            "T",
            "F",
            "R",
            "Y",
            "G",
            "B",
            "N",
            "p",
            "w",
            "k",
            "h",
            "i",
            "é",
            " ",
            "\0",
        ];
        let mut rng = cl_noise::Mulberry32::new(40.0);
        let mut pick = |len: usize| (rng.next_f64() * len as f64) as usize;
        for _ in 0..3000 {
            let mut text = String::from("CL1;n=");
            text.push_str(["2", "4", "12"][pick(3)]);
            for _ in 0..pick(16) {
                text.push_str(parts[pick(parts.len())]);
            }
            // Ok or a message; a panic fails the test.
            let _ = start_match(&[], &LevelChoice::Custom(text));
        }
    }
}
