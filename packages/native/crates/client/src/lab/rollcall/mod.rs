//! One message to many agents: who is in the room, what each gets, and what each answered.

pub mod demo;
pub mod parse;

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::model::*;
use crate::store::{RunState, Session, Store};
use parse::{is_nothing, keywords, likeness, paths, same_file};

const MINUTE: f64 = 60_000.0;
const HOUR: f64 = 60.0 * MINUTE;
/// Agents quiet for longer are left out until the user asks for them.
pub const RECENT: f64 = 12.0 * HOUR;
/// The service and this app may disagree about the time by a little.
const SKEW: f64 = 5_000.0;
/// Kept roll calls, newest last.
const KEPT: usize = 12;
const LONGEST: usize = 4_000;

pub const SLOTS: [&str; 5] = ["{name}", "{task}", "{project}", "{files}", "{last error}"];

/// How a message reaches an agent, which depends on what it is doing now.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Route {
    /// Running: it reads the message before its next step.
    Steer,
    /// Waiting for an answer from the user first.
    Held,
    /// Idle: the message starts a new turn.
    Prompt,
}

/// One agent in the room.
#[derive(Clone, Debug, PartialEq)]
pub struct Seat {
    pub id: Id,
    pub name: String,
    pub task: String,
    /// The folder is the identity: the same project id can have several worktrees.
    pub directory: String,
    pub project: String,
    pub model: String,
    pub run: RunState,
    pub route: Route,
    /// What it does now, in a few words.
    pub now: String,
    pub files: Vec<String>,
    pub error: Option<String>,
    pub lead: Option<Id>,
    pub created: Millis,
    /// When its current or last run started.
    pub started: Option<Millis>,
}

/// The agents worth talking to, grouped by project, leads before their subagents. Also how many were left out.
pub fn seats(store: &Store, now: Millis, everyone: bool) -> (Vec<Seat>, usize) {
    let mut left_out = 0;
    let mut known: Vec<(&Session, Millis)> = Vec::new();
    for session in store.sessions.values().filter(|session| session.info.time.archived.is_none()) {
        let recent = now - session.info.time.updated.max(session.last_activity) < RECENT;
        if !(everyone || recent || session.run.is_live() || waits(store, &session.info.id)) {
            left_out += 1;
            continue;
        }
        let root = store.root_of(&session.info.id).map_or(session.info.time.created, |root| root.info.time.created);
        known.push((session, root));
    }
    known.sort_by(|(a, a_root), (b, b_root)| {
        let project = project_name(store, &a.info).cmp(&project_name(store, &b.info));
        project
            .then_with(|| a.info.location.directory.cmp(&b.info.location.directory))
            .then_with(|| b_root.total_cmp(a_root))
            .then_with(|| a.info.parent.is_some().cmp(&b.info.parent.is_some()))
            .then_with(|| a.info.time.created.total_cmp(&b.info.time.created))
    });
    (known.into_iter().map(|(session, _)| seat(store, session)).collect(), left_out)
}

fn waits(store: &Store, id: &Id) -> bool {
    store.permissions.iter().any(|ask| ask.session == *id) || store.forms.iter().any(|form| form.session == *id)
}

fn project_name(store: &Store, info: &SessionInfo) -> String {
    if let Some(project) = store.projects.iter().find(|project| project.id == info.project) {
        return project.label().to_owned();
    }
    let folder = info.location.directory.rsplit(['/', '\\']).find(|part| !part.is_empty());
    folder.unwrap_or("No project").to_owned()
}

fn seat(store: &Store, session: &Session) -> Seat {
    let info = &session.info;
    let held = waits(store, &info.id);
    let messages = store.transcript(&info.id).map(|known| &known.messages[..]).unwrap_or_default();
    let route = match session.run {
        _ if held => Route::Held,
        run if run.is_live() => Route::Steer,
        _ => Route::Prompt,
    };
    Seat {
        id: info.id.clone(),
        name: info.title.clone().filter(|title| !title.is_empty()).unwrap_or_else(|| "Untitled".into()),
        task: messages.iter().find_map(task).unwrap_or_default(),
        directory: info.location.directory.clone(),
        project: project_name(store, info),
        model: info.model.as_ref().map(|model| model.id.clone()).unwrap_or_default(),
        run: session.run,
        route,
        now: doing(session.run, held, messages, &info.location.directory),
        files: changed(messages, &info.location.directory),
        error: last_error(messages),
        lead: info.parent.clone(),
        created: info.time.created,
        started: info.time.busy,
    }
}

