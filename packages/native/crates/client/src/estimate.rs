//! Likely cost of one new lane, from finished sessions the store already knows.
//!
//! The numbers come only from those sessions: the middle half of their costs
//! for the same model, or, when there are too few of those, other models'
//! costs scaled by the catalog price ratio and marked rough. No usable
//! session means no estimate, never a made-up one.

use crate::model::{ModelInfo, ModelRef, SessionInfo};
use crate::store::Store;

/// The middle half of earlier costs for one lane, and how many runs it rests on.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Range {
    pub low: f64,
    pub high: f64,
    pub from: usize,
    /// True when the range was scaled from other models, so it is a guess.
    pub rough: bool,
}

/// Mean input and output price from the catalog, when the model is listed there.
/// The first cost entry is the model's price; later entries, if a server ever
/// sends them, are tiers this reading does not use.
pub fn blended_price(models: &[ModelInfo], model: &ModelRef) -> Option<f64> {
    let info = models.iter().find(|candidate| candidate.id == model.id && candidate.provider == model.provider)?;
    let cost = info.cost.first()?;
    let blended = (cost.input + cost.output) / 2.0;
    blended.is_finite().then_some(blended)
}

/// Whether the catalog prices this model at nothing, as it does local models.
/// A price the catalog does not list is unknown here, not free.
pub fn is_free(models: &[ModelInfo], model: &ModelRef) -> bool {
    blended_price(models, model) == Some(0.0)
}

fn finished(info: &SessionInfo) -> bool {
    // A cost is only evidence once the run is over: a live session's cost is
    // still growing, and a session with no outcome and no idle time has not
    // finished anything yet.
    info.cost.is_finite() && info.cost > 0.0 && (info.outcome.is_some() || info.time.idle.is_some())
}

fn lane_like(info: &SessionInfo) -> bool {
    // Subagents carry their parent, and parallel lanes carry the race they
    // belong to, so both can be told from top level sessions the store knows.
    info.parent.is_some() || info.metadata.contains_key("race")
}

fn percentile(sorted: &[f64], share: f64) -> f64 {
    // Linear interpolation between the nearest ranks, so three runs give the
    // midpoints of their two gaps rather than one run's whole cost.
    let at = share * (sorted.len() - 1) as f64;
    let low = at.floor() as usize;
    let high = at.ceil() as usize;
    if low == high {
        return sorted[low];
    }
    let fraction = at - low as f64;
    sorted[low] + (sorted[high] - sorted[low]) * fraction
}

fn range_of(mut costs: Vec<f64>, rough: bool) -> Option<Range> {
    if costs.is_empty() {
        return None;
    }
    costs.sort_by(|a, b| a.total_cmp(b));
    Some(Range { low: percentile(&costs, 0.25), high: percentile(&costs, 0.75), from: costs.len(), rough })
}

/// Estimate one lane on `model` from the finished sessions given.
///
/// Subagent and lane sessions of the same model are preferred when there are
/// at least three of them, because a lane is one bounded task like they were.
/// With fewer than three same model sessions the estimate falls back to other
/// models' sessions scaled by blended price, marked rough. A free model has
/// no scaled estimate here either: the caller shows "No cost" for it from
/// [`is_free`], which is a fact from the catalog rather than a guess.
pub fn estimate(sessions: &[SessionInfo], models: &[ModelInfo], model: Option<&ModelRef>) -> Option<Range> {
    let model = model?;
    let same: Vec<&SessionInfo> =
        sessions.iter().filter(|info| finished(info) && info.model.as_ref() == Some(model)).collect();
    let preferred: Vec<f64> = same.iter().filter(|info| lane_like(info)).map(|info| info.cost).collect();
    if preferred.len() >= 3 {
        return range_of(preferred, false);
    }
    if same.len() >= 3 {
        return range_of(same.iter().map(|info| info.cost).collect(), false);
    }
    let target = blended_price(models, model).filter(|price| *price > 0.0)?;
    let scaled: Vec<f64> = sessions
        .iter()
        .filter(|info| finished(info) && info.model.as_ref().is_some_and(|known| known != model))
        .filter_map(|info| {
            let source = info.model.as_ref()?;
            let price = blended_price(models, source).filter(|price| *price > 0.0)?;
            let cost = info.cost * target / price;
            (cost.is_finite() && cost > 0.0).then_some(cost)
        })
        .collect();
    range_of(scaled, true)
}

