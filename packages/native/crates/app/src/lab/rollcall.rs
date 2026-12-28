//! Roll call: one message to many agents, and their answers side by side.

mod draw;

use std::cell::RefCell;
use std::collections::{BTreeSet, HashSet};
use std::rc::Rc;
use std::time::Duration;

use banyan_client::lab::rollcall::{
    Decision, Finding, Memory, PRESETS, QuickSet, Reading, RollCall, Route, Seat, agreement, columns, demo, fill,
    quick_sets, readings, seats,
};
use banyan_client::{Change, Id};
use gpui_kit::component::input::{InputEvent, InputState, TextareaState};
use gpui_kit::prelude::*;
use gpui_kit::{
    App, Bounds, Context, Entity, FocusHandle, KeyDownEvent, Pixels, ScrollHandle, Subscription, WeakEntity, Window,
    point, px,
};
use rustc_hash::FxHashMap;

use super::{Badge, Feature, Lab, Nudge, Running, Tone};
use crate::state::{AppState, Signal, now};

const ID: &str = "rollcall";
/// Streaming text changes the store many times a second; the room needs far less.
const SETTLE: Duration = Duration::from_millis(150);
const SETTLE_CLOSED: Duration = Duration::from_secs(1);
/// Answers to older questions are no longer looked for.
const PATIENCE: f64 = 3_600_000.0;
/// Seats drawn at once.
const MOST: usize = 80;

pub const FEATURE: Feature = Feature {
    id: ID,
    name: "Roll call",
    about: "Tell or ask many agents at once, see their answers side by side, and keep decisions everyone has heard.",
    icon: "megaphone",
    key: "alt-g",
    start,
};

