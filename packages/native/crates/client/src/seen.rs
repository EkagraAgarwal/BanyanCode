//! What happened in a session while nobody was looking at it.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use crate::model::{Id, MessageBody, Millis, Outcome, Part, StructuredError, ToolState};
use crate::place::Place;
use crate::store::Store;

const MINUTE: Millis = 60_000.0;
/// A look at another window this short is not being away.
const AWAY: Millis = 3.0 * MINUTE;
/// Neither is a quick look at another session.
const GLANCE: Millis = 20_000.0;
/// Sessions remembered, the ones seen last first.
const REMEMBERED: usize = 500;

/// Where the user stopped following a session.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Seen {
    pub at: Millis,
    /// The newest message of the lead at that moment.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub message: Option<Id>,
}

/// What the user is looking at right now.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Look<'a> {
    /// The lead of the session the chat shows, or None when the chat shows none or is hidden.
    pub session: Option<&'a Id>,
    /// The window is in front.
    pub active: bool,
    /// The chat follows the newest message live.
    pub follows: bool,
}

#[derive(Clone, Debug, PartialEq)]
struct Here {
    session: Id,
    follows: bool,
}

/// Keeps track of what was seen, and notices the user coming back.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Watch {
    pub seen: BTreeMap<Id, Seen>,
    here: Option<Here>,
    /// The session that was open when the window went to the back, and when.
    left: Option<(Id, Millis)>,
}

impl Watch {
    pub fn new(seen: BTreeMap<Id, Seen>) -> Self {
        Self { seen, ..Self::default() }
    }

    /// Call whenever something happened or the user went somewhere. Returns where they left off when
    /// they just came back to a session after being away from it.
    pub fn look(&mut self, look: Look, store: &Store, now: Millis) -> Option<Seen> {
        let session = look.session.filter(|_| look.active);
        if let Some(here) = &self.here {
            let stays = session == Some(&here.session);
            // Scrolled up since the last call: what came in with this one was not seen.
            if look.follows || (here.follows && !stays) {
                let id = here.session.clone();
                self.mark(id, store, now);
            }
            if stays {
                self.here = session.cloned().map(|session| Here { session, follows: look.follows });
                return None;
            }
        }
        let was = self.here.take();
        if !look.active {
            self.left = was.map(|here| (here.session, now)).or(self.left.take());
            return None;
        }
        let left = self.left.take();
        let session = session?;
        let glanced = left.is_some_and(|(id, at)| id == *session && now - at < AWAY);
        let before = self.seen.get(session).cloned();
        // A session opens at its newest message.
        self.here = Some(Here { session: session.clone(), follows: true });
        self.mark(session.clone(), store, now);
        before.filter(|seen| !glanced && now - seen.at >= GLANCE)
    }

    fn mark(&mut self, id: Id, store: &Store, now: Millis) {
        let last = store.transcript(&id).and_then(|known| known.messages.last()).map(|message| message.id.clone());
        let mark = self.seen.entry(id).or_default();
        mark.at = now;
        mark.message = last.or(mark.message.take());
    }

