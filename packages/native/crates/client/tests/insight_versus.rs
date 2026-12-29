use std::sync::Arc;

use banyan_client::insight::case::Case;
use banyan_client::insight::sample;
use banyan_client::insight::versus::{Fit, Mark, Pick, Twin, Versus, answer, is_test, pick, ranked};
use banyan_client::{Outcome, ToolKind, ToolPart, ToolState};
use serde_json::json;

const NOW: f64 = 1_790_000_000_000.0;

fn cases() -> Vec<Arc<Case>> {
    sample::cases(NOW).into_iter().map(Arc::new).collect()
}

fn case(root: &str) -> Case {
    let found = sample::cases(NOW).into_iter().find(|case| case.root().is_some_and(|lead| &*lead.info.id == root));
    found.expect("the demo has this session")
}

fn versus(left: &str, right: &str) -> Versus {
    Versus::build(&case(left), &case(right), NOW, |tool| tool.name.clone()).expect("both have a lead")
}

fn root(case: &Case) -> &str {
    case.root().map_or("", |root| &root.info.id)
}

#[test]
fn two_attempts_at_one_request_find_each_other() {
    let cases = cases();
    for open in [None, Some("ses_demo_lead"), Some("ses_past_holds_a")] {
        let (left, right, how) = pick(&cases, open).expect("there is a pair");
        assert_eq!((root(&cases[left]), root(&cases[right])), ("ses_past_holds_a", "ses_past_holds_b"));
        assert_eq!(how, if open == Some("ses_past_holds_a") { Pick::Open } else { Pick::Closest });
    }
    let (left, right, _) = pick(&cases, Some("ses_past_holds_b")).expect("there is a pair");
    assert_eq!((root(&cases[left]), root(&cases[right])), ("ses_past_holds_b", "ses_past_holds_a"));
    assert_eq!(pick(&cases[..1], None), None);
    assert_eq!(pick(&[], Some("x")), None);
}

#[test]
fn the_list_to_choose_from_starts_with_the_most_similar() {
    let cases = cases();
    let order = ranked(&cases, &case("ses_past_holds_b"));
    assert_eq!(order.len(), cases.len() - 1);
    assert_eq!(root(&cases[order[0]]), "ses_past_holds_a");
}

#[test]
fn the_numbers_come_from_every_agent() {
    let versus = versus("ses_past_holds_a", "ses_past_holds_b");
    assert!(versus.same_request);
    let (a, b) = (&versus.left, &versus.right);
    assert_eq!((a.agents, b.agents), (4, 1));
    assert_eq!((a.tests.all, a.tests.failed), (4, 2));
    assert_eq!((b.tests.all, b.tests.failed), (1, 0));
    assert_eq!(a.failed, 3, "a failed type check is a failed step but no test");
    assert_eq!((a.outcome, b.outcome), (Some(Outcome::Succeeded), Some(Outcome::Succeeded)));
    assert_eq!((a.models.len(), b.models.len()), (2, 1));
    assert!(a.cost > b.cost && a.took > b.took && a.tokens.total() > b.tokens.total());
    assert!(!a.running && !b.running);
    assert_eq!((b.additions, b.deletions), (10, 2));
}

#[test]
fn files_show_who_changed_them() {
    let versus = versus("ses_past_holds_a", "ses_past_holds_b");
    let paths = |both: bool| {
        let files = versus.files.iter().filter(move |file| file.both() == both);
        files.map(|file| file.path.as_str()).collect::<Vec<_>>()
    };
    assert_eq!(paths(true), ["src/bookings/holds.ts", "test/bookings/holds.spec.ts"]);
    assert_eq!(paths(false), ["src/bookings/availability.ts", "src/db/schema.prisma"]);
    let holds = versus.files.iter().find(|file| file.path == "src/bookings/holds.ts").expect("both changed it");
    assert_eq!(holds.left.map(|change| change.edits), Some(2));
}

