//! The banyan as a grid of cubes, built around the curves in [`super::shape`].
//!
//! The grid is rebuilt only when the tree changes. Per frame we only
//! re-project the cubes, so `facets` is a flat loop over reused buffers.

use super::habit::on_grid;
use super::look::{Hue, Look, Season, Species};
use super::shape::{Leaf, Limb, Tree};
use super::{Growth, Role};
use crate::anim::sprout;
use crate::camera::Camera;
use crate::math::{Rng, V2, V3, bezier, v2, v3};

/// Side of a cube in world units.
pub(super) const SIDE: f32 = 0.145;
const S: f32 = SIDE;
pub(super) const NX: i32 = 84;
const NY: i32 = 56;
pub(super) const NZ: i32 = 84;
pub(super) const OY: i32 = 8;
const GRID: usize = (NX * NY * NZ) as usize;
pub(super) const NO_LEAF: u32 = u32::MAX;
/// How many times wider than tall a banyan's rounds of foliage are.
const SQUASH: f32 = 1.25;
/// The camera at rest looks at a corner of the grid, a little from above.
const YAW: f32 = 0.62;
const PITCH: f32 = 0.2;
const SCALE: f32 = 0.9;
pub(super) const GROUND: u16 = u16::MAX;
pub(super) const TOP_LIGHT: f32 = 1.18;

/// A palette role with light and distance applied on top.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Tone {
    pub role: Role,
    /// 1 is the role's own colour; below darkens, above lightens.
    pub light: f32,
    /// 0 is in front, 1 has faded into the background.
    pub haze: f32,
}

/// One visible cube face, ready to paint. Corners in order around the face, in pixels.
#[derive(Clone, Copy, Debug)]
pub struct Facet {
    pub corners: [V2; 4],
    pub tone: Tone,
    /// Limb index, or u16::MAX for ground.
    pub limb: u16,
    /// Index into tree.leaves for tool calls.
    pub leaf: Option<u32>,
}

/// Faces for one moment, back to front.
pub struct VoxelFrame<'a> {
    pub facets: &'a [Facet],
    pub moving: bool,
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
pub(super) struct Cube {
    pub x: u8,
    pub y: u8,
    pub z: u8,
    pub limb: u16,
    pub leaf: u32,
    pub role: Role,
    pub born: f32,
    pub shade: f32,
    pub along: f32,
    pub phase: f32,
    pub ready: bool,
    pub tip: bool,
    pub prio: u8,
    /// Painted instead of the role's own colour.
    pub hue: Option<Hue>,
    /// Snow lies on it.
    pub cap: bool,
}

/// One round of foliage, for placing tool calls on it.
#[derive(Clone, Copy)]
struct Tip {
    centre: V3,
    radius: f32,
    /// How many times wider than tall.
    flat: f32,
}

/// What the grid was built from: each limb's id, birth, end and state, every tool call and the look.
#[derive(Default, PartialEq)]
struct Source {
    limbs: Vec<(String, f32, Option<f32>, Growth)>,
    calls: Vec<Leaf>,
    look: Look,
}

pub(super) const fn cell(x: i32, y: i32, z: i32) -> usize {
    (x + NX * (y + NY * z)) as usize
}

pub(super) const fn inb(x: i32, y: i32, z: i32) -> bool {
    x > 0 && y > 0 && z > 0 && x < NX - 1 && y < NY - 1 && z < NZ - 1
}

/// JS Math.round: halves go toward +infinity.
fn round_js(v: f32) -> f32 {
    (v + 0.5).floor()
}

fn q(p: V3) -> (i32, i32, i32) {
    (round_js(p.x / S) as i32 + NX / 2, round_js(p.y / S) as i32 + OY, round_js(p.z / S) as i32 + NZ / 2)
}

pub(super) fn hash3(x: i32, y: i32, z: i32) -> u32 {
    (x as u32).wrapping_mul(73856093) ^ (y as u32).wrapping_mul(19349663) ^ (z as u32).wrapping_mul(83492791)
}

/// A hash as 0 to 1.
pub(super) fn share(hash: u32) -> f32 {
    // The low bits of `hash3` follow the coordinates; the mix breaks that up.
    let mixed = (hash ^ (hash >> 15)).wrapping_mul(0x2c1b_3c6d);
    ((mixed ^ (mixed >> 12)) & 0xffff) as f32 / 65536.0
}

fn bark(species: Species, y: i32, own: f32) -> Option<Hue> {
    match species {
        Species::Birch if own < 0.16 => Some(Hue::BarkMark),
        Species::Birch => Some(Hue::PaleBark),
        Species::Palm if y % 3 == 0 => Some(Hue::BarkMark),
        _ => None,
    }
}

fn clean(v: f32, fallback: f32) -> f32 {
    if v.is_finite() { v } else { fallback }
}

fn limb_id(ix: usize) -> u16 {
    u16::try_from(ix).unwrap_or(GROUND)
}

/// Grid coordinates outside the byte range become a value the bounds check
/// in set_cube always rejects, instead of wrapping back into the grid.
fn as_u8(v: i32) -> u8 {
    u8::try_from(v).unwrap_or(u8::MAX)
}

