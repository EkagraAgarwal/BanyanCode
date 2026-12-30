//! Turns scene geometry into flat-coloured shapes on a canvas.

use std::cell::Cell;
use std::f32::consts::TAU;
use std::hash::{Hash, Hasher};
use std::rc::Rc;
use std::time::{Duration, Instant};

use banyan_scene::Camera;
use banyan_scene::math::{V2, v2};
use banyan_scene::tree::{Facet, Role, Tone};
use gpui_kit::prelude::*;
use gpui_kit::{
    App, Bounds, ContentMask, Context, Entity, FillOptions, FillRule, Hsla, Path, PathBuilder, PathStyle, Pixels,
    Point, Rgba, Window, canvas, fill, point, px, size,
};
use rustc_hash::{FxHashMap, FxHashSet, FxHasher};
use smallvec::SmallVec;

use crate::theme::{SCENE_ROLES, SceneColours, scene_row};

/// Eases a camera to an angle the short way round, however often it has been turned.
pub fn turn_to(camera: &mut Camera, yaw: f32, pitch: f32) {
    let whole = ((camera.yaw.value - yaw) / TAU).round() * TAU;
    camera.yaw.value -= whole;
    camera.yaw.target = yaw;
    camera.pitch.target = pitch;
}

/// `share` of the second colour in the first.
pub fn mix(a: Hsla, b: Hsla, share: f32) -> Hsla {
    let (a, b) = (a.to_rgb(), b.to_rgb());
    let blend = |a: f32, b: f32| a + (b - a) * share;
    Rgba { r: blend(a.r, b.r), g: blend(a.g, b.g), b: blend(a.b, b.b), a: 1.0 }.into()
}

/// The two triangles of a convex quad, split along its first-to-third diagonal.
/// GPUI's Path has no direct triangle entry point, so faces are written to the
/// path builder as two triangle subpaths instead of one contour.
pub fn quad_triangles<T: Copy>(corners: [T; 4]) -> [[T; 3]; 2] {
    [[corners[0], corners[1], corners[2]], [corners[0], corners[2], corners[3]]]
}

/// A colour in more or less light; 1 leaves it as it is.
pub fn lit(color: Hsla, light: f32) -> Hsla {
    let color = color.to_rgb();
    let part = |own: f32| (own * light).min(1.0);
    Rgba { r: part(color.r), g: part(color.g), b: part(color.b), a: color.a }.into()
}

/// Built shapes and their colours, in painting order.
type Paths = Vec<(Path, Hsla)>;

/// Collects shapes and paints every run of one colour as a single path.
pub struct Shapes {
    origin: Point<Pixels>,
    /// Scene colours by role, tone and face. Only the tree has them.
    scene: Option<Box<[[[Rgba; 3]; 3]; SCENE_ROLES]>>,
    clip: Bounds<Pixels>,
    runs: Vec<(u32, Hsla, PathBuilder)>,
    /// Paths built once by a cached picture, painted in order before any runs.
    ready: Rc<Paths>,
}

impl Shapes {
    pub fn new(bounds: Bounds<Pixels>) -> Self {
        Self { origin: bounds.origin, scene: None, clip: bounds, runs: Vec::new(), ready: Rc::default() }
    }

    /// A painter for a picture whose paths were built earlier. Painting reuses
    /// them as they are, so an unchanged picture costs no rebuilding.
    pub fn from_paths(bounds: Bounds<Pixels>, ready: Rc<Vec<(Path, Hsla)>>) -> Self {
        let mut shapes = Self::new(bounds);
        shapes.ready = ready;
        shapes
    }

    /// Paints the shapes shifted by this much, for a pan that reuses the built picture.
    pub fn shifted(mut self, by: V2) -> Self {
        self.origin = point(self.origin.x + px(by.x), self.origin.y + px(by.y));
        self
    }

    /// Builds the collected runs into paths, in painting order.
    pub fn build_paths(self) -> Paths {
        self.runs.into_iter().filter_map(|(_, color, path)| path.build().ok().map(|built| (built, color))).collect()
    }

    /// For the tree, whose cubes have colours of their own.
    pub fn tree(bounds: Bounds<Pixels>, colours: &SceneColours) -> Self {
        let scene = colours.tones.map(|row| row.map(|faces| faces.map(|c| c.to_rgb())));
        Self {
            origin: bounds.origin,
            scene: Some(Box::new(scene)),
            clip: bounds,
            runs: Vec::new(),
            ready: Rc::default(),
        }
    }

