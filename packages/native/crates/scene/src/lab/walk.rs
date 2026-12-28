//! A walk through the code city at street level: a perspective eye, what hides what, and streets to walk on.
//!
//! The map's x and y are the ground here (`V2`), and height points up.

use std::cmp::Reverse;
use std::collections::{BinaryHeap, HashMap};
use std::f32::consts::{PI, TAU};

use crate::math::{V2, V3, v2, v3};

/// Closest a face may come to the eye.
const NEAR: f32 = 0.012;

/// An upright box standing on, or floating over, the ground.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Block {
    pub middle: V2,
    pub half: V2,
    pub low: f32,
    pub high: f32,
}

impl Block {
    /// Distance on the ground from a point to the nearest wall; zero inside.
    pub fn distance(&self, from: V2) -> f32 {
        let past = v2(
            ((from.x - self.middle.x).abs() - self.half.x).max(0.0),
            ((from.y - self.middle.y).abs() - self.half.y).max(0.0),
        );
        past.length()
    }

    fn span(&self, axis: usize) -> (f32, f32) {
        match axis {
            0 => (self.middle.x - self.half.x, self.middle.x + self.half.x),
            1 => (self.middle.y - self.half.y, self.middle.y + self.half.y),
            _ => (self.low, self.high),
        }
    }

    /// How far along a ray it is hit, as a share of `along`.
    pub fn hit(&self, from: V3, along: V3) -> Option<f32> {
        let axes = [(from.x, along.x), (from.z, along.z), (from.y, along.y)];
        let (mut enter, mut leave) = (0.0f32, f32::INFINITY);
        for (axis, (start, step)) in axes.into_iter().enumerate() {
            let (low, high) = self.span(axis);
            if step.abs() < 1e-7 {
                if start <= low || start >= high {
                    return None;
                }
                continue;
            }
            let (a, b) = ((low - start) / step, (high - start) / step);
            (enter, leave) = (enter.max(a.min(b)), leave.min(a.max(b)));
        }
        (enter < leave).then_some(enter)
    }
}

/// Which face of a block, to shade each side its own way.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Side {
    /// Looks along x.
    X,
    /// Looks along the ground's other axis.
    Y,
    Top,
    Bottom,
}

/// An eye with perspective. At yaw 0 it looks along the ground's y, with x to the right, like the map.
#[derive(Clone, Copy, Debug)]
pub struct Lens {
    pub eye: V3,
    pub yaw: f32,
    size: V2,
    /// Pixels for one unit, one unit away.
    pub focal: f32,
    turn: (f32, f32),
    tip: (f32, f32),
    /// Half the angle worth drawing, with room for the tilt.
    half: f32,
}

impl Lens {
    /// `pitch` above zero looks up.
    pub fn new(eye: V3, yaw: f32, pitch: f32, size: V2) -> Self {
        let focal = size.x.max(size.y * 1.3) * 0.62;
        let half = ((size.x * 0.5 / focal).atan() + pitch.abs() * 0.6 + 0.05).min(1.4);
        Self { eye, yaw, size, focal, turn: yaw.sin_cos(), tip: pitch.sin_cos(), half }
    }

    /// Right, up and away from the eye.
    fn view(&self, point: V3) -> V3 {
        let d = point - self.eye;
        let (sin, cos) = self.turn;
        let (right, ahead) = (d.x * cos - d.z * sin, d.x * sin + d.z * cos);
        let (sin, cos) = self.tip;
        v3(right, d.y * cos - ahead * sin, ahead * cos + d.y * sin)
    }

    fn flat(&self, view: V3) -> V2 {
        self.size * 0.5 + v2(view.x, -view.y) * (self.focal / view.z)
    }

    /// Where a point lands on screen and how far ahead it is, unless it lies behind the eye.
    pub fn project(&self, point: V3) -> Option<(V2, f32)> {
        let view = self.view(point);
        (view.z > NEAR).then(|| (self.flat(view), view.z))
    }

