//! Reads labelled answers ("Doing: ...") in whatever shape an agent writes them.

/// Other words agents use for a label, so a loose answer still lands in its column.
const ALIASES: &[(&str, &[&str])] = &[
    ("doing", &["what i am doing", "what i'm doing", "current task", "currently", "working on", "status", "now"]),
    (
        "in the way",
        &[
            "what is in my way",
            "in my way",
            "waiting on",
            "waiting for",
            "blocked by",
            "blockers",
            "blocker",
            "blocked",
        ],
    ),
    ("next", &["what is next", "what's next", "next steps", "next step", "next up", "after that"]),
    ("files", &["files i will change next", "files i will change", "files next", "next files", "will change"]),
    ("why", &["reason", "because"]),
    ("least sure", &["least sure about", "unsure about", "not sure about", "uncertain"]),
    ("how to check", &["check", "to check", "how to be sure"]),
    ("done", &["done so far", "finished", "state"]),
    ("watch out", &["watch out for", "careful", "gotchas", "pitfalls"]),
];

const NOTHING: &[&str] = &[
    "",
    "-",
    "none",
    "nothing",
    "nothing right now",
    "nothing at the moment",
    "nothing yet",
    "no",
    "n/a",
    "na",
    "no blockers",
    "not blocked",
    "nothing is in my way",
    "nothing is in the way",
    "nothing blocking",
    "clear",
];

/// One entry per label, `None` where the answer has no such line. All `None` means it ignored the form.
pub fn split(text: &str, labels: &[String]) -> Vec<Option<String>> {
    if labels.is_empty() {
        return Vec::new();
    }
    if let Some(found) = from_json(text, labels) {
        return found;
    }
    // Only ASCII changes case here, so positions still fit the original text.
    let lower = text.to_ascii_lowercase().replace('\u{2019}', "'\0\0");
    let text = &text.replace('\u{2019}', "'\0\0");
    let mut marks: Vec<(usize, usize, usize)> = Vec::new();
    for (column, label) in labels.iter().enumerate() {
        for name in names(label) {
            for (at, _) in lower.match_indices(name.as_str()) {
                if let Some(end) = mark(&lower, at, at + name.len()) {
                    marks.push((at, end, column));
                }
            }
        }
    }
    // The longest name wins where several start or overlap.
    marks.sort_by_key(|&(at, end, _)| (at, usize::MAX - end));
    let mut kept: Vec<(usize, usize, usize)> = Vec::new();
    for found in marks {
        if kept.last().is_none_or(|last| found.0 >= last.1) {
            kept.push(found);
        }
    }
    let mut out = vec![None; labels.len()];
    for (ix, &(_, start, column)) in kept.iter().enumerate() {
        let stop = kept.get(ix + 1).map_or(text.len(), |next| next.0);
        let value = tidy(&text[start..stop]);
        let slot: &mut Option<String> = &mut out[column];
        if slot.as_ref().is_none_or(String::is_empty) {
            *slot = Some(value);
        }
    }
    out
}

/// "None", "Nothing right now." and the like.
pub fn is_nothing(value: &str) -> bool {
    let plain = value.trim().trim_end_matches(['.', '!']).trim().to_lowercase();
    NOTHING.contains(&plain.as_str())
}

fn names(label: &str) -> Vec<String> {
    let label = label.trim().to_ascii_lowercase();
    let known = ALIASES.iter().find(|(name, _)| *name == label).map_or(&[][..], |(_, others)| others);
    let mut names: Vec<String> = known.iter().map(|&name| name.to_owned()).collect();
    if !label.is_empty() {
        names.push(label);
    }
    names
}

/// Where the value starts when a label really stands at `from..to`.
fn mark(lower: &str, from: usize, to: usize) -> Option<usize> {
    let before = lower[..from].trim_end_matches(|c: char| "*_`#>\"'([ \t-•".contains(c) || c.is_ascii_digit());
    let numbered = before.trim_end_matches(['.', ')']).trim_end_matches(|c: char| c.is_ascii_digit() || c == ' ');
    let line = before.is_empty() || before.ends_with('\n') || numbered.is_empty() || numbered.ends_with('\n');
    let glued = lower[..from].chars().next_back().is_some_and(char::is_alphanumeric);
    if glued || !(line || before.ends_with(['.', ';', '|', ',', '!', '?'])) {
        return None;
    }
    let rest = &lower[to..];
    let after = rest.trim_start_matches(|c: char| "*_`\"')] \t?".contains(c));
    let at = lower.len() - after.len();
    let value = |mark: char| at + mark.len_utf8();
    match after.chars().next() {
        Some(':') => Some(value(':')),
        None if line => Some(at),
        Some('\n') if line => Some(value('\n')),
        Some(sign @ ('=' | '|' | '\u{2013}' | '\u{2014}')) if line => Some(value(sign)),
        Some('-') if line && rest.starts_with([' ', '*']) => Some(value('-')),
        _ => None,
    }
}

