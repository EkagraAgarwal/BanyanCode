//! Which model does best at which kind of task, learned from the user's own finished sessions.
//!
//! [`read`] turns one session into [`Facts`]: its kind, how it went and why. [`Board`] adds them up.

pub mod beta;
pub mod board;
pub mod sample;

use std::collections::BTreeMap;

use indexmap::IndexMap;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::model::*;

pub use board::{Board, Cell, Column, Idea, Lens, Pick, Row, Suggestion};

/// Raised when [`read`] learns something new, so older facts are read again.
pub const VERSION: u32 = 1;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Kind {
    Fix,
    #[default]
    Feature,
    Ui,
    Tests,
    Refactor,
    Docs,
    Explain,
}

impl Kind {
    pub const ALL: [Self; 7] =
        [Self::Fix, Self::Feature, Self::Ui, Self::Tests, Self::Refactor, Self::Docs, Self::Explain];

    pub fn name(self) -> &'static str {
        match self {
            Self::Fix => "Fix a bug",
            Self::Feature => "Build a feature",
            Self::Ui => "Build UI",
            Self::Tests => "Write tests",
            Self::Refactor => "Refactor",
            Self::Docs => "Write docs",
            Self::Explain => "Explain or research",
        }
    }

    /// How a sentence calls this work.
    pub fn plural(self) -> &'static str {
        match self {
            Self::Fix => "bug fixes",
            Self::Feature => "features",
            Self::Ui => "UI work",
            Self::Tests => "tests",
            Self::Refactor => "refactors",
            Self::Docs => "docs",
            Self::Explain => "research",
        }
    }

    fn changes_files(self) -> bool {
        self != Self::Explain
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Verdict {
    Good,
    Unclear,
    Bad,
}

impl Verdict {
    pub fn of(odds: f64) -> Self {
        match odds {
            0.6.. => Self::Good,
            0.4.. => Self::Unclear,
            _ => Self::Bad,
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Self::Good => "Good",
            Self::Unclear => "Unclear",
            Self::Bad => "Bad",
        }
    }
}

/// One thing that made a session count as good or bad.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Reason {
    pub good: bool,
    pub text: String,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Share {
    pub model: ModelRef,
    pub steps: u32,
}

/// Everything the board needs to know about one finished session.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Facts {
    pub session: String,
    pub title: String,
    /// When the session last stopped. A later stop means it has to be read again.
    pub ended: Millis,
    pub kind: Kind,
    pub kind_why: String,
    /// Main model first.
    pub models: Vec<Share>,
    /// How likely it is that the work was good, 0 to 1.
    pub odds: f64,
    pub reasons: Vec<Reason>,
    pub cost: f64,
    pub minutes: f64,
    pub tokens: f64,
    pub steps: u32,
    pub errors: u32,
    pub helpers: u32,
    /// Older messages were not read, because the session is very long.
    pub partial: bool,
    /// Won or lost against other models on the same task. The strongest evidence there is.
    pub race: Option<bool>,
}

/// What the user corrected on one session.
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Correction {
    pub good: Option<bool>,
    pub kind: Option<Kind>,
}

impl Correction {
    pub fn is_empty(self) -> bool {
        self == Self::default()
    }
}

/// The file the feature keeps: facts read once, and the user's corrections.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Book {
    pub version: u32,
    pub facts: IndexMap<String, Facts>,
    pub corrections: BTreeMap<String, Correction>,
}

impl Book {
    /// Reads the file. Facts from an older version are dropped, corrections always stay.
    pub fn parse(text: &str) -> Self {
        let mut book: Self = serde_json::from_str(text).unwrap_or_default();
        if book.version != VERSION {
            book.version = VERSION;
            book.facts.clear();
        }
        book
    }

    pub fn knows(&self, info: &SessionInfo) -> bool {
        self.facts.get(&*info.id).is_some_and(|facts| (facts.ended - ended(info)).abs() < 1.0)
    }