    /// The colour of a tree face.
    pub fn tone(&self, tone: &Tone) -> Option<Hsla> {
        // Flat colour per face from the scene table; glow only pulses live calls.
        let ix = scene_row(tone.role, tone.pick);
        let pick = if tone.role == Role::Flower { 0 } else { tone.pick.min(2) as usize };
        let color = self.scene.as_ref()?[ix][pick][tone.face.min(2) as usize];
        let part = |own: f32| (own * tone.glow).min(1.0);
        Some(Rgba { r: part(color.r), g: part(color.g), b: part(color.b), a: color.a }.into())
    }

    fn at(&self, x: f32, y: f32) -> Point<Pixels> {
        point(self.origin.x + px(x), self.origin.y + px(y))
    }

    /// The path for a colour. Joins the one before it when the colour is the same, so order holds.
    fn run(&mut self, color: Hsla) -> &mut PathBuilder {
        // Colour identity from the floats themselves; converting to RGB per face is slow.
        let key = color.h.to_bits()
            ^ color.s.to_bits().rotate_left(8)
            ^ color.l.to_bits().rotate_left(16)
            ^ color.a.to_bits().rotate_left(24);
        if self.runs.last().is_none_or(|run| run.0 != key) {
            // Shapes of one colour overlap, and all turn the same way, so nothing cancels out.
            let style = PathStyle::Fill(FillOptions { fill_rule: FillRule::NonZero });
            self.runs.push((key, color, PathBuilder::fill().with_style(style)));
        }
        let last = self.runs.len() - 1;
        &mut self.runs[last].2
    }

    /// A cube face. Faces arrive back to front, so their order must hold.
    pub fn facet(&mut self, facet: &Facet) {
        if let Some(color) = self.tone(&facet.tone) {
            self.face(facet.corners, color);
        }
    }

    /// Four corners in either direction; all faces are painted turning the same way.
    pub fn face(&mut self, corners: [V2; 4], color: Hsla) {
        let mut points = corners.map(|corner| self.at(corner.x, corner.y));
        let turn: f32 = (0..4)
            .map(|ix| {
                let (a, b) = (points[ix], points[(ix + 1) % 4]);
                f32::from(a.x) * f32::from(b.y) - f32::from(b.x) * f32::from(a.y)
            })
            .sum();
        if turn < 0.0 {
            points.reverse();
        }
        // The canvas clips to its bounds, so a face wholly outside paints nothing.
        let (mut min_x, mut max_x, mut min_y, mut max_y) = (points[0].x, points[0].x, points[0].y, points[0].y);
        for point in &points[1..] {
            min_x = min_x.min(point.x);
            max_x = max_x.max(point.x);
            min_y = min_y.min(point.y);
            max_y = max_y.max(point.y);
        }
        if max_x < self.clip.left()
            || min_x > self.clip.right()
            || max_y < self.clip.top()
            || min_y > self.clip.bottom()
        {
            return;
        }
        let path = self.run(color);
        for tri in quad_triangles(points) {
            path.move_to(tri[0]);
            path.line_to(tri[1]);
            path.line_to(tri[2]);
            path.close();
        }
    }

    pub fn line(&mut self, from: V2, to: V2, width: f32, color: Hsla) {
        let side = (to - from).perp().normalized() * (width * 0.5);
        self.face([from + side, to + side, to - side, from - side], color);
    }

    pub fn paint(self, window: &mut Window) {
        for (path, color) in self.ready.iter() {
            window.paint_path(path.clone(), *color);
        }
        for (_, color, path) in self.runs {
            // Building fails only on a point that is not a number, and then nothing is worth drawing.
            if let Ok(path) = path.build() {
                window.paint_path(path, color);
            }
        }
    }
}

/// A flat shape with four corners in the colour it is painted in.
pub type Face = ([V2; 4], Hsla);

/// The last picture that was painted whole. Mostly only water and a few cubes move, so the next pictures are
/// this one with small places painted over.
#[derive(Default)]
pub struct Album(Option<Page>);

struct Page {
    whole: Entity<Whole>,
    faces: FxHashMap<u64, Area>,
    bounds: Bounds<Pixels>,
    since: Instant,
    /// A later picture was made from it, so it is worth a view of its own.
    kept: bool,
}

