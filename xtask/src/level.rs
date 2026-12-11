//! `cargo xtask level`: write, edit, check and inspect level strings
//! (`docs/design/level-format.md`). Every value goes through `cl_level::Level::parse`, so the tool
//! accepts exactly what the game accepts and always prints the canonical form.

use std::fmt::Write as _;
use std::io::Read as _;

use anyhow::{Context, Result};
use cl_level::{FORMAT_VERSION, Level, LevelError, Victory};
use cl_model::{Cover, Terrain, TileState, UnitKind, WorldSnapshot};
use clap::{Args, Subcommand};

/// Every key of the format, in canonical order.
const KEYS: [&str; 10] = [
    "name", "n", "seed", "players", "human", "ai", "land", "forest", "victory", "tiles",
];

/// `show` lists the tile ids of a class only up to this many tiles: longer lists (the sea of an
/// `n = 8` world is a few hundred scattered ids) wrap a terminal line many times and say nothing a
/// count does not.
const MAX_LISTED_IDS: usize = 24;

/// The `level` subcommands.
#[derive(Subcommand)]
pub enum LevelCmd {
    /// Print a new level: the defaults of the format, `--n`, and any other field option.
    New {
        #[command(flatten)]
        edits: Edits,
    },
    /// Print LEVEL with the field options applied (`-` reads LEVEL from stdin).
    Set {
        /// Level string; quote it, `;` separates shell commands.
        level: String,
        #[command(flatten)]
        edits: Edits,
    },
    /// Parse LEVEL, build its world, and print its canonical form (`-` reads stdin).
    Check {
        /// Level string.
        level: String,
    },
    /// Print LEVEL's fields and a count of every tile class with the ids of the rare ones.
    Show {
        /// Level string.
        level: String,
    },
}

/// Field changes shared by `new` and `set`. Values are written as the level string writes them and
/// parsed by `cl-level`, so an error names the field exactly as the format does.
#[derive(Args, Default, Debug)]
pub struct Edits {
    /// Label shown in menus, `[A-Za-z0-9_.-]+`.
    #[arg(long)]
    name: Option<String>,
    /// Hex-sphere frequency, 2–12 (required by `new`).
    #[arg(long)]
    n: Option<String>,
    /// World seed, 0–4294967295; 0 generates no land.
    #[arg(long)]
    seed: Option<String>,
    /// Factions in play, 2–4, taken in turn order from Red.
    #[arg(long)]
    players: Option<String>,
    /// Human factions, e.g. `R` or `RB`.
    #[arg(long)]
    human: Option<String>,
    /// AI profile `F:h<0-100>,i<0-3>`; replaces any profile of the same faction. Repeatable.
    #[arg(long, value_name = "F:hH,iI")]
    ai: Vec<String>,
    /// Land share in percent for generation, 0–100.
    #[arg(long)]
    land: Option<String>,
    /// Forest growth chance in percent per turn, 0–100.
    #[arg(long)]
    forest: Option<String>,
    /// Majority rule, `majority:<percent>,<turns>`.
    #[arg(long)]
    victory: Option<String>,
    /// Tile entry such as `12LTRp` or `77-90L`, appended after the existing ones. Repeatable; a
    /// value may hold several entries separated by `,`.
    #[arg(long = "tile", value_name = "ENTRY")]
    tiles: Vec<String>,
    /// Drop a field before the options above apply, restoring its default (`ai` and `tiles` drop
    /// every entry). Repeatable.
    #[arg(long, value_name = "KEY")]
    unset: Vec<String>,
}

/// Runs one `level` subcommand and prints its result.
pub fn run(cmd: LevelCmd) -> Result<()> {
    match cmd {
        LevelCmd::New { edits } => {
            println!("{}", new(&edits).map_err(rejected)?);
        }
        LevelCmd::Set { level, edits } => {
            println!("{}", edit(&read_level(&level)?, &edits).map_err(rejected)?);
        }
        LevelCmd::Check { level } => {
            let text = read_level(&level)?;
            let (level, world) = check(&text).map_err(rejected)?;
            let canonical = level.to_string();
            println!("{canonical}");
            eprintln!(
                "ok: n={}, {} tiles, {} land",
                level.frequency,
                world.tiles.len(),
                world.tiles.iter().filter(|t| t.terrain.is_land()).count()
            );
            if canonical != text.trim() {
                eprintln!("note: the input was not canonical; stdout holds the canonical form");
            }
        }
        LevelCmd::Show { level } => {
            let (level, world) = check(&read_level(&level)?).map_err(rejected)?;
            print!("{}", show(&level, &world));
        }
    }
    Ok(())
}

