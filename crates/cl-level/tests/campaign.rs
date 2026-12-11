//! The campaign levels (`docs/design/level-format.md`, campaign): every file is one canonical line,
//! builds a playable world, and the difficulty curve of `docs/design/ai.md` holds.
#![allow(clippy::pedantic)]

use std::collections::{BTreeSet, VecDeque};

use cl_hexsphere::HexSphere;
use cl_level::{CAMPAIGN_LEN, CampaignLevel, Difficulty, Level};
use cl_model::{Board, Cover, Faction, TileId, WorldSnapshot};

/// Fewest walkable steps between two capitals: at least three free tiles between the starting
/// territories on any land path, so no faction meets another before its first expansion turns.
const MIN_CAPITAL_DISTANCE: u32 = 6;
/// Fewest land tiles a faction must reach before every rival (its share of the landmass).
const MIN_LAND_PER_FACTION: usize = 40;
/// The smallest share must be at least this percentage of the largest, so no start is favoured.
const MIN_SHARE_PERCENT: usize = 75;
/// Tiles of a starting territory: the capital and its six neighbours.
const START_TILES: usize = 7;

fn campaign() -> Vec<CampaignLevel> {
    let levels = Level::campaign();
    assert_eq!(levels.len(), CAMPAIGN_LEN);
    levels
}

fn capitals(world: &WorldSnapshot) -> Vec<(TileId, Faction)> {
    world
        .tiles
        .iter()
        .enumerate()
        .filter(|(_, t)| t.cover == Cover::Capital)
        .map(|(i, t)| {
            (
                TileId(i as u32),
                t.owner.expect("validated capital has an owner"),
            )
        })
        .collect()
}

/// Whether a pawn can walk onto the tile: land without a town (R-UNIT-05). Unowned towns are walls
/// for a starting faction until it has warriors (R-UNIT-06), so they count as such for every
/// distance and share below.
fn walkable(world: &WorldSnapshot, t: TileId) -> bool {
    let tile = world.tile(t);
    tile.terrain.is_land() && tile.cover != Cover::Town
}

/// Steps from `from` to every tile over walkable land only; `u32::MAX` where no such path exists.
fn land_distances(sphere: &HexSphere, world: &WorldSnapshot, from: TileId) -> Vec<u32> {
    let mut dist = vec![u32::MAX; sphere.len()];
    let mut queue = VecDeque::from([from]);
    dist[from.index()] = 0;
    while let Some(a) = queue.pop_front() {
        for &b in sphere.neighbors(a) {
            if walkable(world, b) && dist[b.index()] == u32::MAX {
                dist[b.index()] = dist[a.index()] + 1;
                queue.push_back(b);
            }
        }
    }
    dist
}

#[test]
fn campaign_lists_ten_named_levels_in_order() {
    let levels = campaign();
    assert_eq!(CAMPAIGN_LEN, 10);
    let mut titles = BTreeSet::new();
    let mut seeds = BTreeSet::new();
    for (i, c) in levels.iter().enumerate() {
        assert_eq!(c.index, i);
        assert_eq!(Some(c.title.clone()), c.level.title(), "level {i}");
        assert!(
            !c.title.is_empty() && !c.title.contains('_'),
            "{:?}",
            c.title
        );
        assert_eq!(Some(c.difficulty), c.level.difficulty(), "level {i}");
        assert!(
            titles.insert(c.title.clone()),
            "duplicate title {:?}",
            c.title
        );
        assert!(
            seeds.insert(c.level.seed),
            "duplicate seed {}",
            c.level.seed
        );
        assert!(
            c.level.seed != 0,
            "{}: campaign worlds are generated",
            c.title
        );
    }
}

#[test]
fn level_files_are_single_canonical_lines_in_campaign_order() {
    let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("levels");
    let mut files: Vec<_> = std::fs::read_dir(&dir)
        .unwrap()
        .map(|e| e.unwrap().path())
        .collect();
    files.sort();
    assert_eq!(files.len(), CAMPAIGN_LEN, "{files:?}");
    for (path, c) in files.iter().zip(campaign()) {
        let text = std::fs::read_to_string(path).unwrap();
        let name = path.file_name().unwrap().to_string_lossy().into_owned();
        assert_eq!(
            text,
            format!("{}\n", c.level),
            "{name} must hold the canonical line"
        );
        let slug = c.title.to_lowercase().replace(' ', "-");
        assert_eq!(name, format!("{:02}-{slug}.level", c.index + 1));
        assert_eq!(Level::parse(&text).unwrap(), c.level, "{name} round trip");
    }
}

#[test]
fn every_level_starts_with_one_capital_per_faction_and_a_human_red() {
    for c in campaign() {
        let world = c.level.to_snapshot().unwrap();
        world.validate().unwrap();
        assert_eq!(
            world,
            c.level.to_snapshot().unwrap(),
            "{}: deterministic",
            c.title
        );
        let caps = capitals(&world);
        let owners: Vec<Faction> = caps.iter().map(|&(_, f)| f).collect();
        let mut sorted = owners.clone();
        sorted.sort();
        sorted.dedup();
        assert_eq!(sorted, c.level.factions(), "{}: capitals {caps:?}", c.title);
        assert_eq!(owners.len(), sorted.len(), "{}: one capital each", c.title);
        assert_eq!(c.level.humans, [Faction::Red], "{}", c.title);
        for f in c.level.factions().into_iter().skip(1) {
            assert!(
                c.level.ai.iter().any(|a| a.faction == f),
                "{}: AI {f:?} profile is written out",
                c.title
            );
        }
    }
}

