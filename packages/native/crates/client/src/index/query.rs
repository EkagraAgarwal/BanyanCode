//! What the user typed, read as words, "phrases" and filters such as `tool:shell` or `after:yesterday`.

use std::ops::Range;

use super::words;
use crate::model::{Millis, ToolKind};

const HOUR: Millis = 3_600_000.0;
const DAY: Millis = 24.0 * HOUR;

/// The present and how far local time is ahead of UTC, both in milliseconds.
#[derive(Clone, Copy, Debug, Default)]
pub struct Clock {
    pub now: Millis,
    pub offset: Millis,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Term {
    /// The start of a word.
    Word(String),
    /// Text that must appear exactly, apart from its case.
    Phrase(String),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum State {
    Failed,
    Running,
    Message,
    Thinking,
    Files,
    Session,
    Tool(ToolKind),
}

#[derive(Clone, Debug, PartialEq)]
pub enum Test {
    Agent(String),
    Tool(String),
    File(String),
    Is(State),
    /// Written by the user.
    Mine,
    /// From the first moment up to, but not including, the second.
    Between(Millis, Millis),
}

#[derive(Clone, Debug, PartialEq)]
pub struct Filter {
    pub not: bool,
    pub test: Test,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Query {
    pub terms: Vec<Term>,
    pub filters: Vec<Filter>,
    /// Filters that could not be read, in words for the user.
    pub problems: Vec<String>,
}

const KEYS: [&str; 8] = ["agent", "tool", "file", "is", "from", "before", "after", "on"];

/// Words `is:` understands. The first of each group is the one offered.
const STATES: &[(&[&str], State)] = &[
    (&["failed", "fail", "error", "errors"], State::Failed),
    (&["running", "live"], State::Running),
    (&["message", "messages"], State::Message),
    (&["thinking", "reasoning"], State::Thinking),
    (&["files", "file", "changed"], State::Files),
    (&["session", "sessions"], State::Session),
];

const TOOLS: &[(&[&str], ToolKind)] = &[
    (&["read", "reading"], ToolKind::Read),
    (&["search", "searching"], ToolKind::Search),
    (&["edit", "edits", "write"], ToolKind::Edit),
    (&["shell", "command", "commands"], ToolKind::Shell),
    (&["verify", "check", "checks"], ToolKind::Verify),
    (&["web"], ToolKind::Web),
    (&["agent", "agents", "task"], ToolKind::Agent),
    (&["other"], ToolKind::Other),
];

pub fn tool_kind(word: &str) -> Option<ToolKind> {
    TOOLS.iter().find(|(words, _)| words.contains(&word)).map(|(_, kind)| *kind)
}

fn state(word: &str) -> Option<State> {
    let known = STATES.iter().find(|(words, _)| words.contains(&word)).map(|(_, state)| *state);
    known.or_else(|| tool_kind(word).map(State::Tool))
}

/// The values worth offering for a filter whose values are fixed.
pub(super) fn values(key: &str) -> Vec<&'static str> {
    match key {
        "tool" => TOOLS.iter().map(|(words, _)| words[0]).collect(),
        "is" => STATES.iter().map(|(words, _)| words[0]).chain(["edit", "shell"]).collect(),
        "from" => vec!["me", "agent"],
        "before" | "after" | "on" => vec!["today", "yesterday", "3d", "1w"],
        _ => Vec::new(),
    }
}

/// One word of the query with its quotes, and what it is a filter for.
#[derive(Debug, PartialEq)]
pub(super) struct Piece<'a> {
    pub range: Range<usize>,
    pub key: Option<&'static str>,
    pub value: &'a str,
    not: bool,
    quoted: bool,
}

pub(super) fn pieces(raw: &str) -> Vec<Piece<'_>> {
    let mut found = Vec::new();
    let mut start = None;
    let mut quoted = false;
    for (at, letter) in raw.char_indices().chain([(raw.len(), ' ')]) {
        let ends = letter.is_whitespace() && !quoted || at == raw.len();
        if ends && let Some(from) = start.take() {
            found.push(piece(raw, from..at));
        }
        if ends {
            continue;
        }
        start.get_or_insert(at);
        if letter == '"' {
            quoted = !quoted;
        }
    }
    found
}

