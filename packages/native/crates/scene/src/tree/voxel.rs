//! The grove as a grid of cubes: the lead agent's tree on its island, one
//! island per subagent around it, bridges between them.
//!
//! Generators follow the two mockups: a wide banyan ([`Shape::Banyan`], fluted
//! trunk, radial roots, two rings of limbs, lobed canopy) and stacked pads
//! ([`Shape::Layered`]). Water lives in [`super::water`]; its flow is a phase
//! here, never a rebuild.
//!
//! The grid is rebuilt only when the tree changes. Per frame we only
//! re-project the cubes, so `facets` is a flat loop over reused buffers.

// The cube helpers take a place, a colour and a time each; a struct per call would say no more.
#![allow(clippy::too_many_arguments)]

use std::f32::consts::TAU;

use super::shape::{Leaf, Limb, Tree, island_home, island_radius, island_scale};
use super::water;
use super::{Growth, Role, Shape};
use crate::anim::sprout;
use crate::camera::Camera;
use crate::math::{Rng, V2, V3, v2, v3};

/// Side of a cube in world units.
pub(super) const SIDE: f32 = 0.145;
const S: f32 = SIDE;
const NX: i32 = 112;
const NY: i32 = 64;
const NZ: i32 = 112;
const OY: i32 = 16;
const GRID: usize = (NX * NY * NZ) as usize;
const NO_LEAF: u32 = u32::MAX;
/// The camera at rest looks at a corner of the grid, a little from above.
const YAW: f32 = 0.62;
const PITCH: f32 = 0.2;
/// Camera yaw and pitch of the resting view: the waterfall in front and the first islands all clear.
pub const RESTING: (f32, f32) = (std::f32::consts::PI + 0.04 - YAW, 0.24);
pub(super) const SCALE: f32 = 0.9;
pub(super) const GROUND: u16 = u16::MAX;
/// Subagents shown at most. Past this, live and waiting ones win, then newest.
const MAX_ISLANDS: usize = 12;

/// How a face is coloured: a role, one of its three tones, and which way the
/// face points (0 up, 1 along x, 2 along z). `glow` pulses live tool calls.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Tone {
    pub role: Role,
    pub pick: u8,
    pub face: u8,
    pub glow: f32,
}

/// One visible cube face, ready to paint. Corners in order around the face, in pixels.
#[derive(Clone, Copy, Debug)]
pub struct Facet {
    pub corners: [V2; 4],
    pub tone: Tone,
    /// Agent index, or u16::MAX for the main island's ground.
    pub limb: u16,
    /// Index into tree.leaves for tool calls.
    pub leaf: Option<u32>,
    /// Part of an island. Bridges and moving cubes are not, so names stand still beside them.
    pub island: bool,
}

/// Faces for one moment, back to front.
pub struct VoxelFrame<'a> {
    pub facets: &'a [Facet],
    /// Cubes are growing or landing, which wants every display frame.
    pub moving: bool,
    /// Water, lamps or a fresh call change slowly, which a few pictures a second show well.
    pub alive: bool,
}

/// Front-most face under the pointer. Facets are back to front, so scan reversed.
fn front(facets: &[Facet], at: V2) -> Option<&Facet> {
    facets.iter().rev().find(|facet| inside(facet.corners, at))
}

fn inside(corners: [V2; 4], at: V2) -> bool {
    let (mut pos, mut neg) = (false, false);
    for ix in 0..4 {
        let a = corners[ix];
        let b = corners[(ix + 1) % 4];
        let cross = (b.x - a.x) * (at.y - a.y) - (b.y - a.y) * (at.x - a.x);
        pos |= cross > 0.0001;
        neg |= cross < -0.0001;
    }
    !pos || !neg
}

#[derive(Clone, Copy)]
struct Cube {
    x: u8,
    y: u8,
    z: u8,
    limb: u16,
    leaf: u32,
    role: Role,
    pick: u8,
    born: f32,
    prio: u8,
    ready: bool,
    /// 1..3 when a flower cube sits on this grass cube.
    flower: u8,
    bridge: bool,
}

/// A moving blue cube: where it is on screen, how big, and its painter key.
#[derive(Clone, Copy)]
struct DynCube {
    key: (i32, i32, i32),
    centre: V2,
    half: f32,
    pick: u8,
    limb: u16,
}

const fn cell(x: i32, y: i32, z: i32) -> usize {
    (x + NX * (y + NY * z)) as usize
}

const fn inb(x: i32, y: i32, z: i32) -> bool {
    x > 0 && y > 0 && z > 0 && x < NX - 1 && y < NY - 1 && z < NZ - 1
}

/// The mockups' hash: a value in [0, 1), so ported generators keep their shapes.
pub(super) fn h3(x: i32, y: i32, z: i32) -> f32 {
    let mut h =
        (x as u32).wrapping_mul(374761393) ^ (y as u32).wrapping_mul(668265263) ^ (z as u32).wrapping_mul(1274126177);
    h ^= h >> 13;
    h = h.wrapping_mul(1274126177);
    ((h ^ (h >> 16)) as f32) / 4294967296.0
}

pub(super) fn clean(v: f32, fallback: f32) -> f32 {
    if v.is_finite() { v } else { fallback }
}

fn limb_id(ix: usize) -> u16 {
    u16::try_from(ix).unwrap_or(GROUND)
}

fn as_u8(v: i32) -> u8 {
    u8::try_from(v).unwrap_or(u8::MAX)
}

/// Id, parent, birth, end and state of an agent.
type LimbKey = (String, Option<usize>, f32, Option<f32>, Growth);

/// What the grid was built from, so an unchanged tree costs nothing.
#[derive(Default)]
struct Stage {
    limbs: Vec<LimbKey>,
    leaves: Vec<Leaf>,
    shape: Option<Shape>,
    /// Shown islands, by agent index. The lead is always shown.
    shown: Vec<bool>,
    hidden: usize,
    /// Bridge ends per agent, in cells, for the travelling packets.
    bridges: Vec<Option<[(f32, f32, f32); 2]>>,
    /// Highest canopy cell per agent, so marks and orbiters sit above it.
    tops: Vec<i32>,
    /// Lowest canopy cell per agent, for leaf tones.
    lo: Vec<i32>,
    /// Canopy puffs per agent: (limb, centre x/y/z in grid cells, rx, ry).
    blobs: Vec<(usize, f32, f32, f32, f32, f32)>,
}

/// A voxel build of one tree. Sync it when the tree changes, then ask for facets per frame.
pub struct Voxels {
    cubes: Vec<Cube>,
    all: Vec<Cube>,
    index: Vec<i32>,
    occ: Vec<u8>,
    facets_buf: Vec<Facet>,
    sizes: Vec<f32>,
    built: Stage,
    order: (i8, i8, i8),
    rebuild_at: Option<f32>,
    ripple_span: f32,
    /// Worked out with the grid, because the view asks for it on every frame.
    extent: (f32, f32, f32),
}

impl Default for Voxels {
    fn default() -> Self {
        Self {
            cubes: Vec::new(),
            all: Vec::new(),
            index: Vec::new(),
            occ: Vec::new(),
            facets_buf: Vec::new(),
            sizes: Vec::new(),
            built: Stage::default(),
            order: (0, 0, 0),
            rebuild_at: None,
            ripple_span: 0.0,
            extent: extent_of(&[]),
        }
    }
}

impl Voxels {
    /// Rebuilds the grid when the tree or shape changed. Cheap when nothing changed.
    pub fn sync(&mut self, tree: &Tree, shape: Shape) {
        if !self.matches(tree, shape) {
            self.build(tree, shape);
        }
    }

    /// Restarts the build-up animation (cubes pop in from the ground up).
    pub fn rebuild(&mut self, now: f32) {
        self.rebuild_at = Some(clean(now, 0.0));
    }

    /// Subagents left out by the twelve-island cap.
    pub fn hidden_count(&self) -> usize {
        self.built.hidden
    }

    /// Whether this agent island is drawn.
    pub fn shown(&self, ix: usize) -> bool {
        self.built.shown.get(ix).copied().unwrap_or(false)
    }