/// A rejected level as the command reports it: the field first, then the parser's message. An empty
/// field has no text to name, so only its message, which gives the position, is shown.
fn rejected(e: LevelError) -> anyhow::Error {
    let context = match e.field() {
        "" => "level rejected".to_owned(),
        field => format!("level rejected: field `{field}`"),
    };
    anyhow::Error::new(e).context(context)
}

/// The level string itself, or stdin when the argument is `-`.
fn read_level(arg: &str) -> Result<String> {
    if arg != "-" {
        return Ok(arg.to_owned());
    }
    let mut text = String::new();
    std::io::stdin()
        .read_to_string(&mut text)
        .context("reading the level from stdin")?;
    Ok(text)
}

/// Parses a level and builds its starting world; both steps must succeed for a level to be
/// playable.
pub fn check(text: &str) -> Result<(Level, WorldSnapshot), LevelError> {
    let level = Level::parse(text)?;
    let world = level.to_snapshot()?;
    Ok((level, world))
}

/// A new level from the format's defaults and `edits`, which must set `n`.
pub fn new(edits: &Edits) -> Result<Level, LevelError> {
    if edits.n.is_none() {
        return Err(LevelError::Missing("n"));
    }
    edit(&Level::default().to_string(), edits)
}

/// `base` with `edits` applied: `--unset` first, then every scalar field, then `--ai`, then
/// `--tile`. The result is parsed from scratch and its world built, so it is valid and canonical.
pub fn edit(base: &str, edits: &Edits) -> Result<Level, LevelError> {
    let base = Level::parse(base)?;
    let canonical = base.to_string();
    let mut fields: Vec<(String, String)> = canonical
        .split(';')
        .skip(1)
        .filter_map(|f| f.split_once('='))
        .map(|(k, v)| (k.to_owned(), v.to_owned()))
        .collect();
    for key in &edits.unset {
        if !KEYS.contains(&key.as_str()) {
            return Err(LevelError::UnknownKey(key.clone()));
        }
        fields.retain(|(k, _)| k != key);
    }
    let scalars = [
        ("name", &edits.name),
        ("n", &edits.n),
        ("seed", &edits.seed),
        ("players", &edits.players),
        ("human", &edits.human),
        ("land", &edits.land),
        ("forest", &edits.forest),
        ("victory", &edits.victory),
    ];
    for (key, value) in scalars {
        let Some(value) = value else { continue };
        let value = field_value(key, value)?;
        fields.retain(|(k, _)| k != key);
        fields.push((key.to_owned(), value.to_owned()));
    }
    for value in &edits.ai {
        let value = field_value("ai", value)?;
        // A profile replaces the one for the same faction; a value without `F:` is left for the
        // parser to reject with its own message.
        if let Some((faction, _)) = value.split_once(':') {
            fields.retain(|(k, v)| !(k == "ai" && v.split_once(':').map(|p| p.0) == Some(faction)));
        }
        fields.push(("ai".to_owned(), value.to_owned()));
    }
    for value in &edits.tiles {
        let value = field_value("tiles", value)?;
        if value.split(',').any(str::is_empty) {
            return Err(LevelError::Tile(value.to_owned(), "empty entry".to_owned()));
        }
        match fields.iter_mut().find(|(k, _)| k == "tiles") {
            Some((_, tiles)) => {
                tiles.push(',');
                tiles.push_str(value);
            }
            None => fields.push(("tiles".to_owned(), value.to_owned())),
        }
    }
    let mut text = FORMAT_VERSION.to_owned();
    for (key, value) in &fields {
        let _ = write!(text, ";{key}={value}");
    }
    let (level, _) = check(&text)?;
    Ok(level)
}

/// Rejects values that would smuggle in another field or say nothing.
fn field_value<'a>(key: &str, value: &'a str) -> Result<&'a str, LevelError> {
    let reason = if value.contains(';') {
        "';' separates fields and cannot appear in a value"
    } else if value.is_empty() {
        "empty value"
    } else {
        return Ok(value);
    };
    Err(LevelError::Value {
        key: key.to_owned(),
        value: value.to_owned(),
        reason: reason.to_owned(),
    })
}

