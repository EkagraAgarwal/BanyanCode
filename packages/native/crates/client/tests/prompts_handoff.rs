//! What a brief for a new session takes from the log of an old one.

use banyan_client::Id;
use banyan_client::demo;
use banyan_client::model::{Message, ModelInfo, SessionInfo};
use banyan_client::prompts::handoff::*;
use banyan_client::store::{RunState, Store};
use serde_json::{Value, json};

fn session(id: &str, parent: Option<&str>, title: &str) -> SessionInfo {
    serde_json::from_value(json!({
        "id": id, "parentID": parent, "title": title, "location": { "directory": r"C:\work\harbor" }
    }))
    .unwrap()
}

fn messages(values: Vec<Value>) -> Vec<Message> {
    values
        .into_iter()
        .enumerate()
        .map(|(ix, mut value)| {
            value["id"] = json!(format!("msg_{ix}"));
            if value["time"].is_null() {
                value["time"] = json!({ "created": ix });
            }
            serde_json::from_value(value).unwrap()
        })
        .collect()
}

fn user(text: &str) -> Value {
    json!({ "type": "user", "text": text })
}

fn says(text: &str) -> Value {
    json!({ "type": "assistant", "content": [{ "type": "text", "text": text }] })
}

fn tool(at: u32, name: &str, state: Value) -> Value {
    json!({ "type": "assistant", "content": [
        { "type": "tool", "id": format!("call_{at}"), "name": name, "state": state, "time": { "created": at, "completed": at } }
    ] })
}

fn ran(at: u32, command: &str, exit: i64, output: &str) -> Value {
    tool(at, "shell", json!({
        "status": "completed", "input": { "command": command }, "metadata": { "exit": exit },
        "content": [{ "type": "text", "text": output }]
    }))
}

fn store(log: Vec<Value>) -> (Store, Id) {
    let mut store = Store::default();
    let id: Id = "ses_a".into();
    store.put_session(session("ses_a", None, "Passkeys"));
    store.set_messages(&id, messages(log), None);
    (store, id)
}

fn part(brief: &Brief, part: Part) -> Vec<&str> {
    let section = brief.sections.iter().find(|section| section.part == part);
    section.map(|section| section.entries.iter().map(|entry| entry.text.as_str()).collect()).unwrap_or_default()
}

fn read(log: Vec<Value>) -> Brief {
    let (store, id) = store(log);
    collect(&store, &id, Some("main"))
}

#[test]
fn prompts_come_in_order_and_long_ones_are_cut() {
    let long = format!("start {} end", "ü word ".repeat(400));
    let brief = read(vec![user("First"), says("ok"), user(&long), user("First"), user("  ")]);
    let asked = part(&brief, Part::Asked);
    assert_eq!(asked.len(), 2);
    assert!(asked[0].starts_with("start ü") && asked[0].ends_with(" end") && asked[0].contains("[... shortened ...]"));
    assert_eq!(asked[1], "First");
}

#[test]
fn counts_edits_by_file_and_from_the_project_folder() {
    let brief = read(vec![
        tool(1, "edit", json!({ "status": "completed", "input": { "path": r"C:\work\harbor\src\a.ts" },
            "metadata": { "files": [{ "file": r"C:\work\harbor\src\a.ts", "additions": 5, "deletions": 1 }] } })),
        tool(2, "edit", json!({ "status": "completed", "input": { "filePath": "C:/work/harbor/src/a.ts" },
            "metadata": { "additions": 2, "deletions": 0 } })),
        tool(3, "patch", json!({ "status": "completed", "input": {
            "patchText": "*** Begin Patch\n*** Add File: docs/ü.md\n+x\n*** End Patch" } })),
        tool(4, "write", json!({ "status": "running", "input": { "path": "src/later.ts" } })),
    ]);
    assert_eq!(
        part(&brief, Part::Done),
        ["`src/a.ts`: edited 2 times, 7 lines added and 1 removed", "`docs/ü.md`: edited once"]
    );
}

