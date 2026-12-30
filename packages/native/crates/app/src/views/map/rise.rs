//! The city rising out of its plan when a map first opens.
//!
//! The blocks grow from the middle outwards, so the eye lands on the whole
//! shape before the names appear. It happens once per folder.

use std::rc::Rc;

/// Seconds until the farthest block starts, and how long each one grows.
const SPREAD: f32 = 0.38;
const GROW: f32 = 0.36;
/// Drawing more blocks than this again for every frame would stutter.
const MOST: usize = 12_000;

pub(super) struct Rise {
    seconds: f32,
    /// When each block starts, by file.
    starts: Rc<[f32]>,
}

impl Rise {
    /// `places` are the middles of the blocks on the ground. None for a city that is better shown at once.
    pub fn new(places: &[(f32, f32)]) -> Option<Self> {
        if places.is_empty() || places.len() > MOST {
            return None;
        }
        let count = places.len() as f32;
        let (x, y) = places.iter().fold((0.0, 0.0), |sum, at| (sum.0 + at.0 / count, sum.1 + at.1 / count));
        let away: Vec<f32> = places.iter().map(|at| (at.0 - x).hypot(at.1 - y)).collect();
        let farthest = away.iter().copied().fold(f32::EPSILON, f32::max);
        Some(Self { seconds: 0.0, starts: away.iter().map(|away| away / farthest * SPREAD).collect() })
    }

    /// Moves on by one frame. False once every block stands.
    pub fn step(&mut self, seconds: f32) -> bool {
        self.seconds += seconds;
        self.seconds < SPREAD + GROW
    }

    /// The share of its height a block has reached. It goes a little past 1 before it settles.
    pub fn of(&self, ix: u32) -> f32 {
        let start = self.starts.get(ix as usize).copied().unwrap_or(0.0);
        let left = 1.0 - ((self.seconds - start) / GROW).clamp(0.0, 1.0);
        1.0 - 1.9 * left.powi(3) + 0.9 * left.powi(2)
    }

    /// Changes with every step, for telling one picture from the next.
    pub fn mark(&self) -> u64 {
        u64::from(self.seconds.to_bits()) + 1
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn blocks_grow_from_the_middle_and_end_at_their_height() {
        let mut rise = Rise::new(&[(0.0, 0.0), (10.0, 0.0), (-10.0, 0.0), (0.0, 1.0)]).unwrap();
        assert_eq!(rise.of(0), 0.0);
        assert!(rise.step(0.15));
        assert!(rise.of(0) > rise.of(3) && rise.of(3) > rise.of(1), "nearer blocks are ahead");
        assert_eq!(rise.of(1), 0.0, "the farthest has not started");
        assert!(!rise.step(1.0));
        assert!((0..4).all(|ix| rise.of(ix) == 1.0));
    }

    #[test]
    fn it_never_jumps_far_past_the_top() {
        let mut rise = Rise::new(&[(0.0, 0.0)]).unwrap();
        while rise.step(0.01) {
            assert!((0.0..1.1).contains(&rise.of(0)));
        }
    }

    #[test]
    fn a_huge_city_stands_at_once() {
        assert!(Rise::new(&vec![(0.0, 0.0); MOST + 1]).is_none());
        assert!(Rise::new(&[]).is_none());
    }
}