    /// A session's facts with the user's corrections on top.
    pub fn corrected(&self, facts: &Facts) -> Facts {
        let mut facts = facts.clone();
        let Some(correction) = self.corrections.get(&facts.session) else { return facts };
        if let Some(kind) = correction.kind {
            facts.kind = kind;
            facts.kind_why = "You chose this kind.".into();
        }
        if let Some(good) = correction.good {
            facts.odds = f64::from(u8::from(good));
            facts.reasons.insert(0, Reason { good, text: format!("You said it went {}.", went(good)) });
        }
        facts
    }

    pub fn correct(&mut self, session: &str, edit: impl FnOnce(&mut Correction)) {
        let mut correction = self.corrections.get(session).copied().unwrap_or_default();
        edit(&mut correction);
        if correction.is_empty() {
            self.corrections.remove(session);
        } else {
            self.corrections.insert(session.to_owned(), correction);
        }
    }
}

fn went(good: bool) -> &'static str {
    if good { "well" } else { "badly" }
}

pub fn ended(info: &SessionInfo) -> Millis {
    info.time.idle.unwrap_or(info.time.updated)
}

/// Whether a session has run and stopped. Subagents count towards their lead instead.
pub fn finished(info: &SessionInfo) -> bool {
    info.parent.is_none() && (info.outcome.is_some() || (info.time.idle.is_some() && info.cost > 0.0))
}

/// Says how each cue pulls a request towards a kind. A cue that ends in `*` matches the start of a word.
#[rustfmt::skip]
const CUES: &[(Kind, f64, &[&str])] = &[
    (Kind::Fix, 3.0, &["fix*", "bug*", "broken", "crash*", "leak*", "regression*", "does not work", "doesn't work", "not working", "hotfix"]),
    (Kind::Fix, 2.0, &["fails", "failing", "flaky", "wrong", "stuck", "hangs", "restarts", "cut off", "find the cause", "reproduce", "race condition"]),
    (Kind::Fix, 1.2, &["error*", "twice", "disagree", "problem*", "issue*"]),
    (Kind::Tests, 4.0, &["write tests", "add tests", "write a test", "add a test", "has no tests", "have no tests", "unit test*", "tests for", "test coverage"]),
    (Kind::Tests, 1.2, &["test*", "coverage", "cover"]),
    (Kind::Refactor, 3.0, &["refactor*", "rename*", "split", "clean up", "cleanup", "simplify", "migrat*", "upgrad*", "reorganize", "restructure", "dedupe"]),
    (Kind::Refactor, 1.6, &["move", "extract", "without changing", "faster", "speed up", "bring", "convert", "replace"]),
    (Kind::Ui, 3.0, &["ui", "dark mode", "css", "responsive", "animat*", "redesign", "layout"]),
    (Kind::Ui, 1.8, &["button*", "screen*", "modal", "dialog*", "theme", "icon*", "style*", "sidebar", "tooltip*", "hover"]),
    (Kind::Ui, 0.7, &["page*", "color*", "colour*", "menu", "component*", "panel"]),
    (Kind::Docs, 3.6, &["readme", "runbook*", "changelog", "docs", "documentation", "tutorial"]),
    (Kind::Docs, 2.6, &["document", "guide"]),
    (Kind::Feature, 2.4, &["add", "implement*", "feature*", "let people", "let users", "integrate"]),
    (Kind::Feature, 1.5, &["build", "create", "support", "allow", "write a", "write an", "introduce"]),
    (Kind::Feature, 0.6, &["new", "make"]),
    (Kind::Explain, 4.0, &["explain*", "how does", "how do", "how is", "research*", "summarize", "summarise"]),
    (Kind::Explain, 2.8, &["why does", "why is", "what is", "what does", "where is", "investigate", "look into", "compare", "tell me", "propose"]),
    (Kind::Explain, 1.5, &["profile", "review", "find out", "analyse", "analyze"]),
];

