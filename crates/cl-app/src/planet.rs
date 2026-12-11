//! The planet on the GPU: the ported builders assembled once, drawn every frame, and brought up to
//! date by [`Planet::update`] when the world changes.
//!
//! What is here is what has been ported. The halo is its own issue and joins this list as it lands;
//! it is one more mesh and one more material, not a change to how the scene is put together. The
//! backdrop behind all of it is [`crate::space::Backdrop`], drawn in the pass before this one.

use std::collections::BTreeSet;
use std::rc::Rc;

use cl_model::{MeshData, Texture, TileId, WorldSnapshot, hex_rgb};
use cl_noise::vec::V3;
use cl_pixelart::{
    DITHER_FLOOR, FOAM_FRAMES, make_cliff_texture, make_cloud_sky, make_field_texture,
    make_foam_texture, palette, sky_seed,
};
use cl_render::{
    DrawUniform, FLAG_CLOUD_HOLE, FLAG_TEXTURED, FLAG_VERTEX_COLOR, GpuTexture, Material,
    MaterialDesc, Mesh, Renderer, Topology,
};
use cl_rules::Event;
use cl_scenery::{
    HOVER_COLOR, TERRITORY_COLOR, build_atmosphere, build_clouds, build_units_except, hole_at,
    hole_rest,
};

use crate::dirty::Dirty;
use crate::follow::Window;
use crate::motion::{Frame, Motion, Player};
use crate::world::{World, look};

/// Colour of the debug edge ribbons (`MeshBasicMaterial({color: 0x1b2c22})`).
pub const EDGE_COLOR: &str = "#1b2c22";

/// Ring around the selected tile: the hover ring's teal (`cl_ui::theme::TEAL`), the colour the
/// readout's tile line wears. Not gold, which the territory outline under it already is. Not in the
/// prototype, which has no selection.
pub const SELECT_COLOR: u32 = HOVER_COLOR;

/// Rings around the tiles the selected unit can reach: the HUD's text colour
/// (`cl_ui::theme::TEXT`), so the range reads apart from the teal selection and the gold
/// territory outline. Not in the prototype, which has no units to move.
pub const REACH_COLOR: u32 = 0x00ec_e4d4;

/// `alphaTest` of the surf: its sheet is either a foam texel or nothing.
pub const FOAM_ALPHA_TEST: f32 = 0.5;

/// One mesh, the material it is drawn with, and the uniform behind that material.
struct Part {
    mesh: Mesh,
    material: Material,
    uniform: DrawUniform,
}

impl Part {
    fn upload(
        renderer: &mut Renderer,
        device: &wgpu::Device,
        data: &MeshData,
        desc: MaterialDesc,
        uniform: DrawUniform,
        map: Option<&GpuTexture>,
    ) -> Self {
        Self {
            mesh: renderer.upload_mesh(device, data),
            material: renderer.material(device, desc, &uniform, map),
            uniform,
        }
    }

    fn flush(&self, queue: &wgpu::Queue) {
        self.material.set(queue, &self.uniform);
    }

    /// A new mesh and map under the same uniform, so the replacement keeps the orientation and the
    /// surf frame the old part was last given.
    fn replace(
        &mut self,
        renderer: &mut Renderer,
        device: &wgpu::Device,
        data: &MeshData,
        desc: MaterialDesc,
        map: Option<&GpuTexture>,
    ) {
        *self = Self::upload(renderer, device, data, desc, self.uniform, map);
    }
}

/// One cloud deck drawn from the shared shell: its own tint, map and scale, but not its own
/// geometry. Like [`Part`], but without a mesh of its own.
struct CloudPart {
    material: Material,
    uniform: DrawUniform,
    scale: f32,
}

/// The cloud stack. The three decks share one uploaded shell and differ only in the uniform and
/// the map, exactly as the prototype's three meshes share one geometry — so the decks stay
/// concentric and the GPU holds the shell once instead of three times.
struct CloudStack {
    mesh: Mesh,
    decks: Vec<CloudPart>,
}

/// `model` scaled about the origin. The model matrix is column-major, so a uniform scale multiplies
/// the first three columns and leaves the translation column alone.
fn scaled(model: [f32; 16], s: f32) -> [f32; 16] {
    let mut m = model;
    for v in &mut m[..12] {
        *v *= s;
    }
    m
}

