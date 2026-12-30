//! Agents that have gone quiet while still running.
//!
//! This is a plain reading over store data, separate from pulse: it shows
//! whether or not the pulse extra is switched on, and it starts no timer of
//! its own. The caller passes the moment it already draws at.

use crate::model::{MessageBody, Millis, Part};
use crate::store::{RunState, Session, Transcript};

/// How long without new output before a running agent counts as quiet.
pub const QUIET_AFTER: Millis = 3.0 * 60_000.0;
/// How long a running tool may go without output before it counts as quiet.
/// Tools stream progress in some cases and run silent in others, so a tool
/// gets longer than a thinking step before it is called quiet.
pub const TOOL_QUIET_AFTER: Millis = 10.0 * 60_000.0;

/// What a quiet agent's row shows instead of its last action.
#[derive(Clone, Debug, PartialEq)]
pub struct Quiet {
    /// Short plain words for the row, such as "Quiet for 4 min".
    pub text: String,
    /// Whole minutes behind the words.
    pub minutes: u64,
    /// True when the words count a still running tool instead of the silence.
    pub running_tool: bool,
}

/// The quiet reading from plain times. `last_activity` is when the store last
/// heard from the agent (a new step, text or tool output), and
/// `tool_started` is when its still running tool started, if it has one.
pub fn quiet(
    run: RunState,
    needs_you: bool,
    last_activity: Millis,
    tool_started: Option<Millis>,
    now: Millis,
) -> Option<Quiet> {
    // An agent waiting for the user is meant to be quiet, so never call it stuck.
    if needs_you || !run.is_live() {
        return None;
    }
    if last_activity <= 0.0 || now <= last_activity {
        return None;
    }
    let silent = now - last_activity;
    if let Some(started) = tool_started.filter(|started| *started > 0.0 && *started <= now) {
        if silent <= TOOL_QUIET_AFTER {
            return None;
        }
        let minutes = ((now - started) / 60_000.0).floor() as u64;
        return Some(Quiet { text: format!("Running for {minutes} min"), minutes, running_tool: true });
    }
    if silent <= QUIET_AFTER {
        return None;
    }
    let minutes = (silent / 60_000.0).floor() as u64;
    Some(Quiet { text: format!("Quiet for {minutes} min"), minutes, running_tool: false })
}

fn running_tool_started(transcript: Option<&Transcript>) -> Option<Millis> {
    let known = transcript?;
    known.messages.iter().rev().find_map(|message| match &message.body {
        MessageBody::Assistant(assistant) => assistant.content.iter().rev().find_map(|part| match part {
            Part::Tool(tool) if tool.state.is_live() => {
                let started = tool.time.ran.unwrap_or(tool.time.created);
                (started > 0.0).then_some(started)
            }
            _ => None,
        }),
        // A shell command the user ran in the session is a running tool too:
        // it gets the same ten minutes before it counts as quiet.
        MessageBody::Shell { status, .. } if status == "running" => {
            let started = message.time.created;
            (started > 0.0).then_some(started)
        }
        _ => None,
    })
}