fn task(message: &Message) -> Option<String> {
    let (MessageBody::User { text, .. } | MessageBody::Synthetic { text, .. }) = &message.body else { return None };
    (!text.trim().is_empty()).then(|| clip(text, 160))
}

fn doing(run: RunState, held: bool, messages: &[Message], directory: &str) -> String {
    if held {
        return "Waits for your answer".into();
    }
    match run {
        RunState::Thinking => return "Thinking".into(),
        RunState::Writing => return "Writing".into(),
        RunState::Retrying => return "Trying the model again".into(),
        RunState::Failed => return "Stopped by an error".into(),
        RunState::Interrupted => return "Stopped by you".into(),
        RunState::Idle => return "Idle".into(),
        RunState::Working => {}
    }
    let Some(tool) = tools(messages).last() else { return "Working".into() };
    let path = tool.state.input().and_then(target).map(|path| relative(&path, directory));
    let name = path.as_deref().and_then(|path| path.rsplit('/').next());
    let what = match ToolKind::of(&tool.name) {
        ToolKind::Read => "Reading",
        ToolKind::Search => "Searching",
        ToolKind::Edit => "Changing",
        ToolKind::Shell => "Running a command",
        ToolKind::Verify => "Checking its work",
        ToolKind::Web => "Reading online",
        ToolKind::Agent => "Waiting for its agents",
        ToolKind::Other => "Working",
    };
    match (what, name) {
        ("Reading" | "Changing", Some(name)) => format!("{what} {name}"),
        ("Reading" | "Changing", None) => format!("{what} files"),
        _ => what.to_owned(),
    }
}

fn tools(messages: &[Message]) -> impl DoubleEndedIterator<Item = &ToolPart> {
    messages.iter().flat_map(|message| {
        let content = match &message.body {
            MessageBody::Assistant(assistant) => &assistant.content[..],
            _ => &[],
        };
        content.iter().filter_map(|part| match part {
            Part::Tool(tool) => Some(tool),
            _ => None,
        })
    })
}

fn target(input: &Value) -> Option<String> {
    ["path", "filePath", "file_path", "file"].iter().find_map(|key| input.get(key)?.as_str()).map(str::to_owned)
}

fn relative(path: &str, directory: &str) -> String {
    let (path, directory) = (path.replace('\\', "/"), directory.replace('\\', "/"));
    let inside = path.strip_prefix(directory.trim_end_matches('/')).and_then(|rest| rest.strip_prefix('/'));
    inside.map_or_else(|| path.trim_start_matches("./").to_owned(), str::to_owned)
}

fn changed(messages: &[Message], directory: &str) -> Vec<String> {
    let mut files: Vec<String> = Vec::new();
    for tool in tools(messages) {
        let settled = !matches!(tool.state, ToolState::Error { .. } | ToolState::Streaming { .. });
        if !settled || ToolKind::of(&tool.name) != ToolKind::Edit {
            continue;
        }
        let Some(path) = tool.state.input().and_then(target) else { continue };
        let path = relative(&path, directory);
        files.retain(|known| *known != path);
        files.push(path);
    }
    files.reverse();
    files
}

fn last_error(messages: &[Message]) -> Option<String> {
    messages.iter().rev().find_map(|message| match &message.body {
        MessageBody::Assistant(assistant) => {
            let own = assistant.error.as_ref().map(|error| clip(&error.message, 200));
            own.or_else(|| {
                assistant.content.iter().rev().find_map(|part| match part {
                    Part::Tool(ToolPart { state: ToolState::Error { error, .. }, .. }) => {
                        Some(clip(&error.message, 200))
                    }
                    _ => None,
                })
            })
        }
        MessageBody::Idle { error: Some(error), .. } => Some(clip(&error.message, 200)),
        _ => None,
    })
}

/// One line, cut at a word.
pub fn clip(text: &str, longest: usize) -> String {
    let line = text.split_whitespace().collect::<Vec<_>>().join(" ");
    if line.chars().count() <= longest {
        return line;
    }
    let cut: String = line.chars().take(longest).collect();
    format!("{}...", cut.rsplit_once(' ').map_or(cut.as_str(), |(head, _)| head))
}