fn from_json(text: &str, labels: &[String]) -> Option<Vec<Option<String>>> {
    let object = text.get(text.find('{')?..=text.rfind('}')?)?;
    let serde_json::Value::Object(map) = serde_json::from_str(object).ok()? else { return None };
    let clean = |key: &str| key.to_ascii_lowercase().replace(['_', '-'], " ");
    let found: Vec<_> = labels
        .iter()
        .map(|label| {
            let names = names(label);
            let value = map.iter().find(|(key, _)| names.contains(&clean(key)))?.1;
            Some(match value {
                serde_json::Value::String(text) => text.trim().to_owned(),
                serde_json::Value::Array(items) => {
                    items.iter().filter_map(|item| item.as_str()).collect::<Vec<_>>().join(", ")
                }
                serde_json::Value::Null => String::new(),
                other => other.to_string(),
            })
        })
        .collect();
    found.iter().any(Option::is_some).then_some(found)
}

/// One line of plain text: list marks, emphasis and line breaks go, words stay.
fn tidy(value: &str) -> String {
    let lines = value.replace("'\0\0", "\u{2019}").replace("**", "").replace("__", "");
    let lines = lines
        .lines()
        .map(|line| line.trim().trim_start_matches(['-', '*', '#', '>', '\u{2022}', '|']).trim_end_matches('|').trim())
        .filter(|line| !line.is_empty() && !line.starts_with("```") && !is_number(line));
    let mut joined = String::new();
    for line in lines {
        if !joined.is_empty() {
            joined.push_str(if joined.ends_with(['.', ',', ';', ':', '?']) { " " } else { ", " });
        }
        joined.push_str(line);
    }
    joined.trim_matches(|c: char| c.is_whitespace() || c == '*' || c == '_').trim_end_matches([',', ' ']).to_owned()
}

/// What is left of "2." in front of the next label.
fn is_number(line: &str) -> bool {
    line.strip_suffix(['.', ')']).is_some_and(|digits| digits.chars().all(|c| c.is_ascii_digit()))
}

/// File paths and file names a text mentions, without line numbers.
pub fn paths(text: &str) -> Vec<String> {
    let mut found: Vec<String> = Vec::new();
    for word in text.split(|c: char| c.is_whitespace() || "`\"'()[]{}<>,;*|".contains(c)) {
        let word = word.trim_end_matches(['.', ':', '!', '?']).trim_start_matches("./").replace('\\', "/");
        let word = word.split(":").next().filter(|head| head.len() > 1).map_or(word.clone(), str::to_owned);
        if !looks_like_file(&word) || found.contains(&word) {
            continue;
        }
        found.push(word);
    }
    found
}

fn looks_like_file(word: &str) -> bool {
    let name = word.rsplit('/').next().unwrap_or(word);
    let Some((stem, extension)) = name.rsplit_once('.') else { return false };
    let short = (1..=5).contains(&extension.len()) && extension.chars().all(|c| c.is_ascii_alphanumeric());
    let worded = extension.chars().any(|c| c.is_ascii_alphabetic());
    let host = word.contains("://") || word.starts_with("www.");
    let latin = matches!(word.to_ascii_lowercase().as_str(), "e.g" | "i.e" | "a.m" | "p.m");
    short && worded && !stem.is_empty() && !host && !latin
}

/// The same file, also when one agent gives only its last part.
pub fn same_file(a: &str, b: &str) -> bool {
    let tail = |long: &str, short: &str| long.strip_suffix(short).is_some_and(|head| head.ends_with('/'));
    a == b || tail(a, b) || tail(b, a)
}

const COMMON: &[&str] = &[
    "about", "added", "after", "again", "already", "also", "and", "answer", "before", "being", "both", "change",
    "changes", "changing", "check", "checking", "code", "could", "does", "done", "file", "files", "finish", "first",
    "from", "have", "into", "just", "land", "lands", "make", "makes", "more", "need", "needs", "next", "nothing",
    "only", "other", "over", "ready", "running", "same", "should", "some", "still", "tell", "test", "tests", "than",
    "that", "their", "them", "then", "there", "they", "this", "those", "until", "wait", "waiting", "what", "when",
    "where", "which", "will", "with", "work", "working", "would", "write", "writing", "your",
];

