//! Mission control: every running session on one board, sorted by whose move it is.

use std::time::{Duration, Instant};

use banyan_client::lab::board::{self, Card, Lane, Measures, Member, Mood, Peek, Place, Plan, Way};
use banyan_client::{Change, FormInfo, Id, Millis, PermissionReply, PermissionRequest};
use banyan_scene::anim::Follow;
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::input::{Escape, Input, InputEvent, InputState};
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::component::{ActiveTheme, Icon, Selectable, Sizable, StyledExt, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{
    AnyElement, App, Bounds, Context, Entity, FocusHandle, FontWeight, HighlightStyle, Hsla, KeyDownEvent, Pixels,
    ScrollHandle, SharedString, StyledText, Subscription, Task, WeakEntity, Window, canvas, div, point, px, relative,
};
use rustc_hash::FxHashMap;
use serde_json::{Value, json};

use super::{Badge, Feature, Lab, Running, Tone};
use crate::paint::mix;
use crate::settings::Settings;
use crate::state::{AppState, Signal, now};
use crate::theme::Palette;
use crate::words;

const ID: &str = "board";

pub const FEATURE: Feature = Feature {
    id: ID,
    name: "Mission control",
    about: "Every running session on one board, sorted by whose move it is, with what each one needs next from you.",
    icon: "layout-dashboard",
    key: "alt-b",
    start,
};

const REFRESH: Duration = Duration::from_millis(300);
const TICK: Duration = Duration::from_secs(10);
const PEEK_AFTER: Duration = Duration::from_millis(500);
/// Long enough to move the mouse from a card onto its peek.
const LEAVE_AFTER: Duration = Duration::from_millis(220);
const DISARM_AFTER: Duration = Duration::from_secs(4);
/// How much larger everything is when the board fills the window.
const LARGE: f32 = 1.35;

fn start(state: Entity<AppState>, lab: WeakEntity<Lab>, window: &mut Window, cx: &mut App) -> Running {
    let view = cx.new(|cx| Board::new(state, lab, window, cx));
    super::focus_with(ID, view.read(cx).focus.clone(), cx);
    Running::new(view, |board, _| {
        let count = board.board.lane(Lane::Yours).count();
        let asks = board.board.lane(Lane::Yours).any(|card| card.next.mood == Mood::Ask);
        Some(Badge { count, tone: if asks { Tone::Warn } else { Tone::Info } })
    })
}

struct Steer {
    id: Id,
    input: Entity<InputState>,
    _subscription: Subscription,
}

struct Open {
    id: Id,
    peek: Peek,
    /// Opened from the keyboard, so the mouse does not close it.
    pinned: bool,
}

pub struct Board {
    state: Entity<AppState>,
    board: board::Board,
    plan: Plan,
    /// When a session was looked at here, before the server says so.
    seen: FxHashMap<Id, Millis>,
    selected: Option<Id>,
    hovered: Option<Id>,
    peek: Option<Open>,
    over_peek: bool,
    steer: Option<Steer>,
    /// The card whose next stop press counts.
    armed: Option<Id>,
    slides: FxHashMap<Id, (Follow, Follow)>,
    frame: Option<Instant>,
    /// The board's own room, without the title.
    room: Bounds<Pixels>,
    planned: f32,
    scroll: ScrollHandle,
    focus: FocusHandle,
    /// Whether the panel is the one on stage.
    open: bool,
    refresh: Option<Task<()>>,
    tick: Option<Task<()>>,
    hover: Option<Task<()>>,
    disarm: Option<Task<()>>,
    _subscriptions: Vec<Subscription>,
}

impl Board {
    fn new(state: Entity<AppState>, lab: WeakEntity<Lab>, _: &mut Window, cx: &mut Context<Self>) -> Self {
        let mut subscriptions = vec![
            cx.subscribe(&state, |this, _, signal, cx| match signal {
                // Streaming text and tool calls change the cards, not the badge.
                Signal::Store(Change::Message { .. } | Change::Transcript(_)) if this.open => this.queue(cx),
                Signal::Store(Change::Message { .. } | Change::Transcript(_)) => {}
                Signal::Store(_) | Signal::Active => this.queue(cx),
                Signal::Stage => this.present(false, cx),
                _ => {}
            }),
            cx.on_release(|_, cx| present(false, cx)),
        ];
        if let Some(lab) = lab.upgrade() {
            subscriptions.push(cx.observe(&lab, |this, lab, cx| {
                let open = lab.read(cx).open == Some(ID);
                if open == this.open {
                    return;
                }
                this.open = open;
                if open {
                    this.rebuild(cx);
                } else {
                    this.leave(cx);
                }
            }));
        }
        // Closed while it filled the window: the user gets the other panels back.
        cx.defer(|cx| present(false, cx));
        let mut this = Self {
            state,
            board: board::Board::default(),
            plan: Plan::default(),
            seen: FxHashMap::default(),
            selected: None,
            hovered: None,
            peek: None,
            over_peek: false,
            steer: None,
            armed: None,
            slides: FxHashMap::default(),
            frame: None,
            room: Bounds::default(),
            planned: 0.0,
            scroll: ScrollHandle::new(),
            focus: cx.focus_handle(),
            open: false,
            refresh: None,
            tick: None,
            hover: None,
            disarm: None,
            _subscriptions: subscriptions,
        };
        this.rebuild(cx);
        this
    }

    fn leave(&mut self, cx: &mut Context<Self>) {
        self.tick = None;
        self.peek = None;
        self.steer = None;
        self.armed = None;
        self.hovered = None;
        self.present(false, cx);
        cx.notify();
    }

    /// Reads the store soon: events come in bursts, and one look at the end of a burst is enough.
    fn queue(&mut self, cx: &mut Context<Self>) {
        if self.refresh.is_some() {
            return;
        }
        self.refresh = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(REFRESH).await;
            this.update(cx, |this, cx| {
                this.refresh = None;
                this.rebuild(cx);
            })
            .ok();
        }));
    }

    fn rebuild(&mut self, cx: &mut Context<Self>) {
        let at = now();
        let state = self.state.read(cx);
        if let Some(active) = state.active.clone().filter(|_| Settings::get(cx).show_chat) {
            self.seen.insert(active, at);
        }
        let next = board::Board::of(&state.store, at, &self.seen, &words::action);
        if let Some(open) = &mut self.peek {
            open.peek = board::peek(&state.store, &open.id, &words::action);
        }
        let gone = |id: &Id| next.card(id).is_none();
        self.selected = self.selected.take().filter(|id| !gone(id));
        self.peek = self.peek.take().filter(|open| !gone(&open.id));
        self.steer = self.steer.take().filter(|steer| !gone(&steer.id));
        self.slides.retain(|id, _| !gone(id));
        let live = next.cards.iter().any(Card::is_live);
        let changed = next != self.board;
        self.board = next;
        self.watch_clock(live, cx);
        if changed || self.open {
            cx.notify();
        }
    }

    /// Times on the cards move on by themselves, but only while something runs and someone looks.
    fn watch_clock(&mut self, live: bool, cx: &mut Context<Self>) {
        if !live || !self.open {
            self.tick = None;
            return;
        }
        if self.tick.is_some() {
            return;
        }
        self.tick = Some(cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(TICK).await;
                if this.update(cx, |this, cx| this.queue(cx)).is_err() {
                    return;
                }
            }
        }));
    }

    fn select(&mut self, id: Option<Id>, cx: &mut Context<Self>) {
        let Some(id) = id else { return };
        if let Some((_, place)) = self.plan.cards.iter().find(|(known, _)| *known == id) {
            self.reveal(*place);
        }
        if self.peek.as_ref().is_some_and(|open| open.pinned) {
            self.look(id.clone(), true, cx);
        }
        self.selected = Some(id);
        cx.notify();
    }

    fn reveal(&self, place: Place) {
        let offset = self.scroll.offset();
        let (top, view) = (-f32::from(offset.y), f32::from(self.room.size.height));
        // The first card of a stack brings its lane's name along.
        let above = if place.y < 60.0 { 0.0 } else { place.y - 12.0 };
        let next = if above < top { above } else { top.max(place.y + place.height + 12.0 - view) };
        self.scroll.set_offset(point(offset.x, px(-next)));
    }

    fn look(&mut self, id: Id, pinned: bool, cx: &mut Context<Self>) {
        let peek = board::peek(&self.state.read(cx).store, &id, &words::action);
        self.state.update(cx, |state, cx| state.watch(id.clone(), cx));
        self.peek = Some(Open { id, peek, pinned });
        self.over_peek = false;
        cx.notify();
    }

    fn close_peek(&mut self, cx: &mut Context<Self>) {
        self.hover = None;
        self.over_peek = false;
        if self.peek.take().is_some() {
            cx.notify();
        }
    }

    fn hover_card(&mut self, id: &Id, over: bool, cx: &mut Context<Self>) {
        if over {
            self.hovered = Some(id.clone());
        } else if self.hovered.as_ref() == Some(id) {
            self.hovered = None;
        }
        self.settle(cx);
        cx.notify();
    }

    /// Opens or closes the peek once the mouse has rested or has been away for a moment.
    fn settle(&mut self, cx: &mut Context<Self>) {
        if self.peek.as_ref().is_some_and(|open| open.pinned) || self.steer.is_some() {
            return;
        }
        let shown = self.peek.as_ref().map(|open| open.id.clone());
        if self.over_peek || (self.hovered.is_some() && self.hovered == shown) {
            self.hover = None;
            return;
        }
        let wait = if self.hovered.is_some() { PEEK_AFTER } else { LEAVE_AFTER };
        self.hover = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(wait).await;
            this.update(cx, |this, cx| match this.hovered.clone() {
                Some(id) => this.look(id, false, cx),
                None => this.close_peek(cx),
            })
            .ok();
        }));
    }

    /// Shows the session in the chat, which also counts as having read it.
    fn show(&mut self, id: Id, cx: &mut Context<Self>) {
        self.selected = Some(id.clone());
        self.close_peek(cx);
        self.present(false, cx);
        Settings::change(cx, |settings| settings.show_chat = true);
        self.read(&id, cx);
        self.state.update(cx, |state, cx| state.open(id, cx));
    }

    fn read(&mut self, id: &Id, cx: &mut Context<Self>) {
        let ended = self.board.card(id).and_then(|card| card.ended);
        self.seen.insert(id.clone(), now());
        self.state.update(cx, |state, cx| {
            if let Some(ended) = ended
                && state.api.is_some()
            {
                state.call("mark it read", cx, |api| api.mark_viewed(id, ended));
            }
        });
        self.queue(cx);
    }

    fn start_steer(&mut self, id: Id, window: &mut Window, cx: &mut Context<Self>) {
        let Some(card) = self.board.card(&id) else { return };
        let hint = if card.is_live() { "Tell it something before its next step" } else { "Send a follow-up" };
        let input = cx.new(|cx| InputState::new(window, cx).placeholder(hint));
        let subscription = cx.subscribe_in(&input, window, |this, input, event, window, cx| {
            if matches!(event, InputEvent::PressEnter { .. }) {
                let text = input.read(cx).value().trim().to_owned();
                this.send(text, window, cx);
            }
        });
        let field = input.clone();
        window.defer(cx, move |window, cx| field.update(cx, |input, cx| input.focus(window, cx)));
        self.close_peek(cx);
        self.armed = None;
        self.selected = Some(id.clone());
        self.steer = Some(Steer { id, input, _subscription: subscription });
        cx.notify();
    }

    fn send(&mut self, text: String, window: &mut Window, cx: &mut Context<Self>) {
        let Some(steer) = self.steer.take() else { return };
        self.focus.focus(window, cx);
        cx.notify();
        if text.is_empty() {
            return;
        }
        let live = self.state.read(cx).store.session(&steer.id).is_some_and(|session| session.run.is_live());
        self.state.update(cx, |state, cx| {
            if live {
                state.steer(&steer.id, text, cx);
            } else {
                state.lab_prompt(&steer.id, text, cx);
            }
        });
    }

    /// The first press asks, the second one stops the lead and everyone working for it.
    fn stop(&mut self, id: Id, cx: &mut Context<Self>) {
        let live: Vec<Id> = self.board.card(&id).map(running).unwrap_or_default();
        if live.is_empty() {
            return;
        }
        cx.notify();
        if self.armed.as_ref() == Some(&id) {
            self.armed = None;
            return self.state.update(cx, |state, cx| {
                for id in &live {
                    state.lab_stop(id, cx);
                }
            });
        }
        self.armed = Some(id);
        self.disarm = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(DISARM_AFTER).await;
            this.update(cx, |this, cx| {
                this.armed = None;
                cx.notify();
            })
            .ok();
        }));
    }

    fn present(&mut self, on: bool, cx: &mut Context<Self>) {
        // Settings watchers read the lab, which may be in the middle of its own update.
        cx.defer(move |cx| present(on, cx));
    }

    fn key(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let keys = &event.keystroke;
        if !self.focus.is_focused(window) || keys.modifiers.modified() {
            return;
        }
        let way = match keys.key.as_str() {
            "up" => Some(Way::Up),
            "down" => Some(Way::Down),
            "left" => Some(Way::Left),
            "right" => Some(Way::Right),
            _ => None,
        };
        if let Some(way) = way {
            cx.stop_propagation();
            return self.select(self.plan.step(self.selected.as_ref(), way), cx);
        }
        let picked = self.selected.clone();
        match (keys.key.as_str(), picked) {
            ("p", _) => self.present(!presenting(cx), cx),
            ("escape", _) if self.peek.is_some() => self.close_peek(cx),
            ("escape", _) if presenting(cx) => self.present(false, cx),
            ("enter", Some(id)) => self.show(id, cx),
            ("space", Some(id)) if self.peek.as_ref().is_some_and(|open| open.id == id) => self.close_peek(cx),
            ("space", Some(id)) => self.look(id, true, cx),
            ("s", Some(id)) => self.start_steer(id, window, cx),
            ("x", Some(id)) => self.stop(id, cx),
            ("d", Some(id)) if self.board.card(&id).is_some_and(|card| card.ended.is_some()) => self.read(&id, cx),
            _ => return,
        }
        cx.stop_propagation();
    }

    fn escape(&mut self, _: &Escape, window: &mut Window, cx: &mut Context<Self>) {
        if self.steer.take().is_none() {
            return cx.propagate();
        }
        self.focus.focus(window, cx);
        cx.notify();
    }

    /// Lays the cards out and moves each one a little closer to its place. True while any still moves.
    fn arrange(&mut self, sizes: Sizes, cx: &App) -> bool {
        let width = f32::from(self.room.size.width) - sizes.edge * 2.0;
        let steering = self.steer.as_ref().map(|steer| steer.id.clone());
        let measures = Measures {
            column: 248.0 * sizes.unit,
            gap: 12.0 * sizes.unit,
            head: 32.0 * sizes.unit,
            empty: 34.0 * sizes.unit,
        };
        let height =
            |card: &Card| sizes.height(card, sizes.columns(width, measures), steering.as_ref() == Some(&card.id));
        self.plan = board::plan(&self.board, width.max(0.0), measures, &height);
        // Another width is another board, not a move worth showing.
        let still = !Settings::get(cx).effects.motion || self.planned != width;
        self.planned = width;
        let dt = self.frame.map_or(1.0 / 60.0, |last| last.elapsed().as_secs_f32()).min(0.05);
        let mut moving = false;
        for (id, place) in &self.plan.cards {
            let (x, y) = self.slides.entry(id.clone()).or_insert_with(|| (Follow::at(place.x), Follow::at(place.y)));
            if still {
                x.snap(place.x);
                y.snap(place.y);
                continue;
            }
            (x.target, y.target) = (place.x, place.y);
            moving |= x.step(dt, 14.0) | y.step(dt, 14.0);
        }
        self.frame = moving.then(Instant::now);
        moving
    }
}

