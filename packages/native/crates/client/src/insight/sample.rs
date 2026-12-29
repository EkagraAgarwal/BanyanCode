//! Finished sessions made from the demo, for tests and for lenses that look at many sessions.

use serde_json::{Value, json};

use crate::demo;
use crate::insight::case::{Case, Record};
use crate::model::*;
use crate::store::Store;

/// The store as it stands when the demo script has played to its end.
pub fn finished_store(now: Millis) -> Store {
    let mut store = demo_store(now);
    for beat in demo::script(now) {
        store.apply(&beat.event);
    }
    store
}

/// The store at the moment demo mode opens.
pub fn demo_store(now: Millis) -> Store {
    let seed = demo::seed(now);
    let mut store = Store::default();
    store.set_sessions(seed.sessions);
    for (id, messages) in seed.messages {
        store.set_messages(&id, messages, None);
    }
    store.models = seed.models;
    store.agents = seed.agents;
    store
}

/// The demo's main session after its script has played, as a case.
pub fn finished_case(now: Millis) -> Case {
    Case::from_store(&finished_store(now), &demo::seed(now).active).unwrap_or_default()
}

/// Every top-level demo session as a case, the richer finished ones first.
pub fn cases(now: Millis) -> Vec<Case> {
    let store = finished_store(now);
    let mut cases = history(now);
    cases.extend(store.roots().iter().filter_map(|root| Case::from_store(&store, &root.info.id)));
    cases
}

/// Finished sessions with real steps in them: reads, edits with diffs, failed tests, subagents.
/// Two of them are the same request given to two models.
pub fn history(now: Millis) -> Vec<Case> {
    include_str!("history.txt")
        .split("\n=== ")
        .filter_map(|text| past_case(text.trim_start_matches("=== "), now))
        .collect()
}

/// Reads one session of `history.txt`. Its first lines describe agents, the rest are their steps.
fn past_case(text: &str, now: Millis) -> Option<Case> {
    let mut lines = text.lines().peekable();
    let head: Vec<&str> = lines.next()?.split(" | ").collect();
    let [root, title, hours_ago, outcome] = head[..] else { return None };
    let started = now - hours_ago.parse::<f64>().ok()? * 3_600_000.0;
    let outcome = match outcome {
        "failed" => Outcome::Failed,
        "interrupted" => Outcome::Interrupted,
        _ => Outcome::Succeeded,
    };
    let mut records: Vec<Record> = Vec::new();
    while let Some(line) = lines.next_if(|line| line.starts_with("agent ")) {
        let parts: Vec<&str> = line["agent ".len()..].split(" | ").collect();
        let [name, agent, model, task] = parts[..] else { return None };
        let lead = records.is_empty();
        let id = if lead { root.to_owned() } else { format!("{root}_{name}") };
        let (provider, model) = model.split_once('/')?;
        records.push(Record {
            info: SessionInfo {
                id: id.as_str().into(),
                parent: (!lead).then(|| root.into()),
                project: "proj_harbor".into(),
                agent: Some(agent.into()),
                model: Some(ModelRef { id: model.into(), provider: provider.into(), variant: None }),
                cost: 0.0,
                tokens: Tokens::default(),
                outcome: Some(outcome),
                time: SessionTime { created: started, updated: started, ..Default::default() },
                title: Some(if lead { title } else { task }.into()),
                metadata: Default::default(),
                revert: None,
                location: Location { directory: r"C:\work\harbor".into() },
            },
            messages: Vec::new(),
            partial: false,
        });
    }
    let mut step: Option<Step> = None;
    let close = |step: &mut Option<Step>, records: &mut Vec<Record>| {
        if let Some(step) = step.take() {
            step.finish(records);
        }
    };
    for line in lines {
        // `@name minutes` starts a step of that agent at that minute.
        if let Some(rest) = line.strip_prefix('@') {
            close(&mut step, &mut records);
            let (name, minute) = rest.split_once(' ')?;
            let record = records.iter().position(|record| {
                *record.info.id == *root && name == "lead" || record.info.id.ends_with(&format!("_{name}"))
            })?;
            step = Some(Step { record, at: started + minute.parse::<f64>().ok()? * 60_000.0, ..Default::default() });
            continue;
        }
        let Some(step) = &mut step else { continue };
        step.line(line, root);
    }
    close(&mut step, &mut records);
    Some(Case { records })
}

#[derive(Default)]
struct Step {
    record: usize,
    at: Millis,
    elapsed: Millis,
    user: String,
    content: Vec<Part>,
    /// Output or diff lines of the call being read.
    body: Vec<String>,
}