    fn matches(&self, tree: &Tree, shape: Shape) -> bool {
        self.built.shape == Some(shape)
            && self.built.limbs.len() == tree.limbs.len()
            && self.built.limbs.iter().zip(&tree.limbs).all(|(known, limb)| {
                known.0 == limb.id
                    && known.1 == limb.parent
                    && known.2 == limb.born
                    && known.3 == limb.ended
                    && known.4 == limb.state
            })
            && self.built.leaves.len() == tree.leaves.len()
            && self
                .built
                .leaves
                .iter()
                .zip(&tree.leaves)
                .all(|(a, b)| a.key == b.key && a.limb == b.limb && a.role == b.role && a.born == b.born)
    }

    fn build(&mut self, tree: &Tree, shape: Shape) {
        self.order = (0, 0, 0);
        self.all.clear();
        self.cubes.clear();
        self.ripple_span = 0.0;
        if self.index.len() != GRID {
            self.index = vec![-1; GRID];
        } else {
            self.index.fill(-1);
        }
        let mut built = Stage {
            limbs: tree.limbs.iter().map(|l| (l.id.clone(), l.parent, l.born, l.ended, l.state)).collect(),
            leaves: tree.leaves.clone(),
            shape: Some(shape),
            shown: vec![false; tree.limbs.len()],
            hidden: 0,
            bridges: vec![None; tree.limbs.len()],
            tops: vec![0; tree.limbs.len()],
            lo: vec![i32::MAX; tree.limbs.len()],
            blobs: Vec::new(),
        };
        if tree.limbs.is_empty() {
            self.extent = extent_of(&[]);
            self.built = built;
            return;
        }
        if self.rebuild_at.is_none() {
            self.rebuild_at = Some(clean(tree.opened, 0.0));
        }
        pick_shown(tree, &mut built);
        let mut surfaces: Vec<Vec<(i32, i32, i32)>> = vec![Vec::new(); tree.limbs.len()];
        for ix in 0..tree.limbs.len() {
            if built.shown[ix] {
                self.agent(tree, ix, shape, &mut built, &mut surfaces);
            }
        }
        self.drop_floating(&built);
        self.assign_leaf_tones(&built);
        self.calls(tree, &built, &surfaces);
        self.flowers();
        self.finish();
        self.built = built;
    }
}

/// Chooses which subagent islands are drawn when there are more than twelve:
/// waiting and working first, then the newest. An island whose parent island
/// is not drawn stays hidden too, so no bridge hangs in the air.
fn pick_shown(tree: &Tree, built: &mut Stage) {
    if tree.limbs.is_empty() {
        return;
    }
    built.shown[0] = true;
    let rank = |ix: usize| match tree.limbs[ix].state {
        Growth::Waiting | Growth::Growing => 0,
        _ => 1,
    };
    let mut order: Vec<usize> = (1..tree.limbs.len()).collect();
    order.sort_by(|a, b| {
        rank(*a).cmp(&rank(*b)).then_with(|| tree.limbs[*b].born.total_cmp(&tree.limbs[*a].born)).then_with(|| b.cmp(a))
    });
    let mut shown_sub = 0usize;
    for pass in 0..2 {
        for &ix in &order {
            if built.shown[ix] || shown_sub >= MAX_ISLANDS {
                continue;
            }
            let parent = tree.limbs[ix].parent.unwrap_or(0);
            if parent == 0 || built.shown.get(parent).copied().unwrap_or(false) {
                built.shown[ix] = true;
                shown_sub += 1;
            } else if pass == 1 {
                continue;
            }
        }
    }
    built.hidden = tree.limbs.len() - 1 - shown_sub;
}

impl Voxels {
    fn set_cube(&mut self, cube: Cube) {
        let (x, y, z) = (cube.x as i32, cube.y as i32, cube.z as i32);
        if !inb(x, y, z) {
            return;
        }
        let k = cell(x, y, z);
        let slot = self.index[k];
        if slot >= 0 {
            let old = &self.all[slot as usize];
            if old.prio > cube.prio || (old.prio == cube.prio && old.born <= cube.born) {
                return;
            }
            self.all[slot as usize] = cube;
            return;
        }
        self.index[k] = self.all.len() as i32;
        self.all.push(cube);
    }

    fn cube_at(&self, x: i32, y: i32, z: i32) -> Option<&Cube> {
        if !inb(x, y, z) {
            return None;
        }
        let slot = self.index[cell(x, y, z)];
        (slot >= 0).then(|| &self.all[slot as usize])
    }

    fn cell_free(&self, x: i32, y: i32, z: i32) -> bool {
        if x < 0 || y < 0 || z < 0 || x >= NX || y >= NY || z >= NZ {
            return true;
        }
        self.index[cell(x, y, z)] < 0
    }

    fn finish(&mut self) {
        self.cubes.clear();
        self.ripple_span = 0.0;
        for cube in &self.all {
            if cube.prio >= 2 || self.exposed(*cube) {
                let span = cube.y as f32 * 0.8 + (cube.x as i32 - NX / 2).abs() as f32 * 0.1;
                if span > self.ripple_span {
                    self.ripple_span = span;
                }
                self.cubes.push(*cube);
            }
        }
        self.extent = extent_of(&self.cubes);
    }

    fn exposed(&self, cube: Cube) -> bool {
        let (x, y, z) = (cube.x as i32, cube.y as i32, cube.z as i32);
        [[1, 0, 0], [-1, 0, 0], [0, 1, 0], [0, -1, 0], [0, 0, 1], [0, 0, -1]]
            .iter()
            .any(|[dx, dy, dz]| self.cell_free(x + dx, y + dy, z + dz))
    }
    /// One agent: its island, its tree, its state marks, and the bridge home.
    fn agent(
        &mut self,
        tree: &Tree,
        ix: usize,
        shape: Shape,
        built: &mut Stage,
        surfaces: &mut [Vec<(i32, i32, i32)>],
    ) {
        let limb = &tree.limbs[ix];
        let (hx, hz) = island_home(&tree.limbs, ix);
        let scale = island_scale(limb);
        let radius = island_radius(limb);
        self.island(ix, hx, hz, radius, limb);
        if ix == 0 {
            self.main_details(ix, hx, hz, limb);
        }
        let bare = limb.state == Growth::Failed;
        match shape {
            Shape::Banyan => self.banyan_tree(ix, hx, hz, scale, limb, bare, surfaces, built),
            Shape::Layered => self.layered_tree(ix, hx, hz, scale, limb, bare, surfaces, built),
        }
        if ix > 0 {
            let a = hz.atan2(hx);
            self.rock(
                ix,
                hx,
                hz,
                ((a + 1.05).cos() * 3.2).round() as i32,
                ((a + 1.05).sin() * 3.2).round() as i32,
                1,
                limb.born,
            );
            self.worker(ix, hx, hz, limb);
            self.mark(ix, hx, hz, limb, built);
            let parent = limb.parent.unwrap_or(0);
            if parent == 0 || built.shown.get(parent).copied().unwrap_or(false) {
                self.bridge(tree, ix, parent, built);
            }
        }
    }

    /// Pond, sand rim, stream and waterfall on the main island, from `water`.
    fn main_details(&mut self, ix: usize, hx: f32, hz: f32, limb: &Limb) {
        let w = water::main_cells(|x, z| self.cube_at(NX / 2 + x, OY - 1, NZ / 2 + z).is_some());
        for (x, y, z) in &w.water {
            let cell_ref = (NX / 2 + *x, OY + *y, NZ / 2 + *z);
            let pick = (h3(*x, 5, *z) * 3.0) as u8;
            if let Some(slot) = self.slot_at(cell_ref) {
                self.all[slot].role = Role::Water;
                self.all[slot].pick = pick;
            } else {
                self.put(ix, hx, hz, *x, *y, *z, Role::Water, pick, limb.born - 1.0, 2, true, NO_LEAF, 0);
            }
        }
        for (x, y, z) in &w.sand {
            if let Some(slot) = self.slot_at((NX / 2 + *x, OY + *y, NZ / 2 + *z))
                && self.all[slot].role == Role::Grass
            {
                self.all[slot].role = Role::Sand;
                self.all[slot].pick = if h3(*x, 9, *z) < 0.5 { 0 } else { 1 };
            }
        }
        self.rock(ix, hx, hz, 10, -9, 2, limb.born);
        self.rock(ix, hx, hz, -10, 5, 1, limb.born);
        self.rock(ix, hx, hz, -4, -11, 1, limb.born);
    }

    fn slot_at(&self, (x, y, z): (i32, i32, i32)) -> Option<usize> {
        if !inb(x, y, z) {
            return None;
        }
        let slot = self.index[cell(x, y, z)];
        (slot >= 0).then_some(slot as usize)
    }

