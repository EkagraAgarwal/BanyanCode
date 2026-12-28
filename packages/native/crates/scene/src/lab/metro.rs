//! A transit map: stations on a grid, joined by horizontal, vertical and diagonal track.
//!
//! Lines run from left to right where they can. A seeded search with a fixed number of steps moves stations about
//! until few lines cross, so the same lines always give the same map.

use std::collections::{BTreeMap, HashMap, HashSet, VecDeque};

use crate::math::{Rng, V2, v2};

type Cell = (i32, i32);

const STEPS: usize = 40_000;
/// Cells of the grid for every station, and how much wider than high the map is.
const ROOM: f32 = 4.6;
const WIDE: f32 = 1.7;
/// Between two lines that share a piece of track, in cells.
pub const GAP: f32 = 0.11;

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Map {
    pub stations: Vec<V2>,
    /// The track of each line, ready to draw. Lines on one piece of track lie side by side.
    pub tracks: Vec<Vec<V2>>,
    pub size: V2,
    /// Grid cells each pair of neighbours is joined through, both ends included.
    routes: BTreeMap<(u32, u32), Vec<Cell>>,
}

struct Plan {
    cells: Vec<Cell>,
    edges: Vec<(u32, u32)>,
    /// Edges that touch each station.
    near: Vec<Vec<u32>>,
    /// Neighbours along a line: before, at, after.
    bends: Vec<(u32, u32, u32)>,
    at_bend: Vec<Vec<u32>>,
    size: Cell,
}

/// Cells from one station to the next: diagonal in the middle, so the line leaves and arrives straight.
fn route(from: Cell, to: Cell) -> Vec<Cell> {
    let (dx, dy) = (to.0 - from.0, to.1 - from.1);
    let diagonal = dx.abs().min(dy.abs());
    let straight = dx.abs().max(dy.abs()) - diagonal;
    let along = if dx.abs() > dy.abs() { (dx.signum(), 0) } else { (0, dy.signum()) };
    let before = straight / 2;
    let mut cells = vec![from];
    let mut at = from;
    for step in 0..straight + diagonal {
        let turn = step >= before && step < before + diagonal;
        let by = if turn { (dx.signum(), dy.signum()) } else { along };
        at = (at.0 + by.0, at.1 + by.1);
        cells.push(at);
    }
    cells
}

fn cross(a: V2, b: V2) -> f32 {
    a.x * b.y - a.y * b.x
}

/// How badly two routes get in each other's way.
fn clash(a: &[Cell], b: &[Cell]) -> f32 {
    let apart = |of: fn(&Cell) -> i32| {
        let span = |cells: &[Cell]| {
            let ends = (of(&cells[0]), of(&cells[cells.len() - 1]));
            (ends.0.min(ends.1), ends.0.max(ends.1))
        };
        let (a, b) = (span(a), span(b));
        a.1 < b.0 || b.1 < a.0
    };
    if apart(|cell| cell.0) || apart(|cell| cell.1) {
        return 0.0;
    }
    let mut cost = 0.0;
    let ends = |cells: &[Cell]| [cells[0], cells[cells.len() - 1]];
    let shared = ends(a).iter().any(|end| ends(b).contains(end));
    for (ix, cell) in a.iter().enumerate() {
        let Some(other) = b.iter().position(|other| other == cell) else { continue };
        // Two routes that go the same way are drawn side by side, which is fine but not pretty.
        let together = ix + 1 < a.len() && other + 1 < b.len() && a[ix + 1] == b[other + 1];
        let inner = |ix: usize, cells: &[Cell]| ix > 0 && ix + 1 < cells.len();
        if together {
            cost += 5.0;
        } else if inner(ix, a) && inner(other, b) {
            cost += if shared { 8.0 } else { 16.0 };
        }
    }
    for pair in a.windows(2).filter(|pair| pair[0].1 != pair[1].1 && pair[0].0 != pair[1].0) {
        // Two diagonals of one square cross without sharing a cell.
        let (up, down) = ((pair[0].0, pair[1].1), (pair[1].0, pair[0].1));
        if b.windows(2).any(|other| (other[0], other[1]) == (up, down) || (other[1], other[0]) == (up, down)) {
            cost += 16.0;
        }
    }
    cost
}

