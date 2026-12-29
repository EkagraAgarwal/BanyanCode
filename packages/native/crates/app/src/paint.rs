//! Turns scene geometry into flat-coloured shapes on a canvas.

use std::f32::consts::TAU;
use std::rc::Rc;

use banyan_scene::Camera;
use banyan_scene::math::V2;
use banyan_scene::tree::{Facet, Role, Tone};
use gpui_kit::{
    Bounds, FillOptions, FillRule, Hsla, Path, PathBuilder, PathStyle, Pixels, Point, Rgba, Window, point, px,
};

use crate::theme::SceneColours;

/// Where a role and tone sit in the scene colour table: grass, soil, stone,
/// sand, wood, leaves, water, the three flowers, dry grass, blue, amber,
/// green, red, the worker, foam.
fn scene_ix(role: Role, pick: u8) -> usize {
    match role {
        Role::Grass => 0,
        Role::Soil => 1,
        Role::Stone => 2,
        Role::Sand => 3,
        Role::Wood | Role::Shell => 4,
        Role::Foliage | Role::Edit => 5,
        Role::Water => 6,
        Role::Flower => 7 + (pick.min(2) as usize),
        Role::Dry => 10,
        Role::Signal | Role::Read => 11,
        Role::Attention => 12,
        Role::Sap | Role::Verify => 13,
        Role::Error => 14,
        Role::Worker | Role::Agent => 15,
        Role::Search => 16,
        Role::Web => 9,
    }
}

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

/// Collects shapes and paints every run of one colour as a single path.
pub struct Shapes {
    origin: Point<Pixels>,
    /// Scene colours by role, tone and face. Only the tree has them.
    scene: Option<Box<[[[Rgba; 3]; 3]; 17]>>,
    clip: Bounds<Pixels>,
    runs: Vec<(u32, Hsla, PathBuilder)>,
    /// Paths built once by a cached picture, painted in order before any runs.
    ready: Rc<Vec<(Path, Hsla)>>,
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
    pub fn build_paths(self) -> Vec<(Path, Hsla)> {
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
        let ix = scene_ix(tone.role, tone.pick);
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

/// An order that paints the same picture with faces of one colour together.
///
/// Every shape painted costs the same whatever its size, and neighbouring cubes
/// differ in tone, so painting them back to front means thousands of shapes. A
/// face only has to come after the earlier faces it covers. Faces that merely
/// share an edge may swap: they overlap by less than a pixel. Faces wholly
/// behind others are left out.
pub fn by_colour(faces: &[([V2; 4], Hsla)], view: V2) -> Vec<usize> {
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
fn uncovered(faces: &[([V2; 4], Hsla)], view: V2) -> Vec<bool> {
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
        use banyan_scene::math::v2;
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
    fn painting_by_colour_shows_the_same_picture() {
        use banyan_scene::math::{Rng, v2};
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
