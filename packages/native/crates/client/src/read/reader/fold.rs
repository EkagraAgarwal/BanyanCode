//! Which lines can be folded away.

use std::collections::{BTreeMap, HashSet};

use super::scan::{Family, Scan};

/// A block that can close. Lines are counted from zero. The first line stays, `start + 1..=end` go.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Fold {
    pub start: u32,
    pub end: u32,
}

pub fn folds(text: &str, family: Family) -> Vec<Fold> {
    find(&Scan::new(text, family), text, family)
}

pub(super) fn find(scan: &Scan, text: &str, family: Family) -> Vec<Fold> {
    let mut found: BTreeMap<usize, usize> = BTreeMap::new();
    let mut add = |start: usize, end: usize| {
        if end > start {
            let known = found.entry(start).or_insert(end);
            *known = end.max(*known);
        }
    };
    for &(open, close) in &scan.pairs {
        // The line with the closing bracket stays in sight.
        add(scan.line(open), scan.line(close).saturating_sub(1));
    }
    for &(from, to) in &scan.comments {
        add(scan.line(from), scan.line(to.saturating_sub(1)));
    }
    if family.indents() {
        let indents = scan.indents();
        // A bracket that spans lines has decided its own fold, and the block below it goes on.
        for (start, end) in blocks(&indents) {
            add(start, end);
        }
    }
    if family == Family::Markdown {
        let (headings, fences) = sections(text);
        for (start, end) in headings.iter().map(|heading| (heading.line, heading.end)).chain(fences) {
            add(start, end);
        }
    }
    found.into_iter().map(|(start, end)| Fold { start: start as u32, end: end as u32 }).collect()
}

/// Blocks by indentation, from the line above to the last line that is indented further.
pub(super) fn blocks(indents: &[Option<usize>]) -> Vec<(usize, usize)> {
    let mut found = Vec::new();
    let mut open: Vec<(usize, usize)> = Vec::new();
    let mut last = 0;
    for (line, indent) in indents.iter().enumerate() {
        let Some(indent) = *indent else { continue };
        while let Some((start, _)) = open.pop_if(|(_, width)| *width >= indent) {
            found.push((start, last));
        }
        open.push((line, indent));
        last = line;
    }
    found.extend(open.into_iter().map(|(start, _)| (start, last)));
    found.retain(|(start, end)| end > start);
    found.sort_unstable();
    found
}

pub(super) struct Heading<'a> {
    pub line: usize,
    pub end: usize,
    pub name: &'a str,
}

/// The headings of a Markdown text with where their sections end, and its fenced blocks.
pub(super) fn sections(text: &str) -> (Vec<Heading<'_>>, Vec<(usize, usize)>) {
    let mut headings: Vec<(Heading, usize)> = Vec::new();
    let mut open: Vec<usize> = Vec::new();
    let mut fences = Vec::new();
    let mut fence: Option<(&str, usize)> = None;
    let mut last = 0;
    for (line, raw) in text.lines().enumerate() {
        let trimmed = raw.trim();
        if let Some((mark, start)) = fence {
            if trimmed.starts_with(mark) && trimmed.trim_start_matches(&mark[..1]).is_empty() {
                fences.push((start, line - 1));
                fence = None;
            }
            last = line;
            continue;
        }
        if let Some(mark) = ["```", "~~~"].into_iter().find(|mark| trimmed.starts_with(mark)) {
            fence = Some((mark, line));
        }
        let level = trimmed.bytes().take_while(|b| *b == b'#').count();
        let rest = &trimmed[level..];
        let indent = raw.len() - raw.trim_start().len();
        if (1..=6).contains(&level) && indent < 4 && (rest.is_empty() || rest.starts_with([' ', '\t'])) {
            while let Some(ix) = open.pop_if(|ix| headings[*ix].1 >= level) {
                headings[ix].0.end = last;
            }
            open.push(headings.len());
            let name = rest.trim().trim_end_matches('#').trim_end();
            headings.push((Heading { line, end: line, name }, level));
        }
        if !trimmed.is_empty() {
            last = line;
        }
    }
    for ix in open {
        headings[ix].0.end = last;
    }
    (headings.into_iter().map(|(heading, _)| heading).collect(), fences)
}

/// The lines left in sight when some folds are closed. Closed folds are named by their first line.
pub fn visible(count: u32, folds: &[Fold], closed: &HashSet<u32>) -> Vec<u32> {
    if closed.is_empty() {
        return (0..count).collect();
    }
    let mut rows = Vec::with_capacity(count as usize);
    let mut line = 0;
    let mut folds = folds.iter().filter(|fold| closed.contains(&fold.start)).peekable();
    while line < count {
        rows.push(line);
        while folds.next_if(|fold| fold.start < line).is_some() {}
        line = folds.next_if(|fold| fold.start == line).map_or(line, |fold| fold.end) + 1;
    }
    rows
}

/// Opens every closed fold that hides this line.
pub fn uncover(line: u32, folds: &[Fold], closed: &mut HashSet<u32>) -> bool {
    let before = closed.len();
    for fold in folds.iter().filter(|fold| fold.start < line && line <= fold.end) {
        closed.remove(&fold.start);
    }
    closed.len() != before
}