/// [`estimate`] over everything the store knows, which is what the app shows.
pub fn estimate_for_store(store: &Store, model: Option<&ModelRef>) -> Option<Range> {
    let sessions: Vec<SessionInfo> = store.sessions.values().map(|known| known.info.clone()).collect();
    estimate(&sessions, &store.models, model)
}

#[cfg(test)]
mod tests {
    use indexmap::IndexMap;
    use serde_json::json;

    use super::*;
    use crate::model::{CacheTokens, Id, ModelCost, Outcome, SessionTime, Tokens};
    use crate::store::{RunState, Session};

    fn model(id: &str, variant: Option<&str>) -> ModelRef {
        ModelRef { id: id.to_owned(), provider: "test".to_owned(), variant: variant.map(str::to_owned) }
    }

    fn catalog(id: &str, input: f64, output: f64) -> ModelInfo {
        crate::model::ModelInfo {
            id: id.to_owned(),
            provider: "test".to_owned(),
            name: id.to_owned(),
            family: None,
            enabled: true,
            status: "active".to_owned(),
            limit: Default::default(),
            cost: vec![ModelCost { input, output, cache: CacheTokens::default() }],
            variants: Vec::new(),
            capabilities: Default::default(),
        }
    }

    fn session(id: &str, known_model: Option<ModelRef>, cost: f64, parent: bool, race: bool) -> SessionInfo {
        let mut metadata = IndexMap::new();
        if race {
            metadata.insert("race".to_owned(), json!("race_one"));
        }
        SessionInfo {
            id: Id::from(id),
            parent: parent.then(|| Id::from("ses_parent")),
            project: "proj_test".to_owned(),
            agent: Some("coder".to_owned()),
            model: known_model,
            cost,
            tokens: Tokens::default(),
            outcome: Some(Outcome::Succeeded),
            time: SessionTime { created: 1_000.0, updated: 2_000.0, idle: Some(2_000.0), ..Default::default() },
            title: None,
            metadata,
            revert: None,
            location: Default::default(),
        }
    }

    fn close(got: f64, want: f64) {
        assert!((got - want).abs() < 1e-9, "got {got}, want {want}");
    }

    fn check(range: Range, low: f64, high: f64, from: usize, rough: bool) {
        close(range.low, low);
        close(range.high, high);
        assert_eq!(range.from, from);
        assert_eq!(range.rough, rough);
    }

    #[test]
    fn middle_half_of_same_model_costs() {
        let target = model("a", None);
        let sessions = [
            session("s1", Some(target.clone()), 4.0, false, false),
            session("s2", Some(target.clone()), 1.0, false, false),
            session("s3", Some(target.clone()), 3.0, false, false),
            session("s4", Some(target.clone()), 2.0, false, false),
        ];
        let range = estimate(&sessions, &[], Some(&target)).expect("estimate");
        check(range, 1.75, 3.25, 4, false);
    }

    #[test]
    fn subagents_and_lanes_are_preferred_when_there_are_three() {
        let target = model("a", None);
        let top: Vec<SessionInfo> =
            (0..4).map(|ix| session(&format!("top{ix}"), Some(target.clone()), 10.0, false, false)).collect();
        let subs: Vec<SessionInfo> = [
            session("sub1", Some(target.clone()), 1.0, true, false),
            session("sub2", Some(target.clone()), 2.0, true, false),
            session("lane1", Some(target.clone()), 3.0, false, true),
            session("lane2", Some(target.clone()), 4.0, false, true),
        ]
        .into_iter()
        .collect();
        let mut sessions = top;
        sessions.extend(subs);
        let range = estimate(&sessions, &[], Some(&target)).expect("estimate");
        check(range, 1.75, 3.25, 4, false);
    }

    #[test]
    fn all_same_model_sessions_when_lane_like_are_fewer_than_three() {
        let target = model("a", None);
        let sessions = [
            session("t1", Some(target.clone()), 2.0, false, false),
            session("t2", Some(target.clone()), 4.0, false, false),
            session("t3", Some(target.clone()), 6.0, false, false),
            session("sub", Some(target.clone()), 100.0, true, false),
        ];
        let range = estimate(&sessions, &[], Some(&target)).expect("estimate");
        check(range, 3.5, 29.5, 4, false);
    }

