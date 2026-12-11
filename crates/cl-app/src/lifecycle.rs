//! Whether the app draws at all: the pause while it is backgrounded or hidden.
//!
//! winit reports two independent reasons not to draw, and the app is paused while either holds:
//!
//! - **Suspended** — `ApplicationHandler::suspended`. Android sends it when the native window is
//!   destroyed (the app left the screen), iOS when the app resigns active (the app switcher, a call,
//!   Control Center), and the web when the page goes into the back-forward cache.
//! - **Occluded** — `WindowEvent::Occluded`. The web sends it from `document.visibilitychange` (a
//!   hidden tab, a minimised window) and when the canvas scrolls out of view; iOS sends it when the
//!   app enters the background.
//!
//! While paused the redraw does nothing, so it never asks for the next one and the loop stops: no
//! GPU work, no clock advanced. Coming back asks for one redraw and the loop runs again. The clocks
//! are not re-timed: their first frame back is the frame after a stall that [`Clocks`] already
//! handles — the drift moves on by at most [`crate::clocks::SKY_DT_MAX`], and the surf and stars
//! step once.
//!
//! Animations timed against the clock rather than stepped by it — the camera follow — are fed
//! [`Frame::shown_ms`] instead: the frame time with every pause taken out, so a glide that was
//! playing when the app went away picks up where it stood instead of having finished meanwhile.

use crate::clocks::{Clocks, Tick};

/// What a lifecycle event changed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Transition {
    /// The app was drawing and is now paused.
    Paused,
    /// The app was paused and draws again: ask for a redraw to restart the loop.
    Resumed,
    /// Still drawing, or still paused.
    Unchanged,
}

/// One drawn frame.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Frame {
    /// What the animation clocks ask the scene to change.
    pub tick: Tick,
    /// The frame's time in milliseconds on a clock that stood still while the app was paused:
    /// the real time less every stretch between the last frame drawn before a pause and the first
    /// one after it.
    pub shown_ms: f64,
}

/// The animation clocks behind the pause: they advance only on frames that are drawn.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Pacer {
    suspended: bool,
    occluded: bool,
    clocks: Clocks,
    /// Time of the last frame drawn, in milliseconds.
    last: Option<f64>,
    /// A pause began since the last frame drawn.
    paused_since_last: bool,
    /// Milliseconds spent paused so far.
    hidden_ms: f64,
}

impl Pacer {
    /// A running pacer whose clocks are timed from `now`, with or without reduced motion.
    pub fn new(now: f64, reduced: bool) -> Self {
        Self {
            suspended: false,
            occluded: false,
            clocks: Clocks::new(now, reduced),
            last: None,
            paused_since_last: false,
            hidden_ms: 0.0,
        }
    }

    /// Whether frames are drawn.
    pub fn running(&self) -> bool {
        !self.suspended && !self.occluded
    }

    /// The clocks, as the last drawn frame left them.
    pub fn clocks(&self) -> &Clocks {
        &self.clocks
    }

    /// The app was suspended (`ApplicationHandler::suspended`).
    pub fn suspend(&mut self) -> Transition {
        self.set(true, self.occluded)
    }

    /// The app was resumed (`ApplicationHandler::resumed`).
    pub fn resume(&mut self) -> Transition {
        self.set(false, self.occluded)
    }

    /// The window was hidden or shown (`WindowEvent::Occluded`).
    pub fn occlude(&mut self, occluded: bool) -> Transition {
        self.set(self.suspended, occluded)
    }

    fn set(&mut self, suspended: bool, occluded: bool) -> Transition {
        let was = self.running();
        self.suspended = suspended;
        self.occluded = occluded;
        match (was, self.running()) {
            (true, false) => {
                self.paused_since_last = true;
                Transition::Paused
            }
            (false, true) => Transition::Resumed,
            _ => Transition::Unchanged,
        }
    }

    /// The frame at `now`, in milliseconds, under the system's current reduce-motion switch, or
    /// `None` while paused, when nothing advances and nothing is drawn.
    pub fn frame(&mut self, now: f64, reduced: bool) -> Option<Frame> {
        if !self.running() {
            return None;
        }
        if self.paused_since_last {
            self.paused_since_last = false;
            if let Some(last) = self.last {
                // The lower bound only guards a clock running backwards, which `now_ms` never does.
                self.hidden_ms += (now - last).max(0.0);
            }
        }
        self.last = Some(now);
        self.clocks.set_reduced(reduced);
        Some(Frame {
            tick: self.clocks.advance(now),
            shown_ms: now - self.hidden_ms,
        })
    }
}

