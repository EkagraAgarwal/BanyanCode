//! A whole session as one animated sheet: the tree grows in the order the work happened, in a few seconds.
//!
//! Every cube face carries the tick at which its cube came to be, and all faces keep their place from back to
//! front, so the picture is right at any moment. A viewer who asked for less motion gets the finished tree.

use std::collections::BTreeMap;
use std::fmt::Write;

use super::sheet::{
    Align, Area, Bar, Ink, Mark, Piece, Rgb, Sheet, Type, area, coarse, figure_row, frame, shown, wrap,
};
use crate::math::{V2, v2, v3};
use crate::tree::{Facet, LeafInput, LimbInput, Tone, Tree, Voxels};

/// Ticks per second of film.
pub const RATE: f32 = 10.0;
/// Seconds on the tree's clock per second of film, so a limb takes about a second to grow.
const PACE: f32 = 2.5;
/// The tree needs this long, on its own clock, until a new limb can hold steps.
const GROWN: f32 = 1.7;
/// Film before the first and after the last thing that happens.
const LEAD: f32 = 0.4;
const TAIL: f32 = 1.4;

/// Where each moment of the session falls on the film.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Film {
    /// Seconds of the session with their second on the film, both rising.
    points: Vec<(f32, f32)>,
    /// Places on the film where quiet time was cut short.
    pub cuts: Vec<f32>,
    pub seconds: f32,
}

impl Film {
    /// `moments` are seconds of the session at which something happened, in any order.
    pub fn new(moments: impl IntoIterator<Item = f32>) -> Self {
        let mut moments: Vec<f32> = moments.into_iter().filter(|at| at.is_finite()).collect();
        moments.sort_by(f32::total_cmp);
        moments.dedup();
        let mut gaps: Vec<f32> = moments.windows(2).map(|pair| pair[1] - pair[0]).collect();
        gaps.sort_by(f32::total_cmp);
        // Anything much longer than nine in ten of the pauses is a break in the work, not a part of it.
        let longest = gaps.get(gaps.len().saturating_sub(1) * 9 / 10).map_or(0.0, |gap| gap * 1.5);
        let whole: f32 = gaps.iter().map(|gap| gap.min(longest)).sum();
        let seconds = (10.0 + moments.len() as f32 * 0.12).clamp(12.0, 20.0);
        let scale = if whole > 0.0 { (seconds - LEAD - TAIL) / whole } else { 0.0 };
        let (mut points, mut cuts): (Vec<(f32, f32)>, _) = (Vec::with_capacity(moments.len()), Vec::new());
        for at in moments {
            let Some(&(before, film)) = points.last() else {
                points.push((at, LEAD));
                continue;
            };
            let gap = at - before;
            points.push((at, film + gap.min(longest) * scale));
            if gap > longest * 1.01 {
                cuts.push(film + longest * scale * 0.5);
            }
        }
        Self { points, cuts, seconds }
    }

    pub fn film(&self, at: f32) -> f32 {
        between(&self.points, at, |point| *point)
    }

    /// The second of the session that a second of the film shows.
    pub fn session(&self, film: f32) -> f32 {
        between(&self.points, film, |point| (point.1, point.0))
    }

    /// The last tick: everything has grown and the numbers are there.
    pub fn ticks(&self) -> u16 {
        (self.seconds * RATE).ceil() as u16
    }

    /// Never before the first tick, which is for what is there from the start.
    fn tick(film: f32) -> u16 {
        (film * RATE).ceil().max(1.0) as u16
    }
}

fn between(points: &[(f32, f32)], at: f32, of: impl Fn(&(f32, f32)) -> (f32, f32)) -> f32 {
    let next = points.partition_point(|point| of(point).0 <= at);
    let (Some(before), after) = (next.checked_sub(1).map(|ix| of(&points[ix])), points.get(next).map(&of)) else {
        return points.first().map_or(0.0, |point| of(point).1);
    };
    let Some(after) = after else { return before.1 };
    before.1 + (after.1 - before.1) * (at - before.0) / (after.0 - before.0).max(f32::EPSILON)
}

