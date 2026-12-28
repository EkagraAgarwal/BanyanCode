//! Turns scene geometry into flat-coloured shapes on a canvas.

use std::cell::OnceCell;

use banyan_scene::math::V2;
use banyan_scene::tree::{Facet, Role, Tone};
use gpui_kit::{FillOptions, FillRule, Hsla, PathBuilder, PathStyle, Pixels, Point, Rgba, Window, point, px};

use crate::own::tints::Tints;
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
            Role::Look(hue) => Tints::of(self).get(hue),
        }
    }

    pub fn tone(&self, tone: &Tone) -> Hsla {
        self.shade(self.role(tone.role), tone)
    }

    fn shade(&self, color: Hsla, tone: &Tone) -> Hsla {
        let (color, fog) = (color.to_rgb(), self.bg.to_rgb());
        let part = |own: f32, fog: f32| {
            let lit = (own * tone.light).min(1.0);
            lit + (fog - lit) * tone.haze.clamp(0.0, 1.0)
        };
        Rgba { r: part(color.r, fog.r), g: part(color.g, fog.g), b: part(color.b, fog.b), a: 1.0 }.into()
    }
}

/// `share` of the second colour in the first.
pub fn mix(a: Hsla, b: Hsla, share: f32) -> Hsla {
    let (a, b) = (a.to_rgb(), b.to_rgb());
    let blend = |a: f32, b: f32| a + (b - a) * share;
    Rgba { r: blend(a.r, b.r), g: blend(a.g, b.g), b: blend(a.b, b.b), a: 1.0 }.into()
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
    palette: Palette,
    /// Worked out once, and only for a tree that wears a look.
    tints: OnceCell<Tints>,
    runs: Vec<(u32, Hsla, PathBuilder)>,
}

impl Shapes {
    pub fn new(origin: Point<Pixels>, palette: Palette) -> Self {
        Self { origin, palette, tints: OnceCell::new(), runs: Vec::new() }
    }

    fn at(&self, x: f32, y: f32) -> Point<Pixels> {
        point(self.origin.x + px(x), self.origin.y + px(y))
    }

    /// The path for a colour. Joins the one before it when the colour is the same, so order holds.
    fn run(&mut self, color: Hsla) -> &mut PathBuilder {
        let key = u32::from(color.to_rgb());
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
        let color = match facet.tone.role {
            Role::Look(hue) => {
                self.palette.shade(self.tints.get_or_init(|| Tints::of(&self.palette)).get(hue), &facet.tone)
            }
            _ => self.palette.tone(&facet.tone),
        };
        self.face(facet.corners, color);
    }

    /// Four corners in either direction; all faces are painted turning the same way.
    pub fn face(&mut self, mut corners: [V2; 4], color: Hsla) {
        let turn: f32 = (0..4)
            .map(|ix| {
                let (a, b) = (corners[ix], corners[(ix + 1) % 4]);
                a.x * b.y - b.x * a.y
            })
            .sum();
        if turn < 0.0 {
            corners.reverse();
        }
        let points = corners.map(|corner| self.at(corner.x, corner.y));
        let path = self.run(color);
        path.move_to(points[0]);
        points[1..].iter().for_each(|point| path.line_to(*point));
        path.close();
    }

    pub fn line(&mut self, from: V2, to: V2, width: f32, color: Hsla) {
        let side = (to - from).perp().normalized() * (width * 0.5);
        self.face([from + side, to + side, to - side, from - side], color);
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
