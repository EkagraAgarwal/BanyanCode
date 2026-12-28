//! Where the user has been: the steps behind back and forward, and the longer list of recent places.

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::model::{Id, Millis};
use crate::place::Place;
use crate::store::Store;

/// A stop shorter than this was only on the way to somewhere else.
pub const MERGE: Millis = 1000.0;
/// Two moments on the time bar closer than this are the same place.
const MOMENT: Millis = 30_000.0;
/// Messages between two readings that make them different places.
const JUMP: usize = 3;
/// Older messages load before a place shows, so arriving can take this long.
const ARRIVE: Millis = 12_000.0;
const STEPS: usize = 200;
const RECENT: usize = 200;

/// Same session, same view and about the same moment, wherever the chat stands.
fn same_spot(a: &Place, b: &Place) -> bool {
    let moment = match (a.at, b.at) {
        (Some(a), Some(b)) => (a - b).abs() < MOMENT,
        (a, b) => a.is_none() && b.is_none(),
    };
    a.session == b.session && a.view == b.view && moment
}

/// None stands for the newest message, which the chat follows.
fn position(store: &Store, session: Option<&Id>, message: Option<&Id>) -> Option<usize> {
    let transcript = store.transcript(session?)?;
    match message {
        Some(message) => transcript.position(message),
        None => Some(transcript.messages.len()),
    }
}

fn gap(store: &Store, session: Option<&Id>, a: Option<&Id>, b: Option<&Id>) -> usize {
    if a == b {
        return 0;
    }
    match (position(store, session, a), position(store, session, b)) {
        (Some(a), Some(b)) => a.abs_diff(b),
        _ => usize::MAX,
    }
}

fn near(a: &Place, b: &Place, store: &Store) -> bool {
    same_spot(a, b) && gap(store, a.session.as_ref(), a.message.as_ref(), b.message.as_ref()) < JUMP
}

/// The steps behind back and forward, oldest first, with the current one marked.
#[derive(Default)]
pub struct Trail {
    steps: Vec<Place>,
    at: usize,
    /// When the current step was added. None once it is certain to stay.
    since: Option<Millis>,
    /// The message the chat stood at when it was last looked at.
    seen: Option<Option<Id>>,
    /// The user is on the new session screen, which is not a place.
    away: bool,
    going: Option<Going>,
}

/// On the way to a step of the trail, which must not become a step itself.
struct Going {
    from: Place,
    to: Place,
    until: Millis,
}

impl Trail {
    /// Starts behind the places of an earlier run, so back leads into them.
    pub fn resume(recents: &Recents) -> Self {
        let steps: Vec<Place> = recents.visits.iter().rev().map(|visit| visit.place.clone()).collect();
        Self { at: steps.len().saturating_sub(1), away: true, steps, ..Self::default() }
    }

    /// The step the user stands on, or stood on last while on the new session screen.
    pub fn current(&self) -> Option<&Place> {
        self.steps.get(self.at)
    }

    /// Whether the user has stayed long enough for the current step to count.
    pub fn settled(&self, now: Millis) -> bool {
        !self.away && self.going.is_none() && self.since.is_none_or(|since| now - since >= MERGE)
    }

    /// The user is at `here` now, after opening something.
    pub fn visit(&mut self, here: Place, now: Millis) {
        eprintln!("visit {here:?} at {} of {} going {}", self.at, self.steps.len(), self.going.is_some());
        if here.session.is_none() {
            self.away = true;
            self.going = None;
            return;
        }
        if let Some(going) = &self.going
            && now < going.until
        {
            if same_spot(&here, &going.to) {
                if going.to.message.is_none() {
                    self.going = None;
                }
                return;
            }
            if same_spot(&here, &going.from) {
                return;
            }
        }
        self.going = None;
        if let Some(current) = self.steps.get_mut(self.at)
            && same_spot(current, &here)
        {
            current.at = here.at;
            self.away = false;
            return;
        }
        self.add(here, now);
    }

