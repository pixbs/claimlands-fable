//! The animation clocks of prototype section 8 (`frame`, `stepSky`, `stepStars`): the surf, the star
//! flicker and the cloud drift; and the game's own [`StarClock`], which turns the availability
//! stars (R-UI-01, R-UI-02).
//!
//! None of them reads a clock. Each is a small state that the redraw advances with the time of the
//! frame, so what it does is a function of the frame times it has been fed and nothing else — which
//! is what lets the tests below replay any frame rate exactly. The one clock in the game stays
//! `time::now_ms`, which the redraw reads once and hands to [`Clocks::advance`].
//!
//! The stepped clocks reproduce the prototype's gate rather than a free-running `floor(t / period)`:
//! a step fires on the first frame *strictly more* than the period after the previous step, and the
//! next period counts from that frame. At 60 frames a second the surf therefore steps every ninth
//! frame (150 ms) and the stars every seventh (≈117 ms), exactly as they do in the prototype.
//!
//! The see-through hole is not here: it follows the camera's distance, not time
//! ([`crate::Planet::set_camera_distance`]), and it keeps following it under reduced motion.

use cl_pixelart::{CLOUD_DRIFT, FOAM_FRAMES, drift_offset};
use cl_scenery::{FLICKER_MS, StarClock};

/// The surf steps one frame every this many milliseconds: a deliberate seven frames a second.
pub const FOAM_MS: f64 = 140.0;
/// The most one frame may advance the cloud drift, in seconds. After a stall — a hidden tab, a
/// breakpoint — the sky moves on by this much instead of jumping the whole gap.
pub const SKY_DT_MAX: f64 = 0.1;

/// A stepped clock: it fires on the first frame strictly more than `period` milliseconds after it
/// last fired. The prototype's `if (now - at > PERIOD) { at = now; … }`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Stepper {
    period: f64,
    /// When it last fired. Zero at the start, as the prototype's `foamAt` and `starAt` are, so the
    /// first frame after start-up steps at once.
    at: f64,
}

impl Stepper {
    /// A stepper with the given period, in milliseconds, that has not fired yet.
    pub const fn new(period: f64) -> Self {
        Self { period, at: 0.0 }
    }

    /// Whether the frame at `now` (milliseconds) is a step. When it is, the next period counts
    /// from `now`.
    pub fn tick(&mut self, now: f64) -> bool {
        if now - self.at > self.period {
            self.at = now;
            true
        } else {
            false
        }
    }
}

/// The surf: which of the [`FOAM_FRAMES`] frames of the foam sheet is showing.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Surf {
    step: Stepper,
    frame: u32,
}

impl Default for Surf {
    fn default() -> Self {
        Self {
            step: Stepper::new(FOAM_MS),
            frame: 0,
        }
    }
}

impl Surf {
    /// The frame showing now.
    pub fn frame(&self) -> u32 {
        self.frame
    }

    /// Advances to `now` and returns the new frame when it changed.
    pub fn advance(&mut self, now: f64) -> Option<u32> {
        if !self.step.tick(now) {
            return None;
        }
        self.frame = (self.frame + 1) % FOAM_FRAMES;
        Some(self.frame)
    }
}

/// The cloud drift: how far round the sky has turned, in turns.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Drift {
    /// Time of the previous frame, in milliseconds.
    at: f64,
    /// Turns, in `0..1`.
    phase: f64,
}

impl Drift {
    /// A sky that has not turned, timed from `now`.
    pub fn new(now: f64) -> Self {
        Self {
            at: now,
            phase: 0.0,
        }
    }

    /// Turns so far, in `0..1`.
    pub fn phase(&self) -> f64 {
        self.phase
    }

    /// Advances to `now` and returns the sky's texture offset, snapped to whole texels
    /// ([`drift_offset`]). `moving` false holds the sky where it is but still takes the time, so
    /// resuming does not jump — the prototype's `stepSky(reduced ? 0 : dt, …)`.
    pub fn advance(&mut self, now: f64, moving: bool) -> f64 {
        // The lower bound only guards a clock running backwards, which `now_ms` never does.
        let dt = ((now - self.at) / 1000.0).clamp(0.0, SKY_DT_MAX);
        self.at = now;
        if moving {
            self.phase = (self.phase + CLOUD_DRIFT * dt) % 1.0;
        }
        drift_offset(self.phase)
    }
}

/// What one frame of the clocks asks the scene to change.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Tick {
    /// The surf's new frame, when it stepped.
    pub surf: Option<u32>,
    /// The time to flicker the stars to, in milliseconds, when they stepped.
    pub stars: Option<f64>,
    /// The sky's texture offset, every frame.
    pub sky: f64,
    /// The availability stars' [`StarClock`] reading, in seconds into their turn, every frame.
    pub spin: f64,
}

