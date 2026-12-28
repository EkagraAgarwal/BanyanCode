//! Shows a change by function instead of by line: what was added, removed, given another
//! signature, moved or renamed, and which callers the change left as they were.

pub mod lex;
pub mod lines;
pub mod parse;
pub mod uses;

use std::collections::{HashMap, HashSet, hash_map::DefaultHasher};
use std::hash::{Hash, Hasher};
use std::ops::Range;

use crate::change::{ChangeHunk, FileChange, FileStatus, LineKind};
use crate::git::Git;
use lex::Language;
use lines::{Line, Row};
use parse::{Arity, Kind, Parsed, Symbol, parse};
use uses::{Use, UseKind, Wanted};

/// What happened to a function, the most telling thing first.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum What {
    Signature,
    Removed,
    Added,
    Body,
    Renamed,
    Moved,
    Comments,
    Spacing,
    Outside,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Move {
    /// From another file.
    File,
    /// From another class or type in the same file.
    Owner,
    /// Past other functions in the same file.
    Order,
}

/// Where a function is on one side of the change.
#[derive(Clone, Debug, PartialEq)]
pub struct Place {
    pub path: String,
    pub line: u32,
    /// On one line, whatever it was in the file.
    pub signature: String,
    pub exported: bool,
}

#[derive(Clone, Debug)]
pub struct Change {
    pub what: What,
    pub kind: Kind,
    pub name: String,
    pub owner: String,
    /// The name before, when it differs.
    pub renamed: Option<String>,
    pub moved: Option<Move>,
    /// Index into `Report::files`, for each side.
    pub files: (Option<usize>, Option<usize>),
    pub old: Option<Place>,
    pub new: Option<Place>,
    pub added: usize,
    pub removed: usize,
    pub rows: Vec<Row>,
    /// Nothing for kinds that have no name to look for.
    pub uses: Option<Uses>,
    /// Its bytes in the new file, where uses of its own name do not count.
    own: Option<Range<usize>>,
    arity: Option<Arity>,
}

#[derive(Clone, Debug, Default)]
pub struct Uses {
    pub places: Vec<Use>,
    /// More than `places` holds when there were very many.
    pub count: usize,
    /// Only the name was compared, so another method of that name counts too.
    pub loose: bool,
}

/// Both versions of a changed file, for colouring.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct FileText {
    pub path: String,
    pub old_path: String,
    pub old: String,
    pub new: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Skipped {
    pub path: String,
    pub why: String,
}

#[derive(Clone, Debug, Default)]
pub struct Report {
    pub files: Vec<FileText>,
    pub changes: Vec<Change>,
    /// Changed files this does not read.
    pub skipped: Vec<Skipped>,
    /// Files whose brackets do not match, so functions may be missing.
    pub unsure: Vec<String>,
    /// Files searched for callers, and files left out of the search.
    pub searched: usize,
    pub left_out: usize,
}

/// Larger files are generated, and reading them by function helps nobody.
const LARGEST: usize = 1_000_000;

impl Change {
    /// The side to show: the new one, or the old one of something removed.
    pub fn place(&self) -> Option<&Place> {
        self.new.as_ref().or(self.old.as_ref())
    }

    /// Whether it was visible to other files on either side.
    pub fn exported(&self) -> Option<bool> {
        if matches!(self.kind, Kind::Block | Kind::Outside) {
            return None;
        }
        self.place().map(|place| place.exported)
    }

