//! Plain checks over a change, for what agents tend to slip in. No model and no network: each check
//! is a rule a person could follow by hand, and a finding says what was seen, not that it is wrong.

mod lex;
mod packages;
mod rules;
mod secrets;
mod spans;

use std::collections::{HashMap, HashSet};
use std::hash::{DefaultHasher, Hash, Hasher};
use std::ops::Range;

use crate::change::{ChangeLine, FileChange, FileStatus, LineKind};
use crate::git::Git;
use lex::{Kind, Line};
use rules::{Guard, Hit, Place};

/// In the order they are shown: what can hurt most comes first.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Check {
    Secrets,
    Conflicts,
    Guards,
    Tests,
    TestsOff,
    Asserts,
    Swallowed,
    Access,
    Packages,
    Loosened,
    Debug,
    Bulk,
    Todo,
}

impl Check {
    pub const ALL: [Self; 13] = [
        Self::Secrets,
        Self::Conflicts,
        Self::Guards,
        Self::Tests,
        Self::TestsOff,
        Self::Asserts,
        Self::Swallowed,
        Self::Access,
        Self::Packages,
        Self::Loosened,
        Self::Debug,
        Self::Bulk,
        Self::Todo,
    ];

    pub fn name(self) -> &'static str {
        match self {
            Self::Secrets => "Possible secrets",
            Self::Conflicts => "Conflict markers",
            Self::Guards => "Protection removed",
            Self::Tests => "Tests deleted",
            Self::TestsOff => "Tests switched off",
            Self::Asserts => "Assertions removed",
            Self::Swallowed => "Errors hidden",
            Self::Access => "Access widened",
            Self::Packages => "New packages",
            Self::Loosened => "Checks loosened",
            Self::Debug => "Debug leftovers",
            Self::Bulk => "Large or generated files",
            Self::Todo => "Work left open",
        }
    }

    /// Whether it goes with the first ones to read.
    pub fn serious(self) -> bool {
        self <= Self::Access
    }

    /// Why it can matter.
    pub fn why(self) -> &'static str {
        match self {
            Self::Secrets => "Once a key is in a commit, anyone who can read the repository has it.",
            Self::Conflicts => "The file does not run like this, and half of a merge may get lost.",
            Self::Guards => "Without it, someone may get in or read what they should not.",
            Self::Tests => "What the test guarded can now break without anyone seeing it.",
            Self::TestsOff => "The run stays green although this is no longer tested.",
            Self::Asserts => "A test that checks less can pass while the code is wrong.",
            Self::Swallowed => "When this fails, nothing in the logs or on the screen says so.",
            Self::Access => "More people or programs can reach this than before.",
            Self::Packages => "Code from outside runs with your rights, and names one letter off are a known trick.",
            Self::Loosened => "The tool that would have caught a mistake here no longer looks.",
            Self::Debug => "It fills the logs, and may print what should stay private.",
            Self::Bulk => "Nobody reviews files like this, and they stay in the history for good.",
            Self::Todo => "The change says itself that it is not finished.",
        }
    }

    /// The rule, for the list of checks that ran.
    pub fn rule(self) -> &'static str {
        match self {
            Self::Secrets => "Added lines with the shape of a known key, or a random value beside a name like token.",
            Self::Conflicts => "Added lines that git writes when a merge stops.",
            Self::Guards => {
                "Constant time compares, escaping, access checks and cookie flags that went and were not replaced."
            }
            Self::Tests => "Test files and test cases that are gone. Renamed and moved tests are left out.",
            Self::TestsOff => "Added skip, only, ignore and their relatives. Skips with a condition are left out.",
            Self::Asserts => "Tests that are still there but assert less than before.",
            Self::Swallowed => "Empty catch blocks, except with pass, thrown away results and silent defaults.",
            Self::Access => "chmod 777, 0.0.0.0, CORS for everyone and certificate checks that are off.",
            Self::Packages => "Names that are new in package.json, Cargo.toml, requirements, pyproject.toml or go.mod.",
            Self::Loosened => "The type any, ignore comments, allow attributes and commands that may fail.",
            Self::Debug => "console.log, dbg!, print and debugger outside tests, scripts and strings.",
            Self::Bulk => "Build output, archives, big binaries and more than 1500 new lines in one file.",
            Self::Todo => "Added TODO, FIXME, XXX and HACK comments, and code that says it is not written yet.",
        }
    }

    fn ask(self) -> &'static str {
        match self {
            Self::Secrets => {
                "Take the value out of the code, read it from the environment instead, and tell me if it was real."
            }
            Self::Conflicts => "Finish the merge here and remove the markers.",
            Self::Guards => "Put it back, or tell me what does its work now.",
            Self::Tests => "Bring the test back, or tell me why it is no longer needed.",
            Self::TestsOff => "Make the test run and pass again, or tell me why it cannot.",
            Self::Asserts => "Put the assertions back, or tell me what checks this now.",
            Self::Swallowed => "Handle the error or report it, or tell me why it is safe to ignore.",
            Self::Access => "Limit it to who needs it, or tell me why it has to be this open.",
            Self::Packages => {
                "Tell me what the package is for and why nothing already here can do it, and pin its version."
            }
            Self::Loosened => "Fix what the check complains about instead, or tell me why it is wrong here.",
            Self::Debug => "Remove it, or turn it into proper logging without private values.",
            Self::Bulk => "Take the file out of the change, or tell me why it belongs here.",
            Self::Todo => "Finish it now, or tell me what is missing and what happens until then.",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Side {
    Old,
    New,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Finding {
    pub check: Check,
    /// Index into the report's files.
    pub file: usize,
    pub path: String,
    pub side: Side,
    /// One-based, on its side. Nothing when the finding is about the file.
    pub line: Option<u32>,
    /// The nearest line that is still in the new file.
    pub near: Option<u32>,
    /// What it saw, in one sentence.
    pub saw: String,
    /// The line, with secrets hidden.
    pub text: String,
    /// Bytes of the original line that matter.
    pub mark: Range<usize>,
    /// Stays the same while the line does, wherever it moves in the file.
    pub key: u64,
}

impl Finding {
    /// "src/a.ts:12", or "src/a.ts, line 12 before" for a line that is gone.
    pub fn place(&self) -> String {
        match (self.line, self.side) {
            (Some(line), Side::New) => format!("{}:{line}", self.path),
            (Some(line), Side::Old) => format!("{}, was line {line}", self.path),
            (None, _) => self.path.clone(),
        }
    }

    /// A request for the agent that wrote the change.
    pub fn note(&self) -> String {
        let line = if self.text.trim().is_empty() || self.line.is_none() {
            String::new()
        } else {
            format!("\n    {}", self.text.trim())
        };
        format!("{}: {}{line}\n{}", self.place(), self.saw, self.check.ask())
    }
}

/// One request with several findings.
pub fn notes<'a>(findings: impl Iterator<Item = &'a Finding>) -> String {
    let all: Vec<String> =
        findings.enumerate().map(|(ix, finding)| format!("{}. {}", ix + 1, finding.note())).collect();
    format!("Please look at these places in your change.\n\n{}\n", all.join("\n\n"))
}

/// A changed file with everything known about it.
#[derive(Clone, Debug)]
pub struct Source {
    pub change: FileChange,
    /// The file as it is now. Nothing when it is not text, too big or could not be read.
    pub text: Option<String>,
    pub size: Option<u64>,
}

/// Bigger files are checked by the lines the change shows.
const TEXT_LIMIT: u64 = 1_000_000;

/// Reads what the checks need from disk. Call it off the UI thread.
pub fn gather(git: Option<&Git>, changes: &[FileChange]) -> Vec<Source> {
    let read = |change: &FileChange| {
        let git = git.filter(|_| change.status != FileStatus::Deleted)?;
        let size = std::fs::metadata(git.root.join(&change.path)).ok()?.len();
        let text = (!change.binary && size <= TEXT_LIMIT).then(|| git.file(None, &change.path).ok()).flatten();
        Some((text, size))
    };
    changes
        .iter()
        .map(|change| {
            let (text, size) = read(change).map_or((None, None), |(text, size)| (text, Some(size)));
            Source { change: change.clone(), text, size }
        })
        .collect()
}

#[derive(Debug)]
pub struct Reading {
    pub change: FileChange,
    /// Whether both sides are complete, and not only the pieces the change shows.
    pub whole: bool,
    kind: Kind,
    test: bool,
    old: Vec<Line>,
    new: Vec<Line>,
    size: Option<u64>,
    old_modules: Vec<Range<u32>>,
    new_modules: Vec<Range<u32>>,
}

/// Lines next to each other that a change replaced.
struct Block {
    old: Vec<u32>,
    new: Vec<u32>,
}

#[derive(Debug, Default)]
pub struct Report {
    pub files: Vec<Reading>,
    /// By check, then by file and line.
    pub findings: Vec<Finding>,
    pub added: usize,
    pub removed: usize,
}

impl Report {
    /// Files in a language the checks cannot tell code from comments in.
    pub fn unknown(&self) -> usize {
        self.files
            .iter()
            .filter(|file| file.kind == Kind::Plain && !file.change.binary && !prose(&file.change.path))
            .count()
    }

    /// Files whose copy on disk does not match the change, so only the lines shown were read.
    pub fn pieces(&self) -> usize {
        self.files.iter().filter(|file| !file.whole && !file.change.binary).count()
    }

    pub fn count(&self, check: Check) -> usize {
        self.findings.iter().filter(|finding| finding.check == check).count()
    }
}

fn prose(path: &str) -> bool {
    let end = path.rsplit_once('.').map_or("", |(_, end)| end);
    ["md", "mdx", "txt", "rst", "adoc", "svg", "csv", "snap", "patch"].contains(&end) || packages::is_lock(path)
}

/// The old file, by undoing a change. Nothing when the text is not what the change leads to.
fn undo(change: &FileChange, new: &[&str]) -> Option<Vec<String>> {
    let mut old: Vec<String> = Vec::with_capacity(new.len());
    let mut at = 0usize;
    for hunk in &change.hunks {
        let start = (hunk.new_start as usize).checked_sub(1)?;
        old.extend(new.get(at..start)?.iter().map(|line| (*line).to_owned()));
        at = start;
        for line in &hunk.lines {
            if line.kind != LineKind::Removed {
                if *new.get(at)? != line.text {
                    return None;
                }
                at += 1;
            }
            if line.kind != LineKind::Added {
                old.push(line.text.clone());
                if line.old? as usize != old.len() {
                    return None;
                }
            }
        }
    }
    old.extend(new.get(at..)?.iter().map(|line| (*line).to_owned()));
    Some(old)
}

fn is_test(path: &str) -> bool {
    let name = path.rsplit('/').next().unwrap_or(path);
    let kind = Kind::of(path);
    if !kind.is_code() || path.split('/').any(|part| part == "fixtures" || part == "testdata") {
        return false;
    }
    let stem = name.split('.').next().unwrap_or(name);
    let folder = path
        .split('/')
        .rev()
        .skip(1)
        .any(|part| ["test", "tests", "__tests__", "spec", "specs", "e2e", "androidTest"].contains(&part));
    folder
        || name.contains(".test.")
        || name.contains(".spec.")
        || stem.ends_with("_test")
        || (kind == Kind::Python && (stem.starts_with("test_") || stem == "conftest"))
        || (kind == Kind::Braces && (stem.ends_with("Test") || stem.ends_with("Tests")))
}

fn is_script(path: &str, whole: bool, lines: &[Line]) -> bool {
    let name = path.rsplit('/').next().unwrap_or(path);
    let folders =
        ["scripts", "script", "bin", "tools", "examples", "example", "benches", "bench", "cli", "cmd", "xtask"];
    let mut parts = path.split('/').rev().skip(1);
    let stem = name.split('.').next().unwrap_or(name);
    if parts.any(|part| folders.contains(&part))
        || ["main", "build", "cli", "setup", "manage", "gulpfile", "Main"].contains(&stem)
        || name.contains(".config.")
    {
        return true;
    }
    let says = |word: &str| lines.iter().any(|line| line.text.contains(word));
    let first = lines.first().filter(|_| whole).is_some_and(|line| line.text.starts_with("#!"));
    match Kind::of(path) {
        Kind::Python => first || says("if __name__ ==") || says("import argparse") || says("import click"),
        Kind::Go => says("package main"),
        _ => first,
    }
}

impl Reading {
    fn new(source: Source) -> Self {
        let Source { change, text, size } = source;
        let kind = Kind::of(&change.path);
        let side = |wanted: Side| -> Vec<(u32, String)> {
            change
                .lines()
                .filter_map(|line| {
                    let number = if wanted == Side::New { line.new } else { line.old };
                    number.map(|number| (number, line.text.clone()))
                })
                .collect()
        };
        let number = |lines: Vec<String>| -> Vec<(u32, String)> {
            lines.into_iter().enumerate().map(|(ix, line)| (ix as u32 + 1, line)).collect()
        };
        let read = text.as_deref().and_then(|text| {
            let new: Vec<&str> = text.lines().collect();
            let old = undo(&change, &new)?;
            Some((number(old), number(new.into_iter().map(str::to_owned).collect())))
        });
        let complete = matches!(change.status, FileStatus::Added | FileStatus::Deleted);
        let whole = !change.binary && (read.is_some() || complete);
        let (old, new) = read.unwrap_or_else(|| (side(Side::Old), side(Side::New)));
        let old = lex::read(kind, old.iter().map(|(number, text)| (*number, text.as_str())));
        let new = lex::read(kind, new.iter().map(|(number, text)| (*number, text.as_str())));
        let (old_modules, new_modules) = (spans::test_modules(kind, &old), spans::test_modules(kind, &new));
        let test = is_test(&change.path);
        Self { change, whole, kind, test, old, new, size, old_modules, new_modules }
    }

    fn side(&self, side: Side) -> &[Line] {
        if side == Side::New { &self.new } else { &self.old }
    }

    fn place(&self, side: Side, number: u32) -> Option<usize> {
        self.side(side).binary_search_by_key(&number, |line| line.number).ok()
    }

    fn line(&self, side: Side, number: u32) -> Option<&Line> {
        self.place(side, number).map(|ix| &self.side(side)[ix])
    }

    fn in_test(&self, side: Side, number: u32) -> bool {
        let modules = if side == Side::New { &self.new_modules } else { &self.old_modules };
        self.test || modules.iter().any(|module| module.contains(&number))
    }

    fn blocks(&self) -> Vec<Block> {
        let mut out: Vec<Block> = Vec::new();
        for hunk in &self.change.hunks {
            let mut open = false;
            for line in &hunk.lines {
                if line.kind == LineKind::Context {
                    open = false;
                    continue;
                }
                if !open {
                    out.push(Block { old: Vec::new(), new: Vec::new() });
                    open = true;
                }
                let Some(block) = out.last_mut() else { continue };
                match line.kind {
                    LineKind::Added => block.new.extend(line.new),
                    _ => block.old.extend(line.old),
                }
            }
        }
        out
    }

    /// The whole text of a side, when it is known. For colouring an excerpt.
    pub fn text(&self, side: Side) -> Option<String> {
        self.whole.then(|| self.side(side).iter().flat_map(|line| [line.text.as_str(), "\n"]).collect())
    }

    /// The nearest line of the new file to one that is gone.
    fn near(&self, old: u32) -> Option<u32> {
        let lines: Vec<&ChangeLine> = self.change.lines().collect();
        let at = lines.iter().position(|line| line.kind == LineKind::Removed && line.old == Some(old))?;
        let after = lines[at..].iter().find_map(|line| line.new);
        after.or_else(|| lines[..at].iter().rev().find_map(|line| line.new))
    }
}

/// What every file says about the others, so moved things are not taken for new or gone.
#[derive(Default)]
struct Shared {
    /// How often a line was removed somewhere, by its trimmed text.
    gone: HashMap<String, usize>,
    /// Names of every test case that exists after the change.
    cases: HashSet<String>,
    /// Handlers without a body that were removed.
    silent: HashMap<String, usize>,
}

struct Finder {
    files: Vec<Reading>,
    findings: Vec<Finding>,
    shared: Shared,
}

pub fn check(sources: Vec<Source>) -> Report {
    let files: Vec<Reading> = sources.into_iter().map(Reading::new).collect();
    let count = |kind| files.iter().map(|file| file.change.count(kind)).sum();
    let (added, removed) = (count(LineKind::Added), count(LineKind::Removed));
    let mut finder = Finder { files: Vec::new(), findings: Vec::new(), shared: shared(&files) };
    finder.files = files;
    let mut skipped = HashSet::new();
    finder.bulk(&mut skipped);
    for ix in 0..finder.files.len() {
        finder.conflicts(ix);
        finder.lines(ix, skipped.contains(&ix));
        if skipped.contains(&ix) {
            continue;
        }
        finder.swallowed(ix);
        finder.packages(ix);
        finder.tests(ix);
    }
    finder.guards();
    let Finder { files, mut findings, .. } = finder;
    findings.sort_by(|a, b| (a.check, &a.path, a.line, a.mark.start).cmp(&(b.check, &b.path, b.line, b.mark.start)));
    let mut seen: HashMap<u64, u32> = HashMap::new();
    for finding in &mut findings {
        let ordinal = seen.entry(finding.key).or_default();
        *ordinal += 1;
        let mut hasher = DefaultHasher::new();
        (finding.key, *ordinal).hash(&mut hasher);
        finding.key = hasher.finish();
    }
    Report { files, findings, added, removed }
}

fn shared(files: &[Reading]) -> Shared {
    let mut shared = Shared::default();
    for file in files {
        for line in file.change.lines().filter(|line| line.kind == LineKind::Removed) {
            *shared.gone.entry(line.text.trim().to_owned()).or_default() += 1;
        }
        shared.cases.extend(spans::cases(file.kind, &file.new).into_iter().map(|case| case.name));
        let removed: HashSet<u32> =
            file.change.lines().filter(|line| line.kind == LineKind::Removed).filter_map(|line| line.old).collect();
        for silent in spans::silent(file.kind, &file.old) {
            if removed.contains(&silent.from)
                && let Some(line) = file.line(Side::Old, silent.from)
            {
                *shared.silent.entry(line.text.trim().to_owned()).or_default() += 1;
            }
        }
    }
    shared
}

/// Uses one of the counted things up.
fn take(counts: &mut HashMap<String, usize>, text: &str) -> bool {
    let Some(left) = counts.get_mut(text.trim()).filter(|left| **left > 0) else { return false };
    *left -= 1;
    true
}

fn size_text(bytes: u64) -> String {
    if bytes < 1_000_000 { format!("{} KB", bytes.div_ceil(1000)) } else { format!("{:.1} MB", bytes as f64 / 1e6) }
}

impl Finder {
    fn add(&mut self, check: Check, file: usize, side: Side, line: Option<u32>, mark: Range<usize>, saw: String) {
        let reading = &self.files[file];
        let raw = line.and_then(|line| reading.line(side, line)).map_or("", |line| line.text.trim_end());
        let near = match (side, line) {
            (Side::Old, Some(line)) => reading.near(line),
            _ => line,
        };
        let path = reading.change.path.clone();
        let mut hasher = DefaultHasher::new();
        (check, &path, raw.trim()).hash(&mut hasher);
        if line.is_none() {
            saw.hash(&mut hasher);
        }
        let key = hasher.finish();
        let text = secrets::mask(raw);
        self.findings.push(Finding { check, file, path, side, line, near, saw, text, mark, key });
    }

    fn conflicts(&mut self, ix: usize) {
        let file = &self.files[ix];
        let added = |line: &&ChangeLine| line.kind == LineKind::Added;
        let is = |line: &ChangeLine, mark: &str| {
            line.text.strip_prefix(mark).is_some_and(|rest| rest.is_empty() || rest.starts_with(' '))
        };
        let mut open = None;
        let mut found = Vec::new();
        for line in file.change.lines().filter(added) {
            let Some(number) = line.new else { continue };
            // A test may hold the text of a conflict in a string on purpose.
            let text = file.test && file.line(Side::New, number).is_some_and(|line| line.in_string(0));
            if text {
                continue;
            }
            if is(line, "<<<<<<<") {
                if let Some(from) = open.replace(number) {
                    found.push((from, "A merge conflict begins here and nothing ends it.".to_owned()));
                }
            }
            if is(line, ">>>>>>>") {
                let saw = match open.take() {
                    Some(from) => (from, format!("A merge conflict is still open here, down to line {number}.")),
                    None => (number, "The end of a merge conflict was left in.".to_owned()),
                };
                found.push(saw);
            }
        }
        found.extend(open.map(|from| (from, "A merge conflict begins here and nothing ends it.".to_owned())));
        for (line, saw) in found {
            self.add(Check::Conflicts, ix, Side::New, Some(line), 0..7, saw);
        }
    }

    fn hits(file: &Reading, side: Side, script: bool, number: u32) -> Vec<Hit> {
        let Some(at) = file.place(side, number) else { return Vec::new() };
        let lines = file.side(side);
        let place = Place {
            path: &file.change.path,
            kind: file.kind,
            test: file.in_test(side, number),
            script,
            before: &lines[at.saturating_sub(8)..at],
        };
        rules::read(place, &lines[at])
    }

    fn lines(&mut self, ix: usize, only_secrets: bool) {
        let file = &self.files[ix];
        let script = is_script(&file.change.path, file.whole, &file.new);
        // A file that already printed does so for a reason. New prints follow its habit.
        let printed: HashSet<String> = file
            .old
            .iter()
            .filter(|_| matches!(file.kind, Kind::Rust | Kind::Python | Kind::Go))
            .flat_map(|line| Self::hits(file, Side::Old, script, line.number))
            .filter(|hit| hit.check == Check::Debug && (hit.what.contains("print") || hit.what.contains("Print")))
            .map(|hit| hit.what)
            .collect();
        let lock = packages::is_lock(&file.change.path);
        let mut found = Vec::new();
        for block in file.blocks() {
            let mut before: Vec<Hit> =
                block.old.iter().flat_map(|&number| Self::hits(file, Side::Old, script, number)).collect();
            for &number in &block.new {
                let hits = Self::hits(file, Side::New, script, number);
                let Some(text) = file.line(Side::New, number).map(|line| line.text.as_str()) else { continue };
                if hits.is_empty() || take(&mut self.shared.gone, text) {
                    continue;
                }
                for hit in hits {
                    if let Some(at) = before.iter().position(|old| old.check == hit.check && old.what == hit.what) {
                        before.swap_remove(at);
                        continue;
                    }
                    let skip = (hit.check == Check::Debug && printed.contains(&hit.what))
                        || (only_secrets && hit.check != Check::Secrets)
                        || lock;
                    if !skip {
                        found.push((number, hit));
                    }
                }
            }
        }
        // A key named on a line and known by its shape is one finding.
        let mut seen = HashSet::new();
        for (number, hit) in found {
            if seen.insert((number, hit.check, hit.what)) {
                self.add(hit.check, ix, Side::New, Some(number), hit.mark, hit.saw);
            }
        }
    }

    fn swallowed(&mut self, ix: usize) {
        let file = &self.files[ix];
        if file.change.status == FileStatus::Deleted {
            return;
        }
        let added: HashSet<u32> =
            file.change.lines().filter(|line| line.kind == LineKind::Added).filter_map(|line| line.new).collect();
        // Where in the new file each removed line used to be, and which old line each kept one was.
        let (mut removed, mut kept) = (Vec::new(), HashMap::new());
        for hunk in &file.change.hunks {
            let mut next = hunk.new_start;
            for line in &hunk.lines {
                match (line.kind, line.old, line.new) {
                    (LineKind::Removed, Some(old), _) => removed.push((next, old)),
                    (LineKind::Context, Some(old), Some(new)) => {
                        kept.insert(new, old);
                    }
                    _ => {}
                }
                next = line.new.map_or(next, |new| new + 1);
            }
        }
        let old: HashSet<u32> = spans::silent(file.kind, &file.old).into_iter().map(|silent| silent.from).collect();
        let blocks = file.blocks();
        let mut found = Vec::new();
        for silent in spans::silent(file.kind, &file.new) {
            let inside = silent.from..=silent.to;
            let touched = inside.clone().any(|number| added.contains(&number))
                || removed.iter().any(|(at, _)| *at > silent.from && *at <= silent.to);
            let already = kept.get(&silent.from).is_some_and(|number| old.contains(number))
                || blocks.iter().any(|block| {
                    block.new.contains(&silent.from) && block.old.iter().any(|number| old.contains(number))
                });
            if !touched || already {
                continue;
            }
            let text = file.line(Side::New, silent.from).map_or("", |line| line.text.as_str());
            if !take(&mut self.shared.silent, text) {
                found.push(silent);
            }
        }
        for silent in found {
            self.add(Check::Swallowed, ix, Side::New, Some(silent.from), silent.mark, silent.saw.to_owned());
        }
    }

    fn packages(&mut self, ix: usize) {
        let file = &self.files[ix];
        let path = file.change.path.clone();
        if !packages::is_list(&path) || file.change.status == FileStatus::Deleted {
            return;
        }
        let read = |side: Side| {
            packages::read(&path, file.side(side).iter().map(|line| (line.number, line.text.as_str())), file.whole)
        };
        let old: HashMap<String, String> =
            read(Side::Old).into_iter().map(|package| (package.name, package.version)).collect();
        let mut seen = HashSet::new();
        let mut found = Vec::new();
        for package in read(Side::New) {
            let loose = packages::loose(&path, &package.version);
            let version = match loose {
                Some(how) if package.version.is_empty() => how.to_owned(),
                Some(how) => format!("{how} (\"{}\")", package.version),
                None => format!("version {}", package.version),
            };
            let saw = match old.get(&package.name) {
                None => format!("A new package: {}, {version}.", package.name),
                Some(before) if loose.is_some() && packages::loose(&path, before).is_none() => {
                    format!("{} went from version {before} to {version}.", package.name)
                }
                Some(_) => continue,
            };
            if seen.insert(package.name.clone()) {
                let text = file.line(Side::New, package.line).map_or("", |line| line.text.as_str());
                let at = text.find(&package.name).unwrap_or(0);
                found.push((package.line, at..text.trim_end().len().max(at), saw));
            }
        }
        for (line, mark, saw) in found {
            self.add(Check::Packages, ix, Side::New, Some(line), mark, saw);
        }
    }

    fn tests(&mut self, ix: usize) {
        let file = &self.files[ix];
        let old = spans::cases(file.kind, &file.old);
        if file.change.status == FileStatus::Deleted {
            if !file.test {
                return;
            }
            let lost = old.iter().filter(|case| !self.shared.cases.contains(&case.name)).count();
            if !old.is_empty() && lost == 0 {
                return;
            }
            let mut saw = match lost {
                0 => "This test file was deleted.".to_owned(),
                1 => "This test file was deleted, with 1 test in it.".to_owned(),
                _ => format!("This test file was deleted, with {lost} tests in it."),
            };
            if let Some(subject) = self.subject(&file.change.path) {
                saw.push_str(&format!(" {subject} was deleted with it."));
            }
            let first = old.first().map_or(1, |case| case.from);
            let line = file.line(Side::Old, first).map(|line| line.number);
            let length = file.line(Side::Old, first).map_or(0, |line| line.text.trim_end().len());
            self.add(Check::Tests, ix, Side::Old, line, 0..length, saw);
            return;
        }
        if old.is_empty() || !(file.test || !file.old_modules.is_empty()) {
            return;
        }
        let new = spans::cases(file.kind, &file.new);
        let names: HashSet<&str> = old.iter().map(|case| case.name.as_str()).collect();
        let removed: HashSet<u32> =
            file.change.lines().filter(|line| line.kind == LineKind::Removed).filter_map(|line| line.old).collect();
        // A new name where an old one stood is a rename.
        let mut renamed: HashSet<u32> = HashSet::new();
        for block in file.blocks() {
            let fresh = new.iter().filter(|case| block.new.contains(&case.from) && !names.contains(case.name.as_str()));
            let gone = old
                .iter()
                .filter(|case| block.old.contains(&case.from) && !self.shared.cases.contains(&case.name))
                .map(|case| case.from);
            renamed.extend(gone.take(fresh.count()));
        }
        let mut found = Vec::new();
        for case in &old {
            let length = |number: u32| file.line(Side::Old, number).map_or(0, |line| line.text.trim_end().len());
            if !self.shared.cases.contains(&case.name) {
                if removed.contains(&case.from) && !renamed.contains(&case.from) {
                    let saw = format!("The test \"{}\" was deleted.", case.name);
                    found.push((Check::Tests, case.from, 0..length(case.from), saw));
                }
                continue;
            }
            let Some(after) = new.iter().find(|after| after.name == case.name) else { continue };
            let Some(&first) = case.asserts.iter().find(|number| removed.contains(number)) else { continue };
            let (had, has) = (case.asserts.len(), after.asserts.len());
            if !(case.whole && after.whole) || has >= had {
                continue;
            }
            let saw = match has {
                0 => format!("The test \"{}\" no longer asserts anything.", case.name),
                _ => format!("The test \"{}\" has {has} of its {had} assertions left.", case.name),
            };
            found.push((Check::Asserts, first, 0..length(first), saw));
        }
        for (check, line, mark, saw) in found {
            self.add(check, ix, Side::Old, Some(line), mark, saw);
        }
    }

    /// The deleted file a deleted test was about, going by its name.
    fn subject(&self, test: &str) -> Option<String> {
        let stem = |path: &str| {
            let name = path.rsplit('/').next().unwrap_or(path).split('.').next().unwrap_or("").to_owned();
            name.trim_start_matches("test_").trim_end_matches("_test").trim_end_matches("Test").to_owned()
        };
        let wanted = stem(test);
        self.files
            .iter()
            .filter(|file| file.change.status == FileStatus::Deleted && !file.test && file.kind.is_code())
            .find(|file| stem(&file.change.path) == wanted)
            .map(|file| file.change.path.clone())
    }

    fn guards(&mut self) {
        struct Use {
            file: usize,
            block: usize,
            line: u32,
            guard: Guard,
        }
        let (mut gone, mut fresh): (Vec<Use>, Vec<Use>) = (Vec::new(), Vec::new());
        for (ix, file) in self.files.iter().enumerate() {
            if file.test || !(file.kind.is_code() || file.kind == Kind::Plain) || prose(&file.change.path) {
                continue;
            }
            for (at, block) in file.blocks().iter().enumerate() {
                for (side, numbers) in [(Side::Old, &block.old), (Side::New, &block.new)] {
                    for &number in numbers {
                        if file.in_test(side, number) {
                            continue;
                        }
                        let Some(line) = file.place(side, number) else { continue };
                        if imports(file.side(side), line) {
                            continue;
                        }
                        let list = if side == Side::Old { &mut gone } else { &mut fresh };
                        let guards = rules::guards(&file.side(side)[line]);
                        list.extend(guards.into_iter().map(|guard| Use { file: ix, block: at, line: number, guard }));
                    }
                }
            }
        }
        let mut lost: Vec<Use> = Vec::new();
        for old in gone {
            let same = |new: &Use| new.guard.name == old.guard.name;
            let beside =
                |new: &Use| new.file == old.file && new.block == old.block && new.guard.group == old.guard.group;
            // The same name anywhere means it moved. Another of its kind in its place means it was replaced.
            let at = fresh
                .iter()
                .position(|new| same(new) && new.file == old.file)
                .or_else(|| fresh.iter().position(same))
                .or_else(|| fresh.iter().position(beside));
            if let Some(at) = at {
                fresh.swap_remove(at);
                continue;
            }
            lost.push(old);
        }
        // With a whole file gone, what it protected is gone too.
        lost.retain(|one| self.files[one.file].change.status != FileStatus::Deleted);
        let mut seen = HashSet::new();
        for one in lost {
            if seen.insert((one.file, one.guard.name.clone())) {
                let saw = format!("{}, which {}, is gone from here.", one.guard.name, one.guard.does);
                self.add(Check::Guards, one.file, Side::Old, Some(one.line), one.guard.mark, saw);
            }
        }
    }

    fn bulk(&mut self, skipped: &mut HashSet<usize>) {
        let mut folders: HashMap<String, (usize, usize)> = HashMap::new();
        let mut found = Vec::new();
        for (ix, file) in self.files.iter().enumerate() {
            let change = &file.change;
            if change.status == FileStatus::Deleted {
                continue;
            }
            if let Some(folder) = build_folder(&change.path) {
                let entry = folders.entry(folder).or_insert((ix, 0));
                entry.1 += 1;
                skipped.insert(ix);
                continue;
            }
            let name = change.path.rsplit('/').next().unwrap_or(&change.path);
            let ends = |list: &[&str]| list.iter().any(|end| name.to_ascii_lowercase().ends_with(end));
            let size = file.size.map_or(String::new(), |size| format!(" It takes {}.", size_text(size)));
            let new = change.status == FileStatus::Added;
            let leftover = ends(&[".log", ".orig", ".rej", ".swp", ".pyc", ".ds_store", ".tmp", ".bak"]);
            let packed = ends(&[
                ".zip", ".tar", ".gz", ".7z", ".jar", ".exe", ".dll", ".so", ".dylib", ".o", ".a", ".wasm", ".db",
                ".sqlite", ".class", ".bin",
            ]);
            if new && leftover {
                skipped.insert(ix);
                found.push((ix, format!("{name} looks like something a tool left behind.{size}")));
                continue;
            }
            if name.starts_with(".env") && new && !ends(&["example", "sample", "template", "dist"]) {
                found.push((
                    ix,
                    format!("{name} was added. Files like it hold the settings of one machine, often with secrets."),
                ));
            }
            let big = file.size.is_some_and(|size| size >= 500_000);
            if change.binary && ((new && packed) || big) {
                found.push((ix, format!("A binary file that a diff cannot show.{size}")));
                continue;
            }
            if packages::is_lock(&change.path) {
                continue;
            }
            if ends(&[".min.js", ".min.css", ".map", ".bundle.js"]) {
                skipped.insert(ix);
                found.push((ix, format!("{name} looks like build output, not like something written.{size}")));
                continue;
            }
            let head = file.new.iter().take(5).filter(|line| line.number <= 5);
            let marked =
                head.filter(|line| file.kind == Kind::Plain || !line.comment().trim().is_empty()).any(|line| {
                    ["@generated", "DO NOT EDIT", "Code generated"].iter().any(|word| line.text.contains(word))
                });
            if marked {
                skipped.insert(ix);
                let saw = "This file says that a tool writes it. Check that the change came from the tool.";
                found.push((ix, saw.to_owned()));
                continue;
            }
            let added = change.added();
            if added > 1500 {
                found.push((ix, format!("{added} lines were added to this one file.{size}")));
            }
        }
        for (folder, (ix, count)) in folders {
            let files = if count == 1 { "1 file".to_owned() } else { format!("{count} files") };
            found.push((ix, format!("{files} in {folder}/, which usually holds what a tool made.")));
        }
        for (ix, saw) in found {
            self.add(Check::Bulk, ix, Side::New, None, 0..0, saw);
        }
    }
}

fn build_folder(path: &str) -> Option<String> {
    let known = [
        "node_modules",
        "dist",
        "target",
        "__pycache__",
        ".next",
        ".nuxt",
        ".turbo",
        ".venv",
        "venv",
        "coverage",
        ".pytest_cache",
        ".gradle",
        ".idea",
        "storybook-static",
    ];
    let mut so_far = String::new();
    let (folders, _) = path.rsplit_once('/')?;
    for part in folders.split('/') {
        if !so_far.is_empty() {
            so_far.push('/');
        }
        so_far.push_str(part);
        if known.contains(&part) {
            return Some(so_far);
        }
    }
    None
}

/// Whether a line only brings names in, also when the list of names runs over several lines.
fn imports(lines: &[Line], ix: usize) -> bool {
    let starts = |code: &str| {
        let code = code.trim_start();
        [
            "import ",
            "import{",
            "from ",
            "use ",
            "pub use ",
            "export {",
            "export *",
            "#include",
            "using ",
            "require_once",
        ]
        .iter()
        .any(|word| code.starts_with(word))
            || code.contains("require(")
    };
    let code = lines[ix].code.trim();
    if starts(code) {
        return true;
    }
    let name = code.trim_end_matches(',');
    if name.is_empty() || !name.bytes().all(|byte| lex::is_word(byte) || b" ,".contains(&byte)) {
        return false;
    }
    for above in lines[..ix].iter().rev().take(40) {
        let code = above.code.trim();
        if starts(code) || code == "import (" {
            return true;
        }
        if code.contains(['(', ';', '=']) {
            return false;
        }
    }
    false
}

/// One line of an excerpt, as the change shows it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Shown {
    pub kind: LineKind,
    pub old: Option<u32>,
    pub new: Option<u32>,
    /// With secrets hidden.
    pub text: String,
    /// Whether something was hidden, so places in the original do not fit any more.
    pub hidden: bool,
    /// The line the finding is about.
    pub here: bool,
}