    /// The chat of the current step stands at `reading` now. None means it follows the newest message.
    pub fn read(&mut self, reading: Option<Id>, now: Millis, store: &Store) {
        eprintln!(
            "read {reading:?} seen {:?} at {} of {} going {}",
            self.seen,
            self.at,
            self.steps.len(),
            self.going.is_some()
        );
        let Some(current) = self.steps.get_mut(self.at).filter(|_| !self.away) else { return };
        let session = current.session.clone();
        // The chat still shows the session the user just left.
        if reading.is_some() && position(store, session.as_ref(), reading.as_ref()).is_none() {
            return;
        }
        if let Some(going) = &self.going
            && now < going.until
        {
            if gap(store, session.as_ref(), reading.as_ref(), going.to.message.as_ref()) < JUMP {
                self.going = None;
            }
            self.seen = Some(reading);
            return;
        }
        self.going = None;
        let Some(seen) = self.seen.replace(reading.clone()) else {
            if current.message.is_none() {
                current.message = reading;
            }
            return;
        };
        if seen == reading {
            return;
        }
        let passing = self.since.is_some_and(|since| now - since < MERGE);
        if passing || gap(store, session.as_ref(), seen.as_ref(), reading.as_ref()) < JUMP {
            current.message = reading;
            return;
        }
        let next = Place { message: reading.clone(), ..current.clone() };
        self.add(next, now);
        self.seen = Some(reading);
    }

    /// The user moved the chat themselves while a step was still opening.
    pub fn take_over(&mut self) {
        self.going = None;
    }

    fn add(&mut self, place: Place, now: Millis) {
        let passing = !self.away && self.since.is_some_and(|since| now - since < MERGE);
        self.away = false;
        self.seen = None;
        self.since = Some(now);
        if self.steps.is_empty() {
            self.steps.push(place);
            return;
        }
        self.steps.truncate(self.at + 1);
        if !passing {
            self.steps.push(place);
            if self.steps.len() > STEPS {
                self.steps.remove(0);
            }
            self.at = self.steps.len() - 1;
            return;
        }
        // Back where the user was before a short stop: they never left.
        if self.at > 0 && same_spot(&self.steps[self.at - 1], &place) {
            self.steps.pop();
            self.at -= 1;
            self.since = None;
            return;
        }
        self.steps[self.at] = place;
    }

    /// Takes one step back, and says where that is. `from` is where the user is now.
    pub fn back(&mut self, from: Place, now: Millis) -> Option<Place> {
        let to = if self.away { Some(self.at) } else { self.at.checked_sub(1) };
        self.go(to, from, now)
    }

    pub fn forward(&mut self, from: Place, now: Millis) -> Option<Place> {
        self.go(Some(self.at + 1), from, now)
    }

    fn go(&mut self, to: Option<usize>, from: Place, now: Millis) -> Option<Place> {
        eprintln!("go {to:?}");
        let to = to?;
        let place = self.steps.get(to)?.clone();
        self.at = to;
        self.since = None;
        self.seen = None;
        self.away = false;
        self.going = Some(Going { from, to: place.clone(), until: now + ARRIVE });
        Some(place)
    }

    /// Drops every step in a session that was deleted.
    pub fn forget(&mut self, session: &Id) {
        let gone = |place: &Place| place.session.as_ref() == Some(session);
        if !self.steps.iter().any(gone) {
            return;
        }
        let here = self.current().is_some_and(gone);
        let before = self.steps.iter().take(self.at).filter(|place| !gone(place)).count();
        self.steps.retain(|place| !gone(place));
        self.at = if here { before.saturating_sub(1) } else { before };
        // The step the user stood on is gone, so back leads to the one before it.
        self.away |= here;
        let mut ix = 1;
        while ix < self.steps.len() {
            if self.steps[ix] != self.steps[ix - 1] {
                ix += 1;
                continue;
            }
            self.steps.remove(ix);
            if self.at >= ix {
                self.at -= 1;
            }
        }
    }
}

/// A place the user stopped at, with enough words to name it before its session has loaded.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Visit {
    pub place: Place,
    pub when: Millis,
    /// The title of the session at the top of its tree.
    pub title: String,
    /// Which subagent, when it was not the lead.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub agent: Option<String>,
    /// How the message being read begins.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub quote: String,
}

impl Visit {
    /// "Review of Add passkey sign-in", or "coder in Add passkey sign-in".
    pub fn name(&self) -> String {
        let title = if self.title.is_empty() { "Untitled session" } else { &self.title };
        if let Some(agent) = &self.agent {
            return format!("{agent} in {title}");
        }
        match self.place.view.as_deref().and_then(view) {
            Some(view) => format!("{view} of {title}"),
            None => title.to_owned(),
        }
    }

