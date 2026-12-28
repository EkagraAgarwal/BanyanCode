//! How each species but the banyan grows: where its trunk, limbs and foliage go.
//!
//! The banyan keeps its own rules in [`super::shape`], so the usual tree stays exactly as it was.

use std::f32::consts::TAU;

use super::LimbInput;
use super::look::{Ground, Look, Species};
use super::shape::{Limb, Puff, Twig, blank};
use super::voxel::SIDE;
use crate::math::{Rng, V3, lerp, v3};

/// Turns each limb far from the ones before it.
const GOLDEN: f32 = 2.399_963;
/// Nothing may grow past the edge of the grid.
const REACH: f32 = 5.2;
const CEILING: f32 = 6.1;

pub(super) fn grow(input: &LimbInput, parent: Option<usize>, slot: usize, limbs: &[Limb], look: Look) -> Limb {
    let mut rng = Rng::from_text(&input.id);
    let mut limb = blank(input, parent, rng.unit() * 100.0);
    match parent {
        None => trunk(&mut limb, look, &mut rng),
        Some(ix) => branch(&mut limb, &limbs[ix], slot, look, &mut rng),
    }
    limb.radius *= look.trunk;
    for puff in &mut limb.puffs {
        puff.centre = inside(puff.centre);
    }
    limb
}

fn inside(at: V3) -> V3 {
    let away = at.x.hypot(at.z);
    let pull = if away > REACH { REACH / away } else { 1.0 };
    v3(at.x * pull, at.y.clamp(0.5, CEILING), at.z * pull)
}

fn around(angle: f32) -> V3 {
    v3(angle.cos(), 0.0, angle.sin())
}

fn up(by: f32) -> V3 {
    v3(0.0, by, 0.0)
}

/// 0.5, 0.25, 0.75, 0.125 and so on: every new limb lands in the widest gap.
fn spaced(slot: usize) -> f32 {
    let (mut n, mut step, mut at) = (slot + 1, 0.5, 0.0);
    while n > 0 {
        at += step * (n % 2) as f32;
        n /= 2;
        step *= 0.5;
    }
    at
}

/// Straight down the middle of a column of cubes: a thin post between two columns would miss both.
pub(super) fn on_grid(at: V3) -> V3 {
    v3((at.x / SIDE).round() * SIDE, at.y, (at.z / SIDE).round() * SIDE)
}

/// How far from the trunk something can still stand on the ground.
pub(super) fn footing(look: Look, at: V3) -> V3 {
    let (wide, deep) = match (look.species, look.ground) {
        (Species::Bonsai, _) => (1.0, 0.6),
        (_, Ground::Floating | Ground::Water) => (1.25, 1.25),
        _ => (1.85, 1.85),
    };
    let away = (at.x / wide).hypot(at.z / deep).max(1.0);
    v3(at.x / away, 0.0, at.z / away)
}

fn puff(centre: V3, radius: f32, flat: f32, from: f32) -> Puff {
    Puff { centre, radius, flat, from }
}

fn straight(from: V3, to: V3) -> [V3; 4] {
    [from, from.lerp(to, 0.33), from.lerp(to, 0.67), to]
}

