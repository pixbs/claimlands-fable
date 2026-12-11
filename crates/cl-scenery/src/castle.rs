//! The capital's seeded composition, a port of `reference/designs/capital-layout.js`.
//!
//! Everything here is in world pixels (WP) on the castle's own ground plane: `x` across, `z` from
//! the back of the tile to the front, where the entrance faces. The plan carries no colour, paint,
//! camera or animation, so a banner retint or a redraw can never change a composition. Ports keep
//! the reference's expressions and its order of draws from the generator: a family's rolls are a
//! fixed sequence, and reordering two of them changes every castle after it.

use cl_model::world::{TILE_PX, UV_INSET};
use cl_noise::Mulberry32;
use cl_noise::js;

/// Circumradius of the reference hex, in world pixels: the tile texture's inset radius.
pub const CASTLE_R: f64 = TILE_PX as f64 / 2.0 * UV_INSET;
/// How far every footprint stays inside the hex edge, in world pixels.
pub const CASTLE_INSET: f64 = 0.5;
/// Width of the gate opening in families B and C, in world pixels.
pub const GATE_GAP: f64 = 3.0;
/// Where every entrance path ends, in world pixels along `z`: just short of the front edge.
pub const PATH_END: f64 = 9.0;
/// Width of the entrance path, in world pixels.
pub const PATH_W: f64 = 2.0;
/// Candidate compositions tried per seed before the generator gives up.
pub const CASTLE_ATTEMPTS: u32 = 64;
/// Thickness of every curtain wall, in world pixels.
pub const WALL_WP: f64 = 1.0;
/// Side of the square gate and corner towers, in world pixels.
pub const TOWER_WP: f64 = 3.0;
/// Share of family-A keeps that grow a side wing.
pub const WING_CHANCE: f64 = 0.72;

/// Two edges closer than this are treated as touching, not overlapping; the reference's guard
/// against half-pixel sums that land a rounding error past each other.
const TOUCH: f64 = 1e-8;

/// One of the three composition families.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Family {
    /// A single keep, with an optional smaller wing attached.
    A,
    /// Two front gate towers, a taller rear keep, optional curtain walls.
    B,
    /// Four corner towers round a courtyard, a taller inner keep and a possibly shifted gate.
    C,
}

impl Family {
    /// The reference's family letter.
    pub fn letter(self) -> char {
        match self {
            Family::A => 'A',
            Family::B => 'B',
            Family::C => 'C',
        }
    }
}

/// Which families the generator may use: one fixed family, or a seeded choice among all three.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Selection {
    /// Always this family.
    Only(Family),
    /// The seed picks the family; this is what the game uses.
    Mixed,
}

/// What a building is for. Only the keep and family-B gate towers may carry the banner.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Role {
    /// The tallest building, with the door and the path.
    Keep,
    /// Family A's lower annex beside the keep.
    Wing,
    /// One of family B's two front towers.
    GateTower,
    /// One of family C's four corner towers.
    CornerTower,
}

/// An axis-aligned block on the castle plane: centre `(x, z)`, extent `w × d`, height `h`.
/// Paths are blocks too; their height is unused and zero.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Block {
    /// Centre across.
    pub x: f64,
    /// Centre front to back.
    pub z: f64,
    /// Extent along `x`.
    pub w: f64,
    /// Extent along `z`.
    pub d: f64,
    /// Height above the ground.
    pub h: f64,
}

/// A tower, keep or wing.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Building {
    /// Footprint and height.
    pub block: Block,
    /// What it is for.
    pub role: Role,
}

/// The gateway of families B and C: a wall span with an opening in its middle.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Gate {
    /// Centre of the opening, across.
    pub x: f64,
    /// Line of the front wall.
    pub z: f64,
    /// Length of the whole wall span, opening included.
    pub span: f64,
    /// Wall height.
    pub h: f64,
    /// Width of the opening, always [`GATE_GAP`].
    pub gap: f64,
}

