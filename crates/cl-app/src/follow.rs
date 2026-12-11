//! The camera following another faction's moves (R-TURN-04).
//!
//! The camera never leaves `+z` (`hex-planet.html` 3099–3100), so the point of the planet straight
//! under it — the *sub-camera point* — is wherever the planet's orientation puts world `+z`. To show
//! a tile the follow turns the planet, never the camera, exactly as a drag does: each turn is a
//! rotation applied in front of the current orientation, as `spinBy` premultiplies
//! (`hex-planet.html` 2904–2911). The rotation for one stop is the shortest arc that carries the
//! tile's centre onto `+z`, and the glide walks that arc at a constant axis, which is a slerp from
//! the old orientation to the new one.
//!
//! Everything that decides where the camera goes is a pure function of the events, the board and
//! the orientation it starts from: [`focus`] picks the tile an event is about, [`stops`] the tiles a
//! batch visits, [`aim`] the arc to one of them, [`glide_ms`] and [`fit`] the timing. The math is
//! `f64` with `cl_noise::js` and `libm` (`docs/design/porting.md`), so a replay follows the same
//! path on every platform; only the result is narrowed to the trackball's `f32`.
//!
//! [`Follow`] plays the stops back against the frame clock. It is fed only with the moves of a
//! faction no human at this screen controls, and a press of the pointer cuts it short where it is.

use std::collections::VecDeque;
use std::f64::consts::PI;

use cl_hexsphere::HexSphere;
use cl_model::{Cover, TileId};
use cl_noise::js::{cos, hypot, sin};
use cl_noise::vec::{V3, add, cross, dot, len, mul};
use cl_rules::{DeathCause, Event};
use glam::Quat;

/// Even the shortest glide takes this long, so a hop to a neighbouring tile reads as a move rather
/// than a jolt.
pub const GLIDE_MS_MIN: f64 = 250.0;
/// A glide to the far side of the planet (half a turn) takes this long; between the two the time
/// grows with the angle.
pub const GLIDE_MS_MAX: f64 = 900.0;
/// How long the camera rests on each stop, so the human sees what happened there.
pub const PAUSE_MS: f64 = 450.0;
/// The most one faction's turn may hold the camera. A turn with more stops than fit has every glide
/// and pause shortened by the same factor, so a busy turn plays faster instead of longer.
pub const TURN_BUDGET_MS: f64 = 8000.0;
/// Below this length the axis of an arc is rounding noise: the tile is already on the sub-camera
/// point or straight behind it.
pub const AXIS_EPS: f64 = 1e-9;

/// World `+z`, the direction of the camera from the planet's centre.
const SUB_CAMERA: V3 = [0.0, 0.0, 1.0];
/// The camera's up (`camera.matrixWorld` column 1). A tile straight behind the planet has no
/// shortest arc, so it comes round about this axis — a yaw, as a sideways drag would turn it.
const CAMERA_UP: V3 = [0.0, 1.0, 0.0];

/// A rotation as a unit quaternion in double precision.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Rot {
    /// Scalar part.
    pub w: f64,
    /// Vector part.
    pub v: V3,
}

impl Rot {
    /// No rotation.
    pub const IDENTITY: Rot = Rot {
        w: 1.0,
        v: [0.0, 0.0, 0.0],
    };

    /// A turn of `angle` radians about the unit `axis`.
    pub fn from_axis_angle(axis: V3, angle: f64) -> Rot {
        let half = angle * 0.5;
        Rot {
            w: cos(half),
            v: mul(axis, sin(half)),
        }
    }

    /// This rotation applied after `first`: the Hamilton product `self · first`.
    fn after(self, first: Rot) -> Rot {
        let (a, b) = (self, first);
        Rot {
            w: a.w * b.w - dot(a.v, b.v),
            v: add(add(mul(b.v, a.w), mul(a.v, b.w)), cross(a.v, b.v)),
        }
    }

    /// The same rotation scaled back to unit length, so chained turns do not drift into a scale.
    #[must_use]
    pub fn normalize(self) -> Rot {
        let l = hypot(&[self.w, self.v[0], self.v[1], self.v[2]]);
        if l == 0.0 || l.is_nan() {
            return Rot::IDENTITY;
        }
        Rot {
            w: self.w / l,
            v: mul(self.v, 1.0 / l),
        }
    }

    /// Where the rotation carries `p`.
    pub fn apply(self, p: V3) -> V3 {
        // p + w t + v × t with t = 2 v × p: the quaternion sandwich without building a matrix.
        let t = mul(cross(self.v, p), 2.0);
        add(add(p, mul(t, self.w)), cross(self.v, t))
    }

    /// From the trackball's orientation.
    pub fn from_quat(q: Quat) -> Rot {
        Rot {
            w: f64::from(q.w),
            v: [f64::from(q.x), f64::from(q.y), f64::from(q.z)],
        }
        .normalize()
    }

    /// To the trackball's orientation.
    #[allow(clippy::cast_possible_truncation)] // the trackball is f32; the path was planned in f64
    pub fn to_quat(self) -> Quat {
        Quat::from_xyzw(
            self.v[0] as f32,
            self.v[1] as f32,
            self.v[2] as f32,
            self.w as f32,
        )
        .normalize()
    }
}

