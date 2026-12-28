//! Full text search over many sessions. Each case gets a word index once; a query then reads
//! word lists instead of the whole text, so it can follow the typing.

use std::cmp::Ordering;
use std::ops::Range;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering as Memory};

use rustc_hash::{FxHashMap, FxHashSet};
use serde_json::Value;

use super::case::{Case, Record, failure, relative, touches};
use crate::model::*;

const DAY: Millis = 86_400_000.0;
/// Text kept of one output: its start and its end. Long logs say what matters there.
const HEAD: usize = 48 * 1024;
const TAIL: usize = 16 * 1024;
/// Steps kept per session in an answer. The rest are only counted.
pub const PER_SESSION: usize = 200;
/// Steps per session that are read closely, to see how near the words are to each other.
const CLOSE: usize = 12;
const TERMS: usize = 24;

/// Where in a step a text stands.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Place {
    Title,
    Prompt,
    Answer,
    Thinking,
    Input,
    Diff,
    Output,
    Note,
}

impl Place {
    fn weight(self) -> f32 {
        match self {
            Place::Title => 4.0,
            Place::Prompt => 3.0,
            Place::Answer => 2.4,
            Place::Input => 2.2,
            Place::Diff => 2.0,
            Place::Thinking => 1.4,
            Place::Output => 1.2,
            Place::Note => 1.0,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Kind {
    Title,
    Prompt,
    Answer,
    Thinking,
    Tool(ToolKind),
    /// A summary the server wrote to save room, a synthetic message or an error of the model.
    Note,
}

#[derive(Clone, Debug)]
pub struct Step {
    /// Index of the agent in [`Case::records`].
    pub record: usize,
    /// When it began.
    pub at: Millis,
    /// When its text could first be read. None while it is still being written.
    pub ready: Option<Millis>,
    pub kind: Kind,
    pub tool: Option<Arc<str>>,
    pub failed: bool,
    pub live: bool,
    /// What the whole message cost. The server does not price single steps.
    pub cost: Option<f64>,
    pub files: Vec<Arc<str>>,
    message: usize,
    part: Option<usize>,
}

#[derive(Clone, Copy, Debug)]
struct Doc {
    place: Place,
    from: u32,
    to: u32,
}

/// How much of a word has to be the piece looked for.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Fit {
    Whole,
    Start,
    Any,
}

/// The searchable text of one case.
#[derive(Debug)]
pub struct Index {
    pub case: Arc<Case>,
    pub steps: Vec<Step>,
    docs: Vec<Doc>,
    /// The first text of each step in `docs`, and one more at the end.
    firsts: Vec<u32>,
    text: String,
    /// Every different word once, in order, each between line breaks.
    words: String,
    /// Where each word starts in `words`.
    starts: Vec<u32>,
    /// Where each word's texts start in `posts`, and one more at the end.
    lists: Vec<u32>,
    posts: Vec<u32>,
}

impl Index {
    pub fn new(case: Arc<Case>) -> Self {
        let mut build = Build::default();
        for (ix, record) in case.records.iter().enumerate() {
            build.record(ix, record);
        }
        build.finish(case)
    }

    pub fn root(&self) -> Option<&Record> {
        self.case.root()
    }

    pub fn session(&self, step: usize) -> Option<&Record> {
        self.case.records.get(self.steps.get(step)?.record)
    }

    /// The tool call a step stands for.
    pub fn tool(&self, step: usize) -> Option<&ToolPart> {
        let step = self.steps.get(step)?;
        let message = self.case.records.get(step.record)?.messages.get(step.message)?;
        let MessageBody::Assistant(assistant) = &message.body else { return None };
        match assistant.content.get(step.part?)? {
            Part::Tool(tool) => Some(tool),
            _ => None,
        }
    }

    pub fn place(&self, doc: usize) -> Option<Place> {
        self.docs.get(doc).map(|doc| doc.place)
    }

    fn doc_text(&self, doc: usize) -> &str {
        self.docs.get(doc).and_then(|doc| self.text.get(doc.from as usize..doc.to as usize)).unwrap_or_default()
    }

    fn docs_of(&self, step: usize) -> Range<usize> {
        self.firsts[step] as usize..self.firsts[step + 1] as usize
    }

    fn word(&self, ix: usize) -> &str {
        let next = self.starts.get(ix + 1).map_or(self.words.len(), |&next| next as usize);
        &self.words[self.starts[ix] as usize..next - 1]
    }

    /// How well each text holds a word that contains `piece`: whole words best, then their starts.
    fn lookup(&self, piece: &str, part: Fit) -> Vec<f32> {
        let mut found = vec![0.0f32; self.docs.len()];
        if piece.is_empty() {
            return found;
        }
        let mut keep = |word: usize, quality: f32| {
            for &doc in &self.posts[self.lists[word] as usize..self.lists[word + 1] as usize] {
                let known = &mut found[doc as usize];
                *known = known.max(quality);
            }
        };
        let (mut low, mut high) = (0, self.starts.len());
        while low < high {
            let middle = low + (high - low) / 2;
            if self.word(middle) < piece { low = middle + 1 } else { high = middle }
        }
        for word in low..self.starts.len() {
            let text = self.word(word);
            let whole = text.len() == piece.len();
            if !text.starts_with(piece) || part == Fit::Whole && !whole {
                break;
            }
            keep(word, if whole { 1.0 } else { 0.75 });
        }
        if part == Fit::Any {
            for (at, _) in self.words.match_indices(piece) {
                let word = self.starts.partition_point(|&start| start as usize <= at) - 1;
                keep(word, 0.5);
            }
        }
        found
    }

    fn holding(&self, text: &str, pieces: &[String]) -> Vec<f32> {
        // The first piece may be the end of a longer word and the last one the start of one.
        let last = pieces.len().saturating_sub(1);
        let telling: Vec<Vec<f32>> = pieces
            .iter()
            .enumerate()
            .filter_map(|(ix, piece)| {
                let part = match ix {
                    0 if pieces.len() > 1 && text.starts_with(in_word) => return None,
                    0 if last == 0 => Fit::Any,
                    ix if ix == last => Fit::Start,
                    _ => Fit::Whole,
                };
                (part != Fit::Any || piece.chars().nth(1).is_some()).then(|| self.lookup(piece, part))
            })
            .collect();
        (0..self.docs.len())
            .map(|doc| {
                let possible = telling.iter().all(|found| found[doc] > 0.0);
                if possible && fold(self.doc_text(doc)).contains(text) { 1.2 } else { 0.0 }
            })
            .collect()
    }

    fn matching(&self, need: &Need) -> Vec<f32> {
        match need {
            Need::Word(word) => {
                // One letter is in nearly every word, so it only counts when it stands alone.
                let part = if word.chars().nth(1).is_some() { Fit::Any } else { Fit::Whole };
                self.lookup(word, part)
            }
            Need::Phrase { text, pieces } => self.holding(text, pieces),
            Need::Path(path) => {
                let tail = self.tail(path);
                let mut found = self.holding(&tail, &pieces_of(&tail));
                for (ix, step) in self.steps.iter().enumerate() {
                    if step.files.iter().any(|file| same_file(&fold(file), &tail))
                        && let Some(first) = found.get_mut(self.docs_of(ix).start)
                    {
                        *first = 1.5;
                    }
                }
                found
            }
            Need::Pasted(pieces) => {
                let lists: Vec<Vec<f32>> = pieces.iter().map(|piece| self.lookup(piece, Fit::Whole)).collect();
                let least = (pieces.len() * 3).div_ceil(5).max(1);
                (0..self.docs.len())
                    .map(|doc| {
                        let held = lists.iter().filter(|found| found[doc] > 0.0).count();
                        if held < least { 0.0 } else { (held as f32 / pieces.len() as f32).powi(3) * 1.5 }
                    })
                    .collect()
            }
        }
    }

    /// A pasted path as this session writes it.
    fn tail(&self, path: &str) -> String {
        let directory = self.root().map(|root| fold(&root.info.location.directory)).unwrap_or_default();
        relative(path, &directory)
    }

    /// Every place a text matches the query, with the number of the term.
    fn marks(&self, doc: usize, query: &Query) -> Vec<(Range<usize>, usize)> {
        const ENOUGH: usize = 300;
        let text = fold(self.doc_text(doc));
        let mut marks = Vec::new();
        for (ix, term) in query.terms.iter().enumerate().filter(|(_, term)| !term.not) {
            let mut seek = |needle: &str, whole: bool| {
                if needle.is_empty() {
                    return;
                }
                let hits = text.match_indices(needle).map(|(at, _)| at..at + needle.len());
                marks.extend(hits.filter(|hit| !whole || is_word(&text, hit)).take(ENOUGH).map(|hit| (hit, ix)));
            };
            match &term.need {
                Need::Word(word) => seek(word, word.chars().nth(1).is_none()),
                Need::Phrase { text, .. } => seek(text, false),
                Need::Path(path) => {
                    let tail = self.tail(path);
                    seek(&tail, false);
                    if !text.contains(&*tail) {
                        seek(tail.rsplit('/').next().unwrap_or(&tail), false);
                    }
                }
                Need::Pasted(pieces) => pieces.iter().for_each(|piece| seek(piece, true)),
            }
        }
        marks.sort_by_key(|(mark, _)| (mark.start, mark.end));
        marks
    }

    /// The first telling line an edit wrote or removed, for a match on its path alone.
    pub fn glimpse(&self, step: usize) -> Option<&str> {
        let doc = self.docs_of(step).find(|&doc| self.docs[doc].place == Place::Diff)?;
        let telling = |mark: char| {
            let mut lines = self.doc_text(doc).lines();
            lines.find(|line| line.starts_with(mark) && line.chars().filter(|c| c.is_alphanumeric()).nth(3).is_some())
        };
        telling('+').or_else(|| telling('-'))
    }

    /// The session's title with the matches in it.
    pub fn title(&self, query: &Query) -> Snippet {
        self.snippet(0, query, 200)
    }

    /// One line of the text around the best match, about `width` characters long.
    pub fn snippet(&self, doc: usize, query: &Query, width: usize) -> Snippet {
        let text = self.doc_text(doc);
        let marks = self.marks(doc, query);
        let mut snippet = Snippet::default();
        if marks.is_empty() {
            let mut lines = text.lines().filter(|line| line.chars().any(char::is_alphanumeric));
            let step = self.firsts.partition_point(|&first| first as usize <= doc).saturating_sub(1);
            let failed = self.steps.get(step).is_some_and(|step| step.failed);
            let line = if failed && self.place(doc) == Some(Place::Output) { reason(lines) } else { lines.next() };
            snippet.push(line.unwrap_or_default().trim(), &[], width, 0);
            return snippet;
        }
        let mut seen = 0u32;
        let mut shown = 0..0;
        for _ in 0..2 {
            let Some(line) = best_line(text, &marks, seen) else { break };
            let inside: Vec<_> = marks
                .iter()
                .filter(|(mark, term)| mark.start >= line.start && mark.end <= line.end && seen & 1 << term == 0)
                .map(|(mark, term)| (mark.start - line.start..mark.end - line.start, *term))
                .collect();
            let own: Vec<_> = inside.iter().map(|(mark, _)| mark.clone()).collect();
            let line_text = &text[line.clone()];
            // A match across a line break stands on no line by itself.
            let (Some(first), Some(last)) = (own.first(), own.last()) else {
                let (mark, _) = &marks[0];
                let at = mark.start - line.start;
                let end = at + text[mark.clone()].lines().next().map_or(0, str::len);
                snippet.push(line_text, std::slice::from_ref(&(at..end)), width, 0);
                break;
            };
            let used = snippet.text.chars().count();
            let terms = inside.iter().fold(0u32, |terms, (_, term)| terms | 1 << term);
            let mut met = 0u32;
            let all_met = |(_, term): &&(Range<usize>, usize)| {
                met |= 1 << term;
                met == terms
            };
            let reach = inside.iter().find(all_met).map_or(last.end, |(mark, _)| mark.end).max(first.end);
            let far = line_text[first.start..reach].chars().count() > width * 2 / 3;
            let room = if used == 0 && far && terms.count_ones() > 1 && width >= 60 {
                width * 5 / 9
            } else {
                width.saturating_sub(used).max(24)
            };
            // A second look at the same line goes on where the first one ended.
            let least = if line.start == shown.start { shown.end } else { 0 };
            let to = snippet.push(line_text, &own, room, least);
            let before = seen;
            seen |= inside.iter().filter(|(mark, _)| mark.start < to).fold(0, |seen, (_, term)| seen | 1 << term);
            shown = line.start..to;
            if seen == before || snippet.text.chars().count() + 24 > width {
                break;
            }
        }
        snippet
    }
}

/// The line of a failed output that says most about why. Later lines win, since tools sum up last.
fn reason<'a>(lines: impl Iterator<Item = &'a str>) -> Option<&'a str> {
    let worth = |line: &str| {
        let line = fold(line);
        let tells = ["error", "expected", "cannot", "could not", " not ", "panicked", "exception", "denied"];
        let told = tells.iter().filter(|word| line.contains(**word)).count();
        let counts = line.trim_start().starts_with(|c: char| c.is_ascii_digit()) && line.split_whitespace().count() < 4;
        (told > 0, !counts)
    };
    lines.max_by_key(|line| worth(line))
}

