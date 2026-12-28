//! Loose ends outside the code: package lists, environment variables, documentation.

use std::collections::{BTreeMap, BTreeSet, HashSet};

use serde_json::Value;

use super::lex::{Code, Lang, is_word, words};
use super::tree::{Class, dir, name, stem, test};
use super::{Check, Kind, Place, Source, line_at, place};
use crate::change::FileStatus;

/// Set by systems, shells and build tools, so nobody documents them.
const COMMON: &[&str] = &[
    "NODE_ENV",
    "HOME",
    "PATH",
    "CI",
    "PWD",
    "TMPDIR",
    "TEMP",
    "TMP",
    "USER",
    "USERNAME",
    "SHELL",
    "TERM",
    "DEV",
    "PROD",
    "MODE",
    "BASE_URL",
    "SSR",
    "OUT_DIR",
    "RUST_LOG",
    "TZ",
    "LANG",
    "LC_ALL",
    "NO_COLOR",
    "FORCE_COLOR",
    "APPDATA",
    "LOCALAPPDATA",
    "USERPROFILE",
    "DISPLAY",
    "EDITOR",
    "VISUAL",
    "COLORTERM",
    "HOSTNAME",
    "PYTHONPATH",
    "VITEST",
];

/// Packages that work without an import: tools, plugins, types, and drivers a library loads itself.
const QUIET: &[&str] = &[
    "eslint",
    "prettier",
    "plugin",
    "preset",
    "types",
    "loader",
    "cli",
    "typescript",
    "husky",
    "lint",
    "jest",
    "vitest",
    "config",
    "babel",
    "postcss",
    "autoprefixer",
    "tailwindcss",
    "polyfill",
    "webpack",
    "rollup",
    "vite",
    "esbuild",
    "turbo",
    "nx",
    "changesets",
    "biome",
    "playwright",
    "cypress",
    "storybook",
    "nodemon",
    "tsx",
    "node",
    "bun",
    "concurrently",
    "rimraf",
    "wrangler",
    "prisma",
    "adapter",
    "sass",
    "less",
];
const QUIET_NAMES: &[&str] =
    &["react-dom", "tslib", "sharp", "pino-pretty", "core-js", "encoding", "bufferutil", "pg", "mysql2", "sqlite3"];

impl<'a> Check<'a> {
    pub(super) fn packages(&mut self) {
        let mut found = Vec::new();
        for changed in &self.changed {
            let path = changed.change.path.as_str();
            let Some(ix) = self.tree.find(path) else { continue };
            let text = self.tree.files[ix].text.as_str();
            if test(path) {
                continue;
            }
            let old = changed.old_text;
            match name(path) {
                "package.json" => {
                    let Ok(now) = serde_json::from_str::<Value>(text) else { continue };
                    let before = serde_json::from_str::<Value>(old).unwrap_or_default();
                    let (now, before, rest) = (dependencies(&now), dependencies(&before), without(&now));
                    for package in now.difference(&before) {
                        let quiet = QUIET_NAMES.contains(&package.as_str())
                            || package.split(['/', '-', '@', '.']).any(|part| QUIET.contains(&part));
                        if quiet
                            || rest.contains(package.as_str())
                            || self.imports(package).is_some()
                            || self.speaks(package, path)
                        {
                            continue;
                        }
                        let line = line_with(text, &format!("\"{package}\""));
                        let says = format!("{package} was added to {path}, but no file imports it.");
                        found.push((Kind::Package, says, vec![place(path, text, line)], Some(package.clone())));
                    }
                    for package in before.difference(&now) {
                        let elsewhere = self.tree.files.iter().any(|file| {
                            name(&file.path) == "package.json"
                                && serde_json::from_str::<Value>(&file.text).is_ok_and(|value| {
                                    dependencies(&value).contains(package)
                                        || value.get("name").and_then(Value::as_str) == Some(package)
                                })
                        });
                        let Some((at, tok)) = self.imports(package).filter(|_| !elsewhere) else { continue };
                        let user = self.sources[at].path;
                        let says = format!("{package} was removed from {path}, but {user} still imports it.");
                        found.push((Kind::Gone, says, vec![self.place(at, tok)], None));
                    }
                }
                "Cargo.toml" => {
                    let before = crates(old);
                    for (package, line) in crates(text).into_iter().filter(|(package, _)| !before.contains_key(package))
                    {
                        let ident = package.replace('-', "_");
                        let home = dir(path);
                        let used = self
                            .sources
                            .iter()
                            .filter(|source| source.lang == Lang::Rust && source.path.starts_with(home))
                            .any(|source| source.code.has(0..source.code.toks.len(), &ident));
                        let named =
                            self.tree.files.iter().filter(|file| name(&file.path) == "Cargo.toml").any(|file| {
                                let own = file.path == path;
                                file.text.match_indices(package.as_str()).count() > usize::from(own)
                            });
                        let linked =
                            package.ends_with("-sys") || package.starts_with("openssl") || package == "getrandom";
                        if used || named || linked {
                            continue;
                        }
                        let says = format!("{package} was added to {path}, but no Rust file names it.");
                        found.push((Kind::Package, says, vec![place(path, text, line)], Some(ident)));
                    }
                }
                _ => {}
            }
        }
        for (kind, text, places, absent) in found {
            self.add(kind, text, places, absent.as_deref());
        }
    }