/// A voxel build of one tree. Sync it when the tree changes, then ask for
/// facets per frame.
pub struct Voxels {
    cubes: Vec<Cube>,
    pub(super) all: Vec<Cube>,
    pub(super) index: Vec<i32>,
    occ: Vec<u8>,
    facets_buf: Vec<Facet>,
    sizes: Vec<f32>,
    built: Source,
    order: (i8, i8, i8),
    rebuild_at: Option<f32>,
    ripple_span: f32,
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
            built: Source::default(),
            order: (0, 0, 0),
            rebuild_at: None,
            ripple_span: 0.0,
        }
    }
}

impl Voxels {
    /// Rebuilds the grid when the tree changed. Cheap when nothing changed.
    pub fn sync(&mut self, tree: &Tree) {
        if !self.matches(tree) {
            self.build(tree);
        }
    }

    /// Restarts the build-up animation (cubes pop in from the ground up).
    pub fn rebuild(&mut self, now: f32) {
        self.rebuild_at = Some(clean(now, 0.0));
    }

    fn matches(&self, tree: &Tree) -> bool {
        self.built.look == tree.look
            && self.built.calls == tree.leaves
            && self.built.limbs.len() == tree.limbs.len()
            && self.built.limbs.iter().zip(&tree.limbs).all(|((id, born, ended, state), limb)| {
                *id == limb.id && *born == limb.born && *ended == limb.ended && *state == limb.state
            })
    }
}

impl Voxels {
    fn build(&mut self, tree: &Tree) {
        // New cubes come out unsorted; forget the last painter signs so the
        // next facets() call sorts them even at the same angles.
        self.order = (0, 0, 0);
        self.all.clear();
        self.cubes.clear();
        self.ripple_span = 0.0;
        if self.index.len() != GRID {
            self.index.resize(GRID, -1);
        } else {
            self.index.fill(-1);
        }
        if tree.limbs.is_empty() {
            self.built = source(tree);
            return;
        }
        if self.rebuild_at.is_none() {
            // Opening build-up runs from when the session opened, unless the
            // caller restarts it with rebuild() (e.g. toggling the style on).
            self.rebuild_at = Some(clean(tree.opened, 0.0));
        }
        self.wood(tree);
        self.roots(tree);
        let tips = self.clumps(tree);
        self.calls(tree, &tips);
        self.land(tree);
        self.repair_calls(tree, &tips);
        if tree.look != Look::default() {
            self.dress(tree.look);
        }
        self.finish(tree);
    }

    fn finish(&mut self, tree: &Tree) {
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
        self.built = source(tree);
    }

    /// Thins the foliage and gives every cube the colour its species and season want.
    fn dress(&mut self, look: Look) {
        if look.leafy() < 1.0 {
            self.thin(look.leafy());
        }
        let winter = look.season == Season::Winter;
        for ix in 0..self.all.len() {
            let cube = self.all[ix];
            if cube.leaf != NO_LEAF {
                continue;
            }
            let (x, y, z) = (cube.x as i32, cube.y as i32, cube.z as i32);
            let own = share(hash3(x, y, z));
            let hue = match cube.role {
                Role::Foliage if cube.limb != GROUND => look.leaf(share(hash3(x / 3, y / 3, z / 3)), own),
                Role::Wood => bark(look.species, y, own),
                _ => cube.hue,
            };
            let holds = if cube.limb == GROUND { 0.94 } else { 0.72 };
            let bare = matches!(hue, Some(Hue::Water | Hue::WaterDeep | Hue::Gold | Hue::Orange | Hue::Rust));
            let cap = winter && !bare && own < holds && self.cell_free(x, y + 1, z);
            let cube = &mut self.all[ix];
            (cube.hue, cube.cap) = (hue, cap);
        }
    }

    /// Drops foliage in small patches. What a tool call sits on stays, so no call hangs in the air.
    fn thin(&mut self, keep: f32) {
        let beside_call = |x: i32, y: i32, z: i32| {
            [[1, 0, 0], [-1, 0, 0], [0, 1, 0], [0, -1, 0], [0, 0, 1], [0, 0, -1]].iter().any(|[dx, dy, dz]| {
                let slot = self.index.get(cell(x + dx, y + dy, z + dz)).copied().unwrap_or(-1);
                usize::try_from(slot).is_ok_and(|slot| self.all[slot].leaf != NO_LEAF)
            })
        };
        let mut left = Vec::with_capacity(self.all.len());
        for cube in &self.all {
            let (x, y, z) = (cube.x as i32, cube.y as i32, cube.z as i32);
            let chance = share(hash3(x / 2, y / 2, z / 2)) * 0.6 + share(hash3(x, y, z)) * 0.4;
            // The mean of two draws is rarely near its ends; this brings the share dropped back to what was asked.
            let chance = (0.5 + (chance - 0.5) * 1.35).clamp(0.0, 0.999);
            if cube.prio != 1 || chance < keep || beside_call(x, y, z) {
                left.push(*cube);
            }
        }
        self.index.fill(-1);
        for (slot, cube) in left.iter().enumerate() {
            self.index[cell(cube.x as i32, cube.y as i32, cube.z as i32)] = slot as i32;
        }
        self.all = left;
    }

    fn exposed(&self, cube: Cube) -> bool {
        let (x, y, z) = (cube.x as i32, cube.y as i32, cube.z as i32);
        [[1, 0, 0], [-1, 0, 0], [0, 1, 0], [0, -1, 0], [0, 0, 1], [0, 0, -1]]
            .iter()
            .any(|[dx, dy, dz]| self.cell_free(x + dx, y + dy, z + dz))
    }