/// Where the banner stands.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Flag {
    /// Pole centre, across.
    pub x: f64,
    /// Pole centre, front to back.
    pub z: f64,
    /// Foot of the pole: one world pixel above its building, level with the battlement tops.
    pub y: f64,
    /// Pole length.
    pub pole: f64,
    /// Which way the cloth flies along `x`: `-1` or `1`.
    pub direction: f64,
}

impl Flag {
    /// Top of the pole, which is also the top of the cloth and of the whole castle.
    pub fn top(&self) -> f64 {
        self.y + self.pole
    }
}

/// One complete castle composition.
#[derive(Debug, Clone, PartialEq)]
pub struct Plan {
    /// The family the seed picked or the caller fixed.
    pub family: Family,
    /// Towers, keep and wing, in the order the reference creates them.
    pub buildings: Vec<Building>,
    /// Curtain walls, in the order the reference creates them.
    pub walls: Vec<Block>,
    /// Clear ground from the keep door out through the gate to [`PATH_END`].
    pub path: Vec<Block>,
    /// The gateway, in families B and C.
    pub gate: Option<Gate>,
    /// Index of the keep in `buildings`.
    pub keep: usize,
    /// The banner.
    pub flag: Flag,
    /// Turn of the whole castle about its up axis, a multiple of 60 degrees in radians.
    pub angle: f64,
    /// Sixth of a turn behind `angle`, `0..6`.
    pub turn: u32,
    /// The candidate that passed, `0..CASTLE_ATTEMPTS`.
    pub attempt: u32,
}

impl Plan {
    /// The keep.
    pub fn keep(&self) -> &Building {
        &self.buildings[self.keep]
    }
}

/// A rule a candidate composition broke; [`validate`] lists each kind once.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Violation {
    /// A building or wall reaches past the inset hex.
    OutsideHex,
    /// A building or wall is thinner or lower than one world pixel.
    InvalidSize,
    /// Two buildings share floor area.
    BuildingOverlap,
    /// A wall runs through a building.
    WallThroughBuilding,
    /// Something stands on the entrance path.
    BlockedEntrance,
    /// Another building is as tall as the keep or taller.
    KeepHeight,
    /// The gate opening is not [`GATE_GAP`] wide.
    GateWidth,
}

/// `hash` of the reference: FNV-1a over the string's UTF-16 code units, 32-bit wrapping.
pub fn castle_hash(s: &str) -> u32 {
    let mut n: u32 = 2_166_136_261;
    for c in s.encode_utf16() {
        n = (n ^ u32::from(c)).wrapping_mul(16_777_619);
    }
    n
}

/// The reference's `rng(s)`: Mulberry32 seeded with [`castle_hash`]. Its state update is the
/// prototype generator's bit for bit; the hash's unsigned result enters as the same 32 bits.
fn rng(s: &str) -> Mulberry32 {
    Mulberry32::from_i32(castle_hash(s) as i32)
}

/// `a[Math.floor(random() * a.length)]`.
fn pick<T: Copy>(random: &mut Mulberry32, a: &[T]) -> T {
    a[(random.next_f64() * a.len() as f64).floor() as usize]
}

/// Whether a footprint stays `margin` inside the reference hex, whose corners lie on the `x` axis
/// and every sixth of a turn from it. The edge normals are tested at the footprint's four corners.
pub fn inside(b: &Block, margin: f64) -> bool {
    let apothem = CASTLE_R * 3f64.sqrt() / 2.0;
    for x in [b.x - b.w / 2.0, b.x + b.w / 2.0] {
        for z in [b.z - b.d / 2.0, b.z + b.d / 2.0] {
            for i in 0..6 {
                let a = std::f64::consts::PI / 6.0 + f64::from(i) * std::f64::consts::PI / 3.0;
                if x * js::cos(a) + z * js::sin(a) > apothem - margin + TOUCH {
                    return false;
                }
            }
        }
    }
    true
}

/// Whether two footprints share floor area; edges that only touch do not overlap.
pub fn overlap(a: &Block, b: &Block) -> bool {
    (a.x + a.w / 2.0).min(b.x + b.w / 2.0) - (a.x - a.w / 2.0).max(b.x - b.w / 2.0) > TOUCH
        && (a.z + a.d / 2.0).min(b.z + b.d / 2.0) - (a.z - a.d / 2.0).max(b.z - b.d / 2.0) > TOUCH
}

