//! Which files of a repository import the changed ones.

use std::collections::{HashMap, HashSet};

use super::source::{self, Import, Language};
use crate::git::Git;

/// How much of a large repository is read, starting with the files nearest to the change.
#[derive(Clone, Copy, Debug)]
pub struct Limits {
    pub files: usize,
    pub bytes: usize,
}

impl Default for Limits {
    fn default() -> Self {
        Self { files: 12_000, bytes: 96 * 1024 * 1024 }
    }
}

/// A single file larger than this is generated or data, whatever its name says.
const LARGEST_FILE: usize = 1024 * 1024;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Scan {
    /// Files whose imports were read, and files that could import something but were left out.
    pub read: usize,
    pub left_out: usize,
}

/// A changed file, as something others may import.
pub struct Target<'a> {
    pub path: &'a str,
    pub old_path: Option<&'a str>,
    pub deleted: bool,
    /// The content after the change, or before it for a deleted file.
    pub text: Option<&'a str>,
    /// Top-level names, for the languages that import without naming a file.
    pub names: HashSet<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct User {
    pub path: String,
    /// What it imports by name. Empty when it takes the whole file or its names are unknown.
    pub names: Vec<String>,
    pub changed: bool,
    pub test: bool,
    /// It was deleted in this change, so it no longer counts.
    pub deleted: bool,
    /// It still imports the name this file had before it moved.
    pub old_name: bool,
}

/// The files that import each target, in the order of the targets.
pub fn users(git: &Git, targets: &[Target], limits: Limits) -> Result<(Vec<Vec<User>>, Scan), String> {
    let files = git.files()?;
    let repository = Repository::new(git, &files, targets);
    let index: HashMap<&str, usize> =
        targets.iter().enumerate().filter(|(_, target)| !target.deleted).map(|(ix, t)| (t.path, ix)).collect();
    let mut found: Vec<Vec<User>> = targets.iter().map(|_| Vec::new()).collect();
    let mut scan = Scan::default();

    for target in targets {
        let (Some(text), Some(language)) = (target.text, Language::of(target.path)) else { continue };
        repository.collect(target.path, text, language, target.deleted, &mut found);
        scan.read += 1;
    }
    let mut others: Vec<(usize, &str, Language)> = files
        .iter()
        .filter(|path| index.get(path.as_str()).is_none_or(|&ix| targets[ix].text.is_none()))
        .filter_map(|path| Some((distance(path, targets), path.as_str(), Language::of(path)?)))
        .collect();
    others.sort_by_key(|(distance, path, _)| (*distance, *path));
    let mut left = limits.bytes;
    for (at, (_, path, language)) in others.iter().enumerate() {
        if at >= limits.files || left == 0 {
            scan.left_out += others.len() - at;
            break;
        }
        let small = std::fs::metadata(git.root.join(path)).is_ok_and(|file| file.len() as usize <= LARGEST_FILE);
        let Ok(text) = (if small { git.file(None, path) } else { Err(String::new()) }) else {
            scan.left_out += 1;
            continue;
        };
        left = left.saturating_sub(text.len());
        repository.collect(path, &text, *language, false, &mut found);
        scan.read += 1;
    }
    for users in &mut found {
        users.sort_by(|a, b| a.path.cmp(&b.path));
    }
    Ok((found, scan))
}

/// How many folders lie between a file and the nearest changed one.
fn distance(path: &str, targets: &[Target]) -> usize {
    let near = |other: &str| {
        let shared = path.split('/').zip(other.split('/')).take_while(|(a, b)| a == b).count();
        path.split('/').count() + other.split('/').count() - 2 * shared
    };
    // With very many changed files, being near one of them says little.
    targets.iter().take(400).map(|target| near(target.path)).min().unwrap_or(0)
}

struct Repository<'a> {
    targets: &'a [Target<'a>],
    live: HashSet<&'a str>,
    /// Paths that are gone since the change, and which target they were.
    gone: HashMap<&'a str, usize>,
    changed: HashMap<&'a str, usize>,
    /// Names and folders of the packages, crates and modules in the repository.
    packages: Vec<(String, String)>,
    crates: Vec<(String, String)>,
    modules: Vec<(String, String)>,
}

fn join(folder: &str, rest: &str) -> String {
    let mut parts: Vec<&str> = folder.split('/').filter(|part| !part.is_empty()).collect();
    for part in rest.split('/') {
        match part {
            "" | "." => {}
            ".." => drop(parts.pop()),
            part => parts.push(part),
        }
    }
    parts.join("/")
}

fn folder(path: &str) -> &str {
    path.rsplit_once('/').map_or("", |(folder, _)| folder)
}

/// A folder and every folder above it, the root last.
fn upward(path: &str) -> impl Iterator<Item = &str> {
    std::iter::successors(Some(path), |path| (!path.is_empty()).then(|| folder(path)))
}