    /// A small pile of stone cubes.
    fn rock(&mut self, ix: usize, hx: f32, hz: f32, x: i32, z: i32, height: i32, born: f32) {
        for dx in 0..2 {
            for dz in 0..2 {
                for y in 0..height {
                    if y == 0 || h3(x * 3 + dx, y * 7, z * 3 + dz) > 0.3 {
                        let pick = if h3(x + dx, y * 3 + 1, z + dz) < 0.4 {
                            0
                        } else if h3(x + dx, y * 3 + 1, z + dz) < 0.8 {
                            1
                        } else {
                            2
                        };
                        self.put(ix, hx, hz, x + dx, y, z + dz, Role::Stone, pick, born - 0.5, 1, true, NO_LEAF, 0);
                    }
                }
            }
        }
        let cap_x = x + if h3(x, 91, z) > 0.5 { 1 } else { 0 };
        let cap_z = z + if h3(x, 92, z) > 0.5 { 1 } else { 0 };
        self.put(ix, hx, hz, cap_x, height, cap_z, Role::Stone, 0, born - 0.5, 1, true, NO_LEAF, 0);
    }

    /// The little figure standing on a subagent island, wearing its state colour.
    fn worker(&mut self, ix: usize, hx: f32, hz: f32, limb: &Limb) {
        let a = hz.atan2(hx);
        let fx = (hx + (a + 2.35).cos() * 3.7).round() as i32 - hx.round() as i32;
        let fz = (hz + (a + 2.35).sin() * 3.7).round() as i32 - hz.round() as i32;
        let on = |vox: &Voxels, x: i32, z: i32| {
            vox.cube_at(NX / 2 + hx.round() as i32 + x, OY - 1, NZ / 2 + hz.round() as i32 + z).is_some()
        };
        let cap = match limb.state {
            Growth::Waiting => Role::Attention,
            Growth::Failed => Role::Error,
            Growth::Done | Growth::Resting => Role::Sap,
            Growth::Growing => Role::Signal,
        };
        let born = limb.born + 0.5;
        for dx in 0..2 {
            for dz in 0..2 {
                if !on(self, fx + dx, fz + dz) {
                    continue;
                }
                self.put(ix, hx, hz, fx + dx, 0, fz + dz, Role::Worker, 2, born, 2, false, NO_LEAF, 0);
                self.put(ix, hx, hz, fx + dx, 1, fz + dz, Role::Worker, 1, born, 2, false, NO_LEAF, 0);
                self.put(ix, hx, hz, fx + dx, 2, fz + dz, Role::Worker, 0, born, 2, false, NO_LEAF, 0);
                self.put(ix, hx, hz, fx + dx, 3, fz + dz, cap, 0, born, 2, false, NO_LEAF, 0);
            }
        }
        for dz in 0..2 {
            for dx in [-1, 2] {
                if on(self, fx + dx, fz + dz) {
                    self.put(ix, hx, hz, fx + dx, 1, fz + dz, Role::Worker, 1, born, 2, false, NO_LEAF, 0);
                }
            }
        }
    }

    /// Grass top with a soil underside that tapers from the middle out.
    fn island(&mut self, ix: usize, hx: f32, hz: f32, radius: f32, limb: &Limb) {
        let seed = ix as i32 * 7 + 1;
        let dry = limb.state == Growth::Failed;
        let span = (radius + 2.0).ceil() as i32;
        for x in -span..=span {
            for z in -span..=span {
                let d = (x as f32).hypot(z as f32) + h3(x + seed, seed * 3, z - seed) * 1.5;
                if d > radius {
                    continue;
                }
                let n1 = h3((x + seed) >> 1, seed, (z - seed) >> 1);
                let gpick = if n1 < 0.3 {
                    0
                } else if n1 < 0.74 {
                    1
                } else {
                    2
                };
                self.put(
                    ix,
                    hx,
                    hz,
                    x,
                    -1,
                    z,
                    if dry { Role::Dry } else { Role::Grass },
                    gpick,
                    limb.born - 1.0,
                    1,
                    true,
                    NO_LEAF,
                    0,
                );
                let deep = (1.0
                    + h3((x + seed) >> 1, seed + 5, (z + seed) >> 1) * 1.6
                    + (1.0 - d / radius).max(0.0).powf(1.25) * 10.0 * (radius / 16.0))
                    .round() as i32;
                for row in 2..2 + deep {
                    let stone = row as f32 > 1.6 + deep as f32 * 0.6;
                    let n = h3(x + seed, row, z - seed);
                    let pick = if n < 0.42 {
                        0
                    } else if n < 0.78 {
                        1
                    } else {
                        2
                    };
                    let role = if stone { Role::Stone } else { Role::Soil };
                    self.put(ix, hx, hz, x, -row, z, role, pick, limb.born - 1.0, 1, true, NO_LEAF, 0);
                }
            }
        }
    }

    /// Places one cube in cell coordinates relative to an island home.
    fn put(
        &mut self,
        ix: usize,
        hx: f32,
        hz: f32,
        x: i32,
        y: i32,
        z: i32,
        role: Role,
        pick: u8,
        born: f32,
        prio: u8,
        ready: bool,
        leaf: u32,
        flower: u8,
    ) {
        self.set_cube(Cube {
            x: as_u8(NX / 2 + hx.round() as i32 + x),
            y: as_u8(OY + y),
            z: as_u8(NZ / 2 + hz.round() as i32 + z),
            limb: limb_id(ix),
            leaf,
            role,
            pick,
            born,
            prio,
            ready,
            flower,
            bridge: false,
        });
    }

    /// A line of wood cubes between two cell points. Diagonal steps are filled
    /// at the corners, so the line always joins through faces.
    fn tube(
        &mut self,
        ix: usize,
        hx: f32,
        hz: f32,
        a: (f32, f32, f32),
        b: (f32, f32, f32),
        ra: f32,
        rb: f32,
        born: f32,
    ) {
        let len = ((b.0 - a.0).powi(2) + (b.1 - a.1).powi(2) + (b.2 - a.2).powi(2)).sqrt();
        let steps = (len * 2.0).ceil().max(1.0) as i32;
        let mut last: Option<(i32, i32)> = None;
        for step in 0..=steps {
            let t = step as f32 / steps as f32;
            let (x, y, z) = (a.0 + (b.0 - a.0) * t, a.1 + (b.1 - a.1) * t, a.2 + (b.2 - a.2) * t);
            let (cx, cy, cz) = (x.round() as i32, y.round() as i32, z.round() as i32);
            let pick_at = |lx: i32, ly: i32, lz: i32| {
                let n = h3(
                    (NX / 2 + hx.round() as i32 + lx) * 3 + 7,
                    (OY + ly) * 5,
                    (NZ / 2 + hz.round() as i32 + lz) * 3 - 4,
                );
                if n < 0.28 {
                    0
                } else if n < 0.72 {
                    1
                } else {
                    2
                }
            };
            if let Some((lx, lz)) = last {
                self.put(ix, hx, hz, lx, cy, lz, Role::Wood, pick_at(lx, cy, lz), born, 1, false, NO_LEAF, 0);
                self.put(ix, hx, hz, cx, cy, lz, Role::Wood, pick_at(cx, cy, lz), born, 1, false, NO_LEAF, 0);
            }
            last = Some((cx, cz));
            let r = ra + (rb - ra) * t;
            let q = r.ceil() as i32;
            for dx in -q..=q {
                for dy in -q..=q {
                    for dz in -q..=q {
                        if (dx * dx + dy * dy + dz * dz) as f32 <= r * r + 0.25 {
                            self.put(
                                ix,
                                hx,
                                hz,
                                cx + dx,
                                cy + dy,
                                cz + dz,
                                Role::Wood,
                                pick_at(cx + dx, cy + dy, cz + dz),
                                born,
                                1,
                                false,
                                NO_LEAF,
                                0,
                            );
                        }
                    }
                }
            }
        }
    }

