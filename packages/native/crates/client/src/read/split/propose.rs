//! Which pieces belong together, from what can be seen in them: moved code, packages and their
//! first use, tests named after code, new names and folders. Every group says what it went by.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};

use super::{Need, Piece};
use crate::change::{ChangeLine, FileStatus, LineKind};

/// Past this many pieces or lines, shared names only decide the order, not the group.
const GROUP_PIECES: usize = 10;
const GROUP_LINES: usize = 500;
/// Fewer equal lines in a row than this are not called a move.
const MOVED: usize = 4;
/// More folders than this are joined by their parent folder.
const FOLDERS: usize = 8;

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Group {
    /// The first line of the commit message.
    pub title: String,
    /// What the pieces have in common, in one sentence. Not part of the commit.
    pub why: String,
    /// Positions in the plan's pieces.
    pub pieces: Vec<usize>,
}

/// Why two pieces were put together, best reason first.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum Link {
    Move { what: String, from: String, to: String },
    Removal { with: String, gone: String },
    Package { name: String, user: String },
    Name { source: String, user: String },
    Test { test: String, code: String },
    Folder,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum Order {
    Spacing,
    Move,
    Removal,
    Code,
    Package,
    Docs,
}

pub fn is_manifest(path: &str) -> bool {
    matches!(name(path), "package.json" | "Cargo.toml" | "pyproject.toml" | "requirements.txt" | "go.mod")
}

fn is_lock(path: &str) -> bool {
    matches!(
        name(path),
        "package-lock.json"
            | "npm-shrinkwrap.json"
            | "bun.lock"
            | "bun.lockb"
            | "yarn.lock"
            | "pnpm-lock.yaml"
            | "Cargo.lock"
            | "poetry.lock"
            | "uv.lock"
            | "go.sum"
    )
}

fn is_docs(path: &str) -> bool {
    let ending = name(path).rsplit_once('.').map_or("", |(_, ending)| ending);
    matches!(ending, "md" | "mdx" | "rst" | "adoc" | "txt") && !is_manifest(path)
}

fn is_test(path: &str) -> bool {
    let folder = path.split('/').rev().skip(1).any(|part| matches!(part, "test" | "tests" | "__tests__" | "spec"));
    folder || code_stem(path) != stem(path)
}

fn name(path: &str) -> &str {
    path.rsplit('/').next().unwrap_or(path)
}

fn folder(path: &str) -> &str {
    path.rsplit_once('/').map_or("", |(folder, _)| folder)
}

/// The file name without its last ending.
fn stem(path: &str) -> &str {
    let name = name(path);
    name.rsplit_once('.').map_or(name, |(stem, _)| stem).trim_start_matches('.')
}

/// The name of the code a test is named after: `session.test.ts` and `test_session.py` give `session`.
fn code_stem(path: &str) -> &str {
    let stem = stem(path);
    [".test", ".spec", "_test", "_spec", "-test", "-spec"]
        .iter()
        .find_map(|end| stem.strip_suffix(end))
        .or_else(|| stem.strip_prefix("test_"))
        .unwrap_or(stem)
}

fn words(text: &str) -> impl Iterator<Item = &str> {
    text.split(|c: char| !(c.is_alphanumeric() || c == '_' || c == '$')).filter(|word| !word.is_empty())
}

/// The name a line gives to something others can use.
fn defined(line: &str) -> Option<&str> {
    let text = line.trim_start();
    let shared = ["pub ", "pub(", "export "].iter().any(|start| text.starts_with(start));
    if text.len() != line.len() && !shared {
        return None;
    }
    let mut words = words(text);
    let kinds = [
        "function",
        "const",
        "let",
        "var",
        "class",
        "interface",
        "type",
        "enum",
        "fn",
        "struct",
        "trait",
        "def",
        "func",
        "static",
        "mod",
    ];
    let before = ["pub", "crate", "super", "export", "default", "async", "unsafe", "abstract", "declare"];
    let mut word = words.next()?;
    while before.contains(&word) {
        word = words.next()?;
    }
    if !kinds.contains(&word) {
        return None;
    }
    words.find(|word| !["fn", "mut", "enum", "function"].contains(word)).filter(|name| name.len() >= 4)
}

