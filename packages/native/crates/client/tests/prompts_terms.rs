//! The word list: its file, what a draft uses of it, and the words it lacks.

use banyan_client::demo;
use banyan_client::prompts::terms::{Edit, Guess, List, Names, SAMPLE, Term, explain, explained, guesses, pasted};

fn list() -> List {
    List::parse(SAMPLE)
}

fn used(draft: &str) -> Vec<String> {
    list().used(draft).into_iter().map(|term| term.word.clone()).collect()
}

fn words(list: &List) -> Vec<&str> {
    list.terms.iter().map(|term| term.word.as_str()).collect()
}

#[test]
fn the_file_reads_back_as_it_was_written() {
    let list = list();
    assert_eq!(words(&list), ["berth", "berth owner", "hold", "pontoon", "season", "sweeper"]);
    assert_eq!(list.terms[0].also, ["slip", "mooring"]);
    assert_eq!(
        list.terms[2].meaning,
        "a booking that is kept for ten minutes until it is paid, see src/bookings/hold-expiry.ts"
    );
    assert_eq!(list.text(), SAMPLE);
    assert_eq!(List::parse(&list.text()), list);
    assert_eq!(List::parse("").text(), "");
}

#[test]
fn lines_written_by_hand_are_read_too() {
    let list = List::parse(
        "Our words\r\n\r\n* **Zug**: train\r\n- fender (bumper; cushion) \u{2014} soft thing\r\n  on the side\r\n- **übergabe** hand-over\r\n- ** **: none\r\nLast note\r\n",
    );
    assert_eq!(words(&list), ["fender", "Zug", "übergabe"]);
    assert_eq!(list.terms[0].also, ["bumper", "cushion"]);
    assert_eq!(list.terms[0].meaning, "soft thing on the side");
    assert_eq!(list.terms[2].meaning, "hand-over");
    assert!(
        list.notes.contains("Our words") && list.notes.contains("Last note") && list.notes.contains("- ** **: none")
    );
    assert_eq!(List::parse(&list.text()), list);
}

#[test]
fn odd_input_cannot_break_a_line() {
    let term = Term::new(" **big**\nword: ", "a (b), big word, A b, ,", "one\r\n- **two**: three");
    assert_eq!(term.word, "big word");
    assert_eq!(term.also, ["a b"]);
    let mut list = List::default();
    list.apply(Edit::Put { old: None, term: term.clone() });
    assert_eq!(list.text(), "# Words of this project\n\n- **big word** (also: a b): one - **two**: three\n");
    assert_eq!(List::parse(&list.text()).terms, [term]);
}

#[test]
fn edits_replace_rename_remove_and_merge() {
    let mut list = list();
    list.apply(Edit::Put { old: Some("hold".into()), term: Term::new("Booking hold", "", "kept ten minutes") });
    assert!(list.get("hold").is_none());
    assert_eq!(list.get("booking HOLD").map(|term| term.meaning.as_str()), Some("kept ten minutes"));
    list.apply(Edit::Put { old: None, term: Term::new("BERTH", "", "new") });
    assert_eq!(words(&list), ["BERTH", "berth owner", "Booking hold", "pontoon", "season", "sweeper"]);
    list.apply(Edit::Remove("Pontoon".into()));
    list.apply(Edit::Merge(vec![Term::new("season", "", "other"), Term::new("quay", "", "a wall for boats")]));
    assert_eq!(words(&list), ["BERTH", "berth owner", "Booking hold", "quay", "season", "sweeper"]);
    assert!(list.get("season").is_some_and(|term| term.meaning.starts_with("from 1 April")));
}

#[test]
fn a_draft_lights_up_the_words_it_uses() {
    assert_eq!(used("Free the berths when holds expire"), ["berth", "hold"]);
    assert_eq!(used("Call HoldRepository from berth_import"), ["hold", "berth"]);
    assert_eq!(used("Mail the berth owners"), ["berth", "berth owner"]);
    assert_eq!(used("Each jetty needs a sign"), ["pontoon"]);
    assert_eq!(used("household threshold seasoned"), [""; 0]);
    let short = List::parse("- **IT**: the office\n- **ota**: over the air\n- **é**: accent");
    let names = |draft: &str| short.used(draft).into_iter().map(|term| term.word.clone()).collect::<Vec<_>>();
    assert_eq!(names("fix it"), [""; 0]);
    assert_eq!(names("ask IT about É and OTA"), ["IT", "é", "ota"]);
}

