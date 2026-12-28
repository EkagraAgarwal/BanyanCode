//! Reads `NEWS.md`, and decides whether an update has news to show. No UI.

use std::cmp::Reverse;
use std::collections::BTreeSet;

use crate::state::Stage;

const SEEN: &str = "news:";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    New,
    Better,
    Fixed,
}

impl Kind {
    pub fn title(self) -> &'static str {
        match self {
            Self::New => "New",
            Self::Better => "Better",
            Self::Fixed => "Fixed",
        }
    }

    fn named(text: &str) -> Self {
        match text.trim().to_lowercase().as_str() {
            "better" | "improved" | "improvements" | "changed" | "changes" => Self::Better,
            "fixed" | "fix" | "fixes" | "bug fixes" => Self::Fixed,
            _ => Self::New,
        }
    }
}

#[derive(Debug, PartialEq)]
pub struct Line {
    pub text: String,
    /// The view its "Show me" button opens.
    pub stage: Option<Stage>,
}

#[derive(Debug, PartialEq)]
pub struct Group {
    pub kind: Kind,
    pub lines: Vec<Line>,
}

#[derive(Debug, Default, PartialEq)]
pub struct Release {
    pub version: String,
    pub preview: bool,
    /// As written in the file.
    pub date: Option<String>,
    pub groups: Vec<Group>,
}

/// Every version that has something to say, newest first. What cannot be read is left out.
pub fn parse(text: &str) -> Vec<Release> {
    let mut releases: Vec<Release> = Vec::new();
    let mut kind = Kind::New;
    // Whether the last line was a bullet, which the next line may go on with.
    let mut open = false;
    let mut readable = false;
    for line in uncommented(text).lines() {
        let line = line.trim();
        if let Some(title) = line.strip_prefix("###") {
            (kind, open) = (Kind::named(title.trim_matches(['#', ' ', ':'])), false);
            continue;
        }
        if let Some(title) = line.strip_prefix("##") {
            let release = release(title);
            readable = release.is_some();
            releases.extend(release);
            (kind, open) = (Kind::New, false);
            continue;
        }
        let Some(release) = releases.last_mut().filter(|_| readable) else { continue };
        if matches!(line, "-" | "*" | "+") {
            open = false;
            continue;
        }
        let bullet = ["- ", "* ", "+ "].iter().find_map(|mark| line.strip_prefix(mark)).map(str::trim);
        match bullet {
            Some(bullet) => {
                let line = item(bullet);
                open = !line.text.is_empty();
                if !open {
                    continue;
                }
                match release.groups.iter_mut().find(|group| group.kind == kind) {
                    Some(group) => group.lines.push(line),
                    None => release.groups.push(Group { kind, lines: vec![line] }),
                }
            }
            None if open && !line.is_empty() && !line.starts_with('#') => {
                let group = release.groups.iter_mut().find(|group| group.kind == kind);
                if let Some(last) = group.and_then(|group| group.lines.last_mut()) {
                    last.text = format!("{} {}", last.text, plain(line));
                }
            }
            None => open = false,
        }
    }
    releases.retain(|release| !release.groups.is_empty());
    releases.sort_by_key(|release| Reverse(order(&release.version)));
    releases
}

/// The text without `<!-- -->` blocks. One that never ends hides the rest, as it does on GitHub.
fn uncommented(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some((before, after)) = rest.split_once("<!--") {
        out.push_str(before);
        rest = after.split_once("-->").map_or("", |(_, after)| after);
    }
    out.push_str(rest);
    out
}

/// `0.1.0 (preview) - 2026-12-28`, with or without a leading `v` or brackets.
fn release(title: &str) -> Option<Release> {
    let words: Vec<&str> = title.split_whitespace().map(|word| word.trim_matches(['[', ']', '(', ')', ','])).collect();
    let version = words.iter().map(|word| word.trim_start_matches(['v', 'V'])).find(|word| is_version(word))?;
    Some(Release {
        version: version.to_owned(),
        preview: words.iter().any(|word| word.eq_ignore_ascii_case("preview")),
        date: words.iter().find(|word| date(word).is_some()).map(|word| (*word).to_owned()),
        groups: Vec::new(),
    })
}

fn is_version(word: &str) -> bool {
    word.starts_with(|c: char| c.is_ascii_digit()) && word.contains('.')
}

/// `[Review] Undo one change` names a view. Brackets around anything else stay in the text.
fn item(text: &str) -> Line {
    let named = text.strip_prefix('[').and_then(|text| text.split_once(']')).and_then(|(name, rest)| {
        let stage = Stage::ALL.iter().find(|(_, label)| label.eq_ignore_ascii_case(name.trim()))?.0;
        Some((stage, rest.trim_start_matches([':', ' '])))
    });
    match named {
        Some((stage, rest)) => Line { text: plain(rest), stage: Some(stage) },
        None => Line { text: plain(text), stage: None },
    }
}

fn plain(text: &str) -> String {
    text.replace("**", "").replace('`', "")
}

/// Sorts `0.10.0` over `0.9.2`, and a release over its own `-beta.1`.
fn order(version: &str) -> (Vec<u64>, bool) {
    let (numbers, suffix) =
        version.split_once('-').map_or((version, None), |(numbers, suffix)| (numbers, Some(suffix)));
    (numbers.split('.').map(|part| part.parse().unwrap_or(0)).collect(), suffix.is_none())
}

fn date(text: &str) -> Option<(u32, usize, u32)> {
    let mut parts = text.split('-');
    let (year, month, day) = (parts.next()?, parts.next()?, parts.next()?);
    let (year, month, day) = (year.parse().ok()?, month.parse::<usize>().ok()?, day.parse().ok()?);
    (parts.next().is_none() && year >= 2000 && (1..=12).contains(&month) && (1..=31).contains(&day))
        .then_some((year, month, day))
}

