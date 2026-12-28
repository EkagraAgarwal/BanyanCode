//! The sea chart: rings around the ask, folders around the rim and the path between them.

use banyan_client::lab::drift::{Chart, Course, RINGS, Reach};
use gpui_kit::{Bounds, Hsla, PathBuilder, Pixels, Point, Window, point, px};

use crate::paint::mix;
use crate::theme::Palette;

/// Room for the folder names around the rim.
const SIDE: f32 = 78.0;
const ENDS: f32 = 30.0;

/// Where the chart sits inside its bounds.
#[derive(Clone, Copy)]
pub struct Frame {
    pub x: f32,
    pub y: f32,
    pub radius: f32,
}

impl Frame {
    pub fn new(width: f32, height: f32) -> Self {
        let radius = ((width - 2.0 * SIDE) / 2.0).min((height - 2.0 * ENDS) / 2.0).max(40.0);
        Self { x: width / 2.0, y: height / 2.0, radius }
    }

    pub fn place(&self, (x, y): (f32, f32)) -> (f32, f32) {
        (self.x + x * self.radius, self.y + y * self.radius)
    }

    /// The step whose dot is under the pointer.
    pub fn hit(&self, chart: &Chart, x: f32, y: f32) -> Option<usize> {
        let mut best = None;
        let mut near = 11.0_f32;
        for (ix, place) in chart.places.iter().enumerate() {
            let (px, py) = self.place(*place);
            let away = (px - x).hypot(py - y);
            if away <= near {
                (best, near) = (Some(ix), away);
            }
        }
        best
    }
}

struct Pen<'a> {
    origin: Point<Pixels>,
    window: &'a mut Window,
}

impl Pen<'_> {
    fn at(&self, x: f32, y: f32) -> Point<Pixels> {
        point(self.origin.x + px(x), self.origin.y + px(y))
    }

    fn put(&mut self, path: PathBuilder, color: Hsla) {
        // Building fails only on a point that is not a number, and then nothing is worth drawing.
        if let Ok(path) = path.build() {
            self.window.paint_path(path, color);
        }
    }

    fn round(&self, mut path: PathBuilder, x: f32, y: f32, radius: f32) -> PathBuilder {
        let both = point(px(radius), px(radius));
        path.move_to(self.at(x - radius, y));
        path.arc_to(both, px(0.), false, true, self.at(x + radius, y));
        path.arc_to(both, px(0.), false, true, self.at(x - radius, y));
        path.close();
        path
    }

    fn disc(&mut self, x: f32, y: f32, radius: f32, color: Hsla) {
        let path = self.round(PathBuilder::fill(), x, y, radius);
        self.put(path, color);
    }

    fn ring(&mut self, x: f32, y: f32, radius: f32, width: f32, dash: Option<f32>, color: Hsla) {
        let mut pen = PathBuilder::stroke(px(width));
        if let Some(dash) = dash {
            pen = pen.dash_array(&[px(dash), px(dash)]);
        }
        let path = self.round(pen, x, y, radius);
        self.put(path, color);
    }

    fn line(&mut self, from: (f32, f32), to: (f32, f32), width: f32, color: Hsla) {
        if (from.0 - to.0).hypot(from.1 - to.1) < 0.5 {
            return;
        }
        let mut path = PathBuilder::stroke(px(width));
        path.move_to(self.at(from.0, from.1));
        path.line_to(self.at(to.0, to.1));
        self.put(path, color);
    }
}

pub struct Look {
    pub frame: Frame,
    pub palette: Palette,
    /// Steps drawn so far, with the part of the way to the next one.
    pub shown: f32,
    pub marked: Option<usize>,
    /// Steps of the detour under the pointer.
    pub span: Option<(usize, usize)>,
}

pub fn paint(course: &Course, chart: &Chart, look: &Look, bounds: Bounds<Pixels>, window: &mut Window) {
    let (p, frame) = (look.palette, look.frame);
    let (x, y, radius) = (frame.x, frame.y, frame.radius);
    let mut pen = Pen { origin: bounds.origin, window };
    let limited = !course.ask.limits.is_empty();
    let zones = [
        (RINGS[3], if limited { mix(p.bg, p.coral, 0.1) } else { p.bg }),
        (RINGS[2], p.raised),
        (RINGS[1], p.lifted),
        (RINGS[0], mix(p.lifted, p.lime, 0.16)),
    ];
    for (share, color) in zones {
        pen.disc(x, y, radius * share, color);
    }
    let count = chart.sectors.len();
    if count > 1 {
        for ix in 0..count {
            let angle = ix as f32 * std::f32::consts::TAU / count as f32;
            let end = |share: f32| (x + angle.sin() * radius * share, y - angle.cos() * radius * share);
            pen.line(end(RINGS[0]), end(1.0), 1.0, p.line);
        }
    }
    for share in &RINGS[..3] {
        pen.ring(x, y, radius * share, 1.0, None, p.line_strong);
    }
    pen.ring(x, y, radius, 1.5, None, p.faint);
    for tick in 0..72 {
        let angle = tick as f32 * std::f32::consts::TAU / 72.0;
        let long = if tick % 6 == 0 { 9.0 } else { 4.0 };
        let end = |away: f32| (x + angle.sin() * away, y - angle.cos() * away);
        pen.line(end(radius), end(radius - long), 1.0, p.faint);
    }
    pen.ring(x, y, 5.0, 1.5, None, p.lime);
    pen.disc(x, y, 1.8, p.lime);
    path(course, chart, look, &mut pen);
}

