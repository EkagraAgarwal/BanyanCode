//! A search index over sessions, messages, reasoning, tool calls and touched files.
//!
//! It only knows what it was handed: the server has no message search. [`read`] turns a message into the
//! texts worth finding, [`Index::put`] files them, and putting a message again costs only what changed in it.

mod query;
mod words;

use std::collections::BTreeMap;
use std::hash::{Hash, Hasher};
use std::ops::{Bound, Range};
use std::sync::Arc;

use rustc_hash::{FxHashMap, FxHasher};
use serde_json::Value;

pub use query::{Clock, Filter, Query, State, Term, Test, date, filter, has, toggle};

use crate::model::*;

/// Of a longer text only the start and the end can be found. Errors tend to be at the end.
const START: usize = 24 * 1024;
const END: usize = 8 * 1024;

/// What the user searches by, in the order their matches count.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Kind {
    Session,
    Message,
    Tool,
    Files,
    Thinking,
}

/// One findable text of a message.
#[derive(Clone, Debug, Hash)]
pub struct Text {
    pub kind: Kind,
    /// The tool call's id, to go straight to it.
    pub call: Option<String>,
    pub tool: Option<String>,
    /// The agent that wrote it. None is the user or the app itself.
    pub agent: Option<String>,
    pub mine: bool,
    pub failed: bool,
    pub running: bool,
    at: u64,
    /// What a tool call was for: its command, path or question.
    pub label: String,
    pub body: String,
    pub files: Vec<String>,
}

impl Text {
    pub fn at(&self) -> Millis {
        f64::from_bits(self.at)
    }

    fn new(kind: Kind, at: Millis, body: String) -> Self {
        Self {
            kind,
            call: None,
            tool: None,
            agent: None,
            mine: false,
            failed: false,
            running: false,
            at: at.to_bits(),
            label: String::new(),
            body: clip(body),
            files: Vec::new(),
        }
    }

    fn stamp(&self) -> u64 {
        let mut hasher = FxHasher::default();
        self.hash(&mut hasher);
        hasher.finish()
    }
}

fn clip(text: String) -> String {
    if text.len() <= START + END {
        return text;
    }
    let (start, end) = (words::floor(&text, START), words::floor(&text, text.len() - END));
    format!("{}\n…\n{}", &text[..start], &text[end..])
}

/// Changes whenever something findable in the message does. Much cheaper than reading it.
pub fn stamp(message: &Message) -> u64 {
    let mut hasher = FxHasher::default();
    message.time.created.to_bits().hash(&mut hasher);
    message.time.completed.map(f64::to_bits).hash(&mut hasher);
    match &message.body {
        MessageBody::Assistant(assistant) => {
            assistant.error.is_some().hash(&mut hasher);
            for part in &assistant.content {
                match part {
                    Part::Text { text } | Part::Reasoning { text, .. } => text.len().hash(&mut hasher),
                    Part::Tool(part) => {
                        (std::mem::discriminant(&part.state), part.time.completed.map(f64::to_bits)).hash(&mut hasher)
                    }
                    Part::Unknown => {}
                }
            }
        }
        MessageBody::Shell { status, .. } => status.hash(&mut hasher),
        MessageBody::Compaction { status, summary, .. } => (status, summary.len()).hash(&mut hasher),
        MessageBody::User { text, .. } => text.len().hash(&mut hasher),
        _ => {}
    }
    hasher.finish()
}

/// Everything in a message a person could search for.
pub fn read(message: &Message) -> Vec<Text> {
    let at = message.time.created;
    match &message.body {
        MessageBody::User { text, files } => {
            let names = files.iter().filter_map(|file| file.name.as_deref());
            let body = std::iter::once(text.as_str()).chain(names).collect::<Vec<_>>().join("\n");
            vec![Text { mine: true, ..Text::new(Kind::Message, at, body) }]
        }
        MessageBody::Assistant(assistant) => read_assistant(assistant, message.time),
        MessageBody::Synthetic { text, description } | MessageBody::System { text, description } => {
            let body = [description.as_deref().unwrap_or_default(), text].join("\n");
            vec![Text::new(Kind::Message, at, body.trim().to_owned())]
        }
        MessageBody::Shell { command, exit, output, status, .. } => {
            let body = output.as_ref().map(|output| output.output.clone()).unwrap_or_default();
            vec![Text {
                tool: Some("shell".to_owned()),
                label: command.clone(),
                mine: true,
                failed: exit.is_some_and(|exit| exit != 0.0),
                running: status == "running",
                ..Text::new(Kind::Tool, message.time.completed.unwrap_or(at), body)
            }]
        }
        MessageBody::Compaction { summary, .. } if !summary.is_empty() => {
            vec![Text::new(Kind::Message, at, summary.clone())]
        }
        MessageBody::Idle { error: Some(error), .. } => {
            vec![Text { failed: true, ..Text::new(Kind::Message, at, error.message.clone()) }]
        }
        _ => Vec::new(),
    }
}

