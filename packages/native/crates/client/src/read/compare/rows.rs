//! A file of the change as rows to draw, in one column or two, with the noise folded away.

use std::collections::HashSet;
use std::ops::Range;

use super::{Analysis, At, Class, Reading};
use crate::change::{ChangeHunk, FileChange, LineKind};

/// How the reader wants to see a file.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct View {
    /// Old and new side by side.
    pub split: bool,
    pub hide_moved: bool,
    pub hide_spacing: bool,
}

/// The hunk and line a fold starts at. Stays the same while the file does.
pub type Fold = (usize, usize);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum What {
    /// The block was here and is now somewhere else.
    Gone(usize),
    /// The block came from somewhere else.
    Came(usize),
    Spacing,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Row {
    Hunk(usize),
    /// Names what follows. With `open` set it can be opened and closed.
    Head {
        what: What,
        lines: usize,
        fold: Fold,
        open: Option<bool>,
    },
    /// A line across the whole width.
    One {
        hunk: usize,
        line: usize,
    },
    /// The old line and the new line next to each other.
    Two {
        hunk: usize,
        old: Option<usize>,
        new: Option<usize>,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Kind {
    Edit,
    Spacing,
    Gone(usize),
    Came(usize),
}

/// A row of changed lines before it is known how to draw them.
#[derive(Clone, Copy, Debug)]
struct Op {
    old: Option<usize>,
    new: Option<usize>,
    kind: Kind,
}

impl Op {
    fn first(&self) -> usize {
        self.old.or(self.new).unwrap_or(0)
    }

    fn lines(&self) -> usize {
        usize::from(self.old.is_some()) + usize::from(self.new.is_some())
    }
}

/// The rows of one file. `opened` holds the folds the reader opened.
pub fn rows(change: &FileChange, found: &Analysis, file: usize, view: View, opened: &HashSet<Fold>) -> Vec<Row> {
    let mut rows = Vec::new();
    for (ix, hunk) in change.hunks.iter().enumerate() {
        rows.push(Row::Hunk(ix));
        let place = Place { hunk, ix, file, found, view, opened };
        let mut start = 0;
        while start < hunk.lines.len() {
            if hunk.lines[start].kind == LineKind::Context {
                rows.push(match view.split {
                    true => Row::Two { hunk: ix, old: Some(start), new: Some(start) },
                    false => Row::One { hunk: ix, line: start },
                });
                start += 1;
                continue;
            }
            let len = hunk.lines[start..].iter().take_while(|line| line.kind != LineKind::Context).count();
            place.group(start..start + len, &mut rows);
            start += len;
        }
    }
    rows
}

struct Place<'a> {
    hunk: &'a ChangeHunk,
    ix: usize,
    file: usize,
    found: &'a Analysis,
    view: View,
    opened: &'a HashSet<Fold>,
}

impl Place<'_> {
    fn reading(&self, line: usize) -> Reading {
        self.found.at(At { file: self.file, hunk: self.ix, line })
    }

    fn kind(&self, line: usize) -> Kind {
        let reading = self.reading(line);
        match (reading.block, self.hunk.lines[line].kind) {
            (Some(block), LineKind::Removed) => Kind::Gone(block),
            (Some(block), _) => Kind::Came(block),
            _ if reading.class == Class::Spacing => Kind::Spacing,
            _ => Kind::Edit,
        }
    }

    /// The line this one is drawn next to.
    fn partner(&self, line: usize, group: &Range<usize>) -> Option<usize> {
        let reading = self.reading(line);
        let pair = reading.pair.filter(|_| reading.block.is_none())?;
        (pair.file == self.file && pair.hunk == self.ix && group.contains(&pair.line)).then_some(pair.line)
    }

    fn group(&self, group: Range<usize>, rows: &mut Vec<Row>) {
        let side = |kind| group.clone().filter(|&line| self.hunk.lines[line].kind == kind).collect::<Vec<usize>>();
        let (old, new) = (side(LineKind::Removed), side(LineKind::Added));
        let mut ops: Vec<Op> = Vec::new();
        let (mut i, mut j) = (0, 0);
        for (at, &line) in old.iter().enumerate() {
            let Some(partner) = self.partner(line, &group) else { continue };
            let Some(to) = new.iter().position(|&line| line == partner).filter(|&to| to >= j) else { continue };
            self.alone(&old[i..at], &new[j..to], &mut ops);
            ops.push(Op { old: Some(line), new: Some(partner), kind: self.kind(line) });
            (i, j) = (at + 1, to + 1);
        }
        self.alone(&old[i..], &new[j..], &mut ops);
        self.absorb_empty(&mut ops);
        for part in ops.chunk_by(|a, b| a.kind == b.kind) {
            self.part(part, rows);
        }
    }

    /// Lines without a partner. Edits stand next to each other to save room, moved blocks stand alone.
    fn alone(&self, old: &[usize], new: &[usize], ops: &mut Vec<Op>) {
        let parts = |lines: &[usize]| -> Vec<(Kind, Vec<usize>)> {
            lines
                .chunk_by(|&a, &b| self.kind(a) == self.kind(b))
                .map(|part| (self.kind(part[0]), part.to_vec()))
                .collect()
        };
        let (mut old, mut new) = (parts(old).into_iter().peekable(), parts(new).into_iter().peekable());
        loop {
            while let Some((kind, lines)) = old.next_if(|part| part.0 != Kind::Edit) {
                ops.extend(lines.into_iter().map(|line| Op { old: Some(line), new: None, kind }));
            }
            while let Some((kind, lines)) = new.next_if(|part| part.0 != Kind::Edit) {
                ops.extend(lines.into_iter().map(|line| Op { old: None, new: Some(line), kind }));
            }
            let (a, b) = (old.next().map(|part| part.1), new.next().map(|part| part.1));
            if a.is_none() && b.is_none() {
                return;
            }
            let (a, b) = (a.unwrap_or_default(), b.unwrap_or_default());
            ops.extend((0..a.len().max(b.len())).map(|ix| Op {
                old: a.get(ix).copied(),
                new: b.get(ix).copied(),
                kind: Kind::Edit,
            }));
        }
    }

    /// An empty line goes with what stands before it, so it does not cut a piece of code in two.
    fn absorb_empty(&self, ops: &mut [Op]) {
        let empty = |op: &Op| op.kind == Kind::Spacing && op.lines() == 1;
        for ix in 1..ops.len() {
            if empty(&ops[ix]) {
                ops[ix].kind = ops[ix - 1].kind;
            }
        }
        if let Some(after) = ops.iter().position(|op| op.kind != Kind::Spacing)
            && ops[..after].iter().all(|op| op.lines() == 1)
        {
            let kind = ops[after].kind;
            ops[..after].iter_mut().for_each(|op| op.kind = kind);
        }
    }

    fn part(&self, part: &[Op], rows: &mut Vec<Row>) {
        let (what, hide) = match part[0].kind {
            Kind::Edit => return self.lines(part, rows),
            Kind::Spacing if !self.view.hide_spacing => return self.lines(part, rows),
            Kind::Spacing => (What::Spacing, true),
            Kind::Gone(block) => (What::Gone(block), self.view.hide_moved),
            Kind::Came(block) => (What::Came(block), self.view.hide_moved),
        };
        if !hide {
            let lines = part.iter().map(Op::lines).sum();
            rows.push(Row::Head { what, lines, fold: (self.ix, part[0].first()), open: None });
            return self.lines(part, rows);
        }
        let edited = |op: &Op| [op.old, op.new].iter().flatten().any(|&line| self.reading(line).class == Class::Edit);
        for piece in part.chunk_by(|a, b| edited(a) == edited(b)) {
            // What changed on the way still has to be read.
            if edited(&piece[0]) {
                self.lines(piece, rows);
                continue;
            }
            let fold = (self.ix, piece[0].first());
            let open = self.opened.contains(&fold);
            rows.push(Row::Head { what, lines: piece.iter().map(Op::lines).sum(), fold, open: Some(open) });
            if open {
                self.lines(piece, rows);
            }
        }
    }

    fn lines(&self, ops: &[Op], rows: &mut Vec<Row>) {
        let hunk = self.ix;
        if self.view.split {
            rows.extend(ops.iter().map(|op| Row::Two { hunk, old: op.old, new: op.new }));
            return;
        }
        rows.extend(ops.iter().filter_map(|op| op.old).map(|line| Row::One { hunk, line }));
        rows.extend(ops.iter().filter_map(|op| op.new).map(|line| Row::One { hunk, line }));
    }
}

/// The row that shows a one-based line of the old or the new file, or the closest one before it.
pub fn find(change: &FileChange, rows: &[Row], old: bool, number: u32) -> Option<usize> {
    let line_of = |hunk: usize, line: usize| {
        let line = change.hunks.get(hunk)?.lines.get(line)?;
        if old { line.old } else { line.new }
    };
    let mut best = None;
    for (ix, row) in rows.iter().enumerate() {
        let here = match *row {
            Row::One { hunk, line } => line_of(hunk, line),
            Row::Two { hunk, old: a, new: b } => (if old { a } else { b }).and_then(|line| line_of(hunk, line)),
            // A closed fold stands for its first line.
            Row::Head { fold, open: Some(false), .. } => line_of(fold.0, fold.1),
            _ => None,
        };
        let Some(here) = here else { continue };
        if here == number {
            return Some(ix);
        }
        if here < number {
            best = Some(ix);
        }
    }
    best
}

/// Longer lines are cut, so one line of a generated file cannot fill the view.
const LONGEST: usize = 2_000;
const TAB: usize = 4;

/// A line as it is drawn: tabs as spaces, and cut when it is very long.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Shown {
    pub text: String,
    /// Where each tab was, and how many bytes it gained.
    tabs: Vec<(usize, usize)>,
    /// Characters left out at the end.
    pub cut: usize,
}

