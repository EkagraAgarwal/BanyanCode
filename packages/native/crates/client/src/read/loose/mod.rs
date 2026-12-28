//! What a change started and did not finish, from facts in the repository alone. It would rather
//! miss a loose end than name one that is not there.

mod docs;
pub mod lex;
mod other;
mod script;
pub mod tree;

use std::collections::{BTreeSet, HashMap, HashSet};
use std::ops::Range;

use crate::change::{FileChange, FileStatus, LineKind};
use crate::git::Git;
use lex::{Code, Kind as Piece, Lang, words};
use other::{Item as Declared, Module, Python};
use script::{Func, Script};
use tree::{Class, Tree, dir, entry, join, mentions, name, resolve, stem, test};

/// More new files or names than this are not looked at one by one.
const CANDIDATES: usize = 400;
const PLACES: usize = 4;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Kind {
    Missing,
    Gone,
    Stub,
    Route,
    File,
    Name,
    Option,
    Package,
    Setting,
    Docs,
}

impl Kind {
    pub fn title(self) -> &'static str {
        match self {
            Self::Missing => "Imports that lead nowhere",
            Self::Gone => "Removed but still used",
            Self::Stub => "Not written yet",
            Self::Route => "Routes nothing mounts",
            Self::File => "New files nothing imports",
            Self::Name => "New names nothing uses",
            Self::Option => "Options that do nothing yet",
            Self::Package => "Packages nothing imports",
            Self::Setting => "Environment variables",
            Self::Docs => "Documentation that is behind",
        }
    }
}

/// A line to look at.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Place {
    pub path: String,
    /// One-based.
    pub line: u32,
    pub text: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Item {
    pub kind: Kind,
    pub text: String,
    /// The first one is where the loose end is, the others help to judge it.
    pub places: Vec<Place>,
    /// Lines around the first place, and the number of the first of them.
    pub excerpt: (u32, Vec<String>),
    /// A word whose absence is the finding, to look for in files that were not read.
    absent: Option<String>,
    /// Where a missing import points, without an ending.
    target: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Report {
    pub items: Vec<Item>,
    /// Files read for this answer.
    pub read: usize,
    /// What was left out, in sentences.
    pub skipped: Vec<String>,
}

/// Reads the repository and looks for loose ends of these changes.
pub fn look(git: &Git, changes: &[FileChange]) -> Result<Report, String> {
    let tree = Tree::read(git)?;
    let mut report = check(&tree, changes);
    report.items.retain(|item| {
        if let Some(base) = &item.target {
            let paths =
                ["", ".ts", ".js", ".rs", ".py", "/index.ts", "/index.js", "/mod.rs"].map(|end| format!("{base}{end}"));
            let mut args = vec!["check-ignore", "--"];
            args.extend(paths.iter().map(String::as_str));
            // Ignored paths are made by a build.
            return git.read(&args).is_err();
        }
        let Some(word) = item.absent.as_deref().filter(|_| !tree.unread.is_empty()) else { return true };
        let found = git.read(&["grep", "--untracked", "-l", "-w", "-F", "-e", word]).unwrap_or_default();
        !found.lines().any(|path| tree.unread.contains(path))
    });
    Ok(report)
}

/// The text a file had before a change, from the text it has now. Nothing when the two do not fit.
pub fn before(now: Option<&str>, change: &FileChange) -> Option<String> {
    if change.status == FileStatus::Deleted {
        return now.is_none().then(|| {
            let lines: Vec<&str> =
                change.lines().filter(|line| line.kind == LineKind::Removed).map(|line| line.text.as_str()).collect();
            lines.join("\n") + "\n"
        });
    }
    let now: Vec<&str> = now?.lines().collect();
    let mut old: Vec<&str> = Vec::with_capacity(now.len());
    let mut at = 0;
    for hunk in &change.hunks {
        for line in &hunk.lines {
            if let Some(number) = line.new {
                let ix = (number as usize).checked_sub(1)?;
                if ix < at || now.get(ix) != Some(&line.text.as_str()) {
                    return None;
                }
                old.extend(&now[at..ix]);
                at = ix + 1;
            } else if at < (hunk.new_start as usize).saturating_sub(1) {
                let start = hunk.new_start as usize - 1;
                old.extend(now.get(at..start)?);
                at = start;
            }
            if line.kind != LineKind::Added {
                old.push(&line.text);
            }
        }
    }
    old.extend(now.get(at..)?);
    Some(old.join("\n") + "\n")
}

/// One code file, scanned.
struct Source<'a> {
    path: &'a str,
    lang: Lang,
    code: Code<'a>,
    script: Script,
    items: Vec<Declared>,
    modules: Vec<Module>,
    python: Python,
}

impl<'a> Source<'a> {
    fn new(path: &'a str, lang: Lang, text: &'a str) -> Self {
        let code = Code::new(text, lang);
        let mut found = Self {
            path,
            lang,
            script: Script::default(),
            items: Vec::new(),
            modules: Vec::new(),
            python: Python::default(),
            code,
        };
        match lang {
            Lang::Script => found.script = Script::read(&found.code),
            Lang::Rust => (found.items, found.modules) = other::rust(&found.code),
            Lang::Python => {
                found.python = other::python(&found.code);
                found.items = std::mem::take(&mut found.python.items);
            }
        }
        found
    }

    fn line(&self, tok: usize) -> u32 {
        line_at(self.code.text, self.code.at(tok))
    }

    /// Names other files can take from this one.
    fn offers(&self) -> HashSet<&str> {
        let exports = self.script.exports.iter().map(|export| export.name.as_str());
        exports.chain(self.items.iter().map(|item| item.name.as_str())).collect()
    }

    fn functions(&self) -> Vec<Func> {
        match self.lang {
            Lang::Script => script::functions(&self.code),
            Lang::Python => self.python.funcs.clone(),
            // The compiler already asks for every argument.
            Lang::Rust => Vec::new(),
        }
    }
}

/// A changed file whose text on disk fits the change.
struct Changed<'a> {
    change: &'a FileChange,
    /// Its place among the scanned files, when it is code and still there.
    source: Option<usize>,
    old: Option<Source<'a>>,
    old_text: &'a str,
    added: HashSet<u32>,
}

fn line_at(text: &str, at: usize) -> u32 {
    text.as_bytes().iter().take(at).filter(|&&byte| byte == b'\n').count() as u32 + 1
}