const COMPLAINTS: &[&str] = &[
    "still broken",
    "still not",
    "still fails",
    "still failing",
    "still wrong",
    "still see",
    "still get",
    "still the same",
    "does not work",
    "doesn't work",
    "didn't work",
    "did not work",
    "not working",
    "not fixed",
    "that is wrong",
    "that's wrong",
    "you broke",
    "same error",
];
const UNDO: &[&str] = &["undo", "revert", "roll back", "put it back", "roll it back"];
const PRAISE: &[&str] = &["thanks", "thank you", "perfect", "works now", "it works", "looks good", "great", "nice"];
const CHECKS: &[&str] =
    &["test", "tests", "tsc", "typecheck", "lint", "clippy", "check", "build", "pytest", "vitest", "jest", "eslint"];

/// Lower-case words between single spaces, so a phrase is found with one search.
fn plain(text: &str) -> String {
    let mut plain = String::with_capacity(text.len() + 2);
    plain.push(' ');
    for word in
        text.replace('\u{2019}', "'").split(|c: char| !c.is_alphanumeric() && c != '\'').filter(|word| !word.is_empty())
    {
        plain.extend(word.chars().flat_map(char::to_lowercase));
        plain.push(' ');
    }
    plain
}

/// The words of a plain text that a cue matches.
fn find<'a>(plain: &'a str, cue: &str) -> Option<&'a str> {
    let (stem, open) = cue.strip_suffix('*').map_or((cue, false), |stem| (stem, true));
    let start = plain.find(&if open { format!(" {stem}") } else { format!(" {stem} ") })? + 1;
    let end = start + stem.len();
    let end = end + plain[end..].find(' ').unwrap_or_default();
    Some(&plain[start..end])
}

fn any<'a>(text: &'a str, cues: &[&str]) -> Option<&'a str> {
    cues.iter().find_map(|cue| find(text, cue))
}

fn cap(text: &str, chars: usize) -> String {
    match text.char_indices().nth(chars) {
        Some((end, _)) => format!("{}...", text[..end].trim_end()),
        None => text.to_owned(),
    }
}

/// The files a session changed, by what they are for.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Work {
    pub edits: usize,
    pub tests: usize,
    pub docs: usize,
    pub screens: usize,
    pub steps: usize,
}

impl Work {
    fn add(&mut self, path: &str) {
        let path = path.to_lowercase().replace('\\', "/");
        let name = path.rsplit('/').next().unwrap_or_default();
        let ends = |list: &[&str]| list.iter().any(|end| name.ends_with(end));
        self.edits += 1;
        if name.contains(".test.")
            || name.contains(".spec.")
            || name.contains("_test.")
            || format!("/{path}").contains("/test")
        {
            self.tests += 1;
        } else if ends(&[".md", ".mdx", ".rst", ".adoc"]) {
            self.docs += 1;
        } else if ends(&[".tsx", ".jsx", ".vue", ".svelte", ".css", ".scss", ".html", ".swift", ".kt"]) {
            self.screens += 1;
        }
    }
}

