use banyan_client::insight::case::{Case, Record};
use banyan_client::insight::sample;
use banyan_client::insight::waste::{Finding, Kind, Report, habits, report, rules};
use banyan_client::*;
use serde_json::{Value, json};

const NOW: f64 = 1_790_000_000_000.0;
/// A moment after everything the demo's script does.
const LATER: f64 = NOW + 200_000.0;

struct Agent(Record);

impl Agent {
    fn new(id: &str, parent: Option<&str>) -> Self {
        let info = SessionInfo {
            id: id.into(),
            parent: parent.map(Into::into),
            project: String::new(),
            agent: Some(id.into()),
            model: None,
            cost: 0.0,
            tokens: Tokens::default(),
            outcome: None,
            time: SessionTime::default(),
            title: Some(format!("Task of {id}")),
            metadata: Default::default(),
            revert: None,
            location: Location { directory: "/w".into() },
        };
        Self(Record { info, messages: Vec::new(), partial: false })
    }

    fn message(mut self, at: f64, completed: Option<f64>, body: MessageBody) -> Self {
        let id = format!("m{at}").as_str().into();
        self.0.messages.push(Message { id, time: MessageTime { created: at, streamed: None, completed }, body });
        self
    }

    fn user(self, at: f64, text: &str) -> Self {
        self.message(at, None, MessageBody::User { text: text.into(), files: Vec::new() })
    }

    /// A message of `cost` dollars that lasts ten seconds.
    fn step(self, at: f64, cost: f64, content: Vec<Part>) -> Self {
        let tokens = Some(Tokens { input: 10_000.0, ..Default::default() });
        let body = Assistant { content, cost: Some(cost), tokens, ..Default::default() };
        self.message(at, Some(at + 10_000.0), MessageBody::Assistant(body))
    }

    fn say(self, at: f64, text: &str) -> Self {
        self.step(at, 1.0, vec![Part::Text { text: text.into() }])
    }
}

fn call(at: f64, name: &str, input: Value, output: &str, metadata: Value) -> Part {
    let content = vec![ToolContent::Text { text: output.into() }];
    let state = ToolState::Completed { input, content, metadata };
    let time = PartTime { created: at, ran: Some(at), completed: Some(at + 5_000.0) };
    Part::Tool(Box::new(ToolPart { id: format!("c{at}{name}"), name: name.into(), state, time }))
}

fn read(at: f64, path: &str) -> Part {
    call(at, "read", json!({"path": path}), "text", json!({}))
}

fn shell(at: f64, command: &str, exit: i64, output: &str) -> Part {
    call(at, "shell", json!({"command": command}), output, json!({"exit": exit}))
}

fn edit(at: f64, path: &str, patch: &str) -> Part {
    call(at, "edit", json!({"path": path}), "", json!({"files": [{"file": path, "patch": patch}]}))
}

fn case(agents: Vec<Agent>) -> Case {
    Case { records: agents.into_iter().map(|agent| agent.0).collect() }
}

fn look(agents: Vec<Agent>) -> Report {
    report(&case(agents), 1e9)
}

fn past(id: &str) -> Report {
    let cases = sample::cases(NOW);
    report(cases.iter().find(|case| case.root().is_some_and(|root| &*root.info.id == id)).expect(id), LATER)
}

fn of(report: &Report, kind: Kind) -> Vec<&Finding> {
    report.findings.iter().filter(|finding| finding.kind == kind).collect()
}

fn kinds(report: &Report) -> Vec<Kind> {
    let mut kinds: Vec<Kind> = report.findings.iter().map(|finding| finding.kind).collect();
    kinds.sort();
    kinds
}

fn close(a: f64, b: f64) -> bool {
    (a - b).abs() < 1e-9
}

