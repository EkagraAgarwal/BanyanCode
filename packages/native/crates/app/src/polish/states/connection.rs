//! The bar that says the service is away, with a button that shows it was pressed.

use std::time::{Duration, Instant};

use gpui_kit::component::button::Button;
use gpui_kit::component::live_region::LiveRegion;
use gpui_kit::component::{Selectable, Sizable, h_flex};
use gpui_kit::prelude::*;
use gpui_kit::{App, Context, Entity, Global, SharedString, Subscription, Task, Window, div, px};

use crate::polish::Switch;
use crate::state::{AppState, Connection, Signal};
use crate::theme::Palette;

pub const STEADY: Switch = Switch {
    id: "steady-connection",
    label: "A steadier connection bar",
    hint: "Try again shows that it is trying, short drops no longer push the window down, and the bar says when the connection is back.",
};

/// A drop that heals sooner only shows as a word in the title bar.
const GRACE: Duration = Duration::from_millis(1200);
/// A refusal can come back at once. The button still shows that it was pressed.
const HELD: Duration = Duration::from_millis(900);
const BACK: Duration = Duration::from_millis(2200);

#[derive(Debug, PartialEq)]
enum Tone {
    Waiting,
    Trouble,
    Failed,
    Well,
}

#[derive(Debug, PartialEq)]
struct Face {
    tone: Tone,
    text: SharedString,
    /// The button, and whether it is held while a try runs.
    retry: Option<bool>,
}

/// What the bar knows. Time is a parameter.
#[derive(Default)]
struct Bar {
    away: Option<Instant>,
    back: Option<Instant>,
    pressed: Option<Instant>,
    tries: u32,
}

impl Bar {
    fn change(&mut self, connection: &Connection, now: Instant) {
        if !matches!(connection, Connection::Live | Connection::Demo) {
            self.back = None;
            self.away.get_or_insert(now);
            return;
        }
        // Only good news to someone who has seen the bad.
        self.back = self.away.filter(|away| self.tries > 0 || now.duration_since(*away) >= GRACE).map(|_| now);
        (self.away, self.pressed, self.tries) = (None, None, 0);
    }

    fn press(&mut self, now: Instant) {
        self.pressed = Some(now);
        self.tries += 1;
    }

    fn face(&self, connection: &Connection, now: Instant) -> Option<Face> {
        let within = |since: Option<Instant>, span| since.is_some_and(|since| now.duration_since(since) < span);
        let trying = matches!(connection, Connection::Starting(_)) && self.tries > 0 || within(self.pressed, HELD);
        let settled = self.tries > 0 || !within(self.away, GRACE);
        let face = |tone, text, retry| Some(Face { tone, text, retry });
        match connection {
            Connection::Live | Connection::Demo => {
                self.back.filter(|_| within(self.back, BACK))?;
                face(Tone::Well, "Connected again.".into(), None)
            }
            Connection::Starting(step) if settled => face(Tone::Waiting, step.clone(), trying.then_some(true)),
            _ if trying => face(Tone::Waiting, "Looking for the BanyanCode service".into(), Some(true)),
            Connection::Lost(_) if settled => face(
                Tone::Trouble,
                "The connection to BanyanCode dropped. Trying again on its own.".into(),
                Some(false),
            ),
            Connection::Failed(reason) => {
                let again = match self.tries {
                    0 => String::new(),
                    1 => " Tried once more.".into(),
                    tries => format!(" Tried {tries} more times."),
                };
                face(Tone::Failed, format!("BanyanCode did not start: {reason}{again}").into(), Some(false))
            }
            _ => None,
        }
    }

    /// When the bar next changes by itself.
    fn wake(&self, now: Instant) -> Option<Duration> {
        [(self.away, GRACE), (self.pressed, HELD), (self.back, BACK)]
            .into_iter()
            .filter_map(|(since, span)| Some(since? + span))
            .filter(|at| *at > now)
            .min()
            .map(|at| at.duration_since(now))
    }
}

pub struct ConnectionBar {
    state: Entity<AppState>,
    bar: Bar,
    timer: Option<Task<()>>,
    _subscription: Subscription,
}

struct Shared(Entity<ConnectionBar>);

impl Global for Shared {}

/// The bar for the shell, when the user wants this one.
pub fn bar(state: &Entity<AppState>, cx: &mut App) -> Option<Entity<ConnectionBar>> {
    if !STEADY.on(cx) {
        return None;
    }
    if let Some(shared) = cx.try_global::<Shared>() {
        return Some(shared.0.clone());
    }
    let state = state.clone();
    let bar = cx.new(|cx| {
        let subscription = cx.subscribe(&state, |this: &mut ConnectionBar, _, signal, cx| {
            if *signal == Signal::Connection {
                this.changed(cx);
            }
        });
        let mut this = ConnectionBar { state, bar: Bar::default(), timer: None, _subscription: subscription };
        this.changed(cx);
        this
    });
    cx.set_global(Shared(bar.clone()));
    Some(bar)
}