fn start(state: Entity<AppState>, lab: WeakEntity<Lab>, window: &mut Window, cx: &mut App) -> Running {
    let view = cx.new(|cx| Room::new(state, lab, window, cx));
    super::focus_with(ID, view.read(cx).focus.clone(), cx);
    Running::new(view, |room, cx| {
        let shown = (room.unseen > 0 && !room.is_open(cx)).then_some(room.unseen);
        shown.map(|count| Badge { count, tone: Tone::Info })
    })
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Mode {
    Tell,
    Ask,
    Decide,
}

pub struct Room {
    state: Entity<AppState>,
    lab: WeakEntity<Lab>,
    seats: Vec<Seat>,
    left_out: usize,
    everyone: bool,
    sets: Vec<QuickSet>,
    chosen: BTreeSet<Id>,
    cursor: Option<Id>,
    mode: Mode,
    table: bool,
    message: Entity<TextareaState>,
    labels: Entity<InputState>,
    drafts: [String; 3],
    /// Whose version of the message the preview shows.
    preview: usize,
    memory: Memory,
    /// The roll call on screen, an index into the memory.
    shown: Option<usize>,
    readings: Vec<Reading>,
    findings: Vec<Finding>,
    unseen: usize,
    /// What the last press of Send did.
    done: Option<String>,
    offered: HashSet<String>,
    waiting: bool,
    ticking: bool,
    loaded: bool,
    saves: u64,
    /// Where each seat was painted, for the arrow keys.
    places: Rc<RefCell<FxHashMap<Id, Bounds<Pixels>>>>,
    scroll: ScrollHandle,
    focus: FocusHandle,
    _subscriptions: Vec<Subscription>,
}

impl Room {
    fn new(state: Entity<AppState>, lab: WeakEntity<Lab>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let first = &PRESETS[0];
        let message = cx.new(|cx| TextareaState::new(window, cx).auto_grow(1, 5).default_value(first.question));
        let labels = cx.new(|cx| {
            let labels = InputState::new(window, cx).placeholder("Free answers, no columns");
            labels.default_value(first.columns.join(", "))
        });
        let subscriptions = vec![
            cx.subscribe(&state, |this, _, signal, cx| {
                if matches!(
                    signal,
                    Signal::Store(
                        Change::Sessions
                            | Change::Session(_)
                            | Change::Transcript(_)
                            | Change::Message { .. }
                            | Change::Permissions
                            | Change::Forms
                    )
                ) {
                    this.settle(cx);
                }
            }),
            cx.subscribe_in(&message, window, |this, _, event, window, cx| match event {
                InputEvent::PressEnter { secondary: true, .. } => this.send(window, cx),
                InputEvent::Change => {
                    this.done = None;
                    cx.notify();
                }
                _ => {}
            }),
            cx.subscribe_in(&labels, window, |this, _, event, window, cx| match event {
                InputEvent::PressEnter { secondary: true, .. } => this.send(window, cx),
                InputEvent::Change => cx.notify(),
                _ => {}
            }),
        ];
        let mut room = Self {
            state,
            lab,
            seats: Vec::new(),
            left_out: 0,
            everyone: false,
            sets: Vec::new(),
            chosen: BTreeSet::new(),
            cursor: None,
            mode: Mode::Ask,
            table: false,
            message,
            labels,
            drafts: [String::new(), first.question.to_owned(), String::new()],
            preview: 0,
            memory: Memory::default(),
            shown: None,
            readings: Vec::new(),
            findings: Vec::new(),
            unseen: 0,
            done: None,
            offered: HashSet::new(),
            waiting: false,
            ticking: false,
            loaded: false,
            saves: 0,
            places: Rc::default(),
            scroll: ScrollHandle::new(),
            focus: cx.focus_handle(),
            _subscriptions: subscriptions,
        };
        room.load(cx);
        room.settle(cx);
        room
    }

    fn is_open(&self, cx: &App) -> bool {
        self.lab.upgrade().is_some_and(|lab| lab.read(cx).open == Some(ID))
    }

    fn load(&mut self, cx: &mut Context<Self>) {
        let read = cx.background_executor().spawn(async {
            let text = super::file(ID).and_then(|path| std::fs::read_to_string(path).ok());
            text.and_then(|text| serde_json::from_str::<Memory>(&text).ok()).unwrap_or_default()
        });
        cx.spawn(async move |this, cx| {
            let memory = read.await;
            this.update(cx, |this, cx| {
                // What was sent while the file loaded comes after what it holds.
                let sent = std::mem::replace(&mut this.memory, memory);
                sent.calls.into_iter().for_each(|call| this.memory.add_call(call));
                this.memory.decisions.extend(sent.decisions);
                this.loaded = true;
                this.show(this.memory.calls.len().checked_sub(1), cx);
                this.settle(cx);
            })
            .ok();
        })
        .detach();
    }

    fn save(&mut self, cx: &mut Context<Self>) {
        self.saves += 1;
        let save = self.saves;
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(Duration::from_millis(400)).await;
            let memory = this.update(cx, |this, _| (this.saves == save && this.loaded).then(|| this.memory.clone()));
            let (Ok(Some(memory)), Some(path)) = (memory, super::file(ID)) else { return };
            let written = cx.background_executor().spawn(async move {
                let text = serde_json::to_string(&memory).map_err(std::io::Error::other)?;
                std::fs::write(path, text)
            });
            if let Err(error) = written.await {
                this.update(cx, |this, cx| {
                    let text = format!("Could not save your roll calls: {error}");
                    this.state.update(cx, |state, cx| state.notice(text, cx));
                })
                .ok();
            }
        })
        .detach();
    }

    /// Looks at the store again soon, once for many changes.
    fn settle(&mut self, cx: &mut Context<Self>) {
        if self.waiting {
            return;
        }
        self.waiting = true;
        let after = if self.is_open(cx) { SETTLE } else { SETTLE_CLOSED };
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(after).await;
            this.update(cx, |this, cx| {
                this.waiting = false;
                this.refresh(cx);
            })
            .ok();
        })
        .detach();
    }

    fn refresh(&mut self, cx: &mut Context<Self>) {
        let open = self.is_open(cx);
        let at = now();
        let state = self.state.read(cx);
        let (seats, left_out) = seats(&state.store, at, self.everyone);
        let (mut arrived, mut changed) = (0, false);
        for call in self.memory.calls.iter_mut().filter(|call| at - call.at < PATIENCE) {
            let (new, moved) = call.collect(&state.store);
            arrived += new;
            changed |= moved;
        }
        for decision in self.memory.decisions.iter_mut().filter(|decision| decision.stands()) {
            changed |= decision.listen(&state.store);
        }
        self.sets = quick_sets(&seats);
        self.left_out = left_out;
        self.seats = seats;
        self.chosen.retain(|id| self.seats.iter().any(|seat| seat.id == *id));
        if changed {
            self.unseen = if open { 0 } else { self.unseen + arrived };
            self.read_answers();
            self.save(cx);
        }
        self.meet_newcomers(cx);
        self.tick(cx);
        cx.notify();
    }

    /// Offers standing decisions to agents that started later, or tells them when the user allowed that.
    fn meet_newcomers(&mut self, cx: &mut Context<Self>) {
        let mut offers = Vec::new();
        let mut tell = Vec::new();
        for (ix, decision) in self.memory.decisions.iter().enumerate() {
            for seat in decision.newcomers(&self.seats) {
                if decision.auto {
                    tell.push((ix, seat.clone()));
                    continue;
                }
                offers.push(Nudge {
                    key: format!("{ID}:{}:{}", decision.made, seat.id),
                    feature: ID,
                    tone: Tone::Info,
                    text: format!("{} started after a decision and has not heard it", seat.name).into(),
                    session: seat.id.clone(),
                    steer: Some(decision.message().into()),
                });
            }
        }
        for (ix, seat) in tell {
            self.memory.decisions[ix].tell(&seat, now());
            let text = self.memory.decisions[ix].message();
            self.deliver(&seat, text, cx);
            self.save(cx);
        }
        let keys: HashSet<String> = offers.iter().map(|nudge| nudge.key.clone()).collect();
        let gone: Vec<String> = self.offered.difference(&keys).cloned().collect();
        if gone.is_empty() && offers.is_empty() {
            return;
        }
        self.offered = keys;
        self.lab
            .update(cx, |lab, cx| {
                gone.iter().for_each(|key| lab.withdraw(key, cx));
                offers.into_iter().for_each(|nudge| lab.offer(nudge, cx));
            })
            .ok();
    }

    fn call(&self) -> Option<&RollCall> {
        self.memory.calls.get(self.shown?)
    }

    fn show(&mut self, ix: Option<usize>, cx: &mut Context<Self>) {
        self.shown = ix;
        self.read_answers();
        self.tick(cx);
        cx.notify();
    }

    fn read_answers(&mut self) {
        self.readings = self.call().map(readings).unwrap_or_default();
        self.findings = self.call().map(|call| agreement(&call.columns, &self.readings)).unwrap_or_default();
    }

    /// Counts the seconds of answers still out, and stops when nobody watches or all came.
    fn tick(&mut self, cx: &mut Context<Self>) {
        let needed = self.is_open(cx)
            && self.mode == Mode::Ask
            && self.call().is_some_and(|call| !call.is_done() && now() - call.at < PATIENCE);
        if !needed || self.ticking {
            return;
        }
        self.ticking = true;
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(Duration::from_secs(1)).await;
            this.update(cx, |this, cx| {
                this.ticking = false;
                this.tick(cx);
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    fn picked(&self) -> Vec<&Seat> {
        self.seats.iter().filter(|seat| self.chosen.contains(&seat.id)).collect()
    }

    fn choose(&mut self, ids: impl IntoIterator<Item = Id>, cx: &mut Context<Self>) {
        self.chosen = ids.into_iter().collect();
        self.preview = 0;
        self.done = None;
        self.know(cx);
        cx.notify();
    }

    fn toggle(&mut self, id: &Id, cx: &mut Context<Self>) {
        let mut chosen = self.chosen.clone();
        if !chosen.remove(id) {
            chosen.insert(id.clone());
        }
        self.cursor = Some(id.clone());
        self.choose(chosen, cx);
    }

    /// A press on a set takes it, or drops it when it is already the choice. With ctrl it adds.
    fn take(&mut self, ids: Vec<Id>, add: bool, cx: &mut Context<Self>) {
        let ids: BTreeSet<Id> = ids.into_iter().collect();
        let next = match () {
            () if add => self.chosen.union(&ids).cloned().collect(),
            () if ids == self.chosen => BTreeSet::new(),
            () => ids,
        };
        self.choose(next, cx);
    }

    /// Idle agents have no transcript here yet; slots and answers need it.
    fn know(&mut self, cx: &mut Context<Self>) {
        let ids: Vec<Id> = self.chosen.iter().cloned().collect();
        self.state.update(cx, |state, cx| ids.into_iter().for_each(|id| state.watch(id, cx)));
    }

    fn switch(&mut self, mode: Mode, window: &mut Window, cx: &mut Context<Self>) {
        if self.mode == mode {
            return;
        }
        self.drafts[self.mode as usize] = self.message.read(cx).value().to_string();
        self.mode = mode;
        self.done = None;
        self.write(self.drafts[mode as usize].clone(), window, cx);
        self.tick(cx);
    }

    fn write(&mut self, text: String, window: &mut Window, cx: &mut Context<Self>) {
        let hint = match self.mode {
            Mode::Tell => "What should they know? {name}, {task} and {files} become each agent's own",
            Mode::Ask => "What do you want to know?",
            Mode::Decide => "What was decided? For example: Tokens live 15 minutes, not 60",
        };
        self.message.update(cx, |message, cx| {
            message.set_placeholder(hint, window, cx);
            message.set_value(text, window, cx);
            message.focus(window, cx);
        });
        cx.notify();
    }

    fn preset(&mut self, ix: usize, window: &mut Window, cx: &mut Context<Self>) {
        let preset = &PRESETS[ix];
        self.labels.update(cx, |labels, cx| labels.set_value(preset.columns.join(", "), window, cx));
        self.write(preset.question.to_owned(), window, cx);
    }

    fn insert(&mut self, slot: &'static str, window: &mut Window, cx: &mut Context<Self>) {
        self.message.update(cx, |message, cx| {
            message.insert(slot, window, cx);
            message.focus(window, cx);
        });
    }

    fn text(&self, cx: &App) -> String {
        self.message.read(cx).value().trim().to_owned()
    }

    fn can_send(&self, cx: &App) -> bool {
        !self.chosen.is_empty() && !self.text(cx).is_empty()
    }

    fn deliver(&self, seat: &Seat, text: String, cx: &mut Context<Self>) {
        self.state.update(cx, |state, cx| {
            state.watch(seat.id.clone(), cx);
            if seat.route == Route::Prompt {
                state.lab_prompt(&seat.id, text, cx);
            } else {
                state.steer(&seat.id, text, cx);
            }
        });
    }

    fn send(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.can_send(cx) {
            return;
        }
        let text = self.text(cx);
        let seats: Vec<Seat> = self.picked().into_iter().cloned().collect();
        let all: Vec<&Seat> = seats.iter().collect();
        let agents = draw::agents(seats.len());
        match self.mode {
            Mode::Tell => {
                for seat in &seats {
                    self.deliver(seat, fill(&text, seat), cx);
                }
                self.write(String::new(), window, cx);
                self.done = Some(format!("Sent to {agents}."));
            }
            Mode::Ask => {
                let call = RollCall::new(now(), &text, columns(&self.labels.read(cx).value()), &all);
                for seat in &seats {
                    self.put(seat, &call, cx);
                }
                self.memory.add_call(call);
                self.show(self.memory.calls.len().checked_sub(1), cx);
                self.done = Some(format!("Asked {agents}. Answers show up above."));
            }
            Mode::Decide => {
                let decision = Decision::new(&text, now(), &all);
                for seat in &seats {
                    self.deliver(seat, decision.message(), cx);
                }
                self.memory.decisions.push(decision);
                self.write(String::new(), window, cx);
                self.done = Some(format!("Recorded, and sent to {agents}."));
            }
        }
        self.save(cx);
        self.settle(cx);
        cx.notify();
    }

    fn put(&self, seat: &Seat, call: &RollCall, cx: &mut Context<Self>) {
        let state = self.state.read(cx);
        // The demo has a script for the busy sessions; everyone else gets its stock reply.
        let scripted =
            state.demo.is_some().then(|| demo::play(&state.store, &seat.id, &call.message(), &call.columns, now()));
        match scripted.flatten() {
            Some(beats) => self.state.update(cx, |state, cx| state.play(beats, cx)),
            None => self.deliver(seat, call.message(), cx),
        }
    }

    /// Tells the rest of the working agents a decision they missed.
    fn tell_rest(&mut self, ix: usize, cx: &mut Context<Self>) {
        let Some(decision) = self.memory.decisions.get(ix) else { return };
        let rest: Vec<Seat> = decision.untold(&self.seats).into_iter().cloned().collect();
        let text = decision.message();
        for seat in &rest {
            self.memory.decisions[ix].tell(seat, now());
            self.deliver(seat, text.clone(), cx);
        }
        self.save(cx);
        cx.notify();
    }

    fn edit_decision(&mut self, ix: usize, edit: impl FnOnce(&mut Decision), cx: &mut Context<Self>) {
        if let Some(decision) = self.memory.decisions.get_mut(ix) {
            edit(decision);
            self.save(cx);
            self.settle(cx);
            cx.notify();
        }
    }

    fn name(&self, id: &Id) -> String {
        let seat = self.seats.iter().find(|seat| seat.id == *id).map(|seat| seat.name.clone());
        seat.or_else(|| self.call()?.of(id).map(|asked| asked.name.clone())).unwrap_or_else(|| "An agent".into())
    }

    /// Turns a finding into a message to the agents in it, for the user to read first.
    fn settle_finding(&mut self, finding: &Finding, window: &mut Window, cx: &mut Context<Self>) {
        let text = match finding {
            Finding::SameFile { file, agents } => {
                let names: Vec<String> = agents.iter().map(|id| self.name(id)).collect();
                let (first, rest) =
                    names.split_first().map(|(first, rest)| (first.clone(), rest.join(", "))).unwrap_or_default();
                format!(
                    "{first} and {rest} both plan to change {file} next. {first} goes first. {rest}: leave that file alone until it is done."
                )
            }
            Finding::Waits { waits, on, .. } => {
                let (waits, on) = (self.name(waits), self.name(on));
                format!(
                    "{waits} waits on {on}. {on}: finish that part first and say when it is done. {waits}: do something else until then."
                )
            }
            Finding::Deadlock { a, b } => {
                let (a, b) = (self.name(a), self.name(b));
                format!(
                    "{a} and {b} wait on each other. {a} goes first with the simplest version that works. {b}: build on that."
                )
            }
        };
        let agents = finding.agents();
        self.switch(Mode::Tell, window, cx);
        self.write(text, window, cx);
        self.choose(agents, cx);
    }

    fn look(&self, id: &Id, cx: &mut Context<Self>) {
        let id = id.clone();
        self.state.update(cx, |state, cx| state.open(id, cx));
    }

    fn key(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let keys = event.keystroke.modifiers;
        let command = keys.control || keys.platform;
        match event.keystroke.key.as_str() {
            "enter" if command => self.send(window, cx),
            "a" if command => self.choose(self.seats.iter().map(|seat| seat.id.clone()).collect::<Vec<_>>(), cx),
            _ if command || keys.alt => return,
            "left" => self.step(-1, cx),
            "right" => self.step(1, cx),
            "up" => self.jump(false, cx),
            "down" => self.jump(true, cx),
            "space" => {
                if let Some(id) = self.cursor.clone() {
                    self.toggle(&id, cx);
                }
            }
            "enter" => self.message.update(cx, |message, cx| message.focus(window, cx)),
            "escape" if !self.chosen.is_empty() => self.choose([], cx),
            _ => return,
        }
        cx.stop_propagation();
    }

    fn step(&mut self, by: isize, cx: &mut Context<Self>) {
        let most = self.seats.len().min(MOST);
        if most == 0 {
            return;
        }
        let at = self.cursor.as_ref().and_then(|id| self.seats.iter().position(|seat| seat.id == *id));
        let next = at.map_or(0, |at| at.saturating_add_signed(by).min(most - 1));
        self.go(self.seats[next].id.clone(), cx);
    }

    /// The nearest seat in the row above or below.
    fn jump(&mut self, down: bool, cx: &mut Context<Self>) {
        let next = {
            let places = self.places.borrow();
            let Some(from) = self.cursor.as_ref().and_then(|id| places.get(id)) else { return self.step(0, cx) };
            let ahead = |place: &Bounds<Pixels>| {
                let gap = if down { place.top() - from.bottom() } else { from.top() - place.bottom() };
                (gap >= px(0.)).then_some(gap)
            };
            let score = |place: &Bounds<Pixels>| Some(ahead(place)? * 4. + (place.left() - from.left()).abs());
            let seats = self.seats.iter().filter_map(|seat| Some((score(places.get(&seat.id)?)?, seat.id.clone())));
            seats.min_by(|a, b| a.0.partial_cmp(&b.0).unwrap_or(std::cmp::Ordering::Equal)).map(|(_, id)| id)
        };
        if let Some(id) = next {
            self.go(id, cx);
        }
    }

    fn go(&mut self, id: Id, cx: &mut Context<Self>) {
        if let Some(place) = self.places.borrow().get(&id) {
            let view = self.scroll.bounds();
            let up = view.top() - place.top() + px(8.);
            let down = place.bottom() - view.bottom() + px(8.);
            let by = if up > px(0.) { up } else { -down.max(px(0.)) };
            let offset = self.scroll.offset();
            let lowest = -self.scroll.max_offset().y;
            self.scroll.set_offset(point(offset.x, (offset.y + by).min(px(0.)).max(lowest)));
        }
        self.cursor = Some(id);
        cx.notify();
    }
}
