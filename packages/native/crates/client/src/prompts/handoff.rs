//! A brief for a new session, made from the log of an old one without asking a model.
//!
//! Everything here is found by plain rules, so it can miss things. The user reads it and drops what does not matter.

use indexmap::IndexMap;
use rustc_hash::FxHashSet;
use serde_json::Value;

use crate::model::{Part as Part_, *};
use crate::store::{RunState, Store};

/// A prompt longer than this is cut in the middle.
const LONG: usize = 700;
/// The newest of each kind are kept: a brief that lists everything is no brief.
const DECISIONS: usize = 14;
const COMMANDS: usize = 12;
const OPEN: usize = 16;
/// How much of one long answer is searched for sentences.
const SEARCHED: usize = 40_000;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Part {
    Summary,
    Asked,
    Done,
    Found,
    Failing,
    Decided,
    Open,
    Place,
}

impl Part {
    /// How the part is headed, in the app and in the brief.
    pub fn title(self) -> &'static str {
        match self {
            Self::Summary => "Summary of the earlier part",
            Self::Asked => "What was asked",
            Self::Done => "What was done",
            Self::Found => "What subagents reported",
            Self::Failing => "Still failing",
            Self::Decided => "Decided",
            Self::Open => "Still open",
            Self::Place => "Where things are",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Entry {
    /// As it goes into the brief.
    pub text: String,
    pub on: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Section {
    pub part: Part,
    pub entries: Vec<Entry>,
    /// Older ones that were left out.
    pub more: usize,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Brief {
    pub title: String,
    pub sections: Vec<Section>,
    /// Messages of the session itself that were read.
    pub messages: usize,
    /// The server has older messages that are not loaded.
    pub partial: bool,
}

/// Cuts a long text in the middle and says how much is gone.
pub fn shorten(text: &str, most: usize) -> String {
    let text = text.trim();
    let count = text.chars().count();
    if count <= most {
        return text.to_owned();
    }
    let (head, tail) = (most * 3 / 4, most / 4);
    let at = |ix: usize| text.char_indices().nth(ix).map_or(text.len(), |(ix, _)| ix);
    let (start, end) = (&text[..at(head)], &text[at(count - tail)..]);
    let start = start.rsplit_once(char::is_whitespace).map_or(start, |(start, _)| start);
    let end = end.split_once(char::is_whitespace).map_or(end, |(_, end)| end);
    format!("{} [... shortened ...] {}", start.trim_end(), end.trim_start())
}

fn cut(text: &str, most: usize) -> String {
    match text.char_indices().nth(most) {
        Some((end, _)) => format!("{}...", text[..end].trim_end()),
        None => text.to_owned(),
    }
}

/// Everything worth passing on from this session and its subagents.
pub fn collect(store: &Store, root: &Id, branch: Option<&str>) -> Brief {
    let Some(session) = store.session(root) else { return Brief::default() };
    let title = session.info.title.clone().unwrap_or_default();
    let folder = session.info.location.directory.clone();
    let messages = kept(store, root);
    let mut brief = Brief {
        title,
        messages: messages.len(),
        partial: store.transcript(root).is_some_and(|transcript| transcript.older.is_some()),
        sections: Vec::new(),
    };
    let compacted = messages.iter().rposition(|message| {
        matches!(&message.body, MessageBody::Compaction { status, summary, .. }
            if status != "running" && status != "failed" && !summary.trim().is_empty())
    });
    let since = compacted.map_or(0, |ix| ix + 1);

    let summary = compacted.and_then(|ix| match &messages[ix].body {
        MessageBody::Compaction { summary, .. } => Some(entry(summary.trim(), true)),
        _ => None,
    });
    let asked = messages.iter().enumerate().filter_map(|(ix, message)| match &message.body {
        MessageBody::User { text, .. } if !text.trim().is_empty() => Some(entry(shorten(text, LONG), ix >= since)),
        _ => None,
    });
    let family = family(store, root);
    let work = Work::read(store, &family);
    let place = [
        (!folder.is_empty()).then(|| format!("Folder: {folder}")),
        branch.map(|branch| format!("Branch: {branch}")),
        (!brief.title.is_empty()).then(|| format!("Earlier session: \"{}\"", brief.title)),
    ];

    brief.push(Part::Summary, summary.into_iter().collect(), 1);
    brief.push(Part::Asked, unique(asked), usize::MAX);
    brief.push(Part::Done, work.done(&folder), usize::MAX);
    brief.push(Part::Found, reports(store, &family), COMMANDS);
    brief.push(Part::Failing, work.failing(store, &family), COMMANDS);
    brief.push(Part::Decided, decisions(messages, since), DECISIONS);
    brief.push(Part::Open, open(store, root, &family, messages), OPEN);
    brief.push(Part::Place, place.into_iter().flatten().map(|text| entry(text, true)).collect(), 3);
    brief
}

impl Brief {
    /// Keeps the newest `most` of these.
    fn push(&mut self, part: Part, mut entries: Vec<Entry>, most: usize) {
        let more = entries.len().saturating_sub(most);
        entries.drain(..more);
        if !entries.is_empty() {
            self.sections.push(Section { part, entries, more });
        }
    }

    /// The brief as text, from what is ticked. `next` is what the new session should do first.
    pub fn text(&self, next: &str) -> String {
        let mut out = String::new();
        for section in &self.sections {
            let on: Vec<_> = section.entries.iter().filter(|entry| entry.on).collect();
            if on.is_empty() {
                continue;
            }
            out.push_str(&format!("\n\n## {}\n", section.part.title()));
            for (ix, entry) in on.iter().enumerate() {
                if section.part == Part::Summary {
                    out.push_str(&format!("\n{}", entry.text));
                    continue;
                }
                let mark = if section.part == Part::Asked { format!("{}. ", ix + 1) } else { "- ".to_owned() };
                let inner = format!("\n{}", " ".repeat(mark.len()));
                out.push_str(&format!("\n{mark}{}", entry.text.replace('\n', &inner).replace(&format!("{inner}\n"), "\n\n")));
            }
        }
        let next = next.trim();
        if out.is_empty() && next.is_empty() {
            return out;
        }
        if !next.is_empty() {
            out.push_str(&format!("\n\n## Do this next\n\n{next}"));
        }
        let what = if self.title.is_empty() { "an earlier session".to_owned() } else { format!("the session \"{}\"", self.title) };
        format!("This carries on from {what}. The notes below come from its log, so check the files before you rely on them.{out}")
    }

    /// How many entries are ticked, and how many there are.
    pub fn count(&self) -> (usize, usize) {
        let entries = || self.sections.iter().flat_map(|section| &section.entries);
        (entries().filter(|entry| entry.on).count(), entries().count())
    }
}

/// Tokens the open session holds now and its model's limit, from its last finished step.
pub fn held(store: &Store, id: &Id) -> Option<(usize, usize)> {
    let used = f64::from(store.context_used(id)?);
    let model = store.transcript(id)?.messages.iter().rev().find_map(|message| match &message.body {
        MessageBody::Assistant(assistant) if assistant.tokens.is_some() => Some(&assistant.model),
        _ => None,
    })?;
    let limit = store.model(model)?.limit.context;
    Some(((used * limit).round() as usize, limit.round() as usize))
}

fn entry(text: impl Into<String>, on: bool) -> Entry {
    Entry { text: text.into(), on }
}

/// Without repeats. The later one stays, since what was said last counts.
fn unique(entries: impl DoubleEndedIterator<Item = Entry>) -> Vec<Entry> {
    let mut seen = FxHashSet::default();
    let mut kept: Vec<_> = entries.rev().filter(|entry| seen.insert(entry.text.to_lowercase())).collect();
    kept.reverse();
    kept
}

/// The messages that still stand: what was undone is not part of the story.
fn kept<'a>(store: &'a Store, id: &Id) -> &'a [Message] {
    let Some(transcript) = store.transcript(id) else { return &[] };
    let undone = store
        .session(id)
        .and_then(|session| session.info.revert.as_ref())
        .and_then(|revert| transcript.position(&revert.message));
    &transcript.messages[..undone.unwrap_or(transcript.messages.len())]
}

fn family(store: &Store, root: &Id) -> Vec<Id> {
    let mut family = vec![root.clone()];
    let mut ix = 0;
    while ix < family.len() {
        for child in store.children(&family[ix]) {
            if !family.contains(&child.info.id) {
                family.push(child.info.id.clone());
            }
        }
        ix += 1;
    }
    family
}

#[derive(Default)]
struct Edits {
    times: usize,
    added: u64,
    removed: u64,
}

struct Outcome {
    /// Why it failed, or none when it passed.
    error: Option<String>,
    at: Millis,
}

/// What the tools did, by file and by command. Only the last result of a command counts.
#[derive(Default)]
struct Work {
    files: IndexMap<String, Edits>,
    commands: IndexMap<String, Outcome>,
    /// Edits that failed, by file, and are still without a later one that worked.
    edits: IndexMap<String, Outcome>,
}

impl Work {
    fn read(store: &Store, family: &[Id]) -> Self {
        let mut calls: Vec<(Millis, &ToolPart)> = Vec::new();
        let mut work = Self::default();
        for message in family.iter().flat_map(|id| kept(store, id)) {
            match &message.body {
                MessageBody::Assistant(assistant) => calls.extend(assistant.content.iter().filter_map(|part| match part {
                    Part_::Tool(tool) => Some((tool.time.completed.unwrap_or(message.time.created), tool)),
                    _ => None,
                })),
                MessageBody::Shell { command, exit: Some(exit), output, .. } => {
                    let output = output.as_ref().map(|output| output.output.as_str()).unwrap_or_default();
                    work.command(command, *exit as i64, output, message.time.created);
                }
                _ => {}
            }
        }
        // Agents work side by side, so the order of time and not of sessions says which result is the last.
        calls.sort_by(|a, b| a.0.total_cmp(&b.0));
        for (at, tool) in calls {
            work.tool(at, tool);
        }
        work
    }

    fn command(&mut self, command: &str, exit: i64, output: &str, at: Millis) {
        let command = command.trim();
        if command.is_empty() || !tells(command) {
            return;
        }
        let error = (exit != 0).then(|| reason(output).unwrap_or_else(|| format!("it ended with code {exit}")));
        self.result(command, error, at);
    }

    fn result(&mut self, command: &str, error: Option<String>, at: Millis) {
        let command = cut(&command.split_whitespace().collect::<Vec<_>>().join(" "), 200);
        if self.commands.get(&command).is_none_or(|known| known.at <= at) {
            self.commands.shift_remove(&command);
            self.commands.insert(command, Outcome { error, at });
        }
    }

    fn tool(&mut self, at: Millis, tool: &ToolPart) {
        let (input, metadata) = (tool.state.input(), tool.state.metadata());
        let text = |keys: &[&str]| keys.iter().find_map(|key| input?.get(key)?.as_str()).unwrap_or_default();
        let failure = match &tool.state {
            ToolState::Error { error, .. } => Some(cut(first_line(&error.message), 200)),
            ToolState::Completed { .. } => None,
            _ => return,
        };
        match ToolKind::of(&tool.name) {
            ToolKind::Edit => {
                let changes = changes(input, metadata);
                for (file, added, removed) in changes {
                    if failure.is_some() {
                        self.edits.insert(file, Outcome { error: failure.clone(), at });
                        continue;
                    }
                    self.edits.shift_remove(&file);
                    let edits = self.files.entry(file).or_default();
                    edits.times += 1;
                    edits.added += added;
                    edits.removed += removed;
                }
            }
            ToolKind::Shell => {
                let command = text(&["command", "code"]);
                let exit = ["exit", "exitCode"].iter().find_map(|key| metadata?.get(key)?.as_i64());
                match (failure, exit) {
                    (Some(error), _) if tells(command) => self.result(command, Some(error), at),
                    // Without a code the command moved to the background, and nobody knows how it ended.
                    (None, Some(exit)) => self.command(command, exit, &tool.state.text(), at),
                    _ => {}
                }
            }
            ToolKind::Verify => {
                let what = Some(text(&["command", "kind", "check"])).filter(|what| !what.is_empty());
                let status = metadata.and_then(|metadata| metadata.get("status")?.as_str()).unwrap_or_default();
                let error = match status {
                    _ if failure.is_some() => failure,
                    "failed" | "errored" => Some(reason(&tool.state.text()).unwrap_or_else(|| "it failed".to_owned())),
                    "passed" => None,
                    _ => return,
                };
                self.result(what.unwrap_or(&tool.name), error, at);
            }
            _ => {}
        }
    }

    fn done(&self, folder: &str) -> Vec<Entry> {
        let files = self.files.iter().map(|(file, edits)| {
            let times = if edits.times == 1 { "edited once".to_owned() } else { format!("edited {} times", edits.times) };
            let lines = if edits.added + edits.removed > 0 {
                format!(", {} lines added and {} removed", edits.added, edits.removed)
            } else {
                String::new()
            };
            entry(format!("`{}`: {times}{lines}", within(file, folder)), true)
        });
        let passed: Vec<_> = self.commands.iter().filter(|(_, outcome)| outcome.error.is_none()).collect();
        let newest = passed.len().saturating_sub(COMMANDS);
        files.chain(passed[newest..].iter().map(|(command, _)| entry(format!("Passed: `{command}`"), true))).collect()
    }

    fn failing(&self, store: &Store, family: &[Id]) -> Vec<Entry> {
        let commands = self
            .commands
            .iter()
            .filter_map(|(command, outcome)| Some(entry(format!("`{command}`: {}", outcome.error.as_ref()?), true)));
        let edits = self
            .edits
            .iter()
            .filter_map(|(file, outcome)| Some(entry(format!("An edit of `{file}` failed: {}", outcome.error.as_ref()?), true)));
        let sessions = family.iter().enumerate().filter_map(|(ix, id)| {
            let session = store.session(id).filter(|session| session.run == RunState::Failed)?;
            let error = kept(store, id).iter().rev().find_map(|message| match &message.body {
                MessageBody::Idle { error, .. } => error.as_ref(),
                MessageBody::Assistant(assistant) => assistant.error.as_ref(),
                _ => None,
            });
            let error = error.map(|error| first_line(&error.message)).filter(|error| !error.is_empty());
            let who = if ix == 0 {
                "The session itself".to_owned()
            } else {
                format!("The subagent \"{}\"", session.info.title.as_deref().unwrap_or("without a name"))
            };
            Some(entry(format!("{who} stopped with an error: {}", cut(error.unwrap_or("no reason was given"), 200)), true))
        });
        commands.chain(edits).chain(sessions).collect()
    }
}



fn first_line(text: &str) -> &str {
    text.lines().map(str::trim).find(|line| !line.is_empty()).unwrap_or_default()
}

/// The line of a command's output that most likely says what is wrong.
fn reason(output: &str) -> Option<String> {
    let lines = || output.lines().map(str::trim).filter(|line| !line.is_empty());
    let telling = lines().find(|line| {
        let line = line.to_lowercase();
        let zero = line.starts_with("0 ") || line.contains(" 0 fail") || line.contains(" 0 error");
        !zero && ["error", "fail", "panicked", "expected", "not found", "cannot"].iter().any(|word| line.contains(word))
    });
    telling.or_else(|| lines().last()).map(|line| cut(line, 200))
}

/// Whether the result of a command says something about the work. Looking around does not.
fn tells(command: &str) -> bool {
    const LOOKS: &[&str] = &[
        "awk", "cat", "cd", "dir", "echo", "find", "grep", "head", "jq", "ls", "pwd", "rg", "sed", "sleep", "tail",
        "tree", "type", "wc", "where", "which",
    ];
    const GIT_LOOKS: &[&str] = &["blame", "branch", "diff", "grep", "log", "ls-files", "remote", "rev-parse", "show", "status"];
    command.split(['&', ';', '|', '\n']).any(|step| {
        let mut words = step.split_whitespace();
        let Some(first) = words.next() else { return false };
        if first == "git" {
            return !words.next().is_some_and(|word| GIT_LOOKS.contains(&word));
        }
        !LOOKS.contains(&first) && !step.trim_start().starts_with('#')
    })
}

/// The files an edit touched, with lines added and removed where the tool counted them.
fn changes(input: Option<&Value>, metadata: Option<&Value>) -> Vec<(String, u64, u64)> {
    let count = |value: &Value, key: &str| value.get(key).and_then(Value::as_u64).unwrap_or_default();
    let named = |value: &Value| {
        ["path", "filePath", "file_path", "file"].iter().find_map(|key| value.get(key)?.as_str()).map(|path| path.replace('\\', "/"))
    };
    let files: Vec<_> = metadata
        .and_then(|metadata| metadata.get("files")?.as_array())
        .into_iter()
        .flatten()
        .filter_map(|file| Some((named(file)?, count(file, "additions"), count(file, "deletions"))))
        .collect();
    if !files.is_empty() {
        return files;
    }
    if let Some(file) = input.and_then(named) {
        let zero = Value::Null;
        let metadata = metadata.unwrap_or(&zero);
        return vec![(file, count(metadata, "additions"), count(metadata, "deletions"))];
    }
    let patch = ["patchText", "patch", "input"].iter().find_map(|key| input?.get(key)?.as_str()).unwrap_or_default();
    patch
        .lines()
        .filter_map(|line| {
            let line = line.strip_prefix("*** ")?;
            let file = ["Update File: ", "Add File: ", "Delete File: "].iter().find_map(|mark| line.strip_prefix(mark))?;
            Some((file.trim().replace('\\', "/"), 0, 0))
        })
        .collect()
}

/// A path as seen from the project folder, when it is in there.
fn within(file: &str, folder: &str) -> String {
    let folder = folder.replace('\\', "/");
    let folder = folder.trim_end_matches('/');
    match file.get(..folder.len()) {
        Some(start) if !folder.is_empty() && start.eq_ignore_ascii_case(folder) && file[folder.len()..].starts_with('/') => {
            file[folder.len() + 1..].to_owned()
        }
        _ => file.to_owned(),
    }
}

fn last_words(messages: &[Message]) -> Option<&str> {
    messages.iter().rev().find_map(|message| match &message.body {
        MessageBody::Assistant(assistant) => assistant.content.iter().rev().find_map(|part| match part {
            Part_::Text { text } if !text.trim().is_empty() => Some(text.trim()),
            _ => None,
        }),
        _ => None,
    })
}

fn reports(store: &Store, family: &[Id]) -> Vec<Entry> {
    family[1..]
        .iter()
        .filter_map(|id| {
            let session = store.session(id).filter(|session| !session.run.is_live() && session.run != RunState::Failed)?;
            let words = last_words(kept(store, id))?;
            let title = session.info.title.as_deref().unwrap_or("Subagent");
            Some(entry(format!("{title}: {}", shorten(words, 500)), true))
        })
        .collect()
}

/// The sentences of a text, without code, tables, headings and markers.
pub fn sentences(text: &str) -> Vec<String> {
    let mut found = Vec::new();
    let mut code = false;
    let end = text.char_indices().nth(SEARCHED).map_or(text.len(), |(ix, _)| ix);
    for line in text[..end].lines() {
        let line = line.trim();
        if line.starts_with("```") || line.starts_with("~~~") {
            code = !code;
            continue;
        }
        if code || line.is_empty() || line.starts_with(['#', '|', '>']) {
            continue;
        }
        let line = line.trim_start_matches(['-', '*', '+', '•']).trim_start();
        let digits = line.bytes().take_while(u8::is_ascii_digit).count();
        let line = if digits > 0 { line[digits..].strip_prefix([' ', '.', ')']).map_or(line, str::trim_start) } else { line };
        let line = line.trim_start_matches("[ ]").trim_start_matches("[x]").trim_start();
        let mut start = 0;
        let mut quoted = false;
        let mut chars = line.char_indices().peekable();
        while let Some((ix, c)) = chars.next() {
            quoted ^= c == '`';
            let next = chars.peek().map(|(_, next)| *next);
            let stop = matches!(c, '.' | '!' | '?') && !quoted && next.is_none_or(char::is_whitespace);
            let short = line[start..ix].ends_with("e.g") || line[start..ix].ends_with("i.e") || line[start..ix].ends_with("etc");
            if stop && !(short && next.is_some()) {
                found.push(line[start..=ix].trim().to_owned());
                start = ix + c.len_utf8();
            }
        }
        found.push(line[start..].trim().to_owned());
    }
    found.retain(|sentence| sentence.chars().any(char::is_alphanumeric));
    found
}

/// Whether a sentence says that something was chosen or ruled out.
pub fn decides(sentence: &str, user: bool) -> bool {
    let length = sentence.chars().count();
    if !(12..=320).contains(&length) || sentence.ends_with('?') {
        return false;
    }
    let text = format!(" {} ", sentence.to_lowercase().replace('\u{2019}', "'"));
    let has = |words: &[&str]| words.iter().any(|word| text.contains(word));
    let starts = |words: &[&str]| words.iter().any(|word| text[1..].starts_with(word));
    // "I don't know" and "it does not work" tell, they do not choose.
    if has(&[" don't know", " do not know", " don't worry", " don't see ", " do not see ", " don't think ", " if you decide"]) {
        return false;
    }
    let both = has(&[
        " instead of ",
        " instead, ",
        " instead. ",
        " decided ",
        " rather than ",
        " going with ",
        " we will ",
        " we'll ",
        " chose ",
        " settled on ",
        " no longer ",
        " out of scope",
    ]) || starts(&["instead ", "do not ", "don't ", "never ", "keep ", "leave ", "avoid ", "let's "]);
    if !user {
        return both || has(&[" i'll keep ", " i will keep ", " i kept ", " i left ", " on purpose"]);
    }
    both || has(&[" do not ", " don't ", " must ", " never ", " always ", " only ", " keep ", " avoid ", " without ", " prefer "])
}

fn decisions(messages: &[Message], since: usize) -> Vec<Entry> {
    let said = messages.iter().enumerate().flat_map(|(ix, message)| {
        let (texts, user): (Vec<&str>, bool) = match &message.body {
            MessageBody::User { text, .. } => (vec![text], true),
            MessageBody::Assistant(assistant) => {
                let texts = assistant.content.iter().filter_map(|part| match part {
                    Part_::Text { text } => Some(text.as_str()),
                    _ => None,
                });
                (texts.collect(), false)
            }
            _ => (Vec::new(), false),
        };
        let chosen = texts.into_iter().flat_map(sentences).filter(move |sentence| decides(sentence, user));
        let mut found: Vec<_> = chosen
            .map(|sentence| entry(if user { format!("{sentence} (the user)") } else { sentence }, ix >= since))
            .collect();
        found.extend(answers(message).map(|answer| entry(answer, ix >= since)));
        found
    });
    unique(said.collect::<Vec<_>>().into_iter())
}

/// What the user answered when an agent asked with its question tool.
fn answers(message: &Message) -> impl Iterator<Item = String> + '_ {
    let parts = match &message.body {
        MessageBody::Assistant(assistant) => assistant.content.as_slice(),
        _ => &[],
    };
    parts.iter().filter_map(|part| {
        let Part_::Tool(tool) = part else { return None };
        let text = (tool.name == "question").then(|| tool.state.text())?;
        let pairs = text.strip_prefix("User has answered your questions: ")?;
        let pairs = pairs.rsplit_once(". You can now").map_or(pairs, |(pairs, _)| pairs);
        Some(format!("The user answered: {}", cut(&pairs.replace("\"=\"", "\" with \""), 400)))
    })
}

fn open(store: &Store, root: &Id, family: &[Id], messages: &[Message]) -> Vec<Entry> {
    let mut found = Vec::new();
    for form in store.forms.iter().filter(|form| family.contains(&form.session)) {
        let fields: Vec<_> = form.fields.iter().filter_map(|field| field.title.as_deref()).collect();
        let what = if fields.is_empty() { form.title.clone() } else { fields.join(" ") };
        found.push(format!("A question waits for an answer: {}", cut(what.trim(), 300)));
    }
    for request in store.permissions.iter().filter(|request| family.contains(&request.session)) {
        found.push(format!("Waits for permission: {} {}", request.action, cut(&request.resources.join(", "), 200)));
    }
    // A question in the last answer is open. One followed by a prompt has been answered.
    let answer = messages.iter().rev().find(|message| {
        matches!(&message.body, MessageBody::User { .. }) || last_words(std::slice::from_ref(message)).is_some()
    });
    if let Some(words) = answer.and_then(|answer| last_words(std::slice::from_ref(answer)))
        && let Some(question) = sentences(words).into_iter().rev().find(|sentence| sentence.ends_with('?'))
    {
        found.push(format!("The agent asked: {}", cut(&question, 300)));
    }
    found.extend(unfinished(messages).into_iter().map(|step| cut(&step, 300)));
    for item in store.inbox.get(root).into_iter().flatten().filter(|item| !item.text().trim().is_empty()) {
        found.push(format!("Sent, but not read by the agent yet: {}", shorten(item.text(), 300)));
    }
    for session in family[1..].iter().filter_map(|id| store.session(id)) {
        let title = session.info.title.as_deref().unwrap_or("without a name");
        let never = session.info.outcome.is_none() && last_words(kept(store, &session.info.id)).is_none();
        match session.run {
            run if run.is_live() => found.push(format!("A subagent still works on: {title}")),
            RunState::Interrupted => found.push(format!("A subagent was stopped before the end: {title}")),
            RunState::Idle if never => found.push(format!("Handed to a subagent, no answer yet: {title}")),
            _ => {}
        }
    }
    unique(found.into_iter().map(|text| entry(text, true)))
}

/// Steps the agent listed and has not finished: its last to-do list, boxes without a tick, and TODO lines.
fn unfinished(messages: &[Message]) -> Vec<String> {
    let mut list: Option<Vec<String>> = None;
    let mut lines: Vec<String> = Vec::new();
    for message in messages {
        let MessageBody::Assistant(assistant) = &message.body else { continue };
        for part in &assistant.content {
            match part {
                Part_::Tool(tool) if tool.name.contains("todo") => {
                    let Some(todos) = tool.state.input().and_then(|input| input.get("todos")?.as_array()) else { continue };
                    let left = todos.iter().filter_map(|todo| {
                        let status = todo.get("status").and_then(Value::as_str).unwrap_or("pending");
                        let content = todo.get("content")?.as_str()?.trim();
                        let open = !matches!(status, "completed" | "cancelled") && !content.is_empty();
                        open.then(|| if status == "in_progress" { format!("{content} (started)") } else { content.to_owned() })
                    });
                    list = Some(left.collect());
                }
                Part_::Text { text } => {
                    let end = text.char_indices().nth(SEARCHED).map_or(text.len(), |(ix, _)| ix);
                    // A later list of boxes takes the place of an earlier one.
                    let boxes: Vec<_> = text[..end]
                        .lines()
                        .filter_map(|line| line.trim().trim_start_matches(['-', '*', '+']).trim_start().strip_prefix("[ ] "))
                        .map(|step| step.trim().to_owned())
                        .collect();
                    if !boxes.is_empty() || text.contains("[x] ") {
                        lines = boxes;
                    }
                    lines.extend(text[..end].lines().map(str::trim).filter(|line| line.contains("TODO")).map(|line| {
                        line.trim_start_matches(['-', '*', '+', '/', '#']).trim_start().to_owned()
                    }));
                }
                _ => {}
            }
        }
    }
    let mut steps = lines;
    steps.extend(list.unwrap_or_default());
    steps
}