/// The turn that brings one tile to the sub-camera point: `angle` radians about the unit `axis`,
/// applied in front of the planet's orientation.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Arc {
    /// Unit axis in world space.
    pub axis: V3,
    /// Radians, in `0..=π`.
    pub angle: f64,
}

impl Arc {
    /// The part of the turn done at `fraction` (0 to 1) of the way along.
    pub fn at(self, fraction: f64) -> Rot {
        Rot::from_axis_angle(self.axis, self.angle * fraction)
    }
}

/// When the camera shows one stop, in milliseconds after the moment its events were handed to
/// [`Follow::watch`]: from the start of the glide to it until the end of the pause on it.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Window {
    /// The glide toward the stop begins.
    pub begin: f64,
    /// The pause on the stop ends.
    pub end: f64,
}

/// The tile an event is about, when it is one of the acting faction's moves.
///
/// End-of-turn bookkeeping is not a move and is not followed: treasuries, hungry towns, units that
/// starve (R-UNIT-03), and forest growth (R-FOR-03) — no command makes a forest, so a change *to*
/// forest is always growth. Neither is the turn passing or the match ending.
pub fn focus(event: &Event) -> Option<TileId> {
    match *event {
        Event::UnitMoved { to, .. } | Event::CapitalMoved { to, .. } => Some(to),
        Event::OwnerChanged { tile, .. }
        | Event::UnitCreated { tile, .. }
        | Event::UnitUpgraded { tile, .. }
        | Event::UnitDied {
            tile,
            cause: DeathCause::Captured,
            ..
        } => Some(tile),
        Event::CoverChanged { tile, to, .. } => (to != Cover::Forest).then_some(tile),
        Event::UnitDied {
            cause: DeathCause::Starved,
            ..
        }
        | Event::TurnStarted { .. }
        | Event::TreasuryChanged { .. }
        | Event::TownUnfed { .. }
        | Event::Victory { .. } => None,
    }
}

/// The tiles a batch of events visits, in order. One command reports several changes on the tile
/// it acted on — a move that claims and clears a forest is three events — so repeats in a row are
/// one stop.
pub fn stops(events: &[Event]) -> Vec<TileId> {
    let mut out: Vec<TileId> = Vec::new();
    for tile in events.iter().filter_map(focus) {
        if out.last() != Some(&tile) {
            out.push(tile);
        }
    }
    out
}

/// The shortest turn that brings the tile centred on `center` (unit, planet space) to the
/// sub-camera point when the planet is at `orientation`.
///
/// A tile already there needs no turn (angle 0). A tile straight behind the planet has every
/// great circle as its shortest arc; it comes round about the camera's up.
pub fn aim(orientation: Rot, center: V3) -> Arc {
    let d = orientation.apply(center);
    let c = cross(d, SUB_CAMERA);
    let s = len(c);
    let cos_angle = dot(d, SUB_CAMERA);
    if s < AXIS_EPS {
        return if cos_angle > 0.0 {
            Arc {
                axis: CAMERA_UP,
                angle: 0.0,
            }
        } else {
            Arc {
                axis: CAMERA_UP,
                angle: PI,
            }
        };
    }
    Arc {
        axis: mul(c, 1.0 / s),
        angle: libm::atan2(s, cos_angle),
    }
}

/// How long the glide along an arc of `angle` radians takes: nothing for a tile already under the
/// camera, and nothing under reduced motion, where the camera jumps and only the pause remains.
pub fn glide_ms(angle: f64, reduced: bool) -> f64 {
    if reduced || angle <= 0.0 {
        return 0.0;
    }
    GLIDE_MS_MIN + (GLIDE_MS_MAX - GLIDE_MS_MIN) * angle.min(PI) / PI
}

/// The factor that shrinks `natural` milliseconds of stops into the `remaining` budget of the turn;
/// 1 when they fit.
pub fn fit(natural: f64, remaining: f64) -> f64 {
    if natural <= remaining {
        1.0
    } else if remaining <= 0.0 {
        0.0
    } else {
        remaining / natural
    }
}

/// Smoothstep: the glide starts and ends at rest, so consecutive stops do not jerk.
fn ease(t: f64) -> f64 {
    t * t * (3.0 - 2.0 * t)
}

/// One stop: the glide from `from` to `to`, then the pause there.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Leg {
    /// Start, in milliseconds after the timeline began.
    begin: f64,
    glide: f64,
    pause: f64,
    from: Rot,
    arc: Arc,
    to: Rot,
}

impl Leg {
    fn end(&self) -> f64 {
        self.begin + self.glide + self.pause
    }

    /// The orientation `t` milliseconds after the timeline began.
    fn at(&self, t: f64) -> Rot {
        let local = t - self.begin;
        if local >= self.glide {
            return self.to;
        }
        let f = ease((local / self.glide).max(0.0));
        self.arc.at(f).after(self.from).normalize()
    }
}

/// The camera follow: the stops still to visit and the clock they are timed on.
#[derive(Debug, Clone, PartialEq)]
pub struct Follow {
    legs: VecDeque<Leg>,
    /// Frame time the timeline started at; set by the first [`Follow::step`] after it was fed.
    origin: Option<f64>,
    /// Milliseconds of the current turn's budget already given out. Only `TurnStarted` gives it
    /// back: neither the queue running dry nor an interruption starts a new turn.
    spent: f64,
    reduced: bool,
}

