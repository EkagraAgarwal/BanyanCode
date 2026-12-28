//! Mission control: one card per lead session, sorted by whose move it is.

use rustc_hash::{FxHashMap, FxHashSet};
use serde_json::Value;

use crate::model::*;
use crate::store::{RunState, Session, Store};

const MINUTE: f64 = 60_000.0;
const HOUR: f64 = 60.0 * MINUTE;
const DAY: f64 = 24.0 * HOUR;
/// A running agent this long without an event has gone quiet.
pub const QUIET: f64 = 3.0 * MINUTE;
/// The activity trace: this many slots of this length, ending now.
pub const SLOTS: usize = 20;
pub const SLOT: f64 = 30_000.0;
/// Fewer finished sessions than this say nothing about the next one.
const ENOUGH: usize = 3;
/// The same command failing this often in a row counts as stuck.
const REPEATS: usize = 3;

/// Whose move it is.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Lane {
    Yours,
    Working,
    Quiet,
    Done,
}

impl Lane {
    pub const ALL: [Self; 4] = [Self::Yours, Self::Working, Self::Quiet, Self::Done];
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mood {
    Plain,
    Ask,
    Warn,
    Bad,
    Good,
}

/// The one line that says what comes next, and how much it should stand out.
#[derive(Clone, Debug, PartialEq)]
pub struct Next {
    pub text: String,
    pub mood: Mood,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Member {
    pub id: Id,
    pub title: String,
    pub run: RunState,
    pub doing: String,
    pub waiting: bool,
}

/// Lines written by edits, added up. Not a net diff: a line changed twice counts twice.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Churn {
    pub files: usize,
    pub added: u32,
    pub removed: u32,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Slot {
    pub actions: u16,
    /// What most of the actions in this slot were.
    pub kind: Option<ToolKind>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Basis {
    ProjectAndModel,
    Project,
    Model,
    Steps,
}

/// How long finished sessions like this one took.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Forecast {
    pub low: Millis,
    pub high: Millis,
    pub from: usize,
    pub basis: Basis,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Card {
    pub id: Id,
    pub title: String,
    pub project: String,
    pub model: String,
    pub lane: Lane,
    pub run: RunState,
    pub step: String,
    pub kind: Option<ToolKind>,
    pub next: Next,
    pub started: Millis,
    pub ended: Option<Millis>,
    pub quiet: Millis,
    /// The lead and its subagents together.
    pub cost: f64,
    pub context: Option<f32>,
    pub churn: Churn,
    pub trace: [Slot; SLOTS],
    /// The lead first, then its subagents, oldest first.
    pub members: Vec<Member>,
    pub forecast: Option<Forecast>,
    pub todos: Option<(usize, usize)>,
}

impl Card {
    pub fn elapsed(&self, now: Millis) -> Millis {
        (self.ended.unwrap_or(now) - self.started).max(0.0)
    }

    pub fn is_live(&self) -> bool {
        self.members.iter().any(|member| member.run.is_live())
    }
}

/// A piece of the summary line and how it should stand out.
pub type Phrase = (String, Mood);

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Board {
    /// By lane, then in the order shown.
    pub cards: Vec<Card>,
    pub breath: Vec<Phrase>,
}

impl Board {
    /// `seen` holds when the user last looked at a session here, `say` puts a tool call in plain words.
    pub fn of(store: &Store, now: Millis, seen: &FxHashMap<Id, Millis>, say: &dyn Fn(&ToolPart) -> String) -> Self {
        let families = families(store);
        let history = history(store);
        let mut cards: Vec<Card> = families
            .iter()
            .filter_map(|(root, members)| card(store, now, seen, say, root, members, &history))
            .collect();
        cards.sort_by(|a, b| a.lane.cmp(&b.lane).then_with(|| order(a, b)));
        let breath = breath(store, now, &cards);
        Self { cards, breath }
    }

    pub fn lane(&self, lane: Lane) -> impl Iterator<Item = &Card> {
        self.cards.iter().filter(move |card| card.lane == lane)
    }

    pub fn card(&self, id: &str) -> Option<&Card> {
        self.cards.iter().find(|card| &*card.id == id)
    }

    pub fn sentence(&self) -> String {
        self.breath.iter().map(|(text, _)| text.as_str()).collect()
    }
}

fn order(a: &Card, b: &Card) -> std::cmp::Ordering {
    let urgency = |card: &Card| match card.next.mood {
        Mood::Ask => 0,
        Mood::Bad => 1,
        _ => 2,
    };
    match a.lane {
        Lane::Yours => urgency(a).cmp(&urgency(b)).then(a.started.total_cmp(&b.started)),
        // By start, so a card keeps its place while its agents work.
        Lane::Working => a.started.total_cmp(&b.started),
        Lane::Quiet => b.quiet.total_cmp(&a.quiet),
        Lane::Done => b.ended.unwrap_or_default().total_cmp(&a.ended.unwrap_or_default()),
    }
}

/// Every lead that is not archived, with itself and all its subagents.
fn families(store: &Store) -> Vec<(&Session, Vec<&Session>)> {
    let mut children: FxHashMap<&Id, Vec<&Session>> = FxHashMap::default();
    for session in store.sessions.values() {
        if let Some(parent) = &session.info.parent {
            children.entry(parent).or_default().push(session);
        }
    }
    let grow = |root| {
        let mut family: Vec<&Session> = vec![root];
        let mut known: FxHashSet<&Id> = FxHashSet::from_iter([&root.info.id]);
        let mut ix = 0;
        while ix < family.len() {
            let mut next = children.get(&family[ix].info.id).cloned().unwrap_or_default();
            next.sort_by(|a, b| a.info.time.created.total_cmp(&b.info.time.created));
            family.extend(next.into_iter().filter(|child| known.insert(&child.info.id)));
            ix += 1;
        }
        family
    };
    store.roots().into_iter().map(|root| (root, grow(root))).collect()
}

fn title(session: &Session) -> String {
    session.info.title.clone().filter(|title| !title.is_empty()).unwrap_or_else(|| "Untitled session".to_owned())
}

fn project(store: &Store, info: &SessionInfo) -> String {
    let known = store.projects.iter().find(|project| project.id == info.project).map(|project| project.label());
    let folder = || info.location.directory.rsplit(['/', '\\']).find(|part| !part.is_empty());
    known.or_else(folder).unwrap_or("No folder").to_owned()
}

fn model(store: &Store, info: &SessionInfo) -> String {
    let Some(reference) = &info.model else { return String::new() };
    let name = store.model(reference).map(|model| model.name.clone()).filter(|name| !name.is_empty());
    name.unwrap_or_else(|| reference.id.clone())
}

fn assistants<'a>(store: &'a Store, id: &str) -> impl DoubleEndedIterator<Item = (&'a MessageTime, &'a Assistant)> {
    let messages = store.transcript(id).map(|known| known.messages.as_slice()).unwrap_or_default();
    messages.iter().filter_map(|message| match &message.body {
        MessageBody::Assistant(assistant) => Some((&message.time, assistant)),
        _ => None,
    })
}

fn tools<'a>(store: &'a Store, id: &str) -> impl DoubleEndedIterator<Item = &'a ToolPart> {
    assistants(store, id).flat_map(|(_, assistant)| &assistant.content).filter_map(|part| match part {
        Part::Tool(tool) => Some(tool),
        _ => None,
    })
}