/// Ascending ids as `a-b` runs, e.g. `0-2,5,7-9`.
fn ranges(ids: &[usize]) -> String {
    let mut out = String::new();
    let mut i = 0;
    while i < ids.len() {
        let start = ids[i];
        let mut end = start;
        while i + 1 < ids.len() && ids[i + 1] == end + 1 {
            i += 1;
            end = ids[i];
        }
        if !out.is_empty() {
            out.push(',');
        }
        if start == end {
            let _ = write!(out, "{start}");
        } else {
            let _ = write!(out, "{start}-{end}");
        }
        i += 1;
    }
    out
}

fn cover_label(cover: Cover) -> &'static str {
    match cover {
        Cover::None => "empty land",
        Cover::Field => "field",
        Cover::Forest => "forest",
        Cover::Town => "town",
        Cover::Capital => "capital",
    }
}

fn unit_label(kind: UnitKind) -> &'static str {
    match kind {
        UnitKind::Pawn => "pawn",
        UnitKind::Warrior => "warrior",
        UnitKind::Knight => "knight",
    }
}

/// The text `level show` prints: the fields with defaults filled in, then one row per tile class
/// with its count and, for classes of at most [`MAX_LISTED_IDS`] tiles, the ids.
pub fn show(level: &Level, world: &WorldSnapshot) -> String {
    let mut out = String::new();
    let _ = writeln!(out, "level    {level}");
    let _ = writeln!(out, "name     {}", level.name.as_deref().unwrap_or("-"));
    let _ = writeln!(
        out,
        "sphere   n={}, {} tiles",
        level.frequency,
        world.tiles.len()
    );
    if level.seed == 0 {
        let _ = writeln!(out, "world    seed 0: no generated land, tiles only");
    } else {
        let _ = writeln!(
            out,
            "world    seed {}, {} % land",
            level.seed, level.land_percent
        );
    }
    let mut players = Vec::new();
    for f in level.factions() {
        players.push(match level.ai_for(f) {
            None => format!("{} human", f.letter()),
            Some(ai) => format!("{} ai h{} i{}", f.letter(), ai.hostility, ai.intelligence),
        });
    }
    let _ = writeln!(out, "players  {}", players.join(", "));
    let _ = writeln!(
        out,
        "forest   {} % growth per forest tile per turn",
        level.forest_percent
    );
    match level.victory {
        Victory::Majority { percent, turns } => {
            let _ = writeln!(out, "victory  {percent} % of the land for {turns} turns");
        }
    }
    let mut touched = vec![false; world.tiles.len()];
    for d in &level.tiles {
        for id in d.from..=d.to {
            touched[id as usize] = true;
        }
    }
    let _ = writeln!(
        out,
        "tiles    {} entries, {} distinct tiles",
        level.tiles.len(),
        touched.iter().filter(|&&t| t).count()
    );
    let _ = writeln!(out);

    // (label, tile ids, whether the row is printed when empty)
    let mut rows: Vec<(String, Vec<usize>, bool)> = Vec::new();
    let ids = |pred: &dyn Fn(&TileState) -> bool| -> Vec<usize> {
        (0..world.tiles.len())
            .filter(|&i| pred(&world.tiles[i]))
            .collect()
    };
    rows.push(("sea".into(), ids(&|t| t.terrain == Terrain::Sea), true));
    rows.push(("land".into(), ids(&|t| t.terrain.is_land()), true));
    for cover in [
        Cover::None,
        Cover::Field,
        Cover::Forest,
        Cover::Town,
        Cover::Capital,
    ] {
        let class = ids(&|t| t.terrain.is_land() && t.cover == cover);
        rows.push((format!("  {}", cover_label(cover)), class, true));
    }
    for f in level.factions() {
        rows.push((
            format!("owner {}", f.letter()),
            ids(&|t| t.owner == Some(f)),
            true,
        ));
    }
    rows.push((
        "unowned land".into(),
        ids(&|t| t.terrain.is_land() && t.owner.is_none()),
        true,
    ));
    for f in level.factions() {
        for kind in [UnitKind::Pawn, UnitKind::Warrior, UnitKind::Knight] {
            let class = ids(&|t| t.unit.is_some_and(|u| u.owner == f && u.kind == kind));
            rows.push((
                format!("unit {} {}", f.letter(), unit_label(kind)),
                class,
                false,
            ));
        }
    }

    let _ = writeln!(out, "{:<16} {:>5}  ids", "class", "count");
    for (label, class, keep_empty) in rows {
        if class.is_empty() && !keep_empty {
            continue;
        }
        let listed = if class.is_empty() {
            String::new()
        } else if class.len() <= MAX_LISTED_IDS {
            ranges(&class)
        } else {
            "…".to_owned()
        };
        let line = format!("{label:<16} {:>5}  {listed}", class.len());
        let _ = writeln!(out, "{}", line.trim_end());
    }
    let without_capital: Vec<String> = level
        .factions()
        .into_iter()
        .filter(|&f| {
            !world
                .tiles
                .iter()
                .any(|t| t.cover == Cover::Capital && t.owner == Some(f))
        })
        .map(|f| f.letter().to_string())
        .collect();
    if !without_capital.is_empty() {
        let _ = writeln!(out);
        let _ = writeln!(out, "no capital: {}", without_capital.join(" "));
    }
    out
}

