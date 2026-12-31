//! Where every agent and tool call sits. Built from ids, so the same session
//! always grows the same grove and a new subagent never moves an old one.

use super::{Growth, LeafInput, LimbInput, Role};
use crate::math::{V3, v3};

/// Tool calls shown per tree at most. Past this, new ones replace the oldest.
const MAX_LEAVES: usize = 1400;

/// Angles (radians in the ground plane) of the first subagent islands around
/// the lead, at the approved resting view: front left, back right, front
/// right, back left. Later slots fill the gaps between them, largest first,
/// leaving the gap in front of the waterfall (about 1.57) for last.
const SLOT_ANGLES: [(f32, f32); 8] =
    [(2.13, 31.5), (-0.42, 31.5), (1.01, 31.5), (-2.72, 31.5), (-1.57, 31.5), (0.30, 31.5), (2.85, 31.5), (1.57, 31.5)];

/// Which island a limb lives on, in cells from the lead island's centre. The
/// lead is at the middle; its subagents ring it at fixed angles; a nested
/// subagent hangs off its parent's island. A limb's place depends only on its
/// parent and its order among siblings, so adding an agent never moves one.
pub(super) fn island_home(limbs: &[Limb], ix: usize) -> (f32, f32) {
    if ix == 0 {
        return (0.0, 0.0);
    }
    let parent = limbs[ix].parent.filter(|&p| p < ix).unwrap_or(0);
    let slot = limbs[1..ix].iter().filter(|other| other.parent.filter(|&p| p < ix).unwrap_or(0) == parent).count();
    if parent == 0 {
        let (angle, radius) = if slot < SLOT_ANGLES.len() {
            SLOT_ANGLES[slot]
        } else {
            (-2.72 + (slot - SLOT_ANGLES.len()) as f32 * 0.85, 44.0)
        };
        return (angle.cos() * radius, angle.sin() * radius);
    }
    let (px, pz) = island_home(limbs, parent);
    let a = 2.13 + slot as f32 * 2.399_963;
    let dist = island_radius(&limbs[parent]) + island_radius(&limbs[ix]) + 3.5;
    (px + a.cos() * dist, pz + a.sin() * dist)
}

/// Tree size on an island, in main-tree units.
pub(super) fn island_scale(limb: &Limb) -> f32 {
    match limb.depth {
        0 => 1.0,
        1 => 0.5,
        2 => 0.42,
        _ => 0.36,
    }
}

/// Island radius in cells.
pub(super) fn island_radius(limb: &Limb) -> f32 {
    if limb.depth == 0 { 16.0 } else { 6.0 }
}

/// One agent: the lead (depth 0) or a subagent on its own island.
#[derive(Clone, Debug)]
pub(super) struct Limb {
    pub id: String,
    pub parent: Option<usize>,
    pub depth: u32,
    pub born: f32,
    pub ended: Option<f32>,
    pub state: Growth,
}

/// One tool call, for placing a coloured cube in its maker's canopy.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct Leaf {
    pub key: String,
    pub limb: usize,
    pub role: Role,
    pub born: f32,
}

#[derive(Clone, Debug, Default)]
pub struct Tree {
    pub(super) limbs: Vec<Limb>,
    pub(super) leaves: Vec<Leaf>,
    /// The whole tree grows in from this moment when a session opens.
    pub(super) opened: f32,
    /// When all the work was done. From then on the crowns are in blossom.
    pub(super) bloom: Option<f32>,
}

impl Tree {
    pub fn new(opened: f32) -> Self {
        Self { opened, ..Default::default() }
    }

    /// The crowns come into blossom at this moment, or lose it.
    pub fn bloom(&mut self, at: Option<f32>) {
        self.bloom = at;
    }

    /// Brings the tree in line with the session.
    pub fn sync(&mut self, limbs: &[LimbInput], leaves: &[LeafInput]) {
        let same_shape = self.limbs.len() == limbs.len()
            && self.limbs.iter().zip(limbs).all(|(known, input)| known.id == input.id && known.parent == input.parent);
        if !same_shape {
            self.limbs.clear();
            for input in limbs {
                let parent = input.parent.filter(|&ix| ix < self.limbs.len());
                let depth = parent.map_or(0, |ix| self.limbs[ix].depth + 1);
                self.limbs.push(Limb {
                    id: input.id.clone(),
                    parent,
                    depth,
                    born: input.born,
                    ended: input.ended,
                    state: input.state,
                });
            }
        }
        for (known, input) in self.limbs.iter_mut().zip(limbs) {
            known.state = input.state;
            known.ended = input.ended;
            known.born = input.born;
        }
        self.sync_leaves(leaves);
    }

    fn sync_leaves(&mut self, inputs: &[LeafInput]) {
        let newest = &inputs[inputs.len().saturating_sub(MAX_LEAVES)..];
        self.leaves.clear();
        self.leaves.extend(newest.iter().filter(|input| self.limbs.get(input.limb).is_some()).map(place));
    }

    /// The tool call a face stands for, from [`super::Facet::leaf`].
    pub fn leaf_key(&self, leaf: u32) -> Option<&str> {
        self.leaves.get(leaf as usize).map(|leaf| leaf.key.as_str())
    }

    /// Centre of one agent's tree, for flying the camera to it.
    pub fn center_of(&self, id: &str) -> Option<V3> {
        let ix = self.limbs.iter().position(|limb| limb.id == id)?;
        let (hx, hz) = island_home(&self.limbs, ix);
        let scale = island_scale(&self.limbs[ix]);
        Some(v3(-hx * super::voxel::SIDE, (20.0 * scale + 3.0) * super::voxel::SIDE, hz * super::voxel::SIDE))
    }
}

fn place(input: &LeafInput) -> Leaf {
    Leaf {
        key: input.key.clone(),
        limb: input.limb,
        role: if input.failed { Role::Error } else { input.role },
        born: input.born,
    }
}