    /// The direction through a place on screen. Its length has no meaning.
    pub fn ray(&self, at: V2) -> V3 {
        let from = (at - self.size * 0.5) / self.focal;
        let (sin, cos) = self.tip;
        let (up, ahead) = (-from.y * cos + sin, cos + from.y * sin);
        let (sin, cos) = self.turn;
        v3(from.x * cos + ahead * sin, up, ahead * cos - from.x * sin)
    }

    /// The horizon's height on screen.
    pub fn horizon(&self) -> f32 {
        self.size.y * 0.5 + self.focal * self.tip.0 / self.tip.1.max(0.05)
    }

    /// A flat shape as seen, cut at the near plane and a little outside the screen. Empty when out of sight.
    pub fn face(&self, corners: &[V3]) -> Vec<V2> {
        let edge = v2(self.size.x * 0.52 / self.focal, self.size.y * 0.54 / self.focal);
        let mut shape: Vec<V3> = corners.iter().map(|corner| self.view(*corner)).collect();
        let planes: [&dyn Fn(V3) -> f32; 5] =
            [&|p| p.z - NEAR, &|p| p.z * edge.x - p.x, &|p| p.z * edge.x + p.x, &|p| p.z * edge.y - p.y, &|p| {
                p.z * edge.y + p.y
            }];
        for plane in planes {
            shape = clip(&shape, plane);
            if shape.len() < 3 {
                return Vec::new();
            }
        }
        shape.into_iter().map(|point| self.flat(point)).collect()
    }

    /// The faces of a block turned to the eye, already cut and flattened.
    pub fn sides(&self, block: &Block, mut draw: impl FnMut(Side, Vec<V2>)) {
        let ((west, east), (south, north), (low, high)) = (block.span(0), block.span(1), block.span(2));
        let mut face = |side: Side, corners: [V3; 4]| {
            let shape = self.face(&corners);
            if !shape.is_empty() {
                draw(side, shape);
            }
        };
        if self.eye.x < west || self.eye.x > east {
            let x = if self.eye.x < west { west } else { east };
            face(Side::X, [v3(x, low, south), v3(x, low, north), v3(x, high, north), v3(x, high, south)]);
        }
        if self.eye.z < south || self.eye.z > north {
            let z = if self.eye.z < south { south } else { north };
            face(Side::Y, [v3(west, low, z), v3(east, low, z), v3(east, high, z), v3(west, high, z)]);
        }
        if self.eye.y > high || self.eye.y < low {
            let (side, y) = if self.eye.y > high { (Side::Top, high) } else { (Side::Bottom, low) };
            face(side, [v3(west, y, south), v3(east, y, south), v3(east, y, north), v3(west, y, north)]);
        }
    }

    /// The angles a block covers, measured from straight ahead, or None when it is out of sight.
    fn angles(&self, block: &Block) -> Option<(f32, f32)> {
        let from = v2(self.eye.x, self.eye.z);
        let angle = |at: V2| (at.x - from.x).atan2(at.y - from.y);
        let middle = turn(angle(block.middle) - self.yaw);
        let (mut low, mut high) = (0.0f32, 0.0f32);
        for (x, y) in [(-1.0, -1.0), (1.0, -1.0), (1.0, 1.0), (-1.0, 1.0)] {
            let corner = block.middle + v2(block.half.x * x, block.half.y * y);
            let off = turn(angle(corner) - self.yaw - middle);
            (low, high) = (low.min(off), high.max(off));
        }
        let (low, high) = (middle + low, middle + high);
        (low < self.half && high > -self.half).then_some((low, high))
    }