/// Every rule `plan` breaks, each kind once, in the order the reference first finds them. Empty
/// for a valid castle.
pub fn validate(plan: &Plan) -> Vec<Violation> {
    let mut errors = Vec::new();
    let mut note = |v: Violation| {
        if !errors.contains(&v) {
            errors.push(v);
        }
    };
    let solids: Vec<&Block> = plan
        .buildings
        .iter()
        .map(|b| &b.block)
        .chain(&plan.walls)
        .collect();
    for b in &solids {
        if !inside(b, CASTLE_INSET) {
            note(Violation::OutsideHex);
        }
        if b.w < 1.0 || b.d < 1.0 || b.h < 1.0 {
            note(Violation::InvalidSize);
        }
    }
    for (i, a) in plan.buildings.iter().enumerate() {
        for b in &plan.buildings[i + 1..] {
            if overlap(&a.block, &b.block) {
                note(Violation::BuildingOverlap);
            }
        }
    }
    for w in &plan.walls {
        for b in &plan.buildings {
            if overlap(w, &b.block) {
                note(Violation::WallThroughBuilding);
            }
        }
    }
    for c in &plan.path {
        for b in &solids {
            if overlap(c, b) {
                note(Violation::BlockedEntrance);
            }
        }
    }
    let keep_h = plan.keep().block.h;
    for (i, t) in plan.buildings.iter().enumerate() {
        if i != plan.keep && t.block.h >= keep_h {
            note(Violation::KeepHeight);
        }
    }
    if plan.gate.is_some_and(|g| g.gap != GATE_GAP) {
        note(Violation::GateWidth);
    }
    errors
}

/// A candidate under construction: the reference's `p` before its keep and flag are known.
struct Draft {
    buildings: Vec<Building>,
    walls: Vec<Block>,
    gate: Option<Gate>,
}

impl Draft {
    fn building(&mut self, x: f64, z: f64, w: f64, d: f64, h: f64, role: Role) -> usize {
        self.buildings.push(Building {
            block: Block { x, z, w, d, h },
            role,
        });
        self.buildings.len() - 1
    }

    /// A wall of zero length is no wall: a gateway as wide as its opening leaves none either side.
    fn wall(&mut self, x: f64, z: f64, w: f64, d: f64, h: f64) {
        if w > 0.0 && d > 0.0 {
            self.walls.push(Block { x, z, w, d, h });
        }
    }

    fn gateway(&mut self, x: f64, z: f64, span: f64, h: f64) {
        let gap = GATE_GAP;
        let side = (span - gap) / 2.0;
        self.gate = Some(Gate { x, z, span, h, gap });
        self.wall(x - (gap + side) / 2.0, z, side, WALL_WP, h);
        self.wall(x + (gap + side) / 2.0, z, side, WALL_WP, h);
    }
}

/// The reference's `generate(seedText, selection)`. `None` when no candidate passes
/// [`validate`] within [`CASTLE_ATTEMPTS`]; the reference throws there.
pub fn generate(seed: &str, selection: Selection) -> Option<Plan> {
    let family = match selection {
        Selection::Only(f) => f,
        Selection::Mixed => {
            let mut choose = rng(&format!("{seed}|family"));
            pick(&mut choose, &[Family::A, Family::B, Family::C])
        }
    };
    (0..CASTLE_ATTEMPTS).find_map(|attempt| {
        let mut random = rng(&format!("{seed}|{}|{attempt}", family.letter()));
        let plan = candidate(&mut random, family, attempt);
        validate(&plan).is_empty().then_some(plan)
    })
}

