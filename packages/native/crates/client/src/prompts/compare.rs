//! Two prompts and what each of them led to, worked out from the transcripts that are loaded.

use indexmap::IndexMap;
use rustc_hash::{FxHashMap, FxHashSet};
use serde_json::Value;

use super::grouped;
use crate::model::*;
use crate::store::Store;

/// Comparing every pair grows with the square, so only the newest prompts take part.
const PAIRED: usize = 150;

/// A prompt the user sent, where it can be found again.
#[derive(Clone, Debug, PartialEq)]
pub struct Sent {
    pub session: Id,
    pub message: Id,
    pub title: String,
    pub text: String,
    pub at: Millis,
}

impl Sent {
    /// The first words, for a list.
    pub fn label(&self) -> String {
        let mut words = self.text.split_whitespace();
        let mut out = words.next().unwrap_or_default().chars().take(70).collect::<String>();
        for word in words {
            if out.chars().count() + word.chars().count() > 70 {
                out.push('…');
                break;
            }
            out.push(' ');
            out.push_str(word);
        }
        out
    }
}

/// Every prompt the user sent in the loaded sessions, newest first. Subagents are left out: what
/// they are sent comes from their lead.
pub fn sent(store: &Store, until: Option<Millis>) -> Vec<Sent> {
    let mut out = Vec::new();
    for (session, transcript) in &store.transcripts {
        let info = store.session(session).map(|known| &known.info);
        if info.is_some_and(|info| info.parent.is_some()) {
            continue;
        }
        let title = info.and_then(|info| info.title.clone()).unwrap_or_default();
        for message in &transcript.messages {
            let MessageBody::User { text, .. } = &message.body else { continue };
            if text.trim().is_empty() || until.is_some_and(|at| message.time.created > at) {
                continue;
            }
            out.push(Sent {
                session: session.clone(),
                message: message.id.clone(),
                title: title.clone(),
                text: text.clone(),
                at: message.time.created,
            });
        }
    }
    out.sort_by(|a, b| b.at.total_cmp(&a.at).then_with(|| a.message.cmp(&b.message)));
    out
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum End {
    Finished,
    Failed,
    Stopped,
    Running,
    /// The user wrote again before the run ended, so the work after that counts for the next prompt.
    Continued,
}

impl End {
    pub fn label(self) -> &'static str {
        match self {
            Self::Finished => "Finished",
            Self::Failed => "Failed",
            Self::Stopped => "Stopped",
            Self::Running => "Still running",
            Self::Continued => "Went on with your next message",
        }
    }
}

/// What followed one prompt, up to the user's next one. None and empty mean the store does not say.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Run {
    pub end: Option<End>,
    pub error: Option<String>,
    pub took: Option<Millis>,
    pub cost: Option<f64>,
    pub tokens: Option<Tokens>,
    /// Answers from the model: each is one request.
    pub steps: usize,
    /// Tool calls by name, most used first.
    pub tools: IndexMap<String, usize>,
    pub files: Vec<String>,
    pub models: Vec<String>,
    /// Subagents that worked in this time.
    pub agents: usize,
    /// Subagents whose messages are not loaded, so nothing of theirs is counted.
    pub unread: usize,
    /// The last thing the lead said.
    pub answer: Option<String>,
}

impl Run {
    /// Whether there is anything to compare.
    pub fn is_known(&self) -> bool {
        self.steps > 0 || self.end.is_some()
    }
}