    pub(super) fn set_cube(&mut self, cube: Cube) {
        let (x, y, z) = (cube.x as i32, cube.y as i32, cube.z as i32);
        if !inb(x, y, z) {
            return;
        }
        let k = cell(x, y, z);
        let slot = self.index[k];
        if slot >= 0 {
            let old = &self.all[slot as usize];
            // Higher priority wins; on a tie the earlier birth keeps the cell,
            // so a later limb never recolours an equal cube it merely overlaps.
            if old.prio > cube.prio || (old.prio == cube.prio && old.born <= cube.born) {
                return;
            }
            self.all[slot as usize] = cube;
            return;
        }
        self.index[k] = self.all.len() as i32;
        self.all.push(cube);
    }
}

impl Voxels {
    fn wood(&mut self, tree: &Tree) {
        for (ix, limb) in tree.limbs.iter().enumerate() {
            let trunk = limb.parent.is_none();
            let factor = if trunk { 1.1 } else { 1.0 };
            let born = limb.born;
            let id = limb_id(ix);
            self.tube(
                limb.curve,
                |u| limb.half_width(u) * factor,
                move |u| if trunk { born - 1.0 + u } else { born + u * 1.5 },
                id,
                true,
            );
            for twig in &limb.twigs {
                let from = twig.from;
                let start = if trunk { born - 0.2 } else { born + 0.9 + from };
                self.tube(twig.curve, |_| 0.0, move |u| start + u * 0.5, id, false);
            }
            if limb.depth == 1
                && let (Some(ended), Growth::Done) = (limb.ended, limb.state)
            {
                if matches!(tree.look.species, Species::Pine | Species::Palm) {
                    self.fruit(limb, id, ended);
                    continue;
                }
                // propC from the mockup, centre line only.
                let a = bezier(limb.curve[0], limb.curve[1], limb.curve[2], limb.curve[3], 0.58);
                let b = bezier(limb.curve[0], limb.curve[1], limb.curve[2], limb.curve[3], 0.63);
                let curve =
                    [a, v3(b.x, b.y - 0.1, b.z), v3(limb.prop.x, 0.7, limb.prop.z), v3(limb.prop.x, 0.0, limb.prop.z)];
                self.tube(curve, |_| S * 0.5, move |u| ended + u * 1.5, id, false);
            }
        }
    }

    /// What a finished limb carries where no aerial root would grow: cones or coconuts under it.
    fn fruit(&mut self, limb: &Limb, id: u16, ended: f32) {
        for (step, along) in [0.5, 0.72, 0.94].into_iter().enumerate() {
            let at = on_grid(limb.at(along));
            // Below the foliage around it, so it shows.
            let below = limb
                .puffs
                .iter()
                .filter(|puff| (puff.centre.x - at.x).hypot(puff.centre.z - at.z) < puff.radius)
                .map(|puff| puff.centre.y - puff.radius / puff.flat)
                .fold(at.y, f32::min);
            let from = v3(at.x, below, at.z);
            let to = v3(at.x, below - S * 2.0, at.z);
            let mid = from.lerp(to, 0.5);
            self.tube([from, mid, mid, to], |_| S * 0.5, move |u| ended + step as f32 * 0.4 + u, id, false);
        }
    }

    fn roots(&mut self, tree: &Tree) {
        let (count, long, tall) = match tree.look.species {
            Species::Banyan => (11, 1.0, 1.0),
            Species::Bonsai => (7, 0.55, 0.6),
            Species::Palm => (5, 0.35, 0.3),
            Species::Birch => (5, 0.5, 0.45),
            _ => (7, 0.65, 0.6),
        };
        let Some(trunk) = tree.limbs.first() else { return };
        let born = trunk.born - 1.0;
        let mut rng = Rng::from_text("roots2");
        for ix in 0..count {
            let angle = ix as f32 / count as f32 * std::f32::consts::TAU + rng.unit() * 0.35;
            let reach = (0.75 + rng.unit() * 0.75) * long;
            let top = (0.75 + rng.unit() * 0.5) * tall;
            let d = v3(angle.cos(), 0.0, angle.sin() * 0.8);
            let curve = [
                v3(d.x * 0.02, top, d.z * 0.02),
                v3(d.x * 0.13, top * 0.42, d.z * 0.13),
                v3(d.x * 0.34, 0.045, d.z * 0.34),
                v3(d.x * reach, 0.005, d.z * reach),
            ];
            let w = 0.15 + rng.unit() * 0.05;
            self.tube(curve, |u| w * (1.0 - u) * 0.8, move |_| born, limb_id(0), false);
        }
    }

    fn tube<R, B>(&mut self, curve: [V3; 4], radius: R, born: B, limb: u16, main: bool)
    where
        R: Fn(f32) -> f32,
        B: Fn(f32) -> f32,
    {
        for step in 0..=90 {
            let u = step as f32 / 90.0;
            let p = bezier(curve[0], curve[1], curve[2], curve[3], u);
            let r = radius(u);
            let n = (r / S).ceil() as i32;
            let (a, b, c) = q(p);
            let limit = (r * r).max((S * 0.52) * (S * 0.52));
            for gx in a - n..=a + n {
                for gy in b - n..=b + n {
                    for gz in c - n..=c + n {
                        let dx = (gx - NX / 2) as f32 * S - p.x;
                        let dy = (gy - OY) as f32 * S - p.y;
                        let dz = (gz - NZ / 2) as f32 * S - p.z;
                        if dx * dx + dy * dy + dz * dz <= limit {
                            self.set_cube(Cube {
                                x: as_u8(gx),
                                y: as_u8(gy),
                                z: as_u8(gz),
                                limb,
                                leaf: NO_LEAF,
                                role: Role::Wood,
                                born: born(u),
                                shade: 1.0,
                                along: if main { u } else { -9.0 },
                                phase: 0.0,
                                ready: false,
                                tip: false,
                                prio: 2,
                                hue: None,
                                cap: false,
                            });
                        }
                    }
                }
            }
        }
    }
}

