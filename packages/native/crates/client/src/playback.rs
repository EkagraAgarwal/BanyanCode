//! The clock of a demo: what is due, what was skipped, and the moments worth stopping at.
//! It reads no clock of its own. Every call that depends on time is given the time.

use std::collections::HashMap;

use serde_json::{Value, json};

use crate::demo::{Beat, Seed};
use crate::events::Event;
use crate::model::*;

pub const SPEEDS: [f64; 4] = [0.5, 1.0, 2.0, 4.0];
/// Going back shortly after a moment goes to the one before it, not to the same one again.
const SAME: f64 = 1_500.0;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    /// An agent starts working.
    Agent,
    Tool,
    ToolFailed,
    /// A question or a permission request.
    Question,
    End,
}

/// A point in the demo worth stopping at.
#[derive(Clone, Debug, PartialEq)]
pub struct Moment {
    /// Milliseconds since the demo opened, at normal speed.
    pub at: f64,
    pub kind: Kind,
    pub label: String,
}

struct Cue {
    at: f64,
    event: Event,
}

/// Plays beats against a clock the caller owns. Positions are demo time: milliseconds at normal speed.
pub struct Playback {
    cues: Vec<Cue>,
    moments: Vec<Moment>,
    length: f64,
    next: usize,
    /// Where the clock stood when it was last started, stopped or moved.
    base: f64,
    /// When the clock was last started, or None while it stands still.
    since: Option<Millis>,
    speed: f64,
    /// The time given to the last event, so none is ever dated before it.
    stamped: Millis,
}

impl Playback {
    pub fn new(seed: &Seed, beats: Vec<Beat>) -> Self {
        let mut at = 0_u64;
        let cues: Vec<Cue> = beats
            .into_iter()
            .map(|beat| {
                at = at.saturating_add(beat.after);
                Cue { at: at as f64, event: beat.event }
            })
            .collect();
        let length = cues.last().map_or(0.0, |cue| cue.at);
        let moments = moments(seed, &cues, length);
        Self { cues, moments, length, next: 0, base: 0.0, since: None, speed: 1.0, stamped: 0.0 }
    }

    pub fn length(&self) -> f64 {
        self.length
    }

    pub fn moments(&self) -> &[Moment] {
        &self.moments
    }

    pub fn speed(&self) -> f64 {
        self.speed
    }

    pub fn playing(&self) -> bool {
        self.since.is_some()
    }

    pub fn finished(&self) -> bool {
        self.next == self.cues.len()
    }

    pub fn position(&self, now: Millis) -> f64 {
        let run = self.since.map_or(0.0, |since| (now - since).max(0.0) * self.speed);
        (self.base + run).min(self.length)
    }

    pub fn play(&mut self, now: Millis) {
        if self.since.is_none() && !self.finished() {
            self.since = Some(now);
        }
    }

    pub fn pause(&mut self, now: Millis) {
        self.base = self.position(now);
        self.since = None;
    }

    pub fn set_speed(&mut self, speed: f64, now: Millis) {
        self.base = self.position(now);
        self.since = self.since.map(|_| now);
        self.speed = speed;
    }

    /// Everything that should have happened by now, dated so that it looks like it just did.
    pub fn due(&mut self, now: Millis) -> Vec<Event> {
        let to = self.position(now);
        let events = self.take(to, now, self.speed);
        if self.finished() {
            self.pause(now);
        }
        events
    }

    /// Real milliseconds until something is due, or None when nothing will be.
    pub fn wait(&self, now: Millis) -> Option<f64> {
        self.since?;
        let cue = self.cues.get(self.next)?;
        Some(((cue.at - self.position(now)) / self.speed).max(0.0))
    }

    /// Moves forward and hands over what was skipped.
    /// None when `to` lies before something that already happened: that needs a fresh start.
    pub fn jump(&mut self, to: f64, now: Millis) -> Option<Vec<Event>> {
        let to = to.clamp(0.0, self.length);
        if self.next > 0 && self.cues[self.next - 1].at > to {
            return None;
        }
        self.base = to;
        self.since = self.since.map(|_| now);
        let events = self.take(to, now, 1.0);
        if self.finished() {
            self.since = None;
        }
        Some(events)
    }

