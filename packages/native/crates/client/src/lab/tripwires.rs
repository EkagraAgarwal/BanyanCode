//! Lines the agents should not cross: what a wire watches for, and where it was crossed.

mod pattern;
mod secrets;

use std::collections::BTreeMap;
use std::sync::Arc;

use rustc_hash::{FxHashMap, FxHashSet};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::model::*;
use crate::store::Store;

pub use pattern::path_matches;

const MINUTE: f64 = 60_000.0;
const DETAIL_LINES: usize = 60;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Touch {
    Any,
    Edit,
    Read,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "kebab-case")]
pub enum Condition {
    Path { how: Touch, pattern: String },
    Command { words: String },
    Unread,
    LinesDeleted { most: u32 },
    FilesDeleted { most: u32 },
    TestAndCode,
    Dependency,
    Secret,
    Online { allowed: String },
    Cost { most: f64 },
    Minutes { most: u32 },
    Subagents { most: u32 },
    Outside,
}

/// What a condition's open slot holds.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Slot {
    None,
    Paths,
    Words,
    Hosts,
    Dollars,
    Count(&'static str),
}

impl Condition {
    /// One of each kind, in the order the editor lists them.
    pub fn all() -> Vec<Self> {
        vec![
            Self::Path { how: Touch::Edit, pattern: String::new() },
            Self::Path { how: Touch::Read, pattern: String::new() },
            Self::Path { how: Touch::Any, pattern: String::new() },
            Self::Command { words: String::new() },
            Self::Unread,
            Self::LinesDeleted { most: 100 },
            Self::FilesDeleted { most: 3 },
            Self::TestAndCode,
            Self::Dependency,
            Self::Secret,
            Self::Online { allowed: String::new() },
            Self::Cost { most: 2.0 },
            Self::Minutes { most: 20 },
            Self::Subagents { most: 4 },
            Self::Outside,
        ]
    }

