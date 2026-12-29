//! What stands around the tree: its name labels, and other sessions as small trees behind it.

use super::shape::{Limb, Tree};
use super::voxel::{Facet, GROUND, SIDE, TOP_LIGHT, Tone, View, hash3, quad};
use super::{Growth, Role};
use crate::anim::{ease_in_out, progress};
use crate::camera::Camera;
use crate::math::{Rng, V2, v2, v3};

/// Seconds until a new limb has its leaves.
const GROW_SECONDS: f32 = 2.2;
/// Size of a neighbour's cubes next to the tree's own.
const FAR: f32 = 0.62;

/// Where the app should put a limb's name.
#[derive(Clone, Debug, PartialEq)]
pub struct Tag {
    pub limb: usize,
    pub anchor: V2,
    /// -1 when the text belongs left of the anchor, 1 when right.
    pub side: f32,
    pub alpha: f32,
}

impl Tree {
    /// One label for every limb that has started to grow, beside its canopy.
    pub fn tags(&self, now: f32, camera: &Camera) -> Vec<Tag> {
        let view = View::new(camera);
        let tag = |(limb, known): (usize, &Limb)| {
            let grown = progress(now, known.born, GROW_SECONDS);
            if known.parent.is_none() || grown <= 0.0 || grown.is_nan() {
                return None;
            }
            let (tip, foot) = (view.at(known.at(1.0)), view.at(known.curve[0]));
            let side = if tip.x >= foot.x { 1.0 } else { -1.0 };
            let anchor = tip + v2(side * 0.5 * view.unit(), 0.0);
            Some(Tag { limb, anchor, side, alpha: ease_in_out((grown - 0.5) / 0.5) })
        };
        let mut tags: Vec<_> = self.limbs.iter().enumerate().filter_map(tag).collect();
        spread(&mut tags);
        tags
    }
}

/// Pushes names apart so none cover each other. A name's box reaches about
/// 190 pixels from its anchor, left or right with its side, so boxes that
/// would overlap are moved down a row whichever side they are on.
fn spread(tags: &mut [Tag]) {
    const ROW: f32 = 50.0;
    const BOX: f32 = 190.0;
    let span = |tag: &Tag| {
        if tag.side > 0.0 { (tag.anchor.x, tag.anchor.x + BOX) } else { (tag.anchor.x - BOX, tag.anchor.x) }
    };
    tags.sort_by(|a, b| a.anchor.y.total_cmp(&b.anchor.y));
    for ix in 1..tags.len() {
        let (placed, rest) = tags.split_at_mut(ix);
        let tag = &mut rest[0];
        let mut moved = true;
        while moved {
            moved = false;
            for other in placed.iter() {
                let (low_a, high_a) = span(other);
                let (low_b, high_b) = span(tag);
                if low_a < high_b && low_b < high_a && (tag.anchor.y - other.anchor.y).abs() < ROW {
                    // Guarded by growth: at some heights (y + ROW) - y rounds to just under ROW,
                    // which would otherwise push to the same value forever.
                    let pushed = other.anchor.y + ROW;
                    if pushed > tag.anchor.y {
                        tag.anchor.y = pushed;
                        moved = true;
                    }
                }
            }
        }
    }
}

/// Another session, shown small behind this one.
#[derive(Clone, Debug, PartialEq)]
pub struct Neighbour {
    pub id: String,
    /// 0 to 1, how large it grew.
    pub size: f32,
    pub state: Growth,
}

/// A drawn neighbour: where to click for it.
#[derive(Clone, Debug, PartialEq)]
pub struct Sapling {
    pub id: String,
    pub at: V2,
    pub reach: f32,
}

/// Draws the neighbours left and right of the tree. Their faces go behind the tree's own.
pub fn saplings(neighbours: &[Neighbour], camera: &Camera) -> (Vec<Facet>, Vec<Sapling>) {
    let view = View::new(camera);
    let mut facets = Vec::new();
    let mut known: Vec<_> = neighbours
        .iter()
        .enumerate()
        .rev()
        .map(|(ix, neighbour)| {
            let side = if ix % 2 == 0 { -1.0 } else { 1.0 };
            let rank = (ix / 2) as f32;
            let mut rng = Rng::from_text(&neighbour.id);
            // Beside the tree, but never outside a narrow view.
            let edge = (camera.viewport.x * 0.5 / view.unit() - 0.75).max(1.4);
            let away = (3.7 + rank * 1.3).min(edge - rank * 0.9).max(1.0) + rng.range(-0.15, 0.15);
            let ground = view.at(v3(0.0, 0.0, 0.0));
            let foot =
                v2(camera.viewport.x * 0.5 + side * away * view.unit(), ground.y - (0.35 + rank * 0.4) * view.unit());
            let tall = plant(neighbour, foot, 0.5 + rank * 0.08, &view, &mut facets);
            let at = foot + view.ey * (FAR * tall * 0.6);
            Sapling { id: neighbour.id.clone(), at, reach: (view.unit() * SIDE * FAR * tall * 0.6).max(16.0) }
        })
        .collect();
    known.reverse();
    (facets, known)
}