    /// One or two sentences on who uses it and what the change left alone.
    pub fn callers(&self) -> Option<String> {
        let uses = self.uses.as_ref()?;
        let name = &self.name;
        let calls = matches!(self.kind, Kind::Function | Kind::Method | Kind::Class);
        let is_call = |place: &&Use| !calls || place.kind == UseKind::Call;
        let near = |place: &&Use| place.kind != UseKind::Import;
        let found = |test: &dyn Fn(&&Use) -> bool| uses.places.iter().filter(test).count();
        let old_name = found(&|place| place.old_name);
        let mut text = match self.what {
            What::Removed if uses.count == 0 => format!("No file uses the name {name} any more."),
            What::Removed => {
                format!("{} the name {name}.", places(uses.count, "still uses", "still use"))
            }
            _ => {
                let direct: Vec<&Use> = uses.places.iter().filter(near).filter(is_call).collect();
                let cut = uses.count - uses.places.len();
                let verb = if calls { ("calls", "call") } else { ("uses", "use") };
                let mut text = match direct.len() {
                    0 if calls && found(&near) > 0 => {
                        format!("{} {name} without calling it.", places(found(&near), "names", "name"))
                    }
                    0 if calls => format!("No call to {name} was found in the repository."),
                    0 => format!("No use of {name} was found in the repository."),
                    count => format!("{} {name}.", places(count + cut, verb.0, verb.1)),
                };
                if self.what == What::Signature && !direct.is_empty() {
                    text.push_str(&unchanged(&direct));
                }
                text
            }
        };
        if old_name > 0 {
            let old = self.renamed.as_deref().unwrap_or_default();
            text.push_str(&format!(" {} the old name {old}.", places(old_name, "still uses", "still use")));
        }
        let misfits = found(&|place| place.misfit);
        if misfits > 0 {
            let (one, many) = ("passes a number of arguments", "pass a number of arguments");
            text.push_str(&format!(" {} it does not take.", places(misfits, one, many)));
        }
        if uses.loose && uses.count > 0 {
            text.push_str(" Matched by name only, so another method with this name counts too.");
        }
        Some(text)
    }

    /// Calls the change did not touch, for a change that asks callers to follow.
    pub fn left_alone(&self) -> usize {
        let Some(uses) = &self.uses else { return 0 };
        let behind = |place: &&Use| match self.what {
            What::Signature => place.kind == UseKind::Call && !place.changed,
            What::Removed => true,
            _ => place.old_name,
        };
        uses.places.iter().filter(behind).count()
    }
}

fn places(count: usize, one: &str, many: &str) -> String {
    if count == 1 { format!("1 place {one}") } else { format!("{count} places {many}") }
}

fn unchanged(direct: &[&Use]) -> String {
    let still: Vec<&&Use> = direct.iter().filter(|place| !place.changed).collect();
    match (still.as_slice(), direct.len()) {
        ([], 1) => " It changed too.".to_owned(),
        ([], _) => " All of them changed too.".to_owned(),
        ([only], 1) => format!(" It did not change: {}:{}.", only.path, only.line),
        ([only], _) => format!(" 1 of them did not change: {}:{}.", only.path, only.line),
        (many, all) if many.len() == all => " None of them changed.".to_owned(),
        (many, _) => format!(" {} of them did not change.", many.len()),
    }
}

/// Reads both versions of the changed files and the callers in the repository. Without a base the
/// old version is worked out from the changes, which only works while they still match the disk.
pub fn read(git: &Git, changes: &[FileChange], base: Option<&str>) -> Result<Report, String> {
    let mut files = Vec::new();
    let mut skipped = Vec::new();
    for change in changes {
        match versions(git, change, base) {
            Ok(file) => files.push(file),
            Err(why) => skipped.push(Skipped { path: change.path.clone(), why }),
        }
    }
    let mut report = compare(files);
    report.skipped = skipped;
    find_uses(git, changes, &mut report)?;
    Ok(report)
}

/// Without a byte order mark and with one kind of line end, so that both sides compare.
fn plain(text: String) -> String {
    let text = text.strip_prefix('\u{feff}').map(str::to_owned).unwrap_or(text);
    if text.contains('\r') { text.replace("\r\n", "\n") } else { text }
}

fn versions(git: &Git, change: &FileChange, base: Option<&str>) -> Result<FileText, String> {
    if change.binary {
        return Err("Not a text file.".into());
    }
    if Language::of(&change.path).is_none() {
        return Err("Not TypeScript, JavaScript, Rust, Python or Go.".into());
    }
    let new = if change.status == FileStatus::Deleted { String::new() } else { plain(git.file(None, &change.path)?) };
    let old_path = change.old_path.as_ref().unwrap_or(&change.path);
    let old = match base {
        _ if change.status == FileStatus::Added => String::new(),
        Some(base) => plain(git.file(Some(base), old_path)?),
        None => before(&new, &change.hunks).ok_or("The file on disk no longer matches these changes.")?,
    };
    if new.len().max(old.len()) > LARGEST {
        return Err("Too large to read by function.".into());
    }
    Ok(FileText { path: change.path.clone(), old_path: old_path.clone(), old, new })
}

