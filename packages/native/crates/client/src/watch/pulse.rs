//! Finds agents that go nowhere: loops, flipped edits, silence, retries and spending without progress.

use std::hash::{Hash, Hasher};

use rustc_hash::{FxHashMap, FxHasher};
use serde_json::Value;

use crate::model::*;
use crate::store::{Store, Transcript};

const SECOND: f64 = 1_000.0;
const MINUTE: f64 = 60.0 * SECOND;
/// Older messages say nothing about what an agent does now.
const LOOK_BACK: usize = 400;
/// A loop is over once the agent did this many other things after it.
const GONE_AFTER: usize = 6;
const STUCK_BELOW: u8 = 40;
const SLOW_BELOW: u8 = 70;

/// One tool call, reduced to what the signals compare.
#[derive(Clone, Debug)]
pub struct Call {
    pub at: Millis,
    pub end: Option<Millis>,
    pub kind: ToolKind,
    /// The command, file or search, as the user would name it.
    pub what: String,
    pub failed: bool,
    /// The first useful line of its error.
    pub error: String,
    pub edit: Option<Edit>,
    key: u64,
    result: u64,
    signature: u64,
}

#[derive(Clone, Debug)]
pub struct Edit {
    pub path: String,
    pub old: Option<String>,
    pub new: String,
}

#[derive(Clone, Copy, Debug)]
struct Step {
    at: Millis,
    model_time: Option<f64>,
    cost: f64,
    tokens: f64,
}

/// A transcript up to one moment, ready for the signals.
#[derive(Clone, Debug, Default)]
pub struct Trail {
    pub calls: Vec<Call>,
    steps: Vec<Step>,
    prompts: Vec<(Millis, String)>,
    retry: Option<Retry>,
    /// The newest moment the transcript itself knows about.
    pub last: Millis,
}

impl Trail {
    pub fn read(transcript: &Transcript, at: Millis) -> Self {
        let mut trail = Self::default();
        let skip = transcript.messages.len().saturating_sub(LOOK_BACK);
        for message in transcript.messages.iter().skip(skip) {
            if message.time.created > at {
                break;
            }
            trail.last = trail.last.max(message.time.created);
            match &message.body {
                MessageBody::User { text, .. } => trail.prompts.push((message.time.created, text.clone())),
                MessageBody::Assistant(assistant) => trail.step(message, assistant, at),
                _ => {}
            }
        }
        trail
    }

    fn step(&mut self, message: &Message, assistant: &Assistant, at: Millis) {
        let ended = message.time.completed.filter(|end| *end <= at);
        self.last = self.last.max(ended.unwrap_or_default());
        self.retry = assistant.retry.clone().filter(|_| ended.is_none());
        self.steps.push(Step {
            at: message.time.created,
            model_time: message.time.streamed.map(|end| end - message.time.created),
            cost: ended.and(assistant.cost).unwrap_or_default(),
            tokens: ended.and(assistant.tokens).map(|tokens| tokens.total()).unwrap_or_default(),
        });
        for part in &assistant.content {
            if let Part::Tool(tool) = part
                && tool.time.created <= at
            {
                let call = Call::read(tool, at);
                self.last = self.last.max(call.end.unwrap_or(call.at));
                self.calls.push(call);
            }
        }
    }

    /// Calls since the user last wrote. A message is a fresh start, so older loops no longer count.
    pub fn current(&self) -> &[Call] {
        let since = self.prompts.last().map_or(0.0, |prompt| prompt.0);
        let from = self.calls.partition_point(|call| call.at < since);
        &self.calls[from..]
    }

    fn running(&self) -> Option<&Call> {
        self.calls.iter().rev().take(8).find(|call| call.end.is_none())
    }

    /// The last edit that did not undo another one, or the last check that passed.
    pub fn progress(&self) -> Option<Millis> {
        progress(self.current())
    }
}

impl Call {
    fn read(tool: &ToolPart, at: Millis) -> Self {
        let kind = ToolKind::of(&tool.name);
        let null = Value::Null;
        let input = tool.state.input().unwrap_or(&null);
        let end = tool.time.completed.filter(|end| *end <= at);
        let output = if end.is_some() { tool.state.text() } else { String::new() };
        let failed = end.is_some() && failed(&tool.state, kind);
        let error = if failed { headline(&tool.state, &output) } else { String::new() };
        let what = subject(input).unwrap_or_else(|| tool.name.replace('_', " "));
        let key = match kind {
            ToolKind::Shell => hash(&(&tool.name, &what)),
            _ => hash(&(&tool.name, bare(input))),
        };
        Self {
            at: tool.time.ran.unwrap_or(tool.time.created),
            end,
            kind,
            failed,
            signature: hash(&normalise(&error)),
            result: hash(&(failed, normalise(&error), normalise(&clip(&output)))),
            error,
            edit: end.filter(|_| kind == ToolKind::Edit && !failed).and_then(|_| edit(input)),
            what,
            key,
        }
    }

    fn is_check(&self) -> bool {
        self.kind == ToolKind::Verify || (self.kind == ToolKind::Shell && check_word(&self.what).is_some())
    }

    /// "test", "build" and so on, or "command" when the name does not say.
    fn noun(&self) -> &'static str {
        match self.kind {
            ToolKind::Shell | ToolKind::Verify => check_word(&self.what).unwrap_or("command"),
            ToolKind::Search => "search",
            ToolKind::Edit => "edit",
            ToolKind::Web => "page",
            ToolKind::Agent => "task",
            ToolKind::Read | ToolKind::Other => "call",
        }
    }
}

fn check_word(command: &str) -> Option<&'static str> {
    command.to_lowercase().split(|c: char| !c.is_alphanumeric()).find_map(|word| match word {
        "test" | "tests" | "spec" | "pytest" | "vitest" | "jest" | "nextest" => Some("test"),
        "build" | "compile" | "make" => Some("build"),
        "typecheck" | "tsc" | "mypy" | "check" => Some("check"),
        "lint" | "clippy" | "eslint" | "ruff" => Some("lint"),
        _ => None,
    })
}

