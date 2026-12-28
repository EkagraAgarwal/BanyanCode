//! Finding words in one transcript, in the folded and undrawn parts too.

use std::ops::Range;
use std::sync::Arc;

use rustc_hash::FxHashSet;
use serde_json::Value;

use crate::model::*;

/// How much of the line before a match its context keeps, in characters.
const BEFORE: usize = 28;
/// The longest context, in characters. The view cuts it to its width.
const CONTEXT: usize = 240;

/// One stretch of text in a message, as the reader would name it.
#[derive(Clone, Debug, PartialEq)]
pub struct Piece {
    /// Place in the message, which stays the same while later text streams in.
    pub part: (u32, u8),
    /// The tool call or part that holds it, for [`crate::Place::call`].
    pub spot: Option<String>,
    pub label: String,
    pub text: String,
}

/// The findable text of one message.
#[derive(Clone, Debug, PartialEq)]
pub struct Page {
    pub message: Id,
    pub at: Millis,
    pub pieces: Vec<Piece>,
}

/// What may be found: the messages as they stood at `until`, without what was taken back.
///
/// Pages from `old` are kept unless their message is in `changed`, so a streamed word copies one message.
pub fn pages(
    messages: &[Message],
    until: Option<Millis>,
    revert: Option<&str>,
    old: &[Arc<Page>],
    changed: &FxHashSet<Id>,
) -> Vec<Arc<Page>> {
    messages
        .iter()
        .take_while(|message| revert != Some(&*message.id) && until.is_none_or(|at| message.time.created <= at))
        .enumerate()
        .map(|(ix, message)| match old.get(ix) {
            Some(page) if page.message == message.id && !changed.contains(&message.id) => page.clone(),
            _ => Arc::new(page(message, until)),
        })
        .collect()
}

fn page(message: &Message, until: Option<Millis>) -> Page {
    let mut pieces = Vec::new();
    let mut add = |part: (u32, u8), spot: Option<&str>, label: &str, text: String| {
        if !text.trim().is_empty() {
            pieces.push(Piece { part, spot: spot.map(str::to_owned), label: label.to_owned(), text });
        }
    };
    match &message.body {
        MessageBody::User { text, files } => {
            add((0, 0), None, "Message", text.clone());
            let names: Vec<&str> = files.iter().filter_map(|file| file.name.as_deref()).collect();
            add((0, 1), None, "Attached files", names.join("\n"));
        }
        MessageBody::Synthetic { text, description } | MessageBody::System { text, description } => {
            add((0, 0), None, "Note", description.clone().unwrap_or_default());
            add((0, 1), None, description.as_deref().unwrap_or("Note"), text.clone());
        }
        MessageBody::Skill { name } => add((0, 0), None, "Note", format!("Loaded the {name} skill")),
        MessageBody::Shell { command, output, .. } => {
            add((0, 0), None, "Command", command.clone());
            let output = output.as_ref().map(|output| output.output.clone()).unwrap_or_default();
            add((0, 1), None, "Output of the command", output);
        }
        MessageBody::Compaction { summary, .. } => add((0, 0), None, "Summary", summary.clone()),
        MessageBody::Idle { error, .. } => {
            let error = error.as_ref().map(|error| error.message.clone()).unwrap_or_default();
            add((0, 0), Some("end"), "End of the turn", error);
        }
        MessageBody::AgentSwitched { agent } => add((0, 0), None, "Note", format!("Switched to the {agent} agent")),
        MessageBody::ModelSwitched { model } => add((0, 0), None, "Note", format!("Model changed to {}", model.id)),
        MessageBody::Assistant(assistant) => {
            for (ix, part) in assistant.content.iter().enumerate() {
                if later(part, until) {
                    break;
                }
                let (at, number) = (ix as u32, ix.to_string());
                match part {
                    Part::Text { text } => add((at, 0), Some(&number), "Reply", text.clone()),
                    Part::Reasoning { text, .. } => add((at, 0), Some(&number), "Thinking", text.clone()),
                    Part::Tool(tool) => {
                        for (ix, (label, text)) in tool_text(tool, until).into_iter().enumerate() {
                            add((at, ix as u8), Some(&tool.id), &label, text);
                        }
                    }
                    Part::Unknown => {}
                }
            }
            if let Some(retry) = &assistant.retry {
                add((u32::MAX - 1, 0), Some("retry"), "Trying again", retry.error.message.clone());
            }
            let finished = until.is_none_or(|at| message.time.completed.is_none_or(|done| done <= at));
            if let Some(error) = assistant.error.as_ref().filter(|_| finished) {
                add((u32::MAX, 0), Some("error"), "Error", error.message.clone());
            }
        }
        MessageBody::Unknown => {}
    }
    Page { message: message.id.clone(), at: message.time.created, pieces }
}