/// The packages an added line of a manifest asks for.
fn packages(path: &str, line: &str) -> Vec<String> {
    let text = line.trim().trim_end_matches(',');
    let one = |name: &str| vec![name.trim().trim_matches('"').to_owned()];
    match name(path) {
        "package.json" => {
            let Some((key, value)) = text.split_once("\":") else { return Vec::new() };
            let (key, value) = (key.trim_start_matches('"'), value.trim().trim_matches('"'));
            let version = value.starts_with(|c: char| c.is_ascii_digit() || "^~*><=".contains(c))
                || ["workspace:", "npm:", "git", "file:", "latest", "catalog:"]
                    .iter()
                    .any(|kind| value.starts_with(kind));
            if version && !matches!(key, "version" | "node" | "bun" | "npm") { one(key) } else { Vec::new() }
        }
        "requirements.txt" => {
            let end = text.find(|c: char| " =<>~!;[#".contains(c)).unwrap_or(text.len());
            if end == 0 { Vec::new() } else { one(&text[..end]) }
        }
        "go.mod" => text
            .trim_start_matches("require ")
            .split(' ')
            .next()
            .filter(|name| name.contains('.') && name.contains('/'))
            .map(one)
            .unwrap_or_default(),
        _ => {
            if let Some(entry) = text.strip_prefix('"') {
                let end = entry.find(|c: char| " =<>~!;[\"".contains(c)).unwrap_or(entry.len());
                return one(&entry[..end]);
            }
            let Some((key, value)) = text.split_once('=') else { return Vec::new() };
            let key = key.trim().trim_end_matches(".workspace");
            let value = value.trim();
            let version = value.starts_with('{')
                || value == "true"
                || value.trim_matches('"').starts_with(|c: char| c.is_ascii_digit() || "^~*><=".contains(c));
            let known = ["version", "edition", "rust-version", "python", "requires-python", "name"];
            if version && !known.contains(&key) && !key.contains(' ') { one(key) } else { Vec::new() }
        }
    }
}

/// Whether a line of code brings a package in.
fn imports(manifest: &str, package: &str, line: &str) -> bool {
    let line = line.trim();
    match name(manifest) {
        "package.json" | "go.mod" => ['"', '\''].iter().any(|quote| {
            line.match_indices(&format!("{quote}{package}")).any(|(at, found)| {
                line[at + found.len()..].starts_with([*quote, '/'])
                    && ["import", "require", "from", "\""].iter().any(|word| line.contains(word))
            })
        }),
        "Cargo.toml" => {
            let name = package.replace('-', "_");
            line.contains(&format!("{name}::")) || line.starts_with(&format!("use {name}"))
        }
        _ => {
            let name = package.replace('-', "_").to_lowercase();
            let line = line.to_lowercase();
            ["import ", "from "].iter().any(|word| {
                line.strip_prefix(word)
                    .and_then(|rest| rest.strip_prefix(name.as_str()))
                    .is_some_and(|rest| rest.is_empty() || rest.starts_with([' ', '.', ',']))
            })
        }
    }
}

fn of(piece: &Piece, kind: LineKind) -> impl Iterator<Item = &ChangeLine> {
    piece.lines.iter().filter(move |line| line.kind == kind)
}

struct Groups<'a> {
    pieces: &'a [Piece],
    parent: Vec<usize>,
    links: Vec<(usize, Link)>,
}