/// One candidate, drawing from `random` in the reference's exact order.
fn candidate(random: &mut Mulberry32, family: Family, attempt: u32) -> Plan {
    let turn: u32 = pick(random, &[0, 1, 2, 3, 4, 5]);
    let angle = f64::from(turn) * std::f64::consts::PI / 3.0;
    let mut p = Draft {
        buildings: Vec::new(),
        walls: Vec::new(),
        gate: None,
    };
    let keep = match family {
        Family::A => family_a(random, &mut p),
        Family::B => family_b(random, &mut p),
        Family::C => family_c(random, &mut p),
    };
    let path = entrance(&p.buildings[keep].block, p.gate.as_ref());

    // Family B may fly its banner from either gate tower; the wing never carries one.
    let candidates: Vec<usize> = (0..p.buildings.len())
        .filter(|&i| i == keep || (family == Family::B && p.buildings[i].role == Role::GateTower))
        .collect();
    let pole = p.buildings[pick(random, &candidates)].block;
    let flag = Flag {
        x: pole.x,
        z: pole.z,
        y: pole.h + 1.0,
        pole: pick(random, &[4.0, 5.0]),
        direction: pick(random, &[-1.0, 1.0]),
    };
    Plan {
        family,
        buildings: p.buildings,
        walls: p.walls,
        path,
        gate: p.gate,
        keep,
        flag,
        angle,
        turn,
        attempt,
    }
}

/// A single keep, 5 or 7 WP square-ish and 6–8 WP high, with an optional wing on one side.
fn family_a(random: &mut Mulberry32, p: &mut Draft) -> usize {
    let w = pick(random, &[5.0, 7.0]);
    let d = pick(random, &[5.0, 7.0]);
    let h = pick(random, &[6.0, 7.0, 8.0]);
    let x = pick(random, &[-1.0, 0.0, 1.0]);
    let z = pick(random, &[-2.0, -1.0, 0.0]);
    let keep = p.building(x, z, w, d, h, Role::Keep);
    if random.next_f64() < WING_CHANCE {
        let side = pick(random, &[-1.0, 1.0]);
        let ww = TOWER_WP;
        let dd = pick(random, &[3.0, 5.0]);
        let k = p.buildings[keep].block;
        // Flush with the keep's back wall, so the pair reads as one building.
        let wing = Block {
            x: k.x + side * (w + ww) / 2.0,
            z: k.z - (d - d.min(dd)) / 2.0,
            w: ww,
            d: dd.min(d),
            h: pick(random, &[3.0, 4.0]),
        };
        if inside(&wing, CASTLE_INSET) {
            p.buildings.push(Building {
                block: wing,
                role: Role::Wing,
            });
        }
    }
    keep
}

/// Two gate towers at the front, a keep at the back, and optional curtain walls between them.
fn family_b(random: &mut Mulberry32, p: &mut Draft) -> usize {
    let dx = pick(random, &[3.0, 4.0]);
    let front = pick(random, &[3.0, 4.0]);
    let h = pick(random, &[4.0, 5.0]);
    let wall_h = pick(random, &[2.0, 3.0]);
    p.building(-dx, front, TOWER_WP, TOWER_WP, h, Role::GateTower);
    let h_right = h + pick(random, &[0.0, 0.0, 1.0]);
    p.building(dx, front, TOWER_WP, TOWER_WP, h_right, Role::GateTower);
    let kx = pick(random, &[-1.0, 0.0, 1.0]);
    let kz = pick(random, &[-3.0, -4.0]);
    let kd = pick(random, &[3.0, 5.0]);
    let kh = h + pick(random, &[2.0, 3.0]);
    let keep = p.building(kx, kz, 5.0, kd, kh, Role::Keep);
    p.gateway(0.0, front, 2.0 * dx - TOWER_WP, wall_h);
    // 0: open sides; 1: one side wall; 2: both sides and a back wall behind the keep.
    let enclosure: u32 = pick(random, &[0, 1, 2, 2]);
    let k = p.buildings[keep].block;
    let back = k.z - k.d / 2.0 - WALL_WP;
    if enclosure != 0 {
        let side = if enclosure == 1 {
            pick(random, &[-1.0, 1.0])
        } else {
            0.0
        };
        let start = back + if enclosure == 2 { 0.5 } else { 0.0 };
        for s in [-1.0, 1.0] {
            if side == 0.0 || side == s {
                // From behind the keep to the gate tower's back face.
                let tower_back = front - TOWER_WP / 2.0;
                p.wall(
                    s * dx,
                    (start + tower_back) / 2.0,
                    WALL_WP,
                    tower_back - start,
                    wall_h,
                );
            }
        }
        if enclosure == 2 {
            p.wall(0.0, back, 2.0 * dx + WALL_WP, WALL_WP, wall_h);
        }
    }
    keep
}

