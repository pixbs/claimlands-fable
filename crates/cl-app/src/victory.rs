//! The victory screen's view model: a decided match as the `cl_ui::VictoryInfo` the panel draws
//! (R-STAT-01), and a scripted match that reaches a real victory so the panel can be opened on the
//! web build before the game loop exists (`?victory`).

use cl_level::{CampaignLevel, Level};
use cl_model::{Faction, TileId, hex_rgb};
use cl_rules::{Command, Event, GameState, Stats, VictoryRule};
use cl_scenery::FACTION_TINTS;
use cl_session::Session;
use cl_ui::{FactionTally, LevelChoice, NextStep, VictoryCondition, VictoryInfo};

use crate::progress::campaign_index;

/// Whether `events` end the match: `apply` emits `Victory` as the last event of the deciding
/// `EndTurn` (R-VIC-01/02).
pub fn decides(events: &[Event]) -> bool {
    events.iter().any(|e| matches!(e, Event::Victory { .. }))
}

/// What the victory screen shows for `state`, or `None` while the match runs.
///
/// Every field of [`Stats`] is destructured by name, so adding a statistic fails to compile here
/// until the screen shows it. The table lists every faction in play and every faction a statistic
/// names, in turn order, with zero where a statistic has no entry.
///
/// The winning rule is read off the final state: R-VIC-01 is checked before R-VIC-02 and the state
/// is frozen once won, so the match was won by R-VIC-01 exactly when the winner is the only faction
/// in play still owning a capital.
pub fn victory_info(state: &GameState) -> Option<VictoryInfo> {
    let winner = state.winner?;
    let Stats {
        turns,
        killed,
        lost,
        all_time_gold,
    } = &state.stats;
    let condition = if state.living_factions() == [winner] {
        VictoryCondition::LastCapital
    } else {
        let VictoryRule::Majority { percent, turns } = state.settings.victory;
        VictoryCondition::Majority { percent, turns }
    };
    let mut factions: Vec<Faction> = state
        .settings
        .factions
        .iter()
        .chain(killed.keys())
        .chain(lost.keys())
        .chain(all_time_gold.keys())
        .chain([&winner])
        .copied()
        .collect();
    factions.sort_unstable();
    factions.dedup();
    let factions = factions
        .into_iter()
        .map(|faction| FactionTally {
            faction,
            tint: hex_rgb(FACTION_TINTS[faction.index()]),
            killed: killed.get(&faction).copied().unwrap_or(0),
            lost: lost.get(&faction).copied().unwrap_or(0),
            gold: all_time_gold.get(&faction).copied().unwrap_or(0),
        })
        .collect();
    Some(VictoryInfo {
        winner,
        condition,
        turns: *turns,
        factions,
        next: None,
    })
}

/// The step the victory screen offers for the decided `session`, with the level its button
/// starts (`docs/design/menus.md`, *Campaign progress*):
///
/// - a human won a level of `campaign` that is not the last: `NEXT LEVEL`, the following one;
/// - the humans lost (every level has one, `cl-level` checks it): `RETRY`, the same level, a
///   campaign level by its index and any other by its canonical string;
/// - otherwise (the last campaign level or a custom level won, the match still running):
///   nothing.
pub fn next_step(campaign: &[CampaignLevel], session: &Session) -> Option<(NextStep, LevelChoice)> {
    let winner = session.state().winner?;
    let level = session.level();
    let index = campaign_index(campaign, level);
    if level.humans.contains(&winner) {
        let next = index? + 1;
        campaign
            .iter()
            .any(|c| c.index == next)
            .then_some((NextStep::NextLevel, LevelChoice::Campaign(next)))
    } else {
        let again = index.map_or_else(
            || LevelChoice::Custom(level.to_string()),
            LevelChoice::Campaign,
        );
        Some((NextStep::Retry, again))
    }
}

/// The scripted match on an all-sea `n = 8` planet: Red's capital on tile 0 with a warrior beside
/// it on tile 1, and Yellow's lone capital on tile 2, next to the warrior, with a pawn on it. Both
/// sides are human, so nothing but the script moves.
pub const SCRIPTED_LEVEL: &str = "CL1;n=8;seed=0;human=RY;tiles=0LCR,1LRw,2LCYp";