    #[test]
    fn running_and_free_sessions_do_not_count() {
        let target = model("a", None);
        let mut running = session("live", Some(target.clone()), 100.0, false, false);
        running.outcome = None;
        running.time.idle = None;
        let sessions = [
            running,
            session("free", Some(target.clone()), 0.0, false, false),
            session("s1", Some(target.clone()), 1.0, false, false),
            session("s2", Some(target.clone()), 2.0, false, false),
            session("s3", Some(target.clone()), 3.0, false, false),
        ];
        let range = estimate(&sessions, &[], Some(&target)).expect("estimate");
        check(range, 1.5, 2.5, 3, false);
    }

    #[test]
    fn fewer_than_three_same_model_falls_back_scaled_and_rough() {
        let target = model("a", None);
        let other = model("b", None);
        // Blended prices 2 and 0.5, so other costs scale by four.
        let catalog = [catalog("a", 1.0, 3.0), catalog("b", 0.5, 0.5)];
        let sessions = [
            session("same1", Some(target.clone()), 10.0, false, false),
            session("same2", Some(target.clone()), 20.0, false, false),
            session("o1", Some(other.clone()), 0.25, false, false),
            session("o2", Some(other.clone()), 0.5, false, false),
            session("o3", Some(other.clone()), 0.75, false, false),
            session("o4", Some(other.clone()), 1.0, false, false),
        ];
        let range = estimate(&sessions, &catalog, Some(&target)).expect("estimate");
        check(range, 1.75, 3.25, 4, true);
    }

    #[test]
    fn other_variant_of_the_same_id_is_not_the_same_model() {
        let target = model("a", Some("high"));
        let sibling = model("a", Some("low"));
        let catalog = [catalog("a", 1.0, 3.0)];
        let sessions: Vec<SessionInfo> =
            (0..4).map(|ix| session(&format!("s{ix}"), Some(sibling.clone()), 1.0, false, false)).collect();
        let range = estimate(&sessions, &catalog, Some(&target)).expect("scaled estimate");
        check(range, 1.0, 1.0, 4, true);
    }

    #[test]
    fn nothing_usable_is_none() {
        let target = model("a", None);
        assert_eq!(estimate(&[], &[], Some(&target)), None);
        let sessions = [session("s1", Some(model("b", None)), 1.0, false, false)];
        assert_eq!(estimate(&sessions, &[], Some(&target)), None);
        assert_eq!(estimate(&sessions, &[], None), None);
    }

    #[test]
    fn a_free_model_is_free_in_the_catalog_and_has_no_scaled_estimate() {
        let free = model("local", None);
        let other = model("b", None);
        let catalog = [catalog("local", 0.0, 0.0), catalog("b", 0.5, 0.5)];
        assert!(is_free(&catalog, &free));
        assert!(!is_free(&catalog, &other));
        assert!(!is_free(&catalog, &model("unlisted", None)));
        let sessions = [session("o1", Some(other), 1.0, false, false)];
        assert_eq!(estimate(&sessions, &catalog, Some(&free)), None);
    }

    #[test]
    fn blended_price_reads_the_first_cost_entry() {
        let target = model("a", None);
        let mut listed = catalog("a", 2.0, 6.0);
        listed.cost.push(ModelCost { input: 100.0, output: 100.0, cache: Default::default() });
        assert_eq!(blended_price(&[listed], &target), Some(4.0));
        assert_eq!(blended_price(&[], &target), None);
    }

    #[test]
    fn estimate_for_store_reads_the_store() {
        let target = model("a", None);
        let mut store = Store::default();
        store.models = vec![catalog("a", 1.0, 1.0)];
        for (ix, cost) in [1.0, 2.0, 3.0].into_iter().enumerate() {
            let info = session(&format!("s{ix}"), Some(target.clone()), cost, false, false);
            store.sessions.insert(info.id.clone(), Session { info, run: RunState::Idle, last_activity: 2_000.0 });
        }
        let range = estimate_for_store(&store, Some(&target)).expect("estimate");
        check(range, 1.5, 2.5, 3, false);
    }
}