/// The line with the most terms that were not shown yet.
fn best_line(text: &str, marks: &[(Range<usize>, usize)], seen: u32) -> Option<Range<usize>> {
    let mut best: Option<(u32, Range<usize>)> = None;
    let mut current: Option<(Range<usize>, u32)> = None;
    let mut keep = |line: Option<(Range<usize>, u32)>| {
        let Some((line, terms)) = line else { return };
        let fresh = (terms & !seen).count_ones();
        if fresh > 0 && best.as_ref().is_none_or(|(most, _)| fresh > *most) {
            best = Some((fresh, line));
        }
    };
    for (mark, term) in marks {
        if let Some((line, terms)) = &mut current
            && mark.start < line.end
        {
            *terms |= 1 << term;
            continue;
        }
        let from = text[..mark.start].rfind('\n').map_or(0, |at| at + 1);
        let to = text[mark.start..].find('\n').map_or(text.len(), |at| mark.start + at);
        keep(current.replace((from..to.max(mark.start), 1 << term)));
    }
    keep(current);
    best.map(|(_, line)| line)
}

/// A short piece of text and the parts of it that match.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Snippet {
    pub text: String,
    pub marks: Vec<Range<usize>>,
}

impl Snippet {
    /// Adds the part of `line` around its first mark, cut to `room` characters and not before
    /// `least`. Gives the place where it stopped.
    fn push(&mut self, line: &str, marks: &[Range<usize>], room: usize, least: usize) -> usize {
        let more = !self.text.is_empty();
        if more {
            self.text.push_str(if self.text.ends_with('…') { " " } else { " … " });
        }
        let lead = (line.len() - line.trim_start().len()).max(least);
        let first = marks.first().map_or(lead, |mark| mark.start).max(lead);
        let last = marks.iter().map(|mark| mark.end).max().unwrap_or(first);
        let before = room / 3;
        let fits = line[lead..last.max(lead)].chars().count() <= room && least == 0;
        let from = if fits { lead } else { back(line, first, before).max(lead) };
        let to = ahead(line, from, room);
        if from > lead && !more {
            self.text.push('…');
        }
        let base = self.text.len();
        // A tab draws as wide as many spaces and would push the match out of sight.
        self.text.extend(line[from..to].chars().map(|c| if c.is_control() { ' ' } else { c }));
        if to < line.trim_end().len() {
            self.text.push('…');
        }
        for mark in marks.iter().filter(|mark| mark.start >= from && mark.start < to) {
            let mark = base + mark.start - from..base + mark.end.min(to) - from;
            match self.marks.last_mut() {
                // The words of a path read better as one mark than as many.
                Some(known)
                    if known.end >= mark.start
                        || mark.start - known.end < 3
                            && !self.text[known.end..mark.start].contains(char::is_whitespace) =>
                {
                    known.end = known.end.max(mark.end);
                }
                _ => self.marks.push(mark),
            }
        }
        to
    }
}

