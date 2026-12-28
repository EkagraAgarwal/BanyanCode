//! Where the modules of the patch bay stand, and how cables run between them.
//!
//! Every project is a rack of modules in columns. Cables keep to the gutters between the columns
//! and the channels under the rows, so none ever crosses a module.

use rustc_hash::FxHashMap;

pub const GUTTER: f32 = 44.0;
pub const HEIGHT: f32 = 60.0;
const CHANNEL: f32 = 32.0;
const HEAD: f32 = 30.0;
const GAP: f32 = 12.0;
const MODULE: (f32, f32) = (156.0, 260.0);
const LANE: f32 = 7.0;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Rect {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
}

impl Rect {
    pub fn holds(&self, at: Point) -> bool {
        at.0 >= self.x && at.0 <= self.x + self.w && at.1 >= self.y && at.1 <= self.y + self.h
    }

    /// Where a cable comes in.
    pub fn input(&self) -> Point {
        (self.x, self.y + self.h / 2.0)
    }

    /// Where a cable goes out.
    pub fn output(&self) -> Point {
        (self.x + self.w, self.y + self.h / 2.0)
    }
}

pub type Point = (f32, f32);

#[derive(Clone, Copy, Debug, PartialEq)]
struct Seat {
    column: usize,
    row: usize,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Board {
    pub columns: usize,
    /// In the order the modules were given, rack by rack.
    pub modules: Vec<Rect>,
    pub racks: Vec<Rect>,
    pub size: Point,
    seats: Vec<Seat>,
    /// The top of the channel under each row.
    channels: Vec<f32>,
}

impl Board {
    /// `racks` holds the number of modules in each.
    pub fn lay(racks: &[usize], width: f32) -> Self {
        let columns = (((width - GUTTER) / (MODULE.0 + GUTTER)) as usize).clamp(1, 6);
        let module = ((width - GUTTER) / columns as f32 - GUTTER).clamp(MODULE.0.min(width - 2.0 * GUTTER), MODULE.1);
        let mut board = Self { columns, ..Self::default() };
        let mut y = GAP;
        for &count in racks {
            let top = y;
            y += HEAD;
            for start in (0..count).step_by(columns) {
                let row = board.channels.len();
                for column in 0..columns.min(count - start) {
                    let x = GUTTER + column as f32 * (module + GUTTER);
                    board.modules.push(Rect { x, y, w: module, h: HEIGHT });
                    board.seats.push(Seat { column, row });
                }
                y += HEIGHT;
                board.channels.push(y);
                y += CHANNEL;
            }
            board.racks.push(Rect { x: 0.0, y: top, w: width, h: y - top });
            y += GAP;
        }
        board.size = (width, y);
        board
    }

    /// The module in the direction of an arrow key. Stays put at the edge.
    pub fn step(&self, from: usize, right: i32, down: i32) -> usize {
        let Some(seat) = self.seats.get(from) else { return 0 };
        let next = from as i32 + right;
        if right != 0 {
            return next.clamp(0, self.modules.len() as i32 - 1) as usize;
        }
        let row = seat.row as i32 + down;
        let mut same_row = self.seats.iter().enumerate().filter(|(_, other)| other.row as i32 == row);
        same_row
            .clone()
            .find(|(_, other)| other.column == seat.column)
            .or_else(|| same_row.next_back())
            .map_or(from, |(ix, _)| ix)
    }

    /// Cables for `(wire, from, to)`. Cables of one wire share their lanes, so a join reads as one.
    pub fn route(&self, wires: &[(u64, usize, usize)]) -> Vec<Vec<Point>> {
        let mut uprights: FxHashMap<usize, Lanes> = FxHashMap::default();
        let mut levels: FxHashMap<usize, Lanes> = FxHashMap::default();
        let plans: Vec<Plan> = wires.iter().map(|&(wire, from, to)| self.plan(wire, from, to)).collect();
        for plan in &plans {
            let (out, end) = (self.modules[plan.from].output(), self.modules[plan.to].input());
            match plan.channel {
                None => uprights.entry(plan.leave).or_default().claim(plan.wire, out.1, end.1),
                Some(channel) => {
                    let level = self.channels[channel] + CHANNEL / 2.0;
                    uprights.entry(plan.leave).or_default().claim(plan.wire, out.1, level);
                    uprights.entry(plan.arrive).or_default().claim(plan.wire, level, end.1);
                    levels.entry(channel).or_default().claim(plan.wire, out.0, end.0);
                }
            }
        }
        let uprights: FxHashMap<usize, FxHashMap<u64, f32>> =
            uprights.into_iter().map(|(gutter, lanes)| (gutter, lanes.offsets(GUTTER - 18.0))).collect();
        let levels: FxHashMap<usize, FxHashMap<u64, f32>> =
            levels.into_iter().map(|(channel, lanes)| (channel, lanes.offsets(CHANNEL - 10.0))).collect();
        let module = self.modules.first().map_or(0.0, |module| module.w);
        let gutter = |ix: usize, wire: u64| {
            ix as f32 * (module + GUTTER) + GUTTER / 2.0 + uprights.get(&ix).map_or(0.0, |lanes| lanes[&wire])
        };
        plans
            .iter()
            .map(|plan| {
                let (out, end) = (self.modules[plan.from].output(), self.modules[plan.to].input());
                let first = gutter(plan.leave, plan.wire);
                let points = match plan.channel {
                    None => vec![out, (first, out.1), (first, end.1), end],
                    Some(channel) => {
                        let last = gutter(plan.arrive, plan.wire);
                        let level = self.channels[channel] + CHANNEL / 2.0 + levels[&channel][&plan.wire];
                        vec![out, (first, out.1), (first, level), (last, level), (last, end.1), end]
                    }
                };
                let mut path: Vec<Point> = Vec::with_capacity(points.len());
                points.into_iter().for_each(|point| {
                    if path.last() != Some(&point) {
                        path.push(point);
                    }
                });
                path
            })
            .collect()
    }

