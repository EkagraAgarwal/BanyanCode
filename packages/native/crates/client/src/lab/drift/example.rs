//! A small made-up session that leaves its course, to show what the compass draws. Always labelled as an example.

use serde_json::{Value, json};

use crate::model::*;
use crate::store::Store;

pub const EXAMPLE: &str = "ses_drift_example";

const ASK: &str = "Fix the date picker in src/components/date-picker.tsx. It is cut off on phones, and the last week is \
    hidden in Safari. Do not touch src/api.";

pub fn example(now: Millis) -> Store {
    let mut store = Store::default();
    let start = now - 6.0 * 60_000.0;
    let session: Id = EXAMPLE.into();
    let info = SessionInfo {
        id: session.clone(),
        parent: None,
        project: String::new(),
        agent: None,
        model: None,
        cost: 0.0,
        tokens: Tokens::default(),
        outcome: None,
        time: SessionTime { created: start, updated: now, ..Default::default() },
        title: Some("Example: fix the date picker".into()),
        metadata: Default::default(),
        revert: None,
        location: Location { directory: "/work/example".into() },
    };
    let read = |path: &str, output: &str| ("read", json!({ "path": path }), output.to_owned());
    let edit = |path: &str| ("edit", json!({ "path": path, "oldString": "#888", "newString": "#777" }), String::new());
    let calls: Vec<(&str, Value, String)> = vec![
        read(
            "src/components/date-picker.tsx",
            "import { usePopover } from \"../hooks/use-popover\";\nimport { colors } from \"../theme/theme\";",
        ),
        (
            "grep",
            json!({ "pattern": "usePopover", "path": "src" }),
            "src/hooks/use-popover.ts:4\nsrc/components/date-picker.tsx:1\nsrc/components/select.tsx:2".into(),
        ),
        read("src/hooks/use-popover.ts", "export function usePopover() {}"),
        (
            "edit",
            json!({ "path": "src/components/date-picker.tsx", "oldString": "width: 340", "newString": "width: \"min(340px, 100vw)\" // phones cut it off" }),
            String::new(),
        ),
        read("src/theme/theme.ts", "import { grey } from \"./palette/grey\";"),
        (
            "grep",
            json!({ "pattern": "#888", "path": "src/styles" }),
            "src/styles/colors/buttons.ts:3\nsrc/styles/colors/menus.ts:8".into(),
        ),
        edit("src/styles/colors/buttons.ts"),
        edit("src/styles/colors/menus.ts"),
        edit("src/styles/colors/tables.ts"),
        edit("src/styles/colors/badges.ts"),
        ("shell", json!({ "command": "bun run typecheck" }), "Done in 4.1s".into()),
        edit("src/styles/colors/charts.ts"),
        edit("src/styles/colors/forms.ts"),
        read("src/api/preferences.ts", "export async function savePreferences() {}"),
        edit("src/api/preferences.ts"),
    ];
    let mut messages = vec![Message {
        id: "msg_example_ask".into(),
        time: MessageTime { created: start, ..Default::default() },
        body: MessageBody::User { text: ASK.into(), files: Vec::new() },
    }];
    messages.extend(calls.into_iter().enumerate().map(|(ix, (name, input, output))| {
        let at = start + (ix as f64 + 1.0) * 20_000.0;
        let time = PartTime { created: at, ran: Some(at), completed: Some(at + 2_000.0) };
        let content = vec![ToolContent::Text { text: output }];
        let state = ToolState::Completed { input, content, metadata: Value::Null };
        let tool = ToolPart { id: format!("call_example_{ix}"), name: name.into(), state, time };
        let body = Assistant { content: vec![Part::Tool(tool)], cost: Some(0.024), ..Default::default() };
        Message {
            id: format!("msg_example_{ix}").into(),
            time: MessageTime { created: at, streamed: Some(at), completed: Some(at + 2_000.0) },
            body: MessageBody::Assistant(body),
        }
    }));
    store.put_session(info);
    store.set_messages(&session, messages, None);
    store
}
