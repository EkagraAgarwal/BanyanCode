//! One sentence about a conflict, from what the lines themselves show.

use std::ops::Range;

use super::lines::{matches, words};

const LONGEST_VALUE: usize = 60;

/// Names like "the stash" start a sentence with a capital. Branch names stay as they are.
fn first(name: &str) -> String {
    match name.strip_prefix("the ") {
        Some(rest) => format!("The {rest}"),
        None => name.to_owned(),
    }
}

fn count(lines: usize) -> String {
    if lines == 1 { "1 line".to_owned() } else { format!("{lines} lines") }
}

fn tight(lines: &[&str]) -> String {
    lines.iter().flat_map(|line| line.chars()).filter(|c| !c.is_whitespace()).collect()
}

/// Says what kind of conflict this is. Lines come without their endings.
pub fn describe(base: Option<&[&str]>, ours: &[&str], theirs: &[&str], names: [&str; 2]) -> String {
    let [our_name, their_name] = names;
    let (our_text, their_text) = (tight(ours), tight(theirs));
    let same = our_text == their_text;
    let Some(base) = base else {
        return if same {
            "The same lines with different spacing.".to_owned()
        } else {
            "Both sides differ here. The file was edited since git stopped, so the lines before both changes are not known."
                .to_owned()
        };
    };
    let old = tight(base);
    if same && our_text == old {
        return "Both sides only changed the spacing.".to_owned();
    }
    if same {
        return "The same change with different spacing.".to_owned();
    }
    if base.is_empty() {
        for (more, less, big, small) in [(ours, theirs, our_name, their_name), (theirs, ours, their_name, our_name)] {
            if !less.is_empty() && matches(more, less).len() == less.len() {
                return format!("Both added lines at the same place. {} has all lines that {small} added.", first(big));
            }
        }
        return "Both added different lines at the same place.".to_owned();
    }
    for (gone, kept, who, other) in [(ours, theirs, our_name, their_name), (theirs, ours, their_name, our_name)] {
        if gone.is_empty() && !kept.is_empty() {
            return format!("{} deleted {} that {other} edited.", first(who), count(base.len()));
        }
    }
    for (text, who, other) in [(&our_text, our_name, their_name), (&their_text, their_name, our_name)] {
        if *text == old {
            return format!("{} only changed the spacing here. {} changed more than that.", first(who), first(other));
        }
    }
    if ours.len() == theirs.len() && ours.len() == base.len() {
        let mut differing = ours.iter().zip(theirs).filter(|(a, b)| a != b);
        if let (Some((a, b)), None) = (differing.next(), differing.next()) {
            if let Some((what, a, b)) = same_value(a, b) {
                return format!("Both sides changed the same {what}: {a} and {b}.");
            }
            return "Both sides changed the same line.".to_owned();
        }
        return format!("Both sides changed the same {}.", count(base.len()));
    }
    let place = if base.len() == 1 { "line".to_owned() } else { count(base.len()) };
    let has = |lines: &[&str]| count(lines.len());
    format!(
        "Both sides changed the same {place}. {} has {} here now, {their_name} has {}.",
        first(our_name),
        has(ours),
        has(theirs)
    )
}

/// When two versions of a line differ in one value: what it is, and the value on each side.
fn same_value(a: &str, b: &str) -> Option<(&'static str, String, String)> {
    let (a_words, b_words) = (words(a), words(b));
    let front = a_words.iter().zip(&b_words).take_while(|(x, y)| a[(*x).clone()] == b[(*y).clone()]).count();
    let back = a_words[front..]
        .iter()
        .rev()
        .zip(b_words[front..].iter().rev())
        .take_while(|(x, y)| a[(*x).clone()] == b[(*y).clone()])
        .count();
    let part = |all: &[Range<usize>]| front..all.len() - back;
    let sides = [(a, &a_words, part(&a_words)), (b, &b_words, part(&b_words))];
    let short = |value: &str| !value.is_empty() && value.chars().count() <= LONGEST_VALUE;
    type Finder = fn(&str, &[Range<usize>], Range<usize>) -> Option<String>;
    let finders: [(&str, Finder); 3] = [("number", number), ("text", quoted), ("word", word)];
    finders.into_iter().find_map(|(what, find)| {
        let [x, y] = sides.clone().map(|(line, all, middle)| find(line, all, middle));
        let (x, y) = (x?, y?);
        (x != y && short(&x) && short(&y)).then_some((what, x, y))
    })
}

