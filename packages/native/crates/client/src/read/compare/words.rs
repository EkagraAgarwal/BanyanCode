//! Lines as words: what differs inside a pair, how alike two lines are, and when only spacing differs.

use std::hash::{DefaultHasher, Hash, Hasher};
use std::ops::Range;

/// Above this many comparisons only the common start and end are taken off.
const WORK: usize = 250_000;

/// How much a file cares about spaces.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Spacing {
    /// Indentation carries meaning, as in Python.
    pub indent: bool,
    /// Spaces next to brackets, commas and operators carry none.
    pub loose: bool,
}

impl Spacing {
    pub fn of(path: &str) -> Self {
        let name = path.rsplit('/').next().unwrap_or(path);
        let extension = name.rsplit_once('.').map_or("", |(_, end)| end).to_ascii_lowercase();
        let (indent, loose) = match extension.as_str() {
            "ts" | "tsx" | "mts" | "cts" | "js" | "jsx" | "mjs" | "cjs" | "rs" | "go" | "c" | "h" | "cc" | "cpp"
            | "hpp" | "cs" | "java" | "kt" | "swift" | "scala" | "dart" | "php" | "zig" | "json" | "jsonc" => {
                (false, true)
            }
            "py" | "pyi" => (true, true),
            "css" | "scss" | "less" | "html" | "htm" | "xml" | "svg" | "vue" | "svelte" | "sh" | "bash" | "zsh"
            | "sql" | "toml" | "ini" => (false, false),
            _ => (true, false),
        };
        Self { indent, loose }
    }

    /// The line without the spaces that carry no meaning. Two lines with the same form differ only in spacing.
    pub fn form(self, line: &str) -> String {
        let body = line.trim_start();
        let mut form = String::with_capacity(line.len());
        if self.indent && !body.is_empty() {
            form.push_str(&line[..line.len() - body.len()]);
        }
        let mut quote: Option<char> = None;
        let mut last: Option<char> = None;
        let mut escaped = false;
        let mut spaces = String::new();
        for next in body.trim_end().chars() {
            if quote.is_none() && next.is_whitespace() {
                spaces.push(next);
                continue;
            }
            if !spaces.is_empty() {
                let joined = last.is_some_and(|last| joins(last, next));
                if !self.loose || joined {
                    form.push(' ');
                }
                spaces.clear();
            }
            form.push(next);
            last = Some(next);
            // Spaces inside a string are part of its value.
            if matches!(next, '"' | '\'' | '`') && !escaped {
                quote = match quote {
                    None => Some(next),
                    Some(open) if open == next => None,
                    open => open,
                };
            }
            escaped = next == '\\' && !escaped;
        }
        form
    }
}

/// Whether two characters read differently with and without a space between them.
fn joins(a: char, b: char) -> bool {
    let word = |c: char| c.is_alphanumeric() || matches!(c, '_' | '$' | '@' | '#');
    let quote = |c: char| matches!(c, '"' | '\'' | '`');
    let operator = |c: char| "+-*/%=<>!&|^~?:.\\".contains(c);
    let solid = |c: char| word(c) || quote(c);
    (solid(a) && solid(b)) || (operator(a) && operator(b))
}

pub fn blank(line: &str) -> bool {
    line.trim().is_empty()
}

/// Words, runs of spaces and single other characters, in order and without gaps.
pub fn tokens(text: &str) -> Vec<Range<usize>> {
    let kind = |c: char| {
        if c.is_alphanumeric() || c == '_' {
            return 1;
        }
        if c.is_whitespace() { 2 } else { 0 }
    };
    let mut found: Vec<Range<usize>> = Vec::new();
    let mut last = 0;
    for (at, c) in text.char_indices() {
        let now = kind(c);
        let end = at + c.len_utf8();
        match found.last_mut() {
            Some(token) if now != 0 && now == last => token.end = end,
            _ => found.push(at..end),
        }
        last = now;
    }
    found
}

/// The words of a line in a form that compares quickly.
#[derive(Clone, Debug, Default)]
pub struct Bag {
    words: Vec<(u64, u32)>,
    weight: u32,
}

impl Bag {
    pub fn of(line: &str) -> Self {
        let mut words: Vec<(u64, u32)> = tokens(line)
            .into_iter()
            .map(|range| &line[range])
            .filter(|word| !blank(word))
            .map(|word| {
                let mut hasher = DefaultHasher::new();
                word.hash(&mut hasher);
                (hasher.finish(), word.chars().count() as u32)
            })
            .collect();
        words.sort_unstable();
        let weight = words.iter().map(|word| word.1).sum();
        Self { words, weight }
    }

    /// The share of characters in words both lines have, from 0 to 1. Order does not count.
    pub fn alike(&self, other: &Self) -> f32 {
        if self.weight + other.weight == 0 {
            return 1.0;
        }
        let (mut a, mut b, mut shared) = (0, 0, 0);
        while let (Some(x), Some(y)) = (self.words.get(a), other.words.get(b)) {
            shared += if x == y { x.1 } else { 0 };
            a += usize::from(x <= y);
            b += usize::from(y <= x);
        }
        2.0 * shared as f32 / (self.weight + other.weight) as f32
    }
}

