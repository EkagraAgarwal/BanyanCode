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
    /// One-cube small motion direction for an animal head or the fish: 0 none, 1 +x, 2 -x, 3 +z, 4 -z.
    turn: u8,
}

/// A moving cube: where it is on screen, how big, and its painter key.
#[derive(Clone, Copy)]
struct DynCube {
    key: (i32, i32, i32),
    centre: V2,
    half: f32,
    pick: u8,
    role: Role,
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

fn turn_delta(turn: u8) -> (i32, i32) {
    match turn {
        1 => (1, 0),
        2 => (-1, 0),
        3 => (0, 1),
        4 => (0, -1),
        _ => (0, 0),
    }
}

fn turn_code(dx: i32, dz: i32) -> u8 {
    match (dx.signum(), dz.signum()) {
        (1, 0) => 1,
        (-1, 0) => 2,
        (0, 1) => 3,
        (0, -1) => 4,
        _ => 0,
    }
}

/// A one-cube animal change every eight seconds while working, staggered per creature.
fn animal_shift(cube: &Cube, now: f32, animate: bool) -> Option<(i32, i32)> {
    if !animate || cube.turn == 0 {
        return None;
    }
    let (dx, dz) = turn_delta(cube.turn);
    if dx == 0 && dz == 0 {
        return None;
    }
    let phase = ((cube.x as i32 * 7 + cube.z as i32 * 13 + cube.limb as i32 * 3).rem_euclid(17)) as f32 * 0.37;
    let bucket = ((now + phase) / 8.0).floor() as i64;
    (bucket.rem_euclid(2) == 1).then_some((dx, dz))
}

/// How long after the first blossom the last one is open.
const BLOOMS: f32 = 3.2;
/// Blossom is much paler than the flowers in the grass, so that nobody takes it for something wrong.
const PALE: f32 = 1.75;

/// The colour of the blossom on this cube of a crown, and how long after the first it opens: the middle
/// comes first, and from there they open outward over the islands.
fn blossom(cube: &Cube) -> Option<(u8, f32)> {
    let (x, y, z) = (cube.x as i32, cube.y as i32, cube.z as i32);
    // They grow in clusters, with green between them.
    let share = if h3(x.div_euclid(3) + 11, y.div_euclid(2), z.div_euclid(3) - 7) < 0.45 { 0.62 } else { 0.06 };
    if cube.role != Role::Foliage || cube.bridge || h3(x * 7 + 1, y * 3 + 5, z * 7 - 3) >= share {
        return None;
    }
    let away = ((x - NX / 2) as f32).hypot((z - NZ / 2) as f32);
    let own = h3(z * 5 + 2, y + 9, x * 5 - 4);
    Some((if own < 0.85 { 0 } else { 2 }, (away * 0.05).min(2.2) + own * 0.5))
}

fn rot_cell(dx: i32, dz: i32, quarter: u8) -> (i32, i32) {
    match quarter & 3 {
        1 => (-dz, dx),
        2 => (-dx, -dz),
        3 => (dz, -dx),
        _ => (dx, dz),
    }
}

/// Along, up, across and tone: dark legs and ears, white chest and tail tip.
const FOX: [(i32, i32, i32, u8); 18] = [
    (1, 0, 0, 2),
    (1, 0, 1, 2),
    (3, 0, 0, 2),
    (3, 0, 1, 2),
    (1, 1, 0, 0),
    (1, 1, 1, 0),
    (2, 1, 0, 0),
    (2, 1, 1, 0),
    (3, 1, 0, 0),
    (3, 1, 1, 0),
    (4, 1, 0, 1),
    (4, 1, 1, 1),
    (4, 2, 0, 0),
    (4, 2, 1, 0),
    (4, 3, 0, 2),
    (4, 3, 1, 2),
    (0, 1, 0, 0),
    (0, 2, 0, 1),
];

/// Along, up, across and tone: a low body, a head and two tall ears.
const RABBIT: [(i32, i32, i32, u8); 8] =
    [(0, 0, 0, 0), (0, 0, 1, 0), (1, 0, 0, 0), (1, 0, 1, 0), (1, 1, 0, 1), (1, 1, 1, 1), (1, 2, 0, 2), (1, 2, 1, 2)];

fn flower_space(x: i32, z: i32) -> bool {
    h3(x * 5 + 3, 77, z * 5 - 9) >= 0.085
}

fn column_sample(base: (i32, i32), cx: i32, cz: i32, x: i32, z: i32) -> (i32, i32) {
    (base.0 + cx + x, base.1 + cz + z)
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
    animals: bool,
    /// The few animal cubes that can shift one cell.
    movers: Vec<Cube>,
}

/// A planned animal: its cubes and the support cubes it stands on.
struct CritterPlan {
    limb: usize,
    /// x, y, z, role, pick, turn direction.
    cells: Vec<(i32, i32, i32, Role, u8, u8)>,
    /// x, y, z, role expected at the support cell.
    supports: Vec<(i32, i32, i32, Role)>,
}

/// Everything but the calls and what grows around them. Building it takes most of the time, and a new call
/// changes none of it.
#[derive(Default)]
struct Bare {
    cubes: Vec<Cube>,
    /// Canopy cells per agent, where its calls can grow.
    surfaces: Vec<Vec<(i32, i32, i32)>>,
    animals: Vec<CritterPlan>,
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
    bare: Bare,
    animals: bool,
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
            bare: Bare::default(),
            animals: false,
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
        self.sync_with(tree, shape, false);
    }

