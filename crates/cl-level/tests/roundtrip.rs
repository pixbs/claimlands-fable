#![allow(clippy::pedantic, clippy::print_stderr, clippy::print_stdout)]
//! Property tests: any valid `Level` serialises to a line that parses back to the same `Level`, no
//! invalid one does, and the parser turns any text into a `Level` or an error, never a panic.

use cl_level::{AiSpec, Level, TileDiff, Victory};
use cl_model::world::tile_count;
use cl_model::{Cover, Faction, Terrain, UnitKind};
use proptest::prelude::*;

fn faction() -> impl Strategy<Value = Faction> {
    (0..4usize).prop_map(|i| Faction::from_index(i).unwrap())
}

fn tile_diff(max_id: u32) -> impl Strategy<Value = TileDiff> {
    (
        0..max_id,
        0..4u32,
        prop::option::of(
            prop::bool::ANY.prop_map(|b| if b { Terrain::Land } else { Terrain::Sea }),
        ),
        prop::option::of((0..5usize).prop_map(|i| {
            [
                Cover::None,
                Cover::Field,
                Cover::Forest,
                Cover::Town,
                Cover::Capital,
            ][i]
        })),
        prop::option::of(prop::option::of(faction())),
        prop::option::of(
            (0..3usize).prop_map(|i| [UnitKind::Pawn, UnitKind::Warrior, UnitKind::Knight][i]),
        ),
    )
        .prop_filter("an entry must change something", |(_, _, t, c, o, u)| {
            t.is_some() || c.is_some() || o.is_some() || u.is_some()
        })
        .prop_map(move |(from, span, terrain, cover, owner, unit)| {
            let to = (from + span).min(max_id - 1);
            TileDiff {
                from,
                to,
                terrain,
                cover,
                owner,
                unit,
            }
        })
}

fn level() -> impl Strategy<Value = Level> {
    (2..=12u8, 2..=4u8).prop_flat_map(|(n, players)| {
        let max_id = tile_count(n) as u32;
        (
            prop::option::of("[A-Za-z0-9_.-]{1,12}"),
            any::<u32>(),
            prop::collection::vec(0..players as usize, 1..=players as usize),
            prop::collection::vec(
                (0..players as usize, 0..=100u8, 0..=3u8),
                0..=players as usize,
            ),
            0..=100u8,
            0..=100u8,
            (1..=100u8, 1..=100u8),
            prop::collection::vec(tile_diff(max_id), 0..8),
        )
            .prop_map(
                move |(name, seed, humans, ai, land, forest, (percent, turns), tiles)| {
                    let mut humans: Vec<Faction> = humans
                        .into_iter()
                        .map(|i| Faction::from_index(i).unwrap())
                        .collect();
                    humans.sort();
                    humans.dedup();
                    let mut specs: Vec<AiSpec> = Vec::new();
                    for (i, h, intel) in ai {
                        let f = Faction::from_index(i).unwrap();
                        if humans.contains(&f) || specs.iter().any(|s| s.faction == f) {
                            continue;
                        }
                        specs.push(AiSpec {
                            faction: f,
                            hostility: h,
                            intelligence: intel,
                        });
                    }
                    let tiles = tiles
                        .into_iter()
                        .map(|mut d| {
                            if let Some(Some(f)) = d.owner
                                && f.index() >= usize::from(players)
                            {
                                d.owner = Some(None);
                            }
                            d
                        })
                        .collect();
                    Level {
                        name,
                        frequency: n,
                        seed,
                        players,
                        humans,
                        ai: specs,
                        land_percent: land,
                        forest_percent: forest,
                        victory: Victory::Majority { percent, turns },
                        tiles,
                    }
                },
            )
    })
}

/// Names that are valid, that hold the format's separators `;`, `=` and `,` anywhere, or that
/// smuggle a whole field after a `;`, as a hand-built `Level` might.
fn loose_name() -> impl Strategy<Value = String> {
    let field = prop::sample::select(vec![
        "",
        "n=4",
        "n=",
        "seed=3",
        "name=b",
        "human=R",
        "ai=Y:h1",
        "ai=Y:",
        "ai=B:i2,h3",
        "tiles=1L",
        "tiles=",
        "tiles=1L,",
        "land=5",
        "victory=majority:5,5",
        "x=1",
        "=",
        ",",
    ]);
    prop_oneof![
        "[A-Za-z0-9_.-]{1,8}",
        "[A-Za-z0-9_.;=, -]{0,12}",
        "[;=,]{1,4}",
        ("[a-z.-]{0,3}", field, "[;=,]{0,2}")
            .prop_map(|(head, field, tail)| format!("{head};{field}{tail}")),
    ]
}

