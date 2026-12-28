//! Where every limb, twig and leaf sits. Built from ids, so the same session
//! always grows the same tree and a new limb never moves an old one.

use super::{Growth, LeafInput, LimbInput, Role};
use crate::math::{Rng, V3, bezier, v3};

/// Leaves drawn per tree at most. Past this, new leaves replace the oldest.
const MAX_LEAVES: usize = 1400;
/// Twig index for leaves that sit around the very end of their limb.
pub(super) const TIP: usize = usize::MAX;
pub(super) const TRUNK_TOP: f32 = 3.5;

#[derive(Clone, Debug)]
pub(super) struct Twig {
    /// Where it leaves its limb, 0 to 1.
    pub from: f32,
    pub curve: [V3; 4],
    pub radius: f32,
}

/// A thin root hanging from a limb.
#[derive(Clone, Debug)]
pub(super) struct Strand {
    pub from: f32,
    pub length: f32,
    pub drift: f32,
    pub seed: f32,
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
    pub twigs: Vec<Twig>,
    pub strands: Vec<Strand>,
    /// Where its aerial root reaches the ground once the agent is done.
    pub prop: V3,
    pub seed: f32,
}

#[derive(Clone, Debug)]
pub(super) struct Leaf {
    /// None for foliage that stands for no tool call.
    pub key: Option<String>,
    pub limb: usize,
    pub twig: usize,
    pub along: f32,
    pub offset: V3,
    pub size: f32,
    pub role: Role,
    pub born: f32,
    pub failed: bool,
    pub live: bool,
    pub shade: f32,
    pub mirrored: bool,
    pub seed: f32,
}

#[derive(Clone, Debug, Default)]
pub struct Tree {
    pub(super) limbs: Vec<Limb>,
    pub(super) leaves: Vec<Leaf>,
    pub(super) roots: Vec<Root>,
    /// The whole tree grows in from this moment when a session opens.
    pub(super) opened: f32,
}

impl Tree {
    pub fn new(opened: f32) -> Self {
        Self { opened, ..Default::default() }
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
                let limb = grow(input, parent, slot, &self.limbs);
                self.limbs.push(limb);
            }
            self.roots = limbs.first().map(|lead| roots(&lead.id)).unwrap_or_default();
        }
        for (known, input) in self.limbs.iter_mut().zip(limbs) {
            known.state = input.state;
            known.ended = input.ended;
            known.born = input.born;
        }
        self.sync_leaves(leaves);
    }

    fn sync_leaves(&mut self, inputs: &[LeafInput]) {
        self.leaves.clear();
        if self.limbs.is_empty() {
            return;
        }
        let mut calls = vec![0usize; self.limbs.len()];
        for input in inputs.iter().filter(|input| input.limb < self.limbs.len()) {
            calls[input.limb] += 1;
        }
        // A bare limb looks dead, so each carries some foliage from the start and more with work.
        let share = MAX_LEAVES / 2 / self.limbs.len();
        for (ix, limb) in self.limbs.iter().enumerate() {
            let count = (if limb.parent.is_none() { 210 } else { 96 } + calls[ix] * 5).min(share);
            let mut rng = Rng::from_text(&limb.id);
            self.leaves.extend((0..count).map(|nth| {
                let mut leaf = place(limb, ix, &mut rng);
                // Every fifth leaf gathers at the end of the limb, or its bare tip would stick out.
                if limb.parent.is_some() && nth % 5 == 0 {
                    leaf.twig = TIP;
                }
                leaf.born = limb.born + 0.5 + rng.unit() * 1.6;
                leaf
            }));
        }
        let newest = inputs.len().saturating_sub(MAX_LEAVES.saturating_sub(self.leaves.len()));
        for input in inputs[newest..].iter().filter(|input| input.limb < self.limbs.len()) {
            let mut rng = Rng::from_text(&input.key);
            let mut leaf = place(&self.limbs[input.limb], input.limb, &mut rng);
            leaf.key = Some(input.key.clone());
            leaf.role = if input.failed { Role::Error } else { input.role };
            leaf.born = input.born;
            leaf.failed = input.failed;
            leaf.live = input.live;
            leaf.size = rng.range(0.105, 0.15);
            leaf.shade = rng.range(0.95, 1.15);
            self.leaves.push(leaf);
        }
    }

    pub fn is_empty(&self) -> bool {
        self.limbs.is_empty()
    }

    /// Replays the opening growth from `now`.
    pub fn regrow(&mut self, now: f32) {
        self.opened = now;
    }

    pub fn limb_ids(&self) -> impl Iterator<Item = &str> {
        self.limbs.iter().map(|limb| limb.id.as_str())
    }

    /// Box around everything, for framing the camera.
    pub fn bounds(&self) -> (V3, V3) {
        let mut low = v3(-2.6, -0.5, -1.0);
        let mut high = v3(2.6, TRUNK_TOP + 1.7, 1.0);
        for limb in &self.limbs {
            let tip = limb.curve[3];
            low = v3(low.x.min(tip.x - 1.0), low.y, low.z.min(tip.z));
            high = v3(high.x.max(tip.x + 1.0), high.y.max(tip.y + 0.9), high.z.max(tip.z));
        }
        (low, high)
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
        self.radius * (taper + flare)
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

fn grow(input: &LimbInput, parent: Option<usize>, slot: usize, limbs: &[Limb]) -> Limb {
    let mut rng = Rng::from_text(&input.id);
    let seed = rng.unit() * 100.0;
    let limb = match parent {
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
    dress(limb, &mut rng)
}

fn blank(input: &LimbInput, parent: Option<usize>, seed: f32) -> Limb {
    Limb {
        id: input.id.clone(),
        parent,
        depth: 0,
        born: input.born,
        ended: input.ended,
        state: input.state,
        curve: [V3::default(); 4],
        radius: 0.1,
        twigs: Vec::new(),
        strands: Vec::new(),
        prop: V3::default(),
        seed,
    }
}

/// Adds twigs and hanging strands.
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
            radius: limb.radius * if trunk { 0.26 } else { 0.34 },
        });
    }
    let strands = if trunk { 4 } else { 6 };
    limb.strands = (0..strands)
        .map(|_| Strand {
            from: if trunk { rng.range(0.82, 1.0) } else { rng.range(0.25, 0.95) },
            length: rng.range(0.35, 1.25),
            drift: rng.range(-0.12, 0.12),
            seed: rng.unit() * 100.0,
        })
        .collect();
    limb
}