fn heading(cells: &[Cell], last: bool) -> V2 {
    let at = if last { cells.len() - 1 } else { 1 };
    v2((cells[at].0 - cells[at - 1].0) as f32, (cells[at].1 - cells[at - 1].1) as f32)
}

impl Plan {
    fn new(count: usize, lines: &[Vec<u32>]) -> Self {
        let mut edges: Vec<(u32, u32)> =
            lines.iter().flat_map(|line| line.windows(2).map(|pair| (pair[0], pair[1]))).collect();
        edges.sort_unstable();
        edges.dedup();
        let mut bends: Vec<(u32, u32, u32)> =
            lines.iter().flat_map(|line| line.windows(3).map(|stops| (stops[0], stops[1], stops[2]))).collect();
        bends.sort_unstable();
        bends.dedup();
        let (mut near, mut at_bend) = (vec![Vec::new(); count], vec![Vec::new(); count]);
        for (ix, (from, to)) in edges.iter().enumerate() {
            near[*from as usize].push(ix as u32);
            near[*to as usize].push(ix as u32);
        }
        for (ix, (before, at, after)) in bends.iter().enumerate() {
            [before, at, after].iter().for_each(|stop| at_bend[**stop as usize].push(ix as u32));
        }
        // Lines run from left to right where they can: a station starts out by how far along its lines it is.
        let mut along = vec![(0.0f32, 0.0f32); count];
        for line in lines {
            for (ix, stop) in line.iter().enumerate() {
                let sum = &mut along[*stop as usize];
                *sum = (sum.0 + ix as f32 / (line.len() - 1).max(1) as f32, sum.1 + 1.0);
            }
        }
        let width = ((count as f32 * ROOM).sqrt() * WIDE.sqrt()).ceil().max(6.0) as i32;
        let height = (width as f32 / WIDE).ceil() as i32;
        let mut taken = HashSet::new();
        let mut cells = vec![(0, 0); count];
        let mut placed = vec![false; count];
        // The first lines are the heaviest, so they go in the middle.
        for (ix, line) in lines.iter().enumerate() {
            let side = if ix % 2 == 0 { 1 } else { -1 };
            let row = height / 2 + side * ((ix as i32 + 1) / 2) * (height / (lines.len() as i32 + 1)).max(1);
            for stop in line {
                if std::mem::replace(&mut placed[*stop as usize], true) {
                    continue;
                }
                let (sum, many) = along[*stop as usize];
                let x = (sum / many.max(1.0) * (width - 1) as f32).round() as i32;
                let free = (0..).flat_map(|by| [row + by, row - by]).find(|y| !taken.contains(&(x, *y))).unwrap_or(row);
                taken.insert((x, free));
                cells[*stop as usize] = (x, free);
            }
        }
        Self { cells, edges, near, bends, at_bend, size: (width, height) }
    }

    fn route(&self, edge: u32) -> Vec<Cell> {
        let (from, to) = self.edges[edge as usize];
        route(self.cells[from as usize], self.cells[to as usize])
    }

