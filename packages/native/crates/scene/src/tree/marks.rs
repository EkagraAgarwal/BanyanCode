//! nearer cubes hide is measured on the drawn faces: past about 45% hidden
//! the label dims, past about 80% it goes. The app fades between those states.

use std::collections::HashMap;

use super::shape::Tree;
use super::voxel::{Facet, clean};
use crate::math::{V2, v2};

/// Seconds until a new island has grown in.
const GROW_SECONDS: f32 = 2.2;
/// Label height used to keep labels apart, in pixels.
const TAG_H: f32 = 40.0;

/// One island label: centred at `anchor`, below its island.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Tag {
    pub limb: usize,
    pub anchor: V2,
    /// Target opacity before the app smooths it: 1, 0.35 when dimmed, 0 when hidden.
    pub alpha: f32,
    /// Fraction of sampled island points covered by nearer cubes, 0..1.
    pub hidden: f32,
    /// Growth fade for a new island, before occlusion.
    pub grown: f32,
}

const fn inside(corners: [V2; 4], at: V2) -> bool {
    let (mut pos, mut neg) = (false, false);
    let mut ix = 0;
    while ix < 4 {
        let a = corners[ix];
        let b = corners[(ix + 1) % 4];
        let cross = (b.x - a.x) * (at.y - a.y) - (b.y - a.y) * (at.x - a.x);
        pos |= cross > 0.0001;
        neg |= cross < -0.0001;
        ix += 1;
    }
    !pos || !neg
}

impl Tree {
    /// Labels under each shown island, from the faces just drawn.
    /// `shown` says which islands are drawn (the lead always is), `wide` how many pixels a name takes.
    pub fn tags(
        &self,
        now: f32,
        drawn: &[Facet],
        shown: impl Fn(usize) -> bool,
        wide: impl Fn(usize) -> f32,
    ) -> Vec<Tag> {
        let mut boxes: HashMap<usize, (f32, f32, f32, f32)> = HashMap::new();
        for facet in drawn {
            let ix = facet.limb as usize;
            if !facet.island || ix >= self.limbs.len() || !shown(ix) {
                continue;
            }
            let (mut x0, mut y0, mut x1, mut y1) = (f32::MAX, f32::MAX, f32::MIN, f32::MIN);
            for c in &facet.corners {
                x0 = x0.min(c.x);
                y0 = y0.min(c.y);
                x1 = x1.max(c.x);
                y1 = y1.max(c.y);
            }
            let e = boxes.entry(ix).or_insert((x0, y0, x1, y1));
            e.0 = e.0.min(x0);
            e.1 = e.1.min(y0);
            e.2 = e.2.max(x1);
            e.3 = e.3.max(y1);
        }
        let buckets = bucket(drawn);
        let mut placed: Vec<(f32, f32, f32, f32)> = Vec::new();
        let mut out = Vec::new();
        // Islands in full view choose their place first, then from the top of the picture down.
        let mut order: Vec<(usize, f32)> = boxes.keys().map(|&ix| (ix, hidden_fraction(ix, drawn, &buckets))).collect();
        order.sort_by(|a, b| {
            (a.1 > 0.44).cmp(&(b.1 > 0.44)).then(boxes[&a.0].3.total_cmp(&boxes[&b.0].3)).then(a.0.cmp(&b.0))
        });
        for (ix, hidden) in order {
            let (x0, _, x1, y1) = boxes[&ix];
            let grown = if ix == 0 {
                1.0
            } else {
                (clean(now - self.limbs[ix].born, GROW_SECONDS) / GROW_SECONDS + 0.25).clamp(0.0, 1.0)
            };
            let target = if hidden > 0.74 {
                0.0
            } else if hidden > 0.44 {
                0.35
            } else {
                1.0
            };
            let anchor0 = v2((x0 + x1) * 0.5, y1 + 8.0);
            // Nearest free place a little down or sideways, then further out: an island in full view keeps its name.
            let mut offsets: Vec<(f32, f32)> = Vec::new();
            let mut dy = 0.0f32;
            while dy <= if ix == 0 { 52.0 } else { 28.0 } {
                offsets.push((0.0, dy));
                let mut dx = 6.0f32;
                while dx <= 30.0 {
                    offsets.push((-dx, dy));
                    offsets.push((dx, dy));
                    dx += 6.0;
                }
                dy += 4.0;
            }
            for dy in [0.0f32, 14.0, 28.0, 42.0] {
                offsets.extend((6..=16).flat_map(|step| [(step as f32 * -6.0, dy), (step as f32 * 6.0, dy)]));
            }
            let mut spot = None;
            let half = wide(ix) * 0.5 + 3.0;
            for (dx, dy) in offsets {
                let a = v2(anchor0.x + dx, anchor0.y + dy);
                let bx = (a.x - half, a.y, a.x + half, a.y + TAG_H);
                if free(bx, &boxes, ix, &placed) {
                    spot = Some(a);
                    placed.push(bx);
                    break;
                }
            }
            let Some(anchor) = spot else { continue };
            out.push(Tag { limb: ix, anchor, alpha: target * grown, hidden, grown });
        }
        out
    }
}