/// Pairs of equal items in order, as many as possible. Gives up on the middle of very long lists.
pub fn common<T: PartialEq>(a: &[T], b: &[T]) -> Vec<(usize, usize)> {
    let head = a.iter().zip(b).take_while(|(x, y)| x == y).count();
    let (rest_a, rest_b) = (&a[head..], &b[head..]);
    let tail = rest_a.iter().rev().zip(rest_b.iter().rev()).take_while(|(x, y)| x == y).count();
    let (mid_a, mid_b) = (&rest_a[..rest_a.len() - tail], &rest_b[..rest_b.len() - tail]);
    let mut pairs: Vec<(usize, usize)> = (0..head).map(|ix| (ix, ix)).collect();
    if mid_a.len().saturating_mul(mid_b.len()) <= WORK {
        let wide = mid_b.len() + 1;
        let mut best = vec![0u32; (mid_a.len() + 1) * wide];
        for i in (0..mid_a.len()).rev() {
            for j in (0..mid_b.len()).rev() {
                best[i * wide + j] = if mid_a[i] == mid_b[j] {
                    best[(i + 1) * wide + j + 1] + 1
                } else {
                    best[(i + 1) * wide + j].max(best[i * wide + j + 1])
                };
            }
        }
        let (mut i, mut j) = (0, 0);
        while i < mid_a.len() && j < mid_b.len() {
            if mid_a[i] == mid_b[j] {
                pairs.push((head + i, head + j));
                (i, j) = (i + 1, j + 1);
            } else if best[(i + 1) * wide + j] >= best[i * wide + j + 1] {
                i += 1;
            } else {
                j += 1;
            }
        }
    }
    let (from_a, from_b) = (a.len() - tail, b.len() - tail);
    pairs.extend((0..tail).map(|ix| (from_a + ix, from_b + ix)));
    pairs
}

fn slices<'a>(text: &'a str, ranges: &[Range<usize>]) -> Vec<&'a str> {
    ranges.iter().map(|range| &text[range.clone()]).collect()
}

/// The parts of each line that the other does not have.
pub fn marks(old: &str, new: &str) -> (Vec<Range<usize>>, Vec<Range<usize>>) {
    let (a, b) = (tokens(old), tokens(new));
    let pairs = common(&slices(old, &a), &slices(new, &b));
    let left = |text: &str, tokens: &[Range<usize>], kept: Vec<usize>| {
        let mut kept = kept.into_iter().peekable();
        let mut marks: Vec<Range<usize>> = Vec::new();
        for (ix, token) in tokens.iter().enumerate() {
            if kept.next_if_eq(&ix).is_some() {
                continue;
            }
            // Two changed words with only a space between them read as one change.
            match marks.last_mut() {
                Some(mark) if blank(&text[mark.end..token.start]) => mark.end = token.end,
                _ => marks.push(token.clone()),
            }
        }
        marks
    };
    (left(old, &a, pairs.iter().map(|pair| pair.0).collect()), left(new, &b, pairs.iter().map(|pair| pair.1).collect()))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn same(path: &str, a: &str, b: &str) -> bool {
        let spacing = Spacing::of(path);
        spacing.form(a) == spacing.form(b)
    }

    #[test]
    fn knows_when_only_spacing_differs() {
        assert!(same("a.ts", "app.use(\"/x\",   guard);", "    app.use(\"/x\", guard); "));
        assert!(same("a.ts", "if(a){", "if (a) {"));
        assert!(!same("a.ts", "return x", "returnx"));
        assert!(!same("a.ts", "say(\"a  b\")", "say(\"a b\")"), "a string's spaces are its value");
        assert!(!same("a.ts", "a - -b", "a --b"));
        assert!(!same("a.ts", "say(\"a\\\"  b\")", "say(\"a\\\" b\")"), "an escaped quote does not end a string");
        assert!(!same("a.py", "return x", "    return x"), "indentation is structure in Python");
        assert!(same("a.py", "f(a,b)", "f(a, b)"));
        assert!(!same("a.py", "f \"x\"", "f\"x\""));
        assert!(!same("a.yml", "a: b", "a:b"));
        assert!(!same("a.css", ".a .b {", ".a.b {"));
        assert!(same("a.css", "  .a   .b {", ".a .b {"));
    }

    #[test]
    fn marks_the_words_that_changed() {
        let old = "const MAX_AGE = 60 * 24;";
        let new = "const MAX_AGE = 60 * 24 * 30;";
        let (gone, came) = marks(old, new);
        assert!(gone.is_empty());
        assert_eq!(came.iter().map(|range| &new[range.clone()]).collect::<String>().trim(), "* 30");
        let (gone, came) = marks("let é = one two;", "let é = three four;");
        assert_eq!((gone, came), (vec![9..16], vec![9..19]));
        assert_eq!(marks("a", "a"), (vec![], vec![]));
        assert_eq!(marks("", "ab"), (vec![], vec![0..2]));
    }

    #[test]
    fn very_long_lines_stay_quick_and_whole() {
        let old = "a b ".repeat(5_000);
        let new = format!("{}!", "b c ".repeat(5_000));
        let (gone, came) = marks(&old, &new);
        assert!(gone.iter().all(|range| old.get(range.clone()).is_some()));
        assert!(came.iter().all(|range| new.get(range.clone()).is_some()));
    }

    #[test]
    fn common_keeps_order() {
        assert_eq!(common(&[1, 2, 3, 4], &[1, 3, 9, 4]), [(0, 0), (2, 1), (3, 3)]);
        assert_eq!(common::<u8>(&[], &[1]), []);
        assert_eq!(common(&[1, 1], &[1]), [(0, 0)]);
    }

    #[test]
    fn alike_measures_shared_words() {
        let bag = Bag::of;
        assert!(bag("return createSession(user.id);").alike(&bag("return createSession(user.id, opts);")) > 0.8);
        assert!(bag("const a = 1;").alike(&bag("export function main() {")) < 0.3);
    }
}