    /// The part of the cost that depends on where these stations are.
    fn cost(&self, moved: &[u32], routes: &[Vec<Cell>]) -> f32 {
        let mut cost = 0.0;
        let mut edges: Vec<u32> = moved.iter().flat_map(|stop| self.near[*stop as usize].iter().copied()).collect();
        edges.sort_unstable();
        edges.dedup();
        for edge in &edges {
            let cells = &routes[*edge as usize];
            let (from, to) = (cells[0], cells[cells.len() - 1]);
            let (dx, dy) = ((to.0 - from.0) as f32, (to.1 - from.1).abs() as f32);
            let long = dx.abs().max(dy);
            cost += (long - 2.0).abs() * 1.2 + if dy > 0.0 && dx != 0.0 && dy != dx.abs() { 0.8 } else { 0.0 };
            cost += if dx < 0.0 { 2.0 } else { 0.0 };
            for (other, cells_there) in routes.iter().enumerate() {
                let twice = edges.binary_search(&(other as u32)).is_ok() && other as u32 >= *edge;
                if !twice {
                    cost += clash(cells, cells_there);
                }
            }
            let (own_from, own_to) = self.edges[*edge as usize];
            for (stop, cell) in self.cells.iter().enumerate() {
                let stop = stop as u32;
                if stop != own_from && stop != own_to && !moved.contains(&stop) && cells.contains(cell) {
                    cost += 40.0;
                }
            }
        }
        for stop in moved {
            let cell = self.cells[*stop as usize];
            cost += routes.iter().filter(|cells| cells[1..cells.len() - 1].contains(&cell)).count() as f32 * 40.0;
            // Away from the middle costs a little, which keeps the map compact.
            cost += ((cell.1 - self.size.1 / 2).abs() as f32) * 0.08;
        }
        let mut bends: Vec<u32> = moved.iter().flat_map(|stop| self.at_bend[*stop as usize].iter().copied()).collect();
        bends.sort_unstable();
        bends.dedup();
        for bend in bends {
            let (before, at, after) = self.bends[bend as usize];
            let edge = |from: u32, to: u32| self.edges.binary_search(&(from, to)).ok();
            let (Some(into), Some(out)) = (edge(before, at), edge(at, after)) else { continue };
            let (a, b) = (heading(&routes[into], true), heading(&routes[out], false));
            let turn = cross(a, b).atan2(a.dot(b)).abs();
            cost += turn * turn * 2.2;
        }
        cost
    }

    fn fits(&self, to: Cell) -> bool {
        (0..self.size.0).contains(&to.0) && (0..self.size.1).contains(&to.1)
    }

    fn search(&mut self, lines: &[Vec<u32>]) {
        if self.cells.len() < 2 {
            return;
        }
        let mut rng = Rng::new(0x6d65_7472_6f00 + self.cells.len() as u64);
        let mut pick = |many: usize| (rng.next_u64() % many.max(1) as u64) as usize;
        let mut routes: Vec<Vec<Cell>> = (0..self.edges.len() as u32).map(|edge| self.route(edge)).collect();
        let mut taken: HashMap<Cell, u32> =
            self.cells.iter().enumerate().map(|(ix, cell)| (*cell, ix as u32)).collect();
        let everyone: Vec<u32> = (0..self.cells.len() as u32).collect();
        let mut now = 0.0;
        let (mut best, mut kept) = (0.0, self.cells.clone());
        for step in 0..STEPS {
            let heat = 12.0 * (1.0 - step as f32 / STEPS as f32).powi(2);
            // Mostly one station; sometimes a piece of a line, which is what straightens it.
            let (moved, by) = if pick(3) == 0 {
                let line = &lines[pick(lines.len())];
                let from = pick(line.len());
                let until = (from + 2 + pick(5)).min(line.len());
                (line[from..until].to_vec(), (pick(3) as i32 - 1, pick(5) as i32 - 2))
            } else {
                (vec![everyone[pick(everyone.len())]], (pick(3) as i32 - 1, pick(7) as i32 - 3))
            };
            let target = |stop: u32| {
                let cell = self.cells[stop as usize];
                (cell.0 + by.0, cell.1 + by.1)
            };
            let free = |stop: &u32| {
                let to = target(*stop);
                taken.get(&to).is_none_or(|other| moved.contains(other)) && self.fits(to)
            };
            if by == (0, 0) || !moved.iter().all(free) {
                continue;
            }
            let before = self.cost(&moved, &routes);
            let old: Vec<Cell> = moved.iter().map(|stop| self.cells[*stop as usize]).collect();
            old.iter().for_each(|cell| _ = taken.remove(cell));
            for (stop, cell) in moved.iter().zip(&old) {
                self.cells[*stop as usize] = (cell.0 + by.0, cell.1 + by.1);
            }
            let touched: Vec<u32> = moved.iter().flat_map(|stop| self.near[*stop as usize].iter().copied()).collect();
            touched.iter().for_each(|edge| routes[*edge as usize] = self.route(*edge));
            let change = self.cost(&moved, &routes) - before;
            let chance = pick(1 << 20) as f32 / (1 << 20) as f32;
            if change > 0.0 && chance >= (-change / heat.max(0.001)).exp() {
                moved.iter().zip(&old).for_each(|(stop, cell)| self.cells[*stop as usize] = *cell);
                touched.iter().for_each(|edge| routes[*edge as usize] = self.route(*edge));
            } else {
                now += change;
                if now < best {
                    (best, kept) = (now, self.cells.clone());
                }
            }
            moved.iter().for_each(|stop| _ = taken.insert(self.cells[*stop as usize], *stop));
        }
        self.cells = kept;
    }
}