/// The lead and the subagents of a card that are busy now.
fn running(card: &Card) -> Vec<Id> {
    card.members.iter().filter(|member| member.run.is_live()).map(|member| member.id.clone()).collect()
}

fn presenting(cx: &App) -> bool {
    Settings::get(cx).lab_options.get(ID).is_some_and(|options| options.get("before").is_some())
}

/// Hides everything but the board, or brings back what was there before.
fn present(on: bool, cx: &mut App) {
    if on == presenting(cx) {
        return;
    }
    Settings::change(cx, |settings| {
        if on {
            let before = json!([settings.show_sessions, settings.show_chat, settings.show_timeline]);
            settings.lab_options.insert(ID.to_owned(), json!({ "before": before }));
            (settings.show_sessions, settings.show_chat, settings.show_timeline) = (false, false, false);
            return;
        }
        let options = settings.lab_options.remove(ID).unwrap_or_default();
        let had = |ix: usize| options.pointer(&format!("/before/{ix}")).and_then(Value::as_bool).unwrap_or(true);
        (settings.show_sessions, settings.show_chat, settings.show_timeline) = (had(0), had(1), had(2));
    });
}

/// Every length on a card, so its height is known before it is drawn.
#[derive(Clone, Copy)]
struct Sizes {
    unit: f32,
    edge: f32,
}