/// Screen buckets of facet indices, so occlusion sampling stays cheap.
fn bucket(drawn: &[Facet]) -> HashMap<(i32, i32), Vec<usize>> {
    let mut map: HashMap<(i32, i32), Vec<usize>> = HashMap::new();
    for (ix, facet) in drawn.iter().enumerate() {
        if facet.tone.role.is_animal() {
            continue;
        }
        let (mut x0, mut y0, mut x1, mut y1) = (f32::MAX, f32::MAX, f32::MIN, f32::MIN);
        for c in &facet.corners {
            x0 = x0.min(c.x);
            y0 = y0.min(c.y);
            x1 = x1.max(c.x);
            y1 = y1.max(c.y);
        }
        for bx in (x0 / 64.0).floor() as i32..=(x1 / 64.0).floor() as i32 {
            for by in (y0 / 64.0).floor() as i32..=(y1 / 64.0).floor() as i32 {
                map.entry((bx, by)).or_default().push(ix);
            }
        }
    }
    map
}

/// Fraction of this island sampled points that a nearer face covers.
fn hidden_fraction(ix: usize, drawn: &[Facet], buckets: &HashMap<(i32, i32), Vec<usize>>) -> f32 {
    let mine: Vec<&Facet> = drawn.iter().filter(|f| f.island && f.limb as usize == ix).collect();
    if mine.is_empty() {
        return 0.0;
    }
    let step = (mine.len() / 48).max(1);
    let (mut hidden, mut total) = (0usize, 0usize);
    for facet in mine.iter().step_by(step) {
        let p = facet.corners.iter().fold(v2(0.0, 0.0), |s, c| s + *c) * 0.25;
        total += 1;
        if covered_by_other(p, ix, drawn, buckets) {
            hidden += 1;
        }
    }
    if total == 0 { 0.0 } else { hidden as f32 / total as f32 }
}

fn covered_by_other(p: V2, ix: usize, drawn: &[Facet], buckets: &HashMap<(i32, i32), Vec<usize>>) -> bool {
    let key = ((p.x / 64.0).floor() as i32, (p.y / 64.0).floor() as i32);
    let Some(list) = buckets.get(&key) else { return false };
    for &fi in list.iter().rev() {
        let facet = &drawn[fi];
        if inside(facet.corners, p) {
            return facet.limb as usize != ix;
        }
    }
    false
}

/// A label box must not cross another island (shrunk a little) or a placed label.
fn free(
    bx: (f32, f32, f32, f32),
    boxes: &HashMap<usize, (f32, f32, f32, f32)>,
    ix: usize,
    placed: &[(f32, f32, f32, f32)],
) -> bool {
    let hits = |a: (f32, f32, f32, f32), b: (f32, f32, f32, f32)| a.0 < b.2 && a.2 > b.0 && a.1 < b.3 && a.3 > b.1;
    for (&other, b) in boxes {
        if other == ix {
            continue;
        }
        let w = b.2 - b.0;
        let shrunk = (b.0 + w * 0.18, b.1 + (b.3 - b.1) * 0.25, b.2 - w * 0.18, b.3 - (b.3 - b.1) * 0.1);
        if hits(bx, shrunk) {
            return false;
        }
    }
    !placed.iter().any(|b| hits(bx, *b))
}