fn card(
    store: &Store,
    now: Millis,
    seen: &FxHashMap<Id, Millis>,
    say: &dyn Fn(&ToolPart) -> String,
    root: &Session,
    family: &[&Session],
    history: &[Past],
) -> Option<Card> {
    let id = &root.info.id;
    let time = &root.info.time;
    let asks: Vec<Ask> = asks(store, family);
    let live: Vec<&&Session> = family.iter().filter(|member| member.run.is_live()).collect();
    let heard = family.iter().map(|member| member.last_activity).fold(f64::MIN, f64::max);
    let ended = live.is_empty().then(|| time.idle.unwrap_or(time.updated));
    let never_ran = time.busy.is_none() && time.idle.is_none() && root.info.outcome.is_none();
    if asks.is_empty() && ended.is_some_and(|at| never_ran || now - at > DAY) {
        return None;
    }
    let looked = time.viewed.unwrap_or(0.0).max(seen.get(id).copied().unwrap_or(0.0));
    let unread = ended.is_some_and(|at| at > looked) && root.run != RunState::Interrupted;
    let quiet = (now - heard).max(0.0);
    let lane = match () {
        () if !asks.is_empty() || unread => Lane::Yours,
        () if ended.is_some() => Lane::Done,
        () if quiet >= QUIET => Lane::Quiet,
        () => Lane::Working,
    };
    let todos = todos(store, id);
    let current = tools(store, id).next_back().filter(|tool| tool.state.is_live());
    let mut card = Card {
        id: id.clone(),
        title: title(root),
        project: project(store, &root.info),
        model: model(store, &root.info),
        lane,
        run: root.run,
        step: doing(store, root, say),
        kind: current.map(|tool| ToolKind::of(&tool.name)),
        next: Next { text: String::new(), mood: Mood::Plain },
        started: time.busy.unwrap_or(time.created),
        ended,
        quiet,
        cost: family.iter().map(|member| member.info.cost).sum(),
        context: store.context_used(id),
        churn: churn(store, family),
        trace: trace(store, now, family),
        members: family
            .iter()
            .map(|member| Member {
                id: member.info.id.clone(),
                title: title(member),
                run: member.run,
                doing: doing(store, member, say),
                waiting: asks.iter().any(|ask| ask.session == member.info.id),
            })
            .collect(),
        forecast: None,
        todos: todos.as_ref().map(|list| (list.done, list.total)),
    };
    if ended.is_none() {
        card.forecast = forecast(history, &card, assistants(store, id).count());
    }
    card.next = next(store, root, &card, &asks, todos.as_ref(), unread);
    Some(card)
}

struct Ask {
    session: Id,
    text: String,
}

fn asks(store: &Store, family: &[&Session]) -> Vec<Ask> {
    let ours = |id: &Id| family.iter().find(|member| member.info.id == *id);
    let from = |member: &Session, text: String| match member.info.parent {
        Some(_) => format!("{} asks: {text}", title(member)),
        None => text,
    };
    let permissions = store.permissions.iter().filter_map(|request| {
        let command = request.metadata.get("command").and_then(Value::as_str);
        let subject = command.map(str::to_owned).unwrap_or_else(|| request.resources.join(", "));
        let subject = if subject.is_empty() { request.action.replace(['.', '_'], " ") } else { subject };
        let text = from(ours(&request.session)?, format!("Allow or deny: {}", first_line(&subject)));
        Some(Ask { session: request.session.clone(), text })
    });
    let forms = store.forms.iter().filter_map(|form| {
        let field = || form.fields.iter().find(|field| !field.hidden).and_then(|field| field.title.clone());
        let question = Some(form.title.clone()).filter(|title| !title.is_empty()).or_else(field).unwrap_or_default();
        let text = format!("Needs your answer: {}", first_line(&question));
        Some(Ask { session: form.session.clone(), text: from(ours(&form.session)?, text) })
    });
    permissions.chain(forms).collect()
}