/// Adds one small tree and returns its height in cubes.
fn plant(neighbour: &Neighbour, foot: V2, haze: f32, view: &View, facets: &mut Vec<Facet>) -> f32 {
    let size = neighbour.size.clamp(0.0, 1.0);
    let trunk = 3 + (size * 2.0) as i32;
    let crown = 2.0 + size * 1.7;
    let middle = trunk as f32 + crown * 0.55;
    let top = (middle + crown).ceil() as i32;
    let reach = crown.ceil() as i32;
    let seed = (Rng::from_text(&neighbour.id).unit() * 900.0) as i32;
    let leaves = match neighbour.state {
        Growth::Growing => Role::Sap,
        Growth::Waiting => Role::Attention,
        Growth::Failed => Role::Error,
        Growth::Resting | Growth::Done => Role::Foliage,
    };
    let cube = |x: i32, y: i32, z: i32| {
        let flat = (x * x + z * z) as f32;
        let grain = (hash3(x + seed, y + 40, z + seed) % 97) as f32 / 97.0;
        match y {
            -2 => (flat <= 5.0).then_some((Role::Soil, 0.95)),
            -1 => (flat <= 10.0).then_some((Role::Grass, 0.94 + grain * 0.12)),
            _ => {
                let up = (y as f32 - middle) * 1.2;
                if flat + up * up < (crown * (0.86 + 0.18 * grain)).powi(2) {
                    return Some((leaves, 0.72 + 0.3 * ((up / crown + 1.0) * 0.5).clamp(0.0, 1.0) + grain * 0.08));
                }
                (x == 0 && z == 0 && y >= 0 && y < trunk).then_some((Role::Wood, 0.95))
            }
        }
    };
    let toward =
        |sign: i32, low: i32, high: i32| (low..=high).map(move |ix| if sign > 0 { ix } else { low + high - ix });
    let (ex, ey, ez) = (view.ex * FAR, view.ey * FAR, view.ez * FAR);
    let half = 0.535;
    // Back to front, in the order the tree's own cubes are drawn.
    for y in toward(view.sy, -2, top) {
        for x in toward(view.sx, -reach.max(3), reach.max(3)) {
            for z in toward(view.sz, -reach.max(3), reach.max(3)) {
                let Some((role, shade)) = cube(x, y, z) else { continue };
                let centre = foot + ex * x as f32 + ey * (y as f32 + 0.5) + ez * z as f32;
                let mut face = |free: bool, corners: [V2; 4], light: f32| {
                    if free {
                        let tone = Tone { role, light: shade * light, haze };
                        facets.push(Facet { corners, tone, limb: GROUND, leaf: None });
                    }
                };
                let (a, b, c) = (ex * half, ey * half, ez * half);
                face(cube(x + view.sx, y, z).is_none(), quad(centre + a * view.sx as f32, b, c), view.lx);
                face(cube(x, y, z + view.sz).is_none(), quad(centre + c * view.sz as f32, a, b), view.lz);
                face(cube(x, y + view.sy, z).is_none(), quad(centre + b * view.sy as f32, a, c), TOP_LIGHT);
            }
        }
    }
    top as f32
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tag(x: f32, y: f32, side: f32) -> Tag {
        Tag { limb: 0, anchor: v2(x, y), side, alpha: 1.0 }
    }

    #[test]
    fn spread_ends_at_the_float_boundary() {
        // (220.1686 + 50) - 220.1686 rounds to just under 50 in f32. Without a
        // growth guard this case pushed to the same value forever.
        let mut tags = vec![
            tag(188.40791, 126.73648, -1.0),
            tag(186.19893, 193.23093, -1.0),
            tag(529.4367, 220.1686, 1.0),
            tag(627.63794, 266.62698, 1.0),
        ];
        spread(&mut tags);
        let span = |tag: &Tag| {
            if tag.side > 0.0 { (tag.anchor.x, tag.anchor.x + 190.0) } else { (tag.anchor.x - 190.0, tag.anchor.x) }
        };
        for (ix, first) in tags.iter().enumerate() {
            for second in &tags[ix + 1..] {
                let (low_a, high_a) = span(first);
                let (low_b, high_b) = span(second);
                let overlap = low_a < high_b && low_b < high_a && (first.anchor.y - second.anchor.y).abs() < 44.0;
                assert!(!overlap, "{first:?} covers {second:?}");
            }
        }
    }
}
