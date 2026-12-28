//! What happened while the user was away, and what may be answered without them.

pub mod report;
pub mod rules;

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::model::{Id, MessageBody, Millis, Part, ToolPart, ToolState};
use crate::store::Store;

/// Longer than anyone needs, short enough that the file stays small.
const KEPT: usize = 400;

/// One time an agent had to wait for the user. The server keeps no record of these.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Wait {
    pub id: String,
    pub session: Id,
    /// What was asked for: a command, a file or the title of a question.
    pub what: String,
    pub question: bool,
    pub from: Millis,
    pub to: Option<Millis>,
}

/// Every wait the app saw begin or end.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Waits(pub Vec<Wait>);

impl Waits {
    /// Compares what is open now with what was known. True when something changed.
    pub fn sync(&mut self, store: &Store, now: Millis) -> bool {
        let asks = store.permissions.iter().map(|ask| {
            let what = rules::subject(ask, &rules::calls(store, ask));
            (&ask.id, &ask.session, what, false)
        });
        let forms = store.forms.iter().map(|form| (&form.id, &form.session, form.title.clone(), true));
        let open: Vec<_> = asks.chain(forms).collect();
        let mut changed = false;
        for wait in self.0.iter_mut().filter(|wait| wait.to.is_none()) {
            if !open.iter().any(|(id, ..)| **id == wait.id) {
                wait.to = Some(now);
                changed = true;
            }
        }
        for (id, session, what, question) in open {
            if self.0.iter().any(|wait| wait.id == *id && wait.to.is_none()) {
                continue;
            }
            let from = asked_at(store, session, question).unwrap_or(now).min(now);
            self.0.push(Wait { id: id.clone(), session: session.clone(), what, question, from, to: None });
            changed = true;
        }
        let extra = self.0.len().saturating_sub(KEPT);
        self.0.drain(..extra);
        changed
    }

    /// Ends what was open when the app closed: nobody saw the answer.
    pub fn close(&mut self, seen: Millis) {
        for wait in self.0.iter_mut().filter(|wait| wait.to.is_none()) {
            wait.to = Some(seen.max(wait.from));
        }
    }
}

/// When the call that is still held up began. Requests carry no time of their own.
fn asked_at(store: &Store, session: &str, question: bool) -> Option<Millis> {
    tools(store, session)
        .filter(|part| part.state.is_live() && (part.name == "question") == question)
        .last()
        .map(|part| part.time.ran.unwrap_or(part.time.created))
}

fn tools<'a>(store: &'a Store, session: &str) -> impl Iterator<Item = &'a ToolPart> {
    let messages = store.transcript(session).map(|known| known.messages.as_slice()).unwrap_or_default();
    messages
        .iter()
        .filter_map(|message| match &message.body {
            MessageBody::Assistant(assistant) => Some(assistant.content.iter()),
            _ => None,
        })
        .flatten()
        .filter_map(|part| match part {
            Part::Tool(part) => Some(part),
            _ => None,
        })
}

/// Whether a finished command or check went well. None while it runs, or when nobody can tell.
fn passed(state: &ToolState) -> Option<bool> {
    match state {
        ToolState::Error { .. } => Some(false),
        ToolState::Completed { metadata, .. } => {
            if let Some(status) = metadata.get("status").and_then(Value::as_str) {
                match status {
                    "passed" => return Some(true),
                    "failed" | "errored" => return Some(false),
                    "running" => return None,
                    _ => {}
                }
            }
            let exit = metadata.get("exit").or_else(|| metadata.get("exitCode")).and_then(Value::as_f64);
            Some(exit.is_none_or(|code| code == 0.0))
        }
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::busy;

    const NOW: Millis = 1_800_000_000_000.0;

    #[test]
    fn waits_begin_with_the_call_and_end_with_the_answer() {
        let mut store = Store::default();
        let seed = busy::seed(NOW);
        store.set_sessions(seed.sessions);
        for (id, messages) in seed.messages {
            store.set_messages(&id, messages, None);
        }
        for beat in busy::script(NOW) {
            store.apply(&beat.event);
        }
        let mut waits = Waits::default();
        assert!(waits.sync(&store, NOW + 60_000.0));
        assert!(!waits.sync(&store, NOW + 61_000.0));
        assert_eq!(waits.0.len(), 3);
        let form = waits.0.iter().find(|wait| wait.question).unwrap();
        assert!((form.from - NOW - 5_500.0).abs() < 1_000.0, "{}", form.from - NOW);
        store.permissions.clear();
        assert!(waits.sync(&store, NOW + 90_000.0));
        assert_eq!(waits.0.iter().filter(|wait| wait.to == Some(NOW + 90_000.0)).count(), 2);
        waits.close(NOW + 95_000.0);
        assert!(waits.0.iter().all(|wait| wait.to.is_some()));
    }
}
