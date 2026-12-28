//! One moment of the tree as flat drawing instructions, back to front.

use super::shape::{Leaf, Limb, TRUNK_TOP, Tree};
use super::{Growth, Role};
use crate::anim::{bell, ease_in_out, ease_out, progress, sprout};
use crate::camera::Camera;
use crate::math::{Rng, V2, V3, bezier, lerp, noise, v2, v3};

const GROW_SECONDS: f32 = 1.7;
const PROP_SECONDS: f32 = 1.5;
const OPEN_SECONDS: f32 = 1.5;
/// Segments along a limb. Enough to look curved at full zoom.
const STEPS: usize = 18;

/// A palette role with light and opacity applied on top.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Tone {
    pub role: Role,
    /// 1 is the role's own colour; below darkens, above lightens.
    pub light: f32,
    pub alpha: f32,
    /// 0 is in front, 1 has faded into the background.
    pub haze: f32,
}

/// A tapered line: each point with half its width, in pixels.
#[derive(Clone, Debug)]
pub struct Stroke {
    pub points: Vec<(V2, f32)>,
    pub tone: Tone,
}

/// One leaf, drawn as a rounded quad.
#[derive(Clone, Copy, Debug)]
pub struct Sprite {
    pub at: V2,
    /// Half its size in pixels.
    pub half: f32,
    pub tone: Tone,
    pub mirrored: bool,
    /// Index for [`Frame::leaf_at`], when it stands for a tool call.
    pub leaf: Option<u32>,
}

/// A soft round light.
#[derive(Clone, Copy, Debug)]
pub struct Glow {
    pub at: V2,
    pub radius: f32,
    pub tone: Tone,
}

/// Where the app should put a limb's name.
#[derive(Clone, Debug, PartialEq)]
pub struct Tag {
    pub limb: usize,
    pub anchor: V2,
    /// -1 when the text belongs left of the anchor, 1 when right.
    pub side: f32,
    pub alpha: f32,
}

/// Another session, drawn small on the horizon.
#[derive(Clone, Debug)]
pub struct Neighbour {
    pub id: String,
    /// 0 to 1, how large it grew.
    pub size: f32,
    pub limbs: u32,
    pub state: Growth,
}

/// How to draw, from the user's effect settings.
#[derive(Clone, Copy, Debug)]
pub struct Look {
    /// 0 stands still.
    pub wind: f32,
    pub glow: bool,
    pub fireflies: bool,
    pub strands: bool,
    /// Share of the foliage to draw, 0 to 1.
    pub density: f32,
}

impl Default for Look {
    fn default() -> Self {
        Self { wind: 1.0, glow: true, fireflies: true, strands: true, density: 1.0 }
    }
}

#[derive(Clone, Debug, Default)]
pub struct Frame {
    pub ground: Vec<Stroke>,
    pub horizon: Vec<Sprite>,
    pub back: Vec<Sprite>,
    pub wood: Vec<Stroke>,
    pub glows: Vec<Glow>,
    pub front: Vec<Sprite>,
    pub tags: Vec<Tag>,
    /// Something is still growing, falling or pulsing, apart from wind.
    pub moving: bool,
    pub neighbours: Vec<(String, V2, f32)>,
    limb_points: Vec<(usize, V2)>,
}

impl Frame {
    /// Limb under the pointer.
    pub fn limb_at(&self, at: V2, reach: f32) -> Option<usize> {
        self.limb_points
            .iter()
            .map(|(limb, point)| (*limb, point.distance(at)))
            .filter(|(_, distance)| *distance <= reach)
            .min_by(|a, b| a.1.total_cmp(&b.1))
            .map(|(limb, _)| limb)
    }

    /// Tool call leaf under the pointer.
    pub fn leaf_at(&self, at: V2) -> Option<u32> {
        self.front
            .iter()
            .rev()
            .chain(self.back.iter().rev())
            .filter(|sprite| sprite.leaf.is_some())
            .find(|sprite| sprite.at.distance(at) <= sprite.half.max(5.0) + 2.0)
            .and_then(|sprite| sprite.leaf)
    }

