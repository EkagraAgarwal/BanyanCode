//! One session with its helpers, measured in time spent working.

use std::collections::BTreeSet;

use super::super::touches;
use crate::model::{Id, MessageBody, Millis, Part, Tokens, ToolKind, ToolState};
use crate::store::{RunState, Store};
use crate::{Message, Outcome};

pub const KINDS: [ToolKind; 8] = [
    ToolKind::Read,
    ToolKind::Search,
    ToolKind::Edit,
    ToolKind::Shell,
    ToolKind::Verify,
    ToolKind::Web,
    ToolKind::Agent,
    ToolKind::Other,
];

/// Time that only runs while an agent works. Hours a session lay idle between two messages would
/// otherwise decide every comparison.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Clock {
    /// Start and end of each stretch of work, and the work done before it.
    spans: Vec<(Millis, Millis, Millis)>,
}

impl Clock {
    fn of(mut busy: Vec<(Millis, Millis)>) -> Self {
        busy.retain(|(from, to)| to > from);
        busy.sort_by(|a, b| a.0.total_cmp(&b.0));
        let mut spans: Vec<(Millis, Millis, Millis)> = Vec::new();
        for (from, to) in busy {
            match spans.last_mut() {
                Some(last) if from <= last.1 => last.1 = last.1.max(to),
                last => {
                    let before = last.map_or(0.0, |last| last.2 + last.1 - last.0);
                    spans.push((from, to, before));
                }
            }
        }
        Self { spans }
    }

    /// The work done until a moment.
    pub fn at(&self, moment: Millis) -> Millis {
        let past = self.spans.iter().rev().find(|span| span.0 <= moment);
        past.map_or(0.0, |(from, to, before)| before + (moment.min(*to) - from))
    }

    pub fn total(&self) -> Millis {
        self.at(Millis::INFINITY)
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Agent {
    pub id: Id,
    pub parent: Option<usize>,
    pub title: String,
    pub born: Millis,
    pub ended: Option<Millis>,
    pub failed: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Step {
    pub key: String,
    pub agent: usize,
    pub kind: ToolKind,
    pub at: Millis,
    pub failed: bool,
    /// The file an edit changed, inside the project.
    pub edits: Option<String>,
}

/// Everything on the clock of the attempt: milliseconds of work since its own start.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Attempt {
    pub id: Option<Id>,
    pub title: String,
    pub model: String,
    pub agents: Vec<Agent>,
    pub steps: Vec<Step>,
    /// When each message was done, with its cost and tokens.
    pub spend: Vec<(Millis, f64, f64)>,
    pub cost: f64,
    pub tokens: f64,
    pub total: Millis,
    pub running: bool,
    pub outcome: Option<Outcome>,
    /// Older steps are on the server and not in here.
    pub cut: bool,
}

/// The numbers of an attempt up to a moment.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Totals {
    pub time: Millis,
    pub cost: f64,
    pub tokens: f64,
    pub calls: usize,
    /// In the order of [`KINDS`].
    pub kinds: [usize; 8],
    pub failures: usize,
    pub files: BTreeSet<String>,
}

impl Attempt {
    /// `now` ends the work of agents that still run.
    pub fn of(store: &Store, root: &Id, now: Millis) -> Self {
        let family = family(store, root);
        let messages = |id: &Id| store.transcript(id).map(|known| known.messages.as_slice()).unwrap_or_default();
        let live = |id: &Id| store.session(id).is_some_and(|session| session.run.is_live());
        let busy = family.iter().flat_map(|id| messages(id).iter().filter_map(|message| work(message, live(id), now)));
        let clock = Clock::of(busy.collect());
        let sessions = || family.iter().filter_map(|id| store.session(id));
        let mut attempt = Self {
            id: Some(root.clone()),
            total: clock.total(),
            running: family.iter().any(live),
            cost: sessions().map(|session| session.info.cost).sum(),
            tokens: sessions().map(|session| session.info.tokens.total()).sum(),
            cut: family.iter().any(|id| store.transcript(id).is_some_and(|known| known.older.is_some())),
            ..Default::default()
        };
        if let Some(lead) = store.session(root) {
            attempt.title = lead.info.title.clone().unwrap_or_else(|| "Untitled session".to_owned());
            attempt.outcome = lead.info.outcome.or((lead.run == RunState::Failed).then_some(Outcome::Failed));
            attempt.model = lead.info.model.as_ref().map(|model| model.id.clone()).unwrap_or_default();
        }
        for (ix, id) in family.iter().enumerate() {
            let Some(session) = store.session(id) else { continue };
            let ended = messages(id).iter().rev().find_map(|message| message.time.completed);
            attempt.agents.push(Agent {
                id: id.clone(),
                parent: session.info.parent.as_ref().and_then(|parent| family.iter().position(|one| one == parent)),
                title: session.info.title.clone().unwrap_or_else(|| "Agent".to_owned()),
                // A fork carries copied steps older than itself, so its lead starts with them.
                born: if ix == 0 { 0.0 } else { clock.at(session.info.time.created) },
                ended: ended.filter(|_| !session.run.is_live()).map(|at| clock.at(at)),
                failed: session.run == RunState::Failed || session.info.outcome == Some(Outcome::Failed),
            });
            for message in messages(id) {
                let MessageBody::Assistant(assistant) = &message.body else { continue };
                if let Some(done) = message.time.completed {
                    let tokens = assistant.tokens.as_ref().map(Tokens::total).unwrap_or_default();
                    attempt.spend.push((clock.at(done), assistant.cost.unwrap_or_default(), tokens));
                }
                attempt.steps.extend(assistant.content.iter().filter_map(|part| {
                    let Part::Tool(tool) = part else { return None };
                    let kind = ToolKind::of(&tool.name);
                    let failed = matches!(tool.state, ToolState::Error { .. });
                    let file = touches::file(tool).filter(|_| kind == ToolKind::Edit && !failed);
                    Some(Step {
                        key: tool.id.clone(),
                        agent: ix,
                        kind,
                        at: clock.at(tool.time.created),
                        failed,
                        edits: file.map(|file| inside(&file, &session.info.location.directory)),
                    })
                }));
            }
        }
        attempt.steps.sort_by(|a, b| a.at.total_cmp(&b.at));
        attempt
    }

