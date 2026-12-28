//! A quiet line in the title bar for requests that take long enough to wonder about.

use std::time::{Duration, Instant};

use gpui_kit::component::live_region::LiveRegion;
use gpui_kit::component::{Icon, IconName, Sizable, h_flex};
use gpui_kit::prelude::*;
use gpui_kit::{App, Context, Entity, Global, Task, Window, div, px};

use crate::polish::Switch;
use crate::settings::Settings;
use crate::theme::Palette;

pub const BUSY: Switch = Switch {
    id: "busy-line",
    label: "Say what is on its way",
    hint: "Shows a short line in the title bar while a request takes time, and when it is done.",
};

/// Quicker requests stay silent, so nothing flickers.
const SLOW: Duration = Duration::from_millis(150);
/// A line that has just appeared stays long enough to be read as a line.
const SHOWN: Duration = Duration::from_millis(500);
const DONE: Duration = Duration::from_millis(1800);
const STILL: Duration = Duration::from_secs(8);
/// One step of the three cubes. A slow timer costs far less than a spinner that turns every frame.
const STEP: Duration = Duration::from_millis(220);

/// How a request's own name for itself reads while it runs and once it is done.
const VERBS: &[(&str, &str, &str)] = &[
    ("answer", "Answering", "answered"),
    ("archive", "Archiving", "archived"),
    ("cancel", "Cancelling", "cancelled"),
    ("change", "Changing", "changed"),
    ("delete", "Deleting", "deleted"),
    ("fork", "Forking", "forked"),
    ("keep", "Keeping", "kept"),
    ("list", "Loading", "loaded"),
    ("load", "Loading", "loaded"),
    ("open", "Opening", "opened"),
    ("read", "Loading", "loaded"),
    ("rename", "Renaming", "renamed"),
    ("run", "Running", "finished"),
    ("save", "Saving", "saved"),
    ("send", "Sending", "sent"),
    ("skip", "Skipping", "skipped"),
    ("start", "Starting", "started"),
    ("steer", "Steering", "steered"),
    ("stop", "Stopping", "stopped"),
    ("switch", "Switching", "switched"),
];

/// Names that do not turn into a line word by word.
const PHRASES: &[(&str, &str, &str)] = &[
    ("go back", "Going back", "Went back"),
    ("see what is running", "Checking what is running", "Checked"),
    ("undo going back", "Returning to the latest point", "Back at the latest point"),
];

/// "send the message" as "Sending the message" and "Message sent".
fn wording(what: &str) -> (String, String) {
    if let Some((_, doing, done)) = PHRASES.iter().find(|(name, ..)| *name == what) {
        return ((*doing).to_owned(), (*done).to_owned());
    }
    let (verb, object) = what.split_once(' ').unwrap_or((what, ""));
    let Some((_, doing, done)) = VERBS.iter().find(|(name, ..)| *name == verb) else {
        return ("Working".to_owned(), "Done".to_owned());
    };
    let (determiner, noun) = object.split_once(' ').unwrap_or(("", object));
    let noun = if matches!(determiner, "the" | "a" | "an" | "your" | "its" | "this") { noun } else { object };
    let mut letters = noun.chars();
    let done = match letters.next() {
        Some(first) => format!("{}{} {done}", first.to_uppercase(), letters.as_str()),
        None => "Done".to_owned(),
    };
    (format!("{doing} {object}").trim_end().to_owned(), done)
}

/// The app fetches these by itself, so they never say that they are done.
fn is_fetch(what: &str) -> bool {
    matches!(what.split(' ').next(), Some("list" | "load" | "read" | "see"))
}

struct Call {
    id: u64,
    what: &'static str,
    since: Instant,
    ended: Option<Instant>,
}

impl Call {
    fn slow(&self, now: Instant) -> bool {
        self.ended.unwrap_or(now).duration_since(self.since) >= SLOW
    }

    /// When a finished call leaves the line.
    fn gone(&self) -> Option<Instant> {
        let ended = self.ended?;
        Some(if is_fetch(self.what) { ended.max(self.since + SLOW + SHOWN) } else { ended + DONE })
    }
}

#[derive(Clone, Debug, PartialEq)]
enum Line {
    Doing(String),
    Done(String),
}

/// The requests in flight and what to say about them. Time is a parameter.
#[derive(Default)]
struct Calls {
    next: u64,
    list: Vec<Call>,
}

impl Calls {
    fn begin(&mut self, what: &'static str, now: Instant) -> u64 {
        self.next += 1;
        self.list.push(Call { id: self.next, what, since: now, ended: None });
        self.next
    }