impl Follow {
    /// An idle follow; `reduced` jumps between stops instead of gliding.
    pub fn new(reduced: bool) -> Self {
        Self {
            legs: VecDeque::new(),
            origin: None,
            spent: 0.0,
            reduced,
        }
    }

    /// Follows the system's reduce-motion switch when it changes during the game. Stops queued
    /// from now on jump or glide by it; those already queued keep the timing they were planned
    /// with, so the camera never changes speed mid-path.
    pub fn set_reduced(&mut self, reduced: bool) {
        self.reduced = reduced;
    }

    /// Whether stops are still queued or playing. The view can hold the human's next turn until it
    /// is idle.
    pub fn busy(&self) -> bool {
        !self.legs.is_empty()
    }

    /// Queues the moves in `events`, reported by one command or one whole turn, and returns when
    /// the camera shows each event: one entry per event, the [`Window`] of the stop that event
    /// focuses, or `None` for an event the camera does not follow. Animations of the same events
    /// play inside these windows ([`crate::motion`]), so the scene and the camera stay in step.
    ///
    /// `by_human` is true when a human at this screen made them: the camera never moves for the
    /// human's own turn, and a human acting cuts short whatever was still playing. `current` is the
    /// planet's orientation now, the start of the path when nothing is queued. `now` is the frame
    /// time the windows are measured from: the follow's timeline starts with its first
    /// [`Follow::step`] after an idle spell, which is the next frame, and stops queued behind
    /// others start where those end. Tiles beyond the board are skipped. Each `TurnStarted` closes
    /// the turn's budget, so a batch spanning several factions gives each its own
    /// [`TURN_BUDGET_MS`].
    pub fn watch(
        &mut self,
        events: &[Event],
        sphere: &HexSphere,
        by_human: bool,
        current: Quat,
        now: f64,
    ) -> Vec<Option<Window>> {
        let mut windows = vec![None; events.len()];
        if by_human {
            self.interrupt();
            // The human's `EndTurn` still starts the next faction's turn, with a budget of its own.
            if events
                .iter()
                .any(|e| matches!(e, Event::TurnStarted { .. }))
            {
                self.spent = 0.0;
            }
            return windows;
        }
        // Where the follow's timeline stands at `now`: nothing has started while it waits for
        // its first step.
        let shift = self.origin.map_or(0.0, |origin| origin - now);
        let mut first = 0;
        // `TurnStarted` ends each segment, so one segment is (at most) one faction's turn.
        for segment in events.split_inclusive(|e| matches!(e, Event::TurnStarted { .. })) {
            // Which stop each event of the segment focuses, as `stops` would number them.
            let mut tiles: Vec<TileId> = Vec::new();
            let mut stop_of = Vec::with_capacity(segment.len());
            for event in segment {
                stop_of.push(focus(event).map(|tile| {
                    if tiles.last() != Some(&tile) {
                        tiles.push(tile);
                    }
                    tiles.len() - 1
                }));
            }
            // Stops beyond the board get no leg.
            let on_board: Vec<Option<V3>> = tiles
                .iter()
                .map(|t| sphere.tiles.get(t.index()).map(|t| t.center))
                .collect();
            let centers: Vec<V3> = on_board.iter().flatten().copied().collect();
            let queued = self.legs.len();
            self.queue(&centers, current);
            let mut leg_of = Vec::with_capacity(tiles.len());
            let mut next = queued;
            for center in &on_board {
                leg_of.push(center.map(|_| {
                    next += 1;
                    next - 1
                }));
            }
            for (i, stop) in stop_of.into_iter().enumerate() {
                windows[first + i] = stop
                    .and_then(|s| leg_of[s])
                    .and_then(|l| self.legs.get(l))
                    .map(|leg| Window {
                        begin: (leg.begin + shift).max(0.0),
                        end: (leg.end() + shift).max(0.0),
                    });
            }
            first += segment.len();
            if matches!(segment.last(), Some(Event::TurnStarted { .. })) {
                self.spent = 0.0;
            }
        }
        windows
    }

    /// Plans the stops of one turn after whatever is queued, shrunk into what is left of the budget.
    fn queue(&mut self, centers: &[V3], current: Quat) {
        if centers.is_empty() {
            return;
        }
        let mut from = self
            .legs
            .back()
            .map_or_else(|| Rot::from_quat(current), |l| l.to);
        let mut begin = self.legs.back().map_or(0.0, Leg::end);
        let mut planned = Vec::with_capacity(centers.len());
        for &center in centers {
            let arc = aim(from, center);
            let to = arc.at(1.0).after(from).normalize();
            planned.push((from, arc, to, glide_ms(arc.angle, self.reduced)));
            from = to;
        }
        let natural: f64 = planned.iter().map(|p| p.3 + PAUSE_MS).sum();
        let scale = fit(natural, TURN_BUDGET_MS - self.spent);
        self.spent += natural * scale;
        for (from, arc, to, glide) in planned {
            let leg = Leg {
                begin,
                glide: glide * scale,
                pause: PAUSE_MS * scale,
                from,
                arc,
                to,
            };
            begin = leg.end();
            self.legs.push_back(leg);
        }
    }