fn read_assistant(assistant: &Assistant, time: MessageTime) -> Vec<Text> {
    let agent = Some(assistant.agent.clone()).filter(|agent| !agent.is_empty());
    let mut texts: Vec<Text> = assistant
        .content
        .iter()
        .filter_map(|part| match part {
            Part::Text { text } => Some(Text::new(Kind::Message, time.created, text.clone())),
            Part::Reasoning { text, .. } => Some(Text::new(Kind::Thinking, time.created, text.clone())),
            Part::Tool(part) => Some(read_tool(part, time)),
            Part::Unknown => None,
        })
        .collect();
    if let Some(error) = &assistant.error {
        texts.push(Text {
            failed: true,
            ..Text::new(Kind::Message, time.completed.unwrap_or(time.created), error.message.clone())
        });
    }
    let files = assistant.snapshot.iter().flat_map(|snapshot| &snapshot.files).cloned().collect::<Vec<_>>();
    if !files.is_empty() {
        let at = time.completed.unwrap_or(time.created);
        texts.push(Text { files: files.clone(), ..Text::new(Kind::Files, at, files.join("\n")) });
    }
    for text in &mut texts {
        text.agent = agent.clone();
    }
    texts
}

fn read_tool(part: &ToolPart, time: MessageTime) -> Text {
    let mut seen = Input::default();
    if let Some(input) = part.state.input() {
        seen.read("", input);
    }
    let label = seen.label(ToolKind::of(&part.name));
    let mut body = Vec::new();
    if let ToolState::Error { error, .. } = &part.state {
        body.push(error.message.clone());
    }
    body.extend(seen.values.into_iter().map(|(_, value)| value).filter(|value| *value != label));
    let output = part.state.text();
    if !output.is_empty() {
        body.push(output);
    }
    // A command that ends with an error still completes as a tool call.
    let exit = part.state.metadata().and_then(|known| known.get("exit").or_else(|| known.get("exitCode"))?.as_i64());
    let exit = exit.filter(|code| *code != 0 && ToolKind::of(&part.name) == ToolKind::Shell);
    let started = if part.time.created > 0.0 { part.time.created } else { time.created };
    Text {
        call: Some(part.id.clone()),
        tool: Some(part.name.clone()),
        failed: matches!(part.state, ToolState::Error { .. }) || exit.is_some(),
        running: part.state.is_live(),
        label,
        files: seen.files,
        ..Text::new(Kind::Tool, part.time.completed.unwrap_or(started), body.join("\n"))
    }
}

const PATHS: [&str; 4] = ["path", "filePath", "file_path", "file"];

/// The texts inside a tool call's input.
#[derive(Default)]
struct Input {
    values: Vec<(String, String)>,
    files: Vec<String>,
}

impl Input {
    fn read(&mut self, key: &str, value: &Value) {
        match value {
            Value::String(text) if !text.trim().is_empty() => {
                if PATHS.contains(&key) {
                    self.files.push(text.clone());
                }
                self.files.extend(text.lines().filter_map(patched).map(str::to_owned));
                self.values.push((key.to_owned(), text.clone()));
            }
            Value::Array(items) => items.iter().for_each(|item| self.read(key, item)),
            Value::Object(map) => map.iter().for_each(|(key, value)| self.read(key, value)),
            _ => {}
        }
    }

    fn label(&self, kind: ToolKind) -> String {
        let first: &[&str] = match kind {
            ToolKind::Shell | ToolKind::Verify => &["command", "code", "kind", "check"],
            ToolKind::Search => &["pattern", "query", "symbol", "name"],
            ToolKind::Web => &["url", "query"],
            ToolKind::Agent => &["title", "description"],
            ToolKind::Read | ToolKind::Edit | ToolKind::Other => &[],
        };
        let find = |key: &&str| self.values.iter().find(|(known, _)| known == key).map(|(_, value)| value.clone());
        let named = first.iter().chain(&PATHS).chain(&["title", "description", "name", "query"]).find_map(find);
        named.or_else(|| self.files.first().cloned()).unwrap_or_default()
    }
}

/// The file a line of a patch is about.
fn patched(line: &str) -> Option<&str> {
    let rest = line.strip_prefix("*** ")?;
    ["Update File: ", "Add File: ", "Delete File: ", "Move to: "].iter().find_map(|start| rest.strip_prefix(start))
}

/// What a session is found by.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Card {
    pub title: String,
    pub agent: Option<String>,
    pub parent: Option<Id>,
    pub folder: String,
    pub updated: Millis,
}