fn back(text: &str, from: usize, chars: usize) -> usize {
    text[..from].char_indices().rev().take(chars).last().map_or(from, |(at, _)| at)
}

fn ahead(text: &str, from: usize, chars: usize) -> usize {
    text[from..].char_indices().nth(chars).map_or(text.len(), |(at, _)| from + at)
}

fn is_word(text: &str, hit: &Range<usize>) -> bool {
    let before = text[..hit.start].chars().next_back();
    let after = text[hit.end..].chars().next();
    !before.is_some_and(in_word) && !after.is_some_and(in_word)
}

fn in_word(c: char) -> bool {
    c.is_alphanumeric() || c == '_'
}

/// Lower case with forward slashes. Keeps every byte offset, so a match can be shown in the original.
pub fn fold(text: &str) -> String {
    if text.is_ascii() {
        return text.to_ascii_lowercase().replace('\\', "/");
    }
    text.chars()
        .map(|c| {
            let mut lower = c.to_lowercase();
            match (lower.next(), lower.next()) {
                _ if c == '\\' => '/',
                (Some(small), None) if small.len_utf8() == c.len_utf8() => small,
                _ => c,
            }
        })
        .collect()
}

fn pieces_of(text: &str) -> Vec<String> {
    text.split(|c| !in_word(c)).filter(|piece| !piece.is_empty()).map(str::to_owned).collect()
}

/// Whether two folded paths name one file, when one of them may start further up.
fn same_file(a: &str, b: &str) -> bool {
    let within = |long: &str, short: &str| {
        !short.is_empty() && long.strip_suffix(short).is_some_and(|before| before.is_empty() || before.ends_with('/'))
    };
    within(a, b) || within(b, a)
}

#[derive(Default)]
struct Build {
    steps: Vec<Step>,
    docs: Vec<Doc>,
    firsts: Vec<u32>,
    text: String,
    names: FxHashSet<Arc<str>>,
}

impl Build {
    fn name(&mut self, name: &str) -> Arc<str> {
        if let Some(known) = self.names.get(name) {
            return known.clone();
        }
        let name: Arc<str> = name.into();
        self.names.insert(name.clone());
        name
    }

    fn step(&mut self, step: Step, texts: &[(Place, &str)]) {
        self.firsts.push(self.docs.len() as u32);
        self.steps.push(step);
        for (place, text) in texts {
            if text.trim().is_empty() {
                continue;
            }
            let from = self.text.len() as u32;
            if text.len() <= HEAD + TAIL {
                self.text.push_str(text);
            } else {
                let head = (0..=HEAD).rev().find(|&at| text.is_char_boundary(at)).unwrap_or(0);
                let tail = (text.len() - TAIL..=text.len()).find(|&at| text.is_char_boundary(at));
                self.text.push_str(&text[..head]);
                self.text.push('\n');
                self.text.push_str(&text[tail.unwrap_or(text.len())..]);
            }
            self.docs.push(Doc { place: *place, from, to: self.text.len() as u32 });
            self.text.push('\n');
        }
    }