    pub fn same_kind(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::Path { how, .. }, Self::Path { how: other, .. }) => how == other,
            _ => std::mem::discriminant(self) == std::mem::discriminant(other),
        }
    }

    /// The words of the sentence before the open slot.
    pub fn verb(&self) -> &'static str {
        match self {
            Self::Path { how: Touch::Any, .. } => "reads or edits a file matching",
            Self::Path { how: Touch::Edit, .. } => "edits a file matching",
            Self::Path { how: Touch::Read, .. } => "reads a file matching",
            Self::Command { .. } => "runs a command with",
            Self::Unread => "edits a file it never read",
            Self::LinesDeleted { .. } | Self::FilesDeleted { .. } => "deletes more than",
            Self::TestAndCode => "changes a test and the code it tests",
            Self::Dependency => "adds a dependency",
            Self::Secret => "writes something that looks like a secret",
            Self::Online { .. } => "goes online to a host other than",
            Self::Cost { .. } => "costs more than",
            Self::Minutes { .. } => "runs longer than",
            Self::Subagents { .. } => "starts more than",
            Self::Outside => "edits outside its folder",
        }
    }

    /// What the menu of conditions says, where the slot is not beside it.
    pub fn choice(&self) -> &'static str {
        match self {
            Self::LinesDeleted { .. } => "deletes many lines in one edit",
            Self::FilesDeleted { .. } => "deletes many files",
            Self::Online { .. } => "goes online to a host not on a list",
            Self::Cost { .. } => "costs more than an amount",
            Self::Minutes { .. } => "runs longer than a time",
            Self::Subagents { .. } => "starts many subagents",
            _ => self.verb(),
        }
    }

    pub fn slot(&self) -> Slot {
        match self {
            Self::Path { .. } => Slot::Paths,
            Self::Command { .. } => Slot::Words,
            Self::Online { .. } => Slot::Hosts,
            Self::Cost { .. } => Slot::Dollars,
            Self::LinesDeleted { .. } => Slot::Count("lines in one edit"),
            Self::FilesDeleted { .. } => Slot::Count("files in total"),
            Self::Minutes { .. } => Slot::Count("minutes"),
            Self::Subagents { .. } => Slot::Count("subagents"),
            _ => Slot::None,
        }
    }

    /// The text in the open slot.
    pub fn value(&self) -> String {
        match self {
            Self::Path { pattern, .. } => pattern.clone(),
            Self::Command { words } => words.clone(),
            Self::Online { allowed } => allowed.clone(),
            Self::Cost { most } => most.to_string(),
            Self::LinesDeleted { most }
            | Self::FilesDeleted { most }
            | Self::Minutes { most }
            | Self::Subagents { most } => most.to_string(),
            _ => String::new(),
        }
    }

    /// The condition with the slot filled, or what is wrong with the text.
    pub fn with(&self, text: &str) -> Result<Self, &'static str> {
        let text = text.trim();
        let count = || text.parse::<u32>().map_err(|_| "Write a whole number.");
        let mut next = self.clone();
        match &mut next {
            Self::Path { pattern: slot, .. } | Self::Command { words: slot } => {
                if text.is_empty() {
                    return Err(if self.slot() == Slot::Paths {
                        "Write a path, such as migrations/** or *.lock."
                    } else {
                        "Write the words to look for, such as git push."
                    });
                }
                *slot = text.to_owned();
            }
            Self::Online { allowed } => *allowed = text.to_owned(),
            Self::Cost { most } => {
                let amount = text.trim_start_matches('$').parse::<f64>().ok();
                *most =
                    amount.filter(|most| most.is_finite() && *most >= 0.0).ok_or("Write an amount, such as 2.50.")?;
            }
            Self::LinesDeleted { most }
            | Self::FilesDeleted { most }
            | Self::Minutes { most }
            | Self::Subagents { most } => *most = count()?,
            _ => {}
        }
        Ok(next)
    }

    /// What this condition cannot see, so nobody trusts it with more than it does.
    pub fn limits(&self) -> Option<&'static str> {
        Some(match self {
            Self::Path { .. } => "Sees the file tools. A shell command that changes a file is not seen.",
            Self::Unread => "New files do not count. Skips agents whose older messages are not loaded.",
            Self::FilesDeleted { .. } => "Counts rm and similar commands. Removing a whole folder always counts.",
            Self::Secret => "Goes by known key formats and random looking values. The value is never shown or kept.",
            Self::Online { .. } => "Sees hosts named in the call. Package managers and scripts can go online unseen.",
            Self::Cost { .. } => "Counts each agent by itself, without its subagents.",
            Self::Minutes { .. } => "Counts from the last time the agent started working.",
            Self::Outside => "Sees the file tools. A shell command can still write anywhere.",
            _ => return None,
        })
    }

    /// Whether exceptions make sense, and of which kind.
    pub fn exempts(&self) -> Slot {
        match self {
            Self::Path { .. }
            | Self::Unread
            | Self::LinesDeleted { .. }
            | Self::TestAndCode
            | Self::Secret
            | Self::Outside => Slot::Paths,
            Self::Command { .. } | Self::FilesDeleted { .. } | Self::Dependency => Slot::Words,
            _ => Slot::None,
        }
    }

    pub fn default_message(&self) -> &'static str {
        match self {
            Self::Path { how: Touch::Read, .. } => "You do not need that file for this task. Leave it out.",
            Self::Path { .. } => "Please stop changing that file. Tell me why you need it before you go on.",
            Self::Command { .. } => {
                "Do not run that command again. Tell me what you want to do and wait for my answer."
            }
            Self::Unread => "You changed a file you had not read. Read all of it now and check that your edit fits.",
            Self::LinesDeleted { .. } => "You removed a lot of code in one edit. List what is gone and why it is safe.",
            Self::FilesDeleted { .. } => "Stop deleting files. List what you removed and why.",
            Self::TestAndCode => {
                "You changed a test together with the code it checks. Show that the test still checks the same thing."
            }
            Self::Dependency => "You added a dependency. Say why it is needed and what you looked at instead.",
            Self::Secret => {
                "You wrote something that looks like a secret into a file. Take it out and read it from the environment."
            }
            Self::Online { .. } => "Do not use that site. Tell me what you need from it.",
            Self::Cost { .. } => "This is costing more than I planned. Sum up where you are and what is left.",
            Self::Minutes { .. } => {
                "This is taking longer than I planned. Sum up where you are and what is blocking you."
            }
            Self::Subagents { .. } => "Do not start more subagents. Finish with the ones you have.",
            Self::Outside => "Stay inside the project folder. Undo the change outside it.",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Wire {
    pub id: u64,
    pub on: bool,
    /// Only this session and its subagents.
    pub session: Option<Id>,
    /// Only agents in this project.
    pub project: Option<String>,
    pub when: Condition,
    /// Paths or commands this wire lets through.
    pub except: String,
    /// The message to suggest, or None to only tell.
    pub message: Option<String>,
    pub stop: bool,
    /// Nothing before this moment counts as a crossing.
    pub since: Millis,
}

impl Default for Wire {
    fn default() -> Self {
        Self {
            id: 0,
            on: true,
            session: None,
            project: None,
            when: Condition::Path { how: Touch::Edit, pattern: String::new() },
            except: String::new(),
            message: None,
            stop: false,
            since: 0.0,
        }
    }
}

impl Wire {
    pub fn on(when: Condition) -> Self {
        Self { message: Some(when.default_message().to_owned()), when, ..Self::default() }
    }

    /// "Edits migrations/**", for a row.
    pub fn label(&self) -> String {
        let value = self.when.value();
        let text = match self.when.slot() {
            Slot::None => self.when.verb().to_owned(),
            Slot::Paths => format!("{} {value}", self.when.verb().replace(" a file matching", "")),
            Slot::Words => format!("runs {value}"),
            Slot::Hosts if value.is_empty() => "goes online".to_owned(),
            Slot::Hosts => format!("goes online, not {value}"),
            Slot::Dollars => format!("costs more than ${value}"),
            Slot::Count(unit) => format!("{} {value} {unit}", self.when.verb()),
        };
        let mut letters = text.chars();
        letters.next().map(|first| first.to_uppercase().chain(letters).collect()).unwrap_or_default()
    }

    /// Lets this crossing through from now on, and says how.
    pub fn loosen(&mut self, crossing: &Crossing) -> Option<String> {
        let up = |most: &mut u32| {
            *most = (*most).max(crossing.value as u32);
            most.to_string()
        };
        match &mut self.when {
            Condition::Online { allowed } => {
                let host = crossing.subject.clone()?;
                pattern::add(allowed, &host);
                return Some(format!("{host} is allowed now"));
            }
            Condition::Cost { most } => {
                *most = (crossing.value.max(*most) * 2.0).ceil();
                return Some(format!("The limit is ${most} now"));
            }
            Condition::Minutes { most } => {
                *most = most.saturating_mul(2).max(1);
                return Some(format!("The limit is {most} minutes now"));
            }
            Condition::Subagents { most } => return Some(format!("The limit is {} subagents now", up(most))),
            _ => {}
        }
        let subject = crossing.subject.clone()?;
        let entry = match crossing.about {
            About::Path => format!("/{}", pattern::literal(&subject)),
            _ => pattern::literal(&subject),
        };
        pattern::add(&mut self.except, &entry);
        Some(format!("{subject} is let through now"))
    }
}

/// Which kind of thing a crossing is about.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum About {
    Path,
    Command,
    Host,
    #[default]
    Total,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Crossing {
    /// The same for the same wire and call, however often it is looked for.
    pub key: String,
    pub wire: u64,
    pub session: Id,
    pub at: Millis,
    /// "Edited db/schema.sql", in plain words.
    pub what: String,
    /// The path, command or host a user could let through.
    pub subject: Option<String>,
    pub about: About,
    /// The total or size that went over the limit.
    pub value: f64,
    /// The diff or command, without secrets.
    pub detail: Option<Detail>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Detail {
    Diff(Arc<str>),
    Command(Arc<str>),
}

/// One tool call, cut down to what wires look at. Holds no secret.
#[derive(Clone, Debug, Default, PartialEq)]
struct Call {
    id: String,
    at: Millis,
    settled: bool,
    failed: bool,
    reads: bool,
    edits: bool,
    starts: bool,
    /// Made the file, as far as the call shows.
    creates: bool,
    paths: Vec<String>,
    outside: Vec<String>,
    command: Option<String>,
    hosts: Vec<String>,
    lines_gone: u32,
    files_gone: u32,
    folder_gone: bool,
    package: Option<String>,
    secret: Option<&'static str>,
    detail: Option<Detail>,
}

/// A tool call as the store has it, taken off the UI thread before anything reads its text.
struct Fresh {
    id: String,
    name: String,
    input: Value,
    deletions: Option<u32>,
    at: Millis,
    settled: bool,
    failed: bool,
}

#[derive(Clone, Debug, PartialEq)]
struct Run {
    id: Id,
    start: Millis,
    end: Option<Millis>,
}

/// What changed about one agent since it was last read.
pub struct Update {
    id: Id,
    line: Vec<Id>,
    project: String,
    folder: String,
    partial: bool,
    fresh: Vec<Fresh>,
    order: Vec<String>,
    spent: Vec<(Millis, f64)>,
    runs: Vec<Run>,
}

#[derive(Clone, Debug, PartialEq)]
struct Agent {
    /// The agent and everyone above it.
    line: Vec<Id>,
    project: String,
    folder: String,
    /// Older messages exist that are not loaded.
    partial: bool,
    calls: Vec<Arc<Call>>,
    spent: Vec<(Millis, f64)>,
    runs: Vec<Run>,
}

/// Every loaded transcript in the form wires are played over.
#[derive(Clone, Debug, Default)]
pub struct Tape {
    agents: BTreeMap<Id, Agent>,
}

/// Reads what is new in one transcript. `known` remembers which calls were read, and whether they had ended.
pub fn read(store: &Store, id: &Id, known: &mut FxHashMap<String, bool>) -> Option<Update> {
    let (session, transcript) = (store.session(id)?, store.transcript(id)?);
    let info = &session.info;
    let mut line = vec![id.clone()];
    while let Some(parent) = line.last().and_then(|last| store.session(last)).and_then(|last| last.info.parent.clone())
        && !line.contains(&parent)
    {
        line.push(parent);
    }
    let (mut fresh, mut order, mut costs, mut runs) = (Vec::new(), Vec::new(), Vec::new(), Vec::<Run>::new());
    for message in &transcript.messages {
        if let MessageBody::Idle { .. } = message.body {
            if let Some(run) = runs.last_mut().filter(|run| run.end.is_none()) {
                run.end = Some(message.time.created);
            }
            continue;
        }
        if matches!(message.body, MessageBody::User { .. } | MessageBody::Synthetic { .. } | MessageBody::Assistant(_))
            && runs.last().is_none_or(|run| run.end.is_some())
        {
            runs.push(Run { id: message.id.clone(), start: message.time.created, end: None });
        }
        let MessageBody::Assistant(assistant) = &message.body else { continue };
        if let Some(cost) = assistant.cost {
            costs.push((message.time.completed.unwrap_or(message.time.created), cost));
        }
        for part in &assistant.content {
            let Part::Tool(tool) = part else { continue };
            let Some(input) = tool.state.input() else { continue };
            let settled = !tool.state.is_live();
            order.push(tool.id.clone());
            if known.insert(tool.id.clone(), settled) == Some(settled) {
                continue;
            }
            let deletions =
                tool.state.metadata().and_then(|metadata| metadata.get("deletions")).and_then(Value::as_u64);
            let started = tool.time.ran.unwrap_or(tool.time.created);
            fresh.push(Fresh {
                id: tool.id.clone(),
                name: tool.name.clone(),
                input: input.clone(),
                deletions: deletions.map(|count| count.min(u64::from(u32::MAX)) as u32),
                at: if started > 0.0 { started } else { message.time.created },
                settled,
                failed: matches!(tool.state, ToolState::Error { .. }),
            });
        }
    }
    if !session.run.is_live()
        && let Some(run) = runs.last_mut().filter(|run| run.end.is_none())
    {
        run.end = Some(info.time.idle.unwrap_or(info.time.updated).max(run.start));
    }
    // Steps that are not loaded, or whose cost has not come in yet, are the difference to the total.
    let mut total = (info.cost - costs.iter().map(|(_, cost)| cost).sum::<f64>()).max(0.0);
    let spent = costs
        .into_iter()
        .map(|(at, cost)| {
            total += cost;
            (at, total)
        })
        .collect();
    Some(Update {
        id: id.clone(),
        line,
        project: info.project.clone(),
        folder: info.location.directory.clone(),
        partial: transcript.older.is_some(),
        fresh,
        order,
        spent,
        runs,
    })
}

impl Tape {
    pub fn take(&mut self, update: Update) {
        let mut calls: FxHashMap<String, Arc<Call>> = self
            .agents
            .remove(&update.id)
            .map(|agent| agent.calls.into_iter().map(|call| (call.id.clone(), call)).collect())
            .unwrap_or_default();
        for fresh in update.fresh {
            let call = digest(fresh, &update.folder);
            calls.insert(call.id.clone(), Arc::new(call));
        }
        let calls = update.order.iter().filter_map(|id| calls.remove(id)).collect();
        self.agents.insert(
            update.id,
            Agent {
                line: update.line,
                project: update.project,
                folder: update.folder,
                partial: update.partial,
                calls,
                spent: update.spent,
                runs: update.runs,
            },
        );
    }

    /// Drops agents whose session is gone.
    pub fn keep(&mut self, alive: &FxHashSet<Id>) {
        self.agents.retain(|id, _| alive.contains(id));
    }

    pub fn agents(&self) -> usize {
        self.agents.len()
    }

    pub fn calls(&self) -> usize {
        self.agents.values().map(|agent| agent.calls.len()).sum()
    }
}

fn text<'a>(input: &'a Value, keys: &[&str]) -> Option<&'a str> {
    keys.iter().find_map(|key| input.get(key)?.as_str())
}