impl Groups<'_> {
    fn root(&self, mut ix: usize) -> usize {
        while self.parent[ix] != ix {
            ix = self.parent[ix];
        }
        ix
    }

    fn members(&self, ix: usize) -> Vec<usize> {
        let root = self.root(ix);
        (0..self.parent.len()).filter(|&other| self.root(other) == root).collect()
    }

    fn join(&mut self, a: usize, b: usize, link: Link) {
        let (left, right) = (self.root(a), self.root(b));
        self.parent[left.max(right)] = left.min(right);
        self.links.push((a, link));
    }

    /// Joins only while the group stays short enough to read at once.
    fn join_small(&mut self, a: usize, b: usize, link: Link) {
        if self.root(a) != self.root(b) {
            let both = [self.members(a), self.members(b)].concat();
            let lines: usize = both.iter().map(|&ix| self.pieces[ix].added + self.pieces[ix].removed).sum();
            if both.len() > GROUP_PIECES || lines > GROUP_LINES {
                return;
            }
        }
        self.join(a, b, link);
    }

    fn alone(&self, ix: usize) -> bool {
        !self.links.iter().any(|(at, _)| self.root(*at) == self.root(ix))
    }
}

pub fn propose(pieces: &[Piece], subjects: &str) -> (Vec<Group>, Vec<Need>) {
    let mut groups = Groups { pieces, parent: (0..pieces.len()).collect(), links: Vec::new() };
    let code: Vec<usize> = (0..pieces.len())
        .filter(|&ix| !pieces[ix].spacing && !is_docs(&pieces[ix].path) && !is_lock(&pieces[ix].path))
        .collect();
    let manifests: Vec<usize> = code.iter().copied().filter(|&ix| is_manifest(&pieces[ix].path)).collect();
    let code: Vec<usize> = code.into_iter().filter(|ix| !manifests.contains(ix)).collect();
    let tests: Vec<usize> = code.iter().copied().filter(|&ix| is_test(&pieces[ix].path)).collect();

    let mut needs = package_needs(&mut groups, &manifests, &code);
    moves(&mut groups, &code);
    removals(&mut groups, &code);
    needs.extend(name_needs(&mut groups, &code, &tests));
    folders(&mut groups, &code, &tests, &manifests);

    for &test in &tests {
        let stem = code_stem(&pieces[test].path);
        let named = |&&ix: &&usize| !tests.contains(&ix) && self::stem(&pieces[ix].path) == stem;
        let near = |ix: usize| {
            let end = |path: &str| name(folder(path)).to_owned();
            end(&pieces[ix].path) == end(&pieces[test].path)
        };
        let found: Vec<usize> = code.iter().filter(named).copied().collect();
        let Some(&best) = found.iter().find(|&&ix| near(ix)).or(found.first()) else { continue };
        let link = Link::Test { test: name(&pieces[test].path).to_owned(), code: name(&pieces[best].path).to_owned() };
        groups.join(test, best, link);
    }
    // One test file is easier to read in one commit.
    for pair in tests.windows(2) {
        if pieces[pair[0]].path == pieces[pair[1]].path && groups.alone(pair[1]) {
            groups.join(pair[0], pair[1], Link::Folder);
        }
    }

    let kinds: [fn(&Piece) -> bool; 2] = [|piece| piece.spacing, |piece| !piece.spacing && is_docs(&piece.path)];
    for kind in kinds {
        let same: Vec<usize> = (0..pieces.len()).filter(|&ix| kind(&pieces[ix])).collect();
        same.windows(2).for_each(|pair| groups.join(pair[0], pair[1], Link::Folder));
    }
    for ix in (0..pieces.len()).filter(|&ix| !pieces[ix].spacing && is_lock(&pieces[ix].path)) {
        let near = manifests.iter().find(|&&at| folder(&pieces[at].path) == folder(&pieces[ix].path));
        if let Some(&manifest) = near.or(manifests.first()) {
            groups.join(ix, manifest, Link::Folder);
        }
    }

    let style = Style::read(subjects);
    let mut roots: Vec<usize> = (0..pieces.len()).map(|ix| groups.root(ix)).collect();
    roots.sort_unstable();
    roots.dedup();
    let built: Vec<(Order, Group)> = roots
        .iter()
        .map(|&root| {
            let members = groups.members(root);
            let mut links: Vec<&Link> =
                groups.links.iter().filter(|(at, _)| groups.root(*at) == root).map(|(_, link)| link).collect();
            links.sort();
            links.dedup();
            describe(pieces, members, &links, &style)
        })
        .collect();
    (arrange(built, &needs), needs)
}