/// Textures every world shares: the cliff, surf and field strips, and the sky. The prototype
/// builds each of these once — the sky from the first world that asks, which is the one the app
/// opens on (`cloudSky`) — so a reroll or a size change reuses them rather than building them
/// again, and eleven cached sizes do not hold eleven skies.
pub struct Shared {
    cliff: GpuTexture,
    foam: GpuTexture,
    field: GpuTexture,
    sky: Vec<GpuTexture>,
}

impl Shared {
    /// Uploads the strips and the sky grown from `world_seed`.
    pub fn new(
        renderer: &Renderer,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        world_seed: u32,
    ) -> Self {
        let upload = |t: &Texture| -> GpuTexture { renderer.upload_texture(device, queue, t) };
        Self {
            cliff: upload(&make_cliff_texture()),
            foam: upload(&make_foam_texture()),
            field: upload(&make_field_texture()),
            // The sky runs on its own stream: the prototype folds the world seed at the call site
            // so the weather does not correlate with the terrain grown from the same number.
            sky: make_cloud_sky(sky_seed(world_seed))
                .decks
                .iter()
                .map(upload)
                .collect(),
        }
    }
}

/// Which optional layers are drawn: the debug panel's `Air`, `Clouds` and `Edges`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Layers {
    /// The atmosphere shell (the app hides the halo with it).
    pub air: bool,
    /// The cloud decks.
    pub clouds: bool,
    /// The debug edge ribbons.
    pub edges: bool,
}

/// The world, its meshes, and the GPU resources they are drawn from.
pub struct Planet {
    /// The snapshot and everything built from it. Private: a change that bypassed
    /// [`Planet::update`] would leave the GPU copy behind.
    world: World,
    /// Radius of the atmosphere shell. The halo is sized and parked against it.
    pub air_radius: f64,
    /// The maps a rebuilt part is bound to again; the atlas is the only one that ever changes, and
    /// the rest are shared with every other world.
    atlas_map: GpuTexture,
    shared: Rc<Shared>,
    ground: Part,
    walls: Part,
    foam: Part,
    /// The debug edge ribbons, drawn only when the panel's `Edges` is on.
    edges: Part,
    air: Part,
    /// The territory outline, drawn unlit over whatever it lies on.
    border: Part,
    /// The hover ring and the tile it is drawn around, while one is hovered.
    ring: Option<(TileId, Part)>,
    /// The selection ring and the range preview, and what they were drawn for.
    marks: Marks,
    clouds: CloudStack,
    /// Field tops and sides, the fence posts, the crowns, then the villages — the prototype's
    /// cover order — and last the castles, which the prototype does not have. Empty where the
    /// world grew no cover at all.
    cover: Vec<Part>,
    /// The unit figures, flat vertex colour like the castles. While a [`Motion`] plays it leaves
    /// out the units its actors stand for.
    units: Part,
    /// The figures a [`Motion`] is moving, drawn like the units; empty while nothing moves.
    actors: Part,
    /// The animation playing, if any.
    player: Player,
    /// The actor mesh on the CPU, posed every frame of an animation into the same allocations.
    actor_mesh: MeshData,
    /// Per tile an actor rests on, how far off its place that tile's star rides this frame, or
    /// `None` to leave it out; empty while nothing moves.
    shifts: Vec<(TileId, Option<V3>)>,
    /// The stars must be posed again although the camera and the clock stood still: an animation
    /// moved one, or ended.
    stars_moved: bool,
    /// The availability stars, posed for the camera and the star clock every frame.
    stars: Part,
    /// The pose the star mesh was last written for: the mount and the clock reading.
    star_pose: StarPose,
    /// The star mesh on the CPU, kept so that posing every frame reuses its allocations.
    star_mesh: MeshData,
}

/// What orients the star mesh for one frame: the camera's orientation in the planet's frame as a
/// quaternion `[x, y, z, w]`, and the star clock's reading in seconds.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct StarPose {
    /// The camera's orientation in the planet's frame.
    pub mount: [f64; 4],
    /// Seconds into the star's turn ([`cl_scenery::StarClock`]).
    pub seconds: f64,
}

