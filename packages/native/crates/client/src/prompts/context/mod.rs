//! Exact pieces of files, changes and command output, written so the model knows where each came from.
//!
//! The draft itself is the only record of what was added: [`find`] reads the pieces back out of it,
//! so they survive a restart and an edit by hand.

mod changes;
mod output;
mod samples;
mod secrets;

use std::ops::Range;

pub use changes::{Hunk, against_changes, chosen, hunks};
pub use output::{Output, clean, error_lines, gather, outputs, touched};
pub use samples::{SAMPLED, sample, sample_output};
pub use secrets::{BLANK, Secret, blank, secrets};

/// Line comparisons spent on finding text that moved, so a file of equal lines cannot hold things up.
const SEARCH_BUDGET: usize = 4_000_000;

/// Lines counted from one, both ends included.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Span {
    pub first: usize,
    pub last: usize,
}

impl Span {
    /// The two ends in any order.
    pub fn new(a: usize, b: usize) -> Self {
        Self { first: a.min(b).max(1), last: a.max(b).max(1) }
    }

    pub fn count(self) -> usize {
        self.last + 1 - self.first
    }

    pub fn contains(self, line: usize) -> bool {
        (self.first..=self.last).contains(&line)
    }

    /// "line 12" or "lines 12 to 40".
    pub fn label(self) -> String {
        if self.first == self.last {
            return format!("line {}", self.first);
        }
        format!("lines {} to {}", self.first, self.last)
    }

    fn parse(text: &str) -> Option<Self> {
        if let Some(line) = text.strip_prefix("line ") {
            let line = number(line)?;
            return Some(Self::new(line, line));
        }
        let (first, last) = text.strip_prefix("lines ")?.split_once(" to ")?;
        let (first, last) = (number(first)?, number(last)?);
        (first <= last).then_some(Self { first, last })
    }

    pub fn of(self, lines: &[String]) -> &[String] {
        let last = self.last.min(lines.len());
        lines.get(self.first - 1..last).unwrap_or_default()
    }
}

fn number(text: &str) -> Option<usize> {
    text.parse().ok().filter(|&number| number > 0 && text.bytes().all(|b| b.is_ascii_digit()))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Part {
    All,
    Lines(Span),
    Errors,
}

/// Where a piece comes from. Its caption says the same in words, and can be read back.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Source {
    File { path: String, span: Span },
    WholeFile { path: String, lines: usize },
    Changes { path: String },
    Output { command: String, part: Part },
}

impl Source {
    pub fn file(path: &str, span: Span, total: usize) -> Self {
        let path = path.to_owned();
        if total > 1 && span.first == 1 && span.last >= total {
            return Self::WholeFile { path, lines: total };
        }
        Self::File { path, span }
    }

    /// A command as one short line that fits between backticks.
    pub fn output(command: &str, part: Part) -> Self {
        let line = command.lines().map(str::trim).find(|line| !line.is_empty()).unwrap_or("a command");
        let mut short: String = line.chars().take(100).map(|c| if c == '`' { '\'' } else { c }).collect();
        if short.len() < line.len() {
            short.push_str("...");
        }
        Self::Output { command: short, part }
    }

    pub fn caption(&self) -> String {
        match self {
            Self::File { path, span } => format!("From {path}, {}:", span.label()),
            Self::WholeFile { path, lines } => format!("From {path}, all {lines} lines:"),
            Self::Changes { path } => format!("Changes in {path}:"),
            Self::Output { command, part: Part::All } => format!("Output of `{command}`:"),
            Self::Output { command, part: Part::Errors } => format!("Output of `{command}`, the errors only:"),
            Self::Output { command, part: Part::Lines(span) } => format!("Output of `{command}`, {}:", span.label()),
        }
    }