/// Undoes hunks on the new text, or gives nothing when a line is not where they say.
fn before(new: &str, hunks: &[ChangeHunk]) -> Option<String> {
    let lines: Vec<&str> = new.lines().collect();
    let mut old: Vec<&str> = Vec::with_capacity(lines.len());
    let mut at = 0;
    for hunk in hunks {
        let start = (hunk.new_start as usize).saturating_sub(1);
        old.extend(lines.get(at..start)?);
        at = start;
        for line in &hunk.lines {
            if line.kind != LineKind::Removed {
                if lines.get(at) != Some(&line.text.as_str()) {
                    return None;
                }
                at += 1;
            }
            if line.kind != LineKind::Added {
                old.push(&line.text);
            }
        }
    }
    old.extend(lines.get(at..)?);
    let mut old = old.join("\n");
    if !old.is_empty() {
        old.push('\n');
    }
    Some(old)
}

/// A symbol with what is needed to compare it.
struct Entry<'a> {
    file: usize,
    symbol: &'a Symbol,
    index: usize,
    /// Hashes of the tokens, without the name and without what makes it visible.
    signature: Vec<u64>,
    body: Vec<u64>,
    bag: Vec<u64>,
}

struct Side<'a> {
    parsed: Vec<Option<Parsed<'a>>>,
    starts: Vec<Vec<usize>>,
}

fn hash(value: impl Hash) -> u64 {
    let mut hasher = DefaultHasher::new();
    value.hash(&mut hasher);
    hasher.finish()
}

impl<'a> Side<'a> {
    fn new(files: &'a [FileText], old: bool) -> Side<'a> {
        let text = |file: &'a FileText| if old { &file.old } else { &file.new };
        let path = |file: &'a FileText| if old { &file.old_path } else { &file.path };
        Side {
            parsed: files.iter().map(|file| Language::of(path(file)).map(|lang| parse(text(file), lang))).collect(),
            starts: files
                .iter()
                .map(|file| std::iter::once(0).chain(text(file).match_indices('\n').map(|(at, _)| at + 1)).collect())
                .collect(),
        }
    }

    fn line(&self, file: usize, byte: usize) -> u32 {
        self.starts[file].partition_point(|&start| start <= byte) as u32
    }

    fn entries(&self) -> Vec<Entry<'_>> {
        let mut entries = Vec::new();
        for (file, parsed) in self.parsed.iter().enumerate() {
            let Some(parsed) = parsed else { continue };
            for (index, symbol) in parsed.symbols.iter().enumerate() {
                let members: Vec<Range<usize>> =
                    symbol.members.iter().map(|&ix| parsed.symbols[ix].whole.clone()).collect();
                let head = |at: usize| symbol.signature.contains(&at);
                let named = (symbol.kind != Kind::Block).then_some(symbol.name_at);
                let signature = code(parsed, &symbol.whole, &members, named, head);
                let body = code(parsed, &symbol.whole, &members, named, |at| !head(at));
                let mut bag: Vec<u64> = signature.iter().chain(&body).copied().collect();
                let pairs: Vec<u64> = bag.windows(2).map(hash).collect();
                bag.extend(pairs);
                bag.sort_unstable();
                entries.push(Entry { file, symbol, index, signature, body, bag });
            }
        }
        entries
    }

    fn place(&self, files: &[FileText], old: bool, entry: &Entry) -> Place {
        let file = &files[entry.file];
        let (path, text) = if old { (&file.old_path, &file.old) } else { (&file.path, &file.new) };
        let signature = text[entry.symbol.signature.clone()].split_whitespace().collect::<Vec<_>>().join(" ");
        // A wrapped list of parameters reads better without the marks of its wrapping.
        let mut signature = signature.replace("( ", "(").replace(", )", ")").replace(" )", ")");
        if entry.symbol.kind == Kind::Block {
            signature.push(')');
        }
        Place {
            path: path.clone(),
            line: self.line(entry.file, entry.symbol.signature.start),
            signature,
            exported: entry.symbol.exported,
        }
    }