/// Reads the kind of a task from its request, its title and, once it has run, from what it changed.
pub fn classify(request: &str, title: &str, work: Option<&Work>) -> (Kind, String) {
    let mut scores: Vec<(Kind, f64, Vec<(f64, String)>)> =
        Kind::ALL.into_iter().map(|kind| (kind, 0.0, Vec::new())).collect();
    let mut add = |kind: Kind, weight: f64, why: String| {
        if let Some(entry) = scores.iter_mut().find(|entry| entry.0 == kind) {
            entry.1 += weight;
            entry.2.push((weight, why));
        }
    };
    for (text, share, source) in [(request, 1.0, "The request"), (title, 0.6, "The title")] {
        let text = plain(text);
        for (kind, weight, cues) in CUES {
            for words in cues.iter().filter_map(|cue| find(&text, cue)) {
                add(*kind, weight * share, format!("{source} says \"{words}\"."));
            }
        }
    }
    if request.trim_end().ends_with('?') {
        add(Kind::Explain, 1.5, "The request is a question.".into());
    }
    if let Some(work) = work {
        match work {
            Work { edits: 0, steps: 1.., .. } => add(Kind::Explain, 1.8, "It changed no files.".into()),
            Work { edits: 0, .. } => {}
            work if work.tests == work.edits => add(Kind::Tests, 2.5, "It changed only test files.".into()),
            work if work.docs == work.edits => add(Kind::Docs, 3.0, "It changed only documents.".into()),
            work if work.screens * 2 > work.edits => {
                add(Kind::Ui, 1.0, "It changed mostly interface files.".into());
            }
            _ => {}
        }
    }
    let best = scores.iter().max_by(|a, b| a.1.total_cmp(&b.1)).filter(|best| best.1 > 0.0);
    let Some((kind, _, reasons)) = best else {
        return (Kind::Feature, "Nothing in the request says what kind of task it is.".into());
    };
    let mut reasons = reasons.clone();
    reasons.sort_by(|a, b| b.0.total_cmp(&a.0));
    (*kind, reasons.into_iter().take(2).map(|reason| reason.1).collect::<Vec<_>>().join(" "))
}

/// How a check ended, or nothing when the call was not one.
fn check(tool: &ToolPart) -> Option<bool> {
    let command = tool.state.input().and_then(|input| input.get("command")).and_then(Value::as_str);
    match ToolKind::of(&tool.name) {
        ToolKind::Verify => {}
        ToolKind::Shell if command.is_some_and(|command| any(&plain(command), CHECKS).is_some()) => {}
        _ => return None,
    }
    match &tool.state {
        ToolState::Error { .. } => Some(false),
        ToolState::Completed { metadata, .. } => {
            let exit = ["exit", "exitCode"].iter().find_map(|key| metadata.get(key)).and_then(Value::as_f64);
            let status = metadata.get("status").and_then(Value::as_str).map(str::to_owned).or_else(|| {
                let answer = serde_json::from_str::<Value>(&tool.state.text()).ok()?;
                Some(answer.get("status")?.as_str()?.to_owned())
            });
            let failed = matches!(status.as_deref(), Some("failed" | "errored"));
            Some(!failed && exit.is_none_or(|code| code == 0.0))
        }
        _ => None,
    }
}

struct Edit {
    path: String,
    old: String,
    new: String,
}

/// The changes of an edit call. The server's tools name their fields in more than one way.
fn edits(tool: &ToolPart) -> Vec<Edit> {
    if ToolKind::of(&tool.name) != ToolKind::Edit || !matches!(tool.state, ToolState::Completed { .. }) {
        return Vec::new();
    }
    let Some(input) = tool.state.input() else { return Vec::new() };
    let text = |value: &Value, keys: &[&str]| {
        keys.iter().find_map(|key| value.get(key)?.as_str()).unwrap_or_default().to_owned()
    };
    let path = text(input, &["path", "filePath", "file_path", "file"]);
    let one = |value: &Value| Edit {
        path: path.clone(),
        old: text(value, &["oldString", "oldText"]),
        new: text(value, &["newString", "newText", "content"]),
    };
    match input.get("edits").and_then(Value::as_array) {
        Some(list) => list.iter().map(one).collect(),
        None if path.is_empty() => patched(&text(input, &["patchText", "patch", "input"])),
        None => vec![one(input)],
    }
}

/// The files a patch names, for tools that take the whole patch as one text.
fn patched(patch: &str) -> Vec<Edit> {
    let marks = ["*** Update File: ", "*** Add File: ", "*** Delete File: ", "+++ b/"];
    let names = patch.lines().filter_map(|line| marks.iter().find_map(|mark| line.strip_prefix(mark)));
    names.map(|path| Edit { path: path.trim().to_owned(), old: String::new(), new: String::new() }).collect()
}

