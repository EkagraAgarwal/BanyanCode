use banyan_client::insight::case::Case;
use banyan_client::insight::gantt::{Block, Chart, Link, View, Work, clock, fold};
use banyan_client::insight::sample;
use banyan_client::{Id, ToolKind, ToolPart};

const NOW: f64 = 1_790_000_000_000.0;

fn past(root: &str) -> Case {
    let found = sample::history(NOW).into_iter().find(|case| case.root().is_some_and(|lead| &*lead.info.id == root));
    found.expect("the demo has this session")
}

fn chart(case: &Case) -> Chart {
    Chart::build(case, NOW, None, |tool: &ToolPart| tool.name.clone())
}

fn agents<'a>(chart: &'a Chart, chain: &[Link]) -> Vec<&'a str> {
    let mut agents: Vec<&str> = chain.iter().map(|link| chart.rows[link.row].agent.as_str()).collect();
    agents.dedup();
    agents
}

fn covers(chart: &Chart) {
    let span = chart.span().expect("work was done");
    assert!(chart.chain.windows(2).all(|pair| (pair[0].to - pair[1].from).abs() < 600.0), "the chain has no holes");
    assert!(chart.chain.first().is_none_or(|first| first.from - span.from < 600.0));
    assert!(chart.chain.last().is_none_or(|last| (last.to - span.to).abs() < 1.0));
    assert!(chart.chain.iter().all(|link| link.took() > 0.0));
}

#[test]
fn the_chain_goes_through_the_agents_the_lead_waited_for() {
    let chart = chart(&past("ses_past_holds_a"));
    covers(&chart);
    assert_eq!(chart.rows.len(), 4);
    assert_eq!(agents(&chart, &chart.chain), ["orchestrator", "coder", "orchestrator", "tester", "orchestrator"]);
    let scout = chart.rows.iter().position(|row| row.agent == "scout");
    assert!(chart.chain.iter().all(|link| Some(link.row) != scout));
    assert!(chart.chain_work() < chart.agent_time);
    assert!(chart.short.len() <= 14 && chart.short.iter().map(|link| link.steps).sum::<usize>() == chart.chain.len());
    assert!(chart.together > 0.0 && chart.peak == 2);
    let (failed, took) = chart.chain_failures();
    assert_eq!(failed, 3);
    assert!((took - 33_000.0).abs() < 1.0);
}

#[test]
fn work_that_builds_on_other_work_is_not_called_independent() {
    assert_eq!(chart(&past("ses_past_holds_a")).advice, None);
}

#[test]
fn two_agents_that_share_nothing_could_have_started_together() {
    let chart = chart(&past("ses_past_reports"));
    covers(&chart);
    let advice = chart.advice.clone().expect("the writer used nothing from the scout");
    assert_eq!(chart.rows[chart.handoffs[advice.first].to_row].agent, "scout");
    assert_eq!(chart.rows[chart.handoffs[advice.second].to_row].agent, "writer");
    let writer = &chart.handoffs[advice.second];
    assert!(advice.saved > 5_000.0 && advice.saved <= writer.last - writer.at);
}

#[test]
fn one_agent_is_its_own_chain() {
    let chart = chart(&past("ses_past_session_cookie"));
    covers(&chart);
    assert_eq!((chart.rows.len(), chart.together, chart.peak), (1, 0.0, 1));
    assert_eq!(chart.advice, None);
    let known = chart.chain_work() + chart.nobody;
    assert!((known - chart.total()).abs() < 600.0);
}

#[test]
fn a_call_that_waits_hands_the_chain_to_its_agent() {
    let mut case = past("ses_past_webhooks");
    let (_, end) = case.records[1].span().expect("the coder worked");
    let banyan_client::MessageBody::Assistant(lead) = &mut case.records[0].messages[1].body else { panic!() };
    for part in &mut lead.content {
        if let banyan_client::Part::Tool(tool) = part
            && tool.name == "task"
        {
            tool.time.completed = Some(end + 1_000.0);
        }
    }
    case.records[0].messages[1].time.completed = Some(end + 1_200.0);
    let chart = chart(&case);
    covers(&chart);
    assert_eq!(agents(&chart, &chart.chain), ["orchestrator", "coder", "orchestrator"]);
    assert_eq!(chart.peak, 1, "a waiting call is not work beside its agent");
}

#[test]
fn a_running_session_ends_now_and_grows() {
    let case = Case::from_store(&sample::demo_store(NOW), "ses_demo_lead").expect("the demo opens on it");
    let early = chart(&case);
    assert!(early.running);
    assert_eq!(early.span().map(|turn| turn.to), Some(NOW));
    let later = Chart::build(&case, NOW + 5_000.0, None, |tool| tool.name.clone());
    assert_eq!(later.total() - early.total(), 5_000.0);
    covers(&later);
    let finished = sample::finished_store(NOW);
    let case = Case::from_store(&finished, "ses_demo_lead").expect("the demo opens on it");
    let chart = Chart::build(&case, NOW + 600_000.0, None, |tool| tool.name.clone());
    let longest = chart.chain.iter().max_by(|a, b| a.took().total_cmp(&b.took())).expect("there is a chain");
    assert_eq!(longest.work, Work::Tool(ToolKind::Edit), "the long edit held everyone up, not idle time");
    let done = sample::finished_case(NOW);
    let done = Chart::build(&done, NOW + 600_000.0, None, |tool| tool.name.clone());
    assert!(!done.running);
    covers(&done);
}