impl Sizes {
    const PAD: f32 = 12.0;
    const TITLE: f32 = 22.0;
    const LINE: f32 = 18.0;
    const SMALL: f32 = 16.0;
    const GAP: f32 = 8.0;
    const STRIP: f32 = 7.0;
    const TRACK: f32 = 10.0;
    const TRACE: f32 = 18.0;
    const FIELD: f32 = 32.0;

    fn columns(self, width: f32, measures: Measures) -> f32 {
        let fit = (width + measures.gap) / (measures.column + measures.gap);
        let across = if fit >= 4.0 {
            4.0
        } else if fit >= 2.0 {
            2.0
        } else {
            1.0
        };
        (width - measures.gap * (across - 1.0)) / across
    }

    /// Lines the "next" sentence may take. Two only where the user has to act on it.
    fn next_lines(self, card: &Card, width: f32) -> usize {
        let room = width / self.unit - Self::PAD * 2.0 - 22.0;
        let long = card.next.text.chars().count() as f32 * 6.9 > room;
        if long && card.lane != Lane::Done { 2 } else { 1 }
    }

    fn height(self, card: &Card, width: f32, steering: bool) -> f32 {
        let mut height = Self::PAD * 2.0 + Self::TITLE + Self::SMALL + 2.0;
        height += Self::GAP + Self::LINE * self.next_lines(card, width) as f32;
        if shows_step(card) {
            height += Self::LINE + 2.0;
        }
        if card.members.len() > 1 && card.lane != Lane::Done {
            height += Self::GAP + Self::STRIP;
        }
        if card.forecast.is_some() {
            height += Self::GAP + Self::TRACK + Self::SMALL;
        }
        if card.lane != Lane::Done {
            height += Self::GAP + 2.0 + Self::TRACE;
        }
        if steering {
            height += Self::GAP + Self::FIELD;
        }
        (height * self.unit).ceil()
    }

