//! Visual regression: render `dist/` in headless Chromium on software WebGPU
//! (`xtask/screenshot/shoot.mjs`) and compare every view with its baseline in `fixtures/baseline/`.
//! The same browser run then checks the web autosave (`xtask/screenshot/autosave.mjs`).
//! `docs/testing.md` ("Visual regression", "Browser checks") says what is pinned, how the
//! tolerance was chosen and how baselines are updated.

use std::fs;
use std::path::Path;
use std::sync::Arc;
use std::thread;

use anyhow::{Context, Result, bail};
use image::{Rgba, RgbaImage};
use xshell::{Shell, cmd};

use crate::root;
use crate::web;

/// Largest difference in any one channel, out of 255, that still counts as the same colour: the
/// rounding SwiftShader's JIT may do differently on another x86-64 CPU. A palette or lighting
/// change moves colours by far more than this.
pub const RASTER_CHANNEL_SLACK: u8 = 2;
/// Share of the pixels that may differ by more than [`RASTER_CHANNEL_SLACK`] and still pass: a
/// sliver of triangle-edge pixels rasterised to the other side. One world pixel at the default
/// pixel scale is nine screen pixels, so this is under four world pixels of a 960 × 600 render.
pub const RASTER_PIXEL_SHARE: f64 = 0.000_05;

/// The baselines, one PNG per view the capture script renders.
const BASELINE_DIR: &str = "fixtures/baseline";
/// Where renders, diffs and copies of the baselines go, under the repository root.
const OUT_DIR: &str = "target/screenshot";
/// Colour of a pixel beyond the slack in a diff image.
const DIFF_MARK: Rgba<u8> = Rgba([255, 0, 255, 255]);
/// Brightness kept from the render under the marks, so the diff still shows where things are.
const DIFF_DIM: u32 = 4;

/// What `cargo xtask screenshot` does after rendering.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    /// Only write the render to `target/screenshot/actual/`.
    Render,
    /// Compare with the baselines and fail above the tolerance.
    Check,
    /// Replace the baselines with the render.
    Update,
}

/// The outcome of comparing one render with its baseline.
#[derive(Debug)]
pub struct Comparison {
    /// Pixels whose largest channel difference exceeds [`RASTER_CHANNEL_SLACK`].
    pub differing: usize,
    /// All pixels compared.
    pub total: usize,
    /// The largest difference in any channel of any pixel.
    pub max_delta: u8,
    /// The render dimmed, with every differing pixel marked in [`DIFF_MARK`].
    pub diff: RgbaImage,
}

impl Comparison {
    /// Whether the differing pixels stay within [`RASTER_PIXEL_SHARE`].
    pub fn passes(&self) -> bool {
        self.differing as f64 <= RASTER_PIXEL_SHARE * self.total as f64
    }
}

/// Compares `actual` with `baseline` pixel by pixel. Images of different sizes do not compare.
pub fn compare(baseline: &RgbaImage, actual: &RgbaImage) -> Result<Comparison> {
    if baseline.dimensions() != actual.dimensions() {
        bail!(
            "size {}x{} differs from the baseline's {}x{}",
            actual.width(),
            actual.height(),
            baseline.width(),
            baseline.height()
        );
    }
    let mut diff = RgbaImage::new(actual.width(), actual.height());
    let mut differing = 0;
    let mut max_delta = 0;
    for ((b, a), d) in baseline
        .pixels()
        .zip(actual.pixels())
        .zip(diff.pixels_mut())
    {
        let delta = b.0.iter().zip(a.0).map(|(x, y)| x.abs_diff(y)).max();
        let delta = delta.unwrap_or(0);
        max_delta = max_delta.max(delta);
        *d = if delta > RASTER_CHANNEL_SLACK {
            differing += 1;
            DIFF_MARK
        } else {
            let grey = (u32::from(a[0]) + u32::from(a[1]) + u32::from(a[2])) / (3 * DIFF_DIM);
            let grey = u8::try_from(grey).expect("a third of three bytes fits in one");
            Rgba([grey, grey, grey, 255])
        };
    }
    Ok(Comparison {
        differing,
        total: baseline.pixels().len(),
        max_delta,
        diff,
    })
}

/// Renders every view and then does what `mode` asks.
pub fn run(sh: &Shell, mode: Mode, dist: &Path) -> Result<()> {
    let root = root();
    let dist = if dist.is_absolute() {
        dist.to_path_buf()
    } else {
        root.join(dist)
    };
    if !dist.join("index.html").exists() {
        bail!(
            "{} has no index.html; run cargo xtask web first",
            dist.display()
        );
    }
    let out = root.join(OUT_DIR);
    if out.exists() {
        fs::remove_dir_all(&out)?;
    }
    let actual_dir = out.join("actual");
    render(sh, &dist, &actual_dir)?;
    for name in views(&actual_dir)? {
        let file = actual_dir.join(format!("{name}.png"));
        if is_blank(&load(&file)?) {
            bail!(
                "{} is a single colour: the browser presented no frame (see docs/testing.md, \
                 \"Visual regression\", for the pinned Chromium and flags)",
                file.display()
            );
        }
    }
    let baseline_dir = root.join(BASELINE_DIR);
    match mode {
        Mode::Render => Ok(()),
        Mode::Check => check(&baseline_dir, &out),
        Mode::Update => update(&actual_dir, &baseline_dir),
    }
}

