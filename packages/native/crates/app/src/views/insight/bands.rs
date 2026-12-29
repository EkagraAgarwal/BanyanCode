//! A flat stacked chart, over time or over steps, for the lenses that count tokens and money.

use std::cell::Cell;
use std::rc::Rc;

use banyan_client::insight::window::Kind;
use gpui_kit::prelude::*;
use gpui_kit::{Bounds, Div, Hsla, PathBuilder, Pixels, Point, Window, canvas, div, fill, point, px, size};

use crate::theme::Palette;

#[derive(Clone, Default)]
pub struct Chart {
    /// From the bottom up: a colour and one height per point, as shares of the chart's height.
    pub bands: Vec<(Hsla, Vec<f32>)>,
    /// Draw a column per point instead of a joined area.
    pub columns: bool,
    /// A level across the whole chart.
    pub level: Option<(f32, Hsla)>,
    /// Points that get a line from top to bottom.
    pub marks: Vec<(f32, Hsla)>,
    /// Where the pointer is, 0 to 1.
    pub pointer: Option<f32>,
}

/// Remembers where the chart was drawn, to tell what the pointer is over.
#[derive(Clone, Default)]
pub struct Place(Rc<Cell<Bounds<Pixels>>>);

impl Place {
    /// How far along the chart a window position is, 0 to 1.
    pub fn along(&self, at: Point<Pixels>) -> f32 {
        let bounds = self.0.get();
        let width = f32::from(bounds.size.width).max(1.0);
        (f32::from(at.x - bounds.origin.x) / width).clamp(0.0, 1.0)
    }
}

impl Chart {
    pub fn draw(self, place: &Place, p: Palette) -> Div {
        let place = place.clone();
        let picture = canvas(
            move |bounds, _, _| place.0.set(bounds),
            move |bounds, _, window, _| {
                self.grid(bounds, window, p);
                if self.columns {
                    self.stacks(bounds, window)
                } else {
                    self.areas(bounds, window, p)
                }
                self.lines(bounds, window, p);
            },
        );
        div().relative().size_full().child(picture.absolute().size_full())
    }

    fn grid(&self, bounds: Bounds<Pixels>, window: &mut Window, p: Palette) {
        for part in [0.0, 0.5, 1.0] {
            window.paint_quad(fill(across(bounds, part), p.line));
        }
    }

    fn points(&self) -> usize {
        self.bands.iter().map(|(_, heights)| heights.len()).max().unwrap_or_default()
    }

    fn stacks(&self, bounds: Bounds<Pixels>, window: &mut Window) {
        let slot = f32::from(bounds.size.width) / self.points().max(1) as f32;
        let gap = if slot >= 5.0 { 1.0 } else { 0.0 };
        for point_ix in 0..self.points() {
            let left = bounds.origin.x + px(slot * point_ix as f32);
            let mut top = bounds.bottom();
            for (color, heights) in &self.bands {
                let height = bounds.size.height * heights.get(point_ix).copied().unwrap_or_default();
                if height > px(0.) {
                    top -= height;
                    let column = Bounds::new(point(left, top), size(px((slot - gap).max(0.5)), height));
                    window.paint_quad(fill(column, *color));
                }
            }
        }
    }

    fn areas(&self, bounds: Bounds<Pixels>, window: &mut Window, p: Palette) {
        let count = self.points();
        if count < 2 {
            return;
        }
        let at = |ix: usize, height: f32| {
            let x = bounds.size.width * (ix as f32 / (count - 1) as f32);
            point(bounds.origin.x + x, bounds.bottom() - bounds.size.height * height)
        };
        let mut floor = vec![0.0_f32; count];
        let mut edges = Vec::new();
        for (color, heights) in &self.bands {
            let top: Vec<f32> = floor.iter().zip(heights).map(|(floor, height)| floor + height).collect();
            let mut area = PathBuilder::fill();
            let mut edge = PathBuilder::stroke(px(1.));
            area.move_to(at(0, floor[0]));
            edge.move_to(at(0, top[0]));
            for (ix, height) in top.iter().enumerate() {
                area.line_to(at(ix, *height));
                edge.line_to(at(ix, *height));
            }
            for (ix, height) in floor.iter().enumerate().rev() {
                area.line_to(at(ix, *height));
            }
            area.close();
            if let Ok(area) = area.build() {
                window.paint_path(area, *color);
            }
            edges.push(edge);
            floor = top;
        }
        // Thin lines keep neighbours of a similar tone apart.
        edges.into_iter().filter_map(|edge| edge.build().ok()).for_each(|edge| window.paint_path(edge, p.bg));
    }

