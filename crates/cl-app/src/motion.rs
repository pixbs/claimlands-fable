//! Units in motion: how the scene shows a move, a recruit, an upgrade or a death that the rules
//! have already applied.
//!
//! The rules change the state at once ([`cl_rules::apply`]), and so does the scene: the snapshot,
//! the territory, the cover and the stars move to the new state the moment a command is played, so
//! input, legality, the HUD, autosave and replay never wait on an animation. Only the figures of
//! the units the command touched lag behind for a moment. A [`Motion`] is planned from the events
//! of one command or one whole turn, the snapshot before them and the board: each unit the events
//! touch becomes an *actor* with a list of timed acts (walk, drop, hop, sink), and while it plays
//! the scene draws those actors itself and leaves their tiles out of the static unit mesh
//! ([`cl_scenery::build_units_except`]). When the last act ends, the static mesh is whole again.
//!
//! The timings are decided in `docs/design/visuals.md` (*Units in motion*):
//!
//! - a move walks the path the rules took ([`cl_rules::move_path`]), one tile step at a time, each
//!   step starting and ending at rest on a tile centre ([`STEP_MS`]); the figure climbs to the
//!   higher of two tiles' cover tops before it crosses their border and settles on the lower one
//!   after it, so it never cuts through a wood or a village;
//! - a recruit drops onto its tile ([`RECRUIT_MS`], [`RECRUIT_DROP_WP`]);
//! - an upgrade hops and changes rank at the top of the hop ([`UPGRADE_MS`], [`UPGRADE_HOP_WP`]);
//! - a death sinks the figure into its tile ([`DEATH_MS`]); a unit taken in a move
//!   (`UnitDied { cause: Captured }`, reported before the taker's `UnitMoved`) stands until the
//!   taker arrives and only then goes down under it.
//!
//! A turn the camera follows ([`crate::follow`]) plays each act inside the window in which the
//! camera shows its tile, shortened to fit when the window is shorter, so the follow's per-turn
//! budget bounds the animation too. Acts the camera does not follow (the human's own commands, a
//! replay's autoplay) start at once. Reduced motion plans nothing: every change shows at once.
//!
//! Every height is a whole number of world pixels and every step travels a whole number of them,
//! as the static units stand on whole-pixel floors, so a figure on its way moves pixel by pixel
//! instead of shimmering between them ([`stand`]). Facing is the static units' own: model `+z` toward the
//! planet's `+y` pole, square to the ground under the figure.
//!
//! Like the clocks, nothing here reads time: a [`Motion`] is a function of the frame times it is
//! fed, and none of it reaches the game state.

use cl_hexsphere::Frames;
use cl_model::{Board, Faction, MeshData, TileId, UnitKind, WorldSnapshot};
use cl_noise::js;
use cl_noise::vec::{V3, add, len, mul, sub};
use cl_rules::{DeathCause, Event, move_path};
use cl_scenery::{Figure, PawnLook, Stand, UnitLook, unit_floor, unit_height};

use crate::follow::Window;

/// One tile step of a move takes this long. The longest move, four steps through the territory
/// and one claim, takes 750 ms: long enough to follow the way it takes, short enough that a
/// human's own move is over before the next tap.
pub const STEP_MS: f64 = 150.0;
/// A recruit drops onto its tile in this long: a piece set down on the board, quicker than a step.
pub const RECRUIT_MS: f64 = 240.0;
/// A recruit appears this many world pixels above its floor and falls from there.
pub const RECRUIT_DROP_WP: f64 = 8.0;
/// An upgrade hops for this long and changes rank at the top of the hop.
pub const UPGRADE_MS: f64 = 300.0;
/// How high an upgrading figure hops, in world pixels: clear of its own height change.
pub const UPGRADE_HOP_WP: f64 = 4.0;
/// A dead unit sinks out of sight in this long: its floor and its own height, accelerating.
pub const DEATH_MS: f64 = 300.0;

/// Smoothstep: a step starts and ends at rest.
fn ease(t: f64) -> f64 {
    t * t * (3.0 - 2.0 * t)
}

/// Where a figure is on one frame: on the way from one tile's centre to a neighbour's, and how
/// high above the ground under it.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Spot {
    /// The tile the step leaves; the tile itself when the figure stands still.
    pub from: TileId,
    /// The tile the step enters.
    pub to: TileId,
    /// How far along the step, `0` on `from`'s centre to `1` on `to`'s.
    pub along: f64,
    /// The figure's underside above the ground, in whole world pixels.
    pub lift: f64,
}

impl Spot {
    /// Standing still on `tile`, `lift` world pixels up.
    fn on(tile: TileId, lift: f64) -> Self {
        Self {
            from: tile,
            to: tile,
            along: 0.0,
            lift,
        }
    }
}

/// One figure as one frame shows it.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Shown {
    /// Which actor of the motion.
    pub actor: usize,
    /// Its rank on this frame.
    pub kind: UnitKind,
    /// Where it is.
    pub spot: Spot,
}

/// What one act does to its figure.
#[derive(Debug, Clone, PartialEq)]
enum Act {
    /// Walks `path` tile by tile; `floors` are the floors of its tiles, in whole world pixels.
    Walk { path: Vec<TileId>, floors: Vec<f64> },
    /// Drops onto `tile` from [`RECRUIT_DROP_WP`] above its floor.
    Drop { tile: TileId, floor: f64 },
    /// Hops on `tile` and comes down as `to`.
    Hop {
        tile: TileId,
        floor: f64,
        to: UnitKind,
    },
    /// Sinks `depth` world pixels into `tile`, out of sight.
    Sink {
        tile: TileId,
        floor: f64,
        depth: f64,
    },
}

/// One act on the motion's timeline, in milliseconds after it started.
#[derive(Debug, Clone, PartialEq)]
struct Timed {
    begin: f64,
    ms: f64,
    /// The figure's rank as the act starts.
    kind: UnitKind,
    act: Act,
}

impl Timed {
    fn end(&self) -> f64 {
        self.begin + self.ms
    }

