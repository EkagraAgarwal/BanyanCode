//! Compares two pieces of text by line, and two lines by word.

use std::collections::HashMap;
use std::ops::Range;

use crate::change::LineKind;

/// A line with its one-based number in its file.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Line<'a> {
    pub number: u32,
    pub text: &'a str,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Row {
    Line {
        kind: LineKind,
        old: Option<u32>,
        new: Option<u32>,
        text: String,
        /// The words that differ from the line it replaces, or is replaced by.
        marks: Vec<Range<usize>>,
    },
    /// Lines left out here.
    Gap,
}

/// Above this many comparisons only the shared start and end are matched.
const LIMIT: usize = 4_000_000;

/// The longest run of equal items in both lists, as pairs of positions.
pub fn common<T: PartialEq>(old: &[T], new: &[T]) -> Vec<(usize, usize)> {
    let head = old.iter().zip(new).take_while(|(a, b)| a == b).count();
    let tail = old[head..].iter().rev().zip(new[head..].iter().rev()).take_while(|(a, b)| a == b).count();
    let mut found: Vec<(usize, usize)> = (0..head).map(|ix| (ix, ix)).collect();
    let (a, b) = (&old[head..old.len() - tail], &new[head..new.len() - tail]);
    let wide = b.len() + 1;
    if !a.is_empty() && !b.is_empty() && a.len().saturating_mul(b.len()) <= LIMIT {
        let mut best = vec![0u32; (a.len() + 1) * wide];
        for i in (0..a.len()).rev() {
            for j in (0..b.len()).rev() {
                best[i * wide + j] = if a[i] == b[j] {
                    best[(i + 1) * wide + j + 1] + 1
                } else {
                    best[(i + 1) * wide + j].max(best[i * wide + j + 1])
                };
            }
        }
        let (mut i, mut j) = (0, 0);
        while i < a.len() && j < b.len() {
            if a[i] == b[j] {
                found.push((head + i, head + j));
                i += 1;
                j += 1;
            } else if best[(i + 1) * wide + j] >= best[i * wide + j + 1] {
                i += 1;
            } else {
                j += 1;
            }
        }
    }
    found.extend((0..tail).rev().map(|by| (old.len() - 1 - by, new.len() - 1 - by)));
    found
}

fn words(text: &str) -> Vec<Range<usize>> {
    let mut found: Vec<Range<usize>> = Vec::new();
    let mut last = None;
    for (at, letter) in text.char_indices() {
        let class = if letter.is_alphanumeric() || letter == '_' {
            1
        } else if letter.is_whitespace() {
            2
        } else {
            0
        };
        match found.last_mut() {
            Some(range) if class != 0 && last == Some(class) => range.end = at + letter.len_utf8(),
            _ => found.push(at..at + letter.len_utf8()),
        }
        last = Some(class);
    }
    found
}

/// The words that differ on each side, and how much of the two lines is the same, from 0 to 1.
pub fn marks(old: &str, new: &str) -> (Vec<Range<usize>>, Vec<Range<usize>>, f32) {
    let (a, b) = (words(old), words(new));
    let texts = |ranges: &[Range<usize>], text: &'_ str| -> Vec<String> {
        ranges.iter().map(|range| text[range.clone()].to_owned()).collect()
    };
    let (left, right) = (texts(&a, old), texts(&b, new));
    let shared = common(&left, &right);
    let solid = |words: &[String]| words.iter().filter(|word| !word.trim().is_empty()).count();
    let same = shared.iter().filter(|(ix, _)| !left[*ix].trim().is_empty()).count();
    let ratio = 2.0 * same as f32 / (solid(&left) + solid(&right)).max(1) as f32;
    let rest = |ranges: &[Range<usize>], text: &str, kept: Vec<usize>| {
        let mut kept = kept.into_iter().peekable();
        let mut found: Vec<Range<usize>> = Vec::new();
        for (ix, range) in ranges.iter().enumerate() {
            if kept.peek() == Some(&ix) {
                kept.next();
                continue;
            }
            match found.last_mut() {
                Some(last) if text[last.end..range.start].trim().is_empty() => last.end = range.end,
                _ => found.push(range.clone()),
            }
        }
        found
    };
    let old_marks = rest(&a, old, shared.iter().map(|pair| pair.0).collect());
    let new_marks = rest(&b, new, shared.iter().map(|pair| pair.1).collect());
    (old_marks, new_marks, ratio)
}