    fn record(&mut self, record: usize, data: &Record) {
        let blank = Step {
            record,
            at: data.info.time.created,
            ready: Some(data.info.time.created),
            kind: Kind::Title,
            tool: None,
            failed: false,
            live: false,
            cost: None,
            files: Vec::new(),
            message: 0,
            part: None,
        };
        self.step(blank.clone(), &[(Place::Title, data.title())]);
        for (ix, message) in data.messages.iter().enumerate() {
            let at = message.time.created;
            let base = Step { message: ix, at, ready: Some(at), ..blank.clone() };
            match &message.body {
                MessageBody::User { text, files } => {
                    let names: Vec<&str> = files.iter().filter_map(|file| file.name.as_deref()).collect();
                    let text = if names.is_empty() { text.clone() } else { format!("{text}\n{}", names.join("\n")) };
                    self.step(Step { kind: Kind::Prompt, ..base }, &[(Place::Prompt, &text)]);
                }
                MessageBody::Assistant(assistant) => self.assistant(message, assistant, &base, data),
                MessageBody::Synthetic { text, .. } | MessageBody::Compaction { summary: text, .. } => {
                    self.step(Step { kind: Kind::Note, ..base }, &[(Place::Note, text)]);
                }
                MessageBody::Shell { command, exit, output, .. } => {
                    let tool = Some(self.name("shell"));
                    let failed = exit.is_some_and(|code| code != 0.0);
                    let output = output.as_ref().map(|output| output.output.as_str()).unwrap_or_default();
                    self.step(
                        Step { kind: Kind::Tool(ToolKind::Shell), tool, failed, ..base },
                        &[(Place::Input, command), (Place::Output, output)],
                    );
                }
                _ => {}
            }
        }
    }

    fn assistant(&mut self, message: &Message, assistant: &Assistant, base: &Step, data: &Record) {
        let done = message.time.completed;
        let base = Step { cost: assistant.cost, ready: done, ..base.clone() };
        for (ix, part) in assistant.content.iter().enumerate() {
            let base = Step { part: Some(ix), ..base.clone() };
            match part {
                Part::Text { text } => {
                    self.step(Step { kind: Kind::Answer, live: done.is_none(), ..base }, &[(Place::Answer, text)]);
                }
                Part::Reasoning { text, time } => {
                    let at = time.map_or(base.at, |time| time.created);
                    let ready = time.and_then(|time| time.completed).or(done);
                    self.step(Step { kind: Kind::Thinking, at, ready, ..base }, &[(Place::Thinking, text)]);
                }
                Part::Tool(tool) => self.tool(tool, base, data),
                Part::Unknown => {}
            }
        }
        if let Some(error) = &assistant.error {
            self.step(Step { kind: Kind::Note, failed: true, ..base }, &[(Place::Note, &error.message)]);
        }
    }

    fn tool(&mut self, tool: &ToolPart, base: Step, data: &Record) {
        let kind = ToolKind::of(&tool.name);
        let touched = if matches!(kind, ToolKind::Read | ToolKind::Edit | ToolKind::Verify) {
            touches(tool, &data.info.location.directory)
        } else {
            Vec::new()
        };
        let mut input = String::new();
        if let Some(value) = tool.state.input() {
            collect(value, kind == ToolKind::Edit, 0, &mut input);
        }
        if let ToolState::Streaming { input: raw } = &tool.state {
            input.push_str(raw);
        }
        let mut diff = String::new();
        for touch in &touched {
            let known = fold(&input).contains(&fold(&touch.path));
            if !known {
                input.push_str(&touch.path);
                input.push('\n');
            }
            for line in touch.patch.iter().flat_map(|patch| patch.lines()) {
                if !["Index: ", "====", "--- ", "+++ ", "diff --git"].iter().any(|head| line.starts_with(head)) {
                    diff.push_str(line);
                    diff.push('\n');
                }
            }
        }
        let mut output = tool.state.text();
        if let ToolState::Error { error, .. } = &tool.state {
            output = format!("{}\n{output}", error.message);
        }
        let files = touched.iter().map(|touch| self.name(&touch.path)).collect();
        let step = Step {
            at: if tool.time.created > 0.0 { tool.time.created } else { base.at },
            ready: tool.time.completed.or(Some(tool.time.created).filter(|at| *at > 0.0)),
            kind: Kind::Tool(kind),
            tool: Some(self.name(&tool.name)),
            failed: failure(tool).is_some(),
            live: tool.state.is_live(),
            files,
            ..base
        };
        self.step(step, &[(Place::Input, &input), (Place::Diff, &diff), (Place::Output, &output)]);
    }

    fn finish(mut self, case: Arc<Case>) -> Index {
        self.firsts.push(self.docs.len() as u32);
        let mut found: FxHashMap<String, Vec<u32>> = FxHashMap::default();
        for (ix, doc) in self.docs.iter().enumerate() {
            let folded = fold(&self.text[doc.from as usize..doc.to as usize]);
            for word in folded.split(|c| !in_word(c)).filter(|word| !word.is_empty()) {
                match found.get_mut(word) {
                    Some(list) if list.last() == Some(&(ix as u32)) => {}
                    Some(list) => list.push(ix as u32),
                    None => drop(found.insert(word.to_owned(), vec![ix as u32])),
                }
            }
        }
        let mut sorted: Vec<(String, Vec<u32>)> = found.into_iter().collect();
        sorted.sort_unstable_by(|a, b| a.0.cmp(&b.0));
        let mut words = String::from("\n");
        let mut starts = Vec::with_capacity(sorted.len());
        let mut lists = Vec::with_capacity(sorted.len() + 1);
        let mut posts = Vec::with_capacity(sorted.iter().map(|(_, list)| list.len()).sum());
        for (word, list) in sorted {
            starts.push(words.len() as u32);
            words.push_str(&word);
            words.push('\n');
            lists.push(posts.len() as u32);
            posts.extend(list);
        }
        lists.push(posts.len() as u32);
        self.text.shrink_to_fit();
        words.shrink_to_fit();
        Index {
            case,
            steps: self.steps,
            docs: self.docs,
            firsts: self.firsts,
            text: self.text,
            words,
            starts,
            lists,
            posts,
        }
    }
}

