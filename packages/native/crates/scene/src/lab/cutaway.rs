//! A file cut open like a building: how high its floors are, where its neighbours stand, and how the lines run.

use crate::math::{V2, v2};

/// Lowest floor that still holds a line of text.
pub const LOWEST: f32 = 24.0;
const HIGHEST: f32 = 150.0;
/// Heights of the thin floors between symbols.
const PLAIN: (f32, f32) = (5.0, 16.0);

/// What a floor needs to know about itself.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Storey {
    pub lines: u32,
    /// Lines that belong to no symbol.
    pub plain: bool,
}

/// One stretch from `top` to `bottom`, in pixels.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Span {
    pub top: f32,
    pub bottom: f32,
}

impl Span {
    pub fn height(self) -> f32 {
        self.bottom - self.top
    }

    pub fn middle(self) -> f32 {
        (self.top + self.bottom) * 0.5
    }
}

/// Stacks the floors from the top down. They fill `space` when they can, by their number of lines, but none
/// gets too low to read, so a file with many symbols becomes taller than `space`.
pub fn floors(storeys: &[Storey], space: f32) -> Vec<Span> {
    let height = |storey: &Storey, scale: f32| {
        let (low, high) = if storey.plain { PLAIN } else { (LOWEST, HIGHEST) };
        (storey.lines as f32 * scale * if storey.plain { 0.4 } else { 1.0 }).clamp(low, high)
    };
    let total = |scale: f32| storeys.iter().map(|storey| height(storey, scale)).sum::<f32>();
    // The total only grows with the scale, so halving finds the largest one that fits.
    let (mut low, mut high) = (0.0, HIGHEST);
    for _ in 0..24 {
        let middle = (low + high) * 0.5;
        if total(middle) <= space { low = middle } else { high = middle }
    }
    let mut top = 0.0;
    storeys
        .iter()
        .map(|storey| {
            let span = Span { top, bottom: top + height(storey, low) };
            top = span.bottom;
            span
        })
        .collect()
}

/// Puts blocks of one height as near as possible to the heights they want, in the order given, without overlap.
pub fn spread(wanted: &[f32], height: f32, (low, high): (f32, f32)) -> Vec<f32> {
    // Blocks that would overlap join a group, and each group stands where its members want to be on average.
    let mut groups: Vec<(f32, usize)> = Vec::new();
    for want in wanted {
        let mut group = (*want, 1);
        while let Some(&(before, count)) = groups.last() {
            let bottom = before + (count as f32 - 1.0) * height * 0.5;
            let top = group.0 - (group.1 as f32 - 1.0) * height * 0.5;
            if top - bottom >= height {
                break;
            }
            groups.pop();
            // Middle of the joined group, so that every member is as near to its wish as the others.
            let all = count + group.1;
            let shift = |middle: f32, own: usize, off: f32| (middle - off) * own as f32;
            let half = height * 0.5;
            let first = shift(before, count, -(group.1 as f32) * half);
            let second = shift(group.0, group.1, count as f32 * half);
            group = ((first + second) / all as f32, all);
        }
        groups.push(group);
    }
    let mut placed: Vec<f32> = groups
        .into_iter()
        .flat_map(|(middle, count)| {
            (0..count).map(move |ix| middle + (ix as f32 - (count as f32 - 1.0) * 0.5) * height)
        })
        .collect();
    let mut floor = low + height * 0.5;
    for at in &mut placed {
        *at = at.max(floor);
        floor = *at + height;
    }
    let mut ceiling = high - height * 0.5;
    for at in placed.iter_mut().rev() {
        *at = at.min(ceiling);
        ceiling = *at - height;
    }
    placed
}

/// Gives every line that runs up or down between two heights a lane, so that no two cover each other.
/// Short ones get the first lanes. Returns the lanes and how many there are.
pub fn lanes(runs: &[(f32, f32)], gap: f32) -> (Vec<usize>, usize) {
    let mut order: Vec<usize> = (0..runs.len()).collect();
    let length = |ix: usize| (runs[ix].0 - runs[ix].1).abs();
    order.sort_by(|a, b| length(*a).total_cmp(&length(*b)).then(a.cmp(b)));
    let mut taken: Vec<Vec<(f32, f32)>> = Vec::new();
    let mut lanes = vec![0; runs.len()];
    for ix in order {
        let (from, to) = (runs[ix].0.min(runs[ix].1), runs[ix].0.max(runs[ix].1));
        let free = |lane: &Vec<(f32, f32)>| lane.iter().all(|(top, bottom)| to + gap <= *top || from >= *bottom + gap);
        let lane = taken.iter().position(free).unwrap_or(taken.len());
        if lane == taken.len() {
            taken.push(Vec::new());
        }
        taken[lane].push((from, to));
        lanes[ix] = lane;
    }
    (lanes, taken.len())
}

