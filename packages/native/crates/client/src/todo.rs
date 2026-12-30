//! The to-do list from the last completed todowrite tool call.

use serde_json::Value;

use crate::model::{Message, MessageBody, Part, ToolState};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TodoStatus {
    Pending,
    InProgress,
    Completed,
    Cancelled,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Todo {
    pub content: String,
    pub status: TodoStatus,
    /// The plan step it carries out.
    pub section: Option<String>,
}

/// The list is the last completed todowrite call before an optional revert point.
pub fn session_todos(messages: &[Message], revert: Option<&str>) -> Vec<Todo> {
    let boundary = revert
        .filter(|id| !id.is_empty())
        .and_then(|id| messages.iter().position(|message| message.id.as_ref() == id))
        .unwrap_or(messages.len());
    for message in messages[..boundary].iter().rev() {
        let MessageBody::Assistant(assistant) = &message.body else { continue };
        for part in assistant.content.iter().rev() {
            let Part::Tool(tool) = part else { continue };
            if tool.name != "todowrite" {
                continue;
            }
            let ToolState::Completed { input, .. } = &tool.state else { continue };
            return parse_todos(input);
        }
    }
    Vec::new()
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TodoProgress {
    pub done: usize,
    pub total: usize,
    /// The item being worked on, or the next waiting one.
    pub current: Option<usize>,
}

pub fn progress(todos: &[Todo]) -> TodoProgress {
    let waiting = todos.iter().position(|todo| todo.status == TodoStatus::Pending);
    TodoProgress {
        done: todos.iter().filter(|todo| todo.status == TodoStatus::Completed).count(),
        total: todos.len(),
        current: todos.iter().position(|todo| todo.status == TodoStatus::InProgress).or(waiting),
    }
}

/// Reads the tool input leniently. Items without text or with an unknown status are skipped.
pub fn parse_todos(input: &Value) -> Vec<Todo> {
    let Some(items) = input.get("todos").and_then(Value::as_array) else {
        return Vec::new();
    };
    items
        .iter()
        .filter_map(|item| {
            let content = item.get("content").and_then(Value::as_str)?;
            if content.is_empty() {
                return None;
            }
            let status = match item.get("status").and_then(Value::as_str) {
                Some("in_progress") => TodoStatus::InProgress,
                Some("completed") => TodoStatus::Completed,
                Some("cancelled") => TodoStatus::Cancelled,
                _ => TodoStatus::Pending,
            };
            let section = item.get("section").and_then(Value::as_str).map(str::to_owned);
            Some(Todo { content: content.to_owned(), status, section })
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn message(id: &str, parts: Vec<Part>) -> Message {
        Message {
            id: id.into(),
            time: Default::default(),
            body: MessageBody::Assistant(crate::model::Assistant { content: parts, ..Default::default() }),
        }
    }

    fn todowrite(state: ToolState) -> Part {
        Part::Tool(Box::new(crate::model::ToolPart {
            id: "tool".into(),
            name: "todowrite".into(),
            state,
            time: Default::default(),
        }))
    }

    fn completed(todos: Value) -> ToolState {
        ToolState::Completed { input: json!({ "todos": todos }), content: Vec::new(), metadata: Value::Null }
    }

    #[test]
    fn takes_items_and_marks_unknown_statuses_pending() {
        let todos = parse_todos(&json!({
            "todos": [
                { "content": "one", "status": "completed" },
                { "content": "two", "status": "in_progress" },
                { "content": "three", "status": "cancelled" },
                { "content": "four", "status": "something else" },
                { "content": "", "status": "pending" },
                { "content": "  ", "status": "pending" },
                { "status": "pending" },
                "not an object",
            ]
        }));
        assert_eq!(
            todos,
            vec![
                Todo { content: "one".into(), status: TodoStatus::Completed, section: None },
                Todo { content: "two".into(), status: TodoStatus::InProgress, section: None },
                Todo { content: "three".into(), status: TodoStatus::Cancelled, section: None },
                Todo { content: "four".into(), status: TodoStatus::Pending, section: None },
                Todo { content: "  ".into(), status: TodoStatus::Pending, section: None },
            ]
        );
        assert!(parse_todos(&json!(null)).is_empty());
        assert!(parse_todos(&json!({ "todos": "nope" })).is_empty());
        assert!(parse_todos(&json!({})).is_empty());
    }

    #[test]
    fn progress_picks_the_working_item_else_the_next_waiting_one() {
        let item = |content: &str, status| Todo { content: content.into(), status, section: None };
        let todos = vec![
            item("one", TodoStatus::Completed),
            item("two", TodoStatus::Pending),
            item("three", TodoStatus::Cancelled),
        ];
        let summary = progress(&todos);
        assert_eq!((summary.done, summary.total, summary.current), (1, 3, Some(1)));
        let mut working = todos.clone();
        working[1].status = TodoStatus::InProgress;
        assert_eq!(progress(&working).current, Some(1));
        working[1].status = TodoStatus::Completed;
        assert_eq!(progress(&working).current, None);
        working[2].status = TodoStatus::InProgress;
        assert_eq!(progress(&working).current, Some(2));
        assert_eq!(progress(&[]).current, None);
        assert_eq!(progress(&[]).total, 0);
    }

    #[test]
    fn uses_the_last_completed_todowrite() {
        let messages = vec![
            message("a", vec![todowrite(completed(json!([{ "content": "old", "status": "pending" }])))]),
            message(
                "b",
                vec![todowrite(ToolState::Error {
                    input: json!({ "todos": [{ "content": "broken", "status": "pending" }] }),
                    error: Default::default(),
                    content: Vec::new(),
                    metadata: Value::Null,
                })],
            ),
            message("c", vec![todowrite(completed(json!([{ "content": "new", "status": "in_progress" }])))]),
        ];
        assert_eq!(
            session_todos(&messages, None),
            vec![Todo { content: "new".into(), status: TodoStatus::InProgress, section: None }]
        );
        // Reverting to the latest message hides that message, and a failed call is skipped.
        assert_eq!(
            session_todos(&messages, Some("c")),
            vec![Todo { content: "old".into(), status: TodoStatus::Pending, section: None }]
        );
        assert_eq!(
            session_todos(&messages, Some("b")),
            vec![Todo { content: "old".into(), status: TodoStatus::Pending, section: None }]
        );
        // An unknown revert id leaves the whole history in place.
        assert_eq!(
            session_todos(&messages, Some("missing")),
            vec![Todo { content: "new".into(), status: TodoStatus::InProgress, section: None }]
        );
        assert_eq!(
            session_todos(&messages, Some("")),
            vec![Todo { content: "new".into(), status: TodoStatus::InProgress, section: None }]
        );
    }
}