impl Step {
    fn line(&mut self, line: &str, root: &str) {
        if let Some(text) = line.strip_prefix("    ") {
            return self.body.push(text.to_owned());
        }
        self.settle();
        let (kind, rest) = line.split_once(' ').unwrap_or((line, ""));
        let (seconds, rest) = rest.split_once(' ').unwrap_or((rest, ""));
        let created = self.at + self.elapsed;
        let took = seconds.parse::<f64>().unwrap_or_default() * 1000.0;
        let time = PartTime { created, ran: Some(created), completed: Some(created + took) };
        match kind {
            "user" => {
                self.user = rest.to_owned();
                return;
            }
            "say" => self.content.push(Part::Text { text: rest.to_owned() }),
            "think" => self.content.push(Part::Reasoning { text: rest.to_owned(), time: Some(time) }),
            "read" | "edit" | "write" | "grep" | "shell" | "task" => {
                let (input, metadata) = match kind {
                    "grep" => (json!({"pattern": rest, "path": "src"}), json!({})),
                    "shell" => {
                        let (code, command) = rest.split_once(' ').unwrap_or(("0", rest));
                        (json!({"command": command}), json!({"exit": code.parse::<i64>().unwrap_or_default()}))
                    }
                    "task" => {
                        let (name, title) = rest.split_once(' ').unwrap_or((rest, ""));
                        (json!({"agent": name, "title": title}), json!({"sessionID": format!("{root}_{name}")}))
                    }
                    _ => (json!({"path": rest}), json!({})),
                };
                let state = ToolState::Completed { input, content: Vec::new(), metadata };
                let id = format!("call_{:.0}_{}", self.at, self.content.len());
                self.content.push(Part::Tool(Box::new(ToolPart { id, name: kind.to_owned(), state, time })));
            }
            _ => return,
        }
        self.elapsed += took;
    }

    /// Gives the collected lines to the call they stand under.
    fn settle(&mut self) {
        let body = std::mem::take(&mut self.body);
        if body.is_empty() {
            return;
        }
        let Some(Part::Tool(tool)) = self.content.last_mut() else { return };
        let ToolPart { name, state: ToolState::Completed { input, content, metadata }, .. } = &mut **tool else {
            return;
        };
        if name != "edit" && name != "write" {
            content.push(ToolContent::Text { text: body.join("\n") });
            return;
        }
        let starts = |mark: char| body.iter().filter(|line| line.starts_with(mark)).count();
        let (added, removed) = (starts('+'), starts('-'));
        let path = input.get("path").and_then(Value::as_str).unwrap_or_default();
        *metadata = json!({"files": [{
            "file": path, "patch": body.join("\n"), "additions": added, "deletions": removed,
            "status": if name == "write" { "added" } else { "modified" },
        }]});
    }

    fn finish(mut self, records: &mut [Record]) {
        self.settle();
        let Some(record) = records.get_mut(self.record) else { return };
        let info = &mut record.info;
        if info.time.updated == info.time.created && record.messages.is_empty() {
            info.time.created = self.at;
        }
        let at = self.at;
        if !self.user.is_empty() {
            let id = format!("{}_user_{}", info.id, record.messages.len());
            record.messages.push(Message {
                id: id.as_str().into(),
                time: MessageTime { created: at - 1_000.0, ..Default::default() },
                body: MessageBody::User { text: self.user, files: Vec::new() },
            });
        }
        if self.content.is_empty() {
            return;
        }
        let written: usize = self
            .content
            .iter()
            .map(|part| match part {
                Part::Text { text } => text.len(),
                Part::Tool(tool) => 80 + tool.state.metadata().map_or(0, |metadata| metadata.to_string().len()),
                _ => 0,
            })
            .sum();
        let thought: usize =
            self.content.iter().map(|part| if let Part::Reasoning { text, .. } = part { text.len() } else { 0 }).sum();
        // Later steps resend everything before them, mostly from the cache.
        let steps = record.messages.len() as f64;
        let used = Tokens {
            input: 6_200.0 + steps * 900.0,
            output: (written / 3) as f64,
            reasoning: (thought * 4) as f64,
            cache: CacheTokens { read: 9_000.0 + steps * 7_400.0, write: 1_800.0 },
        };
        let model = info.model.clone().unwrap_or_default();
        let rate = if model.id.starts_with("muse") { 3.0 } else { 1.0 };
        let cost = rate
            * (used.input * 0.6
                + (used.output + used.reasoning) * 2.4
                + used.cache.read * 0.06
                + used.cache.write * 0.7)
            / 1_000_000.0;
        let end = at + self.elapsed + 2_000.0;
        (info.cost, info.time.updated) = (info.cost + cost, end);
        info.time.idle = Some(end);
        let total = &mut info.tokens;
        total.input += used.input;
        total.output += used.output;
        total.reasoning += used.reasoning;
        total.cache.read += used.cache.read;
        total.cache.write += used.cache.write;
        let calls = matches!(self.content.last(), Some(Part::Tool(_)));
        let id = format!("{}_step_{}", info.id, record.messages.len());
        record.messages.push(Message {
            id: id.as_str().into(),
            time: MessageTime { created: at, streamed: Some(at + 900.0), completed: Some(end) },
            body: MessageBody::Assistant(Assistant {
                agent: info.agent.clone().unwrap_or_default(),
                model,
                content: self.content,
                finish: Some(if calls { "tool-calls" } else { "stop" }.into()),
                cost: Some(cost),
                tokens: Some(used),
                ..Default::default()
            }),
        });
    }
}