#[cfg(test)]
#[allow(clippy::pedantic)]
mod tests {
    use super::*;

    const SAMPLE: &str = "CL1;n=8;seed=1234;players=3;human=R;ai=Y:h60,i2;ai=G:h30,i1;land=42;forest=10;victory=majority:60,3;tiles=12LTRp,13LFR,14LCY,40S,77-90L";

    fn edits() -> Edits {
        Edits::default()
    }

    #[test]
    fn new_writes_the_issue_example_in_canonical_form() {
        let e = Edits {
            n: Some("8".into()),
            seed: Some("1234".into()),
            players: Some("3".into()),
            ..edits()
        };
        let level = new(&e).unwrap();
        assert_eq!(
            level.to_string(),
            "CL1;n=8;seed=1234;players=3;human=R;land=42;forest=10;victory=majority:60,3"
        );
        assert_eq!(Level::parse(&level.to_string()).unwrap(), level);
    }

    #[test]
    fn new_needs_n() {
        let err = new(&edits()).unwrap_err();
        assert_eq!(err, LevelError::Missing("n"));
        assert_eq!(err.field(), "n");
    }

    #[test]
    fn set_rebuilds_the_sample_field_by_field() {
        let e = Edits {
            n: Some("8".into()),
            seed: Some("1234".into()),
            players: Some("3".into()),
            ai: vec!["Y:h60,i2".into(), "G:h30".into()],
            tiles: vec![
                "12LTRp,13LFR".into(),
                "14LCY".into(),
                "40S".into(),
                "77-90L".into(),
            ],
            ..edits()
        };
        assert_eq!(new(&e).unwrap().to_string(), SAMPLE);
    }

    #[test]
    fn set_without_options_canonicalises() {
        let messy = " CL1;tiles=13RFL;victory=majority:60,3;n=8;seed=1234 \n";
        assert_eq!(
            edit(messy, &edits()).unwrap().to_string(),
            "CL1;n=8;seed=1234;players=2;human=R;land=42;forest=10;victory=majority:60,3;tiles=13LFR"
        );
    }

    #[test]
    fn set_replaces_scalars_and_appends_tiles() {
        let e = Edits {
            name: Some("isles.1".into()),
            seed: Some("0".into()),
            land: Some("30".into()),
            victory: Some("majority:70,2".into()),
            tiles: vec!["100-102LO".into()],
            ..edits()
        };
        let level = edit(SAMPLE, &e).unwrap();
        assert_eq!(level.name.as_deref(), Some("isles.1"));
        assert_eq!(level.seed, 0);
        assert_eq!(level.land_percent, 30);
        assert_eq!(
            level.victory,
            Victory::Majority {
                percent: 70,
                turns: 2
            }
        );
        assert_eq!(level.tiles.len(), 6);
        assert_eq!(level.tiles[5].to_string(), "100-102LO");
        assert_eq!(level.ai.len(), 2, "untouched fields stay");
        assert_eq!(Level::parse(&level.to_string()).unwrap(), level);
    }

