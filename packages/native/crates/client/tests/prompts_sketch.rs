//! What a layout sketch becomes in the draft, and where it is kept.

use banyan_client::prompts::Folders;
use banyan_client::prompts::sketch::{file, passage, replaced};

#[test]
fn a_passage_has_the_forms_that_were_asked_for() {
    let both = passage(Some("┌┐\n└┘"), Some("- Header.\n"));
    assert!(both.contains("```text\n┌┐\n└┘\n```\n\nThe same in words:\n\n- Header."));
    assert!(!passage(Some("┌┐"), None).contains("in words"));
    assert!(!passage(None, Some("- Header.")).contains("```"));
    assert_eq!(passage(None, None), "");
    assert_eq!(passage(Some(" \n"), Some("  ")), "");
}

#[test]
fn a_newer_sketch_takes_the_place_of_the_older_one() {
    assert_eq!(replaced("a\n\nold\n\nb", "old\n", "new").as_deref(), Some("a\n\nnew\n\nb"));
    assert_eq!(replaced("größer old", "old", "neu").as_deref(), Some("größer neu"));
    assert_eq!(replaced("a", "old", "new"), None);
    assert_eq!(replaced("a", " ", "new"), None);
}

#[test]
fn every_session_has_a_sketch_of_its_own() {
    let folders = Folders { shared: "/me".into(), project: "/work".into() };
    assert_ne!(file(&folders, "ses_1"), file(&folders, "ses_2"));
    assert!(file(&folders, "new in C:\\work\\app").starts_with("/me/sketches"));
}