#[cfg(test)]
#[allow(clippy::pedantic)]
mod tests {
    use super::*;
    use crate::clocks::{FOAM_MS, SKY_DT_MAX};
    use cl_pixelart::CLOUD_DRIFT;

    const DT: f64 = 1000.0 / 60.0;

    /// A lifecycle event, applied to a pacer.
    type Event = fn(&mut Pacer) -> Transition;

    /// A pacer and a fake clock that only moves when told to.
    struct Rig {
        pacer: Pacer,
        now: f64,
    }

    impl Rig {
        fn new(reduced: bool) -> Self {
            Self {
                pacer: Pacer::new(0.0, reduced),
                now: 0.0,
            }
        }

        /// Runs `n` frames at 60 Hz and returns the last tick.
        fn run(&mut self, n: u32, reduced: bool) -> Option<Tick> {
            let mut last = None;
            for _ in 0..n {
                self.now += DT;
                last = self.pacer.frame(self.now, reduced).map(|f| f.tick);
            }
            last
        }

        fn phase(&self) -> f64 {
            self.pacer.clocks().sky_phase()
        }
    }

    #[test]
    fn a_new_pacer_runs() {
        let mut rig = Rig::new(false);
        assert!(rig.pacer.running());
        assert!(rig.run(1, false).is_some());
    }

    #[test]
    fn every_way_in_and_out_of_the_pause() {
        // (event, running after it, transition), from a running start, in order.
        let mut p = Pacer::new(0.0, false);
        let steps: [(&str, Event, bool, Transition); 12] = [
            ("suspend", |p| p.suspend(), false, Transition::Paused),
            (
                "suspend again",
                |p| p.suspend(),
                false,
                Transition::Unchanged,
            ),
            ("resume", |p| p.resume(), true, Transition::Resumed),
            ("resume again", |p| p.resume(), true, Transition::Unchanged),
            ("hide", |p| p.occlude(true), false, Transition::Paused),
            (
                "hide again",
                |p| p.occlude(true),
                false,
                Transition::Unchanged,
            ),
            ("show", |p| p.occlude(false), true, Transition::Resumed),
            (
                "show again",
                |p| p.occlude(false),
                true,
                Transition::Unchanged,
            ),
            // Both at once: the app runs only when both have cleared, in either order.
            ("hide", |p| p.occlude(true), false, Transition::Paused),
            (
                "suspend while hidden",
                |p| p.suspend(),
                false,
                Transition::Unchanged,
            ),
            (
                "show while suspended",
                |p| p.occlude(false),
                false,
                Transition::Unchanged,
            ),
            ("resume", |p| p.resume(), true, Transition::Resumed),
        ];
        for (name, event, running, want) in steps {
            assert_eq!(event(&mut p), want, "{name}");
            assert_eq!(p.running(), running, "{name}");
        }
        // And the other order: suspended first, resumed while still hidden.
        assert_eq!(p.suspend(), Transition::Paused);
        assert_eq!(p.occlude(true), Transition::Unchanged);
        assert_eq!(p.resume(), Transition::Unchanged);
        assert!(!p.running());
        assert_eq!(p.occlude(false), Transition::Resumed);
        assert!(p.running());
    }

    #[test]
    fn nothing_advances_while_paused() {
        for pause in [Pacer::suspend as Event, |p| p.occlude(true)] {
            let mut rig = Rig::new(false);
            rig.run(120, false);
            pause(&mut rig.pacer);
            let held = *rig.pacer.clocks();
            // Ten minutes of redraw requests that still arrive — egui, a resize — draw nothing.
            assert_eq!(rig.run(36_000, false), None);
            assert_eq!(*rig.pacer.clocks(), held);
        }
    }

    #[test]
    fn coming_back_moves_the_sky_by_at_most_the_cap_and_steps_once() {
        let resumes: [(Event, Event); 2] = [
            (|p| p.suspend(), |p| p.resume()),
            (|p| p.occlude(true), |p| p.occlude(false)),
        ];
        for (pause, resume) in resumes {
            let mut rig = Rig::new(false);
            rig.run(120, false);
            let before = rig.phase();
            let surf = rig.pacer.clocks().surf_frame();
            assert_eq!(pause(&mut rig.pacer), Transition::Paused);
            // Five minutes in the background.
            rig.now += 5.0 * 60_000.0;
            assert_eq!(resume(&mut rig.pacer), Transition::Resumed);
            let back = rig.run(1, false).expect("drawing again");
            let turned = rig.phase() - before;
            assert!(
                turned <= CLOUD_DRIFT * SKY_DT_MAX + 1e-12,
                "the sky jumped {turned} turns"
            );
            assert_eq!(back.surf, Some((surf + 1) % cl_pixelart::FOAM_FRAMES));
            assert_eq!(back.stars, Some(rig.now));
            // The frame after is an ordinary one: one frame's drift, no step.
            let before = rig.phase();
            let next = rig.run(1, false).unwrap();
            assert_eq!((next.surf, next.stars), (None, None));
            assert!((rig.phase() - before - CLOUD_DRIFT * DT / 1000.0).abs() < 1e-12);
        }
    }