/// Adds up everything between a prompt and the next one. None when the prompt is not loaded.
pub fn run(store: &Store, sent: &Sent, until: Option<Millis>) -> Option<Run> {
    let transcript = store.transcript(&sent.session)?;
    let from = transcript.position(&sent.message)?;
    let limit = until.unwrap_or(f64::INFINITY);
    let after: Vec<&Message> =
        transcript.messages[from + 1..].iter().take_while(|message| message.time.created <= limit).collect();
    let next = after.iter().position(|message| matches!(message.body, MessageBody::User { .. }));
    let turn = &after[..next.unwrap_or(after.len())];

    let mut run = Run::default();
    let mut files = FxHashSet::default();
    let mut last = None;
    for message in turn {
        match &message.body {
            MessageBody::Assistant(assistant) => {
                run.add(assistant, &mut files);
                last = last.max(message.time.completed.filter(|at| *at <= limit).map(Moment));
                if let Some(text) = said(assistant) {
                    run.answer = Some(text);
                }
            }
            MessageBody::Idle { outcome, error } => {
                run.end = outcome.map(|outcome| match outcome {
                    Outcome::Succeeded => End::Finished,
                    Outcome::Failed => End::Failed,
                    Outcome::Interrupted => End::Stopped,
                });
                run.error = error.as_ref().map(|error| error.message.clone()).filter(|text| !text.is_empty());
                last = Some(Moment(message.time.created));
            }
            _ => {}
        }
    }
    let live = until.is_none() && store.session(&sent.session).is_some_and(|known| known.run.is_live());
    if run.end.is_none() {
        run.end = match next {
            Some(_) if run.steps > 0 => Some(End::Continued),
            None if live => Some(End::Running),
            _ => None,
        };
    }
    let end = next.map_or(limit, |next| after[next].time.created);
    run.took = match run.end {
        Some(End::Running) | None => None,
        Some(End::Continued) => Some(end - sent.at),
        Some(_) => last.map(|last| last.0 - sent.at),
    }
    .filter(|took| *took >= 0.0);

    let mut waiting = vec![sent.session.clone()];
    let mut seen = FxHashSet::default();
    while let Some(id) = waiting.pop() {
        for child in store.children(&id) {
            if !seen.insert(child.info.id.clone()) {
                continue;
            }
            waiting.push(child.info.id.clone());
            run.join(store, child.info.id.clone(), child.info.time.created, sent.at..end, &mut files);
        }
    }
    run.files.sort();
    run.tools.sort_by(|a, x, b, y| y.cmp(x).then_with(|| a.cmp(b)));
    Some(run)
}

/// A time that can be ordered.
#[derive(Clone, Copy, PartialEq)]
struct Moment(Millis);

impl Eq for Moment {}

impl Ord for Moment {
    fn cmp(&self, other: &Self) -> std::cmp::Ordering {
        self.0.total_cmp(&other.0)
    }
}

impl PartialOrd for Moment {
    fn partial_cmp(&self, other: &Self) -> Option<std::cmp::Ordering> {
        Some(self.cmp(other))
    }
}

impl Run {
    fn add(&mut self, assistant: &Assistant, files: &mut FxHashSet<String>) {
        self.steps += 1;
        if let Some(cost) = assistant.cost {
            *self.cost.get_or_insert(0.0) += cost;
        }
        if let Some(tokens) = assistant.tokens {
            let sum = self.tokens.get_or_insert_default();
            sum.input += tokens.input;
            sum.output += tokens.output;
            sum.reasoning += tokens.reasoning;
            sum.cache.read += tokens.cache.read;
            sum.cache.write += tokens.cache.write;
        }
        let model = &assistant.model.id;
        if !model.is_empty() && !self.models.contains(model) {
            self.models.push(model.clone());
        }
        let changed = assistant.snapshot.iter().flat_map(|snapshot| snapshot.files.iter().map(String::as_str));
        let mut paths: Vec<&str> = changed.collect();
        for part in &assistant.content {
            let Part::Tool(tool) = part else { continue };
            *self.tools.entry(tool.name.clone()).or_default() += 1;
            if ToolKind::of(&tool.name) == ToolKind::Edit && matches!(tool.state, ToolState::Completed { .. }) {
                let input = tool.state.input();
                let keys = ["path", "filePath", "file_path", "file"];
                paths.extend(keys.iter().find_map(|key| input?.get(key).and_then(Value::as_str)));
            }
        }
        for path in paths {
            let path = path.replace('\\', "/");
            if files.insert(path.clone()) {
                self.files.push(path);
            }
        }
    }