    fn plan(&self, wire: u64, from: usize, to: usize) -> Plan {
        let (start, end) = (self.seats[from], self.seats[to]);
        let (leave, arrive) = (start.column + 1, end.column);
        // Coming from above, the channel right over the target is the shortest way in.
        let channel = if start.row < end.row { end.row - 1 } else { end.row };
        Plan { wire, from, to, leave, arrive, channel: (leave != arrive).then_some(channel) }
    }
}

struct Plan {
    wire: u64,
    from: usize,
    to: usize,
    leave: usize,
    arrive: usize,
    channel: Option<usize>,
}

/// The stretch each wire needs in one gutter or channel.
#[derive(Default)]
struct Lanes(Vec<(u64, f32, f32)>);

impl Lanes {
    fn claim(&mut self, wire: u64, a: f32, b: f32) {
        let (low, high) = (a.min(b), a.max(b));
        match self.0.iter_mut().find(|known| known.0 == wire) {
            Some(known) => (known.1, known.2) = (known.1.min(low), known.2.max(high)),
            None => self.0.push((wire, low, high)),
        }
    }

    /// Gives stretches that touch a lane each, side by side around the middle.
    fn offsets(mut self, room: f32) -> FxHashMap<u64, f32> {
        self.0.sort_by(|a, b| a.1.total_cmp(&b.1).then(a.0.cmp(&b.0)));
        let mut ends: Vec<f32> = Vec::new();
        let mut lanes = Vec::new();
        for (wire, low, high) in self.0 {
            let lane = ends.iter().position(|end| *end + LANE < low).unwrap_or(ends.len());
            if lane == ends.len() {
                ends.push(high);
            } else {
                ends[lane] = high;
            }
            lanes.push((wire, lane));
        }
        let gap = if ends.len() > 1 { LANE.min(room / (ends.len() - 1) as f32) } else { 0.0 };
        let middle = (ends.len() - 1) as f32 / 2.0;
        lanes.into_iter().map(|(wire, lane)| (wire, (lane as f32 - middle) * gap)).collect()
    }
}

pub fn length(path: &[Point]) -> f32 {
    path.windows(2).map(|pair| span(pair[0], pair[1])).sum()
}

fn span(a: Point, b: Point) -> f32 {
    (a.0 - b.0).abs() + (a.1 - b.1).abs()
}

/// The point at a share of the way along a cable.
pub fn along(path: &[Point], share: f32) -> Point {
    let mut left = length(path) * share.clamp(0.0, 1.0);
    for pair in path.windows(2) {
        let step = span(pair[0], pair[1]);
        if left <= step && step > 0.0 {
            let t = left / step;
            return (pair[0].0 + (pair[1].0 - pair[0].0) * t, pair[0].1 + (pair[1].1 - pair[0].1) * t);
        }
        left -= step;
    }
    path.last().copied().unwrap_or_default()
}

/// How far a point is from a cable.
pub fn distance(path: &[Point], at: Point) -> f32 {
    let near = |a: Point, b: Point| {
        let (x, y) = (at.0.clamp(a.0.min(b.0), a.0.max(b.0)), at.1.clamp(a.1.min(b.1), a.1.max(b.1)));
        (x - at.0).hypot(y - at.1)
    };
    path.windows(2).map(|pair| near(pair[0], pair[1])).fold(f32::MAX, f32::min)
}

/// Where the marker of each cable sits, as a share of its way, clear of the other markers.
pub fn markers(paths: &[Vec<Point>], apart: f32) -> Vec<f32> {
    let mut placed: Vec<Point> = Vec::new();
    paths
        .iter()
        .map(|path| {
            let tries = [0.5, 0.42, 0.58, 0.34, 0.66, 0.26, 0.74, 0.18, 0.82];
            let clear = |share: &f32| {
                placed.iter().all(|other| {
                    let at = along(path, *share);
                    (at.0 - other.0).hypot(at.1 - other.1) >= apart
                })
            };
            let share = tries.into_iter().find(|share| clear(share)).unwrap_or(0.5);
            placed.push(along(path, share));
            share
        })
        .collect()
}