impl Voxels {
    fn clumps(&mut self, tree: &Tree) -> Vec<Vec<Tip>> {
        let mut tips = Vec::with_capacity(tree.limbs.len());
        let crown = tree.look.crown;
        for (ix, limb) in tree.limbs.iter().enumerate() {
            let trunk = limb.parent.is_none();
            if !limb.puffs.is_empty() {
                tips.push(self.puffs(ix, limb));
                continue;
            }
            let mut rng = Rng::from_text(&format!("{}v", limb.id));
            let mut mine = Vec::with_capacity(limb.twigs.len() * 2 + 1);
            for twig in &limb.twigs {
                let k = if trunk { 0.42 + rng.unit() * 0.16 } else { 0.30 + rng.unit() * 0.12 } * crown;
                let end = twig.curve[3];
                let born_end =
                    if trunk { limb.born - 0.1 + twig.from * 0.4 } else { limb.born + 1.0 + twig.from * 0.6 };
                self.clump(ix, end, k, SQUASH, born_end, 0.3 + twig.from * 0.7, true);
                let mid = bezier(twig.curve[0], twig.curve[1], twig.curve[2], twig.curve[3], 0.55);
                let born_mid =
                    if trunk { limb.born - 0.2 + twig.from * 0.4 } else { limb.born + 0.9 + twig.from * 0.6 };
                self.clump(ix, mid, k * 0.8, SQUASH, born_mid, 0.3 + twig.from * 0.5, false);
                mine.push(Tip { centre: end, radius: k, flat: 1.0 });
                mine.push(Tip { centre: mid, radius: k * 0.8, flat: 1.0 });
            }
            if !trunk {
                let r = 0.42 * crown;
                self.clump(ix, limb.curve[3], r, SQUASH, limb.born + 1.5, 1.0, true);
                mine.push(Tip { centre: limb.curve[3], radius: r, flat: 1.0 });
            }
            tips.push(mine);
        }
        tips
    }

    fn puffs(&mut self, ix: usize, limb: &Limb) -> Vec<Tip> {
        let trunk = limb.parent.is_none();
        for puff in &limb.puffs {
            let born = if trunk { limb.born - 0.2 + puff.from * 0.4 } else { limb.born + 0.9 + puff.from * 0.6 };
            self.clump(ix, puff.centre, puff.radius, puff.flat, born, 0.3 + puff.from * 0.7, puff.from > 0.6);
        }
        limb.puffs.iter().map(|puff| Tip { centre: puff.centre, radius: puff.radius, flat: puff.flat }).collect()
    }

    #[allow(clippy::too_many_arguments)]
    fn clump(&mut self, limb: usize, centre: V3, rad: f32, flat: f32, born: f32, along: f32, tip: bool) {
        let n = (rad / S).ceil() as i32;
        let tall = if flat > 1.5 { (rad * 1.05 / flat / S).ceil() as i32 } else { n };
        let (a, b, c) = q(centre);
        let phase = (hash3(a, b, c) % 97) as f32 / 97.0;
        for gx in a - n..=a + n {
            for gy in b - tall..=b + tall {
                for gz in c - n..=c + n {
                    let x = (gx - NX / 2) as f32 * S - centre.x;
                    let y = ((gy - OY) as f32 * S - centre.y) * flat;
                    let z = (gz - NZ / 2) as f32 * S - centre.z;
                    let h = hash3(gx, gy, gz);
                    let k = (h % 97) as f32 / 97.0;
                    let limit = rad * (0.84 + 0.2 * k);
                    if x * x + y * y + z * z >= limit * limit {
                        continue;
                    }
                    let shade = 0.62 + 0.42 * ((y + rad) / (2.0 * rad)).clamp(0.0, 1.0) + k * 0.1;
                    self.set_cube(Cube {
                        x: as_u8(gx),
                        y: as_u8(gy),
                        z: as_u8(gz),
                        limb: limb_id(limb),
                        leaf: NO_LEAF,
                        role: Role::Foliage,
                        born: born + (h % 53) as f32 / 53.0 * 0.7,
                        shade,
                        along,
                        phase,
                        ready: false,
                        tip,
                        prio: 1,
                        hue: None,
                        cap: false,
                    });
                }
            }
        }
    }

    pub(super) fn island(&mut self, tree: &Tree) {
        let mut rng = Rng::from_text("isle");
        let edge_r = 16.0;
        for x in -16..=16 {
            for z in -16..=16 {
                let a = (z as f32).atan2(x as f32);
                let d = (x * x + z * z) as f32;
                let dist = d.sqrt();
                let e = edge_r - 1.5 + (a * 3.0 + 1.0).sin() * 1.1 + (a * 5.0).sin() * 0.8;
                if dist > e {
                    continue;
                }
                let inner = (1.0 - (dist / e).powi(2)) * 5.0 + rng.unit() * 1.2 - 0.4;
                let deep = 1 + round_js(inner).max(0.0) as i32;
                let born = tree.opened - 9.0;
                self.set_cube(grass_cube(x, z, 0.93 + rng.unit() * 0.14, born));
                let last = (deep + 1).min(OY - 1);
                for y in 2..=last {
                    self.set_cube(soil_cube(x, z, y, 0.9 + rng.unit() * 0.2, born));
                }
            }
        }
    }
}