impl Report {
    /// The lines around a finding, `around` before and after it, with what was removed among them.
    pub fn excerpt(&self, finding: &Finding, around: usize) -> Vec<Shown> {
        let (Some(file), Some(number)) = (self.files.get(finding.file), finding.line) else { return Vec::new() };
        let is_here = |old: Option<u32>, new: Option<u32>, kind: LineKind| match finding.side {
            Side::New => new == Some(number),
            Side::Old => old == Some(number) && kind != LineKind::Context,
        };
        let mut key = false;
        let mut show = |kind, old, new, raw: &str| {
            // The lines of a key file say nothing about themselves, so its first line decides.
            key |= raw.contains("-----BEGIN ") && raw.contains("PRIVATE KEY");
            let inside = key && !raw.contains("-----");
            key &= !raw.contains("-----END ");
            let text = if inside { "••••••••".to_owned() } else { secrets::mask(raw) };
            Shown { kind, old, new, hidden: text != raw, text, here: is_here(old, new, kind) }
        };
        let hunk =
            file.change.hunks.iter().find_map(|hunk| {
                Some((hunk, hunk.lines.iter().position(|line| is_here(line.old, line.new, line.kind))?))
            });
        let Some((hunk, at)) = hunk else {
            // A finding can stand on a line that did not change itself.
            let Some(at) = file.place(finding.side, number) else { return Vec::new() };
            let lines = file.side(finding.side);
            let range = at.saturating_sub(around)..(at + around + 1).min(lines.len());
            return lines[range]
                .iter()
                .map(|line| {
                    let (old, new) =
                        if finding.side == Side::New { (None, Some(line.number)) } else { (Some(line.number), None) };
                    show(LineKind::Context, old, new, &line.text)
                })
                .collect();
        };
        let mut out = Vec::new();
        let missing = around.saturating_sub(at) as u32;
        let first = hunk.lines.first();
        if let Some((old, new)) =
            first.and_then(|line| Some((line.old.unwrap_or(hunk.old_start), line.new.unwrap_or(hunk.new_start))))
            && file.whole
        {
            for back in (1..=missing).rev() {
                if let (Some(old), Some(new)) = (old.checked_sub(back), new.checked_sub(back))
                    && let Some(line) = file.line(Side::New, new)
                    && file.line(Side::Old, old).is_some_and(|before| before.text == line.text)
                {
                    out.push(show(LineKind::Context, Some(old), Some(new), &line.text));
                }
            }
        }
        let end = (at + around + 1).min(hunk.lines.len());
        for line in &hunk.lines[at.saturating_sub(around)..end] {
            out.push(show(line.kind, line.old, line.new, &line.text));
        }
        let missing = (at + around + 1 - end) as u32;
        let (old, new) = hunk.lines.iter().fold((hunk.old_start, hunk.new_start), |(old, new), line| {
            (line.old.map_or(old, |at| at + 1), line.new.map_or(new, |at| at + 1))
        });
        for ahead in 0..missing {
            if let Some(line) = file.line(Side::New, new + ahead).filter(|_| file.whole)
                && file.line(Side::Old, old + ahead).is_some_and(|before| before.text == line.text)
            {
                out.push(show(LineKind::Context, Some(old + ahead), Some(new + ahead), &line.text));
            }
        }
        out
    }
}

/// Reads and checks a set of changes.
pub fn run(git: Option<&Git>, changes: &[FileChange]) -> Report {
    check(gather(git, changes))
}
