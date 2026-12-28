//! What separates two versions of a draft: in lines for a list, in words for reading.

use std::ops::Range;
use std::time::Duration;

use similar::{Algorithm, DiffTag, TextDiff};

/// Two very long texts with little in common would otherwise take minutes.
const PATIENCE: Duration = Duration::from_millis(400);

/// Lines added and lines removed on the way from `old` to `new`.
pub fn lines(old: &str, new: &str) -> (usize, usize) {
    let diff = TextDiff::configure().timeout(PATIENCE).diff_lines(old.trim_end(), new.trim_end());
    let mut out = (0, 0);
    // The last line has no line break, which is no change of its own.
    for op in diff.ops() {
        if op.tag() == DiffTag::Equal {
            continue;
        }
        let (gone, new) = (&diff.old_slices()[op.old_range()], &diff.new_slices()[op.new_range()]);
        let real = |line: &&&str, others: &[&str]| {
            !line.trim().is_empty() && !others.iter().any(|other| other.trim_end() == line.trim_end())
        };
        out.0 += new.iter().filter(|line| real(line, gone)).count();
        out.1 += gone.iter().filter(|line| real(line, new)).count();
    }
    out
}

/// Both texts in one, with the words of only one of them marked.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Merged {
    pub text: String,
    /// In order, and never overlapping. True for words that `new` adds.
    pub marks: Vec<(Range<usize>, bool)>,
}

pub fn merged(old: &str, new: &str) -> Merged {
    let diff = TextDiff::configure().algorithm(Algorithm::Patience).timeout(PATIENCE).diff_words(old, new);
    let mut out = Merged::default();
    // Changes with only a space between them read better as one.
    let (mut gone, mut added) = (String::new(), String::new());
    let mut space = String::new();
    for op in diff.ops() {
        let left = diff.old_slices()[op.old_range()].concat();
        let right = diff.new_slices()[op.new_range()].concat();
        if op.tag() != DiffTag::Equal {
            let between = std::mem::take(&mut space);
            gone.push_str(&between);
            added.push_str(&between);
            gone.push_str(&left);
            added.push_str(&right);
            continue;
        }
        if left.trim().is_empty() && !left.contains('\n') && !(gone.is_empty() && added.is_empty()) {
            space.push_str(&left);
            continue;
        }
        put(&mut out, &mut gone, &mut added);
        out.text.push_str(&std::mem::take(&mut space));
        out.text.push_str(&left);
    }
    put(&mut out, &mut gone, &mut added);
    out.text.push_str(&space);
    out
}

fn put(out: &mut Merged, gone: &mut String, added: &mut String) {
    for (words, new) in [(std::mem::take(gone), false), (std::mem::take(added), true)] {
        // With nothing but space on one side there are no words to show for it.
        if words.trim().is_empty() {
            if new {
                out.text.push_str(&words);
            }
            continue;
        }
        if new
            && !out.text.is_empty()
            && !out.text.ends_with(char::is_whitespace)
            && !words.starts_with(char::is_whitespace)
        {
            out.text.push(' ');
        }
        let start = out.text.len() + words.len() - words.trim_start().len();
        out.text.push_str(&words);
        out.marks.push((start..start + words.trim().len(), new));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn marked(merged: &Merged) -> Vec<(&str, bool)> {
        merged.marks.iter().map(|(at, new)| (&merged.text[at.clone()], *new)).collect()
    }

    #[test]
    fn counts_lines() {
        assert_eq!(lines("a\nb", "a\nb\nc\nd"), (2, 0));
        assert_eq!(lines("a\nb\nc", "a\nx"), (1, 2));
        assert_eq!(lines("a", "a\n\n"), (0, 0));
        assert_eq!(lines("", "a\n\nb"), (2, 0));
    }

    #[test]
    fn shows_both_texts_in_one() {
        let both = merged("Fix the login page", "Fix the sign-in form and page");
        assert_eq!(both.text, "Fix the login sign-in form and page");
        assert_eq!(marked(&both), [("login", false), ("sign-in form and", true)]);
        let end = merged("one two", "one three four");
        assert_eq!(end.text, "one two three four");
        assert_eq!(merged("same", "same"), Merged { text: "same".into(), marks: Vec::new() });
        assert_eq!(marked(&merged("", "日本 語\r\nx")), [("日本 語\r\nx", true)]);
        assert_eq!(marked(&merged("gone", "")), [("gone", false)]);
    }
}