/// What an agent is doing now, or the last thing it did.
fn doing(store: &Store, session: &Session, say: &dyn Fn(&ToolPart) -> String) -> String {
    let last = tools(store, &session.info.id).next_back();
    match session.run {
        RunState::Thinking => "Thinking".to_owned(),
        RunState::Writing => "Writing".to_owned(),
        RunState::Working => last.map_or_else(|| "Working".to_owned(), say),
        RunState::Retrying => "Waiting to try again".to_owned(),
        RunState::Failed => "Stopped on an error".to_owned(),
        RunState::Interrupted => "Stopped".to_owned(),
        RunState::Idle => "Finished".to_owned(),
    }
}

fn next(store: &Store, root: &Session, card: &Card, asks: &[Ask], todos: Option<&Todos>, unread: bool) -> Next {
    let is = |text: String, mood| Next { text, mood };
    if let Some(ask) = asks.first() {
        let more = asks.len() - 1;
        let text = if more > 0 { format!("{}, and {more} more", ask.text) } else { ask.text.clone() };
        return is(text, Mood::Ask);
    }
    if card.ended.is_some() {
        let said = last_words(store, &root.info.id);
        return match root.run {
            RunState::Failed => {
                let why = failure(store, &root.info.id).map(|error| format!(": {}", first_sentence(&error)));
                is(format!("Failed{}", why.unwrap_or_default()), Mood::Bad)
            }
            RunState::Interrupted => is("Stopped before it finished".to_owned(), Mood::Plain),
            _ if unread => is(
                said.map_or_else(|| "Finished. Read the result".to_owned(), |said| first_sentence(&said)),
                Mood::Good,
            ),
            _ => is(said.map_or_else(|| "Finished".to_owned(), |said| first_sentence(&said)), Mood::Plain),
        };
    }
    if card.lane == Lane::Quiet {
        return is(format!("Check on it: nothing heard for {}", minutes(card.quiet)), Mood::Warn);
    }
    let stuck = card.members.iter().find_map(|member| {
        let (command, times) = repeats(store, &member.id).filter(|_| member.run.is_live())?;
        Some(if member.id == card.id {
            format!("Failed the same command {times} times: {command}")
        } else {
            format!("{} failed the same command {times} times: {command}", member.title)
        })
    });
    if let Some(text) = stuck {
        return is(text, Mood::Warn);
    }
    if root.run == RunState::Retrying {
        let attempt = assistants(store, &root.info.id).next_back().and_then(|(_, last)| last.retry.as_ref());
        let text = attempt.map(|retry| format!("The provider failed. Will start attempt {}", retry.attempt + 1));
        return is(text.unwrap_or_else(|| "The provider failed. Will try again".to_owned()), Mood::Warn);
    }
    let helpers: Vec<&str> =
        card.members.iter().skip(1).filter(|member| member.run.is_live()).map(|member| member.title.as_str()).collect();
    let delegating = !root.run.is_live() || (card.kind == Some(ToolKind::Agent) && root.run == RunState::Working);
    if delegating && !helpers.is_empty() {
        return is(format!("Waiting on {}", list(&helpers)), Mood::Plain);
    }
    if let Some(todos) = todos.filter(|todos| todos.done < todos.total) {
        let count = format!("{} of {} done", todos.done, todos.total);
        let text = match (&todos.current, todos.total - todos.done) {
            (_, 1) => format!("Will finish its last to-do, {count}"),
            (Some(current), _) => format!("On its list: {current}, {count}"),
            (None, _) => format!("Has more to-dos, {count}"),
        };
        return is(text, Mood::Plain);
    }
    if !helpers.is_empty() {
        let verb = if helpers.len() == 1 { "has" } else { "have" };
        return is(format!("{} still {verb} to report back", list(&helpers)), Mood::Plain);
    }
    if card.kind == Some(ToolKind::Verify) || checking(store, &root.info.id) {
        return is("Will read the result of its check".to_owned(), Mood::Plain);
    }
    let text = match unchecked(store, &root.info.id) {
        0 => "Nothing needed from you".to_owned(),
        1 => "Has 1 edit it has not tested yet".to_owned(),
        edits => format!("Has {edits} edits it has not tested yet"),
    };
    is(text, Mood::Plain)
}

struct Todos {
    done: usize,
    total: usize,
    current: Option<String>,
}

/// The session's plan as of its last `todowrite` call. The server only offers that tool when it is switched on.
fn todos(store: &Store, id: &str) -> Option<Todos> {
    let list = tools(store, id).rev().filter(|tool| tool.name == "todowrite").find_map(|tool| {
        let input = tool.state.input().and_then(|input| input.get("todos"));
        input.or_else(|| tool.state.metadata()?.get("todos"))?.as_array()
    })?;
    let status = |todo: &Value| todo.get("status").and_then(Value::as_str).unwrap_or_default().to_owned();
    let planned: Vec<&Value> = list.iter().filter(|todo| status(todo) != "cancelled").collect();
    let current = planned.iter().find(|todo| status(todo) == "in_progress");
    (!planned.is_empty()).then(|| Todos {
        done: planned.iter().filter(|todo| status(todo) == "completed").count(),
        total: planned.len(),
        current: current.and_then(|todo| Some(first_line(todo.get("content")?.as_str()?).to_owned())),
    })
}