    /// The blocks in sight and nearer than `far`, in the order to paint them.
    ///
    /// Sorting by distance is wrong for boxes of different size, so this asks for every pair that shares a
    /// line of sight which one can hide the other, and paints the hidden one first.
    pub fn order(&self, blocks: &[Block], far: f32) -> Vec<usize> {
        let from = v2(self.eye.x, self.eye.z);
        let mut seen: Vec<(usize, f32, (f32, f32))> = blocks
            .iter()
            .enumerate()
            .filter(|(_, block)| block.distance(from) < far)
            .filter_map(|(ix, block)| Some((ix, block.middle.distance(from), self.angles(block)?)))
            .collect();
        seen.sort_by(|a, b| b.1.total_cmp(&a.1));
        let mut done = vec![false; seen.len()];
        let mut order = Vec::with_capacity(seen.len());
        for start in 0..seen.len() {
            let mut stack = vec![(start, 0)];
            while let Some((ix, next)) = stack.pop() {
                if next == 0 && std::mem::replace(&mut done[ix], true) {
                    continue;
                }
                let (block, _, angles) = seen[ix];
                let behind = (next..seen.len()).find(|other| {
                    let (other_block, _, other_angles) = seen[*other];
                    !done[*other]
                        && angles.0 < other_angles.1
                        && other_angles.0 < angles.1
                        && self.hides(&blocks[block], &blocks[other_block])
                });
                match behind {
                    Some(other) => stack.extend([(ix, other + 1), (other, 0)]),
                    None => order.push(block),
                }
            }
        }
        order
    }

    /// Whether `a` can stand in front of any part of `b`.
    fn hides(&self, a: &Block, b: &Block) -> bool {
        let eye = [self.eye.x, self.eye.z, self.eye.y];
        let (mut ab, mut ba) = (true, true);
        for (axis, eye) in eye.into_iter().enumerate() {
            let ((a_low, a_high), (b_low, b_high)) = (a.span(axis), b.span(axis));
            if a_high <= b_low {
                ab &= eye < b_low;
                ba &= eye > a_high;
            } else if b_high <= a_low {
                ba &= eye < a_low;
                ab &= eye > b_high;
            }
        }
        let from = v2(self.eye.x, self.eye.z);
        ab && (!ba || a.middle.distance(from) < b.middle.distance(from))
    }

    /// Whether nothing stands between the eye and a point.
    pub fn sees(&self, point: V3, blocks: &[Block]) -> bool {
        let along = point - self.eye;
        blocks.iter().all(|block| block.hit(self.eye, along).is_none_or(|share| share > 0.995))
    }
}

/// The part of a flat shape on the side of a plane where `side` is positive.
fn clip(shape: &[V3], side: &dyn Fn(V3) -> f32) -> Vec<V3> {
    let mut kept = Vec::with_capacity(shape.len() + 1);
    for (ix, b) in shape.iter().enumerate() {
        let a = shape[(ix + shape.len() - 1) % shape.len()];
        let (sa, sb) = (side(a), side(*b));
        if (sa >= 0.0) != (sb >= 0.0) {
            kept.push(a.lerp(*b, sa / (sa - sb)));
        }
        if sb >= 0.0 {
            kept.push(*b);
        }
    }
    kept
}

/// The same angle between minus and plus half a turn.
pub fn turn(angle: f32) -> f32 {
    (angle + PI).rem_euclid(TAU) - PI
}

/// Side of a square of the index over the buildings.
const LOT: f32 = 0.5;
/// Side of a square of the grid routes are searched on.
const STEP: f32 = 0.04;
/// How far people keep from walls: as much as fits, tried in this order.
const CLEAR: [f32; 2] = [0.05, 0.022];
/// Squares a search may look at before it gives up.
const LIMIT: usize = 120_000;

/// The buildings, ready to ask where one can walk.
#[derive(Clone, Debug, Default)]
pub struct Streets {
    pub blocks: Vec<Block>,
    lots: HashMap<(i32, i32), Vec<u32>>,
}

impl Streets {
    pub fn new(blocks: Vec<Block>) -> Self {
        let mut lots: HashMap<(i32, i32), Vec<u32>> = HashMap::new();
        for (ix, block) in blocks.iter().enumerate() {
            let reach = block.half + v2(CLEAR[0], CLEAR[0]);
            let (low, high) = (lot(block.middle - reach), lot(block.middle + reach));
            for x in low.0..=high.0 {
                for y in low.1..=high.1 {
                    lots.entry((x, y)).or_default().push(ix as u32);
                }
            }
        }
        Self { blocks, lots }
    }