pub(super) fn grass_cube(x: i32, z: i32, shade: f32, born: f32) -> Cube {
    Cube {
        x: (x + NX / 2) as u8,
        y: (OY - 1) as u8,
        z: (z + NZ / 2) as u8,
        limb: GROUND,
        leaf: NO_LEAF,
        role: Role::Grass,
        born,
        shade,
        along: -9.0,
        phase: 0.0,
        ready: true,
        tip: false,
        prio: 0,
        hue: None,
        cap: false,
    }
}

pub(super) fn soil_cube(x: i32, z: i32, y: i32, shade: f32, born: f32) -> Cube {
    Cube {
        x: (x + NX / 2) as u8,
        y: (OY - y) as u8,
        z: (z + NZ / 2) as u8,
        limb: GROUND,
        leaf: NO_LEAF,
        role: Role::Soil,
        born,
        shade,
        along: -9.0,
        phase: 0.0,
        ready: true,
        tip: false,
        prio: 0,
        hue: None,
        cap: false,
    }
}
fn random_dir(rng: &mut Rng) -> V3 {
    let a = rng.unit() * std::f32::consts::TAU;
    let e = rng.unit() * 1.35 - 0.25;
    v3(a.cos() * e.cos(), e.sin() * 0.8, a.sin() * e.cos()).normalized()
}

impl Voxels {
    fn calls(&mut self, tree: &Tree, tips: &[Vec<Tip>]) {
        for (index, leaf) in tree.leaves.iter().enumerate() {
            self.try_place(tree, tips, leaf, index);
        }
    }