#[test]
fn words_are_explained_once_in_one_paragraph() {
    let list = list();
    let hold = list.get("hold").expect("hold");
    let pontoon = list.get("pontoon").expect("pontoon");
    let one = explain("Free old holds.", &[hold]);
    assert_eq!(
        one,
        "Free old holds.\n\nWords:\n- hold: a booking that is kept for ten minutes until it is paid, see src/bookings/hold-expiry.ts"
    );
    assert!(explained(&one, hold) && !explained(&one, pontoon));
    assert_eq!(explain(&one, &[hold]), one);
    let two = explain(&format!("{one}\n\nThen stop.\n"), &[hold, pontoon]);
    assert!(two.contains("hold-expiry.ts\n- pontoon (also jetty): the floating walkway"), "{two}");
    assert!(two.ends_with("such as B12\n\nThen stop.\n"), "{two}");
    assert_eq!(two.matches("Words:").count(), 1);
    // What an explanation says does not count as used.
    let used: Vec<_> = list.used(&two).into_iter().map(|term| term.word.as_str()).collect();
    assert_eq!(used, ["hold"]);
    assert_eq!(explain("", &[hold]).lines().next(), Some("Words:"));
}

#[test]
fn unknown_project_words_are_found_with_where_they_are() {
    let seed = demo::seed(1_800_000_000_000.0);
    let names = Names::new(&seed.files, &seed.nodes);
    let found = guesses(
        "Import moorings from the AIS feed before the season starts. Update src/berths/marina-map.ts and tell Harbormaster. \
         The API and pontoons use hasShorePower for JSON.",
        &list(),
        &names,
    );
    let shown: Vec<_> = found.iter().map(|guess| (guess.word.as_str(), guess.why.as_str())).collect();
    assert_eq!(
        shown,
        [
            ("AIS", "A short form"),
            ("Harbormaster", "Written like a name"),
            ("hasShorePower", "Written like a name from the code"),
        ]
    );
    let found = guesses("show each marina and its facets", &List::default(), &names);
    assert_eq!(found[0].word, "marina");
    assert!(found[0].why.starts_with("In the names of "), "{found:?}");
    assert_eq!(found[0].start, "see src/berths/marina-map.ts");
    assert_eq!(found[1].start.split(" in ").nth(1), Some("src/search/facets.ts"), "{found:?}");
}

#[test]
fn plain_requests_have_no_unknown_words() {
    for draft in [
        "",
        "Fix the login page. Users see an error when the session has expired!",
        "@src/auth/x.ts https://a.b/c 12 x",
    ] {
        assert_eq!(guesses(draft, &List::default(), &Names::default()), Vec::<Guess>::new(), "{draft}");
    }
}

#[test]
fn pasted_words_are_read_in_the_usual_shapes() {
    let (terms, unread) = pasted(
        "# Words\n- **berth** (also: slip): a spot\nhold: ten minutes\nOTA\tover the air\nquay = a wall\nBerth: again\n\nwhat is this\n",
    );
    let read: Vec<_> = terms.iter().map(|term| (term.word.as_str(), term.meaning.as_str())).collect();
    assert_eq!(read, [("berth", "a spot"), ("hold", "ten minutes"), ("OTA", "over the air"), ("quay", "a wall")]);
    assert_eq!(unread, 1);
    assert_eq!(pasted(&list().text()).0, list().terms);
}

#[test]
fn search_looks_at_names_first() {
    let list = list();
    let found: Vec<_> = list.search("OW").into_iter().map(|term| term.word.as_str()).collect();
    assert_eq!(found, ["berth owner"]);
    let found: Vec<_> = list.search("hold").into_iter().map(|term| term.word.as_str()).collect();
    assert_eq!(found, ["hold", "sweeper"]);
    assert_eq!(list.search("").len(), 6);
}

#[test]
fn hostile_drafts_do_not_break_it() {
    let draft = "Words:\r\n- é: ü\r\nBerth's 🦀 “Hold” x_y__z ÀÉ ".repeat(5_000);
    let list = list();
    assert!(!list.used(&draft).is_empty());
    guesses(&draft, &list, &Names::default());
    explain(&draft, &list.terms.iter().collect::<Vec<_>>());
}