    /// The banyan: fluted trunk, radial roots, two rings of limbs, aerial roots, lobed canopy.
    #[allow(clippy::too_many_arguments)]
    fn banyan_tree(
        &mut self,
        ix: usize,
        hx: f32,
        hz: f32,
        s: f32,
        limb: &Limb,
        bare: bool,
        surfaces: &mut [Vec<(i32, i32, i32)>],
        built: &mut Stage,
    ) {
        let seed = ix as i32 + 1;
        let nn = |a: i32, b: i32| h3(a + seed * 13, b - seed * 7, seed * 3 + ix as i32);
        let height = (18.0 * s + 1.0).round() as i32;
        let ax = |y: i32| (0.9 * s * (y as f32 * 0.24 + seed as f32).sin()).round() as i32;
        let az = |y: i32| (0.7 * s * (y as f32 * 0.2 + seed as f32 * 1.7).cos()).round() as i32;
        let born = limb.born - 0.5;
        for y in 0..=height {
            let t = y as f32 / height.max(1) as f32;
            let r = s * (1.45 + 1.65 * (1.0 - t).powf(0.85) + 0.16 * (t * 10.0 + seed as f32).sin());
            let (cx, cz) = (ax(y), az(y));
            let q = (r + 0.6).ceil() as i32;
            for dx in -q..=q {
                for dz in -q..=q {
                    let dd = (dx as f32).hypot(dz as f32);
                    let rr = r
                        * (1.0 + 0.17 * (dz as f32).atan2(dx as f32).mul_add(5.0, y as f32 * 0.32 + seed as f32).cos());
                    if dd <= rr + 0.12 {
                        let n = h3(
                            (NX / 2 + hx.round() as i32 + cx + dx) * 3 + 7,
                            (OY + y) * 5,
                            (NZ / 2 + hz.round() as i32 + cz + dz) * 3 - 4,
                        );
                        let pick = if n < 0.28 {
                            0
                        } else if n < 0.72 {
                            1
                        } else {
                            2
                        };
                        self.put(ix, hx, hz, cx + dx, y, cz + dz, Role::Wood, pick, born, 1, false, NO_LEAF, 0);
                    }
                }
            }
        }
        if s >= 0.8 {
            self.tube(
                ix,
                hx,
                hz,
                (ax(height) as f32, height as f32, az(height) as f32),
                (ax(height) as f32, (height + (3.0 * s).round() as i32 + 1) as f32, az(height) as f32),
                (1.5 * s).max(0.6),
                (0.9 * s).max(0.5),
                born,
            );
        }
        built.tops[ix] = built.tops[ix].max(OY + height);
        let n_roots = if s >= 0.8 { 6 } else { 5 };
        for i in 0..n_roots {
            let a = i as f32 / n_roots as f32 * TAU + 0.42 + seed as f32 * 0.3 + (nn(i, 1) - 0.5) * 0.3;
            let reach = s * (7.2 + nn(i, 2) * 1.9) * if s < 1.0 { 0.84 } else { 1.0 };
            self.tube(
                ix,
                hx,
                hz,
                (ax(1) as f32, (1.6 * s).round().max(1.0), az(1) as f32),
                ((a.cos() * reach).round(), 0.0, (a.sin() * reach).round()),
                (1.5 * s).max(0.55),
                (0.62 * s).max(0.45),
                born,
            );
        }
        let mut tips: Vec<(i32, i32, i32, i32)> = Vec::new();
        for i in 0..5 {
            let a = i as f32 / 5.0 * TAU + 0.3 + seed as f32 + (nn(i, 5) - 0.5) * 0.35;
            let reach = s
                * (8.7 + nn(i, 6) * 2.4)
                * if s < 1.0 && ix > 0 {
                    0.64
                } else if s < 1.0 {
                    0.84
                } else {
                    1.0
                };
            let y0 = ((height as f32 * (0.52 + (i % 3) as f32 * 0.07)).max(1.0)).round() as i32;
            let yt = (height as f32 * (0.86 + nn(i, 7) * 0.16)).round() as i32;
            let mx = (a.cos() * reach * 0.5).round() as i32;
            let mz = (a.sin() * reach * 0.5).round() as i32;
            let my = ((y0 + yt) as f32 * 0.5 + 2.2 * s).round() as i32;
            self.tube(
                ix,
                hx,
                hz,
                (ax(y0) as f32, y0 as f32, az(y0) as f32),
                (mx as f32, my as f32, mz as f32),
                (1.2 * s).max(0.55),
                (0.85 * s).max(0.5),
                born + 0.8,
            );
            let ex = (a.cos() * reach).round() as i32;
            let ez = (a.sin() * reach).round() as i32;
            self.tube(
                ix,
                hx,
                hz,
                (mx as f32, my as f32, mz as f32),
                (ex as f32, yt as f32, ez as f32),
                (0.85 * s).max(0.5),
                (0.6 * s).max(0.45),
                born + 1.2,
            );
            tips.push((ex, yt, ez, 0));
            let a2 = a + 0.52 + (nn(i, 8) - 0.5) * 0.2;
            let r2 = reach * (0.82 + nn(i, 9) * 0.1);
            let yt2 = ((yt as f32 + (nn(i, 10) - 0.5) * 4.0 * s).round() as i32)
                .clamp((height as f32 * 0.8).round() as i32, (height as f32 * 1.18).round() as i32);
            let ex2 = (a2.cos() * r2).round() as i32;
            let ez2 = (a2.sin() * r2).round() as i32;
            self.tube(
                ix,
                hx,
                hz,
                (mx as f32, my as f32, mz as f32),
                (ex2 as f32, yt2 as f32, ez2 as f32),
                (0.8 * s).max(0.5),
                (0.55 * s).max(0.42),
                born + 1.2,
            );
            tips.push((ex2, yt2, ez2, 1));
            if i % 2 == 1 || (s >= 0.8 && nn(i, 11) > 0.35) {
                self.tube(
                    ix,
                    hx,
                    hz,
                    (mx as f32, my as f32, mz as f32),
                    ((mx as f32 + (nn(i, 12) - 0.5) * 2.0).round(), 0.0, (mz as f32 + (nn(i, 13) - 0.5) * 2.0).round()),
                    (0.62 * s).max(0.5),
                    (0.5 * s).max(0.45),
                    born + 1.0,
                );
            }
        }
        if !bare {
            for (i, (x, y, z, k)) in tips.iter().enumerate() {
                let rr = s * if *k == 1 { 4.1 + nn(i as i32, 20) * 0.6 } else { 4.6 + nn(i as i32, 20) * 0.8 };
                let ry = s * if *k == 1 { 2.6 + nn(i as i32, 21) * 0.4 } else { 2.75 + nn(i as i32, 21) * 0.7 };
                self.blob(
                    ix,
                    hx,
                    hz,
                    (*x as f32, (*y as f32 + s * 0.4).round(), *z as f32),
                    rr,
                    ry,
                    limb.born + 1.6,
                    -0.42,
                    surfaces,
                    built,
                );
            }
            self.blob(
                ix,
                hx,
                hz,
                (ax(height) as f32, (height as f32 + 1.5 * s).round(), az(height) as f32),
                5.6 * s,
                3.3 * s,
                limb.born + 2.0,
                -0.8,
                surfaces,
                built,
            );
        }
    }

    /// Layered pads tree: straight trunk, roots, two tiers of pads and a dome.
    fn layered_tree(
        &mut self,
        ix: usize,
        hx: f32,
        hz: f32,
        s: f32,
        limb: &Limb,
        bare: bool,
        surfaces: &mut [Vec<(i32, i32, i32)>],
        built: &mut Stage,
    ) {
        let born = limb.born;
        let height = 26.0 * s;
        let lean = h3(ix as i32, 3, 7) - 0.5;
        self.tube(
            ix,
            hx,
            hz,
            (0.0, 0.0, 0.0),
            (lean * 2.0 * s, height, 0.0),
            (2.4 * s).max(0.5),
            (1.0 * s).max(0.45),
            born - 0.5,
        );
        built.tops[ix] = built.tops[ix].max(OY + height.round() as i32);
        for k in 0..6 {
            let a = k as f32 / 6.0 * TAU + 0.4 + (h3(k, ix as i32, 1) - 0.5) * 0.3;
            let reach = 5.5 * s;
            self.tube(
                ix,
                hx,
                hz,
                (0.0, 1.5 * s, 0.0),
                (a.cos() * reach, 0.0, a.sin() * reach),
                (0.9 * s).max(0.4),
                (0.4 * s).max(0.3),
                born - 0.8,
            );
        }
        if bare {
            return;
        }
        let tiers = [(12.0f32, 9.5f32, 5usize, 5.0f32, 2.4f32, 0.0f32), (19.0, 6.5, 5, 4.8, 2.6, 0.6)];
        for (ti, (ty, out, n, r, ry, ph)) in tiers.iter().enumerate() {
            for k in 0..*n {
                let a = k as f32 / *n as f32 * TAU + ph + (h3(k as i32, ti as i32, ix as i32) - 0.5) * 0.2;
                let c = (a.cos() * out * s, ty * s, a.sin() * out * s);
                self.tube(
                    ix,
                    hx,
                    hz,
                    (0.0, (ty - 3.0) * s, 0.0),
                    (c.0, c.1 - ry * s * 0.5, c.2),
                    (1.1 * s).max(0.4),
                    (0.5 * s).max(0.3),
                    born + 0.8 + ti as f32,
                );
                self.blob(ix, hx, hz, c, r * s, ry * s, born + 1.2 + ti as f32 * 1.5, -0.3, surfaces, built);
            }
        }
        self.blob(
            ix,
            hx,
            hz,
            (lean * 2.0 * s, height + 1.0 * s, 0.0),
            6.0 * s,
            3.4 * s,
            born + 2.0,
            -0.42,
            surfaces,
            built,
        );
    }

