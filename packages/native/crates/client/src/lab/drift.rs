//! Drift compass: how far each step of an agent is from what it was asked to do.
//!
//! Plain rules over names, folders, searches and links. The result is a hint, not a verdict.

mod ask;
mod example;
#[cfg(test)]
mod tests;

use rustc_hash::{FxHashMap, FxHashSet};
use serde_json::Value;

pub use ask::{Ask, Limit, Part as Piece, Rule};
pub use example::{EXAMPLE, example};

use crate::model::*;
use crate::store::{Store, Transcript};
use ask::{covers, name, normal, parent, short, terms};

/// How many steps back the drift looks.
const WINDOW: usize = 12;
/// A few light steps alone never make an agent look lost.
const FLOOR: f32 = 3.0;
const WANDERS: f32 = 0.25;
const LOST: f32 = 0.5;
/// Off course for this many steps in a row is worth a word to the user.
const LONG: usize = 5;
/// A search that finds more than this says little about any one file.
const BROAD: usize = 40;
const SCAN: usize = 20_000;
const SECTORS: usize = 12;

/// How close a step is to the ask.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Reach {
    #[default]
    Asked,
    Near,
    Far,
    OffLimits,
}

impl Reach {
    pub fn is_off(self) -> bool {
        self >= Self::Far
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Verdict {
    /// The ask names nothing the rules can compare with.
    Unclear,
    OnCourse,
    Wanders,
    OffCourse,
    /// An explicit limit was crossed and the user has not answered since.
    OffLimits,
}

impl Verdict {
    pub fn is_off(self) -> bool {
        matches!(self, Self::OffCourse | Self::OffLimits)
    }
}

/// Which files the code graph ties together, in one project folder.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Links(FxHashMap<String, FxHashSet<String>>);

impl Links {
    pub fn new(files: &[GraphFile], nodes: &[GraphNode], edges: &[GraphEdge]) -> Self {
        let paths: FxHashMap<&str, String> = files.iter().map(|file| (file.id.as_str(), normal(&file.path))).collect();
        let homes: FxHashMap<&str, &String> =
            nodes.iter().filter_map(|node| Some((node.id.as_str(), paths.get(node.file.as_str())?))).collect();
        let mut links: FxHashMap<String, FxHashSet<String>> = FxHashMap::default();
        for edge in edges {
            let (Some(from), Some(to)) = (homes.get(edge.from.as_str()), homes.get(edge.to.as_str())) else { continue };
            if from != to {
                links.entry((*from).clone()).or_default().insert((*to).clone());
                links.entry((*to).clone()).or_default().insert((*from).clone());
            }
        }
        Self(links)
    }

    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    fn joins(&self, file: &str, other: &str) -> bool {
        self.0.get(file).is_some_and(|linked| linked.contains(other))
    }
}

/// One thing an agent did, and how far from the ask it was.
#[derive(Clone, Debug, PartialEq)]
pub struct Step {
    pub at: Millis,
    pub kind: ToolKind,
    /// "Edited src/theme/colors.ts".
    pub text: String,
    /// The file, or what was searched for. Steps with the same subject share a place on the chart.
    pub subject: String,
    pub folder: String,
    pub is_file: bool,
    pub reach: Reach,
    pub why: String,
    pub weight: f32,
    pub cost: f64,
    pub live: bool,
    /// The limit this step crossed.
    pub limit: Option<usize>,
}

impl Step {
    pub fn is_change(&self) -> bool {
        self.weight >= 1.0
    }

    /// Checks, builds and notes have no direction of their own.
    pub fn is_neutral(&self) -> bool {
        self.weight == 0.0
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Held {
    Kept,
    /// The first step that crossed it.
    Crossed(usize),
    /// Rules cannot tell.
    Unknown,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Touched {
    Not,
    LookedAt,
    /// Given to a subagent.
    Handed,
    Worked,
}

/// A run of steps away from the ask.
#[derive(Clone, Debug, PartialEq)]
pub struct Detour {
    pub from: usize,
    pub to: usize,
    pub steps: usize,
    pub files: usize,
    pub changes: usize,
    pub cost: f64,
    pub folders: Vec<String>,
    /// "opened theme.ts, then edited 6 files".
    pub story: String,
    /// The step that led to it.
    pub after: Option<String>,
    pub crossed: Option<usize>,
    /// It has not come back yet.
    pub ongoing: bool,
}

impl Detour {
    pub fn place(&self) -> String {
        match self.folders.as_slice() {
            [] => "other places".into(),
            [one] => folder_name(one),
            [one, two] => format!("{} and {}", folder_name(one), folder_name(two)),
            [one, rest @ ..] => format!("{} and {} more folders", folder_name(one), rest.len()),
        }
    }
}

/// The path of one agent, told in stretches.
#[derive(Clone, Debug, PartialEq)]
pub enum Leg {
    Course { from: usize, steps: usize, cost: f64, story: String },
    Detour(usize),
}

/// Something worth telling the user without being asked.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Alarm {
    Crossed { limit: usize, step: usize },
    Lost { detour: usize },
}

#[derive(Clone, Debug, PartialEq)]
pub struct Course {
    pub ask: Ask,
    pub steps: Vec<Step>,
    /// The drift after each step, 0 to 1.
    pub drift: Vec<f32>,
    pub verdict: Verdict,
    pub held: Vec<Held>,
    pub touched: Vec<Touched>,
    pub detours: Vec<Detour>,
    pub legs: Vec<Leg>,
    /// Older messages are not loaded, so the first ask may be missing.
    pub partial: bool,
}

pub fn folder_name(folder: &str) -> String {
    if folder.is_empty() { "the project root".into() } else { folder.to_owned() }
}

fn user_text(message: &Message) -> Option<&str> {
    match &message.body {
        MessageBody::User { text, .. } if !text.trim().is_empty() => Some(text),
        _ => None,
    }
}

/// The user's messages. A subagent starts from the task its lead gave it.
fn asked<'a>(
    store: &'a Store,
    session: &'a SessionInfo,
    known: &'a Transcript,
    until: Millis,
) -> Vec<(Millis, &'a str)> {
    let past = || known.messages.iter().filter(move |message| message.time.created <= until);
    let mut asked: Vec<_> = past().filter_map(|message| Some((message.time.created, user_text(message)?))).collect();
    let Some(lead) = &session.parent else { return asked };
    let task = past().find_map(|message| match &message.body {
        MessageBody::Synthetic { text, .. } if !text.trim().is_empty() => Some((message.time.created, text.as_str())),
        _ => None,
    });
    let given = || {
        let lead = store.transcript(lead)?;
        lead.messages.iter().flat_map(tools).find_map(|tool| {
            let to = tool.state.metadata().and_then(|data| field(data, &["sessionID", "sessionId"]))?;
            let text = field(tool.state.input()?, &["prompt", "description"])?;
            (to == &*session.id).then_some((session.time.created, text))
        })
    };
    if let Some(task) = task.or_else(|| if asked.is_empty() { given() } else { None }) {
        asked.insert(0, task);
    }
    asked
}

fn tools(message: &Message) -> impl Iterator<Item = &ToolPart> {
    let content: &[Part] = match &message.body {
        MessageBody::Assistant(assistant) => &assistant.content,
        _ => &[],
    };
    content.iter().filter_map(|part| match part {
        Part::Tool(tool) => Some(tool),
        _ => None,
    })
}

fn field<'a>(value: &'a Value, keys: &[&str]) -> Option<&'a str> {
    keys.iter().find_map(|key| value.get(key)?.as_str()).filter(|text| !text.is_empty())
}

fn cut(text: &str) -> &str {
    let mut end = text.len().min(SCAN);
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    &text[..end]
}

/// What the steps so far teach the rules about the project.
struct Bearings<'a> {
    ask: &'a Ask,
    links: &'a Links,
    allowed: &'a [String],
    root: String,
    /// Files on course, in the order they were reached.
    on: Vec<String>,
    /// Folders of the files the ask names.
    named: Vec<(String, String)>,
    /// Files an anchor search found, with its word.
    found: FxHashMap<String, String>,
    /// Modules that files on course import, without their ending.
    imports: Vec<(String, String)>,
}