fn trunk(limb: &mut Limb, look: Look, rng: &mut Rng) {
    let c = look.crown;
    let (height, radius, flare, bend) = match look.species {
        Species::Banyan | Species::Maple => (3.0, 0.24, 0.6, 0.15),
        Species::Pine => (5.3, 0.2, 0.5, 0.03),
        Species::Birch => (4.6, 0.15, 0.25, 0.12),
        Species::Willow => (3.2, 0.32, 0.7, 0.2),
        Species::Cherry => (2.3, 0.27, 0.6, 0.3),
        Species::Acacia => (3.3, 0.2, 0.4, 0.35),
        Species::Palm => (4.5, 0.17, 0.35, 0.7),
        Species::Bonsai => (1.9, 0.27, 0.8, 0.55),
    };
    let lean = rng.range(0.55, 1.0) * if rng.unit() < 0.5 { bend } else { -bend };
    limb.radius = radius;
    limb.flare = flare;
    limb.curve = match look.species {
        Species::Palm => {
            [V3::default(), v3(lean * 0.1, height * 0.4, 0.0), v3(lean * 0.4, height * 0.75, 0.05), v3(lean, height, 0.1)]
        }
        _ => [
            V3::default(),
            v3(-lean, height * 0.36, 0.0),
            v3(lean * 1.4, height * 0.68, lean * 0.3),
            v3(lean * 0.4, height, 0.0),
        ],
    };
    let top = limb.curve[3];
    let turn = rng.unit() * TAU;
    match look.species {
        Species::Banyan | Species::Maple => {
            let middle = top + up(0.55);
            limb.puffs.push(puff(middle, 0.95 * c, 1.1, 0.9));
            for ix in 0..11 {
                let level = 0.95 - ix as f32 / 10.0 * 1.35;
                let flat = (1.0 - level * level).max(0.0).sqrt();
                let at = middle + (around(turn + ix as f32 * GOLDEN) * flat + up(level * 0.85)) * (0.92 * c);
                limb.puffs.push(puff(at, rng.range(0.5, 0.62) * c, 1.05, 0.8 + level * 0.2));
                limb.twigs.push(twig(limb, 0.72 + level.max(0.0) * 0.2, at));
            }
        }
        Species::Pine => {
            const TIERS: usize = 8;
            for ix in 0..TIERS {
                let step = ix as f32 / (TIERS - 1) as f32;
                let y = lerp(1.35, height - 0.15, step);
                let radius = lerp(1.32, 0.34, step) * c;
                let at = limb.at(y / height);
                // A wide disc with a smaller one on it reads as a drooping whorl.
                limb.puffs.push(puff(v3(at.x, y, at.z), radius, radius / 0.2, step));
                limb.puffs.push(puff(v3(at.x, y + 0.24, at.z), radius * 0.66, radius / 0.32, step));
            }
            limb.puffs.push(puff(top + up(0.22), 0.24, 0.6, 1.0));
        }
        Species::Birch => {
            for ix in 0..10 {
                let step = ix as f32 / 9.0;
                let wide = (step * std::f32::consts::PI * 0.85 + 0.35).sin().max(0.15) * 0.72 * c;
                let at = limb.at(0.52 + step * 0.48) + around(turn + ix as f32 * GOLDEN) * wide + up(step * 0.35);
                limb.puffs.push(puff(at, rng.range(0.34, 0.46) * c, 0.95, 0.5 + step * 0.5));
                limb.twigs.push(twig(limb, 0.45 + step * 0.45, at));
            }
        }
        Species::Willow => {
            limb.puffs.push(puff(top + up(0.35), 0.98 * c, 1.7, 0.9));
            for ix in 0..15 {
                let from = around(turn + ix as f32 * GOLDEN) * (lerp(0.55, 1.2, spaced(ix)) * c);
                let start = top + from + up(0.62 - from.length() * 0.3);
                strand(limb, start, from.normalized(), rng.range(1.5, 2.5), 0.9, rng);
            }
        }
        Species::Cherry => {
            for ix in 0..6 {
                let way = around(turn + ix as f32 * TAU / 6.0) * rng.range(0.75, 1.25);
                let at = top + (way + up(rng.range(0.55, 1.15))) * c;
                limb.puffs.push(puff(at, rng.range(0.5, 0.62) * c, 1.2, 1.0));
                limb.puffs.push(puff(top.lerp(at, 0.55) + up(0.18), 0.42 * c, 1.2, 0.85));
                limb.twigs.push(twig(limb, 0.8, at));
            }
            limb.puffs.push(puff(top + up(1.25 * c), 0.62 * c, 1.2, 1.0));
        }
        Species::Acacia => {
            for ix in 0..7 {
                let way = around(turn + ix as f32 * TAU / 7.0) * (rng.range(0.85, 1.3) * c);
                let at = v3(top.x + way.x, height + 0.95 + rng.range(-0.08, 0.12), top.z + way.z);
                limb.puffs.push(puff(at, rng.range(0.62, 0.8) * c, 2.8, 1.0));
                limb.twigs.push(twig(limb, 0.72, at));
            }
            limb.puffs.push(puff(top + up(1.12), 0.95 * c, 3.0, 1.0));
        }
        Species::Palm => {
            for ix in 0..6 {
                let way = around(turn + ix as f32 * TAU / 6.0);
                let reach = rng.range(1.0, 1.35) * c;
                let tip = top + way * reach + up(rng.range(-0.35, 0.35));
                let curve = [top, top + way * (reach * 0.25) + up(0.6), top + way * (reach * 0.75) + up(0.7), tip];
                frond(limb, curve, 6, 0.24);
                limb.twigs.push(Twig { from: 0.98, curve });
            }
            limb.puffs.push(puff(top + up(0.1), 0.26, 1.0, 1.0));
        }
        Species::Bonsai => {
            limb.puffs.push(puff(top + up(0.25), 0.78 * c, 2.0, 1.0));
            limb.puffs.push(puff(top + up(0.52), 0.48 * c, 1.7, 1.0));
            for (at, side, wide) in [(0.62, 1.0, 0.5), (0.78, -1.0, 0.56)] {
                let end = limb.at(at) + v3(side * 0.62 * c, 0.2, rng.range(-0.3, 0.3));
                limb.puffs.push(puff(end, wide * c, 2.1, at));
                limb.twigs.push(twig(limb, at, end));
            }
        }
    }
}