    /// One flattened puff of foliage cubes. Records its cells for tool calls.
    fn blob(
        &mut self,
        ix: usize,
        hx: f32,
        hz: f32,
        c: (f32, f32, f32),
        r: f32,
        ry: f32,
        born: f32,
        flat: f32,
        surfaces: &mut [Vec<(i32, i32, i32)>],
        built: &mut Stage,
    ) {
        built.blobs.push((
            ix,
            (NX / 2 + hx.round() as i32 + c.0.round() as i32) as f32,
            (OY + c.1.round() as i32) as f32,
            (NZ / 2 + hz.round() as i32 + c.2.round() as i32) as f32,
            r,
            ry,
        ));
        let (qx, qy) = (r.ceil() as i32, ry.ceil() as i32);
        for dx in -qx..=qx {
            for dy in -qy..=qy {
                if dy as f32 / ry >= flat {
                    for dz in -qx..=qx {
                        let d = (dx * dx + dz * dz) as f32 / (r * r) + (dy * dy) as f32 / (ry * ry);
                        let g = h3(
                            (c.0.round() as i32 + dx) >> 1,
                            (c.1.round() as i32 + dy) >> 1,
                            (c.2.round() as i32 + dz) >> 1,
                        );
                        if d >= 0.84 + g * 0.28 {
                            continue;
                        }
                        let (lx, ly, lz) = (c.0.round() as i32 + dx, c.1.round() as i32 + dy, c.2.round() as i32 + dz);
                        let pick = if dy > 0 {
                            2
                        } else if dy < 0 {
                            0
                        } else {
                            1
                        };
                        self.put(ix, hx, hz, lx, ly, lz, Role::Foliage, pick, born, 1, false, NO_LEAF, 0);
                        let gx = NX / 2 + hx.round() as i32 + lx;
                        let gy = OY + ly;
                        let gz = NZ / 2 + hz.round() as i32 + lz;
                        surfaces[ix].push((gx, gy, gz));
                        if gy > built.tops[ix] {
                            built.tops[ix] = gy;
                        }
                        if gy < built.lo[ix] {
                            built.lo[ix] = gy;
                        }
                    }
                }
            }
        }
    }

    /// Drops tree cubes that do not join to the trunk through faces. Per agent,
    /// flood from its ground-level wood and foliage; the rest is not kept.
    fn drop_floating(&mut self, built: &Stage) {
        let tree_cube = |role: Role| matches!(role, Role::Wood | Role::Foliage | Role::Attention);
        let mut drop = vec![false; self.all.len()];
        for (ix, _) in built.shown.iter().enumerate().filter(|(_, shown)| **shown) {
            let mut seen = vec![false; self.all.len()];
            let mut queue: Vec<usize> = Vec::new();
            for (slot, cube) in self.all.iter().enumerate() {
                if !cube.bridge && cube.limb == limb_id(ix) && tree_cube(cube.role) && cube.y as i32 == OY {
                    seen[slot] = true;
                    queue.push(slot);
                }
            }
            while let Some(slot) = queue.pop() {
                let cube = self.all[slot];
                for (dx, dy, dz) in [(1, 0, 0), (-1, 0, 0), (0, 1, 0), (0, -1, 0), (0, 0, 1), (0, 0, -1)] {
                    if let Some(n) = self.slot_at((cube.x as i32 + dx, cube.y as i32 + dy, cube.z as i32 + dz)) {
                        let next = self.all[n];
                        if !seen[n] && !next.bridge && next.limb == limb_id(ix) && tree_cube(next.role) {
                            seen[n] = true;
                            queue.push(n);
                        }
                    }
                }
            }
            for (slot, cube) in self.all.iter().enumerate() {
                if !cube.bridge && cube.limb == limb_id(ix) && tree_cube(cube.role) && !seen[slot] {
                    drop[slot] = true;
                }
            }
        }
        let mut kept: Vec<Cube> = Vec::with_capacity(self.all.len());
        for (slot, cube) in self.all.iter().enumerate() {
            if !drop[slot] {
                kept.push(*cube);
            }
        }
        self.all = kept;
        self.index.fill(-1);
        for (slot, cube) in self.all.iter().enumerate() {
            self.index[cell(cube.x as i32, cube.y as i32, cube.z as i32)] = slot as i32;
        }
    }

    /// Leaf tones from height in the island and height in its puff.
    fn assign_leaf_tones(&mut self, built: &Stage) {
        for cube in &mut self.all {
            if cube.role != Role::Foliage {
                continue;
            }
            let ix = cube.limb as usize;
            if ix >= built.lo.len() {
                continue;
            }
            let (lo, hi) = (built.lo[ix], built.tops[ix] + 1);
            let up = (cube.y as i32 - lo) as f32 / ((hi - lo).max(1) as f32);
            let mut o = 0.0f32;
            for (bix, bcx, bcy, bcz, brx, bry) in &built.blobs {
                if *bix != ix {
                    continue;
                }
                let v = ((cube.y as f32 - bcy) / bry + 1.0) * 0.5;
                let d = ((cube.x as f32 - bcx).powi(2) + (cube.z as f32 - bcz).powi(2)) / (brx * brx);
                if d < 1.2 && (-0.15..1.2).contains(&v) {
                    o = o.max(v);
                }
            }
            let q =
                up * 0.42 + o * 0.58 + (h3(cube.x as i32 >> 1, cube.y as i32 >> 1, cube.z as i32 >> 1) - 0.5) * 0.22;
            cube.pick = if q < 0.38 {
                0
            } else if q < 0.72 {
                1
            } else {
                2
            };
        }
    }

    /// Floating state glyph for a subagent, two cubes thick: amber mark, red
    /// cross, green tick. Working agents carry packets instead.
    fn mark(&mut self, ix: usize, hx: f32, hz: f32, limb: &Limb, built: &Stage) {
        let _ = built;
        let (cells, w, role): (Vec<(i32, i32)>, i32, Role) = match limb.state {
            Growth::Waiting => {
                let mut c = Vec::new();
                for y in 2..6 {
                    for x in 0..2 {
                        c.push((x, y));
                    }
                }
                for x in 0..2 {
                    c.push((x, 0));
                }
                (c, 2, Role::Attention)
            }
            Growth::Failed => {
                let mut c = Vec::new();
                for y in 0..6 {
                    for x in 0..6 {
                        if x == y || x == y + 1 || x + y == 5 || x + y == 4 {
                            c.push((x, y));
                        }
                    }
                }
                (c, 6, Role::Error)
            }
            Growth::Done | Growth::Resting => (
                vec![(5, 4), (4, 3), (5, 3), (3, 2), (4, 2), (0, 1), (2, 1), (3, 1), (0, 0), (1, 0), (2, 0)],
                6,
                Role::Sap,
            ),
            Growth::Growing => return,
        };
        for (x, y) in cells {
            for dz in [-1, 0] {
                self.put(ix, hx, hz, x - (w >> 1), 18 + y, dz, role, 0, limb.born + 2.5, 2, false, NO_LEAF, 0);
            }
        }
    }

