//! Tells pasted output from the user's own words.
//!
//! When in doubt a line counts as the user's, so it is never changed.

use std::ops::Range;

/// Fewer machine-made lines than this in a row are left alone.
const LEAST: usize = 4;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Log,
    Code,
}

/// A pasted part of a text: whole lines, without the fence around them.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Section {
    /// Bytes of the text.
    pub range: Range<usize>,
    /// Lines of the text, counted from one, both ends included.
    pub lines: (usize, usize),
    pub kind: Kind,
    pub fenced: bool,
}

/// Where each line is, without its line break.
fn rows(text: &str) -> Vec<Range<usize>> {
    let mut at = 0;
    let row = |line: &str| {
        let row = at..at + line.len();
        at = row.end + 1;
        row
    };
    text.split('\n').map(row).collect()
}

/// The whole text as one paste, for text the user put in a box of its own. Fences inside keep their meaning.
pub fn everything(text: &str) -> Vec<Section> {
    let found = pasted(text);
    if text.trim().is_empty() || found.iter().any(|section| section.fenced) {
        return found;
    }
    vec![Section { range: 0..text.len(), lines: (1, text.split('\n').count()), kind: Kind::Log, fenced: false }]
}

/// The pasted parts of a text, in order.
pub fn pasted(text: &str) -> Vec<Section> {
    let rows = rows(text);
    let line = |ix: usize| text[rows[ix].clone()].trim_end_matches('\r');
    let mut found = Vec::new();
    let mut loose = 0;
    let mut at = 0;
    while at < rows.len() {
        let Some((ticks, tag)) = opens(line(at)) else {
            at += 1;
            continue;
        };
        let Some(close) = (at + 1..rows.len()).find(|&ix| closes(line(ix), ticks)) else {
            // Without an end nobody can say what is inside.
            unfenced(text, &rows, loose..at, &mut found);
            return found;
        };
        unfenced(text, &rows, loose..at, &mut found);
        if close > at + 1 {
            found.push(Section {
                range: rows[at + 1].start..rows[close - 1].end,
                lines: (at + 2, close),
                kind: kind(tag),
                fenced: true,
            });
        }
        at = close + 1;
        loose = at;
    }
    unfenced(text, &rows, loose..rows.len(), &mut found);
    found
}

fn opens(line: &str) -> Option<(usize, &str)> {
    let line = line.trim_start();
    let ticks = line.bytes().take_while(|&b| b == b'`').count();
    (ticks >= 3 && !line[ticks..].contains('`')).then(|| (ticks, line[ticks..].trim()))
}

fn closes(line: &str, ticks: usize) -> bool {
    let line = line.trim();
    line.len() >= ticks && line.bytes().all(|b| b == b'`')
}

fn kind(tag: &str) -> Kind {
    let logs = ["", "text", "txt", "log", "logs", "console", "terminal", "output", "plaintext", "shell-session"];
    if logs.contains(&tag.to_ascii_lowercase().as_str()) { Kind::Log } else { Kind::Code }
}

#[derive(Clone, Copy, PartialEq)]
enum Look {
    /// Only a program writes this.
    Machine,
    /// Could be part of it.
    Either,
    Blank,
    /// Reads like a sentence.
    Words,
}

fn unfenced(text: &str, rows: &[Range<usize>], span: Range<usize>, found: &mut Vec<Section>) {
    let base = span.start;
    let lines: Vec<&str> = rows[span].iter().map(|row| text[row.clone()].trim_end_matches('\r')).collect();
    let mut looks: Vec<Look> = lines.iter().map(|line| look(line)).collect();
    // The same words three times over are not someone's writing.
    let mut at = 0;
    while at < lines.len() {
        let run = lines[at..].iter().take_while(|line| **line == lines[at]).count();
        if run >= 3 && looks[at] != Look::Blank {
            looks[at..at + run].fill(Look::Machine);
        }
        at += run.max(1);
    }
    let mut at = 0;
    while let Some(first) = looks[at..].iter().position(|look| *look == Look::Machine).map(|ix| at + ix) {
        let mut last = first;
        let mut sure = 1;
        let mut next = first + 1;
        while next < looks.len() && looks[next] != Look::Words {
            if looks[next] == Look::Machine {
                (last, sure) = (next, sure + 1);
            }
            next += 1;
        }
        at = next;
        if sure < LEAST {
            continue;
        }
        // The rest of the last message, up to a gap.
        last += looks[last + 1..next].iter().take_while(|look| **look == Look::Either).count();
        found.push(Section {
            range: rows[base + first].start..rows[base + last].start + lines[last].len(),
            lines: (base + first + 1, base + last + 1),
            kind: Kind::Log,
            fenced: false,
        });
    }
}