/// A choice of agents worked out from what they do now.
#[derive(Clone, Debug, PartialEq)]
pub struct QuickSet {
    pub label: String,
    pub ids: Vec<Id>,
}

pub fn quick_sets(seats: &[Seat]) -> Vec<QuickSet> {
    let pick = |label: String, keep: &dyn Fn(&Seat) -> bool| QuickSet {
        label,
        ids: seats.iter().filter(|seat| keep(seat)).map(|seat| seat.id.clone()).collect(),
    };
    let mut sets = vec![
        pick("Everyone working".into(), &|seat| seat.route == Route::Steer),
        pick("Waiting for you".into(), &|seat| seat.route == Route::Held),
    ];
    let mut projects: Vec<&str> = seats.iter().map(|seat| seat.project.as_str()).collect();
    projects.dedup();
    if projects.len() > 1 {
        sets.extend(projects.iter().map(|&project| pick(format!("All in {project}"), &|seat| seat.project == project)));
    }
    for folder in shared(seats.iter().map(|seat| folders(&seat.files)), 3) {
        let inside = |file: &String| file.strip_prefix(&folder).is_some_and(|rest| rest.starts_with('/'));
        sets.push(pick(format!("Touched {folder}"), &|seat| seat.files.iter().any(inside)));
    }
    for model in shared(seats.iter().map(|seat| vec![seat.model.clone()]), 4) {
        sets.push(pick(format!("Using {model}"), &|seat| seat.model == model));
    }
    sets.retain(|set| !set.ids.is_empty());
    sets
}

/// Values at least two agents share, the most common first.
fn shared(values: impl Iterator<Item = Vec<String>>, most: usize) -> Vec<String> {
    let mut counts: BTreeMap<String, usize> = BTreeMap::new();
    for value in values.flatten().filter(|value| !value.is_empty()) {
        *counts.entry(value).or_default() += 1;
    }
    let mut counts: Vec<_> = counts.into_iter().filter(|(_, count)| *count > 1).collect();
    counts.sort_by_key(|(_, count)| std::cmp::Reverse(*count));
    counts.into_iter().take(most).map(|(value, _)| value).collect()
}

/// The folders of a project an agent changed, two levels deep.
fn folders(files: &[String]) -> Vec<String> {
    let mut found: Vec<String> = files
        .iter()
        .filter_map(|file| {
            let parts: Vec<&str> = file.split('/').collect();
            (parts.len() > 2 && !parts[0].is_empty()).then(|| parts[..2].join("/"))
        })
        .collect();
    found.sort();
    found.dedup();
    found
}

/// Puts an agent's own facts into the message. An unknown word in braces stays as it is.
pub fn fill(template: &str, seat: &Seat) -> String {
    let or = |value: &str, none: &str| if value.is_empty() { none.to_owned() } else { value.to_owned() };
    let files = match seat.files.len() {
        0 => "no files yet".to_owned(),
        1..=5 => seat.files.join(", "),
        more => format!("{} and {} more", seat.files[..5].join(", "), more - 5),
    };
    template
        .replace("{name}", &seat.name)
        .replace("{task}", &or(&seat.task, "your task"))
        .replace("{project}", &seat.project)
        .replace("{files}", &files)
        .replace("{last error}", seat.error.as_deref().unwrap_or("no error"))
}

/// A question that ships with the app.
pub struct Preset {
    pub name: &'static str,
    pub question: &'static str,
    pub columns: &'static [&'static str],
}

pub const PRESETS: [Preset; 4] = [
    Preset {
        name: "Where are you",
        question: "In one sentence each: what are you doing, what is in your way, what is next?",
        columns: &["Doing", "In the way", "Next"],
    },
    Preset {
        name: "Next files",
        question: "Which files will you change next? Give their paths.",
        columns: &["Files", "Why"],
    },
    Preset { name: "Least sure", question: "What are you least sure about?", columns: &["Least sure", "How to check"] },
    Preset {
        name: "Hand over",
        question: "What would you tell someone taking over from you?",
        columns: &["Done", "Watch out", "Next"],
    },
];

/// "Doing, In the way, Next" as typed by the user.
pub fn columns(text: &str) -> Vec<String> {
    let mut columns: Vec<String> = Vec::new();
    for name in text.split([',', '\n']).map(|name| name.trim().trim_end_matches(':').trim()) {
        if !name.is_empty() && !columns.iter().any(|known| known.eq_ignore_ascii_case(name)) && columns.len() < 5 {
            columns.push(name.to_owned());
        }
    }
    columns
}