fn branch(limb: &mut Limb, holder: &Limb, slot: usize, look: Look, rng: &mut Rng) {
    let nested = holder.parent.is_some();
    let gap = spaced(slot);
    let (low, high, reach, rise) = match look.species {
        Species::Banyan | Species::Maple => (0.45, 0.95, 2.3, 1.0 + gap * 0.5),
        Species::Pine => (0.27, 0.84, 2.75 - gap * 1.65, -0.18),
        Species::Birch => (0.4, 0.84, 1.75 - gap * 0.45, 1.05),
        Species::Willow => (0.55, 0.96, 2.35 - gap * 0.3, 0.8),
        Species::Cherry => (0.5, 0.98, 2.65 - gap * 0.3, 0.95 + gap * 0.7),
        Species::Acacia => (0.5, 0.95, 2.35 + 0.5 * spaced(slot * 3 + 1), 0.0),
        Species::Palm => (0.97, 0.99, 2.45, 0.75 - gap * 1.15),
        Species::Bonsai => (0.38, 0.9, 1.45 - gap * 0.4, 0.2),
    };
    let wide = 0.5 + look.crown * 0.5;
    let attach = if nested { 0.5 + 0.13 * (slot % 4) as f32 } else { lerp(low, high, gap) };
    let reach = reach * wide * rng.range(0.94, 1.06) * if nested { 0.55 } else { 1.0 };
    let from = holder.at(attach);
    let outward = holder.curve[3] - holder.curve[0];
    let angle = if nested {
        let side = if slot % 2 == 0 { 1.0 } else { -1.0 };
        outward.z.atan2(outward.x) + side * (0.75 + 0.4 * (slot / 2 % 3) as f32)
    } else {
        0.3 + slot as f32 * GOLDEN + rng.range(-0.12, 0.12)
    };
    let way = around(angle);
    let mut tip = from + way * reach + up(rise * if nested { 0.5 } else { 1.0 });
    if look.species == Species::Acacia {
        // Every limb ends in the same flat crown, a little higher or lower.
        tip.y = holder.curve[3].y + if nested { 0.35 } else { 0.55 + gap * 0.55 };
    }
    let tip = inside(tip);
    let climb = tip.y - from.y;
    limb.depth = holder.depth + 1;
    limb.radius = if nested { 0.06 } else { 0.105 };
    limb.flare = 1.0;
    limb.curve = match look.species {
        Species::Palm => {
            let top = climb.max(0.0) + 0.75;
            [from, from + way * (reach * 0.22) + up(top * 0.8), from + way * (reach * 0.7) + up(top), tip]
        }
        Species::Pine => {
            [from, from + way * (reach * 0.3) + up(0.12), from + way * (reach * 0.7) + up(climb * 0.4 + 0.1), tip]
        }
        _ => [
            holder.at(attach - 0.12),
            from + way * (reach * 0.12) + up(climb * 0.14),
            from + way * (reach * 0.52) + up(climb * 0.95),
            tip,
        ],
    };
    let foot = limb.at(0.62);
    limb.prop = on_grid(footing(look, foot));
    foliage(limb, look, nested, rng);
}