fn failed(state: &ToolState, kind: ToolKind) -> bool {
    if matches!(state, ToolState::Error { .. }) {
        return true;
    }
    // A search that finds nothing also ends with 1, and that is an answer.
    if !matches!(kind, ToolKind::Shell | ToolKind::Verify) {
        return false;
    }
    let Some(metadata) = state.metadata() else { return false };
    let exit = ["exitCode", "exit", "exit_code"].iter().find_map(|key| metadata.get(key)?.as_f64());
    exit.is_some_and(|code| code != 0.0)
        || matches!(metadata.get("status").and_then(Value::as_str), Some("failed" | "errored"))
}

fn headline(state: &ToolState, output: &str) -> String {
    let message = match state {
        ToolState::Error { error, .. } => error.message.as_str(),
        _ => "",
    };
    let line = message.lines().find(|line| !line.trim().is_empty()).unwrap_or_default().trim();
    let line = match line.to_lowercase().find("exit code") {
        Some(at) => line[at..].split_once(':').map_or("", |(_, rest)| rest.trim()),
        None => line,
    };
    if !line.is_empty() {
        return line.to_owned();
    }
    let telling = |line: &&str| {
        let line = line.to_lowercase();
        ["error", "fail", "panicked", "not found", "denied"].iter().any(|word| line.contains(word))
    };
    let lines = || output.lines().map(str::trim).filter(|line| !line.is_empty());
    lines().find(telling).or_else(|| lines().next_back()).unwrap_or("It ended with an error").to_owned()
}

fn subject(input: &Value) -> Option<String> {
    let keys = ["command", "code", "path", "filePath", "file_path", "file", "pattern", "query", "url", "title"];
    let text = keys.iter().find_map(|key| input.get(key)?.as_str())?;
    text.trim().lines().next().filter(|line| !line.is_empty()).map(str::to_owned)
}

fn bare(input: &Value) -> String {
    let Value::Object(map) = input else { return input.to_string() };
    let mut parts: Vec<_> = map
        .iter()
        .filter(|(key, _)| !matches!(key.as_str(), "description" | "timeout" | "workdir"))
        .map(|(key, value)| format!("{key}={value}"))
        .collect();
    parts.sort();
    parts.join("\n")
}

fn edit(input: &Value) -> Option<Edit> {
    let text = |keys: &[&str]| keys.iter().find_map(|key| input.get(key)?.as_str()).map(str::to_owned);
    Some(Edit {
        path: text(&["path", "filePath", "file_path", "file"])?,
        old: text(&["oldString", "oldText", "old_string"]),
        new: text(&["newString", "newText", "new_string", "content"])?,
    })
}

fn hash(value: &impl Hash) -> u64 {
    let mut hasher = FxHasher::default();
    value.hash(&mut hasher);
    hasher.finish()
}

/// Long output is compared by its ends, where commands say what happened.
fn clip(text: &str) -> String {
    const END: usize = 2_000;
    if text.len() <= 2 * END {
        return text.to_owned();
    }
    let head: String = text.chars().take(END).collect();
    let mut tail: Vec<char> = text.chars().rev().take(END).collect();
    tail.reverse();
    head + &tail.into_iter().collect::<String>()
}

/// The same text for the same problem: numbers and times become `#`, folders disappear.
pub fn normalise(text: &str) -> String {
    let words = text.split_whitespace().map(|word| {
        let start = word.rfind(['/', '\\']).filter(|_| !word.contains("://")).map_or(0, |at| at + 1);
        let mut out = String::with_capacity(word.len() - start);
        for c in word[start..].chars() {
            if !c.is_ascii_digit() {
                out.push(c);
            } else if !out.ends_with('#') {
                out.push('#');
            }
        }
        while out.contains("#.#") || out.contains("#:#") {
            out = out.replace("#.#", "#").replace("#:#", "#");
        }
        out
    });
    words.collect::<Vec<_>>().join(" ")
}

#[derive(Clone, Debug, PartialEq)]
pub enum Signal {
    /// The same call gave the same result again and again.
    Repeat {
        count: usize,
        span: f64,
        what: String,
        noun: &'static str,
        error: Option<String>,
        id: u64,
    },
    /// One error came back, whatever the agent ran.
    Error {
        count: usize,
        span: f64,
        error: String,
        id: u64,
    },
    /// Edits put an older version back.
    Flip {
        count: usize,
        path: String,
        between: Option<(String, String)>,
    },
    Reread {
        count: usize,
        path: String,
    },
    /// Nothing arrived for longer than this kind of work usually takes.
    Silence {
        quiet: f64,
        usual: Option<f64>,
        what: Option<String>,
        limit: f64,
    },
    Retry {
        attempt: u32,
        error: String,
    },
    Spending {
        cost: f64,
        tokens: f64,
        steps: usize,
    },
}

fn is_recent(calls: &[Call], last: usize) -> bool {
    calls.len() - 1 - last <= GONE_AFTER
}

/// The same call with the same result, at least three times in a row for that call.
pub fn repeated_call(calls: &[Call]) -> Option<Signal> {
    let mut best: Option<Signal> = None;
    let mut most = 2;
    for (ix, last) in calls.iter().enumerate().rev().take(GONE_AFTER + 1) {
        if last.end.is_none() || matches!(last.kind, ToolKind::Read | ToolKind::Edit) {
            continue;
        }
        let (mut count, mut first) = (0, last.at);
        for call in calls[..=ix].iter().rev().filter(|call| call.end.is_some()) {
            // A check that passes again after an edit is good news, not a loop.
            if !last.failed && call.edit.is_some() {
                break;
            }
            if call.key != last.key {
                continue;
            }
            if call.result != last.result {
                break;
            }
            count += 1;
            first = call.at;
        }
        if count > most {
            most = count;
            best = Some(Signal::Repeat {
                count,
                span: last.end.unwrap_or(last.at) - first,
                what: last.what.clone(),
                noun: last.noun(),
                error: last.failed.then(|| last.error.clone()),
                id: last.key,
            });
        }
    }
    best
}