    fn tip_for<'a>(tree: &Tree, tips: &'a [Vec<Tip>], leaf: &Leaf) -> Option<&'a Tip> {
        let mine = tips.get(leaf.limb)?;
        let limb = tree.limbs.get(leaf.limb)?;
        let intended = match limb.twigs.get(leaf.twig) {
            Some(twig) => bezier(twig.curve[0], twig.curve[1], twig.curve[2], twig.curve[3], leaf.along) + leaf.offset,
            None => limb.curve[3],
        };
        mine.iter().min_by(|a, b| {
            a.centre.distance(intended).partial_cmp(&b.centre.distance(intended)).unwrap_or(std::cmp::Ordering::Equal)
        })
    }

    fn try_place(&mut self, tree: &Tree, tips: &[Vec<Tip>], leaf: &Leaf, index: usize) -> bool {
        let mut rng = Rng::from_text(&leaf.key);
        if tree.look.species != Species::Banyan {
            return self.place_on_puffs(tips, leaf, index, &mut rng);
        }
        let Some(tip) = Self::tip_for(tree, tips, leaf) else { return false };
        self.place_on(tip, leaf, index, &mut rng)
    }

    /// Spreads calls over a limb's foliage by its size, and tries the next round when one is full.
    fn place_on_puffs(&mut self, tips: &[Vec<Tip>], leaf: &Leaf, index: usize, rng: &mut Rng) -> bool {
        let Some(mine) = tips.get(leaf.limb).filter(|mine| !mine.is_empty()) else { return false };
        let weight = |tip: &Tip| tip.radius * tip.radius;
        let mut left = rng.unit() * mine.iter().map(weight).sum::<f32>();
        let first = mine.iter().position(|tip| {
            left -= weight(tip);
            left <= 0.0
        });
        let first = first.unwrap_or(0);
        (0..mine.len()).any(|ix| self.place_on(&mine[(first + ix) % mine.len()], leaf, index, rng))
    }

    fn place_on(&mut self, tip: &Tip, leaf: &Leaf, index: usize, rng: &mut Rng) -> bool {
        for _ in 0..24 {
            let dir = random_dir(rng);
            if let Some((x, y, z)) = self.ray_candidate(tip, dir) {
                self.place_call(x, y, z, leaf, index);
                return true;
            }
        }
        let dir = random_dir(rng);
        if let Some((x, y, z)) = self.fallback_cell(tip, dir) {
            self.place_call(x, y, z, leaf, index);
            return true;
        }
        false
    }

    fn exposed_cube(&self, cube: Cube) -> bool {
        self.shows_somewhere(cube.x as i32, cube.y as i32, cube.z as i32)
    }

    /// A free neighbour other than below: at the usual pitch only the top
    /// and side faces are ever emitted, so the underside alone is buried.
    fn shows_somewhere(&self, x: i32, y: i32, z: i32) -> bool {
        self.cell_free(x + 1, y, z)
            || self.cell_free(x - 1, y, z)
            || self.cell_free(x, y + 1, z)
            || self.cell_free(x, y, z + 1)
            || self.cell_free(x, y, z - 1)
    }

    /// Later calls (and the island) can fill every neighbour of an earlier
    /// call cube. Move any that ended up buried to a cell that shows a face.
    fn repair_calls(&mut self, tree: &Tree, tips: &[Vec<Tip>]) {
        for _ in 0..3 {
            let buried: Vec<Cube> =
                self.all.iter().copied().filter(|cube| cube.prio == 3 && !self.exposed_cube(*cube)).collect();
            if buried.is_empty() {
                return;
            }
            for cube in buried {
                let (x, y, z) = (cube.x as i32, cube.y as i32, cube.z as i32);
                let slot = self.index[cell(x, y, z)];
                if slot < 0 || self.all[slot as usize].leaf != cube.leaf {
                    continue;
                }
                if self.exposed_cube(self.all[slot as usize]) {
                    continue;
                }
                let Some(removed) = self.take_cube(x, y, z) else { continue };
                let placed = match tree.leaves.get(cube.leaf as usize) {
                    Some(leaf) => self.try_place(tree, tips, leaf, cube.leaf as usize),
                    None => false,
                };
                if !placed {
                    self.set_cube(removed);
                }
            }
        }
    }

    fn take_cube(&mut self, x: i32, y: i32, z: i32) -> Option<Cube> {
        if !inb(x, y, z) {
            return None;
        }
        let k = cell(x, y, z);
        let slot = self.index[k];
        if slot < 0 {
            return None;
        }
        self.index[k] = -1;
        let cube = self.all.swap_remove(slot as usize);
        if (slot as usize) < self.all.len() {
            let moved = self.all[slot as usize];
            self.index[cell(moved.x as i32, moved.y as i32, moved.z as i32)] = slot;
        }
        Some(cube)
    }

    fn place_call(&mut self, x: i32, y: i32, z: i32, leaf: &Leaf, index: usize) {
        self.set_cube(Cube {
            x: x as u8,
            y: y as u8,
            z: z as u8,
            limb: limb_id(leaf.limb),
            leaf: u32::try_from(index).unwrap_or(NO_LEAF),
            role: leaf.role,
            born: leaf.born,
            shade: 1.0,
            along: -9.0,
            phase: 0.0,
            ready: false,
            tip: false,
            prio: 3,
            hue: None,
            cap: false,
        });
    }

    /// First free cell just past the surface on this ray with a free axis
    /// neighbour to show a face through. Replacing the last foliage cell
    /// instead can bury the cube in a crevice between clumps.
    fn ray_candidate(&self, tip: &Tip, dir: V3) -> Option<(i32, i32, i32)> {
        let (centre, rad) = (tip.centre, tip.radius);
        let along = V3 { y: dir.y / tip.flat, ..dir };
        let mut last_occ = false;
        let mut n = rad * 0.5;
        while n < rad * 2.0 {
            let p = centre + along * n;
            let (x, y, z) = q(p);
            if inb(x, y, z) {
                let slot = self.index[cell(x, y, z)];
                if slot < 0 {
                    if last_occ && self.shows_face(x, y, z, dir) {
                        return Some((x, y, z));
                    }
                } else {
                    last_occ = true;
                }
            }
            n += S * 0.35;
        }
        None
    }

    pub(super) fn cell_free(&self, x: i32, y: i32, z: i32) -> bool {
        if x < 0 || y < 0 || z < 0 || x >= NX || y >= NY || z >= NZ {
            return true;
        }
        self.index[cell(x, y, z)] < 0
    }

    /// At least one free neighbour along the outward axis, or two free
    /// neighbours anywhere (one of them is then never only the underside).
    fn shows_face(&self, x: i32, y: i32, z: i32, dir: V3) -> bool {
        let free = [
            self.cell_free(x + 1, y, z),
            self.cell_free(x - 1, y, z),
            self.cell_free(x, y + 1, z),
            self.cell_free(x, y - 1, z),
            self.cell_free(x, y, z + 1),
            self.cell_free(x, y, z - 1),
        ];
        if free.iter().filter(|&&is_free| is_free).count() >= 2 {
            return true;
        }
        (dir.x > 0.2 && free[0])
            || (dir.x < -0.2 && free[1])
            || (dir.y > 0.2 && free[2])
            || (dir.y < -0.2 && free[3])
            || (dir.z > 0.2 && free[4])
            || (dir.z < -0.2 && free[5])
    }

    fn fallback_cell(&self, tip: &Tip, dir: V3) -> Option<(i32, i32, i32)> {
        let (centre, rad) = (tip.centre, tip.radius);
        let (a, b, c) = q(centre);
        let n = (rad * 1.7 / S).ceil() as i32 + 1;
        let mut best: Option<(f32, (i32, i32, i32))> = None;
        for gx in a - n..=a + n {
            for gy in b - n..=b + n {
                for gz in c - n..=c + n {
                    if !inb(gx, gy, gz) {
                        continue;
                    }
                    let slot = self.index[cell(gx, gy, gz)];
                    if slot >= 0 && self.all[slot as usize].prio != 1 {
                        continue;
                    }
                    if !self.shows_somewhere(gx, gy, gz) {
                        continue;
                    }
                    let at = v3((gx - NX / 2) as f32 * S, (gy - OY) as f32 * S, (gz - NZ / 2) as f32 * S);
                    let away = at - centre;
                    let away = V3 { y: away.y * tip.flat, ..away };
                    let len = away.length();
                    if len < rad * 0.5 || len > rad * 1.6 || len <= f32::EPSILON {
                        continue;
                    }
                    let score = away.dot(dir) / len - ((len - rad) / rad).abs();
                    if best.is_none_or(|(known, _)| score > known) {
                        best = Some((score, (gx, gy, gz)));
                    }
                }
            }
        }
        best.map(|(_, found)| found)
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

fn source(tree: &Tree) -> Source {
    let limb = |limb: &Limb| (limb.id.clone(), limb.born, limb.ended, limb.state);
    Source { limbs: tree.limbs.iter().map(limb).collect(), calls: tree.leaves.clone(), look: tree.look }
}

impl Voxels {
    /// Visible faces, back to front, for this moment and camera. Without `motion` nothing pulses or pops in.
    pub fn facets(&mut self, tree: &Tree, now: f32, camera: &Camera, motion: bool) -> VoxelFrame<'_> {
        let now = clean(now, 0.0);
        self.sync(tree);
        if tree.limbs.is_empty() || self.cubes.is_empty() {
            self.facets_buf.clear();
            return VoxelFrame { facets: &self.facets_buf, moving: false };
        }
        let view = View::new(camera);
        self.sort_cubes(&view);
        let moving = self.pass_sizes(tree, now, motion);
        self.emit(tree, now, motion, &view);
        VoxelFrame { facets: &self.facets_buf, moving }
    }

    /// The faces of the last [`Self::facets`] call.
    pub fn drawn(&self) -> &[Facet] {
        &self.facets_buf
    }

    /// Front-most face of the last picture under the pointer.
    pub fn hit(&self, at: V2) -> Option<&Facet> {
        front(&self.facets_buf, at)
    }

    /// How far the cubes reach from the trunk, whichever way the tree is turned, and their lowest and highest point.
    pub fn extent(&self) -> (f32, f32, f32) {
        let ends = self.cubes.iter().fold((0.0f32, NY, 0), |(reach, low, high), cube| {
            let (x, z) = ((cube.x as i32 - NX / 2) as f32, (cube.z as i32 - NZ / 2) as f32);
            (reach.max(x.hypot(z)), low.min(cube.y as i32), high.max(cube.y as i32))
        });
        ((ends.0 + 0.5) * S, (ends.1 - OY) as f32 * S, (ends.2 + 1 - OY) as f32 * S)
    }
}