impl Card {
    pub fn of(info: &SessionInfo) -> Self {
        let folder = info.location.directory.rsplit(['/', '\\']).find(|part| !part.is_empty()).unwrap_or_default();
        Self {
            title: info.title.clone().filter(|title| !title.is_empty()).unwrap_or_else(|| "Untitled session".into()),
            agent: info.agent.clone(),
            parent: info.parent.clone(),
            folder: folder.to_owned(),
            updated: info.time.updated,
        }
    }
}

struct Doc {
    session: u32,
    /// None is the session itself.
    message: Option<Id>,
    text: Text,
    /// The agent's name, as a number.
    who: Option<u32>,
    stamp: u64,
    /// Word numbers, each with its lowest bit set when the word is in the label.
    words: Box<[u32]>,
}

struct Room {
    id: Id,
    card: Card,
    doc: u32,
    /// Messages in the order they were written.
    order: Vec<(Millis, Id)>,
    docs: FxHashMap<Id, Vec<u32>>,
}

/// A name with how often it occurs.
struct Name {
    text: String,
    count: usize,
}

#[derive(Default)]
pub struct Index {
    docs: Vec<Option<Doc>>,
    free: Vec<u32>,
    rooms: Vec<Option<Room>>,
    room_of: FxHashMap<Id, u32>,
    words: FxHashMap<Arc<str>, u32>,
    /// The same words in order, for the ones that start alike.
    ordered: BTreeMap<Arc<str>, u32>,
    /// For each word the documents that hold it, lowest first, with the same lowest bit as [`Doc::words`].
    found_in: Vec<Vec<u32>>,
    names: Vec<Name>,
}

#[derive(Clone, Debug, Default)]
pub struct Found {
    pub groups: Vec<Group>,
    /// All matches, also those over the limit.
    pub total: usize,
    pub sessions: usize,
}

/// The matches in one session, best first.
#[derive(Clone, Debug)]
pub struct Group {
    pub session: Id,
    pub title: String,
    /// The title of the session this one works for.
    pub parent: Option<String>,
    pub total: usize,
    pub hits: Vec<Hit>,
}

#[derive(Clone, Debug)]
pub struct Hit {
    doc: u32,
    pub session: Id,
    /// None is the session itself.
    pub message: Option<Id>,
    pub call: Option<String>,
    pub kind: Kind,
    pub tool: Option<String>,
    pub agent: Option<String>,
    pub mine: bool,
    pub failed: bool,
    pub running: bool,
    pub at: Millis,
    pub label: String,
    pub label_marks: Vec<Range<usize>>,
    /// One line around the first match.
    pub snippet: String,
    pub snippet_marks: Vec<Range<usize>>,
}

/// A text shown to read, around a match or near it.
#[derive(Clone, Debug)]
pub struct Excerpt {
    pub hit: bool,
    pub kind: Kind,
    pub tool: Option<String>,
    pub agent: Option<String>,
    pub mine: bool,
    pub failed: bool,
    pub at: Millis,
    pub label: String,
    pub label_marks: Vec<Range<usize>>,
    pub text: String,
    pub marks: Vec<Range<usize>>,
}

/// A filter to offer under the field.
#[derive(Clone, Debug, PartialEq)]
pub struct Chip {
    pub filter: String,
    pub on: bool,
}

/// Most matches a search returns.
const LIMIT: usize = 200;
const SNIPPET: usize = 180;
const CHIPS: usize = 9;

impl Index {
    pub fn put_session(&mut self, id: &Id, card: Card) {
        let room = match self.room_of.get(id) {
            Some(&room) => room,
            None => {
                let room = self.rooms.len() as u32;
                self.rooms.push(None);
                self.room_of.insert(id.clone(), room);
                room
            }
        };
        let text = Text {
            agent: card.agent.clone(),
            label: card.title.clone(),
            ..Text::new(Kind::Session, card.updated, card.folder.clone())
        };
        match &mut self.rooms[room as usize] {
            Some(known) => {
                known.card = card;
                let doc = known.doc;
                self.change(doc, text);
            }
            None => {
                let doc = self.add(room, None, text);
                let known = Room { id: id.clone(), card, doc, order: Vec::new(), docs: FxHashMap::default() };
                self.rooms[room as usize] = Some(known);
            }
        }
    }

