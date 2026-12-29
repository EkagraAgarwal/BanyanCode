//! Files as blocks on the plate of their folder, seen from above.
//!
//! The layout is flat. Its x and y become the ground here, and height is free to mean something.

use banyan_scene::Camera;
use banyan_scene::math::{V2, V3, v2, v3};
use gpui_kit::Hsla;

use crate::paint::{Shapes, lit};

#[derive(Clone, Copy)]
pub enum Shape {
    Face([V2; 4], Hsla),
    Line(V2, V2, f32, Hsla),
}

/// Collects shapes in painting order for one camera.
pub struct City {
    origin: V2,
    /// One world unit along each axis, in pixels.
    axes: [V2; 3],
    /// Which sides of a block look at the camera, along x and z.
    near: V2,
    /// Light on those sides.
    light: V2,
    pub shapes: Vec<Shape>,
}

const TOP: f32 = 1.14;

impl City {
    pub fn new(camera: &Camera) -> Self {
        let zero = v3(0.0, 0.0, 0.0);
        let origin = camera.project(zero);
        let axis = |point: V3| camera.project(point) - origin;
        let (sin, cos) = camera.yaw.value.sin_cos();
        let away = |point: V3| camera.depth(point) - camera.depth(zero);
        let near = v2(-away(v3(1.0, 0.0, 0.0)).signum(), -away(v3(0.0, 0.0, 1.0)).signum());
        // Light comes from the left of the screen, so turning the map shades it smoothly.
        let shade = |right: f32| 0.82 - 0.14 * right;
        Self {
            origin,
            axes: [axis(v3(1.0, 0.0, 0.0)), axis(v3(0.0, 1.0, 0.0)), axis(v3(0.0, 0.0, 1.0))],
            near,
            light: v2(shade(near.x * cos), shade(near.y * sin)),
            shapes: Vec::new(),
        }
    }

    /// Where a point `height` above the ground lands on screen.
    pub fn at(&self, ground: V2, height: f32) -> V2 {
        self.origin + self.axes[0] * ground.x + self.axes[1] * height + self.axes[2] * ground.y
    }

    /// The two sides of an upright box that face the camera, along x and along z.
    fn walls(&self, middle: V2, half: V2, (low, high): (f32, f32)) -> [[V2; 4]; 2] {
        let x = middle.x + self.near.x * half.x;
        let y = middle.y + self.near.y * half.y;
        let (left, right) = (middle - half, middle + half);
        let wall = |a: V2, b: V2| [self.at(a, high), self.at(b, high), self.at(b, low), self.at(a, low)];
        [wall(v2(x, left.y), v2(x, right.y)), wall(v2(left.x, y), v2(right.x, y))]
    }

    fn lid(&self, middle: V2, half: V2, height: f32) -> [V2; 4] {
        let corners = [v2(-1.0, -1.0), v2(1.0, -1.0), v2(1.0, 1.0), v2(-1.0, 1.0)];
        corners.map(|corner| self.at(middle + v2(corner.x * half.x, corner.y * half.y), height))
    }

    fn sides(&mut self, middle: V2, half: V2, span: (f32, f32), color: Hsla) {
        let [along_x, along_z] = self.walls(middle, half, span);
        self.shapes.push(Shape::Face(along_x, lit(color, self.light.x)));
        self.shapes.push(Shape::Face(along_z, lit(color, self.light.y)));
    }

    fn top(&mut self, middle: V2, half: V2, height: f32, color: Hsla) {
        let corners = self.lid(middle, half, height);
        self.shapes.push(Shape::Face(corners, color));
    }

    /// The faces of a tower standing on `bottom`, `height` tall.
    pub fn faces_at(&self, middle: V2, half: f32, bottom: f32, height: f32) -> [[V2; 4]; 3] {
        let half = v2(half, half);
        let [along_x, along_z] = self.walls(middle, half, (bottom, bottom + height));
        [along_x, along_z, self.lid(middle, half, bottom + height)]
    }

    /// One block for the whole stack: floors share a colour, so floor seams
    /// would only cost faces. The last colour is the roof, for a changed file.
    pub fn tower(&mut self, middle: V2, half: f32, bottom: f32, floors: &[Hsla]) {
        if let (Some(side), Some(top)) = (floors.first(), floors.last()) {
            self.tower_h(middle, half, bottom, bottom + floors.len() as f32 * half * 2.0, *side, *top);
        }
    }

