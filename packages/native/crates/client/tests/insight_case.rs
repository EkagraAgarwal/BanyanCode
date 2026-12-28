use banyan_client::insight::case::{Case, failure, relative, touches};
use banyan_client::insight::sample;
use banyan_client::{MessageBody, ToolPart, ToolState};
use serde_json::json;

const NOW: f64 = 1_790_000_000_000.0;

fn tool(name: &str, input: serde_json::Value, metadata: serde_json::Value) -> ToolPart {
    let state = ToolState::Completed { input, content: Vec::new(), metadata };
    ToolPart { id: "call".into(), name: name.into(), state, time: Default::default() }
}

#[test]
fn a_case_holds_the_lead_and_every_agent_below_it() {
    let case = sample::finished_case(NOW);
    assert_eq!(case.records.len(), 5);
    assert_eq!(case.depth(0), 0);
    assert!((1..5).all(|ix| case.depth(ix) == 1));
    assert!(!case.is_partial());
    let calls = case.calls();
    assert!(calls.len() > 10);
    assert!(calls.windows(2).all(|pair| pair[0].tool.time.created <= pair[1].tool.time.created));
    assert!(Case::from_store(&sample::demo_store(NOW), "no such session").is_none());
}

#[test]
fn looking_back_hides_what_had_not_happened() {
    let case = sample::finished_case(NOW);
    let (from, to) = case.span().expect("the demo has messages");
    let moment = from + (to - from) * 0.4;
    let past = case.clone().at(moment);
    assert!(past.calls().len() < case.calls().len());
    for record in &past.records {
        for message in &record.messages {
            assert!(message.time.created <= moment);
            assert!(message.time.completed.is_none_or(|at| at <= moment));
            if let (MessageBody::Assistant(assistant), None) = (&message.body, message.time.completed) {
                assert!(assistant.cost.is_none());
            }
        }
        for (_, tool) in record.calls() {
            assert!(tool.time.created <= moment);
            assert!(tool.time.completed.is_none_or(|at| at <= moment));
        }
    }
    assert_eq!(case.clone().at(to + 1.0), case);
}

#[test]
fn paths_are_relative_with_forward_slashes() {
    assert_eq!(relative(r"C:\work\harbor\src\a.ts", r"c:\work\harbor"), "src/a.ts");
    assert_eq!(relative("/w/harbor-two/a.ts", "/w/harbor"), "w/harbor-two/a.ts");
    assert_eq!(relative("./src/a.ts", ""), "src/a.ts");
}

#[test]
fn edits_name_every_file_with_its_diff() {
    let files = json!({"files": [{"file": "src/a.ts", "patch": "@@ -1 +1 @@\n-a\n+b", "additions": 1, "deletions": 1}, {"file": "b.ts"}]});
    let found = touches(&tool("patch", json!({}), files), "/w");
    assert_eq!(found.iter().map(|touch| touch.path.as_str()).collect::<Vec<_>>(), ["src/a.ts", "b.ts"]);
    assert_eq!((found[0].additions, found[0].deletions), (1, 1));
    assert!(found[1].patch.is_none());

    let plain = touches(&tool("edit", json!({"path": "/w/c.ts", "oldString": "x", "newString": "y"}), json!({})), "/w");
    assert_eq!(plain[0].path, "c.ts");
    assert_eq!(plain[0].patch.as_deref(), Some("-x\n+y\n"));
}

#[test]
fn a_command_that_exits_with_an_error_failed() {
    assert_eq!(failure(&tool("shell", json!({}), json!({"exit": 0}))), None);
    assert_eq!(failure(&tool("shell", json!({}), json!({"exitCode": 2}))).as_deref(), Some("Exited with code 2"));
}

#[test]
fn past_sessions_read_like_real_ones() {
    let history = sample::history(NOW);
    assert_eq!(history.len(), 5);
    for case in &history {
        let root = case.root().expect("a lead");
        assert!(root.info.cost > 0.0 && root.info.time.updated > root.info.time.created);
        assert!(case.records.iter().all(|record| !record.messages.is_empty()), "{}", root.title());
        for call in case.calls() {
            if ["edit", "write"].contains(&call.tool.name.as_str()) {
                let touch = &touches(call.tool, &root.info.location.directory)[0];
                assert!(touch.additions > 0 && touch.patch.as_deref().is_some_and(|patch| patch.starts_with("@@")));
            }
        }
    }
    assert_eq!(history[0].records.len(), 4);
}
