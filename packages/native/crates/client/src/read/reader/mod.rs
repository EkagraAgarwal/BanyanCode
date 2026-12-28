//! What the code viewer knows about a file: its lines, folds, outline and what changed in it.

mod fold;
mod outline;
mod scan;

use std::collections::HashSet;
use std::ops::Range;
use std::path::{Component, Path};

use crate::change::{ChangeHunk, FileChange, FileStatus, LineKind};
use crate::git::{Git, Scope};

pub use fold::{Fold, folds, uncover, visible};
pub use outline::{Kind, Symbol, enclosing, outline};
pub use scan::Family;

/// Larger files are not opened.
pub const LIMIT: u64 = 8_000_000;
const TAB: usize = 4;

/// Neighbouring lines that changed together.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Run {
    /// First line, counted from zero. Without lines of its own, the line the removed ones stood above.
    pub line: u32,
    pub len: u32,
    /// What stood here before.
    pub old: Vec<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mark {
    New,
    Changed,
    Removed,
}

impl Run {
    pub fn mark(&self) -> Mark {
        match (self.len, self.old.is_empty()) {
            (0, _) => Mark::Removed,
            (_, true) => Mark::New,
            _ => Mark::Changed,
        }
    }

    /// Whether the run touches any of these lines.
    pub fn touches(&self, first: u32, last: u32) -> bool {
        if self.len == 0 {
            return first < self.line && self.line <= last;
        }
        self.line <= last && first < self.line + self.len
    }
}

/// Finds the changes in the file as it is now. Returns how many pieces do not match it: a change
/// that a session reported earlier may since have moved or gone.
pub fn runs(change: &FileChange, lines: &[&str]) -> (Vec<Run>, usize) {
    let mut found = Vec::new();
    let mut missed = 0;
    for hunk in &change.hunks {
        if !fits(hunk, lines) {
            missed += 1;
            continue;
        }
        let mut next = hunk.new_start.saturating_sub(1);
        let mut run: Option<Run> = None;
        for line in &hunk.lines {
            if line.kind == LineKind::Context {
                found.extend(run.take());
                next += 1;
                continue;
            }
            let run = run.get_or_insert_with(|| Run { line: next, len: 0, old: Vec::new() });
            if line.kind == LineKind::Added {
                run.len += 1;
                next += 1;
            } else {
                run.old.push(line.text.clone());
            }
        }
        found.extend(run);
    }
    (found, missed)
}