/// What the flipbook says beside the tree.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Words {
    pub title: Option<String>,
    pub project: String,
    pub date: String,
    /// Numbers that only show at the end.
    pub figures: Vec<(String, String)>,
    /// Names of the limbs, the trunk first.
    pub names: Vec<String>,
}

pub struct Flipbook<'a> {
    pub words: &'a Words,
    pub ink: Ink,
    pub wood: Rgb,
    /// With times in seconds of the session.
    pub limbs: &'a [LimbInput],
    /// In the order they began.
    pub leaves: &'a [LeafInput],
    /// Kinds of step, and the kind of every leaf.
    pub bars: &'a [Bar],
    pub kinds: &'a [usize],
    /// The last thing that happened, in seconds of the session.
    pub end: f32,
    pub turn: V2,
    pub color: &'a dyn Fn(&Tone) -> Rgb,
    pub repeat: bool,
}

pub struct Reel {
    pub sheet: Sheet,
    pub film: Film,
}

const SIZE: V2 = v2(1200.0, 800.0);
const SIDE: f32 = 48.0;
const LEFT: f32 = 770.0;
/// Agents named beside the tree. More would leave no room for the numbers.
const NAMES: usize = 6;

impl Flipbook<'_> {
    pub fn reel(&self) -> Reel {
        let ends = self.limbs.iter().filter_map(|limb| limb.ended);
        let moments = self.limbs.iter().map(|limb| limb.born).chain(self.leaves.iter().map(|leaf| leaf.born));
        let film = Film::new(moments.chain(ends).chain([self.end]));
        let limbs: Vec<LimbInput> = self
            .limbs
            .iter()
            .map(|limb| LimbInput {
                born: film.film(limb.born) * PACE,
                ended: limb.ended.map(|at| film.film(at) * PACE),
                ..limb.clone()
            })
            .collect();
        // A step can come so soon after its agent started that its limb is still growing.
        let ready = |leaf: &LeafInput| limbs.get(leaf.limb).map_or(0.0, |limb| limb.born + GROWN);
        let leaves: Vec<LeafInput> = self
            .leaves
            .iter()
            .map(|leaf| LeafInput { born: (film.film(leaf.born) * PACE).max(ready(leaf)), ..leaf.clone() })
            .collect();
        let mut tree = Tree::new(0.0);
        tree.sync(&limbs, &leaves);

        let label = match &self.words.title {
            Some(title) => format!("{title}: a coding session growing as a tree of cubes"),
            None => "A coding session growing as a tree of cubes".to_owned(),
        };
        let mut sheet = Sheet::new(SIZE, label, self.ink.bg);
        self.tree(&mut sheet, &tree, &film);
        self.beside(&mut sheet, &limbs, &leaves, &film);
        self.line(&mut sheet, &film);
        sheet.style = style(&sheet, &film, self.repeat);
        Reel { sheet, film }
    }

    fn tree(&self, sheet: &mut Sheet, tree: &Tree, film: &Film) {
        let room = area(SIDE + 14.0, 40.0, LEFT - SIDE - 76.0, 650.0);
        let mut voxels = Voxels::default();
        let done = film.seconds * PACE + 60.0;
        let grown = grow(&mut voxels, tree, film.ticks(), done, self.turn, room);
        let corners: Vec<_> = grown.iter().map(|face| (face.facet.corners, face.tick)).collect();
        let seen = shown(&corners, v2(LEFT, 720.0));
        for face in grown.iter().zip(seen).filter_map(|(face, seen)| seen.then_some(face)) {
            sheet.tick = face.tick;
            sheet.face(face.facet.corners, (self.color)(&coarse(&face.facet.tone)));
        }
        let (camera, by) = frame(&mut voxels, tree, done, self.turn, room);
        for tag in tree.tags(done, &camera).iter().filter(|tag| tag.limb < self.words.names.len()) {
            let Some(limb) = self.limbs.get(tag.limb) else { continue };
            let at = tag.anchor + by + v2(tag.side * 18.0 - 13.0, -13.0);
            sheet.tick = Film::tick(film.film(limb.born) + GROWN / PACE);
            sheet.badge(v2(at.x.clamp(20.0, LEFT - 60.0), at.y.clamp(20.0, 680.0)), 26.0, tag.limb, self.ink);
        }
        sheet.tick = 0;
    }

    /// Title, clock and counts, and the numbers that come at the end.
    fn beside(&self, sheet: &mut Sheet, limbs: &[LimbInput], leaves: &[LeafInput], film: &Film) {
        let (ink, words) = (self.ink, self.words);
        let wide = SIZE.x - SIDE - LEFT;
        let style = |size, weight, color| Type { size, weight, color, align: Align::Start };
        sheet.line(v2(LEFT, 66.0), wide, &words.project, style(19.0, 700, ink.text));
        sheet.line(v2(LEFT, 92.0), wide, &words.date, style(17.0, 400, ink.muted));
        let mut y = 104.0;
        if let Some(title) = &words.title {
            for line in wrap(title, style(34.0, 700, ink.text), wide, 3) {
                sheet.text(v2(LEFT, y + 38.0), line, style(34.0, 700, ink.text));
                y += 40.0;
            }
        }

        y += 58.0;
        let big = style(40.0, 700, ink.text);
        let last = film.ticks();
        let start = film.points.first().map_or(0.0, |point| point.0);
        let clock = (0..=last).map(|tick| {
            let at = if tick == last { self.end } else { film.session(f32::from(tick) / RATE) };
            clock((at - start).max(0.0))
        });
        counter(sheet, v2(LEFT, y), clock, big);
        let born: Vec<u16> = leaves.iter().map(|leaf| Film::tick(leaf.born / PACE)).collect();
        let count = (0..=last).map(|tick| born.iter().filter(|born| **born <= tick).count().to_string());
        counter(sheet, v2(LEFT + wide * 0.58, y), count, big);
        let small = style(16.0, 400, ink.muted);
        sheet.text(v2(LEFT, y + 24.0), "since the start", small);
        sheet.text(v2(LEFT + wide * 0.58, y + 24.0), "steps", small);

        y += 46.0;
        for (ix, name) in words.names.iter().enumerate().take(NAMES) {
            sheet.tick = if ix == 0 { 0 } else { limbs.get(ix).map_or(0, |limb| Film::tick(limb.born / PACE)) };
            match ix {
                0 => sheet.cube(v2(LEFT, y), 20.0, self.wood),
                _ => sheet.badge(v2(LEFT, y), 20.0, ix, ink),
            }
            sheet.line(v2(LEFT + 30.0, y + 15.5), wide - 30.0, name, style(16.0, 500, ink.text));
            y += 27.0;
        }
        if words.names.len() > NAMES {
            let next = limbs.get(NAMES).map_or(0, |limb| Film::tick(limb.born / PACE));
            sheet.tick = next;
            sheet.text(v2(LEFT, y + 15.0), format!("and {} more agents", words.names.len() - NAMES), small);
            y += 27.0;
        }
        sheet.tick = 0;

        let mut bars = self.bars.to_vec();
        for bar in &mut bars {
            bar.ticks.clear();
        }
        for (kind, tick) in self.kinds.iter().zip(&born) {
            if let Some(bar) = bars.get_mut(*kind) {
                bar.ticks.push(*tick);
            }
        }
        bars.iter_mut().for_each(|bar| bar.ticks.sort_unstable());
        let figures = 706.0 - words.figures.len().div_ceil(3) as f32 * figure_row(28.0);
        sheet.cells(area(LEFT, y + 14.0, wide, figures - y - 26.0), &bars, ink);
        sheet.tick = last;
        sheet.figures(area(LEFT, figures, wide, 0.0), 3, 28.0, &words.figures, ink);
        sheet.tick = 0;
    }

    /// The film as a line that fills up, open where quiet time was left out.
    fn line(&self, sheet: &mut Sheet, film: &Film) {
        const Y: f32 = 736.0;
        let ink = self.ink;
        let wide = SIZE.x - SIDE * 2.0;
        let last = film.ticks();
        let x = |film_at: f32| SIDE + wide * (film_at / film.seconds).clamp(0.0, 1.0);
        sheet.fill(area(SIDE, Y, wide, 4.0), ink.line);
        for tick in 1..=last {
            let (from, to) = (x(f32::from(tick - 1) / RATE), x(f32::from(tick) / RATE));
            sheet.tick = tick;
            // They overlap a little, or the seams would show.
            sheet.fill(area((from - 0.7).max(SIDE), Y, to - (from - 0.7).max(SIDE), 4.0), ink.text);
        }
        sheet.tick = 0;
        for cut in &film.cuts {
            sheet.fill(area(x(*cut) - 3.0, Y - 1.0, 6.0, 6.0), ink.bg);
        }
        for limb in self.limbs.iter().skip(1) {
            sheet.fill(area(x(film.film(limb.born)) - 1.0, Y - 9.0, 2.0, 7.0), ink.muted);
        }
        let mut notes = Vec::new();
        if self.limbs.len() > 1 {
            notes.push("An upright mark is an agent starting.");
        }
        if !film.cuts.is_empty() {
            notes.push("A gap in the line is quiet time cut short.");
        }
        let small = Type { size: 14.0, weight: 400, color: ink.faint, align: Align::Start };
        sheet.line(v2(SIDE, Y + 26.0), wide, &notes.join(" "), small);
    }
}

