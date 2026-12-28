//! Playbooks: prompts in steps, with checks between them, limits on the whole run and a record of it.
//!
//! This file holds what a playbook is and how it is read, filled in and checked for mistakes.
//! [`run`] plays one, [`trace`] reads what the agent did from the transcript, [`stock`] ships five.

pub mod run;
pub mod stock;
pub mod trace;

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use crate::{MessageBody, Store};

/// Past runs kept in the file, newest first.
const KEEP: usize = 30;
/// A loop without a limit of its own still ends here.
pub const MOST_ROUNDS: u32 = 60;

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Playbook {
    pub name: String,
    pub about: String,
    pub variables: Vec<Variable>,
    pub steps: Vec<Step>,
    pub limits: Limits,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Variable {
    pub name: String,
    pub hint: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub default: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Step {
    pub title: String,
    pub prompt: String,
    /// All of them have to pass.
    pub checks: Vec<Check>,
    pub on_fail: OnFail,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Check {
    ReplyHas { text: String },
    ReplyLacks { text: String },
    CommandPasses { command: String },
    CommandFails { command: String },
    Typecheck,
    Tests { path: String },
    Lint,
    OnlyUnder { folder: String },
    Untouched { path: String },
    AskMe { question: String },
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "then", rename_all = "snake_case")]
pub enum OnFail {
    #[default]
    Stop,
    /// Sends the step again with the reason added, up to this many times, then stops.
    Retry { times: u32 },
    /// Goes to a step, counted from 0, with the reason added.
    Goto { step: usize },
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Limits {
    pub dollars: Option<f64>,
    pub minutes: Option<f64>,
    /// One round is one prompt and the agent's answer.
    pub rounds: Option<u32>,
    /// Stops when a round edited no file and failed the way the round before it did.
    pub stall: bool,
}

impl Default for Limits {
    fn default() -> Self {
        Self { dollars: Some(2.0), minutes: Some(30.0), rounds: Some(12), stall: true }
    }
}

/// The file on disk: every playbook and what the last runs did.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Shelf {
    pub playbooks: Vec<Playbook>,
    pub runs: Vec<Record>,
}

/// What a finished run leaves behind.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Record {
    pub playbook: String,
    pub session: String,
    pub started: f64,
    pub elapsed: f64,
    pub spent: f64,
    pub rounds: u32,
    pub passed: bool,
    pub end: String,
    pub steps: Vec<StepRecord>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct StepRecord {
    pub title: String,
    pub tries: u32,
    pub outcome: String,
}

impl Check {
    pub const KINDS: [(&'static str, &'static str); 10] = [
        ("reply_has", "Reply contains"),
        ("reply_lacks", "Reply does not contain"),
        ("command_passes", "A command passed"),
        ("command_fails", "A command failed"),
        ("typecheck", "Typecheck passes"),
        ("tests", "Tests pass"),
        ("lint", "Lint passes"),
        ("only_under", "Only edits under"),
        ("untouched", "File not changed"),
        ("ask_me", "Ask me"),
    ];

    pub fn new(kind: &str, value: String) -> Option<Self> {
        Some(match kind {
            "reply_has" => Self::ReplyHas { text: value },
            "reply_lacks" => Self::ReplyLacks { text: value },
            "command_passes" => Self::CommandPasses { command: value },
            "command_fails" => Self::CommandFails { command: value },
            "typecheck" => Self::Typecheck,
            "tests" => Self::Tests { path: value },
            "lint" => Self::Lint,
            "only_under" => Self::OnlyUnder { folder: value },
            "untouched" => Self::Untouched { path: value },
            "ask_me" => Self::AskMe { question: value },
            _ => return None,
        })
    }

    pub fn kind(&self) -> &'static str {
        match self {
            Self::ReplyHas { .. } => "reply_has",
            Self::ReplyLacks { .. } => "reply_lacks",
            Self::CommandPasses { .. } => "command_passes",
            Self::CommandFails { .. } => "command_fails",
            Self::Typecheck => "typecheck",
            Self::Tests { .. } => "tests",
            Self::Lint => "lint",
            Self::OnlyUnder { .. } => "only_under",
            Self::Untouched { .. } => "untouched",
            Self::AskMe { .. } => "ask_me",
        }
    }

    /// The part the user writes, with an example. None for a check that needs nothing.
    pub fn value(&self) -> Option<(&str, &'static str)> {
        Some(match self {
            Self::ReplyHas { text } | Self::ReplyLacks { text } => (text, "Text to look for"),
            Self::CommandPasses { command } | Self::CommandFails { command } => (command, "bun test"),
            Self::Tests { path } => (path, "Folder or file, or . for all"),
            Self::OnlyUnder { folder } => (folder, "src/auth"),
            Self::Untouched { path } => (path, "test/login.test.ts"),
            Self::AskMe { question } => (question, "What should you look at first?"),
            Self::Typecheck | Self::Lint => return None,
        })
    }

    pub fn with(&self, value: String) -> Self {
        Self::new(self.kind(), value).unwrap_or_else(|| self.clone())
    }

    pub fn runs_on_service(&self) -> bool {
        matches!(self, Self::Typecheck | Self::Tests { .. } | Self::Lint)
    }

    /// The check as a sentence.
    pub fn says(&self) -> String {
        match self {
            Self::ReplyHas { text } => format!("The reply contains \"{text}\""),
            Self::ReplyLacks { text } => format!("The reply does not contain \"{text}\""),
            Self::CommandPasses { command } => format!("{command} passed"),
            Self::CommandFails { command } => format!("{command} failed"),
            Self::Typecheck => "The typecheck passes".into(),
            Self::Tests { path } if path.trim().is_empty() || path == "." => "The tests pass".into(),
            Self::Tests { path } => format!("The tests in {path} pass"),
            Self::Lint => "The lint passes".into(),
            Self::OnlyUnder { folder } => format!("Only files under {folder} were edited"),
            Self::Untouched { path } => format!("{path} was not changed"),
            Self::AskMe { question } => question.clone(),
        }
    }
}

/// The `{{names}}` in a text, in order, each once.
pub fn names(text: &str) -> Vec<String> {
    let mut found: Vec<String> = Vec::new();
    let mut rest = text;
    while let Some(open) = rest.find("{{") {
        let after = &rest[open + 2..];
        let Some(close) = after.find("}}") else { break };
        let name = after[..close].trim();
        if is_name(name) && !found.iter().any(|known| known == name) {
            found.push(name.to_owned());
        }
        rest = &after[close + 2..];
    }
    found
}

fn is_name(name: &str) -> bool {
    !name.is_empty() && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
}

/// Puts the values in. A name without a value stays as written.
pub fn fill(text: &str, values: &BTreeMap<String, String>) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(open) = rest.find("{{") {
        out.push_str(&rest[..open]);
        let after = &rest[open + 2..];
        let Some(close) = after.find("}}") else {
            out.push_str(&rest[open..]);
            return out;
        };
        match values.get(after[..close].trim()) {
            Some(value) => out.push_str(value),
            None => out.push_str(&rest[open..open + close + 4]),
        }
        rest = &after[close + 2..];
    }
    out.push_str(rest);
    out
}

