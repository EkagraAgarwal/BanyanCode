//! Pulse: a title bar warning for agents that look stuck, with a panel that says why and lets the user send a steer, rest it, or stop it. Nothing is sent unless the user presses Send.

use std::collections::{BTreeMap, BTreeSet};
use std::time::Duration;

use banyan_client::watch::pulse::{Level, Norms, Signal, Tick, Trail, read, remedies, trace};
use banyan_client::{Change, Id, Millis};
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::input::TextareaState;
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::component::{Sizable, StyledExt, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{
    AnyElement, App, Context, Entity, FocusHandle, MouseDownEvent, ScrollHandle, SharedString, Subscription, Task,
    TestSupportExt, Window, canvas, deferred, div, px,
};
use rustc_hash::FxHashMap;
use serde::{Deserialize, Serialize};

use super::super::{is_on, options, set_options};
use crate::paint::Shapes;
use crate::settings::Settings;
use crate::state::{AppState, Signal as AppSignal, now};
use crate::theme::Palette;

pub type View = Entity<Pulse>;

pub fn title(_state: &Entity<AppState>, window: &mut Window, cx: &mut App) -> Option<AnyElement> {
    if !is_on(Settings::get(cx), "pulse") {
        return None;
    }
    let view = super::panels_pulse(cx)?;
    let element = view.update(cx, |pulse, cx| pulse.title(window, cx));
    Some(element)
}

struct Row {
    id: Id,
    title: SharedString,

    level: Level,

    reason: String,
    steer: Option<String>,
    problem: Option<String>,
    signals: Vec<Signal>,
    trace: Vec<Tick>,
    loaded: bool,
}

struct Draft {
    input: Entity<TextareaState>,
    untouched: bool,
}

#[derive(Clone, Serialize, Deserialize)]
struct Sent {
    session: Id,
    at: Millis,
    problem: String,
    text: String,
    helped: Option<bool>,
}

#[derive(Clone, Default, Serialize, Deserialize)]
struct Memory {
    #[serde(default)]
    sent: std::collections::VecDeque<Sent>,
}

pub struct Pulse {
    state: Entity<AppState>,
    rows: Vec<Row>,
    trails: BTreeMap<Id, Trail>,
    past: Option<Millis>,
    norms: Norms,
    learned: Millis,
    lessons: BTreeSet<Id>,
    drafts: FxHashMap<Id, Draft>,
    held: FxHashMap<(Id, String), Millis>,
    resting: FxHashMap<(Id, String), Millis>,
    armed: Option<Id>,
    sent: std::collections::VecDeque<Sent>,
    ready: bool,
    open: bool,
    /// Whether the panel was open when the button went down: that same press closes it before the click arrives.
    was_open: bool,
    drawn: bool,
    wanted: BTreeSet<Id>,

    timer: Option<Task<()>>,
    disarm: Option<Task<()>>,
    focus: FocusHandle,
    scroll: ScrollHandle,
    _subscriptions: Vec<Subscription>,
}

const KEY: &str = "pulse";
const REST: Millis = 10.0 * 60_000.0;
const MAX_SENT: usize = 60;

impl Pulse {
    pub fn new(state: Entity<AppState>, cx: &mut Context<Self>) -> Self {
        let memory: Memory = options(Settings::get(cx), KEY);
        let subscriptions = vec![
            cx.observe(&state, |this: &mut Self, _, cx| this.follow(cx)),
            cx.subscribe(&state, |this: &mut Self, _, signal, cx| {
                if matches!(signal, AppSignal::Store(Change::Sessions | Change::Session(_) | Change::Transcript(_)))
                    || matches!(signal, AppSignal::Connection)
                {
                    this.wake(cx);
                }
            }),
            cx.observe_global::<Settings>(|this: &mut Self, cx| {
                if is_on(Settings::get(cx), KEY) {
                    this.wake(cx);
                }
            }),
        ];
        Self {
            state,
            rows: Vec::new(),
            trails: BTreeMap::new(),
            past: None,
            norms: Norms::default(),
            learned: 0.0,
            lessons: BTreeSet::new(),
            drafts: FxHashMap::default(),
            held: FxHashMap::default(),
            resting: FxHashMap::default(),
            armed: None,
            sent: memory.sent,
            ready: false,
            open: false,
            was_open: false,
            drawn: false,
            wanted: BTreeSet::new(),

            timer: None,
            disarm: None,
            focus: cx.focus_handle(),
            scroll: ScrollHandle::new(),
            _subscriptions: subscriptions,
        }
    }

    pub fn open_panel(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.open = true;
        self.refresh(cx);
        self.wake(cx);
        self.focus.focus(window, cx);
        cx.notify();
    }

    fn close(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.open = false;
        self.focus.focus(window, cx);
        cx.notify();
    }

    fn save(&self, cx: &mut Context<Self>) {
        let memory = Memory { sent: self.sent.clone() };
        Settings::change(cx, |settings| set_options(settings, KEY, &memory));
    }

    fn stuck_rows(&self) -> Vec<&Row> {
        self.rows.iter().filter(|row| self.is_stuck(row)).collect()
    }

    fn is_stuck(&self, row: &Row) -> bool {
        row.level == Level::Stuck && !self.rested(row, now())
    }

    fn rested(&self, row: &Row, at: Millis) -> bool {
        row.problem.as_ref().is_some_and(|problem| {
            self.resting.get(&(row.id.clone(), problem.clone())).is_some_and(|until| *until > at)
        })
    }

    fn wake(&mut self, cx: &mut Context<Self>) {
        if self.timer.is_some() || !is_on(Settings::get(cx), KEY) {
            return;
        }
        let timer = cx.spawn(async move |this, cx| {
            loop {
                let wait = match this.update(cx, |this, cx| this.tick(cx)) {
                    Ok(Some(wait)) => wait,
                    _ => break,
                };
                if wait.is_zero() {
                    break;
                }
                cx.background_executor().timer(wait).await;
            }
        });
        self.timer = Some(timer);
    }

    fn tick(&mut self, cx: &mut Context<Self>) -> Option<Duration> {
        if !is_on(Settings::get(cx), KEY) {
            self.timer = None;
            return None;
        }
        let shown = std::mem::take(&mut self.drawn);
        let before_stuck = self.rows.iter().filter(|row| row.level == Level::Stuck).count();
        self.refresh(cx);
        let seconds = if self.open { 1.0 } else { 5.0 };
        if self.rows.is_empty() && !shown && !self.open {
            self.timer = None;
            return None;
        }
        if self.open || self.stuck_rows().len() != before_stuck {
            cx.notify();
        }
        Some(Duration::from_secs_f64(seconds))
    }

    fn follow(&mut self, cx: &mut Context<Self>) {
        if !self.ready {
            self.ready = true;
            if is_on(Settings::get(cx), KEY) {
                self.refresh(cx);
                self.wake(cx);
            }
            return;
        }
        let at = now();
        self.follow_news(at, cx);
        if is_on(Settings::get(cx), KEY) {
            self.wake(cx);
        }
    }

    fn follow_news(&mut self, at: Millis, _cx: &mut Context<Self>) {
        let log: Vec<Id> =
            self.sent.iter().filter(|sent| sent.helped.is_none()).map(|sent| sent.session.clone()).collect();
        for id in log {
            let moved = self.trails.get(&id).and_then(|trail| trail.progress());
            let later = self.rows.iter().find(|row| row.id == id);
            let helped = match (moved, later) {
                (Some(progress), _) if progress > at - REST => Some(true),
                (_, Some(row)) if row.level == Level::Moving || row.level == Level::Waiting => Some(true),
                _ => None,
            };
            if let Some(helped) = helped {
                let mut changed = false;
                for sent in self.sent.iter_mut().filter(|sent| sent.session == id && sent.helped.is_none()) {
                    sent.helped = Some(helped);
                    changed = true;
                }
                if changed {
                    self.save(_cx);
                }
            }
        }
    }

    fn refresh(&mut self, cx: &mut Context<Self>) {
        let live_now = self.state.read(cx).is_live();
        {
            let app = self.state.read(cx);
            let store = &app.store;
            let at = app.moment();
            self.past = app.playhead;
            let live: Vec<Id> = if live_now {
                store
                    .sessions
                    .values()
                    .filter(|session| session.run.is_live())
                    .map(|session| session.info.id.clone())
                    .collect()
            } else {
                Vec::new()
            };
            let mut wanted = live.clone();
            wanted.extend(app.family().iter().cloned());
            wanted.extend(self.trails.keys().cloned());
            wanted.sort();
            wanted.dedup();
            for id in &wanted {
                let trail = store.transcript(id).map(|known| Trail::read(known, at));
                match trail {
                    Some(fresh)
                        if self.trails.get(id).map(|known| (known.last, known.calls.len()))
                            != Some((fresh.last, fresh.calls.len())) =>
                    {
                        self.trails.insert(id.clone(), fresh);
                        self.lessons.remove(id);
                    }
                    Some(_) => {}
                    None => {
                        self.trails.remove(id);
                    }
                }
            }
            if at - self.learned > 5.0 * 60_000.0 {
                self.learned = at;
                self.norms = Norms::learn(self.trails.values());
                self.lessons.clear();
            }
            self.rows = live
                .iter()
                .filter_map(|id| {
                    let trail = self.trails.get(id)?;
                    let reading = read(store, id, trail, at, live_now, &self.norms)?;
                    let session = store.session(id)?;
                    Some(Row {
                        id: id.clone(),
                        title: session.info.title.clone().unwrap_or_else(|| "Untitled session".into()).into(),

                        level: reading.level,

                        reason: reading.reason,
                        steer: reading.steer,
                        problem: reading.problem,
                        signals: reading.signals,
                        trace: trace(trail, at, 10.0 * 60_000.0),
                        loaded: store.transcript(id).is_some_and(|known| known.loaded),
                    })
                })
                .collect();
        }
        self.retain_drafts();
        if live_now {
            self.load(cx);
        }
        self.arm_disarm(cx);
    }

    fn load(&mut self, cx: &mut Context<Self>) {
        let wanted: Vec<Id> = self
            .rows
            .iter()
            .filter(|row| !row.loaded)
            .map(|row| row.id.clone())
            .filter(|id| self.wanted.insert(id.clone()))
            .collect();
        if wanted.is_empty() {
            return;
        }
        self.state.update(cx, |state, cx| {
            for id in &wanted {
                state.load_session(id, cx);
            }
        });
    }

    fn retain_drafts(&mut self) {
        let live: BTreeSet<Id> = self.rows.iter().map(|row| row.id.clone()).collect();
        self.drafts.retain(|id, _| live.contains(id));
        self.held.retain(|(id, _), _| live.contains(id));
    }

    fn arm_disarm(&mut self, cx: &mut Context<Self>) {
        let Some(id) = self.armed.clone() else { return };
        if !self.rows.iter().any(|row| row.id == id) {
            self.armed = None;
            return;
        }
        if self.disarm.is_some() {
            return;
        }
        self.disarm = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(Duration::from_secs(4)).await;
            this.update(cx, |this, cx| {
                this.armed = None;
                this.disarm = None;
                cx.notify();
            })
            .ok();
        }));
    }

    fn fill(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let take: Vec<(Id, String)> = self
            .rows
            .iter()
            .filter(|row| self.should_steer(row) || row.level == Level::Slowing)
            .filter_map(|row| Some((row.id.clone(), row.steer.clone()?)))
            .collect();
        for (id, steer) in take {
            let draft = self.drafts.entry(id).or_insert_with(|| Draft {
                input: cx.new(|cx| TextareaState::new(window, cx).auto_grow(2, 6).placeholder("What should it do?")),
                untouched: true,
            });
            if draft.untouched {
                draft.input.update(cx, |input, cx| input.set_value(steer, window, cx));
                draft.untouched = false;
            }
        }
    }

    fn should_steer(&self, row: &Row) -> bool {
        row.loaded && self.is_stuck(row)
    }

    fn send(&mut self, id: &Id, cx: &mut Context<Self>) {
        let Some(draft) = self.drafts.get(id) else { return };
        let text = draft.input.read(cx).value().trim().to_owned();
        if text.is_empty() {
            return;
        }
        self.state.update(cx, |state, cx| state.steer(id, text.clone(), cx));
        let problem =
            self.rows.iter().find(|row| row.id == *id).and_then(|row| row.problem.clone()).unwrap_or_default();
        self.sent.push_front(Sent { session: id.clone(), at: now(), problem, text, helped: None });
        while self.sent.len() > MAX_SENT {
            self.sent.pop_back();
        }
        self.drafts.remove(id);
        self.save(cx);
        cx.notify();
    }

    fn rest(&mut self, id: &Id, cx: &mut Context<Self>) {
        if let Some(problem) = self.rows.iter().find(|row| row.id == *id).and_then(|row| row.problem.clone()) {
            self.resting.insert((id.clone(), problem), now() + REST);
        }
        cx.notify();
    }

    fn look_now(&mut self, id: &Id, problem: &str, cx: &mut Context<Self>) {
        self.resting.remove(&(id.clone(), problem.to_owned()));
        cx.notify();
    }

    fn stop(&mut self, id: &Id, cx: &mut Context<Self>) {
        self.state.update(cx, |state, cx| state.interrupt(id, cx));
        self.armed = None;
        self.disarm = None;
        self.refresh(cx);
        cx.notify();
    }

    fn open_session(&mut self, id: &Id, window: &mut Window, cx: &mut Context<Self>) {
        let id = id.clone();
        self.close(window, cx);
        self.state.update(cx, |state, cx| state.open(id, cx));
    }

    fn title(&mut self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        self.drawn = true;
        let p = Palette::of(cx);
        let stuck = self.stuck_rows().len();
        if stuck == 0 && !self.open {
            return div().into_any_element();
        }
        let label: SharedString = match stuck {
            0 => "None stuck".into(),
            1 => "1 looks stuck".into(),
            many => format!("{many} look stuck").into(),
        };
        let tone = if stuck > 0 { p.amber } else { p.muted };
        let button = div()
            .id("pulse-toggle")
            .role(gpui_kit::Role::Button)
            .aria_label("Stuck agents")
            .aria_expanded(self.open)
            .tab_index(0)
            .flex_none()
            .px_2()
            .py_1()
            .text_sm()
            .font_semibold()
            .text_color(tone)
            .cursor_pointer()
            .hover(|el| el.bg(p.lifted))
            .focus_visible(|el| el.bg(p.lifted))
            .tooltip(|window, cx| Tooltip::new("Stuck agents").build(window, cx))
            .on_click(cx.listener(|this, _, window, cx| {
                if std::mem::take(&mut this.was_open) || this.open {
                    this.close(window, cx);
                } else {
                    this.open_panel(window, cx);
                }
            }))
            .child(label);
        let mut root = div()
            .id("pulse-title")
            .relative()
            .flex_none()
            .capture_any_mouse_down(cx.listener(|this, _, _, _| this.was_open = this.open))
            .child(button);
        if self.open {
            root = root.child(self.popover(window, cx));
        }
        root.into_any_element()
    }

    fn popover(&mut self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let p = Palette::of(cx);
        self.fill(window, cx);
        let width = (f32::from(window.viewport_size().width) - 24.0).clamp(280.0, 460.0);
        let height = window.viewport_size().height;
        let panel = v_flex()
            .id("pulse-panel")
            .test_support()
            .track_focus(&self.focus)
            .tab_index(0)
            .w(px(width))
            .max_h(px((f32::from(height) - 56.0).max(240.0)))
            .p_3()
            .gap_3()
            .rounded(p.corners.large)
            .border_1()
            .border_color(p.line_strong)
            .bg(p.raised)
            .occlude()
            .on_key_down(cx.listener(|this, event: &gpui_kit::KeyDownEvent, window, cx| {
                if event.keystroke.key == "escape" {
                    this.close(window, cx);
                }
            }))
            .on_mouse_down_out(cx.listener(|this, _: &MouseDownEvent, window, cx| this.close(window, cx)))
            .child(self.header(p, cx))
            .child(
                div()
                    .id("pulse-scroll")
                    .track_scroll(&self.scroll)
                    .overflow_y_scroll()
                    .flex_1()
                    .min_h_0()
                    .child(self.body(p, cx)),
            );
        deferred(div().absolute().top(px(38.0)).right(px(0.0)).mt_1().child(panel)).into_any_element()
    }

    fn header(&self, p: Palette, cx: &mut Context<Self>) -> impl IntoElement {
        let stuck = self.stuck_rows().len();
        let slowing = self.rows.iter().filter(|row| row.level == Level::Slowing).count();
        let waiting = self.rows.iter().filter(|row| row.level == Level::Waiting).count();
        let resting = self.resting.values().filter(|until| **until > now()).count();
        let word = |count: usize, one: &str, more: &str| {
            if count == 1 { format!("1 {one}") } else { format!("{count} {more}") }
        };
        let mut parts = vec![format!("{} working", self.rows.len())];
        if stuck > 0 {
            parts.push(word(stuck, "looks stuck", "look stuck"));
        }
        if slowing > 0 {
            parts.push(word(slowing, "slowing", "slowing"));
        }
        if resting > 0 {
            parts.push(word(resting, "resting", "resting"));
        }
        if waiting > 0 {
            parts.push(word(waiting, "waiting", "waiting"));
        }
        let _ = cx;
        h_flex()
            .justify_between()
            .gap_2()
            .items_center()
            .child(div().text_sm().font_weight(gpui_kit::FontWeight::MEDIUM).text_color(p.text).child("Stuck agents"))
            .child(div().flex_1().text_xs().text_color(p.muted).child(parts.join(" · ")))
            .child(
                Button::new("pulse-close")
                    .ghost()
                    .xsmall()
                    .label("Close")
                    .on_click(cx.listener(|this, _, window, cx| this.close(window, cx))),
            )
    }

    fn body(&self, p: Palette, cx: &mut Context<Self>) -> AnyElement {
        let mut body = v_flex().gap_3();
        if self.past.is_some() {
            body = body
                .child(div().text_sm().text_color(p.muted).child("Looking back. Nothing here counts what came later."));
        }
        if self.rows.is_empty() {
            body = body.child(div().text_sm().text_color(p.muted).child("No agent is running."));
            return body.into_any_element();
        }
        let stuck: Vec<&Row> = self.stuck_rows();
        let slowing: Vec<&Row> = self.rows.iter().filter(|row| row.level == Level::Slowing).collect();
        let resting: Vec<&Row> =
            self.rows.iter().filter(|row| row.level == Level::Stuck && self.rested(row, now())).collect();
        let waiting: Vec<&Row> = self.rows.iter().filter(|row| row.level == Level::Waiting).collect();
        if stuck.is_empty() && slowing.is_empty() && resting.is_empty() {
            body = body.child(div().text_sm().text_color(p.text).child("Nothing looks stuck."));
        }
        for row in &stuck {
            body = body.child(self.card(row, p, cx));
        }
        for row in &slowing {
            body = body.child(self.card(row, p, cx));
        }
        if !resting.is_empty() {
            body = body.child(div().text_xs().font_semibold().text_color(p.muted).child("LEFT ALONE FOR NOW"));
            for row in resting {
                body = body.child(self.resting_card(row, p, cx));
            }
        }
        if !waiting.is_empty() {
            body = body.child(div().text_xs().font_semibold().text_color(p.muted).child("WAITING"));
            for row in waiting {
                body = body.child(self.calm_card(row, p, cx));
            }
        }
        if !self.sent.is_empty() {
            body = body.child(self.sent_card(p));
        }
        body.into_any_element()
    }

    fn card(&self, row: &Row, p: Palette, cx: &mut Context<Self>) -> AnyElement {
        let stuck = row.level == Level::Stuck;
        let tone = if stuck { p.amber } else { p.coral };
        let mut card = v_flex()
            .gap_2()
            .p_3()
            .rounded(p.corners.normal)
            .border_1()
            .border_color(p.line)
            .bg(p.bg)
            .child(
                h_flex()
                    .gap_2()
                    .items_center()
                    .child(
                        div()
                            .id(format!("pulse-open-{}", row.id))
                            .role(gpui_kit::Role::Link)
                            .tab_index(0)
                            .focus_visible(|el| el.text_color(p.lime))
                            .text_sm()
                            .font_semibold()
                            .text_color(p.text)
                            .truncate()
                            .cursor_pointer()
                            .hover(|el| el.text_color(p.lime))
                            .tooltip(|window, cx| Tooltip::new("Open this session").build(window, cx))
                            .on_click({
                                let id = row.id.clone();
                                cx.listener(move |this, _, window, cx| this.open_session(&id, window, cx))
                            })
                            .child(row.title.clone()),
                    )
                    .child(div().flex_none().text_xs().font_semibold().text_color(tone).child(if stuck {
                        "Stuck"
                    } else {
                        "Slowing"
                    })),
            )
            .child(div().text_sm().text_color(p.muted).child(row.reason.clone()));
        if !row.trace.is_empty() {
            card = card.child(self.heartbeat(row, p));
            card = card.child(div().text_xs().text_color(p.muted).child("Activity in the last 10 minutes."));
        }
        for signal in &row.signals {
            let say = signal.say();
            if say != row.reason {
                card = card.child(div().text_xs().text_color(p.muted).child(say));
            }
        }
        if self.should_steer(row) {
            if let Some(input) = self.drafts.get(&row.id).map(|draft| draft.input.clone()) {
                card = card.child(div().child(gpui_kit::component::input::Textarea::new(&input)));
            }
            let id = row.id.clone();
            let send_id = format!("pulse-send-{}", row.id);
            let stop_id = format!("pulse-stop-{}", row.id);
            let rest_id = format!("pulse-rest-{}", row.id);
            let armed = self.armed.as_ref() == Some(&row.id);
            let remedy = row.problem.as_deref().and_then(|problem| {
                self.trails.get(&row.id).and_then(|trail| remedies(&row.id, trail, problem).into_iter().next())
            });
            let mut actions = h_flex().gap_2().items_center().flex_wrap();
            actions = actions.child(
                Button::new(send_id)
                    .small()
                    .label("Send")
                    .on_click(cx.listener(move |this, _, _, cx| this.send(&id, cx))),
            );
            if let Some(remedy) = remedy {
                let id2 = row.id.clone();
                actions = actions.child(
                    Button::new(format!("pulse-remedy-{}", row.id))
                        .small()
                        .ghost()
                        .label("Use what worked before")
                        .on_click(cx.listener(move |this, _, window, cx| {
                            if let Some(draft) = this.drafts.get_mut(&id2) {
                                draft.input.update(cx, |input, cx| input.set_value(remedy.text.clone(), window, cx));
                                draft.untouched = false;
                            }
                            cx.notify();
                        })),
                );
            }
            let id3 = row.id.clone();
            actions = actions.child(
                Button::new(rest_id)
                    .small()
                    .ghost()
                    .label("Leave it alone")
                    .on_click(cx.listener(move |this, _, _, cx| this.rest(&id3, cx))),
            );
            let id4 = row.id.clone();
            actions = actions.child(
                Button::new(stop_id).small().ghost().label(if armed { "Stop now" } else { "Stop agent" }).on_click(
                    cx.listener(move |this, _, _, cx| {
                        if this.armed.as_ref() == Some(&id4) {
                            this.stop(&id4, cx);
                        } else {
                            this.armed = Some(id4.clone());
                            this.disarm = None;
                            this.arm_disarm(cx);
                            cx.notify();
                        }
                    }),
                ),
            );
            card = card.child(actions);
            if armed {
                card = card.child(div().text_xs().text_color(p.muted).child("Press Stop now to interrupt this agent."));
            }
        } else if row.level == Level::Slowing {
            card = card.child(
                div()
                    .text_xs()
                    .text_color(p.muted)
                    .child("Slowing, but moving. Pulse only suggests a steer when it looks stuck."),
            );
        }
        card.into_any_element()
    }

    fn resting_card(&self, row: &Row, p: Palette, cx: &mut Context<Self>) -> AnyElement {
        let problem = row.problem.clone().unwrap_or_default();
        let id = row.id.clone();
        let probe = problem.clone();
        v_flex()
            .gap_1()
            .p_2()
            .rounded(p.corners.normal)
            .border_1()
            .border_color(p.line)
            .child(
                h_flex()
                    .gap_2()
                    .items_center()
                    .justify_between()
                    .child(div().text_sm().text_color(p.muted).truncate().child(row.title.clone()))
                    .child(
                        Button::new(format!("pulse-look-{}", row.id))
                            .xsmall()
                            .ghost()
                            .label("Look now")
                            .on_click(cx.listener(move |this, _, _, cx| this.look_now(&id, &probe, cx))),
                    ),
            )
            .child(div().text_xs().text_color(p.muted).child("Left alone for 10 minutes."))
            .into_any_element()
    }

    fn calm_card(&self, row: &Row, p: Palette, _cx: &mut Context<Self>) -> AnyElement {
        v_flex()
            .gap_1()
            .p_2()
            .rounded(p.corners.normal)
            .border_1()
            .border_color(p.line)
            .child(div().text_sm().text_color(p.muted).truncate().child(row.title.clone()))
            .child(div().text_xs().text_color(p.muted).child(row.reason.clone()))
            .into_any_element()
    }

    fn sent_card(&self, p: Palette) -> AnyElement {
        let mut card = v_flex().gap_1().child(div().text_xs().font_semibold().text_color(p.muted).child("SENT BY YOU"));
        for sent in self.sent.iter().take(5) {
            let title = self
                .rows
                .iter()
                .find(|row| row.id == sent.session)
                .map(|row| row.title.to_string())
                .unwrap_or_else(|| sent.session.to_string());
            let verdict = match sent.helped {
                Some(true) => "helped",
                Some(false) => "did not help",
                None => "watching",
            };
            card = card
                .child(div().text_xs().text_color(p.muted).child(format!("{}: \"{}\" ({verdict})", title, sent.text)));
        }
        card.into_any_element()
    }

    fn heartbeat(&self, row: &Row, p: Palette) -> AnyElement {
        let ticks = row.trace.clone();
        let tone = if row.level == Level::Stuck { p.amber } else { p.lime };
        let faint = p.faint;
        div()
            .id(format!("pulse-heart-{}", row.id))
            .w_full()
            .h(px(44.0))
            .child(
                canvas(
                    move |bounds, _window, _cx| (bounds, ticks.clone()),
                    move |_bounds, prepared, window, _cx| {
                        let (bounds, ticks) = prepared;
                        let mut shapes = Shapes::new(bounds);
                        let width = f32::from(bounds.size.width);
                        let height = f32::from(bounds.size.height);
                        let mid = height / 2.0;
                        use banyan_scene::math::v2;
                        shapes.line(v2(0.0, mid), v2(width, mid), 1.0, faint);
                        for tick in &ticks {
                            let x0 = tick.from * width;
                            let x1 = tick.to * width;
                            let half = (tick.height * 0.38 * height).max(2.0);
                            let colour = if tick.failed { p.coral } else { tone };
                            if tick.running {
                                shapes.line(v2(x0, mid), v2(x1, mid), 2.0, colour);
                            } else {
                                shapes.line(v2(x0, mid - half), v2(x1, mid - half), 2.0, colour);
                                shapes.line(v2(x0, mid + half), v2(x1, mid + half), 2.0, colour);
                                shapes.line(v2((x0 + x1) / 2.0, mid - half), v2(x0, mid), 1.5, colour);
                                shapes.line(v2((x0 + x1) / 2.0, mid + half), v2(x0, mid), 1.5, colour);
                                shapes.line(v2((x0 + x1) / 2.0, mid - half), v2(x1, mid), 1.5, colour);
                                shapes.line(v2((x0 + x1) / 2.0, mid + half), v2(x1, mid), 1.5, colour);
                            }
                        }
                        shapes.paint(window);
                    },
                )
                .size_full(),
            )
            .into_any_element()
    }
}
