//! The chat beside the stage: transcript, asks and composer for the shown session.

pub mod above;
mod asks;
mod composer;
mod overview;
mod parts;
pub mod picture;
pub mod prompts;
#[allow(dead_code)]
mod reveal;
mod transcript;

use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::menu::{DropdownMenu, PopupMenu, PopupMenuItem};
use gpui_kit::component::message_scroller::{MessageScroller, MessageScrollerState};
use gpui_kit::component::{IconName, Selectable, Sizable, StyledExt, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{
    AnyElement, Context, Entity, FocusHandle, KeyDownEvent, Role, SharedString, StyleRefinement, Subscription,
    TestSupportExt, Window, div, px,
};
use rustc_hash::FxHashSet;

use banyan_client::{Change, Id, RunState};

use self::asks::Asks;
use self::composer::Composer;
use self::transcript::{Builder, Item, Kind, Row, Tone};
pub use self::transcript::{diff_lines, diff_text};
use crate::settings::Settings;
use crate::state::{AppState, Signal};
use crate::theme::Palette;
use crate::views::again;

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

/// Which part of the chat column the user picked.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum Tab {
    #[default]
    Chat,
    NeedsYou,
}

impl Tab {
    fn ix(self) -> usize {
        match self {
            Tab::Chat => 0,
            Tab::NeedsYou => 1,
        }
    }

    fn label(self) -> &'static str {
        match self {
            Tab::Chat => "Chat",
            Tab::NeedsYou => "Needs you",
        }
    }
}