/// Values every playbook can use because the app knows them. The service does not say the branch.
pub const BUILT_IN: [(&str, &str); 3] =
    [("folder", "The project folder"), ("project", "The project's name"), ("session", "The session's title")];

pub fn built_in(store: &Store, session: Option<&str>, directory: &str) -> BTreeMap<String, String> {
    let known = session.and_then(|id| store.session(id));
    let folder = known
        .map(|session| session.info.location.directory.as_str())
        .filter(|folder| !folder.is_empty())
        .unwrap_or(directory);
    let project = store.projects.iter().find(|project| project.canonical == folder).map_or_else(
        || folder.rsplit(['/', '\\']).find(|part| !part.is_empty()).unwrap_or(folder).to_owned(),
        |project| project.label().to_owned(),
    );
    let title = known.and_then(|session| session.info.title.clone()).unwrap_or_else(|| "New session".into());
    BTreeMap::from([("folder".into(), folder.to_owned()), ("project".into(), project), ("session".into(), title)])
}

impl Playbook {
    /// Every text a variable may stand in.
    fn texts(&self) -> impl Iterator<Item = &str> {
        self.steps.iter().flat_map(|step| {
            std::iter::once(step.prompt.as_str())
                .chain(step.checks.iter().filter_map(|check| check.value().map(|(text, _)| text)))
        })
    }