/// Each package goes with the code that first uses it. The rest stay by themselves.
fn package_needs(groups: &mut Groups, manifests: &[usize], code: &[usize]) -> Vec<Need> {
    let pieces = groups.pieces;
    let mut needs = Vec::new();
    for &manifest in manifests {
        let path = &pieces[manifest].path;
        for package in of(&pieces[manifest], LineKind::Added).flat_map(|line| packages(path, &line.text)) {
            let users: Vec<usize> = code
                .iter()
                .copied()
                .filter(|&ix| of(&pieces[ix], LineKind::Added).any(|line| imports(path, &package, &line.text)))
                .collect();
            for (nth, &user) in users.iter().enumerate() {
                if nth == 0 {
                    let file = name(&pieces[user].path).to_owned();
                    groups.join(manifest, user, Link::Package { name: package.clone(), user: file });
                }
                needs.push(Need { user, source: manifest, name: package.clone() });
            }
        }
    }
    needs
}

/// Lines that leave one place and arrive in another stay in one commit.
fn moves(groups: &mut Groups, code: &[usize]) {
    let pieces = groups.pieces;
    fn grams(lines: &[&str]) -> Vec<String> {
        lines
            .windows(3)
            .filter(|gram| gram.iter().map(|line| line.len()).sum::<usize>() > 12)
            .map(|gram| gram.join("\n"))
            .collect()
    }
    fn side(piece: &Piece, kind: LineKind) -> Vec<&str> {
        of(piece, kind).map(|line| line.text.trim()).filter(|line| !line.is_empty()).collect()
    }
    let mut arrived: HashMap<String, usize> = HashMap::new();
    for &ix in code {
        for gram in grams(&side(&pieces[ix], LineKind::Added)) {
            arrived.entry(gram).or_insert(ix);
        }
    }
    for &from in code {
        let gone = side(&pieces[from], LineKind::Removed);
        let mut shared: BTreeMap<usize, usize> = BTreeMap::new();
        for gram in grams(&gone) {
            if let Some(&to) = arrived.get(&gram).filter(|&&to| pieces[to].path != pieces[from].path) {
                *shared.entry(to).or_default() += 1;
            }
        }
        for (to, count) in shared.into_iter().filter(|(_, count)| count + 2 >= MOVED) {
            let there: HashSet<&str> = side(&pieces[to], LineKind::Added).into_iter().collect();
            let what = of(&pieces[from], LineKind::Removed)
                .filter(|line| there.contains(line.text.trim()))
                .find_map(|line| defined(&line.text))
                .map_or_else(|| format!("{} lines", count + 2), str::to_owned);
            let (left, right) = (pieces[from].path.clone(), pieces[to].path.clone());
            groups.join(from, to, Link::Move { what, from: left, to: right });
        }
    }
}

/// A removed file takes its removed test with it, and the lines that stopped importing it.
fn removals(groups: &mut Groups, code: &[usize]) {
    let pieces = groups.pieces;
    let gone: Vec<usize> = code
        .iter()
        .copied()
        .filter(|&ix| pieces[ix].status == FileStatus::Deleted && !is_test(&pieces[ix].path))
        .collect();
    for &file in &gone {
        let stem = stem(&pieces[file].path);
        for &other in code.iter().filter(|&&other| other != file) {
            let test = pieces[other].status == FileStatus::Deleted
                && is_test(&pieces[other].path)
                && code_stem(&pieces[other].path) == stem;
            let stopped = pieces[other].status == FileStatus::Modified
                && of(&pieces[other], LineKind::Removed).any(|line| {
                    ["import", "require", "use ", "mod ", "from "].iter().any(|word| line.text.contains(word))
                        && line.text.split(['/', '"', '\'', ' ', ':', ';', '.']).any(|part| part == stem)
                });
            if test || stopped {
                let with = name(&pieces[other].path).to_owned();
                groups.join(other, file, Link::Removal { with, gone: name(&pieces[file].path).to_owned() });
            }
        }
    }
}

