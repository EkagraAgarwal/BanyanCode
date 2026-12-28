//! Which words two prompts do not share, as places to mark in each of them.

use std::ops::Range;
use std::time::Duration;

use similar::{Algorithm, DiffTag, TextDiff};

/// Two very long texts with little in common would otherwise take minutes.
const PATIENCE: Duration = Duration::from_millis(400);

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Diff {
    /// Only in the first text.
    pub a: Vec<Range<usize>>,
    /// Only in the second.
    pub b: Vec<Range<usize>>,
}

/// Compares word by word. Changes with next to nothing between them read as one.
pub fn words(a: &str, b: &str) -> Diff {
    let diff = TextDiff::configure().algorithm(Algorithm::Patience).timeout(PATIENCE).diff_words(a, b);
    let starts = |slices: &[&str]| {
        let mut at = 0;
        let mut starts = vec![0];
        starts.extend(slices.iter().map(|slice| {
            at += slice.len();
            at
        }));
        starts
    };
    let (old, new) = (starts(diff.old_slices()), starts(diff.new_slices()));
    let mut out = Diff::default();
    let mut gap: Option<(Range<usize>, Range<usize>)> = None;
    for op in diff.ops() {
        let (left, right) = (op.old_range(), op.new_range());
        let left = old[left.start]..old[left.end];
        let right = new[right.start]..new[right.end];
        if op.tag() == DiffTag::Equal {
            let small = a[left.clone()].chars().filter(|c| !c.is_whitespace()).count() <= 3;
            let changed = !out.a.is_empty() || !out.b.is_empty();
            gap = (small && changed).then_some((left, right));
            continue;
        }
        if let Some((left, right)) = gap.take() {
            join(&mut out.a, left);
            join(&mut out.b, right);
        }
        join(&mut out.a, left);
        join(&mut out.b, right);
    }
    trim(&mut out.a, a);
    trim(&mut out.b, b);
    out
}

fn join(ranges: &mut Vec<Range<usize>>, next: Range<usize>) {
    if next.is_empty() {
        return;
    }
    match ranges.last_mut() {
        Some(last) if last.end == next.start => last.end = next.end,
        _ => ranges.push(next),
    }
}

/// Marks no space at either end, and nothing that is only space.
fn trim(ranges: &mut Vec<Range<usize>>, text: &str) {
    for range in ranges.iter_mut() {
        let marked = &text[range.clone()];
        let start = range.start + marked.len() - marked.trim_start().len();
        *range = start..start + marked.trim().len();
    }
    ranges.retain(|range| !range.is_empty());
}

#[cfg(test)]
mod tests {
    use super::*;

    fn marked<'a>(text: &'a str, ranges: &[Range<usize>]) -> Vec<&'a str> {
        ranges.iter().map(|range| &text[range.clone()]).collect()
    }

    #[test]
    fn marks_whole_words() {
        let (a, b) = ("Fix the login page today", "Fix the sign-in page and test it today");
        let diff = words(a, b);
        assert_eq!(marked(a, &diff.a), ["login"]);
        assert_eq!(marked(b, &diff.b), ["sign-in", "and test it"]);
        assert_eq!(words(a, a), Diff::default());
    }

    #[test]
    fn changes_a_short_word_apart_read_as_one() {
        let (a, b) = ("read red of blue now please", "read one of two now please");
        let diff = words(a, b);
        assert_eq!(marked(a, &diff.a), ["red of blue"]);
        assert_eq!(marked(b, &diff.b), ["one of two"]);
    }

    #[test]
    fn copes_with_odd_texts() {
        assert_eq!(words("", ""), Diff::default());
        assert_eq!(words("", " a\r\n").b, std::slice::from_ref(&(1..2)));
        let (a, b) = ("Straße\u{3000}über 東京", "Straße\u{3000}unter 大阪");
        let diff = words(a, b);
        assert_eq!((marked(a, &diff.a), marked(b, &diff.b)), (vec!["über 東京"], vec!["unter 大阪"]));
        let long = |step: usize| (0..60_000).map(|n| format!("{} ", n * step)).collect::<String>();
        assert!(!words(&long(7), &long(11)).a.is_empty());
    }
}
