//! The replay panel stays within a frame's budget whatever recording it holds (#146). Timings mean
//! nothing in a debug build, so the test runs only in release:
//!
//! ```text
//! cargo test --release -p cl-app --test replay_text -- --nocapture
//! ```
//!
//! Measured on a four-core container, the frame after the text arrives (median of five). When the
//! box held every text, it took 2.9 ms at 12 KiB (`cl_ui::replay::MAX_EDIT_BYTES`), 109 ms at 70 000
//! lines, 298 ms for a real match at the cap (2 772 133 bytes) and 631 ms for the longest text at
//! the cap (6 000 026 bytes); later frames reuse egui's cached layout but still hash the whole
//! text, 3.0 ms a frame at 6 MB. Every change, keystroke or reopening lays it out again. Past the
//! limit the panel now shows a summary: 1.7 ms for the frame the longest text arrives, then about
//! 30 µs a frame.
#![allow(clippy::pedantic, clippy::print_stdout)]

use std::time::{Duration, Instant};

use cl_app::viewer::{MAX_PASTE_BYTES, Viewer};
use cl_model::{Faction, TileId};
use cl_rules::Command;
use cl_session::{MAX_COMMANDS, RECORDING_TAG, command_line};
use cl_ui::replay::MAX_EDIT_BYTES;
use cl_ui::{ReplayInfo, ReplayPanel, TextSummary};

/// The most a frame of the panel may take on a release build: a quarter of a 60 Hz frame, so the
/// scene and the rest of the HUD keep the rest.
const FRAME_BUDGET: Duration = Duration::from_millis(4);

/// Frames timed after the text arrives: the first lays a new text out in two or three passes,
/// and egui settles a window over several more.
const FRAMES: usize = 20;

/// Fresh panels timed at the limit, for a median that one slow run does not move.
const SAMPLES: usize = 21;

/// The level line of the recordings here; its content does not matter to the panel.
const LEVEL: &str = "CL1;n=12;players=4";

/// The longest text a recording at the cap can be: [`MAX_COMMANDS`] of the longest command line,
/// every line end a clipboard's `\r\n`.
fn at_the_cap() -> String {
    let longest = command_line(
        Faction::Blue,
        &Command::MoveUnit {
            from: TileId(u32::MAX),
            to: TileId(u32::MAX),
        },
    );
    format!(
        "{RECORDING_TAG}\r\n{LEVEL}\r\n{}",
        format!("{longest}\r\n").repeat(MAX_COMMANDS)
    )
}

/// A recording of exactly `bytes` bytes, shaped like a real match's.
fn sized(bytes: usize) -> String {
    let factions = [Faction::Red, Faction::Yellow, Faction::Green, Faction::Blue];
    let mut text = format!("{RECORDING_TAG}\n{LEVEL}\n");
    let mut i = 0u32;
    while text.len() < bytes {
        let command = match i % 3 {
            0 => Command::MoveUnit {
                from: TileId(i % 9000),
                to: TileId(i * 7 % 9000),
            },
            1 => Command::BuildField {
                at: TileId(i % 9000),
            },
            _ => Command::EndTurn,
        };
        text.push_str(&command_line(factions[i as usize % 4], &command));
        text.push('\n');
        i += 1;
    }
    text.truncate(bytes);
    text
}

/// What the app hands the panel for a loaded recording, as during a replay.
fn info() -> ReplayInfo {
    ReplayInfo {
        position: 12,
        len: MAX_COMMANDS,
        playing: true,
        turn: 3,
        faction: Some(Faction::Red),
        last: Some("R field 17".into()),
        speeds: vec!["0.5/s".into(), "1/s".into(), "2/s".into()],
        speed: 2,
    }
}

/// A context with the panel open on a short text, warmed up so the font atlas and the window are
/// in place before anything is timed.
fn warm() -> (egui::Context, ReplayPanel) {
    let ctx = egui::Context::default();
    cl_ui::theme::apply(&ctx);
    let mut panel = ReplayPanel::default();
    panel.open = true;
    panel.set_text(sized(1024), None);
    for _ in 0..3 {
        frame(&ctx, &mut panel);
    }
    (ctx, panel)
}

/// One frame of the panel on a desktop screen, and how long `ReplayPanel::ui` and egui's end of
/// the frame took.
fn frame(ctx: &egui::Context, panel: &mut ReplayPanel) -> Duration {
    let input = egui::RawInput {
        screen_rect: Some(egui::Rect::from_min_size(
            egui::Pos2::ZERO,
            egui::vec2(1280.0, 800.0),
        )),
        ..egui::RawInput::default()
    };
    let info = info();
    let start = Instant::now();
    let mut output = ctx.run_ui(input, |ctx| {
        assert_eq!(panel.ui(ctx, Some(&info)), None, "nothing is clicked");
    });
    let took = start.elapsed();
    // No renderer here to hand the font atlas to.
    output.textures_delta.clear();
    took
}

#[test]
#[cfg_attr(
    debug_assertions,
    ignore = "times frames; run in release, see the module doc"
)]
fn r_stat_02_a_recording_at_the_cap_keeps_the_panel_within_the_frame_budget() {
    let full = at_the_cap();
    assert!(full.len() <= MAX_PASTE_BYTES, "{} bytes", full.len());
    let (ctx, mut panel) = warm();
    // PASTE, as the player would: the viewer parses it and puts it in the panel's buffer; it is
    // refused at its first command (Blue's, on Red's turn), so it stays there to copy or clear.
    let mut viewer = Viewer::default();
    *viewer.clipboard_slot().borrow_mut() = Some(Ok(full.clone()));
    viewer.poll_clipboard(&mut panel);
    assert_eq!(panel.text(), full);
    assert_eq!(
        panel.summary(),
        Some(TextSummary {
            commands: MAX_COMMANDS,
            turns: None,
        })
    );
    assert!(panel.summarised());
    let times: Vec<Duration> = (0..FRAMES).map(|_| frame(&ctx, &mut panel)).collect();
    let slowest = times.iter().max().copied().unwrap_or_default();
    println!(
        "{} bytes at the cap, summarised: first frame {:?}, slowest of {FRAMES} {slowest:?}",
        full.len(),
        times[0]
    );
    assert!(slowest < FRAME_BUDGET, "a frame took {slowest:?}");

    // The same budget is what sets the limit: re-measure the box just under it, as recorded on
    // `MAX_EDIT_BYTES`. A slower machine moves the numbers, so they are printed, not asserted.
    let mut first: Vec<Duration> = (0..SAMPLES)
        .map(|_| {
            let (ctx, mut panel) = warm();
            panel.set_text(sized(MAX_EDIT_BYTES), None);
            assert!(!panel.summarised());
            frame(&ctx, &mut panel)
        })
        .collect();
    first.sort();
    println!(
        "{MAX_EDIT_BYTES} bytes in the box: the frame that lays it out, median of {SAMPLES} {:?}",
        first[SAMPLES / 2]
    );
}