    /// The first import of a package or of something inside it.
    fn imports(&self, package: &str) -> Option<(usize, usize)> {
        self.sources.iter().enumerate().find_map(|(at, source)| {
            let of =
                |spec: &str| spec.strip_prefix(package).is_some_and(|rest| rest.is_empty() || rest.starts_with('/'));
            source.script.imports.iter().find(|import| of(&import.spec)).map(|import| (at, import.tok))
        })
    }

    /// Whether a string in the code or a settings file names a package.
    fn speaks(&self, package: &str, list: &str) -> bool {
        self.tree.files.iter().filter(|file| file.class != Class::Doc && file.path != list).any(|file| {
            let bytes = file.text.as_bytes();
            name(&file.path) != "package.json"
                && file.text.match_indices(package).any(|(at, _)| {
                    let glued = |byte: Option<&u8>| byte.is_some_and(|&byte| is_word(byte) || byte == b'-');
                    !glued(at.checked_sub(1).and_then(|at| bytes.get(at))) && !glued(bytes.get(at + package.len()))
                })
        })
    }

    pub(super) fn settings(&mut self) {
        let mut found = Vec::new();
        let mut before: HashSet<&str> = HashSet::new();
        let changed: HashSet<usize> = self.changed.iter().filter_map(|changed| changed.source).collect();
        for (_, source) in self.sources.iter().enumerate().filter(|(at, _)| !changed.contains(at)) {
            before.extend(variables(source).into_iter().map(|(name, _)| name));
        }
        let old: Vec<(&str, usize)> = self
            .changed
            .iter()
            .enumerate()
            .filter_map(|(ix, changed)| Some((ix, changed.old.as_ref()?)))
            .flat_map(|(ix, old)| variables(old).into_iter().map(move |(name, _)| (name, ix)))
            .collect();
        let known: HashSet<&str> = before.iter().copied().chain(old.iter().map(|(name, _)| *name)).collect();
        let mut new: BTreeMap<&str, Vec<Place>> = BTreeMap::new();
        for changed in &self.changed {
            let Some(at) = changed.source.filter(|_| !test(&changed.change.path)) else { continue };
            for (name, tok) in variables(&self.sources[at]) {
                if !known.contains(name) && !common(name) && self.added(at, tok) {
                    new.entry(name).or_default().push(self.place(at, tok));
                }
            }
        }
        for (name, places) in new {
            let told =
                self.tree.files.iter().any(|file| {
                    !matches!(file.class, Class::Code(_)) && words(&file.text).any(|(_, word)| word == name)
                });
            if !told {
                let path = places[0].path.clone();
                found.push((
                    Kind::Setting,
                    format!("{path} reads {name}, but no README or .env.example names it."),
                    places,
                    name.to_owned(),
                ));
            }
        }
        for changed in &self.changed {
            let path = changed.change.path.as_str();
            let Some(ix) = self.tree.find(path).filter(|_| name(path).starts_with(".env")) else { continue };
            let text = self.tree.files[ix].text.as_str();
            for (number, line) in (1u32..).zip(text.lines()) {
                let Some((key, _)) = line.trim_start_matches("export ").split_once('=') else { continue };
                let key = key.trim();
                let implicit = ["AWS_", "AUTH_", "NEXTAUTH_", "SENTRY_", "OTEL_", "NODE_", "POSTGRES_", "MYSQL_"];
                let plain = !key.is_empty() && key.bytes().all(is_word);
                if !plain
                    || !changed.added.contains(&number)
                    || common(key)
                    || implicit.iter().any(|start| key.starts_with(start))
                {
                    continue;
                }
                if words(changed.old_text).any(|(_, word)| word == key)
                    || self.uses_word(key, |path| !name(path).starts_with(".env"))
                {
                    continue;
                }
                let says = format!("{key} was added to {path}, but nothing reads it.");
                found.push((Kind::Setting, says, vec![place(path, text, number)], key.to_owned()));
            }
        }
        let gone: BTreeSet<&str> = old.iter().map(|(name, _)| *name).filter(|name| !common(name)).collect();
        for key in gone {
            if self.uses_word(key, |path| !name(path).starts_with(".env")) {
                continue;
            }
            let places = self.tell(key, |file, _| file.class == Class::Doc || name(&file.path).starts_with(".env"));
            if let Some(first) = places.first() {
                let says = format!("{} still lists {key}, but nothing reads it any more.", first.path);
                found.push((Kind::Setting, says, places, key.to_owned()));
            }
        }
        for (kind, text, places, absent) in found {
            self.add(kind, text, places, Some(&absent));
        }
    }