/// Levels with every field drawn from a range wider than the format allows, so that valid and
/// invalid levels both come up.
fn loose_level() -> impl Strategy<Value = Level> {
    let diff = (
        0..1500u32,
        0..1500u32,
        prop::option::of(
            prop::bool::ANY.prop_map(|b| if b { Terrain::Land } else { Terrain::Sea }),
        ),
        prop::option::of(Just(Cover::Town)),
        prop::option::of(prop::option::of(faction())),
        prop::option::of(Just(UnitKind::Pawn)),
    )
        .prop_map(|(from, to, terrain, cover, owner, unit)| TileDiff {
            from,
            to,
            terrain,
            cover,
            owner,
            unit,
        });
    (
        prop::option::of(loose_name()),
        0..=14u8,
        0..=5u8,
        prop::collection::vec(faction(), 0..=3),
        prop::collection::vec((faction(), 0..=110u8, 0..=4u8), 0..=3),
        (0..=110u8, 0..=110u8, 0..=101u8, 0..=101u8),
        prop::collection::vec(diff, 0..=3),
    )
        .prop_map(
            |(name, frequency, players, humans, ai, (land, forest, percent, turns), tiles)| Level {
                name,
                frequency,
                seed: 7,
                players,
                humans,
                ai: ai
                    .into_iter()
                    .map(|(faction, hostility, intelligence)| AiSpec {
                        faction,
                        hostility,
                        intelligence,
                    })
                    .collect(),
                land_percent: land,
                forest_percent: forest,
                victory: Victory::Majority { percent, turns },
                tiles,
            },
        )
}

proptest! {
    #![proptest_config(ProptestConfig { failure_persistence: None, ..ProptestConfig::default() })]

    #[test]
    fn serialise_then_parse_is_identity(level in level()) {
        prop_assert!(level.validate().is_ok(), "generator produced an invalid level: {level}");
        let text = level.to_string();
        let back = Level::parse(&text).map_err(|e| TestCaseError::fail(format!("{e} in {text}")))?;
        prop_assert_eq!(back, level);
    }

    #[test]
    fn snapshot_is_valid_or_the_error_names_a_tile(level in level()) {
        match level.to_snapshot() {
            Ok(w) => prop_assert!(w.validate().is_ok()),
            Err(cl_level::LevelError::Invalid { field: "tiles", message }) => {
                prop_assert!(message.starts_with("tile #"), "{message}")
            }
            Err(e) => prop_assert!(false, "unexpected error {e}"),
        }
    }

    #[test]
    fn validate_accepts_exactly_what_parse_accepts(level in loose_level()) {
        validate_decides_round_trip(level)?;
    }

    /// The same property on otherwise valid levels, so that the name alone decides (#121).
    #[test]
    fn validate_accepts_exactly_what_parse_accepts_for_any_name(
        level in level(),
        name in prop::option::of(loose_name()),
    ) {
        validate_decides_round_trip(Level { name, ..level })?;
    }
}

/// `validate` is `Ok` exactly when the level round-trips. An invalid level's text is rejected,
/// except where its name smuggles a whole field after a `;`: the grammar has no escaping, so that
/// text is another level, which must then differ from the original.
fn validate_decides_round_trip(level: Level) -> Result<(), TestCaseError> {
    let text = level.to_string();
    let parsed = Level::parse(&text);
    match level.validate() {
        Ok(()) => prop_assert_eq!(parsed, Ok(level), "{}", text),
        Err(e) => {
            prop_assert_ne!(
                &parsed,
                &Ok(level.clone()),
                "{} round-trips but validate says {}",
                text,
                e
            );
            if let Ok(other) = parsed {
                let name = level.name.as_deref().unwrap_or_default();
                prop_assert!(
                    name.contains(';') && name.contains('='),
                    "{} parses as {} but validate says {}",
                    text,
                    other,
                    e
                );
            }
        }
    }
    Ok(())
}

/// Text built from the pieces of the format plus arbitrary characters, so that the parser meets
/// near-valid and outright garbage input alike.
fn level_text() -> impl Strategy<Value = String> {
    let piece = prop_oneof![
        Just("CL1".to_owned()),
        Just(";ai=Y:".to_owned()),
        Just(";tiles=".to_owned()),
        Just(";victory=majority:".to_owned()),
        Just(";".to_owned()),
        Just("=".to_owned()),
        Just(",".to_owned()),
        Just(":".to_owned()),
        Just("-".to_owned()),
        prop::sample::select(vec![
            "n", "seed", "players", "human", "ai", "land", "forest", "victory", "tiles", "name",
            "majority", "h", "i",
        ])
        .prop_map(str::to_owned),
        "[0-9]{1,4}",
        "[LSEFOTCRYGBNpwk]{1,4}",
        any::<char>().prop_map(String::from),
        "\\PC{0,3}",
    ];
    prop::collection::vec(piece, 0..24).prop_map(|v| format!("CL1;n=2;{}", v.concat()))
}

proptest! {
    #![proptest_config(ProptestConfig { cases: 2048, failure_persistence: None, ..ProptestConfig::default() })]

    #[test]
    fn parse_never_panics_and_what_it_accepts_round_trips(text in level_text()) {
        if let Ok(level) = Level::parse(&text) {
            prop_assert!(!text.split(';').any(str::is_empty), "empty field accepted in {}", text);
            let empty_piece = [",,", "=,", ":,", ",;"].iter().any(|p| text.contains(p))
                || text.trim_end().ends_with(',');
            prop_assert!(!empty_piece, "empty entry or property accepted in {}", text);
            let canonical = level.to_string();
            prop_assert_eq!(Level::parse(&canonical), Ok(level.clone()), "{}", canonical);
            prop_assert!(level.validate().is_ok());
            if let Err(e) = level.to_snapshot() {
                prop_assert_eq!(e.field(), "tiles", "{}", e);
            }
        }
    }
}
