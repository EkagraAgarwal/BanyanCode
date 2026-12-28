//! Links are read from the clipboard, the command line and the system, so they are not to be trusted.

use banyan_client::link::{Broken, Link, in_project, split_arguments};
use banyan_client::{Id, Place};

fn link(place: Place, lead: Option<&str>) -> Link {
    Link { place, lead: lead.map(Id::from) }
}

fn round(link: &Link) {
    let text = link.write().expect("the place fits in a link");
    assert!(text.is_ascii() && !text.contains(char::is_whitespace), "{text}");
    assert_eq!(Link::read(&text).as_ref(), Ok(link), "{text}");
}

fn read(text: &str) -> Place {
    Link::read(text).unwrap_or_else(|broken| panic!("{text}: {broken}")).place
}

fn strings(all: &[&str]) -> Vec<String> {
    all.iter().map(|text| (*text).to_owned()).collect()
}

#[test]
fn every_part_of_a_place_survives() {
    let full = Place {
        session: Some("ses_sub".into()),
        message: Some("msg_y".into()),
        call: Some("call:1|fc_é &=?#%/ x".into()),
        file: Some("src/bërth & co/a b#c?.ts".into()),
        at: Some(1_766_947_751_234.0),
        view: Some("review".into()),
    };
    round(&link(full.clone(), Some("ses_lead")));
    round(&link(full, None));
    round(&link(Place::session("ses_x".into()), None));
    round(&link(Place::message("ses_x".into(), "msg_1".into()), None));
    round(&link(Place::file("src/main.rs"), None));
    round(&link(Place { view: Some("grove".into()), ..Place::default() }, None));
}

#[test]
fn a_link_reads_like_an_address() {
    let place =
        Place { view: Some("review".into()), at: Some(12.3), ..Place::message("ses_sub".into(), "msg_y".into()) };
    assert_eq!(
        link(place, Some("ses_x")).write().as_deref(),
        Some("banyancode://session/ses_x?agent=ses_sub&message=msg_y&view=review&at=13")
    );
    assert_eq!(link(Place::default(), None).write(), None);
}

#[test]
fn surrounding_text_does_not_matter() {
    let want = Place::message("ses_x".into(), "msg_y".into());
    let bare = "banyancode://session/ses_x?message=msg_y";
    for text in [
        bare.to_owned(),
        format!("  {bare}\r\n"),
        format!("<{bare}>"),
        format!("\"{bare}\""),
        format!("`{bare}`"),
        format!("[the failing step]({bare})"),
        format!("**[x]({bare})**."),
        format!("Look at {bare}, please. Not at banyancode://session/ses_other"),
        format!("See {bare}."),
        format!("Voilà → {bare}→"),
        "BanyanCode://session/ses_x?message=msg_y".to_owned(),
        "banyancode://session/ses_x/?message=msg_y#later".to_owned(),
    ] {
        assert_eq!(read(&text), want, "{text}");
    }
}

#[test]
fn a_newer_link_still_opens() {
    let place = read("banyancode://session/ses_x?tab=notes&view=hologram&message=msg_y&line=4&flag");
    assert_eq!(place, Place::message("ses_x".into(), "msg_y".into()));
    assert_eq!(Link::read("banyancode://recipe/7"), Err(Broken::Unknown));
    assert_eq!(Link::read("banyancode://session/"), Err(Broken::Unknown));
    assert_eq!(Link::read("banyancode://session/ses_x/export"), Err(Broken::Damaged));
}

#[test]
fn only_our_own_scheme_counts() {
    for text in [
        "",
        "ses_x",
        "https://example.com/session/ses_x",
        "file:///etc/passwd",
        "banyancode:session/ses_x",
        "notbanyancode://session/ses_x",
        "javascript:alert(1)",
    ] {
        assert_eq!(Link::read(text), Err(Broken::Missing), "{text}");
    }
}