    /// Whether a word stands in the code or the settings files.
    fn uses_word(&self, wanted: &str, counts: impl Fn(&str) -> bool) -> bool {
        self.tree
            .files
            .iter()
            .filter(|file| file.class != Class::Doc && counts(&file.path))
            .any(|file| file.text.contains(wanted) && words(&file.text).any(|(_, word)| word == wanted))
    }

    /// Lines that hold a word, in files that count, except lines this change wrote.
    fn tell(&self, wanted: &str, counts: impl Fn(&super::tree::File, &str) -> bool) -> Vec<Place> {
        let mut places = Vec::new();
        for file in self.tree.files.iter().filter(|file| file.text.contains(wanted)) {
            let fresh =
                self.changed.iter().find(|changed| changed.change.path == file.path).map(|changed| &changed.added);
            for (number, line) in (1u32..).zip(file.text.lines()) {
                let holds = line.match_indices(wanted).any(|(at, _)| {
                    let bytes = line.as_bytes();
                    let glued = |byte: Option<&u8>| byte.is_some_and(|&byte| is_word(byte) || byte == b'-');
                    !glued(at.checked_sub(1).and_then(|at| bytes.get(at))) && !glued(bytes.get(at + wanted.len()))
                });
                if holds && counts(file, line) && !fresh.is_some_and(|added| added.contains(&number)) {
                    places.push(Place { path: file.path.clone(), line: number, text: line.trim().to_owned() });
                }
            }
        }
        places
    }

    pub(super) fn docs(&mut self) {
        let mut found = Vec::new();
        let guide = |file: &super::tree::File| file.class == Class::Doc && !past(&file.path);
        for path in &self.removed {
            let base = name(path);
            let twin = self.tree.paths.iter().any(|known| name(known) == base);
            let wanted = if twin || base.starts_with("index.") || base.starts_with("mod.") { *path } else { base };
            let places = self.tell(wanted, |file, _| guide(file));
            let Some(first) = places.first() else { continue };
            let to = self.changed.iter().find(|changed| changed.change.old_path.as_deref() == Some(path));
            let says = match to.filter(|changed| changed.change.status == FileStatus::Renamed) {
                Some(changed) => {
                    format!("{} still names {wanted}, which moved to {}.", first.path, changed.change.path)
                }
                None => format!("{} still names {wanted}, which this change removed.", first.path),
            };
            found.push((says, places));
        }
        let gone: BTreeMap<&str, &str> = self
            .changed
            .iter()
            .filter_map(|changed| changed.old.as_ref())
            .filter(|old| !test(old.path))
            .flat_map(|old| old.offers().into_iter().map(|name| (name, old.path)))
            // Only names nobody would write in a sentence.
            .filter(|(name, _)| name.contains('_') || name.chars().skip(1).any(char::is_uppercase))
            .collect();
        for (name, path) in gone {
            if self.uses_word(name, |_| true) {
                continue;
            }
            let places = self.tell(name, |file, _| guide(file));
            let Some(first) = places.first() else { continue };
            found.push((format!("{} still names {name}, which is gone from {path}.", first.path), places));
        }
        for changed in &self.changed {
            let (Some(at), Some(old)) = (changed.source, &changed.old) else { continue };
            let source = &self.sources[at];
            let before = durations(&old.code);
            for (key, (now, tok)) in durations(&source.code) {
                let Some(&(then, _)) = before.get(key).filter(|(then, _)| *then != now) else { continue };
                let (Some(was), Some(is)) = (span(then), span(now)) else { continue };
                let subjects: Vec<String> = words(stem(source.path))
                    .chain(words(name(dir(source.path))))
                    .map(|(_, word)| word.to_lowercase())
                    .filter(|word| word.len() > 3)
                    .collect();
                for file in self.tree.files.iter().filter(|file| guide(file)) {
                    let line = (1u32..).zip(file.text.lines()).find(|(_, line)| {
                        let line = line.to_lowercase();
                        subjects.iter().any(|word| line.contains(word.as_str()))
                            && phrase(&line, was).is_some()
                            && phrase(&line, is).is_none()
                    });
                    let Some((number, line)) = line else { continue };
                    let quote = phrase(&line.to_lowercase(), was).unwrap_or_default();
                    let says =
                        format!("{} says \"{quote}\", but {key} went from {} to {}.", file.path, count(was), count(is));
                    let places = vec![
                        Place { path: file.path.clone(), line: number, text: line.trim().to_owned() },
                        self.place(at, tok),
                    ];
                    found.push((says, places));
                }
            }
        }
        for (text, places) in found {
            self.add(Kind::Docs, text, places, None);
        }
    }
}

