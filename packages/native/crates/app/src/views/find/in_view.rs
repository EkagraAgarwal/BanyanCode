//! Find in this view: a bar over the transcript that finds words in all of it, folded parts included.

use std::cell::Cell;
use std::rc::Rc;
use std::sync::Arc;
use std::time::Duration;

use banyan_client::find::{Context as Line, Found, Page, Query, Spot, pages};
use banyan_client::{Change, Id, Place};
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::input::{Escape, Input, InputEvent, InputState};
use gpui_kit::component::{Disableable, IconName, Selectable, Sizable, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{
    AnyView, App, Bounds, ClickEvent, Context, Div, Entity, FocusHandle, Focusable, HighlightStyle, KeyBinding,
    KeyDownEvent, Pixels, SharedString, Stateful, StyledText, Subscription, Task, Window, actions, canvas, div, fill,
    point, px, size,
};
use rustc_hash::FxHashSet;

use super::{Feature, Reach};
use crate::settings::Settings;
use crate::state::{Signal, Stage};
use crate::theme::Palette;
use crate::views::chat::above;

actions!(banyan_find, [FindInView, FindNext, FindPrevious]);

pub const FEATURE: Feature = Feature {
    id: "find",
    label: "Find in this view",
    line: "Finds words in the whole chat of the shown agent, in folded output too. F3 goes to the next match.",
    keys,
    make: |reach, window, cx| cx.new(|cx| Layer::new(reach, window, cx)).into(),
    listen,
};

/// Lets a word be typed, or a burst of streamed text arrive, before searching.
const TYPING: Duration = Duration::from_millis(90);
const STREAMING: Duration = Duration::from_millis(400);
/// Ticks in the overview. More would touch each other in a narrow chat.
const SLOTS: usize = 140;

fn keys(cx: &mut App) {
    let find = if cfg!(target_os = "macos") { "cmd-f" } else { "ctrl-f" };
    cx.bind_keys([
        KeyBinding::new(find, FindInView, None),
        KeyBinding::new("f3", FindNext, None),
        KeyBinding::new("shift-f3", FindPrevious, None),
    ]);
}

fn listen(root: Stateful<Div>, view: &AnyView) -> Stateful<Div> {
    let Ok(layer) = view.clone().downcast::<Layer>() else { return root };
    let [find, key, next, previous] = [(); 4].map(|_| layer.clone());
    root.on_action(move |_: &FindInView, window, cx| find.update(cx, |layer, cx| layer.asked(window, cx)))
        .on_key_down(move |event, window, cx| key.update(cx, |layer, cx| layer.left_over(event, window, cx)))
        .on_action(move |_: &FindNext, window, cx| {
            next.read(cx).bar.clone().update(cx, |bar, cx| bar.step(1, window, cx))
        })
        .on_action(move |_: &FindPrevious, window, cx| {
            previous.read(cx).bar.clone().update(cx, |bar, cx| bar.step(-1, window, cx))
        })
}

/// Holds the bar while the feature is on. The chat draws the bar, so this draws nothing.
struct Layer {
    bar: Entity<Bar>,
    /// Where the focus was when the shortcut was left to the stage.
    before: Option<FocusHandle>,
    /// The stage's own search field, once it was seen to take the shortcut.
    theirs: Option<FocusHandle>,
}

impl Layer {
    fn new(reach: Reach, window: &mut Window, cx: &mut Context<Self>) -> Self {
        cx.on_release(|_, cx| above::put(None, cx)).detach();
        Self { bar: cx.new(|cx| Bar::new(reach, window, cx)), before: None, theirs: None }
    }

    /// The code map and the terminal get the key first, because both have a use for it.
    fn asked(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let bar = self.bar.read(cx);
        let stage = bar.reach.state.read(cx).stage;
        if matches!(stage, Stage::Map | Stage::Terminal) && !bar.has_focus(window, cx) {
            self.before = window.focused(cx);
            return cx.propagate();
        }
        self.open(window, cx);
    }

    /// The key came back from the stage. If nothing took the focus, it was not for the stage.
    fn left_over(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        if event.keystroke.key != "f" || !event.keystroke.modifiers.secondary(cx) || event.keystroke.modifiers.shift {
            return;
        }
        let now = window.focused(cx);
        if now != self.before {
            self.theirs = now;
            return;
        }
        if now.is_some() && now == self.theirs {
            return;
        }
        self.open(window, cx);
    }

    fn open(&self, window: &mut Window, cx: &mut Context<Self>) {
        self.bar.update(cx, |bar, cx| bar.open(window, cx));
    }
}

impl Render for Layer {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
    }
}