    /// Session tree on the horizon under the pointer.
    pub fn neighbour_at(&self, at: V2) -> Option<&str> {
        self.neighbours
            .iter()
            .find(|(_, centre, reach)| centre.distance(at) <= *reach)
            .map(|(id, _, _)| id.as_str())
    }
}

struct Painter<'a> {
    tree: &'a Tree,
    camera: &'a Camera,
    look: Look,
    now: f32,
    /// Opening growth, 0 to 1.
    open: f32,
}

impl Tree {
    /// The key of a leaf returned by [`Frame::leaf_at`].
    pub fn leaf_key(&self, leaf: u32) -> Option<&str> {
        self.leaves.get(leaf as usize)?.key.as_deref()
    }

    pub fn frame(&self, now: f32, camera: &Camera, look: Look, neighbours: &[Neighbour]) -> Frame {
        let mut frame = Frame::default();
        let painter = Painter { tree: self, camera, look, now, open: progress(now, self.opened, OPEN_SECONDS) };
        painter.horizon(neighbours, &mut frame);
        if self.limbs.is_empty() {
            return frame;
        }
        frame.moving = painter.open < 1.0;
        painter.roots(&mut frame);
        for ix in (0..self.limbs.len()).rev() {
            painter.limb(ix, &mut frame);
        }
        painter.leaves(&mut frame);
        if look.fireflies {
            painter.fireflies(&mut frame);
        }
        spread_tags(&mut frame.tags);
        frame
    }
}

