#![allow(clippy::pedantic, clippy::print_stderr, clippy::print_stdout)]
//! Compares the capital port with `fixtures/designs/capital.json`, extracted from the approved
//! reference pack (`reference/designs/capital-layout.js` and `capital.js`) by
//! `reference/harness/designs.mjs`. Every number is compared exactly.

use std::fs;
use std::path::PathBuf;

use cl_scenery::{
    BANNER_TONES, Block, CASTLE_OPENING, CASTLE_POLE, CASTLE_RECESS, CASTLE_STONE, Family, Part,
    Plan, Role, Selection, Tone, castle_parts, generate,
};
use serde_json::Value;

fn fixture() -> Value {
    let path: PathBuf = [
        env!("CARGO_MANIFEST_DIR"),
        "..",
        "..",
        "fixtures",
        "designs",
        "capital.json",
    ]
    .iter()
    .collect();
    serde_json::from_str(
        &fs::read_to_string(&path).unwrap_or_else(|e| panic!("read {}: {e}", path.display())),
    )
    .unwrap()
}

fn selection(s: &str) -> Selection {
    match s {
        "A" => Selection::Only(Family::A),
        "B" => Selection::Only(Family::B),
        "C" => Selection::Only(Family::C),
        "mixed" => Selection::Mixed,
        other => panic!("unknown selection {other}"),
    }
}

fn num(v: &Value) -> f64 {
    v.as_f64().unwrap_or_else(|| panic!("not a number: {v}"))
}

fn block_json(b: &Block, with_h: bool) -> Vec<f64> {
    let mut v = vec![b.x, b.z, b.w, b.d];
    if with_h {
        v.push(b.h);
    }
    v
}

fn want_block(v: &Value, with_h: bool) -> Vec<f64> {
    let mut out = vec![num(&v["x"]), num(&v["z"]), num(&v["w"]), num(&v["d"])];
    if with_h {
        out.push(num(&v["h"]));
    }
    out
}

fn role(s: &str) -> Role {
    match s {
        "keep" => Role::Keep,
        "wing" => Role::Wing,
        "gate tower" => Role::GateTower,
        "corner tower" => Role::CornerTower,
        other => panic!("unknown role {other}"),
    }
}

/// Every field of the reference plan, compared exactly; mismatches are collected, not stopped at.
fn compare_plan(tag: &str, got: &Plan, want: &Value, errors: &mut Vec<String>) {
    let mut check = |what: &str, ok: bool| {
        if !ok {
            errors.push(format!("{tag}: {what}"));
        }
    };
    check(
        "family",
        want["family"].as_str() == Some(&got.family.letter().to_string()),
    );
    check("attempt", num(&want["attempt"]) == f64::from(got.attempt));
    check("angle", num(&want["angle"]) == got.angle);
    let wb = want["buildings"].as_array().unwrap();
    check("building count", wb.len() == got.buildings.len());
    for (g, w) in got.buildings.iter().zip(wb) {
        check(
            "building",
            block_json(&g.block, true) == want_block(w, true),
        );
        check("role", role(w["role"].as_str().unwrap()) == g.role);
    }
    let ww = want["walls"].as_array().unwrap();
    check("wall count", ww.len() == got.walls.len());
    for (g, w) in got.walls.iter().zip(ww) {
        check("wall", block_json(g, true) == want_block(w, true));
    }
    let wp = want["path"].as_array().unwrap();
    check("path count", wp.len() == got.path.len());
    for (g, w) in got.path.iter().zip(wp) {
        check("path", block_json(g, false) == want_block(w, false));
    }
    check(
        "keep",
        block_json(&got.keep().block, true) == want_block(&want["keep"], true),
    );
    match (&got.gate, &want["gate"]) {
        (None, Value::Null) => {}
        (Some(g), w) if !w.is_null() => check(
            "gate",
            [g.x, g.z, g.span, g.h, g.gap]
                == [
                    num(&w["x"]),
                    num(&w["z"]),
                    num(&w["span"]),
                    num(&w["h"]),
                    num(&w["gap"]),
                ],
        ),
        _ => check("gate presence", false),
    }
    let f = &want["flag"];
    check(
        "flag",
        [
            got.flag.x,
            got.flag.z,
            got.flag.y,
            got.flag.pole,
            got.flag.direction,
        ] == [
            num(&f["x"]),
            num(&f["z"]),
            num(&f["y"]),
            num(&f["poleHeight"]),
            num(&f["direction"]),
        ],
    );
}