impl Default for StarPose {
    /// The unturned planet seen from the start of a turn.
    fn default() -> Self {
        Self {
            mount: [0.0, 0.0, 0.0, 1.0],
            seconds: 0.0,
        }
    }
}

/// The material of the flat vertex-coloured solids (villages, castles, units, stars), with `model`
/// the orientation it starts with.
fn vertex_colored(model: [f32; 16]) -> DrawUniform {
    DrawUniform {
        flags: FLAG_VERTEX_COLOR,
        model,
        ..DrawUniform::default()
    }
}

/// The selected tile and the tiles its unit can reach, as last drawn.
#[derive(Default)]
struct Marks {
    selected: Option<TileId>,
    reach: BTreeSet<TileId>,
    /// The selection ring, then the range rings; a part only where it has a tile.
    parts: Vec<Part>,
}

/// A palette colour as the shader wants it: raw, with no colour-space conversion, exactly as
/// three.js passes a hex value through under `LinearEncoding`.
fn color(hex: &str) -> [f32; 4] {
    let c = hex_rgb(hex);
    [
        f32::from(c[0]) / 255.0,
        f32::from(c[1]) / 255.0,
        f32::from(c[2]) / 255.0,
        1.0,
    ]
}

/// [`color`] for a colour given as `0xRRGGBB`, as the scenery's constants are.
fn color_rgb(rgb: u32) -> [f32; 4] {
    let [_, r, g, b] = rgb.to_be_bytes();
    [
        f32::from(r) / 255.0,
        f32::from(g) / 255.0,
        f32::from(b) / 255.0,
        1.0,
    ]
}

/// The outline's material: flat [`TERRITORY_COLOR`], with `model` the orientation it starts with.
fn border_uniform(model: [f32; 16]) -> DrawUniform {
    DrawUniform {
        color: color_rgb(TERRITORY_COLOR),
        model,
        ..DrawUniform::default()
    }
}

/// `uv_transform` of the surf at frame `f`: the sheet stacks every frame, so `repeat.y` is one
/// frame's share of it and the offset walks up the stack.
fn foam_uv(frame: u32) -> [f32; 4] {
    let share = 1.0 / FOAM_FRAMES as f32;
    [1.0, share, 0.0, frame as f32 * share]
}

