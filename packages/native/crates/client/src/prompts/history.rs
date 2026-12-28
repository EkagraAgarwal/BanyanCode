//! Every prompt the user sent: gathered from transcripts, joined with what the desk handed to the
//! chat, folded when the same text was sent again, and searched.

use std::io::{self, Write};
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use rustc_hash::{FxHashMap, FxHashSet};
use serde::{Deserialize, Serialize};

use super::{list, load, save, slug};
use crate::model::*;
use crate::store::Store;

/// A project's file is cut to the newest half when it grows past this.
pub const CAP: u64 = 1024 * 1024;

/// How the run a prompt started came out.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum How {
    Finished,
    Failed,
    Stopped,
    Running,
    /// The desk put it in the chat. No session that is loaded shows it sent.
    Handed,
    Unknown,
}

impl How {
    pub fn label(self) -> &'static str {
        match self {
            Self::Finished => "Finished",
            Self::Failed => "Failed",
            Self::Stopped => "Stopped",
            Self::Running => "Still running",
            Self::Handed => "Put in the chat",
            Self::Unknown => "Outcome not known",
        }
    }
}

impl From<Outcome> for How {
    fn from(outcome: Outcome) -> Self {
        match outcome {
            Outcome::Succeeded => Self::Finished,
            Outcome::Failed => Self::Failed,
            Outcome::Interrupted => Self::Stopped,
        }
    }
}

/// One time a prompt was sent, or handed to the chat.
#[derive(Clone, Debug, PartialEq)]
pub struct Entry {
    pub text: Arc<str>,
    pub at: Millis,
    /// The message it became. None for one that was only handed over.
    pub message: Option<Id>,
    pub session: Option<Id>,
    /// The session at the top of the tree, which is the one the app opens.
    pub root: Option<Id>,
    pub title: String,
    pub project: String,
    pub directory: String,
    pub how: How,
    /// None when no answer is loaded to count from.
    pub files: Option<usize>,
    pub attachments: usize,
}

/// The user's messages in one session, oldest first. Nothing after `until` exists yet.
/// A subagent's session has none: the server does not tell its lead's messages from the user's.
pub fn entries(store: &Store, session: &Id, messages: &[Message], until: Option<Millis>) -> Vec<Entry> {
    let known = store.session(session);
    let info = known.map(|known| &known.info);
    if info.is_some_and(|info| info.parent.is_some()) {
        return Vec::new();
    }
    let root = store.root_of(session).map(|root| root.info.id.clone());
    let seen = |message: &&Message| until.is_none_or(|at| message.time.created <= at);
    let messages: Vec<&Message> = messages.iter().filter(seen).collect();
    let mut out: Vec<Entry> = Vec::new();
    for (ix, message) in messages.iter().enumerate() {
        let MessageBody::User { text, files } = &message.body else { continue };
        let after = &messages[ix + 1..];
        let end = after
            .iter()
            .find_map(|message| match &message.body {
                MessageBody::Idle { outcome, .. } => Some(outcome.map_or(How::Unknown, How::from)),
                _ => None,
            })
            .or_else(|| {
                let known = known.filter(|_| until.is_none())?;
                if known.run.is_live() { Some(How::Running) } else { known.info.outcome.map(How::from) }
            });
        let next = after.iter().position(|message| matches!(message.body, MessageBody::User { .. }));
        let turn = &after[..next.unwrap_or(after.len())];
        out.push(Entry {
            text: text.as_str().into(),
            at: message.time.created,
            message: Some(message.id.clone()),
            session: Some(session.clone()),
            root: root.clone(),
            title: info.and_then(|info| info.title.clone()).filter(|title| !title.is_empty()).unwrap_or_default(),
            project: info.map(|info| info.project.clone()).unwrap_or_default(),
            directory: info.map(|info| info.location.directory.clone()).unwrap_or_default(),
            how: end.unwrap_or(How::Unknown),
            files: edited(store, turn),
            attachments: files.len(),
        });
    }
    out.retain(|entry| !entry.text.trim().is_empty());
    out
}

