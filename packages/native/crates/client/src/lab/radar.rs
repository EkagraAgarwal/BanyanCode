//! Conflict radar: who reads and edits which file, and where two agents are about to collide.

use std::cmp::Reverse;
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::f32::consts::{PI, TAU};
use std::sync::Arc;

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::model::*;
use crate::store::{Session, Transcript};

const MINUTE: f64 = 60_000.0;
/// Two edits this close together count as working on the same file at once.
const RECENT: f64 = 10.0 * MINUTE;
/// A file an agent only read stops drawing it closer after this long.
const HEADING: f64 = 5.0 * MINUTE;
/// A search that hits more files than this says little about where the agent is going.
const SEARCH_FILES: usize = 24;
const NAMES: usize = 3;
const FILES: usize = 14;

/// An absolute path with forward slashes, lower case on Windows, so one file has one key.
pub type Key = Arc<str>;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Act {
    Read,
    Search,
    Edit,
}

/// What an edit did, from the diff the tool reports or from the text it replaced.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Delta {
    pub added: u32,
    pub removed: u32,
    /// Functions and types the changed lines declare.
    pub names: Vec<String>,
}

impl Delta {
    /// "4 lines added, 2 removed", or nothing when the size is not known.
    pub fn size(&self) -> String {
        let lines = |count: u32| if count == 1 { "1 line".to_owned() } else { format!("{count} lines") };
        match (self.added, self.removed) {
            (0, 0) => String::new(),
            (added, 0) => format!("{} added", lines(added)),
            (0, removed) => format!("{} removed", lines(removed)),
            (added, removed) => format!("{} added, {removed} removed", lines(added)),
        }
    }

    fn describe(&self) -> String {
        let size = self.size();
        match (self.names.is_empty(), size.is_empty()) {
            (true, true) => String::new(),
            (true, false) => format!("changed it ({size})"),
            (false, true) => format!("changed {}", listed(&self.names)),
            (false, false) => format!("changed {} ({size})", listed(&self.names)),
        }
    }
}

/// One file in one tool call.
#[derive(Clone, Debug, PartialEq)]
pub struct Touch {
    pub key: Key,
    pub path: String,
    pub act: Act,
    pub start: Millis,
    pub end: Option<Millis>,
    pub failed: bool,
    pub delta: Delta,
}

impl Touch {
    fn done(&self, moment: Millis) -> Option<Millis> {
        self.end.filter(|end| *end <= moment && !self.failed)
    }

    fn open(&self, moment: Millis) -> bool {
        self.start <= moment && self.end.is_none_or(|end| end > moment)
    }
}

/// Everything one session did to files. It holds no judgement, so it is cached until the session changes.
#[derive(Clone, Debug, PartialEq)]
pub struct Trace {
    pub id: Id,
    pub name: String,
    pub project: String,
    pub root: String,
    pub live: bool,
    first: Millis,
    last: Millis,
    pub touches: Vec<Touch>,
}

impl Trace {
    pub fn of(session: &Session, transcript: &Transcript) -> Self {
        let info = &session.info;
        let root = info.location.directory.clone();
        let mut touches = Vec::new();
        for message in &transcript.messages {
            let MessageBody::Assistant(assistant) = &message.body else { continue };
            for part in &assistant.content {
                if let Part::Tool(tool) = part {
                    collect(tool, message.time, &root, &mut touches);
                }
            }
        }
        let times = || transcript.messages.iter().map(|message| message.time.completed.unwrap_or(message.time.created));
        Self {
            id: info.id.clone(),
            name: info.title.clone().or_else(|| info.agent.clone()).unwrap_or_else(|| "Untitled session".into()),
            project: if info.project.is_empty() { fold(&root, &root) } else { info.project.clone() },
            root,
            live: session.run.is_live(),
            first: transcript.messages.first().map_or(info.time.created, |message| message.time.created),
            last: times().fold(0.0, f64::max),
            touches,
        }
    }

    fn working(&self, moment: Millis, past: bool) -> bool {
        if past { self.first <= moment && self.last >= moment } else { self.live }
    }

    fn on<'a>(&'a self, key: &str) -> impl DoubleEndedIterator<Item = &'a Touch> {
        self.touches.iter().filter(move |touch| *touch.key == *key)
    }

    fn last_edit(&self, key: &str, moment: Millis) -> Option<(&Touch, Millis)> {
        self.on(key)
            .filter(|touch| touch.act == Act::Edit)
            .filter_map(|touch| Some((touch, touch.done(moment)?)))
            .last()
    }

    fn editing(&self, key: &str, moment: Millis) -> Option<&Touch> {
        self.on(key).find(|touch| touch.act == Act::Edit && touch.open(moment))
    }

    fn writes(&self, moment: Millis) -> bool {
        self.touches.iter().any(|touch| touch.act == Act::Edit && touch.start <= moment)
    }
}

fn collect(tool: &ToolPart, message: MessageTime, root: &str, touches: &mut Vec<Touch>) {
    let act = match ToolKind::of(&tool.name) {
        ToolKind::Read if tool.name != "list" => Act::Read,
        ToolKind::Search => Act::Search,
        ToolKind::Edit => Act::Edit,
        _ => return,
    };
    let start = if tool.time.created > 0.0 { tool.time.created } else { message.created };
    // A call that a crash cut off has no end of its own; its message does.
    let end = tool.time.completed.or(if tool.state.is_live() { message.completed } else { Some(start) });
    let failed = matches!(tool.state, ToolState::Error { .. }) || (tool.state.is_live() && end.is_some());
    let mut push = |path: &str, delta: Delta| {
        let key = fold(path, root);
        if key.is_empty() || touches.last().is_some_and(|last| last.start == start && *last.key == *key) {
            return;
        }
        touches.push(Touch { key: key.into(), path: shown(path, root), act, start, end, failed, delta });
    };
    if let ToolState::Streaming { input } = &tool.state {
        if act != Act::Search
            && let Some(path) = early_path(input)
        {
            push(&path, Delta::default());
        }
        return;
    }
    let (input, metadata) = (tool.state.input().unwrap_or(&Value::Null), tool.state.metadata().unwrap_or(&Value::Null));
    match act {
        Act::Search => {
            for path in found(&tool.state, metadata).iter().take(SEARCH_FILES) {
                push(path, Delta::default());
            }
        }
        Act::Read => {
            if let Some(path) = path_in(input) {
                push(path, Delta::default());
            }
        }
        Act::Edit => {
            for (path, delta) in edits(input, metadata) {
                push(&path, delta);
            }
        }
    }
}

fn path_in(input: &Value) -> Option<&str> {
    ["path", "filePath", "file_path", "file"]
        .iter()
        .find_map(|key| input.get(key)?.as_str())
        .filter(|path| !path.is_empty())
}

/// The path from input that is still arriving, once its closing quote is there.
fn early_path(raw: &str) -> Option<String> {
    ["\"path\"", "\"filePath\"", "\"file_path\""].iter().find_map(|key| {
        let rest = raw[raw.find(key)? + key.len()..].trim_start().strip_prefix(':')?.trim_start();
        let mut parsed = serde_json::Deserializer::from_str(rest).into_iter::<String>();
        parsed.next()?.ok().filter(|path| !path.is_empty())
    })
}