    #[test]
    fn ai_replaces_the_same_faction_and_keeps_the_others() {
        let e = Edits {
            ai: vec!["G:h90,i3".into()],
            ..edits()
        };
        let level = edit(SAMPLE, &e).unwrap();
        let profiles: Vec<String> = level
            .ai
            .iter()
            .map(|a| {
                format!(
                    "{}:h{},i{}",
                    a.faction.letter(),
                    a.hostility,
                    a.intelligence
                )
            })
            .collect();
        assert_eq!(profiles, ["Y:h60,i2", "G:h90,i3"]);
    }

    #[test]
    fn unset_restores_defaults() {
        let e = Edits {
            unset: vec!["tiles".into(), "ai".into(), "seed".into()],
            players: Some("2".into()),
            ..edits()
        };
        assert_eq!(
            edit(SAMPLE, &e).unwrap().to_string(),
            "CL1;n=8;seed=1;players=2;human=R;land=42;forest=10;victory=majority:60,3"
        );
    }

    #[test]
    fn unset_happens_before_the_new_values() {
        let e = Edits {
            unset: vec!["tiles".into()],
            tiles: vec!["3S".into()],
            ..edits()
        };
        let level = edit(SAMPLE, &e).unwrap();
        assert_eq!(level.tiles.len(), 1);
        assert_eq!(level.tiles[0].to_string(), "3S");
    }

    /// Each case: the options, then the field the error must name.
    #[test]
    fn errors_name_the_field() {
        let cases: Vec<(Edits, &str)> = vec![
            (
                Edits {
                    n: Some("13".into()),
                    ..edits()
                },
                "n",
            ),
            (
                Edits {
                    seed: Some("-1".into()),
                    ..edits()
                },
                "seed",
            ),
            (
                Edits {
                    players: Some("5".into()),
                    ..edits()
                },
                "players",
            ),
            (
                Edits {
                    players: Some("2".into()),
                    ..edits()
                },
                "ai",
            ),
            (
                Edits {
                    human: Some("RY".into()),
                    ..edits()
                },
                "ai",
            ),
            (
                Edits {
                    human: Some("X".into()),
                    ..edits()
                },
                "human",
            ),
            (
                Edits {
                    land: Some("101".into()),
                    ..edits()
                },
                "land",
            ),
            (
                Edits {
                    forest: Some("ten".into()),
                    ..edits()
                },
                "forest",
            ),
            (
                Edits {
                    victory: Some("domination".into()),
                    ..edits()
                },
                "victory",
            ),
            (
                Edits {
                    name: Some("two words".into()),
                    ..edits()
                },
                "name",
            ),
            (
                Edits {
                    name: Some("a;seed=9".into()),
                    ..edits()
                },
                "name",
            ),
            (
                Edits {
                    seed: Some(String::new()),
                    ..edits()
                },
                "seed",
            ),
            (
                Edits {
                    ai: vec!["Y".into()],
                    ..edits()
                },
                "ai",
            ),
            (
                Edits {
                    ai: vec!["B:h1".into()],
                    ..edits()
                },
                "ai",
            ),
            (
                Edits {
                    tiles: vec!["12LL".into()],
                    ..edits()
                },
                "tiles",
            ),
            (
                Edits {
                    tiles: vec!["642L".into()],
                    ..edits()
                },
                "tiles",
            ),
            (
                Edits {
                    tiles: vec!["5L,".into()],
                    ..edits()
                },
                "tiles",
            ),
            (
                Edits {
                    tiles: vec!["5;n=2".into()],
                    ..edits()
                },
                "tiles",
            ),
            (
                Edits {
                    tiles: vec!["5B".into()],
                    ..edits()
                },
                "tiles",
            ),
            (
                Edits {
                    tiles: vec!["5LCN".into()],
                    ..edits()
                },
                "tiles",
            ),
            (
                Edits {
                    unset: vec!["n".into()],
                    ..edits()
                },
                "n",
            ),
            (
                Edits {
                    unset: vec!["size".into()],
                    ..edits()
                },
                "size",
            ),
        ];
        for (e, field) in cases {
            let err = edit(SAMPLE, &e).expect_err(&format!("{e:?}"));
            assert_eq!(err.field(), field, "{e:?}: {err}");
            assert!(err.to_string().contains(field), "{e:?}: message {err}");
        }
        let err = check("CL1;n=8;tiles=3LCN").unwrap_err();
        assert_eq!(err.field(), "tiles", "{err}");
        assert!(err.to_string().contains("tile #3"), "{err}");
        assert_eq!(check("CL2;n=8").unwrap_err().field(), "version");
    }