#[test]
fn only_the_last_result_of_a_command_counts() {
    let brief = read(vec![
        ran(1, "bun test", 1, "3 pass\n1 fail\n"),
        ran(2, "bun  test", 0, "4 pass\n0 fail"),
        ran(3, "bun lint", 0, ""),
        ran(4, "bun lint", 2, "checking\nerror: unused name\nbye"),
        ran(5, "ls -la && cat a.txt", 0, ""),
        ran(6, "git status", 0, ""),
        ran(7, "cd api && cargo test", 101, ""),
        tool(8, "shell", json!({ "status": "completed", "input": { "command": "bun dev" }, "metadata": { "status": "running" } })),
    ]);
    assert_eq!(part(&brief, Part::Done), ["Passed: `bun test`"]);
    assert_eq!(
        part(&brief, Part::Failing),
        ["`bun lint`: error: unused name", "`cd api && cargo test`: it ended with code 101"]
    );
}

#[test]
fn an_edit_that_worked_later_is_not_failing() {
    let failed = |at, path: &str| {
        tool(at, "edit", json!({ "status": "error", "input": { "path": path }, "error": { "message": "no match\nmore" } }))
    };
    let brief = read(vec![
        failed(1, "a.ts"),
        failed(2, "b.ts"),
        tool(3, "edit", json!({ "status": "completed", "input": { "path": "a.ts" } })),
    ]);
    assert_eq!(part(&brief, Part::Failing), ["An edit of `b.ts` failed: no match"]);
}

#[test]
fn finds_sentences_that_choose() {
    assert!(decides("We will use one table instead of two.", false));
    assert!(decides("Do not touch the billing code.", true));
    assert!(decides("I kept the old route on purpose.", false));
    assert!(decides("Please keep the change small.", true));
    assert!(!decides("I don't know why it fails.", true));
    assert!(!decides("Should we use Redis instead of a table?", false));
    assert!(!decides("The tests pass now.", false));
}

#[test]
fn sentences_leave_out_code_tables_and_headings() {
    let text = "# Do not list\n- Use `a.b. c` here. Then stop, e.g. now.\n```\nnever run this\n```\n| never | that |\n2. Second one";
    assert_eq!(sentences(text), ["Use `a.b. c` here.", "Then stop, e.g. now.", "Second one"]);
}

#[test]
fn a_question_is_open_until_a_prompt_follows() {
    let asks = "Both work. Should I use Redis?";
    assert_eq!(part(&read(vec![user("Go"), says(asks)]), Part::Open), ["The agent asked: Should I use Redis?"]);
    assert!(part(&read(vec![says(asks), user("Yes")]), Part::Open).is_empty());
}

#[test]
fn unfinished_steps_come_from_the_last_list() {
    let todos = |list: Value| tool(1, "todowrite", json!({ "status": "completed", "input": { "todos": list } }));
    let brief = read(vec![
        todos(json!([{ "content": "Old", "status": "pending" }])),
        todos(json!([
            { "content": "Routes", "status": "completed" },
            { "content": "Sheet", "status": "in_progress" },
            { "content": "Docs", "status": "pending" }
        ])),
        says("- [x] one\n- [ ] two\n\n// TODO: rename it"),
    ]);
    assert_eq!(part(&brief, Part::Open), ["two", "TODO: rename it", "Sheet (started)", "Docs"]);
}

#[test]
fn answers_to_questions_are_decisions() {
    let text = "User has answered your questions: \"Which store?\"=\"SQLite\". You can now continue with the user's answers in mind.";
    let brief = read(vec![tool(1, "question", json!({ "status": "completed", "content": [{ "type": "text", "text": text }] }))]);
    assert_eq!(part(&brief, Part::Decided), ["The user answered: \"Which store?\" with \"SQLite\""]);
}

#[test]
fn a_summary_stands_for_what_came_before() {
    let brief = read(vec![
        user("Old ask"),
        json!({ "type": "compaction", "status": "completed", "summary": "We added routes.\n\n## Next\nThe sheet." }),
        user("New ask"),
    ]);
    assert_eq!(part(&brief, Part::Summary), ["We added routes.\n\n## Next\nThe sheet."]);
    let asked = &brief.sections[1];
    assert_eq!(asked.entries.iter().map(|entry| entry.on).collect::<Vec<_>>(), [false, true]);
    assert!(!brief.text("").contains("Old ask"));
}