/// The files a search showed: from its metadata, else from output like `path:12` or a `path:` heading.
fn found(state: &ToolState, metadata: &Value) -> Vec<String> {
    if let Some(files) = metadata.get("files").and_then(Value::as_array) {
        let mut seen = HashSet::new();
        return files.iter().filter_map(Value::as_str).filter(|path| seen.insert(*path)).map(str::to_owned).collect();
    }
    let mut paths: Vec<String> = Vec::new();
    for line in state.text().lines().take(400) {
        let path = match line.strip_suffix(':') {
            Some(heading) if !line.starts_with(char::is_whitespace) => heading,
            _ => {
                let Some((path, rest)) = split_line(line) else { continue };
                if !rest.starts_with(|c: char| c.is_ascii_digit()) {
                    continue;
                }
                path
            }
        };
        if path.contains(['/', '\\', '.']) && !path.contains(' ') && !paths.iter().any(|known| known == path) {
            paths.push(path.to_owned());
        }
    }
    paths
}

/// Splits `path:rest` and leaves the colon of a drive letter alone.
fn split_line(line: &str) -> Option<(&str, &str)> {
    let skip = if drive(line) { 2 } else { 0 };
    let at = line.get(skip..)?.find(':')? + skip;
    Some((&line[..at], &line[at + 1..]))
}

fn edits(input: &Value, metadata: &Value) -> Vec<(String, Delta)> {
    let count = |value: &Value, key: &str| value.get(key).and_then(Value::as_u64).unwrap_or_default() as u32;
    let files: Vec<_> = metadata
        .get("files")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|file| {
            let patch = file.get("patch").and_then(Value::as_str).unwrap_or_default();
            let delta =
                Delta { added: count(file, "additions"), removed: count(file, "deletions"), names: names(patch) };
            Some((file.get("file")?.as_str()?.to_owned(), delta))
        })
        .collect();
    if let Some(path) = path_in(input) {
        if let [(_, delta)] = files.as_slice() {
            return vec![(path.to_owned(), delta.clone())];
        }
        let patch = ["diff", "patch"].iter().find_map(|key| metadata.get(key)?.as_str());
        let delta = match patch {
            Some(patch) if metadata.get("additions").is_some() => Delta {
                added: count(metadata, "additions"),
                removed: count(metadata, "deletions"),
                names: names(patch),
            },
            Some(patch) => measure(patch),
            None => replaced(input),
        };
        return vec![(path.to_owned(), delta)];
    }
    if !files.is_empty() {
        return files;
    }
    let text = ["patchText", "patch", "input"].iter().find_map(|key| input.get(key)?.as_str()).unwrap_or_default();
    let mut paths: Vec<(String, String)> = Vec::new();
    for line in text.lines() {
        let named = ["*** Update File: ", "*** Add File: ", "*** Delete File: ", "*** Move to: ", "+++ b/"];
        match named.iter().find_map(|prefix| line.strip_prefix(prefix)) {
            Some(path) => paths.push((path.trim().to_owned(), String::new())),
            None => {
                if let Some((_, body)) = paths.last_mut() {
                    body.push_str(line);
                    body.push('\n');
                }
            }
        }
    }
    paths.into_iter().map(|(path, body)| (path, measure(&body))).collect()
}

/// Line counts from the replaced text, for a tool that reports no diff.
fn replaced(input: &Value) -> Delta {
    let text = |value: &Value, keys: &[&str]| {
        keys.iter().find_map(|key| value.get(key)?.as_str()).unwrap_or_default().to_owned()
    };
    let several = input.get("edits").and_then(Value::as_array);
    let pairs: Vec<&Value> = several.map_or_else(|| vec![input], |edits| edits.iter().collect());
    let mut patch = String::new();
    for pair in pairs {
        let (old, new) = (
            text(pair, &["oldString", "oldText", "old_string"]),
            text(pair, &["newString", "newText", "new_string", "content"]),
        );
        let (before, after): (HashSet<&str>, HashSet<&str>) = (old.lines().collect(), new.lines().collect());
        for line in old.lines().filter(|line| !after.contains(line)) {
            patch.push_str(&format!("-{line}\n"));
        }
        for line in new.lines().filter(|line| !before.contains(line)) {
            patch.push_str(&format!("+{line}\n"));
        }
    }
    measure(&patch)
}

fn measure(patch: &str) -> Delta {
    let count = |sign: char, header: &str| {
        patch.lines().filter(|line| line.starts_with(sign) && !line.starts_with(header)).count() as u32
    };
    Delta { added: count('+', "+++ "), removed: count('-', "--- "), names: names(patch) }
}

/// Names declared on changed lines, else in the hunk's own context.
fn names(patch: &str) -> Vec<String> {
    let declared = |changed: bool| {
        let mut names: Vec<String> = Vec::new();
        for line in patch.lines().filter(|line| !line.starts_with("+++ ") && !line.starts_with("--- ")) {
            let line = if line.starts_with(['+', '-']) == changed { line } else { continue };
            // A hunk header may end with the function it is in.
            let code = line.rsplit("@@").next().unwrap_or(line);
            if let Some(name) = declaration(code.trim_start_matches(['+', '-', ' ', '\t']))
                && !names.contains(&name)
                && names.len() < NAMES
            {
                names.push(name);
            }
        }
        names
    };
    let changed = declared(true);
    if changed.is_empty() { declared(false).into_iter().take(1).collect() } else { changed }
}

fn declaration(code: &str) -> Option<String> {
    const LEADS: [&str; 11] = [
        "export",
        "default",
        "async",
        "pub",
        "pub(crate)",
        "public",
        "private",
        "protected",
        "static",
        "abstract",
        "declare",
    ];
    let mut words = code.split_whitespace().skip_while(|word| LEADS.contains(word));
    let kind = words.next()?;
    let known = ["function", "function*", "class", "interface", "type", "enum", "fn", "def", "struct", "trait", "func"];
    // A constant counts only at the top level or when exported, or every local would be a name.
    let constant = ["const", "let"].contains(&kind) && code.starts_with("export");
    if !known.contains(&kind) && !constant {
        return None;
    }
    let name: String = words.next()?.chars().take_while(|c| c.is_alphanumeric() || *c == '_' || *c == '$').collect();
    (name.len() > 1).then_some(name)
}

fn drive(path: &str) -> bool {
    let bytes = path.as_bytes();
    bytes.len() > 1 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':'
}

fn slashed(path: &str, root: &str) -> String {
    let path = path.trim().trim_start_matches("file://");
    if drive(path) || drive(root) || path.starts_with(r"\\") || root.starts_with(r"\\") {
        return path.replace('\\', "/");
    }
    path.to_owned()
}

