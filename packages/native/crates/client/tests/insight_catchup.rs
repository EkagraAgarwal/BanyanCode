use std::sync::Arc;

use banyan_client::insight::case::Case;
use banyan_client::insight::catchup::{Ask, Need, State, digest, size, text};
use banyan_client::insight::sample;
use banyan_client::*;

const NOW: f64 = 1_790_000_000_000.0;
const HOUR: f64 = 3_600_000.0;

fn cases() -> Vec<Arc<Case>> {
    sample::history(NOW).into_iter().map(Arc::new).collect()
}

fn since(hours: f64) -> Ask {
    Ask { now: NOW, since: Some(NOW - hours * HOUR), ..Default::default() }
}

fn need(session: &str, root: &str) -> Need {
    let text = "Allow this migration command?".into();
    Need { session: session.into(), root: root.into(), title: "A title".into(), text }
}

#[test]
fn what_needs_the_user_comes_first() {
    let digest = digest(&cases(), &since(72.0));
    let states: Vec<State> = digest.rows.iter().map(|row| row.state).collect();
    assert_eq!(states, [State::Failed, State::Stopped, State::Finished, State::Finished, State::Finished]);
    assert_eq!(
        digest.headline,
        "One session failed, one was stopped and three finished. Ten files changed, and $0.32 was spent."
    );
    let failed = &digest.rows[0];
    assert_eq!(failed.failing.as_deref(), Some("bun test test/payments/webhooks.spec.ts"));
    assert_eq!(size(failed).as_deref(), Some("2 files, +3 -1"));
    assert_eq!(failed.last.as_ref().unwrap().0, "The webhook handler checks v2 signatures now.");
    assert_eq!(failed.agents.len(), 1);
}

#[test]
fn only_what_is_newer_than_the_last_look_counts() {
    let all = cases();
    assert_eq!(digest(&all, &since(24.0)).rows.len(), 2);
    assert_eq!(digest(&all, &since(1.0)).headline, "Nothing new happened.");
    assert_eq!(digest(&all, &since(1.0)).quiet, 5);

    // The user looked in the middle of the first session, and at no other one.
    let root = all[0].root().unwrap();
    let start = root.info.time.created;
    let mut ask = Ask { now: NOW, fallback: NOW - HOUR, ..Default::default() };
    ask.viewed.insert(root.info.id.clone(), start + 3.0 * 60_000.0);
    let digest = digest(&all, &ask);
    assert_eq!((digest.rows.len(), digest.quiet, digest.unknown), (1, 4, 0));
    let row = &digest.rows[0];
    assert!(row.known);
    assert_eq!(row.agents.iter().map(|agent| agent.agent.as_str()).collect::<Vec<_>>(), ["tester"]);
    assert!(row.cost > 0.0 && row.cost < root.info.cost + 0.08);
    let (_, at) = row.unseen.clone().unwrap();
    assert!(at > row.since && at < start + 5.0 * 60_000.0);
}

#[test]
fn open_requests_lead_the_list_even_when_nothing_else_is_known() {
    let mut ask = since(1.0);
    let root = cases()[3].root().unwrap().info.id.clone();
    ask.needs = vec![need(&format!("{root}_scout"), &root), need("ses_x_child", "ses_x"), need("ses_x", "ses_x")];
    let digest = digest(&cases(), &ask);
    assert_eq!(digest.rows.len(), 2);
    assert!(digest.rows.iter().all(|row| row.state == State::Waiting && row.unseen.is_none()));
    assert!(digest.headline.starts_with("Two sessions wait for you."));
    let known = digest.rows.iter().find(|row| row.session == root).unwrap();
    assert_eq!(known.agents[0].state, State::Waiting);
    assert_eq!(digest.rows.iter().find(|row| &*row.session == "ses_x").unwrap().reasons.len(), 2);
}

#[test]
fn work_that_goes_on_is_not_called_finished() {
    let case = Case::from_store(&sample::demo_store(NOW), "ses_demo_lead").unwrap();
    let mut ask = since(1.0);
    ask.live.insert("ses_demo_server".into());
    let digest = digest(&[Arc::new(case)], &ask);
    assert_eq!(digest.rows[0].state, State::Running);
    assert!(digest.headline.starts_with("One session is still running."), "{}", digest.headline);
}

#[test]
fn an_ending_question_is_noticed() {
    let mut case = sample::history(NOW).remove(1);
    let last = case.records[0].messages.last_mut().unwrap();
    if let MessageBody::Assistant(step) = &mut last.body {
        step.content.push(Part::Text {
            text: "The index is in.\n\nIt has token=abcd1234 set. Should I drop the old one for token=abcd1234?".into(),
        });
    }
    let digest = digest(&[Arc::new(case)], &since(72.0));
    assert_eq!(digest.rows[0].state, State::Asked);
    assert_eq!(digest.rows[0].last.as_ref().unwrap().0, "Should I drop the old one for token=abcd1234?");
    let copied = text(&digest, NOW, "in the last 3 days");
    assert!(copied.contains("Ended with a question") && !copied.contains("abcd1234"), "{copied}");
}