    /// Whether a person fits here, `clear` from every wall.
    pub fn free(&self, at: V2, clear: f32) -> bool {
        self.lots.get(&lot(at)).is_none_or(|lot| {
            lot.iter().all(|ix| {
                let block = &self.blocks[*ix as usize];
                (at.x - block.middle.x).abs() >= block.half.x + clear
                    || (at.y - block.middle.y).abs() >= block.half.y + clear
            })
        })
    }

    /// Whether one can walk straight from `a` to `b`.
    pub fn open(&self, a: V2, b: V2, clear: f32) -> bool {
        let steps = (a.distance(b) / (LOT * 0.25)).ceil().max(1.0) as usize;
        let mut last = None;
        (0..=steps).all(|step| {
            let (x, y) = lot(a.lerp(b, step as f32 / steps as f32));
            if last.replace((x, y)) == Some((x, y)) {
                return true;
            }
            (x - 1..=x + 1).flat_map(|x| (y - 1..=y + 1).map(move |y| (x, y))).all(|key| {
                self.lots.get(&key).is_none_or(|lot| {
                    lot.iter().all(|ix| {
                        let block = &self.blocks[*ix as usize];
                        // A hair less, so that standing right at the limit is allowed.
                        let half = block.half + v2(clear - 1e-4, clear - 1e-4);
                        let wide = Block { half, low: -1.0, high: 1.0, ..*block };
                        let along = v3(b.x - a.x, 0.0, b.y - a.y);
                        wide.hit(v3(a.x, 0.0, a.y), along).is_none_or(|share| share >= 1.0)
                    })
                })
            })
        })
    }

    /// Where someone working at a building stands: before the wall with the most room in front of it.
    pub fn door(&self, ix: usize) -> V2 {
        let block = &self.blocks[ix];
        let spots = [v2(0.0, -1.0), v2(1.0, 0.0), v2(-1.0, 0.0), v2(0.0, 1.0)].map(|out| {
            let wall = block.middle + v2(out.x * block.half.x, out.y * block.half.y);
            let room = (1..=14).take_while(|step| self.free(wall + out * (*step as f32 * STEP), 0.02)).count();
            (room, wall + out * (room as f32 * STEP * 0.5).clamp(CLEAR[1] + 0.004, 0.11))
        });
        let mut best = spots[0];
        for spot in spots {
            if spot.0 > best.0 {
                best = spot;
            }
        }
        best.1
    }

    /// A straight way up to a place, as long as fits, for when one comes from nowhere.
    pub fn approach(&self, door: V2, building: V2, length: f32) -> Route {
        let out = (door - building).normalized();
        let base = out.y.atan2(out.x);
        let mut best = door;
        for step in 0..16 {
            let side = if step % 2 == 0 { 1.0 } else { -1.0 };
            let (sin, cos) = (base + side * ((step + 1) / 2) as f32 * TAU / 16.0).sin_cos();
            let far = (1..=10)
                .map(|part| door + v2(cos, sin) * (length * part as f32 / 10.0))
                .take_while(|at| self.open(door, *at, CLEAR[1]))
                .last();
            if let Some(far) = far.filter(|far| far.distance(door) > best.distance(door) + length * 0.15) {
                best = far;
            }
        }
        Route::new(vec![best, door])
    }

    /// A way between two places that keeps clear of every building, or None when there is none nearby.
    pub fn route(&self, from: V2, to: V2) -> Option<Route> {
        CLEAR.into_iter().find_map(|clear| self.search(from, to, clear))
    }