/// Every line of both sides in reading order, removed lines before the added ones that replace them.
pub fn compare(old: &[Line], new: &[Line]) -> Vec<Row> {
    let mut known: HashMap<&str, usize> = HashMap::new();
    let (mut a, mut b) = (vec![0; old.len()], vec![0; new.len()]);
    for (id, line) in a.iter_mut().zip(old).chain(b.iter_mut().zip(new)) {
        let next = known.len();
        *id = *known.entry(line.text).or_insert(next);
    }
    let mut rows = Vec::with_capacity(old.len().max(new.len()));
    let (mut i, mut j) = (0, 0);
    let ends = std::iter::once((old.len(), new.len()));
    for (x, y) in common(&a, &b).into_iter().chain(ends) {
        replace(&old[i..x], &new[j..y], &mut rows);
        if let (Some(before), Some(after)) = (old.get(x), new.get(y)) {
            rows.push(Row::Line {
                kind: LineKind::Context,
                old: Some(before.number),
                new: Some(after.number),
                text: after.text.to_owned(),
                marks: Vec::new(),
            });
        }
        (i, j) = (x + 1, y + 1);
    }
    rows
}

/// Below this share of equal words two lines are different lines, not one edited line.
const ALIKE: f32 = 0.45;

fn replace(old: &[Line], new: &[Line], rows: &mut Vec<Row>) {
    let mut before: Vec<Vec<Range<usize>>> = vec![Vec::new(); old.len()];
    let mut after: Vec<Vec<Range<usize>>> = vec![Vec::new(); new.len()];
    // Long rewrites are not edited lines, and pairing them would take long.
    if old.len().saturating_mul(new.len()) <= 2_500 {
        let mut from = 0;
        for (ix, line) in old.iter().enumerate() {
            let best = (from..new.len())
                .map(|at| (at, marks(line.text, new[at].text)))
                .filter(|(_, found)| found.2 >= ALIKE)
                .max_by(|a, b| a.1.2.total_cmp(&b.1.2).then(b.0.cmp(&a.0)));
            if let Some((at, (left, right, _))) = best {
                (before[ix], after[at], from) = (left, right, at + 1);
            }
        }
    }
    rows.extend(old.iter().zip(before).map(|(line, marks)| Row::Line {
        kind: LineKind::Removed,
        old: Some(line.number),
        new: None,
        text: line.text.to_owned(),
        marks,
    }));
    rows.extend(new.iter().zip(after).map(|(line, marks)| Row::Line {
        kind: LineKind::Added,
        old: None,
        new: Some(line.number),
        text: line.text.to_owned(),
        marks,
    }));
}

/// Keeps the changed lines and a few around them.
pub fn fold(rows: Vec<Row>, around: usize) -> Vec<Row> {
    let changed: Vec<bool> =
        rows.iter().map(|row| matches!(row, Row::Line { kind, .. } if *kind != LineKind::Context)).collect();
    let mut keep = vec![false; rows.len()];
    for ix in (0..rows.len()).filter(|&ix| changed[ix]) {
        let last = (ix + around).min(rows.len() - 1);
        keep[ix.saturating_sub(around)..=last].fill(true);
    }
    let mut found: Vec<Row> = Vec::new();
    for (row, keep) in rows.into_iter().zip(keep) {
        if keep {
            found.push(row);
        } else if found.last() != Some(&Row::Gap) {
            found.push(Row::Gap);
        }
    }
    found
}