    /// The figure `u` of the way through the act (`0..=1`); `None` once a sink has taken it.
    fn at(&self, u: f64) -> Option<(UnitKind, Spot)> {
        let whole = js::round;
        match &self.act {
            Act::Walk { path, floors } => {
                let steps = path.len() - 1;
                if u >= 1.0 || steps == 0 {
                    let last = path.len() - 1;
                    return Some((self.kind, Spot::on(path[last], floors[last])));
                }
                let x = u * steps as f64;
                let i = (x.floor() as usize).min(steps - 1);
                let along = ease(x - i as f64);
                if along <= 0.0 {
                    return Some((self.kind, Spot::on(path[i], floors[i])));
                }
                let (a, b) = (floors[i], floors[i + 1]);
                // Up to the higher floor by the border, down to the lower one after it: over each
                // tile the figure is never below that tile's own floor.
                let top = a.max(b);
                let lift = if along <= 0.5 {
                    a + (top - a) * ease(along * 2.0)
                } else {
                    top + (b - top) * ease(along * 2.0 - 1.0)
                };
                Some((
                    self.kind,
                    Spot {
                        from: path[i],
                        to: path[i + 1],
                        along,
                        lift: whole(lift),
                    },
                ))
            }
            Act::Drop { tile, floor } => {
                // Falling: slow at the top, fastest as it lands.
                let lift = floor + RECRUIT_DROP_WP * (1.0 - u * u);
                Some((self.kind, Spot::on(*tile, whole(lift))))
            }
            Act::Hop { tile, floor, to } => {
                let lift = floor + UPGRADE_HOP_WP * 4.0 * u * (1.0 - u);
                let kind = if u < 0.5 { self.kind } else { *to };
                Some((kind, Spot::on(*tile, whole(lift))))
            }
            Act::Sink { tile, floor, depth } => {
                if u >= 1.0 {
                    return None;
                }
                let lift = floor - depth * u * u;
                Some((self.kind, Spot::on(*tile, whole(lift))))
            }
        }
    }
}

/// One unit the events touched, from where it stood (or its recruitment) to where it rests.
#[derive(Debug, Clone, PartialEq)]
struct Actor {
    owner: Faction,
    acts: Vec<Timed>,
    /// The tile it stands on once every act has played, where the snapshot already shows it, and
    /// that tile's floor; `None` when it died.
    rest: Option<(TileId, f64)>,
}

impl Actor {
    fn end(&self) -> f64 {
        self.acts.last().map_or(0.0, Timed::end)
    }

    /// The figure `t` milliseconds into the motion, or `None` while it is not on the board: before
    /// its recruitment, after its death.
    fn at(&self, t: f64) -> Option<(UnitKind, Spot)> {
        let first = self.acts.first()?;
        if t < first.begin {
            return match first.act {
                Act::Drop { .. } => None,
                _ => first.at(0.0),
            };
        }
        // The last act that has begun; a later one waits for its turn.
        let act = self.acts.iter().rev().find(|a| a.begin <= t)?;
        let u = if act.ms > 0.0 {
            ((t - act.begin) / act.ms).min(1.0)
        } else {
            1.0
        };
        act.at(u)
    }
}

/// A unit standing on a tile as the planner walks through the events: its rank and owner, and
/// the actor that stands for it once an event has touched it.
#[derive(Debug, Clone, Copy)]
struct Holder {
    kind: UnitKind,
    owner: Faction,
    actor: Option<usize>,
}

/// When an act may run: from `begin`, done by `end` (unbounded for an act the camera does not
/// follow).
#[derive(Debug, Clone, Copy)]
struct Slot {
    begin: f64,
    end: f64,
}

impl Slot {
    /// The act of `natural` milliseconds that an actor free from `ready` plays in this slot:
    /// its start and its length, shortened to end with the slot.
    fn fit(self, ready: f64, natural: f64) -> (f64, f64) {
        let begin = self.begin.max(ready);
        let room = (self.end - begin).max(0.0);
        (begin, natural.min(room))
    }
}

/// The animation of one batch of events: every actor and its acts, timed from the first frame
/// that shows them.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Motion {
    actors: Vec<Actor>,
    /// Every figure an actor can show, by rank and owner.
    figures: Vec<((UnitKind, Faction), Figure)>,
    /// The frame time the motion started at; set by the first frame that poses it.
    origin: Option<f64>,
}