    /// A failure has its own notice, and a quick answer needs no words.
    fn end(&mut self, id: u64, succeeded: bool, now: Instant) {
        self.list.retain_mut(|call| {
            if call.id == id {
                call.ended = Some(now);
                return succeeded && call.slow(now);
            }
            call.gone().is_none_or(|gone| gone > now)
        });
    }

    fn line(&self, now: Instant) -> Option<Line> {
        let shown =
            || self.list.iter().rev().filter(|call| call.slow(now) && call.gone().is_none_or(|gone| gone > now));
        let own = |call: &&Call| !is_fetch(call.what);
        if let Some(call) = shown().filter(own).find(|call| call.ended.is_none()) {
            return Some(Line::Doing(still(call, now)));
        }
        if let Some(call) = shown().find(own) {
            return Some(Line::Done(wording(call.what).1));
        }
        let mut fetches = shown();
        let first = fetches.next()?;
        Some(Line::Doing(if fetches.next().is_some() { "Loading".to_owned() } else { still(first, now) }))
    }

    /// When the line next changes by itself.
    fn wake(&self, now: Instant) -> Option<Duration> {
        let moments = self.list.iter().flat_map(|call| match call.gone() {
            Some(gone) => [Some(gone), None],
            None => [Some(call.since + SLOW), Some(call.since + STILL)],
        });
        moments.flatten().filter(|at| *at > now).min().map(|at| at.duration_since(now))
    }
}

fn still(call: &Call, now: Instant) -> String {
    let doing = wording(call.what).0;
    if call.ended.unwrap_or(now).duration_since(call.since) < STILL {
        return doing;
    }
    let mut letters = doing.chars();
    let first = letters.next().map(|first| first.to_lowercase().to_string()).unwrap_or_default();
    format!("Still {first}{}", letters.as_str())
}

/// The line itself. A view of its own, so its steps repaint nothing else.
pub struct BusyLine {
    calls: Calls,
    line: Option<Line>,
    step: usize,
    timer: Option<Task<()>>,
}

struct Shared(Entity<BusyLine>);

impl Global for Shared {}

fn shared(cx: &mut App) -> Entity<BusyLine> {
    if let Some(shared) = cx.try_global::<Shared>() {
        return shared.0.clone();
    }
    let line = cx.new(|_| BusyLine { calls: Calls::default(), line: None, step: 0, timer: None });
    cx.set_global(Shared(line.clone()));
    line
}

/// The line for the title bar, when the user wants it.
pub fn line(cx: &mut App) -> Option<Entity<BusyLine>> {
    BUSY.on(cx).then(|| shared(cx))
}

/// Notes that a request left. Hand the answer to [`end`].
pub fn begin(what: &'static str, cx: &mut App) -> Option<u64> {
    // Opening a session marks it read by itself; the user asked for nothing.
    if !BUSY.on(cx) || what == "mark it read" {
        return None;
    }
    Some(shared(cx).update(cx, |busy, cx| {
        let id = busy.calls.begin(what, Instant::now());
        busy.plan(cx);
        id
    }))
}

pub fn end(call: Option<u64>, succeeded: bool, cx: &mut App) {
    let Some(id) = call else { return };
    shared(cx).update(cx, |busy, cx| {
        busy.calls.end(id, succeeded, Instant::now());
        busy.plan(cx);
    });
}

impl BusyLine {
    /// Shows what holds now and sleeps until that changes. With nothing to say there is no timer.
    fn plan(&mut self, cx: &mut Context<Self>) {
        let now = Instant::now();
        let line = self.calls.line(now);
        if line != self.line {
            self.line = line;
            cx.notify();
        }
        let steps = Settings::get(cx).effects.motion && matches!(self.line, Some(Line::Doing(_)));
        let wake = self.calls.wake(now).into_iter().chain(steps.then_some(STEP)).min();
        self.timer = wake.map(|wake| {
            cx.spawn(async move |this, cx| {
                cx.background_executor().timer(wake).await;
                this.update(cx, |this, cx| {
                    if steps {
                        this.step = (this.step + 1) % 3;
                        cx.notify();
                    }
                    this.plan(cx);
                })
                .ok();
            })
        });
    }
}