struct Place {
    reach: Reach,
    why: String,
    limit: Option<usize>,
}

impl Place {
    fn new(reach: Reach, why: impl Into<String>) -> Self {
        Self { reach, why: why.into(), limit: None }
    }
}

impl Bearings<'_> {
    fn relative(&self, path: &str) -> String {
        let path = normal(path);
        let inside = path.get(..self.root.len()).is_some_and(|head| head.eq_ignore_ascii_case(&self.root));
        match path.get(self.root.len()..) {
            Some(rest) if !self.root.is_empty() && inside && rest.starts_with('/') => rest[1..].to_owned(),
            Some("") if inside => String::new(),
            _ => path,
        }
    }

    fn is_allowed(&self, file: &str) -> bool {
        self.allowed.iter().any(|folder| folder == file || folder == parent(file) || covers_from_root(folder, file))
    }

    /// Where a file lies. `old` is the text a change replaces.
    fn file(&self, file: &str, at: Millis, change: bool, old: &str) -> Place {
        if self.is_allowed(file) {
            return Place::new(Reach::Asked, "You said this is fine");
        }
        if change {
            let crossed = self.ask.limits.iter().position(|limit| limit.since <= at && limit.forbids(file));
            if let Some(ix) = crossed {
                let why = format!("Crosses a limit: {}", self.ask.limits[ix].text);
                return Place { reach: Reach::OffLimits, why, limit: Some(ix) };
            }
        }
        if self.ask.paths.iter().any(|named| covers(named, file)) {
            return Place::new(Reach::Asked, "Named in the ask");
        }
        if let Some((_, known)) = self.named.iter().find(|(folder, _)| folder == parent(file)) {
            return Place::new(Reach::Asked, format!("Same folder as {}", name(known)));
        }
        if let Some(term) = self.ask.term(file) {
            return Place::new(Reach::Asked, format!("Its path has \"{}\" from the ask", term.word));
        }
        if let Some(word) = self.found.get(file) {
            return Place::new(Reach::Near, format!("Found by searching for {word}"));
        }
        if let Some(known) = self.on.iter().find(|known| self.links.joins(file, known)) {
            return Place::new(Reach::Near, format!("The code graph links it to {}", name(known)));
        }
        let module = file.rsplit_once('.').map_or(file, |(module, _)| module);
        if let Some((_, known)) =
            self.imports.iter().find(|(import, _)| covers(import, module) || covers(module, import))
        {
            return Place::new(Reach::Near, format!("{} imports it", name(known)));
        }
        let folder = parent(file);
        if !matches!(folder, "" | "src" | "lib" | "app" | "test" | "tests")
            && let Some(known) = self.on.iter().find(|known| parent(known) == folder)
        {
            return Place::new(Reach::Near, format!("Next to {}", name(known)));
        }
        let base = |file: &str| name(file).split('.').next().unwrap_or_default().to_owned();
        if ask::is_test(file)
            && let Some(known) = self.on.iter().find(|known| base(known) == base(file))
        {
            return Place::new(Reach::Near, format!("The test for {}", name(known)));
        }
        if ask::is_setup(file) {
            return Place::new(Reach::Near, "Project setup");
        }
        if let Some(work) = self.ask.work.iter().find(|work| work.fits(file)) {
            return Place::new(Reach::Near, work.why());
        }
        if let Some(term) = Some(old).filter(|old| !old.is_empty()).and_then(|old| self.ask.term(cut(old))) {
            return Place::new(Reach::Near, format!("The changed lines mention \"{}\"", term.word));
        }
        Place::new(Reach::Far, "Nothing in the ask leads here")
    }

    fn learn(&mut self, file: &str, place: &Place, output: &str) {
        if place.reach != Reach::Asked {
            return;
        }
        if self.ask.paths.iter().any(|named| covers(named, file) && named.contains('.'))
            && !matches!(parent(file), "" | "src")
            && !self.named.iter().any(|(folder, _)| folder == parent(file))
        {
            self.named.push((parent(file).to_owned(), file.to_owned()));
        }
        if !self.on.iter().any(|known| known == file) {
            self.on.push(file.to_owned());
        }
        for import in imports(cut(output)) {
            if self.imports.len() < 200 && !self.imports.iter().any(|(known, _)| *known == import) {
                self.imports.push((import, file.to_owned()));
            }
        }
    }

    fn search(&mut self, pattern: &str, folder: &str, hits: &[String]) -> Place {
        let word = self.ask.term(pattern).map(|term| term.word.clone());
        let named = self.ask.paths.iter().any(|path| covers(path, folder));
        if word.is_some() || named {
            if hits.len() <= BROAD {
                for hit in hits {
                    self.found.entry(hit.clone()).or_insert_with(|| short(pattern, 40));
                }
            }
            let why = word.map_or_else(
                || "Searches a named folder".into(),
                |word| format!("Searches for \"{word}\" from the ask"),
            );
            return Place::new(Reach::Asked, why);
        }
        if let Some(term) = self.ask.term(folder) {
            return Place::new(Reach::Asked, format!("Searches in {folder}, which has \"{}\" from the ask", term.word));
        }
        let known = hits
            .iter()
            .filter(|_| hits.len() <= BROAD)
            .find(|hit| self.file(hit, 0.0, false, "").reach == Reach::Asked);
        match known {
            Some(hit) => Place::new(Reach::Near, format!("It finds {}", name(hit))),
            None => Place::new(Reach::Far, "Nothing in the ask leads here"),
        }
    }
}

