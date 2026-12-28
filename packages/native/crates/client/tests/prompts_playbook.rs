//! Playbooks: headings as steps, blanks across steps, and the server's queue.

use banyan_client::model::{InboxItem, Message};
use banyan_client::prompts::Folders;
use banyan_client::prompts::playbook::*;
use serde_json::json;

#[test]
fn every_second_level_heading_is_a_step() {
    let text = "---\r\nname: 'My ''own'''\r\ntags: x\r\n---\r\nA note.\r\n\r\n## Plan ##\r\nThink.\r\n\r\n### Detail\r\nMore.\r\n##\r\n## Run tests\r\n";
    let book = Playbook::parse(text, "file");
    assert_eq!(book.name, "My 'own'");
    assert_eq!(book.intro, "A note.");
    assert_eq!(book.outline(), "Plan, Step 2, Run tests");
    assert_eq!(book.steps[0].prompt(), "Think.\n\n### Detail\nMore.");
    assert_eq!(book.steps[2].prompt(), "Run tests");
    assert_eq!(Playbook::parse(&book.write(), "other"), book);
}

#[test]
fn headings_in_code_and_other_levels_are_text() {
    let book =
        Playbook::parse("## One\n```md\n## not a step\n~~~\n```\n##also not\n# nor this\n## Two\n~~~\n## code", "x");
    assert_eq!(book.outline(), "One, Two");
    assert!(book.steps[0].body.contains("## not a step"));
    assert!(book.steps[1].body.ends_with("## code"));
}

#[test]
fn text_without_steps_is_only_a_note() {
    let book = Playbook::parse("Just words\n---\nand more", "plain");
    assert_eq!((book.name.as_str(), book.steps.len()), ("plain", 0));
    assert_eq!(Playbook::parse("", "none").steps_text(), "");
    assert_eq!(Playbook::parse("---\nname: a\n---", "none").name, "a");
}

#[test]
fn a_blank_is_shared_by_all_steps() {
    let found = blanks(["{{goal}} {{ user.id }}", "{{Goal=ship}} {{tone|kind|firm}}"]);
    assert_eq!(found.len(), 2);
    assert_eq!((found[0].name.as_str(), found[0].default.as_str()), ("goal", "ship"));
    assert_eq!((found[1].default.as_str(), found[1].choices.len()), ("kind", 2));
}

#[test]
fn filling_names_what_is_still_open() {
    let value = |name: &str| (name == "a").then(|| " é{{b}} ".to_owned());
    assert_eq!(fill("x {{A}} {{b}} {{b}} {{", value), ("x é{{b}} {{b}} {{b}} {{".into(), vec!["b".into()]));
}

#[test]
fn files_are_kept_listed_and_moved() {
    let root = tempfile::tempdir().unwrap();
    let folders = Folders { shared: root.path().join("s"), project: root.path().join("p") };
    assert!(read_all(&folders).0.is_empty());
    let book = starters().remove(0);
    let first = store(&folders, Place::Shared, &book, None).unwrap();
    assert!(first.ends_with("playbooks/plan-build-test-tidy.md"));
    assert_ne!(store(&folders, Place::Shared, &book, None).unwrap(), first);
    let (entries, problems) = read_all(&folders);
    assert_eq!((entries.len(), problems.len()), (2, 0));
    assert_eq!(entries[0].book, book);
    store(&folders, Place::Project, &book, Some(&entries[0])).unwrap();
    assert_eq!(read_all(&folders).0[0].place, Place::Project);
    assert!(!entries[0].path.exists());
}

#[test]
fn starters_have_steps_and_survive_their_files() {
    for book in starters() {
        assert!(book.steps.len() >= 4 && !book.intro.is_empty());
        assert_eq!(Playbook::parse(&book.write(), "x"), book);
    }
}

#[test]
fn only_queued_prompts_are_waiting() {
    let item = |id: &str, kind: &str, delivery: &str| -> InboxItem {
        serde_json::from_value(json!({"id": id, "sessionID": "s", "type": kind, "delivery": delivery})).unwrap()
    };
    let inbox = [item("1", "user", "steer"), item("2", "user", "queue"), item("3", "synthetic", "queue")];
    assert_eq!(waiting(&inbox).map(|item| &*item.id).collect::<Vec<_>>(), ["2"]);
}

#[test]
fn facts_come_from_finished_answers() {
    let messages: Vec<Message> = serde_json::from_value(json!([
        {"id": "1", "type": "assistant", "time": {"created": 1.0, "completed": 2.0}, "content": [
            {"type": "text", "text": "Done."},
            {"type": "tool", "id": "t", "name": "edit",
             "state": {"status": "error", "error": {"type": "x", "message": "no such file"}}}
        ]},
        {"id": "2", "type": "assistant", "time": {"created": 3.0}, "content": [{"type": "text", "text": "Half"}]}
    ]))
    .unwrap();
    let mut facts = Facts { changed: vec!["a.rs".into()], ..Default::default() };
    facts.read(&messages);
    assert_eq!(facts.get("Last answer").as_deref(), Some("Done."));
    assert_eq!(facts.get("last error").as_deref(), Some("edit: no such file"));
    assert_eq!(facts.get("changed files").as_deref(), Some("- a.rs"));
    assert_eq!((facts.get("branch"), facts.get("other")), (None, None));
}