/// Every animation clock, advanced once per frame.
///
/// Reduced motion stops the drift, the flicker and the surf, as the prototype does; the stars keep
/// their built brightness and the surf its first frame. It also stops the availability stars'
/// turn, which holds the angle it had, as the reference pack's viewer pauses it.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Clocks {
    surf: Surf,
    stars: Stepper,
    sky: Drift,
    spin: StarClock,
    /// Time of the previous frame, in milliseconds: the star clock moves by the frame's length.
    at: f64,
    reduced: bool,
}

impl Clocks {
    /// Clocks timed from `now`, with or without reduced motion.
    pub fn new(now: f64, reduced: bool) -> Self {
        Self {
            surf: Surf::default(),
            stars: Stepper::new(FLICKER_MS),
            sky: Drift::new(now),
            spin: StarClock::default(),
            at: now,
            reduced,
        }
    }

    /// Whether reduced motion holds the clocks still.
    pub fn reduced(&self) -> bool {
        self.reduced
    }

    /// Follows the system's reduce-motion switch when it changes while the game runs. Switching it
    /// on holds the surf, the stars and the sky where they are, rather than snapping them back to
    /// their start-up stills, which would itself be a movement; switching it off lets them go on
    /// from there, the drift without a jump because it kept taking the time.
    pub fn set_reduced(&mut self, reduced: bool) {
        self.reduced = reduced;
    }

    /// The surf frame showing now.
    pub fn surf_frame(&self) -> u32 {
        self.surf.frame()
    }

    /// How far round the sky has turned, in turns.
    pub fn sky_phase(&self) -> f64 {
        self.sky.phase()
    }

    /// Advances every clock to the frame at `now`, in milliseconds.
    pub fn advance(&mut self, now: f64) -> Tick {
        let sky = self.sky.advance(now, !self.reduced);
        // `StarClock` holds still under reduced motion and ignores a frame clock that stood still
        // or ran backwards, so it takes the raw step.
        self.spin.advance((now - self.at) / 1000.0, self.reduced);
        self.at = now;
        let spin = self.spin.seconds();
        if self.reduced {
            return Tick {
                surf: None,
                stars: None,
                sky,
                spin,
            };
        }
        Tick {
            surf: self.surf.advance(now),
            stars: self.stars.tick(now).then_some(now),
            sky,
            spin,
        }
    }
}

#[cfg(test)]
#[allow(clippy::pedantic)]
mod tests {
    use super::*;
    use cl_pixelart::CLOUD_TEX_W;
    use cl_scenery::STAR_PERIOD_S;

    /// The frames, by index, on which a stepper of `period` fires over `n` frames `dt` apart,
    /// starting at `start`.
    fn steps(period: f64, start: f64, dt: f64, n: u32) -> Vec<u32> {
        let mut s = Stepper::new(period);
        (0..n)
            .filter(|&i| s.tick(start + f64::from(i) * dt))
            .collect()
    }

    #[test]
    fn a_step_needs_strictly_more_than_the_period() {
        let mut s = Stepper::new(140.0);
        assert!(!s.tick(140.0), "exactly one period is not enough");
        assert!(s.tick(140.5));
        assert!(!s.tick(280.5));
        assert!(s.tick(280.6));
    }

    #[test]
    fn the_first_frame_after_start_up_steps() {
        // `foamAt` and `starAt` start at zero, and the page has been up longer than a period.
        assert_eq!(steps(FOAM_MS, 1000.0, 1000.0 / 60.0, 1), vec![0]);
        assert_eq!(steps(FLICKER_MS, 1000.0, 1000.0 / 60.0, 1), vec![0]);
    }

    #[test]
    fn the_surf_steps_every_ninth_frame_at_sixty_hertz() {
        // 140 ms is 8.4 frames; the gate waits for the ninth, so the surf runs at 6.7 steps a second.
        let got = steps(FOAM_MS, 1000.0, 1000.0 / 60.0, 40);
        assert_eq!(got, vec![0, 9, 18, 27, 36]);
    }

    #[test]
    fn the_stars_step_every_seventh_frame_at_sixty_hertz() {
        let got = steps(FLICKER_MS, 1000.0, 1000.0 / 60.0, 30);
        assert_eq!(got, vec![0, 7, 14, 21, 28]);
    }

