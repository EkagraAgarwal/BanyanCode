//! Which agent read or changed which file, and when, from the transcripts.

use serde_json::Value;

use crate::model::{Id, MessageBody, Millis, Part, ToolKind, ToolPart};
use crate::store::Store;

#[derive(Clone, Debug, PartialEq)]
pub struct Touch {
    pub session: Id,
    pub call: String,
    /// As the agent wrote it: relative or absolute, with either separator.
    pub path: String,
    /// `Read` or `Edit`.
    pub kind: ToolKind,
    pub at: Millis,
    pub ended: Option<Millis>,
}

/// Reads and edits of these sessions up to `moment`, oldest first. Searches and commands name no file.
pub fn touches<'a>(store: &Store, sessions: impl IntoIterator<Item = &'a Id>, moment: Option<Millis>) -> Vec<Touch> {
    let mut touches = Vec::new();
    for id in sessions {
        let Some(transcript) = store.transcript(id) else { continue };
        for message in &transcript.messages {
            let MessageBody::Assistant(assistant) = &message.body else { continue };
            for part in &assistant.content {
                let Part::Tool(tool) = part else { continue };
                let kind = ToolKind::of(&tool.name);
                let shown = moment.is_none_or(|moment| tool.time.created <= moment);
                if !shown || !matches!(kind, ToolKind::Read | ToolKind::Edit) {
                    continue;
                }
                let Some(path) = file(tool) else { continue };
                touches.push(Touch {
                    session: id.clone(),
                    call: tool.id.clone(),
                    path,
                    kind,
                    at: tool.time.created,
                    ended: tool.time.completed.filter(|done| moment.is_none_or(|moment| *done <= moment)),
                });
            }
        }
    }
    touches.sort_by(|a, b| a.at.total_cmp(&b.at));
    touches
}

/// The file a tool call works on, from its input or its metadata.
pub fn file(tool: &ToolPart) -> Option<String> {
    let clean = |text: &str| {
        let line = text.trim().lines().next().unwrap_or_default();
        (!line.is_empty()).then(|| line.to_owned())
    };
    let named = |value: &Value| {
        ["path", "filePath", "file_path", "file"]
            .iter()
            .find_map(|key| clean(value.get(*key)?.as_str()?))
            .or_else(|| clean(value.get("files")?.as_array()?.first()?.as_str()?))
    };
    [tool.state.input(), tool.state.metadata()].into_iter().flatten().find_map(named)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn demo_touches_come_in_order_and_stop_at_the_moment() {
        let seed = crate::demo::seed(1_000_000_000.0);
        let mut store = Store::default();
        store.set_sessions(seed.sessions.clone());
        for (id, messages) in &seed.messages {
            store.set_messages(id, messages.clone(), None);
        }
        let ids: Vec<Id> = seed.messages.iter().map(|(id, _)| id.clone()).collect();
        let all = touches(&store, &ids, None);
        assert!(all.len() > 3);
        assert!(all.windows(2).all(|pair| pair[0].at <= pair[1].at));
        let middle = all[all.len() / 2].at;
        let some = touches(&store, &ids, Some(middle));
        assert!(some.len() < all.len() || all.last().is_some_and(|last| last.at == middle));
        assert!(some.iter().all(|touch| touch.at <= middle && touch.ended.is_none_or(|ended| ended <= middle)));
    }
}
