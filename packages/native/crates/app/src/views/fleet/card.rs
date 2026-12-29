//! What one agent card shows, worked out from its transcript at one moment.
//!
//! Everything here is pure: the same session and moment always give the same
//! words, totals and tool strip, which is what the tests pin down.

use banyan_client::model::*;
use banyan_client::store::{Session, Transcript};
use banyan_client::{RunState, Store};

/// Which pile an agent belongs in, for the filter chips and the header totals.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Bucket {
    Working,
    NeedsYou,
    Done,
}

/// The header filter.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Filter {
    All,
    Working,
    NeedsYou,
    Done,
}

impl Filter {
    pub const ALL: [(Self, &'static str); 4] =
        [(Self::All, "All"), (Self::Working, "Working"), (Self::NeedsYou, "Needs you"), (Self::Done, "Done")];

    pub fn passes(self, bucket: Bucket) -> bool {
        match self {
            Self::All => true,
            Self::Working => bucket == Bucket::Working,
            Self::NeedsYou => bucket == Bucket::NeedsYou,
            Self::Done => bucket == Bucket::Done,
        }
    }
}

/// One line of the agents screen, already reduced to plain values.
#[derive(Clone, Debug)]
pub struct CardData {
    pub id: Id,
    pub parent: Option<Id>,
    pub depth: usize,
    pub is_lead: bool,
    pub title: String,
    pub task: String,
    pub agent: Option<String>,
    pub model_label: String,
    pub words: String,
    pub bucket: Bucket,
    pub working: bool,
    pub elapsed_ms: Millis,
    pub cost: f64,
    pub tokens: f64,
    pub context: Option<f32>,
    pub tools: Vec<ToolKind>,
}

/// Header totals over the whole family, not only the filtered cards.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Totals {
    pub working: usize,
    pub needs_you: usize,
    pub done: usize,
    pub cost: f64,
    pub tokens: f64,
}

pub fn totals(cards: &[CardData]) -> Totals {
    let mut total = Totals::default();
    for card in cards {
        match card.bucket {
            Bucket::Working => total.working += 1,
            Bucket::NeedsYou => total.needs_you += 1,
            Bucket::Done => total.done += 1,
        }
        total.cost += card.cost;
        total.tokens += card.tokens;
    }
    total
}

/// The first non-empty line of `text`, cut to `max` characters with an ellipsis.
pub fn one_line(text: &str, max: usize) -> String {
    let line = text.lines().map(str::trim).find(|line| !line.is_empty()).unwrap_or_default();
    if line.chars().count() <= max {
        return line.to_owned();
    }
    let mut cut: String = line.chars().take(max.saturating_sub(1)).collect();
    cut.push('\u{2026}');
    cut
}

pub fn duration(ms: Millis) -> String {
    let seconds = ((ms.max(0.0)) / 1000.0).floor() as u64;
    if seconds < 60 {
        return format!("{seconds}s");
    }
    if seconds < 3600 {
        return format!("{}m {:02}s", seconds / 60, seconds % 60);
    }
    format!("{}h {:02}m", seconds / 3600, (seconds % 3600) / 60)
}

pub fn money(value: f64) -> String {
    if value <= 0.0 {
        return "$0".to_owned();
    }
    format!("${value:.2}")
}

pub fn compact(value: f64) -> String {
    if value < 1000.0 {
        return format!("{}", value.round() as i64);
    }
    if value < 1_000_000.0 {
        return format!("{:.1}k", value / 1000.0);
    }
    format!("{:.1}M", value / 1_000_000.0)
}

fn at_or_before(transcript: Option<&Transcript>, moment: Millis) -> Vec<&Message> {
    match transcript {
        Some(known) => known.messages.iter().filter(|message| message.time.created <= moment).collect(),
        None => Vec::new(),
    }
}

fn tool_live_at(tool: &ToolPart, moment: Millis) -> bool {
    tool.time.created <= moment && tool.time.completed.is_none_or(|done| done > moment) && tool.state.is_live()
}

/// Whether the agent was in the middle of work at `moment`.
pub fn working_at(session: &Session, transcript: Option<&Transcript>, moment: Millis, live: bool) -> bool {
    if live {
        return session.run.is_live();
    }
    at_or_before(transcript, moment).iter().any(|message| match &message.body {
        MessageBody::Assistant(assistant) => {
            assistant.error.is_none()
                && message.time.completed.is_none_or(|done| done > moment)
                && assistant.content.iter().any(|part| match part {
                    Part::Tool(tool) => tool_live_at(tool, moment),
                    _ => false,
                })
        }
        _ => false,
    })
}

/// Words for a tool call, naming the file or command it touches.
pub fn tool_words(tool: &ToolPart) -> String {
    one_line(&crate::words::action(tool), 56)
}

fn failed_words(message: &str) -> String {
    let reason = one_line(message, 90);
    if reason.is_empty() { "Failed".to_owned() } else { format!("Failed: {reason}") }
}

/// The state of an agent in words, at `moment`. `working` says whether it was
/// in the middle of work then, so a finished tool call is not read as current.
pub fn last_action(
    run: RunState,
    outcome: Option<Outcome>,
    transcript: Option<&Transcript>,
    moment: Millis,
    working: bool,
    needs_you: bool,
) -> (String, Bucket) {
    if needs_you {
        return ("Waiting for you".to_owned(), Bucket::NeedsYou);
    }
    if let Some(known) = transcript {
        for message in known.messages.iter().rev().filter(|message| message.time.created <= moment) {
            match &message.body {
                MessageBody::Idle { outcome: Some(Outcome::Succeeded), .. } => {
                    return ("Done".to_owned(), Bucket::Done);
                }
                MessageBody::Idle { outcome: Some(Outcome::Failed), error } => {
                    let reason = error.as_ref().map_or("it failed", |error| error.message.as_str());
                    return (failed_words(reason), Bucket::Done);
                }
                MessageBody::Idle { outcome: Some(Outcome::Interrupted), .. } => {
                    return ("Stopped".to_owned(), Bucket::Done);
                }
                MessageBody::Idle { outcome: None, .. } => continue,
                MessageBody::Assistant(assistant) => {
                    if let Some(error) = &assistant.error {
                        return (failed_words(&error.message), Bucket::Done);
                    }
                    if assistant.retry.is_some() {
                        return ("Retrying".to_owned(), Bucket::Working);
                    }
                    let tool = assistant.content.iter().rev().find_map(|part| match part {
                        Part::Tool(tool) => Some(tool),
                        _ => None,
                    });
                    if let Some(tool) = tool {
                        if let ToolState::Error { error, .. } = &tool.state {
                            return (failed_words(&error.message), Bucket::Done);
                        }
                        if tool.state.is_live() || working {
                            return (tool_words(tool), Bucket::Working);
                        }
                        return ("Done".to_owned(), Bucket::Done);
                    }
                    if working {
                        let words = if assistant.content.iter().any(|part| match part {
                            Part::Text { text } => !text.trim().is_empty(),
                            _ => false,
                        }) {
                            "Writing"
                        } else {
                            "Thinking"
                        };
                        return (words.to_owned(), Bucket::Working);
                    }
                    return ("Done".to_owned(), Bucket::Done);
                }
                MessageBody::Shell { command, status, .. } if status == "running" => {
                    return (format!("Running {}", one_line(command, 56)), Bucket::Working);
                }
                _ => continue,
            }
        }
    }
    let words = match run {
        RunState::Thinking => "Thinking".to_owned(),
        RunState::Writing => "Writing".to_owned(),
        RunState::Working => "Working".to_owned(),
        RunState::Retrying => "Retrying".to_owned(),
        RunState::Failed => "Failed".to_owned(),
        RunState::Interrupted => "Stopped".to_owned(),
        RunState::Idle => match outcome {
            Some(Outcome::Failed) => "Failed".to_owned(),
            Some(Outcome::Interrupted) => "Stopped".to_owned(),
            _ => "Done".to_owned(),
        },
    };
    let bucket = if words == "Thinking" || words == "Writing" || words == "Working" || words == "Retrying" {
        Bucket::Working
    } else {
        Bucket::Done
    };
    (words, bucket)
}

/// How long this stretch of work has taken, at `moment`.
pub fn elapsed_ms(info: &SessionInfo, transcript: Option<&Transcript>, moment: Millis, working: bool) -> Millis {
    let start = at_or_before(transcript, moment)
        .into_iter()
        .rev()
        .find_map(|message| match &message.body {
            MessageBody::User { .. } | MessageBody::Synthetic { .. } => Some(message.time.created),
            _ => None,
        })
        .filter(|started| *started > 0.0)
        .unwrap_or(info.time.created);
    // `busy` and `idle` are timestamps, not durations: the server stamps
    // when the session went busy and when it went idle again.
    if !working
        && let Some(busy) = info.time.busy.filter(|busy| *busy > 0.0)
        && at_or_before(transcript, moment).is_empty()
    {
        let end = info.time.idle.unwrap_or(info.time.updated).min(moment);
        return (end - busy).max(0.0);
    }
    let mut end = if working { moment } else { info.time.updated.min(moment) };
    if !working {
        for message in at_or_before(transcript, moment) {
            end = end.max(message.time.completed.unwrap_or(message.time.created)).min(moment);
        }
    }
    (end - start).max(0.0)
}

/// The last lines an agent wrote, newest last. Used on race lane cards.
pub fn tail_lines(transcript: Option<&Transcript>, moment: Millis, count: usize) -> Vec<String> {
    let mut lines: Vec<String> = Vec::new();
    for message in at_or_before(transcript, moment).into_iter().rev() {
        if let MessageBody::Assistant(assistant) = &message.body {
            for part in assistant.content.iter().rev() {
                let Part::Text { text } = part else { continue };
                for line in text.lines().rev() {
                    lines.push(line.trim().to_owned());
                    if lines.len() >= count {
                        lines.reverse();
                        return lines.into_iter().filter(|line| !line.is_empty()).collect();
                    }
                }
            }
        }
        if lines.len() >= count {
            break;
        }
    }
    lines.reverse();
    lines.into_iter().filter(|line| !line.is_empty()).collect()
}

/// Share of the model context the last finished step at `moment` used.
pub fn context_at(store: &Store, transcript: Option<&Transcript>, moment: Millis) -> Option<f32> {
    let known = transcript?;
    let (model, tokens) = known.messages.iter().rev().filter(|message| message.time.created <= moment).find_map(
        |message| match &message.body {
            MessageBody::Assistant(assistant) => assistant.tokens.map(|tokens| (&assistant.model, tokens)),
            _ => None,
        },
    )?;
    let limit = store.model(model)?.limit.context;
    (limit > 0.0).then(|| (tokens.total() / limit).clamp(0.0, 1.0) as f32)
}

/// Builds one card. `context` is the caller's live figure, or the one at
/// `moment` when the playhead is set.
pub fn build(
    session: &Session,
    transcript: Option<&Transcript>,
    needs_you: bool,
    moment: Millis,
    live: bool,
    context: Option<f32>,
) -> CardData {
    let info = &session.info;
    let working = working_at(session, transcript, moment, live);
    let (words, bucket) = last_action(session.run, info.outcome, transcript, moment, working, needs_you && live);
    let task = at_or_before(transcript, moment)
        .into_iter()
        .rev()
        .find_map(|message| match &message.body {
            MessageBody::User { text, .. } => Some(one_line(text.as_str(), 110)),
            MessageBody::Synthetic { description: Some(text), .. } => Some(one_line(text.as_str(), 110)),
            MessageBody::Synthetic { text, .. } => Some(one_line(text.as_str(), 110)),
            _ => None,
        })
        .filter(|task| !task.is_empty())
        .unwrap_or_default();
    let mut tools: Vec<ToolKind> = Vec::new();
    for message in at_or_before(transcript, moment) {
        if let MessageBody::Assistant(assistant) = &message.body {
            for part in &assistant.content {
                if let Part::Tool(tool) = part {
                    tools.push(ToolKind::of(&tool.name));
                }
            }
        }
    }
    let tools = if tools.len() > 40 { tools.split_off(tools.len() - 40) } else { tools };
    let (cost, tokens) = if live {
        (info.cost, info.tokens.total())
    } else {
        let mut cost = 0.0;
        let mut tokens = 0.0;
        let mut seen = false;
        for message in at_or_before(transcript, moment) {
            if let MessageBody::Assistant(assistant) = &message.body {
                seen = true;
                cost += assistant.cost.unwrap_or_default();
                tokens += assistant.tokens.map_or(0.0, |value| value.total());
            }
        }
        if seen { (cost, tokens) } else { (info.cost, info.tokens.total()) }
    };
    let model_label = info
        .model
        .as_ref()
        .map(ModelRef::label)
        .filter(|label| !label.is_empty())
        .or_else(|| {
            at_or_before(transcript, moment).into_iter().rev().find_map(|message| match &message.body {
                MessageBody::Assistant(assistant) => {
                    let label = assistant.model.label();
                    (!label.is_empty()).then_some(label)
                }
                _ => None,
            })
        })
        .unwrap_or_default();
    let title = info
        .title
        .as_deref()
        .map(str::trim)
        .filter(|title| !title.is_empty())
        .map(str::to_owned)
        .or_else(|| info.agent.clone())
        .unwrap_or_else(|| "Untitled agent".to_owned());
    CardData {
        id: info.id.clone(),
        parent: info.parent.clone(),
        depth: 0,
        is_lead: info.parent.is_none(),
        title,
        task,
        agent: info.agent.clone(),
        model_label,
        words,
        bucket,
        working,
        elapsed_ms: elapsed_ms(info, transcript, moment, working),
        cost,
        tokens,
        context,
        tools,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn info(id: &str) -> SessionInfo {
        SessionInfo {
            id: Id::from(id),
            parent: None,
            project: String::new(),
            agent: None,
            model: None,
            cost: 0.0,
            tokens: Tokens::default(),
            outcome: Some(Outcome::Succeeded),
            time: SessionTime { created: 1000.0, updated: 9000.0, ..Default::default() },
            title: Some("Login fix".to_owned()),
            metadata: Default::default(),
            revert: None,
            location: Location { directory: "C:/work".to_owned() },
        }
    }

    fn message(id: &str, created: Millis, body: MessageBody) -> Message {
        Message { id: Id::from(id), time: MessageTime { created, ..Default::default() }, body }
    }

    fn tool(name: &str, state: ToolState) -> Part {
        Part::Tool(Box::new(ToolPart {
            id: format!("call_{name}"),
            name: name.to_owned(),
            state,
            time: PartTime::default(),
        }))
    }

    fn assistant(parts: Vec<Part>) -> MessageBody {
        MessageBody::Assistant(Assistant { content: parts, ..Default::default() })
    }

    fn transcript(messages: Vec<Message>) -> Transcript {
        let mut known = Transcript::default();
        known.messages = messages;
        known.loaded = true;
        known
    }

    fn session(run: RunState) -> Session {
        Session { info: info("ses_1"), run, last_activity: 0.0 }
    }

    #[test]
    fn fleet_words_name_the_last_tool() {
        let edit = tool(
            "edit",
            ToolState::Running {
                input: serde_json::json!({ "path": "src/login.tsx" }),
                metadata: serde_json::Value::Null,
            },
        );
        let known = transcript(vec![message("m1", 2000.0, assistant(vec![edit]))]);
        let (words, bucket) = last_action(RunState::Working, None, Some(&known), 3000.0, true, false);
        assert_eq!(words, "Editing login.tsx");
        assert_eq!(bucket, Bucket::Working);
    }

    #[test]
    fn fleet_words_waiting_done_and_failed() {
        let known = transcript(vec![message("m1", 2000.0, assistant(vec![]))]);
        let (words, bucket) = last_action(RunState::Working, None, Some(&known), 3000.0, true, true);
        assert_eq!(words, "Waiting for you");
        assert_eq!(bucket, Bucket::NeedsYou);

        let done = transcript(vec![message(
            "m1",
            2000.0,
            MessageBody::Idle { outcome: Some(Outcome::Succeeded), error: None },
        )]);
        let (words, bucket) = last_action(RunState::Idle, Some(Outcome::Succeeded), Some(&done), 3000.0, false, false);
        assert_eq!(words, "Done");
        assert_eq!(bucket, Bucket::Done);

        let failed = transcript(vec![message(
            "m1",
            2000.0,
            MessageBody::Idle {
                outcome: Some(Outcome::Failed),
                error: Some(StructuredError {
                    kind: "oops".to_owned(),
                    message: "provider down".to_owned(),
                    status: None,
                }),
            },
        )]);
        let (words, _) = last_action(RunState::Failed, Some(Outcome::Failed), Some(&failed), 3000.0, false, false);
        assert_eq!(words, "Failed: provider down");
    }

    #[test]
    fn fleet_completed_tool_is_not_current_when_idle() {
        let edit = tool(
            "edit",
            ToolState::Completed {
                input: serde_json::json!({ "path": "src/login.tsx" }),
                content: Vec::new(),
                metadata: serde_json::Value::Null,
            },
        );
        let known = transcript(vec![message("m1", 2000.0, assistant(vec![edit]))]);
        let (words, bucket) = last_action(RunState::Idle, Some(Outcome::Succeeded), Some(&known), 3000.0, false, false);
        assert_eq!(words, "Done");
        assert_eq!(bucket, Bucket::Done);
    }

    #[test]
    fn fleet_filtering_and_totals() {
        let mut cards = Vec::new();
        for (id, run, needs) in
            [("a", RunState::Working, false), ("b", RunState::Idle, true), ("c", RunState::Idle, false)]
        {
            let known = transcript(vec![message(&format!("m_{id}"), 2000.0, assistant(vec![]))]);
            let mut card = build(&session(run), Some(&known), needs, 3000.0, true, None);
            card.id = Id::from(id);
            card.cost = 1.5;
            card.tokens = 2000.0;
            cards.push(card);
        }
        assert_eq!(cards.iter().filter(|card| Filter::Working.passes(card.bucket)).count(), 1);
        assert_eq!(cards.iter().filter(|card| Filter::NeedsYou.passes(card.bucket)).count(), 1);
        assert_eq!(cards.iter().filter(|card| Filter::Done.passes(card.bucket)).count(), 1);
        assert_eq!(cards.iter().filter(|card| Filter::All.passes(card.bucket)).count(), 3);
        let total = totals(&cards);
        assert_eq!((total.working, total.needs_you, total.done), (1, 1, 1));
        assert_eq!(total.cost, 4.5);
        assert_eq!(total.tokens, 6000.0);
    }

    #[test]
    fn fleet_tool_strip_keeps_the_last_forty() {
        let mut parts = Vec::new();
        for index in 0..50 {
            parts.push(tool(
                if index % 2 == 0 { "read" } else { "edit" },
                ToolState::Streaming { input: String::new() },
            ));
        }
        let known = transcript(vec![message("m1", 2000.0, assistant(parts))]);
        let card = build(&session(RunState::Working), Some(&known), false, 3000.0, true, None);
        assert_eq!(card.tools.len(), 40);
        assert_eq!(card.tools[0], ToolKind::Read);
    }

    #[test]
    fn fleet_elapsed_uses_busy_and_idle_timestamps() {
        // `busy` and `idle` are stamps on the clock, so the stretch of work
        // is the distance between them, never the stamp itself.
        let mut known_info = info("ses_lane");
        known_info.time.busy = Some(2000.0);
        known_info.time.idle = Some(6500.0);
        assert_eq!(elapsed_ms(&known_info, None, 10_000.0, false), 4500.0);
    }

    #[test]
    fn fleet_one_line_and_duration() {
        assert_eq!(one_line("  first line\nsecond", 20), "first line");
        assert_eq!(one_line("abcdefghij", 5), "abcd\u{2026}");
        assert_eq!(duration(45_000.0), "45s");
        assert_eq!(duration(200_000.0), "3m 20s");
        assert_eq!(duration(3_720_000.0), "1h 02m");
    }
}