impl Motion {
    /// Plans the animation of `events`, which took the world from `before` to `after` on `board`.
    ///
    /// `windows` holds, per event, when the camera shows it ([`crate::Follow::watch`]); an event
    /// with no window starts as soon as the one before it allows: at once in a batch the camera
    /// does not follow, after the last followed stop in one it does (a unit that starves at the
    /// end of a watched turn goes down once the camera has shown the turn's moves). `look` is the
    /// decided unit look, whose figures and heights the actors take.
    ///
    /// Events that do not fit `before` (a move from a tile with no unit) animate nothing; a move
    /// whose path the territory in `before` does not allow jumps to its end rather than cut across
    /// other tiles.
    ///
    /// # Panics
    /// When `windows` does not have one entry per event.
    pub fn plan(
        before: &WorldSnapshot,
        after: &WorldSnapshot,
        board: &dyn Board,
        events: &[Event],
        windows: &[Option<Window>],
        look: &UnitLook,
    ) -> Self {
        assert_eq!(windows.len(), events.len(), "one window per event");
        let floor = |t: TileId| {
            after
                .tiles
                .get(t.index())
                .map_or(0.0, |tile| unit_floor(tile.cover))
        };
        let mut owners: Vec<Option<Faction>> = before.tiles.iter().map(|t| t.owner).collect();
        let mut at: Vec<Option<Holder>> = before
            .tiles
            .iter()
            .map(|t| {
                t.unit.map(|u| Holder {
                    kind: u.kind,
                    owner: u.owner,
                    actor: None,
                })
            })
            .collect();
        let mut actors: Vec<Actor> = Vec::new();
        // Units taken by a move, waiting for the taker to arrive: (tile, actor, rank, slot).
        let mut taken: Vec<(TileId, usize, UnitKind, Slot)> = Vec::new();
        // Where an event without a window starts: after the last followed stop so far.
        let mut cursor = 0.0_f64;
        // Per tile, when the figure that was on it last has left it or gone down: a unit arriving
        // or dropping in waits for that, so two figures never share a tile on screen. Within one
        // command nothing waits; across the commands of one batch (a replay frame that played
        // several) the order of the commands holds.
        let mut free: Vec<f64> = vec![0.0; before.tiles.len()];
        let tiles = at.len();
        let in_board = move |t: TileId| t.index() < tiles;

        for (event, window) in events.iter().zip(windows) {
            let slot = match window {
                Some(w) => Slot {
                    begin: w.begin,
                    end: w.end,
                },
                None => Slot {
                    begin: cursor,
                    end: f64::INFINITY,
                },
            };
            if let Some(w) = window {
                cursor = cursor.max(w.end);
            }
            match *event {
                Event::OwnerChanged { tile, to, .. } if in_board(tile) => {
                    owners[tile.index()] = to;
                }
                Event::UnitCreated { tile, kind } if in_board(tile) => {
                    let Some(owner) = owners[tile.index()] else {
                        continue;
                    };
                    let (begin, ms) = slot.fit(free[tile.index()], RECRUIT_MS);
                    actors.push(Actor {
                        owner,
                        acts: vec![Timed {
                            begin,
                            ms,
                            kind,
                            act: Act::Drop {
                                tile,
                                floor: floor(tile),
                            },
                        }],
                        rest: Some((tile, floor(tile))),
                    });
                    at[tile.index()] = Some(Holder {
                        kind,
                        owner,
                        actor: Some(actors.len() - 1),
                    });
                }
                Event::UnitUpgraded { tile, kind } if in_board(tile) => {
                    let Some(holder) = at[tile.index()].as_mut() else {
                        continue;
                    };
                    let i = actor_of(holder, tile, floor(tile), &mut actors);
                    let (begin, ms) = slot.fit(actors[i].end(), UPGRADE_MS);
                    actors[i].acts.push(Timed {
                        begin,
                        ms,
                        kind: holder.kind,
                        act: Act::Hop {
                            tile,
                            floor: floor(tile),
                            to: kind,
                        },
                    });
                    holder.kind = kind;
                }
                Event::UnitMoved { from, to } if in_board(from) && in_board(to) => {
                    let Some(mut holder) = at[from.index()].take() else {
                        continue;
                    };
                    let i = actor_of(&mut holder, from, floor(from), &mut actors);
                    let path = move_path(board, from, to, |t| {
                        owners.get(t.index()).copied().flatten() == Some(holder.owner)
                    });
                    let (path, natural) = match path {
                        Some(p) => {
                            let ms = STEP_MS * (p.len() - 1) as f64;
                            (p, ms)
                        }
                        None => (vec![from, to], 0.0),
                    };
                    let floors = path.iter().map(|&t| floor(t)).collect();
                    // A unit taken on `to` is still on its own way there, or the tile is still
                    // being left: the taker sets off once it can arrive after them.
                    let steps = (path.len() - 1) as f64;
                    let mut ready = actors[i].end().max(free[to.index()] - natural);
                    for &(_, victim, ..) in taken.iter().filter(|(t, ..)| *t == to) {
                        ready = ready.max(actors[victim].end() - natural);
                    }
                    let (begin, ms) = slot.fit(ready, natural);
                    free[from.index()] = free[from.index()].max(begin + ms / steps);
                    actors[i].acts.push(Timed {
                        begin,
                        ms,
                        kind: holder.kind,
                        act: Act::Walk { path, floors },
                    });
                    actors[i].rest = Some((to, floor(to)));
                    at[to.index()] = Some(holder);
                    // A unit taken here goes down once the taker stands on it.
                    let arrival = begin + ms;
                    for (_, victim, kind, vslot) in taken.extract_if(.., |(t, ..)| *t == to) {
                        let (begin, ms) = Slot {
                            begin: arrival,
                            end: vslot.end,
                        }
                        .fit(actors[victim].end(), DEATH_MS);
                        let floor = floor(to);
                        sink(&mut actors[victim], begin, ms, (to, floor), kind, look.pawn);
                    }
                    free[to.index()] = free[to.index()].max(arrival);
                }
                Event::UnitDied { tile, cause, .. } if in_board(tile) => {
                    let Some(mut holder) = at[tile.index()].take() else {
                        continue;
                    };
                    let i = actor_of(&mut holder, tile, floor(tile), &mut actors);
                    actors[i].rest = None;
                    match cause {
                        DeathCause::Captured => taken.push((tile, i, holder.kind, slot)),
                        DeathCause::Starved => {
                            let (begin, ms) = slot.fit(actors[i].end(), DEATH_MS);
                            let at = (tile, floor(tile));
                            sink(&mut actors[i], begin, ms, at, holder.kind, look.pawn);
                            free[tile.index()] = free[tile.index()].max(begin + ms);
                        }
                    }
                }
                _ => {}
            }
        }
        // A taken unit whose taker never came (events that do not fit `before`) goes down in its
        // own slot.
        for (tile, victim, kind, slot) in taken {
            let (begin, ms) = slot.fit(actors[victim].end(), DEATH_MS);
            sink(
                &mut actors[victim],
                begin,
                ms,
                (tile, floor(tile)),
                kind,
                look.pawn,
            );
        }

        let mut figures: Vec<((UnitKind, Faction), Figure)> = Vec::new();
        for actor in &actors {
            for act in &actor.acts {
                let kinds = match act.act {
                    Act::Hop { to, .. } => [act.kind, to],
                    _ => [act.kind, act.kind],
                };
                for kind in kinds {
                    let key = (kind, actor.owner);
                    if !figures.iter().any(|(k, _)| *k == key) {
                        figures.push((key, Figure::new(kind, look, actor.owner)));
                    }
                }
            }
        }
        Self {
            actors,
            figures,
            origin: None,
        }
    }

    /// Whether nothing is animated: no event of the batch touched a unit.
    pub fn is_empty(&self) -> bool {
        self.actors.is_empty()
    }

