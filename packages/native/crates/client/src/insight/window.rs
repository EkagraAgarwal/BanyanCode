//! What an agent's model had to read at every step, rebuilt from its transcript.
//!
//! The server reports how many tokens a step sent, not what they were. The parts are sized by the
//! length of their text and then fitted to the reported totals, so every size here is an estimate.

use serde_json::Value;

use crate::insight::case::{self, Record, field, price, rough_tokens};
use crate::model::*;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Kind {
    Prompt,
    Read,
    Search,
    Run,
    Edit,
    Web,
    Agent,
    Other,
    Words,
    Thinking,
}

impl Kind {
    pub const COUNT: usize = 10;
    pub const ALL: [Self; Self::COUNT] = [
        Self::Prompt,
        Self::Read,
        Self::Search,
        Self::Run,
        Self::Edit,
        Self::Web,
        Self::Agent,
        Self::Other,
        Self::Words,
        Self::Thinking,
    ];

    pub fn of(tool: ToolKind) -> Self {
        match tool {
            ToolKind::Read => Self::Read,
            ToolKind::Search => Self::Search,
            ToolKind::Shell | ToolKind::Verify => Self::Run,
            ToolKind::Edit => Self::Edit,
            ToolKind::Web => Self::Web,
            ToolKind::Agent => Self::Agent,
            ToolKind::Other => Self::Other,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Prompt => "Instructions and prompt",
            Self::Read => "Files read",
            Self::Search => "Search results",
            Self::Run => "Command output",
            Self::Edit => "Edits",
            Self::Web => "Web pages",
            Self::Agent => "Other agents",
            Self::Other => "Other tools",
            Self::Words => "Its own words",
            Self::Thinking => "Thinking",
        }
    }
}

/// One number per [`Kind`], in the order of [`Kind::ALL`].
pub type ByKind = [f64; Kind::COUNT];

/// Something the agent carries along from the step it appeared in.
#[derive(Clone, Debug, PartialEq)]
pub struct Item {
    pub kind: Kind,
    /// A path, a command, a pattern or the first line of a text.
    pub label: String,
    /// Tool name, empty for texts.
    pub tool: String,
    /// The file it names, relative to the session's folder.
    pub path: Option<String>,
    /// Message and part it came from.
    pub place: (usize, usize),
    pub at: Millis,
    /// Tokens, about.
    pub size: f64,
    /// First step that was sent it. None while no step has been.
    pub since: Option<usize>,
    /// Step before which it left the window.
    pub gone: Option<usize>,
    /// Dollars for sending it the first time, and for sending it again on every later step.
    pub first: f64,
    pub carried: f64,
}

