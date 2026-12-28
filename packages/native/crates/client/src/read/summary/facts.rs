//! What a diff shows for certain, each with the lines it was seen on.

use std::collections::{BTreeMap, BTreeSet};

use super::code::{self, Export, Language, Mark, Mount, Route, Test, What};
use crate::change::{ChangeLine, FileChange, FileStatus, LineKind};

/// Where a fact was seen. Shown to the person, who can go there.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Place {
    pub path: String,
    /// One-based line in the new file. For a line that is gone, the one that now stands there.
    pub line: Option<u32>,
    /// One-based line in the old file, for a line that is gone.
    pub was: Option<u32>,
}

impl Place {
    fn file(path: &str) -> Self {
        Self { path: path.to_owned(), line: None, was: None }
    }

    /// `src/a.ts, line 4`.
    pub fn label(&self) -> String {
        match (self.was, self.line) {
            (Some(was), _) => format!("{}, was line {was}", self.path),
            (None, Some(line)) => format!("{}, line {line}", self.path),
            _ => self.path.clone(),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Sort {
    Code,
    Settings,
    Migration,
    Packages,
    Lock,
    Test,
    Docs,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Fact {
    New {
        name: String,
        what: What,
    },
    Gone {
        name: String,
        what: What,
    },
    /// Same name, other signature. `takes` names parameters that were only added.
    Signature {
        name: String,
        what: What,
        old: String,
        new: String,
        takes: Vec<String>,
    },
    /// Taken out of `from` and put into this file as it was.
    Moved {
        name: String,
        from: String,
    },
    /// Lines inside an exported function changed.
    Body {
        name: String,
    },
    Constant {
        name: String,
        values: Option<(String, String)>,
    },
    Environment {
        name: String,
    },
    RouteNew(String),
    RouteGone(String),
    Mounted {
        router: String,
        path: String,
    },
    PackageNew {
        name: String,
        version: String,
    },
    PackageGone {
        name: String,
    },
    PackageChanged {
        name: String,
        old: String,
        new: String,
    },
    TestNew {
        name: String,
    },
    TestGone {
        name: String,
    },
    TestSkipped {
        name: String,
    },
    TestRuns {
        name: String,
    },
    TestAlone {
        name: String,
    },
}

#[derive(Clone, Debug, PartialEq)]
pub struct Seen {
    pub fact: Fact,
    pub place: Place,
}

#[derive(Clone, Debug, PartialEq)]
pub struct FileFacts {
    pub path: String,
    pub old_path: Option<String>,
    pub status: FileStatus,
    pub sort: Sort,
    pub area: String,
    pub added: usize,
    pub removed: usize,
    pub binary: bool,
    /// Every changed line only differs in spacing.
    pub spacing: bool,
    pub seen: Vec<Seen>,
    /// The first changed line.
    pub first: Place,
    /// Something was moved out of this file, so the file it went to tells about it.
    pub gave: bool,
}

const LOCKS: [&str; 12] = [
    "Cargo.lock",
    "package-lock.json",
    "yarn.lock",
    "pnpm-lock.yaml",
    "bun.lock",
    "bun.lockb",
    "poetry.lock",
    "uv.lock",
    "go.sum",
    "Gemfile.lock",
    "composer.lock",
    "flake.lock",
];

pub(super) fn sort(path: &str) -> Sort {
    let name = path.rsplit('/').next().unwrap_or(path);
    let lower = path.to_ascii_lowercase();
    let folder = |wanted: &[&str]| lower.split('/').rev().skip(1).any(|part| wanted.contains(&part));
    let stem = name.split('.').next().unwrap_or(name);
    if LOCKS.contains(&name) {
        return Sort::Lock;
    }
    if matches!(name, "package.json" | "Cargo.toml" | "go.mod" | "pyproject.toml")
        || lower.ends_with("requirements.txt")
    {
        return Sort::Packages;
    }
    if name.contains(".test.")
        || name.contains(".spec.")
        || name.contains("_test.")
        || name.starts_with("test_")
        || folder(&["test", "tests", "__tests__", "spec", "e2e"])
    {
        return Sort::Test;
    }
    if folder(&["migrations", "migration", "migrate"]) || name == "schema.prisma" || name.ends_with(".sql") {
        return Sort::Migration;
    }
    if lower.ends_with(".md") || lower.ends_with(".mdx") || lower.ends_with(".rst") || matches!(stem, "LICENSE") {
        return Sort::Docs;
    }
    let ending = name.rsplit_once('.').map_or("", |(_, ending)| ending);
    if name.starts_with('.')
        || lower.starts_with(".github/")
        || name.starts_with("Dockerfile")
        || matches!(ending, "toml" | "yml" | "yaml" | "ini" | "env" | "conf" | "json" | "jsonc" | "properties")
        || name.contains(".config.")
        || matches!(stem, "config" | "settings")
    {
        return Sort::Settings;
    }
    Sort::Code
}

/// The folder a reader would name: `src/auth`, `crates/client`, `docs`.
fn area(path: &str, sort: Sort) -> String {
    match sort {
        Sort::Test => return "Tests".into(),
        Sort::Docs => return "Docs".into(),
        Sort::Packages | Sort::Lock => return "Packages".into(),
        _ => {}
    }
    let folders: Vec<&str> = path.split('/').collect();
    let folders = &folders[..folders.len() - 1];
    if folders.is_empty() {
        return "Top folder".into();
    }
    let keep = match folders.iter().position(|part| *part == "src") {
        Some(at) => at + 2,
        None if matches!(folders[0], "packages" | "crates" | "apps" | "libs") => 2,
        None => 1,
    };
    folders[..keep.min(folders.len())].join("/")
}

/// One side of a file's hunks.
struct Side<'a> {
    texts: Vec<&'a str>,
    places: Vec<Place>,
    changed: Vec<bool>,
    /// Where each hunk starts.
    starts: Vec<usize>,
}

impl<'a> Side<'a> {
    fn of(file: &'a FileChange, old: bool) -> Self {
        let skip = if old { LineKind::Added } else { LineKind::Removed };
        let mut side = Side { texts: Vec::new(), places: Vec::new(), changed: Vec::new(), starts: Vec::new() };
        for hunk in &file.hunks {
            side.starts.push(side.texts.len());
            let mut near = hunk.new_start;
            for line in &hunk.lines {
                if line.kind != skip {
                    side.texts.push(&line.text);
                    side.changed.push(line.kind != LineKind::Context);
                    side.places.push(place(file, line, near, old));
                }
                near = line.new.map_or(near, |line| line + 1);
            }
        }
        side
    }

    /// Runs a reader on each hunk by itself, so nothing is read across a gap.
    fn each<T>(&self, mut read: impl FnMut(&[&'a str], usize) -> Vec<T>) -> Vec<T> {
        let ends = self.starts.iter().skip(1).copied().chain([self.texts.len()]);
        self.starts.iter().zip(ends).flat_map(|(&from, to)| read(&self.texts[from..to], from)).collect()
    }
}

fn place(file: &FileChange, line: &ChangeLine, near: u32, old: bool) -> Place {
    let gone = file.status == FileStatus::Deleted;
    let was = (old && line.new.is_none()).then_some(line.old).flatten();
    Place { path: file.path.clone(), line: (!gone).then_some(line.new.unwrap_or(near)), was }
}

/// Everything that can be said about one side, with places.
struct Read {
    exports: Vec<(Export, Place)>,
    tests: Vec<(Test, Place)>,
    routes: Vec<(Route, Place)>,
    mounts: Vec<(Mount, Place)>,
    constants: Vec<(String, String, Place)>,
    environment: Vec<(String, Place)>,
    /// Exported functions with a changed line inside.
    touched: BTreeMap<String, Place>,
}

fn read(side: &Side, language: Language, sort: Sort) -> Read {
    let at = |from: usize, at: usize| side.places[from + at].clone();
    let test_file = sort == Sort::Test;
    let exports = match test_file {
        true => Vec::new(),
        false => side.each(|lines, from| {
            code::exports(lines, language).into_iter().map(|export| (from + export.at, export)).collect()
        }),
    };
    let mut touched = BTreeMap::new();
    let mut inside: Option<&str> = None;
    for (ix, text) in side.texts.iter().enumerate() {
        if side.starts.contains(&ix) {
            inside = None;
        }
        let begins = !text.starts_with([' ', '\t', ')', '}']) && !text.trim().is_empty();
        if begins {
            let here = exports.iter().find(|(at, export)| *at == ix && export.what == What::Function);
            inside = here.map(|(_, export)| export.name.as_str());
            continue;
        }
        if side.changed[ix]
            && !text.trim().is_empty()
            && let Some(name) = inside
        {
            touched.entry(name.to_owned()).or_insert_with(|| side.places[ix].clone());
        }
        if text.starts_with('}') {
            inside = None;
        }
    }
    let (mut routes, mut mounts) = (Vec::new(), Vec::new());
    if !test_file {
        side.each(|lines, from| {
            let found = code::routes(lines, language);
            routes.extend(found.0.into_iter().map(|route| (at(from, route.at), route)).map(|(a, b)| (b, a)));
            mounts.extend(found.1.into_iter().map(|mount| (at(from, mount.at), mount)).map(|(a, b)| (b, a)));
            Vec::<()>::new()
        });
    }
    let lines = || side.texts.iter().zip(&side.places);
    Read {
        exports: exports.into_iter().map(|(ix, export)| (export, side.places[ix].clone())).collect(),
        tests: side.each(|lines, from| {
            code::tests(lines, language)
                .into_iter()
                .map(|test| (at(from, test.at), test))
                .map(|(a, b)| (b, a))
                .collect()
        }),
        routes,
        mounts,
        constants: lines()
            .filter_map(|(text, place)| {
                let (name, value) = code::constant(text, language)?;
                Some((name.to_owned(), code::even(value), place.clone()))
            })
            .collect(),
        environment: lines()
            .flat_map(|(text, place)| code::environment(text).into_iter().map(|name| (name, place.clone())))
            .collect(),
        touched,
    }
}

/// Values that could give access must not end up in a commit message.
fn may_show(name: &str, value: &str) -> bool {
    let secret = ["KEY", "SECRET", "TOKEN", "PASSWORD", "CREDENTIAL", "PRIVATE"].iter().any(|part| name.contains(part));
    let dense = value.split(|c: char| !c.is_ascii_alphanumeric() && c != '-' && c != '_').any(|part| part.len() > 24);
    !secret && !dense && value.chars().count() <= 60
}

/// Removes what both sides have. What is left on each side is new or gone.
fn differ<T, K: PartialEq>(old: Vec<T>, new: Vec<T>, key: impl Fn(&T) -> K) -> (Vec<T>, Vec<T>) {
    let mut new: Vec<Option<T>> = new.into_iter().map(Some).collect();
    let mut gone = Vec::new();
    for item in old {
        let twin = new.iter_mut().find(|other| other.as_ref().is_some_and(|other| key(other) == key(&item)));
        match twin {
            Some(twin) => *twin = None,
            None => gone.push(item),
        }
    }
    (gone, new.into_iter().flatten().collect())
}

fn only_spacing(file: &FileChange) -> bool {
    if file.status != FileStatus::Modified || file.binary || file.hunks.is_empty() {
        return false;
    }
    let bare = |kind: LineKind| {
        file.lines()
            .filter(move |line| line.kind == kind)
            .flat_map(|line| line.text.chars())
            .filter(|c| !c.is_whitespace())
    };
    bare(LineKind::Added).eq(bare(LineKind::Removed))
}

/// Package names and versions on one side of a manifest.
fn packages(side: &Side, name: &str) -> Vec<(String, String, Place)> {
    let mut found = Vec::new();
    let mut section: Option<String> = None;
    for (ix, text) in side.texts.iter().enumerate() {
        if side.starts.contains(&ix) {
            section = None;
        }
        let line = text.trim();
        let pair = match name {
            "package.json" => {
                if let Some(key) = line.strip_suffix('{') {
                    section = Some(key.trim_end_matches([':', ' ']).trim_matches('"').to_owned());
                    continue;
                }
                line.trim_end_matches(',')
                    .split_once(':')
                    .map(|(key, value)| (key.trim().trim_matches('"'), value.trim().trim_matches('"')))
            }
            "Cargo.toml" | "pyproject.toml" => {
                if line.starts_with('[') {
                    section = Some(line.trim_matches(['[', ']']).to_owned());
                    continue;
                }
                line.split_once('=').map(|(key, value)| {
                    let value = value.trim();
                    let inner = value.split_once("version = \"").and_then(|(_, rest)| rest.split_once('"'));
                    let shown = inner.map_or(value.trim_matches('"'), |(version, _)| version);
                    let shown = if shown.starts_with('{') { "" } else { shown };
                    (key.trim().trim_end_matches(".workspace"), shown)
                })
            }
            "go.mod" => line.trim_start_matches("require ").split_once(' '),
            _ => line.split_once("==").or(line.split_once(">=")).or(Some((line, ""))),
        };
        let Some((key, version)) = pair.filter(|(key, _)| !key.is_empty() && !key.starts_with(['#', '-', '/'])) else {
            continue;
        };
        let holds = match &section {
            Some(section) => section.to_ascii_lowercase().contains("dependencies"),
            None => match name {
                "go.mod" => version.starts_with('v'),
                "package.json" | "Cargo.toml" | "pyproject.toml" => {
                    looks_like_version(version) && !matches!(key, "version" | "edition" | "rust-version" | "node")
                }
                _ => true,
            },
        };
        if holds {
            found.push((key.to_owned(), version.to_owned(), side.places[ix].clone()));
        }
    }
    found
}

fn looks_like_version(text: &str) -> bool {
    let bare = text.trim_start_matches(['^', '~', '>', '<', '=', ' ', 'v']);
    text == "*" || text == "latest" || text.starts_with("workspace:") || bare.starts_with(|c: char| c.is_ascii_digit())
}

/// Reads the changes of a set of files together, so that what moved between them is seen.
pub fn read_all(files: &[&FileChange]) -> Vec<FileFacts> {
    let mut all: Vec<FileFacts> = Vec::with_capacity(files.len());
    let mut sides: Vec<Option<(Read, Read)>> = Vec::with_capacity(files.len());
    for file in files {
        let sort = sort(&file.path);
        let spacing = only_spacing(file);
        let (old, new) = (Side::of(file, true), Side::of(file, false));
        let first = file.hunks.iter().find_map(|hunk| {
            let mut near = hunk.new_start;
            for line in &hunk.lines {
                if line.kind != LineKind::Context {
                    return Some(place(file, line, near, true));
                }
                near = line.new.map_or(near, |line| line + 1);
            }
            None
        });
        let mut facts = FileFacts {
            path: file.path.clone(),
            old_path: file.old_path.clone(),
            status: file.status,
            sort,
            area: area(&file.path, sort),
            added: file.added(),
            removed: file.removed(),
            binary: file.binary,
            spacing,
            seen: Vec::new(),
            first: first.unwrap_or_else(|| Place::file(&file.path)),
            gave: false,
        };
        if sort == Sort::Packages {
            let name = file.path.rsplit('/').next().unwrap_or(&file.path);
            facts.seen = package_facts(packages(&old, name), packages(&new, name));
        }
        let language = Language::of(&file.path).filter(|_| !spacing);
        sides.push(language.map(|language| (read(&old, language, sort), read(&new, language, sort))));
        all.push(facts);
    }

    let mounts = |new: bool| -> BTreeMap<String, String> {
        let side = sides.iter().flatten().map(|(before, after)| if new { after } else { before });
        side.flat_map(|side| &side.mounts).map(|(mount, _)| (mount.router.clone(), mount.path.clone())).collect()
    };
    let (mounted_before, mounted) = (mounts(false), mounts(true));
    let known: BTreeSet<String> =
        sides.iter().flatten().flat_map(|(old, _)| &old.environment).map(|(name, _)| name.clone()).collect();

    // What left one file and what came into another, to match them up.
    let (mut gone, mut came): (Vec<(usize, Export, Place)>, Vec<(usize, Export, Place)>) = Default::default();
    let (mut tests_gone, mut tests_came): (Vec<(usize, Test, Place)>, Vec<(usize, Test, Place)>) = Default::default();
    for (ix, side) in sides.into_iter().enumerate() {
        let Some((old, new)) = side else { continue };
        let facts = &mut all[ix].seen;
        let mut say = |fact: Fact, place: &Place| facts.push(Seen { fact, place: place.clone() });

        let raw = |(route, _): &(Route, Place)| (route.method, route.path.clone(), route.on.clone());
        let routers: BTreeSet<String> = new.routes.iter().map(|(route, _)| route.on.clone()).collect();
        let (lost, added) = differ(old.routes, new.routes, raw);
        for (route, place) in &added {
            say(Fact::RouteNew(address(route, &mounted)), place);
        }
        for (route, place) in &lost {
            say(Fact::RouteGone(address(route, &mounted_before)), place);
        }
        let (_, placed) = differ(old.mounts, new.mounts, |(mount, _)| (mount.path.clone(), mount.router.clone()));
        for (mount, place) in placed {
            say(Fact::Mounted { router: mount.router, path: mount.path }, &place);
        }

        let (mut lost, added) = differ(old.exports, new.exports, |(export, _)| export.clone_without_place());
        for (export, place) in added {
            let twin = lost.iter().position(|(other, _)| other.name == export.name && other.what == export.what);
            let Some(twin) = twin else {
                came.push((ix, export, place));
                continue;
            };
            let (before, _) = lost.remove(twin);
            let takes = match export.what {
                What::Function => code::new_parameters(&before.signature, &export.signature),
                _ => Vec::new(),
            };
            let fact = Fact::Signature {
                name: export.name,
                what: export.what,
                old: before.signature,
                new: export.signature,
                takes,
            };
            say(fact, &place);
        }
        gone.extend(lost.into_iter().map(|(export, place)| (ix, export, place)));

        let mut touched = old.touched;
        touched.extend(new.touched);
        for (name, place) in touched {
            let whole = came.iter().chain(&gone).any(|(at, export, _)| *at == ix && export.name == name);
            if !whole {
                say(Fact::Body { name }, &place);
            }
        }
        for (name, value, place) in &new.constants {
            let before = old.constants.iter().find(|(other, _, _)| other == name);
            let Some((_, before, _)) = before.filter(|(_, before, _)| before != value) else { continue };
            let shown = may_show(name, value) && may_show(name, before);
            let values = shown.then(|| (before.clone(), value.clone()));
            say(Fact::Constant { name: name.clone(), values }, place);
        }
        let mut told = BTreeSet::new();
        for (name, place) in &new.environment {
            if !known.contains(name) && told.insert(name) {
                say(Fact::Environment { name: name.clone() }, place);
            }
        }

        let (mut lost, added) = differ(old.tests, new.tests, |(test, _)| (test.name.clone(), test.mark));
        for (test, place) in added {
            let twin = lost.iter().position(|(other, _)| other.name == test.name);
            let known = twin.is_some();
            if let Some(twin) = twin {
                lost.remove(twin);
            }
            let name = test.name.clone();
            match test.mark {
                Mark::Skipped => say(Fact::TestSkipped { name }, &place),
                Mark::Alone => say(Fact::TestAlone { name }, &place),
                Mark::Runs if known => say(Fact::TestRuns { name }, &place),
                Mark::Runs => tests_came.push((ix, test, place)),
            }
        }
        tests_gone.extend(lost.into_iter().map(|(test, place)| (ix, test, place)));

        // The router variable itself says nothing that its routes do not.
        came.retain(|(at, export, _)| *at != ix || export.what != What::Value || !routers.contains(&export.name));
    }

    for (ix, export, place) in came {
        let from = gone
            .iter()
            .position(|(at, other, _)| *at != ix && other.clone_without_place() == export.clone_without_place());
        let fact = match from.filter(|_| export.what != What::Value) {
            Some(from) => {
                let (from, _, _) = gone.remove(from);
                all[from].gave = true;
                Fact::Moved { name: export.name, from: all[from].path.clone() }
            }
            None => Fact::New { name: export.name, what: export.what },
        };
        all[ix].seen.push(Seen { fact, place });
    }
    for (ix, export, place) in gone {
        all[ix].seen.push(Seen { fact: Fact::Gone { name: export.name, what: export.what }, place });
    }
    for (ix, test, place) in tests_came {
        // A test that only changed files is still there.
        if let Some(from) = tests_gone.iter().position(|(at, other, _)| *at != ix && other.name == test.name) {
            let (from, _, _) = tests_gone.remove(from);
            all[from].gave = true;
            continue;
        }
        all[ix].seen.push(Seen { fact: Fact::TestNew { name: test.name }, place });
    }
    for (ix, test, place) in tests_gone {
        all[ix].seen.push(Seen { fact: Fact::TestGone { name: test.name }, place });
    }
    all
}

impl Export {
    fn clone_without_place(&self) -> (String, What, String) {
        (self.name.clone(), self.what, self.signature.clone())
    }
}

/// `POST /auth/login`, with the path its router is placed under when the change shows it.
fn address(route: &Route, mounts: &BTreeMap<String, String>) -> String {
    let Route { method, path, on, .. } = route;
    if let Some(prefix) = mounts.get(on) {
        let full = format!("{}{}", prefix.trim_end_matches('/'), path.trim_end_matches('/'));
        return format!("{method} {}", if full.is_empty() { "/" } else { &full });
    }
    if on.is_empty() || matches!(on.as_str(), "app" | "server" | "router" | "fastify" | "r") {
        return format!("{method} {path}");
    }
    format!("{method} {path} on {on}")
}

fn package_facts(old: Vec<(String, String, Place)>, new: Vec<(String, String, Place)>) -> Vec<Seen> {
    let (mut gone, came) = differ(old, new, |(name, version, _)| (name.clone(), version.clone()));
    let mut seen = Vec::new();
    for (name, version, place) in came {
        let fact = match gone.iter().position(|(other, _, _)| *other == name) {
            Some(at) => Fact::PackageChanged { old: gone.remove(at).1, new: version, name },
            None => Fact::PackageNew { name, version },
        };
        seen.push(Seen { fact, place });
    }
    seen.extend(gone.into_iter().map(|(name, _, place)| Seen { fact: Fact::PackageGone { name }, place }));
    seen
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::change::parse;

    fn facts(diff: &str) -> Vec<FileFacts> {
        let files = parse(diff);
        read_all(&files.iter().collect::<Vec<_>>())
    }

    #[test]
    fn sorts_files() {
        assert_eq!(sort("crates/a/tests/b.rs"), Sort::Test);
        assert_eq!(sort("db/migrations/001.sql"), Sort::Migration);
        assert_eq!(sort("web/tsconfig.json"), Sort::Settings);
        assert_eq!(sort("bun.lock"), Sort::Lock);
        assert_eq!(sort("src/contest.ts"), Sort::Code);
        assert_eq!(area("packages/core/src/session/run.ts", Sort::Code), "packages/core/src/session");
        assert_eq!(area("crates/client/build.rs", Sort::Code), "crates/client");
    }

    #[test]
    fn spacing_and_wrapping_are_not_changes() {
        let found = facts(
            "--- a/a.ts\n+++ b/a.ts\n@@ -1,1 +1,3 @@\n-export function a(b: C, d: E) {\n+export function a(\n+  b: C, d: E\n+) {\n",
        );
        assert!(found[0].spacing && found[0].seen.is_empty());
        let found = facts(
            "--- a/a.ts\n+++ b/a.ts\n@@ -1,1 +1,4 @@\n-export function a(b: C, d: E) {\n+export function a(\n+  b: C,\n+  d: E,\n+) {\n",
        );
        assert!(!found[0].spacing && found[0].seen.is_empty(), "{found:?}");
    }

    #[test]
    fn a_gone_line_points_at_what_stands_there_now() {
        let found = facts("--- a/a.ts\n+++ b/a.ts\n@@ -4,3 +4,1 @@\n x;\n-export const a = 1;\n-y;\n");
        assert_eq!(found[0].seen.len(), 1);
        assert_eq!(found[0].seen[0].place, Place { path: "a.ts".into(), line: Some(5), was: Some(5) });
    }

    #[test]
    fn secrets_are_not_repeated() {
        let found = facts(
            "--- a/a.ts\n+++ b/a.ts\n@@ -1,2 +1,2 @@\n-const API_KEY = \"a\";\n-const LIMIT = 1;\n+const API_KEY = \"b\";\n+const LIMIT = 2;\n",
        );
        let constants: Vec<_> = found[0].seen.iter().map(|seen| &seen.fact).collect();
        assert_eq!(
            constants,
            [
                &Fact::Constant { name: "API_KEY".into(), values: None },
                &Fact::Constant { name: "LIMIT".into(), values: Some(("1".into(), "2".into())) },
            ]
        );
    }

    #[test]
    fn reads_packages_and_leaves_scripts_out() {
        let found = facts(
            "--- a/package.json\n+++ b/package.json\n@@ -1,6 +1,6 @@\n   \"scripts\": {\n-    \"test\": \"1\"\n+    \"test\": \"2\"\n   },\n   \"dependencies\": {\n-    \"a\": \"1.0.0\"\n+    \"a\": \"2.0.0\"\n   }\n",
        );
        assert_eq!(found[0].seen.len(), 1);
        assert!(matches!(&found[0].seen[0].fact, Fact::PackageChanged { name, .. } if name == "a"));
        let found = facts(
            "--- a/x/Cargo.toml\n+++ b/x/Cargo.toml\n@@ -8,2 +8,4 @@ [dependencies]\n serde = \"1\"\n+rand = { version = \"0.9\", features = [\"std\"] }\n+log.workspace = true\n",
        );
        let names: Vec<_> = found[0].seen.iter().map(|seen| &seen.fact).collect();
        assert_eq!(names, [&Fact::PackageNew { name: "rand".into(), version: "0.9".into() }]);
    }
}