/// The texts inside a tool's input, one per line. An edit's own text is left to its diff.
fn collect(value: &Value, edit: bool, depth: usize, out: &mut String) {
    match value {
        Value::String(text) => {
            out.push_str(text);
            out.push('\n');
        }
        Value::Number(number) if depth > 0 => {
            out.push_str(&number.to_string());
            out.push('\n');
        }
        Value::Array(items) if depth < 4 => items.iter().for_each(|item| collect(item, edit, depth + 1, out)),
        Value::Object(fields) if depth < 4 => {
            const WRITTEN: &[&str] =
                &["oldString", "newString", "oldText", "newText", "content", "patch", "patchText", "diff"];
            for (key, value) in fields {
                if !(edit && WRITTEN.contains(&key.as_str())) {
                    collect(value, edit, depth + 1, out);
                }
            }
        }
        _ => {}
    }
}

/// The archive's copy of a session with what the open one knows by now. Both may lack messages.
pub fn joined(old: &Case, new: Case) -> Case {
    let mut records = new.records;
    for record in &mut records {
        let Some(known) = old.records.iter().find(|known| known.info.id == record.info.id) else { continue };
        let here: FxHashSet<&Id> = record.messages.iter().map(|message| &message.id).collect();
        let missing: Vec<Message> =
            known.messages.iter().filter(|message| !here.contains(&message.id)).cloned().collect();
        record.partial &= known.partial;
        record.messages.extend(missing);
        record.messages.sort_by(|a, b| a.time.created.total_cmp(&b.time.created));
    }
    let extra = old.records.iter().filter(|known| records.iter().all(|record| record.info.id != known.info.id));
    let extra: Vec<Record> = extra.cloned().collect();
    records.extend(extra);
    Case { records }
}

#[derive(Clone, Debug, PartialEq)]
enum Need {
    Word(String),
    Phrase {
        text: String,
        pieces: Vec<String>,
    },
    Path(String),
    /// Most of these words, for a message pasted whole.
    Pasted(Vec<String>),
}

#[derive(Clone, Debug, PartialEq)]
struct Term {
    need: Need,
    not: bool,
}

#[derive(Clone, Debug, PartialEq)]
struct Rule {
    text: String,
    not: bool,
}

impl Rule {
    fn meets(&self, value: &str) -> bool {
        let value = fold(value);
        let mut rest = value.as_str();
        // `*` stands for anything, so `src/*.ts` works.
        self.text.split('*').all(|piece| match rest.find(piece) {
            Some(at) => {
                rest = &rest[at + piece.len()..];
                true
            }
            None => false,
        })
    }
}

/// How the text was read, when that is not word by word.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Reading {
    Path,
    Message,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Query {
    terms: Vec<Term>,
    agents: Vec<Rule>,
    tools: Vec<Rule>,
    files: Vec<Rule>,
    models: Vec<Rule>,
    kinds: Vec<(Kind, bool)>,
    failed: Option<bool>,
    running: Option<bool>,
    after: Option<Millis>,
    before: Option<Millis>,
    costs: Vec<(Ordering, bool, f64)>,
    pub reading: Option<Reading>,
    /// What could not be understood, in words for the user.
    pub problems: Vec<String>,
}

struct Raw<'a> {
    source: &'a str,
    not: bool,
    key: Option<&'a str>,
    value: String,
    quoted: bool,
}

const KEYS: &[&str] = &["agent", "tool", "file", "model", "is", "before", "after", "cost"];

/// Splits at spaces outside quotes. A quote that is still open runs to the end.
fn split(text: &str) -> Vec<Raw<'_>> {
    let mut raws = Vec::new();
    let mut rest = text.trim_start();
    while !rest.is_empty() {
        let mut quoted = false;
        let end = rest
            .char_indices()
            .find(|(_, c)| {
                quoted ^= *c == '"';
                c.is_whitespace() && !quoted
            })
            .map_or(rest.len(), |(at, _)| at);
        let (source, next) = rest.split_at(end);
        rest = next.trim_start();
        let not = source.len() > 1 && source.starts_with('-') && !source.starts_with("--");
        let body = if not { &source[1..] } else { source };
        let key = body
            .split_once(':')
            .and_then(|(key, _)| KEYS.iter().find(|known| known.eq_ignore_ascii_case(key)).copied());
        let value = key.map_or(body, |key| &body[key.len() + 1..]);
        raws.push(Raw { source, not, key, value: value.replace('"', ""), quoted: value.starts_with('"') });
    }
    raws
}

/// `text` with a filter added, or taken out when it is there already.
pub fn toggled(text: &str, key: &str, value: &str) -> String {
    let same = |raw: &Raw| !raw.not && raw.key == Some(key) && fold(&raw.value) == fold(value);
    let raws = split(text);
    let mut kept: Vec<&str> = raws.iter().filter(|raw| !same(raw)).map(|raw| raw.source).collect();
    let quoted = value.contains(char::is_whitespace);
    let added = if quoted { format!("{key}:\"{value}\"") } else { format!("{key}:{value}") };
    if kept.len() == raws.len() {
        kept.push(&added);
    }
    kept.join(" ")
}

/// Whether `text` holds this filter.
pub fn has_filter(text: &str, key: &str, value: &str) -> bool {
    split(text).iter().any(|raw| !raw.not && raw.key == Some(key) && fold(&raw.value) == fold(value))
}

impl Query {
    /// `offset` is local time minus UTC, so a date means the user's day.
    pub fn parse(text: &str, now: Millis, offset: Millis) -> Self {
        let mut query = Self::default();
        let raws = split(text);
        let plain = raws.iter().all(|raw| raw.key.is_none() && !raw.quoted);
        if plain && let Some(path) = pasted_path(text) {
            query.reading = Some(Reading::Path);
            query.terms.push(Term { need: Need::Path(path), not: false });
            return query;
        }
        if plain && let Some(words) = pasted_message(text) {
            query.reading = Some(Reading::Message);
            query.terms.push(Term { need: Need::Pasted(words), not: false });
            return query;
        }
        for raw in raws {
            query.read(raw, now, offset);
        }
        // Words are counted in a bit set. Nobody types this many.
        query.terms.truncate(TERMS);
        query
    }

    pub fn is_empty(&self) -> bool {
        let filters = [&self.agents, &self.tools, &self.files, &self.models];
        self.terms.is_empty()
            && filters.iter().all(|rules| rules.is_empty())
            && self.kinds.is_empty()
            && self.costs.is_empty()
            && (self.failed, self.running) == (None, None)
            && (self.after, self.before) == (None, None)
    }