/// One error that keeps coming back, as long as no run of the same command passed since.
pub fn repeated_error(calls: &[Call]) -> Option<Signal> {
    let last = calls.iter().rposition(|call| call.failed)?;
    if !is_recent(calls, last) && !calls[last].is_check() {
        return None;
    }
    if calls[last..].iter().any(|call| call.end.is_some() && !call.failed && call.is_check()) {
        return None;
    }
    let error = &calls[last];
    let same: Vec<&Call> =
        calls[..=last].iter().filter(|call| call.failed && call.signature == error.signature).collect();
    let solved = calls[..last].iter().rposition(|call| call.key == error.key && call.end.is_some() && !call.failed);
    let since = solved.map_or(0.0, |ix| calls[ix].at);
    let same: Vec<_> = same.into_iter().filter(|call| call.at >= since).collect();
    (same.len() >= 2).then(|| Signal::Error {
        count: same.len(),
        span: error.at - same[0].at,
        error: error.error.clone(),
        id: error.signature,
    })
}

fn flips_back(earlier: &[&Edit], edit: &Edit) -> bool {
    let known = |text: &str, known: &Option<String>| known.as_deref() == Some(text);
    if edit.old.as_deref() == Some(&edit.new) {
        return false;
    }
    earlier.iter().any(|past| known(&edit.new, &past.old) && edit.old.as_ref().is_none_or(|old| *old == past.new))
        || (edit.old.is_none()
            && earlier.iter().rev().skip(1).any(|past| past.new == edit.new)
            && earlier.last().is_some_and(|past| past.new != edit.new))
}

/// Edits that put an older version of the same place back, at least twice in one file.
pub fn flipped_edits(calls: &[Call]) -> Option<Signal> {
    let mut files: FxHashMap<&str, (Vec<&Edit>, usize, usize)> = FxHashMap::default();
    for (ix, edit) in calls.iter().enumerate().filter_map(|(ix, call)| Some((ix, call.edit.as_ref()?))) {
        let (past, count, last) = files.entry(&edit.path).or_default();
        if flips_back(past, edit) {
            *count += 1;
            *last = ix;
        }
        past.push(edit);
    }
    let (path, (edits, count, _)) = files
        .into_iter()
        .filter(|(_, (_, count, last))| *count >= 2 && is_recent(calls, *last))
        .max_by_key(|(path, (_, count, _))| (*count, *path))?;
    let last = edits.last()?;
    let between = last.old.as_deref().and_then(|old| changed_words(old, &last.new));
    Some(Signal::Flip { count, path: path.to_owned(), between })
}

/// The part that differs between two versions, with the word before it.
fn changed_words(old: &str, new: &str) -> Option<(String, String)> {
    let (a, b): (Vec<&str>, Vec<&str>) = (old.split_whitespace().collect(), new.split_whitespace().collect());
    let head = a.iter().zip(&b).take_while(|(a, b)| a == b).count();
    let room = a.len().min(b.len()) - head;
    let tail = a.iter().rev().zip(b.iter().rev()).take(room).take_while(|(a, b)| a == b).count();
    let part = |words: &[&str]| words[head.saturating_sub(1)..words.len() - tail].join(" ");
    let (old, new) = (part(&a), part(&b));
    let short = |text: &str| !text.is_empty() && text.chars().count() <= 48;
    (short(&old) && short(&new) && old != new).then_some((old, new))
}

/// The same part of a file read three times or more while that file did not change.
pub fn rereads(calls: &[Call]) -> Option<Signal> {
    let mut seen: FxHashMap<u64, (usize, usize)> = FxHashMap::default();
    for (ix, call) in calls.iter().enumerate() {
        if let Some(edit) = &call.edit {
            let changed: Vec<u64> =
                calls[..ix].iter().filter(|past| past.what == edit.path).map(|past| past.key).collect();
            changed.iter().for_each(|key| {
                seen.remove(key);
            });
        }
        if call.kind == ToolKind::Read && call.end.is_some() {
            let slot = seen.entry(call.key).or_default();
            *slot = (slot.0 + 1, ix);
        }
    }
    let (count, last) = seen.into_values().filter(|(count, last)| *count >= 3 && is_recent(calls, *last)).max()?;
    Some(Signal::Reread { count, path: calls[last].what.clone() })
}

/// How long work usually takes here, learned from finished calls.
#[derive(Clone, Debug, Default)]
pub struct Norms {
    /// Median and 90th percentile.
    kinds: FxHashMap<ToolKind, (f64, f64)>,
    commands: FxHashMap<String, (f64, f64)>,
    step: Option<(f64, f64)>,
}

fn family(command: &str) -> String {
    command.split_whitespace().take(2).collect::<Vec<_>>().join(" ")
}

fn typical(mut times: Vec<f64>) -> Option<(f64, f64)> {
    if times.len() < 3 {
        return None;
    }
    times.sort_by(f64::total_cmp);
    Some((times[times.len() / 2], times[(times.len() * 9 / 10).min(times.len() - 1)]))
}

impl Norms {
    pub fn learn<'a>(trails: impl IntoIterator<Item = &'a Trail>) -> Self {
        let mut kinds: FxHashMap<ToolKind, Vec<f64>> = FxHashMap::default();
        let mut commands: FxHashMap<String, Vec<f64>> = FxHashMap::default();
        let mut steps = Vec::new();
        for trail in trails {
            for call in &trail.calls {
                let Some(took) = call.end.map(|end| (end - call.at).max(0.0)) else { continue };
                kinds.entry(call.kind).or_default().push(took);
                if call.kind == ToolKind::Shell {
                    commands.entry(family(&call.what)).or_default().push(took);
                }
            }
            steps.extend(trail.steps.iter().filter_map(|step| step.model_time));
        }
        Self {
            kinds: kinds.into_iter().filter_map(|(kind, times)| Some((kind, typical(times)?))).collect(),
            commands: commands.into_iter().filter_map(|(name, times)| Some((name, typical(times)?))).collect(),
            step: typical(steps),
        }
    }

    /// The usual time for a call and the silence that is too long for it.
    fn call(&self, call: &Call) -> (Option<f64>, f64) {
        let known = self.commands.get(&family(&call.what)).or_else(|| self.kinds.get(&call.kind));
        let patience = match call.kind {
            ToolKind::Agent => 10.0 * MINUTE,
            ToolKind::Shell | ToolKind::Verify | ToolKind::Web | ToolKind::Other => MINUTE,
            ToolKind::Read | ToolKind::Search | ToolKind::Edit => 30.0 * SECOND,
        };
        (known.map(|known| known.0), known.map_or(patience, |known| known.1 * 3.0) + patience)
    }

    fn model(&self) -> (Option<f64>, f64) {
        (self.step.map(|known| known.0), self.step.map_or(MINUTE, |known| known.1 * 2.0) + 2.0 * MINUTE)
    }
}