/// Whether a part had not begun at the moment looked at.
fn later(part: &Part, until: Option<Millis>) -> bool {
    let Some(at) = until else { return false };
    match part {
        Part::Reasoning { time, .. } => time.is_some_and(|time| time.created > at),
        Part::Tool(tool) => tool.time.created > at,
        _ => false,
    }
}

/// What went in, what it changed and what came out. An edit's new text is found once, in its diff.
fn tool_text(tool: &ToolPart, until: Option<Millis>) -> [(String, String); 3] {
    let input = tool.state.input();
    let target = target(input);
    let name = tool.name.replace('_', " ");
    let is = |kind| ToolKind::of(&tool.name) == kind;
    let file = target.rsplit(['/', '\\']).next().filter(|file| !file.is_empty());
    let of = file.filter(|_| is(ToolKind::Read) || is(ToolKind::Edit)).unwrap_or(&name);
    let running = tool.state.is_live() || until.is_some_and(|at| tool.time.completed.is_some_and(|done| done > at));
    let diff = is(ToolKind::Edit).then(|| diff(input, tool.state.metadata())).flatten();
    let given = match (&tool.state, &diff) {
        (ToolState::Streaming { input }, _) => input.clone(),
        (_, Some(_)) => target.clone(),
        (_, None) => {
            let mut lines = Vec::new();
            input.into_iter().for_each(|input| words(input, &mut lines));
            lines.join("\n")
        }
    };
    let output = match &tool.state {
        _ if running => String::new(),
        ToolState::Error { error, .. } => format!("{}\n{}", error.message, tool.state.text()),
        // The chat shows the change in place of "Edited the file".
        _ if diff.is_some() => String::new(),
        _ => tool.state.text(),
    };
    let label = if is(ToolKind::Shell) { "Command".to_owned() } else { format!("Asked of {name}") };
    let result = if is(ToolKind::Shell) { "Output of the command".to_owned() } else { format!("Output of {of}") };
    [(label, given), (format!("Change to {of}"), diff.unwrap_or_default()), (result, output)]
}

fn target(input: Option<&Value>) -> String {
    let keys = ["path", "filePath", "file_path", "file"];
    keys.iter().find_map(|key| input?.get(key)?.as_str()).unwrap_or_default().to_owned()
}

/// Every text value, however deep.
fn words(value: &Value, lines: &mut Vec<String>) {
    match value {
        Value::String(text) => lines.push(text.clone()),
        Value::Array(items) => items.iter().for_each(|item| words(item, lines)),
        Value::Object(fields) => fields.values().for_each(|item| words(item, lines)),
        _ => {}
    }
}

/// The change an edit made, as the chat draws it: without the lines that only name the file.
fn diff(input: Option<&Value>, metadata: Option<&Value>) -> Option<String> {
    let patch = |value: &Value| {
        let text = ["diff", "patch"].iter().find_map(|key| value.get(key)?.as_str())?;
        let named = |line: &&str| line.starts_with("---") || line.starts_with("+++");
        Some(text.lines().filter(|line| !named(line)).collect::<Vec<_>>().join("\n"))
    };
    let files = || {
        let files = metadata?.get("files")?.as_array()?;
        Some(files.iter().filter_map(patch).collect::<Vec<_>>().join("\n")).filter(|joined| !joined.is_empty())
    };
    if let Some(found) = metadata.and_then(|data| patch(data).or_else(|| data.get("filediff").and_then(patch))) {
        return Some(found);
    }
    if let Some(found) = files() {
        return Some(found);
    }
    let field = |keys: &[&str]| keys.iter().find_map(|key| input?.get(key)?.as_str());
    let new = field(&["newString", "newText", "content"])?;
    Some(format!("{}\n{new}", field(&["oldString", "oldText"]).unwrap_or_default()))
}

