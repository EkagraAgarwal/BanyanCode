//! When a draft's version is kept, and that it is still there after a restart.

use banyan_client::prompts::versions::{KEEP, Version, Versions, Why, changes, path, read, write};

/// Writes `text` one letter at a time, after `from` that is there already.
fn typed(versions: &mut Versions, from: &str, text: &str) {
    let mut so_far = from.to_owned();
    for c in text.chars() {
        so_far.push(c);
        versions.saw(&so_far, 1.0);
    }
}

fn short(versions: &Versions) -> Vec<(&str, Why)> {
    versions.list.iter().map(|version| (version.text.as_str(), version.why)).collect()
}

#[test]
fn typing_makes_one_version_that_grows() {
    let mut versions = Versions::default();
    versions.start("");
    let text = "some words ".repeat(60);
    typed(&mut versions, "", &text);
    assert_eq!(versions.list.len(), 1);
    assert_eq!(versions.list[0].why, Why::Written);
    assert!(versions.list[0].text.len() > 400 && text.starts_with(&versions.list[0].text));
}

#[test]
fn a_cleared_or_replaced_draft_is_kept() {
    let mut versions = Versions::default();
    let long = "A draft with quite a few words in it, enough to miss when it is gone.";
    versions.start(long);
    assert!(!versions.saw(long, 1.0));
    assert!(!versions.saw(&format!("{long}!"), 1.0), "one letter is typing");
    assert!(versions.saw(long.to_uppercase().as_str(), 2.0));
    assert!(versions.saw(&format!("{} {}", long.to_uppercase(), "more ".repeat(20)), 3.0));
    assert!(versions.saw("", 4.0));
    assert!(!versions.saw("a", 5.0), "an empty draft is no version");
    let whys: Vec<Why> = versions.list.iter().map(|version| version.why).collect();
    assert_eq!(whys, [Why::Replaced, Why::Extended, Why::Cleared]);
    assert_eq!(versions.list[0].text, format!("{long}!"));
}

#[test]
fn a_short_draft_is_kept_when_cleared_or_handed() {
    let mut versions = Versions::default();
    versions.start("hi");
    assert!(versions.saw("  ", 1.0));
    versions.start("Go");
    assert!(versions.handed("Go", 2.0));
    assert!(!versions.saw("", 3.0), "handing over empties it, which is no second version");
    assert_eq!(short(&versions), [("hi", Why::Cleared), ("Go", Why::Handed)]);
}

#[test]
fn the_same_text_is_one_version_and_keeps_its_name() {
    let mut versions = Versions::default();
    versions.ask("one", 1.0);
    versions.list[0].name = Some("Good".into());
    versions.ask("two", 2.0);
    versions.handed("one\n", 3.0);
    assert_eq!(short(&versions), [("two", Why::Asked), ("one\n", Why::Handed)]);
    assert_eq!(versions.list[1].name.as_deref(), Some("Good"));
}

#[test]
fn too_many_drop_the_oldest_without_a_name() {
    let mut versions = Versions::default();
    for n in 0..KEEP + 5 {
        versions.ask(&format!("text {n}"), n as f64);
        if n == 0 {
            versions.list[0].name = Some("First".into());
        }
    }
    assert_eq!(versions.list.len(), KEEP);
    assert_eq!((versions.list[0].text.as_str(), versions.list[1].text.as_str()), ("text 0", "text 6"));
}

#[test]
fn files_survive_nonsense_and_join_what_came_first() {
    let root = tempfile::tempdir().unwrap();
    let file = path(root.path(), r"new in C:\work\harbor");
    assert_eq!(read(&file).unwrap(), []);
    let version = |text: &str| Version { text: text.into(), at: 1.0, ..Default::default() };
    write(&file, &[version("日本\r\nzwei"), version("b")]).unwrap();
    let text = std::fs::read_to_string(&file).unwrap();
    std::fs::write(&file, format!("{{broken\n{text}\n{{\"at\":3}}")).unwrap();
    let mut versions = Versions::default();
    versions.ask("b", 5.0);
    versions.loaded(read(&file).unwrap());
    assert_eq!(short(&versions), [("日本\r\nzwei", Why::Written), ("b", Why::Asked)]);
    write(&file, &[]).unwrap();
    assert!(!file.exists());
}

#[test]
fn says_what_changed() {
    assert_eq!(changes(3, 1), "Added 3 lines, removed 1");
    assert_eq!(changes(1, 0), "Added 1 line");
    assert_eq!(changes(0, 2), "Removed 2 lines");
    assert_eq!(changes(2, 2), "Changed 2 lines");
    assert_eq!(changes(0, 0), "Only spacing changed");
}