/// One text after another in the same place; the last one stays.
fn counter(sheet: &mut Sheet, at: V2, texts: impl Iterator<Item = String>, style: Type) {
    let mut open: Option<usize> = None;
    for (tick, text) in texts.enumerate() {
        let tick = tick as u16;
        if let Some(piece) = open.and_then(|ix| sheet.pieces.get_mut(ix)) {
            if matches!(&piece.mark, Mark::Text { text: known, .. } if *known == text) {
                continue;
            }
            piece.until = Some(tick);
        }
        open = Some(sheet.pieces.len());
        sheet.pieces.push(Piece { mark: Mark::Text { at, text, style }, from: tick, until: None });
    }
}

/// "48s", "12m 40s", "3h 05m 10s".
fn clock(seconds: f32) -> String {
    let seconds = seconds.max(0.0) as u64;
    match seconds {
        0..60 => format!("{seconds}s"),
        60..3600 => format!("{}m {:02}s", seconds / 60, seconds % 60),
        _ => format!("{}h {:02}m", seconds / 3600, seconds / 60 % 60),
    }
}

/// The CSS that shows every tick in its time. Without animations everything that stays is simply there.
fn style(sheet: &Sheet, film: &Film, repeat: bool) -> String {
    let mut from: BTreeMap<u16, ()> = BTreeMap::new();
    let mut spans: BTreeMap<(u16, u16), ()> = BTreeMap::new();
    for piece in &sheet.pieces {
        match piece.until {
            Some(until) => spans.insert((piece.from, until), ()),
            None if piece.from > 0 => from.insert(piece.from, ()),
            None => None,
        };
    }
    let mut css = String::from(".n{opacity:0}");
    let second = |tick: u16| f32::from(tick) / RATE;
    if repeat {
        // One round for all: the film, then the finished picture for a while. Each tick needs its own keyframes,
        // because a delay only counts for the first round.
        let round = film.seconds + 6.0;
        let share = |tick: u16| second(tick) / round * 100.0;
        for tick in from.into_keys() {
            let (start, end) = (share(tick), share(tick + 3));
            let _ = write!(
                css,
                "@keyframes k{tick}{{0%,{start:.2}%{{opacity:0}}{end:.2}%,100%{{opacity:1}}}}.t{tick}{{animation:k{tick} {round:.1}s linear infinite}}"
            );
        }
        for (start, end) in spans.into_keys() {
            // Steps, so one number never shines through the next.
            let (a, b) = (share(start), share(end));
            let before = if start == 0 { String::new() } else { format!("0%{{opacity:0}}{a:.2}%{{opacity:1}}") };
            let first = if start == 0 { "0%{opacity:1}" } else { "" };
            let _ = write!(
                css,
                "@keyframes k{start}u{end}{{{first}{before}{b:.2}%,100%{{opacity:0}}}}.t{start}u{end}{{animation:k{start}u{end} {round:.1}s step-end infinite}}"
            );
        }
    } else {
        css.push_str("@keyframes a{from{opacity:0}}@keyframes b{from,to{opacity:1}}");
        for tick in from.into_keys() {
            let _ = write!(css, ".t{tick}{{animation:a .3s {:.1}s both}}", second(tick));
        }
        for (start, end) in spans.into_keys() {
            let _ =
                write!(css, ".t{start}u{end}{{animation:b {:.1}s {:.1}s}}", second(end) - second(start), second(start));
        }
    }
    css.push_str("@media (prefers-reduced-motion:reduce){*{animation:none!important}}");
    css
}