#[test]
fn a_link_never_leaves_the_project() {
    for file in [
        "/etc/passwd",
        "%2Fetc%2Fpasswd",
        "..%2F..%2Fsecret",
        "../secret",
        "src/../../secret",
        "src%5C..%5C..%5Csecret",
        "%5C%5Cserver%5Cshare",
        "C%3A%5CWindows%5Cwin.ini",
        "c%3Asecret",
        "~/.ssh/id_rsa",
        "",
        "src%00.ts",
        "src%0Amain.ts",
    ] {
        assert_eq!(Link::read(&format!("banyancode://here?file={file}")), Err(Broken::Outside), "{file}");
    }
    assert_eq!(link(Place::file("../secret"), None).write(), None);
}

#[test]
fn ids_cannot_reach_another_address_of_the_service() {
    for text in [
        "banyancode://session/../permission",
        "banyancode://session/ses_x%2Finterrupt",
        "banyancode://session/ses_x?agent=..%2F..%2Fpermission",
        "banyancode://session/ses_x?message=msg%20y",
        "banyancode://session/ses_x?message=",
        "banyancode://session/ses_x?message=%FF",
        "banyancode://session/ses_x?message=msg_y&call=%07",
        "banyancode://session/ses_x?at=-5",
        "banyancode://session/ses_x?at=NaN",
        "banyancode://session/ses_x?at=1e400",
        "banyancode://session/ses_x?at=99999999999999999999999",
    ] {
        assert_eq!(Link::read(text), Err(Broken::Damaged), "{text}");
    }
    assert_eq!(link(Place::session("ses/../x".into()), None).write(), None);
}

#[test]
fn nothing_added_to_the_end_changes_where_a_link_leads() {
    let place = read("banyancode://session/ses_x?message=msg_y&message=msg_other&view=review&view=map");
    assert_eq!((place.message.as_deref(), place.view.as_deref()), (Some("msg_y"), Some("review")));
}

#[test]
fn a_link_does_not_open_the_terminal() {
    assert_eq!(read("banyancode://session/ses_x?view=terminal").view, None);
    assert_eq!(Link::read("banyancode://here?view=terminal"), Err(Broken::Unknown));
    let place = Place { view: Some("terminal".into()), ..Place::session("ses_x".into()) };
    assert_eq!(link(place, None).write().as_deref(), Some("banyancode://session/ses_x"));
}

#[test]
fn a_message_needs_a_session_and_a_call_needs_a_message() {
    assert_eq!(Link::read("banyancode://here?message=msg_y&agent=ses_x"), Err(Broken::Unknown));
    assert_eq!(read("banyancode://session/ses_x?call=call_1"), Place::session("ses_x".into()));
}

#[test]
fn huge_texts_are_turned_away() {
    let long = format!("banyancode://session/ses_x?note={}", "a".repeat(5000));
    assert_eq!(Link::read(&long), Err(Broken::Damaged));
    assert_eq!(Link::read(&"é ".repeat(2_000_000)), Err(Broken::Missing));
    assert_eq!(link(Place::file("é".repeat(700)), None).write(), None);
}

#[test]
fn paths_become_the_ones_the_project_knows() {
    assert_eq!(in_project(r"C:\work\harbor", r"C:\work\harbor\src\a.ts").as_deref(), Some("src/a.ts"));
    assert_eq!(in_project("/work/harbor/", "/work/harbor/src/a.ts").as_deref(), Some("src/a.ts"));
    assert_eq!(in_project("/work/harbor", "./src/a.ts").as_deref(), Some("src/a.ts"));
    assert_eq!(in_project("/work/harbor", "/work/harbor-old/a.ts"), None);
    assert_eq!(in_project("", "/etc/passwd"), None);
    assert_eq!(in_project("/work/harbor", "/work/harbor/../secret"), None);
}

#[test]
fn a_link_on_the_command_line_is_not_a_folder() {
    let bare = "banyancode://session/ses_x";
    let some = Some(bare.to_owned());
    assert_eq!(split_arguments(strings(&[bare])), (some.clone(), vec![]));
    assert_eq!(split_arguments(strings(&["--open", bare, "/work"])), (some.clone(), strings(&["/work"])));
    assert_eq!(split_arguments(strings(&["--demo", &format!("--open={bare}")])), (some, strings(&["--demo"])));
    assert_eq!(split_arguments(strings(&["/work", "--demo"])), (None, strings(&["/work", "--demo"])));
    assert_eq!(split_arguments(strings(&["--open", "--demo"])), (Some(String::new()), strings(&["--demo"])));
}
