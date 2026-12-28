//! One function for each step. Notes about what was left out stand in square brackets.

use std::hash::{Hash, Hasher};
use std::ops::Range;

use rustc_hash::FxHasher;

use super::super::grouped;
use super::paste::{frame, stamp};

/// A log shorter than this stays whole.
const LONG: usize = 240;
/// Lines kept at each end of a longer one.
const END: usize = 90;
/// Lines with errors kept out of the middle.
const RESCUED: usize = 24;
/// Characters of one line before its middle goes too.
const WIDE: usize = 1600;
/// Frames kept from the start of a trace, and at most from the project itself.
const FRAMES: usize = 3;
const OWN: usize = 10;
/// The longest group of lines that is folded when it repeats.
const PERIOD: usize = 6;

/// Removes escape codes, and all but the last state of lines that a carriage return drew again.
pub fn plain(lines: &[String]) -> Vec<String> {
    let clean = |line: &String| {
        if !line.contains(|c: char| c.is_control() && c != '\t') {
            return line.clone();
        }
        let line = codes(line);
        line.rsplit('\r').find(|state| !state.trim().is_empty()).unwrap_or_default().to_owned()
    };
    lines.iter().map(clean).collect()
}

fn codes(line: &str) -> String {
    let mut out = String::with_capacity(line.len());
    let mut chars = line.chars();
    while let Some(c) = chars.next() {
        match c {
            '\u{1b}' => match chars.next() {
                Some('[') => while chars.next().is_some_and(|c| !('@'..='~').contains(&c)) {},
                // A title or a link, ended by a bell or by an escape and a backslash.
                Some(']') => while chars.next().is_some_and(|c| c != '\u{7}' && c != '\\') {},
                Some('(' | ')') => {
                    chars.next();
                }
                _ => {}
            },
            '\u{8}' => {
                out.pop();
            }
            '\t' | '\r' => out.push(c),
            c if c.is_control() => {}
            c => out.push(c),
        }
    }
    out
}

fn blank(line: &String) -> bool {
    line.trim().is_empty()
}

/// Cuts times from the start of lines, and whatever start all lines share, and notes both once.
pub fn prefixes(lines: &[String]) -> Vec<String> {
    let mut out = lines.to_vec();
    let mut times: Option<(String, String)> = None;
    let mut shared = String::new();
    // Containers write their name before the time, loggers after it, so each may uncover the other.
    for _ in 0..3 {
        let found = cut_times(&mut out);
        let start = cut_shared(&mut out);
        if found.is_none() && start.is_empty() {
            break;
        }
        times = times.or(found);
        shared.push_str(&start);
    }
    let shared = shared.split_whitespace().collect::<Vec<_>>().join(" ");
    let note = match (&times, shared.is_empty()) {
        (None, true) => return lines.to_vec(),
        (Some((first, last)), true) => format!("[times cut, from {first} to {last}]"),
        (None, false) => format!("[every line started with \"{shared}\"]"),
        (Some((first, last)), false) => {
            format!("[every line started with \"{shared}\" and a time, from {first} to {last}]")
        }
    };
    let saved: usize = lines.iter().zip(&out).map(|(a, b)| a.len() - b.len()).sum();
    if saved <= note.len() {
        return lines.to_vec();
    }
    let at = out.iter().position(|line| !blank(line)).unwrap_or(0);
    out.insert(at, note);
    out
}

/// Most lines must start with a time. The ones that do not are messages of several lines.
fn cut_times(lines: &mut [String]) -> Option<(String, String)> {
    let written = lines.iter().filter(|line| !blank(line)).count();
    let stamps: Vec<Option<Range<usize>>> = lines.iter().map(|line| stamp(line)).collect();
    let count = stamps.iter().flatten().count();
    if count < 3 || count * 2 < written {
        return None;
    }
    let name = |line: &String, range: &Range<usize>| {
        line[..range.end].trim().trim_matches(|c| "[]()".contains(c)).trim().to_owned()
    };
    let mut ends = lines.iter().zip(&stamps).filter_map(|(line, range)| Some(name(line, range.as_ref()?)));
    let first = ends.next()?;
    let last = ends.last().unwrap_or_else(|| first.clone());
    for (line, range) in lines.iter_mut().zip(&stamps) {
        if let Some(range) = range {
            line.replace_range(range.clone(), "");
        }
    }
    Some((first, last))
}