    fn search(&self, from: V2, to: V2, clear: f32) -> Option<Route> {
        if self.open(from, to, clear) {
            return Some(Route::new(vec![from, to]));
        }
        // The two ends stand at a door, which may be nearer to its wall than the way in between.
        let start = self.step_out(from, clear)?;
        let end = self.step_out(to, clear)?;
        let at = |cell: (i32, i32)| start + v2(cell.0 as f32, cell.1 as f32) * STEP;
        let mut cost: HashMap<(i32, i32), f32> = HashMap::from([((0, 0), 0.0)]);
        let mut came: HashMap<(i32, i32), (i32, i32)> = HashMap::new();
        let mut queue = BinaryHeap::from([(Reverse(Rank(0.0)), (0, 0))]);
        let mut looked = 0;
        let mut found = None;
        while let Some((Reverse(Rank(rank)), cell)) = queue.pop() {
            let spent = cost[&cell];
            let left = at(cell).distance(end);
            if rank > spent + left * 1.2 + 1e-3 {
                continue;
            }
            if left < STEP * 1.5 && self.open(at(cell), end, clear) {
                found = Some(cell);
                break;
            }
            looked += 1;
            if looked > LIMIT {
                return None;
            }
            for (x, y) in [(1, 0), (-1, 0), (0, 1), (0, -1), (1, 1), (1, -1), (-1, 1), (-1, -1)] {
                let next = (cell.0 + x, cell.1 + y);
                let spent = spent + STEP * ((x * x + y * y) as f32).sqrt();
                if cost.get(&next).is_some_and(|known| *known <= spent) || !self.open(at(cell), at(next), clear) {
                    continue;
                }
                cost.insert(next, spent);
                came.insert(next, cell);
                queue.push((Reverse(Rank(spent + at(next).distance(end) * 1.2)), next));
            }
        }
        let mut cell = found?;
        let mut points = vec![end, at(cell)];
        while let Some(before) = came.get(&cell) {
            cell = *before;
            points.push(at(cell));
        }
        points.reverse();
        let mut points = self.straighten(&points, clear);
        points.insert(0, from);
        points.push(to);
        Some(Route::new(points))
    }

    /// The nearest place with room enough that can be reached straight away.
    fn step_out(&self, from: V2, clear: f32) -> Option<V2> {
        if self.free(from, clear) {
            return Some(from);
        }
        (1..=6)
            .flat_map(|ring| (0..16).map(move |step| (ring as f32 * STEP * 0.5, step as f32 * TAU / 16.0)))
            .map(|(far, angle)| from + v2(angle.cos(), angle.sin()) * far)
            .find(|at| self.free(*at, clear) && self.open(from, *at, CLEAR[1].min(clear)))
    }

    /// Leaves out every point that can be walked past in a straight line.
    fn straighten(&self, points: &[V2], clear: f32) -> Vec<V2> {
        let mut kept = vec![points[0]];
        let mut ix = 0;
        while ix + 1 < points.len() {
            let mut next = ix + 1;
            while next + 1 < points.len() && self.open(points[ix], points[next + 1], clear) {
                next += 1;
            }
            kept.push(points[next]);
            ix = next;
        }
        kept
    }

    /// How far one can back away from a place in a direction before a wall comes too near.
    pub fn room(&self, from: V2, out: V2, most: f32) -> f32 {
        let pace = 0.01;
        let steps = (most / pace) as usize;
        (1..=steps).take_while(|step| self.free(from + out * (*step as f32 * pace), CLEAR[1])).count() as f32 * pace
    }

    /// Moves someone and lets them slide along walls instead of through them.
    pub fn slide(&self, from: V2, by: V2, clear: f32) -> V2 {
        let parts = (by.length() / STEP).ceil().max(1.0);
        let mut at = from;
        for _ in 0..parts as usize {
            for step in [v2(by.x / parts, 0.0), v2(0.0, by.y / parts)] {
                // Someone already too near to a wall must be able to walk away from it.
                let nearest = |at: V2| self.nearest(at);
                if self.free(at + step, clear) || (!self.free(at, clear) && nearest(at + step) > nearest(at)) {
                    at += step;
                }
            }
        }
        at
    }

    fn nearest(&self, at: V2) -> f32 {
        let near = self.lots.get(&lot(at)).into_iter().flatten();
        near.map(|ix| self.blocks[*ix as usize].distance(at)).fold(f32::MAX, f32::min)
    }
}