    /// The tiles whose units the actors stand for: the static unit mesh leaves them out while the
    /// motion plays. In actor order.
    pub fn rests(&self) -> impl Iterator<Item = TileId> + '_ {
        self.actors
            .iter()
            .filter_map(|a| a.rest.map(|(tile, _)| tile))
    }

    /// Milliseconds into the motion at the frame time `now`. The first call starts the motion, so
    /// it is timed from the first frame that shows it; a clock that ran backwards holds the start.
    pub fn elapsed(&mut self, now: f64) -> f64 {
        let origin = *self.origin.get_or_insert(now);
        (now - origin).max(0.0)
    }

    /// When the last act ends, in milliseconds into the motion.
    pub fn end(&self) -> f64 {
        self.actors.iter().map(Actor::end).fold(0.0, f64::max)
    }

    /// Whether anything still moves `t` milliseconds into the motion. At its end every actor shows
    /// what the static mesh shows, so the motion can be dropped.
    pub fn playing(&self, t: f64) -> bool {
        t < self.end()
    }

    /// Every figure on the board `t` milliseconds into the motion, in actor order.
    pub fn shown(&self, t: f64) -> impl Iterator<Item = Shown> + '_ {
        self.actors.iter().enumerate().filter_map(move |(i, a)| {
            a.at(t).map(|(kind, spot)| Shown {
                actor: i,
                kind,
                spot,
            })
        })
    }

    /// Writes every figure on the board `t` milliseconds into the motion into `mesh`, replacing
    /// what it held but keeping its allocations, and returns how far each actor that rests on a
    /// tile has yet to go, in world units, as `(rest, offset)`: the star of that tile rides with
    /// it. An actor not on the board (a recruit before its drop) gives `None`, which hides that
    /// star. `shifts` is cleared first and keeps its allocation too.
    pub fn pose(
        &self,
        t: f64,
        frames: &Frames,
        mesh: &mut MeshData,
        shifts: &mut Vec<(TileId, Option<V3>)>,
    ) {
        mesh.positions.clear();
        mesh.normals.clear();
        mesh.uvs.clear();
        mesh.colors.clear();
        mesh.face_tile.clear();
        shifts.clear();
        for actor in &self.actors {
            let now = actor.at(t);
            if let Some((kind, spot)) = now {
                let tile = if spot.along < 0.5 { spot.from } else { spot.to };
                let figure = self.figures.iter().find(|(k, _)| *k == (kind, actor.owner));
                if let Some((_, figure)) = figure {
                    let (stand, lift) = stand(frames, spot);
                    figure.place(mesh, &stand, lift, frames.px, tile);
                }
            }
            if let Some((rest, floor)) = actor.rest {
                let offset = now.map(|(_, spot)| {
                    sub(anchor(frames, spot), anchor(frames, Spot::on(rest, floor)))
                });
                shifts.push((rest, offset));
            }
        }
    }
}

/// What one frame does with the animation a scene is playing.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Frame {
    /// Nothing animates.
    Idle,
    /// Pose the motion this many milliseconds into it.
    Pose(f64),
    /// The animation just ended, or reduced motion cut it short: the static units come back
    /// whole and the actors go.
    Done,
}

/// The animation a scene is playing, if any: started by each animated change, finished by the
/// next change of any kind, by its own end, or at once under reduced motion.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Player {
    motion: Option<Motion>,
}

impl Player {
    /// Plays `motion` from the next frame on, finishing whatever played before: a new command
    /// shows the end of the previous one's animations at once. An empty motion plays nothing.
    /// Returns whether one was cut short.
    pub fn start(&mut self, motion: Motion) -> bool {
        let cut = self.stop();
        self.motion = (!motion.is_empty()).then_some(motion);
        cut
    }

    /// Finishes the animation where it is, as a jump does. Returns whether one played.
    pub fn stop(&mut self) -> bool {
        self.motion.take().is_some()
    }

    /// The animation playing, if any.
    pub fn motion(&self) -> Option<&Motion> {
        self.motion.as_ref()
    }

    /// What the frame at `now` does; under `reduced` motion the animation ends at once.
    pub fn frame(&mut self, now: f64, reduced: bool) -> Frame {
        let Some(motion) = &mut self.motion else {
            return Frame::Idle;
        };
        let t = motion.elapsed(now);
        if reduced || !motion.playing(t) {
            self.motion = None;
            return Frame::Done;
        }
        Frame::Pose(t)
    }
}

/// The actor standing for `holder`, which stands on `tile` with floor `floor`: its own once an
/// earlier event made one, otherwise a new one that starts there.
fn actor_of(holder: &mut Holder, tile: TileId, floor: f64, actors: &mut Vec<Actor>) -> usize {
    *holder.actor.get_or_insert_with(|| {
        actors.push(Actor {
            owner: holder.owner,
            acts: Vec::new(),
            rest: Some((tile, floor)),
        });
        actors.len() - 1
    })
}

/// Ends `actor`, a `kind`, by sinking it into the tile `at` (with its floor): down by the floor
/// and its own height, out of sight.
fn sink(actor: &mut Actor, begin: f64, ms: f64, at: (TileId, f64), kind: UnitKind, pawn: PawnLook) {
    let (tile, floor) = at;
    actor.acts.push(Timed {
        begin,
        ms,
        kind,
        act: Act::Sink {
            tile,
            floor,
            depth: floor + unit_height(kind, pawn),
        },
    });
}

/// The point a figure at `spot` stands on, lifted to its underside.
fn anchor(frames: &Frames, spot: Spot) -> V3 {
    let (s, lift) = stand(frames, spot);
    add(s.g, mul(s.up, lift * frames.px))
}

/// The upright frame a figure at `spot` stands in, and its underside's height above that frame's
/// ground point in world pixels. On a tile centre it is exactly where the static units stand
/// ([`Stand::on`] and the spot's lift). On the way between two centres the figure has come a
/// whole number of world pixels from the first along the straight line to the second, and where
/// that line runs below the curved ground (up to a pixel and a half on the smallest planet) it is
/// lifted by the depth rounded up to whole pixels, so it never sinks into the ground or the cover.
pub fn stand(frames: &Frames, spot: Spot) -> (Stand, f64) {
    let on = |tile: TileId| (Stand::on(frames, tile), spot.lift);
    if spot.along <= 0.0 || spot.from == spot.to {
        return on(spot.from);
    }
    if spot.along >= 1.0 {
        return on(spot.to);
    }
    let (a, b) = (
        &frames.tiles[spot.from.index()],
        &frames.tiles[spot.to.index()],
    );
    let span = len(sub(b.mid, a.mid)) / frames.px;
    let along = (spot.along * span).floor() / span;
    if along <= 0.0 {
        return on(spot.from);
    }
    let mix = |p: V3, q: V3| add(mul(p, 1.0 - along), mul(q, along));
    let g = mix(a.mid, b.mid);
    let ground = len(a.mid) * (1.0 - along) + len(b.mid) * along;
    let depth = ((ground - len(g)) / frames.px).max(0.0);
    (
        Stand::at(g, mix(a.normal, b.normal)),
        spot.lift + depth.ceil(),
    )
}