    /// The lines of a range that are not wholly inside one of the `without` ranges.
    fn lines(&self, file: usize, text: &'a str, range: &Range<usize>, without: &[Range<usize>]) -> Vec<Line<'a>> {
        if range.is_empty() {
            return Vec::new();
        }
        let starts = &self.starts[file];
        let (first, last) = (self.line(file, range.start) as usize, self.line(file, range.end - 1) as usize);
        (first..=last)
            .filter_map(|number| {
                let start = starts[number - 1];
                let end = starts.get(number).map_or(text.len(), |next| next - 1);
                let line = &text[start..end];
                let from = start + line.len() - line.trim_start().len();
                let to = start + line.trim_end().len();
                let inside = from < to && without.iter().any(|range| range.start <= from && to <= range.end);
                (!inside).then_some(Line { number: number as u32, text: line })
            })
            .collect()
    }
}

/// Hashes of the tokens of a range that pass a test, leaving out its members.
fn code(
    parsed: &Parsed,
    whole: &Range<usize>,
    members: &[Range<usize>],
    name_at: Option<usize>,
    wanted: impl Fn(usize) -> bool,
) -> Vec<u64> {
    let t = &parsed.tokens;
    let indent = |at: usize| {
        let start = t.start(at);
        start - t.source[..start].rfind('\n').map_or(0, |newline| newline + 1)
    };
    let mut found = Vec::new();
    let mut base = None;
    let mut ix = t.index(whole.start);
    while ix < t.len() && t.start(ix) < whole.end {
        let start = t.start(ix);
        if let Some(member) = members.iter().find(|member| member.contains(&start)) {
            ix = t.index(member.end).max(ix + 1);
            continue;
        }
        // Indentation is meaning in Python, so a line that moves in or out is a change.
        if t.language == Language::Python && t.fresh(ix) {
            let base = *base.get_or_insert(indent(ix));
            if wanted(start) {
                found.push(hash(("indent", indent(ix) as i64 - base as i64)));
            }
        }
        if !wanted(start) || Some(start) == name_at {
            ix += 1;
            continue;
        }
        let visible = match t.language {
            Language::Script => matches!(t.word(ix), Some("export")),
            Language::Rust => t.is_word(ix, "pub"),
            _ => false,
        };
        if visible {
            ix = if t.is(ix + 1, b'(') && t.language == Language::Rust { t.next(ix + 1) } else { ix + 1 };
            continue;
        }
        let closes = [b')', b']', b'}'].iter().any(|&mark| t.is(ix + 1, mark));
        let trailing = matches!(t.language, Language::Script | Language::Go) && t.is(ix, b',') && closes;
        if !trailing {
            found.push(hash(t.text(ix)));
        }
        ix += 1;
    }
    found
}

/// How alike two symbols are, from 0 to 1, by the tokens and pairs of tokens they share.
fn alike(a: &[u64], b: &[u64]) -> f32 {
    let total = a.len() + b.len();
    if total == 0 {
        return 1.0;
    }
    let (mut i, mut j, mut same) = (0, 0, 0);
    while i < a.len() && j < b.len() {
        match a[i].cmp(&b[j]) {
            std::cmp::Ordering::Equal => (i, j, same) = (i + 1, j + 1, same + 1),
            std::cmp::Ordering::Less => i += 1,
            std::cmp::Ordering::Greater => j += 1,
        }
    }
    2.0 * same as f32 / total as f32
}

/// A type and a value may share a name, so they never match each other.
fn space(kind: Kind) -> u8 {
    match kind {
        Kind::Type => 1,
        Kind::Block => 2,
        _ => 0,
    }
}

/// A function that moves keeps at least this much, else it is another one with the same name.
const MOVED: f32 = 0.5;
const RENAMED: f32 = 0.75;
/// Tokens and pairs. Shorter functions look alike by chance.
const LONG_ENOUGH: usize = 24;

type Pairs = Vec<Option<usize>>;

fn by_key<'e, K: Hash + Eq>(
    old: &'e [Entry],
    new: &'e [Entry],
    pairs: &mut (Pairs, Pairs),
    key: impl Fn(&'e Entry) -> Option<K>,
) {
    let mut waiting: HashMap<K, std::collections::VecDeque<usize>> = HashMap::new();
    for (ix, entry) in old.iter().enumerate().filter(|(ix, _)| pairs.0[*ix].is_none()) {
        if let Some(key) = key(entry) {
            waiting.entry(key).or_default().push_back(ix);
        }
    }
    for (ix, entry) in new.iter().enumerate() {
        if pairs.1[ix].is_some() {
            continue;
        }
        if let Some(found) = key(entry).and_then(|key| waiting.get_mut(&key)?.pop_front()) {
            (pairs.1[ix], pairs.0[found]) = (Some(found), Some(ix));
        }
    }
}

fn by_likeness(old: &[Entry], new: &[Entry], pairs: &mut (Pairs, Pairs), same_name: bool, least: f32) {
    let key = |entry: &Entry| (space(entry.symbol.kind), if same_name { hash(&entry.symbol.name) } else { 0 });
    let mut by: HashMap<(u8, u64), Vec<usize>> = HashMap::new();
    for (ix, entry) in old.iter().enumerate().filter(|(ix, _)| pairs.0[*ix].is_none()) {
        by.entry(key(entry)).or_default().push(ix);
    }
    let mut found: Vec<(f32, usize, usize)> = Vec::new();
    for (ix, entry) in new.iter().enumerate().filter(|(ix, _)| pairs.1[*ix].is_none()) {
        for &other in by.get(&key(entry)).into_iter().flatten() {
            let (a, b) = (&old[other], entry);
            let (short, long) = (a.bag.len().min(b.bag.len()), a.bag.len().max(b.bag.len()));
            // Sharing every token of the shorter one would still not be enough.
            if 2.0 * short as f32 / ((short + long).max(1) as f32) < least || !same_name && short < LONG_ENOUGH {
                continue;
            }
            let score = alike(&a.bag, &b.bag);
            if score >= least {
                let near = if a.file == b.file { 0.05 } else { 0.0 };
                found.push((score + near, other, ix));
            }
        }
    }
    found.sort_by(|a, b| b.0.total_cmp(&a.0).then((a.1, a.2).cmp(&(b.1, b.2))));
    for (_, a, b) in found {
        if pairs.0[a].is_none() && pairs.1[b].is_none() {
            (pairs.0[a], pairs.1[b]) = (Some(b), Some(a));
        }
    }
}

/// The pairs that kept their order, as the longest rising run. The others moved past them.
fn kept_order(values: &[usize]) -> HashSet<usize> {
    let mut ends: Vec<usize> = Vec::new();
    let mut previous = vec![None; values.len()];
    for (ix, value) in values.iter().enumerate() {
        let at = ends.partition_point(|&end| values[end] < *value);
        previous[ix] = at.checked_sub(1).map(|at| ends[at]);
        if at == ends.len() { ends.push(ix) } else { ends[at] = ix }
    }
    let mut kept = HashSet::new();
    let mut at = ends.last().copied();
    while let Some(ix) = at {
        kept.insert(ix);
        at = previous[ix];
    }
    kept
}

/// Compares both versions of every file by function. Finds no callers.
pub fn compare(files: Vec<FileText>) -> Report {
    let (old_side, new_side) = (Side::new(&files, true), Side::new(&files, false));
    let (old, new) = (old_side.entries(), new_side.entries());
    let mut pairs = (vec![None; old.len()], vec![None; new.len()]);
    by_key(&old, &new, &mut pairs, |entry| {
        Some((entry.file, space(entry.symbol.kind), &entry.symbol.owner, &entry.symbol.name))
    });
    by_key(&old, &new, &mut pairs, |entry| {
        entry.symbol.title.as_ref().map(|title| (entry.file, &entry.symbol.owner, title))
    });
    by_likeness(&old, &new, &mut pairs, true, MOVED);
    by_likeness(&old, &new, &mut pairs, false, RENAMED);

    let mut moved_past: HashSet<usize> = HashSet::new();
    for file in 0..files.len() {
        let here: Vec<(usize, usize)> = new
            .iter()
            .enumerate()
            .filter(|(_, entry)| entry.file == file)
            .filter_map(|(ix, _)| pairs.1[ix].filter(|&other| old[other].file == file).map(|other| (ix, other)))
            .collect();
        let kept = kept_order(&here.iter().map(|pair| old[pair.1].symbol.whole.start).collect::<Vec<_>>());
        moved_past.extend(here.iter().enumerate().filter(|(at, _)| !kept.contains(at)).map(|(_, pair)| pair.0));
    }

    // Position of every entry, to walk from a symbol to its members and back.
    let position = |entries: &[Entry]| -> HashMap<(usize, usize), usize> {
        entries.iter().enumerate().map(|(ix, entry)| ((entry.file, entry.index), ix)).collect()
    };
    let (old_at, new_at) = (position(&old), position(&new));
    // What is wholly new or gone shows whole: its members do not get rows of their own.
    let absorbed = |entry: &Entry, at: &HashMap<(usize, usize), usize>, pairs: &Pairs| {
        entry.symbol.parent.and_then(|parent| at.get(&(entry.file, parent))).is_some_and(|&ix| pairs[ix].is_none())
    };
    let apart = |side: &Side, entry: &Entry, at: &HashMap<(usize, usize), usize>, mine: &Pairs| -> Vec<Range<usize>> {
        let Some(parsed) = &side.parsed[entry.file] else { return Vec::new() };
        let whole = at.get(&(entry.file, entry.index)).is_some_and(|&ix| mine[ix].is_none());
        entry
            .symbol
            .members
            .iter()
            .filter(|&&member| !whole || at.get(&(entry.file, member)).is_some_and(|&ix| mine[ix].is_some()))
            .map(|&member| parsed.symbols[member].whole.clone())
            .collect()
    };
    let old_lines = |entry: &Entry| {
        let apart = apart(&old_side, entry, &old_at, &pairs.0);
        old_side.lines(entry.file, &files[entry.file].old, &entry.symbol.whole, &apart)
    };
    let new_lines = |entry: &Entry| {
        let apart = apart(&new_side, entry, &new_at, &pairs.1);
        new_side.lines(entry.file, &files[entry.file].new, &entry.symbol.whole, &apart)
    };

    let mut declared: HashMap<(usize, &str), usize> = HashMap::new();
    for entry in &new {
        *declared.entry((entry.file, &entry.symbol.name)).or_default() += 1;
    }
    let single = |entry: &Entry| declared.get(&(entry.file, entry.symbol.name.as_str())) == Some(&1);

    let mut changes = Vec::new();
    for (ix, entry) in new.iter().enumerate() {
        let before = pairs.1[ix].map(|other| &old[other]);
        if before.is_none() && absorbed(entry, &new_at, &pairs.1) {
            continue;
        }
        let lines = (before.map(old_lines).unwrap_or_default(), new_lines(entry));
        let moved = before.and_then(|before| {
            if before.file != entry.file {
                Some(Move::File)
            } else if before.symbol.owner != entry.symbol.owner && entry.symbol.kind == Kind::Method {
                Some(Move::Owner)
            } else {
                moved_past.contains(&ix).then_some(Move::Order)
            }
        });
        let renamed = before
            .filter(|before| before.symbol.name != entry.symbol.name && entry.symbol.kind != Kind::Block)
            .map(|before| before.symbol.name.clone());
        let what = match before {
            None => Some(What::Added),
            Some(before) => {
                let visible = before.symbol.exported != entry.symbol.exported && moved != Some(Move::File);
                if before.signature != entry.signature || visible {
                    Some(What::Signature)
                } else if before.body != entry.body {
                    Some(What::Body)
                } else if renamed.is_some() {
                    Some(What::Renamed)
                } else if moved.is_some() {
                    Some(What::Moved)
                } else {
                    quiet(&lines.0, &lines.1)
                }
            }
        };
        let Some(what) = what else { continue };
        changes.push(Change {
            what,
            kind: entry.symbol.kind,
            name: entry.symbol.name.clone(),
            owner: entry.symbol.owner.clone(),
            renamed,
            moved,
            files: (before.map(|before| before.file), Some(entry.file)),
            old: before.map(|before| old_side.place(&files, true, before)),
            new: Some(new_side.place(&files, false, entry)),
            own: Some(entry.symbol.whole.clone()),
            // With overloads, which of them a call means is not known.
            arity: entry.symbol.arity.filter(|_| entry.symbol.kind == Kind::Function && single(entry)),
            ..with_rows(lines::compare(&lines.0, &lines.1))
        });
    }
    for (ix, entry) in old.iter().enumerate() {
        if pairs.0[ix].is_some() || absorbed(entry, &old_at, &pairs.0) {
            continue;
        }
        changes.push(Change {
            what: What::Removed,
            kind: entry.symbol.kind,
            name: entry.symbol.name.clone(),
            owner: entry.symbol.owner.clone(),
            files: (Some(entry.file), None),
            old: Some(old_side.place(&files, true, entry)),
            ..with_rows(lines::compare(&old_lines(entry), &[]))
        });
    }
    changes.extend((0..files.len()).filter_map(|file| outside(&files, file, &old_side, &new_side)));
    let at = |change: &Change| change.place().map(|place| (place.path.clone(), place.line));
    changes.sort_by_cached_key(|change| (change.what, at(change)));

    let unsure = (0..files.len())
        .filter(|&file| {
            [&old_side, &new_side]
                .iter()
                .any(|side| side.parsed[file].as_ref().is_some_and(|parsed| !parsed.tokens.balanced))
        })
        .map(|file| files[file].path.clone())
        .collect();
    drop((old, new));
    drop((old_side, new_side));
    Report { files, changes, unsure, ..Default::default() }
}

/// What differs when the code does not: comments, spacing, or nothing.
fn quiet(old: &[Line], new: &[Line]) -> Option<What> {
    let texts = |lines: &[Line]| -> Vec<String> { lines.iter().map(|line| line.text.to_owned()).collect() };
    if texts(old) == texts(new) {
        return None;
    }
    // Equal tokens leave comments, trailing commas and spacing, and commas only move with wrapping.
    let letters = |lines: &[Line]| -> String {
        lines.iter().flat_map(|line| line.text.chars()).filter(|c| !c.is_whitespace() && *c != ',').collect()
    };
    Some(if letters(old) == letters(new) { What::Spacing } else { What::Comments })
}

/// A change that holds only its lines, for the callers to fill in.
fn with_rows(rows: Vec<Row>) -> Change {
    let count =
        |wanted: LineKind| rows.iter().filter(|row| matches!(row, Row::Line { kind, .. } if *kind == wanted)).count();
    Change {
        what: What::Outside,
        kind: Kind::Outside,
        name: String::new(),
        owner: String::new(),
        renamed: None,
        moved: None,
        files: (None, None),
        old: None,
        new: None,
        added: count(LineKind::Added),
        removed: count(LineKind::Removed),
        rows,
        uses: None,
        own: None,
        arity: None,
    }
}

/// The changed lines of a file that are in no function: imports, statements, exports.
fn outside(files: &[FileText], file: usize, old_side: &Side, new_side: &Side) -> Option<Change> {
    let tops = |side: &Side| -> Vec<Range<usize>> {
        let symbols = side.parsed[file].iter().flat_map(|parsed| &parsed.symbols);
        symbols.filter(|symbol| symbol.parent.is_none()).map(|symbol| symbol.whole.clone()).collect()
    };
    let text = &files[file];
    let (old_tops, new_tops) = (tops(old_side), tops(new_side));
    let filled = |lines: Vec<Line<'_>>| -> Vec<(u32, String)> {
        let filled = lines.into_iter().filter(|line| !line.text.trim().is_empty());
        filled.map(|line| (line.number, line.text.to_owned())).collect()
    };
    let old = filled(old_side.lines(file, &text.old, &(0..text.old.len()), &old_tops));
    let new = filled(new_side.lines(file, &text.new, &(0..text.new.len()), &new_tops));
    fn lines(kept: &[(u32, String)]) -> Vec<Line<'_>> {
        kept.iter().map(|(number, text)| Line { number: *number, text }).collect()
    }
    let (old, new) = (lines(&old), lines(&new));
    let quiet = quiet(&old, &new)?;
    let code = |side: &Side, tops: &[Range<usize>], len: usize| {
        side.parsed[file].as_ref().map(|parsed| code(parsed, &(0..len), tops, None, |_| true))
    };
    let same = code(old_side, &old_tops, text.old.len()) == code(new_side, &new_tops, text.new.len());
    let rows = lines::fold(lines::compare(&old, &new), 2);
    let first = |side: bool| {
        rows.iter().find_map(|row| match row {
            Row::Line { kind, old, new, .. } if *kind != LineKind::Context => {
                if side {
                    *old
                } else {
                    *new
                }
            }
            _ => None,
        })
    };
    let gone = text.new.is_empty();
    let place = |path: &str, line: Option<u32>| Place {
        path: path.to_owned(),
        line: line.unwrap_or(1),
        signature: String::new(),
        exported: false,
    };
    let (before, after) = (first(true), first(false));
    Some(Change {
        what: if same { quiet } else { What::Outside },
        name: text.path.rsplit('/').next().unwrap_or(&text.path).to_owned(),
        files: (Some(file), Some(file)),
        old: Some(place(&text.old_path, before)),
        new: (!gone).then(|| place(&text.path, after)),
        ..with_rows(rows)
    })
}