    /// Wood cubes from the parent island edge to this island, with lamp posts.
    fn bridge(&mut self, tree: &Tree, ix: usize, parent: usize, built: &mut Stage) {
        let (phx, phz) = island_home(&tree.limbs, parent);
        let (hx, hz) = island_home(&tree.limbs, ix);
        let (dx, dz) = (hx - phx, hz - phz);
        let dist = dx.hypot(dz).max(0.001);
        let (ux, uz) = (dx / dist, dz / dist);
        let ra = island_radius(&tree.limbs[parent]) * 0.84;
        let rb = island_radius(&tree.limbs[ix]) * 0.55;
        let a = (phx + ux * ra, 0.0f32, phz + uz * ra);
        let b = (hx - ux * rb, 0.0f32, hz - uz * rb);
        built.bridges[ix] = Some([a, b]);
        let lamp = match tree.limbs[ix].state {
            Growth::Waiting => Role::Attention,
            Growth::Failed => Role::Error,
            Growth::Growing => Role::Signal,
            _ => Role::Sap,
        };
        let born = tree.limbs[ix].born + 0.5;
        let steps = ((b.0 - a.0).powi(2) + (b.2 - a.2).powi(2)).sqrt().round() as i32;
        for k in 0..=steps {
            let t = if steps == 0 { 0.0 } else { k as f32 / steps as f32 };
            let (x, z) = (a.0 + (b.0 - a.0) * t, a.2 + (b.2 - a.2) * t);
            for o in [-0.5f32, 0.5] {
                self.put_at(ix, x - uz * o, 0, z + ux * o, Role::Wood, (k % 2) as u8, born, 1, false, NO_LEAF, 0);
            }
            if k % 5 == 3 {
                for o in [-1.5f32, 1.5] {
                    let (lx, lz) = (x - uz * o, z + ux * o);
                    self.put_at(ix, lx, 0, lz, Role::Wood, 2, born, 1, false, NO_LEAF, 0);
                    self.put_at(ix, lx, 1, lz, Role::Wood, 2, born, 1, false, NO_LEAF, 0);
                    self.put_at(ix, lx, 2, lz, lamp, 0, born, 2, false, NO_LEAF, 0);
                }
            }
        }
    }

    /// Places one cube at absolute cell coordinates (lead island at the origin).
    fn put_at(
        &mut self,
        ix: usize,
        x: f32,
        y: i32,
        z: f32,
        role: Role,
        pick: u8,
        born: f32,
        prio: u8,
        ready: bool,
        leaf: u32,
        flower: u8,
    ) {
        self.set_cube(Cube {
            x: as_u8(NX / 2 + x.round() as i32),
            y: as_u8(OY + y),
            z: as_u8(NZ / 2 + z.round() as i32),
            limb: limb_id(ix),
            leaf,
            role,
            pick,
            born,
            prio,
            ready,
            flower,
            bridge: true,
        });
    }

    /// Places each tool call on a free neighbour cell of its maker canopy.
    fn calls(&mut self, tree: &Tree, built: &Stage, surfaces: &[Vec<(i32, i32, i32)>]) {
        for (index, leaf) in tree.leaves.iter().enumerate() {
            let ix = leaf.limb;
            if ix >= tree.limbs.len() || !built.shown.get(ix).copied().unwrap_or(false) {
                continue;
            }
            let cells = &surfaces[ix];
            if cells.is_empty() {
                continue;
            }
            let mut rng = Rng::from_text(&leaf.key);
            // Straight up or sideways into the open, so the cube can be seen from somewhere.
            let dirs = [(0, 1, 0), (0, 0, 1), (1, 0, 0), (0, 0, -1), (-1, 0, 0)];
            let start = (rng.unit() * cells.len() as f32) as usize;
            let turn = (rng.unit() * dirs.len() as f32) as usize;
            let open = |&(x, y, z): &(i32, i32, i32), (dx, dy, dz): (i32, i32, i32)| {
                (1..=5).all(|far| self.cell_free(x + dx * far, y + dy * far, z + dz * far))
            };
            // A step without a common factor visits the cells in a scattered order.
            let spot = (0..cells.len()).find_map(|step| {
                let at = &cells[(start + step * 7919) % cells.len()];
                self.cube_at(at.0, at.1, at.2).filter(|cube| cube.role == Role::Foliage)?;
                let dir = (0..dirs.len()).map(|step| dirs[(turn + step) % dirs.len()]).find(|dir| open(at, *dir))?;
                Some((at.0 + dir.0, at.1 + dir.1, at.2 + dir.2))
            });
            let Some((x, y, z)) = spot else { continue };
            self.set_cube(Cube {
                x: as_u8(x),
                y: as_u8(y),
                z: as_u8(z),
                limb: limb_id(ix),
                leaf: index as u32,
                role: leaf.role,
                pick: 0,
                born: leaf.born,
                prio: 3,
                ready: false,
                flower: 0,
                bridge: false,
            });
        }
    }

    /// A few grass cubes carry a small flower cube on top.
    fn flowers(&mut self) {
        for slot in 0..self.all.len() {
            let cube = self.all[slot];
            if cube.role != Role::Grass {
                continue;
            }
            if !self.cell_free(cube.x as i32, cube.y as i32 + 1, cube.z as i32) {
                continue;
            }
            let h = h3(cube.x as i32 * 5 + 3, 77, cube.z as i32 * 5 - 9);
            if h < 0.085 {
                self.all[slot].flower = 1 + (h3(cube.x as i32 * 3 + 1, 5, cube.z as i32 * 3 + 2) * 3.0) as u8;
            }
        }
    }
}

/// Turns the tree with the pointer. Never from below: the island has no underside worth seeing.
pub fn orbit(camera: &mut Camera, by: V2) {
    camera.orbit(by, (-0.1, 1.2));
}

/// Moves the tree with the pointer.
pub fn pan(camera: &mut Camera, by: V2) {
    let (sin_yaw, cos_yaw) = (camera.yaw.value + YAW).sin_cos();
    let (sin_pitch, cos_pitch) = (camera.pitch.value + PITCH).sin_cos();
    let scale = (camera.zoom.value * SCALE).max(0.001);
    let (right, up) = (-by.x / scale, by.y / scale);
    let step = [right * cos_yaw - up * sin_yaw * sin_pitch, up * cos_pitch, right * sin_yaw + up * cos_yaw * sin_pitch];
    camera.focus.iter_mut().zip(step).for_each(|(focus, step)| focus.snap(focus.value + step));
}

/// Zooms so the cube under the pointer stays under it.
pub fn zoom_at(camera: &mut Camera, at: V2, factor: f32, (least, most): (f32, f32)) {
    let before = camera.zoom.value;
    camera.zoom.snap((before * factor).clamp(least, most));
    let grown = camera.zoom.value / before.max(0.001);
    pan(camera, (at - camera.viewport * 0.5) * (1.0 - grown));
}

fn extent_of(cubes: &[Cube]) -> (f32, f32, f32) {
    let ends = cubes.iter().fold((0.0f32, NY, 0), |(reach, low, high), cube| {
        let (x, z) = ((cube.x as i32 - NX / 2) as f32, (cube.z as i32 - NZ / 2) as f32);
        (reach.max(x.hypot(z)), low.min(cube.y as i32), high.max(cube.y as i32))
    });
    ((ends.0 + 0.5) * S, (ends.1 - OY) as f32 * S, (ends.2 + 1 - OY) as f32 * S)
}

pub(super) fn quad(centre: V2, a: V2, b: V2) -> [V2; 4] {
    [centre - a - b, centre + a - b, centre + a + b, centre - a + b]
}

/// The grid as the camera sees it: without perspective, turned a little so three faces show.
pub(super) struct View {
    origin: V2,
    pub ex: V2,
    pub ey: V2,
    pub ez: V2,
    pub sx: i32,
    pub sy: i32,
    pub sz: i32,
}