/// Widens to the whole sum the number is part of, so "24" reads as "60 * 60 * 24".
fn number(line: &str, all: &[Range<usize>], middle: Range<usize>) -> Option<String> {
    let numeric = |range: &Range<usize>| {
        let word = &line[range.clone()];
        word.starts_with(|c: char| c.is_ascii_digit())
            || matches!(word, "+" | "-" | "*" | "/" | "." | "%")
            || word.trim().is_empty()
    };
    if !all[middle.clone()].iter().all(numeric) {
        return None;
    }
    let start = all[..middle.start].iter().rposition(|range| !numeric(range)).map_or(0, |ix| ix + 1);
    let end = all[middle.end..].iter().position(|range| !numeric(range)).map_or(all.len(), |ix| ix + middle.end);
    let value = line[all.get(start)?.start..all.get(end.checked_sub(1)?)?.end].trim();
    let value = value.trim_matches(|c: char| !c.is_ascii_alphanumeric());
    value.starts_with(|c: char| c.is_ascii_digit()).then(|| value.to_owned())
}

/// Widens to the string the change is in.
fn quoted(line: &str, all: &[Range<usize>], middle: Range<usize>) -> Option<String> {
    let start = all.get(middle.start).map_or(line.len(), |range| range.start);
    let end = middle.end.checked_sub(1).and_then(|ix| all.get(ix)).map_or(start, |range| range.end).max(start);
    ['"', '\'', '`'].into_iter().find_map(|quote| {
        let open = line[..start].rfind(quote)?;
        if line[..start].matches(quote).count() % 2 == 0 || line[start..end].contains(quote) {
            return None;
        }
        let close = end + line[end..].find(quote)?;
        Some(line[open..=close].to_owned())
    })
}

fn word(line: &str, all: &[Range<usize>], middle: Range<usize>) -> Option<String> {
    let [only] = &all[middle] else { return None };
    let word = &line[only.clone()];
    word.starts_with(|c: char| c.is_alphanumeric() || c == '_').then(|| word.to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    const NAMES: [&str; 2] = ["mine", "the stash"];

    fn say(base: &[&str], ours: &[&str], theirs: &[&str]) -> String {
        describe(Some(base), ours, theirs, NAMES)
    }

    #[test]
    fn names_the_value_both_changed() {
        assert_eq!(
            say(&["const A = 60 * 60 * 24;"], &["const A = 60 * 60 * 12;"], &["const A = 60 * 60 * 24 * 7;"]),
            "Both sides changed the same number: 60 * 60 * 12 and 60 * 60 * 24 * 7."
        );
        assert_eq!(
            say(&["wait(-5)"], &["wait(-6)"], &["wait(-7.5)"]),
            "Both sides changed the same number: 6 and 7.5."
        );
        assert_eq!(
            say(&["f(\"a b\", 1)"], &["f(\"a c\", 1)"], &["f(\"a d\", 1)"]),
            "Both sides changed the same text: \"a c\" and \"a d\"."
        );
        assert_eq!(
            say(&["let a = one;"], &["let a = two;"], &["let a = six;"]),
            "Both sides changed the same word: two and six."
        );
        assert_eq!(say(&["a(b)"], &["a(b, c)"], &["d(b)"]), "Both sides changed the same line.");
    }

    #[test]
    fn a_minus_alone_is_not_called_a_number() {
        assert_eq!(say(&["x = 4"], &["x = -5"], &["x = 5"]), "Both sides changed the same line.");
    }

    #[test]
    fn deletions_additions_and_spacing() {
        assert_eq!(say(&["a", "b"], &[], &["a", "c"]), "mine deleted 2 lines that the stash edited.");
        assert_eq!(say(&["a"], &["b"], &[]), "The stash deleted 1 line that mine edited.");
        assert_eq!(say(&[], &["a"], &["b"]), "Both added different lines at the same place.");
        assert_eq!(
            say(&[], &["a"], &["a", "b"]),
            "Both added lines at the same place. The stash has all lines that mine added."
        );
        assert_eq!(say(&["f(a)"], &["f(a, b)"], &["f( a,b )"]), "The same change with different spacing.");
        assert_eq!(say(&["f(a)"], &["f( a)"], &["f(a )"]), "Both sides only changed the spacing.");
        assert_eq!(
            say(&["f(a)"], &["f(b)"], &["f( a )"]),
            "The stash only changed the spacing here. mine changed more than that."
        );
        assert_eq!(
            say(&["a"], &["b", "c"], &["d"]),
            "Both sides changed the same line. mine has 2 lines here now, the stash has 1 line."
        );
        assert!(describe(None, &["a"], &["b"], NAMES).contains("not known"));
    }
}