fn piece(raw: &str, range: Range<usize>) -> Piece<'_> {
    let text = &raw[range.clone()];
    let (not, bare) = text.strip_prefix('-').map_or((false, text), |rest| (true, rest));
    let keyed = bare
        .split_once(':')
        .and_then(|(key, value)| Some((*KEYS.iter().find(|known| known.eq_ignore_ascii_case(key))?, value)));
    match keyed {
        Some((key, value)) => {
            Piece { range, key: Some(key), value: value.trim_matches('"'), not, quoted: value.starts_with('"') }
        }
        None => Piece { range, key: None, value: text.trim_matches('"'), not: false, quoted: text.starts_with('"') },
    }
}

/// `agent:coder`, with quotes when the value needs them.
pub fn filter(key: &str, value: &str) -> String {
    if value.contains(char::is_whitespace) { format!("{key}:\"{value}\"") } else { format!("{key}:{value}") }
}

/// The unfinished filter at the end, such as `agent:co`.
pub(super) fn unfinished(raw: &str) -> Option<Piece<'_>> {
    pieces(raw).pop().filter(|piece| piece.key.is_some() && piece.range.end == raw.len())
}

pub fn has(raw: &str, filter: &str) -> bool {
    pieces(raw).iter().any(|piece| raw[piece.range.clone()].eq_ignore_ascii_case(filter))
}

/// Takes a filter out, or puts it in place of the unfinished one at the end. Ends with a space, ready to type on.
pub fn toggle(raw: &str, filter: &str) -> String {
    let had = has(raw, filter);
    let half = unfinished(raw).map(|piece| piece.range);
    let mut kept: Vec<&str> = pieces(raw)
        .into_iter()
        .filter(|piece| {
            let text = &raw[piece.range.clone()];
            let replaced = Some(&piece.range) == half.as_ref()
                && filter.get(..text.len()).is_some_and(|start| start.eq_ignore_ascii_case(text));
            !text.eq_ignore_ascii_case(filter) && !replaced
        })
        .map(|piece| &raw[piece.range])
        .collect();
    if !had {
        kept.push(filter);
    }
    let mut next = kept.join(" ");
    if !next.is_empty() {
        next.push(' ');
    }
    next
}

impl Query {
    pub fn parse(raw: &str, clock: Clock) -> Self {
        let mut query = Self::default();
        for piece in pieces(raw) {
            let value = piece.value.trim().to_lowercase();
            let Some(key) = piece.key else {
                query.terms.extend(term(piece.value, piece.quoted));
                continue;
            };
            if value.is_empty() {
                continue;
            }
            match test(key, &value, clock) {
                Some(test) => query.filters.push(Filter { not: piece.not, test }),
                None if key == "is" => {
                    query.problems.push(format!("is:{value} is not known. Try is:failed, is:edit or is:running."));
                }
                None => query.problems.push(format!("{key}:{value} is not a date. Try today, 3d or 2026-12-20.")),
            }
        }
        query
    }

    pub fn is_empty(&self) -> bool {
        self.terms.is_empty() && self.filters.is_empty()
    }
}

fn term(text: &str, quoted: bool) -> Option<Term> {
    let lower = text.to_lowercase();
    let mut count = 0;
    words::split(&lower, false, |_, _| count += 1);
    // A sentence pasted in carries its punctuation along.
    let bare = if count == 0 || quoted { lower.trim() } else { lower.trim_matches([',', '.', ';', '!', '?', ':']) };
    if bare.is_empty() {
        return None;
    }
    let plain = count == 1 && !quoted && bare.chars().all(char::is_alphanumeric);
    Some(if plain { Term::Word(bare.to_owned()) } else { Term::Phrase(bare.to_owned()) })
}