    fn px(self, length: f32) -> Pixels {
        px(length * self.unit)
    }
}

fn shows_step(card: &Card) -> bool {
    card.is_live() && card.next.mood != Mood::Ask
}

fn lane_words(lane: Lane) -> (&'static str, &'static str, &'static str) {
    match lane {
        Lane::Yours => (
            "Your move",
            "Waiting for permission or an answer, failed, or finished and not read yet",
            "Nobody is waiting for you.",
        ),
        Lane::Working => ("Working", "Running, and heard from lately", "Nothing is running."),
        Lane::Quiet => (
            "Gone quiet",
            "Running, but nothing was heard from it for 3 minutes or more",
            "Every running agent was heard from lately.",
        ),
        Lane::Done => {
            ("Done", "Ended in the last 24 hours, and you have read it", "Nothing here from the last 24 hours.")
        }
    }
}

fn lane_color(lane: Lane, p: Palette) -> Hsla {
    match lane {
        Lane::Yours => p.amber,
        Lane::Working => p.lime,
        Lane::Quiet => p.coral,
        Lane::Done => p.moss,
    }
}

fn mood_color(mood: Mood, p: Palette) -> Hsla {
    match mood {
        Mood::Plain => p.muted,
        Mood::Ask | Mood::Warn => p.amber,
        Mood::Bad => p.coral,
        Mood::Good => p.text,
    }
}

fn lucide(name: &str) -> Icon {
    Icon::empty().path(format!("icons/{name}.svg"))
}

fn member_color(member: &Member, p: Palette) -> Hsla {
    if member.waiting { p.amber } else { p.run(member.run) }
}

fn tip(text: impl Into<SharedString>) -> impl Fn(&mut Window, &mut App) -> gpui_kit::AnyView + 'static {
    let text = text.into();
    move |window, cx| Tooltip::new(text.clone()).build(window, cx)
}

fn stats(card: &Card) -> String {
    let mut parts = Vec::new();
    if card.cost >= 0.005 {
        parts.push(format!("${:.2}", card.cost));
    }
    if let Some(used) = card.context {
        parts.push(format!("{:.0}% context", used * 100.0));
    }
    parts.join(" · ")
}