impl Planet {
    /// Uploads every ported layer of `world`, binding the strips and the sky from `shared`.
    pub fn new(
        renderer: &mut Renderer,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        shared: Rc<Shared>,
        world: World,
    ) -> Self {
        let frames = &world.frames;
        // The shells sit at fixed heights above the land shell, so no change of the world moves
        // them: they are built here once and never again.
        let shell = build_atmosphere(&world.sphere, frames.px);
        let sky = build_clouds(&world.sphere, frames, frames.px);

        let atlas_map = renderer.upload_texture(device, queue, &world.atlas.texture);

        let textured = DrawUniform {
            flags: FLAG_TEXTURED | FLAG_VERTEX_COLOR,
            ..DrawUniform::default()
        };
        let ground = Part::upload(
            renderer,
            device,
            &world.terrain.mesh,
            MaterialDesc::lambert(),
            textured,
            Some(&atlas_map),
        );
        let walls = Part::upload(
            renderer,
            device,
            &world.terrain.walls,
            MaterialDesc::lambert(),
            textured,
            Some(&shared.cliff),
        );
        let foam = Part::upload(
            renderer,
            device,
            &world.terrain.foam,
            MaterialDesc::lambert_double_sided(),
            DrawUniform {
                uv_transform: foam_uv(0),
                params: [FOAM_ALPHA_TEST, 0.0, 0.0, 1.0],
                flags: FLAG_TEXTURED,
                ..DrawUniform::default()
            },
            Some(&shared.foam),
        );
        let edges = Part::upload(
            renderer,
            device,
            &world.terrain.edges,
            MaterialDesc::unlit_double_sided(),
            DrawUniform {
                color: color(EDGE_COLOR),
                ..DrawUniform::default()
            },
            None,
        );
        let air = Part::upload(
            renderer,
            device,
            &shell.mesh,
            MaterialDesc::unlit(),
            DrawUniform {
                color: color(palette::AIR_COLOR),
                ..DrawUniform::default()
            },
            None,
        );

        let border = Part::upload(
            renderer,
            device,
            &world.border,
            MaterialDesc::border(),
            border_uniform(DrawUniform::default().model),
            None,
        );

        // The sky: one shell on the GPU, one deck per map. `alphaTest` at the dither floor keeps
        // the pixel edges hard and the depth correct in a single pass, and the hole rides the
        // uniform, shut until something opens it.
        let cloud_mesh = renderer.upload_mesh(device, &sky.shell.mesh);
        let decks = sky
            .decks
            .iter()
            .zip(&shared.sky)
            .map(|(deck, map)| {
                let [out, inner, open] = hole_rest();
                let uniform = DrawUniform {
                    color: color(deck.tone),
                    params: [DITHER_FLOOR as f32, out as f32, inner as f32, open as f32],
                    flags: FLAG_TEXTURED | FLAG_CLOUD_HOLE,
                    ..DrawUniform::default()
                };
                CloudPart {
                    material: renderer.material(device, MaterialDesc::cloud(), &uniform, Some(map)),
                    uniform,
                    scale: deck.scale as f32,
                }
            })
            .collect();
        let clouds = CloudStack {
            mesh: cloud_mesh,
            decks,
        };

        let start = DrawUniform::default().model;
        let cover = cover_parts(renderer, device, &world, &shared.field, start);
        let units = Part::upload(
            renderer,
            device,
            &world.units,
            MaterialDesc::lambert(),
            vertex_colored(start),
            None,
        );
        let actors = Part::upload(
            renderer,
            device,
            &MeshData::default(),
            MaterialDesc::lambert(),
            vertex_colored(start),
            None,
        );
        let star_pose = StarPose::default();
        let mut star_mesh = MeshData::default();
        world
            .stars
            .pose(star_pose.mount, star_pose.seconds, &mut star_mesh);
        let stars = Part::upload(
            renderer,
            device,
            &star_mesh,
            MaterialDesc::lambert(),
            vertex_colored(start),
            None,
        );

        Self {
            world,
            air_radius: shell.radius,
            atlas_map,
            shared,
            ground,
            walls,
            foam,
            edges,
            air,
            border,
            ring: None,
            marks: Marks::default(),
            clouds,
            cover,
            units,
            actors,
            player: Player::default(),
            actor_mesh: MeshData::default(),
            shifts: Vec::new(),
            stars_moved: false,
            stars,
            star_pose,
            star_mesh,
        }
    }

    /// The snapshot and everything built from it, as last uploaded.
    pub fn world(&self) -> &World {
        &self.world
    }

    /// Moves to `snapshot`, rebuilding and uploading only what `dirty` reaches; see
    /// [`World::update`]. The atmosphere and the clouds never change with the world.
    ///
    /// # Panics
    /// If `snapshot` is of another world, as [`World::update`] does.
    pub fn update(
        &mut self,
        renderer: &mut Renderer,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        snapshot: WorldSnapshot,
        dirty: &Dirty,
    ) {
        let rebuilt = self.world.update(snapshot, dirty);
        // A jump ends whatever was animating: the static units come back whole.
        let stopped = self.stop_motion(renderer, device);
        if rebuilt.atlas {
            self.atlas_map = renderer.upload_texture(device, queue, &self.world.atlas.texture);
        }
        // The ground's material binds the atlas, so a repainted atlas rebinds it even when the
        // mesh itself stayed; a retint changes only its vertex colours, which live in the mesh.
        if rebuilt.atlas || rebuilt.terrain || rebuilt.tint {
            let mesh = &self.world.terrain.mesh;
            self.ground.replace(
                renderer,
                device,
                mesh,
                MaterialDesc::lambert(),
                Some(&self.atlas_map),
            );
        }
        if rebuilt.terrain {
            let terrain = &self.world.terrain;
            self.walls.replace(
                renderer,
                device,
                &terrain.walls,
                MaterialDesc::lambert(),
                Some(&self.shared.cliff),
            );
            self.foam.replace(
                renderer,
                device,
                &terrain.foam,
                MaterialDesc::lambert_double_sided(),
                Some(&self.shared.foam),
            );
            self.edges.replace(
                renderer,
                device,
                &terrain.edges,
                MaterialDesc::unlit_double_sided(),
                None,
            );
        }
        if rebuilt.cover || rebuilt.capitals {
            let model = self.ground.uniform.model;
            self.cover = cover_parts(renderer, device, &self.world, &self.shared.field, model);
        }
        if rebuilt.border {
            self.border.replace(
                renderer,
                device,
                &self.world.border,
                MaterialDesc::border(),
                None,
            );
        }
        if rebuilt.units || stopped {
            self.units.replace(
                renderer,
                device,
                &self.world.units,
                MaterialDesc::lambert(),
                None,
            );
        }
        // A new placement changes the star mesh's size, so it is uploaded afresh in the pose it
        // was last shown in; the frame then turns it on as usual.
        if rebuilt.stars {
            let pose = self.star_pose;
            self.world
                .stars
                .pose(pose.mount, pose.seconds, &mut self.star_mesh);
            self.stars.replace(
                renderer,
                device,
                &self.star_mesh,
                MaterialDesc::lambert(),
                None,
            );
        }
        // The rings ride above their tiles' cover and level, which the update may have moved.
        if let Some((tile, _)) = self.ring.take() {
            self.set_hover(renderer, device, Some(tile));
        }
        let marks = std::mem::take(&mut self.marks);
        self.set_marks(renderer, device, marks.selected, &marks.reach);
    }