struct Check<'a> {
    tree: &'a Tree,
    sources: Vec<Source<'a>>,
    by_path: HashMap<&'a str, usize>,
    changed: Vec<Changed<'a>>,
    /// Old paths of files that are gone or have moved.
    removed: BTreeSet<&'a str>,
    /// Which scanned file each script import leads to.
    leads: Vec<Vec<Option<String>>>,
    /// Files that some other file imports or names as a module.
    imported: HashSet<String>,
    items: Vec<Item>,
}

/// Looks for loose ends in a repository that was read before.
pub fn check(tree: &Tree, changes: &[FileChange]) -> Report {
    let mut skipped = Vec::new();
    let mut old_texts: Vec<(usize, String)> = Vec::new();
    let mut odd = 0;
    for (ix, change) in changes.iter().enumerate() {
        if change.binary || tree::class(&change.path).is_none() {
            continue;
        }
        let now = tree.find(&change.path).map(|ix| tree.files[ix].text.as_str());
        if now.is_none() && tree.paths.contains(&change.path) {
            continue;
        }
        match before(now, change) {
            Some(text) => old_texts.push((ix, text)),
            None => odd += 1,
        }
    }
    if odd > 0 {
        let (files, they) =
            if odd == 1 { ("1 changed file".into(), "it was") } else { (format!("{odd} changed files"), "they were") };
        skipped.push(format!("The text of {files} on disk does not fit this change, so {they} left out."));
    }
    let sources: Vec<Source> = tree
        .files
        .iter()
        .filter_map(|file| match file.class {
            Class::Code(lang) => Some(Source::new(&file.path, lang, &file.text)),
            _ => None,
        })
        .collect();
    let by_path: HashMap<&str, usize> = sources.iter().enumerate().map(|(ix, source)| (source.path, ix)).collect();
    let changed: Vec<Changed> = old_texts
        .iter()
        .map(|(ix, text)| {
            let change = &changes[*ix];
            let path = change.old_path.as_deref().unwrap_or(&change.path);
            Changed {
                change,
                source: by_path.get(change.path.as_str()).copied(),
                old: Lang::of(path)
                    .filter(|_| change.status != FileStatus::Added)
                    .map(|lang| Source::new(path, lang, text)),
                old_text: text,
                added: change.lines().filter(|line| line.kind == LineKind::Added).filter_map(|line| line.new).collect(),
            }
        })
        .collect();
    let removed = changed
        .iter()
        .filter_map(|changed| match changed.change.status {
            FileStatus::Deleted => Some(changed.change.path.as_str()),
            FileStatus::Renamed => changed.change.old_path.as_deref(),
            _ => None,
        })
        .filter(|path| !tree.paths.contains(*path))
        .collect();
    let mut check = Check {
        tree,
        sources,
        by_path,
        changed,
        removed,
        leads: Vec::new(),
        imported: HashSet::new(),
        items: Vec::new(),
    };
    check.follow();
    check.missing();
    check.gone_imports();
    check.gone_calls();
    check.stubs();
    let routes = check.routes();
    let files = check.files(&routes);
    check.names(&routes, &files);
    check.options();
    check.packages();
    check.settings();
    check.docs();
    let mut items = check.items;
    items.sort_by(|a, b| {
        let place = |item: &Item| item.places.first().map(|place| (place.path.clone(), place.line));
        a.kind.cmp(&b.kind).then_with(|| place(a).cmp(&place(b)))
    });
    items.dedup_by(|a, b| a.text == b.text);
    for item in &mut items {
        item.excerpt = excerpt(tree, item.places.first());
    }
    if !tree.unread.is_empty() {
        let count = tree.unread.len();
        let files = if count == 1 { "1 large file was".to_owned() } else { format!("{count} large files were") };
        skipped.push(format!("{files} only searched for names, not read."));
    }
    Report { items, read: tree.files.len(), skipped }
}

fn excerpt(tree: &Tree, place: Option<&Place>) -> (u32, Vec<String>) {
    let Some(place) = place else { return (0, Vec::new()) };
    let Some(ix) = tree.find(&place.path) else { return (place.line, vec![place.text.clone()]) };
    let lines: Vec<&str> = tree.files[ix].text.lines().collect();
    let at = (place.line as usize).saturating_sub(1).min(lines.len().saturating_sub(1));
    let mut start = at.saturating_sub(1);
    let mut end = (at + 3).min(lines.len());
    while start < at && lines[start].trim().is_empty() {
        start += 1;
    }
    while end > at + 1 && lines[end - 1].trim().is_empty() {
        end -= 1;
    }
    (start as u32 + 1, lines[start..end].iter().map(|line| (*line).to_owned()).collect())
}

/// "a, b and c".
fn listed(names: &[String]) -> String {
    match names {
        [] => String::new(),
        [one] => one.clone(),
        [head @ .., last] => format!("{} and {last}", head.join(", ")),
    }
}

/// "a.ts", "a.ts and b.ts", "a.ts and 3 other files".
fn some(paths: &[String]) -> String {
    match paths {
        [first, _, _, ..] => format!("{first} and {} other files", paths.len() - 1),
        few => listed(few),
    }
}

impl<'a> Check<'a> {
    fn place(&self, source: usize, tok: usize) -> Place {
        let source = &self.sources[source];
        place(source.path, source.code.text, source.line(tok))
    }

    fn add(&mut self, kind: Kind, text: String, mut places: Vec<Place>, absent: Option<&str>) {
        places.dedup();
        places.truncate(PLACES);
        self.items.push(Item {
            kind,
            text,
            places,
            excerpt: (0, Vec::new()),
            absent: absent.map(str::to_owned),
            target: None,
        });
    }

    fn added(&self, source: usize, tok: usize) -> bool {
        let line = self.sources[source].line(tok);
        self.changed.iter().any(|changed| changed.source == Some(source) && changed.added.contains(&line))
    }

    /// Follows every import to the file it means.
    fn follow(&mut self) {
        let mut imported = HashSet::new();
        for source in &self.sources {
            let here = dir(source.path);
            let mut leads = Vec::new();
            for import in &source.script.imports {
                let target = if import.spec.starts_with('.') {
                    resolve(here, &import.spec).and_then(|base| self.tree.target(&base))
                } else {
                    None
                };
                if let Some(target) = target.as_ref().filter(|target| target.as_str() != source.path) {
                    imported.insert(target.clone());
                }
                leads.push(target);
            }
            self.leads.push(leads);
            for module in &source.modules {
                imported.extend(
                    module_paths(source.path, &module.name).into_iter().filter(|path| self.tree.paths.contains(path)),
                );
            }
        }
        self.imported = imported;
    }

