//! Saved prompts: their files, their blanks and the slash commands made from them.

use banyan_client::model::Message;
use banyan_client::prompts::Folders;
use banyan_client::prompts::library::*;
use serde_json::json;

fn folders(root: &std::path::Path) -> Folders {
    Folders { shared: root.join("shared"), project: root.join("project") }
}

fn saved(body: &str) -> Saved {
    Saved { name: "Check it".into(), body: body.into(), ..Default::default() }
}

fn filled(body: &str, values: &[(&str, &str)]) -> String {
    text_of(&fill(body, |name| {
        values.iter().find(|(known, _)| *known == key(name)).map(|(_, value)| (*value).to_owned())
    }))
}

#[test]
fn reads_front_matter_and_keeps_what_it_does_not_know() {
    let text = "---\r\nname: \"Fix: it\"\r\ntags: [a, b]\r\nabout: 'It''s short'\r\n---\r\n\r\nDo {{thing}}.\r\n";
    let prompt = Saved::parse(text, "file");
    assert_eq!(prompt.name, "Fix: it");
    assert_eq!(prompt.about, "It's short");
    assert_eq!(prompt.body, "Do {{thing}}.");
    assert_eq!(prompt.extra, ["tags: [a, b]"]);
    assert_eq!(Saved::parse(&prompt.write(), "other"), prompt);
}

#[test]
fn a_file_without_front_matter_is_all_prompt() {
    assert_eq!(Saved::parse("Just text", "my-file").name, "my-file");
    let rule = Saved::parse("---\nNot front matter at all\n---\nmore", "x");
    assert!(rule.body.starts_with("---\nNot front matter"));
    assert_eq!(Saved::parse("---\nname: open\nnever closed", "x").body, "---\nname: open\nnever closed");
    let block = Saved::parse("---\nabout: >-\n  one\n  two\n---\nbody", "x");
    assert_eq!((block.about.as_str(), block.body.as_str()), ("one two", "body"));
}

#[test]
fn finds_blanks_once_with_their_kind() {
    let found =
        blanks("{{file}} {{ tone | warm | cold | warm }} {{File}} {{n=3}} {{ changed  files }} {{late}} {{late=x}}");
    let names: Vec<_> = found.iter().map(|blank| blank.name.as_str()).collect();
    assert_eq!(names, ["file", "tone", "n", "changed files", "late"]);
    assert_eq!(found[0].kind, Kind::Text(String::new()));
    assert_eq!(found[1].kind, Kind::Choice(vec!["warm".into(), "cold".into()]));
    assert_eq!(found[2].kind, Kind::Text("3".into()));
    assert_eq!(found[3].kind, Kind::Known(Known::ChangedFiles));
    assert_eq!(found[4].kind, Kind::Text("x".into()));
}

#[test]
fn leaves_other_templates_alone() {
    let body = "style={{color: red}} {{ user.name }} {{}} {{\nx}} {{ {{real}} é{{ünicode}}é {{never closed";
    let names: Vec<_> = blanks(body).into_iter().map(|blank| blank.name).collect();
    assert_eq!(names, ["real", "ünicode"]);
    assert_eq!(
        filled(body, &[("real", "R"), ("ünicode", "ß")]),
        "style={{color: red}} {{ user.name }} {{}} {{\nx}} {{ R éßé {{never closed"
    );
}

#[test]
fn an_empty_blank_stays_as_it_is_written() {
    let pieces = fill("Fix {{what=it}} in {{file}}", |name| (key(name) == "file").then(|| " a.rs ".to_owned()));
    let kinds: Vec<_> = pieces.iter().map(|(piece, _)| *piece).collect();
    assert_eq!(kinds, [Piece::Plain, Piece::Open, Piece::Plain, Piece::Filled]);
    assert_eq!(text_of(&pieces), "Fix {{what=it}} in a.rs");
}

#[test]
fn filled_text_is_not_read_for_blanks_again() {
    assert_eq!(filled("{{a}}", &[("a", "{{b}}"), ("b", "no")]), "{{b}}");
}

