//! The planet on the GPU: a [`World`]'s meshes and textures uploaded once, uploaded again in
//! part after an edit, and drawn every frame.
//!
//! The halo is its own pass member ([`crate::glow::Halo`]), and the backdrop behind all of it is
//! [`crate::space::Backdrop`], drawn in the pass before this one.

use cl_model::{Texture, hex_rgb};
use cl_pixelart::{
    DITHER_FLOOR, FOAM_FRAMES, make_cliff_texture, make_cloud_sky, make_field_texture,
    make_foam_texture, palette, sky_seed,
};
use cl_render::Topology;
use cl_render::{
    DrawUniform, FLAG_CLOUD_HOLE, FLAG_TEXTURED, FLAG_VERTEX_COLOR, GpuTexture, IDENTITY, Material,
    MaterialDesc, Mesh, Renderer,
};
use cl_scenery::{HOVER_COLOR, TERRITORY_COLOR, hole_at, hole_rest};

use cl_model::TileId;

use crate::world::{Rebuild, World};

/// Colour of the debug edge ribbons (`MeshBasicMaterial({color: 0x1b2c22})`).
pub const EDGE_COLOR: &str = "#1b2c22";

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
        data: &cl_model::MeshData,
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
/// opens on — so a reroll or a size change reuses them rather than building them again.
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
    /// The atmosphere shell.
    pub air: bool,
    /// The cloud decks.
    pub clouds: bool,
    /// The debug edge ribbons.
    pub edges: bool,
}

/// A world and the GPU resources it is drawn from.
pub struct Planet {
    /// The world on the CPU: state, meshes, atlas.
    pub world: World,
    /// Model matrix every part is drawn with, kept so that parts rebuilt after an edit start out
    /// where the planet is turned to.
    model: [f32; 16],
    ground: Part,
    walls: Part,
    foam: Part,
    edges: Part,
    air: Part,
    clouds: CloudStack,
    /// Field tops and sides, the fence posts, the crowns, then the villages — the prototype's
    /// cover order. Empty where the world grew no cover at all.
    cover: Vec<Part>,
    /// The territory outline, empty while nothing is claimed.
    border: Part,
    /// The hover ring and the tile it is drawn around, while one is hovered.
    ring: Option<(TileId, Part)>,
}

/// The ground fans, textured by `atlas` and tinted by their vertex colours.
fn ground_part(
    renderer: &mut Renderer,
    device: &wgpu::Device,
    atlas: &GpuTexture,
    world: &World,
) -> Part {
    Part::upload(
        renderer,
        device,
        &world.terrain.mesh,
        MaterialDesc::lambert(),
        textured(),
        Some(atlas),
    )
}

/// What the ground and the walls are drawn with: their map, times their vertex colours.
fn textured() -> DrawUniform {
    DrawUniform {
        flags: FLAG_TEXTURED | FLAG_VERTEX_COLOR,
        ..DrawUniform::default()
    }
}

/// Flat vertex colour and nothing else: the posts, the crowns and the villages.
fn vertex_colored() -> DrawUniform {
    DrawUniform {
        flags: FLAG_VERTEX_COLOR,
        ..DrawUniform::default()
    }
}