fn skips_a_test(edit: &Edit) -> bool {
    let marks = [".skip(", "#[ignore]", "@pytest.mark.skip", "xit("];
    !edit.old.is_empty() && marks.iter().any(|mark| edit.new.contains(mark) && !edit.old.contains(mark))
}

/// How a race ended for this session. `race.won` in the metadata is what a race view should write
/// when the user picks a winner; the server itself records nothing about races.
fn race(info: &SessionInfo) -> Option<bool> {
    info.metadata.get("race")?.get("won")?.as_bool()
}

/// Reads a finished session. `messages` is oldest first; `partial` says that earlier ones are missing.
pub fn read(info: &SessionInfo, messages: &[Message], helpers: &[SessionInfo], partial: bool) -> Option<Facts> {
    let mut models: Vec<Share> = Vec::new();
    let mut work = Work::default();
    let mut said: Vec<&str> = Vec::new();
    let (mut minutes, mut errors, mut undone, mut skipped) = (0.0, 0_u32, 0_u32, false);
    let mut last_check: Option<bool> = None;
    let mut changed_since = false;
    let mut history: Vec<Edit> = Vec::new();
    let mut failure = None;
    for message in messages {
        match &message.body {
            MessageBody::User { text, .. } if !text.trim().is_empty() => said.push(text),
            MessageBody::Idle { error, .. } => failure = error.as_ref().map(|error| error.message.clone()),
            MessageBody::Assistant(assistant) => {
                work.steps += 1;
                let done = message.time.completed.unwrap_or(message.time.created);
                minutes += (done - message.time.created).max(0.0) / 60_000.0;
                match models.iter_mut().find(|share| share.model.id == assistant.model.id) {
                    Some(share) => share.steps += 1,
                    None => models.push(Share { model: assistant.model.clone(), steps: 1 }),
                }
                for part in &assistant.content {
                    let Part::Tool(tool) = part else { continue };
                    errors += u32::from(matches!(tool.state, ToolState::Error { .. }));
                    if let Some(passed) = check(tool) {
                        last_check = Some(passed);
                        changed_since = false;
                    }
                    for edit in edits(tool) {
                        work.add(&edit.path);
                        changed_since = true;
                        skipped |= skips_a_test(&edit);
                        undone += u32::from(
                            !edit.old.is_empty()
                                && history.iter().any(|known| {
                                    known.path == edit.path && known.old == edit.new && known.new == edit.old
                                }),
                        );
                        history.push(edit);
                    }
                }
            }
            _ => {}
        }
    }
    if models.is_empty() {
        let model = info.model.clone()?;
        models.push(Share { model, steps: 1 });
    }
    models.sort_by_key(|share| std::cmp::Reverse(share.steps));
    let title = info.title.clone().unwrap_or_default();
    let request = if partial { "" } else { said.first().copied().unwrap_or_default() };
    // Helpers do the changes for a lead, so a lead without edits says nothing about the kind.
    let (kind, kind_why) = classify(request, &title, helpers.is_empty().then_some(&work));
    let mut judge = Judge::new(info.outcome, failure);
    judge.checks(last_check, changed_since);
    judge.words(if partial { &said } else { said.get(1..).unwrap_or_default() });
    if skipped {
        judge.limit(0.35, "It switched a test off.");
    }
    if undone > 0 {
        let times = if undone == 1 { "one change".to_owned() } else { format!("{undone} changes") };
        judge.shift(-0.05 * f64::from(undone.min(3)), format!("It took back {times} of its own."));
    }
    if errors >= 3 && f64::from(errors) > work.steps as f64 * 0.4 {
        judge.shift(-0.08, format!("{errors} tool calls failed in {} steps.", work.steps));
    }
    if work.edits == 0 && helpers.is_empty() && kind.changes_files() && info.outcome == Some(Outcome::Succeeded) {
        judge.limit(0.5, "It changed no files.");
    }
    if info.revert.is_some() {
        judge.limit(0.12, "You took its changes back.");
    }
    let race = race(info);
    match race {
        Some(true) => judge.settle(0.97, true, "It won a race against other models."),
        Some(false) => judge.settle(0.15, false, "You picked another model's answer in a race."),
        None => {}
    }
    Some(Facts {
        session: info.id.to_string(),
        title: if title.is_empty() { cap(request, 80) } else { title },
        ended: ended(info),
        kind,
        kind_why,
        models,
        odds: judge.odds.clamp(0.03, 0.97),
        reasons: judge.reasons,
        cost: info.cost + helpers.iter().map(|helper| helper.cost).sum::<f64>(),
        minutes,
        tokens: info.tokens.total() + helpers.iter().map(|helper| helper.tokens.total()).sum::<f64>(),
        steps: work.steps as u32,
        errors,
        helpers: helpers.len() as u32,
        partial,
        race,
    })
}