    #[test]
    fn rejections_read_well_for_empty_pieces() {
        let report = |text: &str| format!("{:#}", rejected(check(text).unwrap_err()));
        assert_eq!(
            report("CL1;n=8;;seed=1"),
            "level rejected: field 2 after CL1 is empty: ';' separates fields and cannot repeat \
             or end the level"
        );
        assert!(
            report("CL1;n=8;tiles=1L,,2L")
                .starts_with("level rejected: field `tiles`: tiles=\"1L,,2L\": entry 2 is empty"),
            "{}",
            report("CL1;n=8;tiles=1L,,2L")
        );
        assert_eq!(
            report("CL1;n=8;tiles=12LL"),
            "level rejected: field `tiles`: tiles: entry \"12LL\": terrain given twice"
        );
    }

    #[test]
    fn every_key_is_known_to_cl_level() {
        for key in KEYS {
            let err = Level::parse(&format!("CL1;n=8;{key}=?")).err();
            assert!(
                !matches!(err, Some(LevelError::UnknownKey(_))),
                "{key}: {err:?}"
            );
        }
        assert!(matches!(
            Level::parse("CL1;n=8;size=?"),
            Err(LevelError::UnknownKey(_))
        ));
    }

    #[test]
    fn every_edit_round_trips_through_cl_level() {
        let options: Vec<Edits> = vec![
            Edits {
                name: Some("a-b_c.1".into()),
                ..edits()
            },
            Edits {
                n: Some("2".into()),
                unset: vec!["tiles".into()],
                ..edits()
            },
            Edits {
                players: Some("4".into()),
                human: Some("RB".into()),
                ..edits()
            },
            Edits {
                ai: vec!["Y:i0".into()],
                ..edits()
            },
            Edits {
                tiles: vec!["0-641S".into(), "5LCRk".into()],
                ..edits()
            },
            Edits {
                forest: Some("0".into()),
                land: Some("100".into()),
                ..edits()
            },
        ];
        for e in options {
            let level = edit(SAMPLE, &e).unwrap();
            let text = level.to_string();
            assert_eq!(Level::parse(&text).unwrap(), level, "{e:?}");
            assert_eq!(edit(&text, &edits()).unwrap(), level, "{e:?}: idempotent");
        }
    }

    #[test]
    fn ranges_compress_runs() {
        assert_eq!(ranges(&[]), "");
        assert_eq!(ranges(&[4]), "4");
        assert_eq!(ranges(&[0, 1, 2, 5, 7, 8, 9]), "0-2,5,7-9");
        assert_eq!(ranges(&[3, 5]), "3,5");
    }

    #[test]
    fn show_counts_every_class() {
        let (level, world) =
            check("CL1;name=demo;n=2;seed=0;tiles=0-5L,3TR,4CYp,2p,1FRw,6-40L,7-40O").unwrap();
        let expected = "\
level    CL1;name=demo;n=2;seed=0;players=2;human=R;land=42;forest=10;victory=majority:60,3;tiles=0-5L,3TR,4CYp,2p,1FRw,6-40L,7-40O
name     demo
sphere   n=2, 42 tiles
world    seed 0: no generated land, tiles only
players  R human, Y ai h50 i1
forest   10 % growth per forest tile per turn
victory  60 % of the land for 3 turns
tiles    7 entries, 41 distinct tiles

class            count  ids
sea                  1  41
land                41  …
  empty land         4  0,2,5-6
  field              1  1
  forest            34  …
  town               1  3
  capital            1  4
owner R              2  1,3
owner Y              1  4
unowned land        38  …
unit R warrior       1  1
unit Y pawn          1  4

no capital: R
";
        assert_eq!(show(&level, &world), expected);
    }

    #[test]
    fn show_lists_ai_defaults_for_unlisted_factions() {
        let (level, world) = check(SAMPLE).unwrap();
        let text = show(&level, &world);
        assert!(
            text.contains("players  R human, Y ai h60 i2, G ai h30 i1\n"),
            "{text}"
        );
        assert!(text.contains("world    seed 1234, 42 % land\n"), "{text}");
        assert!(text.contains("no capital: R G\n"), "{text}");
    }
}