    /// Turns the planet to show `tile` because the human asked to see it (a tap on a notice,
    /// R-UI-03). Whatever was still queued is dropped, as a press on the planet drops it; then one
    /// glide along the shortest arc from `current` brings the tile under the camera, with no rest
    /// after it, so the human's orders are held no longer than the glide. Under reduced motion the
    /// planet jumps. Nothing of a turn's budget is spent. A tile beyond the board leaves the follow
    /// as it was.
    pub fn centre(&mut self, tile: TileId, sphere: &HexSphere, current: Quat) {
        let Some(center) = sphere.tiles.get(tile.index()).map(|t| t.center) else {
            return;
        };
        self.interrupt();
        let from = Rot::from_quat(current);
        let arc = aim(from, center);
        self.legs.push_back(Leg {
            begin: 0.0,
            glide: glide_ms(arc.angle, self.reduced),
            pause: 0.0,
            from,
            arc,
            to: arc.at(1.0).after(from).normalize(),
        });
    }

    /// Stops following where the camera is: the planet keeps the orientation it was last given.
    pub fn interrupt(&mut self) {
        self.legs.clear();
        self.origin = None;
    }

    /// The planet's orientation for the frame at `now` (milliseconds), or `None` when there is
    /// nothing to follow and the trackball is free. The last stop's frame returns its final
    /// orientation exactly once before going idle, however late that frame is.
    pub fn step(&mut self, now: f64) -> Option<Quat> {
        if self.legs.is_empty() {
            return None;
        }
        let origin = *self.origin.get_or_insert(now);
        // A clock that ran backwards holds the start rather than rewinding.
        let t = (now - origin).max(0.0);
        while self.legs.len() > 1 && self.legs.front().is_some_and(|l| t >= l.end()) {
            self.legs.pop_front();
        }
        let leg = *self.legs.front()?;
        let rot = leg.at(t);
        if t >= leg.end() {
            self.interrupt();
        }
        Some(rot.to_quat())
    }
}

#[cfg(test)]
#[allow(clippy::pedantic)]
mod tests {
    use super::*;
    use cl_model::{Faction, UnitKind};

    fn sphere() -> HexSphere {
        HexSphere::build(4)
    }

    /// Where `q` puts the planet-space point `p`, in world space.
    fn world(q: Quat, p: V3) -> V3 {
        Rot::from_quat(q).apply(p)
    }

    /// The same rotation, up to the sign a quaternion is free to carry.
    fn same(a: Quat, b: Quat) -> bool {
        (a - b).length() < 1e-6 || (a + b).length() < 1e-6
    }

    fn angle_between(a: V3, b: V3) -> f64 {
        libm::atan2(len(cross(a, b)), dot(a, b))
    }

    fn moved(to: u32) -> Event {
        Event::UnitMoved {
            from: TileId(0),
            to: TileId(to),
        }
    }

    fn turn_started() -> Event {
        Event::TurnStarted {
            faction: Faction::Red,
            turn: 1,
        }
    }

    /// Steps `f` at 60 Hz from `start` until it goes idle, returning every orientation it gave.
    fn play(f: &mut Follow, start: f64) -> Vec<(f64, Quat)> {
        let mut out = Vec::new();
        let mut now = start;
        while let Some(q) = f.step(now) {
            out.push((now, q));
            now += 1000.0 / 60.0;
            assert!(out.len() < 100_000, "the follow never went idle");
        }
        out
    }

    #[test]
    fn r_turn_04_every_move_event_focuses_its_tile() {
        let t = TileId(7);
        let cases = [
            (moved(7), Some(t)),
            (
                Event::OwnerChanged {
                    tile: t,
                    from: None,
                    to: Some(Faction::Red),
                },
                Some(t),
            ),
            (
                Event::CoverChanged {
                    tile: t,
                    from: Cover::None,
                    to: Cover::Town,
                },
                Some(t),
            ),
            (
                Event::CoverChanged {
                    tile: t,
                    from: Cover::Forest,
                    to: Cover::None,
                },
                Some(t),
            ),
            (
                Event::UnitCreated {
                    tile: t,
                    kind: UnitKind::Pawn,
                },
                Some(t),
            ),
            (
                Event::UnitUpgraded {
                    tile: t,
                    kind: UnitKind::Warrior,
                },
                Some(t),
            ),
            (
                Event::UnitDied {
                    tile: t,
                    kind: UnitKind::Pawn,
                    cause: DeathCause::Captured,
                },
                Some(t),
            ),
            (
                Event::CapitalMoved {
                    from: Some(TileId(1)),
                    to: t,
                },
                Some(t),
            ),
        ];
        for (event, want) in cases {
            assert_eq!(focus(&event), want, "{event:?}");
        }
    }

    #[test]
    fn r_turn_04_end_of_turn_bookkeeping_is_not_followed() {
        let t = TileId(7);
        let cases = [
            turn_started(),
            Event::TreasuryChanged {
                capital: t,
                gold: 1,
                wheat: 1,
            },
            Event::TownUnfed { tile: t },
            Event::UnitDied {
                tile: t,
                kind: UnitKind::Knight,
                cause: DeathCause::Starved,
            },
            Event::CoverChanged {
                tile: t,
                from: Cover::None,
                to: Cover::Forest,
            },
            Event::Victory {
                faction: Faction::Blue,
            },
        ];
        for event in cases {
            assert_eq!(focus(&event), None, "{event:?}");
        }
    }