    pub fn parse(caption: &str) -> Option<Self> {
        let caption = caption.strip_suffix(':')?;
        if let Some(path) = caption.strip_prefix("Changes in ") {
            return (!path.trim().is_empty()).then(|| Self::Changes { path: path.to_owned() });
        }
        if let Some(rest) = caption.strip_prefix("Output of `") {
            let (command, part) = rest.split_once('`')?;
            let part = match part {
                "" => Part::All,
                ", the errors only" => Part::Errors,
                other => Part::Lines(Span::parse(other.strip_prefix(", ")?)?),
            };
            return Some(Self::Output { command: command.to_owned(), part });
        }
        let (path, lines) = caption.strip_prefix("From ")?.rsplit_once(", ")?;
        let path = path.to_owned();
        if let Some(count) = lines.strip_prefix("all ").and_then(|rest| rest.strip_suffix(" lines")) {
            return Some(Self::WholeFile { path, lines: number(count)? });
        }
        Some(Self::File { path, span: Span::parse(lines)? })
    }

    /// The caption without its last word on where, for a list.
    pub fn title(&self) -> &str {
        match self {
            Self::File { path, .. } | Self::WholeFile { path, .. } | Self::Changes { path } => path,
            Self::Output { command, .. } => command,
        }
    }

    pub fn detail(&self) -> String {
        match self {
            Self::File { span, .. } => span.label(),
            Self::WholeFile { .. } => "whole file".to_owned(),
            Self::Changes { .. } => "changes".to_owned(),
            Self::Output { part: Part::All, .. } => "output".to_owned(),
            Self::Output { part: Part::Errors, .. } => "errors only".to_owned(),
            Self::Output { part: Part::Lines(span), .. } => format!("output, {}", span.label()),
        }
    }

    fn language(&self) -> &str {
        match self {
            Self::File { path, .. } | Self::WholeFile { path, .. } => language(path),
            Self::Changes { .. } => "diff",
            Self::Output { .. } => "text",
        }
    }

    /// The caption and the text in a fence that nothing inside can close.
    pub fn block(&self, body: &str) -> String {
        let fence = fence(body);
        format!("{}\n{fence}{}\n{body}\n{fence}", self.caption(), self.language())
    }
}

/// Lines without their endings, the way they are shown and sent.
pub fn lines(text: &str) -> Vec<String> {
    text.lines().map(|line| line.trim_end_matches('\r').replace('\r', " ")).collect()
}

/// One backtick longer than any run inside, and three at least.
pub fn fence(body: &str) -> String {
    let (mut longest, mut run) = (0, 0);
    for byte in body.bytes() {
        run = if byte == b'`' { run + 1 } else { 0 };
        longest = longest.max(run);
    }
    "`".repeat(3.max(longest + 1))
}

/// The tag after the fence, from the file's name. Unknown kinds use their extension.
pub fn language(path: &str) -> &str {
    let name = path.rsplit(['/', '\\']).next().unwrap_or(path);
    let lower = name.to_ascii_lowercase();
    match lower.as_str() {
        "dockerfile" | "containerfile" => return "dockerfile",
        "makefile" | "gnumakefile" => return "makefile",
        "cmakelists.txt" => return "cmake",
        _ if lower.starts_with(".env") => return "dotenv",
        _ => {}
    }
    let Some((_, extension)) = name.rsplit_once('.') else { return "text" };
    match extension.to_ascii_lowercase().as_str() {
        "rs" => "rust",
        "ts" | "mts" | "cts" => "ts",
        "js" | "mjs" | "cjs" => "js",
        "py" | "pyi" => "python",
        "rb" => "ruby",
        "sh" | "bash" | "zsh" => "sh",
        "ps1" | "psm1" => "powershell",
        "yml" | "yaml" => "yaml",
        "md" | "markdown" => "markdown",
        "kt" | "kts" => "kotlin",
        "cs" => "csharp",
        "cc" | "cxx" | "hpp" | "hh" | "cpp" => "cpp",
        "h" => "c",
        "ex" | "exs" => "elixir",
        "htm" => "html",
        "txt" | "log" => "text",
        _ if extension.bytes().all(|b| b.is_ascii_alphanumeric()) && !extension.is_empty() => extension,
        _ => "text",
    }
}

/// A piece that is in the draft now.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Piece {
    pub source: Source,
    pub body: String,
    /// Caption and fence included.
    pub text: String,
    pub at: usize,
}

