//! Rough screen layouts: named boxes on a grid, and the two ways to say them in text.
//!
//! One cell of the grid is one character of the drawn text, so what is on the canvas is
//! exactly what the text shows.

use std::fmt::Write as _;

use crate::math::V2;

/// A cell is one character wide and one line high, which is about twice as high as wide.
pub const CELL_RATIO: f32 = 2.0;
/// Smallest and largest pages: columns, then lines.
const COLS: (i32, i32) = (12, 120);
const ROWS: (i32, i32) = (6, 60);
/// More than this is no rough sketch, and a file that claims more is damaged.
const MOST: usize = 400;
const LONGEST_NAME: usize = 80;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Area,
    Text,
    Button,
    Input,
    List,
    Picture,
}

impl Kind {
    pub const ALL: [Self; 6] = [Self::Area, Self::Text, Self::Button, Self::Input, Self::List, Self::Picture];

    pub fn word(self) -> &'static str {
        match self {
            Self::Area => "area",
            Self::Text => "text",
            Self::Button => "button",
            Self::Input => "input",
            Self::List => "list",
            Self::Picture => "picture",
        }
    }

    /// Columns and lines it needs to be drawn at all.
    pub fn least(self) -> (i32, i32) {
        match self {
            Self::Text => (2, 1),
            Self::Button | Self::Input => (4, 1),
            Self::Area | Self::List | Self::Picture => (4, 2),
        }
    }

    /// Whether its height says something. A button's does not.
    fn has_height(self) -> bool {
        matches!(self, Self::Area | Self::List | Self::Picture)
    }
}

/// Whole cells. `x` and `y` are the first cell inside.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Rect {
    pub x: i32,
    pub y: i32,
    pub w: i32,
    pub h: i32,
}

pub fn rect(x: i32, y: i32, w: i32, h: i32) -> Rect {
    Rect { x, y, w, h }
}

impl Rect {
    pub fn right(self) -> i32 {
        self.x + self.w
    }

    pub fn bottom(self) -> i32 {
        self.y + self.h
    }

    pub fn area(self) -> i32 {
        self.w * self.h
    }

    pub fn holds(self, other: Self) -> bool {
        self.x <= other.x && self.y <= other.y && self.right() >= other.right() && self.bottom() >= other.bottom()
    }

    pub fn overlaps(self, other: Self) -> bool {
        self.x < other.right() && other.x < self.right() && self.y < other.bottom() && other.y < self.bottom()
    }

    fn has(self, at: V2) -> bool {
        at.x >= self.x as f32 && at.x < self.right() as f32 && at.y >= self.y as f32 && at.y < self.bottom() as f32
    }

    fn joined(self, other: Self) -> Self {
        let (x, y) = (self.x.min(other.x), self.y.min(other.y));
        rect(x, y, self.right().max(other.right()) - x, self.bottom().max(other.bottom()) - y)
    }