/// The grid as the camera sees it: without perspective, turned a little so three faces of every cube show.
pub(super) struct View {
    origin: V2,
    /// One cube step along each axis, in pixels.
    pub ex: V2,
    pub ey: V2,
    pub ez: V2,
    /// Which face of each axis looks at the camera.
    pub sx: i32,
    pub sy: i32,
    pub sz: i32,
    pub lx: f32,
    pub lz: f32,
    scale: f32,
}

impl View {
    /// Where a point of the tree lands on screen.
    pub fn at(&self, point: V3) -> V2 {
        self.origin
            + self.ex * (point.x / S + (NX / 2) as f32)
            + self.ey * (point.y / S + OY as f32)
            + self.ez * (point.z / S + (NZ / 2) as f32)
    }

    /// Pixels per world unit.
    pub fn unit(&self) -> f32 {
        self.scale
    }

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
        let world0 = v3((0 - NX / 2) as f32 * S, (0 - OY) as f32 * S, (0 - NZ / 2) as f32 * S);
        let r0 = rot(world0 - focus);
        let origin = v2(centre.x + r0.x * scale, centre.y - r0.y * scale);
        let ex3 = rot(v3(S, 0.0, 0.0));
        let ey3 = rot(v3(0.0, S, 0.0));
        let ez3 = rot(v3(0.0, 0.0, S));
        let screen = |v: V3| v2(v.x * scale, -v.y * scale);
        // Light from the upper right, as in the mockup.
        let light = |nx: f32, nz: f32| 0.78 + 0.25 * (nx * 0.8 - nz * 0.6);
        let sx = if ex3.z < 0.0 { 1 } else { -1 };
        let sy = if ey3.z < 0.0 { 1 } else { -1 };
        let sz = if ez3.z < 0.0 { 1 } else { -1 };
        Self {
            origin,
            ex: screen(ex3),
            ey: screen(ey3),
            ez: screen(ez3),
            sx,
            sy,
            sz,
            lx: light(sx as f32 * cos_yaw, -sx as f32 * sin_yaw),
            lz: light(sz as f32 * sin_yaw, sz as f32 * cos_yaw),
            scale,
        }
    }
}

