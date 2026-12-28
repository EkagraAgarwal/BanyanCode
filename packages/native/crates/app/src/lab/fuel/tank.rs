//! The hourglass of a hundred blocks and the chart of its forecast.

use banyan_client::Millis;
use banyan_client::lab::fuel::{Forecast, Verdict};
use banyan_scene::math::{V2, v2};
use gpui_kit::Hsla;

use crate::paint::{Shapes, lit, mix};
use crate::theme::Palette;

/// Blocks per row from the neck outwards. They add up to a hundred, one for each percent.
const ROWS: [usize; 10] = [2, 4, 6, 8, 10, 12, 14, 14, 14, 16];
const FALL: f32 = 0.45;

/// A hundred blocks: the upper ones are left, the lower ones are used.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Glass {
    pub used: usize,
    /// How many of the ones left will be gone by the reset.
    pub doomed: usize,
    pub alarming: bool,
    /// The blocks up to here lie still already.
    pub settled: usize,
    /// Seconds since the others started to fall, or None when nothing moves.
    pub falling: Option<f32>,
}

impl Glass {
    fn beat(&self) -> f32 {
        let falling = self.used.saturating_sub(self.settled).max(1);
        (1.3 / falling as f32).min(0.12)
    }

    pub fn moving(&self) -> bool {
        let falling = self.used.saturating_sub(self.settled);
        self.falling.is_some_and(|t| falling > 0 && t < self.beat() * (falling - 1) as f32 + FALL)
    }

    /// How far block `ix` has fallen, 0 to 1, or None while it waits above.
    fn fallen(&self, ix: usize) -> Option<f32> {
        let Some(t) = self.falling.filter(|_| ix >= self.settled) else { return Some(1.0) };
        let t = t - self.beat() * (ix - self.settled) as f32;
        (t >= 0.0).then(|| (t / FALL).min(1.0).powi(2))
    }
}

/// Row and left edge, in blocks from the middle, of the block with this number. Rows fill from the
/// middle outwards.
fn slot(rows: impl Iterator<Item = usize>, ix: usize) -> (f32, f32) {
    let mut before = 0;
    for (row, width) in rows.enumerate() {
        if ix < before + width {
            let nth = ix - before;
            let far = (nth / 2) as f32;
            return (row as f32, if nth.is_multiple_of(2) { -far - 1.0 } else { far });
        }
        before += width;
    }
    (ROWS.len() as f32, 0.0)
}

fn cube(shapes: &mut Shapes, at: V2, cell: f32, color: Hsla) {
    let (side, deep) = (cell * 0.88, cell * 0.24);
    let (x, y) = (at.x, at.y + cell - side);
    let back = v2(deep, -deep);
    let corner = |dx: f32, dy: f32| v2(x + dx, y + dy);
    let (a, b, c, d) = (corner(0.0, 0.0), corner(side, 0.0), corner(side, side), corner(0.0, side));
    shapes.face([a, a + back, b + back, b], lit(color, 1.22));
    shapes.face([b, b + back, c + back, c], lit(color, 0.7));
    shapes.face([a, b, c, d], color);
}

