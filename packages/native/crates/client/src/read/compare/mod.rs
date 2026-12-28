//! A change with the noise named: which lines only moved, which only differ in spacing, and what
//! is left to read.

mod moves;
mod rows;
mod words;

use std::collections::HashMap;
use std::ops::Range;

pub use rows::{Fold, Row, Shown, View, What, find, rows, wrap};
pub use words::{Spacing, marks};

use crate::change::{ChangeLine, FileChange, LineKind};
use words::{Bag, blank, common};

/// Below this share of common words two lines are not shown as one edited line.
const ALIKE: f32 = 0.5;
/// Above this many comparisons a group of lines is only paired where lines are equal.
const PAIR_WORK: usize = 40_000;

/// A line of the change: file, hunk and line, counted from zero.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct At {
    pub file: usize,
    pub hunk: usize,
    pub line: usize,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Class {
    #[default]
    Context,
    /// Has to be read.
    Edit,
    /// Is the same somewhere else in the change.
    Moved,
    /// Differs from its pair only in spacing, or is an empty line.
    Spacing,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Reading {
    pub class: Class,
    /// The line this one became or was. For moved code it is in another place.
    pub pair: Option<At>,
    /// The moved block this line belongs to, also when the line was edited on the way.
    pub block: Option<usize>,
}

/// One side of a moved block: one-based lines of the old or the new file.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Span {
    pub file: usize,
    pub start: u32,
    pub end: u32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Block {
    pub from: Span,
    pub to: Span,
    /// Lines that are the same on both sides.
    pub same: usize,
    /// Lines of either side that changed on the way.
    pub edited: usize,
}

/// Changed lines, added and removed ones together.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Count {
    pub changed: usize,
    pub read: usize,
    pub moved: usize,
    pub spacing: usize,
}

impl Count {
    fn add(&mut self, class: Class) {
        let part = match class {
            Class::Context => return,
            Class::Edit => &mut self.read,
            Class::Moved => &mut self.moved,
            Class::Spacing => &mut self.spacing,
        };
        *part += 1;
        self.changed += 1;
    }

    /// "128 changed lines, 61 to read: 12 only moved, 55 only spacing".
    pub fn sentence(&self) -> String {
        let lines = if self.changed == 1 { "line" } else { "lines" };
        if self.changed == 0 {
            return "No changed lines".into();
        }
        let left = match self.read {
            0 => "nothing left to read".to_owned(),
            read if read == self.changed => return format!("{} changed {lines}, all to read", self.changed),
            read => format!("{read} to read"),
        };
        format!("{} changed {lines}, {left}: {}", self.changed, self.noise())
    }

    /// "12 only moved, 55 only spacing", with the parts that are there.
    pub fn noise(&self) -> String {
        let parts = [(self.moved, "only moved"), (self.spacing, "only spacing")];
        let parts: Vec<String> =
            parts.iter().filter(|part| part.0 > 0).map(|(count, what)| format!("{count} {what}")).collect();
        parts.join(", ")
    }
}

/// What the lines of a change are, in the shape of the change.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Analysis {
    lines: Vec<Vec<Vec<Reading>>>,
    pub blocks: Vec<Block>,
    pub files: Vec<Count>,
    pub total: Count,
}

impl Analysis {
    pub fn at(&self, at: At) -> Reading {
        let line = self.lines.get(at.file).and_then(|file| file.get(at.hunk)).and_then(|hunk| hunk.get(at.line));
        line.copied().unwrap_or_default()
    }

    /// Files with the most left to read first. Files without any lines to count come before finished ones.
    pub fn order(&self, files: &[FileChange]) -> Vec<usize> {
        let mut order: Vec<usize> = (0..files.len().min(self.files.len())).collect();
        order.sort_by_key(|&ix| {
            let (count, file) = (self.files[ix], &files[ix]);
            (std::cmp::Reverse(count.read), !file.binary, file.path.clone())
        });
        order
    }
}

/// The text of a line of the change.
pub fn line(files: &[FileChange], at: At) -> Option<&ChangeLine> {
    files.get(at.file)?.hunks.get(at.hunk)?.lines.get(at.line)
}

/// The changed lines that stand together, without context between them.
#[derive(Clone, Debug, Default)]
struct Group {
    old: Vec<At>,
    new: Vec<At>,
}

fn groups(files: &[FileChange]) -> Vec<Group> {
    let mut groups = Vec::new();
    for (file, change) in files.iter().enumerate() {
        for (hunk, lines) in change.hunks.iter().enumerate() {
            let mut group = Group::default();
            for (ix, line) in lines.lines.iter().enumerate() {
                let at = At { file, hunk, line: ix };
                match line.kind {
                    LineKind::Removed => group.old.push(at),
                    LineKind::Added => group.new.push(at),
                    LineKind::Context if group.old.is_empty() && group.new.is_empty() => {}
                    LineKind::Context => groups.push(std::mem::take(&mut group)),
                }
            }
            if !group.old.is_empty() || !group.new.is_empty() {
                groups.push(group);
            }
        }
    }
    groups
}

