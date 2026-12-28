//! Letter tags for the controls on screen: which letters each one gets, where its tag sits and where to click.

use crate::{V2, v2};

/// Easiest to reach first: the home row, then the row above, then the row below.
const LETTERS: &str = "asdfjklghqwertyuiopzxcvbnm";
/// Controls whose tops differ by less than this read as one line.
const LINE: f32 = 14.0;
const GAP: f32 = 1.0;
/// How much of a tag hangs over the corner of its control, so that it covers less of the words in it.
const OVER: f32 = 0.4;

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Area {
    pub at: V2,
    pub size: V2,
}

impl Area {
    pub const fn new(x: f32, y: f32, w: f32, h: f32) -> Self {
        Self { at: v2(x, y), size: v2(w, h) }
    }

    pub fn end(&self) -> V2 {
        self.at + self.size
    }

    pub fn contains(&self, point: V2) -> bool {
        let end = self.end();
        point.x >= self.at.x && point.y >= self.at.y && point.x < end.x && point.y < end.y
    }

    fn overlaps(&self, other: &Self) -> bool {
        let (end, other_end) = (self.end(), other.end());
        self.at.x < other_end.x && other.at.x < end.x && self.at.y < other_end.y && other.at.y < end.y
    }

    fn along(&self, x: f32, y: f32) -> V2 {
        v2(self.at.x + self.size.x * x, self.at.y + self.size.y * y)
    }
}

/// The order to hand out labels in: line by line from the top, each from the left. Controls inside another
/// one come last, so that the short labels go to whole rows and not to the small buttons in them.
pub fn order(areas: &[Area], inner: &[bool]) -> Vec<usize> {
    let mut order = reading_order(areas);
    order.sort_by_key(|&ix| inner[ix]);
    order
}

fn reading_order(areas: &[Area]) -> Vec<usize> {
    let mut order: Vec<usize> = (0..areas.len()).collect();
    order.sort_by(|&a, &b| areas[a].at.y.total_cmp(&areas[b].at.y));
    let mut start = 0;
    while start < order.len() {
        let top = areas[order[start]].at.y;
        let end = start + order[start..].iter().take_while(|&&ix| areas[ix].at.y - top < LINE).count().max(1);
        order[start..end].sort_by(|&a, &b| areas[a].at.x.total_cmp(&areas[b].at.x).then(a.cmp(&b)));
        start = end;
    }
    order
}