    #[test]
    fn the_period_counts_from_the_frame_that_stepped() {
        // At 120 Hz the surf steps every seventeenth frame, so it does not drift against a
        // free-running 140 ms grid but falls behind it by a fraction of a frame each step.
        let got = steps(FOAM_MS, 1000.0, 1000.0 / 120.0, 60);
        assert_eq!(got, vec![0, 17, 34, 51]);
        // A slow frame rate steps every frame once a frame outlasts the period.
        assert_eq!(steps(FOAM_MS, 1000.0, 200.0, 5), vec![0, 1, 2, 3, 4]);
    }

    #[test]
    fn the_surf_cycles_through_every_frame_of_the_sheet() {
        let mut surf = Surf::default();
        assert_eq!(surf.frame(), 0);
        let mut seen = Vec::new();
        for i in 1..=FOAM_FRAMES * 2 {
            seen.push(surf.advance(f64::from(i) * 141.0).unwrap());
        }
        let want: Vec<u32> = (1..=FOAM_FRAMES * 2).map(|i| i % FOAM_FRAMES).collect();
        assert_eq!(seen, want);
        assert_eq!(surf.advance(FOAM_FRAMES as f64 * 2.0 * 141.0 + 1.0), None);
    }

    #[test]
    fn the_sky_turns_at_the_drift_rate() {
        // Sixty frames a second for ten seconds: 0.016 turns, never capped.
        let mut d = Drift::new(0.0);
        for i in 1..=600 {
            d.advance(f64::from(i) * 1000.0 / 60.0, true);
        }
        assert!(
            (d.phase() - CLOUD_DRIFT * 10.0).abs() < 1e-12,
            "{}",
            d.phase()
        );
        // One lap takes about ten minutes.
        assert!((1.0 / CLOUD_DRIFT / 60.0 - 10.4).abs() < 0.05);
    }

    #[test]
    fn the_sky_moves_in_whole_texels() {
        let w = f64::from(CLOUD_TEX_W);
        let mut d = Drift::new(0.0);
        let mut last = 0.0;
        for i in 1..=6000 {
            let off = d.advance(f64::from(i) * 1000.0 / 60.0, true);
            assert_eq!(off, drift_offset(d.phase()));
            let texels = off * w;
            let frac = texels - texels.floor();
            assert!(frac < 1e-9 || frac > 1.0 - 1e-9, "{texels}");
            // Never backwards, and never more than one texel in a frame at this rate.
            assert!(off >= last && off - last <= 1.0 / w + 1e-12);
            last = off;
        }
        // 100 s at 0.0016 turns a second is 0.16 turns: 148.48 texels, shown as 148.
        assert_eq!(last, 148.0 / w);
    }

    #[test]
    fn a_stall_advances_the_sky_by_at_most_a_tenth_of_a_second() {
        let mut d = Drift::new(0.0);
        d.advance(60_000.0, true);
        assert_eq!(d.phase(), CLOUD_DRIFT * SKY_DT_MAX);
        // A clock that ran backwards would not turn the sky back.
        d.advance(10.0, true);
        assert_eq!(d.phase(), CLOUD_DRIFT * SKY_DT_MAX);
    }

    #[test]
    fn the_sky_wraps_after_a_whole_turn() {
        let mut d = Drift {
            at: 0.0,
            phase: 1.0 - CLOUD_DRIFT * 0.05,
        };
        d.advance(100.0, true);
        assert!(d.phase() >= 0.0 && d.phase() < 1.0);
        assert!(
            (d.phase() - CLOUD_DRIFT * 0.05).abs() < 1e-12,
            "{}",
            d.phase()
        );
    }

    #[test]
    fn a_held_sky_still_takes_the_time_so_it_resumes_without_a_jump() {
        let mut d = Drift::new(0.0);
        for i in 1..=600 {
            assert_eq!(d.advance(f64::from(i) * 1000.0 / 60.0, false), 0.0);
        }
        assert_eq!(d.phase(), 0.0);
        // Ten seconds held, then one frame moving: one frame's worth of turn, not ten seconds'.
        d.advance(10_000.0 + 1000.0 / 60.0, true);
        assert!(
            (d.phase() - CLOUD_DRIFT / 60.0).abs() < 1e-12,
            "{}",
            d.phase()
        );
    }

    #[test]
    fn after_a_hidden_tab_everything_steps_at_once_and_the_sky_moves_a_tenth_of_a_second() {
        // `requestAnimationFrame` stops while the tab is hidden, so the next frame comes minutes
        // later: the stepped clocks fire on it, and the drift is capped.
        let mut c = Clocks::new(0.0, false);
        let mut now = 0.0;
        for _ in 0..120 {
            now += 1000.0 / 60.0;
            c.advance(now);
        }
        let before = c.sky.phase();
        let surf = c.surf.frame();
        now += 5.0 * 60_000.0;
        let t = c.advance(now);
        assert_eq!(t.surf, Some((surf + 1) % FOAM_FRAMES));
        assert_eq!(t.stars, Some(now));
        assert!((c.sky.phase() - before - CLOUD_DRIFT * SKY_DT_MAX).abs() < 1e-12);
        // And the next frame is an ordinary one again.
        let t = c.advance(now + 1000.0 / 60.0);
        assert_eq!((t.surf, t.stars), (None, None));
    }