/// One spelling for every way to name a file: relative, absolute, `./`, `..`, either slash.
pub fn fold(path: &str, root: &str) -> String {
    let windows = drive(root) || drive(path.trim()) || root.starts_with(r"\\");
    let mut path = slashed(path, root);
    if path.is_empty() {
        return path;
    }
    if let Some(rest) = path.strip_prefix('/').filter(|rest| drive(rest)) {
        path = rest.to_owned();
    }
    let bytes = path.as_bytes();
    // Git Bash writes `C:\work` as `/c/work`.
    if windows && bytes.len() > 2 && bytes[0] == b'/' && bytes[1].is_ascii_alphabetic() && bytes[2] == b'/' {
        path = format!("{}:{}", &path[1..2], &path[2..]);
    }
    if !path.starts_with('/') && !drive(&path) {
        path = format!("{}/{path}", slashed(root, root));
    }
    let lead = if path.starts_with("//") {
        "//"
    } else if path.starts_with('/') {
        "/"
    } else {
        ""
    };
    let mut parts: Vec<&str> = Vec::new();
    for part in path.split('/') {
        match part {
            "" | "." => {}
            ".." => {
                parts.pop();
            }
            part => parts.push(part),
        }
    }
    let whole = format!("{lead}{}", parts.join("/"));
    if windows { whole.to_lowercase() } else { whole }
}

/// The path as people say it: relative to the folder when it is inside.
fn shown(path: &str, root: &str) -> String {
    let (key, base) = (fold(path, root), fold(root, root));
    let inside = key.strip_prefix(&base).and_then(|rest| rest.strip_prefix('/'));
    let Some(inside) = inside else { return slashed(path, root) };
    let plain = slashed(path, root);
    // Folding may have changed the case, so take the user's own spelling of the same tail.
    let tail = plain.len().checked_sub(inside.len()).and_then(|at| plain.get(at..));
    tail.filter(|tail| tail.eq_ignore_ascii_case(inside)).unwrap_or(inside).to_owned()
}

/// Which file uses which, from the code map.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Links {
    /// Folders whose map was read.
    pub roots: BTreeSet<String>,
    uses: HashMap<Key, HashSet<Key>>,
}

impl Links {
    pub fn add(&mut self, root: &str, files: &[GraphFile], nodes: &[GraphNode], edges: &[GraphEdge]) {
        self.roots.insert(fold(root, root));
        let file: HashMap<&str, Key> =
            files.iter().map(|file| (file.id.as_str(), Key::from(fold(&file.path, root)))).collect();
        let node: HashMap<&str, &Key> =
            nodes.iter().filter_map(|node| Some((node.id.as_str(), file.get(node.file.as_str())?))).collect();
        for edge in edges {
            if let (Some(from), Some(to)) = (node.get(edge.from.as_str()), node.get(edge.to.as_str()))
                && from != to
            {
                self.uses.entry((*from).clone()).or_default().insert((*to).clone());
            }
        }
    }

    pub fn covers(&self, root: &str) -> bool {
        self.roots.contains(&fold(root, root))
    }

    fn uses(&self, from: &str, to: &str) -> bool {
        self.uses.get(from).is_some_and(|known| known.contains(to))
    }
}

/// A file the user keeps for one agent.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Hold {
    pub agent: Id,
    pub since: Millis,
}

/// How sure and how bad a finding is, from worst to mildest.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Kind {
    /// Edits now from a copy that another agent has changed since.
    StaleEditing,
    /// Already edited from such a copy, so the other change may be gone.
    StaleEdited,
    /// Went into a file that the user keeps for another agent.
    Reserved,
    /// Holds an old copy and edits files.
    StaleCopy,
    /// Holds an old copy but has only read so far.
    StaleReader,
    BothEdited,
    Heading,
    Depends,
    /// The same file in two worktrees: no harm on disk, a conflict at merge time.
    Merge,
}

impl Kind {
    pub fn is_stale(self) -> bool {
        matches!(self, Self::StaleEditing | Self::StaleEdited | Self::StaleCopy | Self::StaleReader)
    }

    /// Worth a line above the stage, not only a row in the list.
    pub fn is_urgent(self) -> bool {
        self <= Self::StaleCopy || self == Self::BothEdited
    }

    fn heat(self) -> f32 {
        match self {
            Self::StaleEditing => 1.0,
            Self::StaleEdited => 0.95,
            Self::Reserved => 0.9,
            Self::StaleCopy => 0.8,
            Self::StaleReader => 0.62,
            Self::BothEdited => 0.7,
            Self::Heading => 0.45,
            Self::Depends => 0.4,
            Self::Merge => 0.3,
        }
    }
}