    /// Files a message, or what changed in it. Its session must be known.
    pub fn put(&mut self, session: &Id, message: &Id, created: Millis, mut texts: Vec<Text>) {
        let Some((slot, room)) = self.room_mut(session) else { return };
        // What a subagent was told comes from its lead, not from the user.
        if let Some(parent) = room.card.parent.clone() {
            let lead = self.room(&parent).and_then(|lead| lead.card.agent.clone());
            for text in texts.iter_mut().filter(|text| text.mine) {
                text.mine = false;
                text.agent = lead.clone();
            }
        }
        let known = self.room_mut(session).and_then(|(_, room)| room.docs.remove(message)).unwrap_or_default();
        let mut docs = Vec::with_capacity(texts.len());
        let fresh = known.is_empty();
        let mut known = known.into_iter();
        for text in texts {
            match known.next() {
                Some(doc) => {
                    self.change(doc, text);
                    docs.push(doc);
                }
                None => docs.push(self.add(slot, Some(message.clone()), text)),
            }
        }
        known.for_each(|doc| self.drop_doc(doc));
        let Some((_, room)) = self.room_mut(session) else { return };
        if docs.is_empty() {
            room.order.retain(|(_, id)| id != message);
            return;
        }
        if fresh {
            let at = room.order.partition_point(|(at, _)| *at <= created);
            room.order.insert(at, (created, message.clone()));
        }
        room.docs.insert(message.clone(), docs);
    }

    pub fn remove(&mut self, session: &Id, message: &Id) {
        let Some((_, room)) = self.room_mut(session) else { return };
        let Some(docs) = room.docs.remove(message) else { return };
        room.order.retain(|(_, id)| id != message);
        docs.into_iter().for_each(|doc| self.drop_doc(doc));
    }

    pub fn remove_session(&mut self, session: &Id) {
        let Some(room) = self.room_of.remove(session).and_then(|slot| self.rooms[slot as usize].take()) else {
            return;
        };
        self.drop_doc(room.doc);
        room.docs.into_values().flatten().for_each(|doc| self.drop_doc(doc));
    }

    /// Messages that can be found.
    pub fn messages(&self) -> usize {
        self.rooms.iter().flatten().map(|room| room.order.len()).sum()
    }

    fn room(&self, id: &str) -> Option<&Room> {
        self.rooms[*self.room_of.get(id)? as usize].as_ref()
    }

    fn room_mut(&mut self, id: &Id) -> Option<(u32, &mut Room)> {
        let slot = *self.room_of.get(id)?;
        Some((slot, self.rooms[slot as usize].as_mut()?))
    }

    fn doc(&self, doc: u32) -> Option<&Doc> {
        self.docs.get(doc as usize)?.as_ref()
    }

    fn add(&mut self, session: u32, message: Option<Id>, text: Text) -> u32 {
        let doc = self.free.pop().unwrap_or_else(|| {
            self.docs.push(None);
            self.docs.len() as u32 - 1
        });
        let words = self.words_in(&text);
        for &word in &words {
            insert(&mut self.found_in[(word >> 1) as usize], doc << 1 | word & 1);
        }
        let who = self.name(text.agent.as_deref());
        let stamp = text.stamp();
        self.docs[doc as usize] = Some(Doc { session, message, who, stamp, words, text });
        doc
    }

    fn change(&mut self, id: u32, text: Text) {
        let stamp = text.stamp();
        let Some(known) = self.docs[id as usize].take() else { return };
        if known.stamp == stamp {
            self.docs[id as usize] = Some(known);
            return;
        }
        let words = self.words_in(&text);
        let mut old = known.words.iter().copied().peekable();
        let mut new = words.iter().copied().peekable();
        loop {
            match (old.peek().copied(), new.peek().copied()) {
                (None, None) => break,
                (Some(a), Some(b)) if a == b => {
                    old.next();
                    new.next();
                }
                (Some(a), b) if b.is_none_or(|b| a < b) => {
                    remove(&mut self.found_in[(a >> 1) as usize], id << 1 | a & 1);
                    old.next();
                }
                (_, Some(b)) => {
                    insert(&mut self.found_in[(b >> 1) as usize], id << 1 | b & 1);
                    new.next();
                }
                (Some(_), None) => break,
            }
        }
        self.forget_name(known.who);
        let who = self.name(text.agent.as_deref());
        self.docs[id as usize] = Some(Doc { who, stamp, words, text, ..known });
    }

    fn drop_doc(&mut self, id: u32) {
        let Some(doc) = self.docs[id as usize].take() else { return };
        for &word in &doc.words {
            remove(&mut self.found_in[(word >> 1) as usize], id << 1 | word & 1);
        }
        self.forget_name(doc.who);
        self.free.push(id);
    }

    fn name(&mut self, name: Option<&str>) -> Option<u32> {
        let name = name?;
        let at = self.names.iter().position(|known| known.text == name).unwrap_or_else(|| {
            self.names.push(Name { text: name.to_owned(), count: 0 });
            self.names.len() - 1
        });
        self.names[at].count += 1;
        Some(at as u32)
    }