    pub fn corner(self, corner: Corner) -> V2 {
        let (right, bottom) = corner.sides();
        V2 {
            x: if right { self.right() } else { self.x } as f32,
            y: if bottom { self.bottom() } else { self.y } as f32,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Corner {
    TopLeft,
    TopRight,
    BottomLeft,
    BottomRight,
}

impl Corner {
    pub const ALL: [Self; 4] = [Self::TopLeft, Self::TopRight, Self::BottomLeft, Self::BottomRight];

    /// Whether it is on the right, and at the bottom.
    fn sides(self) -> (bool, bool) {
        (matches!(self, Self::TopRight | Self::BottomRight), matches!(self, Self::BottomLeft | Self::BottomRight))
    }
}

/// What the pointer would take hold of.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Grip {
    Corner(usize, Corner),
    Box(usize),
    /// Nothing, so a drag draws a new box.
    Paper,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Shape {
    pub at: Rect,
    pub kind: Kind,
    pub name: String,
}

/// A page of boxes. Later ones lie on top of earlier ones.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Sketch {
    pub cols: i32,
    pub rows: i32,
    pub shapes: Vec<Shape>,
}

impl Default for Sketch {
    fn default() -> Self {
        Self::new(64, 20)
    }
}

/// A name in one line, without anything that would break a drawing.
fn clean(name: &str) -> String {
    let words = name.split(|c: char| c.is_whitespace() || c.is_control()).filter(|word| !word.is_empty());
    words.collect::<Vec<_>>().join(" ").chars().take(LONGEST_NAME).collect()
}

impl Sketch {
    pub fn new(cols: i32, rows: i32) -> Self {
        Self { cols: cols.clamp(COLS.0, COLS.1), rows: rows.clamp(ROWS.0, ROWS.1), shapes: Vec::new() }
    }

    fn with(mut self, x: i32, y: i32, w: i32, h: i32, kind: Kind, name: &str) -> Self {
        self.shapes.push(Shape { at: rect(x, y, w, h), kind, name: name.to_owned() });
        self
    }

    fn page(&self) -> Rect {
        rect(0, 0, self.cols, self.rows)
    }

    /// The box inside the page, no smaller than its kind can be.
    fn fitted(&self, at: Rect, kind: Kind) -> Rect {
        let (least_w, least_h) = kind.least();
        let (w, h) = (at.w.clamp(least_w, self.cols), at.h.clamp(least_h, self.rows));
        rect(at.x.clamp(0, self.cols - w), at.y.clamp(0, self.rows - h), w, h)
    }

    /// The box a drag draws, or `None` for a press that hardly moved. Every cell it touched is inside.
    pub fn drawn(&self, from: V2, to: V2, kind: Kind) -> Option<Rect> {
        if (to.x - from.x).abs() < 1.0 && (to.y - from.y).abs() < 0.6 {
            return None;
        }
        let cell = |at: f32, most: i32| (at.floor() as i32).clamp(0, most - 1);
        let (ax, bx) = (cell(from.x.min(to.x), self.cols), cell(from.x.max(to.x), self.cols));
        let (ay, by) = (cell(from.y.min(to.y), self.rows), cell(from.y.max(to.y), self.rows));
        Some(self.fitted(rect(ax, ay, bx - ax + 1, by - ay + 1), kind))
    }

    /// Adds a box on top and returns its place in the list.
    pub fn add(&mut self, at: Rect, kind: Kind, name: &str) -> Option<usize> {
        if self.shapes.len() >= MOST {
            return None;
        }
        let at = self.fitted(at, kind);
        self.shapes.push(Shape { at, kind, name: clean(name) });
        Some(self.shapes.len() - 1)
    }

    pub fn rename(&mut self, ix: usize, name: &str) {
        if let Some(shape) = self.shapes.get_mut(ix) {
            shape.name = clean(name);
        }
    }

    /// Changes what a box is. It grows when the new kind needs more room.
    pub fn turn_into(&mut self, ix: usize, kind: Kind) {
        let Some(at) = self.shapes.get(ix).map(|shape| self.fitted(shape.at, kind)) else { return };
        let shape = &mut self.shapes[ix];
        (shape.kind, shape.at) = (kind, at);
    }

    pub fn remove(&mut self, ix: usize) {
        if ix < self.shapes.len() {
            self.shapes.remove(ix);
        }
    }

    /// The box under a point. A small one wins over the big one it lies in.
    pub fn hit(&self, at: V2) -> Option<usize> {
        (0..self.shapes.len())
            .filter(|&ix| self.shapes[ix].at.has(at))
            .min_by_key(|&ix| (self.shapes[ix].at.area(), std::cmp::Reverse(ix)))
    }

    /// The corner of a box near a point. `reach` is how near, in cells across and down.
    pub fn corner_at(&self, ix: usize, at: V2, reach: V2) -> Option<Corner> {
        let shape = self.shapes.get(ix)?;
        let off = |corner: &Corner| {
            let place = shape.at.corner(*corner);
            V2 { x: (place.x - at.x).abs() / reach.x, y: (place.y - at.y).abs() / reach.y }
        };
        Corner::ALL
            .into_iter()
            .filter(|corner| off(corner).x <= 1.0 && off(corner).y <= 1.0)
            .min_by(|a, b| (off(a).x + off(a).y).total_cmp(&(off(b).x + off(b).y)))
    }

    /// What a press at a point takes hold of. The inside of an area is paper to draw on, so an area moves
    /// by its edge or its top line. Anything else moves by any part of it.
    pub fn grip(&self, at: V2, selected: Option<usize>, reach: V2) -> Grip {
        if let Some(ix) = selected
            && let Some(corner) = self.corner_at(ix, at, reach)
        {
            return Grip::Corner(ix, corner);
        }
        let Some(ix) = self.hit(at) else { return Grip::Paper };
        let Shape { at: own, kind, .. } = self.shapes[ix];
        let inner = at.x >= own.x as f32 + 1.0
            && at.x < own.right() as f32 - 1.0
            && at.y >= own.y as f32 + 1.0
            && at.y < own.bottom() as f32 - 0.5;
        if kind == Kind::Area && inner { Grip::Paper } else { Grip::Box(ix) }
    }

    /// Changes the shape of the screen and keeps every box on it.
    pub fn turn_page(&mut self, cols: i32, rows: i32) {
        let page = Self::new(cols, rows);
        let (was_cols, was_rows) = (self.cols as f32, self.rows as f32);
        (self.cols, self.rows) = (page.cols, page.rows);
        for ix in 0..self.shapes.len() {
            let Shape { at, kind, .. } = self.shapes[ix];
            let across = |x: i32| (x as f32 * page.cols as f32 / was_cols).round() as i32;
            let down = |y: i32| (y as f32 * page.rows as f32 / was_rows).round() as i32;
            let (x, y) = (across(at.x), down(at.y));
            // A button that was one line high stays that high.
            let h = if at.h == 1 { 1 } else { down(at.bottom()) - y };
            self.shapes[ix].at = self.fitted(rect(x, y, across(at.right()) - x, h), kind);
        }
    }

    /// Moves a box and all that lies in it, as far as the page goes.
    pub fn shift(&mut self, ix: usize, dx: i32, dy: i32) {
        let Some(at) = self.shapes.get(ix).map(|shape| shape.at) else { return };
        let dx = dx.clamp(-at.x, self.cols - at.right());
        let dy = dy.clamp(-at.y, self.rows - at.bottom());
        for ix in self.within(ix) {
            let at = &mut self.shapes[ix].at;
            (at.x, at.y) = (at.x + dx, at.y + dy);
        }
    }

    /// Pulls one corner to a point. The opposite corner stays where it is.
    pub fn stretch(&mut self, ix: usize, corner: Corner, to: V2) {
        let (cols, rows) = (self.cols, self.rows);
        let Some(shape) = self.shapes.get_mut(ix) else { return };
        let (least_w, least_h) = shape.kind.least();
        let (right, bottom) = corner.sides();
        let (x, y) = (to.x.round() as i32, to.y.round() as i32);
        let at = &mut shape.at;
        if right {
            at.w = (x.min(cols) - at.x).max(least_w);
        } else {
            let x = x.clamp(0, at.right() - least_w);
            (at.w, at.x) = (at.right() - x, x);
        }
        if bottom {
            at.h = (y.min(rows) - at.y).max(least_h);
        } else {
            let y = y.clamp(0, at.bottom() - least_h);
            (at.h, at.y) = (at.bottom() - y, y);
        }
    }

    /// A box and everything nested in it, however deep.
    pub fn within(&self, ix: usize) -> Vec<usize> {
        let parents = self.parents();
        let inside = |mut at: usize| loop {
            if at == ix {
                return true;
            }
            match parents[at] {
                Some(parent) => at = parent,
                None => return false,
            }
        };
        (0..self.shapes.len()).filter(|&at| inside(at)).collect()
    }

    /// The smallest box around each box. Of two boxes in the same place the later lies in the earlier.
    pub fn parents(&self) -> Vec<Option<usize>> {
        let shapes = &self.shapes;
        (0..shapes.len())
            .map(|ix| {
                let own = shapes[ix].at;
                (0..shapes.len())
                    .filter(|&other| {
                        let at = shapes[other].at;
                        other != ix && at.holds(own) && (at.area() > own.area() || other < ix)
                    })
                    .min_by_key(|&other| (shapes[other].at.area(), std::cmp::Reverse(other)))
            })
            .collect()
    }

    /// Boxes from the outside in, so each can be painted over the one it lies in.
    pub fn order(&self) -> Vec<usize> {
        let mut inside: Vec<Vec<usize>> = vec![Vec::new(); self.shapes.len()];
        let mut waiting = Vec::new();
        for (ix, parent) in self.parents().into_iter().enumerate() {
            match parent {
                Some(parent) => inside[parent].push(ix),
                None => waiting.push(ix),
            }
        }
        waiting.reverse();
        let mut order = Vec::with_capacity(self.shapes.len());
        while let Some(ix) = waiting.pop() {
            order.push(ix);
            waiting.extend(inside[ix].iter().rev());
        }
        order
    }

    /// The sketch in box-drawing characters, inside the frame of the screen.
    pub fn drawing(&self) -> String {
        let mut page = Page::new(self.cols + 2, self.rows + 2);
        page.frame(rect(0, 0, self.cols + 2, self.rows + 2));
        for ix in self.order() {
            let shape = &self.shapes[ix];
            let at = rect(shape.at.x + 1, shape.at.y + 1, shape.at.w, shape.at.h);
            page.shape(at, shape.kind, &self.label(ix));
        }
        page.text()
    }

    /// What a box is called on the canvas and in the drawing.
    pub fn label(&self, ix: usize) -> String {
        let shape = &self.shapes[ix];
        if !shape.name.is_empty() {
            return shape.name.clone();
        }
        let word = shape.kind.word();
        word[..1].to_uppercase() + &word[1..]
    }

    /// The sketch in words: what lies where, and what lies in what.
    pub fn description(&self) -> String {
        if self.shapes.is_empty() {
            return String::new();
        }
        let shape = if self.cols as f32 >= self.rows as f32 * CELL_RATIO {
            "The screen is wider than it is tall."
        } else {
            "The screen is taller than it is wide, like a phone."
        };
        let parents = self.parents();
        let mut out = format!("{shape}\n");
        let top: Vec<usize> = (0..self.shapes.len()).filter(|&ix| parents[ix].is_none()).collect();
        self.tell(&top, self.page(), &parents, 0, &mut out);
        out.trim_end().to_owned()
    }

    fn called(&self, ix: usize) -> String {
        let Shape { kind, name, .. } = &self.shapes[ix];
        let word = kind.word();
        if name.is_empty() {
            return format!("Unnamed {word}");
        }
        match kind {
            Kind::Text => format!("Text \"{name}\""),
            Kind::Area => name.clone(),
            _ if name.to_lowercase().split(' ').any(|part| part == word) => name.clone(),
            _ => format!("{name} {word}"),
        }
    }

    fn tell(&self, own: &[usize], space: Rect, parents: &[Option<usize>], depth: usize, out: &mut String) {
        let pad = "  ".repeat(depth);
        for group in self.groups(own) {
            let around = group.of.iter().map(|&ix| self.shapes[ix].at).reduce(Rect::joined).unwrap_or(space);
            let line = |ix: usize, place: String, pad: &str, depth: usize, out: &mut String| {
                let inside: Vec<usize> = (0..parents.len()).filter(|&child| parents[child] == Some(ix)).collect();
                let end = if inside.is_empty() { "." } else { ". Inside it:" };
                let _ = writeln!(out, "{pad}- {}{place}{end}", self.called(ix));
                self.tell(&inside, self.shapes[ix].at, parents, depth + 1, out);
            };
            let names = || {
                let names: Vec<String> = group.of.iter().map(|&ix| self.called(ix)).collect();
                names.join(", ")
            };
            let plain = group.of.iter().all(|ix| !parents.contains(&Some(*ix)));
            let tall = group.of.iter().any(|&ix| self.shapes[ix].kind.has_height());
            let place = placed(around, space, tall);
            let lead = match group.how {
                How::Alone => {
                    line(group.of[0], format!(" {place}"), &pad, depth, out);
                    continue;
                }
                How::Grid { across, down } => format!("A grid {place}, {down} rows of {across}, all the same size"),
                How::Row => format!("A row {place}, from left to right"),
                How::Column => format!("A column {place}, from top to bottom"),
            };
            let row = matches!(group.how, How::Row);
            let sizes = || group.of.iter().map(|&ix| self.shapes[ix].at).map(|at| if row { at.w } else { at.h });
            let (least, most) = (sizes().min().unwrap_or(0), sizes().max().unwrap_or(0));
            // The heights of one-line boxes say nothing, and nor does one column more or less.
            let same = most - least <= i32::from(row) * 2 || !(row || tall);
            let size = match group.how {
                How::Row if same => ", about the same width each",
                How::Column if same && tall => ", all the same height",
                _ => "",
            };
            if plain && same {
                let _ = writeln!(out, "{pad}- {lead}{size}: {}.", names());
                continue;
            }
            let _ = writeln!(out, "{pad}- {lead}{size}:");
            for &ix in &group.of {
                let at = self.shapes[ix].at;
                let share = match (&group.how, same) {
                    (_, true) => String::new(),
                    (How::Row, _) => format!(", {} of the row's width", share(at.w, around.w)),
                    _ => format!(", {} of the column's height", share(at.h, around.h)),
                };
                line(ix, share, &format!("{pad}  "), depth + 1, out);
            }
        }
    }

    /// Boxes that belong side by side, in reading order.
    fn groups(&self, own: &[usize]) -> Vec<Set> {
        let at = |ix: usize| self.shapes[ix].at;
        let mut left: Vec<usize> = own.to_vec();
        left.sort_by_key(|&ix| (at(ix).y, at(ix).x, ix));
        let mut groups = Vec::new();
        while let Some(&first) = left.first() {
            let set = self
                .grid(first, &left)
                .or_else(|| self.line(first, &left, true))
                .or_else(|| self.line(first, &left, false))
                .unwrap_or(Set { how: How::Alone, of: vec![first] });
            left.retain(|ix| !set.of.contains(ix));
            groups.push(set);
        }
        groups
    }

    /// Two or more rows of boxes of one size, with every place taken.
    fn grid(&self, first: usize, left: &[usize]) -> Option<Set> {
        let start = &self.shapes[first];
        let of: Vec<usize> = left
            .iter()
            .copied()
            .filter(|&ix| {
                let shape = &self.shapes[ix];
                shape.kind == start.kind && (shape.at.w, shape.at.h) == (start.at.w, start.at.h)
            })
            .collect();
        let places = |of: fn(Rect) -> i32, from: &[usize]| {
            let mut places: Vec<i32> = from.iter().map(|&ix| of(self.shapes[ix].at)).collect();
            places.sort_unstable();
            places.dedup();
            places
        };
        let (xs, ys) = (places(|at| at.x, &of), places(|at| at.y, &of));
        let apart = |places: &[i32], size: i32| places.windows(2).all(|pair| pair[1] - pair[0] >= size);
        let full = xs.len() >= 2 && ys.len() >= 2 && of.len() == xs.len() * ys.len();
        (full && apart(&xs, start.at.w) && apart(&ys, start.at.h))
            .then(|| Set { how: How::Grid { across: xs.len(), down: ys.len() }, of })
    }

    /// Boxes next to each other that share their top and height, or their left and width.
    fn line(&self, first: usize, left: &[usize], row: bool) -> Option<Set> {
        let side = |at: Rect| if row { (at.y, at.h, at.x, at.right()) } else { (at.x, at.w, at.y, at.bottom()) };
        // A gap this wide still reads as a neighbour.
        let near = if row { 6 } else { 2 };
        let own = side(self.shapes[first].at);
        let mut same: Vec<usize> = left
            .iter()
            .copied()
            .filter(|&ix| {
                let at = side(self.shapes[ix].at);
                (at.0, at.1) == (own.0, own.1) && (ix == first || at.2 >= own.3)
            })
            .collect();
        same.sort_by_key(|&ix| side(self.shapes[ix].at).2);
        let mut of = vec![first];
        let mut end = own.3;
        for ix in same.into_iter().filter(|&ix| ix != first) {
            let at = side(self.shapes[ix].at);
            if at.2 < end || at.2 - end > near {
                break;
            }
            of.push(ix);
            end = at.3;
        }
        let how = if row { How::Row } else { How::Column };
        (of.len() > 1).then_some(Set { how, of })
    }

    /// One line per box, for the file it is kept in.
    pub fn write(&self) -> String {
        let mut out = format!("page\t{}\t{}\n", self.cols, self.rows);
        for Shape { at, kind, name } in &self.shapes {
            let _ = writeln!(out, "{}\t{}\t{}\t{}\t{}\t{}", kind.word(), at.x, at.y, at.w, at.h, clean(name));
        }
        out
    }

    /// Reads what [`Self::write`] wrote. Lines that make no sense are left out.
    pub fn read(text: &str) -> Self {
        let mut sketch = Self::default();
        for line in text.lines() {
            let mut parts = line.splitn(6, '\t');
            let word = parts.next().unwrap_or("");
            let mut number = || parts.next().and_then(|part| part.trim().parse::<i32>().ok());
            if word == "page" {
                if let (Some(cols), Some(rows)) = (number(), number()) {
                    sketch = Self { shapes: sketch.shapes, ..Self::new(cols, rows) };
                }
                continue;
            }
            let Some(kind) = Kind::ALL.into_iter().find(|kind| kind.word() == word) else { continue };
            let (Some(x), Some(y), Some(w), Some(h)) = (number(), number(), number(), number()) else { continue };
            sketch.add(rect(x, y, w, h), kind, parts.next().unwrap_or(""));
        }
        sketch
    }
}

enum How {
    Alone,
    Grid { across: usize, down: usize },
    Row,
    Column,
}

struct Set {
    how: How,
    of: Vec<usize>,
}

/// A size in simple parts of the space: "1/3", "about all".
fn share(part: i32, whole: i32) -> String {
    const PARTS: [(i32, i32); 17] = [
        (1, 20),
        (1, 12),
        (1, 10),
        (1, 8),
        (1, 6),
        (1, 5),
        (1, 4),
        (1, 3),
        (2, 5),
        (1, 2),
        (3, 5),
        (2, 3),
        (3, 4),
        (4, 5),
        (7, 8),
        (9, 10),
        (1, 1),
    ];
    let own = part as f32 / whole.max(1) as f32;
    let off = |(top, bottom): (i32, i32)| (top as f32 / bottom as f32 - own).abs();
    let (top, bottom) = PARTS.into_iter().min_by(|a, b| off(*a).total_cmp(&off(*b))).unwrap_or((1, 1));
    if bottom == 1 { "about all".to_owned() } else { format!("{top}/{bottom}") }
}

/// Where a box lies in the space around it, and how much of it it takes.
fn placed(at: Rect, space: Rect, tall: bool) -> String {
    let (x, y) = ((at.x - space.x) as f32 / space.w as f32, (at.y - space.y) as f32 / space.h as f32);
    let (w, h) = (at.w as f32 / space.w as f32, at.h as f32 / space.h as f32);
    let (wide, high) = (w >= 0.9, h >= 0.88);
    let (width, height) = (share(at.w, space.w), share(at.h, space.h));
    let zone = |middle: f32| if middle < 0.4 { 0 } else { 1 + usize::from(middle > 0.6) };
    let (across, down) = (zone(x + w / 2.0), zone(y + h / 2.0));
    if wide && high {
        return "filling the whole space".to_owned();
    }
    if wide {
        let size = if tall { format!(", {height} of the height") } else { String::new() };
        let part = match (y < 0.1, y + h > 0.9) {
            (true, false) if h >= 0.6 => return format!("over the full width, the upper {height} of the height"),
            (false, true) if h >= 0.6 => return format!("over the full width, the lower {height} of the height"),
            _ => ["top", "middle", "bottom"][down],
        };
        return format!("across the {part}{size}");
    }
    if high && tall {
        let side = ["left side", "middle", "right side"][across];
        let part = ["left", "middle", "right"][across];
        if w >= 0.6 && across != 1 || w >= 0.6 && (x < 0.02 || x + w > 0.98) {
            let part = if x < 0.02 { "left" } else if x + w > 0.98 { "right" } else { part };
            return format!("over the full height, the {part} {width} of the width");
        }
        return format!("down the {side}, {width} of the width");
    }
    let place = match (down, across) {
        (0, 0) => "at the top left",
        (0, 1) => "at the top, in the middle",
        (0, _) => "at the top right",
        (1, 0) => "on the left side",
        (1, 1) => "in the middle",
        (1, _) => "on the right side",
        (_, 0) => "at the bottom left",
        (_, 1) => "at the bottom, in the middle",
        _ => "at the bottom right",
    };
    let size = if tall { format!(" and {height} of the height") } else { String::new() };
    format!("{place}, {width} of the width{size}")
}

/// Lines that leave a cell: up, down, left and right.
const UP: u8 = 1;
const DOWN: u8 = 2;
const LEFT: u8 = 4;
const RIGHT: u8 = 8;

#[derive(Clone, Copy, PartialEq)]
enum Cell {
    Line(u8),
    Char(char),
    /// The second half of a wide character.
    Taken,
}

struct Page {
    cols: i32,
    rows: i32,
    cells: Vec<Cell>,
}

/// Columns a character takes in a fixed-width font.
fn width(c: char) -> i32 {
    match u32::from(c) {
        0x300..=0x36F | 0x200B..=0x200F | 0x202A..=0x202E | 0x2060..=0x206F | 0xFE00..=0xFE0F | 0xFEFF => 0,
        0x1100..=0x115F
        | 0x2E80..=0xA4CF
        | 0xAC00..=0xD7A3
        | 0xF900..=0xFAFF
        | 0xFE30..=0xFE6F
        | 0xFF00..=0xFF60
        | 0xFFE0..=0xFFE6
        | 0x1F300..=0x1FAFF
        | 0x20000..=0x3FFFD => 2,
        _ => 1,
    }
}

fn columns(text: &str) -> i32 {
    text.chars().map(width).sum()
}

/// As much of a text as fits, ending in a mark when some is missing.
pub fn fit(text: &str, room: i32) -> String {
    if columns(text) <= room {
        return text.to_owned();
    }
    let mut out = String::new();
    let mut used = 1;
    for c in text.chars() {
        used += width(c);
        if used > room {
            break;
        }
        out.push(c);
    }
    if room > 0 { out.trim_end().to_owned() + "…" } else { String::new() }
}

impl Page {
    fn new(cols: i32, rows: i32) -> Self {
        Self { cols, rows, cells: vec![Cell::Char(' '); (cols * rows) as usize] }
    }

    fn ix(&self, x: i32, y: i32) -> usize {
        (y * self.cols + x) as usize
    }

    fn put(&mut self, x: i32, y: i32, cell: Cell) {
        if x < 0 || y < 0 || x >= self.cols || y >= self.rows {
            return;
        }
        let ix = self.ix(x, y);
        // Half of a wide character cannot stay behind.
        if self.cells[ix] == Cell::Taken && x > 0 {
            self.cells[ix - 1] = Cell::Char(' ');
        }
        if x + 1 < self.cols && self.cells[ix + 1] == Cell::Taken && cell != Cell::Taken {
            self.cells[ix + 1] = Cell::Char(' ');
        }
        self.cells[ix] = cell;
    }

    fn clear(&mut self, at: Rect) {
        for y in at.y..at.bottom() {
            for x in at.x..at.right() {
                self.put(x, y, Cell::Char(' '));
            }
        }
    }

    /// A border. Where it runs along a line that is there already, the two join.
    fn frame(&mut self, at: Rect) {
        let (right, bottom) = (at.right() - 1, at.bottom() - 1);
        self.clear(rect(at.x + 1, at.y + 1, at.w - 2, at.h - 2));
        for x in at.x..=right {
            let along = if x > at.x { LEFT } else { 0 } | if x < right { RIGHT } else { 0 };
            self.join(x, at.y, along | if x == at.x || x == right { DOWN } else { 0 });
            self.join(x, bottom, along | if x == at.x || x == right { UP } else { 0 });
        }
        for y in at.y + 1..bottom {
            self.join(at.x, y, UP | DOWN);
            self.join(right, y, UP | DOWN);
        }
    }

    fn join(&mut self, x: i32, y: i32, lines: u8) {
        let own = match self.cells[self.ix(x, y)] {
            Cell::Line(own) => own,
            _ => 0,
        };
        self.put(x, y, Cell::Line(own | lines));
    }

    fn write(&mut self, x: i32, y: i32, text: &str) {
        let mut x = x;
        for c in text.chars() {
            let wide = width(c);
            if wide == 0 {
                continue;
            }
            self.put(x, y, Cell::Char(c));
            if wide == 2 {
                self.put(x + 1, y, Cell::Taken);
            }
            x += wide;
        }
    }

    fn centred(&mut self, at: Rect, y: i32, text: &str) {
        let text = fit(text, at.w);
        self.write(at.x + (at.w - columns(&text)) / 2, y, &text);
    }

    fn shape(&mut self, at: Rect, kind: Kind, label: &str) {
        let inner = rect(at.x + 1, at.y + 1, at.w - 2, at.h - 2);
        if kind == Kind::Text {
            self.clear(at);
            return self.wrapped(at, label);
        }
        if at.h == 1 {
            self.clear(at);
            self.write(at.x, at.y, "[");
            self.write(at.right() - 1, at.y, "]");
            if kind == Kind::Input {
                let label = fit(label, inner.w);
                self.write(inner.x, at.y, &label);
                let rest = inner.w - columns(&label);
                return self.write(inner.right() - rest, at.y, &"_".repeat(rest.max(0) as usize));
            }
            return self.centred(inner, at.y, label);
        }
        self.frame(at);
        let middle = inner.y + inner.h / 2;
        match kind {
            Kind::Button if inner.h > 0 => self.centred(inner, middle, label),
            Kind::Input if inner.h > 0 => {
                let label = fit(label, inner.w - 2);
                self.write(inner.x + 1, inner.y, &label);
                let rest = (inner.w - 3 - columns(&label)).max(0);
                self.write(inner.x + 2 + columns(&label), inner.y, &"_".repeat(rest as usize));
            }
            Kind::Picture if inner.h > 0 => self.centred(inner, middle, &format!("({label})")),
            _ => {
                let label = fit(label, at.w - 4);
                if !label.is_empty() {
                    self.write(at.x + 1, at.y, &format!(" {label} "));
                }
            }
        }
        if kind == Kind::List && inner.w > 3 {
            for y in inner.y..inner.bottom() {
                self.write(inner.x + 1, y, "•");
                self.write(inner.x + 3, y, &".".repeat((inner.w - 4).max(0) as usize));
            }
        }
    }

    /// A text over as many lines as its box has.
    fn wrapped(&mut self, at: Rect, text: &str) {
        let mut lines: Vec<String> = vec![String::new()];
        for word in text.split(' ') {
            let last = lines.len() - 1;
            if lines[last].is_empty() {
                lines[last] = word.to_owned();
            } else if columns(&lines[last]) + 1 + columns(word) <= at.w {
                lines[last] = format!("{} {word}", lines[last]);
            } else {
                lines.push(word.to_owned());
            }
        }
        if lines.len() > at.h as usize {
            let rest = lines.split_off(at.h as usize - 1).join(" ");
            lines.push(rest);
        }
        for (y, line) in lines.iter().enumerate() {
            self.write(at.x, at.y + y as i32, &fit(line, at.w));
        }
    }

    fn text(&self) -> String {
        let mut out = String::new();
        for row in self.cells.chunks(self.cols as usize) {
            let line: String = row
                .iter()
                .filter_map(|cell| match cell {
                    Cell::Char(c) => Some(*c),
                    Cell::Line(lines) => Some(stroke(*lines)),
                    Cell::Taken => None,
                })
                .collect();
            out.push_str(line.trim_end());
            out.push('\n');
        }
        out.pop();
        out
    }
}

fn stroke(lines: u8) -> char {
    const DOWN_RIGHT: u8 = DOWN | RIGHT;
    const DOWN_LEFT: u8 = DOWN | LEFT;
    const UP_RIGHT: u8 = UP | RIGHT;
    const UP_LEFT: u8 = UP | LEFT;
    const TEE_RIGHT: u8 = UP | DOWN | RIGHT;
    const TEE_LEFT: u8 = UP | DOWN | LEFT;
    const TEE_DOWN: u8 = LEFT | RIGHT | DOWN;
    const TEE_UP: u8 = LEFT | RIGHT | UP;
    match lines {
        DOWN_RIGHT => '┌',
        DOWN_LEFT => '┐',
        UP_RIGHT => '└',
        UP_LEFT => '┘',
        TEE_RIGHT => '├',
        TEE_LEFT => '┤',
        TEE_DOWN => '┬',
        TEE_UP => '┴',
        15 => '┼',
        _ if lines & (LEFT | RIGHT) == 0 => '│',
        _ => '─',
    }
}

/// Layouts to start from.
pub fn starts() -> [(&'static str, Sketch); 4] {
    use Kind::{Area, Button, Input, List, Picture, Text};
    [
        (
            "Page with sidebar",
            Sketch::new(64, 20)
                .with(0, 0, 64, 3, Area, "Header")
                .with(2, 1, 14, 1, Text, "Product name")
                .with(42, 1, 20, 1, Input, "Search")
                .with(0, 3, 16, 17, Area, "Sidebar")
                .with(2, 5, 12, 6, List, "Pages")
                .with(16, 3, 48, 17, Area, "Content")
                .with(19, 5, 26, 1, Text, "Page title")
                .with(48, 5, 13, 1, Button, "New")
                .with(19, 7, 42, 11, List, "Items"),
        ),
        (
            "Dialog",
            Sketch::new(64, 20)
                .with(12, 3, 40, 14, Area, "Dialog")
                .with(15, 5, 34, 1, Text, "Title")
                .with(15, 7, 34, 2, Text, "One sentence that says what happens next.")
                .with(15, 10, 34, 1, Input, "Name")
                .with(25, 14, 11, 1, Button, "Cancel")
                .with(38, 14, 11, 1, Button, "Save"),
        ),
        (
            "Card grid",
            Sketch::new(64, 20)
                .with(2, 1, 24, 1, Text, "Page title")
                .with(42, 1, 20, 1, Input, "Search")
                .with(2, 3, 18, 8, Area, "Card 1")
                .with(23, 3, 18, 8, Area, "Card 2")
                .with(44, 3, 18, 8, Area, "Card 3")
                .with(2, 12, 18, 8, Area, "Card 4")
                .with(23, 12, 18, 8, Area, "Card 5")
                .with(44, 12, 18, 8, Area, "Card 6"),
        ),
        (
            "Phone screen",
            Sketch::new(32, 28)
                .with(0, 0, 32, 3, Area, "Top bar")
                .with(2, 1, 6, 1, Button, "Back")
                .with(11, 1, 12, 1, Text, "Screen name")
                .with(2, 4, 28, 8, Picture, "Cover")
                .with(2, 13, 28, 9, List, "Entries")
                .with(0, 25, 32, 3, Area, "Tab bar")
                .with(1, 26, 9, 1, Button, "Home")
                .with(12, 26, 8, 1, Button, "Search")
                .with(22, 26, 9, 1, Button, "Profile"),
        ),
    ]
}

/// What was there before each change, so it can be taken back.
#[derive(Clone, Debug, Default)]
pub struct History {
    past: Vec<Sketch>,
    future: Vec<Sketch>,
}

const STEPS: usize = 200;

impl History {
    /// Call with the sketch as it was before a change.
    pub fn record(&mut self, before: Sketch) {
        self.future.clear();
        self.past.push(before);
        if self.past.len() > STEPS {
            self.past.remove(0);
        }
    }

    pub fn can_undo(&self) -> bool {
        !self.past.is_empty()
    }

    pub fn can_redo(&self) -> bool {
        !self.future.is_empty()
    }

    pub fn undo(&mut self, now: &mut Sketch) -> bool {
        let Some(before) = self.past.pop() else { return false };
        self.future.push(std::mem::replace(now, before));
        true
    }

    pub fn redo(&mut self, now: &mut Sketch) -> bool {
        let Some(after) = self.future.pop() else { return false };
        self.past.push(std::mem::replace(now, after));
        true
    }
}