    /// Draws the selection ring around `selected` and the range preview around `reach`, or hides
    /// them. Rebuilds only when either changes, so the redraw can call it every frame.
    ///
    /// The prototype has neither: the rings are the hover ring's, drawn as one line list per
    /// colour ([`SELECT_COLOR`], [`REACH_COLOR`]). A tile both selected and reachable cannot occur:
    /// a unit never reaches the tile it stands on.
    pub fn set_marks(
        &mut self,
        renderer: &mut Renderer,
        device: &wgpu::Device,
        selected: Option<TileId>,
        reach: &BTreeSet<TileId>,
    ) {
        if self.marks.selected == selected && self.marks.reach == *reach {
            return;
        }
        let model = self.ground.uniform.model;
        let world = &self.world;
        let parts = [
            (world.rings(selected), SELECT_COLOR),
            (world.rings(reach.iter().copied()), REACH_COLOR),
        ]
        .into_iter()
        .filter(|(mesh, _)| mesh.vertex_count() > 0)
        .map(|(mesh, rgb)| {
            Part::upload(
                renderer,
                device,
                &mesh,
                MaterialDesc {
                    topology: Topology::LineList,
                    ..MaterialDesc::unlit_double_sided()
                },
                DrawUniform {
                    color: color_rgb(rgb),
                    model,
                    ..DrawUniform::default()
                },
                None,
            )
        })
        .collect();
        self.marks = Marks {
            selected,
            reach: reach.clone(),
            parts,
        };
    }

    /// Moves to `snapshot` at once, as [`Planet::update`] does, and animates the units `events`
    /// touched on the way there ([`crate::motion`]): the figures lag behind the state for a moment,
    /// nothing else does. `windows` says when the camera shows each event
    /// ([`crate::Follow::watch`]). An animation still playing is finished first.
    ///
    /// # Panics
    /// If `snapshot` is of another world, as [`World::update`] does, or `windows` does not have one
    /// entry per event.
    #[allow(clippy::too_many_arguments)] // the GPU handles, then what changed and when it shows
    pub fn animate(
        &mut self,
        renderer: &mut Renderer,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        snapshot: WorldSnapshot,
        events: &[Event],
        windows: &[Option<Window>],
    ) {
        let motion = Motion::plan(
            &self.world.snapshot,
            &snapshot,
            &self.world.sphere,
            events,
            windows,
            &look(),
        );
        let dirty = Dirty::between(&self.world.snapshot, &snapshot);
        self.update(renderer, device, queue, snapshot, &dirty);
        self.player.start(motion);
        let Some(motion) = self.player.motion() else {
            return;
        };
        let units = build_units_except(&self.world.snapshot, &self.world.frames, &look(), |t| {
            motion.rests().any(|r| r == t)
        });
        self.units
            .replace(renderer, device, &units, MaterialDesc::lambert(), None);
        self.stars_moved = true;
    }