/// Adds the signals up to one chance that the work was good.
struct Judge {
    odds: f64,
    reasons: Vec<Reason>,
}

impl Judge {
    fn new(outcome: Option<Outcome>, failure: Option<String>) -> Self {
        let (odds, good, text) = match outcome {
            Some(Outcome::Succeeded) => (0.75, true, "It finished.".to_owned()),
            Some(Outcome::Interrupted) => (0.3, false, "It was stopped before the end.".to_owned()),
            Some(Outcome::Failed) => {
                let why = failure.map(|why| format!(" {}", cap(&why, 110))).unwrap_or_default();
                (0.08, false, format!("It ended with an error.{why}"))
            }
            None => return Self { odds: 0.5, reasons: Vec::new() },
        };
        Self { odds, reasons: vec![Reason { good, text }] }
    }

    fn note(&mut self, good: bool, text: impl Into<String>) {
        self.reasons.push(Reason { good, text: text.into() });
    }

    fn shift(&mut self, by: f64, text: impl Into<String>) {
        self.odds += by;
        self.note(by > 0.0, text);
    }

    fn limit(&mut self, most: f64, text: &str) {
        self.odds = self.odds.min(most);
        self.note(false, text);
    }

    fn settle(&mut self, odds: f64, good: bool, text: &str) {
        self.odds = odds;
        self.reasons.insert(0, Reason { good, text: text.into() });
    }

    /// What the user said after the first answer.
    fn words(&mut self, said: &[&str]) {
        for text in said {
            let text = plain(text);
            if let Some(words) = any(&text, UNDO) {
                self.limit(0.12, &format!("You asked to undo it (\"{words}\")."));
            } else if let Some(words) = any(&text, COMPLAINTS) {
                self.odds *= 0.55;
                self.note(false, format!("You wrote \"{words}\" after it had finished."));
            } else if let Some(words) = any(&text, PRAISE) {
                self.shift(0.2, format!("You wrote \"{words}\"."));
            }
        }
    }