impl Board {
    fn card(&self, card: &Card, place: Place, sizes: Sizes, p: Palette, cx: &mut Context<Self>) -> AnyElement {
        let id = card.id.clone();
        let selected = self.selected.as_ref() == Some(&id);
        let hot = selected || self.hovered.as_ref() == Some(&id);
        let armed = self.armed.as_ref() == Some(&id);
        let steer = self.steer.as_ref().filter(|steer| steer.id == id);
        let done = card.lane == Lane::Done;
        let border = match () {
            () if selected => p.lime,
            () if armed => p.coral,
            () if card.next.mood == Mood::Ask => mix(p.line, p.amber, 0.55),
            () if card.next.mood == Mood::Bad && !done => mix(p.line, p.coral, 0.55),
            () => p.line,
        };
        let (text, tone) = if armed {
            let helpers = running(card).len().saturating_sub(1);
            let who = match helpers {
                0 => "it".to_owned(),
                1 => "it and its agent".to_owned(),
                _ => format!("it and its {helpers} agents"),
            };
            (format!("Press x again to stop {who}"), p.coral)
        } else {
            (card.next.text.clone(), mood_color(card.next.mood, p))
        };
        let icon = match card.next.mood {
            _ if armed => "octagon-x",
            Mood::Ask => "hand",
            Mood::Warn => "triangle-alert",
            Mood::Bad => "circle-x",
            Mood::Good => "circle-check",
            Mood::Plain if done => "check",
            Mood::Plain => "corner-down-right",
        };
        let lines = sizes.next_lines(card, place.width);
        let meta: Vec<&str> =
            [card.project.as_str(), card.model.as_str()].into_iter().filter(|part| !part.is_empty()).collect();
        let (over, click) = (id.clone(), id.clone());
        v_flex()
            .id(SharedString::from(format!("card-{id}")))
            .absolute()
            .left(px(place.x))
            .top(px(place.y))
            .w(px(place.width))
            .h(px(place.height))
            .p(sizes.px(Sizes::PAD))
            .rounded(sizes.px(10.))
            .border_1()
            .border_color(border)
            .bg(if hot { p.lifted } else { p.raised })
            .overflow_hidden()
            .cursor_pointer()
            .on_hover(cx.listener(move |this, over_card: &bool, _, cx| this.hover_card(&over, *over_card, cx)))
            .on_click(cx.listener(move |this, _, window, cx| {
                this.focus.focus(window, cx);
                this.show(click.clone(), cx);
            }))
            .child(
                h_flex()
                    .h(sizes.px(Sizes::TITLE))
                    .gap(sizes.px(8.))
                    .child(div().flex_none().size(sizes.px(7.)).rounded_full().bg(p.run(card.run)))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_size(sizes.px(14.))
                            .font_medium()
                            .child(card.title.clone()),
                    )
                    .child(if hot { self.actions(card, cx) } else { self.age(card, sizes, p) }),
            )
            .child(
                h_flex()
                    .h(sizes.px(Sizes::SMALL))
                    .mt(sizes.px(2.))
                    .pl(sizes.px(15.))
                    .gap(sizes.px(8.))
                    .text_size(sizes.px(11.5))
                    .text_color(p.faint)
                    .child(div().flex_1().min_w_0().truncate().child(meta.join(" · ")))
                    .when(done, |row| row.child(div().flex_none().child(stats(card))))
                    .when(done, |row| row.children(churn(card, p))),
            )
            .child(
                h_flex()
                    .mt(sizes.px(Sizes::GAP))
                    .h(sizes.px(Sizes::LINE * lines as f32))
                    .items_start()
                    .gap(sizes.px(8.))
                    .text_color(tone)
                    .child(
                        div()
                            .flex_none()
                            .w(sizes.px(14.))
                            .h(sizes.px(Sizes::LINE))
                            .flex()
                            .items_center()
                            .child(lucide(icon).size(sizes.px(13.)).text_color(tone)),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .text_size(sizes.px(13.))
                            .line_height(sizes.px(Sizes::LINE))
                            .map(|next| if lines == 1 { next.truncate() } else { next.line_clamp(2).text_ellipsis() })
                            .child(text),
                    ),
            )
            .when(shows_step(card), |body| {
                let kind = card.kind.map_or(p.faint, |kind| p.tool(kind));
                body.child(
                    h_flex()
                        .mt(sizes.px(2.))
                        .h(sizes.px(Sizes::LINE))
                        .gap(sizes.px(8.))
                        .child(
                            div()
                                .flex_none()
                                .w(sizes.px(14.))
                                .flex()
                                .justify_center()
                                .child(div().size(sizes.px(5.)).rounded(px(1.)).bg(kind)),
                        )
                        .child(div().flex_1().min_w_0().truncate().text_size(sizes.px(13.)).child(card.step.clone())),
                )
            })
            .when(card.members.len() > 1 && !done, |body| body.child(self.strip(card, sizes, p)))
            .children(forecast(card, sizes, p))
            .when(!done, |body| {
                body.child(
                    h_flex()
                        .mt(sizes.px(Sizes::GAP + 2.0))
                        .h(sizes.px(Sizes::TRACE))
                        .gap(sizes.px(10.))
                        .text_size(sizes.px(11.5))
                        .text_color(p.muted)
                        .child(trace(card, sizes, p))
                        .child(div().flex_1())
                        .child(div().min_w_0().truncate().child(stats(card)))
                        .children(churn(card, p)),
                )
            })
            .children(steer.map(|steer| {
                div()
                    .id("steer-box")
                    .mt(sizes.px(Sizes::GAP))
                    // A click in the field must not open the session.
                    .on_click(|_, _, cx| cx.stop_propagation())
                    .child(Input::new(&steer.input).small())
            }))
            .into_any_element()
    }

    fn age(&self, card: &Card, sizes: Sizes, p: Palette) -> AnyElement {
        let at = now();
        let (text, about) = match card.ended {
            Some(ended) => {
                let ago = board::minutes(at - ended);
                (format!("{ago} ago"), format!("Ended {ago} ago, ran for {}", board::minutes(card.elapsed(at))))
            }
            None => (board::minutes(card.elapsed(at)), "Running for this long".to_owned()),
        };
        div()
            .id("age")
            .flex_none()
            .text_size(sizes.px(12.))
            .text_color(p.muted)
            .tooltip(tip(about))
            .child(text)
            .into_any_element()
    }

    fn actions(&self, card: &Card, cx: &mut Context<Self>) -> AnyElement {
        let button = |name: &'static str, icon: &str, tip: &'static str| {
            Button::new(SharedString::from(format!("{name}-{}", card.id)))
                .ghost()
                .xsmall()
                .icon(lucide(icon))
                .tooltip(tip)
        };
        let live = card.is_live();
        let unread = card.lane == Lane::Yours && card.ended.is_some();
        let [look, steer, stop, read] = [(); 4].map(|()| card.id.clone());
        h_flex()
            .id("card-actions")
            .flex_none()
            .gap_1()
            .on_click(|_, _, cx| cx.stop_propagation())
            .child(button("peek", "eye", "Peek (space)").on_click(cx.listener(move |this, _, window, cx| {
                cx.stop_propagation();
                this.focus.focus(window, cx);
                this.selected = Some(look.clone());
                this.look(look.clone(), true, cx);
            })))
            .child(
                button("steer", "message-square", if live { "Steer it (s)" } else { "Send a follow-up (s)" }).on_click(
                    cx.listener(move |this, _, window, cx| {
                        cx.stop_propagation();
                        this.start_steer(steer.clone(), window, cx);
                    }),
                ),
            )
            .when(live, |row| {
                row.child(button("stop", "square", "Stop it (x twice)").on_click(cx.listener(
                    move |this, _, window, cx| {
                        cx.stop_propagation();
                        this.focus.focus(window, cx);
                        this.selected = Some(stop.clone());
                        this.stop(stop.clone(), cx);
                    },
                )))
            })
            .when(unread, |row| {
                row.child(button("read", "check", "Set aside as read (d)").on_click(cx.listener(
                    move |this, _, window, cx| {
                        cx.stop_propagation();
                        this.focus.focus(window, cx);
                        this.read(&read, cx);
                    },
                )))
            })
            .into_any_element()
    }

    /// The lead and its subagents as one bar.
    fn strip(&self, card: &Card, sizes: Sizes, p: Palette) -> impl IntoElement + use<> {
        h_flex().mt(sizes.px(Sizes::GAP)).h(sizes.px(Sizes::STRIP)).gap(sizes.px(3.)).children(
            card.members.iter().enumerate().map(|(ix, member)| {
                let role = if ix == 0 { "Lead" } else { member.title.as_str() };
                let doing = if member.waiting { "Waiting for you" } else { member.doing.as_str() };
                div()
                    .id(SharedString::from(format!("member-{}", member.id)))
                    .flex_1()
                    .h_full()
                    .rounded(sizes.px(2.))
                    .bg(member_color(member, p))
                    .hover(|segment| segment.bg(p.text))
                    .tooltip(tip(format!("{role}: {doing}")))
            }),
        )
    }

    fn peek(&self, open: &Open, sizes: Sizes, p: Palette, cx: &mut Context<Self>) -> Option<AnyElement> {
        let card = self.board.card(&open.id)?;
        let (_, place) = self.plan.cards.iter().find(|(id, _)| *id == open.id)?;
        let room = f32::from(self.room.size.width) - sizes.edge * 2.0;
        let width = (380.0 * sizes.unit).min(room);
        let gap = 8.0;
        let right = place.x + place.width + gap;
        let beside =
            if right + width <= room { Some(right) } else { Some(place.x - gap - width).filter(|x| *x >= 0.0) };
        let tall = (400.0 * sizes.unit).min(f32::from(self.room.size.height) - sizes.edge);
        let bottom = -f32::from(self.scroll.offset().y) + f32::from(self.room.size.height) - tall - sizes.edge;
        // With no room beside the card it opens under the title, so the card stays recognisable.
        let (x, y) = beside.map_or_else(
            || (place.x.min(room - width), place.y + 58.0 * sizes.unit),
            |x| (x, place.y.min(bottom.max(0.0))),
        );
        let state = self.state.read(cx);
        let ours = |id: &Id| card.members.iter().any(|member| member.id == *id);
        let permissions: Vec<PermissionRequest> =
            state.store.permissions.iter().filter(|ask| ours(&ask.session)).cloned().collect();
        let form = state.store.forms.iter().find(|form| ours(&form.session)).cloned();
        let block = |label: &'static str, text: String, lines: usize| {
            v_flex().gap_1().child(div().text_size(sizes.px(11.5)).text_color(p.faint).child(label)).child(
                div()
                    .text_size(sizes.px(13.))
                    .line_height(sizes.px(19.))
                    .line_clamp(lines)
                    .text_ellipsis()
                    .child(text.replace(['`', '*'], "")),
            )
        };
        let show = open.id.clone();
        let nothing = open.peek == Peek::default() && permissions.is_empty() && form.is_none();
        Some(
            v_flex()
                .id("board-peek")
                .absolute()
                .left(px(x))
                .top(px(y))
                .w(px(width))
                .max_h(px(tall))
                .overflow_y_scroll()
                .occlude()
                .p(sizes.px(14.))
                .gap(sizes.px(12.))
                .rounded(sizes.px(10.))
                .border_1()
                .border_color(p.line_strong)
                .bg(p.bg)
                .on_hover(cx.listener(|this, over: &bool, _, cx| {
                    this.over_peek = *over;
                    this.settle(cx);
                }))
                .children(permissions.iter().map(|ask| self.permission(ask, card, sizes, p, cx)))
                .children(form.map(|form| question(&form, sizes, p)))
                .children(open.peek.asked.clone().map(|text| block("You asked", text, 3)))
                .children(open.peek.said.clone().map(|text| block("It said last", text, 6)))
                .when(!open.peek.did.is_empty(), |panel| {
                    panel.child(
                        v_flex()
                            .gap_1()
                            .child(div().text_size(sizes.px(11.5)).text_color(p.faint).child("Last actions"))
                            .children(open.peek.did.iter().map(|line| {
                                div().truncate().text_size(sizes.px(12.5)).text_color(p.muted).child(line.clone())
                            })),
                    )
                })
                .when(nothing, |panel| {
                    panel.child(div().text_sm().text_color(p.muted).child("Its messages are still loading."))
                })
                .child(
                    h_flex().child(
                        Button::new("peek-open")
                            .small()
                            .label(if permissions.is_empty() && card.next.mood == Mood::Ask {
                                "Answer in chat"
                            } else {
                                "Open in chat"
                            })
                            .on_click(cx.listener(move |this, _, _, cx| this.show(show.clone(), cx))),
                    ),
                )
                .into_any_element(),
        )
    }

    /// The whole command, never cut short: it is what the user agrees to.
    fn permission(
        &self,
        ask: &PermissionRequest,
        card: &Card,
        sizes: Sizes,
        p: Palette,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let command = ask.metadata.get("command").and_then(Value::as_str);
        let subject = command.map_or_else(|| ask.resources.join("\n"), str::to_owned);
        let who = card.members.iter().skip(1).find(|member| member.id == ask.session);
        let about =
            ask.message.clone().unwrap_or_else(|| format!("It asks for: {}", ask.action.replace(['.', '_'], " ")));
        let about = who.map_or_else(|| about.clone(), |member| format!("{}: {about}", member.title));
        let answer = |name: &'static str, label: &'static str, reply: PermissionReply| {
            let (session, id) = (ask.session.clone(), ask.id.clone());
            Button::new(SharedString::from(format!("{name}-{id}"))).small().label(label).on_click(cx.listener(
                move |this, _, _, cx| {
                    this.state.update(cx, |state, cx| state.lab_permission(&session, &id, reply, None, cx));
                },
            ))
        };
        v_flex()
            .gap_2()
            .pb(sizes.px(12.))
            .border_b_1()
            .border_color(p.line)
            .child(div().text_size(sizes.px(13.)).font_medium().child(about))
            .when(!subject.is_empty(), |body| {
                body.child(
                    div()
                        .px_2()
                        .py_1()
                        .rounded(px(6.))
                        .border_1()
                        .border_color(p.line)
                        .bg(p.raised)
                        .font_family(cx.theme().mono_font_family.clone())
                        .text_size(sizes.px(12.))
                        .child(subject),
                )
            })
            .child(
                h_flex().gap_2().child(answer("allow", "Allow once", PermissionReply::Once).primary()).child(answer(
                    "deny",
                    "Deny",
                    PermissionReply::Reject,
                )),
            )
    }

    fn header(&self, sizes: Sizes, p: Palette, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let filling = presenting(cx);
        let mut at = 0;
        let highlights: Vec<_> = self
            .board
            .breath
            .iter()
            .filter_map(|(text, mood)| {
                let range = at..at + text.len();
                at = range.end;
                let style = HighlightStyle {
                    color: Some(mood_color(*mood, p)),
                    font_weight: Some(FontWeight::MEDIUM),
                    ..Default::default()
                };
                (*mood != Mood::Plain).then_some((range, style))
            })
            .collect();
        h_flex()
            .flex_none()
            .items_start()
            .px(px(sizes.edge))
            .pt(sizes.px(14.))
            .pb(sizes.px(14.))
            .gap(sizes.px(16.))
            .child(
                v_flex()
                    .flex_1()
                    .min_w_0()
                    .gap(sizes.px(3.))
                    .child(div().text_size(sizes.px(12.)).text_color(p.faint).child("Mission control"))
                    .child(
                        div()
                            .text_size(sizes.px(17.))
                            .line_height(sizes.px(24.))
                            .child(StyledText::new(self.board.sentence()).with_highlights(highlights)),
                    ),
            )
            .child(
                h_flex()
                    .flex_none()
                    .gap_1()
                    .child(
                        Button::new("board-keys")
                            .ghost()
                            .small()
                            .icon(lucide("keyboard"))
                            .tooltip("Arrows move, enter opens, space peeks, s steers, x twice stops, d sets aside")
                            .on_click(cx.listener(|this, _, window, cx| this.focus.focus(window, cx))),
                    )
                    .child(
                        Button::new("board-fill")
                            .ghost()
                            .small()
                            .icon(lucide(if filling { "minimize-2" } else { "presentation" }))
                            .selected(filling)
                            .tooltip(if filling {
                                "Bring the other panels back (p)"
                            } else {
                                "Only the board, in large type (p)"
                            })
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.focus.focus(window, cx);
                                this.present(!presenting(cx), cx);
                            })),
                    ),
            )
    }

    fn head(&self, lane: Lane, place: Place, sizes: Sizes, p: Palette) -> AnyElement {
        let (name, about, empty) = lane_words(lane);
        let count = self.board.lane(lane).count();
        v_flex()
            .absolute()
            .left(px(place.x))
            .top(px(place.y))
            .w(px(place.width))
            .child(
                h_flex()
                    .id(name)
                    .h(sizes.px(24.))
                    .gap(sizes.px(8.))
                    .tooltip(tip(about))
                    .child(div().text_size(sizes.px(13.)).font_medium().child(name))
                    .child(
                        div()
                            .text_size(sizes.px(12.))
                            .text_color(if count > 0 { lane_color(lane, p) } else { p.faint })
                            .child(count.to_string()),
                    )
                    .child(div().flex_1().h(px(1.)).bg(p.line)),
            )
            .when(count == 0, |head| {
                head.child(div().pt(sizes.px(6.)).text_size(sizes.px(12.5)).text_color(p.faint).truncate().child(empty))
            })
            .into_any_element()
    }
}