    #[test]
    fn a_pause_shorter_than_a_frame_leaves_the_clocks_as_they_were() {
        let mut rig = Rig::new(false);
        rig.run(3, false);
        rig.pacer.suspend();
        rig.pacer.resume();
        let mut plain = Rig::new(false);
        plain.run(3, false);
        assert_eq!(rig.run(30, false), plain.run(30, false));
        assert_eq!(rig.pacer.clocks(), plain.pacer.clocks());
    }

    #[test]
    fn reduced_motion_switched_on_holds_everything_where_it_is() {
        let mut rig = Rig::new(false);
        // Long enough for the surf to have left its first frame.
        rig.run((FOAM_MS / DT) as u32 * 3, false);
        let surf = rig.pacer.clocks().surf_frame();
        let phase = rig.phase();
        assert_ne!(surf, 0);
        for _ in 0..600 {
            let t = rig.run(1, true).unwrap();
            assert_eq!((t.surf, t.stars), (None, None));
        }
        assert!(rig.pacer.clocks().reduced());
        assert_eq!(rig.pacer.clocks().surf_frame(), surf);
        assert_eq!(rig.phase(), phase);
    }

    #[test]
    fn reduced_motion_switched_off_animates_again_without_a_jump() {
        let mut rig = Rig::new(true);
        rig.run(600, true);
        assert_eq!(rig.phase(), 0.0);
        let back = rig.run(1, false).unwrap();
        assert!(!rig.pacer.clocks().reduced());
        // One frame of drift, not the ten seconds that were held.
        assert!((rig.phase() - CLOUD_DRIFT * DT / 1000.0).abs() < 1e-12);
        // The stepped clocks have been waiting far longer than a period, so they step at once.
        assert_eq!(back.surf, Some(1));
        assert_eq!(back.stars, Some(rig.now));
    }

    #[test]
    fn the_switch_is_read_on_every_drawn_frame_only() {
        let mut rig = Rig::new(false);
        rig.pacer.occlude(true);
        // A frame requested while hidden neither draws nor takes the switch.
        assert_eq!(rig.run(1, true), None);
        assert!(!rig.pacer.clocks().reduced());
        rig.pacer.occlude(false);
        rig.run(1, true);
        assert!(rig.pacer.clocks().reduced());
    }

    #[test]
    fn the_shown_clock_leaves_out_every_pause() {
        let mut rig = Rig::new(false);
        let shown = |rig: &mut Rig| rig.pacer.frame(rig.now, false).unwrap().shown_ms;
        let close = |got: f64, want: f64| assert!((got - want).abs() < 1e-9, "{got} vs {want}");
        rig.now = 1000.0;
        close(shown(&mut rig), 1000.0);
        rig.now += DT;
        close(shown(&mut rig), 1000.0 + DT);
        // Hidden for a minute: the first frame back stands where the last one before it did.
        rig.pacer.occlude(true);
        rig.now += 60_000.0;
        rig.pacer.occlude(false);
        close(shown(&mut rig), 1000.0 + DT);
        rig.now += DT;
        close(shown(&mut rig), 1000.0 + 2.0 * DT);
        // Suspended twice before a frame is drawn: still one gap, still taken out whole.
        rig.pacer.suspend();
        rig.now += 5000.0;
        rig.pacer.resume();
        rig.pacer.suspend();
        rig.now += 5000.0;
        rig.pacer.resume();
        close(shown(&mut rig), 1000.0 + 2.0 * DT);
        // A frame requested while paused draws nothing and moves nothing.
        rig.pacer.occlude(true);
        rig.now += 3000.0;
        assert_eq!(rig.pacer.frame(rig.now, false), None);
        rig.now += 3000.0;
        rig.pacer.occlude(false);
        close(shown(&mut rig), 1000.0 + 2.0 * DT);
    }

    #[test]
    fn without_a_pause_the_shown_clock_is_the_real_one() {
        let mut p = Pacer::new(0.0, false);
        for i in 1..=600 {
            let now = f64::from(i) * DT;
            assert_eq!(p.frame(now, false).unwrap().shown_ms, now);
        }
    }
}