    /// What was in front of the user there. `clock` writes a time of day.
    pub fn about(&self, clock: impl Fn(Millis) -> String) -> String {
        let mut parts = Vec::new();
        if self.agent.is_some()
            && let Some(view) = self.place.view.as_deref().and_then(view)
        {
            parts.push(format!("{view} open"));
        }
        if let Some(at) = self.place.at {
            parts.push(format!("as it was at {}", clock(at)));
        }
        parts.push(match (&self.place.message, self.quote.is_empty()) {
            (Some(_), false) => format!("reading \u{201c}{}\u{201d}", self.quote),
            (Some(_), true) => "further up in the chat".to_owned(),
            (None, _) => "at the newest message".to_owned(),
        });
        let line = parts.join(" · ");
        let mut letters = line.chars();
        letters.next().map_or_else(String::new, |first| first.to_uppercase().chain(letters).collect())
    }
}

/// The grove is where every session starts, so it goes without saying.
fn view(name: &str) -> Option<&'static str> {
    match name {
        "map" => Some("Code map"),
        "agents" => Some("Agents"),
        "review" => Some("Review"),
        "terminal" => Some("Terminal"),
        _ => None,
    }
}

/// Places the user stopped at, newest first. Unlike the trail it keeps what a new direction cuts off.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Recents {
    pub visits: Vec<Visit>,
}

impl Recents {
    /// Puts a visit on top in place of an earlier one to the same place. False when it was on top already.
    pub fn note(&mut self, visit: Visit, store: &Store) -> bool {
        if let Some(top) = self.visits.first_mut()
            && top.place == visit.place
        {
            *top = visit;
            return false;
        }
        self.visits.retain(|known| !near(&known.place, &visit.place, store));
        self.visits.insert(0, visit);
        self.visits.truncate(RECENT);
        true
    }

    /// Drops the places in a session that was deleted. True when there were any.
    pub fn forget(&mut self, session: &Id) -> bool {
        let before = self.visits.len();
        self.visits.retain(|visit| visit.place.session.as_ref() != Some(session));
        self.visits.len() != before
    }

    /// Reads a saved list. One unreadable place does not cost the others.
    pub fn parse(text: &str) -> Result<Self, serde_json::Error> {
        #[derive(Deserialize)]
        struct File {
            places: Vec<Value>,
        }
        let file: File = serde_json::from_str(text)?;
        let mut visits: Vec<Visit> =
            file.places.into_iter().filter_map(|value| serde_json::from_value(value).ok()).collect();
        visits.retain(|visit| visit.place.session.is_some());
        visits.truncate(RECENT);
        Ok(Self { visits })
    }

    pub fn to_json(&self) -> String {
        serde_json::json!({ "places": self.visits }).to_string()
    }
}