/// Gives equal texts equal numbers, so lines compare in one step.
#[derive(Default)]
struct Names(HashMap<String, u32>);

impl Names {
    fn of(&mut self, text: String) -> u32 {
        let next = self.0.len() as u32;
        *self.0.entry(text).or_insert(next)
    }
}

struct Reader<'a> {
    files: &'a [FileChange],
    found: Analysis,
}

impl Reader<'_> {
    fn text(&self, at: At) -> &str {
        line(self.files, at).map_or("", |line| line.text.as_str())
    }

    fn set(&mut self, at: At, reading: Reading) {
        let line = self.found.lines.get_mut(at.file).and_then(|file| file.get_mut(at.hunk));
        if let Some(line) = line.and_then(|hunk| hunk.get_mut(at.line)) {
            *line = reading;
        }
    }

    fn pair(&mut self, old: At, new: At, class: Class, block: Option<usize>) {
        self.set(old, Reading { class, pair: Some(new), block });
        self.set(new, Reading { class, pair: Some(old), block });
    }

    fn spacing(&self, at: At) -> Spacing {
        Spacing::of(self.files.get(at.file).map_or("", |file| &file.path))
    }

    /// Whether both lines say the same apart from spacing.
    fn same_form(&self, old: At, new: At) -> bool {
        let spacing = self.spacing(new);
        spacing.form(self.text(old)) == spacing.form(self.text(new))
    }
}

/// Reads a whole change. Slow for big ones, so call it away from the interface.
pub fn analyze(files: &[FileChange]) -> Analysis {
    let lines = files
        .iter()
        .map(|file| file.hunks.iter().map(|hunk| vec![Reading::default(); hunk.lines.len()]).collect())
        .collect();
    let mut reader = Reader { files, found: Analysis { lines, ..Default::default() } };
    let groups = groups(files);
    let anchored: Vec<Vec<(usize, usize)>> = groups.iter().map(|group| respaced(&mut reader, group)).collect();
    moves::find(&mut reader, &groups);
    for (group, anchors) in groups.iter().zip(&anchored) {
        pair_rest(&mut reader, group, anchors);
    }
    let mut found = reader.found;
    for file in &found.lines {
        let mut count = Count::default();
        file.iter().flatten().for_each(|line| count.add(line.class));
        found.total.changed += count.changed;
        found.total.read += count.read;
        found.total.moved += count.moved;
        found.total.spacing += count.spacing;
        found.files.push(count);
    }
    found
}

/// Whether a line says enough on its own to be recognised elsewhere. A lone bracket does not.
fn telling(line: &str) -> bool {
    line.chars().filter(|c| c.is_alphanumeric()).count() >= 4
}

/// Pairs lines in one place that differ only in spacing. Done before looking for moves, so code
/// that was only indented is not called moved.
fn respaced(reader: &mut Reader, group: &Group) -> Vec<(usize, usize)> {
    if group.old.is_empty() || group.new.is_empty() {
        return Vec::new();
    }
    let mut names = Names::default();
    let mut form = |at: &At| names.of(reader.spacing(*at).form(reader.text(*at)));
    let old: Vec<u32> = group.old.iter().map(&mut form).collect();
    let new: Vec<u32> = group.new.iter().map(&mut form).collect();
    let pairs = align(&old, &new);
    let mut kept = Vec::new();
    for run in pairs.chunk_by(|a, b| a.0 + 1 == b.0 && a.1 + 1 == b.1) {
        // Brackets that happen to line up could belong to code that moved.
        if run.iter().any(|&(old, _)| telling(reader.text(group.old[old]))) {
            kept.extend_from_slice(run);
        }
    }
    for &(old, new) in &kept {
        reader.pair(group.old[old], group.new[new], Class::Spacing, None);
    }
    kept
}

/// Equal lines in order. Lines that stand on both sides exactly once split a long list first.
fn align(old: &[u32], new: &[u32]) -> Vec<(usize, usize)> {
    let mut seen: HashMap<u32, (usize, usize, usize, usize)> = HashMap::new();
    for (ix, name) in old.iter().enumerate() {
        let entry = seen.entry(*name).or_default();
        (entry.0, entry.1) = (entry.0 + 1, ix);
    }
    for (ix, name) in new.iter().enumerate() {
        let entry = seen.entry(*name).or_default();
        (entry.2, entry.3) = (entry.2 + 1, ix);
    }
    let mut once: Vec<(usize, usize)> =
        seen.values().filter(|found| found.0 == 1 && found.2 == 1).map(|found| (found.1, found.3)).collect();
    once.sort_unstable();
    let anchors = rising(&once);
    let mut pairs = Vec::new();
    let (mut from_old, mut from_new) = (0, 0);
    for (a, b) in anchors.into_iter().chain([(old.len(), new.len())]) {
        let middle = common(&old[from_old..a], &new[from_new..b]);
        pairs.extend(middle.into_iter().map(|(x, y)| (from_old + x, from_new + y)));
        if a < old.len() && b < new.len() {
            pairs.push((a, b));
        }
        (from_old, from_new) = (a + 1, b + 1);
    }
    pairs
}

