//! Where every limb, twig and tool call sits. Built from ids, so the same session
//! always grows the same tree and a new limb never moves an old one.

use super::habit;
use super::look::{Ground, Look, Species};
use super::{Growth, LeafInput, LimbInput, Role};
use crate::math::{Rng, V3, bezier, v3};

/// Tool calls shown per tree at most. Past this, new ones replace the oldest.
const MAX_LEAVES: usize = 1400;
const TRUNK_TOP: f32 = 3.5;

#[derive(Clone, Debug)]
pub(super) struct Twig {
    /// Where it leaves its limb, 0 to 1.
    pub from: f32,
    pub curve: [V3; 4],
}

/// A round of foliage of a species with its own habit.
#[derive(Clone, Copy, Debug)]
pub(super) struct Puff {
    pub centre: V3,
    pub radius: f32,
    /// How many times wider than tall.
    pub flat: f32,
    /// Where on its limb it grows, 0 to 1.
    pub from: f32,
}

#[derive(Clone, Debug)]
pub(super) struct Limb {
    pub id: String,
    pub parent: Option<usize>,
    pub depth: u32,
    pub born: f32,
    pub ended: Option<f32>,
    pub state: Growth,
    pub curve: [V3; 4],
    pub radius: f32,
    /// How much it widens where it starts, next to a banyan.
    pub flare: f32,
    pub twigs: Vec<Twig>,
    /// Empty on a banyan, whose foliage follows its twigs.
    pub puffs: Vec<Puff>,
    /// Where its aerial root reaches the ground once the agent is done.
    pub prop: V3,
    pub seed: f32,
}

#[derive(Clone, Debug, PartialEq)]
pub(super) struct Leaf {
    pub key: String,
    pub limb: usize,
    pub twig: usize,
    pub along: f32,
    pub offset: V3,
    pub role: Role,
    pub born: f32,
    pub failed: bool,
    pub live: bool,
}

#[derive(Clone, Debug, Default)]
pub struct Tree {
    pub(super) limbs: Vec<Limb>,
    pub(super) leaves: Vec<Leaf>,
    /// The whole tree grows in from this moment when a session opens.
    pub(super) opened: f32,
    pub(super) look: Look,
}

impl Tree {
    pub fn new(opened: f32) -> Self {
        Self { opened, ..Default::default() }
    }

    pub fn look(&self) -> Look {
        self.look
    }

    /// Changes how the tree is dressed. A new species grows its limbs at the next [`Self::sync`].
    pub fn wear(&mut self, look: Look) {
        let look = look.checked();
        if self.look == look {
            return;
        }
        self.look = look;
        self.limbs.clear();
    }