/// Whether a row stays in focus reading: what people and agents wrote, failed work and errors.
/// Only tool rows that worked, thoughts and other notes go.
fn readable(row: &Row) -> bool {
    match &row.kind {
        Kind::One(item) => match &**item {
            Item::Tool(call) => call.failed.is_some(),
            Item::Thought { .. } => false,
            Item::Note { tone, .. } => *tone == Tone::Error,
            _ => true,
        },
        Kind::End { .. } => true,
        Kind::Group(_) => false,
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
    overview: overview::Overview,
    tab: Tab,
    /// Focus reading is on for the Chat tab. Computed in sync so rows and their styling agree.
    reading: bool,
    pending: usize,
    tab_focus: [FocusHandle; 2],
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
                    // Only the tint of one card changes, not what the rows say.
                    Signal::PointedFile => false,
                    Signal::Pointed => {
                        cx.notify();
                        false
                    }
                    Signal::Store(Change::Transcript(id) | Change::Message { session: id, .. }) => {
                        // A subagent's steps move the last action on its card.
                        Some(id) == state.shown() || state.family().contains(id)
                    }
                    Signal::Store(Change::Session(_) | Change::Sessions | Change::Catalog) => true,
                    Signal::Store(Change::Permissions | Change::Forms) => true,
                    Signal::Active | Signal::Focus | Signal::Playhead => true,
                    Signal::Store(_)
                    | Signal::Stage
                    | Signal::Connection
                    | Signal::Done(_)
                    | Signal::Notice(_)
                    | Signal::Goal(_)
                    | Signal::Plan(_)
                    | Signal::Spend(_)
                    | Signal::ClaudeSignIn
                    | Signal::Ask(_) => false,
                };
                if relevant {
                    this.dirty = true;
                    cx.notify();
                }
            }),
            cx.observe_global::<Settings>(|this, cx| {
                this.dirty = true;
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
            overview: overview::Overview::default(),
            tab: Tab::Chat,
            reading: false,
            pending: 0,
            tab_focus: [cx.focus_handle(), cx.focus_handle()],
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
            self.tab = Tab::Chat;
            self.scroller.update(cx, |scroller, cx| scroller.reset(0, cx));
        }
        let state = self.state.read(cx);
        self.pending = if state.is_live() { asks::pending(state) } else { 0 };
        self.reading = self.tab == Tab::Chat && Settings::get(cx).focus_reading;
        let reading = self.reading;
        let mut rows = match shown.as_deref().and_then(|id| state.store.transcript(id)) {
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
        if reading {
            rows.retain(readable);
        }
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
        self.overview.read(&self.rows);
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

    fn focus_agent(&mut self, id: Id, cx: &mut Context<Self>) {
        self.state.update(cx, |state, cx| state.focus_on(Some(id), cx));
    }

    /// The shown agent, its model, and a menu of the whole family. At a moment in the past the
    /// dot is moss: a run now is newer than the moment.
    fn head(&self, p: Palette, cx: &mut Context<Self>) -> Option<AnyElement> {
        let state = self.state.read(cx);
        let shown = state.shown()?.clone();
        let session = state.store.session(&shown)?;
        let run = if state.playhead.is_none() { Some(session.run) } else { None };
        let name = asks::agent_name(state, &shown);
        let items: Vec<(Id, String, String, RunState, bool)> = state
            .family()
            .iter()
            .map(|id| {
                let run = state.store.session(id).map_or(RunState::Idle, |session| {
                    if state.playhead.is_none() { session.run } else { RunState::Idle }
                });
                let last = state.store.transcript(id).map_or_else(
                    || "No steps yet".to_owned(),
                    |known| parts::last_action(&known.messages, state.playhead),
                );
                (id.clone(), asks::agent_name(state, id), last, run, *id == shown)
            })
            .collect();
        let model = state.model_in_use();
        let model_name = match (model.as_ref(), model.as_ref().and_then(|model| state.store.model(model))) {
            (_, Some(known)) => known.name.clone(),
            (Some(model), None) => model.id.clone(),
            (None, None) => "Default model".to_owned(),
        };
        let away = state.active.as_ref() != Some(&shown);
        let view = cx.entity().downgrade();
        Some(
            h_flex()
                .flex_none()
                .items_center()
                .gap_2()
                .px_3()
                .h(px(40.))
                .when(away, |row| {
                    row.child(
                        Button::new("back-to-lead")
                            .ghost()
                            .small()
                            .icon(IconName::ArrowLeft)
                            .tooltip("Back to the lead agent")
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.state.update(cx, |state, cx| state.focus_on(None, cx))
                            })),
                    )
                })
                .child(
                    Button::new("agent-menu")
                        .ghost()
                        .small()
                        .accessibility_label("Switch agent")
                        .dropdown_caret(true)
                        .child(div().size(px(8.)).flex_none().rounded_full().bg(run.map_or(p.moss, |run| p.run(run))))
                        .child(div().max_w(px(220.)).truncate().text_sm().font_semibold().child(name))
                        .dropdown_menu(move |mut menu: PopupMenu, _, _| {
                            for (id, who, doing, run_state, here) in &items {
                                let (view, id) = (view.clone(), id.clone());
                                let (who, doing) = (who.clone(), doing.clone());
                                let (run_state, here) = (*run_state, *here);
                                menu = menu.item(
                                    PopupMenuItem::element(move |_, cx| {
                                        let p = Palette::of(cx);
                                        h_flex()
                                            .gap_2()
                                            .items_center()
                                            .w(px(300.))
                                            .px_1()
                                            .py_1()
                                            .child(div().size(px(8.)).flex_none().rounded_full().bg(p.run(run_state)))
                                            .child(div().flex_none().text_sm().font_semibold().child(who.clone()))
                                            .child(
                                                div()
                                                    .flex_1()
                                                    .min_w_0()
                                                    .truncate()
                                                    .text_sm()
                                                    .text_color(p.muted)
                                                    .child(doing.clone()),
                                            )
                                    })
                                    .checked(here)
                                    .on_click(move |_, _, cx| {
                                        view.update(cx, |this, cx| this.focus_agent(id.clone(), cx)).ok();
                                    }),
                                );
                            }
                            menu
                        }),
                )
                .child(div().flex_1().min_w_0().truncate().text_sm().text_color(p.muted).child(model_name))
                .into_any_element(),
        )
    }

    fn choose(&mut self, tab: Tab, cx: &mut Context<Self>) {
        self.tab = tab;
        self.dirty = true;
        cx.notify();
    }

    /// Chat and Needs you, with the focus reading switch at the right end.
    fn tab_row(&self, p: Palette, cx: &mut Context<Self>) -> AnyElement {
        let tabs = [Tab::Chat, Tab::NeedsYou];
        let reading = Settings::get(cx).focus_reading;
        let handles = self.tab_focus.clone();
        let rows: Vec<AnyElement> = tabs
            .iter()
            .enumerate()
            .map(|(pos, &tab)| {
                let label = tab.label();
                let active = tab == self.tab;
                // One tab stop for the list, on the tab that is showing. Arrows move between tabs.
                self.tab_focus[tab.ix()].clone().tab_stop(active);
                let move_to = handles.clone();
                let keys = tabs;
                let pending = self.pending;
                div()
                    .id(label)
                    .test_support()
                    .track_focus(&self.tab_focus[tab.ix()])
                    .role(Role::Tab)
                    .aria_label(label)
                    .aria_selected(active)
                    .px_2()
                    .h(px(40.))
                    .flex()
                    .flex_none()
                    .items_center()
                    .gap_1()
                    .text_sm()
                    .cursor_pointer()
                    .border_b_2()
                    .border_color(if active { p.text } else { gpui_kit::transparent_black() })
                    .text_color(if active { p.text } else { p.muted })
                    .hover(|tab| tab.text_color(p.text))
                    .focus_visible(|tab| tab.bg(p.lifted).text_color(p.text))
                    .when(active, |tab| tab.font_semibold())
                    .child(label)
                    .when(tab == Tab::NeedsYou && pending > 0, |tab| {
                        tab.child(
                            div()
                                .flex_none()
                                .min_w(px(16.))
                                .px_1()
                                .rounded(px(3.))
                                .bg(p.amber)
                                .text_color(p.bg)
                                .text_xs()
                                .font_semibold()
                                .text_center()
                                .child(pending.to_string()),
                        )
                    })
                    .on_key_down(cx.listener(move |_this, event: &KeyDownEvent, window, cx| {
                        let next = match event.keystroke.key.as_str() {
                            "left" | "up" => Some(keys[(pos + keys.len() - 1) % keys.len()]),
                            "right" | "down" => Some(keys[(pos + 1) % keys.len()]),
                            "home" => keys.first().copied(),
                            "end" => keys.last().copied(),
                            _ => None,
                        };
                        if let Some(next) = next {
                            move_to[next.ix()].focus(window, cx);
                            cx.stop_propagation();
                        }
                        // Enter and Space reach on_click through the keyboard click GPUI sends a focused element.
                    }))
                    .on_click(cx.listener(move |this, _, _, cx| this.choose(tab, cx)))
                    .into_any_element()
            })
            .collect();
        h_flex()
            .flex_none()
            .items_center()
            .px_2()
            .border_b_1()
            .border_color(p.line)
            .child(h_flex().id("chat-tabs").role(Role::TabList).min_w_0().children(rows))
            .child(div().flex_1())
            .child(
                Button::new("focus-reading")
                    .ghost()
                    .small()
                    .icon(IconName::BookOpen)
                    .selected(reading)
                    .tooltip("Focus reading")
                    .on_click(cx.listener(|_, _, _, cx| Settings::change(cx, |s| s.focus_reading = !s.focus_reading))),
            )
            .into_any_element()
    }

    /// Above the composer: the shown agent's ask, or one line naming another agent that waits.
    fn pinned_area(&self, p: Palette, cx: &mut Context<Self>) -> Option<AnyElement> {
        if self.tab != Tab::Chat {
            return None;
        }
        let state = self.state.read(cx);
        // Asks are about now, so they stay out of a look at the past.
        if !state.is_live() {
            return None;
        }
        match asks::pinned(state) {
            asks::Pinned::Mine => Some(self.asks.clone().into_any_element()),
            asks::Pinned::Other(id) => {
                let name = asks::sentence_name(state, &id);
                Some(
                    div()
                        .flex_none()
                        .w_full()
                        .flex()
                        .justify_center()
                        .px_3()
                        .pb_2()
                        .child(
                            div().w_full().max_w(px(MEASURE)).child(
                                h_flex()
                                    .gap_2()
                                    .items_center()
                                    .child(div().size(px(8.)).flex_none().rounded_full().bg(p.amber))
                                    .child(
                                        div()
                                            .flex_1()
                                            .min_w_0()
                                            .truncate()
                                            .text_sm()
                                            .child(format!("{name} needs an answer")),
                                    )
                                    .child(
                                        Button::new("show-needs-you")
                                            .ghost()
                                            .small()
                                            .label("Show")
                                            .on_click(cx.listener(|this, _, _, cx| this.choose(Tab::NeedsYou, cx))),
                                    ),
                            ),
                        )
                        .into_any_element(),
                )
            }
            asks::Pinned::Nobody => None,
        }
    }

    fn needs(&self) -> AnyElement {
        div()
            .id("chat-needs")
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .child(v_flex().pt_2().child(self.asks.clone()))
            .into_any_element()
    }

    /// The bars that sit between the transcript and the composer.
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

    fn transcript(&mut self, p: Palette, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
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
            let text = if !loading && self.reading { "Nothing to read yet" } else { text };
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
        let strip = Settings::get(cx).chat_strip;
        div()
            .relative()
            .flex_1()
            .min_h_0()
            .child(
                MessageScroller::new("transcript", self.scroller.clone(), move |ix, window, cx| {
                    chat.update(cx, |chat, cx| chat.marked_row(ix, window, cx))
                        .unwrap_or_else(|_| div().into_any_element())
                })
                .with_row_style(StyleRefinement::default().pb(px(10.)).pl_4().pr(px(if strip {
                    overview::WIDTH + 6.
                } else {
                    16.
                })))
                .scrollbar(!strip)
                .with_jump_button_renderer(|button| button.label("Jump to latest")),
            )
            .when(strip, |area| area.children(self.overview(p, window, cx)))
            .children(self.prompt_bar(p, cx))
            .into_any_element()
    }
}