    #[test]
    fn r_turn_04_one_command_on_one_tile_is_one_stop() {
        // A move that claims and clears a forest, then a recruit elsewhere, then back.
        let events = [
            moved(5),
            Event::OwnerChanged {
                tile: TileId(5),
                from: None,
                to: Some(Faction::Red),
            },
            Event::CoverChanged {
                tile: TileId(5),
                from: Cover::Forest,
                to: Cover::None,
            },
            Event::UnitCreated {
                tile: TileId(9),
                kind: UnitKind::Pawn,
            },
            moved(5),
        ];
        assert_eq!(stops(&events), vec![TileId(5), TileId(9), TileId(5)]);
        assert!(stops(&[]).is_empty());
    }

    #[test]
    fn r_turn_04_aim_brings_any_tile_to_the_sub_camera_point() {
        let s = sphere();
        let start = Rot::from_axis_angle([0.6, 0.0, 0.8], 1.3);
        for tile in &s.tiles {
            let arc = aim(start, tile.center);
            assert!((0.0..=PI).contains(&arc.angle), "tile {:?}", tile.id);
            assert!((len(arc.axis) - 1.0).abs() < 1e-12, "tile {:?}", tile.id);
            let end = arc.at(1.0).after(start).normalize();
            let d = end.apply(tile.center);
            assert!(
                angle_between(d, SUB_CAMERA) < 1e-12,
                "tile {:?} lands {d:?}",
                tile.id
            );
            // The arc is the shortest: its angle is the angle the tile was away from the camera.
            let away = angle_between(start.apply(tile.center), SUB_CAMERA);
            assert!((arc.angle - away).abs() < 1e-12, "tile {:?}", tile.id);
        }
    }

    #[test]
    fn r_turn_04_a_tile_already_under_the_camera_needs_no_turn() {
        let arc = aim(Rot::IDENTITY, SUB_CAMERA);
        assert_eq!(arc.angle, 0.0);
        assert_eq!(arc.at(1.0), Rot::IDENTITY);
        assert_eq!(glide_ms(arc.angle, false), 0.0);
    }

    #[test]
    fn r_turn_04_a_tile_straight_behind_comes_round_about_the_camera_up() {
        for behind in [[0.0, 0.0, -1.0], [1e-13, -1e-13, -1.0]] {
            let arc = aim(Rot::IDENTITY, behind);
            assert_eq!(arc.axis, CAMERA_UP, "{behind:?}");
            assert_eq!(arc.angle, PI, "{behind:?}");
            let d = arc.at(1.0).apply(behind);
            assert!(
                angle_between(d, SUB_CAMERA) < 1e-9,
                "{behind:?} lands {d:?}"
            );
            // Halfway it is on the rim, to the side, not through the planet.
            let mid = arc.at(0.5).apply(behind);
            assert!(mid[2].abs() < 1e-9 && mid[1].abs() < 1e-9, "{mid:?}");
            assert!(arc.at(0.5).w.is_finite());
        }
    }

    proptest::proptest! {
        #[test]
        fn r_turn_04_aim_lands_any_point_from_any_orientation(
            ax in -1.0f64..1.0, ay in -1.0f64..1.0, az in -1.0f64..1.0,
            turn in 0.0f64..PI,
            px in -1.0f64..1.0, py in -1.0f64..1.0,
            // Down to rounding noise next to the antipode, where the axis is shortest.
            near in proptest::prop_oneof![-1e-6f64..1e-6, -1.0f64..1.0],
        ) {
            let axis_len = hypot(&[ax, ay, az]);
            proptest::prop_assume!(axis_len > 1e-3);
            let start = Rot::from_axis_angle(mul([ax, ay, az], 1.0 / axis_len), turn);
            // A point that `start` carries to (near, px·near, -1)-ish: behind the planet when
            // `near` is tiny.
            let world_p = [near * px, near * py, -1.0 + near.abs()];
            let l = len(world_p);
            let world_p = mul(world_p, 1.0 / l);
            let inv = Rot { w: start.w, v: mul(start.v, -1.0) };
            let p = inv.apply(world_p);
            let arc = aim(start, p);
            proptest::prop_assert!(arc.angle.is_finite() && (0.0..=PI).contains(&arc.angle));
            proptest::prop_assert!((len(arc.axis) - 1.0).abs() < 1e-9);
            let landed = arc.at(1.0).after(start).normalize().apply(p);
            proptest::prop_assert!(angle_between(landed, SUB_CAMERA) < 1e-7, "{:?}", landed);
        }
    }

    #[test]
    fn r_turn_04_the_glide_is_a_slerp_on_one_great_circle() {
        let s = sphere();
        let start = Rot::from_axis_angle([0.0, 1.0, 0.0], 0.4);
        let tile = &s.tiles[17];
        let arc = aim(start, tile.center);
        let leg = Leg {
            begin: 0.0,
            glide: 600.0,
            pause: 0.0,
            from: start,
            arc,
            to: arc.at(1.0).after(start).normalize(),
        };
        let first = start.apply(tile.center);
        let mut last_angle = angle_between(first, SUB_CAMERA);
        for i in 0..=60 {
            let r = leg.at(f64::from(i) * 10.0);
            assert!((hypot(&[r.w, r.v[0], r.v[1], r.v[2]]) - 1.0).abs() < 1e-12);
            let d = r.apply(tile.center);
            // On the plane of the arc, and never further from the camera than a moment before.
            assert!(dot(d, arc.axis).abs() < 1e-12, "step {i}: {d:?}");
            let a = angle_between(d, SUB_CAMERA);
            assert!(a <= last_angle + 1e-12, "step {i}: {a} after {last_angle}");
            last_angle = a;
        }
        assert!(last_angle < 1e-12);
    }