#[test]
fn the_same_failure_three_times_costs_the_two_extra_runs() {
    let report = past("ses_past_webhooks");
    let found = of(&report, Kind::SameFailure);
    assert_eq!(found.len(), 1);
    assert!(found[0].text.contains("ran 3 times") && found[0].text.contains("failed the same way"));
    assert_eq!(found[0].evidence.len(), 3);
    // Two runs of 14 s, each with 2 s to finish its message.
    assert!((found[0].time - 32_000.0).abs() < 1.0, "{}", found[0].time);
    assert!(found[0].cost > 0.0);
    let stopped = of(&report, Kind::Unfinished);
    assert!(stopped[0].text.contains("last check was failing"));
    assert_eq!((stopped[0].time, stopped[0].cost), (0.0, 0.0));
}

#[test]
fn a_run_after_an_edit_or_with_another_result_is_not_waste() {
    let lead = |second: Part, third: Part| {
        let lead = Agent::new("lead", None).step(0.0, 1.0, vec![shell(0.0, "bun test", 1, "1 fail in 12ms")]);
        look(vec![lead.step(10_000.0, 1.0, vec![second]).step(20_000.0, 1.0, vec![third])])
    };
    let fail = |at: f64, output: &str| shell(at, "bun test", 1, output);
    assert_eq!(kinds(&lead(edit(10_000.0, "a.ts", "+line one"), fail(20_000.0, "1 fail in 9ms"))), []);
    assert_eq!(kinds(&lead(read(10_000.0, "a.ts"), fail(20_000.0, "2 fail"))), []);
    assert_eq!(kinds(&lead(read(10_000.0, "a.ts"), shell(20_000.0, "bun test", 0, "1 pass"))), []);
    // Only the durations differ.
    assert_eq!(kinds(&lead(read(10_000.0, "a.ts"), fail(20_000.0, "1 fail in 9ms"))), [Kind::SameFailure]);
}

#[test]
fn an_edit_rewritten_by_the_next_one_is_found() {
    let report = past("ses_past_session_cookie");
    let found = of(&report, Kind::Rework);
    assert_eq!(found.len(), 1);
    assert!(found[0].text.contains("src/http/middleware.ts was rewritten"));
    assert_eq!(found[0].evidence.len(), 2);
    assert!(of(&report, Kind::Unfinished)[0].text.contains("no check has looked at"));

    let undone = Agent::new("lead", None).step(0.0, 1.0, vec![edit(0.0, "a.ts", "-old text\n+new text")]).step(
        10_000.0,
        1.0,
        vec![edit(10_000.0, "a.ts", "-new text\n+old text")],
    );
    assert!(of(&look(vec![undone]), Kind::Rework)[0].text.contains("taken back"));
    let grown = Agent::new("lead", None).step(0.0, 1.0, vec![edit(0.0, "a.ts", "+first line\n+second line\n+}")]).step(
        10_000.0,
        1.0,
        vec![edit(10_000.0, "a.ts", "-}\n+third line\n+}")],
    );
    assert_eq!(kinds(&look(vec![grown])), []);
}

#[test]
fn reading_again_counts_only_while_nothing_changed() {
    let lead = |middle: Part, last: Part| {
        let lead = Agent::new("lead", None).step(0.0, 1.0, vec![read(0.0, "/w/a.ts")]);
        look(vec![lead.step(10_000.0, 1.0, vec![middle]).step(20_000.0, 1.0, vec![last])])
    };
    let again = lead(read(10_000.0, "b.ts"), read(20_000.0, "/w/a.ts"));
    assert_eq!(kinds(&again), [Kind::Reread]);
    assert!(close(again.cost, 1.0) && close(again.time, 10_000.0));
    assert_eq!(kinds(&lead(edit(10_000.0, "a.ts", "+a new line"), read(20_000.0, "/w/a.ts"))), []);
    let other = call(20_000.0, "read", json!({"path": "/w/a.ts", "offset": 200}), "", json!({}));
    assert_eq!(kinds(&lead(read(10_000.0, "b.ts"), other)), []);

    let shortened = Agent::new("lead", None)
        .step(0.0, 1.0, vec![read(0.0, "a.ts")])
        .message(
            12_000.0,
            None,
            MessageBody::Compaction { status: String::new(), reason: String::new(), summary: String::new() },
        )
        .step(20_000.0, 1.0, vec![read(20_000.0, "a.ts")]);
    assert_eq!(kinds(&look(vec![shortened])), []);
}