impl Item {
    /// Steps that sent it again after the first.
    pub fn repeats(&self, steps: usize) -> usize {
        self.since.map_or(0, |since| self.gone.unwrap_or(steps).saturating_sub(since + 1))
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Step {
    pub message: Id,
    pub at: Millis,
    pub end: Option<Millis>,
    pub model: ModelRef,
    /// As the server reports them.
    pub tokens: Option<Tokens>,
    pub cost: Option<f64>,
    /// What the tokens cost at catalogue prices.
    pub listed: Option<f64>,
    /// Tokens sent, by kind. Adds up to the reported prompt when there is one.
    pub sent: ByKind,
    /// Tokens written, by kind.
    pub wrote: ByKind,
    /// Share of the step's price per kind, for what it was sent and for what it wrote. Together 1.
    pub sent_share: ByKind,
    pub wrote_share: ByKind,
    /// Older steps were replaced by a summary just before this one.
    pub compacted: bool,
}

impl Step {
    pub fn total(&self) -> f64 {
        self.sent.iter().sum()
    }

    pub fn reported(&self) -> bool {
        self.tokens.is_some_and(|tokens| prompt(&tokens) > 0.0)
    }

    /// What the server charged, or the catalogue price when it charged nothing.
    pub fn worth(&self) -> Option<f64> {
        self.cost.filter(|cost| *cost > 0.0).or(self.listed)
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Window {
    pub steps: Vec<Step>,
    /// Everything that ever was in the window, oldest first. The first one stands for what the
    /// server does not show: system prompt and tool descriptions.
    pub items: Vec<Item>,
    /// The reported totals are far above what the visible text explains.
    pub loose: bool,
}

/// Tokens a step was sent, cached or not.
pub fn prompt(tokens: &Tokens) -> f64 {
    tokens.input + tokens.cache.read + tokens.cache.write
}

/// What `tokens` cost at `rates`.
pub fn bill(tokens: &Tokens, rates: &ModelCost) -> f64 {
    let sent =
        tokens.input * rates.input + tokens.cache.read * rates.cache.read + tokens.cache.write * rates.cache.write;
    (sent + (tokens.output + tokens.reasoning) * rates.output) / 1_000_000.0
}

/// How prices usually relate, to split a step whose model has none in the catalogue.
const USUAL: ModelCost = ModelCost { input: 1.0, output: 5.0, cache: CacheTokens { read: 0.1, write: 1.25 } };
/// Reported growth below this share of the new text means something else was dropped.
const DROPPED: f64 = 0.4;
/// Reported growth this many times the visible text is worth a warning.
const LOOSE: f64 = 3.0;

impl Window {
    pub fn of(record: &Record, models: &[ModelInfo]) -> Self {
        let mut walk = Walk::new(&record.info.location.directory, record.partial);
        for (ix, message) in record.messages.iter().enumerate() {
            walk.message(ix, message, models);
        }
        let loose = walk.grown > walk.rough * LOOSE;
        Self { steps: walk.steps, items: walk.items, loose }
    }

    /// What sits in the window after the last step, including what the next step will send first.
    pub fn now(&self) -> impl Iterator<Item = (usize, &Item)> {
        self.items.iter().enumerate().filter(|(_, item)| item.gone.is_none() && item.size >= 1.0)
    }

    /// Tokens the next step will send, about.
    pub fn next(&self) -> f64 {
        self.now().map(|(_, item)| item.size).sum()
    }
}

struct Walk<'a> {
    directory: &'a str,
    steps: Vec<Step>,
    items: Vec<Item>,
    /// Indices of the items in the window, in the order they are sent.
    live: Vec<usize>,
    /// Those no step has been sent yet.
    fresh: Vec<usize>,
    /// The hidden part is known, from the first reported total.
    anchored: bool,
    compacted: bool,
    grown: f64,
    rough: f64,
}

impl<'a> Walk<'a> {
    fn new(directory: &'a str, partial: bool) -> Self {
        let hidden = if partial { "System prompt, tools and older steps" } else { "System prompt and tools" };
        let base = Item { size: 0.0, ..item(Kind::Prompt, hidden, (0, 0), 0.0) };
        Self {
            directory,
            steps: Vec::new(),
            items: vec![base],
            live: vec![0],
            fresh: Vec::new(),
            anchored: false,
            compacted: false,
            grown: 0.0,
            rough: 0.0,
        }
    }

    fn message(&mut self, ix: usize, message: &Message, models: &[ModelInfo]) {
        let at = message.time.created;
        match &message.body {
            MessageBody::User { text, .. } | MessageBody::Synthetic { text, .. } | MessageBody::System { text, .. } => {
                self.add(Item { size: rough_tokens(text), ..item(Kind::Prompt, text, (ix, 0), at) });
            }
            MessageBody::Skill { name } => {
                self.add(Item { size: 1.0, ..item(Kind::Prompt, &format!("Skill {name}"), (ix, 0), at) });
            }
            MessageBody::Shell { command, output, .. } => {
                let output = output.as_ref().map_or("", |output| output.output.as_str());
                let size = rough_tokens(command) + rough_tokens(output);
                self.add(Item { size, tool: "shell".into(), ..item(Kind::Run, command, (ix, 0), at) });
            }
            MessageBody::Compaction { status, summary, .. } if status == "completed" => {
                let summed = item(Kind::Words, "Summary of the steps before", (ix, 0), at);
                self.compact(Item { size: rough_tokens(summary), ..summed });
            }
            MessageBody::Assistant(assistant) => self.step(ix, message, assistant, models),
            _ => {}
        }
    }

    fn add(&mut self, item: Item) {
        if item.size <= 0.0 {
            return;
        }
        self.live.push(self.items.len());
        self.fresh.push(self.items.len());
        self.items.push(item);
    }

    fn compact(&mut self, summary: Item) {
        let step = self.steps.len();
        for ix in self.live.drain(1..) {
            self.items[ix].gone = Some(step);
        }
        self.fresh.clear();
        self.compacted = true;
        self.add(summary);
    }

    fn step(&mut self, ix: usize, message: &Message, assistant: &Assistant, models: &[ModelInfo]) {
        let step = self.steps.len();
        let tokens = assistant.tokens;
        if let Some(sent) = tokens.as_ref().map(prompt).filter(|sent| *sent > 0.0) {
            self.fit(sent, ix, message.time.created);
        }
        self.fresh.clear();
        self.live.retain(|ix| self.items[*ix].gone.is_none());
        for ix in &self.live {
            self.items[*ix].since.get_or_insert(step);
        }

        let rates = price(models, &assistant.model);
        let listed = tokens.as_ref().zip(rates.as_ref()).map(|(tokens, rates)| bill(tokens, rates));
        let worth = assistant.cost.filter(|cost| *cost > 0.0).or(listed).unwrap_or_default();
        let used = tokens.unwrap_or_default();
        let mut rates = rates.unwrap_or(USUAL);
        if rates.cache.read <= 0.0 {
            rates.cache.read = rates.input * USUAL.cache.read;
        }
        if rates.cache.write <= 0.0 {
            rates.cache.write = rates.input;
        }

        let (parts, written) = parts(assistant, ix, message, self.directory);
        let (mut wrote, mut sent) = ([0.0; Kind::COUNT], [0.0; Kind::COUNT]);
        // Providers that count thinking apart leave it out of the output tokens.
        let apart = used.reasoning > 0.0;
        wrote[Kind::Thinking as usize] = used.reasoning;
        let sizes = written.iter().filter(|(kind, _)| !apart || *kind != Kind::Thinking);
        let visible: f64 = sizes.clone().map(|(_, size)| size).sum();
        if visible > 0.0 {
            sizes.for_each(|(kind, size)| wrote[*kind as usize] += used.output * size / visible);
        } else {
            wrote[Kind::Words as usize] += used.output;
        }

        // The cache holds the start of the prompt, so older items are the cheap ones.
        let full = used.input + used.cache.write;
        let rest = if full > 0.0 {
            (used.input * rates.input + used.cache.write * rates.cache.write) / full
        } else {
            rates.input
        };
        let mut sent_share = [0.0; Kind::COUNT];
        let mut start = 0.0;
        let mut bills = Vec::with_capacity(self.live.len());
        for ix in &self.live {
            let item = &self.items[*ix];
            let cached = (used.cache.read - start).clamp(0.0, item.size);
            let bill = cached * rates.cache.read + (item.size - cached) * rest;
            start += item.size;
            sent[item.kind as usize] += item.size;
            sent_share[item.kind as usize] += bill;
            bills.push(bill);
        }
        let mut wrote_share = wrote.map(|tokens| tokens * rates.output);
        let whole = sent_share.iter().chain(&wrote_share).sum::<f64>();
        if whole > 0.0 {
            sent_share.iter_mut().chain(&mut wrote_share).for_each(|share| *share /= whole);
            for (ix, bill) in self.live.iter().zip(bills) {
                let item = &mut self.items[*ix];
                let money = worth * bill / whole;
                if item.since == Some(step) {
                    item.first += money;
                } else {
                    item.carried += money;
                }
            }
        }

        self.steps.push(Step {
            message: message.id.clone(),
            at: message.time.created,
            end: message.time.completed,
            model: assistant.model.clone(),
            tokens,
            cost: assistant.cost,
            listed,
            sent,
            wrote,
            sent_share,
            wrote_share,
            compacted: std::mem::take(&mut self.compacted),
        });
        parts.into_iter().for_each(|item| self.add(item));
    }

    /// Makes the items add up to what the server says was sent.
    fn fit(&mut self, sent: f64, message: usize, at: Millis) {
        let sum = |items: &[Item], of: &[usize]| of.iter().map(|ix| items[*ix].size).sum::<f64>();
        let all = sum(&self.items, &self.live);
        let hidden = sent - all;
        if !self.anchored {
            self.anchored = true;
            if hidden > 0.0 {
                self.items[0].size += hidden;
                return;
            }
        } else if self.compacted && hidden > 0.0 {
            // A summary keeps the latest steps as they were, but not which ones.
            let kept = item(Kind::Other, "Latest steps, kept as they were", (message, 0), at);
            self.live.insert(1, self.items.len());
            self.items.push(Item { size: hidden, ..kept });
            return;
        } else if self.fresh.is_empty() && hidden > 0.0 {
            self.items[0].size += hidden;
            return;
        }
        let mut fresh = sum(&self.items, &self.fresh);
        let grown = sent - (all - fresh);
        if grown < fresh * 0.6 {
            // Most models are not sent their earlier thinking again.
            let step = self.steps.len();
            let items = &mut self.items;
            self.fresh.retain(|ix| {
                let stays = items[*ix].kind != Kind::Thinking;
                if !stays {
                    (items[*ix].gone, items[*ix].size) = (Some(step), 0.0);
                }
                stays
            });
            fresh = sum(&self.items, &self.fresh);
        }
        if fresh > 0.0 && grown >= fresh * DROPPED {
            (self.grown, self.rough) = (self.grown + grown, self.rough + fresh);
            self.fresh.iter().for_each(|ix| self.items[*ix].size *= grown / fresh);
            return;
        }
        let all = sum(&self.items, &self.live);
        if all > 0.0 {
            self.live.iter().for_each(|ix| self.items[*ix].size *= sent / all);
        }
    }
}

fn item(kind: Kind, text: &str, place: (usize, usize), at: Millis) -> Item {
    Item {
        kind,
        label: text.trim().lines().next().unwrap_or_default().chars().take(160).collect(),
        tool: String::new(),
        path: None,
        place,
        at,
        size: 0.0,
        since: None,
        gone: None,
        first: 0.0,
        carried: 0.0,
    }
}

/// What a step leaves behind for the next one, and the rough size of what it wrote itself.
fn parts(assistant: &Assistant, ix: usize, message: &Message, directory: &str) -> (Vec<Item>, Vec<(Kind, f64)>) {
    let mut items = Vec::new();
    let mut written = Vec::new();
    let mut at = message.time.created;
    for (part_ix, part) in assistant.content.iter().enumerate() {
        let place = (ix, part_ix);
        match part {
            Part::Text { text } => {
                let size = rough_tokens(text);
                written.push((Kind::Words, size));
                items.push(Item { size, ..item(Kind::Words, text, place, at) });
            }
            Part::Reasoning { text, time } => {
                at = time.map_or(at, |time| time.created);
                let size = rough_tokens(text);
                written.push((Kind::Thinking, size));
                items.push(Item { size, ..item(Kind::Thinking, text, place, at) });
            }
            Part::Tool(tool) => {
                at = tool.time.created;
                let kind = Kind::of(ToolKind::of(&tool.name));
                let call = 8.0 + call_size(&tool.state);
                written.push((kind, call));
                let path = matches!(kind, Kind::Read | Kind::Edit).then(|| path(tool, directory)).flatten();
                let target = path.as_deref().or(field(tool.state.input(), TARGETS)).unwrap_or(&tool.name);
                let size = call + output_size(&tool.state);
                let call = item(kind, target, place, at);
                items.push(Item { size, tool: tool.name.clone(), path, ..call });
            }
            Part::Unknown => {}
        }
    }
    (items, written)
}

fn path(tool: &ToolPart, directory: &str) -> Option<String> {
    let listed = || field(tool.state.metadata()?.get("files")?.get(0), PATHS);
    let path = field(tool.state.input(), PATHS).or_else(listed)?;
    Some(case::relative(path, directory))
}

const PATHS: &[&str] = &["path", "filePath", "file_path", "file"];
const TARGETS: &[&str] = &["command", "code", "pattern", "query", "symbol", "url", "title", "description", "name"];

fn call_size(state: &ToolState) -> f64 {
    match state {
        ToolState::Streaming { input } => rough_tokens(input),
        state => state.input().map_or(0.0, |input| (letters(input) as f64 / 4.0).ceil()),
    }
}

fn output_size(state: &ToolState) -> f64 {
    let texts = |content: &[ToolContent]| {
        let text =
            content.iter().map(|part| if let ToolContent::Text { text } = part { rough_tokens(text) } else { 0.0 });
        text.sum::<f64>()
    };
    match state {
        ToolState::Completed { content, .. } => texts(content),
        ToolState::Error { content, error, .. } => texts(content) + rough_tokens(&error.message),
        _ => 0.0,
    }
}

/// Length of a value written as JSON, about.
fn letters(value: &Value) -> usize {
    match value {
        Value::String(text) => text.chars().count() + 2,
        Value::Array(values) => values.iter().map(|value| letters(value) + 1).sum::<usize>() + 2,
        Value::Object(fields) => {
            fields.iter().map(|(key, value)| key.chars().count() + 4 + letters(value)).sum::<usize>() + 2
        }
        _ => 5,
    }
}