    #[test]
    fn hours_of_frames_keep_the_cadence_and_the_phase_in_range() {
        // Four hours at 60 Hz: the absolute times grow large, but the gates compare differences
        // and the phase wraps, so nothing drifts.
        let mut c = Clocks::new(0.0, false);
        let dt = 1000.0 / 60.0;
        let (mut surf, mut stars) = (0u32, 0u32);
        let frames = 4 * 3600 * 60;
        for i in 1..=frames {
            let t = c.advance(f64::from(i) * dt);
            surf += u32::from(t.surf.is_some());
            stars += u32::from(t.stars.is_some());
            assert!((0.0..=1.0).contains(&t.sky));
        }
        assert_eq!(surf, frames / 9);
        assert_eq!(stars, frames / 7);
        let want = (CLOUD_DRIFT * 4.0 * 3600.0) % 1.0;
        assert!(
            (c.sky.phase() - want).abs() < 1e-9,
            "{} vs {want}",
            c.sky.phase()
        );
    }

    #[test]
    fn reduced_motion_holds_drift_flicker_and_surf() {
        let mut c = Clocks::new(0.0, true);
        assert!(c.reduced());
        for i in 1..=600 {
            let t = c.advance(f64::from(i) * 1000.0 / 60.0);
            assert_eq!(
                t,
                Tick {
                    surf: None,
                    stars: None,
                    sky: 0.0,
                    spin: 0.0,
                }
            );
        }
    }

    #[test]
    fn the_availability_stars_turn_with_frame_time_and_wrap_each_period() {
        let mut c = Clocks::new(1000.0, false);
        let dt = 1000.0 / 60.0;
        let mut last = 0.0;
        for i in 1..=60 {
            let t = c.advance(1000.0 + f64::from(i) * dt);
            assert!(t.spin > last, "frame {i} turns the star on");
            last = t.spin;
        }
        assert!((last - 1.0).abs() < 1e-9, "one second of frames: {last}");
        // Nine more seconds: past one eight-second turn, so the clock has wrapped.
        let t = c.advance(1000.0 + 60.0 * dt + 9000.0);
        assert!((t.spin - (10.0 - STAR_PERIOD_S)).abs() < 1e-9, "{}", t.spin);
        // A frame clock that stood still leaves the star where it was.
        assert_eq!(c.advance(1000.0 + 60.0 * dt + 9000.0).spin, t.spin);
    }

    #[test]
    fn switching_reduced_motion_on_mid_game_holds_the_star_where_it_is() {
        let mut c = Clocks::new(0.0, false);
        let held = c.advance(2000.0).spin;
        assert!((held - 2.0).abs() < 1e-12);
        c.set_reduced(true);
        assert_eq!(c.advance(3000.0).spin, held);
        assert_eq!(c.advance(9000.0).spin, held);
        // And off again: it goes on from there by the next frame's length only.
        c.set_reduced(false);
        assert!((c.advance(9500.0).spin - (held + 0.5)).abs() < 1e-12);
    }

    #[test]
    fn reduced_motion_holds_the_availability_stars_at_their_angle() {
        let mut c = Clocks::new(0.0, true);
        for i in 1..=600 {
            assert_eq!(c.advance(f64::from(i) * 1000.0 / 60.0).spin, 0.0);
        }
    }

    #[test]
    fn clocks_step_independently() {
        let mut c = Clocks::new(0.0, false);
        assert!(!c.reduced());
        let mut surf = Vec::new();
        let mut stars = Vec::new();
        for i in 1..=60 {
            let now = f64::from(i) * 1000.0 / 60.0;
            let t = c.advance(now);
            if let Some(f) = t.surf {
                surf.push((i, f));
            }
            if let Some(s) = t.stars {
                assert_eq!(s, now, "the stars flicker to the frame's own time");
                stars.push(i);
            }
        }
        // The first frame at 16.7 ms is not yet past either period from a zero origin.
        assert_eq!(
            surf,
            vec![(9, 1), (18, 2), (27, 3), (36, 4), (45, 5), (54, 6)]
        );
        assert_eq!(stars, vec![7, 14, 21, 28, 35, 42, 49, 56]);
    }
}