    /// Whether a script offers a name. Nothing when that cannot be told.
    fn exports(&self, path: &str, name: &str, seen: &mut Vec<String>) -> Option<bool> {
        if seen.iter().any(|known| known == path) {
            return Some(false);
        }
        seen.push(path.to_owned());
        if path.ends_with(".d.ts") {
            return None;
        }
        let ix = *self.by_path.get(path)?;
        let source = &self.sources[ix];
        if source.lang != Lang::Script || source.script.unclear {
            return None;
        }
        if source.script.exports.iter().any(|export| export.name == name) {
            return Some(true);
        }
        if source.script.exports.is_empty() && source.script.imports.is_empty() {
            return None;
        }
        // `export const a = 1, b = 2`
        if (1..source.code.toks.len()).any(|tok| {
            source.code.word(tok) == Some(name) && source.code.before(tok, ",") && source.code.is(tok + 1, "=")
        }) {
            return None;
        }
        if name == "default" {
            return Some(false);
        }
        for star in &source.script.stars {
            let base = resolve(dir(path), star).filter(|_| star.starts_with('.'))?;
            if self.exports(&self.tree.target(&base)?, name, seen)? {
                return Some(true);
            }
        }
        Some(false)
    }

    fn missing(&mut self) {
        let mut found = Vec::new();
        for (at, source) in self.sources.iter().enumerate() {
            let here = dir(source.path);
            for (import, lead) in source.script.imports.iter().zip(&self.leads[at]) {
                if lead.is_some() || !import.spec.starts_with('.') || import.spec.contains(['$', '+', '*', '!']) {
                    continue;
                }
                let Some(base) = resolve(here, &import.spec) else { continue };
                let left = self.removed.iter().find(|path| {
                    let bare = tree::script_stem(path);
                    **path == base || bare == tree::script_stem(&base) || bare == join(&base, "index")
                });
                self.lead_nowhere(at, import.tok, &import.spec, base, left.copied(), &mut found);
            }
            let made = ["$types", "generated"];
            for module in source.modules.iter().filter(|module| !module.marked && !made.contains(&module.name.as_str()))
            {
                let paths = module_paths(source.path, &module.name);
                if paths.iter().any(|path| self.tree.paths.contains(path)) || !self.crated(source.path) {
                    continue;
                }
                let left = self.removed.iter().find(|path| paths.iter().any(|known| known == *path));
                let base = tree::script_stem(&paths[0]).trim_end_matches(".rs").to_owned();
                self.lead_nowhere(at, module.tok, &format!("mod {}", module.name), base, left.copied(), &mut found);
            }
            for import in source.python.imports.iter().filter(|import| import.up > 0 && !import.module.is_empty()) {
                let up = "../".repeat(import.up - 1);
                let Some(base) = resolve(here, &format!("{up}{}", import.module.replace('.', "/"))) else { continue };
                let start = [format!("{base}."), format!("{base}/")];
                if start.iter().any(|start| {
                    self.tree.paths.range(start.clone()..).next().is_some_and(|path| path.starts_with(start))
                }) {
                    continue;
                }
                let left = self
                    .removed
                    .iter()
                    .find(|path| **path == format!("{base}.py") || **path == format!("{base}/__init__.py"));
                let spec = format!("{}{}", ".".repeat(import.up), import.module);
                self.lead_nowhere(at, import.tok, &spec, base, left.copied(), &mut found);
            }
        }
        self.items.extend(found);
    }

    /// Whether a Rust file is part of a crate, and not a snippet some tool reads.
    fn crated(&self, path: &str) -> bool {
        let mut folder = dir(path);
        loop {
            if self.tree.paths.contains(&join(folder, "Cargo.toml")) {
                return true;
            }
            if folder.is_empty() {
                return false;
            }
            folder = dir(folder);
        }
    }

    fn lead_nowhere(&self, at: usize, tok: usize, spec: &str, base: String, left: Option<&str>, found: &mut Vec<Item>) {
        if left.is_none() && !self.added(at, tok) {
            return;
        }
        let path = self.sources[at].path;
        let moved = left.and_then(|left| {
            let to = self.changed.iter().find(|changed| changed.change.old_path.as_deref() == Some(left))?;
            Some(format!("{path} still points to {left}, which moved to {}.", to.change.path))
        });
        let text = moved.unwrap_or_else(|| match left {
            Some(left) => format!("{path} still points to {left}, which this change removed."),
            None if spec.starts_with("mod ") => format!("{path} declares `{spec}`, but there is no file for it."),
            None => format!("{path} imports \"{spec}\", but there is no such file."),
        });
        found.push(Item {
            kind: Kind::Missing,
            text,
            places: vec![self.place(at, tok)],
            excerpt: (0, Vec::new()),
            absent: None,
            target: Some(base),
        });
    }

    /// Imports of a name the other file no longer has, or never had.
    fn gone_imports(&mut self) {
        let mut gone: Vec<(String, String, Vec<(usize, usize)>)> = Vec::new();
        let mut never = Vec::new();
        for (at, source) in self.sources.iter().enumerate() {
            for (import, lead) in source.script.imports.iter().zip(&self.leads[at]) {
                let Some(target) = lead else { continue };
                for (name, tok) in &import.names {
                    if self.exports(target, name, &mut Vec::new()) != Some(false) {
                        continue;
                    }
                    let had = self.changed.iter().any(|changed| {
                        changed.change.path == *target
                            && changed.old.as_ref().is_some_and(|old| old.offers().contains(name.as_str()))
                    });
                    if !had {
                        if self.added(at, *tok) {
                            never.push((target.clone(), name.clone(), at, *tok));
                        }
                        continue;
                    }
                    collect(&mut gone, target, name, (at, *tok));
                }
            }
            for import in &source.python.imports {
                for (name, tok) in &import.names {
                    let Some(target) = self.lost(source.path, import, name) else { continue };
                    collect(&mut gone, target, name, (at, *tok));
                }
            }
            if source.lang == Lang::Rust {
                for tok in 0..source.code.toks.len() {
                    for (target, name, place) in self.lost_paths(source, tok) {
                        collect(&mut gone, target, &name, (at, place));
                    }
                }
            }
        }
        for (target, name, uses) in gone {
            let mut paths: Vec<String> = uses.iter().map(|&(at, _)| self.sources[at].path.to_owned()).collect();
            paths.dedup();
            let what = if name == "default" { "The default export".to_owned() } else { name };
            let verb = if paths.len() == 1 { "uses" } else { "use" };
            let text = format!("{what} is gone from {target}, but {} still {verb} it.", some(&paths));
            let places = uses.iter().map(|&(at, tok)| self.place(at, tok)).collect();
            self.add(Kind::Gone, text, places, None);
        }
        for (target, name, at, tok) in never {
            let path = self.sources[at].path;
            let text = if name == "default" {
                format!("{path} imports the default export of {target}, which has none.")
            } else {
                format!("{path} imports {name} from {target}, which does not export it.")
            };
            let place = self.place(at, tok);
            self.add(Kind::Missing, text, vec![place], None);
        }
    }