impl Map {
    /// `lines` hold station numbers below `count`, none of them twice on one line.
    pub fn new(count: usize, lines: &[Vec<u32>]) -> Self {
        let mut plan = Plan::new(count, lines);
        plan.search(lines);
        let low = plan.cells.iter().fold((i32::MAX, i32::MAX), |low, cell| (low.0.min(cell.0), low.1.min(cell.1)));
        plan.cells.iter_mut().for_each(|cell| *cell = (cell.0 - low.0, cell.1 - low.1));
        let high = plan.cells.iter().fold((0, 0), |high, cell| (high.0.max(cell.0), high.1.max(cell.1)));
        let routes: BTreeMap<(u32, u32), Vec<Cell>> =
            (0..plan.edges.len() as u32).map(|edge| (plan.edges[edge as usize], plan.route(edge))).collect();
        Self {
            stations: plan.cells.iter().map(|cell| v2(cell.0 as f32, cell.1 as f32)).collect(),
            tracks: tracks(lines, &routes),
            size: v2(high.0 as f32, high.1 as f32),
            routes,
        }
    }

    /// The way along the track from one station to another, or None when no line joins them.
    pub fn way(&self, from: u32, to: u32) -> Option<Vec<V2>> {
        let mut came: HashMap<u32, u32> = HashMap::from([(from, from)]);
        let mut queue = VecDeque::from([from]);
        while let Some(at) = queue.pop_front().filter(|at| *at != to) {
            for (a, b) in self.routes.keys() {
                let next = if *a == at {
                    *b
                } else if *b == at {
                    *a
                } else {
                    continue;
                };
                if let std::collections::hash_map::Entry::Vacant(slot) = came.entry(next) {
                    slot.insert(at);
                    queue.push_back(next);
                }
            }
        }
        let mut stops = vec![to];
        while let Some(last) = stops.last().copied().filter(|last| *last != from) {
            stops.push(*came.get(&last)?);
        }
        stops.reverse();
        let mut way = vec![self.stations[from as usize]];
        for pair in stops.windows(2) {
            let mut cells = match self.routes.get(&(pair[0], pair[1])) {
                Some(cells) => cells.clone(),
                None => self.routes.get(&(pair[1], pair[0]))?.iter().rev().copied().collect(),
            };
            cells.remove(0);
            way.extend(cells.into_iter().map(|cell| v2(cell.0 as f32, cell.1 as f32)));
        }
        Some(way)
    }
}

/// A place `share` of the way along some points.
pub fn along(way: &[V2], share: f32) -> V2 {
    let total: f32 = way.windows(2).map(|pair| pair[0].distance(pair[1])).sum();
    let mut left = total * share.clamp(0.0, 1.0);
    for pair in way.windows(2) {
        let length = pair[0].distance(pair[1]);
        if left <= length {
            return pair[0].lerp(pair[1], left / length.max(f32::EPSILON));
        }
        left -= length;
    }
    way.last().copied().unwrap_or_default()
}