/// The pieces in a draft, in order. Text the user fenced themselves is left out.
pub fn find(draft: &str) -> Vec<Piece> {
    let mut found = Vec::new();
    let mut above: Option<(usize, &str)> = None;
    let mut rows = rows(draft);
    while let Some(row) = rows.next() {
        let line = &draft[row.clone()];
        let Some(ticks) = opens(line) else {
            above = Some((row.start, line));
            continue;
        };
        let start = above.take();
        let inside = row.end + 1;
        let Some(close) = rows.by_ref().find(|row| closes(&draft[row.clone()], ticks)) else { break };
        let Some((at, source)) = start.and_then(|(at, line)| Some((at, Source::parse(line)?))) else { continue };
        let body = draft.get(inside..close.start.saturating_sub(1)).unwrap_or_default().to_owned();
        found.push(Piece { source, body, text: draft[at..close.end].to_owned(), at });
    }
    found
}

/// Where each line is, without its line break.
fn rows(text: &str) -> impl Iterator<Item = Range<usize>> + '_ {
    let mut at = 0;
    text.split('\n').map(move |line| {
        let row = at..at + line.len();
        at = row.end + 1;
        row
    })
}

fn opens(line: &str) -> Option<usize> {
    let ticks = line.bytes().take_while(|&b| b == b'`').count();
    (ticks >= 3 && !line[ticks..].contains('`')).then_some(ticks)
}

fn closes(line: &str, ticks: usize) -> bool {
    let line = line.trim_end();
    line.len() >= ticks && line.bytes().all(|b| b == b'`')
}

/// The draft without one of its pieces. `None` when the piece is not there any more.
pub fn without(draft: &str, piece: &Piece) -> Option<String> {
    let at = place(draft, piece)?;
    let (before, after) = (&draft[..at], &draft[at + piece.text.len()..]);
    let after = after.strip_prefix('\n').map_or(after, |rest| rest.strip_prefix('\n').unwrap_or(rest));
    if after.is_empty() {
        return Some(before.trim_end_matches('\n').to_owned());
    }
    Some(format!("{before}{after}"))
}

/// The draft with one of its pieces swapped for newer text in the same spot.
pub fn swapped(draft: &str, piece: &Piece, text: &str) -> Option<String> {
    let at = place(draft, piece)?;
    Some(format!("{}{text}{}", &draft[..at], &draft[at + piece.text.len()..]))
}

/// The same piece may be there twice, so the one nearest its old spot counts.
fn place(draft: &str, piece: &Piece) -> Option<usize> {
    find(draft)
        .into_iter()
        .filter(|found| found.text == piece.text)
        .map(|found| found.at)
        .min_by_key(|at| at.abs_diff(piece.at))
}

/// How a piece compares with what it was taken from.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Fresh {
    Same,
    /// The same text, on other lines now.
    Moved(Source, String),
    /// Different text. This is what stands there now.
    Changed(Source, String),
    /// Nothing is left to refresh it from.
    Gone,
}

/// Compares a piece of a file with the file as it is now.
pub fn against_file(source: &Source, body: &str, now: &[String]) -> Fresh {
    let old: Vec<&str> = body.split('\n').collect();
    let blanked = body.contains(BLANK);
    let current = |span: Span| {
        let text = span.of(now).join("\n");
        if blanked { blank(&text) } else { text }
    };
    match source {
        Source::WholeFile { path, .. } => {
            if now.is_empty() {
                return Fresh::Gone;
            }
            let span = Span { first: 1, last: now.len() };
            let text = current(span);
            if text == body {
                return Fresh::Same;
            }
            Fresh::Changed(Source::file(path, span, now.len()), text)
        }
        Source::File { path, span } => {
            if span.last <= now.len() && current(*span) == body {
                return Fresh::Same;
            }
            if let Some(first) = moved(&old, now, span.first) {
                let to = Span { first, last: first + old.len() - 1 };
                return Fresh::Moved(Source::file(path, to, now.len()), body.to_owned());
            }
            let to = anchored(&old, now, *span).or_else(|| {
                (span.first <= now.len()).then(|| Span { first: span.first, last: span.last.min(now.len()) })
            });
            to.map_or(Fresh::Gone, |to| Fresh::Changed(Source::file(path, to, now.len()), current(to)))
        }
        Source::Changes { .. } | Source::Output { .. } => Fresh::Same,
    }
}