#[test]
fn a_helper_whose_answer_leaves_no_mark_is_found() {
    let report = past("ses_past_holds_a");
    let found = of(&report, Kind::UnusedAgent);
    assert_eq!(found.len(), 1);
    assert!(found[0].text.contains("scout") && found[0].text.contains("seems"));
    assert!(of(&report, Kind::ReadByMany)[0].text.starts_with("orchestrator, scout and coder each read"));
    // These answers were used, or their agents changed files.
    for id in ["ses_past_reports", "ses_past_webhooks", "ses_demo_lead"] {
        assert_eq!(of(&past(id), Kind::UnusedAgent), Vec::<&Finding>::new(), "{id}");
    }
}

#[test]
fn quiet_stretches_are_one_finding_and_breaks_of_the_user_are_none() {
    let lead = Agent::new("lead", None)
        .user(0.0, "Start")
        .say(1_000.0, "One")
        .say(80_000.0, "Two")
        .say(200_000.0, "Three")
        .user(9_000_000.0, "Now the next thing")
        .say(9_001_000.0, "Four");
    let report = look(vec![lead]);
    let found = of(&report, Kind::Waiting);
    assert_eq!(found.len(), 1);
    assert!(found[0].text.contains("2 stretches"));
    assert!(close(found[0].time, 69_000.0 + 110_000.0), "{}", found[0].time);
    assert_eq!(found[0].cost, 0.0);
    // The two hours before the user wrote again are not the session's time.
    assert!(close(report.total_time, 210_000.0 + 11_000.0), "{}", report.total_time);
    assert_eq!(report.strip.len(), 2);
    assert!((report.strip[0].0 - 11.0 / 221.0).abs() < 1e-4 && (report.strip[1].1 - 200.0 / 221.0).abs() < 1e-4);
}

#[test]
fn overlapping_findings_are_counted_once() {
    // One message reads the same file again and runs the same failing command again.
    let lead = Agent::new("lead", None)
        .step(0.0, 1.0, vec![read(0.0, "a.ts"), shell(5_000.0, "bun test", 1, "1 fail")])
        .step(10_000.0, 1.0, vec![read(10_000.0, "a.ts"), shell(15_000.0, "bun test", 1, "1 fail")]);
    let helper =
        Agent::new("coder", Some("lead")).step(10_000.0, 2.0, vec![read(10_000.0, "a.ts"), read(10_000.0, "a.ts")]);
    let report = look(vec![lead, helper]);
    assert_eq!(kinds(&report), [Kind::SameFailure, Kind::Reread, Kind::Reread, Kind::ReadByMany]);
    let (time, cost): (f64, f64) =
        (report.findings.iter().map(|f| f.time).sum(), report.findings.iter().map(|f| f.cost).sum());
    assert!(time > report.time && close(cost, 3.0), "{time} {cost}");
    // The lead's second message and both of the helper's reads, once each.
    assert!(close(report.cost, 1.0 + 2.0), "{}", report.cost);
    assert!(close(report.time, 10_000.0), "{}", report.time);
    assert!(close(report.total_cost, 4.0));

    // The scout's reading of holds.ts is part of its unused work and of a file read by several.
    let report = past("ses_past_holds_a");
    let sum: f64 = report.findings.iter().map(|finding| finding.cost).sum();
    let largest = report.findings.iter().map(|finding| finding.cost).fold(0.0, f64::max);
    assert!(sum > report.cost + 1e-6 && report.cost > largest, "{sum} {}", report.cost);
}