/// A whole picture as a view. As long as it stays the same, the window copies it from the last frame, which
/// costs nearly nothing however many shapes it has. That only works beside the view whose pictures it is
/// for: a view inside another one is drawn again with it.
pub struct Whole {
    paths: Rc<Paths>,
    bounds: Bounds<Pixels>,
    /// It has been painted as a view, so it lies under the places already.
    under: Rc<Cell<bool>>,
}

/// A picture ready to show: a whole one, and the places that changed since.
#[derive(Clone)]
pub struct Painting {
    whole: Entity<Whole>,
    ground: Option<Hsla>,
    places: Rc<Vec<(Bounds<Pixels>, Paths)>>,
}

impl Render for Whole {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let (bounds, paths, under) = (self.bounds, self.paths.clone(), self.under.clone());
        let paint = move |_, _, window: &mut Window, _: &mut App| {
            under.set(true);
            Shapes::from_paths(bounds, paths).paint(window);
        };
        canvas(|_, _, _| {}, paint).size_full()
    }
}

impl Album {
    /// The whole picture that shows through the places, to lay under the view that paints them.
    pub fn under(&self) -> Option<Entity<Whole>> {
        self.0.as_ref().filter(|page| page.kept).map(|page| page.whole.clone())
    }

    /// With more places than this a new whole picture is soon less work.
    const PLACES: usize = 40;
    const REST: Duration = Duration::from_secs(2);

    /// The picture these faces make, painted back to front on `ground`. Without an opaque ground nothing can
    /// be painted over, so the picture is always made whole.
    pub fn picture(
        &mut self,
        faces: &[Face],
        bounds: Bounds<Pixels>,
        scale: f32,
        ground: Option<Hsla>,
        cx: &mut App,
    ) -> Painting {
        let view = v2(bounds.size.width.into(), bounds.size.height.into());
        let keys: Vec<u64> = faces.iter().map(face_key).collect();
        let page = self.0.as_mut().filter(|page| page.bounds == bounds);
        let known = page.zip(ground).and_then(|(page, ground)| {
            let areas = changed(faces, &keys, &page.faces, view)?;
            let worn = areas.len() > Self::PLACES && page.since.elapsed() > Self::REST;
            (!worn).then_some((page, ground, areas))
        });
        let Some((page, ground, areas)) = known else {
            let mut shapes = Shapes::new(bounds);
            by_colour(faces, view).into_iter().for_each(|ix| shapes.face(faces[ix].0, faces[ix].1));
            let paths = Rc::new(shapes.build_paths());
            let whole = cx.new(|_| Whole { paths, bounds, under: Rc::default() });
            let faces = keys.into_iter().zip(faces.iter().map(|face| Area::of(&face.0))).collect();
            let page = Page { whole: whole.clone(), faces, bounds, since: Instant::now(), kept: false };
            self.0 = ground.map(|_| page);
            return Painting { whole, ground, places: Rc::default() };
        };
        page.kept = true;
        // Whole device pixels, so that no edge of a place shows.
        let areas: Vec<Area> = areas.iter().map(|area| area.on_pixels(bounds, scale)).collect();
        let places = areas.iter().zip(within(faces, &areas, view)).map(|(area, inside)| {
            let place = Bounds {
                origin: point(bounds.origin.x + px(area.low.x), bounds.origin.y + px(area.low.y)),
                size: size(px(area.high.x - area.low.x), px(area.high.y - area.low.y)),
            };
            let mut shapes = Shapes::new(place);
            for (corners, color) in inside {
                shapes.face(corners, color);
            }
            (place, shapes.build_paths())
        });
        Painting { whole: page.whole.clone(), ground: Some(ground), places: Rc::new(places.collect()) }
    }
}

impl Painting {
    /// The picture as an element that fills its parent.
    pub fn show(self) -> impl IntoElement {
        let Self { whole, ground, places } = self;
        let paint = move |_, _, window: &mut Window, cx: &mut App| {
            let whole = whole.read(cx);
            if !whole.under.get() {
                // An older one may lie there still.
                window.paint_quad(fill(whole.bounds, ground.unwrap_or_default()));
                Shapes::from_paths(whole.bounds, whole.paths.clone()).paint(window);
            }
            for (place, paths) in places.iter() {
                window.with_content_mask(Some(ContentMask { bounds: *place }), |window| {
                    window.paint_quad(fill(*place, ground.unwrap_or_default()));
                    for (path, color) in paths {
                        window.paint_path(path.clone(), *color);
                    }
                });
            }
        };
        canvas(|_, _, _| {}, paint).absolute().size_full()
    }
}