fn cut_shared(lines: &mut [String]) -> String {
    let mut written = lines.iter().filter(|line| !blank(line));
    let Some(first) = written.next() else { return String::new() };
    let mut length = first.len();
    let mut count = 1;
    for line in written {
        let same = first.bytes().zip(line.bytes()).take(length).take_while(|(a, b)| a == b).count();
        length = same;
        count += 1;
        if length < 4 {
            return String::new();
        }
    }
    // Half a time must not go with it: the times are cut on their own.
    let words = first.match_indices(' ').map(|(ix, _)| ix + 1).take_while(|ix| *ix < length);
    length = std::iter::once(0).chain(words).find(|ix| stamp(&first[*ix..]).is_some()).unwrap_or(length);
    // Whole words only, and never the message itself.
    let cut = first.as_bytes()[..length].iter().rposition(|b| b" \t]|:>".contains(b)).map_or(0, |ix| ix + 1);
    let start = first.get(..cut).unwrap_or_default();
    let cut = cut + first[start.len()..].bytes().take(length - cut).take_while(|b| *b == b' ').count();
    let words = start.chars().filter(|c| c.is_alphanumeric()).count();
    if count < 3 || words < 3 {
        return String::new();
    }
    let start = first[..cut].to_owned();
    for line in lines.iter_mut().filter(|line| !blank(line)) {
        line.replace_range(..cut, "");
    }
    start
}

/// Turns absolute paths into the project into relative ones, whichever way the slashes lean.
pub fn paths(lines: &[String], project: &str) -> Vec<String> {
    let root = project.trim_end_matches(['/', '\\']);
    if root.len() < 3 {
        return lines.to_vec();
    }
    lines.iter().map(|line| relative(line, root)).collect()
}

fn relative(line: &str, root: &str) -> String {
    let slash = |b: u8| b == b'/' || b == b'\\';
    let windows = root.as_bytes().get(1) == Some(&b':');
    let same = |a: u8, b: u8| a == b || (slash(a) && slash(b)) || (windows && a.eq_ignore_ascii_case(&b));
    let (bytes, wanted) = (line.as_bytes(), root.as_bytes());
    let mut out = String::with_capacity(line.len());
    let (mut kept, mut at) = (0, 0);
    while at + wanted.len() < bytes.len() {
        let end = at + wanted.len();
        let fits = same(bytes[at], wanted[0])
            && slash(bytes[end])
            && bytes[at..end].iter().zip(wanted).all(|(&a, &b)| same(a, b))
            && (at == 0 || !(bytes[at - 1].is_ascii_alphanumeric() || b"._-~".contains(&bytes[at - 1])));
        if !fits {
            at += 1;
            continue;
        }
        let before = &line[kept..at];
        let before = before.strip_suffix("file:///").or_else(|| before.strip_suffix("file://")).unwrap_or(before);
        out.push_str(before);
        at = end + bytes[end..].iter().take_while(|b| slash(**b)).count();
        kept = at;
    }
    out.push_str(&line[kept..]);
    out
}

/// Keeps the first frames of a trace and the project's own.
pub fn traces(lines: &[String], project: &str) -> Vec<String> {
    let mut out = Vec::with_capacity(lines.len());
    let mut at = 0;
    while at < lines.len() {
        let mut frames: Vec<Range<usize>> = Vec::new();
        let mut next = at;
        while let Some(length) = frame(&lines[next..]) {
            frames.push(next..next + length);
            next += length;
        }
        if frames.is_empty() {
            out.push(lines[at].clone());
            at += 1;
            continue;
        }
        shorten(lines, &frames, project, &mut out);
        at = next;
    }
    out
}

fn shorten(lines: &[String], frames: &[Range<usize>], project: &str, out: &mut Vec<String>) {
    // Python names the call that failed last, everyone else first.
    let last_first = lines[frames[0].start].trim_start().starts_with("File \"");
    let near = |ix: usize| if last_first { ix + FRAMES >= frames.len() } else { ix < FRAMES };
    let mut own = 0;
    let keep: Vec<bool> = frames
        .iter()
        .enumerate()
        .map(|(ix, frame)| {
            if near(ix) {
                return true;
            }
            let ours = own < OWN && lines[frame.clone()].iter().all(|line| is_own(line, project));
            own += usize::from(ours);
            ours
        })
        .collect();
    let mut dropped = 0;
    let note = |dropped: &mut usize, out: &mut Vec<String>| {
        if *dropped > 0 {
            let noun = if *dropped == 1 { "frame" } else { "frames" };
            out.push(format!("    [{dropped} {noun} left out]"));
            *dropped = 0;
        }
    };
    let gone = keep.iter().filter(|keep| !**keep).count();
    for (frame, keep) in frames.iter().zip(keep) {
        // One frame less is not worth a note of its own.
        if !keep && gone > 1 {
            dropped += 1;
            continue;
        }
        note(&mut dropped, out);
        out.extend_from_slice(&lines[frame.clone()]);
    }
    note(&mut dropped, out);
}