/// The leaves one subagent's limb carries.
fn foliage(limb: &mut Limb, look: Look, nested: bool, rng: &mut Rng) {
    let size = look.crown * if nested { 0.82 } else { 1.0 };
    let tip = limb.curve[3];
    let turn = rng.unit() * TAU;
    // A round of smaller puffs beside the one at the tip.
    let round = |limb: &mut Limb, count: usize, away: f32, lift: f32, radius: f32, flat: f32| {
        for ix in 0..count {
            let way = around(turn + ix as f32 * TAU / count as f32);
            let at = tip + (way * away + up(if ix % 2 == 0 { lift } else { -lift * 0.6 })) * size;
            limb.puffs.push(puff(at, radius * size, flat, 0.9));
            limb.twigs.push(twig(limb, 0.8, at));
        }
    };
    match look.species {
        Species::Banyan | Species::Maple => {
            limb.puffs.push(puff(tip + up(0.1), 0.6 * size, 1.05, 1.0));
            round(limb, 5, 0.46, 0.2, 0.42, 1.05);
            limb.puffs.push(puff(limb.at(0.66), 0.36 * size, 1.05, 0.66));
        }
        Species::Pine => {
            for ix in 0..5 {
                let step = ix as f32 / 4.0;
                let along = lerp(0.42, 1.0, step);
                limb.puffs.push(puff(limb.at(along), lerp(0.5, 0.28, step) * size, 2.0, along));
            }
            let mine = limb.curve;
            for (ix, along) in [0.55, 0.78].into_iter().enumerate() {
                let side = (mine[3] - mine[0]).cross(up(1.0)).normalized();
                for sign in [-1.0, 1.0] {
                    let at = limb.at(along) + side * (sign * (0.46 - ix as f32 * 0.12) * size) - up(0.05);
                    limb.puffs.push(puff(at, 0.27 * size, 1.9, along));
                }
            }
        }
        Species::Birch => {
            limb.puffs.push(puff(tip, 0.38 * size, 0.9, 1.0));
            limb.puffs.push(puff(tip + up(0.34), 0.28 * size, 0.9, 1.0));
            for (along, off) in [(0.82, 0.24), (0.66, 0.2), (0.52, 0.12)] {
                let at = limb.at(along) + around(turn + along * 9.0) * off;
                limb.puffs.push(puff(at, 0.31 * size, 0.95, along));
            }
        }
        Species::Willow => {
            limb.puffs.push(puff(tip + up(0.05), 0.42 * size, 1.6, 1.0));
            limb.puffs.push(puff(limb.at(0.72) + up(0.06), 0.34 * size, 1.6, 0.72));
            let count = if nested { 5 } else { 8 };
            for ix in 0..count {
                let along = 0.55 + 0.45 * (ix as f32 + 0.5) / count as f32;
                let way = around(turn + ix as f32 * GOLDEN);
                let start = limb.at(along) + way * rng.range(0.12, 0.4);
                strand(limb, start, way, rng.range(1.0, 2.1) * size, along, rng);
            }
        }
        Species::Cherry => {
            limb.puffs.push(puff(tip + up(0.08), 0.5 * size, 1.2, 1.0));
            round(limb, 4, 0.5, 0.16, 0.4, 1.2);
            limb.puffs.push(puff(limb.at(0.7) + up(0.12), 0.36 * size, 1.2, 0.7));
        }
        Species::Acacia => {
            limb.puffs.push(puff(tip + up(0.1), 0.72 * size, 2.8, 1.0));
            round(limb, 4, 0.52, 0.04, 0.46, 2.4);
        }
        Species::Palm => {
            let curve = limb.curve;
            frond(limb, curve, if nested { 6 } else { 11 }, 0.27 * size);
        }
        Species::Bonsai => {
            limb.puffs.push(puff(tip + up(0.05), 0.5 * size, 2.1, 1.0));
            round(limb, 3, 0.36, 0.02, 0.34, 1.9);
        }
    }
}

fn twig(limb: &Limb, from: f32, to: V3) -> Twig {
    let from = from.clamp(0.0, 1.0);
    let start = limb.at(from);
    let mut curve = straight(start, to);
    curve[1].y += (to.y - start.y) * 0.12;
    Twig { from, curve }
}

/// Leaves hanging straight down, a little outward at first.
fn strand(limb: &mut Limb, start: V3, way: V3, length: f32, from: f32, rng: &mut Rng) {
    const STEP: f32 = 0.2;
    let length = length.min(start.y - 0.55);
    let sway = rng.range(0.1, 0.32);
    let count = (length / STEP).max(1.0) as usize;
    for ix in 0..=count {
        let step = ix as f32 / count as f32;
        let at = start + way * (sway * (1.0 - (1.0 - step).powi(2))) - up(step * length);
        limb.puffs.push(puff(at, lerp(0.2, 0.15, step), 0.8, (from + step * 0.1).min(1.0)));
    }
}

/// Leaves along both sides of an arch, wide in the middle and pointed at the end.
fn frond(limb: &mut Limb, curve: [V3; 4], count: usize, wide: f32) {
    for ix in 0..count {
        let step = (ix as f32 + 1.0) / count as f32;
        let at = crate::math::bezier(curve[0], curve[1], curve[2], curve[3], 0.12 + step * 0.88);
        let radius = wide * (0.62 + 0.5 * (step * std::f32::consts::PI).sin());
        limb.puffs.push(puff(at - up(radius * 0.25), radius, 1.5, step));
    }
}