fn test(key: &str, value: &str, clock: Clock) -> Option<Test> {
    match key {
        "agent" => Some(Test::Agent(value.to_owned())),
        "tool" => Some(Test::Tool(value.to_owned())),
        "file" => Some(Test::File(value.replace('\\', "/"))),
        "is" => state(value).map(Test::Is),
        "from" => Some(match value {
            "me" | "you" | "user" => Test::Mine,
            "agent" | "agents" => Test::Agent(String::new()),
            name => Test::Agent(name.to_owned()),
        }),
        "before" => span(value, clock).map(|(from, _)| Test::Between(Millis::NEG_INFINITY, from)),
        "after" => span(value, clock).map(|(from, _)| Test::Between(from, Millis::INFINITY)),
        _ => span(value, clock).map(|(from, to)| Test::Between(from, to)),
    }
}

/// The time a date word covers: a whole local day, or everything since some hours ago.
fn span(text: &str, clock: Clock) -> Option<(Millis, Millis)> {
    let today = ((clock.now + clock.offset) / DAY).floor();
    let day = |day: f64| (day * DAY - clock.offset, (day + 1.0) * DAY - clock.offset);
    match text {
        "today" => return Some(day(today)),
        "yesterday" => return Some(day(today - 1.0)),
        _ => {}
    }
    if let Some((count, unit)) = text.char_indices().last().map(|(at, unit)| (&text[..at], unit))
        && let Ok(count) = count.parse::<u16>()
    {
        let count = f64::from(count);
        match unit {
            'h' => return Some((clock.now - count * HOUR, Millis::INFINITY)),
            'd' => return Some(day(today - count)),
            'w' => return Some(day(today - 7.0 * count)),
            _ => {}
        }
    }
    let mut parts = text.split('-').map(|part| part.parse::<i64>().ok());
    let (Some(Some(year)), Some(Some(month)), Some(Some(date)), None) =
        (parts.next(), parts.next(), parts.next(), parts.next())
    else {
        return None;
    };
    calendar_day(year, month, date).map(|number| day(number as f64))
}

/// Days since 1970-01-01, or nothing for a date that does not exist.
fn calendar_day(year: i64, month: i64, day: i64) -> Option<i64> {
    let leap = year % 4 == 0 && (year % 100 != 0 || year % 400 == 0);
    let longest = match month {
        2 => 28 + i64::from(leap),
        4 | 6 | 9 | 11 => 30,
        1..=12 => 31,
        _ => return None,
    };
    if !(1970..=9999).contains(&year) || !(1..=longest).contains(&day) {
        return None;
    }
    // Counting years from March puts the leap day at the end of the year.
    let (year, month) = if month > 2 { (year, month - 3) } else { (year - 1, month + 9) };
    let days = 365 * year + year / 4 - year / 100 + year / 400 + (153 * month + 2) / 5 + day - 1;
    Some(days - 719_468)
}