fn lot(at: V2) -> (i32, i32) {
    ((at.x / LOT).floor() as i32, (at.y / LOT).floor() as i32)
}

#[derive(Clone, Copy, PartialEq)]
struct Rank(f32);

impl Eq for Rank {}

impl PartialOrd for Rank {
    fn partial_cmp(&self, other: &Self) -> Option<std::cmp::Ordering> {
        Some(self.cmp(other))
    }
}

impl Ord for Rank {
    fn cmp(&self, other: &Self) -> std::cmp::Ordering {
        self.0.total_cmp(&other.0)
    }
}

/// A line of straight pieces to walk along.
#[derive(Clone, Debug, PartialEq)]
pub struct Route {
    points: Vec<V2>,
    /// How far along each point lies.
    marks: Vec<f32>,
}

impl Route {
    pub fn new(points: Vec<V2>) -> Self {
        let mut far = 0.0;
        let marks = (0..points.len())
            .map(|ix| {
                far += if ix > 0 { points[ix].distance(points[ix - 1]) } else { 0.0 };
                far
            })
            .collect();
        Self { points, marks }
    }

    pub fn length(&self) -> f32 {
        self.marks.last().copied().unwrap_or(0.0)
    }

    pub fn points(&self) -> &[V2] {
        &self.points
    }

    /// The place this far along, held at both ends.
    pub fn at(&self, far: f32) -> V2 {
        let next = self.marks.partition_point(|mark| *mark < far);
        match next {
            0 => self.points.first().copied().unwrap_or_default(),
            _ if next >= self.points.len() => self.points.last().copied().unwrap_or_default(),
            _ => {
                let (a, b) = (self.marks[next - 1], self.marks[next]);
                self.points[next - 1].lerp(self.points[next], (far - a) / (b - a).max(1e-6))
            }
        }
    }

    /// The way one faces this far along.
    pub fn heading(&self, far: f32) -> V2 {
        (self.at(far + 0.03) - self.at(far - 0.03)).normalized()
    }

    /// Left and right footprints between two places on the way: where, and which way the foot points.
    pub fn steps(&self, from: f32, to: f32, stride: f32) -> Vec<(V2, V2)> {
        let first = (from.max(0.0) / stride).ceil() as usize;
        let last = (to.min(self.length()) / stride).floor() as usize;
        (first..=last)
            .filter(|_| to > from)
            .map(|step| {
                let far = step as f32 * stride;
                let ahead = self.heading(far);
                let side = if step % 2 == 0 { 1.0 } else { -1.0 };
                (self.at(far) + ahead.perp() * (side * stride * 0.3), ahead)
            })
            .collect()
    }
}

/// How tall a person is.
pub const TALL: f32 = 0.115;