    /// The changed Python file that no longer has a name someone imports from it.
    fn lost(&self, from: &str, import: &other::PyImport, name: &str) -> Option<&'a str> {
        let base = if import.up > 0 {
            resolve(dir(from), &format!("{}{}", "../".repeat(import.up - 1), import.module.replace('.', "/")))?
        } else {
            import.module.replace('.', "/")
        };
        let fits = |path: &str| {
            let bare = path.strip_suffix("/__init__.py").or(path.strip_suffix(".py"));
            bare.is_some_and(|bare| bare == base || import.up == 0 && bare.ends_with(&format!("/{base}")))
        };
        let mut targets = self.sources.iter().filter(|source| source.lang == Lang::Python && fits(source.path));
        let target = targets.next()?;
        if targets.next().is_some() {
            return None;
        }
        let changed = self.changed.iter().find(|changed| changed.change.path == target.path)?;
        let old = changed.old.as_ref()?;
        let still = target.code.text.contains(name)
            || target.code.text.contains("__getattr__")
            || target.python.imports.iter().any(|import| import.names.iter().any(|(name, _)| name == "*"))
            // `from package import module`
            || self.tree.paths.iter().any(|path| stem(path) == name || dir(path).ends_with(name));
        (old.items.iter().any(|item| item.name == name) && !still).then_some(target.path)
    }

    /// Names after `module::` that the changed module no longer has.
    fn lost_paths(&self, source: &Source, tok: usize) -> Vec<(&'a str, String, usize)> {
        let code = &source.code;
        let Some(module) = code.word(tok).filter(|_| code.is(tok + 1, ":") && code.is(tok + 2, ":")) else {
            return Vec::new();
        };
        let own = |path: &str| stem(path) == module || (stem(path) == "mod" && name(dir(path)) == module);
        let mut files = self.changed.iter().filter(|changed| own(&changed.change.path));
        let Some(changed) = files.next() else { return Vec::new() };
        let (Some(old), Some(at)) = (&changed.old, changed.source) else { return Vec::new() };
        let twins = self.sources.iter().filter(|other| {
            other.lang == Lang::Rust
                && (own(other.path) || other.code.has(0..other.code.toks.len(), "mod") && inline(&other.code, module))
        });
        if twins.count() != 1 || self.sources[at].path == source.path {
            return Vec::new();
        }
        let now = &self.sources[at];
        let reexports = (0..now.code.toks.len()).any(|tok| now.code.is(tok, "*") && now.code.before(tok, ":"));
        let used: Vec<usize> = if code.is(tok + 3, "{") {
            code.split(tok + 4..code.close(tok + 3), false).into_iter().map(|part| part.start).collect()
        } else {
            vec![tok + 3]
        };
        used.into_iter()
            .filter_map(|tok| {
                let name = code.word(tok)?;
                let had = old.items.iter().any(|item| item.name == name);
                let gone = had && !reexports && !words(now.code.text).any(|(_, word)| word == name);
                gone.then(|| (now.path, name.to_owned(), tok))
            })
            .collect()
    }

    /// Calls in a changed file whose function or import the change took out of that same file.
    fn gone_calls(&mut self) {
        let mut found = Vec::new();
        for changed in &self.changed {
            let (Some(at), Some(old)) = (changed.source, &changed.old) else { continue };
            let source = &self.sources[at];
            if source.lang == Lang::Rust
                || source.python.imports.iter().any(|import| import.names.iter().any(|(name, _)| name == "*"))
            {
                continue;
            }
            let mut uses: HashMap<&str, Vec<usize>> = HashMap::new();
            for tok in 0..source.code.toks.len() {
                if let Some(word) = source.code.word(tok).filter(|_| !source.code.before(tok, ".")) {
                    uses.entry(word).or_default().push(tok);
                }
            }
            for name in declared(old) {
                let Some(toks) = uses.get(name).filter(|_| !PROVIDED.contains(&name)) else { continue };
                let code = &source.code;
                let call = |&tok: &usize| {
                    code.is(tok + 1, "(")
                        && !code.is(code.close(tok + 1) + 1, "{")
                        && !code.is(code.close(tok + 1) + 1, ":")
                        && !["function", "def", "class", "get", "set", "async", "fn"]
                            .iter()
                            .any(|word| code.before(tok, word))
                };
                if toks.iter().all(call) {
                    let places = toks.iter().map(|&tok| self.place(at, tok)).collect();
                    let text = format!(
                        "{name} is no longer declared or imported in {}, but it is still called there.",
                        source.path
                    );
                    found.push((text, places));
                }
            }
        }
        found.sort_by(|a, b| a.0.cmp(&b.0));
        for (text, places) in found {
            self.add(Kind::Gone, text, places, None);
        }
    }

    fn stubs(&mut self) {
        let mut found = Vec::new();
        for changed in self.changed.iter().filter(|changed| !test(&changed.change.path)) {
            let Some(at) = changed.source else { continue };
            let source = &self.sources[at];
            let code = &source.code;
            let inner = (0..code.toks.len())
                .find(|&tok| code.is(tok, "mod") && code.is(tok + 1, "tests") && code.is(tok + 2, "{"));
            let tests = inner.map_or(0..0, |tok| tok..code.close(tok + 2));
            for tok in (0..code.toks.len()).filter(|tok| !tests.contains(tok)) {
                let text = match (source.lang, code.word(tok)) {
                    (Lang::Rust, Some(word @ ("todo" | "unimplemented")))
                        if code.is(tok + 1, "!") && matches!(code.punct(tok + 2), Some(b'(')) =>
                    {
                        format!("{} still has a {word}!(), which stops the program when it runs.", source.path)
                    }
                    (Lang::Script, Some("throw")) if code.is(tok + 1, "new") && code.is(tok + 3, "(") => {
                        let Some(says) = code.string(tok + 4).filter(|says| unfinished(says)) else { continue };
                        format!("{} throws \"{says}\" instead of doing the work.", source.path)
                    }
                    _ => continue,
                };
                if changed.added.contains(&source.line(tok)) {
                    found.push((text, self.place(at, tok)));
                }
            }
            for func in source.functions() {
                let lower = func.name.to_lowercase();
                let start = func.params.first().map_or(func.body.start, |param| param.tok);
                let quiet =
                    ["noop", "no_op", "empty", "nothing", "ignore", "stub"].iter().any(|word| lower.contains(word));
                let Some(decl) = (0..=start).rev().find(|&tok| code.word(tok) == Some(&func.name)) else { continue };
                if quiet || !changed.added.contains(&source.line(decl)) || !hollow(source, &func) {
                    continue;
                }
                let marked = source.items.iter().any(|item| item.name == func.name && item.marked);
                if !marked {
                    found.push((format!("{} in {} has no body yet.", func.name, source.path), self.place(at, decl)));
                }
            }
        }
        for (text, place) in found {
            self.add(Kind::Stub, text, vec![place], None);
        }
    }

    /// Whether some text outside the documentation names the file by its path.
    fn named(&self, path: &str) -> bool {
        self.tree
            .files
            .iter()
            .filter(|file| file.class != Class::Doc && file.path != path)
            .any(|file| mentions(&file.text, &file.path, path))
            || self.globbed(path)
    }

    /// Whether code collects files by a pattern or reads the folder this file is in.
    fn globbed(&self, path: &str) -> bool {
        let folder = name(dir(path));
        self.sources.iter().any(|source| {
            let code = &source.code;
            let lists = |word: &str| {
                let word = word.to_lowercase();
                [
                    "readdir",
                    "read_dir",
                    "listdir",
                    "scandir",
                    "iter_modules",
                    "import_module",
                    "walkdir",
                    "glob",
                    "walk",
                ]
                .iter()
                .any(|part| word.contains(part))
                    || word == "context"
            };
            (0..code.toks.len()).any(|tok| code.word(tok).is_some_and(lists))
                && (0..code.toks.len()).filter_map(|tok| code.string(tok)).any(|text| {
                    let fixed = text.split('*').next().unwrap_or_default().trim_end_matches('/');
                    !folder.is_empty() && fixed.rsplit('/').next() == Some(folder)
                        || text.contains("**") && fixed.trim_start_matches(['.', '/']).is_empty()
                        || text.contains("**") && path.contains(fixed.trim_start_matches(['.', '/']))
                })
        })
    }

    /// Whether the older files beside this one are not imported either, so something else opens them.
    fn collected(&self, path: &str) -> bool {
        let lang = Lang::of(path);
        let new: HashSet<&str> = self
            .changed
            .iter()
            .filter(|changed| changed.change.status == FileStatus::Added)
            .map(|changed| changed.change.path.as_str())
            .collect();
        let older: Vec<&Source> = self
            .sources
            .iter()
            .filter(|source| dir(source.path) == dir(path) && Some(source.lang) == lang)
            .filter(|source| !new.contains(source.path) && !entry(source.path, self.tree))
            .collect();
        older.len() > 1 && older.iter().all(|source| !self.reached(source.path))
    }

    /// Whether any import leads to this file, also by an alias.
    fn reached(&self, path: &str) -> bool {
        if self.imported.contains(path) {
            return true;
        }
        let bare = tree::script_stem(path);
        let bare = bare.strip_suffix("/index").unwrap_or(bare);
        let ends = |tail: &str| !tail.is_empty() && (bare == tail || bare.ends_with(&format!("/{tail}")));
        let stem = stem(path);
        self.sources.iter().filter(|source| source.path != path).any(|source| {
            source.script.imports.iter().any(|import| {
                let mut tail = tree::script_stem(import.spec.trim_start_matches('/'));
                let tail_fits = |tail: &str| ends(tail);
                !import.spec.starts_with('.') && {
                    let mut fits = tail_fits(tail);
                    for _ in 0..2 {
                        tail = tail.split_once('/').map_or("", |(_, rest)| rest);
                        fits |= tail_fits(tail);
                    }
                    fits
                }
            }) || Lang::of(path) == Some(Lang::Python)
                && source.python.imports.iter().any(|import| {
                    import.module.split('.').any(|part| part == stem || part == name(dir(path)))
                        || import.names.iter().any(|(name, _)| name == stem)
                })
        })
    }

    /// Routers that are made and never joined to the app. Returns the files it spoke about.
    fn routes(&mut self) -> HashSet<String> {
        let mut found = Vec::new();
        let mut spoken = HashSet::new();
        for changed in &self.changed {
            let Some(at) = changed.source else { continue };
            let source = &self.sources[at];
            let (code, path) = (&source.code, source.path);
            let hosted =
                dir(path).split('/').any(|part| part == "pages" || part == "functions") || path.starts_with("api/");
            if test(path) || hosted || source.lang == Lang::Rust || self.collected(path) {
                continue;
            }
            let own = matches!(stem(path), "index" | "main" | "server" | "app" | "worker" | "root");
            let tops: Vec<(&str, usize)> = (0..code.toks.len())
                .filter(|&tok| code.is(tok + 1, "=") && router(code, tok + 2))
                .filter(|&tok| {
                    source.lang == Lang::Python && code.flush(tok)
                        || code.before(tok, "const") && code.flush(tok - 1)
                        || code.before(tok, "const") && code.before(tok - 1, "export")
                })
                .filter_map(|tok| Some((code.word(tok)?, tok)))
                .collect();
            for (name, tok) in tops {
                let old = changed.old.as_ref().is_some_and(|old| old.code.has(0..old.code.toks.len(), name));
                if old || own || !changed.added.contains(&source.line(tok)) {
                    continue;
                }
                let default = (1..code.toks.len()).any(|ix| code.word(ix) == Some(name) && code.before(ix, "default"));
                let exported = default
                    || source.items.iter().chain([]).any(|item| item.name == name)
                    || source.script.exports.iter().any(|export| export.name == name);
                // Given to something in its own file: `serve(app)`, `app.route("/", routes)`.
                let given = (0..code.toks.len()).any(|ix| {
                    code.word(ix) == Some(name)
                        && ix != tok
                        && !code.is(ix + 1, ".")
                        && !code.before(ix, "default")
                        && !code.before(ix, "@")
                        && !source.script.lists.iter().any(|list| list.contains(&ix))
                });
                if !exported || given {
                    continue;
                }
                let (mut takers, mut mounted) = (Vec::new(), false);
                if source.lang == Lang::Python {
                    mounted = self.reached(path) || self.named(path);
                } else {
                    for (other, leads) in self.leads.iter().enumerate() {
                        let user = &self.sources[other];
                        for (import, _) in
                            user.script.imports.iter().zip(leads).filter(|(_, lead)| lead.as_deref() == Some(path))
                        {
                            mounted |= import.whole;
                            let taken =
                                import.names.iter().filter(|(taken, _)| taken == name || default && taken == "default");
                            for (_, at) in taken {
                                let local = if user.code.is(at + 1, "as") { at + 2 } else { *at };
                                let local = user.code.word(local).unwrap_or_default();
                                let list = user.code.is(import.toks.start, "export");
                                mounted |= list
                                    || (0..user.code.toks.len())
                                        .any(|ix| !import.toks.contains(&ix) && user.code.word(ix) == Some(local));
                                takers.push((other, *at));
                            }
                        }
                    }
                    mounted |=
                        takers.is_empty() && (self.reached(path) && !self.imported.contains(path) || self.named(path));
                }
                if mounted {
                    continue;
                }
                let text = match takers.first() {
                    Some(&(other, _)) => format!("{} imports {name}, but never mounts it.", self.sources[other].path),
                    None => format!("{name} in {path} defines routes, but nothing mounts it."),
                };
                let mut places = vec![self.place(at, tok)];
                places.extend(takers.iter().map(|&(other, tok)| self.place(other, tok)));
                spoken.insert(path.to_owned());
                found.push((text, places));
            }
        }
        for (text, places) in found {
            self.add(Kind::Route, text, places, None);
        }
        spoken
    }

    /// New files that nothing opens.
    fn files(&mut self, routes: &HashSet<String>) -> HashSet<String> {
        let mut found = Vec::new();
        for changed in self.changed.iter().filter(|changed| changed.change.status == FileStatus::Added).take(CANDIDATES)
        {
            let Some(at) = changed.source else { continue };
            let source = &self.sources[at];
            let path = source.path;
            if routes.contains(path)
                || entry(path, self.tree)
                || source.code.text.starts_with("#!")
                || source.code.toks.is_empty()
            {
                continue;
            }
            // Without anything to import, a file is there for what it does when it runs.
            let runs = match source.lang {
                Lang::Script => source.script.exports.is_empty() || source.script.unclear,
                Lang::Python => source.items.is_empty() || source.code.has(0..source.code.toks.len(), "__name__"),
                Lang::Rust => !self.crated(path),
            };
            if runs || self.reached(path) || self.named(path) || self.collected(path) {
                continue;
            }
            // Something of it is used by name, so a tool must bring it in.
            let known = self.words(&source.offers().into_iter().map(str::to_owned).collect());
            if source.lang != Lang::Script && known.values().any(|uses| uses.other(at)) {
                continue;
            }
            let by = if source.lang == Lang::Rust {
                "no `mod` line names it, so it is not compiled"
            } else {
                "no file imports it"
            };
            found.push((path.to_owned(), format!("{path} is new, but {by}."), self.place(at, 0)));
        }
        let mut spoken = HashSet::new();
        for (path, text, place) in found {
            let absent = stem(&path).to_owned();
            self.add(Kind::File, text, vec![place], Some(&absent));
            spoken.insert(path);
        }
        spoken
    }

    /// Where some words stand in all files that count.
    fn words(&self, wanted: &HashSet<String>) -> HashMap<String, Uses> {
        let mut found: HashMap<String, Uses> = wanted.iter().map(|name| (name.clone(), Uses::default())).collect();
        if wanted.is_empty() {
            return found;
        }
        for (at, source) in self.sources.iter().enumerate() {
            for (tok, piece) in source.code.toks.iter().enumerate() {
                if piece.kind == Piece::Word
                    && let Some(uses) = source.code.word(tok).and_then(|word| found.get_mut(word))
                {
                    uses.code.push((at, tok));
                }
                if piece.kind == Piece::Str {
                    for (_, word) in words(source.code.string(tok).unwrap_or_default()) {
                        if let Some(uses) = found.get_mut(word) {
                            uses.said = true;
                        }
                    }
                }
            }
        }
        for file in self.tree.files.iter().filter(|file| file.class == Class::Loose) {
            for (_, word) in words(&file.text) {
                if let Some(uses) = found.get_mut(word) {
                    uses.said = true;
                }
            }
        }
        found
    }

    fn names(&mut self, routes: &HashSet<String>, files: &HashSet<String>) {
        let moved: HashSet<&str> =
            self.changed.iter().filter_map(|changed| changed.old.as_ref()).flat_map(|old| old.offers()).collect();
        let mut wanted: Vec<(usize, String, &'static str, usize)> = Vec::new();
        for changed in &self.changed {
            let Some(at) = changed.source else { continue };
            let source = &self.sources[at];
            let path = source.path;
            let shared = source.lang == Lang::Script && self.published(path);
            if routes.contains(path)
                || files.contains(path)
                || shared
                || entry(path, self.tree) && source.lang != Lang::Rust
            {
                continue;
            }
            if source.lang == Lang::Rust
                && (test(path) || ["main", "lib", "build"].contains(&stem(path)) || !self.crated(path))
            {
                continue;
            }
            let exports = source
                .script
                .exports
                .iter()
                .filter(|export| !export.decorated && !export.what.is_empty())
                .map(|export| (&export.name, export.what, export.tok));
            let items = source.items.iter().filter(|item| !item.marked).map(|item| (&item.name, item.what, item.tok));
            for (name, what, tok) in exports.chain(items) {
                let expected = ["config", "metadata", "meta", "loader", "action", "handler", "main", "default"]
                    .contains(&name.as_str());
                if expected
                    || name.starts_with('_')
                    || moved.contains(name.as_str())
                    || !changed.added.contains(&source.line(tok))
                {
                    continue;
                }
                wanted.push((at, name.clone(), what, tok));
            }
        }
        wanted.truncate(CANDIDATES);
        let found = self.words(&wanted.iter().map(|(_, name, _, _)| name.clone()).collect());
        for (at, name, what, tok) in wanted {
            if found.get(&name).is_none_or(|uses| uses.said || uses.code.iter().any(|&place| place != (at, tok))) {
                continue;
            }
            let text = format!("The {what} {name} is new in {}, but nothing uses it.", self.sources[at].path);
            let place = self.place(at, tok);
            self.add(Kind::Name, text, vec![place], Some(&name));
        }
    }

    /// Whether a package hands this file out by a pattern in its `exports`.
    fn published(&self, path: &str) -> bool {
        self.tree.files.iter().filter(|file| name(&file.path) == "package.json").any(|file| {
            let home = dir(&file.path);
            let Ok(package) = serde_json::from_str::<serde_json::Value>(&file.text) else { return false };
            let patterns = package.get("exports").map(ToString::to_string).unwrap_or_default();
            patterns.split('"').filter(|text| text.contains('*') && text.contains('/')).any(|text| {
                let start = text.split('*').next().unwrap_or_default();
                resolve(home, start).is_some_and(|start| {
                    path.starts_with(&start) && !start.is_empty() || start == home && !home.is_empty()
                })
            })
        })
    }

    /// Options and parameters a change added to a function that was there before.
    fn options(&mut self) {
        let mut found = Vec::new();
        for changed in self.changed.iter().filter(|changed| !test(&changed.change.path)) {
            let (Some(at), Some(old)) = (changed.source, &changed.old) else { continue };
            let source = &self.sources[at];
            let before = old.functions();
            for func in source.functions() {
                let Some(old) = before.iter().find(|old| old.name == func.name) else { continue };
                if before.iter().filter(|old| old.name == func.name).count() > 1 {
                    continue;
                }
                for (position, param) in func.params.iter().enumerate() {
                    let known = |name: &str| {
                        old.params
                            .iter()
                            .any(|old| old.name == name || old.fields.iter().any(|(field, _)| field == name))
                    };
                    let whole = !param.open && !param.rest && !param.name.starts_with('_');
                    if whole && !known(&param.name) && old.params.len() < func.params.len() && param.fields.is_empty() {
                        let read = source.code.has(func.body.clone(), &param.name)
                            || says(&source.code, func.body.clone(), &param.name);
                        let passed =
                            if param.optional { self.passed(&func.name, position, &param.name, None) } else { None };
                        found.extend(self.idle(at, &func.name, &param.name, param.tok, read, passed));
                    }
                    for (field, tok) in param.fields.iter().filter(|(field, _)| !known(field)) {
                        let body = func.body.clone();
                        // Handed on as a whole, the options may be read anywhere.
                        let handed = body.clone().any(|ix| {
                            source.code.word(ix) == Some(&param.name)
                                && !source.code.is(ix + 1, ".")
                                && !source.code.is(ix + 1, "?")
                        });
                        let read = handed
                            || source.code.has(body.clone(), field)
                            || says(&source.code, body, field)
                            || param.open;
                        let passed = self.passed(&func.name, position, field, Some(field));
                        found.extend(self.idle(at, &func.name, field, *tok, read, passed));
                    }
                }
            }
        }
        for (text, places) in found {
            self.add(Kind::Option, text, places, None);
        }
    }

    fn idle(
        &self,
        at: usize,
        func: &str,
        name: &str,
        tok: usize,
        read: bool,
        passed: Option<Passed>,
    ) -> Option<(String, Vec<Place>)> {
        let mut places = vec![self.place(at, tok)];
        let unpassed = passed.filter(|passed| !passed.given && !passed.calls.is_empty());
        if let Some(passed) = &unpassed {
            places.extend(passed.calls.iter().map(|&(at, tok)| self.place(at, tok)));
        }
        let text = match (read, unpassed.is_some()) {
            (true, false) => return None,
            (false, true) => format!("{func} got a new option {name}, but nothing passes it and nothing reads it."),
            (true, true) => format!("{func} got a new option {name}, but no call passes it."),
            (false, false) => format!("{func} got a new option {name}, but nothing in it reads that."),
        };
        Some((text, places))
    }

    /// Whether any call gives an argument. Nothing when a call cannot be read for certain.
    fn passed(&self, func: &str, position: usize, name: &str, field: Option<&str>) -> Option<Passed> {
        let mut found = Passed::default();
        let wanted = HashSet::from([func.to_owned()]);
        let uses = self.words(&wanted).remove(func)?;
        if uses.said || !self.tree.unread.is_empty() {
            return None;
        }
        for (at, tok) in uses.code {
            let source = &self.sources[at];
            let code = &source.code;
            if source.script.imports.iter().any(|import| import.toks.contains(&tok))
                || source.script.lists.iter().any(|list| list.contains(&tok))
                || source.python.imports.iter().any(|import| import.names.iter().any(|(_, known)| *known == tok))
                || ["function", "def", "*"].iter().any(|word| code.before(tok, word))
                || code.before(tok, "const") && code.is(tok + 1, "=")
            {
                // `import { a as b }` hides the calls.
                if code.is(tok + 1, "as") {
                    return None;
                }
                continue;
            }
            if !code.is(tok + 1, "(") {
                return None;
            }
            let args = code.split(tok + 2..code.close(tok + 1), false);
            if args.iter().any(|arg| code.is(arg.start, ".") || code.is(arg.start, "*")) {
                return None;
            }
            found.calls.push((at, tok));
            if field.is_none() {
                let named = args.iter().any(|arg| code.word(arg.start) == Some(name) && code.is(arg.start + 1, "="));
                found.given |= named || args.len() > position;
                continue;
            }
            let Some(arg) = args.get(position) else { continue };
            if !code.is(arg.start, "{") || code.close(arg.start) + 1 != arg.end {
                return None;
            }
            for part in code.split(arg.start + 1..arg.end - 1, false) {
                if code.is(part.start, ".") || code.is(part.start, "[") {
                    return None;
                }
                found.given |= code.word(part.start) == Some(name) || code.string(part.start) == Some(name);
            }
        }
        Some(found)
    }
}