    /// Syncs with optional decorative animals on the islands.
    pub fn sync_with(&mut self, tree: &Tree, shape: Shape, animals: bool) {
        self.animals = animals;
        let bare = self.matches_limbs(tree, shape);
        if bare && self.matches_leaves(tree) {
            return;
        }
        match bare {
            true => self.strip(),
            false => self.build(tree, shape),
        }
        self.dress(tree);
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

    fn matches_limbs(&self, tree: &Tree, shape: Shape) -> bool {
        self.built.shape == Some(shape)
            && self.built.animals == self.animals
            && self.built.limbs.len() == tree.limbs.len()
            && self.built.limbs.iter().zip(&tree.limbs).all(|(known, limb)| {
                known.0 == limb.id
                    && known.1 == limb.parent
                    && known.2 == limb.born
                    && known.3 == limb.ended
                    && known.4 == limb.state
            })
    }

    fn matches_leaves(&self, tree: &Tree) -> bool {
        self.built.leaves.len() == tree.leaves.len()
            && self
                .built
                .leaves
                .iter()
                .zip(&tree.leaves)
                .all(|(a, b)| a.key == b.key && a.limb == b.limb && a.role == b.role && a.born == b.born)
    }

    fn build(&mut self, tree: &Tree, shape: Shape) {
        self.all.clear();
        self.bare = Bare::default();
        if self.index.len() != GRID {
            self.index = vec![-1; GRID];
        } else {
            self.index.fill(-1);
        }
        let mut built = Stage {
            limbs: tree.limbs.iter().map(|l| (l.id.clone(), l.parent, l.born, l.ended, l.state)).collect(),
            leaves: Vec::new(),
            shape: Some(shape),
            shown: vec![false; tree.limbs.len()],
            hidden: 0,
            bridges: vec![None; tree.limbs.len()],
            tops: vec![0; tree.limbs.len()],
            lo: vec![i32::MAX; tree.limbs.len()],
            blobs: Vec::new(),
            animals: self.animals,
            movers: Vec::new(),
        };
        if tree.limbs.is_empty() {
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
        let animals = if self.animals { self.animal_plans(tree, &built) } else { Vec::new() };
        self.bare = Bare { cubes: self.all.clone(), surfaces, animals };
        self.built = built;
    }

    /// Back to the trees without their calls.
    fn strip(&mut self) {
        for cube in &self.all[self.bare.cubes.len()..] {
            self.index[cell(cube.x as i32, cube.y as i32, cube.z as i32)] = -1;
        }
        self.all.clone_from(&self.bare.cubes);
    }

    /// The calls, then the flowers and animals in the room they leave.
    fn dress(&mut self, tree: &Tree) {
        self.order = (0, 0, 0);
        let mut built = std::mem::take(&mut self.built);
        let bare = std::mem::take(&mut self.bare);
        built.leaves.clone_from(&tree.leaves);
        self.calls(tree, &built, &bare.surfaces);
        self.flowers();
        self.place_animals(&bare.animals);
        built.movers = self.all.iter().filter(|cube| cube.turn != 0).copied().collect();
        self.finish();
        (self.built, self.bare) = (built, bare);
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
        let animal = cube.role.is_animal();
        [[1, 0, 0], [-1, 0, 0], [0, 1, 0], [0, -1, 0], [0, 0, 1], [0, 0, -1]]
            .iter()
            .any(|[dx, dy, dz]| self.spot_exposed(x + dx, y + dy, z + dz, animal))
    }

    fn spot_exposed(&self, x: i32, y: i32, z: i32, animal: bool) -> bool {
        if x < 0 || y < 0 || z < 0 || x >= NX || y >= NY || z >= NZ {
            return true;
        }
        let slot = self.index[cell(x, y, z)];
        if slot < 0 {
            return true;
        }
        // Animals never hide an island face or change whether a tree cube counts.
        !animal && self.all[slot as usize].role.is_animal()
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
            turn: 0,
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
            turn: 0,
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
                turn: 0,
            });
        }
    }

    fn animal_plans(&self, tree: &Tree, built: &Stage) -> Vec<CritterPlan> {
        let mut plans = Vec::new();
        let mut taken: Vec<(i32, i32, i32)> = Vec::new();
        let mut reserved: Vec<(i32, i32, i32)> = Vec::new();
        for ix in 0..tree.limbs.len() {
            if !built.shown.get(ix).copied().unwrap_or(false) {
                continue;
            }
            let limb = &tree.limbs[ix];
            let (hx, hz) = island_home(&tree.limbs, ix);
            let seed = ix as i32 * 7 + 1;
            let add = |plan: Option<CritterPlan>,
                       plans: &mut Vec<CritterPlan>,
                       taken: &mut Vec<(i32, i32, i32)>,
                       reserved: &mut Vec<(i32, i32, i32)>| {
                let Some(plan) = plan else { return };
                if let Some(plan) = self.ready_plan(plan, taken, reserved) {
                    plans.push(plan);
                }
            };
            if ix == 0 {
                add(self.plan_walker(ix, hx, hz, seed, &taken, &reserved), &mut plans, &mut taken, &mut reserved);
                add(self.plan_turtle(ix, hx, hz, seed, &taken, &reserved), &mut plans, &mut taken, &mut reserved);
                add(self.plan_bird(ix, hx, hz, seed, &taken, &reserved), &mut plans, &mut taken, &mut reserved);
                add(self.plan_fish(ix, hx, hz, seed, &taken, &reserved), &mut plans, &mut taken, &mut reserved);
            } else if limb.state != Growth::Failed {
                add(self.plan_walker(ix, hx, hz, seed, &taken, &reserved), &mut plans, &mut taken, &mut reserved);
            }
        }
        plans
    }

    fn spot_free(&self, x: i32, y: i32, z: i32, taken: &[(i32, i32, i32)], reserved: &[(i32, i32, i32)]) -> bool {
        if !inb(x, y, z) {
            return false;
        }
        if self.cube_at(x, y, z).is_some_and(|cube| !cube.bridge) {
            return false;
        }
        !taken.contains(&(x, y, z)) && !reserved.contains(&(x, y, z))
    }

    /// Fixed-place choice for a perched bird only looks at tree wood and foliage, never marks or growth.
    fn tree_spot_free(&self, x: i32, y: i32, z: i32, taken: &[(i32, i32, i32)], reserved: &[(i32, i32, i32)]) -> bool {
        if !inb(x, y, z) {
            return false;
        }
        if self.cube_at(x, y, z).is_some_and(|cube| !cube.bridge && matches!(cube.role, Role::Wood | Role::Foliage)) {
            return false;
        }
        !taken.contains(&(x, y, z)) && !reserved.contains(&(x, y, z))
    }

    fn ready_plan(
        &self,
        mut plan: CritterPlan,
        taken: &mut Vec<(i32, i32, i32)>,
        reserved: &mut Vec<(i32, i32, i32)>,
    ) -> Option<CritterPlan> {
        let coords: Vec<(i32, i32, i32)> = plan.cells.iter().map(|cell| (cell.0, cell.1, cell.2)).collect();
        for cell in &mut plan.cells {
            if cell.5 == 0 {
                continue;
            }
            let (dx, dz) = turn_delta(cell.5);
            let alt = (cell.0 + dx, cell.1, cell.2 + dz);
            let ok = self.spot_free(alt.0, alt.1, alt.2, taken, reserved) && !coords.contains(&alt);
            if !ok {
                cell.5 = 0;
            }
            if cell.5 != 0 {
                reserved.push(alt);
            }
        }
        for cell in &plan.cells {
            taken.push((cell.0, cell.1, cell.2));
            // Keep a one-cell gap so neighbouring animals never merge into one blob.
            for (dx, dz) in [(1, 0), (-1, 0), (0, 1), (0, -1)] {
                taken.push((cell.0 + dx, cell.1, cell.2 + dz));
            }
        }
        Some(plan)
    }

    /// Stands a fox on the lead island or a rabbit on a smaller one, wherever its whole footprint is clear grass.
    fn plan_walker(
        &self,
        ix: usize,
        hx: f32,
        hz: f32,
        seed: i32,
        taken: &[(i32, i32, i32)],
        reserved: &[(i32, i32, i32)],
    ) -> Option<CritterPlan> {
        let (role, shape): (Role, &[(i32, i32, i32, u8)]) =
            if ix == 0 { (Role::Fox, &FOX) } else { (Role::Rabbit, &RABBIT) };
        let base = (NX / 2 + hx.round() as i32, NZ / 2 + hz.round() as i32);
        (0..160).find_map(|attempt| {
            let (angle, radius) = if ix == 0 {
                (1.9 + h3(seed, attempt, 3) * 0.9, 9.5 + h3(seed, attempt, 4) * 3.0)
            } else {
                (hz.atan2(hx) + 4.65 + h3(seed, attempt, 3) * 0.8, 3.95 + h3(seed, attempt, 4) * 0.45)
            };
            let (cx, cz) = ((angle.cos() * radius).round() as i32, (angle.sin() * radius).round() as i32);
            // Side-on to the resting camera, where a shape this small is easiest to read.
            let turned = if h3(seed, attempt, 41) < 0.5 { 0 } else { 2 };
            let (mut supports, mut cells) = (Vec::new(), Vec::new());
            for (dx, level, dz, pick) in shape {
                let (rx, rz) = rot_cell(*dx, *dz, turned);
                let (x, y, z) = (base.0 + cx + rx, OY + level, base.1 + cz + rz);
                let grass = self.cube_at(x, OY - 1, z).is_some_and(|cube| cube.role == Role::Grass);
                if !grass || !flower_space(x, z) || !self.spot_free(x, y, z, taken, reserved) {
                    return None;
                }
                supports.push((x, OY - 1, z, Role::Grass));
                cells.push((x, y, z, role, *pick, 0));
            }
            if role == Role::Fox {
                // The tip of the tail, which comes last, swishes.
                let (dx, dz) = rot_cell(0, 1, turned);
                cells.last_mut()?.5 = turn_code(dx, dz);
            }
            Some(CritterPlan { limb: ix, cells, supports })
        })
    }

    fn plan_turtle(
        &self,
        ix: usize,
        hx: f32,
        hz: f32,
        seed: i32,
        taken: &[(i32, i32, i32)],
        reserved: &[(i32, i32, i32)],
    ) -> Option<CritterPlan> {
        let base = (NX / 2 + hx.round() as i32, NZ / 2 + hz.round() as i32);
        let tangent = water::POND.0.atan2(-water::POND.1);
        for attempt in 0..96 {
            let ang = tangent + (h3(seed, attempt, 53) - 0.5) * 0.4;
            let dist = 7.4 + h3(seed, attempt, 55) * 0.7;
            let (ux, uz) = (ang.cos(), ang.sin());
            let cx = (water::POND.0 + ux * dist).round() as i32;
            let cz = (water::POND.1 + uz * dist).round() as i32;
            let (hdx, hdz) = if ux.abs() >= uz.abs() { (-ux.signum() as i32, 0) } else { (0, -uz.signum() as i32) };
            let (mut supports, mut cells) = (Vec::new(), Vec::new());
            let mut ok = true;
            for dz in -1..=1 {
                for dx in -1..=1 {
                    let (ax, az) = column_sample(base, cx, cz, dx, dz);
                    if self.cube_at(ax, OY - 1, az).is_none_or(|cube| cube.role != Role::Grass) || !flower_space(ax, az)
                    {
                        ok = false;
                        break;
                    }
                    supports.push((ax, OY - 1, az, Role::Grass));
                    let center = dx == 0 && dz == 0;
                    let pick = if ((dx + dz) & 1) == 0 { 0 } else { 1 };
                    if !self.spot_free(ax, OY, az, taken, reserved) {
                        ok = false;
                        break;
                    }
                    cells.push((ax, OY, az, Role::Turtle, pick, 0));
                    if center {
                        if !self.spot_free(ax, OY + 1, az, taken, reserved) {
                            ok = false;
                            break;
                        }
                        cells.push((ax, OY + 1, az, Role::Turtle, 0, 0));
                    }
                }
                if !ok {
                    break;
                }
            }
            if !ok {
                continue;
            }
            let (ax, az) = column_sample(base, cx, cz, hdx * 2, hdz * 2);
            if self.cube_at(ax, OY - 1, az).is_none_or(|cube| cube.role != Role::Grass)
                || !flower_space(ax, az)
                || !self.spot_free(ax, OY, az, taken, reserved)
            {
                continue;
            }
            supports.push((ax, OY - 1, az, Role::Grass));
            cells.push((ax, OY, az, Role::Turtle, 2, 0));
            return Some(CritterPlan { limb: ix, cells, supports });
        }
        None
    }

    fn plan_bird(
        &self,
        ix: usize,
        hx: f32,
        hz: f32,
        seed: i32,
        taken: &[(i32, i32, i32)],
        reserved: &[(i32, i32, i32)],
    ) -> Option<CritterPlan> {
        const COLS: [(i32, i32, &[u8]); 3] = [(0, 0, &[2]), (1, 0, &[0, 0]), (2, 0, &[0, 0, 0])];
        let base = (NX / 2 + hx.round() as i32, NZ / 2 + hz.round() as i32);
        let mut best: Option<(f32, i32, i32, i32, bool)> = None;
        for wood in &self.all {
            if wood.role != Role::Wood || wood.bridge || wood.limb != limb_id(ix) {
                continue;
            }
            let (tx, ty, tz) = (wood.x as i32, wood.y as i32, wood.z as i32);
            let lx = tx - base.0;
            let lz = tz - base.1;
            let reach = if ix == 0 { 2.5 } else { 1.6 };
            if (lx as f32).hypot(lz as f32) < reach {
                continue;
            }
            for along_z in [false, true] {
                let (sx, sz) = if along_z { (0, 1) } else { (1, 0) };
                let mut patch = true;
                for step in 0..3 {
                    let (px, pz) = (tx + sx * step, tz + sz * step);
                    if self
                        .cube_at(px, ty, pz)
                        .is_none_or(|cube| cube.role != Role::Wood || cube.bridge || cube.limb != wood.limb)
                    {
                        patch = false;
                    }
                }
                if !patch {
                    continue;
                }
                let mut ok = true;
                for (dx, dz, picks) in COLS {
                    let (col_x, col_z) = if along_z { (dz, dx) } else { (dx, dz) };
                    for level in 0..picks.len() {
                        if !self.tree_spot_free(tx + col_x, ty + 1 + level as i32, tz + col_z, taken, reserved) {
                            ok = false;
                        }
                    }
                }
                if !ok {
                    continue;
                }
                let score = h3(tx * 13 + seed, ty * 7 + 3 + along_z as i32, tz * 11 - seed);
                if best.is_none_or(|(old, ..)| score > old) {
                    best = Some((score, tx, ty, tz, along_z));
                }
            }
        }
        let (_, tx, ty, tz, along_z) = best?;
        let (sx, sz) = if along_z { (0, 1) } else { (1, 0) };
        let mut supports = Vec::new();
        let mut cells = Vec::new();
        for (dx, dz, picks) in COLS {
            let (col_x, col_z) = if along_z { (dz, dx) } else { (dx, dz) };
            supports.push((tx + col_x, ty, tz + col_z, Role::Wood));
            for (level, pick) in picks.iter().enumerate() {
                cells.push((tx + col_x, ty + 1 + level as i32, tz + col_z, Role::Bird, *pick, 0));
            }
        }
        let beak = (tx + sx * 3, ty + 3, tz + sz * 3);
        if self.tree_spot_free(beak.0, beak.1, beak.2, taken, reserved) {
            cells.push((beak.0, beak.1, beak.2, Role::Bird, 1, 0));
        }
        Some(CritterPlan { limb: ix, cells, supports })
    }

    fn plan_fish(
        &self,
        ix: usize,
        hx: f32,
        hz: f32,
        seed: i32,
        taken: &[(i32, i32, i32)],
        reserved: &[(i32, i32, i32)],
    ) -> Option<CritterPlan> {
        if ix != 0 {
            return None;
        }
        let base = (NX / 2 + hx.round() as i32, NZ / 2 + hz.round() as i32);
        for attempt in 0..64 {
            let ang = h3(seed, attempt, 71) * TAU;
            let rad = 0.6 + h3(seed, attempt, 73) * 2.0;
            let lx = (water::POND.0 + ang.cos() * rad).round() as i32;
            let lz = (water::POND.1 + ang.sin() * rad).round() as i32;
            let (ax, az) = (base.0 + lx, base.1 + lz);
            if self.cube_at(ax, OY - 1, az).is_none_or(|cube| cube.role != Role::Water) {
                continue;
            }
            let dirs = [(1, 0), (-1, 0), (0, 1), (0, -1)];
            let start = (h3(seed, attempt, 79) * 4.0) as usize & 3;
            for k in 0..4 {
                let (dx, dz) = dirs[(start + k) & 3];
                let (nx, nz) = (ax + dx, az + dz);
                if self.cube_at(nx, OY - 1, nz).is_none_or(|cube| cube.role != Role::Water) {
                    continue;
                }
                if !self.spot_free(ax, OY, az, taken, reserved) || !self.spot_free(nx, OY, nz, taken, reserved) {
                    continue;
                }
                let supports = vec![(ax, OY - 1, az, Role::Water), (nx, OY - 1, nz, Role::Water)];
                let cells = vec![(ax, OY, az, Role::Fish, 0, turn_code(dx, dz))];
                return Some(CritterPlan { limb: ix, cells, supports });
            }
        }
        None
    }

    fn place_animals(&mut self, plans: &[CritterPlan]) {
        for plan in plans {
            let supports_ok = plan.supports.iter().all(|(x, y, z, role)| {
                self.cube_at(*x, *y, *z)
                    .is_some_and(|cube| cube.role == *role && (*role != Role::Grass || cube.flower == 0))
            });
            if !supports_ok {
                continue;
            }
            if plan.cells.iter().any(|cell| !self.cell_free(cell.0, cell.1, cell.2)) {
                continue;
            }
            for cell in &plan.cells {
                let mut turn = cell.5;
                if turn != 0 {
                    let (dx, dz) = turn_delta(turn);
                    if !self.cell_free(cell.0 + dx, cell.1, cell.2 + dz) {
                        turn = 0;
                    }
                }
                self.set_cube(Cube {
                    x: as_u8(cell.0),
                    y: as_u8(cell.1),
                    z: as_u8(cell.2),
                    limb: limb_id(plan.limb),
                    leaf: NO_LEAF,
                    role: cell.3,
                    pick: cell.4,
                    born: -100_000.0,
                    prio: 2,
                    ready: true,
                    flower: 0,
                    bridge: false,
                    turn,
                });
            }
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
    let ends = cubes.iter().filter(|cube| !cube.role.is_animal()).fold((0.0f32, NY, 0), |(reach, low, high), cube| {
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
        self.sync_with(tree, shape, self.animals);
        if tree.limbs.is_empty() || self.cubes.is_empty() {
            self.facets_buf.clear();
            return VoxelFrame { facets: &self.facets_buf, moving: false, alive: false };
        }
        let view = View::new(camera);
        self.sort_cubes(&view);
        let (mut moving, fresh) = self.pass_sizes(now, motion);
        moving |= motion && tree.bloom.is_some_and(|at| (0.0..BLOOMS).contains(&(now - at)));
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
        // No two cubes share a cell, so no two share a key.
        let along = |sign: i32, at: u8| ((sign * at as i32 + 256) as u32) & 0x1ff;
        self.cubes.sort_unstable_by_key(|cube| along(sy, cube.y) << 18 | along(sx, cube.x) << 9 | along(sz, cube.z));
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
                self.occ[cell(cube.x as i32, cube.y as i32, cube.z as i32)] = if cube.role.is_animal() { 2 } else { 1 };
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
        let animate = motion
            && (0..tree.limbs.len()).any(|ix| {
                self.built.shown.get(ix).copied().unwrap_or(false) && tree.limbs[ix].state == Growth::Growing
            });
        for ix in 0..self.cubes.len() {
            let cube = self.cubes[ix];
            if cube.turn != 0 && animal_shift(&cube, now, animate).is_some() {
                continue;
            }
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
            let animal = cube.role.is_animal();
            let clear = |value: u8| if animal { value == 0 } else { value != 1 };
            let fx = clear(self.occ.get((k as i32 + sx) as usize).copied().unwrap_or(0));
            let fy = clear(self.occ.get((k as i32 + sy * NX) as usize).copied().unwrap_or(0));
            let fz = clear(self.occ.get((k as i32 + sz * NX * NY) as usize).copied().unwrap_or(0));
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
                    island: !cube.bridge && !cube.role.is_animal(),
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
            let mut flower = |at: V2, size: f32, pick: u8, light: f32| {
                let (fa, fb, fc) = (va * size, vb * size, vc * size);
                push(&mut self.facets_buf, quad(at + fa * sx as f32, fb, fc), 1, Role::Flower, pick, light);
                push(&mut self.facets_buf, quad(at + fc * sz as f32, fa, fb), 2, Role::Flower, pick, light);
                push(&mut self.facets_buf, quad(at + fb * sy as f32, fa, fc), 0, Role::Flower, pick, light);
            };
            if cube.flower > 0 && fy {
                flower(centre + view.ey * 0.72, 0.45, cube.flower - 1, 1.0);
            }
            if let Some(at) = tree.bloom
                && let Some((pick, wait)) = blossom(&cube)
            {
                let open = match motion {
                    true => sprout((now - at - wait) / 0.5),
                    false => f32::from(u8::from(now >= at)),
                };
                // It sits on a face the viewer sees, so that it covers nothing but its own cube.
                let side = match (fy, fx) {
                    (true, _) => view.ey * sy as f32,
                    (_, true) => view.ex * sx as f32,
                    _ => view.ez * sz as f32,
                };
                if open > 0.05 {
                    flower(centre + side * 0.7, 0.6 * open, pick, PALE);
                }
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
        let animate = motion
            && (0..tree.limbs.len()).any(|ix| {
                self.built.shown.get(ix).copied().unwrap_or(false) && tree.limbs[ix].state == Growth::Growing
            });
        if animate {
            for cube in &self.built.movers {
                let Some((dx, dz)) = animal_shift(cube, now, animate) else { continue };
                let gx = cube.x as f32 + dx as f32;
                let gz = cube.z as f32 + dz as f32;
                out.push(DynCube {
                    key: (view.sy * cube.y as i32, view.sx * gx as i32, view.sz * gz as i32),
                    centre: view.origin + view.ex * gx + view.ey * cube.y as f32 + view.ez * gz,
                    half: 0.5 + 0.035,
                    pick: cube.pick,
                    role: cube.role,
                    limb: cube.limb,
                });
            }
        }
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
            role: Role::Signal,
            limb: limb_id(ix),
        }
    }

    fn draw_dyn(&mut self, d: DynCube, view: &View) {
        let (va, vb, vc) = (view.ex * d.half, view.ey * d.half, view.ez * d.half);
        let mut push = |corners: [V2; 4], face: u8| {
            self.facets_buf.push(Facet {
                corners,
                tone: Tone { role: d.role, pick: d.pick, face, glow: 1.0 },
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
    use crate::tree::{LeafInput, LimbInput};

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

    #[test]
    fn a_step_added_to_a_standing_grove_gives_the_same_picture_as_a_new_one() {
        let limb = |ix: usize| LimbInput {
            id: format!("ses_{ix}"),
            parent: (ix > 0).then_some(0),
            born: -20.0,
            ended: None,
            state: Growth::Growing,
        };
        let leaf = |ix: usize| LeafInput {
            key: format!("call_{ix}"),
            limb: ix % 4,
            role: Role::Read,
            born: ix as f32 * 0.1,
            failed: false,
            live: false,
        };
        let limbs: Vec<_> = (0..4).map(limb).collect();
        let mut camera = Camera::new(crate::math::v3(0.0, 2.0, 0.0), 90.0);
        camera.viewport = v2(900.0, 700.0);
        let mut standing = Voxels::default();
        // More steps, then fewer, as when the user looks at an earlier moment.
        for count in [0, 1, 30, 120, 121, 40, 0, 121] {
            let leaves: Vec<_> = (0..count).map(leaf).collect();
            let mut tree = Tree::new(-90.0);
            tree.sync(&limbs, &leaves);
            standing.sync_with(&tree, Shape::Banyan, true);
            let mut fresh = Voxels::default();
            fresh.sync_with(&tree, Shape::Banyan, true);
            let seen = |voxels: &mut Voxels| {
                format!("{:?}", voxels.facets(&tree, Shape::Banyan, 20.0, &camera, false, 1.0).facets)
            };
            assert!(seen(&mut standing) == seen(&mut fresh), "{count} steps");
        }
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
    fn a_finished_tree_blossoms_from_the_middle_and_then_rests() {
        let mut tree = grove(&[Growth::Resting, Growth::Done, Growth::Done]);
        let mut camera = Camera::new(crate::math::v3(0.0, 2.0, 0.0), 90.0);
        camera.viewport = v2(900.0, 700.0);
        let mut voxels = Voxels::default();
        let mut flowers = |tree: &Tree, now: f32, motion: bool| {
            let frame = voxels.facets(tree, Shape::Banyan, now, &camera, motion, 1.0);
            (frame.facets.iter().filter(|facet| facet.tone.role == Role::Flower).count(), frame.moving)
        };
        let (bare, _) = flowers(&tree, 200.0, true);
        tree.bloom(Some(100.0));
        assert_eq!(flowers(&tree, 99.0, true), (bare, false), "nothing opens before the work is done");
        let (some, opening) = flowers(&tree, 101.0, true);
        let (all, moving) = flowers(&tree, 100.1 + BLOOMS, true);
        assert!(bare < some && some < all, "{bare} {some} {all}");
        assert!(opening && !moving, "it draws while they open, and then no more");
        // Without motion they are all there at once, and still not before their time.
        assert_eq!(flowers(&tree, 100.0, false).0, all);
        assert_eq!(flowers(&tree, 99.0, false).0, bare);
        tree.bloom(None);
        assert_eq!(flowers(&tree, 200.0, true).0, bare);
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

    type AnimalPart = (i32, i32, i32, Role);

    fn animal_components(voxels: &Voxels) -> Vec<(usize, Vec<AnimalPart>)> {
        use std::collections::{HashMap, HashSet};
        let cells: HashMap<(i32, i32, i32), (usize, Role)> = voxels
            .all
            .iter()
            .filter(|c| c.role.is_animal())
            .map(|c| ((c.x as i32, c.y as i32, c.z as i32), (c.limb as usize, c.role)))
            .collect();
        let mut seen = HashSet::new();
        let mut out = Vec::new();
        for &at in cells.keys() {
            if !seen.insert(at) {
                continue;
            }
            let mut queue = vec![at];
            let mut part = Vec::new();
            while let Some((x, y, z)) = queue.pop() {
                let (_, role) = cells[&(x, y, z)];
                part.push((x, y, z, role));
                for (dx, dy, dz) in [(1, 0, 0), (-1, 0, 0), (0, 1, 0), (0, -1, 0), (0, 0, 1), (0, 0, -1)] {
                    let next = (x + dx, y + dy, z + dz);
                    if cells.contains_key(&next) && seen.insert(next) {
                        queue.push(next);
                    }
                }
            }
            out.push((cells[&at].0, part));
        }
        out
    }

    #[test]
    fn animals_rest_and_stay_clear_of_work() {
        for shape in [Shape::Banyan, Shape::Layered] {
            for subs in [0usize, 1, 4, 12] {
                let mut states = vec![Growth::Growing];
                let kinds = [Growth::Growing, Growth::Done, Growth::Waiting, Growth::Failed, Growth::Resting];
                states.extend((0..subs).map(|ix| kinds[ix % kinds.len()]));
                let tree = grove(&states);
                let mut voxels = Voxels::default();
                voxels.sync_with(&tree, shape, true);
                let components = animal_components(&voxels);
                let lead = components.iter().filter(|(limb, _)| *limb == 0).count();
                assert_eq!(lead, 4, "{shape:?} {subs}");
                for (limb, part) in &components {
                    if *limb > 0 {
                        assert_eq!(
                            components.iter().filter(|(one, _)| one == limb).count(),
                            1,
                            "{shape:?} {subs} limb {limb} has more than one animal"
                        );
                    }
                    if part.iter().any(|cell| cell.3 == Role::Fish) {
                        assert_eq!(part.len(), 1, "{shape:?} {subs} fish is one cube");
                    } else {
                        assert!((6..=20).contains(&part.len()), "{shape:?} {subs} animal has {} cubes", part.len());
                    }
                }
                for cube in voxels.all.iter().filter(|c| c.role.is_animal()) {
                    let (x, y, z) = (cube.x as i32, cube.y as i32, cube.z as i32);
                    // Heads and tails reach out, held by the rest of the animal.
                    let Some(support) = voxels.cube_at(x, y - 1, z) else { continue };
                    assert!(!support.bridge, "{shape:?} animal rests on a bridge");
                    if support.role.is_animal() {
                        assert_eq!(support.limb, cube.limb, "animals of two islands touch");
                        continue;
                    }
                    assert!(
                        matches!(support.role, Role::Grass | Role::Wood | Role::Water),
                        "{shape:?} animal stands on {:?}",
                        support.role
                    );
                    assert!(support.flower == 0, "animal overlaps a flower");
                }
                let animal_cells: std::collections::HashSet<_> =
                    voxels.all.iter().filter(|c| c.role.is_animal()).map(|c| (c.x, c.y, c.z)).collect();
                for cube in &voxels.all {
                    if cube.role.is_animal() {
                        continue;
                    }
                    assert!(
                        !animal_cells.contains(&(cube.x, cube.y, cube.z)),
                        "{shape:?} animal shares a cell with {:?}",
                        cube.role
                    );
                }
            }
        }
    }

    #[test]
    fn animals_keep_their_places_when_the_tree_grows() {
        for shape in [Shape::Banyan, Shape::Layered] {
            let states = vec![Growth::Growing; 5];
            let before = grove(&states);
            let mut voxels = Voxels::default();
            voxels.sync_with(&before, shape, true);
            let first: Vec<(u16, Role, u8, u8, u8)> =
                voxels.all.iter().filter(|c| c.role.is_animal()).map(|c| (c.limb, c.role, c.x, c.y, c.z)).collect();
            let calls: Vec<LeafInput> = (0..80)
                .map(|ix| LeafInput {
                    key: format!("call_{ix}"),
                    limb: ix % 5,
                    role: Role::Edit,
                    born: -10.0 + ix as f32 * 0.01,
                    failed: false,
                    live: false,
                })
                .collect();
            let mut grown_tree = Tree::new(-90.0);
            let limbs: Vec<LimbInput> = (0..5)
                .map(|ix| LimbInput {
                    id: format!("ses_{ix}"),
                    parent: (ix > 0).then_some(0),
                    born: -20.0,
                    ended: None,
                    state: Growth::Growing,
                })
                .collect();
            grown_tree.sync(&limbs, &calls);
            let mut grown = Voxels::default();
            grown.sync_with(&grown_tree, shape, true);
            let second: Vec<(u16, Role, u8, u8, u8)> =
                grown.all.iter().filter(|c| c.role.is_animal()).map(|c| (c.limb, c.role, c.x, c.y, c.z)).collect();
            for cell in &second {
                assert!(first.contains(cell), "{shape:?} animal moved to {cell:?}");
            }
        }
    }

    #[test]
    fn animals_only_move_while_agents_work() {
        let mut camera = Camera::new(v3(0.0, 2.4, 0.0), 60.0);
        camera.viewport = v2(1200.0, 800.0);
        camera.yaw.snap(RESTING.0);
        camera.pitch.snap(RESTING.1);
        let signature = |tree: &Tree, voxels: &mut Voxels, now: f32, motion: bool| {
            voxels.facets(tree, Shape::Banyan, now, &camera, motion, 1.0);
            let mut out: Vec<(u8, u8, [u32; 4])> = voxels
                .drawn()
                .iter()
                .filter(|facet| facet.tone.role.is_animal())
                .map(|facet| {
                    (
                        facet.tone.role as u8,
                        facet.tone.pick,
                        facet.corners.map(|corner| corner.x.to_bits() ^ corner.y.to_bits().rotate_left(7)),
                    )
                })
                .collect();
            out.sort();
            out
        };
        let working = grove(&[Growth::Growing, Growth::Growing]);
        let mut voxels = Voxels::default();
        voxels.sync_with(&working, Shape::Banyan, true);
        let still = signature(&working, &mut voxels, 0.0, true);
        assert_ne!(still, signature(&working, &mut voxels, 8.0, true), "animals move while working");
        assert_eq!(still, signature(&working, &mut voxels, 8.0, false), "motion off keeps animals still");
        let idle = grove(&[Growth::Done, Growth::Done]);
        let mut voxels = Voxels::default();
        voxels.sync_with(&idle, Shape::Banyan, true);
        let still = signature(&idle, &mut voxels, 0.0, true);
        assert_eq!(still, signature(&idle, &mut voxels, 8.0, true), "idle animals stay still");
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
