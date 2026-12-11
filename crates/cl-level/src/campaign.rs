//! The campaign: ten levels from a calm two-player start to a hostile four-player finish
//! (`docs/design/ai.md`, campaign curve). Each level is one line in `crates/cl-level/levels/`,
//! compiled into the binary so the web and mobile builds need no file access.

use std::fmt;

use serde::{Deserialize, Serialize};

use crate::Level;

/// The campaign's level lines in play order. Each file holds one canonical line; the tests in
/// `crates/cl-level/tests/campaign.rs` check that it parses, round-trips, builds a playable world
/// and keeps the difficulty curve.
const LINES: [&str; 10] = [
    include_str!("../levels/01-quiet-shore.level"),
    include_str!("../levels/02-green-hills.level"),
    include_str!("../levels/03-two-rivers.level"),
    include_str!("../levels/04-salt-marsh.level"),
    include_str!("../levels/05-three-crowns.level"),
    include_str!("../levels/06-iron-coast.level"),
    include_str!("../levels/07-broken-isles.level"),
    include_str!("../levels/08-four-winds.level"),
    include_str!("../levels/09-red-tide.level"),
    include_str!("../levels/10-last-stand.level"),
];

/// Number of campaign levels.
pub const CAMPAIGN_LEN: usize = LINES.len();

/// Hostility from which an opponent at the top intelligence tier counts as [`Difficulty::Brutal`]:
/// the upper half of the scale, where attacks outweigh expansion (`docs/design/ai.md`, hostility).
const BRUTAL_HOSTILITY: u8 = 60;

/// Label shown next to a level in menus, derived from its strongest AI opponent.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub enum Difficulty {
    /// Strongest opponent plays at intelligence 0 or 1.
    Easy,
    /// Strongest opponent plays at intelligence 2.
    Normal,
    /// An opponent plays at intelligence 3, every opponent below hostility 60.
    Hard,
    /// An opponent plays at intelligence 3 and some opponent at hostility 60 or more.
    Brutal,
}

impl Difficulty {
    /// Every label, easiest first.
    pub const ALL: [Difficulty; 4] = [
        Difficulty::Easy,
        Difficulty::Normal,
        Difficulty::Hard,
        Difficulty::Brutal,
    ];

    /// Label for opponents whose highest intelligence and highest hostility are given.
    pub fn from_opponents(max_intelligence: u8, max_hostility: u8) -> Difficulty {
        match max_intelligence {
            0 | 1 => Difficulty::Easy,
            2 => Difficulty::Normal,
            _ if max_hostility < BRUTAL_HOSTILITY => Difficulty::Hard,
            _ => Difficulty::Brutal,
        }
    }

    /// English label for menus.
    pub fn label(self) -> &'static str {
        match self {
            Difficulty::Easy => "Easy",
            Difficulty::Normal => "Normal",
            Difficulty::Hard => "Hard",
            Difficulty::Brutal => "Brutal",
        }
    }
}

impl fmt::Display for Difficulty {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.label())
    }
}

/// One campaign level with what a level list shows.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CampaignLevel {
    /// Position in the campaign, `0..CAMPAIGN_LEN`; the menu shows `index + 1`.
    pub index: usize,
    /// Menu title: the level's `name` with `_` shown as a space.
    pub title: String,
    /// Label of the strongest opponent.
    pub difficulty: Difficulty,
    /// The parsed level, ready for `Session::start`.
    pub level: Level,
}

impl Level {
    /// The campaign levels in play order.
    ///
    /// # Panics
    ///
    /// Never for the shipped files: every line is parsed, named and has an AI opponent, which the
    /// campaign tests check. A panic means a level file was edited without running them.
    pub fn campaign() -> Vec<CampaignLevel> {
        LINES
            .iter()
            .enumerate()
            .map(|(index, line)| {
                let level = Level::parse(line)
                    .unwrap_or_else(|e| panic!("campaign level {} does not parse: {e}", index + 1));
                let title = level
                    .title()
                    .unwrap_or_else(|| panic!("campaign level {} has no name", index + 1));
                let difficulty = level
                    .difficulty()
                    .unwrap_or_else(|| panic!("campaign level {} has no AI opponent", index + 1));
                CampaignLevel {
                    index,
                    title,
                    difficulty,
                    level,
                }
            })
            .collect()
    }

    /// Menu title: `name` with `_` shown as a space; `None` for an unnamed level.
    pub fn title(&self) -> Option<String> {
        self.name.as_ref().map(|n| n.replace('_', " "))
    }

    /// Difficulty label from the strongest AI faction in play (defaults filled in for unlisted
    /// ones); `None` when every faction is human.
    pub fn difficulty(&self) -> Option<Difficulty> {
        let opponents: Vec<_> = self
            .factions()
            .into_iter()
            .filter_map(|f| self.ai_for(f))
            .collect();
        let max_intelligence = opponents.iter().map(|a| a.intelligence).max()?;
        let max_hostility = opponents.iter().map(|a| a.hostility).max()?;
        Some(Difficulty::from_opponents(max_intelligence, max_hostility))
    }
}

#[cfg(test)]
#[allow(clippy::pedantic)]
mod tests {
    use super::*;

    #[test]
    fn labels_follow_intelligence_then_hostility() {
        assert_eq!(Difficulty::from_opponents(0, 100), Difficulty::Easy);
        assert_eq!(Difficulty::from_opponents(1, 100), Difficulty::Easy);
        assert_eq!(Difficulty::from_opponents(2, 0), Difficulty::Normal);
        assert_eq!(Difficulty::from_opponents(2, 100), Difficulty::Normal);
        assert_eq!(Difficulty::from_opponents(3, 0), Difficulty::Hard);
        assert_eq!(
            Difficulty::from_opponents(3, BRUTAL_HOSTILITY - 1),
            Difficulty::Hard
        );
        assert_eq!(
            Difficulty::from_opponents(3, BRUTAL_HOSTILITY),
            Difficulty::Brutal
        );
        assert_eq!(Difficulty::from_opponents(3, 100), Difficulty::Brutal);
    }

    #[test]
    fn labels_are_ordered_easiest_first() {
        assert!(Difficulty::ALL.windows(2).all(|w| w[0] < w[1]));
        let labels: Vec<_> = Difficulty::ALL.iter().map(|d| d.to_string()).collect();
        assert_eq!(labels, ["Easy", "Normal", "Hard", "Brutal"]);
    }

    #[test]
    fn difficulty_uses_the_strongest_opponent_and_ai_defaults() {
        let level = Level::parse("CL1;n=2;players=3;ai=Y:h90,i2;ai=G:h10,i3").unwrap();
        assert_eq!(level.difficulty(), Some(Difficulty::Brutal));
        // Yellow is unlisted, so it plays at the defaults: intelligence 1, hostility 50.
        let level = Level::parse("CL1;n=2;players=2").unwrap();
        assert_eq!(level.difficulty(), Some(Difficulty::Easy));
        let hot_seat = Level::parse("CL1;n=2;players=2;human=RY").unwrap();
        assert_eq!(hot_seat.difficulty(), None);
    }

    #[test]
    fn title_shows_underscores_as_spaces() {
        let level = Level::parse("CL1;name=Quiet_Shore;n=2").unwrap();
        assert_eq!(level.title().as_deref(), Some("Quiet Shore"));
        assert_eq!(Level::parse("CL1;n=2").unwrap().title(), None);
    }
}