    /// Whether an animation is playing.
    pub fn animating(&self) -> bool {
        self.player.motion().is_some()
    }

    /// Poses the animation for the frame at `now`, in milliseconds on the clock that stands still
    /// while the app is paused. The redraw calls it every frame; with nothing animating it does
    /// nothing. At the animation's end, or at once under reduced motion, the static units come
    /// back whole and the actors go.
    pub fn set_motion(
        &mut self,
        renderer: &mut Renderer,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        now: f64,
        reduced: bool,
    ) {
        let t = match self.player.frame(now, reduced) {
            Frame::Idle => return,
            Frame::Done => {
                self.drop_actors(renderer, device);
                self.units.replace(
                    renderer,
                    device,
                    &self.world.units,
                    MaterialDesc::lambert(),
                    None,
                );
                return;
            }
            Frame::Pose(t) => t,
        };
        let Some(motion) = self.player.motion() else {
            return;
        };
        motion.pose(
            t,
            &self.world.frames,
            &mut self.actor_mesh,
            &mut self.shifts,
        );
        let count = self.actor_mesh.vertex_count();
        if count > 0 && count == self.actors.mesh.vertex_count() as usize {
            renderer.rewrite_mesh(queue, &self.actors.mesh, &self.actor_mesh);
        } else {
            self.actors.replace(
                renderer,
                device,
                &self.actor_mesh,
                MaterialDesc::lambert(),
                None,
            );
        }
        self.stars_moved = true;
    }

    /// Shows the end of the animation at once, if one plays: the static units whole again, the
    /// actors gone. For a planet leaving the screen, whose animation would otherwise wait for the
    /// next frame that shows it.
    pub fn finish_motion(&mut self, renderer: &mut Renderer, device: &wgpu::Device) {
        if self.stop_motion(renderer, device) {
            self.units.replace(
                renderer,
                device,
                &self.world.units,
                MaterialDesc::lambert(),
                None,
            );
        }
    }

    /// Ends the animation, if one plays, and drops its actors and star shifts. Returns whether one
    /// played, in which case the caller uploads the whole static unit mesh again.
    fn stop_motion(&mut self, renderer: &mut Renderer, device: &wgpu::Device) -> bool {
        if !self.player.stop() {
            return false;
        }
        self.drop_actors(renderer, device);
        true
    }

    /// Empties the actor mesh and the star shifts, so the stars stand on their own tiles again.
    fn drop_actors(&mut self, renderer: &mut Renderer, device: &wgpu::Device) {
        self.actor_mesh = MeshData::default();
        self.shifts.clear();
        self.actors.replace(
            renderer,
            device,
            &self.actor_mesh,
            MaterialDesc::lambert(),
            None,
        );
        self.stars_moved = true;
    }

    /// Draws the hover ring around `tile`, or hides it: the prototype's `setRing(hoverRing, …)`.
    /// Rebuilds only when the tile changes, so the redraw can call it every frame.
    pub fn set_hover(
        &mut self,
        renderer: &mut Renderer,
        device: &wgpu::Device,
        tile: Option<TileId>,
    ) {
        if self.ring.as_ref().map(|(t, _)| *t) == tile {
            return;
        }
        let model = self.ground.uniform.model;
        self.ring = tile.and_then(|t| {
            let mesh = self.world.ring(t)?;
            let part = Part::upload(
                renderer,
                device,
                &mesh,
                // `LineBasicMaterial`: flat colour, no lighting, a one-pixel line.
                MaterialDesc {
                    topology: Topology::LineStrip,
                    ..MaterialDesc::unlit_double_sided()
                },
                DrawUniform {
                    color: color_rgb(HOVER_COLOR),
                    model,
                    ..DrawUniform::default()
                },
                None,
            );
            Some((t, part))
        });
    }

    /// Shows frame `frame` of the surf sheet. [`crate::clocks::Surf`] says which and when.
    pub fn set_surf_frame(&mut self, queue: &wgpu::Queue, frame: u32) {
        self.foam.uniform.uv_transform = foam_uv(frame);
        self.foam.flush(queue);
    }