    /// Counts what a subagent did between two of the user's prompts.
    fn join(
        &mut self,
        store: &Store,
        id: Id,
        born: Millis,
        window: std::ops::Range<Millis>,
        files: &mut FxHashSet<String>,
    ) {
        let Some(transcript) = store.transcript(&id).filter(|known| known.loaded) else {
            self.unread += usize::from(window.contains(&born));
            return;
        };
        let mut worked = window.contains(&born);
        for message in transcript.messages.iter().filter(|message| window.contains(&message.time.created)) {
            if let MessageBody::Assistant(assistant) = &message.body {
                worked = true;
                self.add(assistant, files);
            }
        }
        self.agents += usize::from(worked);
    }
}

fn said(assistant: &Assistant) -> Option<String> {
    let texts: Vec<&str> = assistant
        .content
        .iter()
        .filter_map(|part| match part {
            Part::Text { text } if !text.trim().is_empty() => Some(text.trim()),
            _ => None,
        })
        .collect();
    (!texts.is_empty()).then(|| texts.join("\n\n"))
}

/// Words with how often each comes, in lower case.
fn bag(text: &str) -> FxHashMap<String, usize> {
    let mut bag = FxHashMap::default();
    for word in text.split(|c: char| !c.is_alphanumeric()).filter(|word| !word.is_empty()) {
        *bag.entry(word.to_lowercase()).or_default() += 1;
    }
    bag
}

/// How much two bags of words share, from 0 to 1.
fn shared(a: &FxHashMap<String, usize>, b: &FxHashMap<String, usize>) -> f64 {
    let total: usize = a.values().chain(b.values()).sum();
    let common: usize = a.iter().filter_map(|(word, count)| Some(*b.get(word)?.min(count))).sum();
    if total == 0 { 0.0 } else { 2.0 * common as f64 / total as f64 }
}

/// How alike two texts are in their words, from 0 to 1.
pub fn likeness(a: &str, b: &str) -> f64 {
    shared(&bag(a), &bag(b))
}

/// The words that say what a text is about. Short ones such as "the" and "in" are in every prompt.
fn topic(text: &str) -> FxHashMap<String, usize> {
    let mut bag = bag(text);
    bag.retain(|word, _| word.chars().count() > 3);
    bag
}

/// The two prompts most like each other, the older one first. Two that differ come before two that
/// are the same, and one or two word prompts such as "go on" are left out.
pub fn closest(sent: &[Sent]) -> Option<(usize, usize)> {
    let bags: Vec<_> = sent.iter().take(PAIRED).map(|sent| topic(&sent.text)).collect();
    let long = |ix: &usize| sent[*ix].text.split_whitespace().nth(3).is_some();
    let mut best: Option<((bool, f64), (usize, usize))> = None;
    for new in (0..bags.len()).filter(long) {
        for old in (new + 1..bags.len()).filter(long) {
            let alike = shared(&bags[new], &bags[old]);
            let rank = (alike < 1.0 && alike > 0.3, alike);
            if best.is_none_or(|(known, _)| rank.0 > known.0 || (rank.0 == known.0 && rank.1 > known.1)) {
                best = Some((rank, (old, new)));
            }
        }
    }
    best.map(|(_, pair)| pair)
}

/// The sent prompt most like a text, for comparing a draft with what was tried before.
pub fn nearest(sent: &[Sent], text: &str) -> Option<usize> {
    let wanted = topic(text);
    let scored = sent.iter().take(PAIRED).enumerate().map(|(ix, sent)| (ix, shared(&wanted, &topic(&sent.text))));
    // The newest wins a tie, and it comes first.
    scored
        .fold(None, |best: Option<(usize, f64)>, next| match best {
            Some(best) if best.1 >= next.1 => Some(best),
            _ => Some(next),
        })
        .filter(|(_, alike)| *alike > 0.0)
        .map(|(ix, _)| ix)
}

/// "12,400", for counts the server keeps as fractions.
pub fn count(number: f64) -> String {
    grouped(number.max(0.0).round() as usize)
}