#[cfg(test)]
#[allow(clippy::pedantic)]
mod tests {
    use cl_hexsphere::HexSphere;
    use cl_model::{Cover, TileState};
    use cl_noise::vec::dot;
    use cl_rules::{Command, GameState, Settings, Unit, apply, reachable};
    use cl_scenery::build_units;

    use super::*;
    use crate::world::World;

    const N: u8 = 3;

    /// Land everywhere; Red owns every tile within three steps of tile 0, where a red unit of
    /// `kind` stands. Red to move.
    fn red_ring(kind: UnitKind) -> (HexSphere, GameState) {
        let sphere = HexSphere::build(N);
        let world = WorldSnapshot {
            frequency: N,
            seed: 1,
            tiles: vec![TileState::land(); sphere.len()],
        };
        let mut state = GameState::new(&world, Settings::default(), 7);
        assert_eq!(state.current, Faction::Red);
        for id in within(&sphere, TileId(0), 3) {
            state.tile_mut(id).owner = Some(Faction::Red);
        }
        put(&mut state, TileId(0), kind, Faction::Red);
        (sphere, state)
    }

    fn put(state: &mut GameState, at: TileId, kind: UnitKind, owner: Faction) {
        state.tile_mut(at).unit = Some(Unit {
            kind,
            owner,
            born: 0,
            acted: false,
        });
    }

    /// Tiles at most `r` steps from `from`, by breadth-first search.
    fn within(sphere: &HexSphere, from: TileId, r: u32) -> Vec<TileId> {
        let mut dist = vec![u32::MAX; sphere.len()];
        dist[from.index()] = 0;
        let mut queue = std::collections::VecDeque::from([from]);
        while let Some(t) = queue.pop_front() {
            for &n in &sphere.tiles[t.index()].neighbors {
                if dist[n.index()] == u32::MAX {
                    dist[n.index()] = dist[t.index()] + 1;
                    queue.push_back(n);
                }
            }
        }
        (0..sphere.len())
            .filter(|&i| dist[i] <= r)
            .map(|i| TileId(i as u32))
            .collect()
    }

    fn snapshot(state: &GameState, sphere: &HexSphere) -> WorldSnapshot {
        state.snapshot(sphere, N, 1)
    }

    /// Plays `command` and plans its animation with no camera following it.
    fn played(sphere: &HexSphere, state: &mut GameState, command: Command) -> Played {
        let before = snapshot(state, sphere);
        let events = apply(state, sphere, command).expect("a legal command");
        let after = snapshot(state, sphere);
        let windows = vec![None; events.len()];
        let motion = Motion::plan(&before, &after, sphere, &events, &windows, &look());
        Played {
            before,
            after,
            events,
            motion,
        }
    }

    struct Played {
        before: WorldSnapshot,
        after: WorldSnapshot,
        events: Vec<Event>,
        motion: Motion,
    }

    fn look() -> UnitLook {
        UnitLook::default()
    }

    /// The farthest destination of the unit on `from`, lowest id first among equals.
    fn farthest(state: &GameState, sphere: &HexSphere, from: TileId) -> (TileId, u32) {
        reachable(state, sphere, from)
            .into_iter()
            .max_by_key(|&(t, s)| (s, std::cmp::Reverse(t)))
            .expect("the unit can move")
    }

    /// The tile under a spot, as the figure's triangles are tagged.
    fn under(spot: Spot) -> TileId {
        if spot.along < 0.5 { spot.from } else { spot.to }
    }

    #[test]
    fn a_move_walks_the_rules_path_one_tile_step_at_a_time() {
        let (sphere, mut state) = red_ring(UnitKind::Pawn);
        let (to, steps) = farthest(&state, &sphere, TileId(0));
        assert_eq!(steps, 4, "three steps through the territory and one claim");
        let own = |t: TileId| state.tile(t).owner == Some(Faction::Red);
        let path = move_path(&sphere, TileId(0), to, own).unwrap();
        let p = played(
            &sphere,
            &mut state,
            Command::MoveUnit {
                from: TileId(0),
                to,
            },
        );
        let m = &p.motion;
        assert_eq!(m.end(), STEP_MS * 4.0);
        assert_eq!(m.rests().collect::<Vec<_>>(), vec![to]);
        // On a tile centre at every whole step, in the path's order.
        for (k, &tile) in path.iter().enumerate() {
            let shown: Vec<Shown> = m.shown(STEP_MS * k as f64).collect();
            assert_eq!(shown.len(), 1);
            let spot = shown[0].spot;
            let on = if spot.along == 0.0 {
                spot.from
            } else {
                spot.to
            };
            assert!(spot.along == 0.0 || spot.along == 1.0, "{spot:?}");
            assert_eq!(on, tile, "step {k}");
        }
        // Between them, always between two neighbours of the path, never across other tiles.
        let mut t = 0.0;
        while t < m.end() {
            let spot = m.shown(t).next().unwrap().spot;
            let i = path.iter().position(|&x| x == spot.from).unwrap();
            if spot.from != spot.to {
                assert_eq!(path[i + 1], spot.to, "at {t} ms");
            }
            assert!((0.0..=1.0).contains(&spot.along));
            t += 7.0;
        }
        // A rest at the end: the static units take over.
        assert!(m.playing(m.end() - 1.0));
        assert!(!m.playing(m.end()));
    }

    #[test]
    fn a_walk_keeps_each_tiles_floor_in_whole_pixels() {
        let (sphere, mut state) = red_ring(UnitKind::Pawn);
        let (to, _) = farthest(&state, &sphere, TileId(0));
        let own = |t: TileId| state.tile(t).owner == Some(Faction::Red);
        let path = move_path(&sphere, TileId(0), to, own).unwrap();
        // A wood and a village on the way, a field at the end: floors up, down and up again.
        state.tile_mut(path[1]).cover = Cover::Forest;
        state.tile_mut(path[2]).cover = Cover::Town;
        state.tile_mut(to).cover = Cover::Field;
        let p = played(
            &sphere,
            &mut state,
            Command::MoveUnit {
                from: TileId(0),
                to,
            },
        );
        let floor = |t: TileId| unit_floor(p.after.tile(t).cover);
        assert!(floor(path[1]) > floor(path[0]));
        let mut t = 0.0;
        while t <= p.motion.end() {
            let spot = p.motion.shown(t).next().unwrap().spot;
            assert_eq!(spot.lift, js::round(spot.lift), "whole pixels at {t} ms");
            assert!(
                spot.lift >= floor(under(spot)),
                "at {t} ms the figure cuts into {}: {spot:?}",
                under(spot)
            );
            // Never higher than the higher of the two floors.
            assert!(spot.lift <= floor(spot.from).max(floor(spot.to)));
            t += 3.0;
        }
        let last = p.motion.shown(p.motion.end()).next().unwrap().spot;
        assert_eq!(last.lift, floor(to));
    }