fn common(name: &str) -> bool {
    COMMON.contains(&name)
        || ["CARGO_", "XDG_", "npm_", "GITHUB_"].iter().any(|start| name.starts_with(start))
        || !name.bytes().any(|byte| byte.is_ascii_uppercase())
}

/// Files that tell what was, so old names belong there.
fn past(path: &str) -> bool {
    let lower = path.to_lowercase();
    ["changelog", "changes", "history", "release", "migrat", "upgrad", "adr", "archive", "decision", "news"]
        .iter()
        .any(|word| lower.contains(word))
}

const LISTS: [&str; 4] = ["dependencies", "devDependencies", "optionalDependencies", "peerDependencies"];

fn dependencies(package: &Value) -> BTreeSet<String> {
    // Peers are asked of the one who installs, so they need no import here.
    LISTS[..3].iter().filter_map(|list| package.get(list)?.as_object()).flat_map(|list| list.keys().cloned()).collect()
}

/// Everything else a `package.json` says: scripts, tool settings.
fn without(package: &Value) -> String {
    let mut package = package.clone();
    if let Some(object) = package.as_object_mut() {
        for list in LISTS {
            object.remove(list);
        }
    }
    package.to_string()
}

fn line_with(text: &str, wanted: &str) -> u32 {
    let list = text.find("ependencies\"").unwrap_or(0);
    line_at(text, text[list..].find(wanted).map_or(0, |at| at + list))
}

/// The crates a `Cargo.toml` asks for, with their line.
fn crates(text: &str) -> BTreeMap<String, u32> {
    let mut found = BTreeMap::new();
    let mut inside = false;
    for (number, line) in (1u32..).zip(text.lines()) {
        let line = line.trim();
        if let Some(section) = line.strip_prefix('[').and_then(|line| line.split(']').next()) {
            let (list, package) = section.rsplit_once('.').unwrap_or((section, ""));
            inside = section.ends_with("dependencies");
            if !inside && list.ends_with("dependencies") {
                found.insert(package.trim_matches('"').to_owned(), number);
            }
            continue;
        }
        if let Some((key, _)) = line.split_once('=').filter(|_| inside && !line.starts_with('#')) {
            let key = key.trim().split('.').next().unwrap_or_default().trim_matches('"');
            found.insert(key.to_owned(), number);
        }
    }
    found
}