fn look(line: &str) -> Look {
    let text = line.trim();
    if text.is_empty() {
        return Look::Blank;
    }
    if is_machine(line, text) {
        return Look::Machine;
    }
    let words = text.split_whitespace();
    let (mut plain, mut all) = (0, 0);
    for word in words.take(40) {
        all += 1;
        let core = word.trim_matches(|c: char| ".,;:!?()'\"".contains(c));
        plain += usize::from(!core.is_empty() && core.chars().all(|c| c.is_alphabetic() || c == '\'' || c == '-'));
    }
    let bullet =
        text.starts_with(['-', '*', '#']) || text.split_once(". ").is_some_and(|(n, _)| n.parse::<u8>().is_ok());
    // A short line such as "Thanks" or "Why?" is as much the user's as a long one.
    if bullet || plain * 5 >= all * 3 { Look::Words } else { Look::Either }
}

fn is_machine(line: &str, text: &str) -> bool {
    if line.contains('\u{1b}') || line.contains('\r') || stamp(line).is_some() || is_frame(text) {
        return true;
    }
    let level = |word: &str| {
        let word = word.trim_matches(|c: char| !c.is_ascii_alphanumeric());
        ["TRACE", "DEBUG", "INFO", "WARN", "WARNING", "ERROR", "FATAL", "NOTICE", "ERR!", "CRITICAL"].contains(&word)
    };
    if text.split_whitespace().take(4).any(level) && !text.ends_with(['?', '.']) {
        return true;
    }
    // "src/a.ts:12:5: message" and "src/a.ts(12,5): message".
    let start = text.split_whitespace().next().unwrap_or_default();
    let placed = start.contains(['/', '\\', '.'])
        && (start.trim_end_matches(':').rsplit(':').next().is_some_and(is_number) && start.contains(':')
            || start
                .trim_end_matches(':')
                .strip_suffix(')')
                .and_then(|s| s.rsplit_once('('))
                .is_some_and(|(_, at)| at.split(',').all(is_number)));
    if placed {
        return true;
    }
    if text.starts_with(['✓', '✗', '✔', '✘', '│', '├', '└', '┌', '╭', '╰', '█', '━']) || text.starts_with("--> ")
    {
        return true;
    }
    let starts = [
        "npm ERR!",
        "npm warn",
        "error[E",
        "Traceback (most recent",
        "Caused by:",
        "warning: unused",
        "FAIL ",
        "PASS ",
    ];
    if starts.iter().any(|start| text.starts_with(start)) {
        return true;
    }
    // Cargo, docker and friends put one verb in front of a name and a version.
    let mut words = text.split_whitespace();
    let verb = [
        "Compiling",
        "Downloading",
        "Downloaded",
        "Checking",
        "Installing",
        "Building",
        "Unpacking",
        "Fetching",
        "Running",
    ];
    if words.next().is_some_and(|word| verb.contains(&word)) && words.next().is_some() && !text.ends_with('.') {
        return text.contains(|c: char| c.is_ascii_digit() || c == '/' || c == '%');
    }
    // "TypeError: x is not a function".
    let head = text.split(':').next().unwrap_or_default();
    text.len() > head.len()
        && !head.contains(' ')
        && head.len() > 5
        && (head.ends_with("Error") || head.ends_with("Exception"))
}

fn is_number(text: &str) -> bool {
    !text.is_empty() && text.bytes().all(|b| b.is_ascii_digit())
}

fn is_frame(text: &str) -> bool {
    if text.starts_with("File \"") && text.contains(", line ") {
        return true;
    }
    if let Some(rest) = text.strip_prefix("at ") {
        let place = rest.rsplit(['(', ' ']).next().unwrap_or(rest).trim_end_matches(')');
        let numbered = place.rsplit(':').next().is_some_and(is_number) && place.contains(':');
        return numbered
            || matches!(place, "native" | "<anonymous>")
            || place.ends_with("Native Method")
            || place.ends_with("Unknown Source");
    }
    // Rust: "  12: core::panicking::panic".
    text.split_once(": ").is_some_and(|(number, name)| is_number(number) && name.contains("::") && !name.contains(' '))
}

