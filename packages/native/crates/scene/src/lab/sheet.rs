//! A flat sheet of polygons and text that can be drawn on screen or written as an SVG file.
//!
//! The file stands alone: no scripts, no links, no fonts of its own. Everything on it may carry a tick at
//! which it appears, which a still sheet leaves at 0 and an animated one gives a meaning through its style.

use std::fmt::Write;

use crate::camera::Camera;
use crate::math::{V2, v2, v3};
use crate::tree::{Facet, Tag, Tone, Tree, Voxels};

pub type Rgb = [u8; 3];

/// What a system without any of these fonts shows is its own default.
const FONTS: &str = "system-ui,-apple-system,'Segoe UI',Roboto,'Noto Sans','Helvetica Neue',Arial,sans-serif";

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Area {
    pub at: V2,
    pub size: V2,
}

pub const fn area(x: f32, y: f32, width: f32, height: f32) -> Area {
    Area { at: v2(x, y), size: v2(width, height) }
}

impl Area {
    pub fn corners(&self) -> [V2; 4] {
        let (a, b) = (self.at, self.at + self.size);
        [a, v2(b.x, a.y), b, v2(a.x, b.y)]
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Align {
    #[default]
    Start,
    Middle,
    End,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Type {
    pub size: f32,
    pub weight: u16,
    pub color: Rgb,
    pub align: Align,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Mark {
    Face {
        corners: [V2; 4],
        color: Rgb,
    },
    /// `at` is on the baseline.
    Text {
        at: V2,
        text: String,
        style: Type,
    },
}

#[derive(Clone, Debug, PartialEq)]
pub struct Piece {
    pub mark: Mark,
    /// The tick it appears at, 0 for from the start.
    pub from: u16,
    /// The tick it goes again. Only numbers that count up do.
    pub until: Option<u16>,
}

/// Pieces in painting order.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Sheet {
    pub size: V2,
    /// Printed size in millimetres. Without one the file is as large as its units in pixels.
    pub print: Option<V2>,
    /// Read out to people who cannot see it.
    pub label: String,
    /// Extra CSS, for ticks.
    pub style: String,
    pub pieces: Vec<Piece>,
    /// When whatever is added next appears.
    pub tick: u16,
}

/// How often one kind of step happened.
#[derive(Clone, Debug, PartialEq)]
pub struct Bar {
    pub name: String,
    pub color: Rgb,
    pub count: usize,
    /// When each of them happened, in order. Empty on a still sheet.
    pub ticks: Vec<u16>,
}

impl Sheet {
    pub fn new(size: V2, label: impl Into<String>, background: Rgb) -> Self {
        let mut sheet = Self { size, label: label.into(), ..Default::default() };
        sheet.fill(Area { at: v2(0.0, 0.0), size }, background);
        sheet
    }

    pub fn face(&mut self, corners: [V2; 4], color: Rgb) {
        self.pieces.push(Piece { mark: Mark::Face { corners, color }, from: self.tick, until: None });
    }

    pub fn fill(&mut self, area: Area, color: Rgb) {
        self.face(area.corners(), color);
    }

    pub fn text(&mut self, at: V2, text: impl Into<String>, style: Type) {
        self.pieces.push(Piece { mark: Mark::Text { at, text: text.into(), style }, from: self.tick, until: None });
    }

    /// Text cut to the room it has.
    pub fn line(&mut self, at: V2, room: f32, text: &str, style: Type) {
        self.text(at, fit(text, style, room), style);
    }

    /// One cube standing for something counted, seen from the same side as the tree. `at` is its top left.
    pub fn cube(&mut self, at: V2, side: f32, color: Rgb) {
        let (w, h) = (side * 0.5, side * 0.25);
        let [top, right, middle, left] = [at + v2(w, 0.0), at + v2(side, h), at + v2(w, h * 2.0), at + v2(0.0, h)];
        let down = v2(0.0, side * 0.5);
        self.face([left, middle, middle + down, left + down], shade(color, 0.72));
        self.face([middle, right, right + down, middle + down], shade(color, 0.88));
        self.face([top, right, middle, left], shade(color, 1.12));
    }

    /// Every step in one block of cubes, sorted by kind, with the kinds named below.
    pub fn cells(&mut self, room: Area, bars: &[Bar], ink: Ink) {
        const STEP: f32 = 21.0;
        const NAMES: f32 = 22.0;
        let total: usize = bars.iter().map(|bar| bar.count).sum();
        if total == 0 || room.size.y < 60.0 {
            return;
        }
        let style = Type { size: 15.0, weight: 400, color: ink.muted, align: Align::Start };
        // Names first: how many lines they need decides how many cubes fit above.
        let (mut at, mut names) = (v2(0.0, 0.0), Vec::new());
        for bar in bars {
            // While they are still being counted, the total would give away the end.
            let text = if bar.ticks.is_empty() { format!("{} {}", bar.name, bar.count) } else { bar.name.clone() };
            let wide = width(&text, style) + 30.0;
            if at.x > 0.0 && at.x + wide > room.size.x + 14.0 {
                at = v2(0.0, at.y + NAMES);
            }
            names.push((at, text, bar.color));
            at.x += wide;
        }
        let columns = (room.size.x / STEP) as usize;
        let rows = |free: f32| ((free / STEP) as usize).max(1);
        // Kinds do not share a cube, so each may leave one half empty.
        let fits = |rows: usize| (columns * rows).saturating_sub(bars.len());
        let free = room.size.y - at.y - 24.0;
        let each = match worth(total, fits(rows(free)) + bars.len()) {
            1 => 1,
            _ => worth(total, fits(rows(free - NAMES))).max(2),
        };
        let before = self.tick;
        let mut place = 0;
        for bar in bars {
            for cube in 0..bar.count.div_ceil(each) {
                let cell = v2((place % columns) as f32 * STEP, (place / columns) as f32 * STEP);
                self.tick = bar.ticks.get(cube * each).copied().unwrap_or(before);
                self.cube(room.at + cell, 18.0, bar.color);
                place += 1;
            }
        }
        self.tick = before;
        let below = room.at + v2(0.0, place.div_ceil(columns) as f32 * STEP + 20.0);
        for (at, text, color) in names {
            self.fill(area(below.x + at.x, below.y + at.y - 9.0, 9.0, 9.0), color);
            self.text(below + at + v2(14.0, 0.0), text, style);
        }
        if each > 1 {
            self.text(below + v2(0.0, at.y + NAMES), legend(each), style);
        }
    }

    /// Big numbers with what they count, in rows as high as [`figure_row`] says.
    pub fn figures(&mut self, room: Area, columns: usize, size: f32, figures: &[(String, String)], ink: Ink) {
        let (column, row) = (room.size.x / columns as f32, figure_row(size));
        for (ix, (value, label)) in figures.iter().enumerate() {
            let at = room.at + v2((ix % columns) as f32 * column, (ix / columns) as f32 * row);
            let style = Type { size, weight: 700, color: ink.text, align: Align::Start };
            self.text(at + v2(0.0, size), value.clone(), shrunk(value, style, column - 16.0));
            let small = Type { size: (size * 0.42).max(15.0), weight: 400, color: ink.muted, ..style };
            self.line(at + v2(0.0, size + small.size * 1.45), column - 12.0, label, small);
        }
    }

    /// The number of a limb in a box.
    pub fn badge(&mut self, at: V2, side: f32, number: usize, ink: Ink) {
        self.fill(area(at.x, at.y, side, side), ink.text);
        self.fill(area(at.x + 1.5, at.y + 1.5, side - 3.0, side - 3.0), ink.bg);
        let style = Type { size: side * 0.54, weight: 700, color: ink.text, align: Align::Middle };
        self.text(at + v2(side * 0.5, side * 0.69), number.to_string(), style);
    }

    /// The file. Neighbouring faces of one colour and tick share one path, which keeps it small.
    pub fn svg(&self) -> String {
        let mut out = String::with_capacity(self.pieces.len() * 40);
        let (width, height) = (number(self.size.x), number(self.size.y));
        let (wide, tall) = match self.print {
            Some(print) => (format!("{}mm", number(print.x)), format!("{}mm", number(print.y))),
            None => (width.clone(), height.clone()),
        };
        let label = escape(&self.label);
        let _ = write!(
            out,
            "<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"{wide}\" height=\"{tall}\" viewBox=\"0 0 {width} {height}\" \
             role=\"img\" font-family=\"{FONTS}\">\n<title>{label}</title>\n"
        );
        if !self.style.is_empty() {
            let _ = writeln!(out, "<style>{}</style>", self.style);
        }
        let mut run: Option<(Rgb, u16)> = None;
        for piece in &self.pieces {
            let next = match &piece.mark {
                Mark::Face { color, .. } => Some((*color, piece.from)),
                Mark::Text { .. } => None,
            };
            if run.is_some() && run != next {
                out.push_str("\"/>\n");
            }
            match &piece.mark {
                Mark::Face { corners, color } => {
                    if run != next {
                        let _ = write!(out, "<path{} fill=\"{}\" d=\"", class(piece), hex(*color));
                    }
                    path(&mut out, *corners);
                }
                Mark::Text { at, text, style } => {
                    let anchor = match style.align {
                        Align::Start => "",
                        Align::Middle => " text-anchor=\"middle\"",
                        Align::End => " text-anchor=\"end\"",
                    };
                    let _ = writeln!(
                        out,
                        "<text{} x=\"{}\" y=\"{}\" font-size=\"{}\" font-weight=\"{}\" fill=\"{}\"{anchor}>{}</text>",
                        class(piece),
                        number(at.x),
                        number(at.y),
                        number(style.size),
                        style.weight,
                        hex(style.color),
                        escape(text),
                    );
                }
            }
            run = next;
        }
        if run.is_some() {
            out.push_str("\"/>\n");
        }
        out.push_str("</svg>\n");
        out
    }
}

/// Height of a row of [`Sheet::figures`].
pub fn figure_row(size: f32) -> f32 {
    size * 1.35 + size.sqrt() * 5.4
}

/// How many steps one cube stands for so that `count` of them fit: 1, 2, 5, 10, 20 and so on.
pub fn worth(count: usize, places: usize) -> usize {
    let mut ten = 1;
    loop {
        for each in [ten, ten * 2, ten * 5] {
            if count.div_ceil(each) <= places.max(1) {
                return each;
            }
        }
        ten *= 10;
    }
}

pub fn legend(each: usize) -> String {
    if each == 1 { "Each cube is one step.".into() } else { format!("Each cube is up to {each} steps.") }
}

/// The classes an animated sheet styles: `t7` appears at tick 7, `u9` goes at tick 9.
fn class(piece: &Piece) -> String {
    match (piece.from, piece.until) {
        (0, None) => String::new(),
        (from, None) => format!(" class=\"t{from}\""),
        (from, Some(until)) => format!(" class=\"n t{from}u{until}\""),
    }
}

/// Four corners, always turning the same way, so overlapping faces in one path do not cut holes.
fn path(out: &mut String, mut corners: [V2; 4]) {
    if turn(&corners) < 0.0 {
        corners.reverse();
    }
    // Steps between rounded points, so rounding never adds up.
    let [first, rest @ ..] = corners.map(|corner| (tenths(corner.x), tenths(corner.y)));
    let part = |out: &mut String, value: i64, lead: bool| {
        if !lead && value >= 0 {
            out.push(' ');
        }
        if value < 0 {
            out.push('-');
        }
        let value = value.unsigned_abs();
        if value >= 10 || value == 0 {
            let _ = write!(out, "{}", value / 10);
        }
        if !value.is_multiple_of(10) {
            let _ = write!(out, ".{}", value % 10);
        }
    };
    out.push('M');
    part(out, first.0, true);
    part(out, first.1, false);
    let mut last = first;
    for (ix, point) in rest.into_iter().enumerate() {
        if ix == 0 {
            out.push('l');
        }
        part(out, point.0 - last.0, ix == 0);
        part(out, point.1 - last.1, false);
        last = point;
    }
    out.push('z');
}

fn turn(corners: &[V2; 4]) -> f32 {
    (0..4).map(|ix| (corners[ix], corners[(ix + 1) % 4])).map(|(a, b)| a.x * b.y - b.x * a.y).sum()
}

/// A place that is not a number would make the whole file unreadable.
fn tenths(value: f32) -> i64 {
    if value.is_finite() { (value * 10.0).round() as i64 } else { 0 }
}

pub fn number(value: f32) -> String {
    let tenths = tenths(value);
    let (sign, tenths) = (if tenths < 0 { "-" } else { "" }, tenths.abs());
    if tenths % 10 == 0 { format!("{sign}{}", tenths / 10) } else { format!("{sign}{}.{}", tenths / 10, tenths % 10) }
}

pub fn hex([r, g, b]: Rgb) -> String {
    format!("#{r:02x}{g:02x}{b:02x}")
}

/// Text as XML allows it. Control characters are not allowed even when escaped.
pub fn escape(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for letter in text.chars() {
        match letter {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#39;"),
            '\u{fffe}' | '\u{ffff}' => {}
            letter if letter.is_control() => out.push(' '),
            letter => out.push(letter),
        }
    }
    out
}

pub fn shade(color: Rgb, light: f32) -> Rgb {
    color.map(|part| (f32::from(part) * light).round().clamp(0.0, 255.0) as u8)
}

/// About how wide a text is. A file cannot measure the font it will be read with, so this leans to the wide side.
pub fn width(text: &str, style: Type) -> f32 {
    let letters: f32 = text
        .chars()
        .map(|letter| match letter {
            'i' | 'j' | 'l' | 'I' | '.' | ',' | ':' | ';' | '\'' | '|' | '!' => 0.3,
            ' ' | 't' | 'f' | 'r' | '(' | ')' | '/' | '-' => 0.38,
            'm' | 'w' | 'M' | 'W' | '%' | '@' => 0.9,
            'A'..='Z' | '&' | '+' | '\u{2212}' => 0.68,
            letter if letter.is_ascii() => 0.57,
            letter if (letter as u32) < 0x2e80 => 0.62,
            _ => 1.0,
        })
        .sum();
    letters * style.size * if style.weight >= 600 { 1.06 } else { 1.0 }
}

pub fn fit(text: &str, style: Type, room: f32) -> String {
    let text = text.split_whitespace().collect::<Vec<_>>().join(" ");
    if width(&text, style) <= room {
        return text;
    }
    let mut short = String::new();
    for letter in text.chars() {
        short.push(letter);
        if width(&short, style) + style.size > room {
            short.pop();
            break;
        }
    }
    format!("{}\u{2026}", short.trim_end())
}

/// Breaks at spaces into at most `most` lines; what does not fit ends in an ellipsis.
pub fn wrap(text: &str, style: Type, room: f32, most: usize) -> Vec<String> {
    let mut lines: Vec<String> = Vec::new();
    let mut words = text.split_whitespace().peekable();
    while words.peek().is_some() && lines.len() + 1 < most {
        let mut line = fit(words.next().unwrap_or_default(), style, room);
        while let Some(word) = words.peek() {
            let longer = format!("{line} {word}");
            if width(&longer, style) > room {
                break;
            }
            line = longer;
            words.next();
        }
        lines.push(line);
    }
    let rest = words.collect::<Vec<_>>().join(" ");
    if !rest.is_empty() {
        lines.push(fit(&rest, style, room));
    }
    lines
}

/// The style made small enough for a text to fit its room whole.
pub fn shrunk(text: &str, style: Type, room: f32) -> Type {
    Type { size: style.size * (room / width(text, style).max(1.0)).min(1.0), ..style }
}

/// Fewer shades than the screen shows. Nobody can tell on a sheet, and faces of one colour share a path.
pub fn coarse(tone: &Tone) -> Tone {
    Tone { light: (tone.light * 24.0).round() / 24.0, ..*tone }
}

/// Colours every sheet is made of.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Ink {
    pub bg: Rgb,
    pub raised: Rgb,
    pub line: Rgb,
    pub text: Rgb,
    pub muted: Rgb,
    pub faint: Rgb,
}

/// The tree as it stands at a moment, fitted into an area.
pub struct Shot {
    /// Back to front.
    pub faces: Vec<Facet>,
    pub tags: Vec<Tag>,
}

/// The camera that shows the whole tree in the middle of `room`, and how far to move what it sees.
pub fn frame(voxels: &mut Voxels, tree: &Tree, time: f32, turn: V2, room: Area) -> (Camera, V2) {
    let mut camera = Camera::new(v3(0.0, 0.0, 0.0), 100.0);
    camera.viewport = room.size;
    camera.yaw.snap(turn.x);
    camera.pitch.snap(turn.y);
    let ends =
        |faces: &[Facet]| {
            faces.iter().flat_map(|face| face.corners).fold(
                (v2(f32::INFINITY, f32::INFINITY), v2(f32::NEG_INFINITY, f32::NEG_INFINITY)),
                |(low, high), at| (v2(low.x.min(at.x), low.y.min(at.y)), v2(high.x.max(at.x), high.y.max(at.y))),
            )
        };
    let (low, high) = ends(voxels.facets(tree, time, &camera, false).facets);
    if low.x > high.x {
        return (camera, room.at);
    }
    let size = high - low;
    let grow = (room.size.x / size.x.max(1.0)).min(room.size.y / size.y.max(1.0));
    // Points spread from the middle of the view as it zooms.
    let middle = room.size * 0.5;
    camera.zoom.snap(100.0 * grow);
    (camera, room.at - ((low + high) * 0.5 - middle) * grow)
}

pub fn shoot(voxels: &mut Voxels, tree: &Tree, time: f32, turn: V2, room: Area) -> Shot {
    let (camera, by) = frame(voxels, tree, time, turn, room);
    let mut faces = voxels.facets(tree, time, &camera, false).facets.to_vec();
    faces.iter_mut().for_each(|face| face.corners = face.corners.map(|corner| corner + by));
    let mut tags = tree.tags(time, &camera);
    tags.iter_mut().for_each(|tag| tag.anchor += by);
    Shot { faces, tags }
}

/// Which faces, given back to front with the tick they appear at, ever show at least one pixel. The rest only
/// make a file larger.
pub fn shown(faces: &[([V2; 4], u16)], size: V2) -> Vec<bool> {
    /// Pixels per unit: fine enough to keep every sliver one could notice.
    const FINE: f32 = 1.5;
    let (wide, tall) = ((size.x * FINE).ceil().max(1.0) as usize, (size.y * FINE).ceil().max(1.0) as usize);
    // The face in front at every pixel, counted from 1. Later faces cover earlier ones, whenever they appear.
    let mut front = vec![0u32; wide * tall];
    let mut order: Vec<usize> = (0..faces.len()).collect();
    order.sort_by_key(|ix| faces[*ix].1);
    let mut shown = vec![false; faces.len()];
    let mut touched = Vec::new();
    for group in order.chunk_by(|a, b| faces[*a].1 == faces[*b].1) {
        for &ix in group {
            rows(&faces[ix].0.map(|corner| corner * FINE), wide, tall, |from, to| {
                let name = ix as u32 + 1;
                front[from..to].iter_mut().for_each(|known| *known = name.max(*known));
                touched.push(from..to);
            });
        }
        for pixel in touched.drain(..).flatten() {
            if let Some(face) = (front[pixel] as usize).checked_sub(1).and_then(|ix| shown.get_mut(ix)) {
                *face = true;
            }
        }
    }
    shown
}

/// The pixels whose middle lies in a face, one row at a time.
fn rows(corners: &[V2; 4], wide: usize, tall: usize, mut each: impl FnMut(usize, usize)) {
    let (top, bottom) = corners.iter().fold((f32::MAX, f32::MIN), |(a, b), at| (a.min(at.y), b.max(at.y)));
    for row in top.floor().max(0.0) as usize..(bottom.ceil().max(0.0) as usize).min(tall) {
        let y = row as f32 + 0.5;
        let (mut left, mut right) = (f32::MAX, f32::MIN);
        for side in 0..4 {
            let (a, b) = (corners[side], corners[(side + 1) % 4]);
            if (a.y <= y) != (b.y <= y) {
                let x = a.x + (b.x - a.x) * (y - a.y) / (b.y - a.y);
                (left, right) = (left.min(x), right.max(x));
            }
        }
        let (from, to) = ((left - 0.5).ceil().max(0.0) as usize, (right - 0.5).ceil().max(0.0) as usize);
        if from < to.min(wide) {
            each(row * wide + from, row * wide + to.min(wide));
        }
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::tree::{Growth, LeafInput, LimbInput, Role};

    pub const STYLE: Type = Type { size: 20.0, weight: 400, color: [1, 2, 3], align: Align::Start };

    pub fn sample() -> Tree {
        let limb =
            |id: &str, parent, born| LimbInput { id: id.into(), parent, born, ended: Some(40.0), state: Growth::Done };
        let leaf = |ix: usize| LeafInput {
            key: format!("call{ix}"),
            limb: ix % 3,
            role: Role::Edit,
            born: 10.0 + ix as f32,
            failed: false,
            live: false,
        };
        let mut tree = Tree::new(0.0);
        tree.sync(
            &[limb("lead", None, 0.0), limb("one", Some(0), 4.0), limb("two", Some(0), 8.0)],
            &(0..20).map(leaf).collect::<Vec<_>>(),
        );
        tree
    }

    /// Checks that every tag closes in order and that no number went missing. Good enough for our own output.
    pub fn check(svg: &str) {
        let mut open = Vec::new();
        for tag in svg.split('<').skip(1) {
            let (tag, _) = tag.split_once('>').expect("an unclosed tag");
            assert_eq!(tag.matches('"').count() % 2, 0, "{tag}");
            let name = tag.split([' ', '/']).find(|part| !part.is_empty()).unwrap();
            match (tag.starts_with('/'), tag.ends_with('/')) {
                (true, _) => assert_eq!(open.pop(), Some(name)),
                (false, false) => open.push(name),
                _ => {}
            }
        }
        assert!(open.is_empty(), "{open:?}");
        for bad in ["NaN", "inf", "<script", "href", "url("] {
            assert!(!svg.contains(bad), "{bad}");
        }
    }

    #[test]
    fn the_file_is_well_formed_whatever_the_text() {
        let mut sheet = Sheet::new(v2(100.0, 50.0), "a <b> & \"c\"", [255, 255, 255]);
        sheet.text(v2(1.0, 2.0), "</text><script>alert('x')</script> \u{0}\u{1b}", STYLE);
        sheet.face([v2(f32::NAN, 0.0), v2(1.0, 0.0), v2(f32::INFINITY, 1.0), v2(0.0, 1.0)], [0, 0, 0]);
        let svg = sheet.svg();
        check(&svg);
        assert!(svg.contains("a &lt;b&gt; &amp; &quot;c&quot;"));
        assert!(svg.contains("&lt;/text&gt;&lt;script&gt;"));
        assert!(!svg.contains(['\u{0}', '\u{1b}']));
    }

    #[test]
    fn runs_of_one_colour_share_a_path() {
        let mut sheet = Sheet::new(v2(10.0, 10.0), "", [0, 0, 0]);
        let at = |x: f32| area(x, 0.5, 1.0, 2.0).corners();
        sheet.face(at(1.0), [9, 9, 9]);
        sheet.face(at(-3.0), [9, 9, 9]);
        sheet.tick = 4;
        sheet.face(at(5.0), [9, 9, 9]);
        let svg = sheet.svg();
        assert!(svg.contains("fill=\"#090909\" d=\"M1 .5l1 0 0 2-1 0zM-3 .5l1 0 0 2-1 0z\""), "{svg}");
        assert!(svg.contains("<path class=\"t4\" fill=\"#090909\""));
        assert_eq!(svg.matches("<path").count(), 3);
    }

    #[test]
    fn text_is_cut_and_wrapped_to_its_room() {
        let long = "Rewrite the whole sign-in flow so that passkeys work on every device we support";
        assert!(width(&fit(long, STYLE, 200.0), STYLE) <= 200.0);
        let lines = wrap(long, STYLE, 300.0, 2);
        assert_eq!(lines.len(), 2);
        assert!(lines[1].ends_with('\u{2026}'));
        assert!(lines.iter().all(|line| width(line, STYLE) <= 300.0));
        assert_eq!(wrap("Short", STYLE, 300.0, 3), ["Short"]);
        assert!(wrap("", STYLE, 300.0, 3).is_empty());
    }

    #[test]
    fn the_tree_fills_its_room_from_any_side() {
        let tree = sample();
        let room = area(50.0, 80.0, 600.0, 400.0);
        for turn in [v2(0.0, 0.0), v2(2.0, 0.6)] {
            let shot = shoot(&mut Voxels::default(), &tree, 1000.0, turn, room);
            assert!(shot.faces.len() > 1000);
            let corners = || shot.faces.iter().flat_map(|face| face.corners);
            assert!(corners().all(|at| { at.x > 49.0 && at.x < 651.0 && at.y > 79.0 && at.y < 481.0 }));
            let reach = |axis: fn(V2) -> f32| {
                corners().map(axis).fold((f32::MAX, f32::MIN), |(a, b), at| (a.min(at), b.max(at)))
            };
            let (x, y) = (reach(|at| at.x), reach(|at| at.y));
            assert!(x.1 - x.0 > 598.0 || y.1 - y.0 > 398.0);
            assert_eq!(shot.tags.len(), 2);
        }
    }

    #[test]
    fn cubes_stand_for_round_numbers() {
        assert_eq!([worth(9, 10), worth(11, 10), worth(45, 10), worth(900, 10), worth(5, 0)], [1, 2, 5, 100, 5]);
    }

    #[test]
    fn covered_faces_are_found() {
        let faces = |tick| {
            [
                (area(1.0, 1.0, 5.0, 5.0).corners(), 0),
                (area(0.0, 0.0, 8.0, 8.0).corners(), tick),
                (area(6.0, 6.0, 9.0, 9.0).corners(), 0),
            ]
        };
        assert_eq!(shown(&faces(0), v2(20.0, 20.0)), [false, true, true]);
        // What covers it comes later, so for a while it shows.
        assert_eq!(shown(&faces(3), v2(20.0, 20.0)), [true, true, true]);
    }
}