/// How many files these answers changed, with the subagents they started.
fn edited(store: &Store, turn: &[&Message]) -> Option<usize> {
    let mut files = FxHashSet::default();
    let mut waiting: Vec<Id> = Vec::new();
    let mut answered = false;
    for message in turn {
        let MessageBody::Assistant(assistant) = &message.body else { continue };
        answered = true;
        note_files(assistant, &mut files, &mut waiting);
    }
    let mut seen = FxHashSet::default();
    while let Some(child) = waiting.pop() {
        if !seen.insert(child.clone()) {
            continue;
        }
        for message in store.transcript(&child).map(|known| known.messages.as_slice()).unwrap_or_default() {
            if let MessageBody::Assistant(assistant) = &message.body {
                note_files(assistant, &mut files, &mut waiting);
            }
        }
    }
    answered.then_some(files.len())
}

fn note_files(assistant: &Assistant, files: &mut FxHashSet<String>, children: &mut Vec<Id>) {
    files.extend(assistant.snapshot.iter().flat_map(|snapshot| &snapshot.files).map(|file| file.replace('\\', "/")));
    for part in &assistant.content {
        let Part::Tool(tool) = part else { continue };
        let field = |value: Option<&serde_json::Value>, keys: &[&str]| {
            keys.iter().find_map(|key| value?.get(key)?.as_str().map(str::to_owned))
        };
        match ToolKind::of(&tool.name) {
            ToolKind::Agent => {
                children.extend(field(tool.state.metadata(), &["sessionID", "sessionId"]).map(|id| Id::from(&*id)));
            }
            ToolKind::Edit if matches!(tool.state, ToolState::Completed { .. }) => {
                let path = field(tool.state.input(), &["path", "filePath", "file_path", "file"]);
                files.extend(path.map(|path| path.replace('\\', "/")));
            }
            _ => {}
        }
    }
}

/// What is kept on disk, one JSON object per line.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Record {
    pub at: Millis,
    pub text: String,
    pub directory: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub session: Option<String>,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub title: String,
}

impl Record {
    /// As a history entry. The store may know more about its session than the file does.
    pub fn entry(&self, store: &Store) -> Entry {
        let session = self.session.as_deref().map(Id::from);
        let info = session.as_ref().and_then(|id| store.session(id)).map(|known| &known.info);
        let title = info.and_then(|info| info.title.clone()).unwrap_or_else(|| self.title.clone());
        Entry {
            text: self.text.as_str().into(),
            at: self.at,
            message: None,
            root: session.as_ref().and_then(|id| store.root_of(id)).map(|root| root.info.id.clone()),
            session,
            title,
            project: info.map(|info| info.project.clone()).unwrap_or_default(),
            directory: self.directory.clone(),
            how: How::Handed,
            files: None,
            attachments: 0,
        }
    }
}

/// Where the tool keeps its files.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Files {
    folder: PathBuf,
}

impl Files {
    pub fn new(folder: &Path) -> Self {
        Self { folder: folder.join("history") }
    }

    /// Two long folder names can share a slug, so the name ends with a mark of the whole path.
    fn log(&self, directory: &str) -> PathBuf {
        let mark = plain(directory).bytes().fold(5381u32, |mark, byte| mark.wrapping_mul(33) ^ u32::from(byte));
        let name: String = slug(directory).chars().rev().take(60).collect::<Vec<_>>().into_iter().rev().collect();
        self.folder.join(format!("{}-{mark:08x}.jsonl", name.trim_matches('-')))
    }

    fn pins(&self) -> PathBuf {
        self.folder.join("pinned").join("pinned.jsonl")
    }

    pub fn append(&self, record: &Record) -> io::Result<()> {
        let path = self.log(&record.directory);
        std::fs::create_dir_all(&self.folder)?;
        let mut line = serde_json::to_string(record)?;
        line.push('\n');
        std::fs::OpenOptions::new().create(true).append(true).open(&path)?.write_all(line.as_bytes())?;
        if std::fs::metadata(&path)?.len() > CAP {
            let text = load(&path)?.unwrap_or_default();
            save(&path, newest(&text, CAP as usize / 2))?;
        }
        Ok(())
    }