fn question(form: &FormInfo, sizes: Sizes, p: Palette) -> impl IntoElement + use<> {
    let fields = form.fields.iter().filter(|field| !field.hidden);
    let titles: Vec<String> = fields.filter_map(|field| field.title.clone()).collect();
    v_flex()
        .gap_1()
        .pb(sizes.px(12.))
        .border_b_1()
        .border_color(p.line)
        .child(div().text_size(sizes.px(13.)).font_medium().child(form.title.clone()))
        .children(titles.into_iter().map(|title| div().text_size(sizes.px(12.5)).text_color(p.muted).child(title)))
}

fn churn(card: &Card, p: Palette) -> Option<AnyElement> {
    let churn = card.churn;
    (churn.files > 0).then(|| {
        let files = if churn.files == 1 { "1 file".to_owned() } else { format!("{} files", churn.files) };
        h_flex()
            .id("churn")
            .flex_none()
            .gap_1()
            .child(div().text_color(p.leaf).child(format!("+{}", churn.added)))
            .child(div().text_color(p.coral).child(format!("-{}", churn.removed)))
            .tooltip(tip(format!("Lines its edits changed in {files}, added up")))
            .into_any_element()
    })
}

/// Actions in each half minute of the last ten, coloured by what most of them were.
fn trace(card: &Card, sizes: Sizes, p: Palette) -> impl IntoElement + use<> {
    let top = card.trace.iter().map(|slot| slot.actions).max().unwrap_or(0).max(4) as f32;
    let total: u32 = card.trace.iter().map(|slot| u32::from(slot.actions)).sum();
    h_flex()
        .id("trace")
        .flex_none()
        .h_full()
        .items_end()
        .gap(sizes.px(1.5))
        .tooltip(tip(match total {
            0 => "No actions in the last 10 minutes".to_owned(),
            1 => "1 action in the last 10 minutes".to_owned(),
            _ => format!("{total} actions in the last 10 minutes"),
        }))
        .children(card.trace.iter().map(|slot| {
            let share = f32::from(slot.actions) / top;
            let color = if slot.actions == 0 { p.line_strong } else { slot.kind.map_or(p.faint, |kind| p.tool(kind)) };
            div()
                .w(sizes.px(3.))
                .h(sizes.px(if slot.actions == 0 { 2.0 } else { 3.0 + share * (Sizes::TRACE - 4.0) }))
                .rounded(px(1.))
                .bg(color)
        }))
}