const LIBRARIES: [&str; 22] = [
    "node_modules",
    "node:",
    "internal/",
    "site-packages",
    "dist-packages",
    "/lib/python",
    "\\lib\\",
    ".cargo",
    "/rustc/",
    "core::",
    "std::",
    "alloc::",
    "tokio::",
    "java.",
    "javax.",
    "jdk.",
    "sun.",
    "org.springframework",
    "org.junit",
    "/usr/lib",
    "<anonymous>",
    "(native)",
];

fn is_own(line: &str, project: &str) -> bool {
    if LIBRARIES.iter().any(|library| line.contains(library)) {
        return false;
    }
    let absolute = line.contains(['/', '\\']) && (line.contains("(/") || line.contains("\"/") || line.contains(":\\"));
    let root = project.trim_end_matches(['/', '\\']);
    !absolute || (!root.is_empty() && line.contains(root))
}

/// A line without its numbers, as a hash. Lines with the same one say the same.
fn shape(line: &str) -> u64 {
    let mut hasher = FxHasher::default();
    let bytes = line.trim_end().as_bytes();
    let mut at = 0;
    while at < bytes.len() {
        if !bytes[at].is_ascii_alphanumeric() {
            hasher.write_u8(bytes[at]);
            at += 1;
            continue;
        }
        let end = at + bytes[at..].iter().take_while(|b| b.is_ascii_alphanumeric()).count();
        let word = &bytes[at..end];
        let digits = word.iter().filter(|b| b.is_ascii_digit()).count();
        if digits == 0 {
            word.hash(&mut hasher);
        } else if is_status(word, bytes.get(end..).unwrap_or_default()) {
            // A failed request among good ones is the very line someone looks for.
            hasher.write_u8(1);
            word.hash(&mut hasher);
        } else if word.len() >= 8 && word.iter().all(u8::is_ascii_hexdigit) {
            hasher.write_u8(b'#');
        } else {
            let mut number = false;
            for byte in word {
                if byte.is_ascii_digit() {
                    if !number {
                        hasher.write_u8(b'#');
                    }
                    number = true;
                    continue;
                }
                number = false;
                hasher.write_u8(*byte);
            }
        }
        at = end;
    }
    hasher.finish()
}

/// 404, 500 and so on, but not "404 ms" or "4.500".
fn is_status(word: &[u8], after: &[u8]) -> bool {
    let after = std::str::from_utf8(after).unwrap_or_default();
    let unit = ["ms", "s ", "sec", "kb", "mb", "gb", "b ", "%", "px", "files", "lines", "tests", "rows", "of "];
    let rest = after.trim_start().to_ascii_lowercase();
    word.len() == 3
        && matches!(word[0], b'4' | b'5')
        && word.iter().all(u8::is_ascii_digit)
        && !after.starts_with(['.', ',', ':', '/'])
        && !unit.iter().any(|unit| rest.starts_with(unit))
}

/// Folds lines that repeat, one by one or in small groups.
pub fn fold(lines: &[String]) -> Vec<String> {
    let shapes: Vec<u64> = lines.iter().map(|line| shape(line)).collect();
    // For each group length, how many lines from here on equal the one a group further.
    let runs: Vec<Vec<u32>> = (1..=PERIOD).map(|period| repeats(&shapes, period)).collect();
    let mut out: Vec<String> = Vec::with_capacity(lines.len());
    let mut at = 0;
    while at < lines.len() {
        let best = (1..=PERIOD)
            .map(|period| (period, runs[period - 1][at] as usize / period))
            .filter(|&(period, times)| times > 0 && !lines[at..at + period].iter().all(blank))
            .find_map(|(period, times)| folded(lines, at, period, times).map(|text| (text, period * (times + 1))));
        match best {
            Some((text, length)) => {
                out.extend(text);
                at += length;
            }
            None => {
                out.push(lines[at].clone());
                at += 1;
            }
        }
    }
    out
}

