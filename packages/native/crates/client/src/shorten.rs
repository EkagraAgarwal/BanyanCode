//! Long names cut down to a width, at a place where they still say what they are.

/// The text cut to what `fits`, or None when all of it does.
///
/// A name that ends in a path or a file keeps the file name, any other text ends at a word.
/// `fits` measures a candidate, so the same rules serve pixels and characters.
pub fn shorten(text: &str, mut fits: impl FnMut(&str) -> bool) -> Option<String> {
    if fits(text) {
        return None;
    }
    let text = text.trim_end();
    let start =
        text.rfind(char::is_whitespace).map_or(0, |at| at + text[at..].chars().next().map_or(0, char::len_utf8));
    let (lead, last) = text.split_at(start);
    let folded = is_path(last).then(|| fold(lead, last, &mut fits)).flatten();
    Some(folded.unwrap_or_else(|| cut_end(text, &mut fits)))
}

/// Has folders, or an extension such as "session.ts". Web addresses read best from the front.
fn is_path(word: &str) -> bool {
    if word.contains("://") {
        return false;
    }
    let name = name_of(word);
    if name.is_empty() {
        return false;
    }
    name.len() < word.len() || extension(name).is_some()
}

fn name_of(path: &str) -> &str {
    path.rsplit(['/', '\\']).next().unwrap_or(path)
}

/// With its dot. "5.3" and "Done." have none.
fn extension(name: &str) -> Option<&str> {
    let (stem, end) = name.rsplit_once('.')?;
    let plausible = (1..=6).contains(&end.len())
        && end.bytes().all(|byte| byte.is_ascii_alphanumeric())
        && end.bytes().any(|byte| byte.is_ascii_alphabetic());
    (!stem.is_empty() && plausible).then(|| &name[stem.len()..])
}

/// "packages/…/auth/session.ts", then "…/session.ts", then "…on-with-a-long-name.ts" cut in the middle.
fn fold(lead: &str, path: &str, fits: &mut impl FnMut(&str) -> bool) -> Option<String> {
    // Every folder after the first, as the text from its separator on.
    let rests: Vec<&str> = path.match_indices(['/', '\\']).map(|(at, _)| &path[at..]).collect();
    if let Some((first, inner)) = rests.split_first() {
        let root = &path[..path.len() - first.len()];
        let separator = &first[..1];
        let from_root = inner.iter().map(|rest| format!("{lead}{root}{separator}…{rest}"));
        let name = rests.last().map(|rest| format!("{lead}…{rest}"));
        if let Some(short) = from_root.chain(name).find(|short| fits(short)) {
            return Some(short);
        }
    }
    // After a sentence the start of the sentence matters more than half a file name.
    if lead.split_whitespace().count() > 1 {
        return None;
    }
    cut_middle(lead, name_of(path), fits)
}

/// Keeps the start of a name and its end with the extension: "session-sto…ore.test.ts".
fn cut_middle(lead: &str, name: &str, fits: &mut impl FnMut(&str) -> bool) -> Option<String> {
    let ends: Vec<usize> = boundaries(name).collect();
    let extension = extension(name).map_or(0, |end| end.chars().count());
    let build = |kept: usize| {
        let back = (kept / 3).max(extension + 2).min(kept);
        format!("{lead}{}…{}", &name[..ends[kept - back]], &name[ends[ends.len() - 1 - back]..])
    };
    let most = longest(ends.len().saturating_sub(2), |kept| fits(&build(kept)))?;
    // Fewer than this says nothing about which file it is.
    (most > extension + 4).then(|| build(most))
}

fn cut_end(text: &str, fits: &mut impl FnMut(&str) -> bool) -> String {
    let ends: Vec<usize> = boundaries(text).collect();
    let build = |kept: usize| format!("{}…", text[..ends[kept]].trim_end());
    let Some(most) = longest(ends.len().saturating_sub(2), |kept| fits(&build(kept))) else { return "…".to_owned() };
    let head = &text[..ends[most]];
    let inside = !text[ends[most]..].starts_with(char::is_whitespace) && !head.ends_with(char::is_whitespace);
    // A very long word would leave little else, so it is cut where it ends.
    let at_word = head.rfind(char::is_whitespace).filter(|&at| inside && at * 5 >= head.len() * 3);
    let head = at_word.map_or(head, |at| &head[..at]);
    format!("{}…", head.trim_end_matches(|c: char| c.is_whitespace() || ",;:-–·(".contains(c)))
}

/// The largest count up to `most` that fits, at least one.
fn longest(most: usize, mut fits: impl FnMut(usize) -> bool) -> Option<usize> {
    let (mut low, mut high) = (0, most);
    while low < high {
        let middle = (low + high).div_ceil(2);
        if fits(middle) { low = middle } else { high = middle - 1 }
    }
    (low > 0).then_some(low)
}