    fn read(&mut self, raw: Raw<'_>, now: Millis, offset: Millis) {
        let value = fold(raw.value.trim());
        let Some(key) = raw.key else {
            let pieces = pieces_of(&value);
            let need = match &pieces[..] {
                [] if value.is_empty() => return,
                [only] if *only == value => Need::Word(value),
                _ => Need::Phrase { text: value, pieces },
            };
            let term = Term { need, not: raw.not };
            if !self.terms.contains(&term) {
                self.terms.push(term);
            }
            return;
        };
        // `agent:` on its own is a filter being typed.
        if value.is_empty() {
            return;
        }
        let rule = Rule { text: value.clone(), not: raw.not };
        match key {
            "agent" => self.agents.push(rule),
            "tool" => self.tools.push(rule),
            "file" => self.files.push(rule),
            "model" => self.models.push(rule),
            "is" => match value.as_str() {
                "failed" | "error" => self.failed = Some(!raw.not),
                "running" | "live" => self.running = Some(!raw.not),
                name => match kind_named(name) {
                    Some(kind) => self.kinds.push((kind, raw.not)),
                    None => self.problems.push(format!(
                        "is:{name} is not known. Use failed, running, prompt, answer, thinking, read, edit, search, shell, check, web or agent."
                    )),
                },
            },
            "before" | "after" => match moment(&value, now, offset) {
                // Turned around, "not before" is "after" and the other way round.
                Some(at) if (key == "after") != raw.not => self.after = Some(self.after.map_or(at, |old| old.max(at))),
                Some(at) => self.before = Some(self.before.map_or(at, |old| old.min(at))),
                None => self.problems.push(format!("{key}: needs a date like 2026-12-24, or an age like 3d or 2h.")),
            },
            _ => match amount(&value) {
                Some((order, same, dollars)) => self.costs.push((order, same, dollars)),
                None => self.problems.push("cost: needs an amount like >0.10 or <1.".into()),
            },
        }
    }

    fn allows(&self, index: &Index, step: &Step) -> bool {
        let Some(record) = index.case.records.get(step.record) else { return false };
        let one = |rules: &[Rule], values: &[&str]| {
            let met = |rule: &Rule| values.iter().any(|value| rule.meets(value));
            let mut wanted = rules.iter().filter(|rule| !rule.not).peekable();
            (wanted.peek().is_none() || wanted.any(met)) && !rules.iter().any(|rule| rule.not && met(rule))
        };
        let in_time = self.after.is_none_or(|at| step.at >= at) && self.before.is_none_or(|at| step.at < at);
        if !in_time
            || self.failed.is_some_and(|failed| failed != step.failed)
            || self.running.is_some_and(|live| live != step.live)
        {
            return false;
        }
        if !self.kinds.is_empty() {
            let mut wanted = self.kinds.iter().filter(|(_, not)| !not).peekable();
            if wanted.peek().is_some() && !wanted.any(|(kind, _)| *kind == step.kind)
                || self.kinds.iter().any(|(kind, not)| *not && *kind == step.kind)
            {
                return false;
            }
        }
        if !self.costs.is_empty() {
            let Some(cost) = step.cost else { return false };
            let met = |(order, same, dollars): &(Ordering, bool, f64)| {
                let found = cost.total_cmp(dollars);
                found == *order || *same && found == Ordering::Equal
            };
            if !self.costs.iter().all(met) {
                return false;
            }
        }
        let model = || record.info.model.as_ref().map(ModelRef::label).unwrap_or_default();
        (self.agents.is_empty() || one(&self.agents, &[record.agent()]))
            && (self.tools.is_empty() || one(&self.tools, &[step.tool.as_deref().unwrap_or_default()]))
            && (self.models.is_empty() || one(&self.models, &[&model()]))
            && (self.files.is_empty() || one(&self.files, &step.files.iter().map(|file| &**file).collect::<Vec<_>>()))
    }
}

fn kind_named(name: &str) -> Option<Kind> {
    Some(match name {
        "title" => Kind::Title,
        "prompt" => Kind::Prompt,
        "answer" => Kind::Answer,
        "thinking" => Kind::Thinking,
        "read" => Kind::Tool(ToolKind::Read),
        "edit" => Kind::Tool(ToolKind::Edit),
        "search" => Kind::Tool(ToolKind::Search),
        "shell" | "command" => Kind::Tool(ToolKind::Shell),
        "check" => Kind::Tool(ToolKind::Verify),
        "web" => Kind::Tool(ToolKind::Web),
        "agent" => Kind::Tool(ToolKind::Agent),
        _ => return None,
    })
}

/// `2026-12-24`, `today`, `yesterday`, or an age: `30m`, `2h`, `3d`, `1w`.
fn moment(value: &str, now: Millis, offset: Millis) -> Option<Millis> {
    let midnight = |days: f64| days * DAY - offset;
    let today = ((now + offset) / DAY).floor();
    match value {
        "today" => return Some(midnight(today)),
        "yesterday" => return Some(midnight(today - 1.0)),
        _ => {}
    }
    if let Some((unit, digits)) = value.chars().next_back().map(|unit| (unit, &value[..value.len() - unit.len_utf8()]))
        && let Ok(count) = digits.parse::<f64>()
        && count.is_finite()
        && count >= 0.0
    {
        let each = match unit {
            'm' => 60_000.0,
            'h' => 3_600_000.0,
            'd' => DAY,
            'w' => 7.0 * DAY,
            _ => 0.0,
        };
        if each > 0.0 {
            return Some(now - count * each);
        }
    }
    let mut parts = value.split('-').map(|part| part.parse::<i64>().ok());
    let (year, month, day) = (parts.next()??, parts.next()??, parts.next()??);
    let real = (1970..=9999).contains(&year) && (1..=12).contains(&month) && (1..=31).contains(&day);
    (real && parts.next().is_none()).then(|| midnight(day_number(year, month, day) as f64))
}

/// Days since 1970-01-01, counted in years that start in March so the leap day comes last.
fn day_number(year: i64, month: i64, day: i64) -> i64 {
    let year = if month <= 2 { year - 1 } else { year };
    let era = year.div_euclid(400);
    let of_era = year - era * 400;
    let of_year = (153 * ((month + 9) % 12) + 2) / 5 + day - 1;
    era * 146_097 + of_era * 365 + of_era / 4 - of_era / 100 + of_year - 719_468
}