/// Finds names that one file adds and others use.
fn name_needs(groups: &mut Groups, code: &[usize], tests: &[usize]) -> Vec<Need> {
    let pieces = groups.pieces;
    let mut sources: BTreeMap<&str, BTreeSet<usize>> = BTreeMap::new();
    let mut known: HashSet<(&str, &str)> = HashSet::new();
    for &ix in code.iter().filter(|ix| !tests.contains(ix)) {
        let path = pieces[ix].path.as_str();
        known.extend(of(&pieces[ix], LineKind::Removed).filter_map(|line| Some((path, defined(&line.text)?))));
        for name in of(&pieces[ix], LineKind::Added).filter_map(|line| defined(&line.text)) {
            sources.entry(name).or_default().insert(ix);
        }
    }
    let mut needs = Vec::new();
    for &user in code {
        let used: BTreeSet<&str> = of(&pieces[user], LineKind::Added).flat_map(|line| words(&line.text)).collect();
        for name in used {
            let Some(found) = sources.get(name).filter(|found| found.len() == 1 && !found.contains(&user)) else {
                continue;
            };
            let Some(&source) = found.first() else { continue };
            if known.contains(&(pieces[source].path.as_str(), name)) {
                continue;
            }
            needs.push(Need { user, source, name: name.to_owned() });
            let file = |ix: usize| self::name(&pieces[ix].path).to_owned();
            groups.join_small(user, source, Link::Name { source: file(source), user: file(user) });
        }
    }
    needs
}

/// What no other fact placed goes by folder, and packages nothing uses go together.
fn folders(groups: &mut Groups, code: &[usize], tests: &[usize], manifests: &[usize]) {
    let left: Vec<usize> = code.iter().copied().filter(|ix| groups.alone(*ix) && !tests.contains(ix)).collect();
    let pieces = groups.pieces;
    let cut = |path: &str, depth: usize| folder(path).split('/').take(depth).collect::<Vec<_>>().join("/");
    let mut depth = left.iter().map(|&ix| pieces[ix].path.matches('/').count()).max().unwrap_or(0);
    let count = |depth: usize| left.iter().map(|&ix| cut(&pieces[ix].path, depth)).collect::<BTreeSet<_>>().len();
    while depth > 1 && count(depth) > FOLDERS {
        depth -= 1;
    }
    let mut first: HashMap<String, usize> = HashMap::new();
    for ix in left {
        let to = *first.entry(cut(&pieces[ix].path, depth)).or_insert(ix);
        if to != ix {
            groups.join(ix, to, Link::Folder);
        }
    }
    let unused: Vec<usize> = manifests.iter().copied().filter(|&ix| groups.alone(ix)).collect();
    unused.windows(2).for_each(|pair| groups.join(pair[0], pair[1], Link::Folder));
}

/// Definitions before uses, otherwise small mechanical commits first and docs last.
fn arrange(built: Vec<(Order, Group)>, needs: &[Need]) -> Vec<Group> {
    let place: HashMap<usize, usize> = built
        .iter()
        .enumerate()
        .flat_map(|(at, (_, group))| group.pieces.iter().map(move |&piece| (piece, at)))
        .collect();
    let mut waits: Vec<BTreeSet<usize>> = vec![BTreeSet::new(); built.len()];
    for need in needs {
        let (Some(&user), Some(&source)) = (place.get(&need.user), place.get(&need.source)) else { continue };
        if user != source {
            waits[user].insert(source);
        }
    }
    let mut left: Vec<usize> = (0..built.len()).collect();
    left.sort_by_key(|&ix| (built[ix].0, ix));
    let mut order = Vec::new();
    while !left.is_empty() {
        // Two groups can need each other. Then the usual order decides.
        let at = left.iter().position(|&ix| waits[ix].iter().all(|other| order.contains(other))).unwrap_or(0);
        order.push(left.remove(at));
    }
    let mut built: Vec<Option<Group>> = built.into_iter().map(|(_, group)| Some(group)).collect();
    order.into_iter().filter_map(|ix| built[ix].take()).collect()
}