/// Places a text can be cut: before every character that does not belong to the one before it.
fn boundaries(text: &str) -> impl Iterator<Item = usize> {
    let mut joined = false;
    text.char_indices()
        .filter(move |&(_, c)| {
            let starts = !joined && !is_mark(c);
            joined = c == '\u{200d}';
            starts
        })
        .map(|(at, _)| at)
        .chain(std::iter::once(text.len()))
}

/// Accents, vowel signs, emoji skin tones and joiners. Covers the common scripts, not all of Unicode.
fn is_mark(c: char) -> bool {
    matches!(c,
        '\u{0300}'..='\u{036f}' | '\u{0591}'..='\u{05bd}' | '\u{064b}'..='\u{065f}'
        | '\u{0900}'..='\u{0903}' | '\u{093a}'..='\u{093c}' | '\u{093e}'..='\u{094f}' | '\u{0955}'..='\u{0957}'
        | '\u{0962}' | '\u{0963}' | '\u{0981}'..='\u{0983}' | '\u{09bc}' | '\u{09be}'..='\u{09cd}'
        | '\u{0e31}' | '\u{0e34}'..='\u{0e3a}' | '\u{0e47}'..='\u{0e4e}'
        | '\u{200d}' | '\u{20d0}'..='\u{20ff}' | '\u{fe00}'..='\u{fe0f}' | '\u{1f3fb}'..='\u{1f3ff}')
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(width: usize, text: &str) -> String {
        shorten(text, |short| short.chars().count() <= width).unwrap_or_else(|| text.to_owned())
    }

    #[test]
    fn text_that_fits_is_left_alone() {
        assert_eq!(shorten("Fix sign-in", |_| true), None);
        assert_eq!(shorten("", |_| true), None);
    }

    #[test]
    fn titles_end_at_a_word() {
        let title = "Bring seasonal pricing onto one date helper";
        assert_eq!(at(30, title), "Bring seasonal pricing onto…");
        assert_eq!(at(23, title), "Bring seasonal pricing…");
        assert_eq!(at(12, "Search, filter and sort"), "Search…");
    }

    #[test]
    fn one_long_word_is_cut_inside() {
        assert_eq!(at(10, "Donaudampfschifffahrt"), "Donaudamp…");
        assert_eq!(at(12, "a Donaudampfschifffahrt"), "a Donaudamp…");
    }

    #[test]
    fn paths_keep_the_file_name() {
        let path = "packages/native/crates/app/src/session.rs";
        assert_eq!(at(36, path), "packages/…/crates/app/src/session.rs");
        assert_eq!(at(25, path), "packages/…/src/session.rs");
        assert_eq!(at(20, path), "…/session.rs");
        assert_eq!(at(12, path), "…/session.rs");
        assert_eq!(at(22, r"C:\work\harbor\src\app.ts"), r"C:\…\harbor\src\app.ts");
        assert_eq!(at(14, "/home/someone/app.ts"), "/…/app.ts");
    }

    #[test]
    fn long_file_names_keep_their_ends() {
        assert_eq!(at(20, "session-store-migrations.test.ts"), "session-store…est.ts");
        assert!(at(20, "Edited session-store-migrations.ts").ends_with(".ts"));
    }

    #[test]
    fn a_sentence_with_a_path_keeps_both() {
        let text = "Ran bun test src/auth/very/deep/session.test.ts";
        assert_eq!(at(36, text), "Ran bun test src/…/session.test.ts");
        assert_eq!(at(18, text), "Ran bun test…");
    }

    #[test]
    fn numbers_and_addresses_are_not_paths() {
        assert!(!is_path("5.3"));
        assert!(!is_path("Done."));
        assert!(!is_path("https://example.com/a/b"));
        assert!(!is_path("src/"));
        assert!(is_path("Cargo.toml"));
        assert!(is_path("src/auth"));
    }

    #[test]
    fn marks_stay_with_their_letter() {
        assert_eq!(at(2, "e\u{301}e\u{301}e\u{301}"), "…");
        assert_eq!(at(3, "e\u{301}e\u{301}e\u{301}"), "e\u{301}…");
        let family = "👩\u{200d}👧 family";
        assert!(!at(3, family).contains('\u{200d}'));
        assert_eq!(boundaries("की").count(), 2);
    }

    #[test]
    fn every_width_gives_something_that_fits() {
        for text in [
            "Bring seasonal pricing onto one date helper",
            "Edited packages/app/src/auth/session-store-migrations.test.ts",
            "packages/native/crates/app/src/session.rs",
            "नमस्ते दुनिया, यह एक लंबा शीर्षक है",
            "   ",
            "a/b",
        ] {
            for width in 1..text.chars().count() {
                let short = at(width, text);
                assert!(short.chars().count() <= width, "{text} at {width}: {short}");
                assert!(short.contains('…') || text.trim_end().chars().count() <= width, "{text} at {width}: {short}");
            }
        }
    }
}