    #[test]
    fn r_turn_04_glides_grow_with_the_angle_and_vanish_under_reduced_motion() {
        assert_eq!(glide_ms(0.0, false), 0.0);
        assert_eq!(glide_ms(PI, false), GLIDE_MS_MAX);
        assert!(glide_ms(1e-6, false) >= GLIDE_MS_MIN);
        assert!(glide_ms(1.0, false) < glide_ms(2.0, false));
        for a in [0.0, 0.1, 1.0, PI] {
            assert_eq!(glide_ms(a, true), 0.0, "angle {a}");
        }
    }

    #[test]
    fn r_turn_04_fit_shrinks_only_what_overflows() {
        assert_eq!(fit(1000.0, 8000.0), 1.0);
        assert_eq!(fit(8000.0, 8000.0), 1.0);
        assert_eq!(fit(16000.0, 8000.0), 0.5);
        assert_eq!(fit(100.0, 0.0), 0.0);
        assert_eq!(fit(100.0, -5.0), 0.0);
    }

    #[test]
    fn r_turn_04_no_camera_motion_for_the_humans_own_moves() {
        let s = sphere();
        let mut f = Follow::new(false);
        f.watch(&[moved(3), moved(20)], &s, true, Quat::IDENTITY, 0.0);
        assert!(!f.busy());
        assert_eq!(f.step(0.0), None);
    }

    #[test]
    fn r_turn_04_a_human_acting_cuts_the_follow_short() {
        let s = sphere();
        let mut f = Follow::new(false);
        f.watch(&[moved(3), moved(20)], &s, false, Quat::IDENTITY, 0.0);
        assert!(f.step(0.0).is_some());
        f.watch(&[moved(4)], &s, true, Quat::IDENTITY, 0.0);
        assert!(!f.busy());
        assert_eq!(f.step(16.0), None);
    }

    #[test]
    fn r_turn_04_each_stop_lands_on_the_sub_camera_point_and_pauses() {
        let s = sphere();
        let mut f = Follow::new(false);
        let tiles = [3u32, 120, 41];
        let events: Vec<Event> = tiles.iter().map(|&t| moved(t)).collect();
        f.watch(&events, &s, false, Quat::IDENTITY, 0.0);
        let legs: Vec<Leg> = f.legs.iter().copied().collect();
        assert_eq!(legs.len(), 3);
        for (leg, &t) in legs.iter().zip(&tiles) {
            assert_eq!(leg.pause, PAUSE_MS);
            // Throughout the pause the tile sits under the camera, in the f32 the trackball keeps.
            for at in [leg.begin + leg.glide, leg.end() - 1.0] {
                let mut probe = f.clone();
                probe.origin = Some(0.0);
                let q = probe.step(at).expect("still playing");
                let d = world(q, s.tiles[t as usize].center);
                assert!(
                    angle_between(d, SUB_CAMERA) < 1e-6,
                    "tile {t} at {at}: {d:?}"
                );
            }
        }
        let frames = play(&mut f, 0.0);
        let (last_t, last_q) = *frames.last().unwrap();
        assert!(last_t >= legs[2].end());
        let d = world(last_q, s.tiles[41].center);
        assert!(angle_between(d, SUB_CAMERA) < 1e-6);
        assert!(!f.busy());
        assert_eq!(
            f.step(last_t + 16.0),
            None,
            "idle once the last stop is shown"
        );
    }

    #[test]
    fn r_turn_04_the_path_starts_from_where_the_planet_is() {
        let s = sphere();
        let current = Quat::from_axis_angle(glam::Vec3::new(0.3, 0.9, 0.1).normalize(), 2.0);
        let mut f = Follow::new(false);
        f.watch(&[moved(60)], &s, false, current, 0.0);
        let q = f.step(1000.0).unwrap();
        assert!(same(q, current), "the first frame does not jump");
    }

    #[test]
    fn r_turn_04_reduced_motion_jumps_and_still_pauses() {
        let s = sphere();
        let mut f = Follow::new(true);
        f.watch(&[moved(3), moved(120)], &s, false, Quat::IDENTITY, 0.0);
        let q = f.step(0.0).unwrap();
        let d = world(q, s.tiles[3].center);
        assert!(
            angle_between(d, SUB_CAMERA) < 1e-6,
            "on the first stop at once"
        );
        let q = f.step(PAUSE_MS + 1.0).unwrap();
        let d = world(q, s.tiles[120].center);
        assert!(angle_between(d, SUB_CAMERA) < 1e-6, "then on the second");
        let frames = play(&mut f, PAUSE_MS + 1.0);
        assert!(frames.last().unwrap().0 <= 2.0 * PAUSE_MS + 20.0);
    }

    #[test]
    fn r_turn_04_a_zero_length_move_only_pauses() {
        let s = sphere();
        let mut f = Follow::new(false);
        f.watch(&[moved(8)], &s, false, Quat::IDENTITY, 0.0);
        let first = f.legs[0].to;
        f.watch(&[turn_started(), moved(8)], &s, false, Quat::IDENTITY, 0.0);
        let second = f.legs[1];
        assert_eq!(second.arc.angle, 0.0);
        assert_eq!(second.glide, 0.0);
        assert_eq!(second.pause, PAUSE_MS);
        assert!(
            same(second.to.to_quat(), first.to_quat()),
            "already there, so it stays"
        );
    }