/// What to look for. Letters of either case match unless `case` is set.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Query {
    pub text: String,
    pub case: bool,
}

/// Byte ranges of the matches in a text, left to right. They never overlap, as in an editor.
pub fn spans(text: &str, query: &Query) -> Vec<Range<usize>> {
    if query.text.is_empty() {
        return Vec::new();
    }
    if query.case {
        return text.match_indices(&query.text).map(|(at, found)| at..at + found.len()).collect();
    }
    if text.is_ascii() {
        return ascii_spans(text.as_bytes(), query.text.as_bytes());
    }
    let wanted: Vec<char> = query.text.chars().flat_map(char::to_lowercase).collect();
    let mut found: Vec<Range<usize>> = Vec::new();
    let mut from = 0;
    for (at, letter) in text.char_indices() {
        if at < from || letter.to_lowercase().next() != wanted.first().copied() {
            continue;
        }
        if let Some(len) = begins(&text[at..], &wanted) {
            from = at + len;
            found.push(at..from);
        }
    }
    found
}

fn ascii_spans(text: &[u8], wanted: &[u8]) -> Vec<Range<usize>> {
    let mut found = Vec::new();
    if !wanted.is_ascii() || wanted.len() > text.len() {
        return found;
    }
    let first = wanted[0].to_ascii_lowercase();
    let mut at = 0;
    while at + wanted.len() <= text.len() {
        if text[at].to_ascii_lowercase() == first && text[at..at + wanted.len()].eq_ignore_ascii_case(wanted) {
            found.push(at..at + wanted.len());
            at += wanted.len();
            continue;
        }
        at += 1;
    }
    found
}

/// Bytes of `text` that spell `wanted`, whose letters are lowercase. Some letters grow when lowercased.
fn begins(text: &str, wanted: &[char]) -> Option<usize> {
    let mut wanted = wanted.iter();
    let mut len = 0;
    for letter in text.chars() {
        for lower in letter.to_lowercase() {
            match wanted.next() {
                Some(next) if *next == lower => {}
                Some(_) => return None,
                None => break,
            }
        }
        len += letter.len_utf8();
        if wanted.as_slice().is_empty() {
            return Some(len);
        }
    }
    None
}

/// Where a match is, in terms that survive new text arriving after it.
#[derive(Clone, Debug, PartialEq)]
pub struct Spot {
    pub message: Id,
    part: (u32, u8),
    start: usize,
}

/// The line around a match.
#[derive(Clone, Debug, PartialEq)]
pub struct Context {
    pub text: String,
    /// The match itself.
    pub here: Range<usize>,
    /// Other matches in the same line.
    pub also: Vec<Range<usize>>,
}

type Hits = Vec<(u32, Range<usize>)>;

/// Every match in a transcript, in reading order.
#[derive(Clone, Debug, Default)]
pub struct Found {
    pub query: Query,
    pages: Vec<(Arc<Page>, Arc<Hits>)>,
    /// How many matches come before each page, and the total at the end.
    before: Vec<usize>,
}

impl Found {
    /// Searches the pages. Those that `old` already searched for the same words are not read again.
    pub fn search(query: Query, pages: Vec<Arc<Page>>, old: Option<&Found>) -> Self {
        let old = old.filter(|old| old.query == query);
        let mut before = Vec::with_capacity(pages.len() + 1);
        before.push(0);
        let mut total = 0;
        let pages = pages
            .into_iter()
            .enumerate()
            .map(|(ix, page)| {
                let known = old.and_then(|old| old.pages.get(ix)).filter(|(known, _)| Arc::ptr_eq(known, &page));
                let hits = known.map_or_else(|| Arc::new(hits(&page, &query)), |(_, hits)| hits.clone());
                total += hits.len();
                before.push(total);
                (page, hits)
            })
            .collect();
        Self { query, pages, before }
    }