    /// Adds what another run of the app saw since, and drops the oldest.
    pub fn merge(&mut self, other: BTreeMap<Id, Seen>) {
        for (id, seen) in other {
            if self.seen.get(&id).is_none_or(|known| known.at < seen.at) {
                self.seen.insert(id, seen);
            }
        }
        if self.seen.len() <= REMEMBERED {
            return;
        }
        let mut times: Vec<Millis> = self.seen.values().map(|seen| seen.at).collect();
        times.sort_by(|a, b| b.total_cmp(a));
        let oldest = times[REMEMBERED - 1];
        self.seen.retain(|_, seen| seen.at >= oldest);
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Missed {
    /// Tool calls, commands, and answers without a tool call, of the lead and its subagents.
    pub steps: usize,
    pub failed: usize,
    /// Permissions and questions open now.
    pub waiting: usize,
    /// Older new messages are not loaded, so there are more than counted.
    pub more: bool,
    /// The first new step, in the lead when it did something.
    pub first: Option<Place>,
    pub problem: Option<Place>,
}

impl Missed {
    pub fn is_news(&self) -> bool {
        self.steps + self.failed > 0
    }

    /// "14 new steps since 15:12", where `when` is the "since 15:12".
    pub fn news(&self, when: &str) -> String {
        let least = if self.more { "At least " } else { "" };
        match self.steps {
            0 => format!("Something failed {when}"),
            1 => format!("{least}1 new step {when}"),
            many => format!("{least}{many} new steps {when}"),
        }
    }

    /// "2 failed", unless [`Self::news`] says it already.
    pub fn failures(&self) -> Option<String> {
        (self.failed > 0 && self.steps > 0).then(|| format!("{} failed", self.failed))
    }

    pub fn asks(&self) -> Option<String> {
        match self.waiting {
            0 => None,
            1 => Some("1 needs you".to_owned()),
            many => Some(format!("{many} need you")),
        }
    }
}

/// "in the last 14 hours", for when a time of day alone would not say which day.
pub fn long_ago(at: Millis, now: Millis) -> Option<String> {
    let hours = (now - at) / (60.0 * MINUTE);
    if hours < 12.0 {
        return None;
    }
    if hours < 36.0 {
        return Some(format!("in the last {hours:.0} hours"));
    }
    Some(format!("in the last {:.0} days", hours / 24.0))
}

struct Step {
    at: Millis,
    place: Place,
    lead: bool,
}

fn earlier(known: &mut Option<Step>, step: Step) {
    if known.as_ref().is_none_or(|known| (!step.lead, step.at) < (!known.lead, known.at)) {
        *known = Some(step);
    }
}

/// Counts what is new in a session and its subagents from `seen` until `until`, when the user came back.
pub fn missed(store: &Store, lead: &Id, seen: &Seen, until: Millis) -> Missed {
    let mut missed = Missed::default();
    let (mut first, mut problem) = (None, None);
    let family = family(store, lead);
    let within = |at: Millis| at > seen.at && at <= until;
    for id in &family {
        let Some(transcript) = store.transcript(id) else { continue };
        let is_lead = id == lead;
        let last = seen.message.as_deref().filter(|_| is_lead).and_then(|last| transcript.position(last));
        let unloaded =
            transcript.older.is_some() && transcript.messages.first().is_some_and(|m| within(m.time.created));
        missed.more |= unloaded;
        let hidden = store.session(id).and_then(|session| session.info.revert.as_ref()).map(|revert| &revert.message);
        let mut told = false;
        for (ix, message) in transcript.messages.iter().enumerate() {
            if hidden.is_some_and(|hidden| **hidden == *message.id) {
                break;
            }
            // A step is dated by when its request was sent, which can be before it showed up.
            let after = last.is_some_and(|last| ix > last) && message.time.created <= until;
            let place = |call: Option<&str>| Place {
                call: call.map(str::to_owned),
                ..Place::message(id.clone(), message.id.clone())
            };
            let mut note = |new: bool, failed: bool, at: Millis, call: Option<&str>| {
                if new {
                    missed.steps += 1;
                    earlier(&mut first, Step { at, place: place(call), lead: is_lead });
                }
                missed.failed += usize::from(failed);
                if failed {
                    // The earliest problem counts, whoever had it.
                    earlier(&mut problem, Step { at, place: place(call), lead: false });
                }
            };
            let time = message.time;
            let ended = time.completed.is_some_and(within);
            let new = after || within(time.created) || ended;
            match &message.body {
                MessageBody::Assistant(assistant) => {
                    let mut calls = 0;
                    for tool in assistant.content.iter().filter_map(|part| match part {
                        Part::Tool(tool) => Some(tool),
                        _ => None,
                    }) {
                        calls += 1;
                        let started = if tool.time.created > 0.0 { tool.time.created } else { time.created };
                        let done = tool.time.completed.is_some_and(within);
                        let new = (after && started <= until) || within(started) || done;
                        let broke = match &tool.state {
                            ToolState::Error { error, .. } => !stopped(error),
                            _ => false,
                        };
                        // Still running when the user came back: how it ends is not news.
                        let failed = new && broke && tool.time.completed.is_none_or(|at| at <= until);
                        note(new, failed, tool.time.completed.unwrap_or(started).min(until), Some(&tool.id));
                    }
                    let says = assistant
                        .content
                        .iter()
                        .any(|part| matches!(part, Part::Text { text } if !text.trim().is_empty()));
                    let broke = new && assistant.error.as_ref().is_some_and(|error| !stopped(error));
                    told |= broke;
                    if broke || (calls == 0 && says) {
                        note(new && calls == 0 && says, broke, time.created, None);
                    }
                }
                MessageBody::Shell { exit, status, .. } => {
                    let failed = new && (status == "failed" || exit.is_some_and(|exit| exit != 0.0));
                    note(new, failed, time.created, None);
                }
                // The step that failed already said so.
                MessageBody::Idle { outcome: Some(Outcome::Failed), .. } if new && !std::mem::take(&mut told) => {
                    note(false, true, time.created, None);
                }
                MessageBody::User { .. } | MessageBody::Idle { .. } => told = false,
                _ => {}
            }
        }
    }
    let ours = |id: &Id| family.contains(id);
    missed.waiting = store.permissions.iter().filter(|ask| ours(&ask.session)).count()
        + store.forms.iter().filter(|form| ours(&form.session)).count();
    missed.first =
        first.map(|step: Step| step.place).or_else(|| problem.as_ref().map(|step: &Step| step.place.clone()));
    // The first new message is among the ones to fetch, right after the last one seen.
    if missed.more
        && let Some(message) = &seen.message
        && store.transcript(lead).is_some_and(|known| known.position(message).is_none())
    {
        missed.first = Some(Place::message(lead.clone(), message.clone()));
    }
    missed.problem = problem.map(|step| step.place);
    missed
}

/// The user stopped it, or the session was cut off.
fn stopped(error: &StructuredError) -> bool {
    matches!(error.kind.as_str(), "aborted" | "interrupted")
}

fn family(store: &Store, lead: &Id) -> Vec<Id> {
    let mut family = vec![lead.clone()];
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