#[derive(Debug, Default)]
struct Passed {
    given: bool,
    calls: Vec<(usize, usize)>,
}

/// Where a word stands: in code, or inside a string or a settings file.
#[derive(Debug, Default)]
struct Uses {
    code: Vec<(usize, usize)>,
    said: bool,
}

impl Uses {
    fn other(&self, source: usize) -> bool {
        self.said || self.code.iter().any(|&(at, _)| at != source)
    }
}

/// Names a runtime or a test runner provides, so removing their import may be fine.
const PROVIDED: &[&str] = &[
    "fetch",
    "Headers",
    "Request",
    "Response",
    "URL",
    "URLSearchParams",
    "Buffer",
    "process",
    "setTimeout",
    "setInterval",
    "setImmediate",
    "clearTimeout",
    "clearInterval",
    "clearImmediate",
    "AbortController",
    "TextEncoder",
    "TextDecoder",
    "performance",
    "crypto",
    "structuredClone",
    "FormData",
    "Blob",
    "File",
    "WebSocket",
    "Event",
    "EventTarget",
    "queueMicrotask",
    "atob",
    "btoa",
    "describe",
    "it",
    "test",
    "expect",
    "vi",
    "jest",
    "beforeEach",
    "afterEach",
    "beforeAll",
    "afterAll",
    "suite",
    "assert",
    "Promise",
    "Map",
    "Set",
    "WeakMap",
    "Symbol",
    "ReadableStream",
    "require",
    "open",
    "input",
    "print",
    "range",
    "zip",
    "map",
    "filter",
    "str",
    "int",
    "bytes",
    "super",
    "round",
    "sum",
    "min",
    "max",
    "pow",
    "abs",
    "any",
    "all",
    "reversed",
    "sorted",
    "next",
    "iter",
    "len",
    "type",
    "set",
    "list",
    "dict",
    "chr",
    "super",
    "ascii",
    "hex",
    "cn",
    "defineProps",
    "defineEmits",
];