    /// The variables the steps really use, declared ones first and in their order.
    pub fn used(&self) -> Vec<Variable> {
        let used: Vec<String> = self.texts().flat_map(names).collect();
        let declared = self.variables.iter().filter(|variable| used.contains(&variable.name)).cloned();
        let mut all: Vec<Variable> = declared.collect();
        for name in used {
            if !all.iter().any(|known| known.name == name) && !BUILT_IN.iter().any(|(known, _)| *known == name) {
                all.push(Variable { name, ..Default::default() });
            }
        }
        all
    }

    pub fn filled(&self, values: &BTreeMap<String, String>) -> Self {
        let mut book = self.clone();
        for step in &mut book.steps {
            step.prompt = fill(&step.prompt, values);
            for check in &mut step.checks {
                if let Some((text, _)) = check.value() {
                    *check = check.with(fill(text, values));
                }
            }
        }
        book
    }

    /// The first thing that keeps it from running, in words.
    pub fn problem(&self) -> Option<String> {
        if self.steps.is_empty() {
            return Some("Add a step first.".into());
        }
        for (ix, step) in self.steps.iter().enumerate() {
            let at = ix + 1;
            if step.prompt.trim().is_empty() {
                return Some(format!("Step {at} has no prompt."));
            }
            for check in &step.checks {
                let empty = check.value().is_some_and(|(text, _)| text.trim().is_empty());
                if empty && !matches!(check, Check::Tests { .. } | Check::AskMe { .. }) {
                    return Some(format!("A check of step {at} is not filled in."));
                }
            }
            match step.on_fail {
                OnFail::Goto { step } if step >= self.steps.len() => {
                    return Some(format!("Step {at} goes to step {}, which does not exist.", step + 1));
                }
                OnFail::Goto { step } if step > ix => {
                    return Some(format!("Step {at} can only go back, not on to step {}.", step + 1));
                }
                OnFail::Retry { times: 0 } => return Some(format!("Step {at} retries 0 times. Use stop instead.")),
                _ => {}
            }
        }
        None
    }

    pub fn most_rounds(&self) -> u32 {
        self.limits.rounds.unwrap_or(MOST_ROUNDS).min(MOST_ROUNDS)
    }

    /// What pressing Run will do, one sentence a line.
    pub fn plan(&self) -> Vec<String> {
        let loops = self.steps.iter().any(|step| step.on_fail != OnFail::Stop && !step.checks.is_empty());
        let count = self.steps.len() as u32;
        let most = self.most_rounds();
        let mut lines = vec![match (count, loops) {
            (1, false) => "Sends 1 prompt.".to_owned(),
            (_, false) => format!("Sends {} prompts, one after the other.", count.min(most)),
            _ => format!("Sends {} to {} prompts. Steps repeat while their check fails.", count.min(most), most),
        }];
        let service = self.steps.iter().flat_map(|step| &step.checks).filter(|check| check.runs_on_service()).count();
        if service > 0 {
            lines.push("Runs the project's own typecheck, tests or lint between steps.".into());
        }
        let asks = self.steps.iter().flat_map(|step| &step.checks).filter(|c| matches!(c, Check::AskMe { .. })).count();
        if asks > 0 {
            lines.push(format!(
                "Waits for your answer {}.",
                if asks == 1 { "once".into() } else { format!("{asks} times") }
            ));
        }
        let mut limits = Vec::new();
        if let Some(dollars) = self.limits.dollars {
            limits.push(format!("${dollars:.2}"));
        }
        if let Some(minutes) = self.limits.minutes {
            limits.push(if minutes == 1.0 { "1 minute".into() } else { format!("{minutes} minutes") });
        }
        limits.push(format!("{most} rounds"));
        lines.push(format!("Stops the agent at {}, whichever comes first.", limits.join(", ")));
        lines
    }
}

