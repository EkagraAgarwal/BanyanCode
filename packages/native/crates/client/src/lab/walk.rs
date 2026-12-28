//! The path one agent took through the files: a stop for every file it read or changed, in order.

use serde_json::{Value, json};

use crate::model::{Id, MessageBody, Millis, Part, PartTime, ToolKind, ToolPart, ToolState};
use crate::store::Store;

/// One visit to one file.
#[derive(Clone, Copy, Debug)]
pub struct Stop<'a> {
    pub tool: &'a ToolPart,
    /// As the agent wrote it.
    pub path: &'a str,
    /// `Read` or `Edit`.
    pub kind: ToolKind,
    pub at: Millis,
    /// Searches, commands and other steps since the stop before, which name no file to walk to.
    pub between: u32,
}

/// What an agent did up to `moment`, oldest first.
pub fn stops<'a>(store: &'a Store, session: &Id, moment: Option<Millis>) -> Vec<Stop<'a>> {
    let messages = store.transcript(session).into_iter().flat_map(|transcript| &transcript.messages);
    let tools = messages
        .filter_map(|message| match &message.body {
            MessageBody::Assistant(assistant) => Some(&assistant.content),
            _ => None,
        })
        .flatten()
        .filter_map(|part| if let Part::Tool(tool) = part { Some(tool) } else { None });
    walked(tools, moment)
}

/// The same for steps that stand in no transcript.
pub fn walked<'a>(tools: impl IntoIterator<Item = &'a ToolPart>, moment: Option<Millis>) -> Vec<Stop<'a>> {
    let mut tools: Vec<&ToolPart> =
        tools.into_iter().filter(|tool| moment.is_none_or(|moment| tool.time.created <= moment)).collect();
    tools.sort_by(|a, b| a.time.created.total_cmp(&b.time.created));
    let mut stops = Vec::new();
    let mut between = 0;
    for tool in tools {
        let kind = ToolKind::of(&tool.name);
        let paths = if matches!(kind, ToolKind::Read | ToolKind::Edit) { paths(tool) } else { Vec::new() };
        if paths.is_empty() {
            between += 1;
        }
        for path in paths {
            stops.push(Stop { tool, path, kind, at: tool.time.created, between: std::mem::take(&mut between) });
        }
    }
    stops
}

/// Every file a call works on. A patch names several, and only in what it reports back.
pub fn paths(tool: &ToolPart) -> Vec<&str> {
    let input = tool.state.input();
    let named = input.and_then(|input| {
        ["path", "filePath", "file_path", "file"].iter().find_map(|key| input.get(*key)?.as_str()).map(str::trim)
    });
    if let Some(path) = named.filter(|path| !path.is_empty()) {
        return vec![path];
    }
    let files = [tool.state.metadata(), input].into_iter().flatten().find_map(|value| value.get("files")?.as_array());
    let name = |file| Value::as_str(file).or_else(|| file.get("file")?.as_str());
    files.into_iter().flatten().filter_map(name).filter(|path| !path.is_empty()).collect()
}

/// The demo agents touch only a few files each, so the demo adds one longer walk: an example of an agent
/// that tightened how sign-in ends a session, finished just before `now`.
pub fn demo(now: Millis) -> Vec<ToolPart> {
    const STEPS: [(&str, &str); 22] = [
        ("grep", "revokeSession"),
        ("read", "src/auth/session.ts"),
        ("read", "src/http/middleware.ts"),
        ("read", "src/http/router.ts"),
        ("read", "src/users/user-repository.ts"),
        ("grep", "lastSeenAt"),
        ("read", "src/db/schema.ts"),
        ("edit", "src/db/schema.ts"),
        ("read", "src/auth/password-login.ts"),
        ("edit", "src/auth/session.ts"),
        ("edit", "src/auth/password-login.ts"),
        ("bash", "bun test src/auth"),
        ("read", "src/lib/errors.ts"),
        ("edit", "src/lib/errors.ts"),
        ("edit", "src/http/middleware.ts"),
        ("read", "src/mail/templates.ts"),
        ("edit", "src/mail/templates.ts"),
        ("read", "src/bookings/booking-service.ts"),
        ("read", "src/payments/stripe-webhooks.ts"),
        ("edit", "src/bookings/booking-service.ts"),
        ("bash", "bun typecheck"),
        ("edit", "src/auth/session.ts"),
    ];
    let part = |(ix, (name, target)): (usize, &(&str, &str))| {
        let key = match *name {
            "bash" => "command",
            "grep" => "pattern",
            _ => "path",
        };
        let created = now - (STEPS.len() - ix) as f64 * 95_000.0;
        ToolPart {
            id: format!("call_demo_walk_{ix}"),
            name: (*name).to_owned(),
            state: ToolState::Completed { input: json!({ key: target }), content: Vec::new(), metadata: Value::Null },
            time: PartTime { created, ran: Some(created), completed: Some(created + 20_000.0) },
        }
    };
    STEPS.iter().enumerate().map(part).collect()
}

#[cfg(test)]
mod tests {

    use super::*;
    use crate::model::Message;

    fn tool(id: &str, name: &str, at: Millis, input: Value, metadata: Value) -> Value {
        let state = ToolState::Completed { input, content: Vec::new(), metadata };
        let time = PartTime { created: at, ..Default::default() };
        let tool = Part::Tool(ToolPart { id: id.into(), name: name.into(), state, time });
        serde_json::to_value(tool).expect("a part")
    }

    fn store(tools: Vec<Value>) -> (Store, Id) {
        let id: Id = "ses".into();
        let message: Message =
            serde_json::from_value(json!({"id": "msg", "type": "assistant", "content": tools})).expect("a message");
        let mut store = Store::default();
        store.set_messages(&id, vec![message], None);
        (store, id)
    }

    #[test]
    fn stops_come_in_order_with_what_happened_between_them() {
        let (store, id) = store(vec![
            tool("2", "edit", 20.0, json!({"path": "src/b.ts"}), Value::Null),
            tool("1", "read", 10.0, json!({"filePath": "src/a.ts"}), Value::Null),
            tool("3", "bash", 12.0, json!({"command": "ls"}), Value::Null),
            tool("4", "grep", 13.0, json!({"pattern": "x", "path": "src"}), Value::Null),
        ]);
        let all = stops(&store, &id, None);
        let seen: Vec<_> = all.iter().map(|stop| (stop.path, stop.kind, stop.between)).collect();
        assert_eq!(seen, [("src/a.ts", ToolKind::Read, 0), ("src/b.ts", ToolKind::Edit, 2)]);
        assert_eq!(stops(&store, &id, Some(15.0)).len(), 1);
        assert!(stops(&store, &"other".into(), None).is_empty());
    }

    #[test]
    fn a_patch_stops_at_every_file_it_changed() {
        let files = json!({"files": [{"file": "a.ts", "patch": ""}, {"file": "b.ts", "patch": ""}]});
        let (store, id) = store(vec![tool("1", "patch", 1.0, json!({"patchText": "*** Begin"}), files)]);
        assert_eq!(stops(&store, &id, None).iter().map(|stop| stop.path).collect::<Vec<_>>(), ["a.ts", "b.ts"]);
    }

    #[test]
    fn the_example_walk_only_visits_files_of_the_demo_project() {
        let files = crate::demo::seed(0.0).files;
        let tools = demo(0.0);
        let stops = walked(&tools, None);
        assert_eq!(stops.len(), 18);
        let missing: Vec<_> = stops.iter().filter(|stop| !files.iter().any(|file| file.path == stop.path)).collect();
        assert!(missing.is_empty(), "{missing:?}");
    }
}
