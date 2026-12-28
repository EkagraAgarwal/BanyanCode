//! Short interface movement: how far a panel has come out, where a highlight is, how a dot settles.

use crate::anim::ease_out;

/// How much of a panel of this size shows, on whole pixels so its text stays sharp.
pub fn shown(share: f32, size: f32) -> f32 {
    (share.clamp(0.0, 1.0) * size.max(0.0)).round()
}

/// Seconds for the left and the right edge of a highlight on its way to another tab.
/// The edge in front is quicker, so the highlight stretches toward the new tab and then closes up.
pub fn edges(from: f32, to: f32, length: f32) -> (f32, f32) {
    let quick = length * 0.6;
    if to < from { (quick, length) } else { (length, quick) }
}

/// How far to the side new content still is. It comes from the side its tab is on.
pub fn entry(from: usize, to: usize, reach: f32, t: f32) -> f32 {
    let side = match to.cmp(&from) {
        std::cmp::Ordering::Less => -1.0,
        std::cmp::Ordering::Equal => 0.0,
        std::cmp::Ordering::Greater => 1.0,
    };
    (side * reach * (1.0 - ease_out(t))).round()
}

/// The size of a dot that just changed, as a factor: it swells once and comes back to 1.
pub fn settle(t: f32) -> f32 {
    if t <= 0.0 || t >= 1.0 {
        return 1.0;
    }
    1.0 + 0.5 * (std::f32::consts::PI * ease_out(t)).sin()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_panel_comes_out_on_whole_pixels() {
        assert_eq!(shown(0.0, 250.0), 0.0);
        assert_eq!(shown(1.0, 250.0), 250.0);
        assert_eq!(shown(1.4, 250.0), 250.0);
        let steps: Vec<f32> = (0..=20).map(|step| shown(step as f32 / 20.0, 117.0)).collect();
        assert!(steps.windows(2).all(|pair| pair[0] <= pair[1]));
        assert!(steps.iter().all(|size| size.fract() == 0.0));
    }

    #[test]
    fn the_edge_in_front_arrives_first() {
        let (left, right) = edges(0.0, 80.0, 0.2);
        assert!(right < left);
        let (left, right) = edges(80.0, 0.0, 0.2);
        assert!(left < right);
    }

    #[test]
    fn content_enters_from_the_side_of_its_tab() {
        assert_eq!(entry(0, 2, 12.0, 0.0), 12.0);
        assert_eq!(entry(2, 0, 12.0, 0.0), -12.0);
        assert_eq!(entry(1, 1, 12.0, 0.0), 0.0);
        assert_eq!(entry(0, 2, 12.0, 1.0), 0.0);
    }

    #[test]
    fn a_dot_swells_once_and_rests() {
        assert_eq!(settle(0.0), 1.0);
        assert_eq!(settle(1.0), 1.0);
        assert_eq!(settle(7.0), 1.0);
        let sizes: Vec<f32> = (0..=40).map(|step| settle(step as f32 / 40.0)).collect();
        assert!(sizes.iter().all(|size| (1.0..=1.5).contains(size)));
        let turns = sizes.windows(3).filter(|three| three[1] > three[0] && three[1] >= three[2]).count();
        assert_eq!(turns, 1);
    }
}