/// The longest part of the pairs whose second numbers rise too.
fn rising(pairs: &[(usize, usize)]) -> Vec<(usize, usize)> {
    // The last pair of the best run of each length, and the pair before each pair.
    let mut ends: Vec<usize> = Vec::new();
    let mut before: Vec<Option<usize>> = Vec::with_capacity(pairs.len());
    for (ix, pair) in pairs.iter().enumerate() {
        let at = ends.partition_point(|&end| pairs[end].1 < pair.1);
        before.push(at.checked_sub(1).map(|at| ends[at]));
        if at == ends.len() {
            ends.push(ix);
        } else {
            ends[at] = ix;
        }
    }
    let mut run = Vec::with_capacity(ends.len());
    let mut next = ends.last().copied();
    while let Some(ix) = next {
        run.push(pairs[ix]);
        next = before[ix];
    }
    run.reverse();
    run
}

/// Pairs what is neither moved nor respaced yet, between the lines that are already paired.
fn pair_rest(reader: &mut Reader, group: &Group, anchors: &[(usize, usize)]) {
    let (mut from_old, mut from_new) = (0, 0);
    for &(a, b) in anchors.iter().chain([&(group.old.len(), group.new.len())]) {
        pair_part(reader, &group.old[from_old..a], &group.new[from_new..b]);
        (from_old, from_new) = (a + 1, b + 1);
    }
}

fn pair_part(reader: &mut Reader, old: &[At], new: &[At]) {
    let mut open = |lines: &[At]| -> Vec<At> {
        let mut open = Vec::new();
        for &at in lines {
            if reader.found.at(at).class != Class::Context {
                continue;
            }
            let empty = blank(reader.text(at));
            reader.set(at, Reading { class: if empty { Class::Spacing } else { Class::Edit }, ..Default::default() });
            if !empty {
                open.push(at);
            }
        }
        open
    };
    let (old, new) = (open(old), open(new));
    if old.is_empty() || new.is_empty() {
        return;
    }
    for (a, b) in matched(reader, &old, &new) {
        let class = if reader.same_form(old[a], new[b]) { Class::Spacing } else { Class::Edit };
        reader.pair(old[a], new[b], class, None);
    }
}

/// The pairs, in order, whose lines have the most in common.
fn matched(reader: &Reader, old: &[At], new: &[At]) -> Vec<(usize, usize)> {
    if old.len().saturating_mul(new.len()) > PAIR_WORK {
        let mut names = Names::default();
        let mut form = |at: &At| names.of(reader.spacing(*at).form(reader.text(*at)));
        let old: Vec<u32> = old.iter().map(&mut form).collect();
        let new: Vec<u32> = new.iter().map(&mut form).collect();
        return align(&old, &new);
    }
    let bags = |lines: &[At]| -> Vec<Bag> { lines.iter().map(|&at| Bag::of(reader.text(at))).collect() };
    let (a, b) = (bags(old), bags(new));
    let wide = b.len() + 1;
    let mut best = vec![0f32; (a.len() + 1) * wide];
    let score = |i: usize, j: usize| Some(a[i].alike(&b[j])).filter(|&alike| alike >= ALIKE);
    for i in (0..a.len()).rev() {
        for j in (0..b.len()).rev() {
            let skip = best[(i + 1) * wide + j].max(best[i * wide + j + 1]);
            let take = score(i, j).map_or(0.0, |alike| alike + best[(i + 1) * wide + j + 1]);
            best[i * wide + j] = skip.max(take);
        }
    }
    let mut pairs = Vec::new();
    let (mut i, mut j) = (0, 0);
    while i < a.len() && j < b.len() {
        let here = best[i * wide + j];
        if score(i, j).is_some_and(|alike| alike + best[(i + 1) * wide + j + 1] >= here) {
            pairs.push((i, j));
            (i, j) = (i + 1, j + 1);
        } else if best[(i + 1) * wide + j] >= here {
            i += 1;
        } else {
            j += 1;
        }
    }
    pairs
}

/// The changed words of a line, against its pair.
pub fn changed_words(files: &[FileChange], found: &Analysis, at: At) -> Vec<Range<usize>> {
    let Some(here) = line(files, at) else { return Vec::new() };
    let Some(there) = found.at(at).pair.and_then(|pair| line(files, pair)) else { return Vec::new() };
    if here.kind == LineKind::Removed {
        return marks(&here.text, &there.text).0;
    }
    marks(&there.text, &here.text).1
}