/// Four corner towers, curtain walls round a courtyard, an inner keep and a front gate that may
/// sit off centre.
fn family_c(random: &mut Mulberry32, p: &mut Draft) -> usize {
    let dx = pick(random, &[4.0, 5.0]);
    let front = pick(random, &[4.0, 5.0]);
    let back = -pick(random, &[4.0, 5.0]);
    let base = pick(random, &[4.0, 5.0]);
    // The one corner tower standing a pixel taller than the rest.
    let watch: usize = pick(random, &[0, 1, 2, 3]);
    let mut i = 0;
    for z in [front, back] {
        for x in [-dx, dx] {
            let h = base + if i == watch { 1.0 } else { 0.0 };
            i += 1;
            p.building(x, z, TOWER_WP, TOWER_WP, h, Role::CornerTower);
        }
    }
    let kw = pick(random, &[3.0, 5.0]);
    let kx = if kw == 3.0 {
        pick(random, &[-1.0, 0.0, 1.0])
    } else {
        0.0
    };
    let kz = pick(random, &[-1.0, 0.0]);
    let kd = pick(random, &[3.0, 5.0]);
    let kh = base + pick(random, &[2.0, 3.0]);
    let keep = p.building(kx, kz, kw, kd, kh, Role::Keep);
    let wh = pick(random, &[2.0, 3.0]);
    for x in [-dx, dx] {
        p.wall(
            x,
            (back + front) / 2.0,
            WALL_WP,
            front - back - TOWER_WP,
            wh,
        );
    }
    p.wall(0.0, back, 2.0 * dx - TOWER_WP, WALL_WP, wh);
    let gx = pick(random, &[-1.0, 0.0, 0.0, 1.0]);
    p.gateway(gx, front, 2.0 * dx - TOWER_WP, wh);
    // A shifted opening re-cuts the front curtain so both halves stay anchored to their towers.
    if let Some(g) = p.gate
        && g.x != 0.0
    {
        p.walls.truncate(p.walls.len() - 2);
        let lo = -dx + TOWER_WP / 2.0;
        let hi = dx - TOWER_WP / 2.0;
        let lend = g.x - g.gap / 2.0;
        let rstart = g.x + g.gap / 2.0;
        p.wall((lo + lend) / 2.0, front, lend - lo, WALL_WP, wh);
        p.wall((rstart + hi) / 2.0, front, hi - rstart, WALL_WP, wh);
    }
    keep
}

/// The clear ground from the keep door to the front edge: straight out of the door, then, behind a
/// gate, across to the gate's line and out through it.
fn entrance(keep: &Block, gate: Option<&Gate>) -> Vec<Block> {
    let door_z = keep.z + keep.d / 2.0;
    let door_x = keep.x;
    let rect = |x: f64, z: f64, w: f64, d: f64| Block { x, z, w, d, h: 0.0 };
    let mut path = Vec::new();
    match gate {
        Some(g) => {
            let mid_z = (door_z + g.z - 0.5) / 2.0;
            path.push(rect(door_x, (door_z + mid_z) / 2.0, PATH_W, mid_z - door_z));
            if door_x != g.x {
                path.push(rect(
                    (door_x + g.x) / 2.0,
                    mid_z,
                    (door_x - g.x).abs() + PATH_W,
                    PATH_W,
                ));
            }
            path.push(rect(
                g.x,
                (mid_z + PATH_END) / 2.0,
                PATH_W,
                PATH_END - mid_z,
            ));
        }
        None => path.push(rect(
            door_x,
            (door_z + PATH_END) / 2.0,
            PATH_W,
            PATH_END - door_z,
        )),
    }
    path
}

#[cfg(test)]
#[allow(clippy::pedantic)]
mod tests {
    use super::*;