#[test]
fn layouts_match_the_reference_generator() {
    let fx = fixture();
    let mut errors = Vec::new();
    let plans = fx["plans"].as_array().unwrap();
    assert!(plans.len() >= 4 * 64, "fixture holds {} plans", plans.len());
    for case in plans {
        let want = &case["plan"];
        let seed = want["seed"].as_str().unwrap();
        let sel = case["selection"].as_str().unwrap();
        let tag = format!("{sel}/{seed:?}");
        match generate(seed, selection(sel)) {
            Some(got) => compare_plan(&tag, &got, want, &mut errors),
            None => errors.push(format!("{tag}: no layout")),
        }
    }
    assert!(
        errors.is_empty(),
        "{} mismatches:\n{}",
        errors.len(),
        errors.join("\n")
    );
}

#[test]
fn family_and_attempt_match_for_a_thousand_seeds_per_selection() {
    let fx = fixture();
    for sel in ["A", "B", "C", "mixed"] {
        let got: Vec<String> = (0..1000)
            .map(|i| {
                let p = generate(&i.to_string(), selection(sel))
                    .unwrap_or_else(|| panic!("{sel}/{i}: no layout"));
                format!("{}{}", p.family.letter(), p.attempt)
            })
            .collect();
        let want: Vec<&str> = fx["families"][sel].as_str().unwrap().split(' ').collect();
        assert_eq!(want.len(), 1000);
        for (i, (g, w)) in got.iter().zip(&want).enumerate() {
            assert_eq!(g, w, "{sel}/{i}");
        }
    }
}

#[test]
fn castle_parts_match_the_reference_viewer() {
    let fx = fixture();
    let banner = fx["banner"].as_str().unwrap();
    let hex = |t: Tone| match t {
        Tone::Stone => CASTLE_STONE,
        Tone::Recess => CASTLE_RECESS,
        Tone::Opening => CASTLE_OPENING,
        Tone::Pole => CASTLE_POLE,
        Tone::Banner => banner,
    };
    assert_eq!(BANNER_TONES[3], banner, "the fixture flies the blue banner");
    let castles = fx["castles"].as_array().unwrap();
    let mut families = std::collections::BTreeSet::new();
    let mut errors = Vec::new();
    for case in castles {
        let seed = case["seed"].as_str().unwrap();
        let sel = case["selection"].as_str().unwrap();
        let tag = format!("{sel}/{seed:?}");
        let plan = generate(seed, selection(sel)).unwrap();
        families.insert(plan.family.letter());
        if num(&case["angle"]) != plan.angle {
            errors.push(format!("{tag}: angle"));
        }
        let got = castle_parts(&plan);
        let want = case["parts"].as_array().unwrap();
        if got.len() != want.len() {
            errors.push(format!("{tag}: {} parts, want {}", got.len(), want.len()));
            continue;
        }
        for (i, (g, w)) in got.iter().zip(want).enumerate() {
            let at: Vec<f64> = w["at"].as_array().unwrap().iter().map(num).collect();
            let color = w["color"].as_str().unwrap();
            let ok = match g {
                Part::Box { at: a, size, tone } => {
                    let s: Option<Vec<f64>> =
                        w["box"].as_array().map(|b| b.iter().map(num).collect());
                    s.as_deref() == Some(&size[..]) && at == a.as_slice() && color == hex(*tone)
                }
                Part::Pennant { at: a, points } => {
                    let p: Option<Vec<[f64; 2]>> = w["shape"]
                        .as_array()
                        .map(|s| s.iter().map(|q| [num(&q[0]), num(&q[1])]).collect());
                    p.as_deref() == Some(&points[..])
                        && at == a.as_slice()
                        && color == hex(Tone::Banner)
                }
            };
            if !ok {
                errors.push(format!("{tag}: part {i}: got {g:?}, want {w}"));
            }
        }
    }
    assert_eq!(families.len(), 3, "the fixture covers every family");
    assert!(
        errors.is_empty(),
        "{} mismatches:\n{}",
        errors.len(),
        errors.join("\n")
    );
}