/// A rectangle, by its corners.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Area {
    low: V2,
    high: V2,
}

impl Area {
    fn of(corners: &[V2; 4]) -> Self {
        Self {
            low: corners.iter().fold(corners[0], |low, at| v2(low.x.min(at.x), low.y.min(at.y))),
            high: corners.iter().fold(corners[0], |high, at| v2(high.x.max(at.x), high.y.max(at.y))),
        }
    }

    fn meets(&self, other: &Self) -> bool {
        self.low.x < other.high.x && other.low.x < self.high.x && self.low.y < other.high.y && other.low.y < self.high.y
    }

    fn with(&self, other: &Self) -> Self {
        Self {
            low: v2(self.low.x.min(other.low.x), self.low.y.min(other.low.y)),
            high: v2(self.high.x.max(other.high.x), self.high.y.max(other.high.y)),
        }
    }

    fn grown(&self, by: f32) -> Self {
        Self { low: v2(self.low.x - by, self.low.y - by), high: v2(self.high.x + by, self.high.y + by) }
    }

    fn size(&self) -> f32 {
        (self.high.x - self.low.x) * (self.high.y - self.low.y)
    }

    fn on_pixels(&self, bounds: Bounds<Pixels>, scale: f32) -> Self {
        let (left, top) = (f32::from(bounds.origin.x), f32::from(bounds.origin.y));
        let down = |at: f32, from: f32| ((at + from) * scale).floor() / scale - from;
        let up = |at: f32, from: f32| ((at + from) * scale).ceil() / scale - from;
        Self {
            low: v2(down(self.low.x, left), down(self.low.y, top)),
            high: v2(up(self.high.x, left), up(self.high.y, top)),
        }
    }
}

/// For each place the faces that show inside, in painting order, measured from its corner.
fn within(faces: &[Face], areas: &[Area], view: V2) -> Vec<Vec<Face>> {
    // The places by the squares of a coarse grid they reach into, as most faces are in none.
    const SQUARE: f32 = 32.0;
    let columns = (view.x / SQUARE).ceil().max(1.0) as usize;
    let rows = (view.y / SQUARE).ceil().max(1.0) as usize;
    let span = |low: f32, high: f32, count: usize| {
        let at = |place: f32| ((place / SQUARE).max(0.0) as usize).min(count - 1);
        at(low)..=at(high)
    };
    let squares = |area: &Area| {
        let across = span(area.low.x, area.high.x, columns);
        span(area.low.y, area.high.y, rows)
            .flat_map(move |row| across.clone().map(move |column| row * columns + column))
    };
    let mut grid: Vec<SmallVec<[u32; 4]>> = vec![SmallVec::new(); columns * rows];
    for (ix, area) in areas.iter().enumerate() {
        squares(area).for_each(|square| grid[square].push(ix as u32));
    }
    let mut inside: Vec<Vec<Face>> = vec![Vec::new(); areas.len()];
    let mut last = vec![usize::MAX; areas.len()];
    for (at, (corners, color)) in faces.iter().enumerate() {
        let size = Area::of(corners);
        for square in squares(&size) {
            for &ix in &grid[square] {
                let ix = ix as usize;
                if last[ix] != at && size.meets(&areas[ix]) {
                    last[ix] = at;
                    inside[ix].push((corners.map(|corner| corner - areas[ix].low), *color));
                }
            }
        }
    }
    let ordered = inside
        .iter()
        .zip(areas)
        .map(|(inside, area)| by_colour(inside, area.high - area.low).into_iter().map(|ix| inside[ix]).collect());
    ordered.collect()
}

fn face_key((corners, color): &Face) -> u64 {
    let mut hasher = FxHasher::default();
    for corner in corners {
        (corner.x.to_bits(), corner.y.to_bits()).hash(&mut hasher);
    }
    [color.h, color.s, color.l, color.a].map(f32::to_bits).hash(&mut hasher);
    hasher.finish()
}