    #[test]
    fn hash_is_fnv1a_over_utf16_units() {
        // FNV-1a offset basis for the empty string; "a" is the published 32-bit test vector.
        assert_eq!(castle_hash(""), 2_166_136_261);
        assert_eq!(castle_hash("a"), 0xe40c_292c);
        // A surrogate pair hashes as two code units, not one scalar.
        let pair = "\u{1F3F0}";
        let mut n: u32 = 2_166_136_261;
        for c in [0xD83Cu32, 0xDFF0] {
            n = (n ^ c).wrapping_mul(16_777_619);
        }
        assert_eq!(castle_hash(pair), n);
    }

    #[test]
    fn touching_footprints_do_not_overlap() {
        let a = Block {
            x: 0.0,
            z: 0.0,
            w: 2.0,
            d: 2.0,
            h: 1.0,
        };
        let touching = Block { x: 2.0, ..a };
        let crossing = Block { x: 1.5, ..a };
        assert!(!overlap(&a, &touching));
        assert!(overlap(&a, &crossing));
    }

    #[test]
    fn inside_tests_the_inset_hex() {
        let apothem = CASTLE_R * 3f64.sqrt() / 2.0;
        let at = |z: f64, d: f64| Block {
            x: 0.0,
            z,
            w: 1.0,
            d,
            h: 1.0,
        };
        // The flat edge faces +z: a footprint may reach to the apothem less the inset, no further.
        let edge = apothem - CASTLE_INSET;
        assert!(inside(&at(edge - 0.5, 1.0), CASTLE_INSET));
        assert!(!inside(&at(edge - 0.5 + 0.01, 1.0), CASTLE_INSET));
        // Along x lies a corner, so the same reach is allowed further out.
        let corner = Block {
            x: edge + 0.5,
            z: 0.0,
            w: 1.0,
            d: 1.0,
            h: 1.0,
        };
        assert!(inside(&corner, CASTLE_INSET));
    }

    #[test]
    fn every_family_validates_and_repeats_for_a_thousand_seeds() {
        for selection in [
            Selection::Only(Family::A),
            Selection::Only(Family::B),
            Selection::Only(Family::C),
            Selection::Mixed,
        ] {
            for seed in 0..1000 {
                let s = seed.to_string();
                let plan = generate(&s, selection).unwrap_or_else(|| panic!("{selection:?}/{s}"));
                assert_eq!(validate(&plan), [], "{selection:?}/{s}");
                assert_eq!(Some(&plan), generate(&s, selection).as_ref(), "{s}");
                let towers = plan
                    .buildings
                    .iter()
                    .filter(|b| matches!(b.role, Role::GateTower | Role::CornerTower))
                    .count();
                let want = match plan.family {
                    Family::A => 0,
                    Family::B => 2,
                    Family::C => 4,
                };
                assert_eq!(towers, want, "{selection:?}/{s}");
                if let Selection::Only(f) = selection {
                    assert_eq!(plan.family, f);
                }
            }
        }
    }

    #[test]
    fn validate_reports_each_broken_rule_once() {
        let mut plan = generate("7", Selection::Only(Family::C)).unwrap();
        assert!(validate(&plan).is_empty());
        let k = plan.keep;
        plan.buildings[k].block.h = 1.0;
        plan.buildings[k].block.x = 20.0;
        plan.gate.as_mut().unwrap().gap = 2.0;
        let v = validate(&plan);
        assert_eq!(
            v,
            [
                Violation::OutsideHex,
                Violation::KeepHeight,
                Violation::GateWidth
            ]
        );
        let mut plan = generate("7", Selection::Only(Family::B)).unwrap();
        let tower = plan.buildings[0].block;
        plan.walls.push(Block { h: 2.0, ..tower });
        plan.buildings.push(Building {
            block: Block {
                w: 0.5,
                h: 1.0,
                ..tower
            },
            role: Role::Wing,
        });
        plan.path.push(tower);
        assert_eq!(
            validate(&plan),
            [
                Violation::InvalidSize,
                Violation::BuildingOverlap,
                Violation::WallThroughBuilding,
                Violation::BlockedEntrance
            ]
        );
    }
}