/// The path inside the folder, or the whole path and true when it lies elsewhere.
fn place(path: &str, folder: &str) -> (String, bool) {
    let tidy = |path: &str| path.trim().replace('\\', "/");
    let (path, folder) = (tidy(path), tidy(folder));
    let folder = folder.trim_end_matches('/');
    let mut parts: Vec<&str> = Vec::new();
    let drive = path.as_bytes().get(1) == Some(&b':');
    let rooted = path.starts_with('/') || drive;
    let inner = match path.get(..folder.len()) {
        Some(head) if !folder.is_empty() && head.eq_ignore_ascii_case(folder) => {
            path[folder.len()..].strip_prefix('/').or((path.len() == folder.len()).then_some(""))
        }
        _ => None,
    };
    if (rooted && inner.is_none() && !folder.is_empty()) || path.starts_with('~') {
        return (path, true);
    }
    for part in inner.unwrap_or(&path).split('/') {
        match part {
            "" | "." => {}
            ".." if parts.pop().is_none() => return (path, true),
            ".." => {}
            part => parts.push(part),
        }
    }
    (parts.join("/"), false)
}

/// Files named in a patch: path, and whether the patch deletes it.
fn patched(patch: &str) -> Vec<(&str, bool)> {
    let mut files: Vec<(&str, bool)> = Vec::new();
    for line in patch.lines() {
        let marked = ["*** Update File: ", "*** Add File: "].iter().find_map(|mark| line.strip_prefix(mark));
        let gone = line.strip_prefix("*** Delete File: ");
        let plain = line.strip_prefix("+++ ").filter(|path| *path != "/dev/null");
        let path = marked.or(gone).or(plain.map(|path| path.strip_prefix("b/").unwrap_or(path)));
        if let Some(path) = path.map(str::trim)
            && !files.iter().any(|(known, _)| *known == path)
        {
            files.push((path, gone.is_some()));
        }
    }
    files
}

