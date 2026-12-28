//! Finding the block under the pointer, and room for names, on a city already projected to the screen.

use crate::math::{V2, v2};

/// Floors of a tower for a level from 0 to 4. The gaps grow, so the top level cannot be missed.
pub fn floors(level: u8) -> usize {
    [1, 2, 3, 5, 8][level.min(4) as usize]
}

/// Where a block was drawn, in pixels: the middle of its foot and of its roof, and half its width.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Spot {
    pub ix: u32,
    pub foot: V2,
    pub roof: V2,
    pub half: f32,
}

/// The block under a point. Spots come far to near; the nearest wins, then the closest within a few pixels.
pub fn pick(spots: &[Spot], at: V2) -> Option<u32> {
    let on = |spot: &&Spot| {
        let slack = spot.half * 0.7;
        (at.x - spot.foot.x).abs() <= spot.half * 1.3 && at.y >= spot.roof.y - slack && at.y <= spot.foot.y + slack
    };
    let away = |spot: &Spot| spot.foot.distance(at).min(spot.roof.distance(at));
    let close = || spots.iter().filter(|spot| away(spot) < 8.0).min_by(|a, b| away(a).total_cmp(&away(b)));
    spots.iter().rev().find(on).or_else(close).map(|spot| spot.ix)
}

/// Keeps names from covering each other. The first to ask for a place gets it.
pub struct Room {
    size: V2,
    taken: Vec<(V2, V2)>,
}

const LINE: f32 = 17.0;

impl Room {
    pub fn new(size: V2) -> Self {
        Self { size, taken: Vec::new() }
    }

    /// About how wide a small label is, in pixels.
    pub fn width(text: &str) -> f32 {
        text.chars().count() as f32 * 6.6
    }

    /// Keeps names out of a box, given by its corners.
    pub fn block(&mut self, low: V2, high: V2) {
        self.taken.push((low, high));
    }

    /// Takes the place for a name centred on `at` when it is free and inside the view.
    pub fn claim(&mut self, at: V2, text: &str) -> bool {
        let half = v2(Self::width(text) * 0.5 + 4.0, LINE * 0.5);
        let (low, high) = (at - half, at + half);
        let inside = low.x >= 0.0 && low.y >= 0.0 && high.x <= self.size.x && high.y <= self.size.y;
        let clear = |(a, b): &(V2, V2)| high.x <= a.x || low.x >= b.x || high.y <= a.y || low.y >= b.y;
        let free = inside && self.taken.iter().all(clear);
        if free {
            self.taken.push((low, high));
        }
        free
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_nearest_block_wins_and_a_near_miss_still_counts() {
        let spot = |ix, x: f32, height: f32| Spot { ix, foot: v2(x, 100.0), roof: v2(x, 100.0 - height), half: 5.0 };
        let spots = [spot(1, 50.0, 60.0), spot(2, 52.0, 20.0)];
        assert_eq!(pick(&spots, v2(51.0, 90.0)), Some(2));
        assert_eq!(pick(&spots, v2(51.0, 50.0)), Some(1));
        assert_eq!(pick(&spots, v2(52.0, 107.0)), Some(2));
        assert_eq!(pick(&spots, v2(150.0, 90.0)), None);
    }

    #[test]
    fn names_stay_clear_of_each_other_and_of_the_edge() {
        let mut room = Room::new(v2(200.0, 100.0));
        room.block(v2(0.0, 0.0), v2(200.0, 30.0));
        assert!(!room.claim(v2(100.0, 25.0), "under a bar"));
        assert!(room.claim(v2(100.0, 60.0), "router.ts"));
        assert!(!room.claim(v2(110.0, 65.0), "session.ts"));
        assert!(room.claim(v2(100.0, 80.0), "session.ts"));
        assert!(!room.claim(v2(10.0, 60.0), "cut off"));
    }

    #[test]
    fn higher_levels_are_taller() {
        assert!((0..4).all(|level| floors(level) < floors(level + 1)));
        assert_eq!(floors(9), floors(4));
    }
}