    /// Like [`Self::jump`] on a seed made for `now - to`, so what was skipped keeps its true pace.
    pub fn open_at(&mut self, to: f64, now: Millis) -> Vec<Event> {
        self.stamped = now - to;
        self.jump(to, now).unwrap_or_default()
    }

    /// The first moment ahead.
    pub fn after(&self, position: f64) -> Option<&Moment> {
        self.moments.iter().find(|moment| moment.at > position)
    }

    /// The moment before the one at `position`, or the start.
    pub fn before(&self, position: f64) -> f64 {
        self.moments.iter().rev().find(|moment| moment.at < position - SAME).map_or(0.0, |moment| moment.at)
    }

    /// The moments to draw on a track, `spacing` apart as a share of its length. Finished tools give way
    /// to any other mark, and the rest only to their own kind when they would sit on top of each other.
    pub fn marks(&self, spacing: f64) -> Vec<&Moment> {
        let room = spacing * self.length;
        let (mut last, mut large) = (f64::NEG_INFINITY, f64::NEG_INFINITY);
        self.moments
            .iter()
            .filter(|moment| {
                let keep = match moment.kind {
                    Kind::End => true,
                    Kind::Tool => moment.at - last >= room,
                    _ => moment.at - large >= room / 8.0,
                };
                if keep {
                    last = moment.at;
                    large = if moment.kind == Kind::Tool { large } else { moment.at };
                }
                keep
            })
            .collect()
    }

    fn take(&mut self, to: f64, now: Millis, speed: f64) -> Vec<Event> {
        let mut events = Vec::new();
        while let Some(cue) = self.cues.get(self.next).filter(|cue| cue.at <= to) {
            self.stamped = (now - (to - cue.at) / speed).max(self.stamped);
            events.push(dated(&cue.event, self.stamped));
            self.next += 1;
        }
        events
    }
}

/// The event as if it happened at `at`. A step also carries the time its request was sent.
fn dated(event: &Event, at: Millis) -> Event {
    let shift = at - event.created;
    let mut event = Event { created: at, ..event.clone() };
    let key = match event.kind.as_str() {
        "session.step.started" => "started",
        "session.retry.scheduled" => "at",
        _ => return event,
    };
    if let Some(time) = event.f64(key) {
        let mut data = (*event.data).clone();
        data[key] = json!(time + shift);
        event.data = data.into();
    }
    event
}