/// The quiet reading for one agent in the store. `needs_you` is the caller's
/// own check for a permission or form waiting on this session.
pub fn quiet_for(session: &Session, transcript: Option<&Transcript>, needs_you: bool, now: Millis) -> Option<Quiet> {
    let tool_started = running_tool_started(transcript);
    quiet(session.run, needs_you, session.last_activity, tool_started, now)
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;
    use crate::model::{Assistant, Id, Message, MessageTime, PartTime, SessionInfo, SessionTime, ToolPart, ToolState};

    const BASE: Millis = 1_000_000.0;
    const MINUTE: Millis = 60_000.0;

    fn session(run: RunState, last_activity: Millis) -> Session {
        Session {
            info: SessionInfo {
                id: Id::from("ses_quiet"),
                parent: None,
                project: "proj_test".to_owned(),
                agent: Some("coder".to_owned()),
                model: None,
                cost: 0.0,
                tokens: Default::default(),
                outcome: None,
                time: SessionTime { created: BASE, updated: last_activity, ..Default::default() },
                title: None,
                metadata: Default::default(),
                revert: None,
                location: Default::default(),
            },
            run,
            last_activity,
        }
    }

    fn transcript_with_tool(started: Millis, live: bool) -> Transcript {
        let state = if live {
            ToolState::Running { input: json!({"command": "cargo test"}), metadata: json!(null) }
        } else {
            ToolState::Completed { input: json!({"command": "cargo test"}), content: Vec::new(), metadata: json!(null) }
        };
        let mut known = Transcript::default();
        known.messages.push(Message {
            id: Id::from("msg_quiet"),
            time: MessageTime { created: started, ..Default::default() },
            body: MessageBody::Assistant(Assistant {
                content: vec![Part::Tool(Box::new(ToolPart {
                    id: "call_quiet".to_owned(),
                    name: "shell".to_owned(),
                    state,
                    time: PartTime { created: started, ran: Some(started), completed: None },
                }))],
                ..Default::default()
            }),
        });
        known
    }

    #[test]
    fn quiet_after_three_minutes_without_output() {
        assert_eq!(quiet(RunState::Thinking, false, BASE, None, BASE + 3.0 * MINUTE), None);
        let found = quiet(RunState::Thinking, false, BASE, None, BASE + 4.0 * MINUTE).expect("quiet");
        assert_eq!(found.text, "Quiet for 4 min");
        assert_eq!(found.minutes, 4);
        assert!(!found.running_tool);
    }

    #[test]
    fn recent_output_is_not_quiet() {
        assert_eq!(quiet(RunState::Working, false, BASE, None, BASE + 2.0 * MINUTE), None);
        assert_eq!(quiet(RunState::Working, false, BASE, None, BASE), None);
        assert_eq!(quiet(RunState::Working, false, 0.0, None, BASE), None);
    }

    #[test]
    fn waiting_for_the_user_is_never_quiet() {
        assert_eq!(quiet(RunState::Thinking, true, BASE, None, BASE + 60.0 * MINUTE), None);
        assert_eq!(quiet(RunState::Thinking, true, BASE, Some(BASE), BASE + 60.0 * MINUTE), None);
    }

    #[test]
    fn a_finished_agent_is_not_quiet() {
        assert_eq!(quiet(RunState::Idle, false, BASE, None, BASE + 60.0 * MINUTE), None);
        assert_eq!(quiet(RunState::Failed, false, BASE, None, BASE + 60.0 * MINUTE), None);
    }

    #[test]
    fn a_running_tool_counts_as_quiet_only_after_ten_minutes_without_output() {
        let started = BASE;
        let now = BASE + 12.0 * MINUTE;
        // Output two minutes ago is not ten quiet minutes, however long the tool ran.
        assert_eq!(quiet(RunState::Working, false, now - 2.0 * MINUTE, Some(started), now), None);
        assert_eq!(quiet(RunState::Working, false, now - 10.0 * MINUTE, Some(started), now), None);
        let found = quiet(RunState::Working, false, started, Some(started), now).expect("quiet");
        assert_eq!(found.text, "Running for 12 min");
        assert_eq!(found.minutes, 12);
        assert!(found.running_tool);
    }

    #[test]
    fn quiet_for_reads_the_running_tool_from_the_transcript() {
        let known = session(RunState::Working, BASE);
        let live = transcript_with_tool(BASE, true);
        let found = quiet_for(&known, Some(&live), false, BASE + 12.0 * MINUTE).expect("quiet");
        assert_eq!(found.text, "Running for 12 min");
        let done = transcript_with_tool(BASE, false);
        let found = quiet_for(&known, Some(&done), false, BASE + 4.0 * MINUTE).expect("quiet");
        assert_eq!(found.text, "Quiet for 4 min");
        assert_eq!(quiet_for(&known, None, true, BASE + 4.0 * MINUTE), None);
        assert_eq!(
            quiet_for(&known, None, false, BASE + 4.0 * MINUTE).map(|q| q.text),
            Some("Quiet for 4 min".to_owned())
        );
    }

    #[test]
    fn quiet_for_treats_a_running_shell_as_a_running_tool() {
        let known = session(RunState::Working, BASE);
        let mut shell = Transcript::default();
        shell.messages.push(Message {
            id: Id::from("msg_shell"),
            time: MessageTime { created: BASE, ..Default::default() },
            body: MessageBody::Shell {
                command: "cargo test".to_owned(),
                status: "running".to_owned(),
                exit: None,
                output: None,
                shell: "shell_quiet".to_owned(),
            },
        });
        assert_eq!(quiet_for(&known, Some(&shell), false, BASE + 4.0 * MINUTE), None);
        let found = quiet_for(&known, Some(&shell), false, BASE + 12.0 * MINUTE).expect("quiet");
        assert_eq!(found.text, "Running for 12 min");
    }
}
