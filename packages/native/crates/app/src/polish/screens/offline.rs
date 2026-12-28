//! A strip for a dropped connection: since when, what still works and what waits.

use std::time::{Duration, Instant};

use banyan_client::failure::{Failure, span, until_next};
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::{Sizable, h_flex};
use gpui_kit::prelude::*;
use gpui_kit::{AnyElement, App, Context, Entity, SharedString, Subscription, Task, Window, div, px};

use crate::polish::Switch;
use crate::state::{AppState, Connection, Signal};
use crate::theme::Palette;

pub const SWITCH: Switch = Switch {
    id: "offline-strip",
    label: "Say what works while the connection is away",
    hint: "Since when it is gone, what you can still do, and a word when it is back.",
};

/// Most drops heal at once and are not worth a word.
const BLIP: Duration = Duration::from_millis(1200);
const WELCOME: Duration = Duration::from_secs(4);

/// Takes the place of the plain bar from the first drop until the connection is back.
pub fn strip(
    state: &Entity<AppState>,
    plain: Option<AnyElement>,
    window: &mut Window,
    cx: &mut App,
) -> Option<AnyElement> {
    if !SWITCH.on(cx) {
        return plain;
    }
    let strip = window.use_keyed_state("offline-strip", cx, |_, cx| Strip::new(state.clone(), cx));
    match strip.read(cx).phase {
        Phase::Here => plain,
        Phase::Blip(_) => None,
        Phase::Away(_) | Phase::Back(_) => Some(strip.into_any_element()),
    }
}

#[derive(Clone, Copy)]
enum Phase {
    Here,
    Blip(Instant),
    Away(Instant),
    /// Connected again, after this long.
    Back(Duration),
}

struct Strip {
    state: Entity<AppState>,
    phase: Phase,
    clock: Option<Task<()>>,
    _subscription: Subscription,
}

impl Strip {
    fn new(state: Entity<AppState>, cx: &mut Context<Self>) -> Self {
        let subscription = cx.subscribe(&state, |this, _, signal, cx| {
            if *signal == Signal::Connection {
                this.sync(cx);
            }
        });
        let mut strip = Self { state, phase: Phase::Here, clock: None, _subscription: subscription };
        strip.sync(cx);
        strip
    }

    fn sync(&mut self, cx: &mut Context<Self>) {
        match (&self.state.read(cx).connection, self.phase) {
            (Connection::Lost(_), Phase::Here | Phase::Back(_)) => {
                let since = Instant::now();
                self.phase = Phase::Blip(since);
                self.after(BLIP, cx, move |this, cx| {
                    this.phase = Phase::Away(since);
                    this.tick(cx);
                });
            }
            (Connection::Live, Phase::Blip(_)) => {
                self.phase = Phase::Here;
                self.clock = None;
            }
            (Connection::Live, Phase::Away(since)) => {
                self.phase = Phase::Back(since.elapsed());
                self.after(WELCOME, cx, |this, _| this.phase = Phase::Here);
            }
            _ => {}
        }
        cx.notify();
    }

    /// Wakes up only when the words change, once a minute at most.
    fn tick(&mut self, cx: &mut Context<Self>) {
        let Phase::Away(since) = self.phase else { return };
        let next = Duration::from_secs_f64(until_next(since.elapsed().as_secs_f64()) + 0.05);
        self.after(next, cx, |this, cx| this.tick(cx));
    }

    fn after(
        &mut self,
        wait: Duration,
        cx: &mut Context<Self>,
        run: impl FnOnce(&mut Self, &mut Context<Self>) + 'static,
    ) {
        self.clock = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(wait).await;
            this.update(cx, |this, cx| {
                run(this, cx);
                cx.notify();
            })
            .ok();
        }));
    }
}

impl Render for Strip {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = Palette::of(cx);
        let connection = self.state.read(cx).connection.clone();
        let trying = matches!(connection, Connection::Starting(_));
        let (tone, what, more): (_, SharedString, SharedString) = match self.phase {
            Phase::Back(away) => (
                p.moss,
                "Connected again".into(),
                format!("It was away for {}. Loading what you missed.", span(away.as_secs_f64())).into(),
            ),
            Phase::Away(since) => {
                let what = format!("Connection lost {} ago", span(since.elapsed().as_secs_f64())).into();
                match connection {
                    Connection::Starting(step) => (p.amber, what, step),
                    Connection::Failed(reason) => (
                        p.coral,
                        what,
                        format!("{}. You can still read.", Failure::parse(&reason).advice().title).into(),
                    ),
                    _ => (p.amber, what, "You can still read. Sending works again once it is back.".into()),
                }
            }
            Phase::Here | Phase::Blip(_) => return div().into_any_element(),
        };
        let away = matches!(self.phase, Phase::Away(_));
        h_flex()
            .flex_none()
            .min_h(px(36.))
            .px_4()
            .py_1()
            .gap_3()
            .border_b_1()
            .border_color(p.line)
            .bg(p.raised)
            .text_sm()
            .child(div().size(px(7.)).flex_none().rounded_full().bg(tone))
            .child(
                h_flex()
                    .flex_1()
                    .min_w_0()
                    .flex_wrap()
                    .gap_x_2()
                    .child(div().child(what))
                    .child(div().text_color(p.muted).child(more)),
            )
            .when(away, |strip| {
                strip.child(
                    Button::new("offline-retry")
                        .ghost()
                        .small()
                        .label("Try now")
                        .loading(trying)
                        .tooltip("Look for the service again, and start it if it is not running")
                        .on_click(cx.listener(|this, _, _, cx| this.state.update(cx, |state, cx| state.connect(cx)))),
                )
            })
            .into_any_element()
    }
}