fn moments(seed: &Seed, cues: &[Cue], length: f64) -> Vec<Moment> {
    let mut titles: HashMap<String, String> =
        seed.sessions.iter().filter_map(|session| Some((session.id.to_string(), session.title.clone()?))).collect();
    let mut tools: HashMap<String, String> = HashMap::new();
    for part in seed.messages.iter().flat_map(|(_, messages)| messages).flat_map(|message| match &message.body {
        MessageBody::Assistant(assistant) => assistant.content.as_slice(),
        _ => &[],
    }) {
        if let Part::Tool(tool) = part {
            tools.insert(tool.id.clone(), tool.name.clone());
        }
    }
    let mut found = Vec::new();
    for cue in cues {
        let event = &cue.event;
        let session = event.str("sessionID").unwrap_or_default();
        let title = || titles.get(session).map_or("An agent", String::as_str);
        let tool = || tools.get(event.str("id").unwrap_or_default()).map_or("a tool", String::as_str);
        let nested = |key: &str| event.data.get(key).and_then(|form| form.get("title")).and_then(Value::as_str);
        let (kind, label) = match event.kind.as_str() {
            "session.created" => {
                if let Some(title) = event.str("title") {
                    titles.insert(session.to_owned(), title.to_owned());
                }
                continue;
            }
            "session.tool.input.started" => {
                let id = event.str("id").unwrap_or_default().to_owned();
                tools.insert(id, event.str("name").unwrap_or("a tool").to_owned());
                continue;
            }
            "session.execution.started" => (Kind::Agent, format!("{} starts", title())),
            "session.tool.success" => (Kind::Tool, format!("{}: {} finishes", title(), tool())),
            "session.tool.failed" => (Kind::ToolFailed, format!("{}: {} fails", title(), tool())),
            "form.created" => (Kind::Question, format!("Question: {}", nested("form").unwrap_or("needs your answer"))),
            "permission.asked" => {
                (Kind::Question, format!("Asks permission: {}", event.str("action").unwrap_or("needs your answer")))
            }
            _ => continue,
        };
        found.push(Moment { at: cue.at, kind, label });
    }
    if length > 0.0 {
        found.push(Moment { at: length, kind: Kind::End, label: "The end".to_owned() });
    }
    found
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::demo::{script, seed};
    use crate::store::Store;

    const NOW: Millis = 1_767_225_600_000.0;

    fn demo() -> Playback {
        Playback::new(&seed(NOW), script(NOW))
    }

    fn store(at: Millis) -> Store {
        let seed = seed(at);
        let mut store = Store::default();
        store.set_sessions(seed.sessions);
        for (id, messages) in seed.messages {
            store.set_messages(&id, messages, None);
        }
        store
    }

    /// Transcripts without the times, which differ with the pace.
    fn shape(store: &Store) -> Vec<(String, String)> {
        let mut all: Vec<_> = store
            .transcripts
            .iter()
            .map(|(id, transcript)| {
                let parts: Vec<_> = transcript
                    .messages
                    .iter()
                    .map(|message| match &message.body {
                        MessageBody::Assistant(assistant) => assistant
                            .content
                            .iter()
                            .map(|part| match part {
                                Part::Tool(tool) => format!("{} {:?}", tool.id, tool.state),
                                Part::Text { text } | Part::Reasoning { text, .. } => text.clone(),
                                Part::Unknown => String::new(),
                            })
                            .collect::<Vec<_>>()
                            .join("|"),
                        body => format!("{} {body:?}", message.id),
                    })
                    .collect();
                (id.to_string(), parts.join("\n"))
            })
            .collect();
        all.sort();
        all
    }

    fn all_at_once() -> Vec<(String, String)> {
        let mut store = store(NOW);
        for beat in script(NOW) {
            store.apply(&beat.event);
        }
        shape(&store)
    }

    #[test]
    fn plays_every_beat_once_and_in_order() {
        let (mut clock, mut store, mut now) = (demo(), store(NOW), NOW);
        clock.play(now);
        let (mut count, mut last) = (0, 0.0);
        while let Some(wait) = clock.wait(now) {
            now += wait.max(1.0);
            for event in clock.due(now) {
                assert!(event.created >= last && event.created <= now);
                last = event.created;
                count += 1;
                store.apply(&event);
            }
        }
        assert_eq!(count, script(NOW).len());
        assert!(clock.finished() && !clock.playing());
        assert_eq!(clock.position(now), clock.length());
        assert_eq!(shape(&store), all_at_once());
    }

    #[test]
    fn a_pause_stops_the_clock_and_leaves_nothing_old() {
        let mut clock = demo();
        clock.play(NOW);
        clock.due(NOW + 5_000.0);
        clock.pause(NOW + 5_000.0);
        assert_eq!(clock.wait(NOW + 9_000.0), None);
        assert_eq!(clock.position(NOW + 3_600_000.0), 5_000.0);
        assert!(clock.due(NOW + 3_600_000.0).is_empty());
        let resumed = NOW + 3_600_000.0;
        clock.play(resumed);
        let events = clock.due(resumed + 1_000.0);
        assert!(!events.is_empty());
        for event in &events {
            assert!(event.created >= resumed && event.created <= resumed + 1_000.0);
        }
    }

    #[test]
    fn a_step_moves_its_own_start_time_too() {
        let mut clock = demo();
        let later = NOW + 86_400_000.0;
        clock.play(later);
        let events = clock.due(later + 10_000.0);
        let step = events.iter().find(|event| event.kind == "session.step.started").unwrap();
        assert!((step.f64("started").unwrap() - step.created).abs() < 1.0);
    }

    #[test]
    fn speed_changes_keep_the_position() {
        let mut clock = demo();
        clock.play(NOW);
        clock.set_speed(4.0, NOW + 1_000.0);
        assert_eq!(clock.position(NOW + 1_000.0), 1_000.0);
        assert_eq!(clock.position(NOW + 2_000.0), 5_000.0);
        clock.set_speed(0.5, NOW + 2_000.0);
        assert_eq!(clock.position(NOW + 4_000.0), 6_000.0);
        clock.pause(NOW + 4_000.0);
        clock.set_speed(2.0, NOW + 9_000.0);
        assert!(!clock.playing());
        assert_eq!(clock.position(NOW + 9_000.0), 6_000.0);
    }

    #[test]
    fn a_clock_that_goes_back_does_not_rewind() {
        let mut clock = demo();
        clock.play(NOW);
        clock.due(NOW + 5_000.0);
        assert_eq!(clock.position(NOW - 60_000.0), 0.0);
        assert!(clock.due(NOW - 60_000.0).is_empty());
    }

    #[test]
    fn stepping_through_the_moments_ends_where_playing_does() {
        let (mut clock, mut store) = (demo(), store(NOW));
        let mut steps = 0;
        while let Some(at) = clock.after(clock.position(NOW)).map(|moment| moment.at) {
            for event in clock.jump(at, NOW).unwrap() {
                store.apply(&event);
            }
            steps += 1;
        }
        assert!(steps > 10);
        assert!(clock.finished());
        assert_eq!(shape(&store), all_at_once());
    }

    #[test]
    fn going_back_needs_a_fresh_start_that_keeps_the_pace() {
        let mut clock = demo();
        clock.jump(40_000.0, NOW);
        assert!(clock.jump(20_000.0, NOW).is_none());
        assert_eq!(clock.position(NOW), 40_000.0);

        let mut fresh = demo();
        let events = fresh.open_at(20_000.0, NOW);
        assert_eq!(fresh.position(NOW), 20_000.0);
        let first = events.first().unwrap().created;
        assert!(first < NOW - 15_000.0 && first >= NOW - 20_000.0);
        assert!(events.windows(2).all(|pair| pair[0].created <= pair[1].created));
        assert!(events.last().unwrap().created <= NOW);
    }

    #[test]
    fn moments_name_what_happens() {
        let clock = demo();
        let of = |kind| clock.moments().iter().filter(|moment| moment.kind == kind).count();
        assert_eq!(of(Kind::Question), 2);
        assert_eq!(of(Kind::End), 1);
        assert!(of(Kind::Agent) >= 2);
        assert!(clock.moments().windows(2).all(|pair| pair[0].at <= pair[1].at));
        // The seed started this call, so only the seed knows its name.
        assert_eq!(clock.moments()[0].label, "Server: passkey registration and login routes: edit finishes");
        assert!(clock.moments().iter().all(|moment| !moment.label.contains("An agent")));
    }

    #[test]
    fn back_goes_past_the_moment_just_reached() {
        let clock = demo();
        let (first, second) = (clock.moments()[0].at, clock.moments()[1].at);
        assert_eq!(clock.before(first + 200.0), 0.0);
        assert_eq!(clock.before(first + 2_000.0), first);
        assert!(clock.before(second) <= first);
        assert_eq!(clock.before(0.0), 0.0);
    }

    #[test]
    fn crowded_tool_marks_are_thinned_and_the_rest_stay() {
        let clock = demo();
        let marks = clock.marks(0.08);
        assert!(marks.len() < clock.moments().len());
        for kind in [Kind::Question, Kind::Agent, Kind::End] {
            let count = |list: Vec<&Moment>| list.iter().filter(|moment| moment.kind == kind).count();
            assert_eq!(count(marks.clone()), count(clock.moments().iter().collect()));
        }
    }

    #[test]
    fn an_empty_script_is_finished_at_once() {
        let mut clock = Playback::new(&seed(NOW), Vec::new());
        clock.play(NOW);
        assert!(!clock.playing() && clock.finished());
        assert!(clock.moments().is_empty());
        assert_eq!(clock.jump(10.0, NOW).map(|events| events.len()), Some(0));
    }
}