/// The parts of a small voxel figure, facing the quarter turn nearest to `ahead`. The last one is the head.
/// `stride` from -1 to 1 swings the legs.
pub fn figure(at: V2, ahead: V2, stride: f32) -> [Block; 6] {
    let cube = TALL / 8.0;
    let along_x = ahead.x.abs() > ahead.y.abs();
    let place = |side: f32, front: f32| if along_x { at + v2(front, side) } else { at + v2(side, front) };
    let size = |side: f32, front: f32| if along_x { v2(front, side) } else { v2(side, front) };
    let part = |side: f32, front: f32, half: V2, low: f32, high: f32| Block {
        middle: place(side * cube, front * cube),
        half: half * cube,
        low: low * cube,
        high: high * cube,
    };
    [
        part(-0.75, stride, size(0.6, 0.7), 0.0, 2.6),
        part(0.75, -stride, size(0.6, 0.7), 0.0, 2.6),
        part(-1.9, -stride * 0.8, size(0.4, 0.6), 2.8, 5.2),
        part(1.9, stride * 0.8, size(0.4, 0.6), 2.8, 5.2),
        part(0.0, 0.0, size(1.45, 0.85), 2.6, 5.4),
        part(0.0, 0.0, size(1.25, 1.25), 5.5, 8.0),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::math::Rng;

    fn block(x: f32, y: f32, half: f32, high: f32) -> Block {
        Block { middle: v2(x, y), half: v2(half, half), low: 0.0, high }
    }

    /// A crooked town of separate buildings around the origin, which stays empty.
    fn town(seed: u64) -> Vec<Block> {
        let mut rng = Rng::new(seed);
        let mut blocks = Vec::new();
        for x in -7..=7 {
            for y in -7..=7 {
                if (x, y) == (0, 0) || rng.unit() < 0.15 {
                    continue;
                }
                let half = rng.range(0.05, 0.17);
                let room = 0.2 - half;
                let at = v2(x as f32 * 0.5, y as f32 * 0.5) + v2(rng.range(-room, room), rng.range(-room, room));
                blocks.push(block(at.x, at.y, half, rng.range(0.1, 1.0)));
            }
        }
        blocks
    }

    #[test]
    fn projection_has_perspective_and_the_ray_undoes_it() {
        let lens = Lens::new(v3(0.0, 0.1, 0.0), 0.0, 0.0, v2(1000.0, 600.0));
        let (straight, away) = lens.project(v3(0.0, 0.1, 2.0)).expect("in front");
        assert_eq!((straight, away), (v2(500.0, 300.0), 2.0));
        let near = lens.project(v3(0.5, 0.1, 1.0)).expect("in front").0.x - 500.0;
        let far = lens.project(v3(0.5, 0.1, 2.0)).expect("in front").0.x - 500.0;
        assert!(near > 0.0 && (near - far * 2.0).abs() < 0.01);
        assert!(lens.project(v3(0.0, 0.1, -1.0)).is_none());
        assert_eq!(lens.horizon(), 300.0);

        let lens = Lens::new(v3(0.3, 0.2, -0.4), 2.1, 0.2, v2(900.0, 600.0));
        for at in [v2(100.0, 80.0), v2(450.0, 300.0), v2(870.0, 590.0)] {
            let back = lens.project(lens.eye + lens.ray(at) * 3.0).expect("in front").0;
            assert!(back.distance(at) < 0.05, "{back:?} {at:?}");
        }
    }

    #[test]
    fn faces_crossing_the_eye_are_cut_and_stay_near_the_screen() {
        let lens = Lens::new(v3(0.0, 0.1, 0.0), 0.3, 0.1, v2(1000.0, 600.0));
        let ground = [v3(-9.0, 0.0, -9.0), v3(9.0, 0.0, -9.0), v3(9.0, 0.0, 9.0), v3(-9.0, 0.0, 9.0)];
        let shape = lens.face(&ground);
        assert!(shape.len() >= 4);
        for point in &shape {
            assert!(point.x > -60.0 && point.x < 1060.0 && point.y > -60.0 && point.y < 660.0, "{point:?}");
        }
        let behind = ground.map(|corner| v3(corner.x * 0.1, corner.y, corner.z * 0.05 - 3.0));
        assert!(Lens::new(v3(0.0, 0.1, 0.0), 0.0, 0.0, v2(1000.0, 600.0)).face(&behind).is_empty());
    }

    /// Follows many rays: whichever box a ray meets first must have been painted last.
    #[test]
    fn nearer_walls_are_painted_later() {
        for seed in 0..12 {
            let mut blocks = town(seed);
            blocks.extend(figure(v2(0.03, 0.2), v2(0.0, 1.0), 0.5));
            let yaw = seed as f32 * 0.7;
            let lens = Lens::new(v3(0.0, 0.13, 0.0), yaw, 0.05, v2(1200.0, 700.0));
            let order = lens.order(&blocks, 20.0);
            let rank: HashMap<usize, usize> = order.iter().enumerate().map(|(rank, ix)| (*ix, rank)).collect();
            assert_eq!(rank.len(), order.len(), "painted twice");
            for x in 0..60 {
                for y in 0..12 {
                    let along = lens.ray(v2(x as f32 * 20.0 + 3.0, y as f32 * 58.0 + 2.0));
                    let mut hits: Vec<(f32, usize)> = blocks
                        .iter()
                        .enumerate()
                        .filter_map(|(ix, block)| Some((block.hit(lens.eye, along)?, ix)))
                        .collect();
                    hits.sort_by(|a, b| a.0.total_cmp(&b.0));
                    for pair in hits.windows(2) {
                        assert!(rank[&pair[0].1] > rank[&pair[1].1], "seed {seed}: {pair:?}");
                    }
                }
            }
        }
    }

    #[test]
    fn a_long_wall_hides_a_block_whose_middle_is_nearer() {
        let wall = Block { middle: v2(3.0, 1.0), half: v2(3.2, 0.05), low: 0.0, high: 0.5 };
        let blocks = [wall, block(0.0, 1.5, 0.1, 0.5)];
        let lens = Lens::new(v3(0.0, 0.1, 0.0), 0.0, 0.0, v2(1000.0, 600.0));
        assert_eq!(lens.order(&blocks, 20.0), [1, 0]);
        assert!(!lens.sees(v3(0.0, 0.1, 1.39), &blocks) && lens.sees(v3(-0.5, 0.1, 1.4), &blocks));
    }

    #[test]
    fn routes_keep_clear_of_every_building() {
        for seed in 0..10 {
            let streets = Streets::new(town(seed));
            let mut rng = Rng::new(seed + 90);
            for _ in 0..12 {
                let pick = |rng: &mut Rng| (rng.unit() * streets.blocks.len() as f32) as usize;
                let (a, b) = (streets.door(pick(&mut rng)), streets.door(pick(&mut rng)));
                let route = streets.route(a, b).expect("the town has streets");
                assert!(route.at(0.0).distance(a) < 1e-3 && route.at(route.length()).distance(b) < 1e-3);
                assert!(route.length() < a.distance(b) * 1.6 + 0.6, "a detour: {} {}", route.length(), a.distance(b));
                let samples = (route.length() / 0.01) as usize;
                for step in 0..=samples {
                    let at = route.at(step as f32 * 0.01);
                    assert!(streets.free(at, CLEAR[1] - 2e-3), "seed {seed}: through a wall at {at:?}");
                }
            }
        }
    }

    #[test]
    fn a_walled_in_place_has_no_route() {
        let ring: Vec<Block> = (0..24)
            .map(|step| (step as f32 * TAU / 24.0).sin_cos())
            .map(|(sin, cos)| block(cos, sin, 0.16, 1.0))
            .collect();
        assert_eq!(Streets::new(ring).route(v2(0.0, 0.0), v2(3.0, 0.0)), None);
    }

    #[test]
    fn walking_into_a_wall_slides_along_it() {
        let streets = Streets::new(vec![block(0.0, 1.0, 0.2, 1.0)]);
        let at = streets.slide(v2(0.0, 0.7), v2(0.1, 0.5), 0.05);
        assert!((at.x - 0.1).abs() < 1e-4 && at.y < 0.7501, "{at:?}");
        assert!(streets.free(at, 0.049));
        let room = streets.room(v2(0.0, 0.0), v2(0.0, 1.0), 2.0);
        assert!((0.76..0.79).contains(&room), "{room}");
        assert_eq!(streets.room(v2(0.0, 0.0), v2(0.0, -1.0), 0.5), 0.5);
    }

    #[test]
    fn footprints_alternate_beside_the_way() {
        let route = Route::new(vec![v2(0.0, 0.0), v2(1.0, 0.0)]);
        let steps = route.steps(0.5, 2.0, 0.1);
        assert_eq!(steps.len(), 6);
        assert!(steps.windows(2).all(|pair| pair[0].0.y * pair[1].0.y < 0.0 && pair[0].0.x < pair[1].0.x));
        assert!(route.steps(0.5, 0.2, 0.1).is_empty());
    }
}
