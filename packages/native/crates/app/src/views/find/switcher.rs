//! Flipping through the last used sessions with one hand, like a window switcher.

use std::time::Duration;

use banyan_client::mru::{Flip, Mru};
use banyan_client::{Id, MessageBody, Millis, Outcome, Part, Place, RunState, Store};
use gpui_kit::component::{WindowExt, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{
    AnyElement, Context, FontWeight, Hsla, KeyBinding, Role, SharedString, Size, Subscription, Task, Window, actions,
    div, px,
};

use super::{Feature, Reach};
use crate::state::{AppState, Signal, now};
use crate::theme::Palette;
use crate::words;

actions!(banyan_find, [NextSession, PreviousSession]);

pub const FEATURE: Feature = Feature {
    id: "switcher",
    label: "Quick switcher",
    line: "Hold Ctrl and tap Tab to flip through your last sessions. Let go of Ctrl to open one.",
    action: || Box::new(NextSession),
    keys: |cx| {
        cx.bind_keys([
            KeyBinding::new("ctrl-tab", NextSession, None),
            KeyBinding::new("ctrl-shift-tab", PreviousSession, None),
        ]);
    },
    make: |reach, window, cx| cx.new(|cx| Switcher::new(reach, window, cx)).into(),
    listen: |root, view| {
        let Ok(view) = view.clone().downcast::<Switcher>() else { return root };
        let (next, previous, released, keys) = (view.clone(), view.clone(), view.clone(), view);
        root.on_action(move |_: &NextSession, window, cx| next.update(cx, |this, cx| this.tap(false, window, cx)))
            .on_action(move |_: &PreviousSession, window, cx| {
                previous.update(cx, |this, cx| this.tap(true, window, cx))
            })
            .on_modifiers_changed(move |event, _, cx| {
                if !event.modifiers.control {
                    released.update(cx, |this, cx| this.land(cx));
                }
            })
            .capture_key_down(move |event, _, cx| {
                if event.keystroke.key == "escape" && keys.read(cx).flip.is_some() {
                    cx.stop_propagation();
                    keys.update(cx, |this, cx| this.cancel(cx));
                }
            })
    },
};

const MOST: usize = 8;
const COLUMNS: usize = 4;
const CARD: Size<f32> = Size { width: 236., height: 132. };
const GAP: f32 = 10.;
/// Room for the panel's edges and the line under the cards.
const AROUND: Size<f32> = Size { width: 72., height: 110. };
/// A quick tap lands before the cards would show, so they do not flash.
const QUICK: Duration = Duration::from_millis(140);

struct Switcher {
    reach: Reach,
    mru: Mru,
    flip: Option<Flip>,
    shown: bool,
    waiting: Option<Task<()>>,
    _subscriptions: Vec<Subscription>,
}

impl Switcher {
    fn new(reach: Reach, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let subscriptions = vec![
            cx.subscribe(&reach.state, |this: &mut Self, state, signal, cx| {
                if *signal == Signal::Active
                    && let Some(id) = &state.read(cx).active
                {
                    this.mru.touch(id);
                }
            }),
            // Letting go of the key in another window is never told to this one.
            cx.observe_window_activation(window, |this, window, cx| {
                if !window.is_window_active() {
                    this.cancel(cx);
                }
            }),
        ];
        let mut mru = Mru::default();
        if let Some(id) = &reach.state.read(cx).active {
            mru.touch(id);
        }
        Self { reach, mru, flip: None, shown: false, waiting: None, _subscriptions: subscriptions }
    }

    fn tap(&mut self, back: bool, window: &Window, cx: &mut Context<Self>) {
        if let Some(flip) = &mut self.flip {
            flip.step(back);
            self.shown = true;
            cx.notify();
            return;
        }
        let (columns, rows) = room(window);
        let state = self.reach.state.read(cx);
        let ids = self.mru.order(&state.store, state.active.as_ref(), MOST.min(columns * rows));
        self.flip = Flip::new(ids, state.active.as_ref(), back);
        self.shown = false;
        if !window.modifiers().control {
            return self.land(cx);
        }
        self.waiting = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(QUICK).await;
            this.update(cx, |this, cx| {
                this.shown = true;
                cx.notify();
            })
            .ok();
        }));
    }

    fn cancel(&mut self, cx: &mut Context<Self>) {
        self.waiting = None;
        if self.flip.take().is_some() {
            cx.notify();
        }
    }

    /// Opens the picked session.
    fn land(&mut self, cx: &mut Context<Self>) {
        let Some(flip) = &self.flip else { return };
        let id = flip.picked().clone();
        self.cancel(cx);
        let state = self.reach.state.read(cx);
        if state.active.as_ref() == Some(&id) {
            return;
        }
        let idle = state.store.session(&id).and_then(|session| session.info.time.idle);
        self.reach.state.update(cx, |state, cx| {
            if let Some(idle) = idle
                && state.api.is_some()
            {
                state.call("mark it read", cx, |api| api.mark_viewed(&id, idle));
            }
        });
        self.reach.go(Place::session(id), cx);
    }

    fn card(&self, ix: usize, id: &Id, picked: bool, p: Palette, cx: &mut Context<Self>) -> Option<AnyElement> {
        let state = self.reach.state.read(cx);
        let session = state.store.session(id)?;
        let title = session.info.title.clone().filter(|title| !title.is_empty());
        let title = SharedString::from(title.unwrap_or_else(|| "Untitled session".into()));
        let (doing, tone) = doing(state, id, p);
        let helpers = working(&state.store, id);
        let mut foot = age(session.info.time.updated, now());
        if state.active.as_ref() == Some(id) {
            foot = "Open now".to_owned();
        }
        Some(
            v_flex()
                .id(("switch-to", ix))
                .role(Role::ListBoxOption)
                .aria_label(title.clone())
                .aria_selected(picked)
                .w(px(CARD.width))
                .h(px(CARD.height))
                .p_3()
                .gap_1()
                .rounded(px(8.))
                .border_2()
                .border_color(if picked { p.lime } else { p.line })
                .bg(if picked { p.lifted } else { p.bg })
                .hover(|card| card.bg(p.lifted))
                .cursor_pointer()
                .on_click(cx.listener(move |this, _, _, cx| {
                    if let Some(flip) = &mut this.flip {
                        flip.at = ix.min(flip.ids.len() - 1);
                    }
                    this.land(cx);
                }))
                .child(
                    h_flex()
                        .gap_2()
                        .child(div().size(px(8.)).flex_none().rounded_full().bg(p.run(session.run)))
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .truncate()
                                .text_xs()
                                .text_color(p.muted)
                                .child(folder(&session.info.location.directory).to_owned()),
                        )
                        .when(helpers > 0, |line| {
                            line.child(
                                div().flex_none().text_xs().text_color(p.lime).child(format!("{helpers} working")),
                            )
                        }),
                )
                .child(div().text_sm().font_weight(FontWeight::MEDIUM).line_clamp(2).child(title))
                .child(div().flex_1())
                .child(div().truncate().text_xs().text_color(tone).child(doing))
                .child(div().text_xs().text_color(p.faint).child(foot))
                .into_any_element(),
        )
    }
}