/// One dated fact behind a finding.
#[derive(Clone, Debug, PartialEq)]
pub struct Fact {
    pub agent: Id,
    pub text: String,
    pub at: Millis,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Finding {
    /// Changes when the problem gets worse or happens again, so a dismissed line can come back for a new reason.
    pub key: String,
    pub kind: Kind,
    pub file: Key,
    /// The file on the other side of a dependency.
    pub other_file: Option<Key>,
    /// Who should hear about it.
    pub who: Id,
    pub other: Id,
    pub title: String,
    /// One sentence that stands alone. It holds no age, so it stays the same while time passes.
    pub line: String,
    pub facts: Vec<Fact>,
    pub steer: String,
    pub at: Millis,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Agent {
    pub id: Id,
    pub name: String,
    pub project: String,
    pub live: bool,
    /// Open findings that this agent should act on.
    pub findings: usize,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Spot {
    pub key: Key,
    pub path: String,
    pub project: String,
    /// 0 when nobody else is near, 1 when an agent overwrites another right now.
    pub heat: f32,
    pub held_by: Option<Id>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Beam {
    pub agent: usize,
    pub spot: usize,
    pub edited: bool,
    /// The call is running now.
    pub live: bool,
    /// The agent's copy is older than the file.
    pub stale: bool,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Report {
    pub findings: Vec<Finding>,
    pub agents: Vec<Agent>,
    pub spots: Vec<Spot>,
    pub beams: Vec<Beam>,
}

impl Report {
    pub fn agent(&self, id: &str) -> Option<&Agent> {
        self.agents.iter().find(|agent| *agent.id == *id)
    }

    pub fn spot(&self, key: &str) -> Option<&Spot> {
        self.spots.iter().find(|spot| *spot.key == *key)
    }

    /// The part of the report about one project.
    pub fn only(&self, project: &str) -> Self {
        let place = |keep: Vec<bool>| {
            let mut places = Vec::with_capacity(keep.len());
            let mut next = 0;
            for keep in keep {
                places.push(keep.then_some(next));
                next += usize::from(keep);
            }
            places
        };
        let agents = place(self.agents.iter().map(|agent| agent.project == project).collect());
        let spots = place(self.spots.iter().map(|spot| spot.project == project).collect());
        Self {
            findings: self
                .findings
                .iter()
                .filter(|finding| self.agent(&finding.who).is_some_and(|agent| agent.project == project))
                .cloned()
                .collect(),
            agents: self.agents.iter().filter(|agent| agent.project == project).cloned().collect(),
            spots: self.spots.iter().filter(|spot| spot.project == project).cloned().collect(),
            beams: self
                .beams
                .iter()
                .filter_map(|beam| Some(Beam { agent: agents[beam.agent]?, spot: spots[beam.spot]?, ..*beam }))
                .collect(),
        }
    }
}

/// What a scan looks at besides the traces.
#[derive(Clone, Copy, Debug)]
pub struct Scope<'a> {
    pub links: &'a Links,
    pub holds: &'a BTreeMap<String, Hold>,
    pub moment: Millis,
    /// The moment is one the user went back to, so "running" is judged from the transcript.
    pub past: bool,
}

pub fn scan(traces: &[Trace], scope: Scope<'_>) -> Report {
    let moment = scope.moment;
    let working: Vec<bool> = traces.iter().map(|trace| trace.working(moment, scope.past)).collect();
    let mut by_file: BTreeMap<&str, Vec<usize>> = BTreeMap::new();
    let mut paths: HashMap<&str, &str> = HashMap::new();
    for (ix, trace) in traces.iter().enumerate() {
        for touch in trace.touches.iter().filter(|touch| touch.start <= moment) {
            let users = by_file.entry(&touch.key).or_default();
            if users.last() != Some(&ix) {
                users.push(ix);
            }
            paths.entry(&touch.key).or_insert(&touch.path);
        }
    }
    let look = Look { traces, working: &working, paths: &paths, moment };
    let mut findings = Vec::new();
    for (key, users) in &by_file {
        look.shared(key, users, scope.holds.get(*key), &mut findings);
    }
    look.dependencies(scope.links, &mut findings);
    look.worktrees(&mut findings);
    findings.sort_by(|a, b| (a.kind, Reverse(a.at as u64), &a.key).cmp(&(b.kind, Reverse(b.at as u64), &b.key)));

    let shown: Vec<usize> = (0..traces.len())
        .filter(|&ix| working[ix] || findings.iter().any(|finding| finding.other == traces[ix].id))
        .collect();
    let agents: Vec<Agent> = shown
        .iter()
        .map(|&ix| Agent {
            id: traces[ix].id.clone(),
            name: traces[ix].name.clone(),
            project: traces[ix].project.clone(),
            live: working[ix],
            findings: findings.iter().filter(|finding| finding.who == traces[ix].id).count(),
        })
        .collect();
    let (spots, beams) = look.spots(&shown, &findings, scope.holds);
    Report { findings, agents, spots, beams }
}

struct Look<'a> {
    traces: &'a [Trace],
    working: &'a [bool],
    paths: &'a HashMap<&'a str, &'a str>,
    moment: Millis,
}

impl Look<'_> {
    fn path(&self, key: &str) -> String {
        self.paths.get(key).map_or_else(|| key.to_owned(), |path| (*path).to_owned())
    }

    /// Problems between agents that touch one and the same file on disk.
    fn shared(&self, key: &str, users: &[usize], hold: Option<&Hold>, findings: &mut Vec<Finding>) {
        let hold = hold.filter(|hold| {
            self.traces.iter().zip(self.working).any(|(trace, working)| trace.id == hold.agent && *working)
        });
        let mut stale = HashSet::new();
        for &ix in users.iter().filter(|&&ix| self.working[ix]) {
            if let Some(hold) = hold
                && let Some(finding) = self.trespass(key, ix, hold)
            {
                findings.push(finding);
            }
            if let Some((finding, other)) = self.stale(key, ix, users) {
                stale.extend([(ix, other), (other, ix)]);
                findings.push(finding);
            }
        }
        for (at, &a) in users.iter().enumerate() {
            for &b in &users[at + 1..] {
                if stale.contains(&(a, b)) || !(self.working[a] || self.working[b]) {
                    continue;
                }
                if let Some(finding) = self.both(key, a, b).or_else(|| self.heading(key, a, b)) {
                    findings.push(finding);
                }
            }
        }
    }

    /// `ix` holds a copy that another agent has changed since. The latest such change counts.
    fn stale(&self, key: &str, ix: usize, users: &[usize]) -> Option<(Finding, usize)> {
        let (moment, trace) = (self.moment, &self.traces[ix]);
        let read = trace.on(key).filter(|touch| touch.act == Act::Read).filter_map(|touch| touch.done(moment)).last();
        // An agent that wrote the file without reading it knows its own version.
        let wrote = || trace.on(key).filter(|touch| touch.act == Act::Edit).find_map(|touch| touch.done(moment));
        let seen = read.or_else(wrote)?;
        let (other, change, changed) = users
            .iter()
            .filter(|&&other| other != ix)
            .filter_map(|&other| {
                let (touch, end) = self.traces[other].last_edit(key, moment)?;
                (end > seen).then_some((other, touch, end))
            })
            .max_by(|a, b| a.2.total_cmp(&b.2))?;
        let (path, them) = (self.path(key), &self.traces[other].name);
        let (file, me) = (file_name(&path), &trace.name);
        let editing = trace.editing(key, moment);
        let after = trace.last_edit(key, moment).filter(|(_, end)| *end > changed);
        let gap = |at: Millis| span((at - changed).max(0.0));
        let what = change.delta.describe();
        let what = if what.is_empty() { "changed it".to_owned() } else { what };
        let mut facts = vec![
            Fact {
                agent: trace.id.clone(),
                text: format!("{me} {} {file}", if read.is_some() { "read" } else { "wrote" }),
                at: seen,
            },
            Fact { agent: self.traces[other].id.clone(), text: format!("{them} {what}"), at: changed },
        ];
        let (kind, title, line, steer) = if let Some(touch) = editing {
            facts.push(Fact { agent: trace.id.clone(), text: format!("{me} started to edit it"), at: touch.start });
            (
                Kind::StaleEditing,
                format!("{me} is editing {file} from an old copy"),
                format!("{me} is editing {file} from an old copy. {them} changed it {} earlier.", gap(touch.start)),
                format!(
                    "{path} changed after you read it, and you are editing it now. Read it again before you go on, and keep the new change. {them} {what}."
                ),
            )
        } else if let Some((_, end)) = after {
            facts.push(Fact { agent: trace.id.clone(), text: format!("{me} edited it without a new read"), at: end });
            (
                Kind::StaleEdited,
                format!("{me} edited {file} from an old copy"),
                format!("{me} edited {file} from an old copy. {them} had changed it {} before.", gap(end)),
                format!(
                    "You edited {path} from an old copy. {them} {what} {} before your edit. Read the file again and make sure that change is still there.",
                    gap(end)
                ),
            )
        } else if trace.writes(moment) {
            (
                Kind::StaleCopy,
                format!("{me} has an old copy of {file}"),
                format!("{me} has an old copy of {file}. {them} changed it since."),
                format!("{path} changed after you read it. Read it again before you edit it. {them} {what}."),
            )
        } else {
            (
                Kind::StaleReader,
                format!("{me} read {file} before it changed"),
                format!("{me} read {file} before {them} changed it."),
                format!("{path} changed after you read it. Read it again if you still rely on it. {them} {what}."),
            )
        };
        let finding = Finding {
            key: format!("radar:{kind:?}:{}:{key}:{}", trace.id, changed as u64),
            kind,
            file: key.into(),
            other_file: None,
            who: trace.id.clone(),
            other: self.traces[other].id.clone(),
            title,
            line,
            facts,
            steer,
            at: editing.map(|touch| touch.start).or(after.map(|(_, end)| end)).unwrap_or(changed),
        };
        Some((finding, other))
    }

    fn trespass(&self, key: &str, ix: usize, hold: &Hold) -> Option<Finding> {
        let trace = &self.traces[ix];
        if trace.id == hold.agent {
            return None;
        }
        let touch = trace
            .on(key)
            .filter(|touch| touch.act != Act::Search && touch.start >= hold.since && touch.start <= self.moment)
            .last()?;
        let keeper = self.traces.iter().find(|trace| trace.id == hold.agent)?;
        let (path, me) = (self.path(key), &trace.name);
        let verb = if touch.act == Act::Edit { "edited" } else { "read" };
        let file = file_name(&path);
        Some(Finding {
            key: format!("radar:Reserved:{}:{key}:{verb}", trace.id),
            kind: Kind::Reserved,
            file: key.into(),
            other_file: None,
            who: trace.id.clone(),
            other: hold.agent.clone(),
            title: format!("{me} {verb} {file}, which you keep for {}", keeper.name),
            line: format!("{me} {verb} {file}. You keep that file for {}.", keeper.name),
            facts: vec![
                Fact {
                    agent: hold.agent.clone(),
                    text: format!("You kept {file} for {}", keeper.name),
                    at: hold.since,
                },
                Fact { agent: trace.id.clone(), text: format!("{me} {verb} it"), at: touch.start },
            ],
            steer: format!(
                "Do not edit {path} for now. It is kept for {}. If you need a change there, say which one and go on with something else.",
                keeper.name
            ),
            at: touch.start,
        })
    }

    fn both(&self, key: &str, a: usize, b: usize) -> Option<Finding> {
        let (first, second) = (&self.traces[a], &self.traces[b]);
        let (one, two) = (first.last_edit(key, self.moment)?, second.last_edit(key, self.moment)?);
        if self.moment - one.1.min(two.1) > RECENT {
            return None;
        }
        let ((early, before), (late, after)) = if one.1 <= two.1 { ((a, one), (b, two)) } else { ((b, two), (a, one)) };
        // The one who still works is the one who can act on it.
        let (who, other) = if self.working[early] { (early, late) } else { (late, early) };
        let (who, other) = (&self.traces[who], &self.traces[other]);
        let path = self.path(key);
        let (file, early, late) = (file_name(&path), &self.traces[early], &self.traces[late]);
        let edited = |trace: &Trace, (touch, at): (&Touch, Millis)| {
            let what = touch.delta.describe();
            let text = if what.is_empty() {
                format!("{} edited {file}", trace.name)
            } else {
                format!("{} {what}", trace.name)
            };
            Fact { agent: trace.id.clone(), text, at }
        };
        Some(Finding {
            key: format!(
                "radar:BothEdited:{}:{}:{key}",
                early.id.clone().min(late.id.clone()),
                late.id.clone().max(early.id.clone())
            ),
            kind: Kind::BothEdited,
            file: key.into(),
            other_file: None,
            who: who.id.clone(),
            other: other.id.clone(),
            title: format!("{} and {} both edit {file}", early.name, late.name),
            line: format!("{} and {} both edited {file}, {} apart.", early.name, late.name, span(after.1 - before.1)),
            facts: vec![edited(early, before), edited(late, after)],
            steer: format!(
                "{} also edits {path}. Read it again before each edit, keep your changes small and leave theirs in place.",
                other.name
            ),
            at: after.1,
        })
    }

    /// One agent looks at a file that another one is working in.
    fn heading(&self, key: &str, a: usize, b: usize) -> Option<Finding> {
        let view = |ix: usize| {
            let looks = self.traces[ix].on(key).filter(|touch| touch.act != Act::Edit && touch.start <= self.moment);
            looks.last().filter(|touch| self.working[ix] && !touch.failed && self.moment - touch.start <= HEADING)
        };
        let work = |ix: usize| {
            let now = self.traces[ix].editing(key, self.moment).map(|touch| (touch, touch.start, true));
            now.or_else(|| self.traces[ix].last_edit(key, self.moment).map(|(touch, end)| (touch, end, false)))
                .filter(|(_, at, _)| self.moment - at <= HEADING)
        };
        let (reader, seen, writer, (_, at, now)) = [(a, b), (b, a)]
            .into_iter()
            .find_map(|(reader, writer)| Some((reader, view(reader)?, writer, work(writer)?)))?;
        let (me, them, path) = (&self.traces[reader], &self.traces[writer], self.path(key));
        let file = file_name(&path);
        let looked = if seen.act == Act::Read { "read" } else { "found it in a search" };
        let does = if now { "is editing it now" } else { "edited it" };
        Some(Finding {
            key: format!("radar:Heading:{}:{}:{key}", me.id, them.id),
            kind: Kind::Heading,
            file: key.into(),
            other_file: None,
            who: me.id.clone(),
            other: them.id.clone(),
            title: format!("{} is heading for {file}", me.name),
            line: format!("{} is heading for {file}, where {} is working.", me.name, them.name),
            facts: vec![
                Fact { agent: them.id.clone(), text: format!("{} {does}", them.name), at },
                Fact {
                    agent: me.id.clone(),
                    text: if seen.act == Act::Read {
                        format!("{} read {file}", me.name)
                    } else {
                        format!("{} {looked}", me.name)
                    },
                    at: seen.start,
                },
            ],
            steer: format!(
                "{} is working in {path}. Leave that file to them, or read it again right before you edit it.",
                them.name
            ),
            at: at.max(seen.start),
        })
    }

    /// An edited file that uses a file another agent changed. The agent on the using side can break.
    fn dependencies(&self, links: &Links, findings: &mut Vec<Finding>) {
        let mut edited: Vec<(usize, &str, &Touch, Millis)> = Vec::new();
        for (ix, trace) in self.traces.iter().enumerate() {
            let keys: BTreeSet<&str> =
                trace.touches.iter().filter(|touch| touch.act == Act::Edit).map(|touch| &*touch.key).collect();
            for key in keys {
                if let Some((touch, end)) = trace.last_edit(key, self.moment)
                    && self.moment - end <= RECENT
                {
                    edited.push((ix, key, touch, end));
                }
            }
        }
        let mut best: BTreeMap<(usize, &str, usize), (&str, &Touch, Millis, Millis)> = BTreeMap::new();
        for &(me, mine, _, own_end) in edited.iter().filter(|(ix, ..)| self.working[*ix]) {
            for &(them, theirs, change, end) in &edited {
                if me == them || mine == theirs || !links.uses(mine, theirs) {
                    continue;
                }
                // Someone who read the new version already knows.
                let read =
                    |touch: &&Touch| touch.act == Act::Read && touch.done(self.moment).is_some_and(|at| at > end);
                if self.traces[me].on(theirs).any(|touch| read(&touch)) {
                    continue;
                }
                let slot = best.entry((me, mine, them)).or_insert((theirs, change, end, own_end));
                if end > slot.2 {
                    *slot = (theirs, change, end, own_end);
                }
            }
        }
        for ((me, mine, them), (theirs, change, end, own_end)) in best {
            let (me, them) = (&self.traces[me], &self.traces[them]);
            let (path, used) = (self.path(mine), self.path(theirs));
            let (file, source) = (file_name(&path), file_name(&used));
            let what = change.delta.describe();
            let what = if what.is_empty() { "changed it".to_owned() } else { what };
            findings.push(Finding {
                key: format!("radar:Depends:{}:{}:{mine}:{theirs}", me.id, them.id),
                kind: Kind::Depends,
                file: mine.into(),
                other_file: Some(theirs.into()),
                who: me.id.clone(),
                other: them.id.clone(),
                title: format!("{file} uses {source}, which {} changed", them.name),
                line: format!("{} edits {file}, which uses {source}. {} changed that file.", me.name, them.name),
                facts: vec![
                    Fact { agent: me.id.clone(), text: format!("{} edited {file}", me.name), at: own_end },
                    Fact { agent: them.id.clone(), text: format!("{} {} in {source}", them.name, what.replace("changed it (", "changed lines (")), at: end },
                ],
                steer: format!(
                    "{path} uses {used}, and {} {what} there. Read {used} before you go on and check that your code still fits.",
                    them.name
                ),
                at: end,
            });
        }
    }

    fn worktrees(&self, findings: &mut Vec<Finding>) {
        let mut same: BTreeMap<(&str, String), Vec<(usize, &Touch, Millis)>> = BTreeMap::new();
        for (ix, trace) in self.traces.iter().enumerate() {
            let root = fold(&trace.root, &trace.root);
            let keys: BTreeSet<&str> =
                trace.touches.iter().filter(|touch| touch.act == Act::Edit).map(|touch| &*touch.key).collect();
            for key in keys {
                let Some(inside) = key.strip_prefix(root.as_str()).and_then(|rest| rest.strip_prefix('/')) else {
                    continue;
                };
                if let Some((touch, end)) = trace.last_edit(key, self.moment)
                    && self.moment - end <= 6.0 * RECENT
                {
                    same.entry((&trace.project, inside.to_owned())).or_default().push((ix, touch, end));
                }
            }
        }
        for edits in same.values() {
            for (at, one) in edits.iter().enumerate() {
                for two in &edits[at + 1..] {
                    if one.1.key == two.1.key || !(self.working[one.0] || self.working[two.0]) {
                        continue;
                    }
                    let (who, other) = if self.working[one.0] { (one, two) } else { (two, one) };
                    let (me, them) = (&self.traces[who.0], &self.traces[other.0]);
                    let path = &who.1.path;
                    let file = file_name(path);
                    let fact = |trace: &Trace, at| Fact {
                        agent: trace.id.clone(),
                        text: format!("{} edited it in {}", trace.name, file_name(&slashed(&trace.root, &trace.root))),
                        at,
                    };
                    findings.push(Finding {
                        key: format!("radar:Merge:{}:{}:{}", me.id, them.id, who.1.key),
                        kind: Kind::Merge,
                        file: who.1.key.clone(),
                        other_file: Some(other.1.key.clone()),
                        who: me.id.clone(),
                        other: them.id.clone(),
                        title: format!("{file} changes in two worktrees"),
                        line: format!("{} and {} edit {file} in separate worktrees. It will meet at merge time.", me.name, them.name),
                        facts: vec![fact(me, who.2), fact(them, other.2)],
                        steer: format!(
                            "{} edits {path} in another worktree. Keep your change there small, so the two merge cleanly.",
                            them.name
                        ),
                        at: who.2.max(other.2),
                    });
                }
            }
        }
    }

    fn spots(&self, shown: &[usize], findings: &[Finding], holds: &BTreeMap<String, Hold>) -> (Vec<Spot>, Vec<Beam>) {
        let mut heat: HashMap<&str, f32> = HashMap::new();
        for finding in findings {
            for key in [Some(&finding.file), finding.other_file.as_ref()].into_iter().flatten() {
                let slot = heat.entry(key).or_default();
                *slot = slot.max(finding.kind.heat());
            }
        }
        let recent = |touch: &&Touch| {
            let at = touch.done(self.moment).unwrap_or(touch.start);
            touch.act != Act::Search && !touch.failed && touch.start <= self.moment && self.moment - at <= HEADING
        };
        // Where each agent is right now shows too, so the radar is not empty while all is well.
        for &ix in shown.iter().filter(|&&ix| self.working[ix]) {
            for touch in self.traces[ix].touches.iter().rev().filter(recent).take(2) {
                heat.entry(&touch.key).or_insert(0.0);
            }
        }
        for key in holds.keys() {
            if let Some((known, _)) = self.paths.get_key_value(key.as_str()) {
                heat.entry(known).or_insert(0.1);
            }
        }
        let mut hot: Vec<(&str, f32)> = heat.into_iter().collect();
        hot.sort_by(|a, b| b.1.total_cmp(&a.1).then(a.0.cmp(b.0)));
        let mut spots = Vec::new();
        let mut beams = Vec::new();
        for (key, heat) in hot.into_iter().take(FILES) {
            let users: Vec<_> =
                shown.iter().enumerate().filter_map(|(at, &ix)| Some((at, self.beam(ix, key, findings)?))).collect();
            let Some((first, _)) = users.first() else { continue };
            let spot = spots.len();
            beams.extend(users.iter().map(|&(agent, beam)| Beam { agent, spot, ..beam }));
            spots.push(Spot {
                key: key.into(),
                path: self.path(key),
                project: self.traces[shown[*first]].project.clone(),
                heat,
                held_by: holds.get(key).map(|hold| hold.agent.clone()),
            });
        }
        (spots, beams)
    }

    fn beam(&self, ix: usize, key: &str, findings: &[Finding]) -> Option<Beam> {
        let trace = &self.traces[ix];
        let mine = || trace.on(key).filter(|touch| touch.start <= self.moment && !touch.failed);
        mine().next()?;
        Some(Beam {
            agent: 0,
            spot: 0,
            edited: mine().any(|touch| touch.act == Act::Edit),
            live: mine().any(|touch| touch.open(self.moment)),
            stale: findings
                .iter()
                .any(|finding| finding.kind.is_stale() && finding.who == trace.id && *finding.file == *key),
        })
    }
}

/// Where everything sits on a round radar of radius 1: agents on the rim, hot files near the middle.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Plan {
    pub agents: Vec<(f32, f32)>,
    pub spots: Vec<(f32, f32)>,
}

pub fn arrange(report: &Report) -> Plan {
    let count = report.agents.len().max(1) as f32;
    let angle = |ix: usize| ix as f32 / count * TAU - PI * 0.5 + if report.agents.len() == 2 { PI * 0.5 } else { 0.0 };
    let agents: Vec<(f32, f32)> = (0..report.agents.len()).map(|ix| (angle(ix).cos(), angle(ix).sin())).collect();
    let mut spots: Vec<(f32, f32)> = report
        .spots
        .iter()
        .enumerate()
        .map(|(ix, spot)| {
            let (mut x, mut y) = (0.0, 0.0);
            for beam in report.beams.iter().filter(|beam| beam.spot == ix) {
                x += agents[beam.agent].0;
                y += agents[beam.agent].1;
            }
            // Agents on opposite sides cancel out; the index then picks a direction that never changes.
            let turn = if x.hypot(y) < 0.05 { ix as f32 * 2.4 } else { y.atan2(x) };
            let reach = 0.7 - spot.heat * 0.6;
            (turn.cos() * reach, turn.sin() * reach)
        })
        .collect();
    for _ in 0..60 {
        for a in 0..spots.len() {
            for b in a + 1..spots.len() {
                let (dx, dy) = (spots[b].0 - spots[a].0, spots[b].1 - spots[a].1);
                // Labels are wide and low, so neighbours need more room above and below than their dots do.
                let (dx, dy) =
                    if dx.hypot(dy) < 1e-3 { ((b as f32).cos() * 1e-3, (b as f32).sin() * 1e-3) } else { (dx, dy) };
                let apart = dx.hypot(dy);
                let push = (0.26 - apart).max(0.0) * 0.5;
                let (px, py) = (dx / apart * push, dy / apart * push);
                spots[a] = (spots[a].0 - px, spots[a].1 - py);
                spots[b] = (spots[b].0 + px, spots[b].1 + py);
            }
        }
        for spot in &mut spots {
            let out = spot.0.hypot(spot.1);
            if out > 0.76 {
                *spot = (spot.0 / out * 0.76, spot.1 / out * 0.76);
            }
        }
    }
    Plan { agents, spots }
}

pub fn file_name(path: &str) -> &str {
    path.rsplit('/').next().unwrap_or(path)
}

fn listed(names: &[String]) -> String {
    match names {
        [] => String::new(),
        [one] => one.clone(),
        [head @ .., last] => format!("{} and {last}", head.join(", ")),
    }
}

/// "22s", "4m", "2h".
fn span(ms: f64) -> String {
    match (ms / 1_000.0).round() as u64 {
        seconds @ 0..60 => format!("{}s", seconds.max(1)),
        seconds @ 60..3600 => format!("{}m", seconds / 60),
        seconds => format!("{}h", seconds / 3600),
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;
    use crate::busy::{self, *};
    use crate::store::Store;

    const NOW: f64 = 1_767_225_600_000.0;

    fn at(seconds: f64) -> Store {
        let seed = busy::seed(NOW);
        let mut store = Store::default();
        store.set_sessions(seed.sessions);
        for (session, messages) in seed.messages {
            store.set_messages(&session, messages, None);
        }
        let mut clock = 0;
        for beat in busy::script(NOW) {
            clock += beat.after;
            if clock as f64 > seconds * 1_000.0 {
                break;
            }
            store.apply(&beat.event);
        }
        store
    }

    fn traces(store: &Store) -> Vec<Trace> {
        store.sessions.values().map(|session| Trace::of(session, &store.transcripts[&session.info.id])).collect()
    }

    fn links() -> Links {
        let seed = busy::seed(NOW);
        let mut links = Links::default();
        links.add(r"C:\work\harbor", &seed.files, &seed.nodes, &seed.edges);
        links
    }

    fn report(store: &Store, seconds: f64) -> Report {
        look(&traces(store), seconds, &links(), &BTreeMap::new())
    }

    fn look(traces: &[Trace], seconds: f64, links: &Links, holds: &BTreeMap<String, Hold>) -> Report {
        scan(traces, Scope { links, holds, moment: NOW + seconds * 1_000.0, past: false })
    }

    fn on<'a>(report: &'a Report, who: &str, file: &str) -> Option<&'a Finding> {
        report.findings.iter().find(|finding| *finding.who == *who && finding.file.ends_with(file))
    }