/// Where the very same lines stand now, nearest to where they were.
fn moved(old: &[&str], now: &[String], from: usize) -> Option<usize> {
    if old.iter().all(|line| line.trim().is_empty()) {
        return None;
    }
    let mut budget = SEARCH_BUDGET;
    let mut best: Option<usize> = None;
    for (at, window) in now.windows(old.len()).enumerate() {
        let equal = window.iter().zip(old).take_while(|(a, b)| a == *b).count();
        budget = budget.saturating_sub(equal + 1);
        let nearer = best.is_none_or(|best| (at + 1).abs_diff(from) < best.abs_diff(from));
        if equal == old.len() && nearer {
            best = Some(at + 1);
        }
        if budget == 0 {
            break;
        }
    }
    best
}

/// Edited lines still start and end on the lines they did, when those are still there.
fn anchored(old: &[&str], now: &[String], span: Span) -> Option<Span> {
    let telling = |line: &&&str| line.trim().len() > 3;
    let nearest = |line: &str, to: usize, from: usize| {
        let same = now.iter().enumerate().skip(from - 1).filter(|(_, other)| other.as_str() == line);
        same.map(|(ix, _)| ix + 1).min_by_key(|ix| ix.abs_diff(to))
    };
    let skipped = old.iter().position(|line| telling(&line))?;
    let trailing = old.iter().rev().position(|line| telling(&line))?;
    let first = nearest(old[skipped], span.first + skipped, 1)?.saturating_sub(skipped).max(1);
    let last = nearest(old[old.len() - 1 - trailing], first + old.len() - 1 - trailing, first)?;
    let to = Span { first, last: (last + trailing).min(now.len()) };
    (first <= last && to.count() <= old.len() * 3 + 40).then_some(to)
}

/// "session.ts:12-40" asks for lines too, the way tools print them.
pub fn query(text: &str) -> (&str, Option<Span>) {
    let text = text.trim();
    let Some((head, tail)) = text.rsplit_once(':') else { return (text, None) };
    if let Some((first, last)) = tail.split_once('-')
        && let (Some(first), Some(last)) = (number(first), number(last))
    {
        return (head, Some(Span::new(first, last)));
    }
    let Some(line) = number(tail) else { return (text, None) };
    // "file:12:5" ends in a column.
    if let Some((path, line)) = head.rsplit_once(':').and_then(|(path, line)| Some((path, number(line)?))) {
        return (path, Some(Span::new(line, line)));
    }
    (head, Some(Span::new(line, line)))
}

/// Paths that hold every word, the ones that hold it in their name first.
pub fn search<'a>(paths: impl Iterator<Item = &'a str>, query: &str, limit: usize) -> Vec<&'a str> {
    let words: Vec<String> = query.split_whitespace().map(str::to_lowercase).collect();
    let mut hits: Vec<(bool, usize, &str)> = paths
        .filter_map(|path| {
            let lower = path.to_lowercase();
            let name = lower.rsplit(['/', '\\']).next().unwrap_or(&lower);
            let named = words.iter().any(|word| name.contains(word.as_str()));
            words.iter().all(|word| lower.contains(word.as_str())).then_some((!named, path.len(), path))
        })
        .collect();
    hits.sort_unstable();
    hits.into_iter().take(limit).map(|(_, _, path)| path).collect()
}

/// "less than 1%", "about 12%".
pub fn share(tokens: usize, limit: f64) -> Option<String> {
    if limit <= 0.0 || !limit.is_finite() {
        return None;
    }
    let percent = tokens as f64 / limit * 100.0;
    Some(if percent < 1.0 { "less than 1%".to_owned() } else { format!("about {percent:.0}%") })
}