/// A face with the tick its cube appeared at.
struct Grown {
    facet: Facet,
    tick: u16,
}

/// Every face that shows at any tick, back to front.
fn grow(voxels: &mut Voxels, tree: &Tree, last: u16, done: f32, turn: V2, room: Area) -> Vec<Grown> {
    let (camera, by) = frame(voxels, tree, done, turn, room);
    // The same view tilted a little further. Two pictures of one cube tell where in the grid it is.
    let mut second = camera.clone();
    second.pitch.snap(camera.pitch.value + 0.1);
    let first = voxels.facets(tree, done, &camera, false).facets.to_vec();
    let Some(grid) = Grid::new(&first, voxels.facets(tree, done, &second, false).facets) else { return Vec::new() };
    let mut known: BTreeMap<[i32; 4], Grown> = BTreeMap::new();
    for tick in 0..=last {
        let time = if tick == last { done } else { f32::from(tick) / RATE * PACE };
        let one = voxels.facets(tree, time, &camera, false).facets.to_vec();
        let two = voxels.facets(tree, time, &second, false).facets;
        for (a, b) in one.iter().zip(two) {
            known
                .entry(grid.key(a, b))
                .or_insert_with(|| Grown { facet: Facet { corners: a.corners.map(|corner| corner + by), ..*a }, tick });
        }
    }
    known.into_values().collect()
}