#[test]
fn totals_never_pass_the_whole_at_any_moment() {
    for case in sample::cases(NOW) {
        let title = case.root().map(Record::title).unwrap_or_default().to_owned();
        let Some((from, to)) = case.span() else { continue };
        for part in 0..=10 {
            let moment = from + (to - from) * f64::from(part) / 10.0;
            let found = report(&case.clone().at(moment), moment);
            assert!(found.time <= found.total_time + 1.0 && found.cost <= found.total_cost + 1e-9, "{title} at {part}");
            assert!(found.findings.iter().all(|one| one.time <= found.time + 1.0 && one.cost <= found.cost + 1e-9));
            assert!(found.findings.iter().flat_map(|one| &one.evidence).all(|step| step.at <= moment));
        }
    }
    // The end is not known while looking at the middle.
    let cases = sample::history(NOW);
    let (from, to) = cases[2].span().unwrap_or_default();
    let middle = (from + to) / 2.0;
    assert_eq!(of(&report(&cases[2].clone().at(middle), middle), Kind::Unfinished), Vec::<&Finding>::new());
}

#[test]
fn wrong_input_and_provider_errors_are_told_apart() {
    let error = |at: f64, name: &str, message: &str| {
        let error = StructuredError { message: message.into(), ..Default::default() };
        let state =
            ToolState::Error { input: json!({"path": "a.ts"}), error, content: Vec::new(), metadata: Value::Null };
        let time = PartTime { created: at, ran: Some(at), completed: Some(at + 1_000.0) };
        Part::Tool(Box::new(ToolPart { id: format!("c{at}"), name: name.into(), state, time }))
    };
    let limited = StructuredError { message: "Rate limited.\nTry later".into(), ..Default::default() };
    let retry = Some(Retry { attempt: 3, at: 34_000.0, error: limited });
    let lead = Agent::new("lead", None)
        .step(0.0, 1.0, vec![error(0.0, "edit", "oldString was not found")])
        .step(10_000.0, 1.0, vec![error(10_000.0, "edit", "oldString was not found")])
        .step(20_000.0, 1.0, vec![error(20_000.0, "edit", "The user rejected permission")])
        .message(30_000.0, Some(40_000.0), MessageBody::Assistant(Assistant { retry, ..Default::default() }));
    let report = look(vec![lead]);
    assert_eq!(kinds(&report), [Kind::BadInput, Kind::Provider]);
    assert_eq!(
        of(&report, Kind::BadInput)[0].text,
        "edit by lead failed twice because of its input: oldString was not found"
    );
    let provider = of(&report, Kind::Provider)[0];
    assert!(provider.text.contains("3 times") && provider.text.contains("Rate limited."));
    assert!(close(provider.time, 4_000.0));
}

#[test]
fn long_output_counts_when_nothing_in_it_comes_up_again() {
    let output: String = (0..2_000).map(|ix| format!("warning number{ix} deprecated_helper\n")).collect();
    let lead = |end: &str| {
        let lead = Agent::new("lead", None).step(0.0, 1.0, vec![shell(0.0, "bun install", 0, &output)]);
        look(vec![lead.say(10_000.0, end)])
    };
    let unused = lead("Everything is set up.");
    let found = of(&unused, Kind::Bulky);
    assert_eq!(found.len(), 1);
    // Its own message, and the next one, which had to carry it along.
    assert!(found[0].cost > 1.0 && found[0].cost <= 2.0, "{}", found[0].cost);
    assert_eq!(kinds(&lead("The deprecated helper gives a warning each time.")), []);
}

#[test]
fn habits_and_rules_come_from_all_sessions() {
    let reports: Vec<Report> = sample::cases(NOW).iter().map(|case| report(case, LATER)).collect();
    let habits = habits(&reports);
    assert_eq!(habits[0].kind, Kind::Waiting);
    assert!(habits.windows(2).all(|pair| pair[0].sessions >= pair[1].sessions));
    let text = rules(&habits.iter().map(|habit| habit.kind).collect::<Vec<_>>());
    assert_eq!(text.lines().filter(|line| line.starts_with("- ")).count(), habits.len());
    for kind in Kind::ALL {
        assert!(!kind.advice().contains(['!', '\u{2014}']) && kind.advice().ends_with('.'));
    }
}

#[test]
fn an_empty_session_lost_nothing() {
    assert_eq!(report(&Case::default(), NOW), Report::default());
    let quiet = look(vec![Agent::new("lead", None).user(0.0, "Hello")]);
    assert_eq!((quiet.findings.len(), quiet.total_time), (0, 0.0));
}