#[test]
fn looking_back_never_breaks_the_chain() {
    for case in sample::cases(NOW) {
        let Some((from, to)) = case.span() else { continue };
        for step in 0..=20 {
            let moment = from + (to - from) * f64::from(step) / 20.0;
            let chart = Chart::build(&case.clone().at(moment), moment, None, |tool| tool.name.clone());
            if chart.span().is_some() {
                covers(&chart);
                assert!(chart.blocks.iter().all(|block| block.to <= moment + 1.0));
            }
        }
    }
}

#[test]
fn many_agents_keep_their_rows_and_the_last_one_sets_the_finish() {
    let mut case = past("ses_past_webhooks");
    let coder = case.records[1].clone();
    for ix in 0..24 {
        let mut copy = coder.clone();
        copy.info.id = Id::from(format!("copy_{ix}"));
        for message in &mut copy.messages {
            message.time.completed = message.time.completed.map(|at| at + f64::from(ix) * 100.0);
        }
        case.records.push(copy);
    }
    let chart = chart(&case);
    assert_eq!(chart.rows.len(), 26);
    covers(&chart);
    for row in 0..chart.rows.len() {
        let range = chart.blocks_of(row);
        assert!(!range.is_empty());
        assert!(chart.blocks[range].iter().all(|block| block.row == row));
    }
    assert!(chart.chain.iter().any(|link| &*chart.rows[link.row].id == "copy_23"));
}

#[test]
fn an_empty_session_has_no_chart() {
    let chart = chart(&Case::default());
    assert!(chart.span().is_none() && chart.rows.is_empty() && chart.chain.is_empty());
}

#[test]
fn every_request_gets_its_own_chart() {
    let mut case = past("ses_past_session_cookie");
    let shift = 3_600_000.0;
    let mut again: Vec<_> = case.records[0].messages.clone();
    for message in &mut again {
        message.time.created += shift;
        message.time.completed = message.time.completed.map(|at| at + shift);
        if let banyan_client::MessageBody::Assistant(assistant) = &mut message.body {
            assistant.content.retain(|part| matches!(part, banyan_client::Part::Text { .. }));
        }
    }
    case.records[0].messages.extend(again);
    let last = chart(&case);
    assert_eq!((last.turns.len(), last.turn), (2, 1));
    let first = Chart::build(&case, NOW, Some(0), |tool| tool.name.clone());
    assert_eq!(first.total(), chart(&past("ses_past_session_cookie")).total());
    assert!(last.total() < shift);
}

fn block(from: f64, to: f64, lane: usize, lanes: usize, work: Work) -> Block {
    Block { row: 0, lane, lanes, work, from, to, ran: None, live: false, failed: None, label: String::new() }
}

#[test]
fn the_pointer_finds_thin_blocks_and_the_right_lane() {
    let view = View::new(0.0, 100_000.0);
    let edit = Work::Tool(ToolKind::Edit);
    let blocks = [
        block(0.0, 10_000.0, 0, 1, Work::Think),
        block(10_000.0, 50_000.0, 0, 1, Work::Wait),
        block(50_000.0, 50_010.0, 0, 1, edit),
        block(60_000.0, 80_000.0, 0, 2, edit),
        block(60_000.0, 80_000.0, 1, 2, edit),
    ];
    let hit = |x, y| view.hit(&blocks, x, y, 1_000.0, 4.0);
    assert_eq!(hit(50.0, 0.5), Some(0));
    assert_eq!(hit(300.0, 0.5), Some(1));
    assert_eq!(hit(498.0, 0.5), Some(2), "a thin block is easier to hit than the wait beside it");
    assert_eq!((hit(700.0, 0.2), hit(700.0, 0.8)), (Some(3), Some(4)));
    assert_eq!(hit(950.0, 0.5), None);
}

#[test]
fn zoom_keeps_the_pointer_in_place_and_stays_inside() {
    let all = View::new(0.0, 100_000.0);
    let near = all.zoom(30_000.0, 4.0, all);
    assert!((near.length() - 25_000.0).abs() < 1e-6);
    assert!((near.x(30_000.0, 800.0) - all.x(30_000.0, 800.0)).abs() < 0.01);
    assert_eq!(near.zoom(30_000.0, 0.001, all), all);
    assert_eq!(near.shift(1e9, all).to, 100_000.0);
    assert!((near.time(near.x(31_000.0, 640.0), 640.0) - 31_000.0).abs() < 1.0);
}

#[test]
fn ticks_are_round_and_never_crowd() {
    for length in [2_000.0, 45_000.0, 390_000.0, 7_200_000.0, 9e8] {
        for width in [200.0, 460.0, 1_200.0] {
            let ticks = View::new(500.0, 500.0 + length).ticks(0.0, width, 64.0);
            assert!(ticks.windows(2).all(|pair| pair[1].0 - pair[0].0 >= 63.9), "{length} {width}");
            assert!(ticks.iter().all(|(x, _)| *x >= 0.0 && *x <= width + 0.1));
        }
    }
    assert_eq!([0.0, 90_000.0, 3_900_000.0].map(clock), ["0s", "1m 30s", "1h 05m"]);
}

#[test]
fn short_steps_of_one_agent_fold_together() {
    let link = |row, from: f64, to: f64| Link {
        row,
        work: Work::Think,
        from,
        to,
        label: "Thinking".into(),
        block: None,
        failed: false,
        steps: 1,
    };
    let chain = [link(0, 0.0, 500.0), link(0, 500.0, 501.0), link(0, 501.0, 502.0), link(1, 502.0, 503.0)];
    assert_eq!(fold(&chain, 4), chain);
    let folded = fold(&chain, 3);
    assert_eq!(folded.iter().map(|link| link.steps).collect::<Vec<_>>(), [1, 2, 1]);
    assert_eq!((folded[1].from, folded[1].to), (500.0, 502.0));
    assert_eq!(fold(&chain, 1).len(), 2, "agents are never joined");
}