/// Which way a face looks: along x, z or y, in the order a cube's faces are drawn.
fn facing(facet: &Facet) -> usize {
    let [a, b, _, d] = facet.corners;
    // Up is always straight up on the screen, whichever way the tree is turned.
    match ((b.x - a.x).abs() < 0.01, (d.x - a.x).abs() < 0.01) {
        (true, _) => 0,
        (_, true) => 1,
        _ => 2,
    }
}

/// Steps along the grid as two cameras see them.
struct Grid {
    /// x, y and z in the first picture, then in the second.
    steps: [[V2; 3]; 2],
    from: [V2; 2],
    /// Whether the side facing the camera is the one with the larger x and z.
    signs: [f32; 3],
}

/// Half a face, in cubes: they are drawn a little larger than their cell.
const HALF: f32 = 0.535;

impl Grid {
    fn new(first: &[Facet], second: &[Facet]) -> Option<Self> {
        let steps = |facets: &[Facet]| {
            let side = facets.iter().find(|facet| facing(facet) == 1)?.corners;
            let other = facets.iter().find(|facet| facing(facet) == 0)?.corners;
            let part = 1.0 / (HALF * 2.0);
            Some([(side[1] - side[0]) * part, (side[3] - side[0]) * part, (other[3] - other[0]) * part])
        };
        let (a, b) = (steps(first)?, steps(second)?);
        // From above, whatever is nearer to the camera is lower on the screen.
        let signs = [a[0].y.signum(), 1.0, a[2].y.signum()];
        let mut grid = Self { steps: [a, b], from: [V2::default(); 2], signs };
        grid.from = [grid.centre(first.first()?, 0), grid.centre(second.first()?, 1)];
        Some(grid)
    }