    #[test]
    fn r_turn_04_a_busy_turn_is_bounded_by_the_budget() {
        let s = sphere();
        let n = s.tiles.len() as u32;
        // Hundreds of stops, alternating sides of the planet: far over the budget unshrunk.
        let events: Vec<Event> = (0..400).map(|i| moved((i * 37) % n)).collect();
        let mut f = Follow::new(false);
        f.watch(&events, &s, false, Quat::IDENTITY, 0.0);
        let end = f.legs.back().unwrap().end();
        assert!((end - TURN_BUDGET_MS).abs() < 1e-6, "{end}");
        let frames = play(&mut f, 0.0);
        assert!(frames.last().unwrap().0 <= TURN_BUDGET_MS + 1000.0 / 60.0);
        // And the last stop is still the one the camera ends on.
        let last = ((399 * 37) % n) as usize;
        let d = world(frames.last().unwrap().1, s.tiles[last].center);
        assert!(angle_between(d, SUB_CAMERA) < 1e-6);
    }

    #[test]
    fn r_turn_04_the_budget_holds_across_commands_of_one_turn() {
        let s = sphere();
        let n = s.tiles.len() as u32;
        // A driver that waits for each command's stop to finish before playing the next one: the
        // turn still ends within the budget.
        let mut f = Follow::new(false);
        let mut now = 0.0;
        let mut current = Quat::IDENTITY;
        for i in 0..200 {
            f.watch(&[moved((i * 53) % n)], &s, false, current, 0.0);
            for (t, q) in play(&mut f, now) {
                (now, current) = (t, q);
            }
        }
        assert!(now <= TURN_BUDGET_MS + 200.0 * 1000.0 / 60.0, "{now}");
        // Fed one command at a time without waiting, as a session reporting each command would.
        let mut f = Follow::new(false);
        for i in 0..200 {
            f.watch(&[moved((i * 53) % n)], &s, false, Quat::IDENTITY, 0.0);
        }
        let end = f.legs.back().unwrap().end();
        assert!(end <= TURN_BUDGET_MS + 1e-6, "{end}");
        // A new turn opens a fresh budget behind what is queued.
        f.watch(&[turn_started(), moved(1)], &s, false, Quat::IDENTITY, 0.0);
        let leg = *f.legs.back().unwrap();
        assert_eq!(leg.begin, end);
        assert_eq!(leg.pause, PAUSE_MS);
    }

    #[test]
    fn r_turn_04_a_turn_started_by_the_human_resets_the_budget() {
        let s = sphere();
        let mut f = Follow::new(false);
        let busy: Vec<Event> = (0..40).map(|i| moved((i * 37) % 162)).collect();
        f.watch(&busy, &s, false, Quat::IDENTITY, 0.0);
        f.interrupt();
        // The human ends a turn: the next faction's turn starts with all of its budget.
        f.watch(&[turn_started()], &s, true, Quat::IDENTITY, 0.0);
        f.watch(&[moved(5), moved(120)], &s, false, Quat::IDENTITY, 0.0);
        let frames = play(&mut f, 0.0);
        let last = frames.last().unwrap().0;
        assert!(last >= 2.0 * PAUSE_MS, "full-speed stops, got {last} ms");
    }

    #[test]
    fn r_turn_04_each_faction_in_one_batch_gets_its_own_budget() {
        let s = sphere();
        let n = s.tiles.len() as u32;
        let mut events: Vec<Event> = (0..100).map(|i| moved((i * 37) % n)).collect();
        events.push(turn_started());
        events.extend((0..100).map(|i| moved((i * 11) % n)));
        events.push(turn_started());
        let mut f = Follow::new(false);
        f.watch(&events, &s, false, Quat::IDENTITY, 0.0);
        let end = f.legs.back().unwrap().end();
        assert!((end - 2.0 * TURN_BUDGET_MS).abs() < 1e-6, "{end}");
    }

    #[test]
    fn r_turn_04_moves_queued_mid_animation_play_after_the_current_ones() {
        let s = sphere();
        let mut f = Follow::new(false);
        f.watch(&[moved(3)], &s, false, Quat::IDENTITY, 0.0);
        f.step(0.0);
        let mid = f.legs[0].glide * 0.5;
        let before = f.step(mid).unwrap();
        f.watch(&[turn_started(), moved(100)], &s, false, before, 0.0);
        // The glide in progress continues unchanged: the new stop starts from the old one's end.
        assert_eq!(f.legs[1].from, f.legs[0].to);
        assert_eq!(f.legs[1].begin, f.legs[0].end());
        let again = f.step(mid).unwrap();
        assert_eq!(again, before);
        let frames = play(&mut f, mid);
        let d = world(frames.last().unwrap().1, s.tiles[100].center);
        assert!(angle_between(d, SUB_CAMERA) < 1e-6);
    }

    #[test]
    fn r_turn_04_interrupting_leaves_the_planet_where_it_is() {
        let s = sphere();
        let mut f = Follow::new(false);
        f.watch(&[moved(3), moved(100)], &s, false, Quat::IDENTITY, 0.0);
        f.step(0.0);
        assert!(f.step(100.0).is_some());
        f.interrupt();
        assert!(!f.busy());
        assert_eq!(f.step(200.0), None, "the trackball is free again");
        // A later turn starts a fresh timeline from wherever the human left the planet.
        let here = Quat::from_rotation_x(0.7);
        f.watch(&[moved(5)], &s, false, here, 0.0);
        let q = f.step(10_000.0).unwrap();
        assert!(same(q, here));
    }