impl Voxels {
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
        let ripple = if arg >= 1.0 {
            1.0
        } else if arg <= 0.0 {
            0.0
        } else {
            sprout(arg)
        };
        born_term.min(ripple)
    }

    fn pass_sizes(&mut self, tree: &Tree, now: f32, motion: bool) -> bool {
        if self.occ.len() != GRID {
            self.occ.resize(GRID, 0);
        } else {
            self.occ.fill(0);
        }
        self.sizes.resize(self.cubes.len(), 0.0);
        // Looking back to before the tree was opened shows it whole, not still building up.
        let show = self.rebuild_at.map_or(0.0, |at| now - at);
        let show = if show < 0.0 { f32::INFINITY } else { show };
        let mut moving = false;
        if motion {
            let ripple_done = self.rebuild_at.is_none() || show * 34.0 >= 7.0 + self.ripple_span;
            moving |= !ripple_done;
            moving |= tree
                .limbs
                .iter()
                .any(|limb| limb.born <= now && matches!(limb.state, Growth::Growing | Growth::Waiting));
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
                moving |= cube.leaf != NO_LEAF && cube.born <= now && now - cube.born < 1.8;
            }
        }
        moving
    }
}
impl Voxels {
    fn emit(&mut self, tree: &Tree, now: f32, motion: bool, view: &View) {
        self.facets_buf.clear();
        let (sx, sy, sz) = (view.sx, view.sy, view.sz);
        let mut cache_limb = usize::MAX;
        let mut wave = 0.0;
        let mut pulses = [0.0f32; 3];
        let mut pulse_count = 0usize;
        for ix in 0..self.cubes.len() {
            let cube = self.cubes[ix];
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
            let limb_ix = cube.limb as usize;
            if limb_ix != cache_limb && cube.limb != GROUND {
                cache_limb = limb_ix;
                wave = 0.0;
                pulse_count = 0;
                if let Some(limb) = tree.limbs.get(limb_ix) {
                    wave = (now * 0.5 + limb.seed).rem_euclid(1.0) * 1.6 - 0.3;
                    pulse_count = if limb.parent.is_none() { 3 } else { 2 };
                    for (pk, slot) in pulses.iter_mut().enumerate().take(pulse_count) {
                        *slot = (now * 0.36 + limb.seed + pk as f32 / pulse_count as f32).rem_euclid(1.0);
                    }
                }
            }
            let (role, shade) = shade_for(cube, tree, now, motion, wave, &pulses[..pulse_count]);
            let centre = view.origin + view.ex * cube.x as f32 + view.ey * cube.y as f32 + view.ez * cube.z as f32;
            // Slightly larger than its cell, or the antialiased edges let the background through.
            let half = size * 0.5 + 0.035;
            let (va, vb, vc) = (view.ex * half, view.ey * half, view.ez * half);
            let leaf = if cube.leaf == NO_LEAF { None } else { Some(cube.leaf) };
            let own = role == cube.role;
            let snow = Role::Look(Hue::Snow);
            let role = cube.hue.filter(|_| own).map_or(role, Role::Look);
            let top = if cube.cap && own { snow } else { role };
            let push = |facets: &mut Vec<Facet>, corners: [V2; 4], light: f32, role: Role| {
                facets.push(Facet {
                    corners,
                    tone: Tone { role, light: shade * light, haze: 0.0 },
                    limb: cube.limb,
                    leaf,
                });
            };
            if fx {
                push(&mut self.facets_buf, quad(centre + va * sx as f32, vb, vc), view.lx, role);
            }
            if fz {
                push(&mut self.facets_buf, quad(centre + vc * sz as f32, va, vb), view.lz, role);
            }
            if fy {
                push(&mut self.facets_buf, quad(centre + vb * sy as f32, va, vc), TOP_LIGHT, top);
            }
        }
    }
}

fn shade_for(cube: Cube, tree: &Tree, now: f32, motion: bool, wave: f32, pulses: &[f32]) -> (Role, f32) {
    if cube.leaf != NO_LEAF {
        if !motion {
            return (cube.role, 1.0);
        }
        let age = now - cube.born;
        let shade = if (0.0..1.8).contains(&age) { 1.0 + 0.35 * (1.0 - age / 1.8) } else { 1.0 };
        return (cube.role, shade);
    }
    if cube.role == Role::Wood {
        let mut shade = 0.92 + ((cube.x as u32 * 7 + cube.y as u32 * 3 + cube.z as u32 * 5) % 4) as f32 * 0.05;
        let mut role = Role::Wood;
        if motion
            && cube.along >= 0.08
            // Every third cube, so sap climbs as sparks and the wood stays wood.
            && (cube.x as u32 * 5 + cube.y as u32 * 7 + cube.z as u32 * 3).is_multiple_of(3)
            && let Some(limb) = tree.limbs.get(cube.limb as usize)
            && limb.state == Growth::Growing
            && pulses.iter().any(|u| (u - cube.along).abs() < 0.04)
        {
            role = Role::Sap;
            shade = 1.0;
        }
        return (role, shade);
    }
    if cube.role != Role::Foliage || cube.limb == GROUND {
        return (cube.role, cube.shade);
    }
    let mut shade = 0.72 + cube.shade * 0.34;
    let mut role = Role::Foliage;
    if let Some(limb) = tree.limbs.get(cube.limb as usize) {
        if limb.state == Growth::Failed {
            shade *= 0.6;
        }
        if motion && limb.state == Growth::Growing {
            let d = cube.along - wave;
            if d.abs() < 0.75 {
                shade *= 1.0 + 0.3 * (-(d * d) / 0.04).exp();
            }
        }
        if motion && limb.state == Growth::Waiting && cube.tip && (now * 0.35 + cube.phase).rem_euclid(1.0) < 0.5 {
            role = Role::Attention;
            shade = 1.0;
        }
    }
    (role, shade)
}

pub(super) fn quad(centre: V2, a: V2, b: V2) -> [V2; 4] {
    [centre - a - b, centre + a - b, centre + a + b, centre - a + b]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn moving_and_zooming_follow_the_pointer() {
        let mut camera = Camera::new(v3(0.0, 2.0, 0.0), 80.0);
        camera.viewport = v2(900.0, 700.0);
        orbit(&mut camera, v2(130.0, 40.0));
        let point = v3(1.2, 3.1, -0.7);
        let start = View::new(&camera).at(point);
        pan(&mut camera, v2(35.0, -60.0));
        let moved = View::new(&camera).at(point);
        assert!(moved.distance(start + v2(35.0, -60.0)) < 0.05, "{start:?} {moved:?}");
        zoom_at(&mut camera, moved, 1.7, (10.0, 700.0));
        assert!(View::new(&camera).at(point).distance(moved) < 0.05);
    }
}