    /// The numbers after this much work. Past the end they are the totals the server keeps.
    pub fn after(&self, moment: Millis) -> Totals {
        let over = moment >= self.total;
        let spent = || self.spend.iter().filter(|spend| spend.0 <= moment);
        let mut totals = Totals {
            time: self.total.min(moment),
            cost: if over { self.cost } else { spent().map(|spend| spend.1).sum() },
            tokens: if over { self.tokens } else { spent().map(|spend| spend.2).sum() },
            ..Default::default()
        };
        for step in self.steps.iter().filter(|step| step.at <= moment) {
            totals.calls += 1;
            totals.failures += usize::from(step.failed);
            if let Some(slot) = KINDS.iter().position(|kind| *kind == step.kind) {
                totals.kinds[slot] += 1;
            }
            totals.files.extend(step.edits.clone());
        }
        totals
    }
}

fn family(store: &Store, root: &Id) -> Vec<Id> {
    let mut family = vec![root.clone()];
    let mut ix = 0;
    while ix < family.len() {
        for child in store.children(&family[ix]) {
            if !family.contains(&child.info.id) {
                family.push(child.info.id.clone());
            }
        }
        ix += 1;
    }
    family
}

/// When an agent worked on a message, until its last step ended.
fn work(message: &Message, live: bool, now: Millis) -> Option<(Millis, Millis)> {
    let MessageBody::Assistant(assistant) = &message.body else { return None };
    let steps = assistant.content.iter().filter_map(|part| match part {
        Part::Tool(tool) => Some(tool.time.completed.unwrap_or(tool.time.created)),
        _ => None,
    });
    let known = steps.fold(message.time.created, f64::max);
    let end = message.time.completed.map_or(if live { now.max(known) } else { known }, |done| done.max(known));
    Some((message.time.created, end))
}

/// A path without its project folder, so two checkouts of one project agree on it.
fn inside(path: &str, directory: &str) -> String {
    let path = path.replace('\\', "/");
    let directory = directory.replace('\\', "/");
    let directory = directory.trim_end_matches('/');
    let starts = !directory.is_empty()
        && path.get(..directory.len()).is_some_and(|start| start.eq_ignore_ascii_case(directory))
        && path[directory.len()..].starts_with('/');
    let path = if starts { &path[directory.len() + 1..] } else { path.as_str() };
    path.trim_start_matches("./").to_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_clock_leaves_out_the_time_nobody_worked() {
        let clock = Clock::of(vec![(1000.0, 1500.0), (100.0, 200.0), (150.0, 300.0), (7.0, 7.0)]);
        assert_eq!(clock.total(), 700.0);
        assert_eq!(
            [50.0, 100.0, 250.0, 300.0, 900.0, 1000.0, 1200.0].map(|at| clock.at(at)),
            [0.0, 0.0, 150.0, 200.0, 200.0, 200.0, 400.0]
        );
        assert_eq!(Clock::default().total(), 0.0);
    }

    #[test]
    fn paths_from_two_checkouts_agree() {
        assert_eq!(inside(r"C:\work\harbor\src\a.ts", r"c:\work\harbor\"), "src/a.ts");
        assert_eq!(inside("./src/a.ts", "/w/one"), "src/a.ts");
        assert_eq!(inside("/w/one-two/a.ts", "/w/one"), "/w/one-two/a.ts");
        assert_eq!(inside("src/é.ts", "/w/on"), "src/é.ts");
    }

    #[test]
    fn both_attempts_share_one_scale_from_their_own_start() {
        let (store, [left, right]) = super::super::demo::store(1_000_000_000.0);
        let (left, right) = (Attempt::of(&store, &left, 1_000_000_000.0), Attempt::of(&store, &right, 1_000_000_000.0));
        for attempt in [&left, &right] {
            assert!(attempt.steps.len() > 8);
            assert!(attempt.steps.iter().all(|step| step.at >= 0.0 && step.at <= attempt.total));
            assert!(attempt.steps.windows(2).all(|pair| pair[0].at <= pair[1].at));
            assert_eq!(attempt.after(0.0).cost, 0.0);
            let end = attempt.after(attempt.total);
            assert_eq!(end.calls, attempt.steps.len());
            assert_eq!(end.kinds.iter().sum::<usize>(), end.calls);
            assert!(attempt.after(120_000.0).calls < end.calls);
        }
        assert!(left.total < right.total);
        assert!(right.agents.iter().skip(1).all(|agent| agent.parent == Some(0) && agent.born > 0.0));
    }
}