/// "$0.62", with more digits for very small sums.
pub fn money(cost: f64) -> String {
    match cost {
        cost if cost <= 0.0 => "$0.00".to_owned(),
        cost if cost < 0.01 => format!("${cost:.4}"),
        cost => format!("${cost:.2}"),
    }
}

/// Two tries at one job for the demo, whose own prompts have little in common.
pub fn sample(now: Millis) -> Store {
    let hour = 3_600_000.0;
    let mut store = Store::default();
    let first = (
        "ses_compare_first",
        "Speed up berth search, first try",
        "Make berth search faster. It takes over two seconds when a harbor has many berths. Change what you need to in src/berths.",
        "I added a cache in front of the search. Repeated searches are fast now, but the first one still takes about two seconds, because every berth is still read.",
    );
    let second = (
        "ses_compare_second",
        "Speed up berth search, second try",
        "Make berth search faster. It takes over two seconds when a harbor has 400 berths or more. Find the slow query first and show me its plan, then change only src/berths/berth-search.ts. Done when bun test src/berths passes and the search takes under 200 ms.",
        "The query read every berth because `harbor_id` had no index. With the index the plan uses it, and the search takes **140 ms** with 400 berths. `bun test src/berths` passes.",
    );
    let tries = [
        (
            first,
            now - 27.0 * hour,
            11.0,
            0.84,
            vec![
                ("grep", ""),
                ("read", ""),
                ("edit", "src/berths/cache.ts"),
                ("edit", "src/berths/berth-search.ts"),
                ("edit", "src/berths/index.ts"),
                ("shell", ""),
            ],
        ),
        (
            second,
            now - 26.0 * hour,
            6.5,
            0.31,
            vec![("shell", ""), ("read", ""), ("edit", "src/berths/berth-search.ts"), ("shell", "")],
        ),
    ];
    for ((id, title, text, answer), at, minutes, cost, tools) in tries {
        let end = at + minutes * 60_000.0;
        let message = |name: &str, created: Millis, completed: Option<Millis>, body: MessageBody| Message {
            id: format!("{id}_{name}").as_str().into(),
            time: MessageTime { created, completed, ..Default::default() },
            body,
        };
        let count = tools.len() as f64;
        let mut messages =
            vec![message("prompt", at, None, MessageBody::User { text: text.into(), files: Vec::new() })];
        for (ix, (tool, path)) in tools.into_iter().enumerate() {
            let step = at + (end - at) * ix as f64 / count;
            let part = Part::Tool(ToolPart {
                id: format!("{id}_call_{ix}"),
                name: tool.into(),
                state: ToolState::Completed {
                    input: serde_json::json!({ "path": path }),
                    content: Vec::new(),
                    metadata: Value::Null,
                },
                time: PartTime::default(),
            });
            let last = ix as f64 + 1.0 == count;
            let said = last.then(|| Part::Text { text: answer.into() });
            let assistant = Assistant {
                model: ModelRef { id: "deepseek-v4.1-flash".into(), provider: "opencode-go".into(), variant: None },
                content: std::iter::once(part).chain(said).collect(),
                cost: Some(cost / count),
                tokens: Some(Tokens {
                    input: 6_400.0,
                    output: 900.0,
                    reasoning: 1_300.0,
                    cache: CacheTokens { read: 21_000.0, write: 0.0 },
                }),
                ..Default::default()
            };
            messages.push(message(&format!("step_{ix}"), step, Some(step), MessageBody::Assistant(assistant)));
        }
        messages.push(message("end", end, None, MessageBody::Idle { outcome: Some(Outcome::Succeeded), error: None }));
        store.put_session(SessionInfo {
            id: id.into(),
            parent: None,
            project: String::new(),
            agent: None,
            model: None,
            cost,
            tokens: Tokens::default(),
            outcome: Some(Outcome::Succeeded),
            time: SessionTime { created: at, updated: end, ..Default::default() },
            title: Some(title.into()),
            metadata: IndexMap::new(),
            revert: None,
            location: Location::default(),
        });
        store.set_messages(&id.into(), messages, None);
    }
    store
}