    pub fn len(&self) -> usize {
        self.before.last().copied().unwrap_or_default()
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    fn at(&self, ix: usize) -> Option<(&Page, &Piece, &Range<usize>)> {
        let page = self.before.partition_point(|&before| before <= ix).checked_sub(1)?;
        let (page, hits) = self
            .pages
            .get(page)
            .zip(self.before.get(page))
            .map(|((page, hits), &before)| (page, hits.get(ix - before)))?;
        let (piece, range) = hits?;
        Some((page, page.pieces.get(*piece as usize)?, range))
    }

    pub fn page(&self, ix: usize) -> Option<(&Page, &Piece)> {
        self.at(ix).map(|(page, piece, _)| (page, piece))
    }

    pub fn spot(&self, ix: usize) -> Option<Spot> {
        let (page, piece, range) = self.at(ix)?;
        Some(Spot { message: page.message.clone(), part: piece.part, start: range.start })
    }

    /// The match at a spot, or the next one after it, or the last one.
    pub fn nearest(&self, spot: &Spot) -> Option<usize> {
        let page = self.pages.iter().position(|(page, _)| page.message == spot.message)?;
        let (known, hits) = &self.pages[page];
        let place = |(piece, range): &(u32, Range<usize>)| (known.pieces[*piece as usize].part, range.start);
        let ix = self.before[page] + hits.partition_point(|hit| place(hit) < (spot.part, spot.start));
        self.len().checked_sub(1).map(|last| ix.min(last))
    }

    /// The first match in a message or after it. None without a message means the newest match.
    pub fn from(&self, message: Option<&str>) -> Option<usize> {
        let last = self.len().checked_sub(1)?;
        let page = message.and_then(|id| self.pages.iter().position(|(page, _)| *page.message == *id));
        Some(page.map_or(last, |page| self.before[page].min(last)))
    }

    pub fn context(&self, ix: usize) -> Option<Context> {
        let (_, piece, range) = self.at(ix)?;
        Some(context(&piece.text, range.clone(), &self.query))
    }

    /// Where matches sit from the first message to the last, as (slot, first match in it).
    pub fn overview(&self, slots: usize) -> Vec<(usize, usize)> {
        let mut marks: Vec<(usize, usize)> = Vec::new();
        for (ix, (page, hits)) in self.pages.iter().enumerate() {
            for (nth, (piece, _)) in hits.iter().enumerate() {
                let within = f64::from(*piece) / page.pieces.len().max(1) as f64;
                let slot = ((ix as f64 + within) / self.pages.len() as f64 * slots as f64) as usize;
                if marks.last().is_none_or(|(last, _)| *last != slot) {
                    marks.push((slot.min(slots.saturating_sub(1)), self.before[ix] + nth));
                }
            }
        }
        marks
    }
}

fn hits(page: &Page, query: &Query) -> Hits {
    let of = |(ix, piece): (usize, &Piece)| spans(&piece.text, query).into_iter().map(move |range| (ix as u32, range));
    page.pieces.iter().enumerate().flat_map(of).collect()
}

fn context(text: &str, range: Range<usize>, query: &Query) -> Context {
    let line = text[..range.start].rfind('\n').map_or(0, |at| at + 1);
    let line = line + (text[line..range.start].len() - text[line..range.start].trim_start().len());
    let begin = text[line..range.start].char_indices().rev().nth(BEFORE - 1).map_or(line, |(at, _)| line + at);
    let rest = &text[begin..];
    let end = rest[range.end - begin..].find('\n').map_or(rest.len(), |at| at + range.end - begin);
    let end = rest[..end].char_indices().nth(CONTEXT).map_or(end, |(at, _)| at.max(range.end - begin));
    let shown = rest[..end].trim_end();
    let lead = if begin > line { "…" } else { "" };
    let shift = |range: Range<usize>| range.start + lead.len()..range.end + lead.len();
    let here = range.start - begin..range.end - begin;
    // A match that ends in a space keeps it.
    let shown = &rest[..shown.len().max(here.end)];
    let also = spans(shown, query)
        .into_iter()
        .filter(|other| other.end <= here.start || other.start >= here.end)
        .map(shift)
        .collect();
    // One byte for one byte, so the ranges stay right.
    let text = format!("{lead}{}", shown.replace(['\t', '\n', '\r'], " "));
    Context { text, here: shift(here), also }
}