pub fn hourglass(shapes: &mut Shapes, size: V2, glass: &Glass, p: Palette) {
    let cell = (size.x / 18.0).min(size.y / 23.4);
    let middle = size.x * 0.5;
    let top = (size.y - cell * 23.0) * 0.5;
    let neck = top + cell * 11.0;
    let lower = neck + cell;
    let base = lower + cell * 10.0;
    let outline = |up: f32, from: f32| {
        let at = |half: f32, rows: f32| (half * cell, from + up * rows * cell);
        [at(1.4, 0.0), at(8.6, 7.0), at(8.6, 10.0)]
    };
    let inside = mix(p.raised, p.bg, 0.6);
    for (up, from) in [(-1.0, neck), (1.0, lower)] {
        let [a, b, c] = outline(up, from);
        for (one, two) in [(a, b), (b, c)] {
            let corner = |side: f32, point: (f32, f32)| v2(middle + side * point.0, point.1);
            shapes.face([corner(-1.0, one), corner(1.0, one), corner(1.0, two), corner(-1.0, two)], inside);
        }
    }
    shapes.face(
        [
            v2(middle - 1.4 * cell, neck),
            v2(middle + 1.4 * cell, neck),
            v2(middle + 1.4 * cell, lower),
            v2(middle - 1.4 * cell, lower),
        ],
        inside,
    );

    let (gone, kept) = (if glass.alarming { p.coral } else { p.lime }, p.moss);
    let used = mix(p.wood, p.bg, 0.12);
    let waiting = (glass.settled.min(glass.used)..glass.used).filter(|ix| glass.fallen(*ix).is_none()).count();
    let left = 100 - glass.used + waiting;
    for ix in 0..left {
        let (row, column) = slot(ROWS.into_iter(), ix);
        let color = if ix < glass.doomed + waiting { gone } else { kept };
        cube(shapes, v2(middle + column * cell, neck - (row + 1.0) * cell), cell, color);
    }
    let mut flying = Vec::new();
    for ix in 0..glass.used {
        let Some(fallen) = glass.fallen(ix) else { continue };
        let (row, column) = slot(ROWS.into_iter().rev(), ix);
        let end = v2(middle + column * cell, base - (row + 1.0) * cell);
        if fallen >= 1.0 {
            cube(shapes, end, cell, used);
        } else {
            let start = v2(middle - cell * 0.5, neck);
            flying.push(start + (end - start) * fallen);
        }
    }
    flying.into_iter().for_each(|at| cube(shapes, at, cell, gone));

    for (up, from) in [(-1.0, neck), (1.0, lower)] {
        let [a, b, c] = outline(up, from);
        for side in [-1.0, 1.0] {
            let corner = |point: (f32, f32)| v2(middle + side * point.0, point.1);
            shapes.line(corner(a), corner(b), 1.5, p.line_strong);
            shapes.line(corner(b), corner(c), 1.5, p.line_strong);
        }
    }
    for side in [-1.0, 1.0] {
        shapes.line(v2(middle + side * 1.4 * cell, neck), v2(middle + side * 1.4 * cell, lower), 1.5, p.line_strong);
    }
    for y in [neck - cell * 11.0, base] {
        let (low, high) = (middle - 9.0 * cell, middle + 9.0 * cell);
        shapes.face([v2(low, y), v2(high, y), v2(high, y + cell), v2(low, y + cell)], p.wood);
        shapes.face([v2(low, y), v2(high, y), v2(high, y + cell * 0.3), v2(low, y + cell * 0.3)], lit(p.wood, 1.18));
    }
}

/// Where everything sits on the time axis.
#[derive(Clone, Debug, PartialEq)]
pub struct Chart {
    pub now: Millis,
    pub from: Millis,
    pub to: Millis,
    pub past: Vec<(Millis, f64)>,
    /// Before this the line is worked out from step costs.
    pub read_from: Millis,
    pub forecast: Forecast,
}

impl Chart {
    pub fn new(forecast: Forecast, past: Vec<(Millis, f64)>, read_from: Millis, now: Millis) -> Self {
        let to = forecast.resets_at.max(now + 60_000.0);
        // Enough of the past to compare the slopes, yet most of the room for what is to come.
        let first = past.first().map_or(now, |point| point.0);
        let from = first.min(now - (to - now) * 0.12).max(now - (to - now) * 0.45);
        Self { now, from, to, past, read_from, forecast }
    }

    /// Share of the width where a moment lies.
    pub fn x(&self, at: Millis) -> f32 {
        ((at - self.from) / (self.to - self.from)).clamp(0.0, 1.0) as f32
    }

    pub fn runs_out(&self) -> Option<Millis> {
        match self.forecast.verdict {
            Verdict::RunsOut { likely, .. } => Some(likely),
            _ => None,
        }
    }