    #[test]
    fn a_copy_goes_stale_when_another_agent_edits_the_file() {
        let before = report(&at(4.0), 4.0);
        assert!(!before.findings.iter().any(|finding| finding.kind.is_stale()), "{:#?}", before.findings);

        let after = report(&at(9.0), 9.0);
        let finding = on(&after, REFRESH_CLIENT, CONFLICT_FILE).expect("client copy is old");
        assert_eq!((finding.kind, &*finding.other), (Kind::StaleCopy, REFRESH_SERVER));
        assert_eq!(after.findings[0].key, finding.key, "the agent that edits comes before the one that reads");
        assert!(finding.steer.starts_with("src/auth/session.ts changed after you read it."), "{}", finding.steer);
        assert!(finding.steer.contains("Server side changed createSession ("), "{}", finding.steer);
        assert_eq!(on(&after, REFRESH, CONFLICT_FILE).map(|finding| finding.kind), Some(Kind::StaleReader));
        assert!(on(&after, REFRESH_SERVER, CONFLICT_FILE).is_none());
    }

    #[test]
    fn editing_from_the_old_copy_is_the_strongest_finding() {
        // The demo names the file last, so the edit is known only just before it lands.
        let during = (0..80)
            .map(|step| 29.8 + f64::from(step) * 0.02)
            .map(|seconds| report(&at(seconds), seconds))
            .find(|report| report.findings[0].kind == Kind::StaleEditing)
            .expect("the edit is seen while it runs");
        let finding = &during.findings[0];
        assert_eq!(&*finding.who, REFRESH_CLIENT);
        assert!(
            finding.line.starts_with("Client side is editing session.ts from an old copy. Server side changed it 2")
        );

        let done = report(&at(36.0), 36.0);
        let finding = &done.findings[0];
        assert_eq!((finding.kind, &*finding.who), (Kind::StaleEdited, REFRESH_CLIENT));
        let back = on(&done, REFRESH_SERVER, CONFLICT_FILE).expect("the server's copy is old now too");
        assert_eq!((back.kind, &*back.other), (Kind::StaleCopy, REFRESH_CLIENT));
        assert!(done.spot("c:/work/harbor/src/auth/session.ts").unwrap().heat > 0.9);
    }