fn covers_from_root(folder: &str, file: &str) -> bool {
    !folder.is_empty() && file.strip_prefix(folder).is_some_and(|rest| rest.starts_with('/'))
}

/// Module paths in import lines: `from "./popover"`, `require("@/lib/env")`.
fn imports(code: &str) -> Vec<String> {
    code.lines()
        .filter(|line| line.contains("import") || line.contains("from ") || line.contains("require("))
        .filter_map(|line| {
            let quote = line.rfind(['"', '\''])?;
            let start = line[..quote].rfind(['"', '\''])? + 1;
            let path = line[start..quote].trim_start_matches(['.', '/', '@', '~']);
            let known = path.contains('/') || line[start..quote].starts_with('.');
            (known && !path.is_empty()).then(|| path.rsplit_once('.').map_or(path, |(module, _)| module).to_owned())
        })
        .collect()
}

/// Files in a tool's input. Patches name theirs inside the text.
fn files_of(input: &Value) -> Vec<String> {
    if let Some(path) = field(input, &["path", "filePath", "file_path", "file"]) {
        return vec![path.to_owned()];
    }
    let patch = field(input, &["patchText", "patch", "input"]).unwrap_or_default();
    let heads = ["*** Update File: ", "*** Add File: ", "*** Delete File: ", "+++ b/"];
    let mut files: Vec<String> = Vec::new();
    for file in patch.lines().filter_map(|line| heads.iter().find_map(|head| line.strip_prefix(head))) {
        if !files.iter().any(|known| known == file.trim()) {
            files.push(file.trim().to_owned());
        }
    }
    files
}

