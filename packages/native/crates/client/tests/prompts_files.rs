//! Finding the files a draft is about, on a small made project.

use banyan_client::demo;
use banyan_client::model::{GraphEdge, GraphFile, GraphNode};
use banyan_client::prompts::files::{Hints, Index, Row, mentions, relative, search_words, size_label, touched};

const FILES: &[(&str, &[&str])] = &[
    ("src/auth/session.ts", &["createSession", "readSessionCookie"]),
    ("src/auth/tokens.ts", &["signToken"]),
    ("src/auth/passkey-routes.ts", &["passkeyRoutes"]),
    ("src/http/middleware.ts", &["requireSession"]),
    ("src/http/rate-limit.ts", &["RateLimiter"]),
    ("src/berths/berth-search.ts", &["searchBerths"]),
    ("src/berths/pricing.ts", &["priceOf"]),
    ("src/berths/index.ts", &["berthApi"]),
    ("src/lib/errors.ts", &["AppError"]),
    ("src/lib/clock.ts", &["now"]),
    ("test/auth/session.spec.ts", &["describeSession"]),
    ("test/http/rate-limit.spec.ts", &[]),
    ("src/мосты/причал.ts", &["причалить"]),
];

/// Which symbol's file uses which, by first symbol name.
const USES: &[(&str, &str)] = &[
    ("requireSession", "createSession"),
    ("passkeyRoutes", "createSession"),
    ("passkeyRoutes", "signToken"),
    ("createSession", "signToken"),
    ("createSession", "AppError"),
    ("signToken", "AppError"),
    ("requireSession", "AppError"),
    ("searchBerths", "AppError"),
    ("describeSession", "createSession"),
    ("searchBerths", "priceOf"),
];

fn index() -> Index {
    let files: Vec<GraphFile> = FILES
        .iter()
        .enumerate()
        .map(|(ix, (path, _))| GraphFile {
            id: format!("f{ix}"),
            path: (*path).into(),
            size: Some(1000.0 * (ix + 1) as f64),
            ..Default::default()
        })
        .collect();
    let nodes: Vec<GraphNode> = FILES
        .iter()
        .enumerate()
        .flat_map(|(ix, (_, names))| {
            names.iter().map(move |name| GraphNode {
                id: (*name).into(),
                file: format!("f{ix}"),
                name: (*name).into(),
                ..Default::default()
            })
        })
        .collect();
    let edges: Vec<GraphEdge> = USES
        .iter()
        .map(|(from, to)| GraphEdge { from: (*from).into(), to: (*to).into(), ..Default::default() })
        .collect();
    Index::new(&files, &nodes, &edges)
}

fn rank(draft: &str) -> Vec<Row> {
    index().rank(draft, &Hints::default())
}

#[test]
fn the_best_file_comes_first() {
    let table = [
        ("Fix createSession so it takes a flag", "src/auth/session.ts", "Has createSession, which you name"),
        ("look at src/lib/clock.ts please", "src/lib/clock.ts", "You name this file"),
        ("look at rate-limit", "src/http/rate-limit.ts", "You name this file"),
        ("the price is wrong", "src/berths/pricing.ts", "Named after price"),
        ("Make searching for berths faster", "src/berths/berth-search.ts", "Named after searching and berths"),
        ("limit the rate of requests", "src/http/rate-limit.ts", "Named after limit and rate"),
        ("AppErrors should have a code", "src/lib/errors.ts", "Named after errors"),
        ("signing of tokens", "src/auth/tokens.ts", "Named after tokens"),
        ("починить причал", "src/мосты/причал.ts", "Named after причал"),
    ];
    for (draft, path, reason) in table {
        let rows = rank(draft);
        let first = rows.first().map(|row| (row.path.as_str(), row.reason.as_str()));
        assert_eq!(first, Some((path, reason)), "{draft}: {rows:#?}");
    }
}

#[test]
fn a_test_and_the_neighbours_follow_their_match() {
    let rows = rank("Add a flag to createSession");
    let paths: Vec<&str> = rows.iter().map(|row| row.path.as_str()).collect();
    assert_eq!(paths[0], "src/auth/session.ts");
    let test = rows.iter().find(|row| row.path == "test/auth/session.spec.ts").expect("the test is listed");
    assert_eq!(test.reason, "Tests session.ts");
    assert!(!paths.contains(&"src/lib/clock.ts"));
    let rows = rank("sessions and tokens");
    let shared = rows.iter().find(|row| row.path == "src/lib/errors.ts").expect("what both use is listed");
    assert!(shared.reason.starts_with("Used by "), "{}", shared.reason);
}

#[test]
fn words_that_say_nothing_find_nothing() {
    for draft in ["", "   \n", "please fix the code and add tests for it", "1234 !!! ---", "@", "@@@ a@b"] {
        assert_eq!(rank(draft), [], "{draft:?}");
    }
}

#[test]
fn the_same_draft_always_gives_the_same_list() {
    let first = rank("session tokens berth price error rate");
    assert!(first.len() > 5);
    for _ in 0..5 {
        assert_eq!(rank("session tokens berth price error rate"), first);
    }
}