/// Fills in who uses each changed function.
fn find_uses(git: &Git, changes: &[FileChange], report: &mut Report) -> Result<(), String> {
    let touched: HashMap<String, HashSet<u32>> = changes
        .iter()
        .map(|change| {
            let added = change.lines().filter(|line| line.kind == LineKind::Added);
            (change.path.clone(), added.filter_map(|line| line.new).collect())
        })
        .collect();
    let mut wanted: Vec<Wanted> = Vec::new();
    let mut owners: Vec<usize> = Vec::new();
    for (ix, change) in report.changes.iter().enumerate() {
        if matches!(change.kind, Kind::Block | Kind::Outside) || change.name == "default" {
            continue;
        }
        let Some(place) = change.place() else { continue };
        let Some(language) = Language::of(&place.path) else { continue };
        // Creating the object calls these, under the name of the class.
        let creates = matches!(change.name.as_str(), "constructor" | "__init__");
        wanted.push(Wanted {
            name: if creates { change.owner.clone() } else { change.name.clone() },
            path: place.path.clone(),
            language,
            kind: if creates { Kind::Class } else { change.kind },
            owner: change.owner.clone(),
            exported: place.exported,
            arity: change.arity,
            own: change.own.clone(),
            old_name: false,
        });
        owners.push(ix);
        if let (Some(name), Some(old)) = (&change.renamed, &change.old) {
            wanted.push(Wanted {
                name: name.clone(),
                path: old.path.clone(),
                language,
                kind: change.kind,
                owner: change.owner.clone(),
                exported: old.exported,
                arity: None,
                own: None,
                old_name: true,
            });
            owners.push(ix);
        }
    }
    let found = uses::find(git, &wanted, &touched)?;
    (report.searched, report.left_out) = (found.files, found.left_out);
    for ((mut places, count), (want, &ix)) in found.places.into_iter().zip(wanted.iter().zip(&owners)) {
        // Places the change left alone first, then calls before mentions and imports.
        let rank = |place: &Use| match place.kind {
            UseKind::Call => 0,
            UseKind::Mention => 1,
            UseKind::Import => 2,
        };
        places.sort_by_key(|place| (!place.misfit, place.changed, rank(place), place.path.clone(), place.line));
        let uses = report.changes[ix].uses.get_or_insert_default();
        uses.count += count;
        uses.loose |= want.kind == Kind::Method;
        // Old names come first, because they no longer lead anywhere.
        let at = if want.old_name { 0 } else { uses.places.len() };
        uses.places.splice(at..at, places);
    }
    Ok(())
}