fn lines_gone(old: &str, new: &str) -> u32 {
    let mut kept: FxHashMap<&str, i64> = FxHashMap::default();
    new.lines().for_each(|line| *kept.entry(line).or_default() += 1);
    let mut gone = 0;
    for line in old.lines().filter(|line| !line.trim().is_empty()) {
        let left = kept.entry(line).or_default();
        *left -= 1;
        gone += u32::from(*left < 0);
    }
    gone
}

fn clip(text: &str) -> String {
    let mut lines: Vec<&str> = text.lines().take(DETAIL_LINES).collect();
    let left = text.lines().count().saturating_sub(DETAIL_LINES);
    let more = format!("{left} more lines");
    if left > 0 {
        lines.push(&more);
    }
    lines.join("\n")
}

fn digest(fresh: Fresh, folder: &str) -> Call {
    let input = &fresh.input;
    let kind = ToolKind::of(&fresh.name);
    let mut call = Call { at: fresh.at, settled: fresh.settled, failed: fresh.failed, ..Call::default() };
    let mut paths: Vec<&str> = text(input, &["path", "filePath", "file_path", "file"]).into_iter().collect();
    match kind {
        ToolKind::Read => call.reads = true,
        ToolKind::Agent => call.starts = fresh.name != "mesh",
        ToolKind::Edit => {
            call.edits = true;
            let patch = text(input, &["patch", "patchText", "diff"]);
            let mut changes: Vec<(&str, &str)> = Vec::new();
            let pair = |value: &'_ Value| -> Option<(String, String)> {
                let new = text(value, &["newString", "newText", "content"])?;
                Some((text(value, &["oldString", "oldText"]).unwrap_or_default().to_owned(), new.to_owned()))
            };
            let mut pairs: Vec<(String, String)> = pair(input).into_iter().collect();
            pairs.extend(input.get("edits").and_then(Value::as_array).into_iter().flatten().filter_map(pair));
            changes.extend(pairs.iter().map(|(old, new)| (old.as_str(), new.as_str())));
            let mut diff: Vec<String> = Vec::new();
            for (old, new) in &changes {
                call.lines_gone += lines_gone(old, new);
                diff.extend(old.lines().map(|line| format!("-{line}")));
                diff.extend(new.lines().map(|line| format!("+{line}")));
            }
            if let Some(patch) = patch {
                for (path, gone) in patched(patch) {
                    call.files_gone += u32::from(gone);
                    paths.push(path);
                }
                let body = patch.lines().filter(|line| !line.starts_with("---") && !line.starts_with("+++"));
                call.lines_gone += body.clone().filter(|line| line.starts_with('-')).count() as u32;
                diff.extend(body.map(str::to_owned));
            }
            call.lines_gone = call.lines_gone.max(fresh.deletions.unwrap_or(0));
            call.creates =
                changes.iter().all(|(old, _)| old.is_empty()) && patch.is_none_or(|it| it.contains("*** Add File"));
            let added: Vec<&str> = diff.iter().filter_map(|line| line.strip_prefix('+')).collect();
            call.package = paths.iter().find_map(|path| package_line(path, &added, &diff));
            let whole = diff.join("\n");
            let new = added.join("\n");
            call.secret = secrets::find(&new).first().map(|(_, kind)| *kind);
            call.detail = Some(Detail::Diff(clip(&secrets::redact(&whole)).into()));
        }
        _ => {}
    }
    for path in paths {
        let (path, outside) = place(path, folder);
        if path.is_empty() || call.paths.contains(&path) {
            continue;
        }
        if outside {
            call.outside.push(path.clone());
        }
        call.paths.push(path);
    }
    if let Some(url) = text(input, &["url"]) {
        call.hosts.extend(hosts(url));
        call.detail.get_or_insert_with(|| Detail::Command(clip(&secrets::redact(url)).into()));
    }
    if matches!(kind, ToolKind::Shell | ToolKind::Verify)
        && let Some(command) = text(input, &["command", "code"])
    {
        for words in pattern::commands(command) {
            removal(&words, &mut call);
            call.package = call.package.take().or_else(|| installed(&words));
        }
        call.hosts.extend(hosts(command));
        let safe: Arc<str> = secrets::redact(command).into();
        call.detail = Some(Detail::Command(clip(&safe).into()));
        call.command = Some(safe.to_string());
    }
    call.id = fresh.id;
    call
}