/// `28 December 2026`, or the text as it came.
pub fn day(text: &str) -> String {
    const MONTHS: [&str; 12] = [
        "January",
        "February",
        "March",
        "April",
        "May",
        "June",
        "July",
        "August",
        "September",
        "October",
        "November",
        "December",
    ];
    date(text).map_or_else(|| text.to_owned(), |(year, month, day)| format!("{day} {} {year}", MONTHS[month - 1]))
}

#[derive(Debug, PartialEq, Eq)]
pub enum Next {
    /// This version is known already.
    Nothing,
    /// Take note of the version without saying anything.
    Remember,
    Show,
}

/// What a launch does. A first launch has nothing to compare with, so it stays quiet, and so does an
/// older version than the last one.
pub fn next(seen: &BTreeSet<String>, version: &str, releases: &[Release]) -> Next {
    let known = seen.iter().filter_map(|fact| fact.strip_prefix(SEEN)).max_by_key(|known| order(known));
    let Some(known) = known else { return Next::Remember };
    if known == version {
        return Next::Nothing;
    }
    let newer = order(version) > order(known);
    if newer && releases.iter().any(|release| release.version == version) { Next::Show } else { Next::Remember }
}

/// Keeps one version, the one running now.
pub fn remember(seen: &mut BTreeSet<String>, version: &str) {
    seen.retain(|fact| !fact.starts_with(SEEN));
    seen.insert(format!("{SEEN}{version}"));
}

#[cfg(test)]
mod tests {
    use super::*;

    const NEWS: &str = include_str!("../../../../../NEWS.md");

    fn seen(facts: &[&str]) -> BTreeSet<String> {
        facts.iter().map(|fact| (*fact).to_owned()).collect()
    }

    #[test]
    fn reads_versions_groups_and_views() {
        let releases = parse(
            "# News\n\nIntro.\n\n## 0.9.0 - 2027-01-02\n### Fixed\n- One\n\n## v0.10.0 (Preview)\n### New\n\
             - [code map] Search with `/`,\n  or with Ctrl+F.\n- [Later] stays\n### Better\n* Faster\n",
        );
        assert_eq!(releases.iter().map(|one| one.version.as_str()).collect::<Vec<_>>(), ["0.10.0", "0.9.0"]);
        assert!(releases[0].preview && releases[0].date.is_none());
        assert_eq!(releases[1].date.as_deref(), Some("2027-01-02"));
        let new = &releases[0].groups[0];
        assert_eq!(new.kind, Kind::New);
        assert_eq!(new.lines[0], Line { text: "Search with /, or with Ctrl+F.".into(), stage: Some(Stage::Map) });
        assert_eq!(new.lines[1], Line { text: "[Later] stays".into(), stage: None });
        assert_eq!(releases[0].groups[1].kind, Kind::Better);
    }

    #[test]
    fn mistakes_cost_only_the_line_they_are_on() {
        assert!(parse("").is_empty());
        assert!(parse("## \n### New\n- lost\n##\n- lost").is_empty());
        assert!(parse("## 1.0.0\nno bullets").is_empty());
        let releases = parse(
            "- stray\n## 1.0.0 - someday\n- no group\n### Oops\n-\n- [ no end\n-\n#### deep\ntext\n## next\n- lost",
        );
        assert_eq!(releases.len(), 1);
        assert_eq!((releases[0].date.as_ref(), releases[0].groups.len()), (None, 1));
        let texts: Vec<_> = releases[0].groups[0].lines.iter().map(|line| line.text.as_str()).collect();
        assert_eq!(texts, ["no group", "[ no end"]);
        assert_eq!(
            parse("## 1.0.0\n<!--\n## 2.0.0\n- hidden\n-->\n- shown <!-- never closed\n- gone")[0].version,
            "1.0.0"
        );
    }

    #[test]
    fn opens_once_after_an_update_and_never_on_a_first_launch() {
        let news = parse("## 0.2.0\n- a\n## 0.1.0\n- b");
        assert_eq!(next(&seen(&["hints:map"]), "0.2.0", &news), Next::Remember);
        assert_eq!(next(&seen(&["news:0.1.0"]), "0.2.0", &news), Next::Show);
        assert_eq!(next(&seen(&["news:0.2.0"]), "0.2.0", &news), Next::Nothing);
        assert_eq!(next(&seen(&["news:0.2.0"]), "0.3.0", &news), Next::Remember);
        assert_eq!(next(&seen(&["news:0.2.0"]), "0.1.0", &news), Next::Remember);
        let mut facts = seen(&["hints:map", "news:0.1.0", "news:0.0.9"]);
        remember(&mut facts, "0.2.0");
        assert_eq!(facts, seen(&["hints:map", "news:0.2.0"]));
    }

    #[test]
    fn dates_are_written_out() {
        assert_eq!(day("2026-12-28"), "28 December 2026");
        assert_eq!(day("2026-13-28"), "2026-13-28");
        assert_eq!(day("soon"), "soon");
    }

    #[test]
    fn the_file_has_this_version_and_every_named_view_exists() {
        let releases = parse(NEWS);
        let current = releases.iter().find(|release| release.version == env!("CARGO_PKG_VERSION"));
        assert!(current.is_some_and(|release| release.date.is_some()));
        let lines = releases.iter().flat_map(|release| &release.groups).flat_map(|group| &group.lines);
        for line in lines {
            assert!(!line.text.starts_with('['), "\"{}\" names a view the app does not have", line.text);
        }
    }
}