struct Bar {
    reach: Reach,
    input: Entity<InputState>,
    open: bool,
    case: bool,
    session: Option<Id>,
    pages: Vec<Arc<Page>>,
    /// Messages that changed since the pages were read.
    changed: FxHashSet<Id>,
    /// Read every page again: another moment, or messages taken back.
    all: bool,
    found: Arc<Found>,
    current: Option<usize>,
    /// The current match, to find it again in newer text.
    spot: Option<Spot>,
    /// Go to the match once the search is done. Only typing moves the user.
    going: bool,
    /// Something changed while a search was running.
    again: bool,
    search: Option<Task<()>>,
    note: SharedString,
    back_to: Option<FocusHandle>,
    overview: Rc<Cell<Bounds<Pixels>>>,
    _subscriptions: Vec<Subscription>,
}

impl Bar {
    fn new(reach: Reach, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let input = cx.new(|cx| InputState::new(window, cx).placeholder("Find in this chat"));
        let subscriptions = vec![
            cx.subscribe_in(&input, window, |this, _, event, window, cx| match event {
                InputEvent::Change => this.typed(cx),
                InputEvent::PressEnter { shift, .. } => this.step(if *shift { -1 } else { 1 }, window, cx),
                _ => {}
            }),
            cx.subscribe(&reach.state, |this, state, signal, cx| {
                let shown = state.read(cx).shown();
                match signal {
                    Signal::Store(Change::Message { session, message }) if Some(session) == shown => {
                        this.changed.insert(message.clone());
                    }
                    Signal::Store(Change::Transcript(session)) if Some(session) == shown => this.all = true,
                    // Taking messages back changes the session, not its transcript.
                    Signal::Store(Change::Session(session)) if Some(session) == shown => {}
                    Signal::Active | Signal::Focus | Signal::Playhead => this.all = true,
                    _ => return,
                }
                this.refresh(STREAMING, cx);
            }),
        ];
        Self {
            reach,
            input,
            open: false,
            case: false,
            session: None,
            pages: Vec::new(),
            changed: FxHashSet::default(),
            all: true,
            found: Arc::default(),
            current: None,
            spot: None,
            going: false,
            again: false,
            search: None,
            note: SharedString::default(),
            back_to: None,
            overview: Rc::default(),
            _subscriptions: subscriptions,
        }
    }

    fn has_focus(&self, window: &Window, cx: &App) -> bool {
        self.open && self.input.read(cx).focus_handle(cx).is_focused(window)
    }

    fn open(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.reach.state.read(cx).shown().is_none() {
            return;
        }
        if !self.has_focus(window, cx) {
            self.back_to = window.focused(cx);
        }
        if !self.open {
            self.open = true;
            self.all = true;
            self.draw(cx);
            self.refresh(Duration::ZERO, cx);
        }
        if !Settings::get(cx).show_chat {
            Settings::change(cx, |s| s.show_chat = true);
        }
        self.input.update(cx, |input, cx| {
            input.focus(window, cx);
            input.select_all(window, cx);
        });
        cx.notify();
    }

    fn close(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.open = false;
        self.search = None;
        self.pages.clear();
        self.found = Arc::default();
        (self.current, self.spot) = (None, None);
        self.draw(cx);
        if let Some(focus) = self.back_to.take() {
            focus.focus(window, cx);
        }
    }

    fn draw(&self, cx: &mut Context<Self>) {
        above::put(self.open.then(|| cx.entity().into()), cx);
        self.reach.chat.update(cx, |_, cx| cx.notify());
    }

    fn typed(&mut self, cx: &mut Context<Self>) {
        self.going = true;
        self.search = None;
        self.refresh(TYPING, cx);
    }