impl Render for Switcher {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        // A dialog takes the keys, and with them the news that the key was let go.
        if self.flip.is_some() && window.has_active_dialog(cx) {
            self.flip = None;
        }
        let Some(flip) = self.flip.clone().filter(|_| self.shown) else { return div().into_any_element() };
        let p = Palette::of(cx);
        let columns = room(window).0.min(flip.ids.len());
        let cards: Vec<AnyElement> =
            flip.ids.iter().enumerate().filter_map(|(ix, id)| self.card(ix, id, ix == flip.at, p, cx)).collect();
        let key = if cfg!(target_os = "macos") { "Control" } else { "Ctrl" };
        div()
            .id("switcher")
            .absolute()
            .inset_0()
            .occlude()
            .flex()
            .items_center()
            .justify_center()
            .bg(p.bg.opacity(0.65))
            .on_click(cx.listener(|this, _, _, cx| this.cancel(cx)))
            .child(
                v_flex()
                    .p_3()
                    .gap_3()
                    .rounded(px(12.))
                    .border_1()
                    .border_color(p.line_strong)
                    .bg(p.raised)
                    .child(
                        h_flex()
                            .id("switcher-cards")
                            .role(Role::ListBox)
                            .aria_label("Last used sessions")
                            .flex_wrap()
                            .w(px(columns as f32 * (CARD.width + GAP) - GAP))
                            .gap(px(GAP))
                            .children(cards),
                    )
                    .child(div().text_xs().text_color(p.faint).child(format!(
                        "Tab goes on, Shift+Tab goes back. Let go of {key} to open, Esc to stay here."
                    ))),
            )
            .into_any_element()
    }
}