fn command(tool: &ToolPart) -> Option<&str> {
    matches!(ToolKind::of(&tool.name), ToolKind::Shell | ToolKind::Verify).then_some(())?;
    tool.state.input()?.get("command")?.as_str()
}

fn failed(tool: &ToolPart) -> bool {
    let exit = |metadata: &Value| {
        ["exitCode", "exit"].iter().find_map(|key| metadata.get(key)?.as_f64()).is_some_and(|code| code != 0.0)
    };
    matches!(tool.state, ToolState::Error { .. }) || tool.state.metadata().is_some_and(exit)
}

/// The command an agent keeps running although it fails every time.
fn repeats(store: &Store, id: &str) -> Option<(String, usize)> {
    let mut runs = tools(store, id).rev().filter(|tool| !tool.state.is_live() && command(tool).is_some()).peekable();
    let last = command(runs.peek()?)?.to_owned();
    let times = runs.take_while(|tool| failed(tool) && command(tool) == Some(&last)).count();
    (times >= REPEATS).then(|| (first_line(&last).to_owned(), times))
}

fn tests(command: &str) -> bool {
    ["test", "typecheck", "tsc", "check", "lint", "build", "clippy"].iter().any(|word| command.contains(word))
}

fn checking(store: &Store, id: &str) -> bool {
    let last = tools(store, id).next_back().filter(|tool| tool.state.is_live());
    last.and_then(command).is_some_and(tests)
}

/// Edits since the last command that could have caught a mistake in them.
fn unchecked(store: &Store, id: &str) -> usize {
    tools(store, id)
        .rev()
        .take_while(|tool| ToolKind::of(&tool.name) != ToolKind::Verify && !command(tool).is_some_and(tests))
        .filter(|tool| ToolKind::of(&tool.name) == ToolKind::Edit && matches!(tool.state, ToolState::Completed { .. }))
        .count()
}

fn failure(store: &Store, id: &str) -> Option<String> {
    let messages = &store.transcript(id)?.messages;
    messages.iter().rev().find_map(|message| match &message.body {
        MessageBody::Idle { error: Some(error), .. } => Some(error.message.clone()),
        MessageBody::Assistant(assistant) => assistant.error.as_ref().map(|error| error.message.clone()),
        _ => None,
    })
}

fn last_words(store: &Store, id: &str) -> Option<String> {
    assistants(store, id).rev().find_map(|(_, assistant)| {
        assistant.content.iter().rev().find_map(|part| match part {
            Part::Text { text } if !text.trim().is_empty() => Some(text.trim().to_owned()),
            _ => None,
        })
    })
}

fn churn(store: &Store, family: &[&Session]) -> Churn {
    let mut files: FxHashSet<String> = FxHashSet::default();
    let mut churn = Churn::default();
    let edits = family
        .iter()
        .flat_map(|member| tools(store, &member.info.id))
        .filter(|tool| ToolKind::of(&tool.name) == ToolKind::Edit && matches!(tool.state, ToolState::Completed { .. }));
    for tool in edits {
        for (file, added, removed) in lines(tool) {
            files.insert(file);
            churn.added += added;
            churn.removed += removed;
        }
    }
    churn.files = files.len();
    churn
}

/// File, added and removed lines of one edit: as the server counted them, or from the text it replaced.
fn lines(tool: &ToolPart) -> Vec<(String, u32, u32)> {
    let text = |value: &Value, keys: &[&str]| {
        keys.iter().find_map(|key| value.get(key)?.as_str()).unwrap_or_default().to_owned()
    };
    let count = |value: &Value, key: &str| value.get(key).and_then(Value::as_u64).map(|count| count as u32);
    const PATH: [&str; 4] = ["file", "path", "filePath", "file_path"];
    if let Some(files) = tool.state.metadata().and_then(|metadata| metadata.get("files")?.as_array()) {
        let known = files.iter().filter_map(|file| {
            Some((text(file, &PATH), count(file, "additions")?, count(file, "deletions").unwrap_or(0)))
        });
        return known.collect();
    }
    let Some(input) = tool.state.input() else { return Vec::new() };
    let counted =
        tool.state.metadata().and_then(|metadata| Some((count(metadata, "additions")?, count(metadata, "deletions")?)));
    let (added, removed) = counted.unwrap_or_else(|| {
        let old = text(input, &["oldString", "oldText"]);
        let new = text(input, &["newString", "newText", "content"]);
        let (old, new): (Vec<&str>, Vec<&str>) = (old.lines().collect(), new.lines().collect());
        let head = old.iter().zip(&new).take_while(|(a, b)| a == b).count();
        let room = old.len().min(new.len()) - head;
        let tail = old.iter().rev().zip(new.iter().rev()).take(room).take_while(|(a, b)| a == b).count();
        ((new.len() - head - tail) as u32, (old.len() - head - tail) as u32)
    });
    vec![(text(input, &PATH), added, removed)]
}