    #[test]
    fn r_turn_04_a_late_frame_lands_on_the_last_stop_and_a_backwards_clock_holds() {
        let s = sphere();
        let mut f = Follow::new(false);
        f.watch(
            &[moved(3), moved(100), moved(50)],
            &s,
            false,
            Quat::IDENTITY,
            0.0,
        );
        let first = f.step(500.0).unwrap();
        assert_eq!(
            f.step(100.0).unwrap(),
            first,
            "time before the start holds the start"
        );
        // A hidden tab: the next frame is a minute later.
        let q = f.step(60_500.0).unwrap();
        let d = world(q, s.tiles[50].center);
        assert!(angle_between(d, SUB_CAMERA) < 1e-6);
        assert_eq!(f.step(60_516.0), None);
    }

    #[test]
    fn r_turn_04_tiles_beyond_the_board_and_empty_batches_are_ignored() {
        let s = sphere();
        let mut f = Follow::new(false);
        f.watch(&[moved(u32::MAX)], &s, false, Quat::IDENTITY, 0.0);
        assert!(!f.busy());
        f.watch(&[], &s, false, Quat::IDENTITY, 0.0);
        f.watch(&[turn_started()], &s, false, Quat::IDENTITY, 0.0);
        assert!(!f.busy());
    }

    #[test]
    fn r_turn_04_watch_tells_when_the_camera_shows_each_event() {
        let s = sphere();
        let mut f = Follow::new(false);
        let t = TileId(40);
        let events = [
            Event::UnitDied {
                tile: t,
                kind: UnitKind::Pawn,
                cause: DeathCause::Captured,
            },
            Event::UnitMoved {
                from: TileId(0),
                to: t,
            },
            Event::OwnerChanged {
                tile: t,
                from: None,
                to: Some(Faction::Red),
            },
            Event::TreasuryChanged {
                capital: TileId(1),
                gold: 1,
                wheat: 0,
            },
            moved(90),
            moved(u32::MAX),
        ];
        let windows = f.watch(&events, &s, false, Quat::IDENTITY, 500.0);
        let legs: Vec<Leg> = f.legs.iter().copied().collect();
        assert_eq!(legs.len(), 2);
        let w = |l: &Leg| {
            Some(Window {
                begin: l.begin,
                end: l.end(),
            })
        };
        // One stop for the take, the move and the claim; nothing for the bookkeeping or off the
        // board. An idle follow starts on its next frame, so the windows count from there.
        assert_eq!(
            windows,
            vec![
                w(&legs[0]),
                w(&legs[0]),
                w(&legs[0]),
                None,
                w(&legs[1]),
                None
            ]
        );
        // Queued behind a stop that has been playing for 300 ms: measured from now, not from the
        // follow's own start.
        f.step(1000.0);
        let more = f.watch(&[moved(3)], &s, false, Quat::IDENTITY, 1300.0);
        let leg = *f.legs.back().unwrap();
        assert_eq!(leg.begin, legs[1].end());
        assert_eq!(
            more,
            vec![Some(Window {
                begin: leg.begin - 300.0,
                end: leg.end() - 300.0,
            })]
        );
        // The human's own moves are never shown by the camera.
        assert_eq!(
            f.watch(&events, &s, true, Quat::IDENTITY, 0.0),
            vec![None; 6]
        );
    }

    #[test]
    fn r_turn_04_the_same_events_give_the_same_path() {
        let s = sphere();
        let events: Vec<Event> = (0..30).map(|i| moved((i * 29) % 162)).collect();
        let run = || {
            let mut f = Follow::new(false);
            f.watch(&events, &s, false, Quat::from_rotation_y(0.3), 0.0);
            play(&mut f, 0.0)
        };
        assert_eq!(run(), run());
    }

    #[test]
    fn r_ui_03_centre_brings_the_tile_under_the_camera_and_holds_nothing_after() {
        let sphere = sphere();
        let tile = TileId(17);
        let center = sphere.tiles[tile.index()].center;
        for reduced in [false, true] {
            let mut follow = Follow::new(reduced);
            follow.centre(tile, &sphere, Quat::IDENTITY);
            assert!(follow.busy());
            let mut now = 0.0;
            let mut last = None;
            while let Some(q) = follow.step(now) {
                last = Some(q);
                now += 16.0;
            }
            let shown = world(last.expect("one frame at least"), center);
            assert!(
                (shown[2] / len(shown) - 1.0).abs() < 1e-5,
                "{shown:?} under the camera"
            );
            let glide = if reduced { 0.0 } else { GLIDE_MS_MAX };
            assert!(now <= glide + 32.0, "no rest after the glide: {now}");
            assert!(!follow.busy());
        }
        // Off the board: nothing changes, not even a follow in progress.
        let mut follow = Follow::new(false);
        follow.centre(tile, &sphere, Quat::IDENTITY);
        let before = follow.clone();
        follow.centre(TileId(1_000_000), &sphere, Quat::IDENTITY);
        assert_eq!(follow, before);
    }
}