    /// Searches again soon. One search runs at a time, and nothing runs while nothing changes.
    fn refresh(&mut self, wait: Duration, cx: &mut Context<Self>) {
        if !self.open {
            return;
        }
        if self.search.is_some() {
            self.again = true;
            return;
        }
        self.again = false;
        self.search = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(wait).await;
            let Ok((query, pages, old)) = this.update(cx, |this, cx| this.gather(cx)) else { return };
            let found = cx.background_spawn(async move { Found::search(query, pages, Some(&old)) }).await;
            this.update(cx, |this, cx| {
                this.search = None;
                this.settle(found, cx);
                if this.again {
                    this.refresh(STREAMING, cx);
                }
            })
            .ok();
        }));
    }

    fn gather(&mut self, cx: &mut Context<Self>) -> (Query, Vec<Arc<Page>>, Arc<Found>) {
        self.again = false;
        let state = self.reach.state.read(cx);
        if self.session.as_ref() != state.shown() {
            self.session = state.shown().cloned();
            (self.current, self.spot) = (None, None);
            self.all = true;
        }
        let known = self.session.as_ref().and_then(|id| state.store.transcript(id));
        let revert = self
            .session
            .as_ref()
            .and_then(|id| state.store.session(id))
            .and_then(|session| session.info.revert.as_ref())
            .map(|revert| revert.message.as_str());
        let old = if self.all { &[] } else { &self.pages[..] };
        let messages = known.map(|known| &known.messages[..]).unwrap_or_default();
        self.pages = pages(messages, state.playhead, revert, old, &self.changed);
        self.all = false;
        self.changed.clear();
        let query = Query { text: self.input.read(cx).value().to_string(), case: self.case };
        (query, self.pages.clone(), self.found.clone())
    }

    fn settle(&mut self, found: Found, cx: &mut Context<Self>) {
        let reading = self.reach.chat.read(cx).reading(cx);
        self.current =
            self.spot.as_ref().and_then(|spot| found.nearest(spot)).or_else(|| found.from(reading.as_deref()));
        self.found = Arc::new(found);
        if std::mem::take(&mut self.going) {
            self.note = SharedString::default();
            self.go(cx);
        }
        cx.notify();
    }

    fn go(&mut self, cx: &mut Context<Self>) {
        let Some(ix) = self.current else { return };
        let Some((page, piece)) = self.found.page(ix) else { return };
        let place = Place {
            session: self.session.clone(),
            message: Some(page.message.clone()),
            call: piece.spot.clone(),
            at: self.reach.state.read(cx).playhead,
            ..Place::default()
        };
        self.spot = self.found.spot(ix);
        self.reach.go(place, cx);
        cx.notify();
    }

    fn step(&mut self, by: isize, window: &mut Window, cx: &mut Context<Self>) {
        if !self.open {
            self.open(window, cx);
            self.going = true;
            return;
        }
        // The search for what was just typed goes to its match by itself.
        if self.going {
            return;
        }
        let (Some(at), count) = (self.current, self.found.len() as isize) else { return };
        let next = at as isize + by;
        self.note = match next {
            _ if (0..count).contains(&next) => "",
            ..0 => "Went on from the bottom",
            _ => "Went on from the top",
        }
        .into();
        self.current = Some(next.rem_euclid(count) as usize);
        self.go(cx);
    }

    /// A button leaves the field ready for more typing.
    fn press(&mut self, by: isize, window: &mut Window, cx: &mut Context<Self>) {
        self.input.update(cx, |input, cx| input.focus(window, cx));
        self.step(by, window, cx);
    }

    fn pick(&mut self, event: &ClickEvent, window: &mut Window, cx: &mut Context<Self>) {
        self.input.update(cx, |input, cx| input.focus(window, cx));
        let bounds = self.overview.get();
        let wanted =
            f32::from(event.position().x - bounds.left()) / f32::from(bounds.size.width).max(1.) * SLOTS as f32;
        let marks = self.found.overview(SLOTS);
        let near = marks.iter().min_by(|a, b| (a.0 as f32 - wanted).abs().total_cmp(&(b.0 as f32 - wanted).abs()));
        let Some(&(_, first)) = near else { return };
        self.note = SharedString::default();
        self.current = Some(first);
        self.go(cx);
    }

    fn overview(&self, p: Palette, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let marks = self.found.overview(SLOTS);
        let here = self.current.map(|ix| marks.partition_point(|(_, first)| *first <= ix).saturating_sub(1));
        let slots: Vec<(usize, bool)> =
            marks.iter().enumerate().map(|(ix, (slot, _))| (*slot, Some(ix) == here)).collect();
        let keep = self.overview.clone();
        div()
            .id("find-overview")
            .role(gpui_kit::Role::Button)
            .aria_label("Matches overview")
            .tab_index(0)
            .focus_visible(|strip| strip.border_color(p.line_strong))
            .h(px(12.))
            .w_full()
            .rounded(p.corners.small)
            .border_1()
            .border_color(p.line)
            .bg(p.bg)
            .hover(|strip| strip.border_color(p.line_strong))
            .cursor_pointer()
            .tooltip(|window, cx| {
                gpui_kit::component::tooltip::Tooltip::new("Matches from the first message to the newest")
                    .build(window, cx)
            })
            .on_click(cx.listener(|this, event, window, cx| this.pick(event, window, cx)))
            .child(
                canvas(
                    move |bounds, _, _| keep.set(bounds),
                    move |bounds, _, window, _| {
                        let wide = px(3.);
                        for current in [false, true] {
                            for (slot, _) in slots.iter().filter(|(_, here)| *here == current) {
                                let x = (bounds.size.width - wide) * (*slot as f32 / (SLOTS - 1) as f32);
                                let tall = if current { px(0.) } else { px(2.) };
                                let at = point(bounds.left() + x, bounds.top() + tall);
                                let mark = Bounds::new(at, size(wide, bounds.size.height - tall * 2.));
                                window.paint_quad(fill(mark, if current { p.lime } else { p.faint }));
                            }
                        }
                    },
                )
                .size_full(),
            )
    }

    /// The match in its line, so it can be read while its output is folded.
    fn line(&self, line: Line, p: Palette) -> impl IntoElement + use<> {
        let here = HighlightStyle { color: Some(p.bg), background_color: Some(p.lime), ..Default::default() };
        let also = HighlightStyle { color: Some(p.lime), ..Default::default() };
        let mut marks: Vec<_> = line.also.into_iter().map(|range| (range, also)).collect();
        marks.push((line.here, here));
        marks.sort_by_key(|(range, _)| range.start);
        div().w_full().truncate().text_sm().text_color(p.muted).child(StyledText::new(line.text).with_highlights(marks))
    }
}