fn trace(store: &Store, now: Millis, family: &[&Session]) -> [Slot; SLOTS] {
    let mut counts = vec![FxHashMap::<ToolKind, u16>::default(); SLOTS];
    let start = now - SLOTS as f64 * SLOT;
    let mut add = |at: Millis, kind: ToolKind| {
        if at >= start && at <= now {
            *counts[(((at - start) / SLOT) as usize).min(SLOTS - 1)].entry(kind).or_default() += 1;
        }
    };
    for member in family {
        for (time, assistant) in assistants(store, &member.info.id) {
            add(time.created, ToolKind::Other);
            for part in &assistant.content {
                if let Part::Tool(tool) = part {
                    add(tool.time.created, ToolKind::of(&tool.name));
                }
            }
        }
    }
    std::array::from_fn(|ix| {
        let known = &counts[ix];
        let top = known
            .iter()
            .filter(|(kind, _)| **kind != ToolKind::Other)
            .max_by_key(|(kind, count)| (**count, std::cmp::Reverse(**kind as u8)));
        Slot { actions: known.values().sum(), kind: top.map(|(kind, _)| *kind) }
    })
}

struct Past {
    project: String,
    model: String,
    took: Millis,
    steps: Option<usize>,
}

/// Lead sessions that ran to a good end, by how long their last run took.
fn history(store: &Store) -> Vec<Past> {
    let finished = store.sessions.values().filter(|session| {
        session.info.parent.is_none() && !session.run.is_live() && session.info.outcome == Some(Outcome::Succeeded)
    });
    finished
        .filter_map(|session| {
            let took = session.info.time.idle? - session.info.time.busy?;
            let steps = store.transcript(&session.info.id).filter(|known| known.loaded && known.older.is_none());
            (took > 0.0).then(|| Past {
                project: project(store, &session.info),
                model: model(store, &session.info),
                took,
                steps: steps.map(|_| assistants(store, &session.info.id).count()),
            })
        })
        .collect()
}

/// From the closest group with enough finished sessions in it, or nothing.
fn forecast(history: &[Past], card: &Card, steps: usize) -> Option<Forecast> {
    type Like<'a> = Box<dyn Fn(&Past) -> bool + 'a>;
    let project = |past: &Past| past.project == card.project;
    let model = |past: &Past| !card.model.is_empty() && past.model == card.model;
    let near = |past: &Past| past.steps.is_some_and(|known| known >= steps && known <= steps * 2);
    let groups: [(Basis, Like); 4] = [
        (Basis::ProjectAndModel, Box::new(move |past| project(past) && model(past))),
        (Basis::Project, Box::new(project)),
        (Basis::Model, Box::new(model)),
        (Basis::Steps, Box::new(near)),
    ];
    groups.iter().find_map(|(basis, like)| {
        let mut took: Vec<Millis> = history.iter().filter(|past| like(past)).map(|past| past.took).collect();
        if took.len() < ENOUGH {
            return None;
        }
        took.sort_by(f64::total_cmp);
        // The odd very short or very long one says little about the usual case.
        let trim = took.len() / 5;
        Some(Forecast { low: took[trim], high: took[took.len() - 1 - trim], from: took.len(), basis: *basis })
    })
}

impl Forecast {
    /// "Usually 6 to 14m, now 9m in".
    pub fn text(&self, elapsed: Millis) -> String {
        let (low, high) = (whole(self.low), whole(self.high));
        let usual = match (low, high) {
            _ if low == high => format!("Usually about {}", minutes(self.high)),
            _ if high < 60 => format!("Usually {low} to {high}m"),
            _ => format!("Usually {} to {}", minutes(self.low), minutes(self.high)),
        };
        format!("{usual}, now {} in", minutes(elapsed))
    }

    pub fn source(&self) -> String {
        let like = match self.basis {
            Basis::ProjectAndModel => "in this project with this model",
            Basis::Project => "in this project",
            Basis::Model => "with this model",
            Basis::Steps => "with a similar number of steps",
        };
        format!("From {} finished sessions {like}, from start to end, waiting included", self.from)
    }
}

/// The whole room in one breath. The counts of agents add up to the number it starts with.
fn breath(store: &Store, now: Millis, cards: &[Card]) -> Vec<Phrase> {
    let plain = |text: String| (text, Mood::Plain);
    let mut phrases = Vec::new();
    let live = |card: &&Card| card.is_live();
    let (mut agents, mut asking, mut stuck) = (0, 0, 0);
    for card in cards.iter().filter(live) {
        for member in card.members.iter().filter(|member| member.run.is_live()) {
            agents += 1;
            let silent = store.session(&member.id).is_some_and(|known| now - known.last_activity >= QUIET);
            match () {
                () if member.waiting => asking += 1,
                () if silent || repeats(store, &member.id).is_some() => stuck += 1,
                () => {}
            }
        }
    }
    if agents == 0 {
        phrases.push(plain("Nothing is running.".to_owned()));
    } else {
        let projects = cards.iter().filter(live).map(|card| card.project.as_str()).collect::<FxHashSet<_>>().len();
        phrases.push(plain(format!("{} in {}. ", count(agents, "agent"), count(projects, "project"))));
        let mut groups = Vec::new();
        if asking > 0 {
            groups.push((format!("{asking} need{} you", if asking == 1 { "s" } else { "" }), Mood::Ask));
        }
        if stuck > 0 {
            groups.push((format!("{stuck} look{} stuck", if stuck == 1 { "s" } else { "" }), Mood::Warn));
        }
        groups.push(match (agents - asking - stuck, groups.is_empty()) {
            (0, _) => (String::new(), Mood::Plain),
            (1, true) => ("It is moving".to_owned(), Mood::Plain),
            (_, true) => ("All are moving".to_owned(), Mood::Plain),
            (1, false) => ("the other one is moving".to_owned(), Mood::Plain),
            (_, false) => ("the rest are moving".to_owned(), Mood::Plain),
        });
        groups.retain(|(text, _)| !text.is_empty());
        let last = groups.len() - 1;
        for (ix, group) in groups.into_iter().enumerate() {
            phrases.push(group);
            phrases.push(plain(if ix == last { "." } else { ", " }.to_owned()));
        }
    }
    let ended = |mood| cards.iter().filter(|card| card.lane == Lane::Yours && card.next.mood == mood).count();
    let (broken, ready) = (ended(Mood::Bad), ended(Mood::Good));
    if broken > 0 {
        phrases.push(plain(" ".to_owned()));
        phrases.push((format!("{broken} failed"), Mood::Bad));
        phrases.push(plain(".".to_owned()));
    }
    if ready > 0 {
        phrases.push(plain(format!(" {ready} finished and {} to be read.", if ready == 1 { "waits" } else { "wait" })));
    }
    let (spent, whole) = spent(store, now);
    if spent >= 0.005 {
        phrases.push(plain(format!(" {}${spent:.2} this hour.", if whole { "" } else { "At least " })));
    }
    phrases
}