impl Painter<'_> {
    /// How much of a limb exists yet.
    fn grown(&self, limb: &Limb) -> f32 {
        let own = ease_out(progress(self.now, limb.born, GROW_SECONDS));
        let opening = ease_out((self.open * 1.8 - limb.depth as f32 * 0.4).clamp(0.0, 1.0));
        own.min(opening)
    }

    /// Wind moves the canopy more than the trunk.
    fn sway(&self, point: V3, seed: f32) -> V3 {
        if self.look.wind <= 0.0 {
            return point;
        }
        let lift = (point.y / TRUNK_TOP).max(0.0).powf(1.6);
        let reach = 1.0 + point.x.abs() * 0.18;
        let gust = noise(self.now * 0.45 + point.x * 0.18, 3.1);
        let flutter = noise(self.now * 0.9 + seed, 7.7);
        let push = self.look.wind * lift * reach;
        point + v3((gust * 0.05 + flutter * 0.014) * push, flutter * 0.012 * push, gust * 0.03 * push)
    }

    fn haze(&self, depth: f32) -> f32 {
        // Flat drawings still need a hint of depth, or the canopy turns to one mass.
        let strength = lerp(0.09, 0.17, self.camera.depth.value);
        ((depth + 0.6) * strength).clamp(0.0, 0.75)
    }

    fn stroke(&self, points: &[(V3, f32)], role: Role, light: f32, alpha: f32) -> Stroke {
        let mut depth = 0.0;
        let projected = points
            .iter()
            .map(|(point, half)| {
                let seen = self.camera.project(*point);
                depth += seen.depth;
                (seen.at, (half * seen.scale).max(0.35))
            })
            .collect();
        let haze = self.haze(depth / points.len().max(1) as f32);
        Stroke { points: projected, tone: Tone { role, light, alpha, haze } }
    }

    fn roots(&self, frame: &mut Frame) {
        let open = ease_out(self.open * 1.6);
        let lead = &self.tree.limbs[0];
        let width = (2.4 + self.tree.limbs.len() as f32 * 0.35).min(6.0) * open;
        frame.ground.push(self.stroke(
            &[
                (v3(-width * 1.9, 0.0, 0.0), 0.0),
                (v3(-width * 0.8, 0.0, 0.0), 0.012),
                (v3(0.0, 0.0, 0.0), 0.016),
                (v3(width * 0.8, 0.0, 0.0), 0.012),
                (v3(width * 1.9, 0.0, 0.0), 0.0),
            ],
            Role::Ground,
            1.0,
            0.9,
        ));
        let mut rng = Rng::from_text(&lead.id);
        for ix in 0..9 {
            let turn = ix as f32 / 9.0 * std::f32::consts::TAU + rng.range(-0.2, 0.2);
            let reach = rng.range(0.65, 1.5) * open;
            let away = v3(turn.cos(), 0.0, turn.sin() * 0.7);
            let points: Vec<_> = (0..=8)
                .map(|step| {
                    let t = step as f32 / 8.0;
                    let height = 0.42 * (1.0 - t).powi(3) - 0.05 * t;
                    (away * (0.12 + reach * t) + v3(0.0, height, 0.0), 0.075 * (1.0 - t).powf(0.7) * open)
                })
                .collect();
            frame.wood.push(self.stroke(&points, Role::Wood, 0.72 + 0.3 * away.x.max(0.0), 1.0));
        }
    }

    fn limb(&self, ix: usize, frame: &mut Frame) {
        let limb = &self.tree.limbs[ix];
        let grown = self.grown(limb);
        if grown <= 0.0 {
            frame.moving = true;
            return;
        }
        frame.moving |= grown < 1.0;
        let faded = if limb.state == Growth::Failed { 0.75 } else { 1.0 };

        for twig in &limb.twigs {
            let start = ((grown - twig.from * 0.8) / 0.3).clamp(0.0, 1.0);
            if start <= 0.0 {
                continue;
            }
            let points: Vec<_> = (0..=7)
                .map(|step| {
                    let t = step as f32 / 7.0;
                    let at = bezier(twig.curve[0], twig.curve[1], twig.curve[2], twig.curve[3], t * start);
                    (self.sway(at, limb.seed), twig.radius * (1.0 - t * 0.85) * start)
                })
                .collect();
            frame.wood.push(self.stroke(&points, Role::Wood, 0.8 * faded, 1.0));
        }
        if self.look.strands {
            self.strands(limb, grown, frame);
        }

        let curve = |t: f32| self.sway(limb.at(t * grown), limb.seed);
        // Several strands grown together, lit from the upper right.
        let bundle: &[(f32, f32, Role, f32)] = if limb.parent.is_none() {
            &[
                (0.0, 1.0, Role::Wood, 0.62),
                (-0.42, 0.52, Role::Wood, 0.84),
                (0.30, 0.50, Role::Wood, 1.05),
                (0.02, 0.24, Role::WoodLight, 0.80),
                (0.56, 0.15, Role::WoodLight, 1.0),
            ]
        } else {
            &[(0.0, 1.0, Role::Wood, 0.70), (0.18, 0.56, Role::Wood, 1.0), (0.42, 0.20, Role::WoodLight, 0.95)]
        };
        for (offset, share, role, light) in bundle {
            let points: Vec<_> = (0..=STEPS)
                .map(|step| {
                    let t = step as f32 / STEPS as f32;
                    let half = limb.half_width(t) * grown.sqrt();
                    let wander = (t * 7.0 + offset * 9.0 + limb.seed).sin() * 0.16;
                    let sideways = if limb.parent.is_none() {
                        v3(half * (offset + wander * offset.abs().min(0.5)), 0.0, half * 0.4)
                    } else {
                        v3(0.0, half * offset, half * 0.4)
                    };
                    (curve(t) + sideways, half * share)
                })
                .collect();
            frame.wood.push(self.stroke(&points, *role, light * faded, 1.0));
        }

        for step in 0..=12 {
            frame.limb_points.push((ix, self.camera.project(curve(step as f32 / 12.0)).at));
        }
        self.prop(limb, frame);
        self.sap(limb, grown, frame);

        if limb.parent.is_some() {
            let tip = self.camera.project(curve(1.0));
            let holder = self.camera.project(limb.curve[0]);
            frame.tags.push(Tag {
                limb: ix,
                anchor: tip.at,
                side: if tip.at.x >= holder.at.x { 1.0 } else { -1.0 },
                alpha: ease_in_out((grown - 0.6) / 0.4) * (1.0 - self.haze(tip.depth) * 0.6),
            });
        }
    }

    fn strands(&self, limb: &Limb, grown: f32, frame: &mut Frame) {
        for strand in &limb.strands {
            let start = ease_out((grown - 0.55 - strand.from * 0.25) / 0.2);
            if start <= 0.0 {
                continue;
            }
            let top = self.sway(limb.at(strand.from), limb.seed);
            let length = (strand.length * start).min((top.y - 0.15).max(0.0));
            let swing = noise(self.now * 0.6 + strand.seed, 1.9) * 0.06 * self.look.wind;
            let points: Vec<_> = (0..=6)
                .map(|step| {
                    let t = step as f32 / 6.0;
                    (top + v3((strand.drift + swing) * t * t, -length * t, 0.0), 0.011 * (1.0 - t * 0.7))
                })
                .collect();
            frame.wood.push(self.stroke(&points, Role::Wood, 0.75, 0.75));
        }
    }

    /// The aerial root a finished agent drops, and the light it sends home.
    fn prop(&self, limb: &Limb, frame: &mut Frame) {
        let (Some(ended), Growth::Done) = (limb.ended, limb.state) else { return };
        if limb.parent.is_none() || limb.depth > 1 {
            return;
        }
        let fall = ease_in_out(progress(self.now, ended, PROP_SECONDS)).min(ease_out(self.open * 1.4 - 0.4));
        frame.moving |= fall < 1.0;
        if fall <= 0.0 {
            return;
        }
        let top = self.sway(limb.at(0.62), limb.seed);
        for (shift, width, light) in [(0.0, 0.050, 0.72), (0.035, 0.022, 1.05), (-0.06, 0.020, 0.85)] {
            let points: Vec<_> = (0..=10)
                .map(|step| {
                    let t = step as f32 / 10.0;
                    let along = t * fall;
                    let line = top.lerp(limb.prop + v3(shift * 2.2, 0.0, 0.0), along);
                    let bow = (along * std::f32::consts::PI).sin() * shift;
                    let foot = if fall >= 1.0 { (t - 0.8).max(0.0).powi(2) * 9.0 } else { 0.0 };
                    (line + v3(bow, 0.0, 0.0), width * (1.0 - t * 0.35 + foot))
                })
                .collect();
            frame.wood.push(self.stroke(&points, Role::Wood, light, 1.0));
        }

        // Two pulses home, then quiet.
        let since = self.now - ended;
        if (0.0..PROP_SECONDS + 3.2).contains(&since) && self.look.glow {
            frame.moving = true;
            for delay in [0.3, 1.3] {
                let run = progress(since, delay, 1.7);
                if run > 0.0 && run < 1.0 {
                    let seen = self.camera.project(self.sway(limb.at(1.0 - ease_in_out(run)), limb.seed));
                    let strength = (run * std::f32::consts::PI).sin();
                    self.light(frame, seen.at, seen.scale * 0.34, Role::Sap, strength);
                }
            }
        }
    }

    /// Light moving through a limb whose agent is working, or a steady one that wants an answer.
    fn sap(&self, limb: &Limb, grown: f32, frame: &mut Frame) {
        if !self.look.glow {
            return;
        }
        let breath = 0.5 + 0.5 * (self.now * 2.2 + limb.seed).sin();
        if limb.state == Growth::Waiting {
            frame.moving = true;
            let seen = self.camera.project(self.sway(limb.at(grown), limb.seed));
            self.light(frame, seen.at, seen.scale * 0.55, Role::Attention, 0.45 + breath * 0.45);
            return;
        }
        if limb.state != Growth::Growing {
            return;
        }
        frame.moving = true;
        let pulses = if limb.parent.is_none() { 3 } else { 2 };
        for pulse in 0..pulses {
            let run = (self.now * 0.42 + limb.seed + pulse as f32 / pulses as f32).fract();
            let seen = self.camera.project(self.sway(limb.at(run * grown), limb.seed));
            let edge = (run * std::f32::consts::PI).sin().max(0.0);
            self.light(frame, seen.at, seen.scale * lerp(0.16, 0.26, breath), Role::Sap, edge * 0.85);
        }
        let tip = self.camera.project(self.sway(limb.at(grown), limb.seed));
        self.light(frame, tip.at, tip.scale * 0.62, Role::Sap, 0.24 + breath * 0.16);
    }

    fn light(&self, frame: &mut Frame, at: V2, radius: f32, role: Role, alpha: f32) {
        if alpha > 0.01 {
            frame.glows.push(Glow { at, radius, tone: Tone { role, light: 1.0, alpha, haze: 0.0 } });
        }
    }

    fn leaves(&self, frame: &mut Frame) {
        let grown: Vec<f32> = self.tree.limbs.iter().map(|limb| self.grown(limb)).collect();
        for (ix, leaf) in self.tree.leaves.iter().enumerate() {
            // Thin the plain foliage first; a leaf that means something always shows.
            if leaf.key.is_none() && (leaf.seed * 0.01) > self.look.density {
                continue;
            }
            let limb = &self.tree.limbs[leaf.limb];
            let twig = &limb.twigs[leaf.twig];
            let ready = ((grown[leaf.limb] - 0.35 - twig.from * 0.3) / 0.35).clamp(0.0, 1.0);
            let age = progress(self.now, leaf.born, 0.7);
            frame.moving |= age < 1.0;
            let size = sprout(age.min(ready));
            if size <= 0.01 {
                continue;
            }
            self.leaf(ix, leaf, limb, twig.curve, size, frame);
        }
    }

    fn leaf(&self, ix: usize, leaf: &Leaf, limb: &Limb, twig: [V3; 4], size: f32, frame: &mut Frame) {
        let rest = bezier(twig[0], twig[1], twig[2], twig[3], leaf.along) + leaf.offset;
        let at = self.sway(rest, leaf.seed);
        let seen = self.camera.project(at);
        let mut tone = Tone { role: leaf.role, light: leaf.shade, alpha: 1.0, haze: self.haze(seen.depth) };
        // Light falls from above, so the underside of each canopy is darker.
        tone.light *= lerp(0.72, 1.12, ((leaf.offset.y + 0.3) / 0.75).clamp(0.0, 1.0));
        if leaf.key.is_none() {
            tone.alpha = 0.92;
            if limb.state == Growth::Failed {
                tone.light *= 0.6;
            }
            if limb.state == Growth::Growing && self.look.glow {
                // A soft wave of light crosses a working canopy.
                let wave = (self.now * 0.5 + leaf.seed * 0.004).fract() * 1.6 - 0.3;
                tone.light *= 1.0 + 0.45 * bell(leaf.along - wave, 0.18);
            }
        }
        let mut half = leaf.size * size * seen.scale;
        if leaf.live {
            frame.moving = true;
            let breath = 0.5 + 0.5 * (self.now * 4.0 + leaf.seed).sin();
            half *= 1.05 + breath * 0.25;
            if self.look.glow {
                self.light(frame, seen.at, half * 2.6, leaf.role, 0.35 + breath * 0.3);
            }
        }
        // A new leaf flashes as it opens.
        let fresh = 1.0 - progress(self.now, leaf.born, 1.8);
        if leaf.key.is_some() && fresh > 0.0 && self.now >= leaf.born {
            frame.moving = true;
            tone.light += fresh * 0.5;
            if self.look.glow {
                self.light(frame, seen.at, half * 3.0, leaf.role, fresh * 0.55);
            }
        }
        let sprite =
            Sprite { at: seen.at, half, tone, mirrored: leaf.mirrored, leaf: leaf.key.is_some().then_some(ix as u32) };
        if leaf.offset.z > 0.02 && leaf.key.is_none() {
            frame.back.push(sprite);
            return;
        }
        frame.front.push(sprite);
    }

    fn fireflies(&self, frame: &mut Frame) {
        let working = self.tree.limbs.iter().filter(|limb| limb.state == Growth::Growing).count();
        if working == 0 || !self.look.glow {
            return;
        }
        let mut rng = Rng::from_text(&self.tree.limbs[0].id);
        for _ in 0..(10 + working * 4).min(40) {
            let (base, height, depth) = (rng.range(-4.6, 4.6), rng.range(0.25, 4.8), rng.range(-1.6, 1.6));
            let (pace, seed) = (rng.range(0.05, 0.16), rng.unit() * 100.0);
            let at = v3(
                base + noise(self.now * pace, seed) * 1.1,
                height + noise(self.now * pace * 1.3, seed + 9.0) * 0.7,
                depth,
            );
            let blink = noise(self.now * 0.8 + seed, seed).max(0.0);
            let seen = self.camera.project(at);
            self.light(frame, seen.at, seen.scale * 0.05, Role::Firefly, blink * 0.9 * self.open);
        }
    }

    /// Other sessions as small trees far behind this one.
    fn horizon(&self, neighbours: &[Neighbour], frame: &mut Frame) {
        let appear = ease_out(self.open);
        for (ix, neighbour) in neighbours.iter().enumerate() {
            let side = if ix % 2 == 0 { -1.0 } else { 1.0 };
            let rank = (ix / 2) as f32;
            let mut rng = Rng::from_text(&neighbour.id);
            let base = v3(side * (3.6 + rank * 1.55 + rng.range(-0.25, 0.25)), 0.0, 3.2 + rank * 0.5);
            let tall = lerp(0.65, 1.35, neighbour.size) * appear;
            let foot = self.camera.project(base);
            let head = self.camera.project(base + v3(0.0, tall, 0.0));
            let role = match neighbour.state {
                Growth::Growing => Role::Sap,
                Growth::Waiting => Role::Attention,
                Growth::Failed => Role::Error,
                _ => Role::Foliage,
            };
            let haze = lerp(0.56, 0.68, (rank / 5.0).min(1.0));
            frame.ground.push(Stroke {
                points: vec![(foot.at, 0.045 * foot.scale), (foot.at.lerp(head.at, 0.7), 0.022 * foot.scale)],
                tone: Tone { role: Role::Wood, light: 0.9, alpha: 1.0, haze },
            });
            let crown = tall * 0.52;
            for _ in 0..(18 + neighbour.limbs.min(8) * 4) {
                let direction = v2(rng.range(-1.0, 1.0), rng.range(-0.45, 0.75));
                let at = head.at + v2(direction.x * crown * 1.25, -direction.y * crown * 0.7) * foot.scale;
                frame.horizon.push(Sprite {
                    at,
                    half: rng.range(0.05, 0.10) * foot.scale,
                    tone: Tone { role, light: rng.range(0.6, 1.0), alpha: 0.9, haze },
                    mirrored: rng.unit() > 0.5,
                    leaf: None,
                });
            }
            frame.neighbours.push((neighbour.id.clone(), head.at, (crown * 1.15 * foot.scale).max(16.0)));
        }
    }
}

/// Pushes names on the same side apart so none cover each other.
fn spread_tags(tags: &mut [Tag]) {
    const ROW: f32 = 40.0;
    tags.sort_by(|a, b| (a.side, a.anchor.y).partial_cmp(&(b.side, b.anchor.y)).unwrap_or(std::cmp::Ordering::Equal));
    for ix in 1..tags.len() {
        let (before, after) = tags.split_at_mut(ix);
        let (above, tag) = (&before[ix - 1], &mut after[0]);
        let near = (above.anchor.x - tag.anchor.x).abs() < 190.0;
        if above.side == tag.side && near && tag.anchor.y - above.anchor.y < ROW {
            tag.anchor.y = above.anchor.y + ROW;
        }
    }
}