/// Columns and rows of cards that fit the window.
fn room(window: &Window) -> (usize, usize) {
    let size = window.viewport_size().map(f32::from);
    let fit = |space: f32, card: f32| ((space + GAP) / (card + GAP)).max(1.) as usize;
    (fit(size.width - AROUND.width, CARD.width).min(COLUMNS), fit(size.height - AROUND.height, CARD.height))
}

/// What the lead agent does now, or how its last turn ended, and the colour for it.
fn doing(state: &AppState, id: &Id, p: Palette) -> (String, Hsla) {
    let store = &state.store;
    let asked = |session: &Id| store.root_of(session).is_some_and(|root| root.info.id == *id);
    if store.forms.iter().any(|form| asked(&form.session)) {
        return ("Has a question for you".into(), p.amber);
    }
    if store.permissions.iter().any(|ask| asked(&ask.session)) {
        return ("Needs your permission".into(), p.amber);
    }
    let Some(session) = store.session(id) else { return (String::new(), p.muted) };
    let tone = if session.run == RunState::Failed { p.coral } else { p.muted };
    (state_of(store, id, session.run, session.info.outcome), tone)
}

fn state_of(store: &Store, id: &Id, run: RunState, outcome: Option<Outcome>) -> String {
    let messages = store.transcript(id).map(|known| known.messages.as_slice()).unwrap_or_default();
    let last = messages.iter().rev().find_map(|message| match &message.body {
        MessageBody::Assistant(assistant) => Some(assistant),
        _ => None,
    });
    let parts = last.map(|assistant| assistant.content.as_slice()).unwrap_or_default();
    let answer = parts.iter().rev().find_map(|part| match part {
        Part::Text { text } => text.lines().map(str::trim).find(|line| !line.is_empty()),
        _ => None,
    });
    let running = parts.iter().rev().find_map(|part| match part {
        Part::Tool(tool) if tool.state.is_live() => Some(words::action(tool)),
        _ => None,
    });
    match run {
        RunState::Thinking | RunState::Working => running.unwrap_or_else(|| "Thinking".into()),
        RunState::Writing => "Writing an answer".into(),
        RunState::Retrying => "Waiting to try again".into(),
        RunState::Failed => "Stopped with an error".into(),
        RunState::Interrupted => "Stopped before it was done".into(),
        RunState::Idle => match (answer, outcome) {
            (Some(answer), _) => format!("Done: {answer}"),
            (None, Some(_)) => "Done".into(),
            (None, None) => "Not working".into(),
        },
    }
}

/// Subagents at any depth that are busy now.
fn working(store: &Store, root: &Id) -> usize {
    let busy = store.sessions.values().filter(|session| session.info.parent.is_some() && session.run.is_live());
    busy.filter(|session| store.root_of(&session.info.id).is_some_and(|top| top.info.id == *root)).count()
}

fn folder(directory: &str) -> &str {
    directory.rsplit(['/', '\\']).find(|part| !part.is_empty()).unwrap_or("No folder")
}

fn age(then: Millis, now: Millis) -> String {
    let minutes = ((now - then) / 60_000.0).max(0.0) as u64;
    match minutes {
        0 => "just now".to_owned(),
        1..60 => format!("{minutes}m ago"),
        60..1440 => format!("{}h ago", minutes / 60),
        1440..2880 => "1 day ago".to_owned(),
        _ => format!("{} days ago", minutes / 1440),
    }
}

#[cfg(test)]
mod tests {
    use banyan_client::demo;

    use super::*;

    #[test]
    fn says_what_a_session_does_or_how_it_ended() {
        let seed = demo::seed(1.0e12);
        let mut store = Store::default();
        store.set_sessions(seed.sessions);
        for (id, messages) in seed.messages {
            store.set_messages(&id, messages, None);
        }
        let of = |id: &str, run| state_of(&store, &id.into(), run, Some(Outcome::Succeeded));
        assert!(of("ses_other_search", RunState::Idle).starts_with("Done: Found a missing index"));
        assert_eq!(of("ses_other_search", RunState::Failed), "Stopped with an error");
        assert_eq!(of("ses_other_search", RunState::Working), "Thinking");
        assert_eq!(of("not-loaded", RunState::Idle), "Done");
        assert_eq!(state_of(&store, &"not-loaded".into(), RunState::Idle, None), "Not working");
    }

    #[test]
    fn ages_read_plainly() {
        let day = 86_400_000.0;
        assert_eq!(
            [0.0, 5.0 / 1440.0, 0.5, 1.2, 9.0].map(|days| age(0.0, days * day)),
            ["just now", "5m ago", "12h ago", "1 day ago", "9 days ago"]
        );
    }
}