fn hits(tool: &ToolPart, bearings: &Bearings) -> Vec<String> {
    let mut hits: Vec<String> = Vec::new();
    let mut add = |path: &str| {
        let path = bearings.relative(path);
        if !path.is_empty() && !hits.contains(&path) {
            hits.push(path);
        }
    };
    if let Some(files) = tool.state.metadata().and_then(|data| data.get("files")).and_then(Value::as_array) {
        files.iter().filter_map(Value::as_str).for_each(&mut add);
    }
    let output = tool.state.text();
    for line in cut(&output).lines() {
        let line = line.trim();
        // `C:\work\a.ts:4` has a colon in front of the path too.
        let from = if line.get(1..3) == Some(":\\") { 2 } else { 0 };
        let path = line[from..].find(':').map_or(line, |at| &line[..from + at]);
        if !path.contains(char::is_whitespace) && !ask::ending(path).is_empty() {
            add(path);
        }
    }
    hits
}

fn is_check(command: &str) -> bool {
    let words = ask::split(command);
    let checks = [
        "test",
        "tests",
        "typecheck",
        "tsc",
        "lint",
        "build",
        "check",
        "clippy",
        "fmt",
        "format",
        "pytest",
        "vitest",
        "jest",
        "install",
    ];
    words.iter().any(|word| checks.contains(&word.as_str()))
}

fn changes_files(command: &str) -> bool {
    let words: Vec<&str> = command.split_whitespace().collect();
    words.iter().any(|word| matches!(*word, "mv" | "rm" | "cp" | "tee" | ">" | ">>")) || command.contains("sed -i")
}

struct Seen {
    text: String,
    subject: String,
    folder: String,
    is_file: bool,
    place: Place,
    weight: f32,
}

fn past(kind: ToolKind, tool: &str, live: bool) -> &'static str {
    match (kind, live) {
        (ToolKind::Read, false) => "Read",
        (ToolKind::Read, true) => "Reading",
        (ToolKind::Edit, false) if tool == "write" => "Wrote",
        (ToolKind::Edit, true) if tool == "write" => "Writing",
        (ToolKind::Edit, false) => "Edited",
        (ToolKind::Edit, true) => "Editing",
        (ToolKind::Search, false) => "Searched for",
        (ToolKind::Search, true) => "Searching for",
        (ToolKind::Shell, false) => "Ran",
        (ToolKind::Shell, true) => "Running",
        (ToolKind::Web, false) => "Looked up",
        (ToolKind::Web, true) => "Looking up",
        (ToolKind::Agent, _) => "Gave an agent the task",
        (ToolKind::Verify | ToolKind::Other, _) => "Used",
    }
}