fn amount(value: &str) -> Option<(Ordering, bool, f64)> {
    let (order, rest) = match value.chars().next()? {
        '>' => (Ordering::Greater, &value[1..]),
        '<' => (Ordering::Less, &value[1..]),
        _ => (Ordering::Greater, value),
    };
    // A bare amount means "at least that much", since nothing costs exactly 0.10.
    let bare = rest.len() == value.len();
    let (same, rest) = rest.strip_prefix('=').map_or((bare, rest), |rest| (true, rest));
    let dollars = rest.trim_start_matches('$').parse::<f64>().ok().filter(|dollars| dollars.is_finite())?;
    Some((order, same, dollars))
}

/// A full path, or one with a line number behind it, as compilers and editors print them.
fn pasted_path(text: &str) -> Option<String> {
    let text = fold(text.trim().trim_matches(['"', '\'', '`']));
    let path = without_line(&text);
    let numbered = path.len() < text.len();
    let drive = path.as_bytes().get(1) == Some(&b':') && path.as_bytes().get(2) == Some(&b'/');
    let whole = drive || path.starts_with('/') || path.starts_with("./");
    let name = path.rsplit('/').next()?;
    let ending = name.rsplit_once('.').is_some_and(|(_, end)| end.starts_with(char::is_alphabetic));
    let file = ending && !path.contains(['\n', '*', '"', '<', '>']);
    // Spaces are fine in a full path, but "see a.ts:3" is a sentence.
    let spaced = path.contains(char::is_whitespace);
    (file && !path.contains("://") && (whole && path.matches('/').count() > 1 || numbered && !spaced))
        .then(|| path.trim_start_matches("./").to_owned())
}

/// Drops a line and column from the end: `:12`, `:12:4`, `(12,4)`.
fn without_line(text: &str) -> &str {
    let number = |text: &str| !text.is_empty() && text.chars().all(|c| c.is_ascii_digit());
    let text = text.trim_end_matches([':', ',']);
    if let Some((path, place)) = text.strip_suffix(')').and_then(|text| text.rsplit_once('('))
        && place.split(',').all(|part| number(part.trim()))
    {
        return path;
    }
    let mut path = text;
    for _ in 0..2 {
        match path.rsplit_once(':') {
            Some((before, line)) if number(line) => path = before,
            _ => break,
        }
    }
    path
}