/// The places where these faces differ from an older picture, apart from each other. None when so much differs
/// that a whole new picture is less work.
fn changed(faces: &[Face], keys: &[u64], old: &FxHashMap<u64, Area>, view: V2) -> Option<Vec<Area>> {
    let most = (faces.len() / 8).max(200);
    let fresh: FxHashSet<u64> = keys.iter().copied().collect();
    let gone = old.iter().filter(|(key, _)| !fresh.contains(key)).map(|(_, area)| *area);
    let come = keys.iter().zip(faces).filter(|(key, _)| !old.contains_key(key)).map(|(_, face)| Area::of(&face.0));
    let all: Vec<Area> = gone.chain(come).take(most + 1).collect();
    if all.len() > most {
        return None;
    }
    let mut apart: Vec<Area> = Vec::new();
    for area in all {
        // Edges are softened into the pixels next to them.
        let mut area = area.grown(1.5);
        if area.high.x < 0.0 || area.high.y < 0.0 || area.low.x > view.x || area.low.y > view.y {
            continue;
        }
        while let Some(at) = apart.iter().position(|other| other.meets(&area)) {
            area = area.with(&apart.swap_remove(at));
        }
        apart.push(area);
    }
    (apart.iter().map(Area::size).sum::<f32>() < view.x * view.y * 0.3).then_some(apart)
}

/// An order that paints the same picture with faces of one colour together.
///
/// Every shape painted costs the same whatever its size, and neighbouring cubes
/// differ in tone, so painting them back to front means thousands of shapes. A
/// face only has to come after the earlier faces it covers. Faces that merely
/// share an edge may swap: they overlap by less than a pixel. Faces wholly
/// behind others are left out.
fn by_colour(faces: &[Face], view: V2) -> Vec<usize> {
    const CELL: f32 = 12.0;
    let seen = uncovered(faces, view);
    let (cols, rows) = ((view.x / CELL).ceil().max(1.0) as usize, (view.y / CELL).ceil().max(1.0) as usize);
    let mut cells: Vec<Vec<u32>> = vec![Vec::new(); cols * rows];
    let mut batches: Vec<(Hsla, Vec<usize>)> = Vec::new();
    let mut batch_of = vec![0usize; faces.len()];
    let mut cores: Vec<[V2; 4]> = Vec::with_capacity(faces.len());
    for (ix, (corners, color)) in faces.iter().enumerate() {
        if !seen[ix] {
            cores.push(*corners);
            continue;
        }
        let middle = corners.iter().fold(V2::default(), |sum, corner| sum + *corner) * 0.25;
        let core = corners.map(|corner| {
            let inward = middle - corner;
            corner + inward * (1.2 / inward.length().max(1.2))
        });
        cores.push(core);
        let low = core.iter().fold(core[0], |low, at| V2 { x: low.x.min(at.x), y: low.y.min(at.y) });
        let high = core.iter().fold(core[0], |high, at| V2 { x: high.x.max(at.x), y: high.y.max(at.y) });
        if high.x < 0.0 || high.y < 0.0 || low.x > view.x || low.y > view.y {
            continue;
        }
        let across = |at: f32, count: usize| ((at / CELL).max(0.0) as usize).min(count - 1);
        let (x, y) = (across(low.x, cols)..=across(high.x, cols), across(low.y, rows)..=across(high.y, rows));
        let near = || y.clone().flat_map(|y| x.clone().map(move |x| y * cols + x));
        // The first batch this face may join, counting from one.
        let after = near().flat_map(|cell| &cells[cell]).fold(0, |after, other| {
            let other = *other as usize;
            let earliest = batch_of[other] + usize::from(faces[other].1 != *color);
            if earliest > after && overlap(&core, &cores[other]) { earliest } else { after }
        });
        let batch = (after..batches.len()).find(|batch| batches[*batch].0 == *color).unwrap_or(batches.len());
        if batch == batches.len() {
            batches.push((*color, Vec::new()));
        }
        batches[batch].1.push(ix);
        batch_of[ix] = batch;
        for cell in near() {
            cells[cell].push(ix as u32);
        }
    }
    batches.into_iter().flat_map(|(_, faces)| faces).collect()
}

