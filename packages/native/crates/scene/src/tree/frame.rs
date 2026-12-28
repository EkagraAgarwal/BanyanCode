//! One moment of the tree as flat drawing instructions, back to front.

use super::shape::{Leaf, Limb, TIP, TRUNK_TOP, Tree};
use super::{Growth, Role};
use crate::anim::{bell, ease_in_out, ease_out, progress, sprout};
use crate::camera::Camera;
use crate::math::{Rng, V2, V3, bezier, lerp, noise, v2, v3};
use std::f32::consts::PI;

const GROW_SECONDS: f32 = 1.7;
const PROP_SECONDS: f32 = 1.5;
const OPEN_SECONDS: f32 = 1.5;
/// Segments along a limb. Enough to look curved at full zoom.
const STEPS: usize = 25;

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
    /// Leaves drift down from limbs that are working.
    pub falling: bool,
    /// Hanging roots and the neighbouring trees.
    pub scenery: bool,
    /// Share of the foliage to draw, 0 to 1.
    pub density: f32,
}

impl Default for Look {
    fn default() -> Self {
        Self { wind: 1.0, falling: true, scenery: true, density: 1.0 }
    }
}

#[derive(Clone, Debug, Default)]
pub struct Frame {
    pub ground: Vec<Stroke>,
    pub horizon: Vec<Sprite>,
    pub back: Vec<Sprite>,
    /// Everything wooden in one flat colour, so overlapping pieces join without a seam.
    pub wood: Vec<Stroke>,
    /// Lit and shaded faces of the wood, and the sap running through it.
    pub grain: Vec<Stroke>,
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
        self.neighbours.iter().find(|(_, centre, reach)| centre.distance(at) <= *reach).map(|(id, _, _)| id.as_str())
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
        if look.scenery {
            painter.horizon(neighbours, &mut frame);
        }
        if self.limbs.is_empty() {
            return frame;
        }
        frame.moving = painter.open < 1.0;
        painter.ground(&mut frame);
        for ix in (0..self.limbs.len()).rev() {
            painter.limb(ix, &mut frame);
        }
        painter.roots(&mut frame);
        painter.leaves(&mut frame);
        if look.falling && look.wind > 0.0 {
            painter.falling(&mut frame);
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

    fn ground(&self, frame: &mut Frame) {
        let width = (2.4 + self.tree.limbs.len() as f32 * 0.35).min(6.0) * ease_out(self.open * 1.6);
        let line = [(-1.9, 0.0), (-0.8, 0.012), (0.0, 0.016), (0.8, 0.012), (1.9, 0.0)];
        frame.ground.push(self.stroke(
            &line.map(|(along, half)| (v3(width * along, 0.0, 0.0), half)),
            Role::Ground,
            1.0,
            1.0,
        ));
    }

    fn roots(&self, frame: &mut Frame) {
        let open = ease_out(self.open * 1.6);
        for root in &self.tree.roots {
            let at = |t: f32| bezier(root.curve[0], root.curve[1], root.curve[2], root.curve[3], t);
            let half = |t: f32| root.width * (1.0 - t).powf(0.75);
            let points = path(20, |t| (at(t * open), half(t)));
            frame.wood.push(self.stroke(&points, Role::Wood, 1.0, 1.0));
            // Only the outermost roots catch light, or the foot of the trunk turns into stripes.
            let lit = root.toward.x > 0.45;
            if !lit && root.toward.x > -0.7 {
                continue;
            }
            let points = path(14, |x| {
                let t = 0.18 + x * 0.7;
                (at(t * open) + v3(0.0, half(t) * 0.4, 0.0), half(t) * 0.3 * (x * PI).sin())
            });
            let (role, light) = if lit { (Role::WoodLight, 0.9) } else { (Role::Wood, 0.86) };
            frame.grain.push(self.stroke(&points, role, light, 1.0));
        }
    }

    fn limb(&self, ix: usize, frame: &mut Frame) {
        let limb = &self.tree.limbs[ix];
        let grown = self.grown(limb);
        if grown <= 0.0 {
            frame.moving |= self.now >= limb.born;
            return;
        }
        frame.moving |= grown < 1.0;
        let trunk = limb.parent.is_none();
        let faded = if limb.state == Growth::Failed { 0.75 } else { 1.0 };
        let size = grown.sqrt();

        if self.look.scenery {
            self.strands(limb, grown, frame);
        }
        self.prop(limb, frame);
        for twig in &limb.twigs {
            let start = ((grown - twig.from * 0.8) / 0.3).clamp(0.0, 1.0);
            if start <= 0.0 {
                continue;
            }
            let points = path(12, |t| {
                let at = bezier(twig.curve[0], twig.curve[1], twig.curve[2], twig.curve[3], t * start);
                (self.sway(at, limb.seed), twig.radius * (1.15 - t) * start)
            });
            frame.wood.push(self.stroke(&points, Role::Wood, faded, 1.0));
        }

        let curve = |t: f32| self.sway(limb.at(t * grown), limb.seed);
        let half = |t: f32| limb.half_width(t) * size;
        // A limb ends inside its leaves, tapering to nothing.
        let points = path(STEPS, |t| {
            if trunk { (curve(t), half(t)) } else { (curve(t * 0.94), half(t) * ((1.0 - t) * 9.0 + 0.15).min(1.0)) }
        });
        frame.wood.push(self.stroke(&points, Role::Wood, faded, 1.0));

        // One shaded and one lit face, both fading out before the ends so no cut edge shows.
        for (offset, share, role, light) in [(-0.46, 0.40, Role::Wood, 0.84), (0.40, 0.36, Role::WoodLight, 0.93)] {
            let points = path(STEPS, |u| {
                let t = if trunk { 0.05 + u * 0.93 } else { 0.2 + u * 0.72 };
                let shift = half(t) * offset;
                let beside = if trunk { v3(shift, 0.0, 0.0) } else { v3(0.0, shift, 0.0) };
                (curve(t) + beside, half(t) * share * ease_out(u * 4.0) * ease_out((1.0 - u) * 2.2))
            });
            frame.grain.push(self.stroke(&points, role, light * faded, 1.0));
        }

        for step in 0..=12 {
            frame.limb_points.push((ix, self.camera.project(curve(step as f32 / 12.0)).at));
        }
        self.sap(limb, grown, frame);

        if !trunk {
            let tip = self.camera.project(curve(1.0));
            let holder = self.camera.project(limb.curve[0]);
            frame.tags.push(Tag {
                limb: ix,
                anchor: tip.at,
                side: if tip.at.x >= holder.at.x { 1.0 } else { -1.0 },
                alpha: ease_in_out((grown - 0.6) / 0.4),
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
            let points =
                path(9, |t| (top + v3((strand.drift + swing) * t * t, -length * t, 0.0), 0.012 * (1.0 - t * 0.75)));
            frame.wood.push(self.stroke(&points, Role::Wood, 0.78, 1.0));
        }
    }

    /// The aerial roots a finished agent drops, which end in a point until they reach the ground.
    fn prop(&self, limb: &Limb, frame: &mut Frame) {
        let (Some(ended), Growth::Done) = (limb.ended, limb.state) else { return };
        if limb.depth != 1 {
            return;
        }
        let fall = ease_in_out(progress(self.now, ended, PROP_SECONDS)).min(ease_out(self.open * 1.4 - 0.4));
        frame.moving |= fall < 1.0;
        if fall <= 0.0 {
            return;
        }
        let landed = (fall * 8.0 - 7.0).clamp(0.0, 1.0);
        for (shift, width, light) in [(0.0, 0.046, 1.0), (0.05, 0.026, 1.0), (-0.055, 0.030, 0.86)] {
            let curve = [
                limb.at(0.58),
                limb.at(0.63) + v3(shift * 0.6, -0.1, 0.0),
                limb.prop + v3(shift * 1.6, 0.7, 0.0),
                limb.prop + v3(shift * 2.4, 0.0, 0.0),
            ];
            let points = path(17, |t| {
                let at = bezier(curve[0], curve[1], curve[2], curve[3], t * fall);
                // The top moves with its limb and the foot stands still.
                let loose = (1.0 - t * fall).powi(2);
                let foot = (t - 0.78).max(0.0).powi(2) * 13.0 * landed;
                let point = lerp(((1.0 - t) * 5.0).min(1.0), 1.0, landed);
                (at.lerp(self.sway(at, limb.seed), loose), width * (1.25 - t * 0.5 + foot) * point)
            });
            frame.wood.push(self.stroke(&points, Role::Wood, light, 1.0));
        }
        // Two runs of sap carry the result home, then the limb is quiet.
        let since = self.now - ended;
        if self.look.wind > 0.0 && (0.0..PROP_SECONDS + 3.2).contains(&since) {
            frame.moving = true;
            for delay in [0.3, 1.3] {
                let run = progress(since, delay, 1.7);
                if run > 0.0 && run < 1.0 {
                    self.run_of_sap(limb, 1.0 - ease_in_out(run), 1.0, Role::Sap, frame);
                }
            }
        }
    }

    /// Colour moving along the grain of a limb whose agent works, or a steady line when it needs an answer.
    fn sap(&self, limb: &Limb, grown: f32, frame: &mut Frame) {
        if limb.state == Growth::Waiting {
            self.run_of_sap(limb, 0.78, grown, Role::Attention, frame);
            return;
        }
        if limb.state != Growth::Growing {
            return;
        }
        frame.moving |= self.look.wind > 0.0;
        let pace = if self.look.wind > 0.0 { self.now * 0.36 } else { 0.0 };
        let runs = if limb.parent.is_none() { 3 } else { 2 };
        for run in 0..runs {
            let at = (pace + limb.seed + run as f32 / runs as f32).fract();
            self.run_of_sap(limb, at, grown, Role::Sap, frame);
        }
    }

    fn run_of_sap(&self, limb: &Limb, middle: f32, grown: f32, role: Role, frame: &mut Frame) {
        let from = (middle - 0.15).max(if limb.parent.is_none() { 0.02 } else { 0.14 });
        let to = (middle + 0.15).min(0.92);
        if to - from < 0.02 {
            return;
        }
        let points = path(16, |x| {
            let t = lerp(from, to, x);
            let half = (limb.half_width(t) * 0.13).max(0.013) * grown.sqrt() * (x * PI).sin().max(0.0).powf(0.6);
            (self.sway(limb.at(t * grown), limb.seed), half)
        });
        frame.grain.push(self.stroke(&points, role, 1.0, 1.0));
    }

    fn leaves(&self, frame: &mut Frame) {
        let grown: Vec<f32> = self.tree.limbs.iter().map(|limb| self.grown(limb)).collect();
        for (ix, leaf) in self.tree.leaves.iter().enumerate() {
            // Thin the plain foliage first; a leaf that means something always shows.
            if leaf.key.is_none() && (leaf.seed * 0.01) > self.look.density {
                continue;
            }
            let limb = &self.tree.limbs[leaf.limb];
            let tip = ([limb.curve[3]; 4], 0.95);
            let (twig, from) =
                limb.twigs.get(leaf.twig).filter(|_| leaf.twig != TIP).map_or(tip, |t| (t.curve, t.from));
            let ready = ((grown[leaf.limb] - 0.35 - from * 0.3) / 0.35).clamp(0.0, 1.0);
            let age = progress(self.now, leaf.born, 0.7);
            frame.moving |= age < 1.0;
            let size = sprout(age.min(ready));
            if size <= 0.01 {
                continue;
            }
            self.leaf(ix, leaf, limb, twig, size, frame);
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
            if limb.state == Growth::Failed {
                tone.light *= 0.6;
            }
            if limb.state == Growth::Growing && self.look.wind > 0.0 {
                // A brighter wave crosses a working canopy.
                let wave = (self.now * 0.5 + leaf.seed * 0.004).fract() * 1.6 - 0.3;
                tone.light *= 1.0 + 0.45 * bell(leaf.along - wave, 0.18);
            }
        }
        let mut half = leaf.size * size * seen.scale;
        if leaf.live && self.look.wind > 0.0 {
            frame.moving = true;
            half *= 1.1 + 0.16 * (self.now * 4.0 + leaf.seed).sin();
        }
        // A new leaf opens large and bright, then settles.
        let fresh = 1.0 - progress(self.now, leaf.born, 1.8);
        if leaf.key.is_some() && fresh > 0.0 && self.now >= leaf.born {
            frame.moving = true;
            tone.light += fresh * 0.35;
            half *= 1.0 + fresh * 0.35;
        }
        let sprite =
            Sprite { at: seen.at, half, tone, mirrored: leaf.mirrored, leaf: leaf.key.is_some().then_some(ix as u32) };
        if leaf.offset.z > 0.02 && leaf.key.is_none() {
            frame.back.push(sprite);
            return;
        }
        frame.front.push(sprite);
    }

    /// A few leaves drift to the ground under every limb that is working.
    fn falling(&self, frame: &mut Frame) {
        for limb in self.tree.limbs.iter().filter(|limb| limb.state == Growth::Growing && self.now > limb.born + 1.5) {
            for nth in 0..2 {
                let turn = self.now * 0.13 + nth as f32 * 0.5 + limb.seed;
                let fall = turn.fract();
                let mut rng = Rng::from_text(&format!("{}{nth}{}", limb.id, turn as u32));
                let start = limb.at(rng.range(0.5, 1.0));
                let height = start.y * (1.0 - fall * (0.6 + fall * 0.4));
                if height < 0.05 {
                    continue;
                }
                let drift = (fall * 9.0 + nth as f32).sin() * 0.22 + rng.range(-0.45, 0.45);
                let seen = self.camera.project(v3(start.x + drift, height, start.z));
                frame.moving = true;
                frame.front.push(Sprite {
                    at: seen.at,
                    half: 0.07 * seen.scale * (fall * 8.0).min((1.0 - fall) * 6.0).clamp(0.0, 1.0),
                    tone: Tone { role: Role::Foliage, light: 1.1, alpha: 1.0, haze: self.haze(seen.depth) },
                    mirrored: (fall * 14.0).sin() < 0.0,
                    leaf: None,
                });
            }
        }
    }

    /// Other sessions as small trees far behind this one.
    fn horizon(&self, neighbours: &[Neighbour], frame: &mut Frame) {
        let appear = ease_out(self.open);
        for (ix, neighbour) in neighbours.iter().enumerate() {
            let side = if ix % 2 == 0 { -1.0 } else { 1.0 };
            let rank = (ix / 2) as f32;
            let mut rng = Rng::from_text(&neighbour.id);
            // Beside the tree, but never outside a narrow view.
            let edge = (self.camera.viewport.x * 0.5 / self.camera.zoom.value.max(1.0) - 0.7).max(1.6);
            let away = (3.6 + rank * 1.55).min(edge - rank * 0.5) + rng.range(-0.25, 0.25);
            let base = v3(self.camera.focus[0].value + side * away, 0.0, 3.2 + rank * 0.5);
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
            let wood = Tone { role: Role::Wood, light: 0.9, alpha: 1.0, haze };
            let crown = tall * 0.52;
            let point = |across: f32, up: f32| foot.at.lerp(head.at, up) + v2(across * crown * foot.scale, 0.0);
            let thick = |half: f32| half * foot.scale;
            frame
                .ground
                .push(Stroke { points: vec![(foot.at, thick(0.05)), (point(0.0, 0.95), thick(0.02))], tone: wood });
            for (across, from) in [(-0.8, 0.55), (0.75, 0.62)] {
                let points = vec![
                    (point(0.0, from), thick(0.026)),
                    (point(across * 0.35, from + 0.24), thick(0.02)),
                    (point(across, 0.98), thick(0.008)),
                ];
                frame.ground.push(Stroke { points, tone: wood });
            }
            for _ in 0..(26 + neighbour.limbs.min(8) * 5) {
                let direction = v2(rng.range(-1.0, 1.0), rng.range(-0.45, 0.75));
                let at = head.at + v2(direction.x * crown * 1.1, -direction.y * crown * 0.62) * foot.scale;
                frame.horizon.push(Sprite {
                    at,
                    half: rng.range(0.06, 0.11) * foot.scale,
                    tone: Tone { role, light: rng.range(0.6, 1.0), alpha: 1.0, haze },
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

/// Samples a tapered line at `count` even steps from 0 to 1.
fn path(count: usize, at: impl Fn(f32) -> (V3, f32)) -> Vec<(V3, f32)> {
    (0..count).map(|step| at(step as f32 / (count - 1) as f32)).collect()
}