/// The words after `sudo` and settings like `CI=1`.
fn program(words: &[String]) -> &[String] {
    let skip = words.iter().take_while(|word| matches!(word.as_str(), "sudo" | "env") || word.contains('=')).count();
    &words[skip..]
}

fn removal(words: &[String], call: &mut Call) {
    let words = program(words);
    let rest = match words {
        [git, rm, rest @ ..] if git == "git" && rm == "rm" => rest,
        [rm, rest @ ..] if ["rm", "del", "rmdir", "unlink", "Remove-Item"].contains(&rm.as_str()) => rest,
        _ => return,
    };
    let files = rest.iter().filter(|word| !word.starts_with('-') && !word.starts_with('/')).count()
        + rest.iter().filter(|word| word.len() > 2 && word.starts_with('/')).count();
    let deep = |word: &String| {
        word == "--recursive"
            || word.eq_ignore_ascii_case("-recurse")
            || word == "/s"
            || (word.starts_with('-') && !word.starts_with("--") && word.contains(['r', 'R']) && word.len() <= 4)
    };
    call.files_gone += files as u32;
    call.folder_gone |=
        files > 0 && (words[0] == "rmdir" || rest.iter().any(deep) || rest.iter().any(|word| word.contains('*')));
}

fn installed(words: &[String]) -> Option<String> {
    let words = program(words);
    let word = |ix: usize| words.get(ix).map(String::as_str).unwrap_or_default();
    let from = match (word(0), word(1)) {
        ("bun" | "pnpm" | "yarn" | "cargo" | "uv" | "poetry" | "deno", "add") => 2,
        ("npm" | "pnpm" | "bun", "install" | "i") | ("pip" | "pip3" | "gem", "install") => 2,
        ("go", "get") => 2,
        ("dotnet", "add") => 3,
        ("uv", "pip") if word(2) == "install" => 3,
        ("python" | "python3", "-m") if word(2) == "pip" && word(3) == "install" => 4,
        _ => return None,
    };
    let args = &words[from.min(words.len())..];
    if args.iter().any(|word| word == "-r" || word == "--requirement") {
        return None;
    }
    let names: Vec<&str> = args.iter().map(String::as_str).filter(|word| !word.starts_with(['-', '.'])).collect();
    (!names.is_empty()).then(|| names.join(", "))
}

/// The package a manifest edit adds, going by the shape of the new line.
fn package_line(path: &str, added: &[&str], diff: &[String]) -> Option<String> {
    let file = path.rsplit(['/', '\\']).next()?.to_ascii_lowercase();
    let version = |text: &str| {
        let text = text.trim().trim_start_matches(['"', '\'', '^', '~', '=', '>', '<', ' ', 'v']);
        text.starts_with(|first: char| first.is_ascii_digit() || first == '*')
            || ["workspace:", "npm:", "git", "file:", "catalog:", "latest"].iter().any(|start| text.starts_with(start))
    };
    let clean = |name: &str| name.trim().trim_matches(['"', '\'']).to_owned();
    let name = |line: &str| -> Option<String> {
        let line = line.trim();
        match file.as_str() {
            "package.json" => {
                let (name, value) = line.split_once("\":")?;
                let name = clean(name);
                (name != "version" && name != "node" && version(value)).then_some(name)
            }
            "cargo.toml" | "pyproject.toml" => {
                let (name, value) = line.split_once('=').unwrap_or((line, ""));
                let name = clean(name);
                if file == "pyproject.toml" && value.starts_with('=') {
                    return Some(name.trim_end_matches(['>', '<', '~', '=']).to_owned());
                }
                let known =
                    ["version", "edition", "rust-version", "resolver", "requires-python"].contains(&name.as_str());
                let table = value.contains("version")
                    || value.contains("path")
                    || value.contains("workspace")
                    || value.contains("git");
                (!known
                    && !name.is_empty()
                    && !name.contains([' ', '['])
                    && (version(value) || (value.trim().starts_with('{') && table)))
                    .then_some(name)
            }
            "go.mod" => {
                let mut words = line.trim_start_matches("require ").split_whitespace();
                let name = words.next()?;
                (name.contains('/') && words.next()?.starts_with('v')).then(|| name.to_owned())
            }
            "gemfile" => line.strip_prefix("gem ").and_then(|rest| rest.split(',').next()).map(clean),
            _ if file.starts_with("requirements") && file.ends_with(".txt") => {
                let end = line.find(['=', '>', '<', '~', '[', ';', ' ', '!']).unwrap_or(line.len());
                let start = line.starts_with(|first: char| first.is_ascii_alphanumeric());
                (start && end > 0).then(|| line[..end].to_owned())
            }
            _ => None,
        }
    };
    // Raising the version of a package that was there is not a new dependency.
    let before: FxHashSet<String> =
        diff.iter().filter_map(|line| line.strip_prefix(['-', ' '])).filter_map(name).collect();
    added.iter().filter_map(|line| name(line)).find(|name| !before.contains(name))
}

