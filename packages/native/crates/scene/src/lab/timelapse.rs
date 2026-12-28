//! One place for every file that ever existed, and buildings that ease to their height.

use crate::graph::{FileInput, Graph};
use crate::math::{V2, v2};

/// Every lot has the same size, so only height means anything.
const SYMBOLS: u32 = 9;
/// Height of a long file, in world units. None stands higher.
const TALLEST: f32 = 1.5;
const LOWEST: f32 = 0.05;

pub struct Plan {
    pub lots: Vec<Place>,
    pub plates: Vec<Plate>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Place {
    pub at: V2,
    /// Half the side of the building.
    pub half: f32,
    pub plate: u32,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Plate {
    pub path: String,
    pub label: String,
    pub at: V2,
    pub radius: f32,
    pub depth: u32,
}

impl Plan {
    /// Lays out paths in their order. Takes long for thousands of them.
    pub fn new(paths: impl IntoIterator<Item = String>) -> Self {
        let file = |path| FileInput { path, language: String::new(), symbols: SYMBOLS, size: 0.0 };
        let graph = Graph::layout(paths.into_iter().map(file).collect(), Vec::new(), 2);
        let lots = graph.nodes.iter().map(|node| Place {
            at: v2(node.at.x, node.at.y),
            half: node.radius * 0.6,
            plate: node.cluster,
        });
        let plates = graph.clusters.iter().map(|cluster| Plate {
            path: cluster.path.clone(),
            label: cluster.label.clone(),
            at: v2(cluster.center.x, cluster.center.y),
            radius: cluster.radius,
            depth: cluster.depth,
        });
        Self { lots: lots.collect(), plates: plates.collect() }
    }
}

/// How high a file of `lines` stands. The root keeps short files visible beside very long ones.
pub fn height(lines: u32, long: u32) -> f32 {
    LOWEST + (TALLEST - LOWEST) * (lines as f32 / long.max(1) as f32).min(1.0).sqrt()
}

/// Buildings on their way to a height.
#[derive(Default)]
pub struct Rise {
    pub now: Vec<f32>,
    pub goal: Vec<f32>,
}

impl Rise {
    pub fn step(&mut self, dt: f32) -> bool {
        self.now.resize(self.goal.len(), 0.0);
        let keep = (-dt * 9.0).exp();
        let mut moving = false;
        for (now, goal) in self.now.iter_mut().zip(&self.goal) {
            *now = goal + (*now - goal) * keep;
            if (*now - goal).abs() < 0.004 {
                *now = *goal;
            }
            moving |= *now != *goal;
        }
        moving
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn three_thousand_lots_never_overlap() {
        let paths = (0..3_000).map(|ix| format!("src/part-{}/group-{}/file-{ix}.ts", ix % 11, ix % 7));
        let plan = Plan::new(paths);
        assert_eq!(plan.lots.len(), 3_000);
        let mut lots = plan.lots.clone();
        lots.sort_by(|a, b| a.at.x.total_cmp(&b.at.x));
        for (ix, lot) in lots.iter().enumerate() {
            let near = lots[ix + 1..].iter().take_while(|other| other.at.x - lot.at.x < lot.half * 2.0);
            for other in near {
                assert!((other.at.y - lot.at.y).abs() > lot.half * 1.6, "{lot:?} {other:?}");
            }
        }
        for lot in &plan.lots {
            let plate = &plan.plates[lot.plate as usize];
            assert!(plate.at.distance(lot.at) <= plate.radius);
        }
    }

    #[test]
    fn longer_files_stand_higher_and_empty_ones_still_show() {
        assert!(height(0, 900) > 0.0);
        assert!(height(10, 900) < height(100, 900) && height(100, 900) < height(900, 900));
        assert_eq!(height(900, 900), height(5_000, 900));
    }

    #[test]
    fn buildings_arrive_and_stop() {
        let mut rise = Rise { now: vec![0.0, 1.0], goal: vec![1.0, 0.0] };
        let frames = (0..300).take_while(|_| rise.step(1.0 / 60.0)).count();
        assert!(frames < 90, "took {frames}");
        assert_eq!(rise.now, rise.goal);
        assert!(!rise.step(1.0 / 60.0));
    }
}