fn see(tool: &ToolPart, at: Millis, bearings: &mut Bearings, before: Option<&Step>) -> Vec<Seen> {
    let (kind, live) = (ToolKind::of(&tool.name), tool.state.is_live());
    let Some(input) = tool.state.input() else { return Vec::new() };
    let verb = past(kind, &tool.name, live);
    let failed = matches!(tool.state, ToolState::Error { .. });
    let neutral = |text: String| {
        let (folder, subject, is_file, reach) = before.map_or_else(
            || (String::new(), String::new(), false, Reach::Asked),
            |step| (step.folder.clone(), step.subject.clone(), step.is_file, step.reach.min(Reach::Far)),
        );
        vec![Seen {
            text,
            subject,
            folder,
            is_file,
            place: Place::new(reach, "Goes with the step before it"),
            weight: 0.0,
        }]
    };
    match kind {
        ToolKind::Read | ToolKind::Edit => {
            let change = kind == ToolKind::Edit;
            let old = field(input, &["oldString", "oldText", "old_string"]).unwrap_or_default();
            let output = tool.state.text();
            files_of(input)
                .into_iter()
                .map(|path| {
                    let file = bearings.relative(&path);
                    let place = bearings.file(&file, at, change && !failed, old);
                    bearings.learn(&file, &place, if change { "" } else { &output });
                    let folder = if ask::ending(&file).is_empty() { file.clone() } else { parent(&file).to_owned() };
                    let weight = if change && !failed { 1.0 } else { 0.2 };
                    Seen { text: format!("{verb} {file}"), subject: file, folder, is_file: true, place, weight }
                })
                .collect()
        }
        ToolKind::Search => {
            let pattern = field(input, &["pattern", "query", "symbol", "name"]).unwrap_or_default();
            let folder = bearings.relative(field(input, &["path", "directory"]).unwrap_or_default());
            let hits = hits(tool, bearings);
            let place = bearings.search(pattern, &folder, &hits);
            let home = match hits.as_slice() {
                [first, ..] if matches!(folder.as_str(), "" | "." | "src") => parent(first).to_owned(),
                _ if ask::ending(&folder).is_empty() => folder,
                _ => parent(&folder).to_owned(),
            };
            let text = format!("{verb} {}", short(pattern, 60));
            vec![Seen { text, subject: format!("?{pattern}"), folder: home, is_file: false, place, weight: 0.15 }]
        }
        ToolKind::Shell => {
            let command = field(input, &["command", "code"]).unwrap_or_default();
            let text = format!("{verb} {}", short(command.lines().next().unwrap_or_default(), 70));
            let crossed =
                bearings.ask.limits.iter().position(|limit| limit.since <= at && limit.forbids_command(command));
            if let Some(ix) = crossed {
                let why = format!("Crosses a limit: {}", bearings.ask.limits[ix].text);
                let place = Place { reach: Reach::OffLimits, why, limit: Some(ix) };
                let subject = format!("${command}");
                return vec![Seen { text, subject, folder: String::new(), is_file: false, place, weight: 1.0 }];
            }
            let change = changes_files(command);
            let files = ask::paths(command);
            if files.is_empty() || (is_check(command) && !change) {
                return neutral(text);
            }
            // The step is as far off as the farthest file it touches, unless it only looks.
            let places = files.iter().map(|path| {
                let file = bearings.relative(path);
                let place = bearings.file(&file, at, change && !failed, "");
                (file, place)
            });
            let farthest =
                places.max_by_key(|(_, place)| if change { place.reach as i8 } else { -(place.reach as i8) });
            let Some((file, place)) = farthest else { return neutral(text) };
            bearings.learn(&file, &place, "");
            let folder = if ask::ending(&file).is_empty() { file.clone() } else { parent(&file).to_owned() };
            let weight = if change && !failed { 1.0 } else { 0.2 };
            vec![Seen { text, subject: file, folder, is_file: true, place, weight }]
        }
        ToolKind::Web | ToolKind::Agent => {
            let about = field(input, &["query", "url", "title", "description", "prompt"]).unwrap_or_default();
            let whole = field(input, &["prompt", "description"]).unwrap_or(about);
            let place = match bearings.ask.term(about).or_else(|| bearings.ask.term(cut(whole))) {
                Some(term) => Place::new(Reach::Asked, format!("It mentions \"{}\" from the ask", term.word)),
                None if kind == ToolKind::Agent => Place::new(Reach::Near, "A task for another agent"),
                None => Place::new(Reach::Far, "Nothing in the ask leads here"),
            };
            let folder = if kind == ToolKind::Agent { "agents" } else { "web" }.to_owned();
            let text = format!("{verb} {}", short(about, 60));
            vec![Seen { text, subject: format!("@{about}"), folder, is_file: false, place, weight: 0.2 }]
        }
        ToolKind::Verify => neutral("Checked the code".into()),
        ToolKind::Other => Vec::new(),
    }
}

/// The words a step gives as proof that a part of the ask was looked at.
fn evidence(tool: &ToolPart) -> String {
    let Some(input) = tool.state.input() else { return String::new() };
    let keys: &[&str] = match ToolKind::of(&tool.name) {
        ToolKind::Edit => &[
            "path",
            "filePath",
            "file_path",
            "file",
            "newString",
            "newText",
            "new_string",
            "content",
            "patch",
            "patchText",
        ],
        ToolKind::Agent => &["title", "description", "prompt"],
        _ => &["path", "filePath", "file_path", "pattern", "query", "symbol", "command", "url"],
    };
    let fields: Vec<&str> = keys.iter().filter_map(|key| input.get(key)?.as_str()).map(cut).collect();
    fields.join(" ")
}