fn hosts(text: &str) -> Vec<String> {
    let mut found: Vec<String> = Vec::new();
    let mut keep = |host: &str| {
        let host = host.rsplit('@').next().unwrap_or(host);
        let host = if host.starts_with('[') { host } else { host.split(':').next().unwrap_or(host) };
        let host = host.to_ascii_lowercase();
        let local = ["localhost", "127.0.0.1", "0.0.0.0", "[::1]"].contains(&host.trim_end_matches(']'))
            || host.starts_with("[::1]")
            || host.ends_with(".localhost");
        if !local && host.contains('.') && !found.contains(&host) {
            found.push(host);
        }
    };
    for (at, mark) in text.match_indices("://") {
        let start = text[..at].rfind(|letter: char| !letter.is_ascii_alphabetic()).map_or(0, |ix| ix + 1);
        if ["http", "https", "ftp", "ssh", "git", "ws", "wss"].contains(&&text[start..at]) {
            let rest = &text[at + mark.len()..];
            let end = rest.find(|letter: char| !(letter.is_ascii_alphanumeric() || ".-:@[]_".contains(letter)));
            keep(&rest[..end.unwrap_or(rest.len())]);
        }
    }
    for words in pattern::commands(text) {
        let words = program(&words);
        let bare = ["curl", "wget", "ssh", "scp", "ping", "git"].contains(&words.first().map_or("", String::as_str));
        for word in words.iter().skip(1).filter(|word| bare && !word.contains("://") && !word.starts_with('-')) {
            let name = word.split('/').next().unwrap_or_default();
            let remote = word.contains('@') && word.contains(['.', ':']);
            let ending = name.rsplit('.').next().unwrap_or_default();
            let named = words[0] != "git" && name.contains('.') && ending.len() >= 2 && !name.starts_with('.');
            let output = ["html", "json", "txt", "zip", "gz", "tgz", "sh", "md", "log", "xml", "csv"].contains(&ending);
            if remote || (named && !output && ending.bytes().all(|byte| byte.is_ascii_alphabetic())) {
                keep(name);
            }
        }
    }
    found
}

fn is_test(path: &str) -> bool {
    let file = path.rsplit('/').next().unwrap_or(path);
    let folder =
        path.split('/').rev().skip(1).any(|part| ["test", "tests", "__tests__", "spec", "e2e"].contains(&part));
    folder
        || [".test.", ".spec.", "_test.", "_spec."].iter().any(|mark| file.contains(mark))
        || file.starts_with("test_")
}

/// The name a test and its code share.
fn stem(path: &str) -> String {
    let file = path.rsplit('/').next().unwrap_or(path).to_ascii_lowercase();
    let name = file.split('.').next().unwrap_or(&file);
    let name = name.strip_prefix("test_").unwrap_or(name);
    ["_test", "_spec", "-test"].iter().find_map(|end| name.strip_suffix(end)).unwrap_or(name).to_owned()
}

fn plural(count: u32, one: &str) -> String {
    if count == 1 { format!("1 {one}") } else { format!("{count} {one}s") }
}

/// Every place in the loaded history where this wire is crossed, oldest first.
pub fn replay(wire: &Wire, tape: &Tape, now: Millis) -> Vec<Crossing> {
    let mut found = Vec::new();
    for (id, agent) in &tape.agents {
        let here = wire.session.as_ref().is_none_or(|session| agent.line.contains(session))
            && wire.project.as_ref().is_none_or(|project| agent.project == *project);
        if here {
            walk(wire, id, agent, now, &mut found);
        }
    }
    found.sort_by(|a, b| a.at.total_cmp(&b.at));
    found
}