/// The question as an agent reads it.
pub fn ask(question: &str, columns: &[String]) -> String {
    let question = question.trim();
    let aside = "This is a quick check, so keep your plan and carry on afterwards.";
    if columns.is_empty() {
        return format!("{question}\n\n{aside}");
    }
    let lines: Vec<String> = columns.iter().map(|column| format!("{column}: ...")).collect();
    format!("{question}\n\nAnswer first, in short lines that start with these labels:\n{}\n\n{aside}", lines.join("\n"))
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Answer {
    pub text: String,
    /// Milliseconds from sending the question to the end of the answer.
    pub took: Millis,
    message: String,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Asked {
    pub id: Id,
    pub name: String,
    pub project: String,
    #[serde(default)]
    pub directory: String,
    #[serde(default)]
    pub answer: Option<Answer>,
}

/// One question to several agents, with what came back.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct RollCall {
    pub at: Millis,
    pub question: String,
    pub columns: Vec<String>,
    pub asked: Vec<Asked>,
}

/// Where one agent is with the question.
#[derive(Clone, Debug, PartialEq)]
pub enum Progress {
    /// Sent, and not read yet.
    Sent,
    /// Read, without a word so far.
    Read,
    Answered,
    /// The agent stopped after reading it and said nothing.
    Silent,
}

impl RollCall {
    pub fn new(at: Millis, question: &str, columns: Vec<String>, seats: &[&Seat]) -> Self {
        let asked = seats.iter().map(|seat| Asked {
            id: seat.id.clone(),
            name: seat.name.clone(),
            project: seat.project.clone(),
            directory: seat.directory.clone(),
            answer: None,
        });
        Self { at, question: question.trim().to_owned(), columns, asked: asked.collect() }
    }

    pub fn message(&self) -> String {
        ask(&self.question, &self.columns)
    }

    pub fn answered(&self) -> usize {
        self.asked.iter().filter(|asked| asked.answer.is_some()).count()
    }

    pub fn is_done(&self) -> bool {
        self.answered() == self.asked.len()
    }

    pub fn of(&self, id: &Id) -> Option<&Asked> {
        self.asked.iter().find(|asked| asked.id == *id)
    }

    /// Reads new answers out of the transcripts. Says how many arrived and whether anything changed.
    pub fn collect(&mut self, store: &Store) -> (usize, bool) {
        let message = self.message();
        let (mut arrived, mut changed) = (0, false);
        for asked in &mut self.asked {
            let Some(found) = find_answer(store, &asked.id, &message, self.at, &self.columns) else { continue };
            if asked.answer.as_ref() == Some(&found) {
                continue;
            }
            arrived += usize::from(asked.answer.is_none());
            asked.answer = Some(found);
            changed = true;
        }
        (arrived, changed)
    }

    pub fn progress(&self, id: &Id, store: &Store) -> Progress {
        if self.of(id).is_some_and(|asked| asked.answer.is_some()) {
            return Progress::Answered;
        }
        let messages = store.transcript(id).map(|known| &known.messages[..]).unwrap_or_default();
        let Some(at) = position(messages, &self.message(), self.at) else { return Progress::Sent };
        let ended = messages[at..].iter().any(|message| matches!(message.body, MessageBody::Idle { .. }));
        let live = store.session(id).is_some_and(|session| session.run.is_live());
        if ended && !live { Progress::Silent } else { Progress::Read }
    }
}

fn position(messages: &[Message], text: &str, after: Millis) -> Option<usize> {
    messages.iter().rposition(|message| {
        message.time.created >= after - SKEW
            && matches!(&message.body, MessageBody::User { text: sent, .. } if sent.trim() == text.trim())
    })
}

/// The first finished text after the question. A labelled one wins, since agents often say something first.
fn find_answer(store: &Store, id: &Id, question: &str, sent: Millis, columns: &[String]) -> Option<Answer> {
    let messages = &store.transcript(id)?.messages;
    let from = position(messages, question, sent)?;
    let live = store.session(id).is_some_and(|session| session.run.is_live());
    let mut first: Option<Answer> = None;
    for (ix, message) in messages.iter().enumerate().skip(from + 1) {
        let MessageBody::Assistant(assistant) = &message.body else { continue };
        let last = ix + 1 == messages.len();
        let streaming = live && last && matches!(assistant.content.last(), Some(Part::Text { .. }));
        let end = message.time.streamed.or(message.time.completed);
        if streaming && end.is_none() {
            break;
        }
        for part in &assistant.content {
            let Part::Text { text } = part else { continue };
            if text.trim().is_empty() {
                continue;
            }
            let answer = Answer {
                text: text.trim().chars().take(LONGEST).collect(),
                took: (end.unwrap_or(message.time.created) - sent).max(0.0),
                message: message.id.to_string(),
            };
            if columns.is_empty() || parse::split(text, columns).iter().any(Option::is_some) {
                return Some(answer);
            }
            first.get_or_insert(answer);
        }
    }
    first
}

/// An answer taken apart, ready for the table and the agreement check.
#[derive(Clone, Debug, PartialEq)]
pub struct Reading {
    pub id: Id,
    pub name: String,
    pub directory: String,
    pub text: String,
    pub took: Millis,
    /// One per column of the roll call. All `None` when the answer kept to no form.
    pub cells: Vec<Option<String>>,
}

impl Reading {
    pub fn is_formed(&self) -> bool {
        self.cells.iter().any(Option::is_some)
    }
}

pub fn readings(call: &RollCall) -> Vec<Reading> {
    let read = |asked: &Asked| {
        let answer = asked.answer.as_ref()?;
        Some(Reading {
            id: asked.id.clone(),
            name: asked.name.clone(),
            directory: asked.directory.clone(),
            text: answer.text.clone(),
            took: answer.took,
            cells: parse::split(&answer.text, &call.columns),
        })
    };
    call.asked.iter().filter_map(read).collect()
}

/// Why one agent seems to wait on another.
#[derive(Clone, Debug, PartialEq)]
pub enum Reason {
    /// It names the other agent.
    Named,
    /// Both speak of this file.
    File(String),
    /// Both use these words.
    Words(Vec<String>),
}

/// Something two answers say about each other.
#[derive(Clone, Debug, PartialEq)]
pub enum Finding {
    /// Several agents plan to change one file next.
    SameFile { file: String, agents: Vec<Id> },
    /// `waits` names something that `on` is doing.
    Waits { waits: Id, on: Id, reason: Reason },
    /// Each of the two waits on the other.
    Deadlock { a: Id, b: Id },
}

impl Finding {
    pub fn agents(&self) -> Vec<Id> {
        match self {
            Self::SameFile { agents, .. } => agents.clone(),
            Self::Waits { waits, on, .. } => vec![waits.clone(), on.clone()],
            Self::Deadlock { a, b } => vec![a.clone(), b.clone()],
        }
    }
}

/// Compares the answers by rule, no model involved. Only agents in the same folder can meet.
pub fn agreement(columns: &[String], readings: &[Reading]) -> Vec<Finding> {
    let column =
        |names: &[&str]| columns.iter().position(|known| names.iter().any(|name| known.eq_ignore_ascii_case(name)));
    let cell =
        |reading: &Reading, at: Option<usize>| at.and_then(|at| reading.cells.get(at)?.clone()).unwrap_or_default();
    let (doing, blocked) = (column(&["Doing", "Done"]), column(&["In the way", "Blocked", "Waiting on"]));
    let next = column(&["Files", "Next"]);
    let plans: Vec<Vec<String>> = readings.iter().map(|reading| paths(&plan(reading, next))).collect();

    let mut findings = Vec::new();
    let mut seen: Vec<(&str, &str)> = Vec::new();
    for (ix, files) in plans.iter().enumerate() {
        let directory = readings[ix].directory.as_str();
        for file in files {
            if seen.iter().any(|(at, known)| *at == directory && same_file(known, file)) {
                continue;
            }
            seen.push((directory, file));
            let same = |other: &usize| {
                readings[*other].directory == directory && plans[*other].iter().any(|known| same_file(known, file))
            };
            let agents: Vec<usize> = (0..plans.len()).filter(same).collect();
            if agents.len() > 1 {
                let longest = agents.iter().flat_map(|&at| &plans[at]).filter(|known| same_file(known, file));
                let file = longest.max_by_key(|known| known.len()).unwrap_or(file).clone();
                findings.push(Finding::SameFile {
                    file,
                    agents: agents.iter().map(|&at| readings[at].id.clone()).collect(),
                });
            }
        }
    }

    let mut waits: Vec<(usize, usize, Reason)> = Vec::new();
    for (ix, reading) in readings.iter().enumerate() {
        let trouble = cell(reading, blocked);
        if is_nothing(&trouble) {
            continue;
        }
        let candidates =
            readings.iter().enumerate().filter(|(at, other)| *at != ix && other.directory == reading.directory);
        let best = candidates
            .filter_map(|(at, other)| {
                let work = format!("{} {}", cell(other, doing), plan(other, next));
                link(&trouble, &other.name, &work).map(|(weight, reason)| (weight, at, reason))
            })
            .max_by_key(|(weight, at, _)| (*weight, std::cmp::Reverse(*at)));
        if let Some((_, at, reason)) = best {
            waits.push((ix, at, reason));
        }
    }
    for (from, to, reason) in &waits {
        let mutual = waits.iter().any(|(a, b, _)| a == to && b == from);
        let id = |at: usize| readings[at].id.clone();
        match mutual {
            true if from < to => findings.push(Finding::Deadlock { a: id(*from), b: id(*to) }),
            true => {}
            false => findings.push(Finding::Waits { waits: id(*from), on: id(*to), reason: reason.clone() }),
        }
    }
    findings
}

/// What the agent says it will change: its column, or the sentences about the future in a free answer.
fn plan(reading: &Reading, column: Option<usize>) -> String {
    if let Some(cell) = column.and_then(|at| reading.cells.get(at)?.as_ref()) {
        return cell.clone();
    }
    if reading.is_formed() {
        return String::new();
    }
    let ahead = |sentence: &&str| {
        let sentence = format!(" {} ", sentence.to_lowercase());
        [" next", " will ", "'ll ", " going to ", " then "].iter().any(|word| sentence.contains(word))
    };
    reading.text.split_inclusive(['\n', '!', '?']).flat_map(|line| line.split_inclusive(". ")).filter(ahead).collect()
}

fn link(trouble: &str, name: &str, work: &str) -> Option<(usize, Reason)> {
    let plain = |text: &str| {
        let words: Vec<_> = text.split(|c: char| !c.is_alphanumeric()).filter(|word| !word.is_empty()).collect();
        format!(" {} ", words.join(" ").to_lowercase())
    };
    if name.chars().count() > 3 && plain(trouble).contains(&plain(name)) {
        return Some((1_000, Reason::Named));
    }
    let theirs = paths(work);
    if let Some(file) = paths(trouble).into_iter().find(|file| theirs.iter().any(|other| same_file(file, other))) {
        return Some((500, Reason::File(file)));
    }
    let known = keywords(work);
    let common: Vec<String> = keywords(trouble).into_iter().filter(|word| known.contains(word)).collect();
    (common.len() > 1).then(|| (common.len(), Reason::Words(common)))
}

/// How an answer compares with the one the same agent gave last time.
#[derive(Clone, Debug, PartialEq)]
pub enum Since {
    Moved,
    /// Nearly the same words in this column, so this did not move.
    Still(String),
}

/// `None` when the agent was not asked the same thing before.
pub fn compare(call: &RollCall, before: &RollCall, id: &Id) -> Option<Since> {
    if call.columns != before.columns {
        return None;
    }
    let cells = |call: &RollCall| {
        let answer = call.of(id)?.answer.as_ref()?;
        Some((answer.text.clone(), parse::split(&answer.text, &call.columns)))
    };
    let ((text, now), (old_text, then)) = (cells(call)?, cells(before)?);
    if call.columns.is_empty() {
        return Some(if likeness(&text, &old_text) >= 0.6 { Since::Still(String::new()) } else { Since::Moved });
    }
    let same = |at: &usize| match (&now[*at], &then[*at]) {
        (Some(now), Some(then)) => !is_nothing(now) && likeness(now, then) >= 0.6,
        _ => false,
    };
    let blocked = call.columns.iter().position(|column| column.eq_ignore_ascii_case("In the way"));
    let still = blocked.filter(same).or_else(|| (0..now.len()).find(same));
    Some(still.map_or(Since::Moved, |at| Since::Still(call.columns[at].clone())))
}

/// Something settled that every agent in its projects should know until the user retires it.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Decision {
    pub text: String,
    pub made: Millis,
    pub retired: Option<Millis>,
    /// Folders it holds for, each with the project's name.
    pub projects: BTreeMap<String, String>,
    pub told: Vec<Told>,
    /// The user allowed telling newcomers without asking each time.
    pub auto: bool,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Told {
    pub id: Id,
    pub name: String,
    pub sent: Millis,
    /// When the agent read it. Empty while it waits in the agent's inbox.
    #[serde(default)]
    pub heard: Option<Millis>,
}

impl Decision {
    pub fn new(text: &str, made: Millis, seats: &[&Seat]) -> Self {
        let projects = seats.iter().map(|seat| (seat.directory.clone(), seat.project.clone())).collect();
        let mut decision = Self { text: text.trim().to_owned(), made, projects, ..Default::default() };
        for seat in seats {
            decision.tell(seat, made);
        }
        decision
    }

    pub fn tell(&mut self, seat: &Seat, now: Millis) {
        if !self.told.iter().any(|told| told.id == seat.id) {
            self.told.push(Told { id: seat.id.clone(), name: seat.name.clone(), sent: now, heard: None });
        }
    }

    /// What an agent reads.
    pub fn message(&self) -> String {
        format!(
            "A decision that holds from now on: {}\n\nFollow it in your work. If something you already did goes against it, say so before you change it.",
            self.text
        )
    }

    /// Checks the transcripts for the decision, however it got there. True when something changed.
    pub fn listen(&mut self, store: &Store) -> bool {
        let mut changed = false;
        for (id, transcript) in &store.transcripts {
            let Some(session) = store.session(id).filter(|known| self.covers(&known.info.location.directory)) else {
                continue;
            };
            let known = self.told.iter().position(|told| told.id == *id);
            if known.is_some_and(|at| self.told[at].heard.is_some()) {
                continue;
            }
            let heard = transcript.messages.iter().rev().take_while(|message| message.time.created >= self.made - SKEW);
            let heard = heard.filter(|message| match &message.body {
                MessageBody::User { text, .. } | MessageBody::Synthetic { text, .. } => text.contains(&self.text),
                _ => false,
            });
            let Some(at) = heard.last().map(|message| message.time.created) else { continue };
            changed = true;
            match known {
                Some(known) => self.told[known].heard = Some(at),
                None => {
                    let name = session.info.title.clone().unwrap_or_else(|| "Untitled".into());
                    self.told.push(Told { id: id.clone(), name, sent: at, heard: Some(at) });
                }
            }
        }
        changed
    }

    fn covers(&self, directory: &str) -> bool {
        self.projects.contains_key(directory)
    }

    pub fn stands(&self) -> bool {
        self.retired.is_none()
    }

    pub fn heard(&self) -> usize {
        self.told.iter().filter(|told| told.heard.is_some()).count()
    }

    /// Working agents it holds for that nobody told.
    pub fn untold<'a>(&self, seats: &'a [Seat]) -> Vec<&'a Seat> {
        let missed = |seat: &&Seat| {
            seat.route != Route::Prompt
                && self.covers(&seat.directory)
                && !self.told.iter().any(|told| told.id == seat.id)
        };
        seats.iter().filter(missed).collect()
    }

    /// The ones that started after the decision, so nobody could have told them.
    pub fn newcomers<'a>(&self, seats: &'a [Seat]) -> Vec<&'a Seat> {
        if !self.stands() {
            return Vec::new();
        }
        let late = |seat: &&Seat| seat.created > self.made || seat.started.is_some_and(|at| at > self.made);
        self.untold(seats).into_iter().filter(late).collect()
    }
}

/// What the feature keeps on disk.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Memory {
    pub calls: Vec<RollCall>,
    pub decisions: Vec<Decision>,
}

impl Memory {
    pub fn add_call(&mut self, call: RollCall) {
        self.calls.push(call);
        let extra = self.calls.len().saturating_sub(KEPT);
        self.calls.drain(..extra);
    }

    /// The last roll call before `at` with the same columns, to compare with.
    pub fn before(&self, at: usize) -> Option<&RollCall> {
        let call = self.calls.get(at)?;
        self.calls[..at].iter().rev().find(|known| known.columns == call.columns && known.answered() > 0)
    }
}

#[cfg(test)]
mod tests;