/// How many lines the stack frame at the start of these takes, if there is one.
pub(super) fn frame(lines: &[String]) -> Option<usize> {
    let text = lines.first()?.trim();
    if !is_frame(text) {
        return None;
    }
    let indent = |line: &String| line.len() - line.trim_start().len();
    let deeper = |line: &String| !line.trim().is_empty() && indent(line) > indent(&lines[0]);
    if text.starts_with("File \"") {
        // The code of that line, and marks under it.
        let extra = lines[1..].iter().take(3).take_while(|line| deeper(line) && !is_frame(line.trim())).count();
        return Some(1 + extra);
    }
    if !text.starts_with("at ") {
        let place = lines.get(1).is_some_and(|line| line.trim_start().starts_with("at ") && deeper(line));
        return Some(1 + usize::from(place));
    }
    Some(1)
}

/// The time a line starts with, brackets and the space after it included.
pub(super) fn stamp(line: &str) -> Option<Range<usize>> {
    let bytes = line.as_bytes();
    let digits = |at: usize, count: usize| {
        bytes.get(at..at + count).is_some_and(|part| part.iter().all(u8::is_ascii_digit)).then_some(at + count)
    };
    let is = |at: usize, wanted: &[u8]| bytes.get(at).is_some_and(|b| wanted.contains(b));
    let start = usize::from(is(0, b"[("));
    let clock = |at: usize| -> Option<usize> {
        let at = digits(at, 2)?;
        let at = is(at, b":").then(|| digits(at + 1, 2)).flatten()?;
        let mut at = is(at, b":").then(|| digits(at + 1, 2)).flatten()?;
        if is(at, b".,") {
            let more = bytes[at + 1..].iter().take_while(|b| b.is_ascii_digit()).count();
            at += if more > 0 { more + 1 } else { 0 };
        }
        if is(at, b"Z") {
            return Some(at + 1);
        }
        let zone = if is(at, b" ") { at + 1 } else { at };
        if is(zone, b"+-")
            && let Some(hours) = digits(zone + 1, 2)
        {
            return digits(if is(hours, b":") { hours + 1 } else { hours }, 2).or(Some(at));
        }
        Some(at)
    };
    let date = |at: usize| -> Option<usize> {
        let at = digits(at, 4)?;
        let at = is(at, b"-/").then(|| digits(at + 1, 2)).flatten()?;
        is(at, b"-/").then(|| digits(at + 1, 2)).flatten()
    };
    let syslog = |at: usize| -> Option<usize> {
        let months = ["Jan ", "Feb ", "Mar ", "Apr ", "May ", "Jun ", "Jul ", "Aug ", "Sep ", "Oct ", "Nov ", "Dec "];
        let month = bytes.get(at..at + 4)?;
        if !months.iter().any(|name| name.as_bytes() == month) {
            return None;
        }
        let day = at + 4 + usize::from(is(at + 4, b" "));
        let day = digits(day, 2).or_else(|| digits(day, 1))?;
        is(day, b" ").then(|| clock(day + 1)).flatten()
    };
    // The kernel counts seconds: "[   12.345678]".
    let seconds = || -> Option<usize> {
        let at = start + bytes[start..].iter().take_while(|b| **b == b' ').count();
        let whole = bytes[at..].iter().take_while(|b| b.is_ascii_digit()).count();
        let point = at + whole;
        let rest = bytes.get(point + 1..)?.iter().take_while(|b| b.is_ascii_digit()).count();
        let end = point + 1 + rest;
        (start == 1 && whole > 0 && is(point, b".") && rest >= 3 && is(end, b"]")).then_some(end)
    };
    let dated = date(start).and_then(|at| if is(at, b"T _") { clock(at + 1) } else { None });
    let mut end = dated.or_else(|| clock(start)).or_else(|| syslog(start)).or_else(seconds)?;
    if start == 1 {
        end = is(end, b"])").then_some(end + 1)?;
    }
    if end < bytes.len() && !is(end, b" \t|:,") {
        return None;
    }
    let rest = bytes[end..].iter().take_while(|b| b" \t|:,".contains(b)).count();
    Some(0..end + rest)
}