/// The usual range as a band, and how far this run is.
fn forecast(card: &Card, sizes: Sizes, p: Palette) -> Option<AnyElement> {
    let forecast = card.forecast?;
    let elapsed = card.elapsed(now());
    let over = elapsed > forecast.high;
    let end = forecast.high.max(elapsed) * 1.15;
    let share = |ms: Millis| relative((ms / end).clamp(0.0, 1.0) as f32);
    // A narrow range still needs to be seen.
    let wide = ((forecast.high - forecast.low) / end).max(0.02);
    Some(
        v_flex()
            .id("forecast")
            .mt(sizes.px(Sizes::GAP))
            .tooltip(tip(forecast.source()))
            .child(
                div()
                    .relative()
                    .h(sizes.px(Sizes::TRACK))
                    .child(div().absolute().top(sizes.px(2.)).w_full().h(sizes.px(3.)).rounded_full().bg(p.line))
                    .child(
                        div()
                            .absolute()
                            .top(sizes.px(2.))
                            .left(share(forecast.low))
                            .w(relative(wide as f32))
                            .h(sizes.px(3.))
                            .rounded_full()
                            .bg(p.faint),
                    )
                    .child(div().absolute().top_0().left(share(elapsed)).w(sizes.px(2.)).h(sizes.px(7.)).bg(if over {
                        p.amber
                    } else {
                        p.lime
                    })),
            )
            .child(
                div()
                    .h(sizes.px(Sizes::SMALL))
                    .truncate()
                    .text_size(sizes.px(11.5))
                    .text_color(if over { p.amber } else { p.faint })
                    .child(forecast.text(elapsed)),
            )
            .into_any_element(),
    )
}