/// One label for each control, the shortest first. No label is the start of another, so typing one is never
/// unclear. Two letters are the most, so controls past the 676th get none.
pub fn labels(count: usize) -> Vec<String> {
    let letters: Vec<char> = LETTERS.chars().collect();
    let all = letters.len();
    let firsts = if count <= all { 0 } else { (count - all).div_ceil(all - 1).min(all) };
    let (single, first) = letters.split_at(all - firsts);
    single
        .iter()
        .map(char::to_string)
        .chain(first.iter().flat_map(|a| letters.iter().map(move |b| format!("{a}{b}"))))
        .take(count)
        .collect()
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Typed {
    /// The control at this index is the one.
    Hit(usize),
    /// Another letter is needed.
    More,
    None,
}

pub fn typed(labels: &[String], text: &str) -> Typed {
    if let Some(ix) = labels.iter().position(|label| label == text) {
        return Typed::Hit(ix);
    }
    if labels.iter().any(|label| label.starts_with(text)) { Typed::More } else { Typed::None }
}

/// Puts each tag over the top left corner of its control, inside the window and clear of the tags before it.
pub fn place(controls: &[Area], tags: &[V2], window: V2) -> Vec<V2> {
    let mut placed: Vec<Area> = Vec::with_capacity(tags.len());
    for (control, &size) in controls.iter().zip(tags) {
        let wanted = Area { at: inside(control.at - size * OVER, size, window), size };
        placed.push(clear_spot(wanted, &placed, window));
    }
    placed.into_iter().map(|tag| tag.at).collect()
}

fn inside(at: V2, size: V2, window: V2) -> V2 {
    v2(at.x.min(window.x - size.x).max(0.0), at.y.min(window.y - size.y).max(0.0))
}

/// The nearest free spot, found by stepping around whatever is in the way. Falls back to the wanted one
/// when the surroundings are full.
fn clear_spot(wanted: Area, placed: &[Area], window: V2) -> Area {
    const TRIES: usize = 160;
    let far = |spot: &Area| (spot.at - wanted.at).length();
    let mut open = vec![wanted];
    let mut seen = vec![wanted.at];
    for _ in 0..TRIES {
        let Some(best) = (0..open.len()).min_by(|&a, &b| far(&open[a]).total_cmp(&far(&open[b]))) else { break };
        let spot = open.swap_remove(best);
        let Some(block) = placed.iter().find(|other| other.overlaps(&spot)) else { return spot };
        let (size, end) = (spot.size, block.end());
        for at in [
            v2(end.x + GAP, spot.at.y),
            v2(spot.at.x, end.y + GAP),
            v2(block.at.x - size.x - GAP, spot.at.y),
            v2(spot.at.x, block.at.y - size.y - GAP),
        ] {
            if inside(at, size, window) == at && !seen.contains(&at) {
                seen.push(at);
                open.push(Area { at, size });
            }
        }
    }
    wanted
}

/// Where to click a control: its middle, or another point of it when a smaller control lies there or `free`
/// says that something covers it. None when no point will do.
pub fn aim(control: &Area, others: &[Area], free: impl Fn(V2) -> bool) -> Option<V2> {
    const POINTS: [(f32, f32); 9] =
        [(0.5, 0.5), (0.25, 0.5), (0.75, 0.5), (0.1, 0.5), (0.9, 0.5), (0.5, 0.2), (0.5, 0.8), (0.1, 0.2), (0.9, 0.8)];
    let room = |area: &Area| area.size.x * area.size.y;
    POINTS
        .iter()
        .map(|&(x, y)| control.along(x, y))
        .find(|&point| free(point) && !others.iter().any(|other| room(other) < room(control) && other.contains(point)))
}

/// The control that `control` is now, for when the window was drawn again in between. Its size must be the
/// same, and unless all of `now` are `known` to belong to it by name, it may only have moved a little.
pub fn same(control: &Area, now: &[Area], known: bool) -> Option<usize> {
    const DRIFT: f32 = 48.0;
    let near = |area: &Area| (area.at - control.at).length();
    now.iter()
        .enumerate()
        .filter(|(_, area)| (area.size - control.size).length() < 2.0 && (known || near(area) < DRIFT))
        .min_by(|a, b| near(a.1).total_cmp(&near(b.1)))
        .map(|(ix, _)| ix)
}

#[cfg(test)]
mod tests {
    use super::*;

    const TAG: V2 = v2(14.0, 16.0);
    const WINDOW: V2 = v2(400.0, 300.0);

    #[test]
    fn no_label_starts_another() {
        for count in [0, 1, 25, 26, 27, 51, 52, 180, 675, 676] {
            let labels = labels(count);
            assert_eq!(labels.len(), count);
            for (ix, label) in labels.iter().enumerate() {
                assert_eq!(typed(&labels, label), Typed::Hit(ix), "{label} of {count}");
                assert!(labels.iter().enumerate().all(|(other, longer)| other == ix || !longer.starts_with(label)));
            }
        }
    }

    #[test]
    fn labels_are_as_short_as_they_can_be() {
        assert_eq!(labels(4), ["a", "s", "d", "f"]);
        assert!(labels(26).iter().all(|label| label.len() == 1));
        let more = labels(60);
        let short = more.iter().take_while(|label| label.len() == 1).count();
        assert_eq!(short, 24);
        assert!(more[short..].iter().all(|label| label.len() == 2));
        assert_eq!(more[short], "na");
        assert_eq!(labels(5000).len(), 676);
    }

    #[test]
    fn a_wrong_letter_ends_it() {
        let labels = labels(40);
        assert_eq!(typed(&labels, "m"), Typed::More);
        assert_eq!(typed(&labels, "m1"), Typed::None);
        assert_eq!(typed(&labels, "ab"), Typed::None);
    }

    #[test]
    fn reads_line_by_line() {
        let areas =
            [Area::new(200.0, 12.0, 20.0, 20.0), Area::new(10.0, 60.0, 90.0, 30.0), Area::new(10.0, 16.0, 20.0, 12.0)];
        assert_eq!(reading_order(&areas), [2, 0, 1]);
        assert_eq!(reading_order(&areas), reading_order(&areas));
        assert_eq!(order(&areas, &[false, false, true]), [0, 1, 2]);
        assert!(order(&[], &[]).is_empty());
    }

    #[test]
    fn tags_stay_in_the_window_and_apart() {
        let mut controls: Vec<Area> = (0..40).map(|ix| Area::new(390.0, 290.0 - ix as f32, 30.0, 30.0)).collect();
        controls.push(Area::new(-20.0, -5.0, 60.0, 20.0));
        let sizes = vec![TAG; controls.len()];
        let spots = place(&controls, &sizes, WINDOW);
        assert_eq!(spots[40], V2::default());
        let tags: Vec<Area> = spots.iter().map(|&at| Area { at, size: TAG }).collect();
        for (ix, tag) in tags.iter().enumerate() {
            assert!(tag.at.x >= 0.0 && tag.at.y >= 0.0 && tag.end().x <= WINDOW.x && tag.end().y <= WINDOW.y);
            assert!(tags[..ix].iter().all(|other| !other.overlaps(tag)), "{ix} overlaps");
        }
    }

    #[test]
    fn a_free_tag_covers_its_corner() {
        let controls = [Area::new(20.0, 30.0, 80.0, 24.0), Area::new(120.0, 30.0, 80.0, 24.0)];
        let spots = place(&controls, &[TAG, TAG], WINDOW);
        for (control, &at) in controls.iter().zip(&spots) {
            assert_eq!(at, control.at - TAG * OVER);
            assert!(Area { at, size: TAG }.contains(control.at));
        }
    }

    #[test]
    fn aims_beside_a_button_inside_a_row() {
        let row = Area::new(0.0, 0.0, 200.0, 40.0);
        let button = Area::new(80.0, 10.0, 40.0, 20.0);
        let all = [row, button];
        assert_eq!(aim(&row, &all, |_| true), Some(v2(50.0, 20.0)));
        assert_eq!(aim(&button, &all, |_| true), Some(v2(100.0, 20.0)));
        assert_eq!(aim(&row, &all, |_| false), None);
        assert_eq!(aim(&row, &all, |at| at.x > 100.0), Some(v2(150.0, 20.0)));
    }

    #[test]
    fn finds_a_control_that_moved_a_little() {
        let before = Area::new(10.0, 100.0, 80.0, 24.0);
        let now = [Area::new(10.0, 60.0, 80.0, 24.0), Area::new(10.0, 118.0, 80.0, 24.0)];
        assert_eq!(same(&before, &now, false), Some(1));
        assert_eq!(same(&before, &[Area::new(10.0, 100.0, 60.0, 24.0)], true), None);
        let far = [Area::new(10.0, 300.0, 80.0, 24.0)];
        assert_eq!(same(&before, &far, false), None);
        assert_eq!(same(&before, &far, true), Some(0));
    }
}
