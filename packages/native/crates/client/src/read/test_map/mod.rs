//! Which tests stand behind a change: found by file name, by import and by the names they use.

pub mod imports;
pub mod lcov;
pub mod run;
pub mod scan;

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::path::PathBuf;
use std::sync::Arc;
use std::time::SystemTime;

use imports::{Layout, folder, join};
pub use run::Command;
use scan::{Found, Func, Lang, mask, scan, words};

use crate::change::{FileChange, FileStatus, LineKind};
use crate::git::Git;

/// A file longer than this is generated or data.
const FILE_LIMIT: usize = 1_000_000;
/// Reading stops here, so that a very large repository still answers.
const TOTAL_LIMIT: usize = 96_000_000;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FuncChange {
    New,
    Changed,
    /// The same code came from another changed file.
    Moved,
    Removed,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CaseChange {
    Same,
    New,
    Changed,
    Removed,
}

/// What ties a test file to a source file, closest first.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum How {
    Inline,
    Name,
    Import,
    /// Names one of the functions and reaches the file through this one.
    Through(String),
    /// Names this function, and no import was found.
    Mentions(String),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Link {
    pub test: usize,
    pub how: How,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SourceState {
    TestsChanged,
    HasTests,
    /// Tests import a file that imports this one, and none names a function of it.
    Reached,
    NoTest,
    Deleted,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Function {
    pub owner: Option<String>,
    pub name: String,
    pub change: FuncChange,
    /// Where the same code was before, or went.
    pub other: Option<String>,
    /// One-based lines, in the old file when it was removed.
    pub first: u32,
    pub last: u32,
    /// Test cases that use the name: the test file, then the case in it.
    pub cases: Vec<(usize, usize)>,
    /// Test files that use the name only outside their cases, in a helper or a setup.
    pub helpers: Vec<usize>,
    /// Of its added lines that the coverage file knows, how many ran.
    pub ran: Option<(usize, usize)>,
}

impl Function {
    pub fn named(&self) -> bool {
        !self.cases.is_empty() || !self.helpers.is_empty()
    }

    /// A default export without a name gives a test nothing to be matched by.
    pub fn nameless(&self) -> bool {
        self.name == "default"
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Source {
    pub path: String,
    pub status: FileStatus,
    pub state: SourceState,
    pub functions: Vec<Function>,
    pub links: Vec<Link>,
    /// Test files that import a file that imports this one, with that file.
    pub reached: Vec<(String, String)>,
    /// The file on disk is not the one in the change, so its functions are not listed.
    pub stale: bool,
    pub text: Arc<str>,
    pub old_text: Arc<str>,
    pub added: BTreeSet<u32>,
    pub coverage: Option<Covered>,
}

/// What a coverage file says about one source file.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Covered {
    pub file: usize,
    pub lines: BTreeMap<u32, u64>,
    /// The code was written after the coverage file, so its lines may have moved.
    pub older: bool,
    /// Of the added lines it knows, how many ran.
    pub ran: (usize, usize),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Case {
    pub found: Found,
    pub change: CaseChange,
    /// Skipped now, and not before this change.
    pub newly_skipped: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TestFile {
    pub path: String,
    /// How this change touched it. An inline test module only counts when a case of it changed.
    pub status: Option<FileStatus>,
    /// Holds the code it tests as well.
    pub inline: bool,
    pub stale: bool,
    pub cases: Vec<Case>,
    pub text: Arc<str>,
    pub old_text: Arc<str>,
    pub added: BTreeSet<u32>,
}

impl TestFile {
    pub fn changed(&self) -> bool {
        match self.inline {
            true => self.cases.iter().any(|case| case.change != CaseChange::Same),
            false => self.status.is_some(),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Coverage {
    pub path: String,
    pub written: SystemTime,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Report {
    pub sources: Vec<Source>,
    pub tests: Vec<TestFile>,
    /// Changed files in languages this does not read.
    pub other: usize,
    pub commands: Vec<Command>,
    pub coverage: Vec<Coverage>,
    /// Not every test file was read, because there is too much to read.
    pub cut: bool,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Totals {
    /// New and changed functions, and how many of them a test names.
    pub functions: usize,
    pub named: usize,
    pub new: usize,
    pub changed: usize,
    pub removed: usize,
    pub skipped: usize,
    pub newly_skipped: usize,
    pub only: usize,
}

impl Report {
    pub fn totals(&self) -> Totals {
        let mut totals = Totals::default();
        for function in self.sources.iter().flat_map(|source| &source.functions) {
            if matches!(function.change, FuncChange::New | FuncChange::Changed) && !function.nameless() {
                totals.functions += 1;
                totals.named += usize::from(function.named());
            }
        }
        for case in self.tests.iter().flat_map(|test| &test.cases) {
            match case.change {
                CaseChange::Same => {}
                CaseChange::New => totals.new += 1,
                CaseChange::Changed => totals.changed += 1,
                CaseChange::Removed => {
                    totals.removed += 1;
                    continue;
                }
            }
            totals.skipped += usize::from(case.found.skipped);
            totals.newly_skipped += usize::from(case.newly_skipped);
            totals.only += usize::from(case.found.only);
        }
        totals
    }
}

fn are(count: usize, one: &str, end: &str) -> String {
    if count == 1 {
        format!("1 {one} {}", end.replace("were", "was").replace("are", "is"))
    } else {
        format!("{count} {one}s {end}")
    }
}

impl Totals {
    /// The change in a few sentences, without a verdict.
    pub fn sentence(&self) -> String {
        let mut said = vec![match (self.named, self.functions) {
            (_, 0) => "No named function changed.".to_owned(),
            (named, 1) if named == 1 => "The one changed function is named in a test.".to_owned(),
            (_, 1) => "The one changed function is not named in a test.".to_owned(),
            (named, all) => {
                format!("{named} of {all} changed functions {} named in a test.", if named == 1 { "is" } else { "are" })
            }
        }];
        let mut parts = Vec::new();
        if self.new > 0 {
            parts.push(are(self.new, "test", "were added"));
        }
        if self.removed > 0 {
            parts.push(are(self.removed, "test", "were removed"));
        }
        if self.newly_skipped > 0 {
            parts.push(are(self.newly_skipped, "test", "are now skipped"));
        }
        if self.skipped > self.newly_skipped {
            parts.push(are(self.skipped - self.newly_skipped, "changed test", "are skipped as before"));
        }
        if let Some(last) = parts.pop() {
            said.push(if parts.is_empty() { format!("{last}.") } else { format!("{} and {last}.", parts.join(", ")) });
        }
        if self.only > 0 {
            said.push("A changed test is marked to run alone, so others in its file may not run.".to_owned());
        }
        said.join(" ")
    }
}

/// Whether a path is a test file by its name or folder.
pub fn is_test(path: &str) -> bool {
    let name = path.rsplit('/').next().unwrap_or(path);
    let mut folders = folder(path).split('/');
    match Lang::of(path) {
        Some(Lang::Js) => {
            [".test.", ".spec."].iter().any(|part| name.contains(part)) || folders.any(|f| f == "__tests__")
        }
        Some(Lang::Rust) => name == "tests.rs" || folders.any(|folder| folder == "tests"),
        Some(Lang::Python) => name.starts_with("test_") || name.ends_with("_test.py"),
        Some(Lang::Go) => name.ends_with("_test.go"),
        None => false,
    }
}

/// `session.test.ts` and `session.ts` share a stem, and their folders must agree where both have some.
pub fn same_name(test: &str, source: &str) -> bool {
    if Lang::of(test) != Lang::of(source) {
        return false;
    }
    fn stem(path: &str) -> String {
        let name = path.rsplit('/').next().unwrap_or(path);
        let name = name.rsplit_once('.').map_or(name, |(stem, _)| stem);
        let name = [".test", ".spec", "_test"].iter().find_map(|end| name.strip_suffix(end)).unwrap_or(name);
        name.strip_prefix("test_").unwrap_or(name).replace('-', "_").to_lowercase()
    }
    fn folders(path: &str) -> Vec<&str> {
        let plain = |part: &&str| !matches!(*part, "" | "src" | "lib" | "test" | "tests" | "__tests__" | "spec");
        folder(path).split('/').filter(plain).collect()
    }
    let (mut test_folders, source_folders) = (folders(test), folders(source));
    let mut name = stem(test);
    if name == "tests" {
        name = test_folders.pop().unwrap_or_default().replace('-', "_");
    }
    if name != stem(source) {
        return false;
    }
    if matches!(name.as_str(), "index" | "mod" | "lib" | "main" | "util" | "utils" | "types") {
        return test_folders == source_folders;
    }
    test_folders.ends_with(&source_folders) || source_folders.ends_with(&test_folders)
}

/// The file before the change, made by taking the change back. Nothing when the text is not what the change left.
pub fn before(text: &str, change: &FileChange) -> Option<String> {
    let new: Vec<&str> = text.split('\n').map(|line| line.strip_suffix('\r').unwrap_or(line)).collect();
    let mut old: Vec<&str> = Vec::new();
    let mut at = 0;
    for hunk in &change.hunks {
        let start = (hunk.new_start as usize).saturating_sub(1);
        old.extend(new.get(at..start)?);
        at = start;
        for line in &hunk.lines {
            if line.kind != LineKind::Added {
                old.push(&line.text);
            }
            if line.kind != LineKind::Removed {
                if new.get(at)? != &line.text {
                    return None;
                }
                at += 1;
            }
        }
    }
    old.extend(new.get(at..)?);
    Some(old.join("\n"))
}

fn removed_text(change: &FileChange) -> String {
    let lines = change.lines().filter(|line| line.kind == LineKind::Removed);
    lines.map(|line| line.text.as_str()).collect::<Vec<_>>().join("\n")
}

fn added_lines(change: &FileChange) -> BTreeSet<u32> {
    change.lines().filter(|line| line.kind == LineKind::Added).filter_map(|line| line.new).collect()
}

/// Both sides of a changed file, or nothing when the disk does not match the change.
fn sides(git: &Git, change: &FileChange) -> Option<(String, String)> {
    if change.status == FileStatus::Deleted {
        return Some((String::new(), removed_text(change)));
    }
    let new = git.file(None, &change.path).ok().filter(|text| text.len() <= FILE_LIMIT)?;
    let old = before(&new, change)?;
    Some((new, if change.status == FileStatus::Added { String::new() } else { old }))
}

/// Lines without comments and spacing, so that only a real edit makes two pieces differ.
struct Plain(Vec<String>);

impl Plain {
    fn new(text: &str, lang: Lang) -> Self {
        let code = mask(text, lang, true);
        Self(code.split('\n').map(|line| line.split_whitespace().collect::<Vec<_>>().join(" ")).collect())
    }

    fn piece(&self, first: u32, last: u32) -> String {
        let lines = self.0.get(first.saturating_sub(1) as usize..last as usize).unwrap_or_default();
        lines.iter().filter(|line| !line.is_empty()).map(String::as_str).collect::<Vec<_>>().join("\n")
    }
}

fn functions(new: &str, old: &str, lang: Lang) -> (Vec<Function>, Vec<String>) {
    let (now, was) = (scan(new, lang, false).functions, scan(old, lang, false).functions);
    let (now_plain, was_plain) = (Plain::new(new, lang), Plain::new(old, lang));
    let mut left: Vec<Option<&Func>> = was.iter().filter(|f| !f.helper).map(Some).collect();
    let mut found = Vec::new();
    let mut pieces = Vec::new();
    let mut add = |function: &Func, change: FuncChange, piece: String| {
        found.push(Function {
            owner: function.owner.clone(),
            name: function.name.clone(),
            change,
            other: None,
            first: function.first,
            last: function.last,
            cases: Vec::new(),
            helpers: Vec::new(),
            ran: None,
        });
        pieces.push(piece);
    };
    for function in now.iter().filter(|f| !f.helper) {
        let piece = now_plain.piece(function.first, function.last);
        let same = |f: &&mut Option<&Func>| f.is_some_and(|f| f.owner == function.owner && f.name == function.name);
        match left.iter_mut().find(same).and_then(Option::take) {
            None => add(function, FuncChange::New, piece),
            Some(was) if was_plain.piece(was.first, was.last) != piece => add(function, FuncChange::Changed, piece),
            Some(_) => {}
        }
    }
    for function in left.into_iter().flatten() {
        add(function, FuncChange::Removed, was_plain.piece(function.first, function.last));
    }
    (found, pieces)
}

/// The cases of a test file, the removed ones last.
fn cases(new: &str, old: &str, lang: Lang) -> Vec<Case> {
    let (now, was) = (scan(new, lang, true).cases, scan(old, lang, true).cases);
    let (now_plain, was_plain) = (Plain::new(new, lang), Plain::new(old, lang));
    let piece = |plain: &Plain, case: &Found| plain.piece(case.first, case.last);
    let mut left: Vec<Option<&Found>> = was.iter().map(Some).collect();
    let mut pairs: Vec<Option<&Found>> = now
        .iter()
        .map(|case| {
            let same = |was: &&mut Option<&Found>| was.is_some_and(|w| w.group == case.group && w.title == case.title);
            left.iter_mut().find(same).and_then(Option::take)
        })
        .collect();
    // The same body under a new title is a renamed case, not one gone and one new.
    for (case, pair) in now.iter().zip(&mut pairs).filter(|(_, pair)| pair.is_none()) {
        let body = piece(&now_plain, case).replacen(&case.title, "", 1);
        let same =
            |was: &&mut Option<&Found>| was.is_some_and(|w| piece(&was_plain, w).replacen(&w.title, "", 1) == body);
        *pair = left.iter_mut().find(same).and_then(Option::take);
    }
    let kept = now.iter().zip(pairs).map(|(case, was)| Case {
        change: match was {
            None => CaseChange::New,
            Some(was) if piece(&was_plain, was) == piece(&now_plain, case) => CaseChange::Same,
            Some(_) => CaseChange::Changed,
        },
        newly_skipped: case.skipped && !was.is_some_and(|was| was.skipped) && !old.is_empty(),
        found: case.clone(),
    });
    let gone = left.iter().flatten();
    let gone = gone.map(|case| Case { found: (*case).clone(), change: CaseChange::Removed, newly_skipped: false });
    kept.chain(gone).collect()
}

/// Test code with its comments, strings and import statements blanked, so what is left is use.
fn used(text: &str, lang: Lang) -> String {
    let code = mask(text, lang, false);
    let mut out = code.clone().into_bytes();
    let starts = std::iter::once(0).chain(code.match_indices('\n').map(|(at, _)| at + 1));
    for start in starts {
        let line = code[start..].trim_start_matches([' ', '\t']);
        let end = match lang {
            Lang::Js if line.starts_with("import ") || line.starts_with("import{") => {
                let open = code[start..].find(['"', '\'']).map(|at| start + at);
                open.and_then(|open| code[open + 1..].find(['"', '\'']).map(|at| open + at + 2))
            }
            Lang::Rust if line.starts_with("use ") || line.starts_with("pub use ") => {
                code[start..].find(';').map(|at| start + at)
            }
            Lang::Python if line.starts_with("import ") || line.starts_with("from ") => {
                let line_end = code[start..].find('\n').map_or(code.len(), |at| start + at);
                match code[start..line_end].contains('(') {
                    true => code[start..].find(')').map(|at| start + at),
                    false => Some(line_end),
                }
            }
            _ => None,
        };
        for b in &mut out[start..end.unwrap_or(start)] {
            if *b != b'\n' {
                *b = b' ';
            }
        }
    }
    String::from_utf8(out).unwrap_or(code)
}

/// The word a test would have to use to reach a function.
fn needle(function: &Function) -> &str {
    match (&function.owner, function.name.as_str()) {
        (Some(owner), "constructor" | "new" | "__init__") => owner,
        (_, name) => name,
    }
}

/// A name odd enough that finding it in a test without an import still means something.
fn distinctive(name: &str) -> bool {
    name.len() >= 8 && (name.contains('_') || name.chars().skip(1).any(char::is_uppercase))
}

struct Reader<'a> {
    git: &'a Git,
    layout: Layout,
    seen: usize,
    cut: bool,
    imports: HashMap<String, BTreeSet<String>>,
}

impl Reader<'_> {
    fn text(&mut self, path: &str) -> Option<String> {
        if self.seen > TOTAL_LIMIT {
            self.cut = true;
            return None;
        }
        let text = self.git.file(None, path).ok()?;
        self.seen += text.len();
        (text.len() <= FILE_LIMIT).then_some(text)
    }

    fn imports_of(&mut self, path: &str) -> BTreeSet<String> {
        if let Some(known) = self.imports.get(path) {
            return known.clone();
        }
        let text = self.text(path).unwrap_or_default();
        let found = Lang::of(path).map(|lang| self.layout.imports(path, lang, &text, false)).unwrap_or_default();
        self.imports.insert(path.to_owned(), found.clone());
        found
    }
}

/// The part of a Rust file its inline tests are in.
fn test_part(text: &str) -> &str {
    text.find("#[cfg(test)]").or_else(|| text.find("#[test]")).map_or("", |at| &text[at..])
}

pub fn read(git: &Git, changes: &[FileChange]) -> Result<Report, String> {
    let mut layout = Layout::read(git)?;
    let gone = changes.iter().filter(|change| change.status == FileStatus::Deleted).map(|change| change.path.clone());
    // A test may still import a file that is gone.
    layout.files.extend(gone);
    let mut reader = Reader { git, layout, seen: 0, cut: false, imports: HashMap::new() };
    let mut report = Report::default();

    let mut changed_tests: BTreeMap<&str, &FileChange> = BTreeMap::new();
    let mut pieces: Vec<Vec<String>> = Vec::new();
    for change in changes {
        let Some(lang) = Lang::of(&change.path).filter(|_| !change.binary) else {
            report.other += 1;
            continue;
        };
        if is_test(&change.path) {
            changed_tests.insert(&change.path, change);
            continue;
        }
        let both = sides(git, change);
        let stale = both.is_none();
        let (new, old) = both.unwrap_or_default();
        let (functions, plain) = functions(&new, &old, lang);
        pieces.push(plain);
        report.sources.push(Source {
            path: change.path.clone(),
            status: change.status,
            state: SourceState::NoTest,
            functions,
            links: Vec::new(),
            reached: Vec::new(),
            stale,
            added: if stale { BTreeSet::new() } else { added_lines(change) },
            text: new.into(),
            old_text: old.into(),
            coverage: None,
        });
    }
    find_moves(&mut report.sources, &pieces);
    link(&mut reader, &mut report, changes, &changed_tests);
    name(&mut report);
    judge(&mut report);
    coverage(git, &mut report);
    report.commands = commands(git, &reader.layout, &report);
    report.cut = reader.cut;
    Ok(report)
}

fn find_moves(sources: &mut [Source], pieces: &[Vec<String>]) {
    let mut removed: HashMap<(&str, &str), (usize, usize)> = HashMap::new();
    let names: Vec<Vec<String>> =
        sources.iter().map(|source| source.functions.iter().map(|f| f.name.clone()).collect()).collect();
    for (at, source) in sources.iter().enumerate() {
        for (ix, function) in source.functions.iter().enumerate() {
            if function.change == FuncChange::Removed {
                removed.insert((&names[at][ix], &pieces[at][ix]), (at, ix));
            }
        }
    }
    let paths: Vec<String> = sources.iter().map(|source| source.path.clone()).collect();
    let mut pairs = Vec::new();
    for (at, source) in sources.iter().enumerate() {
        for (ix, function) in source.functions.iter().enumerate() {
            if function.change == FuncChange::New
                && let Some(from) = removed.remove(&(names[at][ix].as_str(), pieces[at][ix].as_str()))
            {
                pairs.push((from, (at, ix)));
            }
        }
    }
    for (from, to) in pairs {
        let target = &mut sources[to.0].functions[to.1];
        (target.change, target.other) = (FuncChange::Moved, Some(paths[from.0].clone()));
        sources[from.0].functions[from.1].other = Some(paths[to.0].clone());
    }
}

/// Finds the test files behind each source file.
fn link(reader: &mut Reader, report: &mut Report, changes: &[FileChange], changed_tests: &BTreeMap<&str, &FileChange>) {
    let sources: HashMap<String, usize> =
        report.sources.iter().enumerate().map(|(ix, source)| (source.path.clone(), ix)).collect();
    let langs: HashSet<Lang> = report.sources.iter().filter_map(|source| Lang::of(&source.path)).collect();
    let needles: Vec<Vec<(String, bool)>> = report
        .sources
        .iter()
        .map(|source| {
            let functions = source.functions.iter().filter(|function| !function.nameless());
            functions.map(|f| (needle(f).to_owned(), f.owner.is_none() && distinctive(&f.name))).collect()
        })
        .collect();
    let wanted: HashSet<&str> = needles.iter().flatten().map(|(name, _)| name.as_str()).collect();
    let paths: Vec<String> = reader.layout.files.iter().cloned().collect();
    for path in paths {
        let Some(lang) = Lang::of(&path) else { continue };
        let named_test = is_test(&path);
        let change = changed_tests.get(path.as_str()).copied();
        if (!langs.contains(&lang) && change.is_none()) || (!named_test && lang != Lang::Rust) {
            continue;
        }
        let both = change.map(|change| sides(reader.git, change));
        let stale = both.as_ref().is_some_and(Option::is_none);
        let (text, old) = match both.flatten() {
            Some(both) => both,
            None => (reader.text(&path).unwrap_or_default(), String::new()),
        };
        let inline = !named_test;
        // A deleted test still says what it was about.
        let whole = if text.is_empty() { &old } else { &text };
        let body = if inline { test_part(whole) } else { whole };
        if body.is_empty() {
            continue;
        }
        let used_names: HashSet<&str> =
            words(body).map(|(_, word)| word).filter(|word| wanted.contains(word)).collect();
        let used_names: HashSet<String> = match used_names.is_empty() {
            true => HashSet::new(),
            false => {
                let code = used(body, lang);
                words(&code).filter(|(_, word)| used_names.contains(word)).map(|(_, word)| word.to_owned()).collect()
            }
        };
        let imported = reader.layout.imports(&path, lang, body, inline);
        let mut steps: HashMap<usize, String> = HashMap::new();
        for middle in imported.iter().chain(inline.then_some(&path)) {
            for reached in reader.imports_of(middle) {
                if let Some(&ix) = sources.get(&reached) {
                    steps.entry(ix).or_insert_with(|| middle.clone());
                }
            }
        }
        let mut links = Vec::new();
        for (ix, source) in report.sources.iter_mut().enumerate() {
            if Lang::of(&source.path) != Some(lang) {
                continue;
            }
            let names = needles[ix].iter().find(|(name, _)| used_names.contains(name));
            let odd = needles[ix].iter().find(|(name, odd)| *odd && used_names.contains(name));
            let package = lang == Lang::Go && folder(&source.path) == folder(&path);
            let how = if inline && source.path == path {
                How::Inline
            } else if !inline && same_name(&path, &source.path) {
                How::Name
            } else if imported.contains(&source.path) || (package && names.is_some()) {
                How::Import
            } else if let (Some(via), true) = (steps.get(&ix), names.is_some()) {
                How::Through(via.clone())
            } else if let Some((name, _)) = odd {
                How::Mentions(name.clone())
            } else {
                if let Some(via) = steps.get(&ix) {
                    source.reached.push((path.clone(), via.clone()));
                }
                continue;
            };
            links.push((ix, how));
        }
        if links.is_empty() && change.is_none() {
            continue;
        }
        let mut change = change;
        let mut old = old;
        if inline {
            change = changes.iter().find(|change| change.path == path);
            old = change.and_then(|change| sides(reader.git, change)).map(|(_, old)| old).unwrap_or(text.clone());
        }
        let before = if change.is_some() { &old } else { &text };
        let test = TestFile {
            cases: cases(&text, before, lang),
            path,
            status: change.map(|change| change.status),
            inline,
            stale,
            added: change.filter(|_| !stale).map(added_lines).unwrap_or_default(),
            text: text.into(),
            old_text: old.into(),
        };
        if inline && test.cases.is_empty() {
            continue;
        }
        let at = report.tests.len();
        report.tests.push(test);
        for (ix, how) in links {
            report.sources[ix].links.push(Link { test: at, how });
        }
    }
    for source in &mut report.sources {
        source.links.sort_by(|a, b| a.how.cmp(&b.how));
    }
}

/// Finds the cases that use each function's name.
fn name(report: &mut Report) {
    let uses: Vec<HashMap<String, BTreeSet<u32>>> = report
        .tests
        .iter()
        .map(|test| {
            let Some(lang) = Lang::of(&test.path) else { return HashMap::new() };
            let mut lines: HashMap<String, BTreeSet<u32>> = HashMap::new();
            for (at, line) in used(&test.text, lang).split('\n').enumerate() {
                for (_, word) in words(line) {
                    lines.entry(word.to_owned()).or_default().insert(at as u32 + 1);
                }
            }
            lines
        })
        .collect();
    let helpers: Vec<Vec<(u32, u32)>> = report
        .tests
        .iter()
        .map(|test| {
            let lang = Lang::of(&test.path).filter(|_| test.inline);
            let found = lang.map(|lang| scan(&test.text, lang, true).functions).unwrap_or_default();
            found.iter().filter(|f| f.helper).map(|f| (f.first, f.last)).collect()
        })
        .collect();
    for source in &mut report.sources {
        for function in source.functions.iter_mut().filter(|function| !function.nameless()) {
            let word = needle(function).to_owned();
            for link in &source.links {
                let Some(lines) = uses[link.test].get(&word) else { continue };
                let test = &report.tests[link.test];
                let kept = test.cases.iter().enumerate().filter(|(_, case)| case.change != CaseChange::Removed);
                let mut found = false;
                for (ix, case) in kept {
                    if lines.range(case.found.first..=case.found.last).next().is_some() {
                        function.cases.push((link.test, ix));
                        found = true;
                    }
                }
                let outside = match test.inline {
                    true => helpers[link.test].iter().any(|(a, b)| lines.range(*a..=*b).next().is_some()),
                    false => true,
                };
                if !found && outside {
                    function.helpers.push(link.test);
                }
            }
        }
    }
}

fn judge(report: &mut Report) {
    for source in &mut report.sources {
        source.state = if source.status == FileStatus::Deleted {
            SourceState::Deleted
        } else if source.links.iter().any(|link| report.tests[link.test].changed()) {
            SourceState::TestsChanged
        } else if !source.links.is_empty() {
            SourceState::HasTests
        } else if !source.reached.is_empty() {
            SourceState::Reached
        } else {
            SourceState::NoTest
        };
    }
}

fn coverage(git: &Git, report: &mut Report) {
    let mut known: HashMap<String, Option<(usize, lcov::Lines)>> = HashMap::new();
    let root = git.root.display().to_string().replace('\\', "/");
    for source in report.sources.iter_mut().filter(|source| !source.text.is_empty()) {
        let mut dir = folder(&source.path).to_owned();
        loop {
            for name in ["coverage/lcov.info", "lcov.info"] {
                let path = join(&dir, name);
                let entry = known.entry(path.clone()).or_insert_with(|| {
                    let disk = git.root.join(&path);
                    let written = std::fs::metadata(&disk).and_then(|data| data.modified()).ok()?;
                    let text = std::fs::read(&disk).ok()?;
                    report.coverage.push(Coverage { path: path.clone(), written });
                    Some((report.coverage.len() - 1, lcov::parse(&String::from_utf8_lossy(&text))))
                });
                let Some((file, lines)) = entry else { continue };
                let full = format!("{root}/{}", source.path);
                let inside = source.path.strip_prefix(&dir).unwrap_or(&source.path).trim_start_matches('/');
                let found = [full.as_str(), &source.path, inside, &format!("./{inside}")]
                    .into_iter()
                    .find_map(|name| lines.get(name));
                let Some(lines) = found else { continue };
                let written = report.coverage[*file].written;
                let disk: PathBuf = git.root.join(&source.path);
                let code = std::fs::metadata(disk).and_then(|data| data.modified()).ok();
                let ran = tally(lines, source.added.iter().copied());
                let older = code.is_none_or(|code| code > written);
                source.coverage = Some(Covered { file: *file, lines: lines.clone(), older, ran });
                for function in source.functions.iter_mut().filter(|f| f.change != FuncChange::Removed) {
                    let inside = source.added.range(function.first..=function.last).copied();
                    function.ran = Some(tally(lines, inside)).filter(|ran| ran.1 > 0);
                }
            }
            if dir.is_empty() || source.coverage.is_some() {
                break;
            }
            dir = folder(&dir).to_owned();
        }
    }
}

fn tally(lines: &BTreeMap<u32, u64>, added: impl Iterator<Item = u32>) -> (usize, usize) {
    added.filter_map(|line| lines.get(&line)).fold((0, 0), |(ran, all), count| (ran + usize::from(*count > 0), all + 1))
}

fn commands(git: &Git, layout: &Layout, report: &Report) -> Vec<Command> {
    let tests: Vec<run::Wanted> = report
        .tests
        .iter()
        .filter(|test| test.status != Some(FileStatus::Deleted) && !test.text.is_empty())
        .map(|test| run::Wanted {
            path: &test.path,
            text: &test.text,
            inline: test.inline,
            cases: test
                .cases
                .iter()
                .filter(|case| case.change != CaseChange::Removed)
                .map(|case| case.found.title.as_str())
                .collect(),
        })
        .collect();
    run::commands(git, layout, &tests)
}