/// The words that carry meaning, roughly stemmed, in order and without repeats.
pub fn keywords(text: &str) -> Vec<String> {
    let mut words: Vec<String> = Vec::new();
    for word in text.split(|c: char| !c.is_alphanumeric() && c != '_') {
        let word = word.to_lowercase();
        if word.chars().count() < 4 || COMMON.contains(&word.as_str()) {
            continue;
        }
        let stem = ["ing", "ies", "ed", "es", "s"]
            .iter()
            .find_map(|end| word.strip_suffix(end).filter(|stem| stem.chars().count() >= 4))
            .unwrap_or(&word)
            .to_owned();
        if !words.contains(&stem) {
            words.push(stem);
        }
    }
    words
}

/// Share of words two texts have in common, 0 to 1.
pub fn likeness(a: &str, b: &str) -> f32 {
    let (a, b) = (keywords(a), keywords(b));
    let shared = a.iter().filter(|word| b.contains(word)).count();
    let all = a.len() + b.len() - shared;
    if all == 0 { 0.0 } else { shared as f32 / all as f32 }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn labels() -> Vec<String> {
        ["Doing", "In the way", "Next"].map(str::to_owned).to_vec()
    }

    fn columns(text: &str) -> [String; 3] {
        let mut found = split(text, &labels()).into_iter().map(|value| value.unwrap_or_else(|| "?".into()));
        std::array::from_fn(|_| found.next().unwrap_or_default())
    }

    #[test]
    fn labelled_lines_split_into_columns() {
        let answer = "Doing: rotating refresh tokens\nIn the way: nothing\nNext: src/auth/password-login.ts";
        assert_eq!(columns(answer), ["rotating refresh tokens", "nothing", "src/auth/password-login.ts"]);
    }

    #[test]
    fn markdown_lists_headings_and_other_words_still_parse() {
        let bold = "Sure.\n\n- **Doing:** the cookie\n- **In the way**: waiting for `tokens.ts`\n* **Next**: tests";
        assert_eq!(columns(bold), ["the cookie", "waiting for `tokens.ts`", "tests"]);
        let headings =
            "### Currently\nMoving routes.\n### Blockers\n- old files in dist\n- no build\n### Next steps\nPush";
        assert_eq!(columns(headings), ["Moving routes.", "old files in dist, no build", "Push"]);
        let numbered = "1. Doing - the parser\n2. Blocked by - the alias\n3. Next up - Excel";
        assert_eq!(columns(numbered), ["the parser", "the alias", "Excel"]);
        let dashes = "**What I\u{2019}m doing** \u{2014} the table\nNEXT: sort it";
        assert_eq!(columns(dashes), ["the table", "?", "sort it"]);
    }

    #[test]
    fn one_line_and_json_answers_parse() {
        let line = "Doing: the search page. In the way: the order test. Next: raise the limit.";
        assert_eq!(columns(line), ["the search page.", "the order test.", "raise the limit."]);
        let json = "```json\n{\"doing\": \"parser\", \"in_the_way\": null, \"next\": [\"a.ts\", \"b.ts\"]}\n```";
        assert_eq!(columns(json), ["parser", "", "a.ts, b.ts"]);
    }

    #[test]
    fn prose_is_not_forced_into_columns() {
        let prose = "The cookie lasts 15 minutes now. I will do the callers next and I am not blocked by anything.";
        assert!(split(prose, &labels()).iter().all(Option::is_none));
        assert!(split("", &labels()).iter().all(Option::is_none));
        assert!(split("Doing: x", &[]).is_empty());
        assert_eq!(columns("Doing: what's next: nothing")[0], "what's next: nothing");
    }

    #[test]
    fn nothing_is_understood() {
        assert!(is_nothing(" Nothing. ") && is_nothing("n/a") && is_nothing(""));
        assert!(!is_nothing("Nothing works until the alias is fixed"));
    }

    #[test]
    fn files_are_found_and_compared() {
        let text =
            "I will edit `src/auth/session.ts:27`, then session.ts and .\\src\\a.rs. See https://x.io/a.ts, e.g. v1.2";
        assert_eq!(paths(text), ["src/auth/session.ts", "session.ts", "src/a.rs"]);
        assert!(same_file("src/auth/session.ts", "session.ts"));
        assert!(!same_file("src/auth/my-session.ts", "session.ts"));
    }

    #[test]
    fn words_compare_by_meaning_not_by_filler() {
        assert_eq!(keywords("Waiting for the refresh tokens, then token rotation"), ["refresh", "token", "rotation"]);
        assert!(likeness("the order test fails", "order test still failing") > 0.2);
        assert_eq!(likeness("a", "b"), 0.0);
    }
}