fn place(path: &str, text: &str, line: u32) -> Place {
    let text = text.lines().nth((line as usize).saturating_sub(1)).unwrap_or_default();
    Place { path: path.to_owned(), line, text: text.trim().to_owned() }
}

fn collect(found: &mut Vec<(String, String, Vec<(usize, usize)>)>, target: &str, name: &str, place: (usize, usize)) {
    match found.iter_mut().find(|(path, known, _)| path == target && known == name) {
        Some((_, _, uses)) => uses.push(place),
        None => found.push((target.to_owned(), name.to_owned(), vec![place])),
    }
}

/// Where `mod name;` in this file may look.
fn module_paths(path: &str, module: &str) -> Vec<String> {
    let here = dir(path);
    let below = join(here, stem(path));
    [here, below.as_str()]
        .into_iter()
        .flat_map(|dir| [join(dir, &format!("{module}.rs")), join(dir, &format!("{module}/mod.rs"))])
        .collect()
}

/// Whether a Rust file writes a module of this name in place.
fn inline(code: &Code, module: &str) -> bool {
    (0..code.toks.len()).any(|tok| code.is(tok, "mod") && code.is(tok + 1, module) && code.is(tok + 2, "{"))
}

/// Names declared at the top of a file, and names it imports.
fn declared<'s>(source: &'s Source) -> BTreeSet<&'s str> {
    let code = &source.code;
    let mut names: BTreeSet<&str> = source.offers().into_iter().collect();
    names.remove("default");
    names.extend(source.items.iter().map(|item| item.name.as_str()));
    for tok in 1..code.toks.len() {
        let declares = ["function", "class", "const", "let"].iter().any(|word| code.before(tok, word));
        if declares && code.flush(tok - 1) {
            names.extend(code.word(tok));
        }
    }
    for import in &source.script.imports {
        names.extend(
            import.names.iter().filter_map(|&(_, tok)| code.word(if code.is(tok + 1, "as") { tok + 2 } else { tok })),
        );
    }
    for import in &source.python.imports {
        names.extend(
            import.names.iter().filter_map(|&(_, tok)| code.word(if code.is(tok + 1, "as") { tok + 2 } else { tok })),
        );
    }
    names
}