fn fits(hunk: &ChangeHunk, lines: &[&str]) -> bool {
    let mut new = hunk.lines.iter().filter(|line| line.kind != LineKind::Removed).peekable();
    if new.peek().is_none() {
        return lines.is_empty();
    }
    new.all(|line| {
        let at = line.new.and_then(|number| number.checked_sub(1));
        // The page drops a byte order mark, the change still has it.
        let text = if at == Some(0) { line.text.trim_start_matches('\u{feff}') } else { &line.text };
        at.and_then(|at| lines.get(at as usize)) == Some(&text)
    })
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Side {
    /// As it is on disk.
    Now,
    /// As it was before it was deleted.
    Before,
}

/// A file made ready for reading.
#[derive(Clone, Debug)]
pub struct Page {
    pub path: String,
    pub text: String,
    /// Each line without its ending.
    pub lines: Vec<Range<usize>>,
    pub side: Side,
    pub symbols: Vec<Symbol>,
    pub folds: Vec<Fold>,
    pub runs: Vec<Run>,
    /// For every symbol, whether a change touches it.
    pub touched: Vec<bool>,
    /// Pieces of the change that do not match the file.
    pub missed: usize,
    /// Columns of the longest line.
    pub widest: usize,
    pub crlf: bool,
    /// Some bytes were not UTF-8 and show as replacement signs.
    pub lossy: bool,
}

impl Page {
    pub fn line(&self, line: u32) -> &str {
        self.lines.get(line as usize).and_then(|range| self.text.get(range.clone())).unwrap_or_default()
    }

    pub fn run_at(&self, line: u32) -> Option<&Run> {
        let ix = self.runs.partition_point(|run| run.line + run.len.max(1) <= line);
        self.runs.get(ix).filter(|run| run.len > 0 && run.line <= line)
    }

    /// Lines that were removed right above this one, or below the last one.
    pub fn gone_at(&self, line: u32) -> Option<&Run> {
        let ix = self.runs.partition_point(|run| run.line < line);
        self.runs[ix..].iter().take_while(|run| run.line == line).find(|run| run.len == 0)
    }

    /// The line to show for a change. Lines removed at the end stand below the last one.
    pub fn stop(&self, run: &Run) -> u32 {
        run.line.min((self.lines.len() as u32).saturating_sub(1))
    }

    pub fn fold_at(&self, line: u32) -> Option<Fold> {
        self.folds.binary_search_by_key(&line, |fold| fold.start).ok().map(|ix| self.folds[ix])
    }

    /// Line ranges that can be coloured on their own, each about `size` bytes. A cut never falls
    /// inside a block.
    pub fn chunks(&self, size: usize) -> Vec<Range<usize>> {
        let mut chunks = Vec::new();
        let mut folds = self.folds.iter().peekable();
        let (mut start, mut free) = (0, 0);
        for line in 0..self.lines.len() {
            let long_enough = self.lines[line].start - self.lines[start].start >= size;
            if long_enough && line >= free {
                chunks.push(start..line);
                start = line;
            }
            while let Some(fold) = folds.next_if(|fold| fold.start as usize <= line) {
                // The line after a fold may hold its closing bracket.
                free = free.max(fold.end as usize + 2);
            }
        }
        chunks.push(start..self.lines.len());
        chunks
    }

    pub fn new(path: &str, text: String, side: Side, change: Option<&FileChange>) -> Self {
        let text = match text.strip_prefix('\u{feff}') {
            Some(rest) => rest.to_owned(),
            None => text,
        };
        let mut lines = Vec::new();
        let mut start = 0;
        let mut crlf = false;
        for raw in text.split_inclusive('\n') {
            let line = raw.strip_suffix('\n').unwrap_or(raw);
            let bare = line.strip_suffix('\r').unwrap_or(line);
            crlf |= raw.len() - bare.len() == 2;
            lines.push(start..start + bare.len());
            start += raw.len();
        }
        let view: Vec<&str> = lines.iter().map(|range| &text[range.clone()]).collect();
        let (runs, missed) = match change.filter(|_| side == Side::Now) {
            Some(change) => runs(change, &view),
            None => (Vec::new(), 0),
        };
        let widest = view.iter().map(|line| columns(line)).max().unwrap_or(0);
        let family = Family::of(path);
        let scan = scan::Scan::new(&text, family);
        let symbols = outline::find(&scan, &text, family);
        let folds = fold::find(&scan, &text, family);
        let touched = symbols.iter().map(|s| runs.iter().any(|run| run.touches(s.line, s.end))).collect();
        let lossy = false;
        Self { path: path.to_owned(), lines, side, symbols, folds, runs, touched, missed, widest, crlf, lossy, text }
    }
}

#[derive(Clone, Debug)]
pub enum Opened {
    Page(Box<Page>),
    Empty,
    Binary { bytes: u64 },
    Big { bytes: u64 },
}

/// Reads a file from disk. A deleted one is read from the commit that the changes start at.
pub fn open(git: &Git, path: &str, change: Option<&FileChange>, scope: Scope) -> Result<Opened, String> {
    if !Path::new(path).components().all(|part| matches!(part, Component::Normal(_) | Component::CurDir)) {
        return Err("That file is outside the repository.".into());
    }
    let place = git.root.join(path);
    let found = std::fs::metadata(&place);
    if change.is_some_and(|change| change.status == FileStatus::Deleted) && found.is_err() {
        let base = git.base(scope)?;
        let size = git.read(&["cat-file", "-s", &format!("{base}:{path}")]);
        let size = size.map_err(|_| format!("{path} was deleted, and the commit before does not have it either."))?;
        let bytes = size.trim().parse().unwrap_or(0);
        if bytes > LIMIT {
            return Ok(Opened::Big { bytes });
        }
        return Ok(page(path, git.file(Some(&base), path)?.into_bytes(), Side::Before, None));
    }
    let found = found.map_err(|_| format!("{path} is not on disk."))?;
    if !found.is_file() {
        return Err(format!("{path} is a folder, not a file."));
    }
    if found.len() > LIMIT {
        return Ok(Opened::Big { bytes: found.len() });
    }
    let bytes = std::fs::read(&place).map_err(|error| format!("Could not read {path}: {error}"))?;
    Ok(page(path, bytes, Side::Now, change))
}

fn page(path: &str, bytes: Vec<u8>, side: Side, change: Option<&FileChange>) -> Opened {
    if bytes.is_empty() {
        return Opened::Empty;
    }
    if bytes.contains(&0) {
        return Opened::Binary { bytes: bytes.len() as u64 };
    }
    let (text, lossy) = match String::from_utf8(bytes) {
        Ok(text) => (text, false),
        Err(error) => (String::from_utf8_lossy(error.as_bytes()).into_owned(), true),
    };
    let mut page = Page::new(path, text, side, change);
    page.lossy = lossy;
    Opened::Page(Box::new(page))
}

/// The columns a line takes, with tabs filled up.
pub fn columns(line: &str) -> usize {
    if line.is_ascii() && !line.bytes().any(|b| b < b' ' || b == 0x7f) {
        return line.len();
    }
    line.chars().fold(0, |at, c| at + width(c, at))
}

fn width(c: char, at: usize) -> usize {
    if c == '\t' {
        return TAB - at % TAB;
    }
    hidden(c).map_or(1, |name| name.chars().count())
}

/// Characters that would not show, or that reorder the text around them, get a name in their place.
fn hidden(c: char) -> Option<String> {
    let odd = c.is_control()
        || matches!(c, '\u{200b}'..='\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2060}'..='\u{2069}' | '\u{feff}');
    odd.then(|| format!("<U+{:04X}>", c as u32))
}

/// The part of a line in sight, ready to draw.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Slice {
    pub text: String,
    /// The bytes of the line that `text` stands for.
    pub from: Range<usize>,
    /// Where drawn bytes and bytes of the line drift apart: from this byte on, this many more.
    steps: Vec<(usize, usize)>,
}

