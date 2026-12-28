//! What happened between two moments, in plain sentences with the most important first.

use std::collections::{BTreeMap, BTreeSet};

use serde_json::Value;

use super::{Waits, passed};
use crate::model::{Id, MessageBody, Millis, Outcome, Part, StructuredError, ToolKind, ToolState};
use crate::store::{Session, Store};

const MINUTE: Millis = 60_000.0;
/// Shorter pauses are normal and not worth a sentence.
const GAP: Millis = 2.0 * MINUTE;
/// A single command that runs longer than this may hang.
const SLOW: Millis = 5.0 * MINUTE;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Span {
    pub from: Millis,
    pub to: Millis,
}

impl Span {
    pub fn length(self) -> Millis {
        (self.to - self.from).max(0.0)
    }

    fn cut(self, from: Millis, to: Millis) -> Option<Self> {
        let cut = Self { from: from.max(self.from), to: to.min(self.to) };
        (cut.to > cut.from).then_some(cut)
    }

    fn holds(self, at: Millis) -> bool {
        at >= self.from && at <= self.to
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Working,
    /// An agent asked for something and had to wait.
    Waiting,
    /// The last run ended well and nothing new was asked.
    Idle,
    /// The last run failed and nobody picked it up.
    Failed,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Segment {
    pub span: Span,
    pub kind: Kind,
}

/// One session's ribbon. Time before the session existed has no segment.
#[derive(Clone, Debug, PartialEq)]
pub struct Lane {
    pub session: Id,
    pub title: String,
    pub child: bool,
    pub segments: Vec<Segment>,
    /// Time spent waiting for the user inside the span.
    pub waited: Millis,
}

/// Sorted by how much it matters.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Topic {
    Waits,
    Failed,
    Red,
    Green,
    Finished,
    Stopped,
    Working,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Line {
    pub topic: Topic,
    pub session: Id,
    pub text: String,
    pub detail: Option<String>,
    pub at: Millis,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Touched {
    pub path: String,
    pub added: u32,
    pub removed: u32,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Folder {
    pub project: String,
    pub path: String,
    pub files: Vec<Touched>,
}

/// The longest time in which no agent worked, and why.
#[derive(Clone, Debug, PartialEq)]
pub struct Gap {
    pub span: Span,
    pub text: String,
    /// The session that held everything up, when there is one.
    pub cause: Option<Id>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Report {
    pub span: Span,
    pub headline: String,
    pub lines: Vec<Line>,
    pub lanes: Vec<Lane>,
    pub gap: Option<Gap>,
    /// One sentence about all waits together, and the session that waited longest.
    pub lost: Option<(String, Id)>,
    pub folders: Vec<Folder>,
    pub files: usize,
    pub spent: f64,
    /// Sessions active in the span whose steps are not here, or only in part.
    pub partial: usize,
}

/// "45s", "14m", "1h 30m".
pub fn length(ms: Millis) -> String {
    let seconds = (ms / 1000.0).max(0.0).round() as u64;
    match seconds {
        0..60 => format!("{seconds}s"),
        60..3600 => format!("{}m", seconds / 60),
        _ if seconds / 60 % 60 == 0 => format!("{}h", seconds / 3600),
        _ => format!("{}h {:02}m", seconds / 3600, seconds / 60 % 60),
    }
}

/// `clock` turns a moment into the user's time of day.
pub fn report(store: &Store, waits: &Waits, span: Span, clock: &dyn Fn(Millis) -> String) -> Report {
    let mut stories: Vec<Story> =
        store.sessions.values().filter_map(|session| Story::read(store, waits, session, span)).collect();
    let mut lines: Vec<Line> = Vec::new();
    for story in &stories {
        story.tell(waits, span, clock, &mut lines);
    }
    checks(store, span, clock, &stories, &mut lines);
    lines.sort_by(|a, b| a.topic.cmp(&b.topic).then(b.at.total_cmp(&a.at)));

    // A lead comes before its subagents, and the family with the newest news comes first.
    let newest = |story: &Story| story.segments.last().map_or(0.0, |segment| segment.span.to);
    let started = |id: &Id| stories.iter().find(|story| story.id == *id).map(|story| (story.start, newest(story)));
    let mut keys: Vec<(Millis, Millis, Id, bool, Millis)> = stories
        .iter()
        .map(|story| {
            let root = store.root_of(&story.id).map_or_else(|| story.id.clone(), |root| root.info.id.clone());
            let (start, end) = started(&root).unwrap_or((story.start, newest(story)));
            (-end, start, root, story.child, story.start)
        })
        .collect();
    let mut order: Vec<usize> = (0..stories.len()).collect();
    order.sort_by(|&a, &b| {
        let (a, b) = (&keys[a], &keys[b]);
        a.0.total_cmp(&b.0)
            .then(a.1.total_cmp(&b.1))
            .then_with(|| a.2.cmp(&b.2))
            .then(a.3.cmp(&b.3))
            .then(a.4.total_cmp(&b.4))
    });
    keys.clear();
    let partial = stories.iter().filter(|story| story.partial).count();
    let gap = gap(&stories, span, clock);
    let lost = lost(&stories, span);
    let (folders, files, spent) = changes(store, span);
    let mut lanes: Vec<Option<Lane>> = stories
        .drain(..)
        .map(|story| {
            Some(Lane {
                waited: story.waited(),
                session: story.id,
                title: story.title,
                child: story.child,
                segments: story.segments,
            })
        })
        .collect();
    let lanes = order.into_iter().filter_map(|ix| lanes[ix].take()).collect();
    Report { headline: headline(&lines), span, lines, lanes, gap, lost, folders, files, spent, partial }
}

/// What one session did in the span.
struct Story {
    id: Id,
    title: String,
    /// The title with its lead's, for sentences read on their own.
    name: String,
    child: bool,
    start: Millis,
    segments: Vec<Segment>,
    /// How the last run in the span ended. None while it still runs.
    end: Option<(Outcome, Millis, Option<StructuredError>)>,
    said: Option<String>,
    /// A command that has been running for long.
    slow: Option<(String, Millis)>,
    partial: bool,
}

impl Story {
    fn read(store: &Store, waits: &Waits, session: &Session, span: Span) -> Option<Self> {
        let info = &session.info;
        if info.time.created > span.to {
            return None;
        }
        let transcript = store.transcript(&info.id).filter(|known| !known.messages.is_empty());
        let messages = transcript.map(|known| known.messages.as_slice()).unwrap_or_default();
        // Runs in order: when each began, when it ended and how.
        let mut runs: Vec<(Millis, Option<(Outcome, Millis, Option<StructuredError>)>)> = Vec::new();
        let (mut said, mut slow, mut last) = (None, None, info.time.created);
        for message in messages.iter().filter(|message| message.time.created <= span.to) {
            let at = message.time.created;
            last = message.time.completed.unwrap_or(at).max(last);
            match &message.body {
                MessageBody::Idle { outcome, error } => {
                    if let Some((_, end @ None)) = runs.last_mut() {
                        *end = Some((outcome.unwrap_or(Outcome::Succeeded), at, error.clone()));
                    }
                }
                MessageBody::User { .. } | MessageBody::Synthetic { .. } | MessageBody::Assistant(_) => {
                    if runs.last().is_none_or(|(_, end)| end.is_some()) {
                        runs.push((at, None));
                    }
                    let MessageBody::Assistant(assistant) = &message.body else { continue };
                    for part in &assistant.content {
                        match part {
                            Part::Text { text } if !text.trim().is_empty() => said = Some(sentence(text)),
                            Part::Tool(part) if part.state.is_live() && ToolKind::of(&part.name) == ToolKind::Shell => {
                                let command = part.state.input().and_then(|input| input.get("command")?.as_str());
                                slow = command.map(|command| (command.to_owned(), part.time.ran.unwrap_or(at)));
                            }
                            _ => {}
                        }
                    }
                }
                _ => {}
            }
        }
        if messages.is_empty()
            && let Some(busy) = info.time.busy
        {
            let ended = info.time.idle.filter(|idle| *idle >= busy);
            runs.push((busy, ended.zip(info.outcome).map(|(at, outcome)| (outcome, at, None))));
        }
        let live = session.run.is_live();
        let mut segments = Vec::new();
        for (ix, (from, end)) in runs.iter().enumerate() {
            let until = match end {
                Some((_, at, _)) => *at,
                None if live => span.to,
                // The run was cut off without a record of its end.
                None => last.max(*from),
            };
            segments.extend(span.cut(*from, until).map(|span| Segment { span, kind: Kind::Working }));
            let next = runs.get(ix + 1).map_or(span.to, |(next, _)| *next);
            let kind = match end {
                Some((Outcome::Failed, ..)) => Kind::Failed,
                _ => Kind::Idle,
            };
            segments.extend(span.cut(until, next).map(|span| Segment { span, kind }));
        }
        let mine = || waits.0.iter().filter(|wait| wait.session == info.id);
        for wait in mine() {
            carve(&mut segments, wait.from, wait.to.unwrap_or(span.to));
        }
        let waiting = mine().any(|wait| wait.to.is_none() && span.holds(wait.from));
        let active = segments.iter().any(|segment| matches!(segment.kind, Kind::Working | Kind::Waiting));
        if !active && !waiting {
            return None;
        }
        let title = info.title.clone().unwrap_or_else(|| "Untitled session".into());
        let lead = info.parent.as_deref().and_then(|parent| store.session(parent)?.info.title.clone());
        let end = runs.pop().and_then(|(_, end)| end).filter(|(_, at, _)| span.holds(*at));
        Some(Self {
            id: info.id.clone(),
            name: lead.map_or_else(|| title.clone(), |lead| format!("{title}, part of {lead},")),
            title,
            child: info.parent.is_some(),
            start: info.time.created,
            segments,
            said: said.filter(|_| end.is_some()),
            slow: slow.filter(|(_, at)| live && !waiting && span.to - at >= SLOW),
            end,
            partial: transcript.is_none_or(|known| known.older.is_some() && messages[0].time.created > span.from),
        })
    }

    fn waited(&self) -> Millis {
        self.segments.iter().filter(|known| known.kind == Kind::Waiting).map(|known| known.span.length()).sum()
    }

    fn tell(&self, waits: &Waits, span: Span, clock: &dyn Fn(Millis) -> String, lines: &mut Vec<Line>) {
        let name = &self.name;
        let mut say = |topic, text, detail, at| {
            lines.push(Line { topic, session: self.id.clone(), text, detail, at });
        };
        let open = |wait: &&super::Wait| wait.session == self.id && wait.to.is_none() && wait.from <= span.to;
        let mut waiting = false;
        for wait in waits.0.iter().filter(open) {
            waiting = true;
            let (since, what) = (clock(wait.from), wait.what.lines().next().unwrap_or_default());
            let text = if wait.question {
                format!("{name} has a question for you since {since}.")
            } else {
                format!("{name} waits for your permission since {since}.")
            };
            say(Topic::Waits, text, (!what.is_empty()).then(|| what.to_owned()), wait.from);
        }
        match &self.end {
            Some((Outcome::Failed, at, error)) => {
                let why = error.as_ref().map(|error| error.message.clone()).filter(|why| !why.is_empty());
                say(Topic::Failed, format!("{name} failed at {}.", clock(*at)), why.or(self.said.clone()), *at);
            }
            Some((Outcome::Interrupted, at, _)) => {
                say(Topic::Stopped, format!("{name} was stopped at {}.", clock(*at)), self.said.clone(), *at);
            }
            Some((Outcome::Succeeded, at, _)) => {
                say(Topic::Finished, format!("{name} finished at {}.", clock(*at)), self.said.clone(), *at);
            }
            None if waiting => {}
            None => match &self.slow {
                Some((command, at)) => {
                    let text = format!("{name} has been on one command since {}.", clock(*at));
                    say(Topic::Working, text, Some(command.clone()), *at + span.length());
                }
                None if self
                    .segments
                    .last()
                    .is_some_and(|last| last.kind == Kind::Working && last.span.to >= span.to) =>
                {
                    say(Topic::Working, format!("{name} is still working."), None, self.start);
                }
                None => {}
            },
        }
    }
}

/// Turns the working time between two moments into waiting time.
fn carve(segments: &mut Vec<Segment>, from: Millis, to: Millis) {
    let mut next = Vec::with_capacity(segments.len() + 2);
    for segment in segments.drain(..) {
        let Some(cut) = segment.span.cut(from, to).filter(|_| segment.kind == Kind::Working) else {
            next.push(segment);
            continue;
        };
        for (span, kind) in [
            (Span { from: segment.span.from, to: cut.from }, Kind::Working),
            (cut, Kind::Waiting),
            (Span { from: cut.to, to: segment.span.to }, Kind::Working),
        ] {
            if span.length() > 0.0 {
                next.push(Segment { span, kind });
            }
        }
    }
    *segments = next;
}

fn gap(stories: &[Story], span: Span, clock: &dyn Fn(Millis) -> String) -> Option<Gap> {
    let of = |kind: Kind| {
        stories.iter().flat_map(move |story| {
            story.segments.iter().filter(move |known| known.kind == kind).map(move |known| (story, known.span))
        })
    };
    let mut working: Vec<Span> = of(Kind::Working).map(|(_, span)| span).collect();
    working.sort_by(|a, b| a.from.total_cmp(&b.from));
    working.push(Span { from: span.to, to: span.to });
    let (mut end, mut longest) = (span.from, Span { from: span.from, to: span.from });
    for work in working {
        if work.from - end > longest.length() {
            longest = Span { from: end, to: work.from };
        }
        end = end.max(work.to);
    }
    if longest.length() < GAP {
        return None;
    }
    let cause = |kind: Kind| {
        let mut shares: BTreeMap<&Id, (Millis, &Story)> = BTreeMap::new();
        for (story, part) in of(kind) {
            if let Some(cut) = longest.cut(part.from, part.to) {
                shares.entry(&story.id).or_insert((0.0, story)).0 += cut.length();
            }
        }
        shares.into_values().max_by(|a, b| a.0.total_cmp(&b.0)).map(|(_, story)| story)
    };
    let when = if longest.to >= span.to {
        format!("Nothing has run since {}", clock(longest.from))
    } else {
        format!("Nothing ran from {} to {}", clock(longest.from), clock(longest.to))
    };
    let (text, cause) = if let Some(story) = cause(Kind::Waiting) {
        (format!("{when} because {} waited for you.", story.name.trim_end_matches(',')), Some(story.id.clone()))
    } else if let Some(story) = cause(Kind::Failed) {
        (format!("{when}. {} had failed and no other agent had work.", story.name), Some(story.id.clone()))
    } else {
        (format!("{when}. No agent had work then."), None)
    };
    Some(Gap { span: longest, text, cause })
}

fn lost(stories: &[Story], span: Span) -> Option<(String, Id)> {
    let mut waited: Vec<(&Story, Millis)> =
        stories.iter().map(|story| (story, story.waited())).filter(|(_, waited)| *waited >= 1_000.0).collect();
    waited.sort_by(|a, b| b.1.total_cmp(&a.1));
    let (story, longest) = waited.first()?;
    let total: Millis = waited.iter().map(|(_, waited)| waited).sum();
    if total < (span.length() / 200.0).min(MINUTE) {
        return None;
    }
    let name = story.name.trim_end_matches(',');
    let text = match waited.len() {
        1 => format!("{name} waited {} for your answers.", length(*longest)),
        count => format!(
            "{count} sessions waited {} in all for your answers. The longest was {name} with {}.",
            length(total),
            length(*longest)
        ),
    };
    Some((text, story.id.clone()))
}

fn headline(lines: &[Line]) -> String {
    let sessions =
        |topic| lines.iter().filter(|line| line.topic == topic).map(|line| &line.session).collect::<BTreeSet<_>>();
    let (waits, failed) = (sessions(Topic::Waits).len(), sessions(Topic::Failed).len());
    let (finished, working) = (sessions(Topic::Finished).len(), sessions(Topic::Working).len());
    let mut parts: Vec<String> = Vec::new();
    if waits > 0 {
        parts.push(format!("{waits} {} for you", if waits == 1 { "waits" } else { "wait" }));
    }
    for (count, word) in [(failed, "failed"), (finished, "finished")] {
        if count > 0 {
            parts.push(format!("{count} {word}"));
        }
    }
    if working > 0 {
        parts.push(format!("{working} still {}", if working == 1 { "works" } else { "work" }));
    }
    let Some(last) = parts.pop() else { return "Nothing happened in this time.".into() };
    if parts.is_empty() { format!("{last}.") } else { format!("{} and {last}.", parts.join(", ")) }
}

/// Checks whose last result in the span differs from the result before it.
fn checks(store: &Store, span: Span, clock: &dyn Fn(Millis) -> String, stories: &[Story], lines: &mut Vec<Line>) {
    let mut runs: BTreeMap<(String, String), Vec<(Millis, bool, &Story)>> = BTreeMap::new();
    for story in stories {
        let folder =
            store.session(&story.id).map(|session| session.info.location.directory.clone()).unwrap_or_default();
        for part in super::tools(store, &story.id) {
            let Some(name) = check_name(&part.name, part.state.input()) else { continue };
            let (Some(at), Some(passed)) = (part.time.completed, passed(&part.state)) else { continue };
            if at <= span.to {
                runs.entry((folder.clone(), name)).or_default().push((at, passed, story));
            }
        }
    }
    for ((_, name), mut runs) in runs {
        runs.sort_by(|a, b| a.0.total_cmp(&b.0));
        let before = runs.iter().rposition(|(at, ..)| *at < span.from).unwrap_or(0);
        let (first, Some(&(at, passed, story))) = (runs[before], runs.last()) else { continue };
        if first.1 == passed || at < span.from {
            continue;
        }
        let (topic, text) = if passed {
            (Topic::Green, format!("A check went from red to green at {}.", clock(at)))
        } else {
            (Topic::Red, format!("A check went from green to red at {}.", clock(at)))
        };
        let detail = Some(format!("{name}, in {}", story.title));
        lines.push(Line { topic, session: story.id.clone(), text, detail, at });
    }
}

fn check_name(tool: &str, input: Option<&Value>) -> Option<String> {
    let text = |key: &str| input?.get(key)?.as_str().map(str::to_owned);
    match ToolKind::of(tool) {
        ToolKind::Verify => Some(text("command").or_else(|| text("kind")).unwrap_or_else(|| tool.to_owned())),
        ToolKind::Shell => text("command").filter(|command| {
            command.split(|letter: char| !letter.is_ascii_alphanumeric()).any(|word| {
                matches!(
                    word,
                    "test"
                        | "tests"
                        | "typecheck"
                        | "tsc"
                        | "lint"
                        | "clippy"
                        | "check"
                        | "build"
                        | "vitest"
                        | "jest"
                        | "pytest"
                        | "mypy"
                        | "ruff"
                        | "eslint"
                )
            })
        }),
        _ => None,
    }
}

/// Files edited in the span by folder, how many there are, and what the steps in the span cost.
fn changes(store: &Store, span: Span) -> (Vec<Folder>, usize, f64) {
    let mut files: BTreeMap<(String, String, String), (u32, u32)> = BTreeMap::new();
    let mut spent = 0.0;
    for session in store.sessions.values() {
        let directory = &session.info.location.directory;
        let project = store
            .projects
            .iter()
            .find(|project| project.id == session.info.project)
            .map_or_else(|| name_of(directory).to_owned(), |project| project.label().to_owned());
        let mut touch = |path: &str, added: u32, removed: u32| {
            let path = relative(path, directory);
            let (folder, name) = path.rsplit_once('/').unwrap_or(("", &path));
            let entry = files.entry((project.clone(), folder.to_owned(), name.to_owned())).or_default();
            *entry = (entry.0 + added, entry.1 + removed);
        };
        let messages = store.transcript(&session.info.id).map(|known| known.messages.as_slice()).unwrap_or_default();
        for message in messages {
            let MessageBody::Assistant(assistant) = &message.body else { continue };
            if message.time.completed.is_some_and(|at| span.holds(at)) {
                spent += assistant.cost.unwrap_or_default();
                for path in assistant.snapshot.iter().flat_map(|snapshot| &snapshot.files) {
                    touch(path, 0, 0);
                }
            }
            for part in &assistant.content {
                let Part::Tool(part) = part else { continue };
                let ToolState::Completed { input, metadata, .. } = &part.state else { continue };
                if ToolKind::of(&part.name) != ToolKind::Edit || !part.time.completed.is_some_and(|at| span.holds(at)) {
                    continue;
                }
                let count =
                    |value: &Value, key: &str| value.get(key).and_then(Value::as_u64).unwrap_or_default() as u32;
                let path = |value: &Value| {
                    ["file", "path", "filePath"].iter().find_map(|key| value.get(key)?.as_str().map(str::to_owned))
                };
                match metadata.get("files").and_then(Value::as_array).filter(|files| !files.is_empty()) {
                    Some(files) => files.iter().for_each(|file| {
                        if let Some(path) = path(file) {
                            touch(&path, count(file, "additions"), count(file, "deletions"));
                        }
                    }),
                    None => {
                        if let Some(path) = path(metadata).or_else(|| path(input)) {
                            touch(&path, count(metadata, "additions"), count(metadata, "deletions"));
                        }
                    }
                }
            }
        }
    }
    let total = files.len();
    let mut folders: Vec<Folder> = Vec::new();
    for ((project, path, name), (added, removed)) in files {
        let file = Touched { path: name, added, removed };
        match folders.last_mut().filter(|known| known.project == project && known.path == path) {
            Some(known) => known.files.push(file),
            None => folders.push(Folder { project, path, files: vec![file] }),
        }
    }
    folders.sort_by(|a, b| a.project.cmp(&b.project).then(b.files.len().cmp(&a.files.len())));
    (folders, total, spent)
}

fn name_of(path: &str) -> &str {
    path.rsplit(['/', '\\']).find(|part| !part.is_empty()).unwrap_or(path)
}

fn relative(path: &str, directory: &str) -> String {
    let (path, directory) = (path.replace('\\', "/"), directory.replace('\\', "/"));
    match path.strip_prefix(directory.trim_end_matches('/')) {
        Some(rest) if !directory.is_empty() && rest.starts_with('/') => rest.trim_start_matches('/').to_owned(),
        _ => path,
    }
}

/// The first sentence of an answer without its Markdown.
fn sentence(text: &str) -> String {
    let line = text.trim().lines().find(|line| !line.trim().is_empty()).unwrap_or_default();
    let line = line.trim_start_matches(['#', '-', '*', '>', ' ']).replace(['`', '*'], "");
    let end = line.find(". ").map_or(line.len(), |at| at + 1);
    line[..end].to_owned()
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;
    use crate::{Event, busy};

    const NOW: Millis = 1_800_000_000_000.0;
    const HOUR: Millis = 60.0 * MINUTE;

    fn clock(at: Millis) -> String {
        let minutes = ((at - NOW) / MINUTE).round() as i64;
        format!("{minutes:+}m")
    }

    fn played(until: Millis) -> (Store, Waits) {
        let mut store = Store::default();
        let seed = busy::seed(NOW);
        store.projects = seed.projects;
        store.set_sessions(seed.sessions);
        for (id, messages) in seed.messages {
            store.set_messages(&id, messages, None);
        }
        for beat in busy::script(NOW) {
            if beat.event.created <= until {
                store.apply(&beat.event);
            }
        }
        let mut waits = Waits::default();
        waits.sync(&store, until);
        (store, waits)
    }

    fn event(store: &mut Store, at: Millis, kind: &str, data: Value) {
        store.apply(&Event {
            id: format!("evt_{at}"),
            kind: kind.into(),
            created: at,
            data: data.into(),
            location: None,
        });
    }

    #[test]
    fn the_last_hour_of_the_demo_reads_well() {
        let (store, waits) = played(NOW + 100_000.0);
        let span = Span { from: NOW - HOUR, to: NOW + 100_000.0 };
        let report = report(&store, &waits, span, &clock);
        let find =
            |topic, session: &str| report.lines.iter().find(|line| line.topic == topic && *line.session == *session);
        assert_eq!(report.lines[0].topic, Topic::Waits);
        assert!(find(Topic::Waits, busy::WIZARD).unwrap().text.contains("has a question for you"));
        assert_eq!(report.lines.iter().filter(|line| *line.session == *busy::ROUTER).count(), 2);
        let failed = find(Topic::Failed, busy::MIGRATE).unwrap();
        assert!(failed.detail.as_ref().unwrap().starts_with("The provider is overloaded"));
        assert!(find(Topic::Finished, busy::DONE_TABLE).is_some());
        assert!(find(Topic::Finished, busy::DONE_LEAK).is_none());
        assert!(find(Topic::Working, busy::RENAME).unwrap().text.contains("on one command since -9m"));
        assert!(find(Topic::Green, busy::DONE_TABLE).is_some());
        assert!(report.lines.windows(2).all(|pair| pair[0].topic <= pair[1].topic));
        assert!(report.headline.starts_with("2 wait for you, 1 failed"), "{}", report.headline);
        assert!(report.spent > 0.0 && report.files > 8, "{} {}", report.spent, report.files);
        assert_eq!(report.partial, 0);
    }

    #[test]
    fn ribbons_cover_the_time_since_a_session_began() {
        let (store, waits) = played(NOW + 100_000.0);
        let span = Span { from: NOW - HOUR, to: NOW + 100_000.0 };
        let report = report(&store, &waits, span, &clock);
        for lane in &report.lanes {
            assert!(lane.segments.windows(2).all(|pair| pair[0].span.to == pair[1].span.from), "{}", lane.title);
            assert!((lane.segments.last().unwrap().span.to - span.to).abs() < 1.0, "{}", lane.title);
        }
        let router = report.lanes.iter().find(|lane| *lane.session == *busy::ROUTER).unwrap();
        assert!((router.waited - 141_000.0).abs() < 3_000.0, "{}", router.waited);
        let lead = report.lanes.iter().position(|lane| *lane.session == *busy::REFRESH).unwrap();
        assert!(report.lanes[lead + 1..lead + 4].iter().all(|lane| lane.child));
        assert!(
            report.lost.as_ref().unwrap().0.contains("The longest was Upgrade the router with 2m"),
            "{:?}",
            report.lost
        );
    }

    #[test]
    fn the_gap_names_who_waited() {
        let mut store = Store::default();
        let start = json!({"sessionID": "ses_1", "title": "Upgrade the router", "location": {"directory": "/w"}});
        event(&mut store, NOW, "session.created", start);
        store.set_messages(&"ses_1".into(), Vec::new(), None);
        event(&mut store, NOW, "session.execution.started", json!({"sessionID": "ses_1"}));
        event(&mut store, NOW, "session.synthetic", json!({"sessionID": "ses_1", "text": "Go"}));
        event(
            &mut store,
            NOW + 1.0,
            "session.step.started",
            json!({"sessionID": "ses_1", "assistantMessageID": "msg_a"}),
        );
        let wait = |from: f64, to: Option<f64>| super::super::Wait {
            id: "per_1".into(),
            session: "ses_1".into(),
            what: "git push".into(),
            question: false,
            from: NOW + from * MINUTE,
            to: to.map(|to| NOW + to * MINUTE),
        };
        let span = Span { from: NOW, to: NOW + 120.0 * MINUTE };
        let waits = Waits(vec![wait(10.0, Some(100.0))]);
        let told = report(&store, &waits, span, &clock);
        let gap = told.gap.unwrap();
        assert_eq!(gap.text, "Nothing ran from +10m to +100m because Upgrade the router waited for you.");
        assert_eq!(gap.cause.as_deref(), Some("ses_1"));
        assert_eq!(told.lost.unwrap().0, "Upgrade the router waited 1h 30m for your answers.");
        let told = report(&store, &Waits(vec![wait(10.0, None)]), span, &clock);
        assert_eq!(told.gap.unwrap().text, "Nothing has run since +10m because Upgrade the router waited for you.");
        assert_eq!(told.headline, "1 waits for you.");
        event(&mut store, NOW + 2.0 * MINUTE, "session.execution.failed", json!({"sessionID": "ses_1"}));
        let told = report(&store, &Waits::default(), span, &clock);
        assert!(told.gap.unwrap().text.ends_with("Upgrade the router had failed and no other agent had work."));
    }

    #[test]
    fn a_quiet_span_says_so() {
        let (store, _) = played(NOW);
        let span = Span { from: NOW - 20.0 * 24.0 * HOUR, to: NOW - 19.0 * 24.0 * HOUR };
        let report = report(&store, &Waits::default(), span, &clock);
        assert_eq!(report.headline, "Nothing happened in this time.");
        assert!(report.lanes.is_empty() && report.folders.is_empty());
    }

    #[test]
    fn checks_count_from_the_last_result_before_the_span() {
        let (store, waits) = played(NOW + 100_000.0);
        let span = Span { from: NOW - 8.0 * MINUTE, to: NOW + 100_000.0 };
        let report = report(&store, &waits, span, &clock);
        let red: Vec<_> = report.lines.iter().filter(|line| line.topic == Topic::Red).collect();
        assert!(red.iter().any(|line| *line.session == *busy::UPLOAD), "{red:?}");
    }

    #[test]
    fn a_session_that_is_not_loaded_still_counts() {
        let mut store = Store::default();
        let (seeded, _) = played(NOW);
        let mut info = seeded.session(busy::MIGRATE).unwrap().info.clone();
        info.time.busy = Some(NOW - 5.0 * MINUTE);
        info.time.idle = Some(NOW - 2.0 * MINUTE);
        info.outcome = Some(Outcome::Failed);
        store.put_session(info);
        let told = report(&store, &Waits::default(), Span { from: NOW - HOUR, to: NOW }, &clock);
        assert_eq!((told.lines[0].topic, told.partial), (Topic::Failed, 1));
    }
}