/// Cost of the steps that ended in the last hour, and whether every transcript that could add to it is loaded.
fn spent(store: &Store, now: Millis) -> (f64, bool) {
    let recent = store.sessions.values().filter(|session| now - session.last_activity <= HOUR);
    recent.fold((0.0, true), |(sum, whole), session| {
        let known = store.transcript(&session.info.id).is_some_and(|known| known.loaded);
        let steps = assistants(store, &session.info.id)
            .filter(|(time, _)| time.completed.is_some_and(|at| now - at <= HOUR))
            .filter_map(|(_, assistant)| assistant.cost)
            .sum::<f64>();
        (sum + steps, whole && (known || session.info.cost == 0.0))
    })
}

/// The last exchange of a session, for a look without opening it.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Peek {
    pub asked: Option<String>,
    pub said: Option<String>,
    /// The last actions, newest last.
    pub did: Vec<String>,
}

pub fn peek(store: &Store, id: &str, say: &dyn Fn(&ToolPart) -> String) -> Peek {
    let messages = store.transcript(id).map(|known| known.messages.as_slice()).unwrap_or_default();
    let asked = messages.iter().rev().find_map(|message| match &message.body {
        MessageBody::User { text, .. } if !text.trim().is_empty() => Some(text.trim().to_owned()),
        _ => None,
    });
    let mut did: Vec<String> = tools(store, id).rev().take(4).map(say).collect();
    did.reverse();
    Peek { asked, said: last_words(store, id), did }
}

fn first_line(text: &str) -> &str {
    text.trim().lines().next().unwrap_or_default()
}

fn first_sentence(text: &str) -> String {
    let line = first_line(text).replace(['`', '*'], "");
    match line.find(". ") {
        Some(end) => line[..end].to_owned(),
        None => line.trim_end_matches(['.', ':']).to_owned(),
    }
}

fn list(names: &[&str]) -> String {
    match names {
        [] => String::new(),
        [one] => (*one).to_owned(),
        [one, two] => format!("{one} and {two}"),
        [one, rest @ ..] => format!("{one} and {} others", rest.len()),
    }
}

fn count(number: usize, what: &str) -> String {
    format!("{number} {what}{}", if number == 1 { "" } else { "s" })
}

fn whole(ms: Millis) -> u64 {
    (ms / MINUTE).round().max(1.0) as u64
}

