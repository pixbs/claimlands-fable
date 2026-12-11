//! The example match behind the replay viewer's SAMPLE button, played on the planet the app opens
//! with, so a recording is at hand before the game can produce one of its own.
//!
//! The AI tiers are still passive (`cl-ai` ends every turn), so both sides follow a script instead:
//! each turn a faction tries a field, then a town, on the first of its tiles that takes one,
//! recruits a pawn on the first tile that takes it, and walks its first unit that can move as far
//! as it may, claiming a tile, so autoplay shows units on the move. The rules decide what goes
//! through, so the match stays legal as they change.

use cl_hexsphere::HexSphere;
use cl_level::Level;
use cl_model::{Faction, TileId};
use cl_rules::{Command, reachable};
use cl_session::{Recording, Session};

/// Hex-sphere frequency of the opening planet.
pub const FREQUENCY: u8 = 8;
/// World seed of the opening planet: the prototype's default for its frequency, `n * 7919`.
pub const SEED: u32 = FREQUENCY as u32 * 7919;
/// Full rounds the sample plays: every kind of change the script makes shows more than once, and
/// the walking units cross their territories and back.
const ROUNDS: u32 = 6;
/// Builds one faction makes per turn at most, so the changes arrive one at a time.
const BUILDS_PER_TURN: usize = 2;

/// The level the sample plays: the opening planet with Red and Yellow capitals as far apart as
/// its land allows, each with its ring of neighbours.
pub fn level(sphere: &HexSphere) -> String {
    let base = format!("CL1;n={FREQUENCY};seed={SEED};players=2;human=RY");
    let world = Level::parse(&base)
        .and_then(|l| l.to_snapshot())
        .expect("the opening planet is a valid level");
    let land = |t: TileId| world.tiles[t.index()].terrain.is_land();
    // A capital needs its whole ring on land, so the territory is whole from the first turn.
    let inland: Vec<usize> = (0..sphere.len())
        .filter(|&i| land(TileId(i as u32)) && sphere.tiles[i].neighbors.iter().all(|&n| land(n)))
        .collect();
    let red = *inland.first().expect("the opening planet has inland tiles");
    let centre = |i: usize| sphere.tiles[i].center;
    let dot = |a: usize, b: usize| {
        let (p, q) = (centre(a), centre(b));
        p[0] * q[0] + p[1] * q[1] + p[2] * q[2]
    };
    // The smallest dot product is the largest angle between the two capitals; ties go to the
    // lower id, so the choice is deterministic.
    let yellow = inland
        .iter()
        .copied()
        .min_by(|&a, &b| dot(red, a).total_cmp(&dot(red, b)).then(a.cmp(&b)))
        .expect("the opening planet has inland tiles");
    let mut entries = Vec::new();
    for (capital, f) in [(red, Faction::Red), (yellow, Faction::Yellow)] {
        entries.push(format!("{capital}C{}", f.letter()));
        for n in &sphere.tiles[capital].neighbors {
            entries.push(format!("{}E{}", n.0, f.letter()));
        }
    }
    format!("{base};tiles={}", entries.join(","))
}

/// The tiles `faction` owns, in id order.
fn owned(session: &Session, faction: Faction) -> Vec<TileId> {
    (0..session.state().tiles.len())
        .map(|i| TileId(i as u32))
        .filter(|&t| session.state().tile(t).owner == Some(faction))
        .collect()
}

/// The first unit of `faction`, in tile order, that can move, with its farthest destination (the
/// lowest id among the farthest).
fn farthest_move(session: &Session, faction: Faction) -> Option<(TileId, TileId)> {
    let state = session.state();
    owned(session, faction).into_iter().find_map(|from| {
        let (to, _) = reachable(state, session.board(), from)
            .into_iter()
            .max_by_key(|&(t, steps)| (steps, std::cmp::Reverse(t)))?;
        Some((from, to))
    })
}

/// The sample match, played to the end of its last round.
pub fn recording() -> Recording {
    let sphere = HexSphere::build(FREQUENCY);
    let level = Level::parse(&level(&sphere)).expect("the sample level parses");
    let mut session = Session::start(level).expect("the sample level starts");
    for _ in 0..ROUNDS {
        for faction in [Faction::Red, Faction::Yellow] {
            debug_assert_eq!(session.state().current, faction);
            let mut built = 0;
            for at in owned(&session, faction) {
                if built == BUILDS_PER_TURN {
                    break;
                }
                // A refused command changes nothing and is not logged.
                if session.apply(Command::BuildField { at }).is_ok()
                    || session.apply(Command::BuildTown { at }).is_ok()
                {
                    built += 1;
                }
            }
            for at in owned(&session, faction) {
                if session.apply(Command::RecruitPawn { at }).is_ok() {
                    break;
                }
            }
            if let Some((from, to)) = farthest_move(&session, faction) {
                session
                    .apply(Command::MoveUnit { from, to })
                    .expect("a listed destination is legal");
            }
            session
                .apply(Command::EndTurn)
                .expect("ending a turn is always legal");
        }
    }
    session.recording()
}

#[cfg(test)]
#[allow(clippy::pedantic)]
mod tests {
    use cl_session::Replay;

    use super::*;

    #[test]
    fn r_stat_02_the_sample_replays_and_builds_something_for_both_sides() {
        let rec = recording();
        let replay = Replay::load(rec.clone()).expect("the sample replays");
        assert_eq!(
            rec.commands
                .iter()
                .filter(|(_, c)| *c == Command::EndTurn)
                .count(),
            2 * ROUNDS as usize
        );
        for f in [Faction::Red, Faction::Yellow] {
            let did = |pred: &dyn Fn(Command) -> bool| {
                rec.commands.iter().any(|&(g, c)| g == f && pred(c))
            };
            assert!(
                did(&|c| matches!(c, Command::BuildField { .. } | Command::BuildTown { .. })),
                "{f:?} built nothing in {rec}"
            );
            assert!(
                did(&|c| matches!(c, Command::RecruitPawn { .. })),
                "{f:?} recruited nothing in {rec}"
            );
            assert!(
                did(&|c| matches!(c, Command::MoveUnit { .. })),
                "{f:?} moved nothing in {rec}"
            );
        }
        assert_eq!(replay.position(), 0);
        // The text the viewer copies loads back as the same match.
        assert_eq!(Recording::parse(&rec.to_string()), Ok(rec));
    }

    #[test]
    fn the_sample_is_played_on_the_opening_planet() {
        let sphere = HexSphere::build(FREQUENCY);
        let level = Level::parse(&level(&sphere)).unwrap();
        let opening = cl_worldgen::generate_world(FREQUENCY, SEED);
        let sample = level.to_snapshot().unwrap();
        for (i, (a, b)) in opening.tiles.iter().zip(&sample.tiles).enumerate() {
            assert_eq!(a.terrain, b.terrain, "terrain of tile {i}");
        }
    }
}