impl View {
    pub fn new(camera: &Camera) -> Self {
        let yaw = clean(camera.yaw.value, 0.0) + YAW;
        let pitch = clean(camera.pitch.value, 0.0) + PITCH;
        let (sin_yaw, cos_yaw) = yaw.sin_cos();
        let (sin_pitch, cos_pitch) = pitch.sin_cos();
        let rot = |v: V3| {
            let x = v.x * cos_yaw + v.z * sin_yaw;
            let z = v.z * cos_yaw - v.x * sin_yaw;
            v3(x, v.y * cos_pitch + z * sin_pitch, z * cos_pitch - v.y * sin_pitch)
        };
        let scale = clean(camera.zoom.value, 0.0) * SCALE;
        let focus = V3 {
            x: clean(camera.focus[0].value, 0.0),
            y: clean(camera.focus[1].value, 0.0),
            z: clean(camera.focus[2].value, 0.0),
        };
        let centre = v2(clean(camera.viewport.x, 0.0) * 0.5, clean(camera.viewport.y, 0.0) * 0.5);
        // The grid's x runs the other way than the camera's, so that the scene is not a mirror image of its design.
        let world0 = v3((NX / 2) as f32 * S, (0 - OY) as f32 * S, (0 - NZ / 2) as f32 * S);
        let r0 = rot(world0 - focus);
        let origin = v2(centre.x + r0.x * scale, centre.y - r0.y * scale);
        let screen = |v: V3| v2(v.x * scale, -v.y * scale);
        let (ex3, ey3, ez3) = (rot(v3(-S, 0.0, 0.0)), rot(v3(0.0, S, 0.0)), rot(v3(0.0, 0.0, S)));
        Self {
            origin,
            ex: screen(ex3),
            ey: screen(ey3),
            ez: screen(ez3),
            sx: if ex3.z < 0.0 { 1 } else { -1 },
            sy: if ey3.z < 0.0 { 1 } else { -1 },
            sz: if ez3.z < 0.0 { 1 } else { -1 },
        }
    }
}