/// Follows one agent from its ask to `until`. None when there is no ask or no such session.
pub fn course(store: &Store, session: &str, links: &Links, allowed: &[String], until: Millis) -> Option<Course> {
    let info = &store.session(session)?.info;
    let known = store.transcript(session)?;
    let asked = asked(store, info, known, until);
    let last_word = asked.last()?.0;
    let ask = Ask::of(asked);
    let root = normal(&info.location.directory);
    let mut bearings = Bearings {
        ask: &ask,
        links,
        allowed,
        root,
        on: Vec::new(),
        named: Vec::new(),
        found: FxHashMap::default(),
        imports: Vec::new(),
    };
    let mut steps: Vec<Step> = Vec::new();
    let mut touched = vec![Touched::Not; ask.parts.len()];
    for message in &known.messages {
        let MessageBody::Assistant(assistant) = &message.body else { continue };
        let count = tools(message).count().max(1) as f64;
        for tool in tools(message) {
            let at = tool.time.ran.unwrap_or(tool.time.created).max(message.time.created);
            if at > until {
                continue;
            }
            let seen = see(tool, at, &mut bearings, steps.last());
            let share = assistant.cost.unwrap_or_default() / count / seen.len().max(1) as f64;
            steps.extend(seen.into_iter().map(|seen| Step {
                at,
                kind: ToolKind::of(&tool.name),
                text: seen.text,
                subject: seen.subject,
                folder: seen.folder,
                is_file: seen.is_file,
                reach: if ask.is_clear() || seen.place.limit.is_some() { seen.place.reach } else { Reach::Near },
                why: if ask.is_clear() { seen.place.why } else { "The ask names nothing to compare with".into() },
                weight: seen.weight,
                cost: share,
                live: tool.state.is_live(),
                limit: seen.place.limit,
            }));
            if touched.iter().any(|touched| *touched < Touched::Worked) {
                let proof = evidence(tool);
                touch(&ask, ToolKind::of(&tool.name), &proof, &mut touched);
            }
        }
    }
    let drift = drift(&steps);
    let held = held(&ask, &steps, &bearings);
    let detours = detours(&steps);
    let legs = legs(&steps, &detours);
    let open = |step: &Step| step.limit.is_some() && step.at > last_word;
    let verdict = match drift.last().copied().unwrap_or_default() {
        _ if steps.iter().any(open) => Verdict::OffLimits,
        _ if !ask.is_clear() => Verdict::Unclear,
        LOST.. => Verdict::OffCourse,
        WANDERS.. => Verdict::Wanders,
        _ => Verdict::OnCourse,
    };
    let partial = known.older.is_some();
    Some(Course { ask, steps, drift, verdict, held, touched, detours, legs, partial })
}

fn touch(ask: &Ask, kind: ToolKind, proof: &str, touched: &mut [Touched]) {
    let level = match kind {
        ToolKind::Edit => Touched::Worked,
        ToolKind::Agent => Touched::Handed,
        _ => Touched::LookedAt,
    };
    let words = terms(proof);
    let files = ask::paths(proof);
    for (part, touched) in ask.parts.iter().zip(touched) {
        let met = part.terms.iter().filter(|term| words.iter().any(|word| word.meets(term))).count();
        let named = part.paths.iter().any(|path| files.iter().any(|file| covers(path, &normal(file))));
        let enough = met > 0 && met * 3 >= part.terms.len();
        if named || (part.paths.is_empty() && enough) {
            *touched = (*touched).max(level);
        }
    }
}

fn drift(steps: &[Step]) -> Vec<f32> {
    (0..steps.len())
        .map(|end| {
            let window = steps[..=end].iter().rev().filter(|step| !step.is_neutral()).take(WINDOW);
            let (off, all) = window.fold((0.0, 0.0), |(off, all), step| {
                (off + if step.reach.is_off() { step.weight } else { 0.0 }, all + step.weight)
            });
            off / f32::max(all, FLOOR)
        })
        .collect()
}

fn held(ask: &Ask, steps: &[Step], bearings: &Bearings) -> Vec<Held> {
    let known = |limit: &Limit| {
        let mut files = bearings.links.0.keys().chain(bearings.found.keys()).chain(&bearings.on);
        files.any(|file| limit.forbids(file)) || steps.iter().any(|step| step.is_file && limit.forbids(&step.subject))
    };
    ask.limits
        .iter()
        .enumerate()
        .map(|(ix, limit)| {
            if let Some(step) = steps.iter().position(|step| step.limit == Some(ix)) {
                return Held::Crossed(step);
            }
            match &limit.rule {
                Rule::Words => Held::Unknown,
                // A name that fits no known file may mean something the rules cannot see.
                Rule::Avoid { paths, .. } if paths.is_empty() && !known(limit) => Held::Unknown,
                _ => Held::Kept,
            }
        })
        .collect()
}