/// Environment variables a file reads.
fn variables<'s>(source: &'s Source) -> Vec<(&'s str, usize)> {
    let code: &'s Code = &source.code;
    let mut found = Vec::new();
    for tok in 0..code.toks.len() {
        let Some(word) = code.word(tok) else { continue };
        match source.lang {
            Lang::Script if word == "env" && code.before(tok, ".") => {
                let from = tok.checked_sub(2).and_then(|ix| code.word(ix));
                if !matches!(from, Some("process" | "meta" | "Bun" | "Deno")) {
                    continue;
                }
                let at = tok + 2;
                if code.is(tok + 1, "[") || code.is(tok + 1, ".") && code.is(at, "get") && code.is(at + 1, "(") {
                    let at = if code.is(tok + 1, "[") { at } else { at + 2 };
                    found.extend(code.string(at).map(|name| (name, at)));
                } else if code.is(tok + 1, ".") {
                    found.extend(code.word(at).map(|name| (name, at)));
                }
            }
            Lang::Rust
                if matches!(word, "var" | "var_os") && code.is(tok + 1, "(") && tok > 2 && code.is(tok - 3, "env") =>
            {
                found.extend(code.string(tok + 2).map(|name| (name, tok + 2)));
            }
            Lang::Rust if matches!(word, "env" | "option_env") && code.is(tok + 1, "!") => {
                found.extend(code.string(tok + 3).map(|name| (name, tok + 3)));
            }
            Lang::Python if word == "getenv" && code.is(tok + 1, "(") => {
                found.extend(code.string(tok + 2).map(|name| (name, tok + 2)));
            }
            Lang::Python if word == "environ" => {
                let at = if code.is(tok + 1, "[") { tok + 2 } else { tok + 4 };
                if code.is(tok + 1, "[") || code.is(tok + 2, "get") && code.is(tok + 3, "(") {
                    found.extend(code.string(at).map(|name| (name, at)));
                }
            }
            _ => {}
        }
    }
    found.retain(|(name, _)| !name.is_empty() && name.bytes().all(is_word));
    found
}

/// Constants written as a product of numbers, like `60 * 60 * 24`.
fn durations<'s>(code: &'s Code) -> BTreeMap<&'s str, (u64, usize)> {
    let mut found = BTreeMap::new();
    for tok in 0..code.toks.len() {
        let Some(name) =
            code.word(tok).filter(|name| name.len() > 3 && !name.bytes().any(|byte| byte.is_ascii_lowercase()))
        else {
            continue;
        };
        let Some(equals) = (tok + 1..tok + 6).find(|&ix| code.is(ix, "=")) else { continue };
        let mut ix = equals + 1;
        let mut total: Option<u64> = None;
        while let Some(number) = code.word(ix).and_then(|word| word.replace('_', "").parse::<u64>().ok()) {
            total = total.unwrap_or(1).checked_mul(number);
            if !code.is(ix + 1, "*") {
                break;
            }
            ix += 2;
        }
        let ends = code.is(ix + 1, ";") || code.starts_line(ix + 1);
        if let Some(total) = total.filter(|_| ends) {
            let millis = name.ends_with("MS") || name.ends_with("MILLIS");
            found.insert(name, (if millis { total / 1000 } else { total }, tok));
        }
    }
    found
}

#[derive(Clone, Copy, PartialEq)]
struct Span(u64, &'static str);

/// Whole days, hours or minutes.
fn span(seconds: u64) -> Option<Span> {
    let (size, unit) = [(86_400, "day"), (3_600, "hour"), (60, "minute")]
        .into_iter()
        .find(|(size, _)| seconds >= *size && seconds.is_multiple_of(*size))?;
    Some(Span(seconds / size, unit))
}

fn count(span: Span) -> String {
    let end = if span.0 == 1 { "" } else { "s" };
    format!("{} {}{end}", span.0, span.1)
}

/// How a text in lower case says a span, if it does.
fn phrase(text: &str, span: Span) -> Option<String> {
    const NUMBERS: [&str; 12] =
        ["one", "two", "three", "four", "five", "six", "seven", "eight", "nine", "ten", "eleven", "twelve"];
    let Span(amount, unit) = span;
    let end = if amount == 1 { "" } else { "s" };
    let mut ways = vec![format!("{amount} {unit}{end}"), format!("{amount}-{unit}")];
    ways.extend(NUMBERS.get(amount as usize - 1).map(|word| format!("{word} {unit}{end}")));
    match (amount, unit) {
        (1, "day") => ways.extend(["24 hours".to_owned(), "a day".to_owned()]),
        (1, "hour") => ways.extend(["60 minutes".to_owned(), "an hour".to_owned()]),
        (7, "day") => ways.extend(["one week".to_owned(), "1 week".to_owned(), "a week".to_owned()]),
        (30, "day") => ways.push("a month".to_owned()),
        _ => {}
    }
    ways.into_iter().find(|way| {
        text.match_indices(way.as_str()).any(|(at, _)| {
            let bytes = text.as_bytes();
            let glued = |byte: Option<&u8>| byte.is_some_and(|&byte| is_word(byte));
            !glued(at.checked_sub(1).and_then(|at| bytes.get(at))) && !glued(bytes.get(at + way.len()))
        })
    })
}