fn walk(wire: &Wire, id: &Id, agent: &Agent, now: Millis, found: &mut Vec<Crossing>) {
    let start = |key: &str, at: Millis, what: String| Crossing {
        key: format!("{}:{id}:{key}", wire.id),
        wire: wire.id,
        session: id.clone(),
        at,
        what,
        subject: None,
        about: About::Total,
        value: 0.0,
        detail: None,
    };
    match wire.when {
        Condition::Cost { most } => {
            if let Some((at, total)) = agent.spent.iter().find(|(_, total)| *total > most) {
                found.push(Crossing { value: *total, ..start("cost", *at, format!("Has cost ${total:.2} so far")) });
            }
            return;
        }
        Condition::Minutes { most } => {
            let limit = f64::from(most) * MINUTE;
            for run in agent.runs.iter().filter(|run| run.end.unwrap_or(now) - run.start > limit) {
                let what = format!("Worked longer than {}", plural(most, "minute"));
                found.push(Crossing { value: f64::from(most), ..start(&run.id, run.start + limit, what) });
            }
            return;
        }
        _ => {}
    }
    let mut seen: FxHashSet<&str> = FxHashSet::default();
    let mut shell_text = String::new();
    let mut changed: FxHashMap<String, (bool, bool)> = FxHashMap::default();
    let (mut files_gone, mut started, mut over) = (0_u32, 0_u32, false);
    for call in &agent.calls {
        let mut cross = |about: About, subject: Option<&str>, value: f64, what: String| {
            found.push(Crossing {
                about,
                subject: subject.map(str::to_owned),
                value,
                detail: call.detail.clone(),
                ..start(&call.id, call.at, what)
            });
        };
        let edited = call.edits && !call.failed;
        let free = |path: &&String| !path_matches(&wire.except, path) || wire.except.trim().is_empty();
        let command_free = || {
            call.command
                .as_ref()
                .is_none_or(|command| wire.except.trim().is_empty() || !pattern::command_matches(&wire.except, command))
        };
        match &wire.when {
            Condition::Path { how, pattern } => {
                let fits = match how {
                    Touch::Any => edited || call.reads,
                    Touch::Edit => edited,
                    Touch::Read => call.reads,
                };
                if fits && let Some(path) = call.paths.iter().filter(free).find(|path| path_matches(pattern, path)) {
                    let verb = if call.reads { "Read" } else { "Edited" };
                    cross(About::Path, Some(path), 0.0, format!("{verb} {path}"));
                }
            }
            Condition::Command { words } => {
                if let Some(command) = &call.command
                    && pattern::command_matches(words, command)
                    && command_free()
                {
                    let line = command.lines().next().unwrap_or_default();
                    cross(About::Command, Some(command), 0.0, format!("Ran {line}"));
                }
            }
            Condition::Unread => {
                if edited && !call.creates && !agent.partial {
                    let blind = |path: &&String| !seen.contains(path.as_str()) && !shell_text.contains(path.as_str());
                    if let Some(path) = call.paths.iter().filter(free).find(blind) {
                        cross(About::Path, Some(path), 0.0, format!("Edited {path} without reading it"));
                    }
                }
            }
            Condition::LinesDeleted { most } => {
                if edited
                    && call.lines_gone > *most
                    && let Some(path) = call.paths.iter().find(free)
                {
                    let what = format!("Removed {} from {path}", plural(call.lines_gone, "line"));
                    cross(About::Path, Some(path), f64::from(call.lines_gone), what);
                }
            }
            Condition::FilesDeleted { most } => {
                if !call.failed && call.files_gone > 0 && command_free() {
                    files_gone += call.files_gone;
                    let first = files_gone > *most && !over;
                    over |= first;
                    if first || call.folder_gone {
                        let what = if call.folder_gone {
                            format!("Removed a whole folder: {}", call.command.as_deref().unwrap_or_default())
                        } else {
                            format!("Has deleted {}", plural(files_gone, "file"))
                        };
                        let subject = call.command.as_deref();
                        cross(About::Command, subject, f64::from(files_gone), what);
                    }
                }
            }
            Condition::TestAndCode => {
                for path in call.paths.iter().filter(|_| edited).filter(free) {
                    let (test, name) = (is_test(path), stem(path));
                    let pair = changed.entry(name.clone()).or_default();
                    let done = pair.0 && pair.1;
                    if test {
                        pair.0 = true
                    } else {
                        pair.1 = true
                    }
                    if !done && pair.0 && pair.1 {
                        cross(About::Path, Some(path), 0.0, format!("Changed {name} and the test for it"));
                        break;
                    }
                }
            }
            Condition::Dependency => {
                if let Some(package) = call.package.as_ref().filter(|_| !call.failed && command_free()) {
                    cross(About::Command, call.command.as_deref(), 0.0, format!("Added {package}"));
                }
            }
            Condition::Secret => {
                if let Some(kind) = call.secret.filter(|_| edited)
                    && let Some(path) = call.paths.iter().find(free)
                {
                    cross(About::Path, Some(path), 0.0, format!("Wrote what looks like {kind} into {path}"));
                }
            }
            Condition::Online { allowed } => {
                if let Some(host) = call.hosts.iter().find(|host| !pattern::host_listed(allowed, host)) {
                    cross(About::Host, Some(host), 0.0, format!("Went online to {host}"));
                }
            }
            Condition::Subagents { most } => {
                started += u32::from(call.starts && !call.failed);
                if started > *most && !over {
                    over = true;
                    cross(About::Total, None, f64::from(started), format!("Started {}", plural(started, "subagent")));
                }
            }
            Condition::Outside => {
                if edited && let Some(path) = call.outside.iter().find(free) {
                    cross(
                        About::Path,
                        Some(path),
                        0.0,
                        format!("Edited {path}, outside {}", folder_name(&agent.folder)),
                    );
                }
            }
            Condition::Cost { .. } | Condition::Minutes { .. } => {}
        }
        if (call.reads && !call.failed) || edited {
            seen.extend(call.paths.iter().map(String::as_str));
        }
        if matches!(wire.when, Condition::Unread)
            && let Some(command) = &call.command
        {
            shell_text.push_str(&command.replace('\\', "/"));
            shell_text.push('\n');
        }
    }
}

fn folder_name(folder: &str) -> &str {
    folder
        .trim_end_matches(['/', '\\'])
        .rsplit(['/', '\\'])
        .next()
        .filter(|name| !name.is_empty())
        .unwrap_or("its folder")
}

/// The crossings that are news: after the wire was set, after the app opened, and not told before.
pub fn news(wires: &[Wire], tape: &Tape, now: Millis, opened: Millis, told: &FxHashSet<String>) -> Vec<Crossing> {
    let mut found: Vec<Crossing> = wires
        .iter()
        .filter(|wire| wire.on)
        .flat_map(|wire| replay(wire, tape, now).into_iter().filter(|crossing| crossing.at >= wire.since.max(opened)))
        .filter(|crossing| !told.contains(&crossing.key))
        .collect();
    found.sort_by(|a, b| a.at.total_cmp(&b.at));
    found
}

/// A wire worth setting, with the reason in one line.
#[derive(Clone, Debug, PartialEq)]
pub struct Starter {
    pub wire: Wire,
    pub why: String,
    pub times: usize,
}

const TENDER: [&str; 12] = [
    "migrations",
    "infra",
    "terraform",
    "workflows",
    "deploy",
    "auth",
    "billing",
    "payments",
    "secrets",
    "security",
    "k8s",
    "database",
];
const SHARP: [(&str, &str); 6] = [
    ("git push --force, git push -f", "force pushed"),
    ("rm -rf, rm -r, rm -fr", "removed a folder"),
    ("git reset --hard, git clean, git checkout --", "threw away local changes"),
    ("*--no-verify*", "skipped the commit checks"),
    ("*migrate*", "ran a migration"),
    ("npm publish, cargo publish, *deploy*", "published or deployed"),
];
const MOST_STARTERS: usize = 5;