    fn centre(&self, facet: &Facet, picture: usize) -> V2 {
        let axis = [0, 2, 1][facing(facet)];
        let middle = (facet.corners[0] + facet.corners[2]) * 0.5;
        middle - self.steps[picture][axis] * (self.signs[axis] * HALF)
    }

    /// Sorts faces the way the tree draws them: by height, then x, then z, always towards the camera.
    fn key(&self, a: &Facet, b: &Facet) -> [i32; 4] {
        let (one, two) = (self.centre(a, 0) - self.from[0], self.centre(b, 1) - self.from[1]);
        let [first, second] = &self.steps;
        // Three equations: both directions of the first picture and the height in the second.
        let column = |axis: usize| v3(first[axis].x, first[axis].y, second[axis].y);
        let (x, y, z, place) = (column(0), column(1), column(2), v3(one.x, one.y, two.y));
        let whole = x.dot(y.cross(z));
        let part = |value: f32, axis: usize| (value / whole * self.signs[axis]).round() as i32;
        [
            part(x.dot(place.cross(z)), 1),
            part(place.dot(y.cross(z)), 0),
            part(x.dot(y.cross(place)), 2),
            facing(a) as i32,
        ]
    }
}

#[cfg(test)]
mod tests {
    use super::super::sheet::tests::check;
    use super::*;
    use crate::tree::{Growth, Role};

    const INK: Ink = Ink {
        bg: [20, 20, 20],
        raised: [30, 30, 30],
        line: [60, 60, 60],
        text: [240, 240, 240],
        muted: [180, 180, 180],
        faint: [120, 120, 120],
    };

    fn inputs() -> (Vec<LimbInput>, Vec<LeafInput>) {
        let limb = |id: &str, parent, born: f32| LimbInput {
            id: id.into(),
            parent,
            born,
            ended: parent.map(|_| born + 300.0),
            state: Growth::Done,
        };
        // An hour of nothing before the last eight steps.
        let leaf = |ix: usize| LeafInput {
            key: format!("call{ix}"),
            limb: ix % 3,
            role: Role::Edit,
            born: 130.0 + ix as f32 * 20.0 + if ix >= 32 { 3600.0 } else { 0.0 },
            failed: false,
            live: false,
        };
        (
            vec![limb("lead", None, 0.0), limb("one", Some(0), 60.0), limb("two", Some(0), 120.0)],
            (0..40).map(leaf).collect(),
        )
    }

    fn reel(repeat: bool) -> Reel {
        let (limbs, leaves) = inputs();
        let words = Words {
            title: Some("Fix <T>".into()),
            figures: vec![("$1.42".into(), "cost".into())],
            names: vec!["Lead".into(), "One".into(), "Two".into()],
            ..Default::default()
        };
        let bar = |name: &str, count| Bar { name: name.into(), color: [1, 99, 9], count, ticks: Vec::new() };
        let kinds: Vec<usize> = (0..leaves.len()).map(|ix| ix % 2).collect();
        let color = |tone: &Tone| [(tone.light * 100.0) as u8, 80, 40];
        Flipbook {
            words: &words,
            ink: INK,
            wood: [90, 70, 50],
            limbs: &limbs,
            leaves: &leaves,
            bars: &[bar("Editing", 20), bar("Reading", 20)],
            kinds: &kinds,
            end: 4600.0,
            turn: v2(0.3, 0.1),
            color: &color,
            repeat,
        }
        .reel()
    }

    #[test]
    fn long_pauses_shrink_and_the_order_stays() {
        let film = Film::new([0.0, 10.0, 25.0, 30.0, 45.0, 50.0, 60.0, 7260.0, 7270.0, 7280.0, 7290.0, 7300.0]);
        assert!((12.0..=20.0).contains(&film.seconds));
        assert_eq!(film.cuts.len(), 1);
        assert!(film.film(7260.0) - film.film(60.0) < film.seconds * 0.25);
        let on_film: Vec<f32> = [0.0, 10.0, 25.0, 60.0, 500.0, 7260.0, 7300.0].map(|at| film.film(at)).to_vec();
        assert!(on_film.windows(2).all(|pair| pair[0] < pair[1]), "{on_film:?}");
        assert!((film.film(7300.0) - (film.seconds - TAIL)).abs() < 0.01);
        for at in [0.0, 18.0, 55.0, 7265.0] {
            assert!((film.session(film.film(at)) - at).abs() < 0.1, "{at}");
        }
        for few in [Film::new([]), Film::new([5.0]), Film::new([f32::NAN])] {
            assert!(few.film(5.0).is_finite() && few.session(3.0).is_finite());
        }
    }

