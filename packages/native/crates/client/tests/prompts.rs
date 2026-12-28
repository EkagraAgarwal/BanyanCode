//! The files and measures every tool of the prompt desk shares.

use banyan_client::prompts::{Folders, Size, grouped, joined, keep, list, load, save, slug};

#[test]
fn sizes_count_characters_and_not_bytes() {
    assert_eq!(Size::of(""), Size::default());
    assert_eq!(Size::of("é"), Size { characters: 1, lines: 1, tokens: 1 });
    assert_eq!(Size::of("ab\ncd\n").lines, 2);
    assert_eq!(Size::of(&"x".repeat(1240)).label(), "1,240 characters, about 310 tokens");
    assert_eq!(Size::of("x").label(), "1 character, about 1 tokens");
}

#[test]
fn groups_digits() {
    assert_eq!([0, 999, 1000, 1234567].map(grouped), ["0", "999", "1,000", "1,234,567"]);
}

#[test]
fn slugs_are_safe_file_names() {
    assert_eq!(slug("Fix: the / login?"), "fix-the-login");
    assert_eq!(slug("  ../..  "), "file");
    assert_eq!(slug("CON"), "con-file");
    assert_eq!(slug("com1"), "com1-file");
    assert_eq!(slug("ses_4Fa"), "ses_4fa");
    assert_eq!(slug("Über uns"), "über-uns");
    assert!(slug(&"long ".repeat(60)).chars().count() <= 80);
}

#[test]
fn files_round_trip_and_empty_ones_go_away() {
    let root = tempfile::tempdir().unwrap();
    let folders = Folders { shared: root.path().join("shared"), project: root.path().join("project") };
    let path = folders.draft("ses_1");
    assert_eq!(load(&path).unwrap(), None);
    save(&path, "one").unwrap();
    save(&path, "two\r\nlines").unwrap();
    assert_eq!(load(&path).unwrap().as_deref(), Some("two\nlines"));
    save(&path.with_file_name("other.txt"), "x").unwrap();
    assert_eq!(list(path.parent().unwrap(), "md").unwrap(), std::slice::from_ref(&path));
    keep(&path, "  \n").unwrap();
    keep(&path, "").unwrap();
    assert_eq!(load(&path).unwrap(), None);
    assert_eq!(list(&folders.project, "md").unwrap(), Vec::<std::path::PathBuf>::new());
}

#[test]
fn passages_join_as_paragraphs() {
    assert_eq!(joined("", " a "), "a");
    assert_eq!(joined("a\n", "b"), "a\n\nb");
    assert_eq!(joined("a", " \n"), "a");
}