/// Every cover mesh of `world`, in the prototype's order.
fn cover_parts(
    renderer: &mut Renderer,
    device: &wgpu::Device,
    shared: &Shared,
    world: &World,
) -> Vec<Part> {
    let mut cover = Vec::new();
    // Farmland: the tops and sides sample the field strip, the posts are flat vertex colour.
    if let Some(f) = &world.fields {
        cover.push(Part::upload(
            renderer,
            device,
            &f.surface,
            MaterialDesc::lambert(),
            textured(),
            Some(&shared.field),
        ));
        if !f.posts.is_empty() {
            cover.push(Part::upload(
                renderer,
                device,
                &f.posts,
                MaterialDesc::lambert(),
                vertex_colored(),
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
            vertex_colored(),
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
            vertex_colored(),
            None,
        ));
    }
    cover
}

/// A `0xRRGGBB` colour as the shader wants it, raw like [`color`].
fn rgb(hex: u32) -> [f32; 4] {
    let [_, r, g, b] = hex.to_be_bytes();
    [
        f32::from(r) / 255.0,
        f32::from(g) / 255.0,
        f32::from(b) / 255.0,
        1.0,
    ]
}

/// The territory outline of `world`: unlit gold, pulled toward the camera so it never fights the
/// ground it lies on.
fn border_part(renderer: &mut Renderer, device: &wgpu::Device, world: &World) -> Part {
    Part::upload(
        renderer,
        device,
        &world.border(),
        MaterialDesc::border(),
        DrawUniform {
            color: rgb(TERRITORY_COLOR),
            ..DrawUniform::default()
        },
        None,
    )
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

/// `uv_transform` of the surf at frame `f`: the sheet stacks every frame, so `repeat.y` is one
/// frame's share of it and the offset walks up the stack.
fn foam_uv(frame: u32) -> [f32; 4] {
    let share = 1.0 / FOAM_FRAMES as f32;
    [1.0, share, 0.0, frame as f32 * share]
}

impl Planet {
    /// Uploads every layer of `world`.
    pub fn new(
        renderer: &mut Renderer,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        shared: &Shared,
        world: World,
    ) -> Self {
        let atlas_map = renderer.upload_texture(device, queue, &world.atlas.texture);
        let ground = ground_part(renderer, device, &atlas_map, &world);
        let walls = Part::upload(
            renderer,
            device,
            &world.terrain.walls,
            MaterialDesc::lambert(),
            textured(),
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
            &world.air.mesh,
            MaterialDesc::unlit(),
            DrawUniform {
                color: color(palette::AIR_COLOR),
                ..DrawUniform::default()
            },
            None,
        );

        // The sky: one shell on the GPU, one deck per map. `alphaTest` at the dither floor keeps
        // the pixel edges hard and the depth correct in a single pass, and the hole rides the
        // uniform, shut until something opens it.
        let cloud_mesh = renderer.upload_mesh(device, &world.clouds.shell.mesh);
        let decks = world
            .clouds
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
        let cover = cover_parts(renderer, device, shared, &world);
        let border = border_part(renderer, device, &world);

        Self {
            world,
            model: IDENTITY,
            ground,
            walls,
            foam,
            edges,
            air,
            clouds,
            cover,
            border,
            ring: None,
        }
    }

    /// Uploads again what an edit of [`Planet::world`] changed. The new parts take the planet's
    /// current orientation, so nothing jumps for a frame.
    pub fn apply(
        &mut self,
        renderer: &mut Renderer,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        shared: &Shared,
        rebuild: Rebuild,
    ) {
        let world = &self.world;
        if rebuild.terrain {
            // The surface is rebuilt whole: every wall, surf band and ribbon may have moved.
            self.walls.mesh = renderer.upload_mesh(device, &world.terrain.walls);
            self.foam.mesh = renderer.upload_mesh(device, &world.terrain.foam);
            self.edges.mesh = renderer.upload_mesh(device, &world.terrain.edges);
        }
        if rebuild.atlas {
            // A new map means a new bind group, so the ground takes a new material with it.
            let atlas_map = renderer.upload_texture(device, queue, &world.atlas.texture);
            self.ground = ground_part(renderer, device, &atlas_map, world);
        } else if rebuild.tint || rebuild.terrain {
            self.ground.mesh = renderer.upload_mesh(device, &world.terrain.mesh);
        }
        if rebuild.cover {
            self.cover = cover_parts(renderer, device, shared, world);
        }
        // Every edit reruns `rebuildBorder`: a claim moves the outline's edges, and a cover or a
        // level moves the height it rides at. The ring rides at that height too.
        self.border = border_part(renderer, device, world);
        let hovered = self.ring.take().map(|(t, _)| t);
        self.set_hover(renderer, device, hovered);
        self.set_model(queue, self.model);
    }

    /// Draws the hover ring around `tile`, or hides it (`setRing`). Rebuilds only when the tile
    /// changes, so the redraw can call it every frame.
    pub fn set_hover(
        &mut self,
        renderer: &mut Renderer,
        device: &wgpu::Device,
        tile: Option<TileId>,
    ) {
        if self.ring.as_ref().map(|(t, _)| *t) == tile {
            return;
        }
        self.ring = tile.and_then(|t| {
            let mesh = self.world.ring(t)?;
            let uniform = DrawUniform {
                color: rgb(HOVER_COLOR),
                model: self.model,
                ..DrawUniform::default()
            };
            let part = Part::upload(
                renderer,
                device,
                &mesh,
                MaterialDesc {
                    topology: Topology::LineStrip,
                    ..MaterialDesc::unlit_double_sided()
                },
                uniform,
                None,
            );
            Some((t, part))
        });
    }

    /// Shows frame `frame` of the surf sheet. [`crate::clocks::Surf`] says which and when. A
    /// no-op when the frame is already showing, so the redraw can call it every frame — which is
    /// what keeps a world shown again after a size change on the same frame as the clock.
    pub fn set_surf_frame(&mut self, queue: &wgpu::Queue, frame: u32) {
        let uv = foam_uv(frame);
        if self.foam.uniform.uv_transform == uv {
            return;
        }
        self.foam.uniform.uv_transform = uv;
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

    /// Points every layer at the planet's current orientation.
    pub fn set_model(&mut self, queue: &wgpu::Queue, model: [f32; 16]) {
        self.model = model;
        let fixed = [
            &mut self.ground,
            &mut self.walls,
            &mut self.foam,
            &mut self.edges,
            &mut self.air,
            &mut self.border,
        ];
        let ring = self.ring.as_mut().map(|(_, p)| p);
        for part in fixed.into_iter().chain(self.cover.iter_mut()).chain(ring) {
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

    /// Draws the planet: opaque solids first, then the surf, then the cloud decks low to high, as
    /// the prototype's `renderOrder` asks. The decks are the outermost shells and each writes
    /// depth, so what separates them is the depth buffer; the order only settles ties between
    /// decks.
    ///
    /// `layers` hides what the debug panel switched off, as the prototype's `visible = false` does.
    pub fn draw(&self, renderer: &Renderer, pass: &mut wgpu::RenderPass<'_>, layers: Layers) {
        let edges = layers.edges.then_some(&self.edges);
        let air = layers.air.then_some(&self.air);
        for part in [&self.ground, &self.walls]
            .into_iter()
            .chain(edges)
            .chain(self.cover.iter())
            .chain(air)
            .chain([&self.foam])
        {
            renderer.draw(pass, &part.material, &part.mesh);
        }
        // The outline and the ring after the solids, as their `renderOrder` of 1 and 2 asks.
        let ring = self.ring.as_ref().map(|(_, p)| p);
        for part in [&self.border].into_iter().chain(ring) {
            renderer.draw(pass, &part.material, &part.mesh);
        }
        if layers.clouds {
            for deck in &self.clouds.decks {
                renderer.draw(pass, &deck.material, &self.clouds.mesh);
            }
        }
    }
}
