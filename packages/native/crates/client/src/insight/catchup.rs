//! What happened in all sessions since the user last looked, what needs them first.

use std::sync::Arc;

use rustc_hash::{FxHashMap, FxHashSet};

use super::case::{Case, Record, failure, field, touches};
use super::story::episode::is_check;
use super::story::mask::mask;
use super::story::page::{date, money};
use super::story::words::{capital, clip, list, many, paragraphs, sentences, span};
use crate::model::*;

/// What the user wants to know, and what only the live store can tell.
#[derive(Clone, Debug, Default)]
pub struct Ask {
    pub now: Millis,
    /// Counts for every session when it is set.
    pub since: Option<Millis>,
    /// When the user last looked at a session, where the server knows.
    pub viewed: FxHashMap<Id, Millis>,
    /// Counts for sessions without a last look.
    pub fallback: Millis,
    /// Sessions and agents at work right now.
    pub live: FxHashSet<Id>,
    pub needs: Vec<Need>,
}

/// A permission or a question that is open.
#[derive(Clone, Debug, PartialEq)]
pub struct Need {
    pub session: Id,
    /// The session at the top, with its title, for sessions that are not read yet.
    pub root: Id,
    pub title: String,
    pub text: String,
}

/// Where a session stands. The order is the order of the list.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum State {
    Waiting,
    Failed,
    Stopped,
    /// It ended, and the last thing it wrote is a question.
    Asked,
    Finished,
    Running,
    /// Something happened, but no end was reported and nothing runs.
    Open,
}

impl State {
    pub const ALL: [Self; 7] =
        [Self::Waiting, Self::Failed, Self::Stopped, Self::Asked, Self::Finished, Self::Running, Self::Open];