#[test]
fn the_fork_is_where_they_committed_to_different_ways() {
    let versus = versus("ses_past_holds_a", "ses_past_holds_b");
    let fork = versus.fork.expect("they went different ways");
    assert_eq!(fork.common, ["read"], "both had read holds.ts, in another order");
    let left = &versus.left.steps[fork.left.step.expect("the first went on")];
    let right = &versus.right.steps[fork.right.step.expect("the second went on")];
    assert_eq!((left.kind, right.kind), (ToolKind::Agent, ToolKind::Edit));
    assert_eq!(right.target, "src/db/schema.prisma");
    assert!(fork.left.thought && fork.left.reason.is_some_and(|text| text.contains("recheck inside the transaction")));
    assert!(fork.right.thought && fork.right.reason.is_some_and(|text| text.contains("let the database refuse")));
}

#[test]
fn every_step_stands_in_its_lane_once_and_in_order() {
    let all = cases();
    for left in all.iter().take(8) {
        for right in all.iter().take(8) {
            let versus = Versus::build(left, right, NOW, |tool| tool.name.clone()).expect("both have a lead");
            let lane = |of: fn(&banyan_client::insight::versus::Pair) -> Option<usize>| {
                versus.pairs.iter().filter_map(of).collect::<Vec<_>>()
            };
            assert_eq!(lane(|pair| pair.left), (0..versus.left.steps.len()).collect::<Vec<_>>());
            assert_eq!(lane(|pair| pair.right), (0..versus.right.steps.len()).collect::<Vec<_>>());
            for pair in versus.pairs.iter().filter(|pair| pair.fit != Fit::Apart) {
                let (Some(a), Some(b)) = (pair.left, pair.right) else { panic!("a match has two sides") };
                assert_eq!(versus.left.steps[a].kind, versus.right.steps[b].kind);
            }
            if root(left) == root(right) {
                assert_eq!((versus.fork, versus.same), (None, versus.left.steps.len()));
            }
        }
    }
}

#[test]
fn a_file_both_changed_shows_the_same_lines_side_by_side() {
    let (a, b) = (case("ses_past_holds_a"), case("ses_past_holds_b"));
    let twin = Twin::build(&a, &b, "src/bookings/holds.ts");
    assert_eq!(twin.shared, 2, "both removed the early check and the plain insert");
    assert!(twin.changed.0 >= twin.shared && twin.changed.1 >= twin.shared);
    assert_eq!(twin.missing, 0);
    let left: Vec<usize> = twin.rows.iter().filter_map(|row| row.0).collect();
    let right: Vec<usize> = twin.rows.iter().filter_map(|row| row.1).collect();
    assert_eq!(left, (0..twin.left.len()).collect::<Vec<_>>());
    assert_eq!(right, (0..twin.right.len()).collect::<Vec<_>>());
    assert_eq!(twin.left.iter().filter(|line| line.mark == Mark::Edit).count(), 2);
    let alone = Twin::build(&a, &b, "src/db/schema.prisma");
    assert!(alone.left.is_empty() && !alone.right.is_empty() && alone.rows.len() == alone.right.len());
}

#[test]
fn only_test_runners_count_as_tests() {
    let shell = |command: &str| {
        let state = ToolState::Running { input: json!({ "command": command }), metadata: json!({}) };
        is_test(&ToolPart { id: "1".into(), name: "shell".into(), state, time: Default::default() })
    };
    for command in ["bun test src", "cd app && npm run test:unit", "pytest -q", "CI=1 cargo test", "npx vitest run"] {
        assert!(shell(command), "{command}");
    }
    for command in ["git commit -m test", "cat test", "bun run typecheck", "ls test", ""] {
        assert!(!shell(command), "{command}");
    }
}

#[test]
fn the_answer_is_the_last_thing_the_lead_said() {
    let case = case("ses_past_holds_b");
    assert!(answer(&case).is_some_and(|text| text.ends_with("The new test passes.")));
    assert_eq!(answer(&Case::default()), None);
    assert!(Versus::build(&case, &Case::default(), NOW, |tool| tool.name.clone()).is_none());
}