#[test]
fn mentioned_files_are_ticked_and_do_not_count_as_words() {
    let rows = rank("Do it like @src/berths/pricing.ts, and mind @src/auth/tokens.ts.");
    let ticked: Vec<&str> = rows.iter().filter(|row| row.mentioned).map(|row| row.path.as_str()).collect();
    assert_eq!(ticked, ["src/auth/tokens.ts", "src/berths/pricing.ts"], "{rows:#?}");
    assert!(rows.iter().all(|row| row.path != "src/berths/berth-search.ts" || !row.reason.starts_with("Named")));
    let rows = rank("mail me@src/auth/tokens.ts");
    assert!(rows.iter().all(|row| !row.mentioned));
}

#[test]
fn changes_and_agents_push_a_file_up_and_say_so() {
    let index = index();
    let hints = Hints {
        changed: ["src/http/middleware.ts".to_owned()].into(),
        edited: ["src/auth/tokens.ts".to_owned()].into(),
        read: ["src/auth/tokens.ts".to_owned(), "gone.ts".to_owned()].into(),
        ticked: ["src/lib/clock.ts".to_owned()].into(),
    };
    let rows = index.rank("", &hints);
    let shown: Vec<_> = rows.iter().map(|row| (row.path.as_str(), row.reason.as_str())).collect();
    assert_eq!(
        shown,
        [
            ("src/auth/tokens.ts", "Edited by an agent here"),
            ("src/http/middleware.ts", "Changed now"),
            ("src/lib/clock.ts", "You ticked it"),
        ]
    );
    let rows = index.rank("tokens", &hints);
    assert_eq!(rows[0].reason, "Named after tokens. Edited by an agent here");
}

#[test]
fn callers_are_what_a_change_can_break() {
    let index = index();
    let rows = index.callers(&["src/auth/session.ts".into(), "src/auth/tokens.ts".into()], "@src/http/middleware.ts");
    let shown: Vec<_> = rows.iter().map(|row| (row.path.as_str(), row.reason.as_str(), row.mentioned)).collect();
    assert_eq!(
        shown,
        [
            ("src/auth/passkey-routes.ts", "Uses session.ts and tokens.ts", false),
            ("src/http/middleware.ts", "Uses session.ts", true),
            ("test/auth/session.spec.ts", "Uses session.ts", false),
        ]
    );
    let many: Vec<String> = FILES.iter().map(|(path, _)| (*path).to_owned()).collect();
    assert_eq!(index.callers(&many, ""), []);
    assert_eq!(index.callers(&["not/there.ts".into()], ""), []);
}

#[test]
fn a_folder_names_its_index_file() {
    let index = Index::names(["src/berths/index.ts", "src/users/mod.rs", "index.ts", "", "a\\b\\Mooring.cs"]);
    assert_eq!(index.len(), 4);
    assert_eq!(index.rank("berths", &Hints::default())[0].path, "src/berths/index.ts");
    assert_eq!(index.rank("the user", &Hints::default())[0].path, "src/users/mod.rs");
    assert_eq!(index.rank("moorings", &Hints::default())[0].path, "a/b/Mooring.cs");
}

#[test]
fn names_are_looked_up_by_words_that_mean_something() {
    assert_eq!(
        search_words("Please add rate limits to createSession and the berths"),
        ["rate", "limit", "session", "berth"]
    );
    assert_eq!(search_words("address the status"), ["address", "status"]);
    assert!(search_words(&"word1 other2 thing3 more4 ".repeat(50)).len() <= 10);
}

#[test]
fn paths_are_told_from_the_project_folder() {
    let table = [
        (r"C:\work\harbor\src\a.ts", r"C:\work\harbor", "src/a.ts"),
        (r"c:\Work\harbor\src\a.ts", r"C:\work\harbor\", "src/a.ts"),
        ("/home/me/app/src/a.ts", "/home/me/app", "src/a.ts"),
        ("/home/me/app2/a.ts", "/home/me/app", "/home/me/app2/a.ts"),
        ("./src/a.ts", "", "src/a.ts"),
        ("é/a.ts", "ab", "é/a.ts"),
    ];
    for (path, directory, expected) in table {
        assert_eq!(relative(path, directory), expected);
    }
}

#[test]
fn small_words_for_sizes_and_mentions() {
    assert_eq!([0, 999, 1000, 12_001, 2_500_000].map(size_label), ["0 bytes", "999 bytes", "1 KB", "13 KB", "2.5 MB"]);
    assert_eq!(mentions(["a.ts", "b c.ts"]), "@a.ts @b c.ts");
}

#[test]
fn the_demo_session_shows_what_agents_touched() {
    let seed = demo::seed(1_800_000_000_000.0);
    let mut hints = Hints::default();
    touched(seed.messages.iter().flat_map(|(_, messages)| messages), r"C:\work\harbor", &mut hints);
    assert!(hints.read.contains("src/auth/session.ts"));
    assert!(hints.edited.contains("src/auth/passkey-routes.ts"));
    let index = Index::new(&seed.files, &seed.nodes, &seed.edges);
    let rows = index.rank("Expire booking holds after ten minutes", &hints);
    assert_eq!(rows[0].path, "src/bookings/hold-expiry.ts", "{rows:#?}");
}

#[test]
fn hostile_drafts_are_only_slow_text() {
    let index = index();
    let long = "session é@src/auth/ü\r\n@ 🦀 x_y ".repeat(20_000);
    assert_eq!(index.rank(&long, &Hints::default())[0].path, "src/auth/session.ts");
    index.rank(&"@".repeat(50_000), &Hints::default());
}
