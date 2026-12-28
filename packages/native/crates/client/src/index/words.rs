//! Splitting text into words, and finding words in text again.

use std::ops::Range;

/// Longer runs are hashes and encoded data. Their start is enough to find them by.
const LONGEST: usize = 64;

/// Calls `each` with every lowercase word and where it is. With `humps` the parts of `berthDelay` come as well.
pub(super) fn split(text: &str, humps: bool, mut each: impl FnMut(&str, Range<usize>)) {
    let mut lower = String::new();
    let mut start = 0;
    let mut parts: Vec<(usize, usize)> = Vec::new();
    let mut last = ' ';
    let mut letters = text.char_indices().peekable();
    loop {
        let next = letters.next();
        let (at, letter) = next.unwrap_or((text.len(), ' '));
        let alone = is_ideograph(letter);
        if letter.is_alphanumeric() && !alone {
            if lower.is_empty() {
                start = at;
            } else if humps && lower.len() < LONGEST {
                let then = letters.peek().map_or(' ', |(_, letter)| *letter);
                if letter.is_uppercase() && (!last.is_uppercase() || then.is_lowercase()) {
                    parts.push((at, lower.len()));
                }
            }
            if lower.len() < LONGEST {
                lower.extend(letter.to_lowercase());
            }
            last = letter;
            continue;
        }
        if !lower.is_empty() {
            each(&lower, start..at);
            if !parts.is_empty() {
                parts.insert(0, (start, 0));
                for (ix, &(from, inside)) in parts.iter().enumerate() {
                    let (to, end) = parts.get(ix + 1).copied().unwrap_or((at, lower.len()));
                    each(&lower[inside..end], from..to);
                }
                parts.clear();
            }
            lower.clear();
        }
        if alone {
            each(letter.encode_utf8(&mut [0; 4]), at..at + letter.len_utf8());
        }
        last = ' ';
        if next.is_none() {
            return;
        }
    }
}

/// Chinese and Japanese put no spaces between words, so every sign counts as one.
fn is_ideograph(letter: char) -> bool {
    matches!(letter, '\u{3040}'..='\u{30ff}' | '\u{3400}'..='\u{4dbf}' | '\u{4e00}'..='\u{9fff}')
}

/// The next place that reads like `needle`, which is lowercase. Any white space equals a space.
pub(super) fn find(text: &str, needle: &str, from: usize) -> Option<Range<usize>> {
    let first = needle.chars().next()?;
    text.get(from..)?.char_indices().find_map(|(at, letter)| {
        if !same(letter, first) {
            return None;
        }
        let mut letters = text[from + at..].char_indices();
        for wanted in needle.chars() {
            if !letters.next().is_some_and(|(_, letter)| same(letter, wanted)) {
                return None;
            }
        }
        Some(from + at..from + at + letters.offset())
    })
}

fn same(letter: char, lower: char) -> bool {
    if letter == lower {
        return true;
    }
    if letter.is_ascii() {
        return letter.to_ascii_lowercase() == lower || (lower == ' ' && letter.is_ascii_whitespace());
    }
    letter.to_lowercase().eq(std::iter::once(lower))
}

/// Sorted ranges with overlaps joined.
pub(super) fn join(mut ranges: Vec<Range<usize>>) -> Vec<Range<usize>> {
    ranges.sort_by_key(|range| (range.start, range.end));
    let mut joined: Vec<Range<usize>> = Vec::with_capacity(ranges.len());
    for range in ranges {
        match joined.last_mut() {
            Some(last) if last.end >= range.start => last.end = last.end.max(range.end),
            _ => joined.push(range),
        }
    }
    joined
}

pub(super) fn floor(text: &str, mut at: usize) -> usize {
    at = at.min(text.len());
    while !text.is_char_boundary(at) {
        at -= 1;
    }
    at
}

#[cfg(test)]
mod tests {
    use super::*;

    fn words(text: &str) -> Vec<String> {
        let mut words = Vec::new();
        split(text, true, |word, range| {
            assert!(text.get(range).is_some(), "{word}");
            words.push(word.to_owned());
        });
        words
    }

    #[test]
    fn code_splits_at_signs_and_humps() {
        assert_eq!(words("src/auth/berth_delay.ts"), ["src", "auth", "berth", "delay", "ts"]);
        assert_eq!(words("berthDelayMs = 3"), ["berthdelayms", "berth", "delay", "ms", "3"]);
        assert_eq!(words("HTTPServer"), ["httpserver", "http", "server"]);
        assert_eq!(words("PASS"), ["pass"]);
        assert!(words(" ... ").is_empty());
    }

    #[test]
    fn other_scripts_split_too() {
        assert_eq!(words("Édith ÜBER"), ["édith", "über"]);
        assert_eq!(words("検索 ok"), ["検", "索", "ok"]);
        assert_eq!(words(&"x".repeat(500)), ["x".repeat(64)]);
    }

    #[test]
    fn finds_without_minding_case_or_line_breaks() {
        assert_eq!(find("The Session\nCookie", "session cookie", 0), Some(4..18));
        assert_eq!(find("aab", "ab", 0), Some(1..3));
        assert_eq!(find("Über alles", "über", 0), Some(0..5));
        assert_eq!(find("abc", "abcd", 0), None);
        assert_eq!(find("abab", "ab", 1), Some(2..4));
    }

    #[test]
    fn joins_overlaps() {
        assert_eq!(join(vec![4..6, 0..2, 1..3, 6..7]), [0..3, 4..7]);
    }
}