/// A running tool or model that has not made a sound for too long.
pub fn silence(trail: &Trail, last_activity: Millis, at: Millis, norms: &Norms) -> Option<Signal> {
    let quiet = at - last_activity;
    let running = trail.running();
    let (usual, limit) = running.map_or_else(|| norms.model(), |call| norms.call(call));
    (quiet > limit).then(|| Signal::Silence { quiet, usual, what: running.map(|call| call.what.clone()), limit })
}

pub fn retrying(trail: &Trail) -> Option<Signal> {
    let retry = trail.retry.as_ref().filter(|retry| retry.attempt >= 2)?;
    let error = retry.error.message.lines().next().unwrap_or_default().trim().to_owned();
    Some(Signal::Retry { attempt: retry.attempt, error })
}

fn progress(calls: &[Call]) -> Option<Millis> {
    let mut past: FxHashMap<&str, Vec<&Edit>> = FxHashMap::default();
    let mut last = None;
    for call in calls {
        let moved = match &call.edit {
            Some(edit) => {
                let earlier = past.entry(&edit.path).or_default();
                let fresh = !flips_back(earlier, edit);
                earlier.push(edit);
                fresh
            }
            None => call.is_check() && call.end.is_some() && !call.failed,
        };
        if moved {
            last = call.end;
        }
    }
    last
}

/// Money and tokens used since the last edit or passing check, once it is more than a short look around.
pub fn spending(trail: &Trail) -> Option<Signal> {
    let calls = trail.current();
    let edits = calls.iter().any(|call| call.edit.is_some());
    let start = trail.prompts.last().map_or(0.0, |prompt| prompt.0);
    let since = trail.progress().unwrap_or(start);
    let idle: Vec<_> = trail.steps.iter().filter(|step| step.at > since && step.tokens > 0.0).collect();
    let cost: f64 = idle.iter().map(|step| step.cost).sum();
    let tokens: f64 = idle.iter().map(|step| step.tokens).sum();
    // An agent that only reads may be meant to, so it gets twice the room.
    let room = if edits { 1.0 } else { 2.0 };
    (idle.len() as f64 >= 6.0 * room && (tokens >= 250_000.0 * room || cost >= room)).then_some(Signal::Spending {
        cost,
        tokens,
        steps: idle.len(),
    })
}

/// "40s", "2m", "1h 5m": short, for a sentence.
pub fn span(ms: f64) -> String {
    let seconds = (ms / SECOND).max(0.0).round() as u64;
    match seconds {
        0..60 => format!("{}s", seconds.max(1)),
        60..3600 => format!("{}m", (seconds as f64 / 60.0).round()),
        _ => match seconds / 60 % 60 {
            0 => format!("{}h", seconds / 3600),
            minutes => format!("{}h {minutes}m", seconds / 3600),
        },
    }
}

fn short_path(path: &str) -> &str {
    path.rsplit(['/', '\\']).next().unwrap_or(path)
}

fn first(text: &str, most: usize) -> String {
    let text = text.trim();
    if text.chars().count() <= most {
        return text.to_owned();
    }
    text.chars().take(most).collect::<String>().trim_end().to_owned() + "..."
}

fn sentence(text: &str) -> String {
    let text = first(text, 160);
    if text.ends_with(['.', '!', '?', ')']) { text } else { text + "." }
}

fn spent(cost: f64, tokens: f64) -> String {
    let tokens = if tokens >= 1_000_000.0 {
        format!("{:.1}M tokens", tokens / 1_000_000.0)
    } else {
        format!("{:.0}k tokens", tokens / 1_000.0)
    };
    if cost >= 0.01 { format!("${cost:.2} and {tokens}") } else { tokens }
}

impl Signal {
    /// How much of the momentum this takes away, 0 to 1.
    fn weight(&self) -> f64 {
        match self {
            Self::Repeat { count, error, .. } => {
                let share = (0.2 + *count as f64 * 0.14).min(0.92);
                if error.is_some() { share } else { share * 0.7 }
            }
            Self::Error { count, .. } => (*count as f64 * 0.17).min(0.85),
            Self::Flip { count, .. } => (0.1 + *count as f64 * 0.14).min(0.75),
            Self::Reread { count, .. } => (*count as f64 * 0.09).min(0.55),
            Self::Silence { quiet, limit, .. } => (0.55 + 0.1 * quiet / limit).min(0.95),
            Self::Retry { attempt, .. } => (f64::from(*attempt) * 0.21).min(0.9),
            Self::Spending { steps, .. } => (*steps as f64 * 0.03).min(0.45),
        }
    }