impl ConnectionBar {
    fn changed(&mut self, cx: &mut Context<Self>) {
        let connection = self.state.read(cx).connection.clone();
        self.bar.change(&connection, Instant::now());
        self.plan(cx);
    }

    fn press(&mut self, cx: &mut Context<Self>) {
        self.bar.press(Instant::now());
        self.state.update(cx, |state, cx| state.connect(cx));
        self.plan(cx);
    }

    fn plan(&mut self, cx: &mut Context<Self>) {
        cx.notify();
        self.timer = self.bar.wake(Instant::now()).map(|wake| {
            cx.spawn(async move |this, cx| {
                cx.background_executor().timer(wake).await;
                this.update(cx, |this, cx| this.plan(cx)).ok();
            })
        });
    }
}

impl Render for ConnectionBar {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = Palette::of(cx);
        let Some(face) = self.bar.face(&self.state.read(cx).connection, Instant::now()) else { return div() };
        let tone = match face.tone {
            Tone::Waiting => p.muted,
            Tone::Trouble => p.amber,
            Tone::Failed => p.coral,
            Tone::Well => p.leaf,
        };
        h_flex()
            .flex_none()
            .min_h(px(36.))
            .px_4()
            .py_1()
            .gap_3()
            .border_b_1()
            .border_color(p.line)
            .bg(p.lifted)
            .text_sm()
            .child(div().size(px(7.)).flex_none().rounded_full().bg(tone))
            .child(LiveRegion::new("connection-text", face.text).flex_1().min_w_0())
            .when_some(face.retry, |bar, trying| {
                bar.child(
                    Button::new("retry-connection")
                        .small()
                        // The same width for both words, so nothing jumps under the pointer.
                        .w(px(84.))
                        .label(if trying { "Trying" } else { "Try again" })
                        .selected(trying)
                        .on_click(cx.listener(move |this, _, _, cx| {
                            if !trying {
                                this.press(cx);
                            }
                        })),
                )
            })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn text(bar: &Bar, connection: &Connection, now: Instant) -> Option<(String, Option<bool>)> {
        bar.face(connection, now).map(|face| (face.text.to_string(), face.retry))
    }

    #[test]
    fn a_short_drop_never_shows_the_bar() {
        let (start, mut bar) = (Instant::now(), Bar::default());
        let lost = Connection::Lost("closed".into());
        bar.change(&lost, start);
        assert_eq!((text(&bar, &lost, start), bar.wake(start)), (None, Some(GRACE)));
        bar.change(&Connection::Live, start + GRACE / 2);
        assert_eq!((text(&bar, &Connection::Live, start + GRACE / 2), bar.wake(start + GRACE / 2)), (None, None));
    }

    #[test]
    fn a_long_drop_says_so_and_says_when_it_is_over() {
        let (start, mut bar) = (Instant::now(), Bar::default());
        let lost = Connection::Lost("closed".into());
        bar.change(&lost, start);
        let (shown, retry) = text(&bar, &lost, start + GRACE).unwrap_or_default();
        assert!(shown.starts_with("The connection to BanyanCode dropped"));
        assert_eq!(retry, Some(false));
        let healed = start + GRACE * 3;
        bar.change(&Connection::Live, healed);
        assert_eq!(text(&bar, &Connection::Live, healed), Some(("Connected again.".into(), None)));
        assert_eq!(text(&bar, &Connection::Live, healed + BACK), None);
        assert_eq!(bar.wake(healed + BACK), None);
    }

    #[test]
    fn a_press_is_held_even_when_the_refusal_comes_at_once() {
        let (start, mut bar) = (Instant::now(), Bar::default());
        let failed = Connection::Failed("No server answered.".into());
        bar.change(&failed, start);
        assert_eq!(
            text(&bar, &failed, start),
            Some(("BanyanCode did not start: No server answered.".into(), Some(false)))
        );
        bar.press(start);
        bar.change(&failed, start);
        assert_eq!(text(&bar, &failed, start).and_then(|face| face.1), Some(true));
        let after = start + HELD;
        assert!(
            text(&bar, &failed, after)
                .is_some_and(|face| face.0.ends_with("Tried once more.") && face.1 == Some(false))
        );
        bar.press(after);
        let twice = text(&bar, &failed, after + HELD).unwrap_or_default();
        assert!(twice.0.ends_with("Tried 2 more times."));
    }

    #[test]
    fn the_first_start_is_quiet_unless_it_takes_long() {
        let (start, mut bar) = (Instant::now(), Bar::default());
        let starting = Connection::Starting("Starting the BanyanCode service".into());
        bar.change(&starting, start);
        assert_eq!(text(&bar, &starting, start), None);
        assert_eq!(text(&bar, &starting, start + GRACE), Some(("Starting the BanyanCode service".into(), None)));
    }
}