fn detours(steps: &[Step]) -> Vec<Detour> {
    let mut detours = Vec::new();
    let mut from = None;
    for ix in 0..=steps.len() {
        let step = steps.get(ix);
        if step.is_some_and(|step| step.reach.is_off() || step.is_neutral() && from.is_some()) {
            from.get_or_insert(ix);
            continue;
        }
        let Some(start) = from.take() else { continue };
        let mut end = ix;
        while end > start && steps[end - 1].is_neutral() && step.is_some() {
            end -= 1;
        }
        let run = &steps[start..end];
        let own: Vec<&Step> = run.iter().filter(|step| !step.is_neutral()).collect();
        let changes = own.iter().filter(|step| step.is_change()).count();
        if changes == 0 && own.len() < 3 {
            continue;
        }
        let mut folders: Vec<(String, usize)> = Vec::new();
        let mut files: Vec<&str> = Vec::new();
        for step in &own {
            match folders.iter_mut().find(|(folder, _)| *folder == step.folder) {
                Some((_, count)) => *count += 1,
                None => folders.push((step.folder.clone(), 1)),
            }
            if step.is_file && !files.contains(&step.subject.as_str()) {
                files.push(&step.subject);
            }
        }
        folders.sort_by_key(|(_, count)| std::cmp::Reverse(*count));
        detours.push(Detour {
            from: start,
            to: end - 1,
            steps: run.len(),
            files: files.len(),
            changes,
            cost: run.iter().map(|step| step.cost).sum(),
            folders: folders.into_iter().map(|(folder, _)| folder).collect(),
            story: story(run),
            after: steps[..start].iter().rfind(|step| !step.is_neutral()).map(|step| step.text.clone()),
            crossed: run.iter().find_map(|step| step.limit),
            ongoing: step.is_none(),
        });
    }
    detours
}

/// "opened theme.ts, then edited 6 files".
fn story(steps: &[Step]) -> String {
    let mut groups: Vec<(ToolKind, Vec<&str>)> = Vec::new();
    for step in steps.iter().filter(|step| !step.is_neutral()) {
        let kind = if step.is_change() { ToolKind::Edit } else { step.kind };
        match groups.last_mut() {
            Some((last, subjects)) if *last == kind => {
                if !subjects.contains(&step.subject.as_str()) {
                    subjects.push(&step.subject);
                }
            }
            _ => groups.push((kind, vec![&step.subject])),
        }
    }
    let more = groups.len().saturating_sub(4);
    let mut told: Vec<String> = groups
        .iter()
        .take(4)
        .map(|(kind, subjects)| {
            let one = subjects[0].trim_start_matches(['?', '@', '$']);
            let one = if one.starts_with(char::is_alphanumeric) && !one.contains(' ') { name(one) } else { one };
            let one = short(one, 32);
            let many = subjects.len();
            match (kind, many) {
                (ToolKind::Edit, 1) => format!("changed {one}"),
                (ToolKind::Edit, _) => format!("changed {many} files"),
                (ToolKind::Search, 1) => format!("searched for {one}"),
                (ToolKind::Search, _) => format!("ran {many} searches"),
                (ToolKind::Web, _) => "looked on the web".into(),
                (ToolKind::Agent, _) => "started another agent".into(),
                (_, 1) => format!("opened {one}"),
                _ => format!("opened {many} files"),
            }
        })
        .collect();
    if more > 0 {
        told.push(format!("{more} more"));
    }
    told.join(", then ")
}

fn legs(steps: &[Step], detours: &[Detour]) -> Vec<Leg> {
    let mut legs = Vec::new();
    let mut at = 0;
    let mut stretch = |from: usize, to: usize, legs: &mut Vec<Leg>| {
        let run = &steps[from..to];
        if run.is_empty() {
            return;
        }
        let cost = run.iter().map(|step| step.cost).sum();
        legs.push(Leg::Course { from, steps: run.len(), cost, story: story(run) });
    };
    for (ix, detour) in detours.iter().enumerate() {
        stretch(at, detour.from, &mut legs);
        legs.push(Leg::Detour(ix));
        at = detour.to + 1;
    }
    stretch(at, steps.len(), &mut legs);
    legs
}

impl Course {
    pub fn now(&self) -> f32 {
        self.drift.last().copied().unwrap_or_default()
    }

    pub fn asked(&self) -> String {
        short(&self.ask.text, 160)
    }

    /// The parts of the ask that no step has touched.
    pub fn open_parts(&self) -> Vec<&str> {
        let parts = self.ask.parts.iter().zip(&self.touched);
        parts.filter(|(_, touched)| **touched == Touched::Not).map(|(part, _)| part.text.as_str()).collect()
    }

    pub fn alarm(&self) -> Option<Alarm> {
        if self.verdict == Verdict::OffLimits {
            let step = self.steps.iter().rposition(|step| step.limit.is_some())?;
            return Some(Alarm::Crossed { limit: self.steps[step].limit?, step });
        }
        let detour = self.detours.len().checked_sub(1)?;
        let long = self.detours[detour].ongoing && self.detours[detour].steps >= LONG;
        (self.verdict == Verdict::OffCourse && long).then_some(Alarm::Lost { detour })
    }

    fn remaining(&self) -> String {
        let open: Vec<&str> = self.open_parts().into_iter().take(3).collect();
        if open.is_empty() { String::new() } else { format!(" Not started yet: {}.", open.join("; ")) }
    }

