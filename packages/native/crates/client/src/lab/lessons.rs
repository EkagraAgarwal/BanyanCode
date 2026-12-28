//! Errors one agent already solved, so the next one does not pay for them again.
//!
//! [`trail`] reads one transcript, [`report`] compares all of them and adds what the user kept in the [`Book`].

mod fix;
mod signature;

use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};
use serde_json::Value;

pub use fix::{FileFix, Fix, clip, short};
pub use signature::Signature;

use crate::model::*;
use crate::store::Store;

/// How every suggested message starts, which is also how a sent one is recognised.
const TOLD: &str = "Another agent fixed this same error";
/// Commands that only look, so they cannot have fixed anything.
const LOOKS: [&str; 22] = [
    "ls", "cat", "head", "tail", "grep", "rg", "find", "pwd", "echo", "which", "where", "type", "wc", "tree", "stat",
    "file", "ps", "env", "date", "sleep", "dir", "sed -n",
];

/// What one agent did, reduced to what matters here.
#[derive(Clone, Debug, Default)]
pub struct Trail {
    steps: Vec<Step>,
    /// What the agent wrote, and how many steps came before it.
    talk: Vec<(usize, String)>,
    /// When each message was written and what it cost.
    costs: Vec<f64>,
    told: Vec<(Millis, String)>,
}

#[derive(Clone, Debug)]
struct Step {
    at: Millis,
    end: Millis,
    message: usize,
    /// Two calls with the same key do the same thing.
    key: String,
    command: Option<String>,
    did: Did,
}

#[derive(Clone, Debug)]
enum Did {
    Failed(Option<Signature>),
    Passed,
    Edited(Vec<FileFix>),
}

/// One agent's time with one error.
#[derive(Clone, Debug)]
struct Meeting {
    signature: Signature,
    command: String,
    first: Millis,
    /// The end of the last run that failed this way.
    last: Millis,
    failures: u32,
    cost: f64,
    solved: Option<(Millis, Fix)>,
    /// The error went away, but not in a way that teaches anything.
    gone: bool,
    /// Tried between two failures, so it did not help.
    tried: Vec<String>,
}

/// An agent on a lesson.
#[derive(Clone, Debug, PartialEq)]
pub struct Met {
    pub session: Id,
    pub title: String,
    pub project: String,
    pub first: Millis,
    pub last: Millis,
    pub failures: u32,
    /// From the first failure to the fix, or to the last failure.
    pub spent: Millis,
    pub cost: f64,
    pub live: bool,
    pub solved: Option<Millis>,
    pub gone: bool,
    pub tried: Vec<String>,
    /// Someone else had already solved it by then.
    pub after: bool,
    /// When this agent was told what worked.
    pub told: Option<Millis>,
}

