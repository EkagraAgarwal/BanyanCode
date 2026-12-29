//! Turns scene geometry into flat-coloured shapes on a canvas.

use std::f32::consts::TAU;
use std::rc::Rc;

use banyan_scene::Camera;
use banyan_scene::math::V2;
use banyan_scene::tree::{Facet, Role, Tone};
use gpui_kit::{
    Bounds, FillOptions, FillRule, Hsla, Path, PathBuilder, PathStyle, Pixels, Point, Rgba, Window, point, px,
};

use crate::theme::Palette;

impl Palette {
    pub fn role(&self, role: Role) -> Hsla {
        match role {
            Role::Wood => self.wood,
            Role::Foliage => self.foliage,
            Role::Read => self.sky,
            Role::Search => self.sky_light,
            Role::Edit => self.leaf,
            Role::Shell => self.bark,
            Role::Verify | Role::Sap => self.lime,
            Role::Web => self.violet,
            Role::Agent => self.moss,
            Role::Attention => self.amber,
            Role::Error => self.coral,
            Role::Grass => self.grass,
            Role::Soil => self.soil,
        }
    }
}

/// Where a role sits in a [`Shapes`] colour cache.
fn role_ix(role: Role) -> usize {
    match role {
        Role::Wood => 0,
        Role::Foliage => 1,
        Role::Read => 2,
        Role::Search => 3,
        Role::Edit => 4,
        Role::Shell => 5,
        Role::Verify => 6,
        Role::Sap => 7,
        Role::Web => 8,
        Role::Agent => 9,
        Role::Attention => 10,
        Role::Error => 11,
        Role::Grass => 12,
        Role::Soil => 13,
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
    /// Tones are mixed from these per facet, so the palette's colours are
    /// converted once per frame instead of once per facet.
    tones: [Rgba; 14],
    fog: Rgba,
    clip: Bounds<Pixels>,
    runs: Vec<(u32, Hsla, PathBuilder)>,
    /// Paths built once by a cached picture, painted in order before any runs.
    ready: Rc<Vec<(Path, Hsla)>>,
}

impl Shapes {
    pub fn new(bounds: Bounds<Pixels>, palette: Palette) -> Self {
        const ROLES: [Role; 14] = [
            Role::Wood,
            Role::Foliage,
            Role::Read,
            Role::Search,
            Role::Edit,
            Role::Shell,
            Role::Verify,
            Role::Sap,
            Role::Web,
            Role::Agent,
            Role::Attention,
            Role::Error,
            Role::Grass,
            Role::Soil,
        ];
        let mut tones = [Rgba { r: 0.0, g: 0.0, b: 0.0, a: 1.0 }; 14];
        for role in ROLES {
            tones[role_ix(role)] = palette.role(role).to_rgb();
        }
        Self {
            origin: bounds.origin,
            tones,
            fog: palette.bg.to_rgb(),
            clip: bounds,
            runs: Vec::new(),
            ready: Rc::default(),
        }
    }

    /// A painter for a picture whose paths were built earlier. Painting reuses
    /// them as they are, so an unchanged picture costs no rebuilding.
    pub fn from_paths(bounds: Bounds<Pixels>, palette: Palette, ready: Rc<Vec<(Path, Hsla)>>) -> Self {
        let mut shapes = Self::new(bounds, palette);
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

    fn tone(&self, tone: &Tone) -> Hsla {
        let (color, fog) = (self.tones[role_ix(tone.role)], self.fog);
        let part = |own: f32, fog: f32| {
            let lit = (own * tone.light).min(1.0);
            lit + (fog - lit) * tone.haze.clamp(0.0, 1.0)
        };
        Rgba { r: part(color.r, fog.r), g: part(color.g, fog.g), b: part(color.b, fog.b), a: 1.0 }.into()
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
        self.face(facet.corners, self.tone(&facet.tone));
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
}