    #[test]
    fn the_posed_figure_is_the_static_one_at_both_ends_and_rigid_on_the_way() {
        let (sphere, mut state) = red_ring(UnitKind::Knight);
        let (to, _) = farthest(&state, &sphere, TileId(0));
        state.tile_mut(TileId(0)).cover = Cover::Forest;
        let p = played(
            &sphere,
            &mut state,
            Command::MoveUnit {
                from: TileId(0),
                to,
            },
        );
        let world = World::build(sphere.clone(), p.before.clone());
        let frames = &world.frames;
        let (mut mesh, mut shifts) = (MeshData::default(), Vec::new());
        // At the start: exactly what the static builder draws before the move.
        p.motion.pose(0.0, frames, &mut mesh, &mut shifts);
        assert_eq!(mesh, build_units(&p.before, frames, &look()));
        let start = mesh.clone();
        // At the end: exactly what it draws after.
        p.motion
            .pose(p.motion.end(), frames, &mut mesh, &mut shifts);
        assert_eq!(mesh, build_units(&p.after, frames, &look()));
        // Halfway through the first step: the same figure, moved whole pixels along the ground.
        let t = STEP_MS / 2.0;
        let spot = p.motion.shown(t).next().unwrap().spot;
        assert!(spot.along > 0.0 && spot.along < 1.0, "{spot:?}");
        p.motion.pose(t, frames, &mut mesh, &mut shifts);
        assert_eq!(mesh.vertex_count(), start.vertex_count());
        assert_eq!(mesh.colors, start.colors);
        let (here, lift) = stand(frames, spot);
        let there = Stand::on(frames, TileId(0));
        let travelled = len(sub(here.g, there.g)) / frames.px;
        assert!(
            (travelled - js::round(travelled)).abs() < 1e-6 && travelled >= 1.0,
            "{travelled} world pixels"
        );
        let local = |s: &Stand, lift: f64, v: V3| {
            let d = sub(v, add(s.g, mul(s.up, lift * frames.px)));
            [dot(d, s.x), dot(d, s.up), dot(d, s.z)]
        };
        let f32s = |m: &MeshData, i: usize| {
            let p = &m.positions[i * 3..i * 3 + 3];
            [f64::from(p[0]), f64::from(p[1]), f64::from(p[2])]
        };
        let floor0 = unit_floor(Cover::Forest);
        for i in 0..mesh.vertex_count() {
            let a = local(&here, lift, f32s(&mesh, i));
            let b = local(&there, floor0, f32s(&start, i));
            assert!(
                len(sub(a, b)) < 1e-5 * N as f64,
                "vertex {i}: {a:?} vs {b:?}"
            );
        }
    }

    #[test]
    fn a_taken_unit_stands_until_the_taker_arrives_then_sinks_under_it() {
        let (sphere, mut state) = red_ring(UnitKind::Warrior);
        let (to, steps) = farthest(&state, &sphere, TileId(0));
        put(&mut state, to, UnitKind::Pawn, Faction::Yellow);
        state.tile_mut(to).owner = Some(Faction::Yellow);
        let p = played(
            &sphere,
            &mut state,
            Command::MoveUnit {
                from: TileId(0),
                to,
            },
        );
        assert!(
            matches!(
                p.events[0],
                Event::UnitDied {
                    cause: DeathCause::Captured,
                    ..
                }
            ),
            "{:?}",
            p.events
        );
        let arrival = STEP_MS * steps as f64;
        let m = &p.motion;
        assert_eq!(m.end(), arrival + DEATH_MS);
        // The taker rests on the tile; the taken unit rests nowhere.
        assert_eq!(m.rests().collect::<Vec<_>>(), vec![to]);
        let victim = |t: f64| m.shown(t).find(|s| s.kind == UnitKind::Pawn);
        for t in [0.0, arrival / 2.0, arrival - 1.0, arrival] {
            let v = victim(t).expect("still standing before the taker arrives");
            assert_eq!(v.spot, Spot::on(to, unit_floor(Cover::None)), "at {t} ms");
        }
        let sinking = victim(arrival + DEATH_MS / 2.0).unwrap().spot;
        assert!(sinking.lift < unit_floor(Cover::None));
        assert_eq!(victim(arrival + DEATH_MS), None, "gone");
        assert!(
            m.shown(arrival + DEATH_MS)
                .any(|s| s.kind == UnitKind::Warrior)
        );
    }

    #[test]
    fn in_a_batch_of_commands_the_taker_arrives_after_the_unit_it_takes() {
        // A replay frame that played two commands: Yellow walks four tiles onto `t`, then Red
        // takes it there from next door. The taker must not stand on `t` before its victim does.
        let (sphere, mut state) = red_ring(UnitKind::Warrior);
        let ring = within(&sphere, TileId(0), 3);
        for id in state.ids().collect::<Vec<_>>() {
            if !ring.contains(&id) {
                state.tile_mut(id).owner = Some(Faction::Yellow);
            }
        }
        state.tile_mut(TileId(0)).unit = None;
        let r = *ring
            .iter()
            .find(|&&r| !within(&sphere, r, 1).iter().all(|t| ring.contains(t)))
            .expect("a tile on the ring's edge");
        let t = *within(&sphere, r, 1)
            .iter()
            .find(|t| !ring.contains(t))
            .unwrap();
        put(&mut state, r, UnitKind::Warrior, Faction::Red);
        let yellow = |id: TileId| state.tile(id).owner == Some(Faction::Yellow);
        let y = state
            .ids()
            .find(|&y| yellow(y) && move_path(&sphere, y, t, yellow).is_some_and(|p| p.len() == 5))
            .expect("a yellow tile four steps from t");
        put(&mut state, y, UnitKind::Pawn, Faction::Yellow);
        let before = snapshot(&state, &sphere);
        state.tile_mut(y).unit = None;
        put(&mut state, t, UnitKind::Warrior, Faction::Red);
        state.tile_mut(r).unit = None;
        state.tile_mut(t).owner = Some(Faction::Red);
        let after = snapshot(&state, &sphere);
        let events = [
            Event::UnitMoved { from: y, to: t },
            Event::UnitDied {
                tile: t,
                kind: UnitKind::Pawn,
                cause: DeathCause::Captured,
            },
            Event::UnitMoved { from: r, to: t },
            Event::OwnerChanged {
                tile: t,
                from: Some(Faction::Yellow),
                to: Some(Faction::Red),
            },
        ];
        let m = Motion::plan(&before, &after, &sphere, &events, &[None; 4], &look());
        let walk = 4.0 * STEP_MS;
        assert_eq!(m.end(), walk + DEATH_MS);
        let taker = |time: f64| m.shown(time).find(|s| s.kind == UnitKind::Warrior).unwrap();
        // The taker waits next door, then steps in as the victim arrives.
        assert_eq!(taker(0.0).spot, Spot::on(r, unit_floor(Cover::None)));
        assert_eq!(
            taker(walk - STEP_MS).spot,
            Spot::on(r, unit_floor(Cover::None))
        );
        assert_eq!(taker(walk).spot, Spot::on(t, unit_floor(Cover::None)));
        let victim = |time: f64| m.shown(time).find(|s| s.kind == UnitKind::Pawn);
        assert_eq!(
            victim(walk).unwrap().spot,
            Spot::on(t, unit_floor(Cover::None))
        );
        assert_eq!(victim(walk + DEATH_MS), None);
    }