/// Ways to begin: what the button says, and what it writes for you to finish or send.
const STARTS: [(&str, &str); 4] = [
    ("Review my changes", "Review my uncommitted changes and say what to fix before I commit."),
    ("Explain the code", "Explain how this project is put together and where to start reading."),
    ("Plan a change", "Write a plan first: "),
    ("Find a bug", "Find a real bug in this project, show how it happens, and fix it."),
];

impl Chat {
    /// Under the empty composer: a few ways to begin, and sessions worth coming back to.
    fn beginnings(&self, p: Palette, cx: &mut Context<Self>) -> AnyElement {
        let start = |(label, text): (&'static str, &'static str)| {
            Button::new(SharedString::from(label)).outline().small().label(label).on_click(
                cx.listener(move |this, _, _, cx| this.state.update(cx, |_, cx| cx.emit(Signal::Ask(text.into())))),
            )
        };
        let starts: Vec<_> = STARTS.map(start).into_iter().collect();
        let sessions = again::rows(&self.state, 5, p, cx);
        v_flex()
            .px_3()
            .pt_1()
            .gap_6()
            .child(h_flex().flex_wrap().gap_1p5().children(starts))
            .when(!sessions.is_empty(), |page| {
                page.child(
                    v_flex()
                        .child(div().pb_1().text_xs().text_color(p.muted).child("Pick up again"))
                        .child(v_flex().mx(px(-8.)).children(sessions)),
                )
            })
            .into_any_element()
    }
}