    /// A block of a given height, for busy files drawn taller at rest.
    pub fn tower_h(&mut self, middle: V2, half: f32, bottom: f32, top_at: f32, side: Hsla, top: Hsla) {
        let half = v2(half, half);
        self.sides(middle, half, (bottom, top_at), side);
        self.top(middle, half, top_at, lit(top, TOP));
    }

    /// A flat tile: the roof of a block too short to show its sides.
    pub fn tile(&mut self, middle: V2, half: f32, height: f32, color: Hsla) {
        self.top(middle, v2(half, half), height, lit(color, TOP));
    }

    /// A rectangular plate under a district, its top a little above the ground.
    pub fn rect_plate(&mut self, low: V2, high: V2, thick: f32, color: Hsla) {
        let (middle, half) = ((low + high) * 0.5, (high - low) * 0.5);
        self.sides(middle, half, (-thick, 0.0), color);
        self.top(middle, half, 0.0, color);
    }

    /// A flat rectangle lying on a plate, for a folder inside a district.
    pub fn flat_rect(&mut self, low: V2, high: V2, height: f32, color: Hsla) {
        let (middle, half) = ((low + high) * 0.5, (high - low) * 0.5);
        self.top(middle, half, height, color);
    }

    /// A square plate, its top level with the ground.
    pub fn plate(&mut self, middle: V2, radius: f32, thick: f32, color: Hsla) {
        self.rect_plate(
            v2(middle.x - radius, middle.y - radius),
            v2(middle.x + radius, middle.y + radius),
            thick,
            color,
        );
    }

    /// The outline of a square lying on the ground.
    pub fn outline(&mut self, middle: V2, half: f32, width: f32, color: Hsla) {
        self.outline_at(middle, half, width, color, 0.0);
    }

    /// The outline of a square at a height, for blocks standing on a plate.
    pub fn outline_at(&mut self, middle: V2, half: f32, width: f32, color: Hsla, height: f32) {
        let corners = [v2(-half, -half), v2(half, -half), v2(half, half), v2(-half, half)];
        let corners = corners.map(|corner| self.at(middle + corner, height));
        (0..4).for_each(|ix| self.shapes.push(Shape::Line(corners[ix], corners[(ix + 1) % 4], width, color)));
    }

    /// A line through the air between two points above the ground.
    pub fn arc(&mut self, from: (V2, f32), to: (V2, f32), width: f32, color: Hsla) {
        const STEPS: usize = 14;
        let lift = from.0.distance(to.0) * 0.22;
        let at = |step: usize| {
            let t = step as f32 / STEPS as f32;
            let height = from.1 + (to.1 - from.1) * t + lift * 4.0 * t * (1.0 - t);
            self.at(from.0.lerp(to.0, t), height)
        };
        let lines: Vec<_> = (0..STEPS).map(|step| Shape::Line(at(step), at(step + 1), width, color)).collect();
        self.shapes.extend(lines);
    }
}

/// Whether a point is on a face, whichever way its corners run.
pub fn inside(face: &[V2; 4], at: V2) -> bool {
    let turns = [0, 1, 2, 3].map(|ix| {
        let (a, b) = (face[ix], face[(ix + 1) % 4]);
        (b.x - a.x) * (at.y - a.y) - (b.y - a.y) * (at.x - a.x)
    });
    turns.iter().all(|turn| *turn >= 0.0) || turns.iter().all(|turn| *turn <= 0.0)
}

pub fn paint(shapes: &[Shape], into: &mut Shapes) {
    for shape in shapes {
        match shape {
            Shape::Face(corners, color) => into.face(*corners, *color),
            Shape::Line(from, to, width, color) => into.line(*from, *to, *width, *color),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_sides_that_face_the_camera_are_drawn() {
        for step in 0..12 {
            let mut camera = Camera::new(v3(0.0, 0.0, 0.0), 30.0);
            camera.yaw.snap(step as f32 * 0.55 + 0.1);
            camera.pitch.snap(0.7);
            let mut city = City::new(&camera);
            city.tower(v2(0.0, 0.0), 1.0, 0.0, &[gpui_kit::white()]);
            // A side facing the camera is nearer than the middle of the block.
            // Screen height cannot say this: one near side can sit above the
            // middle on screen while still facing the camera. Depth can.
            let centre = camera.depth(v3(0.0, 0.0, 0.0));
            for shape in &city.shapes[..2] {
                let Shape::Face(corners, _) = shape else { panic!("a tower is made of faces") };
                let lower = (corners[2] + corners[3]) * 0.5;
                let ground = camera.ground(lower);
                assert!(camera.depth(ground) < centre, "turned {step}: {ground:?}");
            }
        }
    }
}