impl Render for Bar {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = Palette::of(cx);
        let state = self.reach.state.read(cx);
        let known = state.shown().and_then(|id| state.store.transcript(id));
        let older = known.is_some_and(|known| known.older.is_some());
        let asked = !self.found.query.text.is_empty() && !self.input.read(cx).value().is_empty();
        let count = match self.current {
            _ if !asked => String::new(),
            Some(ix) => format!("{} of {}", ix + 1, self.found.len()),
            None => "No matches".to_owned(),
        };
        let none = self.current.is_none();
        let line = self.current.filter(|_| asked).and_then(|ix| self.found.context(ix));
        let label = self.current.and_then(|ix| self.found.page(ix)).map(|(_, piece)| piece.label.clone());
        let overview = line.is_some().then(|| self.overview(p, cx));
        v_flex()
            .id("find-bar")
            .flex_none()
            .w_full()
            .px_3()
            .py_2()
            .gap(px(6.))
            .bg(p.raised)
            .border_b_1()
            .border_color(p.line)
            .capture_action(cx.listener(|this, _: &Escape, window, cx| {
                cx.stop_propagation();
                this.close(window, cx)
            }))
            .child(
                h_flex()
                    .gap_1()
                    .child(div().flex_1().min_w_0().child(Input::new(&self.input).small()))
                    .child(
                        div()
                            .min_w(px(68.))
                            .flex_none()
                            .text_xs()
                            .text_right()
                            .pr_1()
                            .text_color(if none { p.faint } else { p.muted })
                            .child(count),
                    )
                    .child(
                        Button::new("find-case")
                            .ghost()
                            .small()
                            .label("Aa")
                            .selected(self.case)
                            .tooltip("Match case")
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.case = !this.case;
                                this.input.update(cx, |input, cx| input.focus(window, cx));
                                this.typed(cx);
                                cx.notify();
                            })),
                    )
                    .child(
                        Button::new("find-previous")
                            .ghost()
                            .small()
                            .icon(IconName::ChevronUp)
                            .disabled(none)
                            .tooltip_with_action("Previous match", &FindPrevious, None)
                            .on_click(cx.listener(|this, _, window, cx| this.press(-1, window, cx))),
                    )
                    .child(
                        Button::new("find-next")
                            .ghost()
                            .small()
                            .icon(IconName::ChevronDown)
                            .disabled(none)
                            .tooltip_with_action("Next match", &FindNext, None)
                            .on_click(cx.listener(|this, _, window, cx| this.press(1, window, cx))),
                    )
                    .child(
                        Button::new("find-close")
                            .ghost()
                            .small()
                            .icon(IconName::Close)
                            .tooltip("Close")
                            .on_click(cx.listener(|this, _, window, cx| this.close(window, cx))),
                    ),
            )
            .children(line.map(|line| {
                v_flex().w_full().gap(px(2.)).child(self.line(line, p)).child(
                    h_flex()
                        .gap_2()
                        .text_xs()
                        .text_color(p.faint)
                        .child(div().flex_1().min_w_0().truncate().children(label))
                        .child(div().flex_none().child(self.note.clone())),
                )
            }))
            .children(overview)
            .when(asked && older, |bar| {
                bar.child(
                    h_flex()
                        .gap_2()
                        .text_xs()
                        .text_color(p.muted)
                        .child(div().flex_1().min_w_0().child("Older messages are not loaded"))
                        .child(Button::new("find-older").xsmall().label("Load older").on_click(cx.listener(
                            |this, _, _, cx| {
                                let Some(id) = this.session.clone() else { return };
                                this.reach.state.update(cx, |state, cx| state.load_older(&id, cx));
                            },
                        ))),
                )
            })
    }
}