impl Met {
    /// Still stuck on it, as far as the transcript shows.
    pub fn stuck(&self) -> bool {
        self.solved.is_none() && !self.gone
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Lesson {
    pub key: String,
    pub signature: Signature,
    pub command: String,
    pub fix: Option<Fix>,
    /// Who found the way out. Kept lessons may outlive the session.
    pub solver: Option<Met>,
    /// Everybody else, first come first.
    pub others: Vec<Met>,
    /// The user's own words for what works.
    pub advice: Option<String>,
    pub pinned: bool,
    pub last: Millis,
}

impl Lesson {
    pub fn solved(&self) -> bool {
        self.fix.is_some() || self.advice.is_some()
    }

    pub fn told(&self) -> bool {
        self.others.iter().any(|met| met.told.is_some())
    }

    /// "in tsconfig.json it added paths for @/*", or the user's own words.
    pub fn worked(&self) -> String {
        self.advice.clone().or_else(|| self.fix.as_ref().map(Fix::sentence)).unwrap_or_default()
    }

    /// The message for an agent that runs into the same error.
    pub fn steer(&self) -> String {
        format!(
            "{TOLD} ({}). What worked: {}. Check whether that applies here.",
            clip(&self.signature.line, 160),
            self.worked().trim_end_matches('.')
        )
    }

    /// One line for the project's AGENTS.md.
    pub fn rule(&self) -> String {
        let worked = self.worked();
        let mut line = format!(
            "- When `{}` shows up, this worked before: {}.",
            clip(&self.signature.line, 160).replace('`', "'"),
            worked.trim_end_matches('.')
        );
        if self.advice.is_none()
            && let Some(file) = self.fix.as_ref().and_then(|fix| fix.files.first())
            && let [added] = file.added.as_slice()
            && added.len() <= 120
            && !worked.contains(added.trim())
        {
            line.push_str(&format!(" The line: `{}`.", added.trim().trim_end_matches(',')));
        }
        line
    }

    /// Time and money spent on it by agents that could have been told.
    pub fn avoidable(&self) -> (Millis, f64) {
        self.others.iter().filter(|met| met.after).fold((0.0, 0.0), |sum, met| (sum.0 + met.spent, sum.1 + met.cost))
    }

    pub fn matches(&self, query: &str) -> bool {
        let query = query.trim().to_lowercase();
        let hit = |text: &str| text.to_lowercase().contains(&query);
        query.is_empty()
            || hit(&self.signature.line)
            || hit(&self.worked())
            || hit(&self.command)
            || self.fix.iter().flat_map(|fix| &fix.files).any(|file| hit(&file.file))
            || self.solver.iter().chain(&self.others).any(|met| hit(&met.title) || hit(&met.project))
    }
}

/// A running agent that is stuck on something another one solved.
#[derive(Clone, Debug, PartialEq)]
pub struct Match {
    pub lesson: String,
    pub session: Id,
    pub title: String,
    pub solver: String,
    pub solved: Millis,
    score: f32,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Report {
    pub lessons: Vec<Lesson>,
    /// Best first.
    pub matches: Vec<Match>,
    /// Errors only one agent met and did not solve. They are not lessons yet.
    pub alone: usize,
    pub thrown: usize,
    /// How often an agent met an error today that another agent had met before, and what that took.
    pub repeats: usize,
    pub repeat_time: Millis,
    pub repeat_cost: f64,
}

/// What the user decided about lessons. Pinned ones are kept whole, so they match in later sessions.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Book {
    pub kept: BTreeMap<String, Kept>,
    pub thrown: BTreeSet<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Kept {
    pub signature: Signature,
    pub command: String,
    pub fix: Option<Fix>,
    pub advice: Option<String>,
    pub title: String,
    pub project: String,
    pub solved: Millis,
    pub spent: Millis,
    pub cost: f64,
    pub failures: u32,
}

impl Book {
    pub fn keep(&mut self, lesson: &Lesson) {
        let solver = lesson.solver.as_ref();
        self.kept.insert(
            lesson.key.clone(),
            Kept {
                signature: lesson.signature.clone(),
                command: lesson.command.clone(),
                fix: lesson.fix.clone(),
                advice: lesson.advice.clone(),
                title: solver.map(|met| met.title.clone()).unwrap_or_default(),
                project: solver.or(lesson.others.first()).map(|met| met.project.clone()).unwrap_or_default(),
                solved: solver.and_then(|met| met.solved).unwrap_or(lesson.last),
                spent: solver.map_or(0.0, |met| met.spent),
                cost: solver.map_or(0.0, |met| met.cost),
                failures: solver.map_or(0, |met| met.failures),
            },
        );
    }

    /// Keeps the lesson with the user's own words. Empty words bring the found fix back.
    pub fn advise(&mut self, lesson: &Lesson, text: &str) {
        self.keep(lesson);
        if let Some(kept) = self.kept.get_mut(&lesson.key) {
            let text = text.trim();
            let found = lesson.fix.as_ref().map(Fix::sentence);
            kept.advice = (!text.is_empty() && Some(text) != found.as_deref()).then(|| text.to_owned());
        }
    }

    pub fn throw(&mut self, key: &str) {
        self.kept.remove(key);
        self.thrown.insert(key.to_owned());
    }
}

/// Reads what a session's transcript holds up to `now`.
pub fn trail(store: &Store, session: &str, now: Millis) -> Trail {
    let mut trail = Trail::default();
    let Some(transcript) = store.transcript(session) else { return trail };
    for (ix, message) in transcript.messages.iter().enumerate() {
        trail.costs.push(0.0);
        if message.time.created > now {
            break;
        }
        match &message.body {
            MessageBody::User { text, .. } if text.contains(TOLD) => {
                trail.told.push((message.time.created, text.clone()));
            }
            MessageBody::Assistant(assistant) => {
                trail.costs[ix] = assistant.cost.unwrap_or_default();
                for part in &assistant.content {
                    match part {
                        Part::Text { text } | Part::Reasoning { text, .. } if !text.trim().is_empty() => {
                            trail.talk.push((trail.steps.len(), text.clone()));
                        }
                        Part::Tool(tool) => trail.steps.extend(step(ix, message.time.created, tool, now)),
                        _ => {}
                    }
                }
            }
            _ => {}
        }
    }
    let waiting = store.inbox.get(session).into_iter().flatten().filter(|item| item.text().contains(TOLD));
    trail.told.extend(waiting.map(|item| (now, item.text().to_owned())));
    trail
}

fn step(message: usize, written: Millis, tool: &ToolPart, now: Millis) -> Option<Step> {
    let end = tool.time.completed.unwrap_or(written);
    if tool.state.is_live() || end > now {
        return None;
    }
    let input = tool.state.input();
    let kind = ToolKind::of(&tool.name);
    let command = input
        .and_then(|input| input.get("command").or_else(|| input.get("code"))?.as_str())
        .map(|command| plain_command(command).to_owned());
    let exit = tool
        .state
        .metadata()
        .and_then(|metadata| metadata.get("exit").or_else(|| metadata.get("exitCode"))?.as_f64())
        .filter(|code| *code != 0.0);
    let did = match (&tool.state, kind) {
        // A path that was wrong or an edit that did not apply is the agent's own slip, not a lesson.
        (ToolState::Error { .. }, ToolKind::Read | ToolKind::Search | ToolKind::Edit | ToolKind::Agent) => return None,
        (ToolState::Error { error, .. }, _) => {
            if refused(error) {
                return None;
            }
            Did::Failed(signature::read(&error.message, &tool.state.text(), command.as_deref()))
        }
        (_, ToolKind::Shell | ToolKind::Verify) if exit.is_some() => {
            Did::Failed(signature::read("", &tool.state.text(), command.as_deref()))
        }
        (_, ToolKind::Edit) => {
            let files = fix::files(input, tool.state.metadata());
            if files.is_empty() {
                return None;
            }
            Did::Edited(files)
        }
        (_, ToolKind::Read | ToolKind::Search | ToolKind::Agent) => return None,
        _ => Did::Passed,
    };
    let key = match &command {
        Some(command) => command.clone(),
        None => format!("{} {}", tool.name, input.map(Value::to_string).unwrap_or_default()),
    };
    let at = tool.time.ran.unwrap_or(tool.time.created);
    Some(Step { at: if at > 0.0 { at } else { end }, end, message, key, command, did })
}

/// The user or the app said no, so nothing went wrong with the tool.
fn refused(error: &StructuredError) -> bool {
    let text = format!("{} {}", error.kind, error.message).to_lowercase();
    ["rejected", "permission.", "denied by", "aborted", "cancelled", "interrupted"]
        .iter()
        .any(|word| text.contains(word))
}

/// The command without the folder change many agents put in front.
fn plain_command(command: &str) -> &str {
    let command = command.trim();
    if command.starts_with("cd ")
        && let Some((_, rest)) = command.split_once("&&")
    {
        return rest.trim();
    }
    command
}

fn only_looks(command: &str) -> bool {
    LOOKS.iter().any(|look| command == *look || command.strip_prefix(look).is_some_and(|rest| rest.starts_with(' ')))
        || ["git status", "git diff", "git log", "git show", "git branch"].iter().any(|look| command.starts_with(look))
}

fn is_target(word: &str) -> bool {
    !word.starts_with('-') && (word.contains(['/', '\\']) || word.contains('.') && !word.ends_with('.'))
}

/// Another way to run the same thing: the same files and a tool name in common.
fn stands_in(failed: &str, passed: &str) -> bool {
    let words = |command: &'_ str| command.split_whitespace().map(str::to_owned).collect::<Vec<_>>();
    let (a, b) = (words(failed), words(passed));
    let mut targets = a.iter().filter(|word| is_target(word)).peekable();
    let tool = |word: &&String| {
        !is_target(word) && !word.starts_with('-') && !["run", "exec", "npx", "bunx", "sudo"].contains(&word.as_str())
    };
    let shared = a.iter().filter(tool).filter(|word| b.contains(word)).count();
    let named = a.iter().filter(tool).count();
    targets.all(|word| b.contains(word)) && shared > 0 && shared * 2 >= named
}

fn meetings(trail: &Trail) -> Vec<Meeting> {
    let mut out = Vec::new();
    let mut taken = vec![false; trail.steps.len()];
    for start in 0..trail.steps.len() {
        let Did::Failed(Some(signature)) = &trail.steps[start].did else { continue };
        if taken[start] {
            continue;
        }
        let first = &trail.steps[start];
        let (mut last, mut failures, mut end) = (start, 0, None);
        let mut tried = Vec::new();
        for (ix, step) in trail.steps.iter().enumerate().skip(start) {
            match &step.did {
                Did::Failed(Some(other)) if other.same(signature) => {
                    tried.extend(trail.steps[last + 1..ix.max(last + 1)].iter().filter_map(attempt));
                    taken[ix] = true;
                    failures += 1;
                    last = ix;
                }
                Did::Passed if step.key == trail.steps[last].key => {
                    end = Some((ix, false));
                    break;
                }
                Did::Passed => {
                    let same = step.command.as_deref().zip(first.command.as_deref());
                    if same.is_some_and(|(passed, failed)| stands_in(failed, passed)) {
                        end = Some((ix, true));
                        break;
                    }
                }
                _ => {}
            }
        }
        tried.dedup();
        let command = first.command.clone().unwrap_or_default();
        let until = end.map_or(last, |(ix, _)| ix);
        let from = first.message + 1;
        let to = trail.steps[until].message + 1;
        let cost = trail.costs.get(from..to).map(|costs| costs.iter().sum()).unwrap_or_default();
        let solution = end.and_then(|(ix, other)| solution(trail, signature, last, ix, other));
        out.push(Meeting {
            signature: signature.clone(),
            command,
            first: first.at,
            last: trail.steps[last].end,
            failures,
            cost,
            gone: end.is_some() && solution.is_none(),
            solved: solution.map(|fix| (trail.steps[until].end, fix)),
            tried,
        });
    }
    out
}

/// Something that could have helped, in a few words.
fn attempt(step: &Step) -> Option<String> {
    match &step.did {
        Did::Edited(files) => files.first().map(|file| format!("a change in {}", short(&file.file))),
        Did::Passed | Did::Failed(_) => {
            step.command.as_deref().filter(|command| !only_looks(command)).map(|command| clip(command, 60))
        }
    }
}

fn solution(trail: &Trail, signature: &Signature, last: usize, passed: usize, other: bool) -> Option<Fix> {
    let between = &trail.steps[last + 1..passed];
    let mut files: Vec<FileFix> = between
        .iter()
        .filter_map(|step| match &step.did {
            Did::Edited(files) => Some(files.clone()),
            _ => None,
        })
        .flatten()
        .collect();
    let command = trail.steps[passed].command.clone();
    // With edits and another command both in play, nothing says which one helped.
    if other && !files.is_empty() {
        return None;
    }
    let mut fix = Fix { passed: command.clone().unwrap_or_default(), ..Default::default() };
    if other {
        fix.instead = command;
    } else if files.is_empty() {
        let ran = between.iter().filter(|step| matches!(step.did, Did::Passed)).filter_map(|step| step.command.clone());
        fix.ran = ran.filter(|command| !only_looks(command)).collect();
    }
    let quote = quote(trail, signature, last, passed, &files);
    // The file the agent named as the cause comes first.
    let named = |file: &FileFix| quote.as_deref().is_some_and(|quote| quote.contains(fix::name(&file.file)));
    files.sort_by_key(|file| !named(file));
    fix.files = files;
    fix.quote = quote;
    (!fix.is_empty()).then_some(fix)
}

/// The sentence that says why it failed, from what the agent wrote around the fix.
fn quote(trail: &Trail, signature: &Signature, last: usize, passed: usize, files: &[FileFix]) -> Option<String> {
    let near = trail.talk.iter().filter(|(steps, _)| (last + 1..=passed + 4).contains(steps));
    let mut best: Option<(i32, String)> = None;
    for sentence in near.flat_map(|(_, text)| sentences(text)) {
        let low = sentence.to_lowercase();
        let has = |words: &[&str]| words.iter().any(|word| low.contains(word));
        let mut score = 0;
        score += 3 * i32::from(files.iter().any(|file| low.contains(&fix::name(&file.file).to_lowercase())));
        score += 3 * i32::from(has(&["because", "since ", "caused by", "the cause", "the reason", "turned out"]));
        score += i32::from(has(&["does not", "did not", "missing", "had no", "has no", "needs", "wrong", "failed"]));
        score += i32::from(signature.anchors.iter().any(|name| low.contains(name.as_str())));
        if score >= 3 && best.as_ref().is_none_or(|(known, _)| score > *known) {
            best = Some((score, clip(&sentence, 220)));
        }
    }
    best.map(|(_, sentence)| sentence)
}

fn sentences(text: &str) -> Vec<String> {
    text.lines()
        .flat_map(|line| line.split_inclusive(". "))
        .map(|part| part.trim().trim_start_matches(['-', '*', '#', ' ']).to_owned())
        .filter(|part| part.len() > 12)
        .collect()
}

struct Case {
    key: String,
    signature: Signature,
    project: String,
    met: Vec<(Id, Meeting)>,
}

/// Compares every trail and adds what the user kept. `today` is when the local day began.
pub fn report<'a>(
    store: &Store,
    trails: impl IntoIterator<Item = (&'a Id, &'a Trail)>,
    book: &Book,
    today: Millis,
) -> Report {
    let mut all: Vec<(Id, Meeting)> = Vec::new();
    let mut told: Vec<(Id, Millis, String)> = Vec::new();
    for (id, trail) in trails {
        all.extend(meetings(trail).into_iter().map(|meeting| (id.clone(), meeting)));
        told.extend(trail.told.iter().map(|(at, text)| (id.clone(), *at, text.clone())));
    }
    all.sort_by(|a, b| a.1.first.total_cmp(&b.1.first));

    let mut cases: Vec<Case> = book
        .kept
        .iter()
        .map(|(key, kept)| Case {
            key: key.clone(),
            signature: kept.signature.clone(),
            project: kept.project.clone(),
            met: Vec::new(),
        })
        .collect();
    for (session, meeting) in all {
        let project = project_of(store, &session);
        let found = cases.iter_mut().find(|case| {
            let here = case.project == project || !case.signature.local && !meeting.signature.local;
            here && case.signature.same(&meeting.signature)
        });
        match found {
            Some(case) => case.met.push((session, meeting)),
            None => {
                let signature = meeting.signature.clone();
                let key =
                    if signature.local { format!("{} @ {project}", signature.key) } else { signature.key.clone() };
                cases.push(Case { key, signature, project, met: vec![(session, meeting)] });
            }
        }
    }

    let mut report = Report { thrown: book.thrown.len(), ..Default::default() };
    for case in cases {
        if book.thrown.contains(&case.key) {
            continue;
        }
        let kept = book.kept.get(&case.key);
        let agents: BTreeSet<&Id> = case.met.iter().map(|(session, _)| session).collect();
        let solved = case.met.iter().any(|(_, meeting)| meeting.solved.is_some());
        if kept.is_none() && !solved && agents.len() < 2 {
            report.alone += usize::from(case.met.iter().any(|(_, meeting)| !meeting.gone));
            continue;
        }
        let lesson = lesson(store, &case, kept, &told);
        let first = case.met.first().map(|(session, _)| session);
        for met in lesson.others.iter().chain(&lesson.solver) {
            if met.first >= today
                && first.is_some_and(|first| *first != met.session)
                && (kept.is_some() || agents.len() > 1)
            {
                report.repeats += 1;
                report.repeat_time += met.spent;
                report.repeat_cost += met.cost;
            }
        }
        report.matches.extend(live(&lesson));
        report.lessons.push(lesson);
    }
    report.matches.sort_by(|a, b| b.score.total_cmp(&a.score));
    let waiting = |lesson: &Lesson| report.matches.iter().any(|found| found.lesson == lesson.key);
    let mut order: Vec<(bool, Lesson)> =
        std::mem::take(&mut report.lessons).into_iter().map(|lesson| (!waiting(&lesson), lesson)).collect();
    order.sort_by(|(a_waits, a), (b_waits, b)| {
        (a_waits, !a.pinned).cmp(&(b_waits, !b.pinned)).then(b.last.total_cmp(&a.last))
    });
    report.lessons = order.into_iter().map(|(_, lesson)| lesson).collect();
    report
}

fn lesson(store: &Store, case: &Case, kept: Option<&Kept>, told: &[(Id, Millis, String)]) -> Lesson {
    let line = clip(&case.signature.line, 160);
    let mut everyone: Vec<Met> = Vec::new();
    for (session, meeting) in &case.met {
        let met = Met {
            told: told
                .iter()
                .find(|(id, at, text)| id == session && *at >= meeting.first && text.contains(&line))
                .map(|(_, at, _)| *at),
            ..met(store, session, meeting)
        };
        // The same agent meeting it twice is one agent on the card.
        match everyone.iter_mut().find(|known| known.session == met.session) {
            Some(known) => {
                known.last = met.last;
                known.failures += met.failures;
                known.spent += met.spent;
                known.cost += met.cost;
                known.solved = known.solved.or(met.solved);
                known.gone = met.gone;
                known.told = known.told.or(met.told);
                known.tried.extend(met.tried);
            }
            None => everyone.push(met),
        }
    }
    let first_fix = case
        .met
        .iter()
        .filter_map(|(session, meeting)| meeting.solved.as_ref().map(|(at, fix)| (*at, session, fix)))
        .min_by(|a, b| a.0.total_cmp(&b.0));
    let solver = first_fix
        .and_then(|(_, session, _)| everyone.iter().position(|met| met.session == *session))
        .map(|ix| everyone.remove(ix))
        .or_else(|| {
            let kept = kept.filter(|kept| kept.fix.is_some() || kept.advice.is_some())?;
            Some(Met {
                session: Id::from(""),
                title: kept.title.clone(),
                project: kept.project.clone(),
                first: kept.solved - kept.spent,
                last: kept.solved,
                failures: kept.failures,
                spent: kept.spent,
                cost: kept.cost,
                live: false,
                solved: Some(kept.solved),
                gone: false,
                tried: Vec::new(),
                after: false,
                told: None,
            })
        });
    let known_at = match (kept, &solver) {
        (Some(kept), Some(solver)) => Some(solver.solved.unwrap_or(kept.solved).min(kept.solved)),
        (_, solver) => solver.as_ref().and_then(|met| met.solved),
    };
    for met in &mut everyone {
        met.after = known_at.is_some_and(|at| met.first >= at);
    }
    let last = everyone.iter().chain(&solver).map(|met| met.last).fold(0.0, f64::max);
    Lesson {
        key: case.key.clone(),
        signature: case.signature.clone(),
        command: case
            .met
            .first()
            .map(|(_, meeting)| meeting.command.clone())
            .or_else(|| kept.map(|kept| kept.command.clone()))
            .unwrap_or_default(),
        fix: first_fix.map(|(_, _, fix)| fix.clone()).or_else(|| kept?.fix.clone()),
        solver,
        others: everyone,
        advice: kept.and_then(|kept| kept.advice.clone()),
        pinned: kept.is_some(),
        last,
    }
}

fn met(store: &Store, session: &Id, meeting: &Meeting) -> Met {
    let known = store.session(session);
    let solved = meeting.solved.as_ref().map(|(at, _)| *at);
    Met {
        session: session.clone(),
        title: title_of(store, session),
        project: project_of(store, session),
        first: meeting.first,
        last: meeting.last,
        failures: meeting.failures,
        spent: solved.unwrap_or(meeting.last) - meeting.first,
        cost: meeting.cost,
        live: known.is_some_and(|known| known.run.is_live()),
        solved,
        gone: meeting.gone,
        tried: meeting.tried.clone(),
        after: false,
        told: None,
    }
}

fn live(lesson: &Lesson) -> Vec<Match> {
    let Some(solver) = lesson.solver.as_ref().filter(|_| lesson.solved()) else { return Vec::new() };
    lesson
        .others
        .iter()
        .filter(|met| met.live && met.stuck() && met.told.is_none())
        .map(|met| Match {
            lesson: lesson.key.clone(),
            session: met.session.clone(),
            title: met.title.clone(),
            solver: solver.title.clone(),
            solved: solver.solved.unwrap_or(solver.last),
            score: lesson.signature.strength + if met.project == solver.project { 0.3 } else { 0.0 },
        })
        .collect()
}

pub fn title_of(store: &Store, session: &str) -> String {
    let title = store.session(session).and_then(|known| known.info.title.clone());
    title.filter(|title| !title.trim().is_empty()).unwrap_or_else(|| "Untitled session".to_owned())
}

pub fn project_of(store: &Store, session: &str) -> String {
    let Some(known) = store.session(session) else { return String::new() };
    match store.projects.iter().find(|project| project.id == known.info.project) {
        Some(project) => project.label().to_owned(),
        None => fix::name(known.info.location.directory.trim_end_matches(['/', '\\'])).to_owned(),
    }
}

#[cfg(test)]
mod tests;