    /// Everything handed over in any project. Lines that make no sense are passed over.
    pub fn records(&self) -> io::Result<Vec<Record>> {
        let mut out = Vec::new();
        for path in list(&self.folder, "jsonl")? {
            out.extend(parse(&load(&path)?.unwrap_or_default()));
        }
        Ok(out)
    }

    pub fn pinned(&self) -> io::Result<Vec<Record>> {
        Ok(parse(&load(&self.pins())?.unwrap_or_default()))
    }

    pub fn save_pinned(&self, pins: &[Record]) -> io::Result<()> {
        let lines: Vec<String> = pins.iter().map(serde_json::to_string).collect::<Result<_, _>>()?;
        super::keep(&self.pins(), &lines.join("\n"))
    }
}

fn parse(text: &str) -> Vec<Record> {
    text.lines()
        .filter_map(|line| serde_json::from_str::<Record>(line).ok())
        .filter(|record| !record.text.trim().is_empty())
        .collect()
}

/// The last whole lines that fit in `room` bytes, and always the last one.
fn newest(text: &str, room: usize) -> &str {
    let mut start = text.len();
    for line in text.split_inclusive('\n').rev() {
        if start < text.len() && text.len() - start + line.len() > room {
            break;
        }
        start -= line.len();
    }
    &text[start..]
}

/// Which prompts to show.
#[derive(Clone, Debug, PartialEq)]
pub enum Scope {
    Session(Option<Id>),
    Project { id: String, directory: String },
    All,
}

impl Scope {
    pub fn holds(&self, entry: &Entry) -> bool {
        match self {
            Self::All => true,
            Self::Session(id) => id.is_some() && (entry.root == *id || entry.session == *id),
            Self::Project { id, directory } => {
                (!id.is_empty() && entry.project == *id) || plain(&entry.directory) == plain(directory)
            }
        }
    }
}

/// A folder as text to compare: the server and the system may write the same one differently.
fn plain(directory: &str) -> String {
    directory.replace('\\', "/").trim_end_matches('/').to_lowercase()
}

/// The same prompt, however often it was sent. Newest first inside.
#[derive(Clone, Debug, PartialEq)]
pub struct Group {
    pub text: Arc<str>,
    pub entries: Vec<Entry>,
    pub pinned: bool,
}

impl Group {
    /// Identifies the text, whatever its spacing.
    pub fn key(&self) -> String {
        key(&self.text)
    }

    pub fn latest(&self) -> Option<&Entry> {
        self.entries.first()
    }
}