impl Shelf {
    pub fn stock() -> Self {
        Self { playbooks: stock::all(), runs: Vec::new() }
    }

    pub fn keep(&mut self, record: Record) {
        self.runs.insert(0, record);
        self.runs.truncate(KEEP);
    }

    /// Adds playbooks under names of their own and says where the first one is.
    pub fn add(&mut self, books: Vec<Playbook>) -> usize {
        let first = self.playbooks.len();
        for mut book in books {
            let base = if book.name.trim().is_empty() { "Untitled".to_owned() } else { book.name.trim().to_owned() };
            let taken = |name: &str| self.playbooks.iter().any(|known| known.name == name);
            book.name = std::iter::once(base.clone())
                .chain((2..).map(|n| format!("{base} {n}")))
                .find(|name| !taken(name))
                .unwrap_or(base);
            self.playbooks.push(book);
        }
        first
    }
}

/// Reads the file. An empty one is a new shelf.
pub fn load(text: &str) -> Result<Shelf, String> {
    if text.trim().is_empty() {
        return Ok(Shelf::stock());
    }
    serde_json::from_str(text).map_err(|error| words(&error))
}

/// Reads what the user pasted: one playbook, a list of them, or a whole file.
pub fn import(text: &str) -> Result<Vec<Playbook>, String> {
    let text = text.trim();
    let text = text.strip_prefix("```json").or_else(|| text.strip_prefix("```")).unwrap_or(text);
    let text = text.strip_suffix("```").unwrap_or(text).trim();
    if text.is_empty() {
        return Err("The clipboard holds no text.".into());
    }
    let value: serde_json::Value = serde_json::from_str(text).map_err(|error| words(&error))?;
    let books: Vec<Playbook> = if value.is_array() {
        serde_json::from_value(value)
    } else if value.get("playbooks").is_some() {
        serde_json::from_value::<Shelf>(value).map(|shelf| shelf.playbooks)
    } else if value.get("steps").is_some() {
        serde_json::from_value(value).map(|book| vec![book])
    } else {
        return Err("This JSON is not a playbook: it has no \"steps\".".into());
    }
    .map_err(|error| words(&error))?;
    if books.is_empty() {
        return Err("The list holds no playbooks.".into());
    }
    match books.iter().find(|book| book.steps.is_empty()) {
        Some(book) => Err(format!("\"{}\" has no steps.", book.name)),
        None => Ok(books),
    }
}

fn words(error: &serde_json::Error) -> String {
    let full = error.to_string();
    let what = full.split(" at line ").next().unwrap_or(&full);
    if error.line() == 0 {
        return format!("This is not a playbook: {what}.");
    }
    let kind = if error.is_data() { "This is not a playbook" } else { "This is not valid JSON" };
    format!("{kind}, line {}: {what}.", error.line())
}

/// A draft from what the user wrote in a session, one step a message.
pub fn record(store: &Store, session: &str) -> Option<Playbook> {
    let messages = &store.transcript(session)?.messages;
    let steps: Vec<Step> = messages
        .iter()
        .filter_map(|message| match &message.body {
            MessageBody::User { text, .. } if !text.trim().is_empty() => Some(text.trim()),
            _ => None,
        })
        .map(|text| Step { title: heading(text), prompt: text.to_owned(), ..Default::default() })
        .collect();
    if steps.is_empty() {
        return None;
    }
    let title = store.session(session).and_then(|session| session.info.title.clone());
    let limits = Limits { rounds: Some((steps.len() as u32 * 2).clamp(4, MOST_ROUNDS)), ..Default::default() };
    Some(Playbook {
        name: title.unwrap_or_else(|| "Recorded".into()),
        about: "Recorded from your messages. Add checks between the steps.".into(),
        steps,
        limits,
        ..Default::default()
    })
}