/// How this repository writes its commit titles.
struct Style {
    conventional: bool,
    kinds: HashSet<String>,
    scopes: HashSet<String>,
    capital: bool,
}

impl Style {
    fn read(subjects: &str) -> Self {
        let lines: Vec<&str> = subjects.lines().filter(|line| !line.trim().is_empty()).collect();
        let mut kinds = HashSet::new();
        let mut scopes = HashSet::new();
        let mut matching = 0;
        for line in &lines {
            let Some((head, _)) = line.split_once(": ") else { continue };
            let head = head.trim_end_matches('!');
            let (kind, scope) =
                head.split_once('(').map_or((head, None), |(kind, rest)| (kind, rest.strip_suffix(')')));
            if kind.is_empty() || !kind.chars().all(|c| c.is_ascii_lowercase()) {
                continue;
            }
            matching += 1;
            kinds.insert(kind.to_owned());
            scopes.extend(scope.map(str::to_owned));
        }
        let capital = lines.iter().filter(|line| line.starts_with(char::is_uppercase)).count() * 2 >= lines.len();
        Self { conventional: matching * 2 > lines.len(), kinds, scopes, capital }
    }

    fn title(&self, kind: &str, scope: &str, text: &str) -> String {
        if !self.conventional {
            let mut chars = text.chars();
            let first = chars.next().map(|c| if self.capital { c.to_ascii_uppercase() } else { c });
            return first.into_iter().chain(chars).collect();
        }
        // A kind this repository never used, while it does use the general one, would stand out.
        let odd = matches!(kind, "style" | "build") && !self.kinds.contains(kind) && self.kinds.contains("chore");
        let kind = if odd { "chore" } else { kind };
        if scope.is_empty() || self.scopes.is_empty() {
            return format!("{kind}: {text}");
        }
        format!("{kind}({scope}): {text}")
    }
}

/// `passkey-routes.ts` as words: "passkey routes". A name that says little takes its folder along.
fn spoken(path: &str) -> String {
    let stem = stem(path);
    let mut text = String::new();
    for c in stem.chars() {
        if matches!(c, '-' | '_' | '.') {
            text.push(' ');
        } else if c.is_uppercase() && text.ends_with(char::is_lowercase) {
            text.push(' ');
            text.extend(c.to_lowercase());
        } else {
            text.extend(c.to_lowercase());
        }
    }
    let vague = ["config", "index", "mod", "main", "lib", "utils", "util", "types", "client", "routes", "helpers"];
    let parent = name(folder(path));
    if vague.contains(&text.as_str()) && !parent.is_empty() && parent != "src" {
        return format!("{parent} {text}");
    }
    text
}

/// "a", "a and b", or "a, b and 2 more".
fn listed(names: &[String]) -> String {
    match names {
        [] => String::new(),
        [one] => one.clone(),
        [one, two] => format!("{one} and {two}"),
        [one, two, rest @ ..] => format!("{one}, {two} and {} more", rest.len()),
    }
}

/// The folder most of the files are in, as a scope.
fn scope(paths: &[&str]) -> String {
    let mut counts: BTreeMap<&str, usize> = BTreeMap::new();
    for path in paths {
        *counts.entry(name(folder(path))).or_default() += 1;
    }
    let best = counts.into_iter().max_by_key(|(_, count)| *count).map_or("", |(folder, _)| folder);
    if matches!(best, "src" | "lib" | "app" | "test" | "tests") { String::new() } else { best.to_owned() }
}

