use banyan_client::insight::case::Case;
use banyan_client::insight::ledger::{Basis, Ledger, MINUTE, Outlook};
use banyan_client::insight::sample;
use banyan_client::insight::window::{Kind, Window, prompt};
use banyan_client::{MessageBody, ModelInfo, Store};

const NOW: f64 = 1_790_000_000_000.0;

fn close(a: f64, b: f64) -> bool {
    (a - b).abs() <= 1e-6 * a.abs().max(b.abs()).max(1.0)
}

fn models() -> Vec<ModelInfo> {
    sample::demo_store(NOW).models
}

fn end(case: &Case) -> f64 {
    case.span().map_or(NOW, |span| span.1)
}

/// The same session on a plan that charges nothing per step.
fn free(mut case: Case) -> Case {
    for record in &mut case.records {
        record.info.cost = 0.0;
        for message in &mut record.messages {
            if let MessageBody::Assistant(assistant) = &mut message.body {
                assistant.cost = Some(0.0);
            }
        }
    }
    case
}

#[test]
fn every_split_adds_up_to_the_steps() {
    for case in sample::cases(NOW) {
        let ledger = Ledger::of(&case, end(&case), &models());
        let total = ledger.steps_cost;
        assert!(total > 0.0);
        assert!(close(total, ledger.agents.iter().map(|agent| agent.sum.cost).sum()));
        assert!(close(total, ledger.models.iter().map(|model| model.sum.cost).sum()));
        assert!(close(total, ledger.purposes.iter().map(|purpose| purpose.cost()).sum()));
        assert!(close(total, ledger.curve.total(ledger.curve.at.len() - 1)));
        assert!(close(ledger.tokens.total(), ledger.purposes.iter().map(|purpose| purpose.tokens()).sum()));
    }
}

#[test]
fn a_window_adds_up_to_the_tokens_the_server_reports() {
    for case in sample::cases(NOW) {
        for record in &case.records {
            let window = Window::of(record, &models());
            for step in window.steps.iter().filter(|step| step.reported()) {
                let sent = step.tokens.as_ref().map(prompt).unwrap_or_default();
                assert!(close(sent, step.total()), "{sent} is not {}", step.total());
                let shares: f64 = step.sent_share.iter().chain(&step.wrote_share).sum();
                assert!(close(shares, 1.0));
            }
        }
    }
}

#[test]
fn says_what_the_steps_do_not_explain() {
    let case = sample::finished_case(NOW);
    let ledger = Ledger::of(&case, end(&case), &models());
    let gap = ledger.gap().expect("the demo's totals are above its steps");
    assert!(close(gap, ledger.session_cost - ledger.steps_cost));
    assert!(close(gap, ledger.agents.iter().map(|agent| agent.gap).sum()));

    let whole = &sample::history(NOW)[0];
    assert_eq!(Ledger::of(whole, end(whole), &models()).gap(), None);
}

#[test]
fn a_plan_without_charges_falls_back_to_catalogue_prices() {
    let case = free(sample::history(NOW).remove(0));
    let listed = Ledger::of(&case, end(&case), &models());
    assert_eq!(listed.basis, Basis::Listed);
    assert!(listed.steps_cost > 0.0 && close(listed.steps_cost, listed.free_listed));
    assert_eq!(listed.free, listed.steps);

    let unknown = Ledger::of(&case, end(&case), &[]);
    assert_eq!(unknown.basis, Basis::Unknown);
    assert_eq!(unknown.steps_cost, 0.0);
    assert!(unknown.savings.is_none() && unknown.swaps.is_empty());
    assert!(unknown.purposes.iter().all(|purpose| purpose.tokens() > 0.0 && purpose.peak.is_some()));
}

#[test]
fn the_cache_saves_the_difference_in_price() {
    let case = sample::history(NOW).remove(1);
    let savings = Ledger::of(&case, end(&case), &models()).savings.expect("the demo models have prices");
    assert!(savings.full > savings.paid && savings.paid > 0.0);
    assert!(savings.hits > 0.0 && savings.hits < 1.0);
    assert_eq!(savings.unpriced, 0);

    let mut models = models();
    models.iter_mut().flat_map(|model| &mut model.cost).for_each(|cost| cost.cache.read = 0.0);
    assert!(Ledger::of(&case, end(&case), &models).savings.is_none());
}