    /// Turns the sky to the texture offset `offset` (turns, whole texels; see
    /// [`crate::clocks::Drift`]). Every deck shares the offset, so the stack drifts as one, as the
    /// prototype's decks share one phase and one texture offset. The sky's `repeat` is one, so the
    /// offset is the whole of the transform.
    ///
    /// The offset moves a whole texel about one and a half times a second, so the redraw can call
    /// this every frame: it writes the decks only when the offset changed.
    pub fn set_sky_offset(&mut self, queue: &wgpu::Queue, offset: f64) {
        let uv = [1.0, 1.0, offset as f32, 0.0];
        for deck in &mut self.clouds.decks {
            if deck.uniform.uv_transform != uv {
                deck.uniform.uv_transform = uv;
                deck.material.set(queue, &deck.uniform);
            }
        }
    }

    /// Turns the availability stars to `pose`. The redraw calls it every frame, after
    /// [`Planet::set_motion`]: it rewrites the uploaded star mesh in place, and only when the pose
    /// changed, or an animation moved a star, and some star stands. A star whose unit an animation
    /// carries rides with the figure, and is left out while the figure is not on the board.
    pub fn set_stars(
        &mut self,
        renderer: &mut Renderer,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        pose: StarPose,
    ) {
        if pose == self.star_pose && !self.stars_moved {
            return;
        }
        self.star_pose = pose;
        self.stars_moved = false;
        if self.world.stars.is_empty() {
            return;
        }
        let shifts = &self.shifts;
        self.world
            .stars
            .pose_with(pose.mount, pose.seconds, &mut self.star_mesh, |tile| {
                shifts
                    .iter()
                    .find(|(t, _)| *t == tile)
                    .map_or(Some([0.0; 3]), |(_, by)| *by)
            });
        if self.star_mesh.vertex_count() == self.stars.mesh.vertex_count() as usize {
            renderer.rewrite_mesh(queue, &self.stars.mesh, &self.star_mesh);
        } else {
            // A star left out, or back: another shape.
            self.stars.replace(
                renderer,
                device,
                &self.star_mesh,
                MaterialDesc::lambert(),
                None,
            );
        }
    }

    /// Points every layer at the planet's current orientation.
    pub fn set_model(&mut self, queue: &wgpu::Queue, model: [f32; 16]) {
        let fixed = [
            &mut self.ground,
            &mut self.walls,
            &mut self.foam,
            &mut self.edges,
            &mut self.air,
            &mut self.border,
            &mut self.units,
            &mut self.actors,
            &mut self.stars,
        ];
        let ring = self.ring.as_mut().map(|(_, p)| p);
        for part in fixed
            .into_iter()
            .chain(self.cover.iter_mut())
            .chain(ring)
            .chain(self.marks.parts.iter_mut())
        {
            part.uniform.model = model;
            part.flush(queue);
        }
        for deck in &mut self.clouds.decks {
            deck.uniform.model = scaled(model, deck.scale);
            deck.material.set(queue, &deck.uniform);
        }
    }

    /// Opens the see-through hole for the camera's distance. Scrolling in opens a hole in the
    /// weather over what the camera points at rather than thinning the whole sky, and because the
    /// dither lives in the texture at one texel per world pixel its rim breaks into world-pixel
    /// speckle by itself. The camera stays on `+z` looking at the origin — the planet spins, not
    /// the camera — so the opening always faces the viewer and only its width and depth change.
    ///
    /// Call it whenever the distance changes; it writes only the decks.
    pub fn set_camera_distance(&mut self, queue: &wgpu::Queue, distance: f32) {
        let [out, inner, open] = hole_at(f64::from(distance));
        for deck in &mut self.clouds.decks {
            deck.uniform.params = [DITHER_FLOOR as f32, out as f32, inner as f32, open as f32];
            deck.material.set(queue, &deck.uniform);
        }
    }