/// Which faces show at all, looking from the front at every other pixel.
fn uncovered(faces: &[Face], view: V2) -> Vec<bool> {
    const STEP: f32 = 2.0;
    let (cols, rows) = ((view.x / STEP).ceil().max(1.0) as usize, (view.y / STEP).ceil().max(1.0) as usize);
    let mut covered = vec![false; cols * rows];
    let mut seen = vec![false; faces.len()];
    for (ix, (corners, _)) in faces.iter().enumerate().rev() {
        let low = corners.iter().fold(f32::MAX, |low, at| low.min(at.y));
        let high = corners.iter().fold(f32::MIN, |high, at| high.max(at.y));
        // Rows and columns whose sample point, half a step in, lies inside.
        let first = |at: f32| (at / STEP - 0.5).ceil().max(0.0) as usize;
        let past = |at: f32, count: usize| ((at / STEP + 0.5).floor().max(0.0) as usize).min(count);
        let mut sampled = false;
        for row in first(low)..past(high, rows) {
            let y = (row as f32 + 0.5) * STEP;
            let (mut left, mut right) = (f32::MAX, f32::MIN);
            for side in 0..4 {
                let (from, to) = (corners[side], corners[(side + 1) % 4]);
                if (from.y <= y) != (to.y <= y) {
                    let x = from.x + (y - from.y) / (to.y - from.y) * (to.x - from.x);
                    (left, right) = (left.min(x), right.max(x));
                }
            }
            for point in &mut covered[row * cols..(row + 1) * cols]
                [first(left).min(cols)..past(right, cols).max(first(left).min(cols))]
            {
                sampled = true;
                seen[ix] |= !*point;
                *point = true;
            }
        }
        // A face too thin to hit a sample may still show as a line.
        seen[ix] |= !sampled;
    }
    seen
}

/// Whether two convex shapes overlap: no edge of either separates them.
fn overlap(one: &[V2; 4], two: &[V2; 4]) -> bool {
    [one, two].iter().all(|shape| {
        (0..4).all(|ix| {
            let side = (shape[(ix + 1) % 4] - shape[ix]).perp();
            let span = |shape: &[V2; 4]| {
                shape.iter().fold((f32::MAX, f32::MIN), |(low, high), at| {
                    let along = at.x * side.x + at.y * side.y;
                    (low.min(along), high.max(along))
                })
            };
            let (a, b) = (span(one), span(two));
            a.0 < b.1 && b.0 < a.1
        })
    })
}

#[cfg(test)]
mod tests {
    use banyan_scene::math::v3;

    use super::*;

    #[test]
    fn a_quad_splits_into_two_triangles_that_cover_it() {
        let corners = [v2(0.0, 0.0), v2(3.0, 1.0), v2(4.0, 4.0), v2(1.0, 3.0)];
        let tris = quad_triangles(corners);
        let tri_area =
            |t: [V2; 3]| ((t[1].x - t[0].x) * (t[2].y - t[0].y) - (t[2].x - t[0].x) * (t[1].y - t[0].y)).abs() * 0.5;
        let quad_area: f32 = (0..4)
            .map(|ix| {
                let (a, b) = (corners[ix], corners[(ix + 1) % 4]);
                a.x * b.y - b.x * a.y
            })
            .sum::<f32>()
            .abs()
            * 0.5;
        assert!((tri_area(tris[0]) + tri_area(tris[1]) - quad_area).abs() < 1e-5);
        // The shared diagonal is the quad's first-to-third diagonal.
        assert_eq!(tris[0][2], tris[1][1]);
        assert_eq!(tris[0][2], corners[2]);
    }

    #[test]
    fn a_camera_turned_many_times_goes_home_the_short_way() {
        let mut camera = Camera::new(v3(0.0, 0.0, 0.0), 40.0);
        camera.yaw.snap(TAU * 5.0 + 0.4);
        let before = camera.project(v3(1.0, 0.0, 2.0));
        turn_to(&mut camera, 0.0, 0.0);
        assert!(camera.project(v3(1.0, 0.0, 2.0)).distance(before) < 0.01);
        assert!((camera.yaw.value - camera.yaw.target).abs() < 0.5);
    }