fn describe(pieces: &[Piece], members: Vec<usize>, links: &[&Link], style: &Style) -> (Order, Group) {
    let mut paths: Vec<&str> = members.iter().map(|&ix| pieces[ix].path.as_str()).collect();
    paths.dedup();
    let all = |test: fn(&Piece) -> bool| members.iter().all(|&ix| test(&pieces[ix]));
    let some = |wanted: FileStatus| -> Vec<&str> {
        let main = |ix: &&usize| pieces[**ix].status == wanted && !is_test(&pieces[**ix].path);
        members.iter().filter(main).map(|&ix| pieces[ix].path.as_str()).collect()
    };
    let (order, title, why) = if all(|piece| piece.spacing) {
        let what = if paths.len() == 1 { spoken(paths[0]) } else { format!("{} files", paths.len()) };
        let title = style.title("style", &scope(&paths), &format!("tidy spacing in {what}"));
        (Order::Spacing, title, "Only spaces, tabs or line breaks differ in these lines.".to_owned())
    } else if all(|piece| is_docs(&piece.path)) {
        let new = all(|piece| piece.status == FileStatus::Added);
        let mut names: Vec<String> = paths.iter().map(|path| spoken(path)).collect();
        names.dedup();
        let title = style.title("docs", "", &format!("{} {}", if new { "add" } else { "update" }, listed(&names)));
        (Order::Docs, title, "Only documentation changes here.".to_owned())
    } else if all(|piece| is_manifest(&piece.path) || is_lock(&piece.path)) {
        let mut names: Vec<String> = members
            .iter()
            .flat_map(|&ix| {
                of(&pieces[ix], LineKind::Added).flat_map(move |line| packages(&pieces[ix].path, &line.text))
            })
            .collect();
        names.dedup();
        let files: Vec<String> = paths.iter().map(|path| name(path).to_owned()).collect();
        let (title, why) = if names.is_empty() {
            (format!("update {}", listed(&files)), "These are the other changes to the packages.".to_owned())
        } else {
            (format!("add {}", listed(&names)), format!("No line added in this change imports {}.", listed(&names)))
        };
        (Order::Package, style.title("build", "", &title), why)
    } else {
        let (added, deleted, modified) =
            (some(FileStatus::Added), some(FileStatus::Deleted), some(FileStatus::Modified));
        let code: Vec<&str> = paths.iter().copied().filter(|path| !is_test(path) && !is_manifest(path)).collect();
        let scope = scope(if code.is_empty() { &paths } else { &code });
        let moved = links.iter().find_map(|link| match link {
            Link::Move { what, to, .. } => Some((what, to)),
            _ => None,
        });
        let spoken = |paths: &[&str]| {
            // The file the others in the group build on says best what the group is about.
            let builds = |path: &str| {
                links.iter().filter(|link| matches!(link, Link::Name { user, .. } if user == name(path))).count()
            };
            let mut paths = paths.to_vec();
            paths.sort_by_key(|path| builds(path));
            let mut names: Vec<String> = paths.iter().map(|path| spoken(path)).collect();
            names.dedup();
            names
        };
        let (order, title) = if let Some((what, to)) = moved.filter(|_| paths.len() <= 4) {
            let to = to.trim_start_matches("src/");
            let to = to.rsplit_once('.').map_or(to, |(path, _)| path);
            (Order::Move, style.title("refactor", &scope, &format!("move {what} to {to}")))
        } else if !deleted.is_empty() && added.is_empty() {
            (Order::Removal, style.title("refactor", &scope, &format!("remove {}", listed(&spoken(&deleted)))))
        } else if !added.is_empty() {
            (Order::Code, style.title("feat", &scope, &format!("add {}", listed(&spoken(&added)))))
        } else if code.is_empty() {
            let names: Vec<String> = paths.iter().map(|path| code_stem(path).replace(['-', '_'], " ")).collect();
            (Order::Code, style.title("test", &scope, &format!("update {} tests", listed(&names))))
        } else {
            let modified: Vec<&str> = modified.into_iter().filter(|path| !is_manifest(path)).collect();
            (Order::Code, style.title("feat", &scope, &format!("update {}", listed(&spoken(&modified)))))
        };
        (order, title, reason(&paths, links))
    };
    (order, Group { title, why, pieces: members })
}