pub fn key(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// Folds equal texts, newest first, pinned ones above. A pinned text shows even when nothing
/// loaded holds it any more.
pub fn fold(mut entries: Vec<Entry>, pins: Vec<Entry>) -> Vec<Group> {
    entries.sort_by(|a, b| b.at.total_cmp(&a.at));
    let pinned: FxHashSet<String> = pins.iter().map(|pin| key(&pin.text)).collect();
    let mut place: FxHashMap<String, usize> = FxHashMap::default();
    let mut groups: Vec<Group> = Vec::new();
    for entry in entries {
        let key = key(&entry.text);
        match place.get(&key) {
            Some(&ix) => groups[ix].entries.push(entry),
            None => {
                let pinned = pinned.contains(&key);
                place.insert(key, groups.len());
                groups.push(Group { text: entry.text.clone(), entries: vec![entry], pinned });
            }
        }
    }
    for pin in pins {
        if let std::collections::hash_map::Entry::Vacant(free) = place.entry(key(&pin.text)) {
            free.insert(groups.len());
            groups.push(Group { text: pin.text.clone(), entries: vec![pin], pinned: true });
        }
    }
    for group in &mut groups {
        drop_sent(&mut group.entries);
    }
    groups.sort_by_key(|group| !group.pinned);
    groups
}

/// A handed over prompt that was then sent is one prompt, not two.
fn drop_sent(entries: &mut Vec<Entry>) {
    let mut sent: Vec<Millis> = entries.iter().filter(|entry| entry.message.is_some()).map(|entry| entry.at).collect();
    // Oldest hand-over first, each paired with the first sending after it.
    sent.reverse();
    let mut paired = FxHashSet::default();
    for (ix, entry) in entries.iter().enumerate().rev().filter(|(_, entry)| entry.message.is_none()) {
        // The server's clock may run a little behind.
        if let Some(at) = sent.iter().position(|at| *at >= entry.at - 5_000.0) {
            sent.remove(at);
            paired.insert(ix);
        }
    }
    let mut ix = 0;
    entries.retain(|_| {
        ix += 1;
        !paired.contains(&(ix - 1))
    });
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Match {
    /// Every word of the search somewhere in the prompt, small typing slips allowed.
    Close,
    /// The search as it is written, in any case.
    Exact,
}

/// Where a search was found: which group, and the place to show.
#[derive(Clone, Debug, PartialEq)]
pub struct Hit {
    pub group: usize,
    pub at: Option<Range<usize>>,
}

/// The groups that match, best first and newest first among equals.
pub fn search(groups: &[Group], query: &str, how: Match) -> Vec<Hit> {
    let query = query.trim();
    if query.is_empty() {
        return (0..groups.len()).map(|group| Hit { group, at: None }).collect();
    }
    if how == Match::Exact {
        let hit = |(group, found): (usize, &Group)| Some(Hit { group, at: Some(find(&found.text, query)?) });
        return groups.iter().enumerate().filter_map(hit).collect();
    }
    let wanted: Vec<Vec<char>> = words(query).map(|(_, word)| lower(word)).collect();
    let mut hits: Vec<(u32, Hit)> = groups
        .iter()
        .enumerate()
        .filter_map(|(group, found)| {
            let (score, at) = close(&found.text, &wanted)?;
            Some((score, Hit { group, at: Some(at) }))
        })
        .collect();
    hits.sort_by_key(|(score, _)| std::cmp::Reverse(*score));
    hits.into_iter().map(|(_, hit)| hit).collect()
}

/// `text` found in any case, as a range that is safe to cut at.
fn find(text: &str, query: &str) -> Option<Range<usize>> {
    let wanted = lower(query);
    let chars: Vec<(usize, char)> =
        text.char_indices().flat_map(|(at, c)| c.to_lowercase().map(move |c| (at, c))).collect();
    let start = chars.windows(wanted.len().max(1)).position(|run| run.iter().map(|(_, c)| c).eq(&wanted))?;
    let last = chars[start + wanted.len() - 1].0;
    let end = last + text[last..].chars().next().map_or(0, char::len_utf8);
    Some(chars[start].0..end)
}

fn lower(text: &str) -> Vec<char> {
    text.chars().flat_map(char::to_lowercase).collect()
}

fn words(text: &str) -> impl Iterator<Item = (usize, &str)> {
    text.split(|c: char| !c.is_alphanumeric())
        .filter(|word| !word.is_empty())
        .map(move |word| (word.as_ptr() as usize - text.as_ptr() as usize, word))
}

fn close(text: &str, wanted: &[Vec<char>]) -> Option<(u32, Range<usize>)> {
    if wanted.is_empty() {
        return None;
    }
    let mut best: Vec<Option<(u32, Range<usize>)>> = vec![None; wanted.len()];
    for (at, word) in words(text) {
        let found = lower(word);
        for (want, best) in wanted.iter().zip(&mut best) {
            let score = likeness(want, &found);
            if score > best.as_ref().map_or(0, |best| best.0) {
                *best = Some((score, at..at + word.len()));
            }
        }
        if best.iter().all(|best| best.as_ref().is_some_and(|best| best.0 == 4)) {
            break;
        }
    }
    let score = best.iter().map(|best| best.as_ref().map(|best| best.0)).sum::<Option<u32>>()?;
    let first = best.into_iter().flatten().min_by_key(|(_, at)| at.start)?.1;
    Some((score, first))
}

/// 4 the same word, 3 its start, 2 inside it, 1 a slip away, 0 another word.
fn likeness(want: &[char], word: &[char]) -> u32 {
    if want == word {
        return 4;
    }
    if word.starts_with(want) {
        return 3;
    }
    if want.len() >= 2 && word.windows(want.len()).any(|run| run == want) {
        return 2;
    }
    let slips = match want.len() {
        0..=3 => 0,
        4..=7 => 1,
        _ => 2,
    };
    // A slip near the end of a longer word still counts, so only its start is compared.
    let near = |len: usize| word.len() >= len && slipped(want, &word[..len], slips);
    if slips > 0 && (want.len() - 1..=want.len() + 1).any(near) { 1 } else { 0 }
}

/// Whether at most `most` letters differ, are missing, are extra or are swapped with the next.
fn slipped(a: &[char], b: &[char], most: usize) -> bool {
    if a.first() != b.first() {
        return false;
    }
    let mut rows = [vec![0; b.len() + 1], (0..=b.len()).collect::<Vec<usize>>(), vec![0; b.len() + 1]];
    for (i, x) in a.iter().enumerate() {
        rows[2][0] = i + 1;
        for (j, y) in b.iter().enumerate() {
            let mut cost = (rows[1][j] + usize::from(x != y)).min(rows[1][j + 1] + 1).min(rows[2][j] + 1);
            if i > 0 && j > 0 && *x == b[j - 1] && a[i - 1] == *y {
                cost = cost.min(rows[0][j - 1] + 1);
            }
            rows[2][j + 1] = cost;
        }
        rows.rotate_left(1);
    }
    rows[1][b.len()] <= most
}

/// A few lines of a prompt for a list, cut around the place a search was found.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Excerpt {
    pub text: String,
    /// Where the found words are in `text`.
    pub found: Option<Range<usize>>,
    /// There is more than what is shown.
    pub cut: bool,
}

pub fn excerpt(text: &str, found: Option<&Range<usize>>, room: usize) -> Excerpt {
    let lead = room / 4;
    // Starts at the top unless the place is too far down to be seen.
    let start = found.filter(|found| text[..found.start].chars().count() > room / 2).map_or(
        text.len() - text.trim_start().len(),
        |found| {
            let back = text[..found.start].char_indices().rev().nth(lead).map_or(0, |(at, _)| at);
            // Starts with a whole word.
            let space = text[back..found.start].char_indices().find(|(_, c)| c.is_whitespace());
            space.map_or(back, |(at, c)| back + at + c.len_utf8())
        },
    );
    let mut out = Excerpt { cut: start > 0 && !text[..start].trim().is_empty(), ..Default::default() };
    if out.cut {
        out.text.push_str("… ");
    }
    let mut space = false;
    let mut shown = 0;
    for (at, c) in text[start..].char_indices().map(|(at, c)| (at + start, c)) {
        if shown >= room && found.is_none_or(|found| at >= found.end) {
            out.cut = true;
            out.text.push('…');
            break;
        }
        if found.is_some_and(|found| found.start == at) {
            if space && !out.text.is_empty() {
                out.text.push(' ');
                space = false;
            }
            out.found = Some(out.text.len()..out.text.len());
        }
        if c.is_whitespace() {
            space = true;
        } else {
            if std::mem::take(&mut space) && !out.text.is_empty() && !out.text.ends_with(' ') {
                out.text.push(' ');
            }
            out.text.push(c);
            shown += 1;
        }
        if let (Some(found), Some(mark)) = (found, &mut out.found)
            && at + c.len_utf8() <= found.end
        {
            mark.end = out.text.len();
        }
    }
    out
}

/// "just now", "5 minutes ago", "yesterday".
pub fn ago(at: Millis, now: Millis) -> String {
    let minutes = ((now - at) / 60_000.0).max(0.0) as u64;
    let count = |number: u64, unit: &str| format!("{number} {unit}{} ago", if number == 1 { "" } else { "s" });
    match minutes {
        0 => "just now".to_owned(),
        1..60 => count(minutes, "minute"),
        60..1440 => count(minutes / 60, "hour"),
        1440..43_200 => count(minutes / 1440, "day"),
        _ => count(minutes / 43_200, "month"),
    }
}