    /// One plain sentence with the numbers behind it.
    pub fn say(&self) -> String {
        match self {
            Self::Repeat { count, span: time, noun, error: Some(_), .. } => {
                format!("Ran the same {noun} {count} times in {}. The error did not change.", span(*time))
            }
            Self::Repeat { count, span: time, noun, .. } => {
                format!("Ran the same {noun} {count} times in {} with the same result.", span(*time))
            }
            Self::Error { count, span: time, .. } => {
                format!("The same error came back {count} times in {}.", span(*time))
            }
            Self::Flip { count, path, between } => {
                let file = short_path(path);
                match between {
                    Some((a, b)) => format!("Changed {file} back {count} times, between \"{a}\" and \"{b}\"."),
                    None => format!("Changed {file} back to an older version {count} times."),
                }
            }
            Self::Reread { count, path } => format!("Read {} {count} times without changing it.", short_path(path)),
            Self::Silence { quiet, usual, what: Some(what), .. } => {
                let usual = usual.map_or(String::new(), |usual| format!(" It usually takes {}.", span(usual)));
                format!("Silent for {} while \"{}\" runs.{usual}", span(*quiet), first(what, 60))
            }
            Self::Silence { quiet, .. } => format!("The model has sent nothing for {}.", span(*quiet)),
            Self::Retry { attempt, error } if error.is_empty() => format!("The provider failed {attempt} times."),
            Self::Retry { attempt, error } => format!("The provider failed {attempt} times: {}", sentence(error)),
            Self::Spending { cost, tokens, steps } => {
                format!("Used {} in {steps} steps since the last edit or passing check.", spent(*cost, *tokens))
            }
        }
    }

    fn advice(&self) -> String {
        match self {
            Self::Repeat { count, what, error: Some(error), .. } => {
                format!(
                    "Stop running `{}`. The error has not changed in {count} runs: {}",
                    first(what, 120),
                    sentence(error)
                )
            }
            Self::Repeat { count, what, .. } => format!(
                "Stop running `{}`. It gave the same result {count} times, so another run will not tell you more.",
                first(what, 120)
            ),
            Self::Error { count, error, .. } => {
                format!("The same error has come back {count} times: {}", sentence(error))
            }
            Self::Flip { count, path, between: Some((a, b)) } => format!(
                "You have changed {path} back {count} times, between `{a}` and `{b}`. Neither one is the fix, so leave it alone."
            ),
            Self::Flip { count, path, .. } => {
                format!("You have put an older version of {path} back {count} times. Neither version is the fix.")
            }
            Self::Reread { count, path } => format!("You have read {path} {count} times without changing it."),
            Self::Silence { quiet, usual, what: Some(what), .. } => format!(
                "`{}` ran for {} without a sign of life{}. Do not start it again as it is.",
                first(what, 120),
                span(*quiet),
                usual.map_or(String::new(), |usual| format!(", and it usually takes {}", span(usual)))
            ),
            Self::Silence { quiet, .. } => format!("I have not heard from you for {}.", span(*quiet)),
            Self::Retry { attempt, .. } => format!("The provider failed {attempt} times in a row."),
            Self::Spending { cost, tokens, steps } => {
                format!("You have used {} in {steps} steps without an edit or a passing check.", spent(*cost, *tokens))
            }
        }
    }