fn path(course: &Course, chart: &Chart, look: &Look, pen: &mut Pen) {
    let (p, frame) = (look.palette, look.frame);
    let last = (look.shown.floor() as usize).min(chart.places.len().saturating_sub(1));
    if chart.places.is_empty() {
        return;
    }
    let lit = |ix: usize| look.span.is_none_or(|(from, to)| (from..=to).contains(&ix));
    let mut from = (frame.x, frame.y);
    for ix in 0..=last {
        let to = frame.place(chart.places[ix]);
        let reach = course.steps[ix].reach;
        let color = match reach {
            Reach::OffLimits => p.coral,
            Reach::Far => p.amber,
            _ => p.muted,
        };
        // Older stretches sink towards the paper, so the recent way stands out.
        let age = (last - ix) as f32 / (last + 1) as f32;
        let fade = if lit(ix) { 0.2 + age * 0.45 } else { 0.82 };
        pen.line(from, to, if reach.is_off() { 1.6 } else { 1.2 }, mix(color, p.lifted, fade));
        from = to;
    }
    let head = chart.places.get(last + 1).filter(|_| look.shown > last as f32).map(|next| {
        let (part, to) = (look.shown.fract(), frame.place(*next));
        let now = (from.0 + (to.0 - from.0) * part, from.1 + (to.1 - from.1) * part);
        pen.line(from, now, 1.4, p.text);
        (now, (to.0 - from.0, to.1 - from.1))
    });
    let mut newest: Vec<usize> = Vec::new();
    for ix in (0..=last).rev() {
        let known = newest.iter().any(|&other| chart.places[other] == chart.places[ix]);
        if !known && !course.steps[ix].is_neutral() {
            newest.push(ix);
        }
    }
    for ix in newest.into_iter().rev() {
        let step = &course.steps[ix];
        let (x, y) = frame.place(chart.places[ix]);
        let color = if lit(ix) { p.tool(step.kind) } else { mix(p.tool(step.kind), p.lifted, 0.7) };
        let size = if step.is_change() { 5.0 } else { 3.4 };
        pen.disc(x, y, size + 1.5, p.bg);
        pen.disc(x, y, size, color);
        if step.reach == Reach::OffLimits {
            pen.ring(x, y, size + 4.0, 1.6, None, p.coral);
        }
    }
    if let Some(ix) = look.marked.filter(|ix| *ix <= last) {
        let (x, y) = frame.place(chart.places[ix]);
        pen.ring(x, y, 9.0, 1.6, None, p.text);
    }
    let (now, way) = head.unwrap_or_else(|| {
        let before = last.checked_sub(1).map_or((frame.x, frame.y), |ix| frame.place(chart.places[ix]));
        (from, (from.0 - before.0, from.1 - before.1))
    });
    boat(now, way, p, pen);
}

/// A small arrowhead at the agent's latest place, beside its dot and turned the way it came.
fn boat(at: (f32, f32), way: (f32, f32), p: Palette, pen: &mut Pen) {
    let long = way.0.hypot(way.1);
    let (dx, dy) = if long < 0.5 { (0.0, -1.0) } else { (way.0 / long, way.1 / long) };
    let corner = |ahead: f32, aside: f32| (at.0 + dx * ahead - dy * aside, at.1 + dy * ahead + dx * aside);
    for (grow, color) in [(2.0, p.bg), (0.0, p.text)] {
        let corners = [
            corner(18.0 + grow, 0.0),
            corner(7.0 - grow, 5.0 + grow),
            corner(9.5, 0.0),
            corner(7.0 - grow, -5.0 - grow),
        ];
        let mut path = PathBuilder::fill();
        path.move_to(pen.at(corners[0].0, corners[0].1));
        corners[1..].iter().for_each(|corner| path.line_to(pen.at(corner.0, corner.1)));
        path.close();
        pen.put(path, color);
    }
}