    fn forget_name(&mut self, name: Option<u32>) {
        if let Some(name) = name {
            self.names[name as usize].count -= 1;
        }
    }

    fn words_in(&mut self, text: &Text) -> Box<[u32]> {
        let mut found = Vec::new();
        for (part, bit) in [(&text.label, 1), (&text.body, 0)] {
            words::split(part, true, |word, _| found.push(self.word(word) << 1 | bit));
        }
        found.sort_unstable();
        // A word in both the label and the body counts as one in the label.
        found.dedup_by(|next, kept| {
            let same = *next >> 1 == *kept >> 1;
            if same {
                *kept |= *next;
            }
            same
        });
        found.into()
    }

    fn word(&mut self, word: &str) -> u32 {
        if let Some(&known) = self.words.get(word) {
            return known;
        }
        let (word, number) = (Arc::<str>::from(word), self.found_in.len() as u32);
        self.words.insert(word.clone(), number);
        self.ordered.insert(word, number);
        self.found_in.push(Vec::new());
        number
    }

    /// Every document that fits, with how well.
    fn matching(&self, query: &Query) -> Vec<(f32, u32)> {
        let mut phrases = Vec::new();
        let mut wanted: Vec<(String, bool)> = Vec::new();
        for term in &query.terms {
            match term {
                Term::Word(word) => wanted.push((word.clone(), true)),
                Term::Phrase(phrase) => {
                    let from = wanted.len();
                    words::split(phrase, false, |word, _| wanted.push((word.to_owned(), false)));
                    // The last word may still be half typed, or go on as a file name does.
                    if let Some(last) = wanted[from..].last_mut() {
                        last.1 = true;
                    }
                    phrases.push(phrase.as_str());
                }
            }
        }
        // How many of the words each document has so far, and how much they count.
        let mut tally: Vec<(u8, u16)> = vec![(0, 0); self.docs.len()];
        wanted.truncate(usize::from(u8::MAX));
        for (nth, (word, open)) in wanted.iter().enumerate() {
            let nth = nth as u8;
            let mut count = |list: &[u32], points: u16| {
                for &entry in list {
                    let slot = &mut tally[(entry >> 1) as usize];
                    if slot.0 == nth {
                        *slot = (nth + 1, slot.1 + points + (entry & 1) as u16 * points);
                    }
                }
            };
            if let Some(&exact) = self.words.get(word.as_str()) {
                count(&self.found_in[exact as usize], 4);
            }
            if *open {
                let from = (Bound::Included(word.as_str()), Bound::Unbounded);
                for (known, &number) in self.ordered.range::<str, _>(from) {
                    if !known.starts_with(word) {
                        break;
                    }
                    if known.len() > word.len() {
                        count(&self.found_in[number as usize], 2);
                    }
                }
            }
        }
        let needed = wanted.len() as u8;
        let filters = Filters::new(self, &query.filters);
        let mut fits = Vec::new();
        for (id, doc) in self.docs.iter().enumerate() {
            let (count, points) = tally[id];
            let Some(doc) = doc.as_ref().filter(|_| count == needed) else { continue };
            if !filters.pass(self, doc) {
                continue;
            }
            let has = |phrase: &&str| {
                words::find(&doc.text.label, phrase, 0).is_some() || words::find(&doc.text.body, phrase, 0).is_some()
            };
            if !phrases.iter().all(has) {
                continue;
            }
            let kind = match doc.text.kind {
                Kind::Session => 6.0,
                Kind::Message if doc.text.mine => 3.0,
                Kind::Message | Kind::Tool => 2.0,
                Kind::Files => 1.0,
                Kind::Thinking => 0.5,
            };
            let share = f32::from(points) / f32::from(needed.max(1));
            fits.push((if needed == 0 { 0.0 } else { share + kind }, id as u32));
        }
        fits
    }