    #[test]
    fn reading_again_clears_it() {
        let store = at(9.0);
        let mut traces = traces(&store);
        let client = traces.iter_mut().find(|trace| *trace.id == *REFRESH_CLIENT).unwrap();
        let mut again = client.on("c:/work/harbor/src/auth/session.ts").next().unwrap().clone();
        (again.start, again.end) = (NOW + 9_500.0, Some(NOW + 9_900.0));
        client.touches.push(again);
        let report = look(&traces, 10.0, &links(), &BTreeMap::new());
        let finding = on(&report, REFRESH_CLIENT, CONFLICT_FILE).expect("still in the same place");
        assert_eq!(finding.kind, Kind::Heading);
    }

    #[test]
    fn a_dependency_needs_the_code_map() {
        let store = at(20.0);
        let finds = |links: &Links| {
            let report = look(&traces(&store), 20.0, links, &BTreeMap::new());
            report.findings.into_iter().find(|finding| finding.kind == Kind::Depends && *finding.who == *SEARCH)
        };
        let finding = finds(&links()).expect("search-service.ts uses session.ts");
        assert!(finding.file.ends_with(DEPENDENT_FILE));
        assert!(finding.other_file.as_deref().is_some_and(|file| file.ends_with(CONFLICT_FILE)));
        assert_eq!(finds(&Links::default()), None);
    }

