//! The chat beside the stage: transcript, asks and composer for the shown session.

pub mod above;
mod asks;
mod composer;
mod parts;
mod picture;
#[allow(dead_code)]
mod reveal;
mod transcript;

use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::message_scroller::{MessageScroller, MessageScrollerState};
use gpui_kit::component::{IconName, Sizable, StyledExt, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{AnyElement, Context, Entity, SharedString, StyleRefinement, Subscription, Window, div, px};
use rustc_hash::FxHashSet;

use banyan_client::{Change, Id};

use self::asks::Asks;
use self::composer::Composer;
use self::transcript::{Builder, Row};
use crate::settings::Settings;
use crate::state::{AppState, Signal};
use crate::theme::Palette;

/// The widest a line of reading text gets.
const MEASURE: f32 = 760.;

#[derive(Default)]
struct Top {
    seen: bool,
    asked: Option<String>,
}

impl Top {
    fn frame(&mut self) {
        if !std::mem::take(&mut self.seen) {
            self.asked = None;
        }
    }

    fn ask(&mut self, cursor: &str) -> bool {
        self.seen = true;
        if self.asked.as_deref() == Some(cursor) {
            return false;
        }
        self.asked = Some(cursor.to_owned());
        true
    }
}

pub struct Chat {
    state: Entity<AppState>,
    scroller: Entity<MessageScrollerState>,
    composer: Entity<Composer>,
    asks: Entity<Asks>,
    builder: Builder,
    rows: Vec<Row>,
    shown: Option<Id>,
    /// Rows the user clicked, flipping their default fold.
    toggled: FxHashSet<SharedString>,
    /// Long outputs the user asked to see whole.
    whole: FxHashSet<SharedString>,
    /// Events arrive faster than frames, so rows are rebuilt once per frame.
    dirty: bool,
    top: Top,
    _subscriptions: Vec<Subscription>,
}

impl Chat {
    pub fn new(state: Entity<AppState>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let composer = cx.new(|cx| Composer::new(state.clone(), window, cx));
        let asks = cx.new(|cx| Asks::new(state.clone(), window, cx));
        let subscriptions = vec![
            cx.subscribe(&state, |this: &mut Self, state, signal, cx| {
                let state = state.read(cx);
                let relevant = match signal {
                    Signal::Store(Change::Transcript(id) | Change::Message { session: id, .. }) => {
                        // A subagent's steps move the last action on its card.
                        Some(id) == state.shown() || state.family().contains(id)
                    }
                    Signal::Store(Change::Session(_) | Change::Sessions | Change::Catalog) => true,
                    Signal::Active | Signal::Focus | Signal::Playhead => true,
                    Signal::Store(_)
                    | Signal::Stage
                    | Signal::Connection
                    | Signal::Done(_)
                    | Signal::Notice(_)
                    | Signal::Goal(_)
                    | Signal::Plan(_)
                    | Signal::ClaudeSignIn
                    | Signal::Ask(_) => false,
                };
                if relevant {
                    this.dirty = true;
                    cx.notify();
                }
            }),
            cx.observe_global::<Settings>(|this, cx| {
                this.scroller.update(cx, |scroller, cx| scroller.remeasure(cx));
                cx.notify();
            }),
        ];
        Self {
            scroller: cx.new(|cx| MessageScrollerState::new(0, cx)),
            state,
            composer,
            asks,
            builder: Builder::default(),
            rows: Vec::new(),
            shown: None,
            toggled: FxHashSet::default(),
            whole: FxHashSet::default(),
            dirty: true,
            top: Top::default(),
            _subscriptions: subscriptions,
        }
    }

    /// Rebuilds the rows and tells the list only about what changed, so it keeps its place.
    fn sync(&mut self, cx: &mut Context<Self>) {
        if !std::mem::take(&mut self.dirty) {
            return;
        }
        let state = self.state.read(cx);
        let shown = state.shown().cloned();
        if shown != self.shown {
            self.shown = shown.clone();
            self.builder.clear();
            self.rows.clear();
            self.toggled.clear();
            self.whole.clear();
            self.top = Top::default();
            self.scroller.update(cx, |scroller, cx| scroller.reset(0, cx));
        }
        let state = self.state.read(cx);
        let rows = match shown.as_deref().and_then(|id| state.store.transcript(id)) {
            Some(known) => {
                let revert = shown
                    .as_deref()
                    .and_then(|id| state.store.session(id))
                    .and_then(|session| session.info.revert.as_ref())
                    .map(|revert| revert.message.as_str());
                self.builder.rows(&known.messages, known.older.is_some(), state.playhead, revert)
            }
            None => Vec::new(),
        };
        let old = &self.rows;
        let head = old.iter().zip(&rows).take_while(|(a, b)| a.key == b.key).count();
        let room = old.len().min(rows.len()) - head;
        let tail = old.iter().rev().zip(rows.iter().rev()).take(room).take_while(|(a, b)| a.key == b.key).count();
        let changed: Vec<usize> = (0..head)
            .map(|ix| (ix, ix))
            .chain((0..tail).map(|back| (old.len() - 1 - back, rows.len() - 1 - back)))
            .filter(|&(before, after)| !old[before].same(&rows[after]))
            .map(|(_, after)| after)
            .collect();
        let replaced = head..old.len() - tail;
        let added = rows.len() - tail - head;
        let fresh = old.is_empty();
        self.rows = rows;
        let count = self.rows.len();
        self.scroller.update(cx, |scroller, cx| {
            if fresh {
                if count > 0 {
                    scroller.reset(count, cx);
                }
                return;
            }
            if !replaced.is_empty() || added > 0 {
                scroller.splice(replaced, added, cx);
            }
            for ix in changed {
                scroller.remeasure_items(ix..ix + 1, cx);
            }
        });
    }

    fn open(&self, key: &SharedString, by_default: bool) -> bool {
        by_default != self.toggled.contains(key)
    }

    fn toggle(&mut self, key: SharedString, ix: usize, cx: &mut Context<Self>) {
        if !self.toggled.remove(&key) {
            self.toggled.insert(key);
        }
        self.remeasure(ix, cx);
    }

    fn remeasure(&mut self, ix: usize, cx: &mut Context<Self>) {
        self.scroller.update(cx, |scroller, cx| {
            scroller.remeasure_items(ix..ix + 1, cx);
        });
        cx.notify();
    }

    fn header(&self, p: Palette, cx: &mut Context<Self>) -> Option<AnyElement> {
        let state = self.state.read(cx);
        let session = state.store.session(state.focus.as_ref()?)?;
        let agent = session.info.agent.clone().unwrap_or_else(|| "agent".into());
        let title = session.info.title.clone().unwrap_or_default();
        Some(
            h_flex()
                .flex_none()
                .gap_2()
                .px_3()
                .h(px(44.))
                .border_b_1()
                .border_color(p.line)
                .child(
                    Button::new("back-to-lead")
                        .ghost()
                        .small()
                        .icon(IconName::ArrowLeft)
                        .label("Lead")
                        .tooltip("Back to the lead agent")
                        .on_click(
                            cx.listener(|this, _, _, cx| this.state.update(cx, |state, cx| state.focus_on(None, cx))),
                        ),
                )
                .child(div().size(px(8.)).flex_none().rounded_full().bg(p.run(session.run)))
                .child(div().flex_none().text_sm().font_semibold().child(agent))
                .child(div().flex_1().min_w_0().truncate().text_sm().text_color(p.muted).child(title))
                .into_any_element(),
        )
    }

    /// The bars that sit between the transcript and the asks.
    fn bars(&self, p: Palette, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let state = self.state.read(cx);
        let mut bars = Vec::new();
        let bar = |text: String| {
            h_flex()
                .mx_3()
                .mb_2()
                .px_3()
                .py_1()
                .gap_2()
                .flex_none()
                .rounded(p.corners.large)
                .border_1()
                .border_color(p.line_strong)
                .bg(p.raised)
                .text_sm()
                .child(div().flex_1().min_w_0().child(text))
        };
        if let Some(at) = state.playhead {
            bars.push(
                bar(format!("Looking at {}", parts::clock(at)))
                    .child(Button::new("back-to-live").small().label("Back to live").on_click(
                        cx.listener(|this, _, _, cx| this.state.update(cx, |state, cx| state.seek(None, cx))),
                    ))
                    .into_any_element(),
            );
        }
        let reverted = state
            .shown()
            .filter(|id| state.store.session(id).is_some_and(|session| session.info.revert.is_some()))
            .cloned();
        if let Some(id) = reverted {
            let keep = id.clone();
            bars.push(
                bar("Went back. The chat and files are as they were before that message.".to_owned())
                    .child(Button::new("keep-revert").small().label("Keep").on_click(cx.listener(
                        move |this, _, _, cx| {
                            this.state.update(cx, |state, cx| {
                                state.call("keep this point", cx, |api| api.commit_revert(&keep))
                            })
                        },
                    )))
                    .child(Button::new("undo-revert").small().ghost().label("Undo").on_click(cx.listener(
                        move |this, _, _, cx| {
                            this.state
                                .update(cx, |state, cx| state.call("undo going back", cx, |api| api.clear_revert(&id)))
                        },
                    )))
                    .into_any_element(),
            );
        }
        bars
    }

    fn transcript(&self, p: Palette, cx: &mut Context<Self>) -> AnyElement {
        if self.rows.is_empty() {
            let state = self.state.read(cx);
            let loading = state
                .shown()
                .is_some_and(|id| state.api.is_some() && !state.store.transcript(id).is_some_and(|known| known.loaded));
            let text = match (loading, state.playhead) {
                (true, _) => "Loading",
                (false, Some(_)) => "Nothing had happened yet",
                (false, None) => "No messages yet",
            };
            let placeholder = div().flex_1().flex().items_center().justify_center().text_color(p.faint).child(text);
            if loading {
                return v_flex()
                    .flex_1()
                    .min_h_0()
                    .child(crate::views::progress::bar(p, "transcript-loading", cx))
                    .child(placeholder)
                    .into_any_element();
            }
            return placeholder.into_any_element();
        }
        let chat = cx.entity().downgrade();
        div()
            .flex_1()
            .min_h_0()
            .child(
                MessageScroller::new("transcript", self.scroller.clone(), move |ix, window, cx| {
                    chat.update(cx, |chat, cx| chat.marked_row(ix, window, cx))
                        .unwrap_or_else(|_| div().into_any_element())
                })
                .with_row_style(StyleRefinement::default().pb(px(10.)).px_4())
                .with_jump_button_renderer(|button| button.label("Jump to latest")),
            )
            .into_any_element()
    }
}

impl Render for Chat {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.sync(cx);
        self.top.frame();
        let p = Palette::of(cx);
        let state = self.state.read(cx);
        if state.active.is_none() {
            let folder =
                state.directory.rsplit(['/', '\\']).find(|part| !part.is_empty()).unwrap_or_default().to_owned();
            return v_flex()
                .size_full()
                .justify_center()
                .child(
                    v_flex()
                        .items_center()
                        .gap_1()
                        .pb_4()
                        .child(div().text_xl().font_semibold().child("What should we work on?"))
                        .child(div().text_sm().text_color(p.muted).child(folder)),
                )
                .child(self.composer.clone())
                .into_any_element();
        }
        let header = self.header(p, cx);
        let transcript = self.transcript(p, cx);
        let bars = self.bars(p, cx);
        v_flex()
            .size_full()
            .min_h_0()
            .children(header)
            .children(above::shown(cx))
            .child(transcript)
            .children(bars)
            .children(crate::views::find::left_off::bar(parts::clock, cx))
            .child(self.asks.clone())
            .child(self.composer.clone())
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::Top;

    #[test]
    fn older_messages_are_asked_for_once_per_visit_to_the_top() {
        let mut top = Top::default();
        assert!(top.ask("a"));
        top.frame();
        assert!(!top.ask("a"), "a failure must not repeat on every frame");
        assert!(top.ask("b"));
        top.frame();
        top.frame();
        assert!(top.ask("b"), "coming back tries again");
    }
}