/// `offset` is local time minus UTC, so days turn over at the user's midnight.
pub fn day(when: Millis, now: Millis, offset: Millis) -> &'static str {
    const DAY: Millis = 86_400_000.0;
    let day = |at: Millis| ((at + offset) / DAY).floor() as i64;
    match day(now) - day(when) {
        ..=0 => "Today",
        1 => "Yesterday",
        _ => "Earlier",
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{Message, MessageBody, MessageTime};

    fn store() -> Store {
        let mut store = Store::default();
        for session in ["a", "b", "c"] {
            let messages = (0..40)
                .map(|ix| Message {
                    id: format!("{session}{ix}").into(),
                    time: MessageTime::default(),
                    body: MessageBody::User { text: String::new(), files: Vec::new() },
                })
                .collect();
            store.set_messages(&session.into(), messages, None);
        }
        store
    }

    fn at(session: &str, view: &str) -> Place {
        Place { view: Some(view.into()), ..Place::session(session.into()) }
    }

    fn steps(trail: &Trail) -> Vec<String> {
        trail
            .steps
            .iter()
            .map(|place| {
                let message = place.message.as_deref().map(|message| format!("@{message}")).unwrap_or_default();
                format!("{}/{}{message}", place.session.as_deref().unwrap(), place.view.as_deref().unwrap())
            })
            .collect()
    }

    /// Three settled steps, ending in c at 6 s.
    fn walked() -> Trail {
        let mut trail = Trail::default();
        trail.visit(at("a", "grove"), 0.0);
        trail.visit(at("b", "grove"), 3000.0);
        trail.visit(at("c", "review"), 6000.0);
        trail
    }

    #[test]
    fn a_short_stop_is_not_a_step() {
        let mut trail = walked();
        trail.visit(at("a", "map"), 9000.0);
        trail.visit(at("b", "map"), 9400.0);
        assert_eq!(steps(&trail), ["a/grove", "b/grove", "c/review", "b/map"]);
        // Opening something and returning at once leaves the trail as it was.
        trail.visit(at("a", "map"), 12_000.0);
        trail.visit(at("b", "map"), 12_300.0);
        assert_eq!(steps(&trail), ["a/grove", "b/grove", "c/review", "b/map"]);
        trail.visit(at("b", "map"), 20_000.0);
        assert_eq!(trail.steps.len(), 4);
    }

    #[test]
    fn small_scrolls_move_the_step_and_a_jump_adds_one() {
        let store = store();
        let mut trail = walked();
        trail.read(None, 7500.0, &store);
        trail.read(Some("c38".into()), 9000.0, &store);
        assert_eq!(steps(&trail), ["a/grove", "b/grove", "c/review@c38"]);
        // Reading on slowly never adds a step, however far it leads.
        for ix in (20..38).rev() {
            trail.read(Some(format!("c{ix}").into()), 10_000.0, &store);
        }
        assert_eq!(steps(&trail).last().unwrap(), "c/review@c20");
        trail.read(Some("c2".into()), 30_000.0, &store);
        assert_eq!(steps(&trail), ["a/grove", "b/grove", "c/review@c20", "c/review@c2"]);
    }

    #[test]
    fn a_chat_that_has_not_caught_up_yet_is_ignored() {
        let mut trail = walked();
        trail.read(Some("b5".into()), 6001.0, &store());
        assert_eq!(steps(&trail), ["a/grove", "b/grove", "c/review"]);
    }

    #[test]
    fn going_back_records_nothing_and_forward_returns() {
        let store = store();
        let mut trail = walked();
        assert_eq!(trail.back(at("c", "review"), 9000.0), Some(at("b", "grove")));
        // The session opens first and its view after it.
        trail.visit(at("c", "review"), 9001.0);
        trail.visit(at("b", "grove"), 9002.0);
        trail.read(None, 9300.0, &store);
        assert_eq!(trail.back(at("b", "grove"), 9400.0), Some(at("a", "grove")));
        trail.visit(at("a", "grove"), 9401.0);
        assert_eq!(trail.back(at("a", "grove"), 9500.0), None);
        assert_eq!(trail.forward(at("a", "grove"), 9600.0), Some(at("b", "grove")));
        trail.visit(at("b", "grove"), 9601.0);
        assert_eq!(steps(&trail), ["a/grove", "b/grove", "c/review"]);
        // Somewhere new right after going back keeps the step it left.
        trail.visit(at("a", "terminal"), 9700.0);
        assert_eq!(steps(&trail), ["a/grove", "b/grove", "a/terminal"]);
        assert_eq!(trail.forward(at("a", "terminal"), 9800.0), None);
    }

    #[test]
    fn a_message_that_loads_late_keeps_its_step() {
        let store = store();
        let mut trail = walked();
        trail.read(None, 7000.0, &store);
        trail.read(Some("c3".into()), 9000.0, &store);
        trail.visit(at("a", "grove"), 12_000.0);
        let place = trail.back(at("a", "grove"), 15_000.0).unwrap();
        assert_eq!(place.message.as_deref(), Some("c3"));
        trail.visit(at("c", "review"), 15_001.0);
        trail.read(None, 15_300.0, &store);
        assert!(!trail.settled(15_300.0));
        // The chat stops one row above, which is not a scroll.
        trail.read(Some("c2".into()), 18_000.0, &store);
        trail.read(Some("c2".into()), 19_000.0, &store);
        assert_eq!(trail.current().unwrap().message.as_deref(), Some("c3"));
        assert_eq!(trail.steps.len(), 5);
    }

    #[test]
    fn moments_far_apart_are_steps() {
        let mut trail = walked();
        let moment = |at: Millis| Place { at: Some(at), ..self::at("c", "review") };
        trail.visit(moment(100_000.0), 9000.0);
        trail.visit(moment(110_000.0), 12_000.0);
        assert_eq!(trail.steps.len(), 4);
        assert_eq!(trail.current().unwrap().at, Some(110_000.0));
        trail.visit(moment(900_000.0), 15_000.0);
        trail.visit(at("c", "review"), 18_000.0);
        assert_eq!(trail.steps.len(), 6);
    }

    #[test]
    fn back_from_the_new_session_screen_returns_to_the_last_step() {
        let mut trail = walked();
        trail.visit(Place { view: Some("grove".into()), ..Place::default() }, 9000.0);
        assert!(!trail.settled(20_000.0));
        assert_eq!(trail.back(Place::default(), 20_000.0), Some(at("c", "review")));
        trail.visit(at("c", "review"), 20_001.0);
        assert_eq!(trail.back(at("c", "review"), 21_000.0), Some(at("b", "grove")));
    }

    #[test]
    fn deleted_sessions_are_skipped() {
        let mut trail = walked();
        trail.visit(at("a", "grove"), 9000.0);
        trail.visit(at("c", "map"), 12_000.0);
        trail.forget(&"b".into());
        assert_eq!(steps(&trail), ["a/grove", "c/review", "a/grove", "c/map"]);
        trail.forget(&"c".into());
        assert_eq!(steps(&trail), ["a/grove"]);
        assert_eq!(trail.back(Place::default(), 13_000.0), Some(at("a", "grove")));
        trail.forget(&"a".into());
        assert_eq!(trail.back(Place::default(), 14_000.0), None);
        trail.visit(at("b", "grove"), 15_000.0);
        assert_eq!(steps(&trail), ["b/grove"]);
    }

    #[test]
    fn the_trail_has_an_end() {
        let mut trail = Trail::default();
        for ix in 0..STEPS + 50 {
            trail.visit(at(if ix % 2 == 0 { "a" } else { "b" }, "grove"), ix as f64 * 5000.0);
        }
        assert_eq!((trail.steps.len(), trail.at), (STEPS, STEPS - 1));
    }

    fn visit(session: &str, message: Option<&str>, when: Millis) -> Visit {
        Visit {
            place: Place { message: message.map(Id::from), ..at(session, "grove") },
            when,
            title: "Add passkey sign-in".into(),
            ..Visit::default()
        }
    }

    #[test]
    fn a_place_is_listed_once_newest_first() {
        let store = store();
        let mut recents = Recents::default();
        assert!(recents.note(visit("a", Some("a10"), 1.0), &store));
        assert!(!recents.note(visit("a", Some("a10"), 2.0), &store));
        assert!(recents.note(visit("b", None, 3.0), &store));
        assert!(recents.note(visit("a", Some("a12"), 4.0), &store));
        assert!(recents.note(visit("a", Some("a30"), 5.0), &store));
        let found: Vec<_> = recents.visits.iter().map(|visit| visit.when).collect();
        assert_eq!(found, [5.0, 4.0, 3.0]);
        assert!(recents.forget(&"a".into()));
        assert!(!recents.forget(&"a".into()));
        assert_eq!(recents.visits.len(), 1);
    }

    #[test]
    fn survives_a_restart_and_a_damaged_entry() {
        let mut recents = Recents::default();
        recents.note(visit("a", Some("a10"), 1.0), &store());
        recents.note(visit("b", None, 3.0), &store());
        assert_eq!(Recents::parse(&recents.to_json()).unwrap(), recents);
        let mut trail = Trail::resume(&recents);
        assert_eq!(trail.back(Place::default(), 0.0), Some(at("b", "grove")));
        let odd = r#"{"places":[{"place":7},{"place":{}},{"place":{"session":"a"},"when":5}],"later":1}"#;
        assert_eq!(Recents::parse(odd).unwrap().visits.len(), 1);
        assert!(Recents::parse("{\"places\":[{").is_err());
    }

    #[test]
    fn says_where_a_place_is() {
        let clock = |_: Millis| "14:05".to_owned();
        let mut visit = visit("a", None, 0.0);
        assert_eq!(visit.name(), "Add passkey sign-in");
        assert_eq!(visit.about(clock), "At the newest message");
        visit.place.view = Some("review".into());
        assert_eq!(visit.name(), "Review of Add passkey sign-in");
        visit.agent = Some("coder".into());
        visit.place.message = Some("a3".into());
        visit.place.at = Some(5.0);
        visit.quote = "Extend createSession".into();
        assert_eq!(visit.name(), "coder in Add passkey sign-in");
        assert_eq!(
            visit.about(clock),
            "Review open · as it was at 14:05 · reading \u{201c}Extend createSession\u{201d}"
        );
    }

    #[test]
    fn days_turn_over_at_local_midnight() {
        let midnight = 100.0 * 86_400_000.0;
        assert_eq!(day(midnight - 1.0, midnight + 1.0, 0.0), "Yesterday");
        assert_eq!(day(midnight - 1.0, midnight + 1.0, 3_600_000.0), "Today");
        assert_eq!(day(0.0, midnight, 0.0), "Earlier");
    }
}