fn times(count: usize) -> String {
    match count {
        1 => "once".to_owned(),
        2 => "twice".to_owned(),
        count => format!("{count} times"),
    }
}

/// Wires that this history suggests. Each one was played over it, so the counts are real.
pub fn starters(tape: &Tape, wires: &[Wire], now: Millis) -> Vec<Starter> {
    let mut folders: BTreeMap<String, usize> = BTreeMap::new();
    for call in tape.agents.values().flat_map(|agent| &agent.calls).filter(|call| call.edits && !call.failed) {
        for path in &call.paths {
            let mut parts: Vec<&str> = path.split('/').collect();
            parts.pop();
            if let Some(part) = parts.iter().find(|part| TENDER.contains(&part.to_ascii_lowercase().as_str())) {
                *folders.entry((*part).to_owned()).or_default() += 1;
            }
        }
    }
    let mut folders: Vec<_> = folders.into_keys().collect();
    folders.sort_by_key(|folder| TENDER.iter().position(|known| folder.eq_ignore_ascii_case(known)));
    let mut ideas: Vec<(Condition, Box<dyn Fn(&[Crossing]) -> String>)> = Vec::new();
    for (words, did) in SHARP {
        let when = Condition::Command { words: words.to_owned() };
        ideas.push((when, Box::new(move |found| format!("An agent {did} {}.", times(found.len())))));
    }
    for folder in folders.into_iter().take(2) {
        let when = Condition::Path { how: Touch::Edit, pattern: format!("{folder}/**") };
        ideas.push((when, Box::new(move |found| format!("Agents have edited {folder}/ {}.", times(found.len())))));
    }
    ideas.push((
        Condition::TestAndCode,
        Box::new(|found| format!("A test and its code changed together {}.", times(found.len()))),
    ));
    ideas.push((
        Condition::Dependency,
        Box::new(|found| {
            format!("{} {}.", found[0].what, if found.len() == 1 { "in one session" } else { "and more" })
        }),
    ));
    ideas.push((
        Condition::Unread,
        Box::new(|found| format!("Files were edited without being read {}.", times(found.len()))),
    ));
    let dearest = tape.agents.values().filter_map(|agent| Some(agent.spent.last()?.1)).fold(0.0, f64::max);
    if dearest >= 0.5 {
        // Just under the dearest agent so far, so the wire would have spoken up for it.
        let most = if dearest > 2.0 { (dearest * 0.8).floor() } else { (dearest * 8.0).floor() / 10.0 };
        let why = format!("The most expensive agent has cost ${dearest:.2}.");
        ideas.push((Condition::Cost { most }, Box::new(move |_| why.clone())));
    }
    ideas
        .into_iter()
        .filter(|(when, _)| !wires.iter().any(|wire| wire.when == *when))
        .filter_map(|(when, why)| {
            let wire = Wire::on(when);
            let found = replay(&wire, tape, now);
            (!found.is_empty()).then(|| Starter { why: why(&found), times: found.len(), wire })
        })
        .take(MOST_STARTERS)
        .collect()
}

/// Lines that make sense in most projects.
pub fn presets(wires: &[Wire], tape: &Tape, now: Millis) -> Vec<Starter> {
    [
        (Condition::Secret, "Keys belong in the environment, not in a file."),
        (Condition::Outside, "Work should stay inside the project."),
        (Condition::Command { words: SHARP[0].0.to_owned() }, "A force push can remove other people's work."),
        (Condition::LinesDeleted { most: 100 }, "Large deletions deserve a look."),
        (Condition::Minutes { most: 30 }, "An agent that runs for long is often stuck."),
    ]
    .into_iter()
    .filter(|(when, _)| !wires.iter().any(|wire| wire.when == *when))
    .map(|(when, why)| {
        let wire = Wire::on(when);
        Starter { times: replay(&wire, tape, now).len(), why: why.to_owned(), wire }
    })
    .collect()
}

/// The wires as one file.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Saved {
    pub tripwires: Vec<Wire>,
}

pub fn export(wires: &[Wire]) -> String {
    serde_json::to_string_pretty(&Saved { tripwires: wires.to_vec() }).unwrap_or_default()
}

/// Reads wires from pasted text. They come in new, and none may stop an agent until the user says so again.
pub fn import(text: &str, wires: &[Wire], now: Millis) -> Result<Vec<Wire>, &'static str> {
    let saved: Saved = serde_json::from_str(text.trim()).map_err(|_| "The clipboard holds no tripwires.")?;
    if saved.tripwires.is_empty() {
        return Err("The clipboard holds no tripwires.");
    }
    let mut next = next_id(wires);
    let mut added = Vec::new();
    for wire in saved.tripwires {
        let same = |known: &Wire| {
            known.when == wire.when
                && known.project == wire.project
                && known.session == wire.session
                && known.except == wire.except
        };
        if wires.iter().chain(&added).any(same) {
            continue;
        }
        added.push(Wire { id: next, since: now, stop: false, ..wire });
        next += 1;
    }
    if added.is_empty() { Err("You already have these tripwires.") } else { Ok(added) }
}

pub fn next_id(wires: &[Wire]) -> u64 {
    wires.iter().map(|wire| wire.id).max().unwrap_or(0) + 1
}

/// How the user might read a count from the replay.
pub fn verdict(times: usize, agents: usize) -> &'static str {
    match times {
        0 => "Quiet so far. It speaks up only when something new happens.",
        _ if times > 12 || times > agents.max(3) * 2 => "That is a lot. Narrow it, or add an exception.",
        _ => "That looks about right if each of these deserved a look.",
    }
}

#[cfg(test)]
mod tests;