#[test]
fn a_budget_runs_out_at_the_recent_pace() {
    let case = sample::history(NOW).remove(0);
    let ledger = Ledger::of(&case, end(&case), &models());
    assert!(ledger.pace.recent > 0.0 && !ledger.pace.idle);
    let left = ledger.pace.recent * 12.0;
    let Outlook::Lasts { minutes, .. } = ledger.outlook(ledger.steps_cost + left, ledger.steps_cost) else {
        panic!("money is being spent")
    };
    assert!(close(minutes, 12.0));
    assert!(matches!(ledger.outlook(0.01, 0.03), Outlook::Over { by } if close(by, 0.02)));

    let later = Ledger::of(&case, end(&case) + 30.0 * MINUTE, &models());
    assert!(later.pace.idle);
    assert!(close(later.pace.whole, ledger.pace.whole));
    assert_eq!(later.outlook(5.0, 1.0), Outlook::Holding { left: 4.0 });
}

#[test]
fn the_same_tokens_are_priced_on_every_model() {
    let case = sample::finished_case(NOW);
    let mut models = models();
    models[2].limit.context = 1_000.0;
    models[3].cost.clear();
    models[4].enabled = false;
    let ledger = Ledger::of(&case, end(&case), &models);
    assert_eq!(ledger.swaps.len(), models.len() - 2);
    assert!(ledger.swaps.windows(2).all(|pair| pair[0].cost <= pair[1].cost));
    assert!(ledger.swaps.iter().any(|swap| swap.used));
    assert!(ledger.swaps.iter().find(|swap| swap.model.id == models[2].id).is_some_and(|swap| swap.small));
}

#[test]
fn looking_back_counts_only_what_had_finished() {
    let case = sample::finished_case(NOW);
    let (from, to) = case.span().expect("the demo has messages");
    let moment = from + (to - from) * 0.5;
    let then = Ledger::of(&case.clone().at(moment), moment, &models());
    let now = Ledger::of(&case, to, &models());
    assert!(then.steps_cost < now.steps_cost);
    assert!(then.open > 0);
    assert!(then.curve.at.iter().all(|at| *at <= moment));
}

#[test]
fn the_curve_only_rises_and_long_lists_share_a_band() {
    let mut case = sample::history(NOW).remove(0);
    for copy in 0..10 {
        let mut record = case.records[1].clone();
        record.info.id = format!("copy_{copy}").as_str().into();
        case.records.push(record);
    }
    let ledger = Ledger::of(&case, end(&case), &models());
    assert_eq!(ledger.curve.bands.len(), banyan_client::insight::ledger::BANDS);
    assert_eq!(ledger.curve.bands.iter().filter(|band| band.record.is_none()).count(), 1);
    for band in &ledger.curve.bands {
        assert!(band.spent.windows(2).all(|pair| pair[1] >= pair[0] - 1e-12));
    }
    assert!(close(ledger.steps_cost, ledger.curve.total(ledger.curve.at.len() - 1)));
}

#[test]
fn nothing_to_count_is_not_an_error() {
    let ledger = Ledger::of(&Case::default(), NOW, &models());
    assert_eq!((ledger.steps, ledger.steps_cost), (0, 0.0));
    assert!(ledger.curve.at.is_empty() && ledger.swaps.is_empty() && ledger.gap().is_none());
    assert!(Case::from_store(&Store::default(), "none").is_none());
}

#[test]
fn thinking_and_reading_are_told_apart() {
    let case = sample::history(NOW).remove(0);
    let ledger = Ledger::of(&case, end(&case), &models());
    let of = |kind: Kind| ledger.purposes.iter().find(|purpose| purpose.kind == kind);
    assert!(of(Kind::Thinking).is_some_and(|purpose| purpose.wrote > 0.0));
    assert!(of(Kind::Read).is_some_and(|purpose| purpose.sent > purpose.wrote));
    assert!(of(Kind::Prompt).is_some_and(|purpose| purpose.wrote == 0.0));
}

#[test]
fn a_step_that_was_cut_off_does_not_run_forever() {
    let mut case = sample::history(NOW).remove(0);
    let last = case.records[0].messages.last_mut().expect("the lead has steps");
    last.time.completed = None;
    let started = last.time.created;
    let soon = Ledger::of(&case, started + MINUTE, &models());
    let later = Ledger::of(&case, started + 24.0 * 60.0 * MINUTE, &models());
    assert!(soon.open == 1 && !soon.pace.idle);
    assert!(later.open == 0 && later.pace.idle);
    assert!(later.curve.at.last().is_some_and(|at| *at < started + 60.0 * MINUTE));
}