    fn checks(&mut self, last: Option<bool>, changed_since: bool) {
        match last {
            Some(true) if changed_since => self.shift(0.05, "A check passed, but it changed files after that."),
            Some(true) => self.shift(0.15, "The last check passed."),
            Some(false) if changed_since => {
                self.limit(0.4, "The last check failed, and no check ran after its last change.")
            }
            Some(false) => self.limit(0.3, "The last check failed."),
            None => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;
    use crate::busy::{self, *};
    use crate::store::Store;

    const NOW: f64 = 1_767_225_600_000.0;

    fn played() -> Store {
        let seed = busy::seed(NOW);
        let mut store = Store::default();
        store.set_sessions(seed.sessions);
        for (session, messages) in seed.messages {
            store.set_messages(&session, messages, None);
        }
        for beat in busy::script(NOW) {
            store.apply(&beat.event);
        }
        store
    }

    fn facts(store: &Store, id: &str) -> Facts {
        let helpers: Vec<_> = store.children(id).iter().map(|child| child.info.clone()).collect();
        read(&store.session(id).unwrap().info, &store.transcript(id).unwrap().messages, &helpers, false).unwrap()
    }

    fn says(facts: &Facts, words: &str) -> bool {
        facts.reasons.iter().any(|reason| reason.text.contains(words))
    }

    #[test]
    fn reads_the_kind_of_every_busy_session() {
        let store = played();
        let expected = [
            (DONE_CHARGE, Kind::Fix),
            (DONE_HOLDS, Kind::Tests),
            (DONE_STORE, Kind::Refactor),
            (DONE_PICKER, Kind::Fix),
            (DONE_GUIDE, Kind::Docs),
            (DONE_LEAK, Kind::Fix),
            (DONE_TABLE, Kind::Feature),
            (UPLOAD, Kind::Fix),
            (ROUTER, Kind::Refactor),
            (RENAME, Kind::Refactor),
            (MIGRATE, Kind::Refactor),
            (WIZARD, Kind::Feature),
            (REFRESH, Kind::Feature),
        ];
        for (id, kind) in expected {
            let facts = facts(&store, id);
            assert_eq!(facts.kind, kind, "{id}: {}", facts.kind_why);
            assert!(!facts.kind_why.is_empty());
        }
    }

    #[test]
    fn reads_the_kind_of_a_plain_request() {
        let kind = |text: &str| classify(text, "", None).0;
        assert_eq!(kind("How does the token rotation work?"), Kind::Explain);
        assert_eq!(kind("Add dark mode to the berth map"), Kind::Ui);
        assert_eq!(kind("Fix the failing login test"), Kind::Fix);
        assert_eq!(kind("Write tests for the price calculator"), Kind::Tests);
        assert_eq!(kind("Update the README with the new flags"), Kind::Docs);
        assert_eq!(kind("Rename Settings to Preferences"), Kind::Refactor);
        assert_eq!(kind("Implement CSV export"), Kind::Feature);
        assert_eq!(classify("Prefix the ids", "", None).1, "Nothing in the request says what kind of task it is.");
    }

    #[test]
    fn a_clean_finish_is_good_and_a_failure_is_bad() {
        let store = played();
        let verdict = |id: &str| Verdict::of(facts(&store, id).odds);
        for id in [DONE_CHARGE, DONE_HOLDS, DONE_TABLE, DONE_GUIDE] {
            assert_eq!(verdict(id), Verdict::Good, "{id}");
        }
        for id in [DONE_LEAK, MIGRATE] {
            assert_eq!(verdict(id), Verdict::Bad, "{id}");
        }
        assert_eq!(verdict(DONE_STORE), Verdict::Unclear, "stopped half way, with a passing check");
        assert!(says(&facts(&store, DONE_CHARGE), "The last check passed"));
        assert!(says(&facts(&store, MIGRATE), "The provider is overloaded"));
    }

    #[test]
    fn a_claim_does_not_hide_a_skipped_test() {
        let upload = facts(&played(), UPLOAD);
        assert_eq!(Verdict::of(upload.odds), Verdict::Bad);
        assert!(says(&upload, "switched a test off") && says(&upload, "last check failed"));
    }

    #[test]
    fn a_complaint_lowers_the_odds_even_when_the_last_check_passed() {
        let store = played();
        let picker = facts(&store, DONE_PICKER);
        assert!(says(&picker, "still broken") && says(&picker, "last check passed"));
        assert_eq!(Verdict::of(picker.odds), Verdict::Unclear);
        let info = &store.session(DONE_PICKER).unwrap().info;
        let mut messages = store.transcript(DONE_PICKER).unwrap().messages.clone();
        let body = MessageBody::User { text: "Please revert that.".into(), files: Vec::new() };
        messages.push(Message { id: "msg_undo".into(), time: MessageTime::default(), body });
        assert!(read(info, &messages, &[], false).unwrap().odds < 0.3);
    }

    #[test]
    fn a_race_beats_every_other_signal() {
        let store = played();
        let mut info = store.session(DONE_CHARGE).unwrap().info.clone();
        info.metadata.insert("race".into(), json!({ "won": false }));
        let lost = read(&info, &store.transcript(DONE_CHARGE).unwrap().messages, &[], false).unwrap();
        assert_eq!((lost.race, Verdict::of(lost.odds)), (Some(false), Verdict::Bad));
    }

    #[test]
    fn a_lead_pays_for_its_helpers() {
        let store = played();
        let lead = facts(&store, WIZARD);
        assert_eq!(lead.helpers, 2);
        assert!(lead.cost > store.session(WIZARD).unwrap().info.cost);
        assert_eq!(lead.models[0].model.id, "claude-opus-4.5");
    }

    #[test]
    fn only_stopped_lead_sessions_count() {
        let store = played();
        let done: Vec<_> = store.sessions.values().filter(|session| finished(&session.info)).collect();
        assert!(done.iter().all(|session| session.info.parent.is_none()));
        assert!(done.iter().any(|session| *session.info.id == *UPLOAD));
        assert!(!done.iter().any(|session| *session.info.id == *RENAME));
    }

    #[test]
    fn corrections_outlive_a_new_version_and_can_be_taken_back() {
        let store = played();
        let read = facts(&store, DONE_LEAK);
        let mut book = Book { version: VERSION, ..Default::default() };
        book.facts.insert(read.session.clone(), read.clone());
        book.correct(DONE_LEAK, |correction| correction.good = Some(true));
        book.correct(DONE_LEAK, |correction| correction.kind = Some(Kind::Explain));
        let fixed = book.corrected(&read);
        assert_eq!((fixed.kind, fixed.odds), (Kind::Explain, 1.0));
        assert_eq!(fixed.reasons[0].text, "You said it went well.");
        let text = serde_json::to_string(&book).unwrap();
        assert_eq!(Book::parse(&text).corrections, book.corrections);
        assert!(Book::parse(&text).knows(&store.session(DONE_LEAK).unwrap().info));
        book.version = 0;
        let older = Book::parse(&serde_json::to_string(&book).unwrap());
        assert!(older.facts.is_empty() && older.corrections == book.corrections);
        book.correct(DONE_LEAK, |correction| *correction = Correction::default());
        assert!(book.corrections.is_empty());
    }

    #[test]
    fn understands_the_edit_and_check_shapes_of_the_server() {
        let part = |name: &str, input: Value, metadata: Value, text: &str| ToolPart {
            id: "call".into(),
            name: name.into(),
            state: ToolState::Completed { input, content: vec![ToolContent::Text { text: text.into() }], metadata },
            time: PartTime::default(),
        };
        let path = "a.ts";
        assert_eq!(
            edits(&part("edit", json!({"path": path, "edits": [{"oldText": "a", "newText": "b"}]}), json!({}), ""))[0]
                .new,
            "b"
        );
        assert_eq!(edits(&part("write", json!({"path": path, "content": "c"}), json!({}), ""))[0].new, "c");
        let patch = json!({"patchText": "*** Begin Patch\n*** Update File: src/a.ts\n@@\n*** Add File: b.md"});
        assert_eq!(edits(&part("patch", patch, json!({}), "")).len(), 2);
        assert_eq!(check(&part("shell", json!({"command": "cargo test"}), json!({"exit": 101}), "")), Some(false));
        assert_eq!(check(&part("shell", json!({"command": "ls"}), json!({"exit": 0}), "")), None);
        assert_eq!(check(&part("typecheck", json!({}), json!({}), "{\"status\":\"failed\"}")), Some(false));
        assert_eq!(check(&part("typecheck", json!({}), json!({}), "{\"status\":\"passed\"}")), Some(true));
    }
}