    pub fn search(&self, query: &Query, now: Millis) -> Found {
        if query.is_empty() {
            return Found::default();
        }
        const DAYS: Millis = 3.0 * 86_400_000.0;
        let mut rooms: FxHashMap<u32, Vec<(f32, u32)>> = FxHashMap::default();
        let mut total = 0;
        for (score, id) in self.matching(query) {
            let Some(doc) = self.doc(id) else { continue };
            // Worth as much as a better word match when new, and half of that after three days.
            let fresh = 3.0 * (0.5_f64).powf((now - doc.text.at()).max(0.0) / DAYS);
            rooms.entry(doc.session).or_default().push((score + fresh as f32, id));
            total += 1;
        }
        let sessions = rooms.len();
        let each = (LIMIT / sessions.max(1)).clamp(8, LIMIT);
        let best_first = |a: &(f32, u32), b: &(f32, u32)| b.0.total_cmp(&a.0).then(b.1.cmp(&a.1));
        type Ranked = Vec<(u32, usize, Vec<(f32, u32)>)>;
        let mut ranked: Ranked = rooms
            .into_iter()
            .map(|(room, mut hits)| {
                let count = hits.len();
                if count > each {
                    hits.select_nth_unstable_by(each, best_first);
                    hits.truncate(each);
                }
                hits.sort_unstable_by(best_first);
                (room, count, hits)
            })
            .collect();
        ranked.sort_unstable_by(|a, b| best_first(&a.2[0], &b.2[0]));
        let mut left = LIMIT;
        let mut groups = Vec::new();
        for (room, count, mut hits) in ranked {
            let Some(room) = self.rooms[room as usize].as_ref().filter(|_| left > 0) else { continue };
            hits.truncate(left);
            left -= hits.len();
            groups.push(Group {
                session: room.id.clone(),
                title: room.card.title.clone(),
                parent: room.card.parent.as_ref().and_then(|id| self.room(id)).map(|lead| lead.card.title.clone()),
                total: count,
                hits: hits.into_iter().filter_map(|(_, id)| self.hit(id, query)).collect(),
            });
        }
        Found { groups, total, sessions }
    }

    /// How many matches are newer than `since`, and the newest.
    pub fn newer(&self, query: &Query, since: Millis) -> (usize, Option<Hit>) {
        if query.is_empty() {
            return (0, None);
        }
        let mut query = query.clone();
        query.filters.push(Filter { not: false, test: Test::Between(since.next_up(), Millis::INFINITY) });
        let fits = self.matching(&query);
        let at = |id: u32| self.doc(id).map_or(0.0, |doc| doc.text.at());
        let newest = fits.iter().max_by(|a, b| at(a.1).total_cmp(&at(b.1)));
        (fits.len(), newest.and_then(|&(_, id)| self.hit(id, &query)))
    }

    fn hit(&self, id: u32, query: &Query) -> Option<Hit> {
        let doc = self.doc(id)?;
        let text = &doc.text;
        let label = text.label.lines().next().unwrap_or_default().trim_end().to_owned();
        let (snippet, snippet_marks) = snippet(&text.body, query);
        Some(Hit {
            doc: id,
            session: self.rooms[doc.session as usize].as_ref()?.id.clone(),
            message: doc.message.clone(),
            call: text.call.clone(),
            kind: text.kind,
            tool: text.tool.clone(),
            agent: text.agent.clone(),
            mine: text.mine,
            failed: text.failed,
            running: text.running,
            at: text.at(),
            label_marks: marks(&label, query, usize::MAX),
            label,
            snippet,
            snippet_marks,
        })
    }

    /// The matching text with the messages before and after it.
    pub fn around(&self, hit: &Hit, query: &Query) -> Vec<Excerpt> {
        let Some(room) = self.room(&hit.session) else { return Vec::new() };
        let Some(message) = &hit.message else {
            let first = room.order.iter().rev().take(4).rev().filter_map(|(_, id)| room.docs.get(id)?.first());
            return first.filter_map(|&doc| self.excerpt(doc, false, query)).collect();
        };
        let Some(docs) = room.docs.get(message) else { return Vec::new() };
        let place = room.order.iter().position(|(_, id)| id == message);
        let near = |at: Option<usize>| at.and_then(|at| room.docs.get(&room.order.get(at)?.1)).map_or(&[][..], |d| d);
        let before = near(place.and_then(|at| at.checked_sub(1)));
        let after = near(place.map(|at| at + 1));
        let own = docs.iter().position(|&doc| doc == hit.doc).unwrap_or_default();
        let (from, to) = (own.saturating_sub(1), (own + 2).min(docs.len()));
        // A neighbour in the same message is closer than the next message.
        let lead = if from < own { &[][..] } else { &before[before.len().saturating_sub(1)..] };
        let rest = if to > own + 1 { &[][..] } else { &after[..after.len().min(1)] };
        lead.iter()
            .chain(&docs[from..to])
            .chain(rest)
            .filter_map(|&doc| self.excerpt(doc, doc == hit.doc, query))
            .collect()
    }