/// One sentence with the strongest thing the pieces have in common.
fn reason(paths: &[&str], links: &[&Link]) -> String {
    match links.first() {
        Some(Link::Move { what, from, to }) => {
            format!("{what} leaves {} and arrives in {}.", name(from), name(to))
        }
        Some(Link::Removal { with, gone }) if is_test(with) => format!("{gone} goes away together with its test."),
        Some(Link::Removal { with, gone }) => format!("{gone} goes away and {with} stops importing it."),
        Some(Link::Package { name, user }) => format!("{name} comes with {user}, the first code that imports it."),
        Some(Link::Name { source, .. }) => {
            let mut users: Vec<String> = links
                .iter()
                .filter_map(|link| match link {
                    Link::Name { source: other, user } if other == source => Some(user.clone()),
                    _ => None,
                })
                .collect();
            users.dedup();
            let verb = if users.len() == 1 { "uses" } else { "use" };
            format!("{} {verb} names that {source} adds.", listed(&users))
        }
        Some(Link::Test { test, code }) => format!("{test} is named after {code}, so they go together."),
        _ if paths.len() == 1 => format!("Nothing else in this change seems tied to {}.", name(paths[0])),
        _ => {
            let mut folders: Vec<&str> = paths.iter().map(|path| folder(path)).collect();
            folders.dedup();
            match folders[..] {
                [one] if !one.is_empty() => format!("These are the other changes in {one}."),
                _ => "These are the other changes, taken by folder.".to_owned(),
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_new_names() {
        assert_eq!(defined("export async function verifyAssertion(body: any) {"), Some("verifyAssertion"));
        assert_eq!(defined("pub(crate) const fn reading() {}"), Some("reading"));
        assert_eq!(defined("    pub fn inside(&self) {}"), Some("inside"));
        assert_eq!(defined("  const result = 1;"), None);
        assert_eq!(defined("return function"), None);
    }

    #[test]
    fn finds_packages_and_their_use() {
        assert_eq!(packages("package.json", "    \"left-pad\": \"*\","), ["left-pad"]);
        assert!(packages("package.json", "    \"dev\": \"bun --watch\",").is_empty());
        assert_eq!(packages("Cargo.toml", "serde.workspace = true"), ["serde"]);
        assert_eq!(packages("api/requirements.txt", "flask>=2"), ["flask"]);
        assert!(imports("package.json", "hono", "import { getCookie } from \"hono/cookie\";"));
        assert!(!imports("package.json", "hono", "import x from \"hono-extra\";"));
        assert!(imports("Cargo.toml", "async-channel", "use async_channel::Sender;"));
        assert!(imports("requirements.txt", "flask", "from flask import Flask"));
    }

    #[test]
    fn follows_the_repository_style() {
        let conventional = Style::read("feat(auth): a\nfix(auth): b\nchore: c\n");
        assert_eq!(conventional.title("style", "http", "tidy"), "chore(http): tidy");
        assert_eq!(conventional.title("feat", "", "add x"), "feat: add x");
        let plain = Style::read("Add the harbor\nFix a cookie\n");
        assert_eq!(plain.title("feat", "auth", "add passkeys"), "Add passkeys");
        assert_eq!(Style::read("add a\nfix b\n").title("feat", "", "add x"), "add x");
    }

    #[test]
    fn says_file_names_as_words() {
        assert_eq!(spoken("src/auth/passkey-routes.ts"), "passkey routes");
        assert_eq!(spoken("src/mail/config.ts"), "mail config");
        assert_eq!(spoken("src/DeskView.tsx"), "desk view");
    }
}
