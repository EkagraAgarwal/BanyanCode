//! A page in place of the empty app when the service cannot be reached.

use std::time::Duration;

use banyan_client::failure::{Advice, Failure};
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::clipboard::Clipboard;
use gpui_kit::component::{ActiveTheme, Sizable, StyledExt, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{AnyElement, App, Context, Div, Entity, SharedString, Subscription, Task, Window, div, px, relative};

use crate::polish::Switch;
use crate::state::{AppState, Connection, Signal};
use crate::theme::Palette;

pub const SWITCH: Switch = Switch {
    id: "service-page",
    label: "Explain when BanyanCode is not reachable",
    hint: "A page with the reason and what to do, in place of an empty app.",
};

/// A quick answer still shows the try, or the button seems dead.
const TRYING: Duration = Duration::from_millis(600);

/// The page, when the first connection failed. Once sessions have loaded they stay readable instead.
pub fn page(state: &Entity<AppState>, window: &mut Window, cx: &mut App) -> Option<AnyElement> {
    if !SWITCH.on(cx) {
        return None;
    }
    let page = window.use_keyed_state("service-page", cx, |_, cx| Page::new(state.clone(), cx));
    let known = page.read(cx).failure.is_some();
    let empty = state.read(cx).store.sessions.is_empty();
    (known && empty).then(|| page.into_any_element())
}

struct Page {
    state: Entity<AppState>,
    /// The last failure, kept while another try runs so the page does not blink away.
    failure: Option<(SharedString, Advice)>,
    tries: usize,
    details: bool,
    trying: bool,
    /// Runs while a try is too young to end on screen.
    young: Option<Task<()>>,
    _subscription: Subscription,
}

impl Page {
    fn new(state: Entity<AppState>, cx: &mut Context<Self>) -> Self {
        let subscription = cx.subscribe(&state, |this, _, signal, cx| {
            if *signal == Signal::Connection {
                this.sync(cx);
            }
        });
        let mut page = Self {
            state,
            failure: None,
            tries: 0,
            details: false,
            trying: false,
            young: None,
            _subscription: subscription,
        };
        page.sync(cx);
        page
    }

    fn sync(&mut self, cx: &mut Context<Self>) {
        match self.state.read(cx).connection.clone() {
            Connection::Failed(_) if self.young.is_some() => {}
            Connection::Failed(reason) => {
                self.trying = false;
                let same = self.failure.as_ref().is_some_and(|(known, _)| *known == reason);
                self.tries = if same { self.tries + 1 } else { 1 };
                let advice = Failure::parse(&reason).advice();
                self.failure = Some((reason, advice));
            }
            Connection::Starting(_) if self.failure.is_some() => {
                if !self.trying {
                    self.trying = true;
                    self.young = Some(cx.spawn(async move |this, cx| {
                        cx.background_executor().timer(TRYING).await;
                        this.update(cx, |this, cx| {
                            this.young = None;
                            this.sync(cx);
                        })
                        .ok();
                    }));
                }
            }
            Connection::Starting(_) => {}
            // The service answered: whatever comes next is another story.
            Connection::Live | Connection::Lost(_) | Connection::Demo => {
                self.failure = None;
                self.tries = 0;
                self.trying = false;
                self.young = None;
            }
        }
        cx.notify();
    }
}

fn boxed(p: Palette) -> Div {
    div().w_full().rounded(px(10.)).border_1().border_color(p.line_strong).bg(p.raised)
}

fn command(label: &'static str, command: String, p: Palette, cx: &App) -> Div {
    v_flex().w_full().gap_1p5().child(div().text_sm().text_color(p.muted).child(label)).child(
        boxed(p).child(
            h_flex()
                .pl_4()
                .pr_2()
                .py_2()
                .gap_3()
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .font_family(cx.theme().mono_font_family.clone())
                        .text_sm()
                        .child(command.clone()),
                )
                .child(
                    Clipboard::new("copy-command")
                        .value(command)
                        .label("Copy")
                        .accessibility_label("Copy the command")
                        .small(),
                ),
        ),
    )
}

impl Render for Page {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = Palette::of(cx);
        let Some((reason, advice)) = self.failure.clone() else { return div().into_any_element() };
        let note: Option<SharedString> = match &self.state.read(cx).connection {
            Connection::Starting(step) if self.trying => Some(step.clone()),
            _ if self.trying => Some("Looking for the BanyanCode service".into()),
            _ if self.tries > 1 => Some(format!("Tried {} times, with the same result.", self.tries).into()),
            _ => None,
        };
        let details = self.details;
        let actions = h_flex()
            .gap_2()
            .child(
                Button::new("service-retry")
                    .primary()
                    .label(if self.trying { "Trying" } else { "Try again" })
                    .loading(self.trying)
                    .on_click(cx.listener(|this, _, _, cx| {
                        if !this.trying {
                            this.state.update(cx, |state, cx| state.connect(cx));
                        }
                    })),
            )
            .child(
                Button::new("service-details")
                    .ghost()
                    .label(if details { "Hide details" } else { "Show details" })
                    .aria_expanded(details)
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.details = !this.details;
                        cx.notify();
                    })),
            )
            .children(note.map(|note| div().min_w_0().text_sm().text_color(p.faint).child(note)));
        div()
            .id("service-page")
            .size_full()
            .overflow_y_scroll()
            .bg(p.bg)
            .px_6()
            .child(
                // Starts at a fixed height, so opening the details moves nothing above them.
                v_flex()
                    .mx_auto()
                    .w_full()
                    .max_w(px(560.))
                    .pt(relative(0.16))
                    .pb_8()
                    .gap_6()
                    .child(
                        v_flex()
                            .gap_2()
                            .child(div().text_xl().font_semibold().child(advice.title))
                            .child(div().text_color(p.muted).line_height(relative(1.55)).child(advice.text)),
                    )
                    .children(advice.command.map(|(label, line)| command(label, line, p, cx)))
                    .children(advice.hint.map(|hint| div().text_sm().text_color(p.faint).child(hint)))
                    .child(actions)
                    .when(details, |page| {
                        page.child(
                            boxed(p).child(
                                h_flex()
                                    .items_start()
                                    .pl_4()
                                    .pr_2()
                                    .py_2()
                                    .gap_3()
                                    .child(
                                        div()
                                            .flex_1()
                                            .min_w_0()
                                            .py_1()
                                            .font_family(cx.theme().mono_font_family.clone())
                                            .text_xs()
                                            .text_color(p.muted)
                                            .child(reason.clone()),
                                    )
                                    .child(
                                        Clipboard::new("copy-details")
                                            .value(reason)
                                            .accessibility_label("Copy the details")
                                            .small(),
                                    ),
                            ),
                        )
                    }),
            )
            .into_any_element()
    }
}