#[test]
fn files_are_listed_moved_and_never_overwritten() {
    let root = tempfile::tempdir().unwrap();
    let folders = folders(root.path());
    assert_eq!(read_all(&folders), (Vec::new(), Vec::new()));
    store(&folders, Place::Shared, &saved("one"), None).unwrap();
    store(&folders, Place::Shared, &saved("two"), None).unwrap();
    std::fs::write(Place::Shared.folder(&folders).join("huge.md"), "x".repeat(300_000)).unwrap();
    let (entries, problems) = read_all(&folders);
    assert_eq!(entries.len(), 2);
    assert!(problems[0].contains("huge.md"));

    let mut edited = entries[0].saved.clone();
    edited.name = "Another name".into();
    let same = store(&folders, Place::Shared, &edited, Some(&entries[0])).unwrap();
    assert_eq!(same, entries[0].path);
    let moved = store(&folders, Place::Project, &edited, Some(&entries[0])).unwrap();
    assert!(moved.ends_with("library/another-name.md"));
    assert!(!entries[0].path.exists());
    let (entries, _) = read_all(&folders);
    assert_eq!(entries[0].place, Place::Project);
    assert!(entries[0].saved.matches("name ANOTHER") && !entries[0].saved.matches("name missing"));
}

#[test]
fn one_blank_takes_everything_typed_after_the_command() {
    let mut prompt = saved("Look at {{file}} on {{branch}}. Then {{file}} again. In {{project}}.");
    prompt.about = "Look: twice.".into();
    let command = command(&prompt, "look", Some("shop"));
    assert_eq!(command.usage, "/look <file>");
    assert_eq!(
        command.text,
        "---\ndescription: \"Look: twice. Give: file\"\n---\n\n\
         Look at $ARGUMENTS on !`git branch --show-current`. Then $ARGUMENTS again. In shop.\n"
    );
}

#[test]
fn several_blanks_are_numbered_and_explained() {
    let command = command(&saved("{{a}} {{b|x|y}} {{c=5}} {{a}}"), "go", None);
    assert!(command.text.ends_with("\n\n$1 $2 $3 $1\n"));
    assert_eq!(command.usage, "/go <a> <b> <c>");
    assert!(command.notes.iter().any(|note| note.contains("no defaults") && note.ends_with('5')));
    assert!(command.notes.iter().any(|note| note.contains("x, y")));
}

#[test]
fn warns_about_text_the_server_would_replace_or_run() {
    let notes = command(&saved("Costs $5 and $0, $5 again. $ARGUMENTS !`rm x` ends !`open"), "go", None).notes;
    assert_eq!(notes.iter().filter(|note| note.contains("$5")).count(), 1);
    assert!(notes.iter().any(|note| note.contains("$ARGUMENTS")));
    assert!(notes.iter().any(|note| note.ends_with("rm x")));
    assert_eq!(notes.len(), 3);
}

#[test]
fn finds_the_last_answer_and_the_last_error() {
    let messages: Vec<Message> = serde_json::from_value(json!([
        {"id": "1", "type": "assistant", "time": {"created": 1.0, "completed": 2.0}, "content": [
            {"type": "text", "text": " First. "},
            {"type": "tool", "id": "t", "name": "bash", "state": {"status": "completed", "input": {"command": "make"},
                "content": [{"type": "text", "text": "no rule"}], "metadata": {"exit": 2}}},
            {"type": "text", "text": "Second."}
        ]},
        {"id": "2", "type": "assistant", "time": {"created": 3.0}, "content": [{"type": "text", "text": "Still wri"}]}
    ]))
    .unwrap();
    assert_eq!(last_answer(&messages).as_deref(), Some("First.\n\nSecond."));
    assert_eq!(last_error(&messages).as_deref(), Some("$ make\nno rule"));
    assert_eq!((last_answer(&[]), last_error(&[])), (None, None));
}

#[test]
fn facts_that_are_empty_leave_the_blank_open() {
    let facts = Facts { changed: vec!["a.rs".into(), "b.rs".into()], branch: Some(" ".into()), ..Default::default() };
    assert_eq!(facts.get(Known::ChangedFiles).as_deref(), Some("- a.rs\n- b.rs"));
    assert_eq!(facts.get(Known::Branch), None);
    assert_eq!(Facts::default().get(Known::ChangedFiles), None);
}

#[test]
fn starters_survive_their_own_files() {
    for starter in starters() {
        assert_eq!(Saved::parse(&starter.write(), "x"), starter);
        assert!(!blanks(&starter.body).is_empty());
    }
}