#[test]
fn a_running_summary_is_not_used() {
    let brief = read(vec![user("Ask"), json!({ "type": "compaction", "status": "running", "summary": "We ad" })]);
    assert!(part(&brief, Part::Summary).is_empty());
    assert!(brief.text("").contains("1. Ask"));
}

#[test]
fn undone_messages_are_left_out() {
    let (mut store, id) = store(vec![user("Kept"), user("Undone")]);
    let mut info = store.session(&id).unwrap().info.clone();
    info.revert = serde_json::from_value(json!({ "messageID": "msg_1" })).unwrap();
    store.put_session(info);
    assert_eq!(part(&collect(&store, &id, None), Part::Asked), ["Kept"]);
}

#[test]
fn subagents_count_too() {
    let (mut store, id) = store(vec![user("Go")]);
    let child: Id = "ses_b".into();
    store.put_session(session("ses_b", Some("ses_a"), "Find readers"));
    store.set_messages(&child, messages(vec![ran(1, "make", 0, ""), says("Three readers.")]), None);
    store.put_session(session("ses_c", Some("ses_a"), "Broken one"));
    store.sessions.get_mut("ses_c").unwrap().run = RunState::Failed;
    let brief = collect(&store, &id, None);
    assert_eq!(part(&brief, Part::Done), ["Passed: `make`"]);
    assert_eq!(part(&brief, Part::Found), ["Find readers: Three readers."]);
    assert_eq!(
        part(&brief, Part::Failing),
        ["The subagent \"Broken one\" stopped with an error: no reason was given"]
    );
}

#[test]
fn writes_only_what_is_ticked() {
    let mut brief = read(vec![user("One\ntwo"), user("Three")]);
    brief.sections[0].entries[1].on = false;
    assert_eq!(
        brief.text(" Finish it. "),
        "This carries on from the session \"Passkeys\". The notes below come from its log, so check the files before you \
         rely on them.\n\n## What was asked\n\n1. One\n   two\n\n## Where things are\n\n- Folder: C:\\work\\harbor\n\
         - Branch: main\n- Earlier session: \"Passkeys\"\n\n## Do this next\n\nFinish it."
    );
    for entry in brief.sections.iter_mut().flat_map(|section| &mut section.entries) {
        entry.on = false;
    }
    assert_eq!(brief.text(""), "");
}

#[test]
fn nothing_open_gives_an_empty_brief() {
    assert_eq!(collect(&Store::default(), &"none".into(), None), Brief::default());
    assert_eq!(Brief::default().text(""), "");
}

#[test]
fn says_how_much_the_session_holds() {
    let (mut store, id) = store(vec![json!({
        "type": "assistant", "model": { "id": "m", "providerID": "p" }, "tokens": { "input": 30000, "output": 1000 }
    })]);
    assert_eq!(held(&store, &id), None);
    let model: ModelInfo = serde_json::from_value(json!({ "id": "m", "providerID": "p", "limit": { "context": 100000 } })).unwrap();
    store.models.push(model);
    assert_eq!(held(&store, &id), Some((31_000, 100_000)));
}

#[test]
fn the_demo_gives_a_full_brief() {
    let seed = demo::seed(1e12);
    let mut store = Store::default();
    store.set_sessions(seed.sessions.clone());
    for (id, messages) in &seed.messages {
        store.set_messages(id, messages.clone(), None);
    }
    let brief = collect(&store, &seed.active, None);
    assert_eq!(part(&brief, Part::Asked).len(), 1);
    assert_eq!(part(&brief, Part::Done), ["Passed: `bun test src/auth/session.test.ts`"]);
    assert!(part(&brief, Part::Decided).iter().any(|text| text.starts_with("Please keep the change small")));
    assert!(part(&brief, Part::Found)[0].starts_with("Find every place that reads the session cookie"));
}
