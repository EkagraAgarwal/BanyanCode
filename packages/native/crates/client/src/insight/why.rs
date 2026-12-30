//! From a changed line back to the edit, the thinking and the request behind it.
//!
//! Every edit is replayed in the order it finished. The files themselves are never read, so a file
//! is only known where a diff showed it: the rest stays a gap.

use std::collections::{HashMap, HashSet};

use super::case::{Case, Record, failure, field, started, touches};
use crate::model::*;

/// A moment of one agent, to take the window to.
#[derive(Clone, Debug, PartialEq)]
pub struct Spot {
    /// Index in [`Origins::agents`].
    pub agent: usize,
    pub at: Millis,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Agent {
    pub session: Id,
    pub name: String,
    pub title: String,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Quote {
    pub spot: Spot,
    pub text: String,
    /// Said out loud instead of thought. Always false for a request.
    pub said: bool,
}

/// What a lead told the agent it started.
#[derive(Clone, Debug, PartialEq)]
pub struct Brief {
    pub spot: Spot,
    pub title: String,
    pub text: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Verdict {
    Passed,
    Failed,
    Running,
}

/// A test, type check, lint or build.
#[derive(Clone, Debug, PartialEq)]
pub struct Check {
    pub spot: Spot,
    pub command: String,
    pub verdict: Verdict,
    /// The last lines it printed.
    pub output: String,
    started: Millis,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Edit {
    pub spot: Spot,
    pub call: String,
    pub path: String,
    pub additions: u32,
    pub deletions: u32,
    pub request: Option<Quote>,
    /// Outermost lead first.
    pub briefs: Vec<Brief>,
    pub thought: Option<Quote>,
    /// Index in [`Origins::checks`] of the first check that started after the edit.
    pub check: Option<usize>,
    /// When that one failed, the first that passed.
    pub passed: Option<usize>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum How {
    Added,
    Rewrote,
    Moved,
    /// Taken out by one edit and put back by a later one.
    Restored,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Version {
    /// Index in [`Origins::edits`].
    pub edit: usize,
    pub text: String,
    pub how: How,
    /// The file did not look the way this edit's diff says, so what stood here before is a guess.
    pub doubt: bool,
}

/// One line and everything that happened to it.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Trace {
    /// The text from before the session, when the line was already there.
    pub original: Option<String>,
    /// Oldest first.
    pub versions: Vec<Version>,
    /// The edit that took the line out.
    pub removed: Option<usize>,
    /// The line was gone when a later edit looked, and no edit shows who took it out.
    pub lost: bool,
}

impl Trace {
    pub fn text(&self) -> &str {
        self.versions.last().map(|version| version.text.as_str()).or(self.original.as_deref()).unwrap_or_default()
    }

    /// The edit that left the line as it is, or took it out.
    pub fn last_edit(&self) -> Option<usize> {
        self.removed.or_else(|| self.versions.last().map(|version| version.edit))
    }

    pub fn doubt(&self) -> bool {
        self.lost || self.versions.iter().any(|version| version.doubt)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum State {
    /// Unchanged, shown by a diff as surroundings.
    Same,
    /// Index in [`Story::traces`].
    Written(usize),
    Gone(usize),
}

#[derive(Clone, Debug, PartialEq)]
pub enum Row {
    /// Starts a region. No lines when its place in the file is not known.
    Region(Option<(u32, u32)>),
    Line {
        number: Option<u32>,
        text: String,
        state: State,
    },
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Fate {
    New,
    Deleted,
    #[default]
    Changed,
}

/// One file as the session left it, as far as the diffs show.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Story {
    pub path: String,
    pub fate: Fate,
    pub rows: Vec<Row>,
    pub traces: Vec<Trace>,
    /// Edits to this file, oldest first.
    pub edits: Vec<usize>,
    /// Agents that edited it, in the order they came.
    pub agents: Vec<usize>,
    /// Lines the session wrote that are still there.
    pub written: usize,
    /// Of those, the ones written more than once.
    pub rewritten: usize,
    pub gone: usize,
    /// Edits whose diff the server did not send.
    pub blind: usize,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Origins {
    pub agents: Vec<Agent>,
    pub edits: Vec<Edit>,
    pub checks: Vec<Check>,
    /// The file changed last comes first.
    pub files: Vec<Story>,
    /// When the session began.
    pub start: Millis,
    pub partial: bool,
    /// Edits still being written.
    pub open: usize,
}

pub fn origins(case: &Case) -> Origins {
    let checks = checks(case);
    let mut found = Origins {
        agents: agents(case),
        start: case.span().map_or(0.0, |span| span.0),
        partial: case.is_partial(),
        ..Default::default()
    };
    let mut calls = case.calls();
    calls.retain(|call| ToolKind::of(&call.tool.name) == ToolKind::Edit);
    found.open = calls.iter().filter(|call| call.tool.state.is_live()).count();
    calls.retain(|call| matches!(call.tool.state, ToolState::Completed { .. }));
    let done = |tool: &ToolPart| tool.time.completed.unwrap_or(tool.time.created);
    calls.sort_by(|a, b| done(a.tool).total_cmp(&done(b.tool)));

    let mut files: Vec<File> = Vec::new();
    let mut known: HashMap<String, usize> = HashMap::new();
    for call in calls {
        let record = &case.records[call.record];
        let spot = Spot { agent: call.record, at: done(call.tool) };
        let touched = touches(call.tool, &record.info.location.directory);
        if touched.is_empty() {
            continue;
        }
        let (request, briefs) = errand(case, call.record, spot.at);
        let thought = thought(record, call.record, call.message, &call.tool.id);
        let after = |check: &&Check| check.started >= spot.at;
        let check = checks.iter().position(|check| after(&check));
        let failed = check.is_some_and(|ix| checks[ix].verdict == Verdict::Failed);
        let passed =
            failed.then(|| checks.iter().position(|check| after(&check) && check.verdict == Verdict::Passed)).flatten();
        for touch in touched {
            // Windows paths can differ in case only.
            let key = touch.path.to_lowercase();
            let at = *known.entry(key).or_insert_with(|| {
                files.push(File::new(&touch.path));
                files.len() - 1
            });
            let edit = found.edits.len();
            found.edits.push(Edit {
                spot: spot.clone(),
                call: call.tool.id.clone(),
                path: touch.path.clone(),
                additions: touch.additions,
                deletions: touch.deletions,
                request: request.clone(),
                briefs: briefs.clone(),
                thought: thought.clone(),
                check,
                passed,
            });
            let file = &mut files[at];
            file.story.edits.push(edit);
            if !file.story.agents.contains(&call.record) {
                file.story.agents.push(call.record);
            }
            let Some(patch) = touch.patch else {
                file.story.blind += 1;
                continue;
            };
            let input = call.tool.state.input();
            let whole = !patch.lines().any(|line| line.starts_with("@@"))
                && field(input, &["content"]).is_some()
                && field(input, &["oldString", "oldText"]).is_none();
            if whole {
                file.replace(&patch, edit);
            } else {
                file.apply(&parse(&patch), edit);
            }
        }
    }
    found.files = files.into_iter().map(File::finish).collect();
    found.files.sort_by_key(|story| std::cmp::Reverse(story.edits.last().copied()));
    found.checks = checks;
    found
}

pub fn agents(case: &Case) -> Vec<Agent> {
    case.records
        .iter()
        .map(|record| Agent {
            session: record.info.id.clone(),
            name: record.agent().to_owned(),
            title: record.title().to_owned(),
        })
        .collect()
}

/// Every check of every agent, in the order they started.
pub fn checks(case: &Case) -> Vec<Check> {
    case.calls()
        .into_iter()
        .filter_map(|call| {
            let input = call.tool.state.input();
            let command = field(input, &["command", "code", "kind", "check", "path"]);
            match ToolKind::of(&call.tool.name) {
                ToolKind::Verify => {}
                ToolKind::Shell if command.is_some_and(is_check) => {}
                _ => return None,
            }
            let status = field(call.tool.state.metadata(), &["status"]).unwrap_or_default();
            let failed = failure(call.tool).is_some() || ["failed", "failure", "error"].contains(&status);
            let verdict = match &call.tool.state {
                state if state.is_live() => Verdict::Running,
                _ if failed => Verdict::Failed,
                _ => Verdict::Passed,
            };
            let output = call.tool.state.text();
            let lines: Vec<&str> = output
                .lines()
                .map(str::trim)
                .filter(|line| !line.is_empty() && line.strip_prefix("$ ") != command)
                .collect();
            Some(Check {
                spot: Spot { agent: call.record, at: call.tool.time.completed.unwrap_or(call.tool.time.created) },
                command: command.map_or_else(
                    || call.tool.name.replace('_', " "),
                    |text| text.lines().next().unwrap_or_default().to_owned(),
                ),
                verdict,
                output: lines[lines.len().saturating_sub(3)..].join("\n"),
                started: call.tool.time.created,
            })
        })
        .collect()
}

impl Check {
    pub fn started_after(&self, at: Millis) -> bool {
        self.started >= at
    }
}

/// Whether a shell command tests, type checks, lints or builds something.
pub fn is_check(command: &str) -> bool {
    const WORDS: &[&str] = &[
        "test",
        "tests",
        "typecheck",
        "type-check",
        "tsc",
        "tsgo",
        "lint",
        "eslint",
        "oxlint",
        "clippy",
        "jest",
        "vitest",
        "pytest",
        "mypy",
        "pyright",
        "ruff",
        "biome",
        "playwright",
        "check",
        "build",
        "verify",
        "nextest",
    ];
    const READERS: &[&str] = &[
        "cat", "ls", "cd", "git", "grep", "rg", "echo", "printf", "sed", "awk", "find", "head", "tail", "mkdir", "rm",
        "cp", "mv", "touch", "gh", "curl", "less", "which", "type", "pwd", "test", "[",
    ];
    command.split(['&', ';', '|', '\n']).any(|part| {
        let mut words = part.split_whitespace().skip_while(|word| word.contains('='));
        let Some(first) = words.next() else { return false };
        let word = |word: &str| WORDS.contains(&word.split(':').next().unwrap_or(word));
        !READERS.contains(&first) && (word(first) || words.take(5).any(word))
    })
}

/// The user's request and the briefs that led to what an agent did at `at`.
pub fn errand(case: &Case, record: usize, at: Millis) -> (Option<Quote>, Vec<Brief>) {
    let (mut briefs, mut current, mut moment) = (Vec::new(), record, at);
    while let Some(info) = case.records.get(current).map(|record| &record.info) {
        let Some(parent) = info.parent.as_deref().and_then(|id| case.position(id)) else { break };
        if briefs.len() > case.records.len() {
            break;
        }
        let starts = case.records[parent].calls().filter(|(_, tool)| started(tool) == Some(&*info.id));
        // An agent can be sent on twice. The last word before the moment is the one that counts.
        let call = starts.filter(|(_, tool)| tool.time.created <= moment).last().map(|(_, tool)| tool);
        let input = call.and_then(|tool| tool.state.input());
        let told = case.records[current].messages.iter().find_map(|message| match &message.body {
            MessageBody::User { text, .. } | MessageBody::Synthetic { text, .. } => {
                Some(text.trim()).filter(|text| !text.is_empty())
            }
            _ => None,
        });
        let title = field(input, &["title", "description"]).unwrap_or(case.records[current].title()).to_owned();
        let text = field(input, &["prompt"]).or(told).or_else(|| field(input, &["description"]));
        let sent = call.map_or(info.time.created, |tool| tool.time.created);
        briefs.push(Brief {
            spot: Spot { agent: parent, at: sent },
            text: text.filter(|text| *text != title).unwrap_or_default().to_owned(),
            title,
        });
        (current, moment) = (parent, sent);
    }
    briefs.reverse();
    let asked = case.records.get(current).into_iter().flat_map(|record| &record.messages).filter_map(|message| {
        let MessageBody::User { text, .. } = &message.body else { return None };
        let quote = Quote {
            spot: Spot { agent: current, at: message.time.created },
            text: text.trim().to_owned(),
            said: false,
        };
        (message.time.created <= moment && !quote.text.is_empty()).then_some(quote)
    });
    let asked: Vec<Quote> = asked.collect();
    // "go on" explains nothing, so the request before it is shown instead.
    let full = asked.iter().rfind(|quote| quote.text.split_whitespace().count() > 3);
    (full.or(asked.last()).cloned(), briefs)
}

/// The last thing an agent thought before a call, or said when it did not think.
fn thought(record: &Record, agent: usize, message: &Message, call: &str) -> Option<Quote> {
    let at = record.messages.iter().position(|known| known.id == message.id)?;
    for message in record.messages[..=at].iter().rev() {
        let assistant = match &message.body {
            MessageBody::Assistant(assistant) => assistant,
            MessageBody::User { .. } | MessageBody::Synthetic { .. } => return None,
            _ => continue,
        };
        let end = assistant.content.iter().position(|part| matches!(part, Part::Tool(tool) if tool.id == call));
        let before = &assistant.content[..end.unwrap_or(assistant.content.len())];
        let mut said = None;
        for part in before.iter().rev() {
            match part {
                Part::Reasoning { text, time } if !text.trim().is_empty() => {
                    let at = time.map_or(message.time.created, |time| time.completed.unwrap_or(time.created));
                    return Some(Quote { spot: Spot { agent, at }, text: text.trim().to_owned(), said: false });
                }
                Part::Text { text } if said.is_none() && !text.trim().is_empty() => {
                    let at = message.time.completed.unwrap_or(message.time.created);
                    said = Some(Quote { spot: Spot { agent, at }, text: text.trim().to_owned(), said: true });
                }
                _ => {}
            }
        }
        if said.is_some() {
            return said;
        }
    }
    None
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Kind {
    Same,
    Add,
    Delete,
}

#[derive(Debug, Default)]
pub(super) struct Hunk {
    /// The first line it covers in the old file. None when the diff has no line numbers.
    pub at: Option<u32>,
    pub lines: Vec<(Kind, String)>,
}

#[derive(Debug, Default)]
pub(super) struct Patch {
    pub hunks: Vec<Hunk>,
    created: bool,
    deleted: bool,
}

/// Reads one file's diff, with or without headers. The counts in `@@` are not trusted, only its start.
pub(super) fn parse(text: &str) -> Patch {
    let mut patch = Patch::default();
    let headed = text.lines().any(|line| line.starts_with("@@"));
    if !headed {
        patch.hunks.push(Hunk::default());
    }
    let (mut old_left, mut new_left) = (0u32, 0u32);
    let mut lines = text.lines().map(|line| line.trim_end_matches('\r')).peekable();
    while let Some(raw) = lines.next() {
        if raw.starts_with("@@") {
            let range = header(raw);
            (old_left, new_left) = range.map_or((0, 0), |(_, old, _, new)| (old, new));
            patch.created |= range.is_some_and(|(at, old, _, _)| at == 0 && old == 0);
            let at = range.map(|(at, old, _, _)| (at + u32::from(old == 0)).max(1));
            patch.hunks.push(Hunk { at, lines: Vec::new() });
            continue;
        }
        let inside = old_left > 0 || new_left > 0;
        let started = patch.hunks.last().is_some_and(|hunk| !hunk.lines.is_empty());
        // A dropped line can begin with dashes too, so a header only counts between pieces.
        if !inside && raw.starts_with("--- ") && lines.peek().is_some_and(|next| next.starts_with("+++ ")) {
            if started {
                break;
            }
            patch.created |= raw[4..].trim_start().starts_with("/dev/null");
            patch.deleted |= lines.next().is_some_and(|next| next[4..].trim_start().starts_with("/dev/null"));
            continue;
        }
        let Some(hunk) = patch.hunks.last_mut() else { continue };
        let (kind, text) = match raw.as_bytes().first() {
            Some(b'+') => (Kind::Add, &raw[1..]),
            Some(b'-') => (Kind::Delete, &raw[1..]),
            Some(b' ') => (Kind::Same, &raw[1..]),
            // Some tools drop the space in front of an empty line.
            None if lines.peek().is_some_and(|next| next.starts_with([' ', '+', '-']) || next.is_empty()) => {
                (Kind::Same, raw)
            }
            _ => continue,
        };
        old_left = old_left.saturating_sub(u32::from(kind != Kind::Add));
        new_left = new_left.saturating_sub(u32::from(kind != Kind::Delete));
        hunk.lines.push((kind, text.to_owned()));
    }
    patch.hunks.retain(|hunk| !hunk.lines.is_empty());
    patch
}

/// `@@ -a,b +c,d @@` as (a, b, c, d).
fn header(line: &str) -> Option<(u32, u32, u32, u32)> {
    let ranges = line.strip_prefix("@@ -")?.split(" @@").next()?;
    let (old, new) = ranges.split_once(" +")?;
    let pair = |range: &str| {
        let (start, len) = range.trim().split_once(',').unwrap_or((range.trim(), "1"));
        Some((start.parse::<u32>().ok()?, len.parse::<u32>().ok()?))
    };
    let (old, new) = (pair(old)?, pair(new)?);
    // No file is that long, and the sums made with these numbers have to fit.
    if [old.0, old.1, new.0, new.1].into_iter().any(|number| number > u32::MAX / 8) {
        return None;
    }
    Some((old.0, old.1, new.0, new.1))
}

#[derive(Clone, Debug)]
struct Slot {
    /// Its line number now. A line that is gone holds the number of the line after it.
    number: u32,
    text: String,
    state: State,
}

impl Slot {
    fn here(&self) -> bool {
        !matches!(self.state, State::Gone(_))
    }
}

/// A file while its edits are replayed: only the lines the diffs showed, in order.
#[derive(Default)]
struct File {
    story: Story,
    slots: Vec<Slot>,
    /// Edits whose place in the file could not be worked out.
    loose: Vec<Vec<Slot>>,
}

/// Same text, ignoring the space around it: servers and models are careless with it.
fn same(a: &str, b: &str) -> bool {
    a.trim() == b.trim()
}

/// Enough of a line to recognise it by. Braces and blank lines are everywhere.
fn telling(text: &str) -> bool {
    text.chars().filter(|c| c.is_alphanumeric()).count() >= 6
}

impl File {
    fn new(path: &str) -> Self {
        Self { story: Story { path: path.to_owned(), ..Default::default() }, ..Default::default() }
    }

    fn apply(&mut self, patch: &Patch, edit: usize) {
        if patch.created {
            self.clear(edit);
            if self.story.edits.len() == 1 || self.story.fate == Fate::Deleted {
                self.story.fate = Fate::New;
            }
        }
        // How much longer the file got from the pieces before.
        let mut grown = 0i64;
        for hunk in &patch.hunks {
            let old: Vec<&str> =
                hunk.lines.iter().filter(|(kind, _)| *kind != Kind::Add).map(|(_, text)| text.as_str()).collect();
            let added = hunk.lines.iter().filter(|(kind, _)| *kind != Kind::Delete).count();
            let Some(at) = hunk.at else {
                self.unplaced(hunk, &old, edit);
                continue;
            };
            let at = u32::try_from(i64::from(at) + grown).unwrap_or(1).max(1);
            let doubt = self.fit(at, &old);
            self.splice(at, &hunk.lines, edit, doubt);
            grown += added as i64 - old.len() as i64;
        }
        self.join_moved(edit);
        if patch.deleted {
            self.clear(edit);
            self.story.fate = Fate::Deleted;
        } else if self.story.fate == Fate::Deleted {
            self.story.fate = Fate::Changed;
        }
    }

    /// A diff without line numbers: find its old text, or keep it apart.
    fn unplaced(&mut self, hunk: &Hunk, old: &[&str], edit: usize) {
        let new: Vec<&str> =
            hunk.lines.iter().filter(|(kind, _)| *kind != Kind::Delete).map(|(_, text)| text.as_str()).collect();
        let lines = diff(old, &new);
        if let Some(at) = self.find(old, None).filter(|_| old.iter().any(|text| telling(text))) {
            return self.splice(at, &lines, edit, false);
        }
        let mut apart = File { story: std::mem::take(&mut self.story), ..Default::default() };
        apart.splice(1, &lines, edit, true);
        self.story = apart.story;
        self.loose.push(apart.slots);
    }

    /// The whole file written again, without a diff.
    fn replace(&mut self, patch: &str, edit: usize) {
        let new: Vec<&str> = patch.lines().map(|line| line.strip_prefix('+').unwrap_or(line)).collect();
        self.loose.clear();
        self.story.blind += 1;
        let mut number = 1;
        for slot in &mut self.slots {
            slot.number = number;
            number += u32::from(slot.here());
        }
        let old: Vec<String> = self.slots.iter().filter(|slot| slot.here()).map(|slot| slot.text.clone()).collect();
        let old: Vec<&str> = old.iter().map(String::as_str).collect();
        self.splice(1, &diff(&old, &new), edit, false);
        self.join_moved(edit);
    }

    /// Everything still there is taken out by `edit`.
    fn clear(&mut self, edit: usize) {
        self.slots.extend(std::mem::take(&mut self.loose).into_iter().flatten());
        self.slots.retain(|slot| slot.state != State::Same);
        for slot in &mut self.slots {
            if let State::Written(trace) = slot.state {
                self.story.traces[trace].removed = Some(edit);
                slot.state = State::Gone(trace);
            }
            slot.number = 1;
        }
    }

    /// How many of `old` are known to stand at `at`, and how many known lines differ.
    fn compare(&self, at: u32, old: &[&str]) -> (usize, usize) {
        let from = self.slots.partition_point(|slot| slot.number < at);
        let mut result = (0, 0);
        for slot in self.slots[from..].iter().take_while(|slot| ((slot.number - at) as usize) < old.len()) {
            if !slot.here() {
                continue;
            }
            let text = old[(slot.number - at) as usize];
            if !same(text, &slot.text) {
                result.1 += 1;
            } else if telling(text) {
                result.0 += 1;
            }
        }
        result
    }

    /// Where `old` stands among the known lines without anything against it, nearest to `near`.
    fn find(&self, old: &[&str], near: Option<u32>) -> Option<u32> {
        let wanted = old.iter().filter(|text| telling(text)).count();
        if wanted == 0 {
            return None;
        }
        let mut tried = HashSet::new();
        let mut best: Option<(usize, u32, u32)> = None;
        for slot in self.slots.iter().filter(|slot| slot.here() && telling(&slot.text)) {
            for (ix, _) in old.iter().enumerate().filter(|(_, text)| same(text, &slot.text)) {
                let Some(at) = slot.number.checked_sub(ix as u32).filter(|at| *at > 0) else { continue };
                if !tried.insert(at) {
                    continue;
                }
                let (matches, against) = self.compare(at, old);
                let enough = matches >= 2 || matches == wanted;
                if against > 0 || !enough {
                    continue;
                }
                let far = near.map_or(at, |near| near.abs_diff(at));
                if best.is_none_or(|(most, least, _)| matches > most || (matches == most && far < least)) {
                    best = Some((matches, far, at));
                }
            }
        }
        best.map(|best| best.2)
    }

    /// Makes the known lines agree with a diff that says `old` starts at `at`. The diff was made from
    /// the real file, so when they differ something outside the record moved the lines.
    /// Returns whether a contradiction is left.
    fn fit(&mut self, at: u32, old: &[&str]) -> bool {
        let (matches, against) = self.compare(at, old);
        if against == 0 && (matches > 0 || old.is_empty()) {
            return false;
        }
        let Some(from) = self.find(old, Some(at)).filter(|from| *from != at) else { return against > 0 };
        let shift = i64::from(at) - i64::from(from);
        // The lines joined to the match moved with it, and so did all below.
        let mut first = self.slots.partition_point(|slot| slot.number < from);
        while first > 0 && self.slots[first - 1].number + 1 >= self.slots.get(first).map_or(from, |slot| slot.number) {
            first -= 1;
        }
        for slot in &mut self.slots[first..] {
            slot.number = u32::try_from(i64::from(slot.number) + shift).unwrap_or(0);
        }
        // Two lines cannot share a number, and the diff is right about the lower one.
        let mut next = u32::MAX;
        for slot in self.slots.iter_mut().rev() {
            let clash = slot.here() && (slot.number == 0 || slot.number >= next);
            slot.number = slot.number.clamp(1, next);
            if !clash {
                next = slot.number;
            } else if let State::Written(trace) = slot.state {
                self.story.traces[trace].lost = true;
                slot.state = State::Gone(trace);
            } else {
                slot.number = 0;
            }
        }
        self.slots.retain(|slot| slot.number > 0);
        false
    }

    /// Puts a piece of a diff at `at` and keeps the history of every line it covers.
    fn splice(&mut self, at: u32, lines: &[(Kind, String)], edit: usize, doubt: bool) {
        let covered = lines.iter().filter(|(kind, _)| *kind != Kind::Add).count() as u32;
        let slots = std::mem::take(&mut self.slots);
        let mut rest = slots.into_iter().peekable();
        let mut out: Vec<Slot> = Vec::with_capacity(rest.len() + lines.len());
        while let Some(slot) = rest.next_if(|slot| slot.number < at || (!slot.here() && slot.number == at)) {
            out.push(slot);
        }
        let (mut old, mut new, mut ix) = (at, at, 0);
        while ix < lines.len() {
            if lines[ix].0 == Kind::Same {
                let slot = self.take(&mut rest, &mut out, old, new, &lines[ix].1);
                let state = slot.unwrap_or(State::Same);
                out.push(Slot { number: new, text: lines[ix].1.clone(), state });
                (old, new, ix) = (old + 1, new + 1, ix + 1);
                continue;
            }
            let end = lines[ix..].iter().position(|(kind, _)| *kind == Kind::Same).map_or(lines.len(), |len| ix + len);
            let block = &lines[ix..end];
            let texts = |wanted: Kind| -> Vec<&str> {
                block.iter().filter(|(kind, _)| *kind == wanted).map(|(_, text)| text.as_str()).collect()
            };
            let (dropped, added) = (texts(Kind::Delete), texts(Kind::Add));
            let mut before: Vec<Option<State>> = Vec::with_capacity(dropped.len());
            for text in &dropped {
                before.push(self.take(&mut rest, &mut out, old, new, text));
                old += 1;
            }
            let mut next = 0;
            for (ix, from) in pair(&dropped, &added).into_iter().enumerate() {
                if let Some(from) = from {
                    while next < from {
                        out.push(self.drop_line(dropped[next], before[next], new, edit));
                        next += 1;
                    }
                    next = from + 1;
                }
                let text = added[ix].to_owned();
                let how = if from.is_some() { How::Rewrote } else { How::Added };
                let version = Version { edit, text: text.clone(), how, doubt: doubt && from.is_some() };
                let trace = match from.and_then(|from| before[from]) {
                    Some(State::Written(trace)) => trace,
                    _ => {
                        let original = from.map(|from| dropped[from].to_owned());
                        self.story.traces.push(Trace { original, ..Default::default() });
                        self.story.traces.len() - 1
                    }
                };
                self.story.traces[trace].versions.push(version);
                out.push(Slot { number: new, text, state: State::Written(trace) });
                new += 1;
            }
            for ix in next..dropped.len() {
                out.push(self.drop_line(dropped[ix], before[ix], new, edit));
            }
            ix = end;
        }
        debug_assert_eq!(old, at + covered);
        out.extend(rest.map(|slot| Slot { number: (slot.number + new).saturating_sub(old), ..slot }));
        self.slots = out;
    }

    /// Takes the known line at `number` out of `rest`. Lines already gone keep their place.
    fn take(
        &mut self,
        rest: &mut std::iter::Peekable<std::vec::IntoIter<Slot>>,
        out: &mut Vec<Slot>,
        number: u32,
        now: u32,
        text: &str,
    ) -> Option<State> {
        while let Some(slot) = rest.next_if(|slot| !slot.here() && slot.number <= number) {
            out.push(Slot { number: now, ..slot });
        }
        let found = rest.next_if(|slot| slot.here() && slot.number == number);
        if let Some(slot) = found {
            if same(&slot.text, text) {
                return Some(slot.state);
            }
            if let State::Written(trace) = slot.state {
                self.story.traces[trace].lost = true;
                out.push(Slot { number: now, state: State::Gone(trace), ..slot });
            }
        }
        if !telling(text) {
            return None;
        }
        // Perhaps an edit wrote it whose place was not known until now.
        for block in &mut self.loose {
            if let Some(ix) = block.iter().position(|slot| slot.here() && same(&slot.text, text)) {
                return Some(block.remove(ix).state);
            }
        }
        None
    }

    fn drop_line(&mut self, text: &str, before: Option<State>, number: u32, edit: usize) -> Slot {
        let trace = match before {
            Some(State::Written(trace)) => trace,
            _ => {
                self.story.traces.push(Trace { original: Some(text.to_owned()), ..Default::default() });
                self.story.traces.len() - 1
            }
        };
        self.story.traces[trace].removed = Some(edit);
        Slot { number, text: text.to_owned(), state: State::Gone(trace) }
    }

    /// A line that came in with the text of one that went out is the same line, moved or put back.
    fn join_moved(&mut self, edit: usize) {
        let mut fresh: Vec<(usize, usize, String)> = Vec::new();
        for (ix, slot) in self.slots.iter().enumerate() {
            let State::Written(trace) = slot.state else { continue };
            let known = &self.story.traces[trace];
            let new = known.original.is_none() && known.versions.len() == 1 && known.versions[0].edit == edit;
            if new && telling(&slot.text) {
                fresh.push((ix, trace, slot.text.trim().to_owned()));
            }
        }
        if fresh.is_empty() {
            return;
        }
        let mut gone: HashMap<&str, Vec<usize>> =
            fresh.iter().map(|(_, _, text)| (text.as_str(), Vec::new())).collect();
        for (ix, slot) in self.slots.iter().enumerate().filter(|(_, slot)| !slot.here()) {
            if let Some(places) = gone.get_mut(slot.text.trim()) {
                places.push(ix);
            }
        }
        let mut joined = HashSet::new();
        for (ix, fresh, text) in &fresh {
            let (ix, fresh) = (*ix, *fresh);
            // The latest to go is the likeliest to come back.
            let Some(from) = gone.get_mut(text.as_str()).and_then(Vec::pop) else { continue };
            let State::Gone(old) = self.slots[from].state else { continue };
            let mut version = self.story.traces[fresh].versions[0].clone();
            let trace = &mut self.story.traces[old];
            version.how = if trace.removed == Some(edit) { How::Moved } else { How::Restored };
            version.doubt |= trace.lost;
            trace.removed = None;
            trace.lost = false;
            trace.versions.push(version);
            self.slots[ix].state = State::Written(old);
            joined.insert(from);
        }
        if joined.is_empty() {
            return;
        }
        let mut ix = 0;
        self.slots.retain(|_| {
            ix += 1;
            !joined.contains(&(ix - 1))
        });
    }

    fn finish(mut self) -> Story {
        /// Known surroundings shown on each side of a change.
        const NEAR: usize = 3;
        let mut rows = Vec::new();
        let mut from = 0;
        while from < self.slots.len() {
            // Lines that follow each other in the file, gone ones included.
            let run = 1 + self.slots[from..].windows(2).take_while(|pair| pair[1].number <= pair[0].number + 1).count();
            let slots = &self.slots[from..from + run];
            from += run;
            let mut shown = vec![false; slots.len()];
            for (ix, slot) in slots.iter().enumerate() {
                if slot.state != State::Same {
                    let (first, last) = (ix.saturating_sub(NEAR), (ix + NEAR + 1).min(slots.len()));
                    shown[first..last].iter_mut().for_each(|shown| *shown = true);
                }
            }
            let mut ix = 0;
            while ix < slots.len() {
                if !shown[ix] {
                    ix += 1;
                    continue;
                }
                let len = shown[ix..].iter().take_while(|shown| **shown).count();
                let region = &slots[ix..ix + len];
                let mut numbers = region.iter().filter(|slot| slot.here()).map(|slot| slot.number);
                let first = numbers.next().unwrap_or(region[0].number);
                rows.push(Row::Region(Some((first, numbers.next_back().unwrap_or(first)))));
                rows.extend(region.iter().map(|slot| slot.row(true)));
                ix += len;
            }
        }
        for block in self.loose.iter().filter(|block| block.iter().any(|slot| slot.state != State::Same)) {
            rows.push(Row::Region(None));
            rows.extend(block.iter().map(|slot| slot.row(false)));
        }
        let count = |test: &dyn Fn(State) -> bool| {
            rows.iter().filter(|row| matches!(row, Row::Line { state, .. } if test(*state))).count()
        };
        let traces = &self.story.traces;
        let written = count(&|state| matches!(state, State::Written(_)));
        let rewritten = count(&|state| matches!(state, State::Written(ix) if traces[ix].versions.len() > 1));
        let gone = count(&|state| matches!(state, State::Gone(_)));
        (self.story.written, self.story.rewritten, self.story.gone) = (written, rewritten, gone);
        self.story.rows = rows;
        self.story
    }
}

impl Slot {
    fn row(&self, placed: bool) -> Row {
        Row::Line { number: (placed && self.here()).then_some(self.number), text: self.text.clone(), state: self.state }
    }
}

/// Work beyond this many comparisons is not worth a nicer pairing.
const EFFORT: usize = 250_000;

/// For each added line, the dropped line it replaced. Keeps the order of both.
fn pair(dropped: &[&str], added: &[&str]) -> Vec<Option<usize>> {
    let (rows, cols) = (dropped.len(), added.len());
    if rows == cols && rows * cols > EFFORT || rows == 1 && cols == 1 {
        return (0..cols).map(Some).collect();
    }
    let mut pairs = vec![None; cols];
    if rows == 0 || cols == 0 || rows * cols > EFFORT {
        return pairs;
    }
    let (old, new): (Vec<_>, Vec<_>) =
        (dropped.iter().map(|text| words(text)).collect(), added.iter().map(|text| words(text)).collect());
    let like = |row: usize, col: usize| {
        let score = alike(&old[row], &new[col]);
        if score >= 0.4 { score } else { 0.0 }
    };
    let scores: Vec<f32> = (0..rows * cols).map(|ix| like(ix / cols, ix % cols)).collect();
    // The best total likeness of everything from (row, col) on.
    let mut best = vec![0.0f32; (rows + 1) * (cols + 1)];
    let at = |row: usize, col: usize| row * (cols + 1) + col;
    for row in (0..rows).rev() {
        for col in (0..cols).rev() {
            let score = scores[row * cols + col];
            let both = if score > 0.0 { score + best[at(row + 1, col + 1)] } else { 0.0 };
            best[at(row, col)] = both.max(best[at(row + 1, col)]).max(best[at(row, col + 1)]);
        }
    }
    let (mut row, mut col) = (0, 0);
    while row < rows && col < cols {
        let score = scores[row * cols + col];
        let here = best[at(row, col)];
        if score > 0.0 && here == score + best[at(row + 1, col + 1)] {
            pairs[col] = Some(row);
            (row, col) = (row + 1, col + 1);
        } else if here == best[at(row + 1, col)] {
            row += 1;
        } else {
            col += 1;
        }
    }
    // Between two sure pairs, equally many lines out and in stand for each other.
    let (mut col, mut row) = (0, 0);
    while col <= cols {
        let next = (col..cols).find(|ix| pairs[*ix].is_some()).unwrap_or(cols);
        let until = pairs.get(next).copied().flatten().unwrap_or(rows);
        if next - col == until - row {
            (0..next - col).for_each(|ix| pairs[col + ix] = Some(row + ix));
        }
        (col, row) = (next + 1, until + 1);
    }
    pairs
}

fn words(text: &str) -> Vec<&str> {
    let mut words: Vec<&str> =
        text.split(|c: char| !c.is_alphanumeric() && c != '_').filter(|word| !word.is_empty()).collect();
    words.sort_unstable();
    words
}

/// Share of words two lines have in common, 0 to 1.
fn alike(a: &[&str], b: &[&str]) -> f32 {
    let (mut left, mut right, mut both) = (0, 0, 0);
    while left < a.len() && right < b.len() {
        match a[left].cmp(b[right]) {
            std::cmp::Ordering::Less => left += 1,
            std::cmp::Ordering::Greater => right += 1,
            std::cmp::Ordering::Equal => (left, right, both) = (left + 1, right + 1, both + 1),
        }
    }
    let total = a.len() + b.len();
    if total == 0 { 0.0 } else { 2.0 * both as f32 / total as f32 }
}

/// The lines of `new` as a diff against `old`.
fn diff(old: &[&str], new: &[&str]) -> Vec<(Kind, String)> {
    let start = old.iter().zip(new).take_while(|(a, b)| same(a, b)).count();
    let end = old[start..].iter().rev().zip(new[start..].iter().rev()).take_while(|(a, b)| same(a, b)).count();
    let (left, right) = (&old[start..old.len() - end], &new[start..new.len() - end]);
    let mut lines: Vec<(Kind, String)> = new[..start].iter().map(|text| (Kind::Same, (*text).to_owned())).collect();
    if left.len() * right.len() <= EFFORT * 8 {
        let width = right.len() + 1;
        let mut best = vec![0u32; (left.len() + 1) * width];
        for row in (0..left.len()).rev() {
            for col in (0..right.len()).rev() {
                best[row * width + col] = if same(left[row], right[col]) {
                    1 + best[(row + 1) * width + col + 1]
                } else {
                    best[(row + 1) * width + col].max(best[row * width + col + 1])
                };
            }
        }
        let (mut row, mut col) = (0, 0);
        while row < left.len() || col < right.len() {
            if row < left.len() && col < right.len() && same(left[row], right[col]) {
                lines.push((Kind::Same, right[col].to_owned()));
                (row, col) = (row + 1, col + 1);
            } else if col == right.len()
                || row < left.len() && best[(row + 1) * width + col] >= best[row * width + col + 1]
            {
                lines.push((Kind::Delete, left[row].to_owned()));
                row += 1;
            } else {
                lines.push((Kind::Add, right[col].to_owned()));
                col += 1;
            }
        }
    } else {
        lines.extend(left.iter().map(|text| (Kind::Delete, (*text).to_owned())));
        lines.extend(right.iter().map(|text| (Kind::Add, (*text).to_owned())));
    }
    lines.extend(new[new.len() - end..].iter().map(|text| (Kind::Same, (*text).to_owned())));
    lines
}