impl<'a> Repository<'a> {
    fn new(git: &Git, files: &'a [String], targets: &'a [Target<'a>]) -> Self {
        let live: HashSet<&str> = files.iter().map(String::as_str).collect();
        let (mut changed, mut gone) = (HashMap::new(), HashMap::new());
        for (ix, target) in targets.iter().enumerate() {
            changed.insert(target.path, ix);
            if target.deleted {
                gone.insert(target.path, ix);
            }
            if let Some(old) = target.old_path.filter(|old| !live.contains(old)) {
                gone.insert(old, ix);
            }
        }
        let named = |file: &str, name: fn(&str) -> Option<String>| -> Vec<(String, String)> {
            files
                .iter()
                .filter(|path| path.rsplit('/').next() == Some(file))
                .take(500)
                .filter_map(|path| Some((name(&git.file(None, path).ok()?)?, folder(path).to_owned())))
                .collect()
        };
        Self {
            targets,
            live,
            gone,
            changed,
            packages: named("package.json", |text| {
                let value: serde_json::Value = serde_json::from_str(text).ok()?;
                Some(value.get("name")?.as_str()?.to_owned())
            }),
            crates: named("Cargo.toml", |text| {
                let package = text.split("[package]").nth(1)?;
                let line = package.lines().take_while(|line| !line.starts_with('[')).find(|l| l.starts_with("name"))?;
                Some(line.split('"').nth(1)?.replace('-', "_"))
            }),
            modules: named("go.mod", |text| {
                text.lines().find_map(|line| Some(line.strip_prefix("module ")?.trim().to_owned()))
            }),
        }
    }

    /// Adds `path` to the users of every changed file that `text` imports.
    fn collect(&self, path: &str, text: &str, language: Language, deleted: bool, found: &mut [Vec<User>]) {
        let mut add = |ix: usize, old_name: bool, name: Option<&str>| {
            if self.targets[ix].path == path {
                return;
            }
            let users = &mut found[ix];
            if users.last().is_none_or(|user| user.path != path) {
                users.push(User {
                    path: path.to_owned(),
                    names: Vec::new(),
                    changed: self.changed.contains_key(path),
                    test: super::is_test(path),
                    deleted,
                    old_name,
                });
            }
            let Some(user) = users.last_mut() else { return };
            if let Some(name) = name.filter(|name| !user.names.iter().any(|known| known == name)) {
                user.names.push(name.to_owned());
            }
        };
        for import in source::imports(text, language) {
            if let Import::Go { package, names } = &import {
                for (ix, target) in self.targets.iter().enumerate() {
                    if self.go_folder(package).as_deref() == Some(folder(target.path)) {
                        for name in names.iter().filter(|name| target.names.contains(*name)) {
                            add(ix, false, Some(name));
                        }
                    }
                }
                continue;
            }
            for choices in self.choices(path, &import) {
                let hit = choices.iter().find(|(file, _)| self.live.contains(file.as_str()));
                let hit = hit.or_else(|| choices.iter().find(|(file, _)| self.gone.contains_key(file.as_str())));
                let Some((file, names)) = hit else { continue };
                let old = self.gone.get(file.as_str()).filter(|_| !self.live.contains(file.as_str()));
                let Some(&ix) = old.or_else(|| self.changed.get(file.as_str())) else { continue };
                let moved = old.is_some() && !self.targets[ix].deleted;
                add(ix, moved, None);
                names.iter().for_each(|name| add(ix, moved, Some(name)));
            }
        }
        if language == Language::Go {
            // Files of one Go package see each other without an import.
            let beside: Vec<usize> = self
                .targets
                .iter()
                .enumerate()
                .filter(|(_, target)| target.path.ends_with(".go") && folder(target.path) == folder(path))
                .map(|(ix, _)| ix)
                .collect();
            if beside.is_empty() {
                return;
            }
            let tokens = source::tokens(text, language);
            for (at, token) in tokens.iter().enumerate() {
                let source::Token::Word(word) = token else { continue };
                if at > 0 && tokens[at - 1] == source::Token::Mark(b'.') {
                    continue;
                }
                for &ix in beside.iter().filter(|&&ix| self.targets[ix].names.contains(*word)) {
                    add(ix, false, Some(word));
                }
            }
        }
    }

    fn go_folder(&self, package: &str) -> Option<String> {
        self.modules.iter().find_map(|(module, root)| {
            let rest = package.strip_prefix(module.as_str())?;
            (rest.is_empty() || rest.starts_with('/')).then(|| join(root, rest))
        })
    }

    /// For each thing an import names, the files it could mean, best first.
    fn choices(&self, from: &str, import: &Import) -> Vec<Vec<(String, Vec<String>)>> {
        match import {
            Import::Script { from: spec, names } => {
                let spec = spec.split(['?', '#']).next().filter(|spec| !spec.is_empty()).unwrap_or(spec);
                let paths = if spec.starts_with('.') {
                    script_files(&join(folder(from), spec))
                } else if let Some(rest) = spec.strip_prefix("@/").or_else(|| spec.strip_prefix("~/")) {
                    // The usual meaning of these: the source folder of the package the file is in.
                    upward(folder(from))
                        .flat_map(|up| [join(&format!("{up}/src"), rest), join(up, rest)])
                        .flat_map(|path| script_files(&path))
                        .collect()
                } else {
                    self.package_files(spec)
                };
                vec![paths.into_iter().map(|path| (path, names.clone())).collect()]
            }
            Import::Rust(path) => vec![self.rust_files(from, path)],
            Import::Python { dots, module, name } => {
                let module = module.join("/");
                let roots: Vec<String> = if *dots > 0 {
                    vec![upward(folder(from)).nth(dots - 1).unwrap_or("").to_owned()]
                } else {
                    upward(folder(from)).flat_map(|up| [up.to_owned(), join(up, "src")]).collect()
                };
                let names: Vec<String> = name.iter().cloned().collect();
                let mut found = Vec::new();
                for base in roots.iter().map(|root| join(root, &module)) {
                    if let Some(name) = name {
                        found.push((join(&base, &format!("{name}.py")), Vec::new()));
                        found.push((join(&base, &format!("{name}/__init__.py")), Vec::new()));
                    }
                    if !module.is_empty() {
                        found.push((format!("{base}.py"), names.clone()));
                    }
                    found.push((join(&base, "__init__.py"), names.clone()));
                }
                vec![found]
            }
            Import::Go { .. } => Vec::new(),
        }
    }

    /// `@scope/name/part` of a package that lives in this repository.
    fn package_files(&self, spec: &str) -> Vec<String> {
        let package = self
            .packages
            .iter()
            .filter(|(name, _)| spec.strip_prefix(name.as_str()).is_some_and(|r| r.is_empty() || r.starts_with('/')))
            .max_by_key(|(name, _)| name.len());
        let Some((name, root)) = package else { return Vec::new() };
        let rest = &spec[name.len()..];
        [join(&format!("{root}/src"), rest), join(root, rest)].iter().flat_map(|path| script_files(path)).collect()
    }

    fn rust_files(&self, from: &str, path: &[String]) -> Vec<(String, Vec<String>)> {
        let Some(first) = path.first() else { return Vec::new() };
        let external = self.crates.iter().find(|(name, _)| name == first);
        let (root, inside, rest) = match first.as_str() {
            "crate" | "self" | "super" => {
                // The folder that holds `lib.rs` or `main.rs`, or the test or example itself.
                let root = upward(folder(from)).find(|up| {
                    ["lib.rs", "main.rs"].iter().any(|name| {
                        let entry = join(up, name);
                        self.live.contains(entry.as_str()) || self.gone.contains_key(entry.as_str())
                    })
                });
                let Some(root) = root else { return Vec::new() };
                let own = from[root.len()..].trim_start_matches('/').trim_end_matches(".rs");
                let mut module: Vec<&str> = own.split('/').collect();
                if matches!(module.last(), Some(&("mod" | "lib" | "main"))) {
                    module.pop();
                }
                let ups = path.iter().take_while(|part| *part == "super").count();
                let skip = ups.max(1);
                if first == "crate" {
                    module.clear();
                }
                module.truncate(module.len().saturating_sub(ups));
                (root.to_owned(), module, &path[skip..])
            }
            _ => {
                let Some((_, root)) = external else { return Vec::new() };
                (join(root, "src"), Vec::new(), &path[1..])
            }
        };
        let full: Vec<&str> = inside.iter().copied().chain(rest.iter().map(String::as_str)).collect();
        let mut found = Vec::new();
        for take in (0..=full.len()).rev() {
            let names: Vec<String> = full.get(take).map(|name| (*name).to_owned()).into_iter().collect();
            let module = join(&root, &full[..take].join("/"));
            if take > 0 {
                found.push((format!("{module}.rs"), names.clone()));
                found.push((join(&module, "mod.rs"), names));
            } else {
                found.push((join(&root, "lib.rs"), names.clone()));
                found.push((join(&root, "main.rs"), names));
            }
        }
        found
    }
}

/// The files `./x` can mean, the exact name first.
fn script_files(path: &str) -> Vec<String> {
    const ENDINGS: [&str; 6] = [".ts", ".tsx", ".js", ".jsx", ".mts", ".mjs"];
    let mut found = vec![path.to_owned()];
    // TypeScript is imported under the name of the JavaScript it becomes.
    for (written, meant) in [(".js", ".ts"), (".js", ".tsx"), (".jsx", ".tsx"), (".mjs", ".mts"), (".cjs", ".cts")] {
        if let Some(stem) = path.strip_suffix(written) {
            found.push(format!("{stem}{meant}"));
        }
    }
    found.extend(ENDINGS.iter().map(|ending| format!("{path}{ending}")));
    found.extend(ENDINGS.iter().map(|ending| join(path, &format!("index{ending}"))));
    found
}