    #[test]
    fn finished_agents_are_not_warned() {
        for seconds in [0.0, 30.0, 60.0, 105.0] {
            let report = report(&at(seconds), seconds);
            for finding in &report.findings {
                assert!(report.agent(&finding.who).is_some_and(|agent| agent.live), "{}", finding.title);
                assert!(!finding.steer.is_empty() && finding.facts.len() >= 2);
            }
            let keys: HashSet<_> = report.findings.iter().map(|finding| &finding.key).collect();
            assert_eq!(keys.len(), report.findings.len());
        }
    }

    #[test]
    fn the_past_shows_what_was_known_then() {
        let traces = traces(&at(105.0));
        let (links, holds) = (links(), BTreeMap::new());
        let then = |seconds: f64| {
            let scope = Scope { links: &links, holds: &holds, moment: NOW + seconds * 1_000.0, past: true };
            on(&scan(&traces, scope), REFRESH_CLIENT, CONFLICT_FILE).map(|finding| finding.kind)
        };
        assert_eq!(then(9.0), Some(Kind::StaleCopy));
        assert_eq!(then(30.5), Some(Kind::StaleEditing));
        assert_eq!(then(36.0), Some(Kind::StaleEdited));
    }

    #[test]
    fn separate_worktrees_meet_only_at_merge_time() {
        let mut store = at(36.0);
        for session in store.sessions.values_mut().filter(|session| *session.info.id == *REFRESH_CLIENT) {
            session.info.location.directory = r"C:\work\harbor-client".into();
        }
        let report = report(&store, 36.0);
        let merge = report.findings.iter().find(|finding| finding.kind == Kind::Merge).expect("merge finding");
        assert!(merge.file.ends_with(CONFLICT_FILE));
        assert!(!report.findings.iter().any(|finding| finding.kind.is_stale() && *finding.who == *REFRESH_CLIENT));
    }