/// The local year, month and day of a moment.
pub fn date(at: Millis, clock: Clock) -> (i64, u8, u8) {
    let days = ((at + clock.offset) / DAY).floor() as i64 + 719_468;
    let era = days.div_euclid(146_097);
    let of_era = days.rem_euclid(146_097);
    let year = (of_era - of_era / 1_460 + of_era / 36_524 - of_era / 146_096) / 365;
    let of_year = of_era - (365 * year + year / 4 - year / 100);
    let month = (5 * of_year + 2) / 153;
    let day = of_year - (153 * month + 2) / 5 + 1;
    let (month, next) = if month < 10 { (month + 3, 0) } else { (month - 9, 1) };
    (year + era * 400 + next, month as u8, day as u8)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 2026-12-28 18:00 UTC.
    const NOW: Millis = 1_798_480_800_000.0;

    fn parse(raw: &str) -> Query {
        Query::parse(raw, Clock { now: NOW, offset: 0.0 })
    }

    fn tests(raw: &str) -> Vec<Test> {
        parse(raw).filters.into_iter().map(|filter| filter.test).collect()
    }

    #[test]
    fn words_phrases_and_code() {
        let word = |text: &str| Term::Word(text.to_owned());
        let phrase = |text: &str| Term::Phrase(text.to_owned());
        assert_eq!(parse("Session  cookie").terms, [word("session"), word("cookie")]);
        assert_eq!(parse("\"Session Cookie\" set").terms, [phrase("session cookie"), word("set")]);
        assert_eq!(parse("src/auth/login.ts fn(").terms, [phrase("src/auth/login.ts"), phrase("fn(")]);
        assert_eq!(parse("Fixed, thanks.").terms, [word("fixed"), word("thanks")]);
        assert_eq!(parse("\"half open").terms, [phrase("half open")]);
        assert_eq!(parse("std::fs https://x.dev").filters, []);
        assert!(parse("  \"\" ").is_empty());
    }

    #[test]
    fn filters_with_their_words() {
        assert_eq!(tests("agent:Coder"), [Test::Agent("coder".into())]);
        assert_eq!(tests("agent:\"Code Reviewer\""), [Test::Agent("code reviewer".into())]);
        assert_eq!(tests("Tool:shell FILE:src\\auth"), [Test::Tool("shell".into()), Test::File("src/auth".into())]);
        assert_eq!(tests("is:failed is:edit"), [Test::Is(State::Failed), Test::Is(State::Tool(ToolKind::Edit))]);
        assert_eq!(tests("from:me"), [Test::Mine]);
        assert!(parse("-tool:shell").filters[0].not);
        assert_eq!(parse("ls -la").terms, [Term::Word("ls".into()), Term::Phrase("-la".into())]);
        assert!(parse("agent:").is_empty());
    }

    #[test]
    fn dates_are_local_days() {
        let midnight = 1_798_416_000_000.0;
        assert_eq!(tests("on:today"), [Test::Between(midnight, midnight + DAY)]);
        assert_eq!(tests("on:2026-12-28"), tests("on:today"));
        assert_eq!(tests("after:yesterday"), [Test::Between(midnight - DAY, Millis::INFINITY)]);
        assert_eq!(tests("before:2026-12-20"), [Test::Between(Millis::NEG_INFINITY, midnight - 8.0 * DAY)]);
        assert_eq!(tests("after:3d"), [Test::Between(midnight - 3.0 * DAY, Millis::INFINITY)]);
        assert_eq!(tests("after:2h"), [Test::Between(NOW - 2.0 * HOUR, Millis::INFINITY)]);
        // Nine hours east it is already the 29th.
        let east = Query::parse("on:today", Clock { now: NOW, offset: 9.0 * HOUR });
        assert_eq!(east.filters[0].test, Test::Between(midnight + 15.0 * HOUR, midnight + 39.0 * HOUR));
        assert_eq!(calendar_day(1970, 1, 1), Some(0));
        for number in (0..40_000).step_by(13) {
            let (year, month, day) = date(number as f64 * DAY, Clock::default());
            assert_eq!(calendar_day(year, month.into(), day.into()), Some(number));
        }
        assert_eq!(calendar_day(2000, 3, 1), Some(11_017));
        assert_eq!(calendar_day(2026, 2, 29), None);
        assert_eq!(calendar_day(2028, 2, 29).map(|day| day + 1), calendar_day(2028, 3, 1));
    }

    #[test]
    fn says_what_it_could_not_read() {
        let query = parse("before:whenever is:blue login");
        assert_eq!(query.problems.len(), 2);
        assert!(query.problems[0].starts_with("before:whenever is not a date"));
        assert_eq!(query.terms, [Term::Word("login".into())]);
        assert!(query.filters.is_empty());
    }

    #[test]
    fn chips_go_in_and_out() {
        assert_eq!(toggle("login", "is:failed"), "login is:failed ");
        assert_eq!(toggle("login is:failed ", "is:failed"), "login ");
        assert_eq!(toggle("login agent:co", "agent:coder"), "login agent:coder ");
        assert_eq!(toggle("agent:scout", "agent:coder"), "agent:scout agent:coder ");
        assert_eq!(toggle("agent:", "agent:\"code reviewer\""), "agent:\"code reviewer\" ");
        assert_eq!(toggle("agent:\"code reviewer\"", "agent:\"code reviewer\""), "");
        assert_eq!(toggle("login\"", "é:x"), "login\" é:x ");
    }
}