/// Plays [`SCRIPTED_LEVEL`] to Red's R-VIC-01 victory: one quiet round, then Red's warrior takes
/// Yellow's capital and its pawn, which dissolves Yellow's only territory, and Red's `EndTurn`
/// finds no rival capital. Returns the session and the deciding `EndTurn`'s events.
pub fn scripted_victory() -> (Session, Vec<Event>) {
    let level = Level::parse(SCRIPTED_LEVEL).expect("the scripted level parses");
    let mut session = Session::start(level).expect("the scripted level starts");
    let script = [
        Command::EndTurn,
        Command::EndTurn,
        Command::MoveUnit {
            from: TileId(1),
            to: TileId(2),
        },
    ];
    for command in script {
        session
            .apply(command)
            .expect("the scripted match plays as written");
    }
    let events = session
        .apply(Command::EndTurn)
        .expect("the scripted match ends its turn");
    (session, events)
}

/// Whether a page's query string (`location.search`, with or without its `?`) asks for the
/// scripted victory: a `victory` key, with or without a value.
pub fn asks_for_scripted_victory(query: &str) -> bool {
    query
        .trim_start_matches('?')
        .split('&')
        .any(|pair| pair.split('=').next() == Some("victory"))
}

#[cfg(test)]
#[allow(clippy::pedantic)]
mod tests {
    use std::collections::BTreeMap;

    use cl_model::{Cover, GraphBoard, TileState, WorldSnapshot};
    use cl_rules::{Settings, apply};

    use super::*;

    /// A decided state on the seven-tile flower with the given statistics.
    fn decided(stats: Stats) -> GameState {
        let world = WorldSnapshot {
            frequency: 2,
            seed: 0,
            tiles: vec![TileState::land(); 7],
        };
        let settings = Settings {
            factions: vec![Faction::Red, Faction::Yellow],
            ..Settings::default()
        };
        let mut state = GameState::new(&world, settings, 1);
        state.stats = stats;
        state.winner = Some(Faction::Yellow);
        state
    }

    #[test]
    fn r_stat_01_every_statistic_reaches_the_screen() {
        // Distinct values per field and faction, so a value shown in the wrong place fails too.
        let stats = Stats {
            turns: 23,
            killed: BTreeMap::from([(Faction::Red, 101), (Faction::Yellow, 102)]),
            lost: BTreeMap::from([(Faction::Red, 201), (Faction::Yellow, 202)]),
            all_time_gold: BTreeMap::from([(Faction::Red, 301), (Faction::Yellow, -302)]),
        };
        let info = victory_info(&decided(stats.clone())).expect("the state is decided");
        // The same exhaustive destructuring as the view model: a new field fails to compile here
        // until this test checks it.
        let Stats {
            turns,
            killed,
            lost,
            all_time_gold,
        } = stats;
        assert_eq!(info.turns, turns);
        for tally in &info.factions {
            let f = tally.faction;
            assert_eq!(tally.killed, killed[&f], "killed of {f:?}");
            assert_eq!(tally.lost, lost[&f], "lost of {f:?}");
            assert_eq!(tally.gold, all_time_gold[&f], "gold of {f:?}");
            assert_eq!(tally.tint, hex_rgb(FACTION_TINTS[f.index()]), "{f:?}");
        }
        assert_eq!(
            info.factions.iter().map(|t| t.faction).collect::<Vec<_>>(),
            [Faction::Red, Faction::Yellow]
        );
    }

    #[test]
    fn r_stat_01_factions_without_entries_show_zero_and_named_ones_are_never_dropped() {
        // Green is not in play but a statistic names it; Yellow has no entry anywhere.
        let stats = Stats {
            turns: 0,
            killed: BTreeMap::from([(Faction::Green, 4)]),
            lost: BTreeMap::new(),
            all_time_gold: BTreeMap::from([(Faction::Red, 9)]),
        };
        let info = victory_info(&decided(stats)).unwrap();
        let rows: Vec<_> = info
            .factions
            .iter()
            .map(|t| (t.faction, t.killed, t.lost, t.gold))
            .collect();
        assert_eq!(
            rows,
            [
                (Faction::Red, 0, 0, 9),
                (Faction::Yellow, 0, 0, 0),
                (Faction::Green, 4, 0, 0),
            ]
        );
    }

    #[test]
    fn a_running_match_has_no_victory_screen() {
        let mut state = decided(Stats::default());
        state.winner = None;
        assert_eq!(victory_info(&state), None);
        assert!(!decides(&[Event::TurnStarted {
            faction: Faction::Red,
            turn: 1
        }]));
    }

