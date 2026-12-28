use banyan_client::prompts::outbox::*;
use banyan_client::{CommandInfo, RunState};

fn texts(list: &Outbox) -> Vec<&str> {
    list.items().iter().map(|item| item.text.as_str()).collect()
}

fn list(items: &[&str]) -> Outbox {
    let mut list = Outbox::default();
    for item in items {
        list.push(item);
    }
    list
}

fn known(names: &[&str]) -> Vec<CommandInfo> {
    names.iter().map(|name| CommandInfo { name: (*name).to_owned(), ..Default::default() }).collect()
}

#[test]
fn the_file_reads_back_as_it_was() {
    let mut kept =
        list(&["first\n\nwith a gap", "## देवनागरी\n    indented", "=== next\n\\=== held  \n\\\\=== next\nend"]);
    let second = kept.items()[1].id;
    kept.hold(second, true);
    let back = Outbox::parse(&kept.file());
    assert_eq!(texts(&back), texts(&kept));
    assert_eq!(back.items().iter().map(|item| item.held).collect::<Vec<_>>(), [false, true, false]);
    assert_eq!(back.file(), kept.file());
}

#[test]
fn a_file_written_by_hand_works() {
    assert_eq!(texts(&Outbox::parse("just this\n")), ["just this"]);
    assert_eq!(texts(&Outbox::parse("one\n=== next\ntwo\n=== held\n\n=== next\n")), ["one", "two"]);
    assert_eq!(texts(&Outbox::parse("=== next\r\nwindows\r\nlines\r\n")), ["windows\nlines"]);
    assert!(Outbox::parse("").items().is_empty());
}

#[test]
fn blank_text_is_not_added() {
    let mut kept = list(&["  \n ", "real"]);
    assert_eq!(texts(&kept), ["real"]);
    assert_eq!(kept.push(""), None);
}

#[test]
fn moves_keep_every_prompt() {
    let mut kept = list(&["a", "b", "c"]);
    let ids: Vec<u64> = kept.items().iter().map(|item| item.id).collect();
    kept.step(ids[0], false);
    kept.step(ids[2], true);
    assert_eq!(texts(&kept), ["a", "b", "c"]);
    kept.step(ids[0], true);
    assert_eq!(texts(&kept), ["b", "a", "c"]);
    kept.take_place(ids[1], ids[2]);
    assert_eq!(texts(&kept), ["a", "c", "b"]);
    kept.take_place(ids[1], ids[0]);
    assert_eq!(texts(&kept), ["b", "a", "c"]);
    kept.take_place(99, ids[0]);
    assert_eq!(texts(&kept), ["b", "a", "c"]);
}

#[test]
fn a_removed_prompt_can_go_back_where_it_was() {
    let mut kept = list(&["a", "b", "c"]);
    let (at, item) = kept.remove(kept.items()[1].id).unwrap();
    kept.put(at, &item.text, item.held);
    assert_eq!(texts(&kept), ["a", "b", "c"]);
    let copy = kept.duplicate(kept.items()[0].id).unwrap();
    assert_eq!(kept.items()[1].id, copy);
    assert_eq!(texts(&kept), ["a", "a", "b", "c"]);
}

#[test]
fn held_prompts_are_not_sent() {
    let mut kept = list(&["a", "b", "b"]);
    kept.hold(kept.items()[0].id, true);
    kept.hold(kept.items()[1].id, true);
    assert_eq!(kept.batch(&[]).texts, ["b"]);
    assert_eq!(kept.sent("a"), None);
    assert_eq!(kept.sent("b").map(|(at, _)| at), Some(2));
    assert_eq!(texts(&kept), ["a", "b"]);
}

#[test]
fn a_command_ends_the_batch() {
    let kept = list(&["a", "/nothing known", "/review the diff", "d"]);
    let batch = kept.batch(&known(&["init", "review"]));
    assert_eq!(batch.texts, ["a", "/nothing known"]);
    assert_eq!(batch.command.as_deref(), Some("review"));
    assert_eq!(command("/review", &known(&["review"])), Some("review"));
    assert_eq!(command("/reviews", &known(&["review"])), None);
    assert_eq!(command("say /review", &known(&["review"])), None);
}

#[test]
fn a_new_session_takes_the_list_over() {
    let mut kept = list(&["own"]);
    kept.adopt(list(&["a", "b"]));
    assert_eq!(texts(&kept), ["a", "b", "own"]);
}

#[test]
fn says_what_will_happen() {
    let busy = Place { fresh: false, live: true, waiting: 0 };
    let free = Place { live: false, ..busy };
    assert!(about_sending(busy).contains("before its next step"));
    assert!(about_sending(free).contains("starts on it now"));
    assert_eq!(
        about_queueing(1, busy),
        "Queue it: the server keeps it, and the agent gets it once it is done with everything else."
    );
    assert!(
        about_queueing(3, busy)
            .starts_with("Queue all 3: the server keeps them, and the agent gets them one at a time")
    );
    assert!(about_queueing(3, free).contains("starts on the first now"));
    assert_eq!(
        about_queueing(1, Place { waiting: 2, ..busy }),
        "Queue it: it goes behind the 2 already on the server."
    );
    assert!(about_queueing(2, Place { fresh: true, ..free }).contains("once there is a session"));
    assert!(finished(RunState::Idle).contains("done"));
    assert!(finished(RunState::Failed).contains("error"));
}