    pub fn paint(&self, shapes: &mut Shapes, size: V2, p: Palette) {
        let y = |percent: f64| size.y * (1.0 - percent as f32 / 100.0);
        let at = |time: Millis, percent: f64| v2(self.x(time) * size.x, y(percent));
        let quad = |shapes: &mut Shapes, x: (f32, f32), color: Hsla| {
            shapes.face([v2(x.0, 0.0), v2(x.1, 0.0), v2(x.1, size.y), v2(x.0, size.y)], color);
        };
        if let Some(out) = self.runs_out() {
            quad(shapes, (self.x(out) * size.x, size.x), mix(p.raised, p.coral, 0.1));
        }
        for percent in [0.0, 25.0, 50.0, 75.0] {
            shapes.line(at(self.from, percent), at(self.to, percent), 1.0, p.line);
        }
        let color = if self.forecast.alarming() { p.coral } else { p.lime };
        let rate = self.forecast.rate;
        if rate.likely > 0.0 {
            let cone = mix(p.raised, color, 0.24);
            let bend = |pace: f64| {
                let full = self.now + (100.0 - self.forecast.percent) / pace.max(1e-9) * 60_000.0;
                full.min(self.to)
            };
            // Split where either edge hits full, so every piece has straight sides.
            let mut stops = vec![self.now, bend(rate.high), bend(rate.low), self.to];
            stops.sort_by(f64::total_cmp);
            for pair in stops.windows(2).filter(|pair| pair[1] > pair[0]) {
                let edge = |time: Millis, pace: f64| at(time, self.forecast.at(self.now, time, pace));
                shapes.face(
                    [
                        edge(pair[0], rate.high),
                        edge(pair[1], rate.high),
                        edge(pair[1], rate.low),
                        edge(pair[0], rate.low),
                    ],
                    cone,
                );
            }
            let end = bend(rate.likely);
            let start = at(self.now, self.forecast.percent);
            dashes(shapes, start, at(end, self.forecast.at(self.now, end, rate.likely)), 2.0, color);
        }
        shapes.line(at(self.from, 100.0), at(self.to, 100.0), 1.5, p.line_strong);
        let ink = mix(p.text, p.raised, 0.25);
        for pair in self.past.windows(2).filter(|pair| pair[1].0 > self.from) {
            let (a, b) = (at(pair[0].0, pair[0].1), at(pair[1].0, pair[1].1));
            let read = pair[0].0 >= self.read_from;
            shapes.line(a, b, if read { 2.0 } else { 1.5 }, if read { ink } else { mix(ink, p.raised, 0.4) });
        }
        let now = self.x(self.now) * size.x;
        dashes(shapes, v2(now, 0.0), v2(now, size.y), 1.0, p.faint);
        shapes.line(v2(size.x - 1.0, 0.0), v2(size.x - 1.0, size.y), 2.0, p.leaf);
        let dot = at(self.now, self.forecast.percent);
        let corner = |dx: f32, dy: f32| dot + v2(dx, dy) * 4.0;
        shapes.face([corner(-1.0, -1.0), corner(1.0, -1.0), corner(1.0, 1.0), corner(-1.0, 1.0)], p.text);
    }
}

fn dashes(shapes: &mut Shapes, from: V2, to: V2, width: f32, color: Hsla) {
    let whole = to - from;
    let length = whole.length();
    let count = (length / 9.0).ceil().clamp(1.0, 400.0);
    for ix in 0..count as usize {
        let part = |share: f32| from + whole * ((ix as f32 + share) / count);
        shapes.line(part(0.0), part(0.6), width, color);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_hundred_blocks_have_a_hundred_places() {
        let mut seen = std::collections::HashSet::new();
        assert_eq!(ROWS.iter().sum::<usize>(), 100);
        for ix in 0..100 {
            let (row, column) = slot(ROWS.into_iter(), ix);
            let half = ROWS[row as usize] as f32 / 2.0;
            assert!(column >= -half && column <= half - 1.0, "block {ix} at {column} in row {row}");
            assert!(seen.insert((row as i32, column as i32)));
        }
    }

    #[test]
    fn blocks_come_to_rest() {
        let glass = Glass { used: 38, doomed: 10, alarming: false, settled: 0, falling: Some(0.2) };
        assert!(glass.moving() && glass.fallen(0).is_some() && glass.fallen(37).is_none());
        assert!(!Glass { falling: Some(3.0), ..glass }.moving());
        assert!(!Glass { falling: None, ..glass }.moving());
        assert_eq!(Glass { settled: 37, ..glass }.fallen(3), Some(1.0));
    }
}