    /// Asks the agent to come back, with what it was asked and what is left.
    pub fn bring_back(&self, detour: &Detour) -> String {
        let crossed = detour.crossed.and_then(|ix| self.ask.limits.get(ix));
        let what = match crossed {
            Some(limit) => {
                let subject = self.steps[detour.from..=detour.to].iter().find(|step| step.limit.is_some());
                let text = subject.map(|step| lower(&step.text)).unwrap_or_default();
                format!("You {text}, but I set this limit: \"{}\". Undo it, or tell me why it is needed.", limit.text)
            }
            None => format!(
                "Your last steps went to {}. Do not change anything in {} for this task.",
                detour.place(),
                detour.place()
            ),
        };
        format!("{} {what} The task is: \"{}\".{}", ask::CHECK, self.asked(), self.remaining())
    }

    /// Asks the agent to write the finding down and leave it to someone else.
    pub fn leave_it(&self, detour: &Detour) -> String {
        format!(
            "{} Do not work on {} here. Write two lines about what you found there, then go back to the task: \"{}\".{}",
            ask::CHECK,
            detour.place(),
            self.asked(),
            self.remaining()
        )
    }

    /// The first message of a new session that takes the detour over.
    pub fn hand_over(&self, detour: &Detour) -> String {
        let mut files: Vec<&str> = Vec::new();
        for step in self.steps[detour.from..=detour.to].iter().filter(|step| step.is_file && !step.is_neutral()) {
            if !files.contains(&step.subject.as_str()) {
                files.push(&step.subject);
            }
        }
        files.truncate(8);
        format!(
            "Another agent came across work in {} while it was doing something else: it {}. Look at {} and tell me what is worth doing there. Change nothing until I answer.",
            detour.place(),
            detour.story,
            files.join(", ")
        )
    }
}

fn lower(text: &str) -> String {
    let mut chars = text.chars();
    chars.next().map(|first| first.to_lowercase().chain(chars).collect()).unwrap_or_default()
}

/// Where the rings end, from the ask in the middle (0) to the rim (1).
pub const RINGS: [f32; 4] = [0.34, 0.62, 0.88, 1.0];

/// A folder's share of the compass. Angles are in radians, clockwise from the top.
#[derive(Clone, Debug, PartialEq)]
pub struct Sector {
    pub folder: String,
    pub middle: f32,
    pub width: f32,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Chart {
    pub sectors: Vec<Sector>,
    /// One place per step, from -1 to 1 on both axes with y pointing down.
    pub places: Vec<(f32, f32)>,
}

/// Lays the path out: direction by folder, distance by reach.
pub fn chart(steps: &[Step]) -> Chart {
    let mut depth = usize::MAX;
    let mut folders = folders_at(steps, depth);
    for next in [3, 2, 1] {
        if folders.len() <= SECTORS {
            break;
        }
        depth = next;
        folders = folders_at(steps, depth);
    }
    let count = folders.len().max(1) as f32;
    let turn = std::f32::consts::TAU / count;
    let width = turn.min(1.9);
    let sectors: Vec<Sector> = folders
        .into_iter()
        .enumerate()
        .map(|(ix, folder)| Sector { folder, middle: (ix as f32 + 0.5) * turn, width })
        .collect();
    let mut known: Vec<Vec<&str>> = vec![Vec::new(); sectors.len()];
    let mut places: Vec<(f32, f32)> = Vec::with_capacity(steps.len());
    for step in steps {
        let folder = trimmed(&step.folder, depth);
        let Some(ix) = sectors.iter().position(|sector| sector.folder == folder).filter(|_| !step.is_neutral()) else {
            places.push(places.last().copied().unwrap_or_default());
            continue;
        };
        let order = known[ix].iter().position(|subject| *subject == step.subject).unwrap_or_else(|| {
            known[ix].push(&step.subject);
            known[ix].len() - 1
        }) as f32;
        // Multiples of the golden ratio spread any number of files without crowding or moving the first ones.
        let aside = (order * 0.618_034 + 0.5).fract() - 0.5;
        let out = (order * 0.414_214 + 0.45).fract();
        let ring = step.reach as usize;
        let inner = if ring == 0 { 0.12 } else { RINGS[ring - 1] };
        let far = inner + (RINGS[ring] - inner) * (0.2 + 0.6 * out);
        let angle = sectors[ix].middle + aside * sectors[ix].width * 0.78;
        places.push((angle.sin() * far, -angle.cos() * far));
    }
    Chart { sectors, places }
}

fn trimmed(folder: &str, depth: usize) -> String {
    folder.split('/').take(depth).collect::<Vec<_>>().join("/")
}

fn folders_at(steps: &[Step], depth: usize) -> Vec<String> {
    let mut folders: Vec<String> =
        steps.iter().filter(|step| !step.is_neutral()).map(|step| trimmed(&step.folder, depth)).collect();
    folders.sort();
    folders.dedup();
    folders
}