    fn excerpt(&self, id: u32, hit: bool, query: &Query) -> Option<Excerpt> {
        const NEAR: usize = 260;
        const SHOWN: usize = 1800;
        let text = &self.doc(id)?.text;
        let found = if hit { marks(&text.body, query, 1) } else { Vec::new() };
        let first = found.first().map_or(0, |mark| mark.start);
        let from = if first > NEAR { line_start(&text.body, first - NEAR / 2) } else { 0 };
        let to = words::floor(&text.body, from + if hit { SHOWN } else { NEAR });
        let mut shown = String::new();
        if from > 0 {
            shown.push_str("…\n");
        }
        shown.push_str(text.body[from..to].trim_end());
        if to < text.body.len() {
            shown.push('…');
        }
        Some(Excerpt {
            hit,
            kind: text.kind,
            tool: text.tool.clone(),
            agent: text.agent.clone(),
            mine: text.mine,
            failed: text.failed,
            at: text.at(),
            label_marks: if hit { marks(&text.label, query, usize::MAX) } else { Vec::new() },
            label: text.label.clone(),
            marks: if hit { marks(&shown, query, usize::MAX) } else { Vec::new() },
            text: shown,
        })
    }

    /// The filters in the query, then the ones worth adding next.
    pub fn chips(&self, raw: &str) -> Vec<Chip> {
        let half = query::unfinished(raw);
        let mut chips: Vec<Chip> = query::pieces(raw)
            .iter()
            .filter(|piece| piece.key.is_some() && !piece.value.is_empty() && half.as_ref() != Some(piece))
            .map(|piece| Chip { filter: raw[piece.range.clone()].to_owned(), on: true })
            .collect();
        let offered = match &half {
            Some(piece) => {
                let (key, value) = (piece.key.unwrap_or_default(), piece.value.to_lowercase());
                let written = &raw[piece.range.clone()];
                let values = self.values(key, &value);
                if !value.is_empty() && !values.iter().any(|known| known.eq_ignore_ascii_case(&value)) {
                    let dates = ["before", "after", "on"].contains(&key);
                    let read = !Query::parse(written, Clock::default()).filters.is_empty();
                    if read && (dates || values.is_empty()) {
                        chips.push(Chip { filter: written.to_owned(), on: true });
                    }
                }
                values.iter().map(|value| filter(key, value)).collect::<Vec<_>>()
            }
            None => {
                let agents = self.values("agent", "").into_iter().take(3).map(|name| filter("agent", &name));
                let usual = ["from:me", "is:failed", "is:edit", "tool:shell", "after:today"];
                usual.iter().map(|usual| (*usual).to_owned()).chain(agents).collect()
            }
        };
        for filter in offered {
            if !chips.iter().any(|chip| chip.filter.eq_ignore_ascii_case(&filter)) {
                chips.push(Chip { on: has(raw, &filter), filter });
            }
        }
        chips.truncate(CHIPS);
        chips
    }

    /// Known values of a filter that go on from what is typed, most used first.
    fn values(&self, key: &str, typed: &str) -> Vec<String> {
        let fits = |name: &str| words::find(name, typed, 0).is_some() || typed.is_empty();
        let mut counted: Vec<(usize, String)> = match key {
            "agent" => self.names.iter().map(|name| (name.count, name.text.clone())).collect(),
            "file" => {
                let mut files: FxHashMap<&str, usize> = FxHashMap::default();
                for path in self.docs.iter().flatten().flat_map(|doc| &doc.text.files) {
                    let name = path.rsplit(['/', '\\']).next().unwrap_or(path);
                    *files.entry(name).or_default() += 1;
                }
                files.into_iter().map(|(name, count)| (count, name.to_owned())).collect()
            }
            _ => return query::values(key).into_iter().filter(|name| fits(name)).map(str::to_owned).collect(),
        };
        counted.retain(|(count, name)| *count > 0 && fits(name));
        counted.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.cmp(&b.1)));
        counted.truncate(CHIPS);
        counted.into_iter().map(|(_, name)| name).collect()
    }
}

fn insert(list: &mut Vec<u32>, entry: u32) {
    if list.last().is_none_or(|&last| last < entry) {
        return list.push(entry);
    }
    if let Err(at) = list.binary_search(&entry) {
        list.insert(at, entry);
    }
}

fn remove(list: &mut Vec<u32>, entry: u32) {
    if let Ok(at) = list.binary_search(&entry) {
        list.remove(at);
    }
}

/// The filters of a query. Values of one kind are alternatives, different kinds must all fit.
struct Filters<'a> {
    /// Which agent names each filter means, by number.
    agents: Vec<(&'a Filter, Vec<bool>)>,
    tools: Vec<&'a Filter>,
    files: Vec<&'a Filter>,
    rest: Vec<&'a Filter>,
}

impl<'a> Filters<'a> {
    fn new(index: &Index, filters: &'a [Filter]) -> Self {
        let mut sorted = Self { agents: Vec::new(), tools: Vec::new(), files: Vec::new(), rest: Vec::new() };
        for filter in filters {
            match &filter.test {
                Test::Agent(name) => {
                    let fits = |known: &Name| name.is_empty() || words::find(&known.text, name, 0).is_some();
                    sorted.agents.push((filter, index.names.iter().map(fits).collect()));
                }
                Test::Tool(_) => sorted.tools.push(filter),
                Test::File(_) => sorted.files.push(filter),
                _ => sorted.rest.push(filter),
            }
        }
        sorted
    }

