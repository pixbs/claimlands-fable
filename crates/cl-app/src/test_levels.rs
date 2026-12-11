//! Small decided matches for the progress and victory-screen tests.

use cl_level::{CampaignLevel, Level};
use cl_rules::Command;
use cl_session::Session;

/// Red (human) wins on its first `EndTurn`: it holds over half the land of a two-faction level
/// whose majority rule asks for one turn.
pub const WINNABLE: &str = "CL1;name=Won;n=2;seed=0;players=2;human=R;ai=Y:h0,i0;\
                            victory=majority:50,1;tiles=0-6L,0-3N,0CR,1-3ER,5CY,4EY,6EY";
/// The same world, where Yellow, the computer, holds the majority and wins.
pub const LOSABLE: &str = "CL1;name=Lost;n=2;seed=0;players=2;human=R;ai=Y:h0,i0;\
                           victory=majority:50,1;tiles=0-6L,0-3N,0CR,1ER,5CY,2-4EY,6EY";

/// A campaign of `lines`, in order.
pub fn campaign_of(lines: &[&str]) -> Vec<CampaignLevel> {
    lines
        .iter()
        .enumerate()
        .map(|(index, line)| {
            let level = Level::parse(line).expect("a test level parses");
            CampaignLevel {
                index,
                title: level.title().unwrap_or_default(),
                difficulty: level.difficulty().expect("a test level has an opponent"),
                level,
            }
        })
        .collect()
}

/// A session of `line` played to its end: Red ends its turn, then the computer plays until the
/// match is decided.
pub fn decided(line: &str) -> Session {
    let mut s = Session::start(Level::parse(line).expect("a test level parses"))
        .expect("a test level starts");
    s.apply(Command::EndTurn).expect("Red ends its turn");
    while s.state().winner.is_none() {
        s.play_ai().expect("the computer plays");
    }
    s
}