/// Scatters one leaf in the canopy around a twig, denser toward its tip.
fn place(limb: &Limb, ix: usize, rng: &mut Rng) -> Leaf {
    let twig = (rng.unit() * limb.twigs.len() as f32) as usize;
    let trunk = limb.parent.is_none();
    let along = rng.unit().powf(0.55);
    let reach = if trunk { 0.44 } else { 0.31 } * (0.45 + along * 0.75);
    let direction = v3(rng.range(-1.0, 1.0), rng.range(-0.6, 1.0), rng.range(-1.0, 1.0)).normalized();
    Leaf {
        key: None,
        limb: ix,
        twig: twig.min(limb.twigs.len().saturating_sub(1)),
        along,
        offset: direction * reach * rng.unit().sqrt(),
        size: rng.range(0.05, 0.10),
        role: Role::Foliage,
        born: limb.born,
        failed: false,
        live: false,
        shade: rng.range(0.55, 1.12),
        mirrored: rng.unit() > 0.5,
        seed: rng.unit() * 100.0,
    }
}

/// A buttress root at the foot of the trunk: its curve, how thick it starts, which way it runs.
#[derive(Clone, Debug)]
pub(super) struct Root {
    pub curve: [V3; 4],
    pub width: f32,
    pub toward: V3,
}

fn roots(id: &str) -> Vec<Root> {
    const COUNT: usize = 11;
    let mut rng = Rng::from_text(id);
    (0..COUNT)
        .map(|ix| {
            let turn = ix as f32 / COUNT as f32 * std::f32::consts::TAU + rng.range(0.0, 0.35);
            let (reach, top) = (rng.range(0.75, 1.5), rng.range(0.75, 1.25));
            let toward = v3(turn.cos(), 0.0, turn.sin() * 0.8);
            Root {
                curve: [
                    toward * 0.02 + v3(0.0, top, 0.0),
                    toward * 0.13 + v3(0.0, top * 0.42, 0.0),
                    toward * 0.34 + v3(0.0, 0.045, 0.0),
                    toward * reach + v3(0.0, 0.005, 0.0),
                ],
                width: rng.range(0.15, 0.2),
                toward,
            }
        })
        .collect()
}