impl Shown {
    pub fn of(line: &str) -> Self {
        let mut shown = Shown { text: String::with_capacity(line.len()), tabs: Vec::new(), cut: 0 };
        let mut column = 0;
        for (count, (at, c)) in line.char_indices().enumerate() {
            if count == LONGEST {
                shown.cut = line[at..].chars().count();
                break;
            }
            if c != '\t' {
                // Other control characters have no width and could break the line.
                shown.text.push(if c.is_control() && c.len_utf8() == 1 { ' ' } else { c });
                column += 1;
                continue;
            }
            let wide = TAB - column % TAB;
            shown.text.extend(std::iter::repeat_n(' ', wide));
            shown.tabs.push((at, wide - 1));
            column += wide;
        }
        shown
    }

    /// Where a range of the real line is in the drawn one.
    pub fn range(&self, range: &Range<usize>) -> Range<usize> {
        let place = |at: usize| {
            let gained: usize = self.tabs.iter().take_while(|tab| tab.0 < at).map(|tab| tab.1).sum();
            (at + gained).min(self.text.len())
        };
        place(range.start)..place(range.end)
    }
}

/// Cuts a drawn line into pieces of at most `columns` characters, between words where it can.
pub fn wrap(text: &str, columns: usize) -> Vec<Range<usize>> {
    let columns = columns.max(8);
    let mut pieces = Vec::new();
    let mut start = 0;
    let mut used = 0;
    // The last place to break at, and how much of the piece stands before it.
    let mut gap: Option<(usize, usize)> = None;
    for (at, c) in text.char_indices() {
        // East Asian characters take two columns in a mono font.
        let wide = if ('\u{1100}'..='\u{ffdc}').contains(&c) && !('\u{2000}'..'\u{2e80}').contains(&c) { 2 } else { 1 };
        if used + wide > columns {
            let (end, before) = gap.filter(|gap| gap.1 * 2 > columns).unwrap_or((at, used));
            pieces.push(start..end);
            start = end;
            used -= before;
            gap = None;
        }
        used += wide;
        if matches!(c, ' ' | ',' | ';' | '(' | '{' | '/' | '.') {
            gap = Some((at + c.len_utf8(), used));
        }
    }
    pieces.push(start..text.len());
    pieces
}