    #[test]
    fn a_place_painted_over_shows_what_a_new_picture_would() {
        use banyan_scene::math::Rng;
        let view = v2(400.0, 300.0);
        let mut rng = Rng::new(11);
        let square = |at: V2, size: f32| [at, at + v2(size, 0.0), at + v2(size, size), at + v2(0.0, size)];
        let mut before: Vec<Face> = (0..700)
            .map(|ix| {
                let at = v2(rng.unit() * 380.0, rng.unit() * 280.0);
                (square(at, 9.0 + rng.unit() * 12.0), gpui_kit::hsla((ix % 5) as f32 * 0.19, 1.0, 0.5, 1.0))
            })
            .collect();
        let blue = gpui_kit::hsla(0.6, 1.0, 0.7, 1.0);
        before.insert(350, (square(v2(60.0, 60.0), 14.0), blue));
        let mut after = before.clone();
        // One face moves and another changes colour.
        after[350].0 = square(v2(71.0, 66.0), 14.0);
        after[600].1 = blue;

        let known = |faces: &[Face]| -> FxHashMap<u64, Area> {
            faces.iter().map(|face| (face_key(face), Area::of(&face.0))).collect()
        };
        let keys: Vec<u64> = after.iter().map(face_key).collect();
        let areas = changed(&after, &keys, &known(&before), view).expect("little changed");
        assert!((1..=3).contains(&areas.len()), "{areas:?}");
        let inside = |corners: &[V2; 4], at: V2, by: f32| {
            at.x > corners[0].x + by && at.x < corners[2].x - by && at.y > corners[0].y + by && at.y < corners[2].y - by
        };
        let edge = |at: V2| after.iter().chain(&before).any(|(c, _)| inside(c, at, -1.3) && !inside(c, at, 1.3));
        let top = |faces: &[Face], at: V2| faces.iter().rev().find(|(c, _)| inside(c, at, 0.0)).map(|face| face.1);
        let places = within(&after, &areas, view);
        let mut over = 0;
        for step in 0..120_000 {
            let at = v2((step % 400) as f32 + 0.5, (step / 400) as f32 + 0.5);
            if edge(at) {
                continue;
            }
            let place =
                areas.iter().zip(&places).find(|(area, _)| area.meets(&Area { low: at, high: at + v2(0.01, 0.01) }));
            let shown = match place {
                Some((area, inside)) => top(inside, at - area.low),
                None => top(&before, at),
            };
            over += usize::from(place.is_some());
            assert_eq!(shown, top(&after, at), "{at:?}");
        }
        assert!(over > 20, "{over}");

        // Another picture altogether is made whole.
        let other: Vec<Face> = before.iter().map(|(c, color)| (c.map(|c| c + v2(0.5, 0.0)), *color)).collect();
        let keys: Vec<u64> = other.iter().map(face_key).collect();
        assert_eq!(changed(&other, &keys, &known(&before), view), None);
    }

    #[test]
    fn painting_by_colour_shows_the_same_picture() {
        use banyan_scene::math::Rng;
        let tints = [0.0, 0.2, 0.4, 0.6].map(|hue| gpui_kit::hsla(hue, 1.0, 0.5, 1.0));
        let mut rng = Rng::new(7);
        // Skewed squares in random places, many on top of each other.
        let faces: Vec<_> = (0..900)
            .map(|_| {
                let at = v2(rng.unit() * 270.0, rng.unit() * 170.0);
                let size = 8.0 + rng.unit() * 14.0;
                let corners = [at, at + v2(size, 3.0), at + v2(size + 4.0, size), at + v2(4.0, size - 3.0)];
                (corners, tints[(rng.unit() * 3.99) as usize])
            })
            .collect();
        let order = by_colour(&faces, v2(300.0, 200.0));
        assert!(order.len() < faces.len(), "hidden faces are left out");
        // How far inside a face a point is; below zero it is outside.
        let depth = |corners: &[V2; 4], at: V2| {
            (0..4)
                .map(|ix| {
                    let edge = corners[(ix + 1) % 4] - corners[ix];
                    let to = at - corners[ix];
                    (edge.x * to.y - edge.y * to.x) / edge.length()
                })
                .fold(f32::MAX, f32::min)
        };
        let mut seen = 0;
        for step in 0..60_000 {
            let at = v2((step % 300) as f32 + 0.5, (step / 300) as f32 + 0.5);
            // Points right at an edge may show either side.
            if faces.iter().any(|(corners, _)| depth(corners, at).abs() < 1.3) {
                continue;
            }
            let before = faces.iter().rev().find(|(corners, _)| depth(corners, at) > 0.0);
            let after = order.iter().rev().map(|ix| &faces[*ix]).find(|(corners, _)| depth(corners, at) > 0.0);
            assert_eq!(before.map(|face| face.1), after.map(|face| face.1), "{at:?}");
            seen += 1;
        }
        assert!(seen > 500, "{seen}");
        let runs = order.windows(2).filter(|pair| faces[pair[0]].1 != faces[pair[1]].1).count();
        assert!(runs < 200, "{runs} runs");
    }
}