/// The words of a message pasted whole. Numbers differ from run to run, so they do not count.
fn pasted_message(text: &str) -> Option<Vec<String>> {
    let folded = fold(text.trim());
    let count = folded.split_whitespace().count();
    let trouble = ["error", "exception", "failed", "panicked", "cannot", "not found", "undefined"];
    let telling = trouble.iter().any(|word| folded.contains(word)) && folded.contains([':', '(', '\'', '\n']);
    if !(folded.contains('\n') && count > 3 || count >= 8 || count >= 5 && telling) {
        return None;
    }
    let mut words: Vec<String> = Vec::new();
    for piece in pieces_of(&folded) {
        let telling = piece.chars().nth(1).is_some() && !piece.chars().all(|c| c.is_ascii_digit());
        if telling && !words.contains(&piece) && words.len() < 60 {
            words.push(piece);
        }
    }
    (words.len() > 2).then_some(words)
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Hit {
    pub step: usize,
    /// The text of the step that matched best.
    pub doc: usize,
    pub score: f32,
}

#[derive(Clone, Debug, PartialEq)]
pub struct SessionHits {
    /// Its place in the list that was searched.
    pub index: usize,
    pub score: f32,
    /// The newest step found.
    pub newest: Millis,
    /// Best first, at most [`PER_SESSION`].
    pub hits: Vec<Hit>,
    pub total: usize,
    /// No single step holds all the words, only the session as a whole.
    pub scattered: bool,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Found {
    pub sessions: Vec<SessionHits>,
    pub steps: usize,
    /// Which agents, tools and files the steps belong to, most steps first.
    pub agents: Vec<(Arc<str>, usize)>,
    pub tools: Vec<(Arc<str>, usize)>,
    pub files: Vec<(Arc<str>, usize)>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Order {
    #[default]
    Best,
    Newest,
}

/// None when `stop` was set, because a newer search has taken over.
pub fn search(indexes: &[Arc<Index>], query: &Query, order: Order, now: Millis, stop: &AtomicBool) -> Option<Found> {
    let wanted: Vec<&Term> = query.terms.iter().filter(|term| !term.not).collect();
    let unwanted: Vec<&Term> = query.terms.iter().filter(|term| term.not).collect();
    let read: Vec<Option<Vec<Vec<f32>>>> = spread(indexes.len(), |ix| {
        if stop.load(Memory::Relaxed) {
            return None;
        }
        Some(wanted.iter().map(|term| indexes[ix].matching(&term.need)).collect())
    });
    let total: usize = indexes.iter().map(|index| index.docs.len()).sum();
    let rarity: Vec<f32> = (0..wanted.len())
        .map(|term| {
            let held = read.iter().flatten().flat_map(|found| &found[term]).filter(|quality| **quality > 0.0).count();
            (1.0 + total as f32 / held.max(1) as f32).ln().max(0.2)
        })
        .collect();
    let ranked = spread(indexes.len(), |ix| {
        let qualities = read[ix].as_ref()?;
        let missing = qualities.iter().any(|found| found.iter().all(|quality| *quality == 0.0));
        if missing || stop.load(Memory::Relaxed) {
            return None;
        }
        let index = &indexes[ix];
        let not: Vec<Vec<f32>> = unwanted.iter().map(|term| index.matching(&term.need)).collect();
        let (session, steps) = rank(index, ix, query, qualities, &not, &rarity, now)?;
        let mut tallies = [Tally::default(), Tally::default(), Tally::default()];
        for step in steps {
            let step = &index.steps[step];
            if let Some(record) = index.case.records.get(step.record) {
                tallies[0].add(record.agent(), 1);
            }
            step.tool.iter().for_each(|tool| tallies[1].add(tool, 1));
            step.files.iter().for_each(|file| tallies[2].add(file, 1));
        }
        Some((session, tallies))
    });
    if stop.load(Memory::Relaxed) {
        return None;
    }
    let mut found = Found::default();
    let mut tallies = [Tally::default(), Tally::default(), Tally::default()];
    for (session, own) in ranked.into_iter().flatten() {
        found.steps += session.total;
        found.sessions.push(session);
        for (all, own) in tallies.iter_mut().zip(own) {
            own.0.iter().for_each(|(name, count)| all.add(name, *count));
        }
    }
    let [agents, tools, files] = tallies;
    found.sessions.sort_by(|a, b| match order {
        Order::Best => b.score.total_cmp(&a.score),
        Order::Newest => b.newest.total_cmp(&a.newest),
    });
    if order == Order::Newest {
        for session in &mut found.sessions {
            let index = &indexes[session.index];
            session.hits.sort_by(|a, b| index.steps[b.step].at.total_cmp(&index.steps[a.step].at));
        }
    }
    (found.agents, found.tools, found.files) = (agents.ranked(), tools.ranked(), files.ranked());
    Some(found)
}

/// Answers `work` for every number below `count`, in order, on a few threads.
fn spread<T: Send>(count: usize, work: impl Fn(usize) -> T + Sync) -> Vec<T> {
    let threads = std::thread::available_parallelism().map_or(1, |threads| threads.get().min(6));
    if count < 12 || threads == 1 {
        return (0..count).map(work).collect();
    }
    let share = count.div_ceil(threads);
    let work = &work;
    std::thread::scope(|scope| {
        let parts: Vec<_> = (0..count)
            .step_by(share)
            .map(|from| scope.spawn(move || (from..(from + share).min(count)).map(work).collect::<Vec<T>>()))
            .collect();
        parts
            .into_iter()
            .flat_map(|part| part.join().unwrap_or_else(|panic| std::panic::resume_unwind(panic)))
            .collect()
    })
}

#[derive(Default)]
struct Tally(FxHashMap<Arc<str>, usize>);

impl Tally {
    fn add(&mut self, name: &str, more: usize) {
        match self.0.get_mut(name) {
            Some(count) => *count += more,
            None => drop(self.0.insert(name.into(), more)),
        }
    }

    fn ranked(self) -> Vec<(Arc<str>, usize)> {
        let mut names: Vec<_> = self.0.into_iter().collect();
        names.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
        names
    }
}

fn rank(
    index: &Index,
    ix: usize,
    query: &Query,
    qualities: &[Vec<f32>],
    not: &[Vec<f32>],
    rarity: &[f32],
    now: Millis,
) -> Option<(SessionHits, Vec<usize>)> {
    let all = (1u32 << qualities.len()) - 1;
    let mut together = 0u32;
    let mut hits: Vec<(Hit, u32)> = Vec::new();
    let mut best = vec![0.0f32; qualities.len()];
    for (ix, step) in index.steps.iter().enumerate() {
        let docs = index.docs_of(ix);
        // With filters alone the titles would only repeat the headings.
        if docs.is_empty() || qualities.is_empty() && step.kind == Kind::Title {
            continue;
        }
        best.fill(0.0);
        let (mut held, mut top) = (0u32, (0.0f32, docs.start));
        for doc in docs.clone() {
            let weight = index.docs[doc].place.weight();
            let mut own = if qualities.is_empty() { weight } else { 0.0 };
            for (term, quality) in qualities.iter().enumerate().filter(|(_, quality)| quality[doc] > 0.0) {
                let score = weight * quality[doc] * rarity[term];
                held |= 1 << term;
                best[term] = best[term].max(score);
                own += score;
            }
            // Looking for failures, the message is worth more than the command.
            if qualities.is_empty() && query.failed == Some(true) && index.docs[doc].place == Place::Output {
                own += 10.0;
            }
            if own > top.0 {
                top = (own, doc);
            }
        }
        if held == 0 && all != 0
            || not.iter().any(|not| docs.clone().any(|doc| not[doc] > 0.0))
            || !query.allows(index, step)
        {
            continue;
        }
        together |= held;
        let age = ((now - step.at) / DAY).max(0.0) as f32;
        let fresh = 0.6 + 0.4 / (1.0 + age / 14.0);
        let score = if all == 0 { fresh } else { best.iter().sum::<f32>() * fresh };
        hits.push((Hit { step: ix, doc: top.1, score }, held));
    }
    if hits.is_empty() || together != all {
        return None;
    }
    // The session's title stands above its steps already, so it only counts towards the score.
    let title = (all != 0 && hits.len() > 1 && index.steps[hits[0].0.step].kind == Kind::Title && hits[0].0.step == 0)
        .then(|| hits.remove(0));
    let bonus = title.map_or(0.0, |(hit, _)| hit.score * 0.5);
    let scattered = !hits.iter().any(|(_, held)| *held == all);
    if !scattered {
        hits.retain(|(_, held)| *held == all);
    }
    let mut hits: Vec<Hit> = hits.into_iter().map(|(hit, _)| hit).collect();
    let newest = hits.iter().map(|hit| index.steps[hit.step].at).fold(0.0, f64::max);
    let steps: Vec<usize> = hits.iter().map(|hit| hit.step).collect();
    let newest_first = |a: &Hit, b: &Hit| index.steps[b.step].at.total_cmp(&index.steps[a.step].at);
    let best_first = |a: &Hit, b: &Hit| b.score.total_cmp(&a.score).then_with(|| newest_first(a, b));
    if hits.len() > PER_SESSION {
        hits.select_nth_unstable_by(PER_SESSION, best_first);
        hits.truncate(PER_SESSION);
    }
    hits.sort_by(best_first);
    if !scattered && qualities.len() > 1 {
        for hit in hits.iter_mut().take(CLOSE) {
            hit.score *= 1.5 + nearness(&index.marks(hit.doc, query), qualities.len());
        }
        hits.sort_by(best_first);
    }
    let more: f32 = hits.iter().skip(1).take(4).map(|hit| hit.score * 0.1).sum();
    let score = (hits.first()?.score + more + bonus) * if scattered { 0.4 } else { 1.0 };
    let total = steps.len();
    Some((SessionHits { index: ix, score, newest, hits, total, scattered }, steps))
}

/// 1 when all terms stand side by side, falling to 0 as the shortest stretch with all of them grows.
fn nearness(marks: &[(Range<usize>, usize)], terms: usize) -> f32 {
    let mut counts: FxHashMap<usize, usize> = FxHashMap::default();
    let (mut from, mut shortest) = (0, None::<usize>);
    for (mark, term) in marks {
        *counts.entry(*term).or_default() += 1;
        while counts.len() == terms {
            let length = mark.end.saturating_sub(marks[from].0.start);
            shortest = Some(shortest.map_or(length, |old| old.min(length)));
            let first = marks[from].1;
            if let Some(count) = counts.get_mut(&first) {
                *count -= 1;
                if *count == 0 {
                    counts.remove(&first);
                }
            }
            from += 1;
        }
    }
    shortest.map_or(0.0, |length| 1.0 / (1.0 + length as f32 / 120.0))
}