#[test]
fn every_level_has_a_fair_playable_map() {
    for c in campaign() {
        let world = c.level.to_snapshot().unwrap();
        let sphere = HexSphere::build(c.level.frequency);
        let caps = capitals(&world);
        let name = &c.title;

        // Equal starts: a hexagonal capital ringed by six owned empty land tiles, nothing else
        // owned, no units.
        let owned = world.tiles.iter().filter(|t| t.owner.is_some()).count();
        assert_eq!(owned, START_TILES * caps.len(), "{name}: owned tiles");
        assert!(
            world.tiles.iter().all(|t| t.unit.is_none()),
            "{name}: units"
        );
        for &(cap, f) in &caps {
            assert!(world.tile(cap).terrain.is_land(), "{name}: capital {cap:?}");
            let ring = sphere.neighbors(cap);
            assert_eq!(
                ring.len(),
                START_TILES - 1,
                "{name}: capital {cap:?} on a pentagon"
            );
            for &t in ring {
                let tile = world.tile(t);
                assert!(
                    tile.terrain.is_land(),
                    "{name}: {t:?} next to {cap:?} is sea"
                );
                assert_eq!(tile.cover, Cover::None, "{name}: {t:?} next to {cap:?}");
                assert_eq!(tile.owner, Some(f), "{name}: {t:?} next to {cap:?}");
            }
        }

        // One landmass, capitals apart, and a fair share of land each.
        let dist: Vec<Vec<u32>> = caps
            .iter()
            .map(|&(cap, _)| land_distances(&sphere, &world, cap))
            .collect();
        for (i, &(a, _)) in caps.iter().enumerate() {
            for (j, &(b, _)) in caps.iter().enumerate().skip(i + 1) {
                let d = dist[i][b.index()];
                assert!(d != u32::MAX, "{name}: no land path {a:?}-{b:?}");
                assert!(
                    d >= MIN_CAPITAL_DISTANCE,
                    "{name}: {a:?}-{b:?} only {d} apart"
                );
                assert_eq!(d, dist[j][a.index()]);
            }
        }
        let mut share = vec![0usize; caps.len()];
        let mut fields = vec![0usize; caps.len()];
        for t in 0..world.tiles.len() {
            let d: Vec<u32> = dist.iter().map(|row| row[t]).collect();
            let nearest = *d.iter().min().unwrap();
            if nearest != u32::MAX && d.iter().filter(|&&x| x == nearest).count() == 1 {
                let who = d.iter().position(|&x| x == nearest).unwrap();
                share[who] += 1;
                if world.tiles[t].cover == Cover::Field {
                    fields[who] += 1;
                }
            }
        }
        let (least, most) = (*share.iter().min().unwrap(), *share.iter().max().unwrap());
        assert!(least >= MIN_LAND_PER_FACTION, "{name}: shares {share:?}");
        assert!(
            least * 100 >= most * MIN_SHARE_PERCENT,
            "{name}: shares {share:?}"
        );
        // The human starts no poorer than any rival: no AI's share holds more fields (R-ECO-03).
        let red = caps.iter().position(|&(_, f)| f == Faction::Red).unwrap();
        assert!(
            fields.iter().all(|&x| x <= fields[red]),
            "{name}: fields per share {fields:?}, Red is {red}"
        );
    }
}

#[test]
fn difficulty_ramp_is_monotone() {
    let levels = campaign();
    // (players, highest intelligence, highest hostility) per level.
    let knobs: Vec<(u8, u8, u8)> = levels
        .iter()
        .map(|c| {
            let ai: Vec<_> = c
                .level
                .factions()
                .into_iter()
                .filter_map(|f| c.level.ai_for(f))
                .collect();
            (
                c.level.players,
                ai.iter().map(|a| a.intelligence).max().unwrap(),
                ai.iter().map(|a| a.hostility).max().unwrap(),
            )
        })
        .collect();
    for (pair, w) in levels.windows(2).zip(knobs.windows(2)) {
        let (a, b) = (w[0], w[1]);
        let names = (&pair[0].title, &pair[1].title);
        assert!(
            b.0 >= a.0 && b.1 >= a.1 && b.2 >= a.2,
            "{names:?}: {a:?} -> {b:?}"
        );
        assert!(b != a, "{names:?}: each level raises a knob");
        assert!(pair[1].difficulty >= pair[0].difficulty, "{names:?}");
    }
    for (c, &(_, intelligence, hostility)) in levels.iter().zip(&knobs) {
        // Every AI of a level shares one profile, so the knobs describe all of them.
        assert!(
            c.level
                .ai
                .iter()
                .all(|a| (a.intelligence, a.hostility) == (intelligence, hostility)),
            "{}",
            c.title
        );
        // Intelligence rises before hostility; the first levels are tier 1 at hostility 20–40.
        if intelligence < 3 {
            assert!(hostility <= 40, "{}: hostility {hostility}", c.title);
        }
        if intelligence == 1 {
            assert!((20..=40).contains(&hostility), "{}", c.title);
        }
    }
    assert_eq!(knobs.first().map(|k| (k.0, k.1)), Some((2, 1)));
    assert_eq!(knobs.last().map(|k| k.0), Some(4));
    assert_eq!(levels[0].difficulty, Difficulty::Easy);
    assert_eq!(levels[CAMPAIGN_LEN - 1].difficulty, Difficulty::Brutal);
    let seen: BTreeSet<_> = levels.iter().map(|c| c.difficulty).collect();
    assert_eq!(seen.len(), Difficulty::ALL.len(), "every label appears");
}