/// Moves lines that share a piece of track aside, each to its own side.
fn tracks(lines: &[Vec<u32>], routes: &BTreeMap<(u32, u32), Vec<Cell>>) -> Vec<Vec<V2>> {
    let paths: Vec<Vec<Cell>> = lines
        .iter()
        .map(|line| {
            let mut cells: Vec<Cell> = Vec::new();
            for pair in line.windows(2) {
                let Some(route) = routes.get(&(pair[0], pair[1])) else { continue };
                cells.extend(&route[usize::from(!cells.is_empty())..]);
            }
            cells
        })
        .collect();
    let mut on: HashMap<(Cell, Cell), Vec<usize>> = HashMap::new();
    let key = |a: Cell, b: Cell| if a < b { (a, b) } else { (b, a) };
    for (line, cells) in paths.iter().enumerate() {
        cells.windows(2).for_each(|pair| on.entry(key(pair[0], pair[1])).or_default().push(line));
    }
    let shift = |line: usize, a: Cell, b: Cell| {
        let (low, high) = key(a, b);
        let sharing = &on[&(low, high)];
        let slot = sharing.iter().position(|other| *other == line).unwrap_or(0) as f32;
        let side = v2((high.0 - low.0) as f32, (high.1 - low.1) as f32).normalized().perp();
        side * ((slot - (sharing.len() - 1) as f32 * 0.5) * GAP)
    };
    let place = |cell: Cell| v2(cell.0 as f32, cell.1 as f32);
    paths
        .iter()
        .enumerate()
        .map(|(line, cells)| {
            let mut track: Vec<V2> = Vec::new();
            for (ix, cell) in cells.iter().enumerate() {
                let into = (ix > 0).then(|| (shift(line, cells[ix - 1], *cell), place(*cell) - place(cells[ix - 1])));
                let out = cells.get(ix + 1).map(|next| (shift(line, *cell, *next), place(*next) - place(*cell)));
                match (into, out) {
                    (Some((a, along)), Some((b, onward))) if cross(along, onward).abs() > 0.01 => {
                        // Where the two shifted pieces meet.
                        let t = cross(b - a, onward) / cross(along, onward);
                        track.push(place(*cell) + a + along * t);
                    }
                    (Some((a, along)), Some((b, onward))) if a != b => {
                        track.extend([place(*cell) + a - along * 0.12, place(*cell) + b + onward * 0.12]);
                    }
                    (Some(_), Some(_)) => {}
                    (Some((side, _)), None) | (None, Some((side, _))) => track.push(place(*cell) + side),
                    (None, None) => {}
                }
            }
            track
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Three lines through a shared middle.
    fn lines() -> Vec<Vec<u32>> {
        vec![vec![0, 1, 2, 3, 4], vec![5, 6, 2, 3, 7], vec![8, 9, 10, 3, 11, 4]]
    }

    #[test]
    fn every_piece_of_track_is_straight_or_diagonal() {
        let map = Map::new(12, &lines());
        assert_eq!(map.routes.len(), 12);
        for cells in map.routes.values() {
            for pair in cells.windows(2) {
                let (dx, dy) = (pair[1].0 - pair[0].0, pair[1].1 - pair[0].1);
                assert!(dx.abs().max(dy.abs()) == 1, "{pair:?}");
            }
        }
        for ((from, to), cells) in &map.routes {
            let ends = [cells[0], cells[cells.len() - 1]].map(|cell| v2(cell.0 as f32, cell.1 as f32));
            assert_eq!(ends, [map.stations[*from as usize], map.stations[*to as usize]]);
        }
    }

    #[test]
    fn stations_keep_apart_and_the_map_is_the_same_every_time() {
        let map = Map::new(12, &lines());
        for (ix, a) in map.stations.iter().enumerate() {
            assert!(map.stations[ix + 1..].iter().all(|b| a.distance(*b) > 0.9));
        }
        assert_eq!(map, Map::new(12, &lines()));
    }

    #[test]
    fn lines_on_shared_track_lie_side_by_side() {
        let map = Map::new(4, &[vec![0, 1, 2], vec![0, 1, 3]]);
        let start = |line: usize| map.tracks[line][0];
        assert!((start(0).distance(start(1)) - GAP).abs() < 0.001);
    }

    #[test]
    fn simple_lines_do_not_cross() {
        let map = Map::new(12, &lines());
        let routes: Vec<_> = map.routes.values().collect();
        let worst = routes.iter().enumerate().flat_map(|(ix, a)| routes[ix + 1..].iter().map(move |b| clash(a, b)));
        assert!(worst.fold(0.0, f32::max) < 10.0);
    }

    #[test]
    fn trains_follow_the_track() {
        let map = Map::new(12, &lines());
        let way = map.way(0, 7).expect("joined");
        assert_eq!((way[0], way[way.len() - 1]), (map.stations[0], map.stations[7]));
        assert!(way.windows(2).all(|pair| pair[0].distance(pair[1]) < 1.5));
        assert_eq!(along(&way, 1.0), map.stations[7]);
        assert_eq!(along(&way, 0.0), map.stations[0]);
        let apart = Map::new(6, &[vec![0, 1, 2], vec![3, 4, 5]]);
        assert!(apart.way(0, 5).is_none());
    }
}