/// Serves `dist` on a free local port for as long as the capture script and the autosave check run.
fn render(sh: &Shell, dist: &Path, actual_dir: &Path) -> Result<()> {
    let server = Arc::new(
        tiny_http::Server::http(("127.0.0.1", 0))
            .map_err(|e| anyhow::anyhow!("bind a local port: {e}"))?,
    );
    let port = server
        .server_addr()
        .to_ip()
        .context("the server listens on an IP address")?
        .port();
    let serving = {
        let server = Arc::clone(&server);
        let dist = dist.to_path_buf();
        thread::spawn(move || web::respond(&server, &dist))
    };
    let url = format!("http://127.0.0.1:{port}/");
    println!("== screenshot: rendering {url}");
    let script = root().join("xtask/screenshot/shoot.mjs");
    let autosave = root().join("xtask/screenshot/autosave.mjs");
    let shot = cmd!(sh, "node {script} --url {url} --out {actual_dir}")
        .run()
        .and_then(|()| {
            println!("== screenshot: checking the autosave on {url}");
            cmd!(sh, "node {autosave} --url {url}").run()
        });
    server.unblock();
    serving
        .join()
        .map_err(|_| anyhow::anyhow!("the file server panicked"))??;
    Ok(shot?)
}

/// The views in a directory: the stems of its PNG files, sorted.
fn views(dir: &Path) -> Result<Vec<String>> {
    let mut names = Vec::new();
    if !dir.exists() {
        return Ok(names);
    }
    for entry in fs::read_dir(dir)? {
        let path = entry?.path();
        if path.extension().is_some_and(|e| e == "png") {
            let stem = path.file_stem().and_then(|s| s.to_str());
            names.push(stem.context("PNG names are UTF-8")?.to_owned());
        }
    }
    names.sort();
    Ok(names)
}

/// Whether every pixel has the same colour. A capture like that means the browser composited no
/// WebGPU frame at all, which must neither pass as a small difference nor become a baseline.
fn is_blank(image: &RgbaImage) -> bool {
    let mut pixels = image.pixels();
    pixels.next().is_none_or(|first| pixels.all(|p| p == first))
}

fn load(path: &Path) -> Result<RgbaImage> {
    Ok(image::open(path)
        .with_context(|| format!("read {}", path.display()))?
        .to_rgba8())
}

/// Compares every render with its baseline, writes `diff/`, a copy of the baselines and
/// `summary.md` under `out`, and fails when any view is off or missing on either side.
fn check(baseline_dir: &Path, out: &Path) -> Result<()> {
    let actual_dir = out.join("actual");
    let diff_dir = out.join("diff");
    let copy_dir = out.join("baseline");
    fs::create_dir_all(&diff_dir)?;
    fs::create_dir_all(&copy_dir)?;
    let rendered = views(&actual_dir)?;
    if rendered.is_empty() {
        bail!("the capture wrote no view into {}", actual_dir.display());
    }
    let expected = views(baseline_dir)?;
    let mut rows = Vec::new();
    let mut failed = false;
    for name in &rendered {
        let file = format!("{name}.png");
        if !expected.contains(name) {
            rows.push(format!("| `{name}` | no baseline | – | – |"));
            failed = true;
            continue;
        }
        fs::copy(baseline_dir.join(&file), copy_dir.join(&file))?;
        let baseline = load(&baseline_dir.join(&file))?;
        let actual = load(&actual_dir.join(&file))?;
        match compare(&baseline, &actual) {
            Ok(c) => {
                c.diff.save(diff_dir.join(&file))?;
                let verdict = if c.passes() { "pass" } else { "**differs**" };
                failed |= !c.passes();
                rows.push(format!(
                    "| `{name}` | {verdict} | {} of {} | {} |",
                    c.differing, c.total, c.max_delta
                ));
            }
            Err(e) => {
                rows.push(format!("| `{name}` | **{e}** | – | – |"));
                failed = true;
            }
        }
    }
    for name in expected.iter().filter(|n| !rendered.contains(n)) {
        rows.push(format!("| `{name}` | baseline without a view | – | – |"));
        failed = true;
    }
    let summary = format!(
        "| view | result | pixels beyond ±{RASTER_CHANNEL_SLACK} | largest channel difference |\n\
         |---|---|---|---|\n{}\n\nAllowed: {} % of the pixels beyond ±{RASTER_CHANNEL_SLACK} per \
         channel.\n",
        rows.join("\n"),
        RASTER_PIXEL_SHARE * 100.0
    );
    fs::write(out.join("summary.md"), &summary)?;
    println!("{summary}");
    if failed {
        bail!(
            "the render differs from {BASELINE_DIR}; see {}/diff. If the change is intended, run \
             `cargo xtask screenshot --update` (or take the `actual` PNGs from the CI artifact), \
             commit the new baselines and label the PR `visual-change`",
            out.display()
        );
    }
    println!("== screenshot: every view matches its baseline");
    Ok(())
}