/// Whether a value starts here that collects routes.
fn router(code: &Code, mut ix: usize) -> bool {
    if code.is(ix, "new") {
        ix += 1;
    }
    while code.word(ix).is_some() && code.is(ix + 1, ".") {
        ix += 2;
    }
    let made = matches!(
        code.word(ix),
        Some("Hono" | "OpenAPIHono" | "Router" | "Elysia" | "APIRouter" | "Blueprint" | "KoaRouter")
    );
    made && (code.is(ix + 1, "(") || code.is(ix + 1, "<"))
}

fn unfinished(says: &str) -> bool {
    let says = says.to_lowercase();
    says.contains("not implemented")
        || says.contains("unimplemented")
        || says.contains("not yet implemented")
        || says.starts_with("todo")
}

/// Whether a function does nothing, or only says that it is not written.
fn hollow(source: &Source, func: &Func) -> bool {
    let code = &source.code;
    match source.lang {
        Lang::Script => {
            let body = func.body.clone();
            if !code.is(body.start, "{") || body.end != body.start + 1 {
                return false;
            }
            let inside = code.text.get(code.at(body.start) + 1..code.at(body.end)).unwrap_or_default().trim();
            // A comment in an empty body tells why it is empty, unless it says what is left to do.
            inside.is_empty() || inside.to_lowercase().contains("todo")
        }
        Lang::Python => {
            let mut body = func.body.clone();
            while body.start < body.end && !code.starts_line(body.start) {
                body.start += 1;
            }
            let documented = code.string(body.start).is_some();
            let rest = if documented { body.start + 1..body.end } else { body };
            let dots = rest.len() == 3 && rest.clone().all(|ix| code.is(ix, "."));
            dots || rest.len() == 1 && code.is(rest.start, "pass")
                || code.is(rest.start, "raise") && code.is(rest.start + 1, "NotImplementedError")
        }
        Lang::Rust => false,
    }
}

/// Whether a string in the code holds a name, like a key in a list of keys.
fn says(code: &Code, range: Range<usize>, name: &str) -> bool {
    range.into_iter().filter_map(|ix| code.string(ix)).any(|text| words(text).any(|(_, word)| word == name))
}