impl Slice {
    /// A range of the line as a range of the drawn text, if any of it is in sight.
    pub fn place(&self, range: &Range<usize>) -> Option<Range<usize>> {
        let (start, end) = (range.start.max(self.from.start), range.end.min(self.from.end));
        (start < end).then(|| self.at(start)..self.at(end))
    }

    fn at(&self, byte: usize) -> usize {
        let ix = self.steps.partition_point(|step| step.0 <= byte);
        byte - self.from.start + ix.checked_sub(1).map_or(0, |ix| self.steps[ix].1)
    }
}

/// Cuts `count` columns out of a line, so that a line of any length costs the same to draw.
pub fn slice(line: &str, first: usize, count: usize) -> Slice {
    if line.is_ascii() && !line.bytes().any(|b| b < b' ' || b == 0x7f) {
        let from = first.min(line.len())..first.saturating_add(count).min(line.len());
        return Slice { text: line[from.clone()].to_owned(), from, steps: Vec::new() };
    }
    let mut slice = Slice { text: String::new(), from: line.len()..line.len(), steps: Vec::new() };
    let mut column = 0;
    let mut extra = 0;
    for (byte, c) in line.char_indices() {
        let wide = width(c, column);
        if column >= first.saturating_add(count) {
            slice.from.end = byte;
            break;
        }
        if column + wide > first {
            if slice.from.start == line.len() {
                slice.from.start = byte;
            }
            let before = slice.text.len();
            match hidden(c).filter(|_| c != '\t') {
                Some(name) => slice.text.push_str(&name),
                // A tab that is half in sight still lines the rest up.
                None if c == '\t' => slice.text.extend(std::iter::repeat_n(' ', wide.min(column + wide - first))),
                None => slice.text.push(c),
            }
            let drawn = slice.text.len() - before;
            if drawn > c.len_utf8() {
                extra += drawn - c.len_utf8();
                slice.steps.push((byte + c.len_utf8(), extra));
            }
        }
        column += wide;
    }
    slice
}

#[derive(Clone, Debug)]
struct Entry {
    folder: String,
    path: String,
    lower: String,
    status: Option<FileStatus>,
}

/// Every file of the repository, with the deleted ones of a change.
#[derive(Clone, Debug, Default)]
pub struct Files {
    entries: Vec<Entry>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum FileRow {
    Folder { path: String, files: usize, open: bool },
    File { path: String, status: Option<FileStatus> },
}

impl Files {
    pub fn new(files: &[String], changes: &[FileChange]) -> Self {
        let status: std::collections::HashMap<&str, FileStatus> =
            changes.iter().map(|change| (change.path.as_str(), change.status)).collect();
        let known: HashSet<&str> = files.iter().map(String::as_str).collect();
        let missing = status.keys().copied().filter(|path| !known.contains(path));
        let mut entries: Vec<Entry> = files
            .iter()
            .map(String::as_str)
            .chain(missing)
            .map(|path| Entry {
                folder: path.rsplit_once('/').map_or("", |(folder, _)| folder).to_owned(),
                path: path.to_owned(),
                lower: path.to_lowercase(),
                status: status.get(path).copied(),
            })
            .collect();
        entries
            .sort_by(|a, b| (a.folder.is_empty(), &a.folder, &a.path).cmp(&(b.folder.is_empty(), &b.folder, &b.path)));
        Self { entries }
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    /// Files grouped by folder. Every word of the query has to appear somewhere in the path, and
    /// while there is one, closed folders open so that no match hides.
    pub fn rows(&self, query: &str, only_changed: bool, closed: &HashSet<String>) -> Vec<FileRow> {
        let query = query.to_lowercase();
        let words: Vec<&str> = query.split_whitespace().collect();
        let shown = |entry: &&Entry| {
            (!only_changed || entry.status.is_some()) && words.iter().all(|word| entry.lower.contains(word))
        };
        let matches: Vec<&Entry> = self.entries.iter().filter(shown).collect();
        let mut rows = Vec::with_capacity(matches.len() + 16);
        for group in matches.chunk_by(|a, b| a.folder == b.folder) {
            let folder = &group[0].folder;
            let open = !words.is_empty() || !closed.contains(folder);
            if !folder.is_empty() {
                rows.push(FileRow::Folder { path: folder.clone(), files: group.len(), open });
            }
            if open || folder.is_empty() {
                rows.extend(group.iter().map(|e| FileRow::File { path: e.path.clone(), status: e.status }));
            }
        }
        rows
    }
}