    fn lines(&self, bounds: Bounds<Pixels>, window: &mut Window, p: Palette) {
        let upright = |along: f32| {
            let x = (bounds.size.width - px(1.)) * along.clamp(0.0, 1.0);
            Bounds::new(point(bounds.origin.x + x, bounds.origin.y), size(px(1.), bounds.size.height))
        };
        for (along, color) in &self.marks {
            window.paint_quad(fill(upright(*along), *color));
        }
        if let Some((height, color)) = self.level {
            window.paint_quad(fill(across(bounds, height), color));
        }
        if let Some(along) = self.pointer {
            window.paint_quad(fill(upright(along), p.text));
        }
    }
}

fn across(bounds: Bounds<Pixels>, height: f32) -> Bounds<Pixels> {
    let y = bounds.bottom() - (bounds.size.height - px(1.)) * height.clamp(0.0, 1.0) - px(1.);
    Bounds::new(point(bounds.origin.x, y), size(bounds.size.width, px(1.)))
}

/// Tools keep the colours they have everywhere else. What the agent says itself is the active tone.
/// Every kind takes a flat role colour that reads on both dark and light grounds, never a line or a fade.
pub fn tint(kind: Kind, p: Palette) -> Hsla {
    match kind {
        Kind::Prompt => p.violet,
        Kind::Read => p.sky,
        Kind::Search => p.sky_light,
        Kind::Run => p.bark,
        Kind::Edit => p.leaf,
        Kind::Web => p.amber,
        Kind::Agent => p.moss,
        Kind::Other => p.faint,
        Kind::Words => p.lime,
        Kind::Thinking => p.muted,
    }
}

/// A colour for the nth agent. None is for the rest of them together.
pub fn agent_tint(nth: Option<usize>, p: Palette) -> Hsla {
    let tones = [p.sky, p.leaf, p.violet, p.bark, p.lime, p.moss, p.sky_light];
    nth.map_or(p.line_strong, |nth| tones[nth % tones.len()])
}

/// The next round number at or above `value`, for the top of a chart.
pub fn round_up(value: f64) -> f64 {
    if value <= 0.0 {
        return 1.0;
    }
    let unit = 10f64.powf(value.log10().floor());
    let steps = [1.0, 1.5, 2.0, 3.0, 4.0, 5.0, 6.0, 8.0, 10.0];
    steps.into_iter().map(|step| step * unit).find(|step| *step >= value * 0.999).unwrap_or(value)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_top_of_a_chart_is_a_round_number() {
        assert_eq!(round_up(0.0), 1.0);
        assert_eq!(round_up(118_000.0), 150_000.0);
        assert!((round_up(0.62) - 0.8).abs() < 1e-9);
        assert_eq!(round_up(200_000.0), 200_000.0);
    }

    #[test]
    fn every_kind_has_its_own_colour_on_dark_and_light() {
        for dark in [true, false] {
            let p = crate::theme::SCHEMES[0].palette(dark);
            let colours: Vec<Hsla> = Kind::ALL.into_iter().map(|kind| tint(kind, p)).collect();
            for (ix, colour) in colours.iter().enumerate() {
                assert_ne!(*colour, p.bg, "kind {ix} dark={dark}");
                assert_ne!(*colour, p.raised, "kind {ix} dark={dark}");
                assert_ne!(*colour, p.line, "kind {ix} dark={dark}");
                assert_ne!(*colour, p.line_strong, "kind {ix} dark={dark}");
                assert!(!colours[..ix].contains(colour), "kind {ix} repeats a colour, dark={dark}");
            }
        }
    }
}