/// Replaces the baselines with the renders, dropping baselines of views that no longer exist.
fn update(actual_dir: &Path, baseline_dir: &Path) -> Result<()> {
    let rendered = views(actual_dir)?;
    if rendered.is_empty() {
        bail!("the capture wrote no view into {}", actual_dir.display());
    }
    fs::create_dir_all(baseline_dir)?;
    for name in views(baseline_dir)? {
        if !rendered.contains(&name) {
            fs::remove_file(baseline_dir.join(format!("{name}.png")))?;
            println!("   removed {BASELINE_DIR}/{name}.png");
        }
    }
    for name in &rendered {
        let file = format!("{name}.png");
        fs::copy(actual_dir.join(&file), baseline_dir.join(&file))?;
        println!("   wrote {BASELINE_DIR}/{file}");
    }
    println!("== screenshot: baselines updated; the PR needs the `visual-change` label");
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn flat(w: u32, h: u32, c: [u8; 4]) -> RgbaImage {
        RgbaImage::from_pixel(w, h, Rgba(c))
    }

    #[test]
    fn identical_renders_pass_with_nothing_marked() {
        let a = flat(40, 30, [10, 120, 200, 255]);
        let c = compare(&a, &a).expect("same size");
        assert_eq!((c.differing, c.total, c.max_delta), (0, 1200, 0));
        assert!(c.passes());
        assert!(c.diff.pixels().all(|p| *p != DIFF_MARK));
    }

    #[test]
    fn rounding_within_the_channel_slack_passes() {
        let base = flat(40, 30, [10, 120, 200, 255]);
        let near = flat(40, 30, [12, 118, 201, 255]);
        let c = compare(&base, &near).expect("same size");
        assert_eq!((c.differing, c.max_delta), (0, 2));
        assert!(c.passes());
    }

    #[test]
    fn a_deliberate_colour_change_fails() {
        // One palette entry moved a little, over a region the size of a small island.
        let base = flat(960, 600, [40, 90, 160, 255]);
        let mut changed = base.clone();
        for y in 300..330 {
            for x in 400..430 {
                changed.put_pixel(x, y, Rgba([40, 90, 166, 255]));
            }
        }
        let c = compare(&base, &changed).expect("same size");
        assert_eq!((c.differing, c.max_delta), (900, 6));
        assert!(!c.passes());
        assert_eq!(*c.diff.get_pixel(410, 310), DIFF_MARK);
        assert_ne!(*c.diff.get_pixel(10, 10), DIFF_MARK);
    }

    #[test]
    fn a_few_edge_pixels_beyond_the_slack_pass_and_one_more_fails() {
        let base = flat(960, 600, [0, 0, 0, 255]);
        let allowed = (RASTER_PIXEL_SHARE * f64::from(960 * 600)).floor() as u32;
        assert!(
            allowed > 0,
            "the share allows at least one pixel at this size"
        );
        let mut edge = base.clone();
        for x in 0..allowed {
            edge.put_pixel(x, 0, Rgba([255, 255, 255, 255]));
        }
        assert!(compare(&base, &edge).expect("same size").passes());
        edge.put_pixel(allowed, 0, Rgba([255, 255, 255, 255]));
        assert!(!compare(&base, &edge).expect("same size").passes());
    }

    #[test]
    fn a_different_size_does_not_compare() {
        let e = compare(&flat(4, 4, [0; 4]), &flat(4, 5, [0; 4])).expect_err("sizes differ");
        assert!(e.to_string().contains("4x5"), "{e}");
    }

    #[test]
    fn the_diff_keeps_a_dimmed_render_under_the_marks() {
        let base = flat(2, 1, [200, 200, 200, 255]);
        let mut actual = base.clone();
        actual.put_pixel(1, 0, Rgba([0, 0, 0, 255]));
        let c = compare(&base, &actual).expect("same size");
        assert_eq!(*c.diff.get_pixel(0, 0), Rgba([50, 50, 50, 255]));
        assert_eq!(*c.diff.get_pixel(1, 0), DIFF_MARK);
    }

    #[test]
    fn a_single_colour_capture_is_blank_and_one_odd_pixel_is_not() {
        let mut img = flat(960, 600, [255, 255, 255, 255]);
        assert!(is_blank(&img));
        img.put_pixel(959, 599, Rgba([254, 255, 255, 255]));
        assert!(!is_blank(&img));
    }

    #[test]
    fn views_are_the_sorted_png_stems() {
        let dir = std::env::temp_dir().join(format!("xtask-views-{}", std::process::id()));
        fs::create_dir_all(&dir).expect("temp dir");
        for f in ["close.png", "planet.png", "notes.txt"] {
            fs::write(dir.join(f), b"").expect("write");
        }
        assert_eq!(views(&dir).expect("read"), ["close", "planet"]);
        fs::remove_dir_all(&dir).expect("clean up");
        assert!(views(&dir).expect("missing is empty").is_empty());
    }
}