    #[test]
    fn a_recruit_drops_and_an_upgrade_hops_and_changes_rank_at_the_top() {
        let (sphere, mut state) = red_ring(UnitKind::Pawn);
        let capital = TileId(0);
        state.tile_mut(capital).cover = Cover::Capital;
        state.tile_mut(capital).capital_born = Some(0);
        state.treasuries.insert(
            capital,
            cl_rules::Treasury {
                gold: 50,
                wheat: 50,
            },
        );
        let spot = within(&sphere, capital, 1)[1];
        let p = played(&sphere, &mut state, Command::RecruitPawn { at: spot });
        let m = &p.motion;
        assert_eq!(m.end(), RECRUIT_MS);
        assert_eq!(m.rests().collect::<Vec<_>>(), vec![spot]);
        let floor = unit_floor(Cover::None);
        let first = m.shown(0.0).next().unwrap().spot;
        assert_eq!(first.lift, floor + RECRUIT_DROP_WP);
        let mut last = first.lift;
        let mut t = 0.0;
        while t <= m.end() {
            let lift = m.shown(t).next().unwrap().spot.lift;
            assert!(lift <= last, "only down");
            last = lift;
            t += 5.0;
        }
        assert_eq!(last, floor);

        let p = played(&sphere, &mut state, Command::Upgrade { at: capital });
        let m = &p.motion;
        assert_eq!(m.end(), UPGRADE_MS);
        let at = |t: f64| m.shown(t).next().unwrap();
        let floor = unit_floor(Cover::Capital);
        assert_eq!((at(0.0).kind, at(0.0).spot.lift), (UnitKind::Pawn, floor));
        let top = at(UPGRADE_MS / 2.0);
        assert_eq!(
            (top.kind, top.spot.lift),
            (UnitKind::Warrior, floor + UPGRADE_HOP_WP)
        );
        assert_eq!(at(UPGRADE_MS / 2.0 - 1.0).kind, UnitKind::Pawn);
        assert_eq!(
            (at(UPGRADE_MS).kind, at(UPGRADE_MS).spot.lift),
            (UnitKind::Warrior, floor)
        );
    }

    #[test]
    fn a_unit_moved_and_starved_in_one_batch_walks_then_sinks_where_it_stopped() {
        let (sphere, mut state) = red_ring(UnitKind::Pawn);
        let before = snapshot(&state, &sphere);
        let (to, steps) = farthest(&state, &sphere, TileId(0));
        let mut events = apply(
            &mut state,
            &sphere,
            Command::MoveUnit {
                from: TileId(0),
                to,
            },
        )
        .unwrap();
        events.push(Event::UnitDied {
            tile: to,
            kind: UnitKind::Pawn,
            cause: DeathCause::Starved,
        });
        state.tile_mut(to).unit = None;
        let after = snapshot(&state, &sphere);
        let windows = vec![None; events.len()];
        let m = Motion::plan(&before, &after, &sphere, &events, &windows, &look());
        let walk = STEP_MS * steps as f64;
        assert_eq!(m.end(), walk + DEATH_MS, "one after the other");
        assert_eq!(
            m.rests().count(),
            0,
            "nothing left for the static mesh to hide"
        );
        assert_eq!(
            m.shown(walk).next().unwrap().spot,
            Spot::on(to, unit_floor(Cover::None))
        );
        assert_eq!(m.shown(walk + DEATH_MS).next(), None);
    }

    #[test]
    fn r_turn_04_a_followed_act_plays_inside_its_window_and_shrinks_to_fit() {
        let (sphere, mut state) = red_ring(UnitKind::Pawn);
        let before = snapshot(&state, &sphere);
        let (to, steps) = farthest(&state, &sphere, TileId(0));
        let events = apply(
            &mut state,
            &sphere,
            Command::MoveUnit {
                from: TileId(0),
                to,
            },
        )
        .unwrap();
        let after = snapshot(&state, &sphere);
        let plan = |w: Window| {
            let windows = vec![Some(w); events.len()];
            Motion::plan(&before, &after, &sphere, &events, &windows, &look())
        };
        let natural = STEP_MS * steps as f64;
        // Room enough: from the start of the glide, at full length.
        let roomy = plan(Window {
            begin: 400.0,
            end: 400.0 + natural + 500.0,
        });
        assert_eq!(roomy.end(), 400.0 + natural);
        let waiting = roomy.shown(100.0).next().unwrap().spot;
        // At the floor the scene shows: the claim can found a capital at home (R-CAP).
        let home = unit_floor(after.tile(TileId(0)).cover);
        assert_eq!(waiting, Spot::on(TileId(0), home), "waits at home");
        // A busy turn's short window: shrunk to end with it.
        let tight = plan(Window {
            begin: 400.0,
            end: 600.0,
        });
        assert_eq!(tight.end(), 600.0);
        assert_eq!(tight.shown(600.0).next().unwrap().spot.from, to);
    }