impl Render for Chat {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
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
                .children((window.viewport_size().height > px(560.)).then(|| self.beginnings(p, cx)))
                .into_any_element();
        }
        let chat = self.tab == Tab::Chat;
        let head = if chat { self.head(p, cx) } else { None };
        let tabs = self.tab_row(p, cx);
        self.asks.update(cx, |asks, cx| asks.set_place(if chat { asks::Place::Pinned } else { asks::Place::List }, cx));
        let middle = if chat { self.transcript(p, window, cx) } else { self.needs() };
        let bars = self.bars(p, cx);
        let pinned = self.pinned_area(p, cx);
        v_flex()
            .size_full()
            .min_h_0()
            .child(tabs)
            .children(head)
            .children(above::shown(cx))
            .child(middle)
            .children(bars)
            .when(chat, |column| column.children(crate::views::find::left_off::bar(parts::clock, cx)))
            .children(pinned)
            .child(self.composer.clone())
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use std::rc::Rc;

    use banyan_client::{Id, ToolKind};
    use gpui_kit::SharedString;

    use super::Top;
    use super::transcript::{Call, Item, Kind, Tone};
    use super::{Row, Tab, readable};

    #[test]
    fn the_tabs_are_chat_and_needs_you() {
        assert_eq!(Tab::Chat.label(), "Chat");
        assert_eq!(Tab::NeedsYou.label(), "Needs you");
        assert_eq!(Tab::Chat.ix(), 0);
        assert_eq!(Tab::NeedsYou.ix(), 1);
    }

    #[test]
    fn focus_reading_hides_only_worked_tools_thoughts_and_notes() {
        let row = |kind: Kind| Row { key: "k".into(), kind };
        let id = Id::from("m");
        let call = |failed: Option<&str>| Call {
            message: id.clone(),
            id: "c".to_owned(),
            kind: ToolKind::Read,
            verb: "Read".into(),
            target: "src/lib.rs".into(),
            stats: None,
            live: false,
            failed: failed.map(SharedString::from),
            plans: false,
        };
        // What people and agents wrote stays, as do summaries.
        assert!(readable(&row(Kind::One(Rc::new(Item::Text { message: id.clone(), text: "hi".into() })))));
        assert!(readable(&row(Kind::One(Rc::new(Item::User {
            message: id.clone(),
            text: "hi".into(),
            files: Vec::new(),
            pictures: Vec::new(),
        })))));
        assert!(readable(&row(Kind::End { text: "Done".into(), files: Vec::new(), tone: Tone::Quiet })));
        // Failed work and errors stay too.
        assert!(readable(&row(Kind::One(Rc::new(Item::Tool(call(Some("boom"))))))));
        assert!(readable(&row(Kind::One(Rc::new(Item::Note { text: "bad".into(), detail: None, tone: Tone::Error })))));
        // Worked tools, thoughts, quiet notes and folds go.
        assert!(!readable(&row(Kind::One(Rc::new(Item::Tool(call(None)))))));
        assert!(!readable(&row(Kind::One(Rc::new(Item::Thought { text: "hmm".into(), seconds: None, live: false })))));
        assert!(!readable(&row(Kind::One(Rc::new(Item::Note {
            text: "fyi".into(),
            detail: None,
            tone: Tone::Quiet,
        })))));
        assert!(!readable(&row(Kind::Group(Vec::new()))));
    }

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