impl Render for Board {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = Palette::of(cx);
        let large = if presenting(cx) { LARGE } else { 1.0 };
        let narrow = f32::from(self.room.size.width) < 460.0;
        let sizes = Sizes { unit: large * Settings::get(cx).font_size / 14.0, edge: if narrow { 12.0 } else { 20.0 } };
        if self.arrange(sizes, cx) {
            window.request_animation_frame();
        }
        let (known, this) = (self.room, cx.weak_entity());
        let measure = canvas(
            move |bounds, window, _| {
                if known != bounds {
                    window.on_next_frame(move |_, cx| {
                        this.update(cx, |this, cx| {
                            this.room = bounds;
                            cx.notify();
                        })
                        .ok();
                    });
                }
            },
            |_, _, _, _| {},
        )
        .absolute()
        .size_full();
        let (top, view) = (-f32::from(self.scroll.offset().y), f32::from(self.room.size.height));
        let near = |place: &Place| place.y + place.height > top - view && place.y < top + view * 2.0;
        let cards: Vec<AnyElement> = self
            .plan
            .cards
            .iter()
            .filter_map(|(id, place)| {
                let slide = self.slides.get(id);
                let (x, y) = slide.map_or((place.x, place.y), |(x, y)| (x.value, y.value));
                let place = Place { x, y, ..*place };
                near(&place).then_some((self.board.card(id)?, place))
            })
            .map(|(card, place)| self.card(card, place, sizes, p, cx))
            .collect();
        let empty = self.board.cards.is_empty();
        let heads: Vec<AnyElement> = if empty {
            Vec::new()
        } else {
            self.plan.heads.iter().map(|(lane, place)| self.head(*lane, *place, sizes, p)).collect()
        };
        let peek = self.peek.as_ref().and_then(|open| self.peek(open, sizes, p, cx));
        v_flex()
            .id("board")
            .track_focus(&self.focus)
            .size_full()
            .on_key_down(cx.listener(Self::key))
            .on_action(cx.listener(Self::escape))
            .child(self.header(sizes, p, cx))
            .child(
                div()
                    .relative()
                    .flex_1()
                    .min_h_0()
                    .child(measure)
                    .child(
                        div()
                            .id("board-scroll")
                            .size_full()
                            .overflow_y_scroll()
                            .track_scroll(&self.scroll)
                            .px(px(sizes.edge))
                            .child(
                                div()
                                    .relative()
                                    .w_full()
                                    .h(px(self.plan.height + 16.0))
                                    .children(heads)
                                    .children(cards)
                                    .children(peek),
                            ),
                    )
                    .when(empty, |stage| {
                        stage.child(
                            v_flex()
                                .absolute()
                                .size_full()
                                .items_center()
                                .justify_center()
                                .gap_2()
                                .child(lucide("layout-dashboard").size(px(28.)).text_color(p.faint))
                                .child(div().text_sm().child("Nothing ran in the last 24 hours"))
                                .child(
                                    div()
                                        .text_sm()
                                        .text_color(p.muted)
                                        .child("Start a session in any project and it gets a card here."),
                                ),
                        )
                    }),
            )
    }
}