/// "under 1m", "9m", "1h 20m".
pub fn minutes(ms: Millis) -> String {
    match (ms / MINUTE).round().max(0.0) as u64 {
        0 => "under 1m".to_owned(),
        minutes @ 1..60 => format!("{minutes}m"),
        minutes => format!("{}h {:02}m", minutes / 60, minutes % 60),
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Place {
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub height: f32,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Plan {
    pub heads: Vec<(Lane, Place)>,
    pub cards: Vec<(Id, Place)>,
    pub height: f32,
}

/// Sizes the plan is made with, so large type can use larger ones.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Measures {
    pub column: f32,
    pub gap: f32,
    pub head: f32,
    /// Room for the sentence an empty lane shows.
    pub empty: f32,
}

/// Lanes side by side when they fit, in two stacks when they do not, else in one.
pub fn plan(board: &Board, width: f32, sizes: Measures, height: &dyn Fn(&Card) -> f32) -> Plan {
    let stacks: Vec<Vec<Lane>> = match (width + sizes.gap) / (sizes.column + sizes.gap) {
        fit if fit >= 4.0 => Lane::ALL.iter().map(|lane| vec![*lane]).collect(),
        fit if fit >= 2.0 => vec![vec![Lane::Yours, Lane::Quiet], vec![Lane::Working, Lane::Done]],
        _ => vec![Lane::ALL.to_vec()],
    };
    let across = stacks.len() as f32;
    let column = ((width - sizes.gap * (across - 1.0)) / across).max(0.0).floor();
    let single = stacks.len() == 1;
    let mut plan = Plan::default();
    for (ix, lanes) in stacks.into_iter().enumerate() {
        let x = ix as f32 * (column + sizes.gap);
        let mut y = 0.0;
        for lane in lanes {
            let mut cards = board.lane(lane).peekable();
            let empty = cards.peek().is_none();
            if single && empty {
                continue;
            }
            plan.heads.push((lane, Place { x, y, width: column, height: sizes.head }));
            y += sizes.head;
            for card in cards {
                let height = height(card);
                plan.cards.push((card.id.clone(), Place { x, y, width: column, height }));
                y += height + sizes.gap;
            }
            y += if empty { sizes.empty } else { sizes.gap };
        }
        plan.height = plan.height.max(y);
    }
    plan
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Way {
    Up,
    Down,
    Left,
    Right,
}

impl Plan {
    /// The card an arrow key leads to from `from`: the nearest one that way.
    pub fn step(&self, from: Option<&Id>, way: Way) -> Option<Id> {
        let Some((_, at)) = from.and_then(|id| self.cards.iter().find(|(known, _)| known == id)) else {
            return self.cards.first().map(|(id, _)| id.clone());
        };
        let far = |place: &Place| match way {
            Way::Up | Way::Down if place.x != at.x => None,
            Way::Up => (place.y < at.y).then_some(at.y - place.y),
            Way::Down => (place.y > at.y).then_some(place.y - at.y),
            Way::Left if place.x >= at.x => None,
            Way::Right if place.x <= at.x => None,
            Way::Left | Way::Right => Some((place.x - at.x).abs() * 1_000.0 + (place.y - at.y).abs()),
        };
        let reachable = self.cards.iter().filter_map(|(id, place)| Some((id, far(place)?)));
        reachable.min_by(|a, b| a.1.total_cmp(&b.1)).map(|(id, _)| id.clone())
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;
    use crate::busy::{self, *};

    const NOW: f64 = 1_767_225_600_000.0;

    fn say(tool: &ToolPart) -> String {
        tool.name.clone()
    }

    fn at(seconds: f64) -> Store {
        let seed = busy::seed(NOW);
        let mut store = Store::default();
        store.set_sessions(seed.sessions);
        for (session, messages) in seed.messages {
            store.set_messages(&session, messages, None);
        }
        store.projects = seed.projects;
        store.models = seed.models;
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

    fn board(store: &Store, seconds: f64) -> Board {
        Board::of(store, NOW + seconds * 1_000.0, &FxHashMap::default(), &say)
    }

    fn lane(store: &Store, seconds: f64, id: &str) -> Lane {
        board(store, seconds).card(id).expect("card").lane
    }

    #[test]
    fn cards_sit_with_whoever_has_the_next_move() {
        let store = at(30.0);
        assert_eq!(lane(&store, 30.0, REFRESH), Lane::Working);
        assert_eq!(lane(&store, 30.0, SEARCH), Lane::Working);
        assert_eq!(lane(&store, 30.0, RENAME), Lane::Quiet);
        assert_eq!(lane(&store, 30.0, ROUTER), Lane::Yours);
        assert_eq!(lane(&store, 30.0, WIZARD), Lane::Yours);
        assert_eq!(lane(&store, 30.0, MIGRATE), Lane::Yours);
        assert_eq!(lane(&store, 30.0, UPLOAD), Lane::Yours);
        assert!(board(&store, 30.0).card(DONE_STORE).is_none(), "older than a day");
        assert!(board(&store, 30.0).card(REFRESH_SERVER).is_none(), "subagents have no card of their own");
    }

    #[test]
    fn looking_at_a_finished_session_moves_it_to_done() {
        let store = at(30.0);
        let seen = FxHashMap::from_iter([(Id::from(UPLOAD), NOW + 30_000.0), (Id::from(MIGRATE), NOW + 30_000.0)]);
        let board = Board::of(&store, NOW + 31_000.0, &seen, &say);
        assert_eq!(board.card(UPLOAD).expect("card").lane, Lane::Done);
        assert_eq!(board.card(MIGRATE).expect("card").lane, Lane::Done);
        assert_eq!(board.card(ROUTER).expect("card").lane, Lane::Yours, "a request stays until it is answered");
    }

    #[test]
    fn next_says_what_each_one_waits_for() {
        let store = at(60.0);
        let board = board(&store, 60.0);
        let next = |id: &str| board.card(id).expect("card").next.text.clone();
        assert_eq!(next(ROUTER), "Allow or deny: rm -rf dist, and 1 more");
        assert_eq!(next(WIZARD), "Needs your answer: How should the import work?");
        assert_eq!(next(MIGRATE), "Failed: The provider is overloaded and 5 retries failed");
        assert_eq!(next(UPLOAD), CLAIM.trim_end_matches('.'));
        assert_eq!(next(REFRESH), "Server side and Client side still have to report back");
        assert!(next(RENAME).starts_with("Check on it: nothing heard for 10m"), "{}", next(RENAME));
        assert!(next(SEARCH).ends_with(LOOP_COMMAND) && next(SEARCH).starts_with("Failed the same command"));
    }

    #[test]
    fn the_breath_adds_up() {
        let store = at(30.0);
        let text = board(&store, 30.0).sentence();
        assert!(text.starts_with("9 agents in 3 projects. 2 need you, 2 look stuck, the rest are moving."), "{text}");
        assert!(text.contains(" 1 failed.") && text.ends_with(" this hour."), "{text}");
        assert_eq!(board(&Store::default(), 0.0).sentence(), "Nothing is running.");
    }

    #[test]
    fn the_hour_cost_says_when_it_does_not_know_everything() {
        let mut store = at(30.0);
        assert!(!board(&store, 30.0).sentence().contains("At least"));
        store.transcripts.remove(DONE_TABLE);
        assert!(board(&store, 30.0).sentence().contains("At least $"));
    }

    #[test]
    fn forecasts_need_three_finished_sessions() {
        let store = at(30.0);
        let board = board(&store, 30.0);
        let forecast = board.card(REFRESH).expect("card").forecast.expect("harbor has finished sessions");
        assert!(forecast.from >= 3 && forecast.low <= forecast.high);
        assert!(forecast.text(9.0 * MINUTE).ends_with("now 9m in"));
        assert!(board.card(UPLOAD).expect("card").forecast.is_none(), "it already ended");
        let past = |took| Past { project: "harbor".into(), model: "x".into(), took: took * MINUTE, steps: None };
        let card = board.card(REFRESH).expect("card");
        assert_eq!(super::forecast(&[past(6.0), past(14.0)], card, 4), None);
        let three = super::forecast(&[past(6.0), past(14.0), past(9.0)], card, 4).expect("enough");
        assert_eq!(three.text(9.0 * MINUTE), "Usually 6 to 14m, now 9m in");
        assert_eq!(three.basis, Basis::Project);
    }

    #[test]
    fn trace_and_churn_come_from_the_transcripts() {
        let store = at(60.0);
        let board = board(&store, 60.0);
        let refresh = board.card(REFRESH).expect("card");
        assert!(refresh.trace[SLOTS - 1].actions > 0);
        assert_eq!(refresh.members.len(), 4);
        assert!(refresh.churn.files >= 4 && refresh.churn.added > 10, "{:?}", refresh.churn);
        let rename = board.card(RENAME).expect("card");
        assert!(rename.trace[SLOTS - 4..].iter().all(|slot| slot.actions == 0), "a hung agent leaves a flat line");
    }

    fn tool(name: &str, input: Value, metadata: Value) -> ToolPart {
        let state = ToolState::Completed { input, content: Vec::new(), metadata };
        ToolPart { id: name.into(), name: name.into(), state, time: PartTime::default() }
    }

    #[test]
    fn counts_lines_from_every_shape_of_edit() {
        let server =
            tool("edit", json!({"path": "a"}), json!({"files": [{"file": "a", "additions": 3, "deletions": 1}]}));
        assert_eq!(lines(&server), [("a".to_owned(), 3, 1)]);
        let text = tool("edit", json!({"filePath": "b", "oldText": "x\ny\nz", "newText": "x\nq\nr\nz"}), Value::Null);
        assert_eq!(lines(&text), [("b".to_owned(), 2, 1)]);
        let write = tool("write", json!({"path": "c", "content": "one\ntwo"}), Value::Null);
        assert_eq!(lines(&write), [("c".to_owned(), 2, 0)]);
    }

    #[test]
    fn a_todo_list_decides_what_is_next() {
        let mut store = at(0.0);
        let id = Id::from(SEARCH);
        let todo = |status: &str| json!({"content": "Measure it", "status": status});
        let list = json!({"todos": [todo("completed"), todo("completed"), todo("in_progress"), todo("cancelled")]});
        let body = MessageBody::Assistant(Assistant {
            content: vec![Part::Tool(tool("todowrite", list, Value::Null))],
            ..Default::default()
        });
        let message = Message { id: "msg_todo".into(), time: MessageTime::default(), body };
        store.set_messages(&id, vec![message], None);
        let card = board(&store, 0.0).card(SEARCH).expect("card").clone();
        assert_eq!(card.todos, Some((2, 3)));
        assert_eq!(card.next.text, "Will finish its last to-do, 2 of 3 done");
    }

    const SIZES: Measures = Measures { column: 250.0, gap: 10.0, head: 30.0, empty: 40.0 };

    #[test]
    fn lanes_stack_when_there_is_no_room() {
        let store = at(30.0);
        let board = board(&store, 30.0);
        let columns = |width| {
            let plan = plan(&board, width, SIZES, &|_| 100.0);
            assert_eq!(plan.cards.len(), board.cards.len());
            assert!(plan.cards.iter().all(|(_, place)| place.x + place.width <= width));
            plan.heads.iter().map(|(_, place)| place.x as i32).collect::<FxHashSet<_>>().len()
        };
        assert_eq!((columns(1_100.0), columns(700.0), columns(280.0)), (4, 2, 1));
    }

    #[test]
    fn arrows_reach_the_nearest_card() {
        let store = at(30.0);
        let board = board(&store, 30.0);
        let plan = plan(&board, 1_100.0, SIZES, &|_| 100.0);
        let first = plan.step(None, Way::Down).expect("a card");
        assert_eq!(board.card(&first).expect("card").lane, Lane::Yours);
        let below = plan.step(Some(&first), Way::Down).expect("a second card");
        assert_eq!(plan.step(Some(&below), Way::Up), Some(first.clone()));
        let right = plan.step(Some(&first), Way::Right).expect("a card to the right");
        assert_eq!(board.card(&right).expect("card").lane, Lane::Working);
        assert_eq!(plan.step(Some(&first), Way::Left), None);
    }

    #[test]
    fn peek_shows_the_last_exchange() {
        let store = at(30.0);
        let peek = peek(&store, UPLOAD, &say);
        assert!(peek.asked.expect("a prompt").starts_with("The upload queue test fails"));
        assert!(peek.said.expect("an answer").starts_with(CLAIM));
        assert_eq!(peek.did.len(), 4);
    }
}