    fn ask(&self) -> &'static str {
        match self {
            Self::Repeat { error: Some(_), .. } | Self::Flip { .. } => {
                "Say what you think causes it before you change anything else."
            }
            Self::Repeat { .. } => "Say what you expected to see, then try something different.",
            Self::Error { .. } => "Name two possible causes and check one of them before you change more code.",
            Self::Reread { .. } => "Say what you still need from it, then make a change or ask me.",
            Self::Silence { what: Some(_), .. } => {
                "Find out what it waits for, then run a smaller part of it with a time limit."
            }
            Self::Silence { .. } => "Say in one sentence where you are and what you do next.",
            Self::Retry { .. } => "Carry on from the last finished step and do not repeat work that is done.",
            Self::Spending { .. } => "Say what blocks you and name the smallest next step that would prove progress.",
        }
    }

    /// The same problem keeps the same key while its numbers grow.
    fn key(&self) -> String {
        match self {
            Self::Repeat { id, .. } => format!("repeat:{id:x}"),
            Self::Error { id, .. } => format!("error:{id:x}"),
            Self::Flip { path, .. } => format!("flip:{path}"),
            Self::Reread { path, .. } => format!("reread:{path}"),
            Self::Silence { what, .. } => format!("silence:{:x}", hash(what)),
            Self::Retry { .. } => "retry".into(),
            Self::Spending { .. } => "spending".into(),
        }
    }

    /// The family of a problem, to look for the same one in the past.
    pub fn name(&self) -> &'static str {
        match self {
            Self::Repeat { .. } | Self::Error { .. } => "loop",
            Self::Flip { .. } => "flip",
            Self::Reread { .. } => "reread",
            Self::Silence { .. } => "silence",
            Self::Retry { .. } => "retry",
            Self::Spending { .. } => "spending",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Level {
    Stuck,
    Slowing,
    Waiting,
    Moving,
}

/// What is going on with one agent.
#[derive(Clone, Debug, PartialEq)]
pub struct Reading {
    pub level: Level,
    /// 0 is stuck, 100 is moving well. Means nothing while the agent waits.
    pub momentum: u8,
    /// Strongest first.
    pub signals: Vec<Signal>,
    pub reason: String,
    pub steer: Option<String>,
    /// Names the problem, so that it is offered or answered only once.
    pub problem: Option<String>,
}

fn round_up(calls: &[Call], at: Millis) -> String {
    let recent: Vec<_> = calls.iter().filter(|call| call.at > at - 10.0 * MINUTE).collect();
    let mut files: Vec<_> = recent.iter().filter_map(|call| Some(&call.edit.as_ref()?.path)).collect();
    files.sort();
    files.dedup();
    let passed = recent.iter().filter(|call| call.is_check() && call.end.is_some() && !call.failed).count();
    let many = |count: usize, one: &str, more: &str| match count {
        1 => format!("1 {one}"),
        _ => format!("{count} {more}"),
    };
    match (files.len(), passed) {
        (0, 0) if recent.is_empty() => "Just started.".into(),
        (0, 0) => format!("Looking around: {} in the last 10m.", many(recent.len(), "call", "calls")),
        (0, _) => format!("{} in the last 10m.", many(passed, "check passed", "checks passed")),
        (files, 0) => format!("Changed {} in the last 10m.", many(files, "file", "files")),
        (files, _) => {
            let (files, passed) = (many(files, "file", "files"), many(passed, "check passed", "checks passed"));
            format!("Changed {files} and {passed} in the last 10m.")
        }
    }
}

/// Combines every signal into one momentum with its reason and a message that could help.
pub fn assess(trail: &Trail, last_activity: Millis, at: Millis, norms: &Norms) -> Reading {
    let calls = trail.current();
    let repeat = repeated_call(calls);
    let error = repeated_error(calls).filter(|error| match (&repeat, error) {
        (Some(Signal::Repeat { error: Some(known), .. }), Signal::Error { error, .. }) => {
            normalise(known) != normalise(error)
        }
        _ => true,
    });
    let mut signals: Vec<_> = [
        repeat,
        error,
        flipped_edits(calls),
        rereads(calls),
        silence(trail, last_activity, at, norms),
        retrying(trail),
        spending(trail),
    ]
    .into_iter()
    .flatten()
    .collect();
    signals.sort_by(|a, b| b.weight().total_cmp(&a.weight()));
    let left: f64 = signals.iter().map(|signal| 1.0 - signal.weight()).product();
    let momentum = (left * 100.0).round() as u8;
    let level = match momentum {
        ..STUCK_BELOW => Level::Stuck,
        STUCK_BELOW..SLOW_BELOW => Level::Slowing,
        _ => Level::Moving,
    };
    let reason = signals.first().map_or_else(|| round_up(calls, at), Signal::say);
    let steer = signals.first().filter(|_| level != Level::Moving).map(|worst| {
        let more = signals[1..].iter().filter(|signal| matches!(signal, Signal::Flip { .. } | Signal::Repeat { .. }));
        let mut parts = vec![worst.advice()];
        parts.extend(more.take(1).map(Signal::advice));
        parts.push(worst.ask().to_owned());
        parts.join(" ")
    });
    let problem = signals.first().map(Signal::key);
    Reading { level, momentum, signals, reason, steer, problem }
}

/// What the user still has to answer in this session.
pub fn waits_for(store: &Store, session: &str) -> Option<String> {
    if let Some(ask) = store.permissions.iter().find(|ask| *ask.session == *session) {
        let command = ask.metadata.get("command").and_then(Value::as_str);
        let what = command.or(ask.resources.first().map(String::as_str)).unwrap_or(&ask.action);
        return Some(format!("Waiting for you to allow \"{}\".", first(what, 60)));
    }
    let form = store.forms.iter().find(|form| *form.session == *session)?;
    Some(match form.title.trim() {
        "" => "Waiting for your answer.".into(),
        title => format!("Waiting for your answer: {}", sentence(title)),
    })
}

/// Reads one running session. `now` is false when the user looks at an earlier moment.
pub fn read(store: &Store, session: &Id, trail: &Trail, at: Millis, now: bool, norms: &Norms) -> Option<Reading> {
    let known = store.session(session)?;
    let last = if now { known.last_activity.max(trail.last) } else { trail.last };
    let waiting = |reason: String| Reading {
        level: Level::Waiting,
        momentum: 100,
        signals: Vec::new(),
        reason,
        steer: None,
        problem: None,
    };
    // What waits now says nothing about an earlier moment the user looks at.
    if now && let Some(reason) = waits_for(store, session) {
        return Some(waiting(reason));
    }
    let reading = assess(trail, last, at, norms);
    let working = store.children(session).iter().filter(|child| child.run.is_live()).count();
    if working > 0 && matches!(reading.signals.first(), Some(Signal::Silence { .. })) {
        let agents = if working == 1 { "1 agent it started".into() } else { format!("{working} agents it started") };
        return Some(waiting(format!("Waiting for {agents}.")));
    }
    Some(reading)
}

/// One spike of the trace.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Tick {
    /// 0 is the start of the window, 1 is now.
    pub from: f32,
    pub to: f32,
    pub kind: ToolKind,
    /// 0 to 1, already lower for a repeat.
    pub height: f32,
    pub failed: bool,
    /// 1 for something new, towards 0 for the same thing again.
    pub fresh: f32,
    pub running: bool,
}

/// The calls inside the last `window`, oldest first. A loop flattens because each repeat is lower.
pub fn trace(trail: &Trail, at: Millis, window: f64) -> Vec<Tick> {
    let start = at - window;
    let mut seen: FxHashMap<(u64, u64), i32> = FxHashMap::default();
    let mut ticks = Vec::new();
    for call in &trail.calls {
        let repeats = seen.entry((call.key, call.result)).or_default();
        let fresh = 0.66_f32.powi((*repeats).min(6));
        *repeats += 1;
        let end = call.end.unwrap_or(at);
        if end < start {
            continue;
        }
        let height = match call.kind {
            ToolKind::Edit => 1.0,
            ToolKind::Verify => 0.95,
            ToolKind::Shell => 0.85,
            ToolKind::Agent => 0.75,
            ToolKind::Web => 0.6,
            ToolKind::Search => 0.5,
            ToolKind::Read | ToolKind::Other => 0.4,
        };
        let place = |time: f64| (((time - start) / window) as f32).clamp(0.0, 1.0);
        ticks.push(Tick {
            from: place(call.at),
            to: place(end),
            kind: call.kind,
            height: height * fresh,
            failed: call.failed,
            fresh,
            running: call.end.is_none(),
        });
    }
    ticks
}

/// A message by the user that ended a loop like this one in the past.
#[derive(Clone, Debug, PartialEq)]
pub struct Remedy {
    pub session: Id,
    pub at: Millis,
    pub text: String,
    /// Time until the next edit that was new or check that passed.
    pub took: f64,
}