/// The first words of a prompt, short enough for a title.
pub fn heading(text: &str) -> String {
    let line = text.lines().next().unwrap_or_default();
    let mut title = String::new();
    for word in line.split_whitespace() {
        if title.chars().count() + word.chars().count() > 38 {
            break;
        }
        if !title.is_empty() {
            title.push(' ');
        }
        title.push_str(word);
    }
    title.trim_end_matches(['.', ',', ':', ';']).to_owned()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::busy;

    #[test]
    fn values_fill_prompts_and_checks_and_unknown_names_stay() {
        let values = BTreeMap::from([("test".to_owned(), "bun test".to_owned())]);
        assert_eq!(
            fill("Run {{test}}, then {{ test }} and {{other}} {{", &values),
            "Run bun test, then bun test and {{other}} {{"
        );
        assert_eq!(names("{{a}} {{b}} {{ a }} {{not a name}}"), ["a", "b"]);
        let book = stock::all().remove(0).filled(&BTreeMap::from([("command".to_owned(), "bun test".to_owned())]));
        assert!(book.steps[0].checks.contains(&Check::CommandPasses { command: "bun test".into() }));
    }

    #[test]
    fn a_missing_declaration_still_asks_for_a_value() {
        let step = Step { prompt: "Look at {{file}} in {{folder}}".into(), ..Default::default() };
        let book = Playbook { steps: vec![step], ..Default::default() };
        assert_eq!(book.used().iter().map(|v| v.name.as_str()).collect::<Vec<_>>(), ["file"]);
    }

    #[test]
    fn mistakes_are_named() {
        let mut book = stock::all().remove(1);
        assert_eq!(book.problem(), None);
        book.steps[0].on_fail = OnFail::Goto { step: 9 };
        assert_eq!(book.problem().as_deref(), Some("Step 1 goes to step 10, which does not exist."));
        book.steps[0].prompt.clear();
        assert_eq!(book.problem().as_deref(), Some("Step 1 has no prompt."));
        assert_eq!(Playbook::default().problem().as_deref(), Some("Add a step first."));
    }

    #[test]
    fn files_and_pasted_text_round_trip_and_bad_ones_say_why() {
        let shelf = Shelf::stock();
        let text = serde_json::to_string_pretty(&shelf).unwrap();
        assert_eq!(load(&text).unwrap(), shelf);
        assert_eq!(import(&text).unwrap(), shelf.playbooks);
        let one = serde_json::to_string(&shelf.playbooks[1]).unwrap();
        assert_eq!(import(&format!("```json\n{one}\n```")).unwrap(), [shelf.playbooks[1].clone()]);
        assert!(load("{ \"playbooks\": [").unwrap_err().starts_with("This is not valid JSON, line 1"));
        assert!(import(r#"{"name":"x","steps":[{"checks":[{"kind":"magic"}]}]}"#).unwrap_err().contains("magic"));
        assert_eq!(import(r#"{"a":1}"#).unwrap_err(), "This JSON is not a playbook: it has no \"steps\".");
    }

    #[test]
    fn an_import_never_replaces_a_playbook_of_the_same_name() {
        let mut shelf = Shelf::stock();
        let count = shelf.playbooks.len();
        let at = shelf.add(vec![shelf.playbooks[0].clone()]);
        assert_eq!((at, shelf.playbooks[at].name.as_str()), (count, "Fix until green 2"));
    }

    #[test]
    fn a_session_becomes_a_draft() {
        let mut store = Store::default();
        let seed = busy::seed(1_767_225_600_000.0);
        store.set_sessions(seed.sessions);
        for (session, messages) in seed.messages {
            store.set_messages(&session, messages, None);
        }
        let book = record(&store, busy::REFRESH).unwrap();
        assert!(!book.steps.is_empty() && book.problem().is_none());
        assert!(book.steps.iter().all(|step| !step.title.is_empty() && step.title.chars().count() <= 38));
        assert!(record(&store, "ses_none").is_none());
    }
}