impl Render for BusyLine {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = Palette::of(cx);
        let line = h_flex().flex_none().gap_2().text_sm().text_color(p.muted);
        match &self.line {
            None => line,
            Some(Line::Doing(text)) => {
                let lit = self.step;
                let cubes = (0..3)
                    .map(|ix| div().size(px(5.)).rounded(px(1.)).bg(if ix == lit { p.lime } else { p.line_strong }));
                line.child(h_flex().gap(px(2.)).children(cubes)).child(LiveRegion::new("busy-line", text.clone()))
            }
            Some(Line::Done(text)) => line
                .child(Icon::new(IconName::Check).xsmall().text_color(p.leaf))
                .child(LiveRegion::new("busy-line", text.clone())),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(start: Instant, ms: u64) -> Instant {
        start + Duration::from_millis(ms)
    }

    fn doing(text: &str) -> Option<Line> {
        Some(Line::Doing(text.into()))
    }

    #[test]
    fn every_request_reads_as_a_line() {
        let lines = [
            ("send the message", "Sending the message", "Message sent"),
            ("send your answer", "Sending your answer", "Answer sent"),
            ("answer the request", "Answering the request", "Request answered"),
            ("start a session", "Starting a session", "Session started"),
            ("run the command", "Running the command", "Command finished"),
            ("stop the agent", "Stopping the agent", "Agent stopped"),
            ("steer the agent", "Steering the agent", "Agent steered"),
            ("switch the model", "Switching the model", "Model switched"),
            ("change the agent", "Changing the agent", "Agent changed"),
            ("skip the question", "Skipping the question", "Question skipped"),
            ("cancel the message", "Cancelling the message", "Message cancelled"),
            ("fork the session", "Forking the session", "Session forked"),
            ("rename the session", "Renaming the session", "Session renamed"),
            ("archive the session", "Archiving the session", "Session archived"),
            ("delete the session", "Deleting the session", "Session deleted"),
            ("keep this point", "Keeping this point", "Point kept"),
            ("go back", "Going back", "Went back"),
            ("undo going back", "Returning to the latest point", "Back at the latest point"),
            ("load older messages", "Loading older messages", "Older messages loaded"),
            ("read usage limits", "Loading usage limits", "Usage limits loaded"),
            ("load its agents", "Loading its agents", "Agents loaded"),
            ("frobnicate the widget", "Working", "Done"),
            ("save", "Saving", "Done"),
            ("", "Working", "Done"),
        ];
        for (what, doing, done) in lines {
            assert_eq!(wording(what), (doing.to_owned(), done.to_owned()), "{what}");
        }
    }

    #[test]
    fn quick_answers_and_failures_say_nothing() {
        let (start, mut calls) = (Instant::now(), Calls::default());
        let quick = calls.begin("send the message", start);
        assert_eq!(calls.line(at(start, 100)), None);
        calls.end(quick, true, at(start, 100));
        assert_eq!((calls.line(at(start, 200)), calls.wake(at(start, 200))), (None, None));

        let failing = calls.begin("stop the agent", at(start, 1000));
        assert_eq!(calls.line(at(start, 1200)), doing("Stopping the agent"));
        calls.end(failing, false, at(start, 1300));
        assert_eq!((calls.line(at(start, 1300)), calls.wake(at(start, 1300))), (None, None));
    }

    #[test]
    fn a_slow_action_is_named_then_done_then_gone() {
        let (start, mut calls) = (Instant::now(), Calls::default());
        let id = calls.begin("send the message", start);
        assert_eq!(calls.wake(start), Some(SLOW));
        assert_eq!(calls.line(start + SLOW), doing("Sending the message"));
        assert_eq!(calls.wake(start + SLOW), Some(STILL - SLOW));
        assert_eq!(calls.line(start + STILL), doing("Still sending the message"));
        calls.end(id, true, at(start, 9000));
        assert_eq!(calls.line(at(start, 9000)), Some(Line::Done("Message sent".into())));
        let gone = at(start, 9000) + DONE;
        assert_eq!(calls.wake(at(start, 9000)), Some(DONE));
        assert_eq!((calls.line(gone), calls.wake(gone)), (None, None));
    }

    #[test]
    fn the_users_own_request_comes_before_what_the_app_fetches() {
        let (start, mut calls) = (Instant::now(), Calls::default());
        let sessions = calls.begin("list sessions", start);
        assert_eq!(calls.line(at(start, 200)), doing("Loading sessions"));
        let models = calls.begin("list models", start);
        assert_eq!(calls.line(at(start, 200)), doing("Loading"));
        let send = calls.begin("send the message", at(start, 100));
        assert_eq!(calls.line(at(start, 300)), doing("Sending the message"));
        calls.end(send, true, at(start, 300));
        assert_eq!(calls.line(at(start, 300)), Some(Line::Done("Message sent".into())));
        calls.end(sessions, true, at(start, 5000));
        assert_eq!(calls.line(at(start, 5000)), doing("Loading models"));
        calls.end(models, true, at(start, 5001));
        assert_eq!(calls.line(at(start, 5001)), None);
    }

    #[test]
    fn a_fetch_that_has_just_appeared_stays_a_moment() {
        let (start, mut calls) = (Instant::now(), Calls::default());
        let id = calls.begin("load the session", start);
        calls.end(id, true, at(start, 160));
        assert_eq!(calls.line(at(start, 400)), doing("Loading the session"));
        assert_eq!(calls.line(start + SLOW + SHOWN), None);
    }
}
