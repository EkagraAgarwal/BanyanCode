//! Turns scene geometry into flat-coloured shapes on a canvas.

use banyan_scene::math::V2;
use banyan_scene::tree::{Facet, Role, Sprite, Stroke, Tone};
use gpui_kit::{FillOptions, FillRule, Hsla, PathBuilder, PathStyle, Pixels, Point, Rgba, Window, point, px};

use crate::theme::Palette;

impl Palette {
    pub fn role(&self, role: Role) -> Hsla {
        match role {
            Role::Wood => self.wood,
            Role::WoodLight => self.wood_light,
            Role::Ground => self.ground,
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

    pub fn tone(&self, tone: &Tone) -> Hsla {
        let (color, fog) = (self.role(tone.role).to_rgb(), self.bg.to_rgb());
        let part = |own: f32, fog: f32| {
            let lit = (own * tone.light).min(1.0);
            lit + (fog - lit) * tone.haze.clamp(0.0, 1.0)
        };
        Rgba { r: part(color.r, fog.r), g: part(color.g, fog.g), b: part(color.b, fog.b), a: tone.alpha }.into()
    }
}

/// Collects shapes and paints every run of one colour as a single path.
pub struct Shapes {
    origin: Point<Pixels>,
    palette: Palette,
    runs: Vec<(u32, Hsla, PathBuilder)>,
}

impl Shapes {
    pub fn new(origin: Point<Pixels>, palette: Palette) -> Self {
        Self { origin, palette, runs: Vec::new() }
    }

    fn at(&self, x: f32, y: f32) -> Point<Pixels> {
        point(self.origin.x + px(x), self.origin.y + px(y))
    }

    /// The path for a colour. `anywhere` may join an earlier run, for shapes whose order does not matter.
    fn run(&mut self, color: Hsla, anywhere: bool) -> usize {
        let key = u32::from(color.to_rgb());
        let found = if anywhere {
            self.runs.iter().position(|run| run.0 == key)
        } else {
            self.runs.last().is_some_and(|run| run.0 == key).then(|| self.runs.len() - 1)
        };
        found.unwrap_or_else(|| {
            // Shapes of one colour overlap, and all turn the same way, so nothing cancels out.
            let style = PathStyle::Fill(FillOptions { fill_rule: FillRule::NonZero });
            self.runs.push((key, color, PathBuilder::fill().with_style(style)));
            self.runs.len() - 1
        })
    }

    pub fn ribbon(&mut self, stroke: &Stroke) {
        let points = &stroke.points;
        if points.len() < 2 {
            return;
        }
        let side = |ix: usize, sign: f32| {
            let (at, half) = points[ix];
            let (before, after) = (points[ix.saturating_sub(1)].0, points[(ix + 1).min(points.len() - 1)].0);
            let along = V2 { x: after.x - before.x, y: after.y - before.y };
            let length = (along.x * along.x + along.y * along.y).sqrt().max(1e-4);
            let half = half.max(0.35) * sign / length;
            self.at(at.x - along.y * half, at.y + along.x * half)
        };
        let left: Vec<_> = (0..points.len()).map(|ix| side(ix, 1.0)).collect();
        let right: Vec<_> = (0..points.len()).rev().map(|ix| side(ix, -1.0)).collect();
        let color = self.palette.tone(&stroke.tone);
        let run = self.run(color, false);
        let path = &mut self.runs[run].2;
        path.move_to(left[0]);
        smooth(path, &left);
        path.line_to(right[0]);
        smooth(path, &right);
        path.close();
    }

    pub fn leaf(&mut self, sprite: &Sprite) {
        let (V2 { x, y }, h) = (sprite.at, sprite.half);
        let m = if sprite.mirrored { -h } else { h };
        let (stem, tip) = (self.at(x - m, y + h), self.at(x + m, y - h));
        let (outer, inner) = (self.at(x - m * 1.05, y - h * 0.9), self.at(x + m * 0.95, y + h * 0.8));
        let color = self.palette.tone(&sprite.tone);
        let run = self.run(color, true);
        let path = &mut self.runs[run].2;
        path.move_to(stem);
        // A mirrored leaf runs the other way round, or it would cut holes where it overlaps.
        let (out, back) = if sprite.mirrored { (inner, outer) } else { (outer, inner) };
        path.curve_to(tip, out);
        path.curve_to(stem, back);
        path.close();
        if sprite.leaf.is_none() || h <= 4.0 {
            return;
        }
        let shade = self.palette.tone(&Tone { light: sprite.tone.light * 0.82, ..sprite.tone });
        let vein = self.at(x + m * 0.05, y + h * 0.05);
        let run = self.run(shade, true);
        let path = &mut self.runs[run].2;
        let (out, back) = if sprite.mirrored { (inner, vein) } else { (vein, inner) };
        path.move_to(stem);
        path.curve_to(tip, out);
        path.curve_to(stem, back);
        path.close();
    }

    /// A cube face. Faces arrive back to front, so their order must hold.
    pub fn facet(&mut self, facet: &Facet) {
        let mut corners = facet.corners;
        let turn: f32 = (0..4)
            .map(|ix| {
                let (a, b) = (corners[ix], corners[(ix + 1) % 4]);
                a.x * b.y - b.x * a.y
            })
            .sum();
        if turn < 0.0 {
            corners.reverse();
        }
        let color = self.palette.tone(&facet.tone);
        let run = self.run(color, false);
        let points = corners.map(|corner| self.at(corner.x, corner.y));
        let path = &mut self.runs[run].2;
        path.move_to(points[0]);
        points[1..].iter().for_each(|point| path.line_to(*point));
        path.close();
    }

    pub fn paint(self, window: &mut Window) {
        for (_, color, path) in self.runs {
            // Building fails only on a point that is not a number, and then nothing is worth drawing.
            if let Ok(path) = path.build() {
                window.paint_path(path, color);
            }
        }
    }
}

/// Curves through the midpoints, so a sampled line has no corners.
fn smooth(path: &mut PathBuilder, points: &[Point<Pixels>]) {
    let last = points.len() - 1;
    for ix in 1..last {
        let (here, next) = (points[ix], points[ix + 1]);
        path.curve_to(point((here.x + next.x) / 2.0, (here.y + next.y) / 2.0), here);
    }
    path.line_to(points[last]);
}