    /// Brings the tree in line with the session.
    pub fn sync(&mut self, limbs: &[LimbInput], leaves: &[LeafInput]) {
        let same_shape = self.limbs.len() == limbs.len()
            && self.limbs.iter().zip(limbs).all(|(known, input)| known.id == input.id && known.parent == input.parent);
        if !same_shape {
            self.limbs.clear();
            let mut children = vec![0usize; limbs.len()];
            for input in limbs {
                let parent = input.parent.filter(|&ix| ix < self.limbs.len());
                let slot = parent.map_or(0, |ix| {
                    children[ix] += 1;
                    children[ix] - 1
                });
                let limb = match self.look.species {
                    Species::Banyan => grow(input, parent, slot, &self.limbs, self.look),
                    _ => habit::grow(input, parent, slot, &self.limbs, self.look),
                };
                self.limbs.push(limb);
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
        self.leaves.extend(newest.iter().filter_map(|input| Some(place(self.limbs.get(input.limb)?, input))));
    }

    /// The tool call a face stands for, from [`super::Facet::leaf`].
    pub fn leaf_key(&self, leaf: u32) -> Option<&str> {
        self.leaves.get(leaf as usize).map(|leaf| leaf.key.as_str())
    }

    /// Centre of one limb's canopy, for flying the camera to an agent.
    pub fn center_of(&self, id: &str) -> Option<V3> {
        let limb = self.limbs.iter().find(|limb| limb.id == id)?;
        Some(limb.at(if limb.parent.is_none() { 0.7 } else { 0.85 }))
    }
}

impl Limb {
    pub fn at(&self, t: f32) -> V3 {
        bezier(self.curve[0], self.curve[1], self.curve[2], self.curve[3], t)
    }

    /// Half thickness at `t`, thick where it joins and thin at the tip.
    pub fn half_width(&self, t: f32) -> f32 {
        let taper = 1.0 - t * 0.78;
        // Banyan trunks and limbs flare where they meet what holds them up.
        let flare =
            if self.parent.is_none() { (1.0 - t * 4.0).max(0.0).powi(2) * 0.9 } else { (1.0 - t * 7.0).max(0.0) * 0.5 };
        self.radius * (taper + flare * self.flare)
    }
}

/// Side, attachment height and reach for the nth subagent of the trunk. Ordered so
/// the first few spread as wide as possible.
const SLOTS: [(f32, f32, f32); 10] = [
    (1.0, 0.60, 1.0),
    (-1.0, 0.54, 1.0),
    (1.0, 0.84, 0.80),
    (-1.0, 0.78, 0.86),
    (1.0, 0.42, 0.74),
    (-1.0, 0.38, 0.70),
    (1.0, 0.70, 1.18),
    (-1.0, 0.66, 1.2),
    (1.0, 0.95, 0.56),
    (-1.0, 0.92, 0.6),
];

fn grow(input: &LimbInput, parent: Option<usize>, slot: usize, limbs: &[Limb], look: Look) -> Limb {
    let mut rng = Rng::from_text(&input.id);
    let seed = rng.unit() * 100.0;
    let mut limb = match parent {
        None => {
            let lean = rng.range(-0.22, 0.22);
            Limb {
                curve: [
                    v3(0.0, 0.0, 0.0),
                    v3(-lean, 1.25, 0.0),
                    v3(lean * 1.4, 2.3, 0.08),
                    v3(lean * 0.5, TRUNK_TOP, 0.0),
                ],
                radius: 0.30,
                depth: 0,
                prop: V3::default(),
                ..blank(input, parent, seed)
            }
        }
        Some(ix) => {
            let holder = &limbs[ix];
            let (side, attach, reach) = SLOTS[slot % SLOTS.len()];
            let round = (slot / SLOTS.len()) as f32;
            let nested = holder.parent.is_some();
            // A limb's own subagents keep growing outward, on the side the limb already leans to.
            let side = if nested { (holder.curve[3].x - holder.curve[0].x).signum() } else { side };
            let attach = if nested { 0.45 + 0.12 * (slot % 4) as f32 } else { (attach - round * 0.07).max(0.3) };
            let from = holder.at(attach);
            let reach = reach * if nested { 1.35 } else { 2.95 } * (1.0 - round * 0.12) * rng.range(0.94, 1.08);
            let turn = (slot as f32 * 2.4 + rng.range(-0.3, 0.3)).sin();
            let rise = if nested { rng.range(0.25, 0.7) } else { rng.range(0.55, 0.95) };
            let tip = from + v3(side * reach, rise, turn * reach * 0.55);
            Limb {
                // Leaving along the holder's own direction makes the join a smooth fork.
                curve: [
                    holder.at(attach - 0.17),
                    from + v3(side * reach * 0.1, rise * 0.12, turn * reach * 0.04),
                    from + v3(side * reach * 0.52, rise * 1.12, turn * reach * 0.3),
                    tip,
                ],
                radius: if nested { 0.062 } else { 0.115 },
                depth: holder.depth + 1,
                prop: V3 { y: 0.0, ..from + v3(side * reach * 0.62, 0.0, turn * reach * 0.36) },
                ..blank(input, parent, seed)
            }
        }
    };
    limb.radius *= look.trunk;
    if look.ground != Ground::Grass {
        limb.prop = habit::footing(look, limb.prop);
    }
    dress(limb, &mut rng)
}

pub(super) fn blank(input: &LimbInput, parent: Option<usize>, seed: f32) -> Limb {
    Limb {
        id: input.id.clone(),
        parent,
        depth: 0,
        born: input.born,
        ended: input.ended,
        state: input.state,
        curve: [V3::default(); 4],
        radius: 0.1,
        flare: 1.0,
        twigs: Vec::new(),
        puffs: Vec::new(),
        prop: V3::default(),
        seed,
    }
}

/// Adds the twigs that carry foliage.
fn dress(mut limb: Limb, rng: &mut Rng) -> Limb {
    let trunk = limb.parent.is_none();
    let count = if trunk { 9 } else { 7 };
    for ix in 0..count {
        let spread = ix as f32 / (count - 1) as f32;
        let side = if ix % 2 == 0 { 1.0 } else { -1.0 };
        let from = if trunk { 0.74 + spread * 0.26 } else { 0.34 + spread * 0.66 };
        let base = limb.at((from - 0.07).max(0.0));
        let leaving = limb.at((from + 0.03).min(1.0));
        let length = if trunk { rng.range(1.0, 1.6) } else { rng.range(0.5, 0.85) } * (1.1 - spread * 0.25);
        let turn = rng.range(-1.0, 1.0);
        let outward = if trunk {
            v3(side * length * rng.range(0.55, 1.0), length * rng.range(0.35, 0.85), turn * length * 0.75)
        } else {
            let lean = (limb.curve[3].x - limb.curve[0].x).signum();
            v3(
                lean * length * rng.range(0.25, 0.75),
                side.max(-0.35) * length * rng.range(0.4, 0.8),
                turn * length * 0.7,
            )
        };
        limb.twigs.push(Twig {
            from,
            curve: [
                base,
                leaving + v3(outward.x * 0.16, outward.y * 0.3, outward.z * 0.12),
                base + v3(outward.x * 0.7, outward.y * 1.05, outward.z * 0.7),
                base + outward,
            ],
        });
    }
    limb
}

/// Gives a tool call its place in the canopy around a twig, denser toward the tip.
fn place(limb: &Limb, input: &LeafInput) -> Leaf {
    let mut rng = Rng::from_text(&input.key);
    let twig = (rng.unit() * limb.twigs.len() as f32) as usize;
    let along = rng.unit().powf(0.55);
    let reach = if limb.parent.is_none() { 0.44 } else { 0.31 } * (0.45 + along * 0.75);
    let direction = v3(rng.range(-1.0, 1.0), rng.range(-0.6, 1.0), rng.range(-1.0, 1.0)).normalized();
    Leaf {
        key: input.key.clone(),
        limb: input.limb,
        twig: twig.min(limb.twigs.len().saturating_sub(1)),
        along,
        offset: direction * reach * rng.unit().sqrt(),
        role: if input.failed { Role::Error } else { input.role },
        born: input.born,
        failed: input.failed,
        live: input.live,
    }
}