    /// Draws the planet: opaque solids first — the units and their stars right after the cover
    /// they stand on — then the territory outline and the surf (the prototype's `renderOrder` 1),
    /// then the cloud decks low to high, as the prototype's `renderOrder` asks. The decks are the
    /// outermost shells and each writes depth, so what separates them is the depth buffer; the
    /// order only settles ties between decks.
    ///
    /// `layers` hides what the debug panel switched off, as the prototype's `visible = false` does.
    pub fn draw(&self, renderer: &Renderer, pass: &mut wgpu::RenderPass<'_>, layers: Layers) {
        let edges = layers.edges.then_some(&self.edges);
        let air = layers.air.then_some(&self.air);
        for part in [&self.ground, &self.walls]
            .into_iter()
            .chain(edges)
            .chain(self.cover.iter())
            .chain([&self.units, &self.actors, &self.stars])
            .chain(air)
            .chain([&self.border, &self.foam])
            // The ring last of the solids: its `renderOrder` is 2. The selection and range rings
            // are lines like it and follow it.
            .chain(self.ring.as_ref().map(|(_, p)| p))
            .chain(self.marks.parts.iter())
        {
            renderer.draw(pass, &part.material, &part.mesh);
        }
        if layers.clouds {
            for deck in &self.clouds.decks {
                renderer.draw(pass, &deck.material, &self.clouds.mesh);
            }
        }
    }
}

/// The cover layers' parts, in the prototype's cover order: field tops and sides, the fence posts,
/// the crowns, then the villages; the castles come last. Empty where the world grew no cover at all. `model` is the
/// orientation the parts start with, so a rebuild mid-drag does not flash the unspun planet.
fn cover_parts(
    renderer: &mut Renderer,
    device: &wgpu::Device,
    world: &World,
    field_map: &GpuTexture,
    model: [f32; 16],
) -> Vec<Part> {
    let mut cover = Vec::new();
    // Farmland: the tops and sides sample the field strip, the posts are flat vertex colour.
    if let Some(f) = &world.fields {
        cover.push(Part::upload(
            renderer,
            device,
            &f.surface,
            MaterialDesc::lambert(),
            DrawUniform {
                flags: FLAG_TEXTURED | FLAG_VERTEX_COLOR,
                model,
                ..DrawUniform::default()
            },
            Some(field_map),
        ));
        if !f.posts.is_empty() {
            cover.push(Part::upload(
                renderer,
                device,
                &f.posts,
                MaterialDesc::lambert(),
                DrawUniform {
                    flags: FLAG_VERTEX_COLOR,
                    model,
                    ..DrawUniform::default()
                },
                None,
            ));
        }
    }
    // The wood: crowns and their floor discs carry their own flat colours, no texture.
    if let Some(w) = &world.forest {
        cover.push(Part::upload(
            renderer,
            device,
            &w.surface,
            MaterialDesc::lambert(),
            DrawUniform {
                flags: FLAG_VERTEX_COLOR,
                model,
                ..DrawUniform::default()
            },
            None,
        ));
    }
    // Villages: walls, roofs, openings and chimneys, flat vertex colour like the wood.
    if let Some(h) = &world.houses {
        cover.push(Part::upload(
            renderer,
            device,
            &h.surface,
            MaterialDesc::lambert(),
            DrawUniform {
                flags: FLAG_VERTEX_COLOR,
                model,
                ..DrawUniform::default()
            },
            None,
        ));
    }
    // Castles: stone, openings, pole and banner, flat vertex colour like the villages.
    if let Some(c) = &world.capitals {
        cover.push(Part::upload(
            renderer,
            device,
            &c.surface,
            MaterialDesc::lambert(),
            DrawUniform {
                flags: FLAG_VERTEX_COLOR,
                model,
                ..DrawUniform::default()
            },
            None,
        ));
    }
    cover
}

#[cfg(test)]
#[allow(clippy::pedantic)]
mod tests {
    use super::*;

    #[test]
    fn the_selection_rings_wear_the_huds_colours() {
        let rgb = |c: egui::Color32| u32::from_be_bytes([0, c.r(), c.g(), c.b()]);
        assert_eq!(SELECT_COLOR, rgb(cl_ui::theme::TEAL));
        assert_eq!(REACH_COLOR, rgb(cl_ui::theme::TEXT));
        assert_ne!(SELECT_COLOR, TERRITORY_COLOR);
        assert_ne!(REACH_COLOR, TERRITORY_COLOR);
    }
}
