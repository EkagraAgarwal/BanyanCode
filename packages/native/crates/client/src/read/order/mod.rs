//! A guided order for reading a large change: what matters most first, each file before the ones
//! that use it, and the reason for every place in plain words.

mod links;
mod source;

use std::collections::{BTreeSet, HashMap, HashSet};
use std::hash::{DefaultHasher, Hash, Hasher};
use std::ops::Range;

pub use links::{Limits, Scan, User};
use links::{Target, users};
use source::{Language, declared, enclosing, is_comment};

use crate::change::{FileChange, FileStatus, LineKind};
use crate::git::Git;

/// A file that scores this much is read first, unless it uses another one that is.
const HIGH: u32 = 30;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Step {
    Start,
    Depends,
    New,
    Quick,
}

impl Step {
    pub fn name(self) -> &'static str {
        match self {
            Self::Start => "Start here",
            Self::Depends => "Then what depends on it",
            Self::New => "New code",
            Self::Quick => "Quick look",
        }
    }

    pub fn line(self) -> &'static str {
        match self {
            Self::Start => "The highest scores, and what those files need.",
            Self::Depends => "Files that use the ones above, and what those files need.",
            Self::New => "New files that nothing above uses.",
            Self::Quick => "Text, generated files and small changes.",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Code,
    Test,
    /// Settings such as `package.json`.
    Settings,
    Text,
    Generated,
    /// Pictures and other files that cannot be read as lines.
    Binary,
    Other,
}

/// The parts a score is made of. Their most points add up to 100.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Signal {
    Uses,
    Topics,
    Names,
    Removed,
    Size,
    Tests,
}