    #[test]
    fn a_reserved_file_warns_the_others() {
        let key = "c:/work/harbor/src/auth/passkey-client.ts".to_owned();
        let holds = BTreeMap::from([(key.clone(), Hold { agent: Id::from(SEARCH), since: NOW })]);
        let report = look(&traces(&at(9.0)), 9.0, &links(), &holds);
        let finding = report.findings.iter().find(|finding| finding.kind == Kind::Reserved).expect("client goes in");
        assert_eq!((&*finding.who, &*finding.other), (REFRESH_CLIENT, SEARCH));
        assert_eq!(report.spot(&key).unwrap().held_by.as_deref(), Some(SEARCH));
    }

    #[test]
    fn one_project_can_stand_alone() {
        let whole = report(&at(40.0), 40.0);
        let harbor = whole.only("proj_harbor");
        assert!(harbor.agents.len() < whole.agents.len() && !harbor.beams.is_empty());
        for beam in &harbor.beams {
            assert!(beam.agent < harbor.agents.len() && beam.spot < harbor.spots.len());
        }
        let plan = arrange(&harbor);
        assert_eq!((plan.agents.len(), plan.spots.len()), (harbor.agents.len(), harbor.spots.len()));
        assert!(plan.spots.iter().all(|(x, y)| x.hypot(*y) <= 0.8));
        assert_eq!(plan, arrange(&harbor));
    }

    #[test]
    fn one_file_has_one_key() {
        let root = r"C:\Work\Harbor";
        for path in [
            "src/auth/session.ts",
            r".\src\auth\Session.ts",
            r"c:\work\harbor\src\auth\session.ts",
            "/c/Work/harbor/src/http/../auth/session.ts",
            "file:///C:/Work/Harbor/src/auth/session.ts",
        ] {
            assert_eq!(fold(path, root), "c:/work/harbor/src/auth/session.ts", "{path}");
        }
        assert_eq!(fold("Src/a.rs", "/home/me/app/"), "/home/me/app/Src/a.rs");
        assert_ne!(fold("src/a.rs", "/home/me/app"), fold("Src/a.rs", "/home/me/app"));
        assert_eq!(shown(r"C:\Work\Harbor\src\Auth\session.ts", root), "src/Auth/session.ts");
        assert_eq!(shown("/etc/hosts", "/home/me/app"), "/etc/hosts");
    }

    #[test]
    fn edits_are_read_from_every_tool_shape() {
        let patch = "@@ -1,2 +1,3 @@\n-export function dock() {}\n+export function dock(x: number) {}\n+const b = 1;";
        let real = json!({"files": [{"file": "a.ts", "patch": patch, "additions": 2, "deletions": 1}]});
        let one = edits(&json!({"path": "a.ts", "oldString": "x", "newString": "y"}), &real);
        assert_eq!(one[0].1, Delta { added: 2, removed: 1, names: vec!["dock".into()] });

        let old = edits(&json!({"filePath": "a.ts", "oldText": "a\nb", "newText": "a\nc\nd"}), &Value::Null);
        assert_eq!((old[0].1.added, old[0].1.removed), (2, 1));
        let write = edits(&json!({"path": "a.ts", "content": "pub fn go() {}\n"}), &Value::Null);
        assert_eq!((write[0].1.added, write[0].1.names.as_slice()), (1, &["go".to_owned()][..]));

        let text = "*** Begin Patch\n*** Update File: src/a.ts\n@@\n-one\n+two\n*** Add File: src/b.ts\n+class Boat {}\n*** End Patch";
        let two = edits(&json!({"patchText": text}), &Value::Null);
        assert_eq!(two.iter().map(|(path, _)| path.as_str()).collect::<Vec<_>>(), ["src/a.ts", "src/b.ts"]);
        assert_eq!(two[1].1.names, ["Boat"]);
    }

    #[test]
    fn searches_and_streaming_calls_name_their_files() {
        let output = "Found 2 matches\n/app/src/a.ts:\n  Line 3: x\n\nsrc/b.ts:14: y\nC:\\app\\c.ts:9 z";
        let content = vec![ToolContent::Text { text: output.into() }];
        let state = ToolState::Completed { input: Value::Null, content, metadata: Value::Null };
        assert_eq!(found(&state, &Value::Null), ["/app/src/a.ts", "src/b.ts", r"C:\app\c.ts"]);

        assert_eq!(early_path(r#"{"path":"C:\\work\\a.ts","oldStr"#).as_deref(), Some(r"C:\work\a.ts"));
        assert_eq!(early_path(r#"{"path":"src/au"#), None);
    }
}