impl Voxels {
    /// Visible faces, back to front, for this moment and camera. Without motion nothing pulses.
    pub fn facets(
        &mut self,
        tree: &Tree,
        shape: Shape,
        now: f32,
        camera: &Camera,
        motion: bool,
        flow: f32,
    ) -> VoxelFrame<'_> {
        let now = clean(now, 0.0);
        self.sync(tree, shape);
        if tree.limbs.is_empty() || self.cubes.is_empty() {
            self.facets_buf.clear();
            return VoxelFrame { facets: &self.facets_buf, moving: false, alive: false };
        }
        let view = View::new(camera);
        self.sort_cubes(&view);
        let (moving, fresh) = self.pass_sizes(now, motion);
        self.emit(tree, now, motion, flow, &view);
        let working = self.dyn_agents(tree).iter().any(|ix| tree.limbs[*ix].state == Growth::Growing);
        VoxelFrame { facets: &self.facets_buf, moving, alive: motion && (working || fresh) }
    }

    fn dyn_agents(&self, tree: &Tree) -> Vec<usize> {
        (1..tree.limbs.len())
            .filter(|ix| {
                self.built.shown.get(*ix).copied().unwrap_or(false)
                    && self.built.bridges.get(*ix).is_some_and(|b| b.is_some())
            })
            .collect()
    }

    /// The faces of the last facets call.
    pub fn drawn(&self) -> &[Facet] {
        &self.facets_buf
    }

    /// Front-most face of the last picture under the pointer.
    pub fn hit(&self, at: V2) -> Option<&Facet> {
        front(&self.facets_buf, at)
    }

    /// How far the cubes reach from the middle, and their lowest and highest point.
    pub fn extent(&self) -> (f32, f32, f32) {
        self.extent
    }

    fn sort_cubes(&mut self, view: &View) {
        let signs = (view.sx as i8, view.sy as i8, view.sz as i8);
        if signs == self.order {
            return;
        }
        self.order = signs;
        let (sx, sy, sz) = (view.sx, view.sy, view.sz);
        self.cubes.sort_by(|a, b| {
            (sy * (a.y as i32 - b.y as i32))
                .cmp(&0)
                .then_with(|| (sx * (a.x as i32 - b.x as i32)).cmp(&0))
                .then_with(|| (sz * (a.z as i32 - b.z as i32)).cmp(&0))
        });
    }

    fn cube_size(&self, cube: Cube, now: f32, motion: bool, show: f32) -> f32 {
        if !motion {
            return if now >= cube.born { 1.0 } else { 0.0 };
        }
        let born_term = if cube.ready {
            1.0
        } else if now < cube.born {
            0.0
        } else if now - cube.born >= 0.45 {
            1.0
        } else {
            sprout((now - cube.born) / 0.45)
        };
        if born_term <= 0.0 {
            return 0.0;
        }
        if self.rebuild_at.is_none() {
            return born_term;
        }
        let arg = (show * 34.0 - cube.y as f32 * 0.8 - (cube.x as i32 - NX / 2).abs() as f32 * 0.1) / 7.0;
        if arg >= 1.0 {
            1.0
        } else if arg <= 0.0 {
            0.0
        } else {
            sprout(arg)
        }
        .min(born_term)
    }

    fn pass_sizes(&mut self, now: f32, motion: bool) -> (bool, bool) {
        if self.occ.len() != GRID {
            self.occ.resize(GRID, 0);
        } else {
            self.occ.fill(0);
        }
        self.sizes.resize(self.cubes.len(), 0.0);
        let show = self.rebuild_at.map_or(0.0, |at| now - at);
        let show = if show < 0.0 { f32::INFINITY } else { show };
        let (mut moving, mut fresh) = (false, false);
        if motion {
            let ripple_done = self.rebuild_at.is_none() || show * 34.0 >= 7.0 + self.ripple_span;
            moving |= !ripple_done;
        }
        for ix in 0..self.cubes.len() {
            let cube = self.cubes[ix];
            let size = self.cube_size(cube, now, motion, show);
            self.sizes[ix] = size;
            if size >= 0.98 {
                self.occ[cell(cube.x as i32, cube.y as i32, cube.z as i32)] = 1;
            }
            if motion {
                moving |= size > 0.02 && size < 1.0;
                moving |= size > 1.0;
                moving |= !cube.ready && cube.born < now && now - cube.born < 0.45;
                fresh |= cube.leaf != NO_LEAF && cube.born <= now && now - cube.born < 1.8;
            }
        }
        (moving, fresh)
    }

    fn emit(&mut self, tree: &Tree, now: f32, motion: bool, flow: f32, view: &View) {
        self.facets_buf.clear();
        let (sx, sy, sz) = (view.sx, view.sy, view.sz);
        let mut dyn_cubes = self.dyn_cubes(tree, now, motion, flow, view);
        let mut dyn_at = 0usize;
        let pulse = if motion { ((now * 2.2).floor() as i64).rem_euclid(4) } else { 0 };
        let pn = [0u8, 1, 2, 1][pulse.rem_euclid(4) as usize];
        let phase = water::flow_phase(now * flow.max(0.0), motion) as i32;
        for ix in 0..self.cubes.len() {
            let cube = self.cubes[ix];
            let key = (sy * cube.y as i32, sx * cube.x as i32, sz * cube.z as i32);
            while dyn_at < dyn_cubes.len() && dyn_cubes[dyn_at].key <= key {
                let d = dyn_cubes[dyn_at];
                self.draw_dyn(d, view);
                dyn_at += 1;
            }
            let size = self.sizes[ix];
            if size <= 0.02 {
                continue;
            }
            let k = cell(cube.x as i32, cube.y as i32, cube.z as i32);
            let fx = self.occ.get((k as i32 + sx) as usize).copied().unwrap_or(0) == 0;
            let fy = self.occ.get((k as i32 + sy * NX) as usize).copied().unwrap_or(0) == 0;
            let fz = self.occ.get((k as i32 + sz * NX * NY) as usize).copied().unwrap_or(0) == 0;
            if !fx && !fy && !fz {
                continue;
            }
            let (role, mut pick) = (cube.role, cube.pick);
            if role == Role::Attention && motion {
                pick = pn;
            }
            if role == Role::Water && motion {
                let (rx, ry, rz) = (cube.x as i32 - NX / 2, cube.y as i32 - OY, cube.z as i32 - NZ / 2);
                pick = (cube.pick as i32 + phase + ((rx + rz) >> 1) + (ry >> 1)).rem_euclid(3) as u8;
            }
            let glow = if cube.leaf != NO_LEAF && motion && cube.born <= now && now - cube.born < 1.8 {
                1.0 + 0.35 * (1.0 - (now - cube.born) / 1.8)
            } else {
                1.0
            };
            let centre = view.origin + view.ex * cube.x as f32 + view.ey * cube.y as f32 + view.ez * cube.z as f32;
            let half = size * 0.5 + 0.035;
            let (va, vb, vc) = (view.ex * half, view.ey * half, view.ez * half);
            let leaf = if cube.leaf == NO_LEAF { None } else { Some(cube.leaf) };
            let push = |facets: &mut Vec<Facet>, corners: [V2; 4], face: u8, r: Role, p: u8, g: f32| {
                facets.push(Facet {
                    corners,
                    tone: Tone { role: r, pick: p, face, glow: g },
                    limb: cube.limb,
                    leaf,
                    island: !cube.bridge,
                });
            };
            if fx {
                push(&mut self.facets_buf, quad(centre + va * sx as f32, vb, vc), 1, role, pick, glow);
            }
            if fz {
                push(&mut self.facets_buf, quad(centre + vc * sz as f32, va, vb), 2, role, pick, glow);
            }
            if fy {
                push(&mut self.facets_buf, quad(centre + vb * sy as f32, va, vc), 0, role, pick, glow);
            }
            if cube.flower > 0 && fy {
                let fc = centre + view.ey * 0.72;
                let (fa, fb, fc2) = (va * 0.45, vb * 0.45, vc * 0.45);
                push(&mut self.facets_buf, quad(fc + fa * sx as f32, fb, fc2), 1, Role::Flower, cube.flower - 1, 1.0);
                push(&mut self.facets_buf, quad(fc + fc2 * sz as f32, fa, fb), 2, Role::Flower, cube.flower - 1, 1.0);
                push(&mut self.facets_buf, quad(fc + fb * sy as f32, fa, fc2), 0, Role::Flower, cube.flower - 1, 1.0);
            }
        }
        while dyn_at < dyn_cubes.len() {
            let d = dyn_cubes[dyn_at];
            self.draw_dyn(d, view);
            dyn_at += 1;
        }
        dyn_cubes.clear();
    }

    /// Blue cubes that move: three circling a working tree, three crossing its
    /// bridge back toward the lead. Drawn live and merged into the painter
    /// order by depth; never rebuilt.
    fn dyn_cubes(&self, tree: &Tree, now: f32, motion: bool, flow: f32, view: &View) -> Vec<DynCube> {
        let mut out: Vec<DynCube> = Vec::new();
        let phase = water::flow_phase(now * flow.max(0.0), motion);
        for ix in self.dyn_agents(tree) {
            if tree.limbs[ix].state != Growth::Growing {
                continue;
            }
            let (hx, hz) = island_home(&tree.limbs, ix);
            let top_local = (self.built.tops[ix] - OY) as f32;
            for j in 0..3 {
                let th = (if motion { now * 1.5 } else { 0.0 }) + j as f32 * TAU / 3.0;
                let (px, py, pz) =
                    (hx + th.cos() * 3.3 - 0.4, top_local + 1.2 + (th * 2.0).sin() * 0.9, hz + th.sin() * 3.3 - 0.4);
                out.push(self.dyn_cube(view, ix, px, py, pz, 0.8, (j as u8 + phase) % 3));
            }
            if let Some([a, b]) = self.built.bridges[ix] {
                for j in 0..3 {
                    let fr = if motion { 1.0 - (now * 0.07 + j as f32 / 3.0).rem_euclid(1.0) } else { 0.5 };
                    let px = a.0 + (b.0 - a.0) * fr;
                    let pz = a.2 + (b.2 - a.2) * fr;
                    out.push(self.dyn_cube(view, ix, px - 0.35, 1.0, pz - 0.35, 0.7, (j as u8 + phase) % 3));
                }
            }
        }
        out.sort_by_key(|d| d.key);
        out
    }

    fn dyn_cube(&self, view: &View, ix: usize, px: f32, py: f32, pz: f32, s: f32, pick: u8) -> DynCube {
        let (gx, gy, gz) = (NX as f32 * 0.5 + px, OY as f32 + py, NZ as f32 * 0.5 + pz);
        DynCube {
            key: (view.sy * gy.round() as i32, view.sx * gx.round() as i32, view.sz * gz.round() as i32),
            centre: view.origin + view.ex * gx + view.ey * gy + view.ez * gz,
            half: 0.5 * s + 0.035,
            pick,
            limb: limb_id(ix),
        }
    }

    fn draw_dyn(&mut self, d: DynCube, view: &View) {
        let (va, vb, vc) = (view.ex * d.half, view.ey * d.half, view.ez * d.half);
        let mut push = |corners: [V2; 4], face: u8| {
            self.facets_buf.push(Facet {
                corners,
                tone: Tone { role: Role::Signal, pick: d.pick, face, glow: 1.0 },
                limb: d.limb,
                leaf: None,
                island: false,
            });
        };
        push(quad(d.centre + va * view.sx as f32, vb, vc), 1);
        push(quad(d.centre + vc * view.sz as f32, va, vb), 2);
        push(quad(d.centre + vb * view.sy as f32, va, vc), 0);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tree::LimbInput;

    #[test]
    fn the_extent_follows_the_grid() {
        let mut voxels = Voxels::default();
        assert_eq!(voxels.extent(), extent_of(&voxels.cubes));
        let limb = LimbInput { id: "lead".into(), parent: None, born: 0.0, ended: Some(2.0), state: Growth::Done };
        let mut tree = Tree::new(0.0);
        tree.sync(&[limb], &[]);
        voxels.sync(&tree, Shape::Banyan);
        assert_eq!(voxels.extent(), extent_of(&voxels.cubes));
        assert!(voxels.extent().0 > 1.0, "extent holds the island: {:?}", voxels.extent());
    }

    fn grove(states: &[Growth]) -> Tree {
        let agent = |ix: usize, state: Growth| LimbInput {
            id: format!("ses_{ix}"),
            parent: (ix > 0).then_some(0),
            born: -20.0,
            ended: None,
            state,
        };
        let limbs: Vec<_> = states.iter().enumerate().map(|(ix, state)| agent(ix, *state)).collect();
        let mut tree = Tree::new(-90.0);
        tree.sync(&limbs, &[]);
        tree
    }

    #[test]
    fn every_leaf_and_branch_joins_its_trunk() {
        let states = [Growth::Growing, Growth::Done, Growth::Waiting, Growth::Growing, Growth::Failed, Growth::Resting];
        let tree = grove(&states);
        for shape in [Shape::Banyan, Shape::Layered] {
            let mut voxels = Voxels::default();
            voxels.sync(&tree, shape);
            for ix in 0..states.len() {
                let part = |cube: &Cube| {
                    cube.limb == limb_id(ix) && !cube.bridge && matches!(cube.role, Role::Wood | Role::Foliage)
                };
                let cells: std::collections::HashSet<_> = voxels
                    .all
                    .iter()
                    .filter(|cube| part(cube))
                    .map(|cube| (cube.x as i32, cube.y as i32, cube.z as i32))
                    .collect();
                let mut queue: Vec<_> = cells.iter().copied().filter(|at| at.1 == OY).collect();
                let mut seen: std::collections::HashSet<_> = queue.iter().copied().collect();
                while let Some((x, y, z)) = queue.pop() {
                    for (dx, dy, dz) in [(1, 0, 0), (-1, 0, 0), (0, 1, 0), (0, -1, 0), (0, 0, 1), (0, 0, -1)] {
                        let next = (x + dx, y + dy, z + dz);
                        if cells.contains(&next) && seen.insert(next) {
                            queue.push(next);
                        }
                    }
                }
                assert!(cells.len() > 40, "{shape:?} {ix} has a tree");
                assert_eq!(seen.len(), cells.len(), "{shape:?} {ix} has loose cubes");
            }
        }
    }

    #[test]
    fn names_stand_still_while_water_and_packets_move() {
        let tree = grove(&[Growth::Growing, Growth::Growing, Growth::Growing, Growth::Growing, Growth::Growing]);
        let mut camera = Camera::new(v3(0.0, 2.4, 0.0), 60.0);
        camera.viewport = v2(1200.0, 800.0);
        camera.yaw.snap(RESTING.0);
        camera.pitch.snap(RESTING.1);
        let mut voxels = Voxels::default();
        let mut names_at = |now: f32| {
            voxels.facets(&tree, Shape::Banyan, now, &camera, true, 4.0);
            let shown: Vec<bool> = (0..tree.limbs.len()).map(|ix| voxels.shown(ix)).collect();
            let mut tags = tree.tags(now, voxels.drawn(), |ix| shown[ix], |_| 156.0);
            tags.sort_by_key(|tag| tag.limb);
            tags.iter().map(|tag| (tag.limb, tag.anchor)).collect::<Vec<_>>()
        };
        let first = names_at(0.0);
        assert_eq!(first.len(), 5, "every island has its name in the resting view: {first:?}");
        for step in 1..60 {
            assert_eq!(names_at(step as f32 * 0.21), first);
        }
    }
}