impl Signal {
    pub fn name(self) -> &'static str {
        match self {
            Self::Uses => "Who uses it",
            Self::Topics => "What it handles",
            Self::Names => "What others call",
            Self::Removed => "Lines taken out",
            Self::Size => "Size",
            Self::Tests => "Tests",
        }
    }

    pub fn most(self) -> u32 {
        match self {
            Self::Uses => 30,
            Self::Topics | Self::Names => 20,
            Self::Removed | Self::Size | Self::Tests => 10,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Part {
    pub signal: Signal,
    pub points: u32,
    /// What was seen, also when it gave no points.
    pub why: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Entry {
    pub path: String,
    /// Its place in the changes the guide was made from.
    pub change: usize,
    pub step: Step,
    pub kind: Kind,
    pub score: u32,
    pub parts: Vec<Part>,
    /// Never empty. The weightiest first.
    pub reasons: Vec<String>,
    pub users: Vec<User>,
    /// The changed files this one uses.
    pub needs: Vec<String>,
    pub lines: usize,
    pub stamp: u64,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Guide {
    /// In reading order.
    pub files: Vec<Entry>,
    pub steps: Vec<(Step, Range<usize>)>,
    pub scan: Scan,
}

/// Identifies what a change holds, so that a mark on it can be dropped when it moves on.
pub fn stamp(change: &FileChange) -> u64 {
    let mut hasher = DefaultHasher::new();
    (&change.path, &change.old_path, change.status, change.binary).hash(&mut hasher);
    for line in change.lines() {
        (line.kind, &line.text).hash(&mut hasher);
    }
    hasher.finish()
}

/// The file before and after a change, made from the file on disk and the diff. A side is missing
/// when the file was not there, or when the disk no longer holds what the diff says.
pub fn sides(git: &Git, change: &FileChange) -> (Option<String>, Option<String>) {
    if change.binary {
        return (None, None);
    }
    let whole = |kind| {
        let lines: Vec<&str> = change.lines().filter(|line| line.kind == kind).map(|line| line.text.as_str()).collect();
        Some(lines.join("\n"))
    };
    if change.status == FileStatus::Deleted {
        return (whole(LineKind::Removed), None);
    }
    let Ok(new) = git.file(None, &change.path) else { return (None, None) };
    let lines: Vec<&str> = new.split('\n').map(|line| line.strip_suffix('\r').unwrap_or(line)).collect();
    let mut old: Vec<&str> = Vec::with_capacity(lines.len());
    let mut at = 0;
    for hunk in &change.hunks {
        let start = (hunk.new_start as usize).saturating_sub(1);
        let Some(before) = lines.get(at..start) else { return (None, None) };
        old.extend(before);
        at = start;
        for line in &hunk.lines {
            if line.kind != LineKind::Added {
                old.push(&line.text);
            }
            if line.kind != LineKind::Removed {
                if lines.get(at) != Some(&line.text.as_str()) {
                    return (None, None);
                }
                at += 1;
            }
        }
    }
    if change.status == FileStatus::Added {
        return (None, Some(new));
    }
    old.extend(&lines[at..]);
    let old = old.join("\n");
    (Some(old), Some(new))
}

pub fn guide(git: &Git, changes: &[FileChange], limits: Limits) -> Result<Guide, String> {
    let sides: Vec<_> = changes.iter().map(|change| sides(git, change)).collect();
    let targets: Vec<Target> = changes
        .iter()
        .zip(&sides)
        .map(|(change, (old, new))| {
            let deleted = change.status == FileStatus::Deleted;
            let text = if deleted { old.as_deref() } else { new.as_deref() };
            let names = match Language::of(&change.path) {
                Some(Language::Go) => top_names(text.unwrap_or(""), Language::Go),
                _ => HashSet::new(),
            };
            Target { path: &change.path, old_path: change.old_path.as_deref(), deleted, text, names }
        })
        .collect();
    let (users, scan) = users(git, &targets, limits)?;
    let index: HashMap<&str, usize> = changes.iter().enumerate().map(|(ix, file)| (file.path.as_str(), ix)).collect();
    let mut needs: Vec<BTreeSet<usize>> = vec![BTreeSet::new(); changes.len()];
    for (ix, users) in users.iter().enumerate() {
        for user in users {
            if let Some(&user) = index.get(user.path.as_str()) {
                needs[user].insert(ix);
            }
        }
    }
    let facts: Vec<Facts> = changes
        .iter()
        .enumerate()
        .map(|(ix, change)| judge(ix, change, changes, &sides[ix], &users[ix], scan.left_out > 0))
        .collect();
    let steps = steps(changes, &facts, &needs);
    let mut order: Vec<usize> = Vec::with_capacity(changes.len());
    let mut ranges = Vec::new();
    for step in [Step::Start, Step::Depends, Step::New, Step::Quick] {
        let start = order.len();
        arrange(step, &steps, &facts, &needs, &mut order);
        if order.len() > start {
            ranges.push((step, start..order.len()));
        }
    }
    let (mut facts, mut users): (Vec<_>, Vec<_>) =
        (facts.into_iter().map(Some).collect(), users.into_iter().map(Some).collect());
    let files = order
        .into_iter()
        .filter_map(|ix| {
            let (change, facts) = (&changes[ix], facts[ix].take()?);
            let needs: Vec<String> = needs[ix].iter().map(|&other| changes[other].path.clone()).collect();
            Some(Entry {
                path: change.path.clone(),
                change: ix,
                step: steps[ix],
                kind: facts.kind,
                score: facts.score(),
                reasons: facts.reasons(change, &needs),
                parts: facts.parts,
                users: users[ix].take()?,
                needs,
                lines: change.added() + change.removed(),
                stamp: stamp(change),
            })
        })
        .collect();
    Ok(Guide { files, steps: ranges, scan })
}

fn top_names(text: &str, language: Language) -> HashSet<String> {
    text.lines().flat_map(|line| declared(line, language)).map(|found| found.name).collect()
}

/// Which step each file belongs to.
fn steps(changes: &[FileChange], facts: &[Facts], needs: &[BTreeSet<usize>]) -> Vec<Step> {
    let mut by_score: Vec<usize> = (0..facts.len()).collect();
    by_score
        .sort_by(|&a, &b| facts[b].score().cmp(&facts[a].score()).then_with(|| changes[a].path.cmp(&changes[b].path)));
    let code = |ix: usize| matches!(facts[ix].kind, Kind::Code | Kind::Settings | Kind::Other) && !facts[ix].trivial;
    let mut starts: HashSet<usize> = HashSet::new();
    for &ix in by_score.iter().filter(|&&ix| code(ix)) {
        let enough = facts[ix].score() >= HIGH || starts.is_empty();
        if enough && reach(&[ix], needs).is_disjoint(&starts) {
            starts.insert(ix);
        }
    }
    let mut users: Vec<Vec<usize>> = vec![Vec::new(); needs.len()];
    for (user, needs) in needs.iter().enumerate() {
        needs.iter().for_each(|&used| users[used].push(user));
    }
    let mut steps: Vec<Step> = (0..facts.len())
        .map(|ix| {
            let depends = !starts.contains(&ix) && !reach(&[ix], needs).is_disjoint(&starts);
            match facts[ix].kind {
                _ if starts.contains(&ix) => Step::Start,
                Kind::Text | Kind::Generated | Kind::Binary => Step::Quick,
                _ if facts[ix].trivial => Step::Quick,
                _ if depends => Step::Depends,
                Kind::Test if needs[ix].iter().all(|&used| changes[used].status != FileStatus::Added) => Step::Quick,
                _ if changes[ix].status == FileStatus::Added => Step::New,
                Kind::Test => Step::New,
                _ => Step::Quick,
            }
        })
        .collect();
    // A file is never read after one that uses it.
    let mut queue: Vec<usize> = (0..steps.len()).collect();
    while let Some(user) = queue.pop() {
        for &used in &needs[user] {
            if steps[used] > steps[user] {
                steps[used] = steps[user];
                queue.push(used);
            }
        }
    }
    steps
}

/// Everything the given files use, directly or through others, without themselves unless in a loop.
fn reach(from: &[usize], needs: &[BTreeSet<usize>]) -> HashSet<usize> {
    let mut found = HashSet::new();
    let mut queue = from.to_vec();
    while let Some(ix) = queue.pop() {
        queue.extend(needs[ix].iter().copied().filter(|&next| found.insert(next)));
    }
    found
}

/// Appends the files of one step: the highest score first, each one after what it uses.
fn arrange(step: Step, steps: &[Step], facts: &[Facts], needs: &[BTreeSet<usize>], order: &mut Vec<usize>) {
    let sorted = |mut files: Vec<usize>| {
        // Ties keep the order git gave, which is by path. The last one is taken first.
        files.sort_by_key(|&ix| (facts[ix].score(), std::cmp::Reverse(ix)));
        files
    };
    let mut seen: HashSet<usize> = HashSet::new();
    let mut stack: Vec<(usize, bool)> =
        sorted((0..steps.len()).filter(|&ix| steps[ix] == step).collect()).into_iter().map(|ix| (ix, false)).collect();
    while let Some((ix, ready)) = stack.pop() {
        if ready {
            order.push(ix);
            continue;
        }
        if !seen.insert(ix) {
            continue;
        }
        stack.push((ix, true));
        let first = needs[ix].iter().copied().filter(|used| steps[*used] == step && !seen.contains(used)).collect();
        stack.extend(sorted(first).into_iter().map(|used| (used, false)));
    }
}

struct Facts {
    kind: Kind,
    parts: Vec<Part>,
    /// Only comments or spacing changed.
    trivial: bool,
    notes: Vec<String>,
}

impl Facts {
    fn score(&self) -> u32 {
        self.parts.iter().map(|part| part.points).sum()
    }

    fn reasons(&self, change: &FileChange, needs: &[String]) -> Vec<String> {
        let mut parts: Vec<&Part> = self.parts.iter().filter(|part| part.points > 0).collect();
        // Size is only worth a sentence when it is what makes the file hard.
        parts.retain(|part| part.signal != Signal::Size || part.points >= 5);
        parts.sort_by_key(|part| std::cmp::Reverse(part.points));
        let mut reasons: Vec<String> = self.notes.clone();
        reasons.extend(parts.iter().map(|part| part.why.clone()));
        match needs {
            [] => {}
            [one] => reasons.push(format!("uses {}, which changed too", short(one))),
            many => reasons.push(format!("uses {} other changed files", many.len())),
        }
        if reasons.is_empty() {
            let lines = change.added() + change.removed();
            reasons.push(match lines {
                0 => "no line changed".to_owned(),
                1 => "one changed line, and nothing else stood out".to_owned(),
                _ => format!("{lines} changed lines, and nothing else stood out"),
            });
        }
        reasons
    }
}

fn short(path: &str) -> &str {
    path.rsplit('/').next().unwrap_or(path)
}

fn count(number: usize, one: &str) -> String {
    if number == 1 { format!("1 {one}") } else { format!("{number} {one}s") }
}

fn listed(items: &[String]) -> String {
    match items {
        [] => String::new(),
        [one] => one.clone(),
        [all @ .., last] => format!("{} and {last}", all.join(", ")),
    }
}

pub(crate) fn is_test(path: &str) -> bool {
    let (folder, name) = path.rsplit_once('/').unwrap_or(("", path));
    let stem = name.rsplit_once('.').map_or(name, |(stem, _)| stem);
    folder.split('/').any(|part| matches!(part, "test" | "tests" | "__tests__" | "spec" | "e2e"))
        || [".test", ".spec", "_test", "_spec"].iter().any(|end| stem.ends_with(end))
        || stem.starts_with("test_")
}

fn kind(change: &FileChange) -> Kind {
    if change.binary {
        return Kind::Binary;
    }
    let path = change.path.to_lowercase();
    let name = short(&path);
    let ending = name.rsplit_once('.').map_or("", |(_, ending)| ending);
    let locks = ["bun.lock", "package-lock.json", "pnpm-lock.yaml", "go.sum"];
    let made = path.split('/').any(|part| matches!(part, "dist" | "generated" | "__generated__" | "node_modules"));
    if made || ending == "lock" || ending == "snap" || locks.contains(&name) || name.contains(".gen.") {
        return Kind::Generated;
    }
    if matches!(ending, "md" | "mdx" | "txt" | "rst" | "adoc") || ["license", "changelog", "authors"].contains(&name) {
        return Kind::Text;
    }
    if is_test(&path) {
        return Kind::Test;
    }
    if Language::of(&path).is_some() {
        return Kind::Code;
    }
    let settings = matches!(ending, "json" | "jsonc" | "toml" | "yaml" | "yml" | "ini" | "cfg" | "conf" | "env");
    if settings || name.starts_with(".env") || name == "go.mod" || name.starts_with("requirements") {
        return Kind::Settings;
    }
    Kind::Other
}

struct Topic {
    name: &'static str,
    /// Points when the path says it, and when only a changed line does.
    path: u32,
    line: u32,
    /// Words that must follow each other, lowercase.
    words: &'static [&'static [&'static str]],
}

#[rustfmt::skip]
const TOPICS: &[Topic] = &[
    Topic { name: "sessions", path: 12, line: 6, words: &[&["session"], &["sessions"], &["cookie"], &["cookies"], &["jwt"]] },
    Topic { name: "passwords", path: 14, line: 8, words: &[&["password"], &["passwords"], &["passwd"], &["credential"], &["credentials"]] },
    Topic { name: "sign-in", path: 12, line: 6, words: &[&["auth"], &["login"], &["signin"], &["oauth"], &["sso"], &["passkey"], &["passkeys"], &["webauthn"], &["authentication"], &["authorization"]] },
    Topic { name: "secrets", path: 14, line: 8, words: &[&["secret"], &["secrets"], &["api", "key"], &["apikey"], &["access", "key"], &["private", "key"], &["access", "token"], &["auth", "token"]] },
    Topic { name: "cryptography", path: 14, line: 8, words: &[&["crypto"], &["cryptography"], &["hmac"], &["encrypt"], &["decrypt"], &["cipher"], &["encryption"], &["timing", "safe", "equal"]] },
    Topic { name: "payments", path: 16, line: 8, words: &[&["payment"], &["payments"], &["billing"], &["invoice"], &["invoices"], &["refund"], &["refunds"], &["stripe"]] },
    Topic { name: "database changes", path: 16, line: 10, words: &[&["migration"], &["migrations"], &["migrate"], &["drop", "table"], &["alter", "table"], &["delete", "from"]] },
    Topic { name: "deleting", path: 10, line: 6, words: &[&["delete"], &["destroy"], &["unlink"], &["rmtree"], &["remove", "file"], &["remove", "dir"], &["remove", "dir", "all"], &["rm", "rf"]] },
    Topic { name: "permissions", path: 12, line: 6, words: &[&["permission"], &["permissions"], &["acl"], &["chmod"], &["sudo"], &["admin"]] },
    Topic { name: "settings", path: 8, line: 4, words: &[&["config"], &["configuration"], &["settings"], &["process", "env"], &["env", "var"], &["environ"]] },
    Topic { name: "builds and releases", path: 12, line: 0, words: &[&["github", "workflows"], &["dockerfile"], &["deploy"], &["release"], &["publish"]] },
];

/// Splits `readSession` and `read_session` into lowercase words.
fn words(text: &str) -> Vec<String> {
    let mut words: Vec<String> = Vec::new();
    let (mut before, mut apart) = (' ', true);
    let mut letters = text.chars().peekable();
    while let Some(letter) = letters.next() {
        if !letter.is_alphanumeric() {
            apart = true;
            before = letter;
            continue;
        }
        let next_small = letters.peek().is_some_and(|next| next.is_lowercase());
        let turn = letter.is_uppercase() && (before.is_lowercase() || (before.is_uppercase() && next_small));
        if apart || turn {
            words.push(String::new());
        }
        if let Some(word) = words.last_mut() {
            word.extend(letter.to_lowercase());
        }
        (before, apart) = (letter, false);
    }
    words
}

fn mentions(topic: &Topic, found: &[String]) -> bool {
    topic.words.iter().any(|wanted| {
        found.windows(wanted.len()).any(|window| window.iter().zip(*wanted).all(|(have, want)| have == want))
    })
}

fn topics(change: &FileChange, kind: Kind) -> Part {
    let none = |why: &str| Part { signal: Signal::Topics, points: 0, why: why.to_owned() };
    match kind {
        Kind::Text | Kind::Generated | Kind::Binary => return none("not looked at for this kind of file"),
        Kind::Test => return none("a test, so the words in it are not counted"),
        _ => {}
    }
    let path = words(&change.path);
    let (mut named, mut mentioned, mut points) = (Vec::new(), Vec::new(), 0);
    let mut rest: Vec<&Topic> = Vec::new();
    for topic in TOPICS {
        if mentions(topic, &path) {
            named.push(topic.name.to_owned());
            points += topic.path;
        } else if topic.line > 0 {
            rest.push(topic);
        }
    }
    for line in change.lines().filter(|line| line.kind != LineKind::Context && line.text.len() < 2000) {
        let found = words(&line.text);
        rest.retain(|topic| {
            let hit = mentions(topic, &found);
            if hit {
                mentioned.push(topic.name.to_owned());
                points += topic.line;
            }
            !hit
        });
    }
    let install = matches!(short(&change.path), "package.json" | "Cargo.toml" | "go.mod" | "pyproject.toml")
        || short(&change.path).starts_with("requirements");
    if install {
        named.push("what gets installed".to_owned());
        points += 14;
    }
    named.truncate(3);
    mentioned.truncate(3);
    let why = match (named.is_empty(), mentioned.is_empty()) {
        (true, true) => return none("no word for sign-in, secrets, payments, deleting or settings was seen"),
        (false, true) => format!("its path names {}", listed(&named)),
        (true, false) => format!("its changed lines mention {}", listed(&mentioned)),
        (false, false) => {
            format!("its path names {}, its changed lines mention {}", listed(&named), listed(&mentioned))
        }
    };
    let why =
        if install && named.len() == 1 && mentioned.is_empty() { "decides what gets installed".into() } else { why };
    Part { signal: Signal::Topics, points: points.min(Signal::Topics.most()), why }
}

fn uses(change: &FileChange, users: &[&User], partial: bool) -> Part {
    let part = |points: usize, why: String| Part { signal: Signal::Uses, points: (points as u32).min(30), why };
    if Language::of(&change.path).is_none() {
        return part(0, "not known, imports are not read for this kind of file".into());
    }
    let (tests, code): (Vec<&&User>, Vec<&&User>) = users.iter().partition(|user| user.test);
    let still = code.iter().filter(|user| !user.changed).count();
    let points = still * 9 + (code.len() - still) * 4;
    let least = if partial { "at least " } else { "" };
    let why = match (code.len(), tests.len()) {
        (0, 0) if change.status == FileStatus::Added => "new file, nothing depends on it yet".to_owned(),
        (0, 0) => "no file that was read uses it".to_owned(),
        (0, 1) => format!("only {} uses it, a test", short(&tests[0].path)),
        (0, many) => format!("only {many} tests use it"),
        (1, _) if still == 1 => format!("{} uses this and did not change", short(&code[0].path)),
        (1, _) => format!("{} uses this and changed too", short(&code[0].path)),
        (many, _) if still == 0 => format!("{least}{many} files use this, and all of them changed too"),
        (many, _) if still == many => format!("{least}{many} files use this, and none of them changed"),
        (many, _) => format!("{least}{many} files use this, and {still} of them did not change"),
    };
    part(points, why)
}

/// What changed about the names other files can use, and how much was taken out of them.
fn names(change: &FileChange, sides: &(Option<String>, Option<String>), users: &[&User]) -> (Part, Part) {
    let removed = change.removed();
    let taken = |points: usize, why: String| Part { signal: Signal::Removed, points: (points as u32).min(10), why };
    let plain = match removed {
        0 => taken(0, "no line was removed".into()),
        _ => taken(removed / 8, format!("removes {}", count(removed, "line"))),
    };
    let part = |points: usize, why: String| Part { signal: Signal::Names, points: (points as u32).min(20), why };
    let Some(language) = Language::of(&change.path) else {
        return (part(0, "not known for this kind of file".into()), plain);
    };
    if change.status == FileStatus::Deleted {
        let why = match users {
            [] => return (part(0, "deleted, and no file that was read still uses it".into()), plain),
            [one] => format!("deleted, but {} still imports it", short(&one.path)),
            many => format!("deleted, but {} files still import it", many.len()),
        };
        return (part(20, why), plain);
    }
    let old_name: Vec<&&User> = users.iter().filter(|user| user.old_name).collect();
    if let Some(first) = old_name.first() {
        let why = match old_name.len() {
            1 => format!("moved, but {} still imports the old path", short(&first.path)),
            many => format!("moved, but {many} files still import the old path"),
        };
        return (part(20, why), plain);
    }
    let by = |name: &str| users.iter().filter(|user| user.names.iter().any(|used| used == name)).count();
    let exported = |kind: LineKind| -> Vec<(String, &str)> {
        change
            .lines()
            .filter(|line| line.kind == kind)
            .flat_map(|line| declared(&line.text, language).into_iter().map(|found| (found, line.text.trim())))
            .filter(|(found, line)| found.exported && !line.starts_with("impl"))
            .map(|(found, line)| (found.name, line))
            .collect()
    };
    let (before, after) = (exported(LineKind::Removed), exported(LineKind::Added));
    let new_words: HashSet<&str> = match &sides.1 {
        Some(text) => source::tokens(text, language)
            .into_iter()
            .filter_map(|token| match token {
                source::Token::Word(word) => Some(word),
                _ => None,
            })
            .collect(),
        None => HashSet::new(),
    };
    let mut gone: Vec<&str> = before
        .iter()
        .map(|(name, _)| name.as_str())
        .filter(|name| !after.iter().any(|(other, _)| other == name) && !new_words.contains(name))
        .collect();
    gone.sort_by_key(|name| std::cmp::Reverse(by(name)));
    let mut redone: Vec<&str> = before
        .iter()
        .filter(|(name, line)| after.iter().any(|(other, now)| other == name && now != line))
        .map(|(name, _)| name.as_str())
        .collect();
    redone.sort_by_key(|name| std::cmp::Reverse(by(name)));

    let mut inside: HashMap<String, (usize, usize)> = HashMap::new();
    let sources = [(&sides.0, LineKind::Removed), (&sides.1, LineKind::Added)];
    for (text, kind) in sources.into_iter().filter_map(|(text, kind)| Some((text.as_deref()?, kind))) {
        let lines: Vec<&str> = text.split('\n').collect();
        for line in change.lines().filter(|line| line.kind == kind && !is_comment(&line.text, language)) {
            let number = if kind == LineKind::Removed { line.old } else { line.new };
            let Some(at) = number.and_then(|number| (number as usize).checked_sub(1)) else { continue };
            let Some(found) = enclosing(&lines, at, language) else { continue };
            let counts = inside.entry(found.name).or_default();
            if kind == LineKind::Removed {
                counts.0 += 1;
            } else {
                counts.1 += 1;
            }
        }
    }
    let mut called: Vec<(&String, usize, usize, usize)> = inside
        .iter()
        .map(|(name, &(out, into))| (name, out, into, by(name)))
        .filter(|(name, _, _, by)| *by > 0 && !gone.contains(&name.as_str()))
        .collect();
    called.sort_by(|a, b| (b.1, b.3, a.0).cmp(&(a.1, a.3, b.0)));

    let removed = match called.iter().find(|(_, out, into, _)| out > into) {
        Some((name, out, 0, _)) => {
            taken(5 + out / 2, format!("removes {} from {name}, which others use", count(*out, "line")))
        }
        Some((name, out, into, _)) => taken(
            4 + (out - into) / 2,
            format!("takes {} out of {name} and adds {into}, others use it", count(*out, "line")),
        ),
        None => plain,
    };
    let names = if let Some(name) = gone.first().filter(|name| by(name) > 0) {
        part(20, format!("removes {name}, but {} still name it", count(by(name), "file")))
    } else if let Some(name) = redone.first().filter(|name| by(name) > 0) {
        let verb = if by(name) == 1 { "file uses" } else { "files use" };
        part(10 + 2 * by(name), format!("changes how {name} is declared, {} {verb} it", by(name)))
    } else if let Some((name, _, _, by)) = called.first() {
        let verb = if *by == 1 { "file uses" } else { "files use" };
        part(6 + by, format!("changes the inside of {name}, {by} {verb} it"))
    } else if let Some(name) = gone.first() {
        let more = if gone.len() > 1 { format!(" and {} more", gone.len() - 1) } else { String::new() };
        part(3, format!("no longer exports {name}{more}, and no file that was read uses it"))
    } else if sides.1.is_none() && change.status != FileStatus::Added {
        part(0, "not known, the file on disk no longer matches this change".into())
    } else {
        part(0, "no name that others import was changed".into())
    };
    (names, removed)
}

fn stem(path: &str) -> String {
    let name = short(path);
    let mut stem = name.split_once('.').map_or(name, |(stem, _)| stem).to_lowercase();
    for mark in ["_test", "_spec", "-test"] {
        stem = stem.strip_suffix(mark).unwrap_or(&stem).to_owned();
    }
    stem.strip_prefix("test_").unwrap_or(&stem).to_owned()
}

fn tests(ix: usize, changes: &[FileChange], users: &[User]) -> Part {
    let change = &changes[ix];
    let part = |points: u32, why: String| Part { signal: Signal::Tests, points, why };
    let own = stem(&change.path);
    let beside: Vec<&FileChange> = changes
        .iter()
        .filter(|other| kind(other) == Kind::Test)
        .filter(|other| stem(&other.path) == own || users.iter().any(|user| user.path == other.path))
        .collect();
    let gone = change.status == FileStatus::Deleted;
    if let Some(test) = beside.iter().find(|test| test.status != FileStatus::Deleted) {
        return part(0, format!("{} changed with it", short(&test.path)));
    }
    if let Some(test) = beside.first() {
        let why = format!("its test {} was deleted", short(&test.path));
        return part(if gone { 0 } else { 10 }, why);
    }
    let inside = |line: &str| line.contains("#[test]") || line.contains("mod tests");
    if change.path.ends_with(".rs")
        && change.hunks.iter().any(|hunk| inside(&hunk.section) || hunk.lines.iter().any(|line| inside(&line.text)))
    {
        return part(0, "tests inside the file are part of the change".into());
    }
    part(if gone { 4 } else { 10 }, "no test file changed with it".into())
}

/// Whether the lines that went and the ones that came differ in spacing alone.
fn only_spacing(change: &FileChange) -> bool {
    let joined = |kind: LineKind| -> String {
        change.lines().filter(|l| l.kind == kind).flat_map(|l| l.text.chars()).filter(|c| !c.is_whitespace()).collect()
    };
    change.status == FileStatus::Modified && joined(LineKind::Added) == joined(LineKind::Removed)
}

fn judge(
    ix: usize,
    change: &FileChange,
    changes: &[FileChange],
    sides: &(Option<String>, Option<String>),
    users: &[User],
    partial: bool,
) -> Facts {
    let kind = kind(change);
    let lines = change.added() + change.removed();
    let size = Part {
        signal: Signal::Size,
        points: (lines.div_ceil(15) as u32).min(10),
        why: format!("{} changed in {}", count(lines, "line"), count(change.hunks.len(), "place")),
    };
    let note = |text: &str| vec![text.to_owned()];
    let calm = |kind: Kind, notes: Vec<String>| Facts { kind, parts: vec![size.clone()], trivial: false, notes };
    match kind {
        Kind::Text => return calm(kind, note("only text")),
        Kind::Generated => return calm(kind, note("made by a tool, going by its name")),
        Kind::Binary => return calm(kind, note("not text, so its lines cannot be shown")),
        Kind::Test => {
            let (added, removed) = (change.added(), change.removed());
            let lost = Part {
                signal: Signal::Removed,
                points: if removed > added { 10 } else { 0 },
                why: match change.status {
                    FileStatus::Deleted => "a test file was deleted".to_owned(),
                    _ if removed > added => format!("a test file that lost {}", count(removed - added, "line")),
                    _ => "a test file that did not get shorter".to_owned(),
                },
            };
            let notes = if removed > added { Vec::new() } else { note("a test file") };
            return Facts { kind, parts: vec![lost, size], trivial: false, notes };
        }
        _ => {}
    }
    let language = Language::of(&change.path);
    // Leading space means something in these.
    let spaced = matches!(language, Some(Language::Python) | None);
    let comments = lines > 0
        && language.is_some_and(|language| {
            change.lines().filter(|line| line.kind != LineKind::Context).all(|line| is_comment(&line.text, language))
        });
    let spacing = lines > 0 && !spaced && only_spacing(change);
    let live: Vec<&User> = users.iter().filter(|user| !user.deleted).collect();
    let mut notes = Vec::new();
    if comments || spacing {
        let text = if comments { "only comments changed" } else { "only spacing changed" };
        return Facts { kind, parts: vec![size], trivial: true, notes: note(text) };
    }
    if change.status == FileStatus::Renamed && lines == 0 {
        notes.push("moved without a change".to_owned());
    }
    let (names, removed) = names(change, sides, &live);
    let uses = uses(change, &live, partial);
    if change.status == FileStatus::Added && uses.points == 0 && language.is_some() {
        notes.push(uses.why.clone());
    }
    if change.status == FileStatus::Deleted && names.points == 0 && language.is_some() {
        notes.push(names.why.clone());
    }
    let tests = match kind {
        Kind::Code => tests(ix, changes, users),
        _ => Part { signal: Signal::Tests, points: 0, why: "tests are only looked for with code".into() },
    };
    Facts { kind, parts: vec![uses, topics(change, kind), names, removed, size, tests], trivial: false, notes }
}