    #[test]
    fn faces_keep_the_order_of_the_real_tree() {
        let (limbs, leaves) = inputs();
        let mut tree = Tree::new(0.0);
        let quick = |at: f32| at * 0.01;
        let limbs: Vec<_> = limbs.into_iter().map(|limb| LimbInput { born: quick(limb.born), ..limb }).collect();
        let leaves: Vec<_> = leaves.into_iter().map(|leaf| LeafInput { born: quick(leaf.born), ..leaf }).collect();
        tree.sync(&limbs, &leaves);
        let room = area(0.0, 0.0, 700.0, 600.0);
        for turn in [v2(0.0, 0.0), v2(1.9, 0.5), v2(-2.4, 0.9)] {
            let mut voxels = Voxels::default();
            let grown = grow(&mut voxels, &tree, 160, 1000.0, turn, room);
            let (camera, by) = frame(&mut voxels, &tree, 1000.0, turn, room);
            // At the end, the faces the tree itself draws must all be there, in the order it draws them.
            let real = voxels.facets(&tree, 1000.0, &camera, false).facets.to_vec();
            let mut rest = grown.iter();
            for face in &real {
                let at = face.corners[0] + by;
                assert!(rest.any(|one| one.facet.corners[0].distance(at) < 0.05 && one.facet.tone == face.tone));
            }
            assert!(grown.len() > real.len() && grown.len() < real.len() * 2, "{} {}", grown.len(), real.len());
            assert!(grown.iter().any(|face| face.tick == 0) && grown.iter().any(|face| face.tick > 100));
            assert!(grown.iter().all(|face| face.facet.leaf.is_none() || face.tick > 0));
        }
    }

    #[test]
    fn the_file_animates_without_scripts_and_can_stand_still() {
        for repeat in [false, true] {
            let reel = reel(repeat);
            let svg = reel.sheet.svg();
            check(&svg.replace("infinite", ""));
            assert!(svg.len() < 1_000_000, "{}", svg.len());
            assert!(svg.contains("@media (prefers-reduced-motion:reduce){*{animation:none!important}}"));
            assert!(svg.contains("Fix &lt;T&gt;") && svg.contains(">$1.42<"));
            let last = reel.film.ticks();
            assert!(reel.sheet.pieces.iter().all(|piece| piece.from <= last));
            for piece in &reel.sheet.pieces {
                let class = match piece.until {
                    Some(until) => format!(".t{}u{until}{{", piece.from),
                    None if piece.from > 0 => format!(".t{}{{", piece.from),
                    None => continue,
                };
                assert!(svg.contains(&class), "{class}");
            }
        }
    }

    #[test]
    fn the_counter_ends_on_the_real_number_of_steps() {
        let reel = reel(false);
        let staying: Vec<&str> = reel
            .sheet
            .pieces
            .iter()
            .filter(|piece| piece.until.is_none())
            .filter_map(|piece| match &piece.mark {
                Mark::Text { text, .. } => Some(text.as_str()),
                Mark::Face { .. } => None,
            })
            .collect();
        assert!(staying.contains(&"40") && staying.contains(&"1h 16m"), "{staying:?}");
        // Exactly one clock and one count at every tick.
        for tick in 0..=reel.film.ticks() {
            let on = reel.sheet.pieces.iter().filter(|piece| {
                let big = matches!(&piece.mark, Mark::Text { style, .. } if style.size == 40.0);
                big && piece.from <= tick && piece.until.is_none_or(|until| tick < until)
            });
            assert_eq!(on.count(), 2, "{tick}");
        }
    }
}