    #[test]
    fn r_vic_01_the_scripted_match_is_won_by_the_last_capital() {
        let (session, events) = scripted_victory();
        assert!(decides(&events), "{events:?}");
        assert_eq!(
            events.last(),
            Some(&Event::Victory {
                faction: Faction::Red
            })
        );
        let info = victory_info(session.state()).expect("the match is decided");
        assert_eq!(info.winner, Faction::Red);
        assert_eq!(info.condition, VictoryCondition::LastCapital);
        // One quiet round, then Red's winning `EndTurn`: with Yellow out, Red alone is the turn
        // order, so its turn completes the second round (R-STAT-01).
        assert_eq!(info.turns, 2);
        let red = info.factions[0];
        let yellow = info.factions[1];
        assert_eq!((red.faction, red.killed, red.lost), (Faction::Red, 1, 0));
        assert_eq!(
            (yellow.faction, yellow.killed, yellow.lost),
            (Faction::Yellow, 0, 1)
        );
        assert!(red.gold > 0, "Red's capital paid income twice: {red:?}");
        assert_eq!(info.factions.len(), 2);
    }

    #[test]
    fn r_vic_02_a_majority_win_names_the_level_s_rule() {
        let world = WorldSnapshot {
            frequency: 2,
            seed: 0,
            tiles: vec![TileState::land(); 7],
        };
        let settings = Settings {
            factions: vec![Faction::Red, Faction::Yellow],
            victory: VictoryRule::Majority {
                percent: 70,
                turns: 1,
            },
            ..Settings::default()
        };
        let mut state = GameState::new(&world, settings, 1);
        // Red owns 5 of 7 tiles (71 %), Yellow keeps a capital, so R-VIC-01 does not apply.
        for t in 0..5 {
            state.tile_mut(TileId(t)).owner = Some(Faction::Red);
        }
        for (t, f) in [(0, Faction::Red), (6, Faction::Yellow)] {
            let tile = state.tile_mut(TileId(t));
            tile.owner = Some(f);
            tile.cover = Cover::Capital;
            tile.capital_born = Some(0);
            state.treasuries.insert(TileId(t), Default::default());
        }
        let events = apply(&mut state, &GraphBoard::flower(), Command::EndTurn).unwrap();
        assert!(decides(&events), "{events:?}");
        let info = victory_info(&state).unwrap();
        assert_eq!(info.winner, Faction::Red);
        assert_eq!(
            info.condition,
            VictoryCondition::Majority {
                percent: 70,
                turns: 1
            }
        );
    }

    #[test]
    fn next_step_follows_who_won_and_where_the_level_stands() {
        use crate::test_levels::{LOSABLE, WINNABLE, campaign_of, decided};
        let won = decided(WINNABLE);
        let lost = decided(LOSABLE);
        let campaign = campaign_of(&[WINNABLE, LOSABLE]);
        assert_eq!(
            next_step(&campaign, &won),
            Some((NextStep::NextLevel, LevelChoice::Campaign(1)))
        );
        assert_eq!(
            next_step(&campaign, &lost),
            Some((NextStep::Retry, LevelChoice::Campaign(1)))
        );
        // Won on the last level: nothing further.
        let reversed = campaign_of(&[LOSABLE, WINNABLE]);
        assert_eq!(next_step(&reversed, &won), None);
        // Not in the campaign: no next level after a win, a retry by string after a loss.
        assert_eq!(next_step(&[], &won), None);
        assert_eq!(
            next_step(&[], &lost),
            Some((
                NextStep::Retry,
                LevelChoice::Custom(lost.level().to_string())
            ))
        );
        // Still running: nothing.
        let running = Session::start(Level::parse(WINNABLE).unwrap()).unwrap();
        assert_eq!(next_step(&campaign, &running), None);
    }

    #[test]
    fn only_a_victory_key_asks_for_the_scripted_match() {
        for yes in [
            "?victory",
            "victory",
            "?a=1&victory",
            "?victory=1&b",
            "?x&victory=",
        ] {
            assert!(asks_for_scripted_victory(yes), "{yes}");
        }
        for no in [
            "",
            "?",
            "?victoryx",
            "?a=victory",
            "?no-victory",
            "?xvictory=1",
        ] {
            assert!(!asks_for_scripted_victory(no), "{no}");
        }
    }
}