    pub fn heading(self) -> &'static str {
        match self {
            Self::Waiting => "Waiting for you",
            Self::Failed => "Failed",
            Self::Stopped => "Stopped",
            Self::Asked => "Ended with a question",
            Self::Finished => "Finished",
            Self::Running => "Still running",
            Self::Open => "No end reported",
        }
    }

    pub fn word(self) -> &'static str {
        match self {
            Self::Waiting => "waiting",
            Self::Failed => "failed",
            Self::Stopped => "stopped",
            Self::Asked => "asked something",
            Self::Finished => "finished",
            Self::Running => "running",
            Self::Open => "no end reported",
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Digest {
    /// One line that sums it all up.
    pub headline: String,
    pub rows: Vec<Row>,
    /// Sessions with nothing new.
    pub quiet: usize,
    /// Sessions in the list that had no last look, so the fallback counted.
    pub unknown: usize,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Row {
    pub session: Id,
    pub title: String,
    pub folder: String,
    pub state: State,
    /// From when on things count as new here.
    pub since: Millis,
    /// The server knew when the user last looked at it.
    pub known: bool,
    /// What it waits for, or why it broke off.
    pub reasons: Vec<String>,
    /// The last thing written, in a sentence, and who wrote it when it was not the lead.
    pub last: Option<(String, Option<String>)>,
    pub files: Vec<String>,
    pub additions: u32,
    pub deletions: u32,
    pub cost: f64,
    /// The last check that ran since then, when it failed.
    pub failing: Option<String>,
    pub agents: Vec<Helper>,
    /// The last time anything happened.
    pub at: Millis,
    /// The first step the user has not seen: whose, and when it ended. None leads to now.
    pub unseen: Option<(Id, Millis)>,
    pub partial: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Helper {
    pub session: Id,
    pub agent: String,
    pub title: String,
    pub state: State,
    pub files: usize,
    pub cost: f64,
    pub last: Option<String>,
    /// The end of its first step the user has not seen.
    pub unseen: Option<Millis>,
}

pub fn digest(cases: &[Arc<Case>], ask: &Ask) -> Digest {
    let mut digest = Digest::default();
    let mut read: FxHashSet<Id> = FxHashSet::default();
    for case in cases {
        let Some(root) = case.root() else { continue };
        read.insert(root.info.id.clone());
        let viewed = ask.viewed.get(&root.info.id).copied();
        let since = ask.since.or(viewed).unwrap_or(ask.fallback);
        match row(case, since, ask) {
            Some(mut row) => {
                row.known = ask.since.is_none() && viewed.is_some();
                digest.unknown += usize::from(ask.since.is_none() && viewed.is_none());
                digest.rows.push(row);
            }
            None => digest.quiet += 1,
        }
    }
    for need in &ask.needs {
        if read.contains(&need.root) {
            continue;
        }
        match digest.rows.iter_mut().find(|row| row.session == need.root) {
            Some(row) => row.reasons.push(need.text.clone()),
            None => digest.rows.push(unread(need, ask)),
        }
    }
    digest.rows.sort_by(|a, b| a.state.cmp(&b.state).then(b.at.total_cmp(&a.at)));
    digest.headline = headline(&digest);
    digest
}

/// A session that waits but whose messages are not here.
fn unread(need: &Need, ask: &Ask) -> Row {
    Row {
        session: need.root.clone(),
        title: need.title.clone(),
        folder: String::new(),
        state: State::Waiting,
        since: ask.now,
        known: false,
        reasons: vec![need.text.clone()],
        last: None,
        files: Vec::new(),
        additions: 0,
        deletions: 0,
        cost: 0.0,
        failing: None,
        agents: Vec::new(),
        at: ask.now,
        unseen: None,
        partial: true,
    }
}

/// What one agent did after a moment.
#[derive(Default)]
struct News {
    files: Vec<String>,
    additions: u32,
    deletions: u32,
    cost: f64,
    last: Option<(Millis, String)>,
    question: bool,
    check: Option<(Millis, String, bool)>,
    first: Option<Millis>,
    error: Option<String>,
    any: bool,
}

fn news(record: &Record, directory: &str, since: Millis) -> News {
    let mut news = News::default();
    for message in &record.messages {
        let end = message.time.completed.unwrap_or(message.time.created);
        if let MessageBody::Idle { error: Some(error), .. } = &message.body
            && end > since
        {
            news.error = error.message.lines().next().map(|line| clip(line, 160)).filter(|line| !line.is_empty());
        }
        let MessageBody::Assistant(step) = &message.body else { continue };
        let ran = step.content.iter().filter_map(|part| match part {
            Part::Tool(tool) => Some(tool.time.completed.unwrap_or(tool.time.created)),
            _ => None,
        });
        let end = if message.time.completed.is_some() { end } else { ran.fold(end, f64::max) };
        if end <= since {
            continue;
        }
        news.any = true;
        if message.time.completed.is_some() {
            news.first.get_or_insert(end);
        }
        news.cost += step.cost.unwrap_or_default();
        if let Some(error) = &step.error {
            news.error = error.message.lines().next().map(|line| clip(line, 160)).filter(|line| !line.is_empty());
        }
        for part in &step.content {
            match part {
                Part::Text { text } => {
                    let question = question(text);
                    news.question = question.is_some();
                    news.last = question.or_else(|| sentence(text)).map(|text| (end, text)).or(news.last.take());
                }
                Part::Tool(tool) => news.tool(tool, directory, since),
                _ => {}
            }
        }
    }
    news
}

impl News {
    fn tool(&mut self, tool: &ToolPart, directory: &str, since: Millis) {
        let end = tool.time.completed.unwrap_or(tool.time.created);
        if end <= since || tool.state.is_live() {
            return;
        }
        let command = field(tool.state.input(), &["command", "code", "kind", "check"]).unwrap_or_default();
        match ToolKind::of(&tool.name) {
            ToolKind::Edit if failure(tool).is_none() => {
                for touch in touches(tool, directory) {
                    self.additions += touch.additions;
                    self.deletions += touch.deletions;
                    if !self.files.contains(&touch.path) {
                        self.files.push(touch.path);
                    }
                }
            }
            kind if kind == ToolKind::Verify || kind == ToolKind::Shell && is_check(command) => {
                let command = command.lines().next().unwrap_or_default();
                self.check = Some((end, clip(command, 60), failure(tool).is_some()));
            }
            _ => {}
        }
    }
}

/// The first sentence of a text, with the next one when it is very short.
fn sentence(text: &str) -> Option<String> {
    let start = paragraphs(text).into_iter().find(|text| text.split_whitespace().count() >= 3)?;
    let all = sentences(&start);
    let first = all.first()?;
    let next = all.get(1).filter(|_| first.chars().count() < 40);
    Some(clip(&next.map_or_else(|| (*first).to_owned(), |next| format!("{first} {next}")), 200))
}

/// The question a text ends with, if it ends with one.
fn question(text: &str) -> Option<String> {
    let all = paragraphs(text);
    let last = sentences(all.last()?).last().copied()?.trim_end_matches(['*', '_', ' ']);
    last.ends_with('?').then(|| clip(last, 220))
}

fn state(record: &Record, news: &News, ask: &Ask) -> State {
    if ask.needs.iter().any(|need| need.session == record.info.id) {
        return State::Waiting;
    }
    if ask.live.contains(&record.info.id) {
        return State::Running;
    }
    match record.info.outcome {
        Some(Outcome::Failed) => State::Failed,
        Some(Outcome::Interrupted) => State::Stopped,
        Some(Outcome::Succeeded) if news.question => State::Asked,
        Some(Outcome::Succeeded) => State::Finished,
        None => State::Open,
    }
}

fn row(case: &Case, since: Millis, ask: &Ask) -> Option<Row> {
    let root = case.root()?;
    let directory = &root.info.location.directory;
    let all: Vec<News> = case.records.iter().map(|record| news(record, directory, since)).collect();
    let needs: Vec<&Need> = ask.needs.iter().filter(|need| need.root == root.info.id).collect();
    if needs.is_empty() && !all.iter().any(|news| news.any) {
        return None;
    }
    let mut state = state(root, &all[0], ask);
    if !needs.is_empty() {
        state = State::Waiting;
    } else if state != State::Running && case.records.iter().any(|record| ask.live.contains(&record.info.id)) {
        state = State::Running;
    }
    let mut reasons: Vec<String> = needs.iter().map(|need| need.text.clone()).collect();
    if state == State::Failed {
        reasons.extend(all.iter().find_map(|news| news.error.clone()));
    }
    let mut files: Vec<String> = Vec::new();
    for path in all.iter().flat_map(|news| &news.files) {
        if !files.contains(path) {
            files.push(path.clone());
        }
    }
    let last = all[0].last.as_ref().map(|(_, text)| (text.clone(), None)).or_else(|| {
        let (record, (_, text)) = case
            .records
            .iter()
            .zip(&all)
            .filter_map(|(record, news)| Some((record, news.last.as_ref()?)))
            .max_by(|a, b| a.1.0.total_cmp(&b.1.0))?;
        Some((text.clone(), Some(record.agent().to_owned())))
    });
    let check = all.iter().filter_map(|news| news.check.as_ref()).max_by(|a, b| a.0.total_cmp(&b.0));
    let unseen = case
        .records
        .iter()
        .zip(&all)
        .filter_map(|(record, news)| Some((record.info.id.clone(), news.first?)))
        .min_by(|a, b| a.1.total_cmp(&b.1));
    let agents = case
        .records
        .iter()
        .zip(&all)
        .skip(1)
        .filter(|(record, news)| news.any || ask.needs.iter().any(|need| need.session == record.info.id));
    let agents = agents
        .map(|(record, news)| Helper {
            session: record.info.id.clone(),
            agent: record.agent().to_owned(),
            title: record.title().to_owned(),
            state: self::state(record, news, ask),
            files: news.files.len(),
            cost: news.cost,
            last: news.last.as_ref().map(|(_, text)| text.clone()),
            unseen: news.first,
        })
        .collect();
    Some(Row {
        session: root.info.id.clone(),
        title: root.title().to_owned(),
        folder: directory.rsplit(['/', '\\']).find(|part| !part.is_empty()).unwrap_or_default().to_owned(),
        state,
        since,
        known: false,
        last,
        files,
        additions: all.iter().map(|news| news.additions).sum(),
        deletions: all.iter().map(|news| news.deletions).sum(),
        cost: all.iter().map(|news| news.cost).sum(),
        failing: check.filter(|(.., failed)| *failed).map(|(_, command, _)| command.clone()),
        agents,
        at: case.span().map_or(root.info.time.updated, |(_, to)| to),
        // What waits, waits now. Everything else is best read from the first new step on.
        unseen: unseen.filter(|_| needs.is_empty()),
        partial: case.is_partial(),
        reasons,
    })
}

/// "3 sessions finished, 1 failed": who comes first, then what it came to.
fn headline(digest: &Digest) -> String {
    let count = |state: State| digest.rows.iter().filter(|row| row.state == state).count();
    let mut parts: Vec<String> = Vec::new();
    for state in State::ALL {
        let count = count(state);
        if count == 0 {
            continue;
        }
        let who = if parts.is_empty() { many(count, "session") } else { super::story::words::number(count) };
        let one = count == 1;
        parts.push(match state {
            State::Waiting => format!("{who} {} for you", if one { "waits" } else { "wait" }),
            State::Failed => format!("{who} failed"),
            State::Stopped => format!("{who} {} stopped", if one { "was" } else { "were" }),
            State::Asked => format!("{who} ended with a question"),
            State::Finished => format!("{who} finished"),
            State::Running => format!("{who} {} still running", if one { "is" } else { "are" }),
            State::Open => format!("{who} {} going without an end on record", if one { "was" } else { "were" }),
        });
    }
    if parts.is_empty() {
        return "Nothing new happened.".into();
    }
    let files: FxHashSet<(&str, &str)> =
        digest.rows.iter().flat_map(|row| row.files.iter().map(|file| (row.folder.as_str(), file.as_str()))).collect();
    let cost: f64 = digest.rows.iter().map(|row| row.cost).sum();
    if files.is_empty() && cost <= 0.0 {
        return format!("{}.", capital(&list(&parts)));
    }
    let work = match files.len() {
        0 => "No files changed".to_owned(),
        count => format!("{} changed", capital(&many(count, "file"))),
    };
    format!("{}. {work}, and {} was spent.", capital(&list(&parts)), money(cost))
}

/// "3 files, +12 -4", or nothing.
pub fn size(row: &Row) -> Option<String> {
    let count = row.files.len();
    (count > 0).then(|| {
        let word = if count == 1 { "file" } else { "files" };
        format!("{count} {word}, +{} -{}", row.additions, row.deletions)
    })
}

/// The digest as plain text to paste elsewhere. Secrets are hidden.
pub fn text(digest: &Digest, now: Millis, since: &str) -> String {
    let mut out = format!("While you were away ({since})\n{}\n", digest.headline);
    for state in State::ALL {
        let rows: Vec<&Row> = digest.rows.iter().filter(|row| row.state == state).collect();
        if rows.is_empty() {
            continue;
        }
        out += &format!("\n{}\n", state.heading());
        for row in rows {
            let folder = if row.folder.is_empty() { String::new() } else { format!(" ({})", row.folder) };
            out += &format!("- {}{folder}\n", row.title);
            for reason in &row.reasons {
                out += &format!("  {reason}\n");
            }
            if let Some((last, who)) = &row.last {
                let who = who.as_ref().map_or_else(String::new, |who| format!("{}: ", capital(who)));
                out += &format!("  {who}\"{}\"\n", last.replace('`', ""));
            }
            if let Some(command) = &row.failing {
                out += &format!("  The last check failed: {command}\n");
            }
            let mut facts: Vec<String> = size(row).into_iter().collect();
            if row.cost > 0.0 {
                facts.push(money(row.cost));
            }
            if row.at < now - 1_000.0 && row.state != State::Running {
                facts.push(format!("{} ago", span(now - row.at)));
            }
            if !facts.is_empty() {
                out += &format!("  {}\n", facts.join(", "));
            }
        }
    }
    out += &format!("\nWritten {}\n", date(now));
    mask(&out).0
}