/// Looks for user messages that followed the named kind of problem and were followed by progress.
pub fn remedies(session: &Id, trail: &Trail, problem: &str) -> Vec<Remedy> {
    let mut found = Vec::new();
    for (ix, (at, text)) in trail.prompts.iter().enumerate().skip(1) {
        let from = trail.prompts[ix - 1].0;
        let until = trail.prompts.get(ix + 1).map_or(f64::MAX, |next| next.0);
        let between = |a: f64, b: f64| {
            let (a, b) =
                (trail.calls.partition_point(|call| call.at < a), trail.calls.partition_point(|call| call.at < b));
            &trail.calls[a..b.max(a)]
        };
        let before = between(from, *at);
        let same = [repeated_call(before), repeated_error(before), flipped_edits(before), rereads(before)]
            .into_iter()
            .flatten()
            .any(|signal| signal.name() == problem);
        if !same {
            continue;
        }
        let after = between(*at, until);
        let moved = (1..=after.len()).find_map(|count| progress(&after[..count]));
        // A loop that simply went on was not helped.
        if let Some(moved) = moved.filter(|_| repeated_call(after).is_none() && repeated_error(after).is_none()) {
            found.push(Remedy { session: session.clone(), at: *at, text: text.clone(), took: moved - at });
        }
    }
    found
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::demo::{assistant_msg, completed_tool, finish_msg, sess, tokens, user_msg};
    use crate::store::RunState;
    use serde_json::json;

    const NOW: Millis = 1_800_000_000_000.0;

    fn ago(minutes: f64) -> Millis {
        NOW - minutes * MINUTE
    }

    fn model() -> ModelRef {
        ModelRef { id: "muse".into(), provider: "opencode-go".into(), variant: None }
    }

    fn live(store: &mut Store, id: &str) {
        store.sessions.get_mut(&Id::from(id)).expect("session").run = RunState::Working;
    }

    fn store_with(sessions: Vec<SessionInfo>, messages: Vec<(&str, Vec<Message>)>) -> Store {
        let mut store = Store::default();
        for session in sessions {
            store.put_session(session);
        }
        for (id, known) in messages {
            store.set_messages(&Id::from(id), known, None);
        }
        store
    }

    fn shell_done(id: &str, at: Millis, took: f64, command: &str, output: &str, exit: i64) -> Message {
        finish_msg(
            assistant_msg(
                id,
                at,
                "coder",
                model(),
                vec![Part::Tool(completed_tool(
                    id,
                    "shell",
                    at,
                    at + took,
                    json!({ "command": command }),
                    output,
                    json!({ "exitCode": exit }),
                ))],
            ),
            at + took,
            "stop",
            0.01,
            tokens(100.0, 50.0, 0.0, 0.0, 0.0),
        )
    }

    fn shell_running(id: &str, at: Millis, command: &str) -> Message {
        let part = Box::new(ToolPart {
            id: id.into(),
            name: "shell".into(),
            state: ToolState::Running { input: json!({ "command": command }), metadata: Value::Null },
            time: PartTime { created: at, ran: Some(at), completed: None },
        });
        assistant_msg(id, at, "coder", model(), vec![Part::Tool(part)])
    }

    fn quiet_history() -> Vec<Message> {
        (0..3)
            .map(|ix| {
                let at = ago(60.0) + ix as f64 * 10.0 * MINUTE;
                shell_done(&format!("h{ix}"), at, 30_000.0, "bun run test:e2e", "pass", 0)
            })
            .collect()
    }

    fn trail_of(store: &Store, id: &str) -> Trail {
        store.transcript(id).map(|known| Trail::read(known, f64::MAX)).unwrap_or_default()
    }

    fn usual_norms(store: &Store) -> Norms {
        Norms::learn([&trail_of(store, "hist"), &trail_of(store, "s1")])
    }

    fn reading(store: &Store, id: &str, norms: &Norms) -> Reading {
        read(store, &Id::from(id), &trail_of(store, id), NOW, true, norms).expect("a reading")
    }

    #[test]
    fn a_long_command_silent_past_its_usual_time_is_stuck() {
        let mut store = store_with(
            vec![
                sess("hist", None, "p", "d", "Used to run tests", ago(90.0), ago(30.0)),
                sess("s1", None, "p", "d", "Server session", ago(20.0), ago(9.0)),
            ],
            vec![
                ("hist", quiet_history()),
                (
                    "s1",
                    vec![user_msg("u1", ago(20.0), "Run the tests"), shell_running("c1", ago(9.0), "bun run test:e2e")],
                ),
            ],
        );
        live(&mut store, "s1");
        let norms = usual_norms(&store);
        let reading = reading(&store, "s1", &norms);
        assert_eq!(reading.level, Level::Stuck, "{}", reading.reason);
        assert!(reading.signals.iter().any(|signal| matches!(signal, Signal::Silence { .. })), "{:?}", reading.signals);
        assert!(reading.steer.is_some());
    }

    #[test]
    fn a_long_command_within_its_usual_time_is_not_silent() {
        let mut store = store_with(
            vec![
                sess("hist", None, "p", "d", "Used to run tests", ago(90.0), ago(30.0)),
                sess("s1", None, "p", "d", "Server session", ago(2.0), ago(1.0)),
            ],
            vec![
                ("hist", quiet_history()),
                (
                    "s1",
                    vec![user_msg("u1", ago(2.0), "Run the tests"), shell_running("c1", ago(1.0), "bun run test:e2e")],
                ),
            ],
        );
        live(&mut store, "s1");
        let norms = usual_norms(&store);
        let reading = reading(&store, "s1", &norms);
        assert!(
            !reading.signals.iter().any(|signal| matches!(signal, Signal::Silence { .. })),
            "{:?}",
            reading.signals
        );
        assert_ne!(reading.level, Level::Stuck, "{}", reading.reason);
    }

    #[test]
    fn the_same_failing_command_again_and_again_is_stuck() {
        let mut messages = vec![user_msg("u1", ago(8.0), "Fix the test")];
        for ix in 0..6 {
            let at = ago(6.0) + ix as f64 * 45_000.0;
            messages.push(shell_done(&format!("c{ix}"), at, 5_000.0, "bun run test:e2e", "Error: boom", 1));
        }
        let mut store =
            store_with(vec![sess("s1", None, "p", "d", "Test fixer", ago(8.0), ago(2.0))], vec![("s1", messages)]);
        live(&mut store, "s1");
        let reading = reading(&store, "s1", &Norms::default());
        assert_eq!(reading.level, Level::Stuck, "{}", reading.reason);
        assert!(reading.reason.contains("6 times"), "{}", reading.reason);
        assert!(reading.steer.as_deref().is_some_and(|steer| steer.contains("test")), "{:?}", reading.steer);
    }

    #[test]
    fn healthy_work_is_moving_and_needs_no_steer() {
        let mut store = store_with(
            vec![sess("s1", None, "p", "d", "Working", ago(10.0), ago(0.5))],
            vec![(
                "s1",
                vec![
                    user_msg("u1", ago(10.0), "Do it"),
                    finish_msg(
                        assistant_msg(
                            "a1",
                            ago(1.0),
                            "coder",
                            model(),
                            vec![Part::Tool(completed_tool(
                                "r1",
                                "read",
                                ago(1.0),
                                ago(0.9),
                                json!({ "path": "src/a.ts" }),
                                "code",
                                json!({}),
                            ))],
                        ),
                        ago(0.9),
                        "stop",
                        0.01,
                        tokens(100.0, 50.0, 0.0, 0.0, 0.0),
                    ),
                    shell_done("c1", ago(0.4), 4_000.0, "bun run check", "ok", 0),
                ],
            )],
        );
        live(&mut store, "s1");
        let reading = reading(&store, "s1", &Norms::default());
        assert_eq!(reading.level, Level::Moving, "{}", reading.reason);
        assert!(reading.steer.is_none(), "{:?}", reading.steer);
    }

    #[test]
    fn waiting_for_permission_is_not_stuck() {
        let mut store =
            store_with(vec![sess("s1", None, "p", "d", "Waiting", ago(10.0), ago(1.0))], vec![("s1", vec![])]);
        live(&mut store, "s1");
        store.permissions.push(PermissionRequest {
            id: "p1".into(),
            session: Id::from("s1"),
            action: "shell".into(),
            resources: Vec::new(),
            save: None,
            metadata: Value::Null,
            message: None,
        });
        let reading = reading(&store, "s1", &Norms::default());
        assert_eq!(reading.level, Level::Waiting, "{}", reading.reason);
    }

    #[test]
    fn a_lead_waiting_on_its_subagents_is_not_stuck() {
        let mut store = store_with(
            vec![
                sess("lead", None, "p", "d", "Lead", ago(12.0), ago(10.0)),
                sess("child", Some("lead"), "p", "d", "Coder", ago(2.0), ago(0.5)),
            ],
            vec![
                (
                    "lead",
                    vec![
                        user_msg("u1", ago(12.0), "Do it through the others"),
                        finish_msg(
                            assistant_msg(
                                "a1",
                                ago(11.0),
                                "orchestrator",
                                model(),
                                vec![Part::Text { text: "On it.".into() }],
                            ),
                            ago(10.0),
                            "stop",
                            0.01,
                            tokens(100.0, 50.0, 0.0, 0.0, 0.0),
                        ),
                    ],
                ),
                (
                    "child",
                    vec![
                        user_msg("u2", ago(2.0), "Code"),
                        shell_done("c1", ago(0.5), 4_000.0, "bun run other", "ok", 0),
                    ],
                ),
            ],
        );
        live(&mut store, "lead");
        live(&mut store, "child");
        let reading = reading(&store, "lead", &Norms::default());
        assert_eq!(reading.level, Level::Waiting, "{}", reading.reason);
        assert!(reading.steer.is_none());
    }

    #[test]
    fn the_past_reading_does_not_use_later_calls() {
        let mut messages = vec![user_msg("u1", ago(8.0), "Fix the test")];
        for ix in 0..6 {
            let at = ago(6.0) + ix as f64 * 45_000.0;
            messages.push(shell_done(&format!("c{ix}"), at, 5_000.0, "bun run test:e2e", "Error: boom", 1));
        }
        let mut store =
            store_with(vec![sess("s1", None, "p", "d", "Test fixer", ago(8.0), ago(2.0))], vec![("s1", messages)]);
        live(&mut store, "s1");
        let at = ago(5.0);
        let early = Trail::read(store.transcript("s1").expect("transcript"), at);
        let past = read(&store, &Id::from("s1"), &early, at, false, &Norms::default()).expect("past reading");
        let now = reading(&store, "s1", &Norms::default());
        assert!(past.momentum >= now.momentum, "{} vs {}", past.momentum, now.momentum);
        assert!(early.last <= at);
    }

    fn call(at: Millis, seconds: f64, what: &str) -> Call {
        Call {
            at,
            end: Some(at + seconds * 1_000.0),
            kind: ToolKind::Shell,
            what: what.into(),
            failed: false,
            error: String::new(),
            edit: None,
            key: 0,
            result: 0,
            signature: 0,
        }
    }

    #[test]
    fn norms_learn_the_usual_time_for_a_command() {
        let a = Trail {
            calls: vec![call(0.0, 10.0, "make"), call(60_000.0, 20.0, "make"), call(120_000.0, 30.0, "make")],
            ..Trail::default()
        };
        let b = Trail { calls: vec![call(0.0, 600.0, "other")], ..Trail::default() };
        let norms = Norms::learn([&a, &b]);
        let (usual, limit) = norms.call(&call(0.0, 0.0, "make"));
        assert_eq!(usual, Some(20_000.0));
        assert_eq!(limit, 150_000.0);
    }

    #[test]
    fn a_remedy_is_a_user_message_that_ended_the_same_loop_before() {
        let mut messages = vec![user_msg("u1", ago(30.0), "fix it")];
        for ix in 0..4 {
            let at = ago(29.0) + ix as f64 * MINUTE;
            messages.push(shell_done(&format!("c{ix}"), at, 5_000.0, "bun run test:e2e", "Error: boom", 1));
        }
        messages.push(user_msg("u2", ago(25.0), "Run the other suite instead"));
        messages.push(shell_done("c9", ago(24.0), 5_000.0, "bun run check", "ok", 0));
        let store =
            store_with(vec![sess("hist", None, "p", "d", "Old", ago(31.0), ago(20.0))], vec![("hist", messages)]);
        let trail = trail_of(&store, "hist");
        let found = remedies(&Id::from("hist"), &trail, "loop");
        assert_eq!(found.len(), 1, "{found:?}");
        assert_eq!(found[0].text, "Run the other suite instead");
        assert!(!found[0].text.contains(" for "));
    }
}