    fn pass(&self, index: &Index, doc: &Doc) -> bool {
        let agents = self.agents.iter().map(|(filter, names)| {
            (filter.not, doc.who.is_some_and(|who| names.get(who as usize).is_some_and(|fits| *fits)))
        });
        let fits = |filter: &&&Filter| (filter.not, index.fits(doc, &filter.test));
        any(agents)
            && any(self.tools.iter().map(|filter| fits(&filter)))
            && any(self.files.iter().map(|filter| fits(&filter)))
            && self.rest.iter().all(|filter| index.fits(doc, &filter.test) != filter.not)
    }
}

/// True when no refused value fits and one of the wanted ones does, if there are any.
fn any(tests: impl Iterator<Item = (bool, bool)>) -> bool {
    let (mut wanted, mut met) = (false, false);
    for (not, fits) in tests {
        if not && fits {
            return false;
        }
        wanted |= !not;
        met |= !not && fits;
    }
    !wanted || met
}

impl Index {
    fn fits(&self, doc: &Doc, test: &Test) -> bool {
        let text = &doc.text;
        let kind = || text.tool.as_deref().map(ToolKind::of);
        match test {
            Test::Agent(_) => false,
            Test::Tool(name) => text.tool.as_deref().is_some_and(|tool| {
                tool.eq_ignore_ascii_case(name) || query::tool_kind(name) == Some(ToolKind::of(tool))
            }),
            Test::File(path) => text.files.iter().any(|file| {
                words::find(file, path, 0).is_some()
                    || file.contains('\\') && words::find(&file.replace('\\', "/"), path, 0).is_some()
            }),
            Test::Is(State::Failed) => text.failed,
            Test::Is(State::Running) => text.running,
            Test::Is(State::Message) => text.kind == Kind::Message,
            Test::Is(State::Thinking) => text.kind == Kind::Thinking,
            Test::Is(State::Files) => text.kind == Kind::Files,
            Test::Is(State::Session) => text.kind == Kind::Session,
            Test::Is(State::Tool(wanted)) => kind() == Some(*wanted),
            Test::Mine => text.mine,
            Test::Between(from, to) => (*from..*to).contains(&text.at()),
        }
    }
}

/// Where the query's words are in a text, at most `most` of them.
fn marks(text: &str, query: &Query, most: usize) -> Vec<Range<usize>> {
    let mut found = Vec::new();
    let mut loose = Vec::new();
    for term in &query.terms {
        match term {
            Term::Word(word) => loose.push(word.as_str()),
            Term::Phrase(phrase) => {
                let mut from = 0;
                while let Some(range) = words::find(text, phrase, from).filter(|_| found.len() < most) {
                    from = range.end.max(from + 1);
                    found.push(range);
                }
            }
        }
    }
    if !loose.is_empty() {
        words::split(text, true, |known, range| {
            if found.len() >= most.saturating_mul(4) {
                return;
            }
            if let Some(word) = loose.iter().filter(|word| known.starts_with(**word)).max_by_key(|word| word.len()) {
                // Lowercase can be longer than what was written, so only plain text is marked in part.
                let plain = text[range.clone()].is_ascii();
                let end = if plain { (range.start + word.len()).min(range.end) } else { range.end };
                found.push(range.start..end);
            }
        });
    }
    let mut found = words::join(found);
    found.truncate(most);
    found
}

/// One line that starts shortly before the first match.
fn snippet(text: &str, query: &Query) -> (String, Vec<Range<usize>>) {
    const LEAD: usize = 28;
    let first = marks(text, query, 1).first().map_or(0, |mark| mark.start);
    let mut from = 0;
    if first > LEAD {
        let near = words::floor(text, first - LEAD);
        // Start at a word, not inside one.
        let space = text[near..first].find(char::is_whitespace);
        from = space.map_or(near, |space| near + space);
    }
    let to = words::floor(text, from + SNIPPET);
    let mut line = String::with_capacity(SNIPPET);
    if from > 0 {
        line.push_str("… ");
    }
    for word in text[from..to].split_whitespace() {
        if !line.is_empty() && !line.ends_with(' ') {
            line.push(' ');
        }
        line.push_str(word);
    }
    if to < text.len() {
        line.push('…');
    }
    let found = marks(&line, query, usize::MAX);
    (line, found)
}

fn line_start(text: &str, near: usize) -> usize {
    let near = words::floor(text, near);
    text[..near].rfind('\n').map(|at| at + 1).filter(|at| near - at < 200).unwrap_or(near)
}

#[cfg(test)]
mod tests;
