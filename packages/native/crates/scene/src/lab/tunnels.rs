//! Tunnels under the city: a shaft down from each end and a straight run between them.

use crate::math::{V2, V3, v3};

/// Levels under the ground. More would push the deepest out of sight.
const LEVELS: usize = 4;
/// Closer than this, two runs of one level look like a single one.
const APART: f32 = 0.12;

/// Which level each tunnel runs on, 1 being the highest. Earlier tunnels choose first, so give the
/// strongest first. Two that cross only share a level when all of them are taken.
pub fn levels(tunnels: &[(V2, V2)]) -> Vec<usize> {
    let mut chosen: Vec<usize> = Vec::with_capacity(tunnels.len());
    for (ix, tunnel) in tunnels.iter().enumerate() {
        let mut used = [0usize; LEVELS];
        for (other, level) in tunnels[..ix].iter().zip(&chosen) {
            if meet(*tunnel, *other) {
                used[level - 1] += 1;
            }
        }
        let level = (0..LEVELS).min_by_key(|level| (used[*level], *level)).unwrap_or(0);
        chosen.push(level + 1);
    }
    chosen
}

/// The way of a tunnel from foot to foot at a depth, with its corners cut.
pub fn way(from: V2, to: V2, depth: f32) -> [V3; 6] {
    let length = from.distance(to);
    let cut = (depth * 0.35).min(length * 0.3);
    let along = (to - from).normalized() * cut;
    let at = |ground: V2, height: f32| v3(ground.x, height, ground.y);
    [
        at(from, 0.0),
        at(from, cut - depth),
        at(from + along, -depth),
        at(to - along, -depth),
        at(to, cut - depth),
        at(to, 0.0),
    ]
}

/// How far a point on screen is from a line between two others.
pub fn away(point: V2, from: V2, to: V2) -> f32 {
    let line = to - from;
    let t = ((point - from).dot(line) / line.dot(line).max(f32::EPSILON)).clamp(0.0, 1.0);
    point.distance(from + line * t)
}

fn meet(a: (V2, V2), b: (V2, V2)) -> bool {
    let side = |from: V2, to: V2, point: V2| {
        let (line, off) = (to - from, point - from);
        line.x * off.y - line.y * off.x
    };
    let crosses = side(a.0, a.1, b.0) * side(a.0, a.1, b.1) < 0.0 && side(b.0, b.1, a.0) * side(b.0, b.1, a.1) < 0.0;
    let near = [away(b.0, a.0, a.1), away(b.1, a.0, a.1), away(a.0, b.0, b.1), away(a.1, b.0, b.1)];
    crosses || near.into_iter().any(|gap| gap < APART)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::math::v2;

    #[test]
    fn crossing_tunnels_run_on_different_levels() {
        let east = (v2(-5.0, 0.0), v2(5.0, 0.0));
        let north = (v2(0.0, -5.0), v2(0.0, 5.0));
        let apart = (v2(-5.0, 3.0), v2(-3.0, 4.0));
        assert_eq!(levels(&[east, north, apart]), [1, 2, 1]);
        let star: Vec<_> = (0..9).map(|ix| (v2(-4.0, ix as f32), v2(4.0, 8.0 - ix as f32))).collect();
        assert!(levels(&star).iter().all(|level| (1..=LEVELS).contains(level)));
    }

    #[test]
    fn a_way_starts_and_ends_at_the_feet_and_stays_below_ground() {
        for (to, depth) in [(v2(6.0, 2.0), 1.0), (v2(0.1, 0.0), 2.0), (v2(0.0, 0.0), 1.0)] {
            let way = way(v2(0.0, 0.0), to, depth);
            assert_eq!((way[0], way[5]), (v3(0.0, 0.0, 0.0), v3(to.x, 0.0, to.y)));
            assert!(way[1..5].iter().all(|at| at.y < 0.0 && at.y >= -depth && at.x.is_finite()));
        }
    }

    #[test]
    fn distance_to_a_line_stops_at_its_ends() {
        let gap = |x, y| away(v2(x, y), v2(0.0, 0.0), v2(10.0, 0.0));
        assert_eq!([gap(5.0, 2.0), gap(13.0, 4.0)], [2.0, 5.0]);
    }
}
