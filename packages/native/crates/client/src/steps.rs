//! The stops a reader can step through in a session: messages, edits, commands, problems, agents.

use serde_json::Value;

use crate::model::*;

/// What to stop at.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Pick {
    #[default]
    Yours,
    Edits,
    Commands,
    Problems,
    Agents,
    Everything,
}

impl Pick {
    pub const ALL: [Self; 6] =
        [Self::Yours, Self::Edits, Self::Commands, Self::Problems, Self::Agents, Self::Everything];

    /// "Edit" in "Edit 4 of 11", or "edits" when there are several.
    pub fn name(self, many: bool) -> &'static str {
        match (self, many) {
            (Self::Yours, false) => "Your message",
            (Self::Yours, true) => "messages of yours",
            (Self::Edits, false) => "Edit",
            (Self::Edits, true) => "edits",
            (Self::Commands, false) => "Command",
            (Self::Commands, true) => "commands",
            (Self::Problems, false) => "Problem",
            (Self::Problems, true) => "problems",
            (Self::Agents, false) => "Agent",
            (Self::Agents, true) => "agents started",
            (Self::Everything, false) => "Step",
            (Self::Everything, true) => "steps",
        }
    }

    pub fn turn(self, by: isize) -> Self {
        let at = Self::ALL.iter().position(|pick| *pick == self).unwrap_or_default() as isize;
        Self::ALL[(at + by).rem_euclid(Self::ALL.len() as isize) as usize]
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Sort {
    Yours,
    Reply,
    Edit,
    Command,
    Agent,
    Other,
    /// The turn itself failed.
    Fault,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Stop {
    pub session: Id,
    pub message: Id,
    /// The part of the message, for [`crate::Place::call`].
    pub spot: Option<String>,
    pub at: Millis,
    /// One line that says what happened.
    pub text: String,
    pub failed: bool,
    sort: Sort,
}

impl Stop {
    fn fits(&self, pick: Pick) -> bool {
        match pick {
            Pick::Yours => self.sort == Sort::Yours,
            Pick::Edits => self.sort == Sort::Edit,
            Pick::Commands => self.sort == Sort::Command,
            Pick::Agents => self.sort == Sort::Agent,
            Pick::Problems => self.failed,
            Pick::Everything => true,
        }
    }

    /// Whether both are the same place, even when its words have changed since.
    pub fn is(&self, other: &Self) -> bool {
        self.session == other.session && self.message == other.message && self.spot == other.spot
    }
}

/// The stops of one session as it stood at `until`. `name` puts a tool call in plain words.
pub fn stops(
    session: &Id,
    messages: &[Message],
    until: Option<Millis>,
    revert: Option<&str>,
    pick: Pick,
    name: impl Fn(&ToolPart) -> String,
) -> Vec<Stop> {
    let mut stops: Vec<Stop> = Vec::new();
    let mut told = false;
    for message in messages {
        if revert == Some(&*message.id) || until.is_some_and(|at| message.time.created > at) {
            break;
        }
        let mut add = |sort: Sort, spot: Option<String>, at: Millis, failed: bool, text: String| {
            let at = if at > 0.0 { at } else { message.time.created };
            let stop = Stop { session: session.clone(), message: message.id.clone(), spot, at, text, failed, sort };
            if stop.fits(pick) {
                stops.push(stop);
            }
        };
        match &message.body {
            MessageBody::User { text, .. } => {
                told = false;
                add(Sort::Yours, None, 0.0, false, first_line(text));
            }
            MessageBody::Shell { command, status, exit, .. } => {
                let failed = exit.is_some_and(|code| code != 0.0);
                let verb = if status == "running" { "Running" } else { "Ran" };
                add(Sort::Command, None, 0.0, failed, format!("{verb} {}", first_line(command)));
            }
            MessageBody::Compaction { status, .. } if status == "failed" => {
                add(Sort::Fault, None, 0.0, true, "Could not summarise the conversation".to_owned());
            }
            MessageBody::Idle { outcome: Some(Outcome::Failed), error } if !told => {
                let text = error.as_ref().map(|error| first_line(&error.message)).unwrap_or_default();
                let text = if text.is_empty() { "The turn failed".to_owned() } else { text };
                add(Sort::Fault, Some("end".to_owned()), 0.0, true, text);
            }
            MessageBody::Assistant(assistant) => {
                for (ix, part) in assistant.content.iter().enumerate() {
                    if later(part, until) {
                        break;
                    }
                    match part {
                        Part::Text { text } if !text.trim().is_empty() => {
                            add(Sort::Reply, Some(ix.to_string()), 0.0, false, plain(text));
                        }
                        Part::Tool(tool) => {
                            let sort = match ToolKind::of(&tool.name) {
                                ToolKind::Edit => Sort::Edit,
                                ToolKind::Shell | ToolKind::Verify => Sort::Command,
                                ToolKind::Agent => Sort::Agent,
                                _ => Sort::Other,
                            };
                            add(sort, Some(tool.id.clone()), tool.time.created, failed(tool, until), name(tool));
                        }
                        _ => {}
                    }
                }
                let done = until.is_none_or(|at| message.time.completed.is_none_or(|done| done <= at));
                let Some(error) = assistant.error.as_ref().filter(|_| done) else { continue };
                if !matches!(error.kind.as_str(), "aborted" | "interrupted") {
                    told = true;
                    add(Sort::Fault, Some("error".to_owned()), 0.0, true, first_line(&error.message));
                }
            }
            _ => {}
        }
    }
    stops
}

/// The next stop after `from`, or after the moment being read. None at either end.
pub fn step(stops: &[Stop], from: Option<&Stop>, reading: Option<Millis>, by: isize) -> Option<usize> {
    let known = from.and_then(|from| stops.iter().position(|stop| stop.is(from)));
    if let Some(ix) = known {
        return ix.checked_add_signed(by).filter(|next| *next < stops.len());
    }
    // Following the newest message is the end of everything so far.
    let at = from.map(|from| from.at).or(reading).unwrap_or(Millis::INFINITY);
    if by > 0 { stops.iter().position(|stop| stop.at > at) } else { stops.iter().rposition(|stop| stop.at < at) }
}

fn later(part: &Part, until: Option<Millis>) -> bool {
    let Some(at) = until else { return false };
    match part {
        Part::Reasoning { time, .. } => time.is_some_and(|time| time.created > at),
        Part::Tool(tool) => tool.time.created > at,
        _ => false,
    }
}

/// A command that ends with an error completes as a tool call, but it failed for the reader.
fn failed(tool: &ToolPart, until: Option<Millis>) -> bool {
    if until.is_some_and(|at| tool.time.completed.is_some_and(|done| done > at)) {
        return false;
    }
    match &tool.state {
        ToolState::Error { .. } => true,
        ToolState::Completed { metadata, .. } => {
            let code = metadata.get("exit").or_else(|| metadata.get("exitCode")).and_then(Value::as_i64);
            let status = metadata.get("status").and_then(Value::as_str);
            code.is_some_and(|code| code != 0) || matches!(status, Some("failed" | "errored"))
        }
        _ => false,
    }
}

/// The first line without the marks that Markdown puts around it.
fn plain(text: &str) -> String {
    first_line(text).trim_start_matches(['#', '>', '*', '-', ' ']).replace(['`', '*'], "")
}

fn first_line(text: &str) -> String {
    text.trim().lines().next().unwrap_or_default().to_owned()
}