/// A line from a neighbour to a floor: level, then along its lane, then level again.
pub fn wire(from: V2, to: V2, lane: f32) -> [V2; 4] {
    [from, v2(lane, from.y), v2(lane, to.y), to]
}

/// Where lane number `lane` of `count` runs between two walls. Lane 0 is nearest to `near`.
pub fn lane_at(near: f32, far: f32, lane: usize, count: usize) -> f32 {
    let step = ((far - near) / (count as f32 + 1.0)).clamp(-9.0, 9.0);
    near + step * (lane as f32 + 1.0)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn storeys(lines: &[u32]) -> Vec<Storey> {
        lines.iter().map(|lines| Storey { lines: *lines, plain: false }).collect()
    }

    #[test]
    fn floors_fill_the_space_by_their_lines() {
        let floors = floors(&storeys(&[10, 40, 20]), 350.0);
        assert!((floors[2].bottom - 350.0).abs() < 0.5);
        assert!((floors[1].height() / floors[0].height() - 4.0).abs() < 0.05);
        assert!(floors.windows(2).all(|pair| pair[0].bottom == pair[1].top));
    }

    #[test]
    fn one_symbol_and_two_hundred_both_work() {
        assert_eq!(floors(&storeys(&[500]), 600.0)[0].height(), HIGHEST);
        let many = floors(&storeys(&[7; 200]), 600.0);
        assert!(many.iter().all(|floor| floor.height() == LOWEST));
        assert_eq!(many[199].bottom, 200.0 * LOWEST);
        assert!(floors(&[], 600.0).is_empty());
    }

    #[test]
    fn lines_between_symbols_stay_thin() {
        let house = [Storey { lines: 90, plain: true }, Storey { lines: 5, plain: false }];
        let floors = floors(&house, 600.0);
        assert!(floors[0].height() <= PLAIN.1 && floors[1].height() >= LOWEST);
    }

    #[test]
    fn neighbours_stand_at_their_floor_unless_it_is_crowded() {
        assert_eq!(spread(&[50.0, 200.0], 20.0, (0.0, 400.0)), [50.0, 200.0]);
        let crowd = spread(&[100.0, 100.0, 100.0, 300.0], 20.0, (0.0, 400.0));
        assert_eq!(crowd, [80.0, 100.0, 120.0, 300.0]);
        let edge = spread(&[0.0, 2.0, 395.0, 400.0], 20.0, (0.0, 400.0));
        assert!(edge[0] >= 10.0 && edge[3] <= 390.0);
        assert!(edge.windows(2).all(|pair| pair[1] - pair[0] >= 19.99), "{edge:?}");
        assert!(spread(&[], 20.0, (0.0, 10.0)).is_empty());
    }

    #[test]
    fn lines_in_one_lane_never_touch() {
        let runs: Vec<(f32, f32)> = (0..40).map(|ix| ((ix * 37 % 300) as f32, (ix * 91 % 300) as f32)).collect();
        let (lanes, count) = lanes(&runs, 4.0);
        assert!(count > 1 && lanes.iter().all(|lane| *lane < count));
        for a in 0..runs.len() {
            for b in 0..a {
                let span = |ix: usize| (runs[ix].0.min(runs[ix].1), runs[ix].0.max(runs[ix].1));
                let ((a_top, a_bottom), (b_top, b_bottom)) = (span(a), span(b));
                let apart = a_bottom + 4.0 <= b_top || b_bottom + 4.0 <= a_top;
                assert!(lanes[a] != lanes[b] || apart, "{a} and {b}");
            }
        }
    }

    #[test]
    fn wires_end_at_their_floor_and_lanes_stay_between_the_walls() {
        let wire = wire(v2(10.0, 40.0), v2(90.0, 200.0), 50.0);
        assert_eq!((wire[0], wire[3]), (v2(10.0, 40.0), v2(90.0, 200.0)));
        assert!(wire.windows(2).all(|pair| pair[0].x == pair[1].x || pair[0].y == pair[1].y));
        for lane in 0..30 {
            assert!((10.0..90.0).contains(&lane_at(90.0, 10.0, lane, 30)));
        }
        assert_eq!(lane_at(0.0, 100.0, 1, 2), 18.0);
    }
}