    #[test]
    fn r_turn_04_starvation_after_a_watched_turn_waits_for_its_last_stop() {
        let (sphere, mut state) = red_ring(UnitKind::Pawn);
        let before = snapshot(&state, &sphere);
        let events = [Event::UnitDied {
            tile: TileId(0),
            kind: UnitKind::Pawn,
            cause: DeathCause::Starved,
        }];
        state.tile_mut(TileId(0)).unit = None;
        let after = snapshot(&state, &sphere);
        let mut moves = vec![Event::UnitMoved {
            from: TileId(50),
            to: TileId(51),
        }];
        moves.extend(events.iter().copied());
        let windows = vec![
            Some(Window {
                begin: 0.0,
                end: 900.0,
            }),
            None,
        ];
        // The move has no unit in `before` and animates nothing; the death waits for its stop.
        let m = Motion::plan(&before, &after, &sphere, &moves, &windows, &look());
        assert_eq!(m.end(), 900.0 + DEATH_MS);
        assert_eq!(
            m.shown(899.0).next().unwrap().spot.lift,
            unit_floor(Cover::None)
        );
    }

    #[test]
    fn a_move_the_territory_does_not_allow_jumps_instead_of_cutting_across() {
        let (sphere, state) = red_ring(UnitKind::Pawn);
        let before = snapshot(&state, &sphere);
        let far = TileId(sphere.len() as u32 - 1);
        let events = vec![Event::UnitMoved {
            from: TileId(0),
            to: far,
        }];
        let mut after = before.clone();
        after.tile_mut(far).unit = after.tile(TileId(0)).unit;
        after.tile_mut(TileId(0)).unit = None;
        let m = Motion::plan(&before, &after, &sphere, &events, &[None], &look());
        assert_eq!(m.end(), 0.0);
        assert_eq!(m.shown(0.0).next().unwrap().spot.from, far);
        // Events that touch no unit animate nothing.
        let quiet = [Event::TurnStarted {
            faction: Faction::Yellow,
            turn: 1,
        }];
        assert!(Motion::plan(&before, &before, &sphere, &quiet, &[None], &look()).is_empty());
    }

    #[test]
    fn the_star_of_a_moving_unit_rides_with_it_and_hides_while_it_is_not_there() {
        let (sphere, mut state) = red_ring(UnitKind::Pawn);
        let (to, _) = farthest(&state, &sphere, TileId(0));
        let p = played(
            &sphere,
            &mut state,
            Command::MoveUnit {
                from: TileId(0),
                to,
            },
        );
        let world = World::build(sphere.clone(), p.before.clone());
        let frames = &world.frames;
        let (mut mesh, mut shifts) = (MeshData::default(), Vec::new());
        p.motion.pose(0.0, frames, &mut mesh, &mut shifts);
        let lifted = |t: TileId| {
            let s = Stand::on(frames, t);
            add(
                s.g,
                mul(s.up, unit_floor(p.after.tile(t).cover) * frames.px),
            )
        };
        let (tile, by) = shifts[0];
        assert_eq!(tile, to);
        let by = by.unwrap();
        // At the start the star of `to` stands over the unit's start instead.
        assert!(
            len(sub(add(lifted(to), by), lifted(TileId(0)))) < 1e-9,
            "{by:?}"
        );
        p.motion
            .pose(p.motion.end(), frames, &mut mesh, &mut shifts);
        assert!(len(shifts[0].1.unwrap()) < 1e-12, "home at the end");

        // A recruit's star is hidden until the recruit drops in.
        let windows = [Some(Window {
            begin: 500.0,
            end: 2000.0,
        })];
        let at = within(&sphere, TileId(0), 1)[1];
        let events = [Event::UnitCreated {
            tile: at,
            kind: UnitKind::Pawn,
        }];
        let m = Motion::plan(&p.after, &p.after, &sphere, &events, &windows, &look());
        m.pose(100.0, frames, &mut mesh, &mut shifts);
        assert_eq!(shifts, vec![(at, None)]);
        assert_eq!(mesh.vertex_count(), 0, "not on the board yet");
        m.pose(600.0, frames, &mut mesh, &mut shifts);
        assert!(shifts[0].1.is_some());
        assert!(mesh.vertex_count() > 0);
    }

    #[test]
    fn a_new_command_finishes_the_running_animation_and_reduced_motion_shows_the_end_at_once() {
        let (sphere, mut state) = red_ring(UnitKind::Pawn);
        let (to, _) = farthest(&state, &sphere, TileId(0));
        let p = played(
            &sphere,
            &mut state,
            Command::MoveUnit {
                from: TileId(0),
                to,
            },
        );
        let mut player = Player::default();
        assert_eq!(player.frame(0.0, false), Frame::Idle);
        assert!(!player.start(p.motion.clone()));
        // Timed from its first frame, whenever that comes.
        assert_eq!(player.frame(1000.0, false), Frame::Pose(0.0));
        assert_eq!(player.frame(1100.0, false), Frame::Pose(100.0));
        // The next command cuts it short: nothing of it is left to pose.
        let next = p.motion.clone();
        assert!(player.start(next.clone()), "one was playing");
        assert_eq!(player.motion(), Some(&next));
        assert_eq!(
            player.frame(1200.0, false),
            Frame::Pose(0.0),
            "the new one starts over"
        );
        // A change with nothing to animate also ends it.
        assert!(player.start(Motion::default()));
        assert_eq!(player.frame(1300.0, false), Frame::Idle);
        // Its own end.
        player.start(next.clone());
        player.frame(0.0, false);
        assert_eq!(player.frame(next.end(), false), Frame::Done);
        assert_eq!(player.frame(next.end() + 16.0, false), Frame::Idle);
        // Reduced motion: done on the first frame, or the moment it is switched on.
        player.start(next.clone());
        assert_eq!(player.frame(0.0, true), Frame::Done);
        player.start(next.clone());
        player.frame(0.0, false);
        assert_eq!(player.frame(16.0, true), Frame::Done);
        // A jump stops it too.
        player.start(next);
        assert!(player.stop());
        assert!(!player.stop());
    }

    #[test]
    fn the_same_events_give_the_same_motion() {
        let (sphere, state) = red_ring(UnitKind::Knight);
        let (to, _) = farthest(&state, &sphere, TileId(0));
        let run = || {
            played(
                &sphere,
                &mut state.clone(),
                Command::MoveUnit {
                    from: TileId(0),
                    to,
                },
            )
            .motion
        };
        assert_eq!(run(), run());
    }
}