fn repeats(shapes: &[u64], period: usize) -> Vec<u32> {
    let mut run = vec![0; shapes.len()];
    for at in (0..shapes.len().saturating_sub(period)).rev() {
        if shapes[at] == shapes[at + period] {
            run[at] = run[at + 1] + 1;
        }
    }
    run
}

/// The short way to write a repeated group, when it is shorter.
fn folded(lines: &[String], at: usize, period: usize, times: usize) -> Option<Vec<String>> {
    let (first, rest) = (&lines[at..at + period], &lines[at + period..at + period * (times + 1)]);
    let equal = rest.iter().zip(first.iter().cycle()).all(|(a, b)| a.trim_end() == b.trim_end());
    let above = if period == 1 { "the line above".to_owned() } else { format!("the {period} lines above") };
    let mut out = first.to_vec();
    let gone = if equal {
        let word = if times == 1 { "time" } else { "times" };
        out.push(format!("[{above} {} more {word}]", grouped(times)));
        rest
    } else {
        // The last one says how far it got.
        let (middle, last) = rest.split_at(rest.len() - period);
        if times < 3 {
            return None;
        }
        out.push(format!("[{above} {} more times, only numbers differ]", grouped(times - 1)));
        out.extend_from_slice(last);
        middle
    };
    let note = out[period].len();
    (gone.iter().map(|line| line.len() + 1).sum::<usize>() > note + 8).then_some(out)
}

fn is_trouble(line: &str) -> bool {
    let none = ["0 error", "no error", "0 fail", "no fail", "without error"];
    let lower = line.to_lowercase();
    let bad = ["error", "fail", "panic", "exception", "fatal", "traceback", "denied"];
    bad.iter().any(|bad| lower.contains(bad)) && !none.iter().any(|none| lower.contains(none))
}

/// Keeps both ends of long output, and the lines with errors in between.
pub fn cut(lines: &[String]) -> Vec<String> {
    if lines.len() <= LONG {
        return lines.iter().map(|line| narrowed(line)).collect();
    }
    let middle = END..lines.len() - END;
    let mut out: Vec<String> = lines[..middle.start].iter().map(|line| narrowed(line)).collect();
    let (mut gone, mut rescued) = (0, 0);
    let note = |gone: &mut usize, out: &mut Vec<String>| {
        if *gone > 0 {
            let noun = if *gone == 1 { "line" } else { "lines" };
            out.push(format!("[{} {noun} cut here]", grouped(*gone)));
            *gone = 0;
        }
    };
    for line in &lines[middle.clone()] {
        if rescued < RESCUED && is_trouble(line) {
            note(&mut gone, &mut out);
            out.push(narrowed(line));
            rescued += 1;
            continue;
        }
        gone += 1;
    }
    note(&mut gone, &mut out);
    out.extend(lines[middle.end..].iter().map(|line| narrowed(line)));
    out
}

fn narrowed(line: &str) -> String {
    if line.len() <= WIDE {
        return line.to_owned();
    }
    let count = line.chars().count();
    let end = WIDE / 4;
    if count <= WIDE {
        return line.to_owned();
    }
    let place = |ix: usize| line.char_indices().nth(ix).map_or(line.len(), |(at, _)| at);
    let (head, tail) = (place(end), place(count - end));
    format!("{} [{} characters cut] {}", &line[..head], grouped(count - end * 2), &line[tail..])
}

/// Removes the indentation that every line has.
pub fn dedent(lines: &[String]) -> Vec<String> {
    let indent = |line: &str| line.len() - line.trim_start_matches([' ', '\t']).len();
    let mut written = lines.iter().filter(|line| !blank(line));
    let Some(first) = written.next() else { return lines.to_vec() };
    let mut shared = &first[..indent(first)];
    for line in written {
        let same = shared.bytes().zip(line.bytes()).take_while(|(a, b)| a == b).count();
        shared = &shared[..same];
    }
    lines.iter().map(|line| line.strip_prefix(shared).unwrap_or_default().to_owned()).collect()
}

/// Leaves one blank line where there were more, none at the ends, and no spaces after a line.
pub fn blanks(lines: &[String]) -> Vec<String> {
    let mut out: Vec<String> = Vec::with_capacity(lines.len());
    for line in lines {
        let line = line.trim_end();
        if line.is_empty() && out.last().is_none_or(|last| last.is_empty()) {
            continue;
        }
        out.push(line.to_owned());
    }
    while out.last().is_some_and(|last| last.is_empty()) {
        out.pop();
    }
    out
}
