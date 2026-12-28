//! A patch bay: the user wires one agent to another, and what the first does tells the second.

mod editor;

use std::cell::Cell;
use std::collections::HashMap;
use std::rc::Rc;
use std::time::{Duration, Instant};

use banyan_client::lab::wires::board::{self, Board};
use banyan_client::lab::wires::{Book, Delivery, Eye, Target, When, folder, name, tokens};
use banyan_client::{Change, Id, Millis, Outcome, RunState, Store};
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::input::{InputEvent, InputState, TextareaState};
use gpui_kit::component::menu::{DropdownMenu, PopupMenuItem};
use gpui_kit::component::{Icon, IconName, Selectable, Sizable, StyledExt, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{
    AnyElement, App, Bounds, ClickEvent, Context, CursorStyle, Div, Entity, FocusHandle, Hsla, KeyDownEvent,
    MouseButton, MouseMoveEvent, Pixels, Point, SharedString, Stateful, Subscription, Task, WeakEntity, Window, canvas,
    div, fill, point, px, relative, size,
};

use super::{Badge, Feature, Lab, Nudge, Running, Tone};
use crate::settings::Settings;
use crate::state::{AppState, Connection, Signal, now};
use crate::theme::Palette;
use crate::words;

pub const FEATURE: Feature = Feature {
    id: "wires",
    name: "Wires",
    about: "Connect agents on a patch bay: when one finishes, fails or changes a file, another one is told.",
    icon: "waypoints",
    key: "alt-e",
    start,
};

const DAY: Millis = 86_400_000.0;
/// Older sessions the board can show on request.
const OLDER: usize = 30;
const PULSE: Duration = Duration::from_millis(900);
const SAVE_AFTER: Duration = Duration::from_millis(400);

fn start(state: Entity<AppState>, lab: WeakEntity<Lab>, window: &mut Window, cx: &mut App) -> Running {
    let view = cx.new(|cx| Wires::new(state, lab, window, cx));
    super::focus_with(FEATURE.id, view.read(cx).focus.clone(), cx);
    Running::new(view, |wires, _| {
        let count = wires.book.held().count();
        (count > 0).then_some(Badge { count, tone: Tone::Warn })
    })
}

/// What one module of the board stands for.
#[derive(Clone, Debug, PartialEq)]
enum Slot {
    Session(Id),
    New(String),
}

struct Rack {
    name: SharedString,
    about: SharedString,
}

struct Cable {
    wire: u64,
    path: Vec<board::Point>,
}

/// A message on its way along a wire, from one share of the cable to another.
struct Pulse {
    wire: u64,
    since: Instant,
    from: f32,
    to: f32,
}

struct Drag {
    from: usize,
    at: board::Point,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Template {
    Reviewer,
    PingPong,
    Baton,
    Others,
}

impl Template {
    const ALL: [Self; 4] = [Self::Reviewer, Self::PingPong, Self::Baton, Self::Others];

    fn words(self) -> (&'static str, &'static str, &'static str, &'static str) {
        match self {
            Self::Reviewer => (
                "Reviewer at the end",
                "When all are done, a new session reviews the work.",
                "clipboard-check",
                "Pick the agents to wait for.",
            ),
            Self::PingPong => (
                "Ping-pong",
                "A writer and a critic answer each other for 3 rounds.",
                "arrow-right-left",
                "Pick the writer, then the critic.",
            ),
            Self::Baton => (
                "Baton",
                "One after another: each starts when the last is done.",
                "arrow-right",
                "Pick the agents in order.",
            ),
            Self::Others => (
                "Tell the others",
                "One finishes, and the agents beside it hear what changed.",
                "users",
                "Pick the agent the others should hear from.",
            ),
        }
    }

    /// How many agents it needs, at least and at most.
    fn range(self) -> (usize, usize) {
        match self {
            Self::Reviewer => (1, 12),
            Self::PingPong => (2, 2),
            Self::Baton => (2, 12),
            Self::Others => (1, 1),
        }
    }
}

pub struct Wires {
    state: Entity<AppState>,
    lab: WeakEntity<Lab>,
    focus: FocusHandle,
    book: Book,
    eye: Eye,
    slots: Vec<Slot>,
    racks: Vec<Rack>,
    board: Board,
    cables: Vec<Cable>,
    /// Each wire's marker, as a share of its first cable.
    markers: HashMap<u64, f32>,
    bounds: Rc<Cell<Bounds<Pixels>>>,
    width: f32,
    /// The board no longer fits the sessions or the wires.
    stale: bool,
    older: bool,
    cursor: usize,
    drag: Option<Drag>,
    /// The source picked with the keyboard.
    source: Option<usize>,
    over: Option<u64>,
    selected: Option<u64>,
    picking: Option<(Template, Vec<Id>)>,
    pulses: Vec<Pulse>,
    problem: Option<SharedString>,
    message: Entity<TextareaState>,
    detail: Entity<InputState>,
    /// The selected wire's message as it would go out now, and its size.
    preview: (SharedString, usize),
    nudged: HashMap<u64, String>,
    save: Option<Task<()>>,
    _subscriptions: Vec<Subscription>,
}

impl Wires {
    fn new(state: Entity<AppState>, lab: WeakEntity<Lab>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let message = cx.new(|cx| TextareaState::new(window, cx));
        let detail = cx.new(|cx| InputState::new(window, cx));
        let subscriptions = vec![
            cx.subscribe(&state, |this, _, signal, cx| this.hear(signal, cx)),
            cx.subscribe(&message, |this, _, event, cx| {
                if matches!(event, InputEvent::Change) {
                    this.typed_message(cx);
                }
            }),
            cx.subscribe(&detail, |this, _, event, cx| {
                if matches!(event, InputEvent::Change) {
                    this.typed_detail(cx);
                }
            }),
        ];
        let mut this = Self {
            eye: Eye::new(&state.read(cx).store, now()),
            state,
            lab,
            focus: cx.focus_handle(),
            book: Book::default(),
            slots: Vec::new(),
            racks: Vec::new(),
            board: Board::default(),
            cables: Vec::new(),
            markers: HashMap::new(),
            bounds: Rc::default(),
            width: 0.0,
            stale: true,
            older: false,
            cursor: 0,
            drag: None,
            source: None,
            over: None,
            selected: None,
            picking: None,
            pulses: Vec::new(),
            problem: None,
            message,
            detail,
            preview: Default::default(),
            nudged: HashMap::new(),
            save: None,
            _subscriptions: subscriptions,
        };
        this.load(cx);
        this
    }

    fn file(&self, cx: &App) -> Option<std::path::PathBuf> {
        super::file(if self.state.read(cx).demo.is_some() { "wires-demo" } else { "wires" })
    }

    fn load(&mut self, cx: &mut Context<Self>) {
        let Some(path) = self.file(cx) else { return };
        let read = cx.background_executor().spawn(async move { std::fs::read_to_string(path) });
        cx.spawn(async move |this, cx| {
            let Ok(text) = read.await else { return };
            this.update(cx, |this, cx| {
                match serde_json::from_str::<Book>(&text) {
                    Ok(book) if this.book.wires.is_empty() => this.book = book,
                    Ok(_) => {}
                    Err(error) => {
                        this.problem = Some(format!("The saved wires could not be read: {error}").into());
                    }
                }
                let held: Vec<u64> = this.book.held().map(|(wire, _)| wire.id).collect();
                held.into_iter().for_each(|id| this.nudge(id, cx));
                this.find_sessions(cx);
                this.changed(cx);
            })
            .ok();
        })
        .detach();
    }

    /// Wires may name subagents the session list leaves out, and need the transcripts of both ends.
    fn find_sessions(&mut self, cx: &mut Context<Self>) {
        let missing = self.book.missing(&self.state.read(cx).store);
        let ends: Vec<Id> = self.book.wires.iter().flat_map(|wire| wire.sources.clone()).collect();
        self.state.update(cx, |state, cx| {
            for id in ends.into_iter().filter(|id| state.store.session(id).is_some()).collect::<Vec<_>>() {
                state.watch(id, cx);
            }
            let Some(api) = state.api.clone() else { return };
            for id in missing {
                let request = api.session(&id);
                cx.spawn(async move |state, cx| {
                    // A session that is gone is normal here: its wire goes a week later.
                    let Ok(info) = request.await else { return };
                    state
                        .update(cx, |state, cx| {
                            let change = state.store.put_session(info);
                            state.watch(id, cx);
                            cx.emit(Signal::Store(change));
                        })
                        .ok();
                })
                .detach();
            }
        });
    }

    fn save(&mut self, cx: &mut Context<Self>) {
        let Some(path) = self.file(cx) else { return };
        self.save = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(SAVE_AFTER).await;
            let Ok(text) = this.update(cx, |this, _| serde_json::to_string_pretty(&this.book)) else { return };
            let write = cx.background_executor().spawn(async move {
                path.parent().map_or(Ok(()), std::fs::create_dir_all)?;
                std::fs::write(&path, text.map_err(std::io::Error::other)?)
            });
            if let Err(error) = write.await {
                this.update(cx, |this, cx| {
                    this.problem = Some(format!("The wires could not be saved: {error}").into());
                    cx.notify();
                })
                .ok();
            }
        }));
    }

    /// After any change to the wires.
    fn changed(&mut self, cx: &mut Context<Self>) {
        self.book.guard(&self.state.read(cx).store);
        self.stale = true;
        self.look_ahead(cx);
        self.save(cx);
        cx.notify();
    }

    fn look_ahead(&mut self, cx: &App) {
        let store = &self.state.read(cx).store;
        let text = self.selected.and_then(|id| self.book.wire(id)).map(|wire| match &wire.held {
            Some(held) => held.text.clone(),
            None => wire.preview(store),
        });
        let text = text.unwrap_or_default();
        self.preview = (text.clone().into(), tokens(&text));
    }

    fn hear(&mut self, signal: &Signal, cx: &mut Context<Self>) {
        let at = now();
        let ids: Vec<Id> = match signal {
            Signal::Connection if self.state.read(cx).connection == Connection::Live => {
                self.find_sessions(cx);
                return;
            }
            Signal::Store(Change::Sessions) => {
                self.stale = true;
                self.book.tidy(&self.state.read(cx).store, at);
                self.state.read(cx).store.sessions.keys().cloned().collect()
            }
            Signal::Store(Change::Session(id)) => {
                self.stale = true;
                vec![id.clone()]
            }
            Signal::Store(Change::Transcript(id) | Change::Inbox(id) | Change::Message { session: id, .. }) => {
                vec![id.clone()]
            }
            Signal::Store(Change::Permissions | Change::Forms) => {
                self.stale = true;
                Vec::new()
            }
            _ => return,
        };
        let store = &self.state.read(cx).store;
        let mut news = self.eye.asks(store, at);
        for id in &ids {
            news.extend(self.eye.look(store, id));
        }
        let out = self.book.feed(&news, store, at);
        let arrived = if self.book.held().next().is_some() { self.book.confirm(store, at) } else { Vec::new() };
        let shown = self.selected.and_then(|id| self.book.wire(id));
        if shown.is_some_and(|wire| wire.sources.iter().any(|id| ids.contains(id))) {
            self.look_ahead(cx);
            cx.notify();
        }
        for id in &arrived {
            self.withdraw(*id, cx);
            self.pulse(*id, true, cx);
        }
        for delivery in &out {
            if delivery.held {
                self.pulse(delivery.wire, false, cx);
                self.nudge(delivery.wire, cx);
            } else {
                self.send(delivery, cx);
            }
        }
        if !out.is_empty() || !arrived.is_empty() {
            self.changed(cx);
        }
        if self.stale {
            cx.notify();
        }
    }

    /// Lights the way of a message: up to the marker while it waits there, then on to the target.
    fn pulse(&mut self, wire: u64, waited: bool, cx: &mut Context<Self>) {
        if !Settings::get(cx).effects.motion {
            return;
        }
        let held = self.book.wire(wire).is_some_and(|wire| wire.held.is_some());
        let marker = self.markers.get(&wire).copied().unwrap_or(0.5);
        let from = if waited { marker } else { 0.0 };
        self.pulses.push(Pulse { wire, since: Instant::now(), from, to: if held { marker } else { 1.0 } });
        cx.notify();
    }

    fn nudge(&mut self, id: u64, cx: &mut Context<Self>) {
        let store = &self.state.read(cx).store;
        let Some((wire, held)) = self.book.wire(id).and_then(|wire| Some((wire, wire.held.as_ref()?))) else { return };
        let key = format!("wires:{id}:{}", held.at);
        let (session, text, steer) = match &wire.target {
            Target::Session { id } => (
                id.clone(),
                format!("{} A message for {} is ready.", held.why, name(store, id)),
                Some(held.text.clone().into()),
            ),
            Target::New { directory, .. } => (
                wire.sources[0].clone(),
                format!("{} Send its message from Wires to start a session in {}.", held.why, folder(directory)),
                None,
            ),
        };
        let nudge =
            Nudge { key: key.clone(), feature: FEATURE.id, tone: Tone::Info, text: text.into(), session, steer };
        self.withdraw(id, cx);
        self.nudged.insert(id, key);
        let lab = self.lab.clone();
        cx.defer(move |cx| {
            lab.update(cx, |lab, cx| lab.offer(nudge, cx)).ok();
        });
    }

    fn withdraw(&mut self, id: u64, cx: &mut Context<Self>) {
        let Some(key) = self.nudged.remove(&id) else { return };
        let lab = self.lab.clone();
        cx.defer(move |cx| {
            lab.update(cx, |lab, cx| lab.withdraw(&key, cx)).ok();
        });
    }

    fn send(&mut self, delivery: &Delivery, cx: &mut Context<Self>) {
        let (wire, text) = (delivery.wire, delivery.text.clone());
        match delivery.to.clone() {
            Target::Session { id } => self.state.update(cx, |state, cx| state.lab_prompt(&id, text, cx)),
            Target::New { directory, model } => {
                let this = cx.weak_entity();
                self.state.update(cx, |state, cx| {
                    state.lab_start(directory, model, text, cx, move |_, id, cx| {
                        this.update(cx, |this, cx| {
                            this.book.started(wire, id);
                            this.stale = true;
                            this.save(cx);
                            cx.notify();
                        })
                        .ok();
                    });
                });
            }
        }
    }

    /// Why a wire's message cannot go out here, if so.
    fn blocked(&self, id: u64, cx: &App) -> Option<&'static str> {
        let new = matches!(self.book.wire(id)?.target, Target::New { .. });
        (new && self.state.read(cx).demo.is_some()).then_some("The demo cannot start new sessions.")
    }

    /// Sends what waits on a wire, or its message as it stands when nothing does.
    fn send_wire(&mut self, id: u64, cx: &mut Context<Self>) {
        if let Some(reason) = self.blocked(id, cx) {
            self.problem = Some(reason.into());
            return cx.notify();
        }
        let store = &self.state.read(cx).store;
        let waited = self.book.wire(id).is_some_and(|wire| wire.held.is_some());
        let delivery = if waited { self.book.release(id, store, now()) } else { self.book.send_now(id, store, now()) };
        let Some(delivery) = delivery else { return };
        self.withdraw(id, cx);
        self.pulse(id, waited, cx);
        self.send(&delivery, cx);
        self.changed(cx);
    }

    fn discard(&mut self, id: u64, cx: &mut Context<Self>) {
        self.book.discard(id, &self.state.read(cx).store, now());
        self.withdraw(id, cx);
        self.changed(cx);
    }

    fn remove(&mut self, id: u64, window: &mut Window, cx: &mut Context<Self>) {
        self.withdraw(id, cx);
        self.book.remove(id);
        self.select(None, window, cx);
        self.changed(cx);
    }

    fn select(&mut self, id: Option<u64>, window: &mut Window, cx: &mut Context<Self>) {
        self.selected = id;
        self.problem = None;
        if let Some(wire) = id.and_then(|id| self.book.wire(id)) {
            let (message, detail) = (wire.message.clone(), wire.when.detail().unwrap_or_default().to_owned());
            let sources = wire.sources.clone();
            self.message.update(cx, |input, cx| input.set_value(message, window, cx));
            self.detail.update(cx, |input, cx| input.set_value(detail, window, cx));
            self.state.update(cx, |state, cx| sources.into_iter().for_each(|id| state.watch(id, cx)));
        }
        self.look_ahead(cx);
        cx.notify();
    }

    fn connect(&mut self, from: usize, to: usize, window: &mut Window, cx: &mut Context<Self>) {
        (self.source, self.drag) = (None, None);
        let (Some(Slot::Session(source)), Some(target)) = (self.slots.get(from).cloned(), self.slots.get(to)) else {
            return cx.notify();
        };
        let target = match target.clone() {
            Slot::Session(id) => Target::Session { id },
            Slot::New(directory) => Target::New { directory, model: None },
        };
        match self.book.draw(&self.state.read(cx).store, source, target, now()) {
            Ok(id) => {
                self.changed(cx);
                self.select(Some(id), window, cx);
            }
            Err(reason) => {
                self.problem = Some(reason.into());
                cx.notify();
            }
        }
    }

    fn begin(&mut self, template: Template, cx: &mut Context<Self>) {
        let state = self.state.read(cx);
        let picked = match (template, &state.active) {
            // The agents of the open session are the likely ones to wait for.
            (Template::Reviewer, Some(open)) => {
                let agents = state.store.children(open);
                agents.iter().filter(|agent| agent.run.is_live()).map(|agent| agent.info.id.clone()).collect()
            }
            _ => Vec::new(),
        };
        self.picking = Some((template, picked));
        (self.source, self.problem) = (None, None);
        cx.notify();
    }

    fn pick(&mut self, id: Id, cx: &mut Context<Self>) {
        let Some((template, picked)) = &mut self.picking else { return };
        match picked.iter().position(|known| *known == id) {
            Some(ix) => drop(picked.remove(ix)),
            None => {
                if picked.len() == template.range().1 {
                    picked.pop();
                }
                picked.push(id);
            }
        }
        cx.notify();
    }

    fn make(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some((template, picked)) = self.picking.clone() else { return };
        if picked.len() < template.range().0 {
            return;
        }
        let (store, at) = (&self.state.read(cx).store, now());
        let made = match template {
            Template::Reviewer => {
                let home = store.root_of(&picked[0]).map(|root| root.info.location.directory.clone());
                self.book.reviewer(store, picked, home.unwrap_or_default(), at)
            }
            Template::PingPong => self.book.ping_pong(store, picked[0].clone(), picked[1].clone(), at),
            Template::Baton => self.book.baton(store, &picked, at),
            Template::Others => self.book.tell_others(store, &picked[0], at),
        };
        self.picking = None;
        match made {
            Ok(ids) => {
                self.changed(cx);
                self.select(ids.first().copied(), window, cx);
            }
            Err(reason) => {
                self.problem = Some(reason.into());
                cx.notify();
            }
        }
    }

    /// Chooses the modules and runs the cables.
    fn arrange(&mut self, cx: &App) {
        self.stale = false;
        let state = self.state.read(cx);
        let (store, at) = (&state.store, now());
        let wired: Vec<&Id> =
            self.book.wires.iter().flat_map(|wire| wire.sources.iter().chain(wire.target.session())).collect();
        let fresh = |id: &Id, age: Millis| {
            let Some(session) = store.session(id) else { return false };
            session.run.is_live() || waits(store, id) || wired.contains(&id) || at - session.info.time.updated < age
        };
        let mut roots = store.roots();
        let mut older = 0;
        roots.retain(|root| {
            let id = &root.info.id;
            let keep = fresh(id, DAY) || store.children(id).iter().any(|agent| fresh(&agent.info.id, 0.0));
            older += usize::from(!keep);
            keep || (self.older && older <= OLDER)
        });
        // The order must not jump whenever an agent writes something.
        roots.sort_by(|a, b| b.info.time.created.total_cmp(&a.info.time.created));
        let mut projects: Vec<(String, String, String)> = Vec::new();
        for root in &roots {
            if !projects.iter().any(|(id, ..)| *id == root.info.project) {
                let known = store.projects.iter().find(|project| project.id == root.info.project);
                let home = known.map_or(&root.info.location.directory, |project| &project.canonical).clone();
                let label = known.map_or_else(|| folder(&home).to_owned(), |project| project.label().to_owned());
                projects.push((root.info.project.clone(), label, home));
            }
        }
        projects.sort_by(|a, b| a.1.cmp(&b.1));
        self.slots.clear();
        self.racks.clear();
        let mut counts = Vec::new();
        for (project, label, home) in projects {
            let start = self.slots.len();
            for root in roots.iter().filter(|root| root.info.project == project) {
                self.slots.push(Slot::Session(root.info.id.clone()));
                let agents = store.children(&root.info.id);
                let agents = agents.iter().filter(|agent| self.older || fresh(&agent.info.id, DAY / 12.0));
                self.slots.extend(agents.map(|agent| Slot::Session(agent.info.id.clone())));
            }
            let sessions = &self.slots[start..];
            let live = sessions
                .iter()
                .filter(|slot| {
                    matches!(slot, Slot::Session(id) if store.session(id).is_some_and(|known| known.run.is_live()))
                })
                .count();
            let about = format!("{} agents, {live} working", sessions.len());
            self.racks.push(Rack { name: label.into(), about: about.into() });
            self.slots.push(Slot::New(home));
            counts.push(self.slots.len() - start);
        }
        self.cursor = self.cursor.min(self.slots.len().saturating_sub(1));
        self.board = Board::lay(&counts, self.width.max(240.0));
        let seat = |slot: &Slot| self.slots.iter().position(|known| known == slot);
        let mut plans = Vec::new();
        for wire in &self.book.wires {
            let end = match &wire.target {
                Target::Session { id } => seat(&Slot::Session(id.clone())),
                Target::New { directory, .. } => seat(&Slot::New(directory.clone())),
            };
            let Some(end) = end else { continue };
            let starts = wire.sources.iter().filter_map(|id| seat(&Slot::Session(id.clone())));
            plans.extend(starts.map(|start| (wire.id, start, end)));
        }
        let paths = self.board.route(&plans);
        self.cables = plans.iter().zip(paths).map(|((wire, ..), path)| Cable { wire: *wire, path }).collect();
        let mut firsts: Vec<(u64, Vec<board::Point>)> = Vec::new();
        for cable in &self.cables {
            if !firsts.iter().any(|(wire, _)| *wire == cable.wire) {
                firsts.push((cable.wire, cable.path.clone()));
            }
        }
        let (ids, paths): (Vec<u64>, Vec<_>) = firsts.into_iter().unzip();
        self.markers = ids.into_iter().zip(board::markers(&paths, 26.0)).collect();
    }

    fn local(&self, at: Point<Pixels>) -> board::Point {
        let origin = self.bounds.get().origin;
        (f32::from(at.x - origin.x), f32::from(at.y - origin.y))
    }

    fn cable_at(&self, at: board::Point) -> Option<u64> {
        let near = self.cables.iter().map(|cable| (board::distance(&cable.path, at), cable.wire));
        near.filter(|(far, _)| *far < 7.0).min_by(|a, b| a.0.total_cmp(&b.0)).map(|(_, wire)| wire)
    }

    fn module_at(&self, at: board::Point) -> Option<usize> {
        self.board.modules.iter().position(|module| module.holds(at))
    }

    fn mouse_move(&mut self, event: &MouseMoveEvent, _: &mut Window, cx: &mut Context<Self>) {
        let at = self.local(event.position);
        if let Some(drag) = &mut self.drag {
            if event.pressed_button != Some(MouseButton::Left) {
                self.drag = None;
            } else {
                drag.at = at;
            }
            return cx.notify();
        }
        let over = self.module_at(at).is_none().then(|| self.cable_at(at)).flatten();
        if self.over != over {
            self.over = over;
            cx.notify();
        }
    }

    fn drop_wire(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(drag) = self.drag.take() else { return };
        match self.module_at(drag.at) {
            Some(to) if to != drag.from => self.connect(drag.from, to, window, cx),
            _ => cx.notify(),
        }
    }

    fn click_module(&mut self, ix: usize, event: &ClickEvent, window: &mut Window, cx: &mut Context<Self>) {
        self.focus.focus(window, cx);
        self.cursor = ix;
        let slot = self.slots.get(ix).cloned();
        if let (Some(_), Some(Slot::Session(id))) = (&self.picking, &slot) {
            return self.pick(id.clone(), cx);
        }
        if let Some(from) = self.source {
            return self.connect(from, ix, window, cx);
        }
        if let (true, Some(Slot::Session(id))) = (event.click_count() > 1, slot) {
            self.state.update(cx, |state, cx| state.open(id, cx));
        }
        cx.notify();
    }

    fn key(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        // Keys typed into a field of the panel belong to the field.
        if !self.focus.is_focused(window) || event.keystroke.modifiers.modified() {
            return;
        }
        let step = |this: &mut Self, right: i32, down: i32| this.cursor = this.board.step(this.cursor, right, down);
        match event.keystroke.key.as_str() {
            "left" => step(self, -1, 0),
            "right" => step(self, 1, 0),
            "up" => step(self, 0, -1),
            "down" => step(self, 0, 1),
            "space" => {
                if let (Some(_), Some(Slot::Session(id))) = (&self.picking, self.slots.get(self.cursor).cloned()) {
                    self.pick(id, cx);
                }
            }
            "w" | "enter" if self.source.is_some() => {
                let from = self.source.unwrap_or_default();
                return self.connect(from, self.cursor, window, cx);
            }
            "enter" if self.picking.is_some() => return self.make(window, cx),
            "w" if matches!(self.slots.get(self.cursor), Some(Slot::Session(_))) => {
                self.source = Some(self.cursor);
                self.picking = None;
            }
            "n" if !self.book.wires.is_empty() => {
                let known = self.book.wires.iter().position(|wire| Some(wire.id) == self.selected);
                let next = known.map_or(0, |ix| (ix + 1) % self.book.wires.len());
                let id = self.book.wires[next].id;
                return self.select(Some(id), window, cx);
            }
            "s" => {
                if let Some(id) = self.selected.filter(|id| self.book.wire(*id).is_some_and(|w| w.held.is_some())) {
                    return self.send_wire(id, cx);
                }
            }
            "delete" | "backspace" => {
                if let Some(id) = self.selected {
                    return self.remove(id, window, cx);
                }
            }
            "escape" if self.source.is_some() || self.picking.is_some() || self.drag.is_some() => {
                (self.source, self.picking, self.drag) = (None, None, None);
            }
            "escape" if self.selected.is_some() => return self.select(None, window, cx),
            _ => return,
        }
        cx.stop_propagation();
        cx.notify();
    }

    fn tint(&self, id: u64, p: Palette) -> Hsla {
        let Some(wire) = self.book.wire(id) else { return p.faint };
        if wire.held.is_some() {
            return p.amber;
        }
        if wire.paused || wire.spent() {
            return p.line_strong;
        }
        if wire.itself { p.lime } else { p.muted }
    }

    fn header(&self, p: Palette, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let view = cx.entity().downgrade();
        let templates = Button::new("wire-templates")
            .small()
            .label("Templates")
            .dropdown_caret(true)
            .tooltip("Common ways to connect agents")
            .dropdown_menu(move |menu, _, _| {
                Template::ALL.into_iter().fold(menu, |menu, template| {
                    let view = view.clone();
                    let (label, _, icon, _) = template.words();
                    let icon = Icon::empty().path(format!("icons/{icon}.svg"));
                    menu.item(PopupMenuItem::new(label).icon(icon).on_click(move |_, _, cx| {
                        view.update(cx, |this, cx| this.begin(template, cx)).ok();
                    }))
                })
            });
        h_flex()
            .flex_none()
            .px_4()
            .py_2()
            .gap_2()
            .border_b_1()
            .border_color(p.line)
            .child(
                v_flex().flex_1().min_w_0().child(div().text_sm().font_semibold().child("Wires")).child(
                    div()
                        .text_xs()
                        .text_color(p.muted)
                        .truncate()
                        .child("Tell one agent what another did. Works while this app is open."),
                ),
            )
            .child(
                Button::new("wire-older")
                    .small()
                    .ghost()
                    .icon(Icon::empty().path("icons/archive.svg"))
                    .selected(self.older)
                    .tooltip(if self.older { "Hide older sessions" } else { "Show older sessions" })
                    .on_click(cx.listener(|this, _, _, cx| {
                        (this.older, this.stale) = (!this.older, true);
                        cx.notify();
                    })),
            )
            .child(templates)
    }

    /// What the board waits for: the rest of a template, a target, or for a problem to be read.
    fn banner(&self, p: Palette, cx: &mut Context<Self>) -> Option<Div> {
        let bar = |tint: Hsla, text: SharedString| {
            h_flex()
                .flex_none()
                .px_4()
                .py_2()
                .gap_2()
                .border_b_1()
                .border_color(p.line)
                .bg(p.lifted)
                .child(div().w(px(3.)).h(px(18.)).flex_none().rounded_full().bg(tint))
                .child(div().flex_1().min_w_0().text_sm().child(text))
        };
        let cancel = |id: &'static str, label: &'static str| Button::new(id).small().ghost().label(label);
        if let Some((template, picked)) = &self.picking {
            let (label, _, _, hint) = template.words();
            let ready = picked.len() >= template.range().0;
            return Some(
                bar(p.lime, format!("{label}. {hint}").into())
                    .child(
                        Button::new("wire-make")
                            .small()
                            .primary()
                            .label("Connect")
                            .disabled(!ready)
                            .on_click(cx.listener(|this, _, window, cx| this.make(window, cx))),
                    )
                    .child(cancel("wire-cancel", "Cancel").on_click(cx.listener(|this, _, _, cx| {
                        this.picking = None;
                        cx.notify();
                    }))),
            );
        }
        if let Some(from) = self.source {
            let from = match self.slots.get(from) {
                Some(Slot::Session(id)) => name(&self.state.read(cx).store, id),
                _ => return None,
            };
            let text = format!("Who should hear from {from}? Pick an agent and press Enter.");
            return Some(bar(p.lime, text.into()).child(cancel("wire-cancel", "Cancel").on_click(cx.listener(
                |this, _, _, cx| {
                    this.source = None;
                    cx.notify();
                },
            ))));
        }
        let problem = self.problem.clone()?;
        Some(bar(p.coral, problem).child(cancel("wire-problem", "Close").on_click(cx.listener(|this, _, _, cx| {
            this.problem = None;
            cx.notify();
        }))))
    }

    fn module(&self, ix: usize, p: Palette, cx: &mut Context<Self>) -> Stateful<Div> {
        let rect = self.board.modules[ix];
        let slot = &self.slots[ix];
        let store = &self.state.read(cx).store;
        let target = self.drag.as_ref().is_some_and(|drag| drag.from != ix && rect.holds(drag.at));
        let at_cursor = self.cursor == ix;
        let picked = match (&self.picking, slot) {
            (Some((_, picked)), Slot::Session(id)) => picked.iter().position(|known| known == id),
            _ => None,
        };
        let wired = |end: board::Point, last: bool| {
            let mut ends = self.cables.iter().filter(|cable| {
                let at = if last { cable.path.last() } else { cable.path.first() };
                at.is_some_and(|at| (at.0 - end.0).abs() + (at.1 - end.1).abs() < 1.0)
            });
            ends.next().map(|cable| self.tint(cable.wire, p))
        };
        let (tint_in, tint_out) = (wired(rect.input(), true), wired(rect.output(), false));
        let edge = if target || picked.is_some() || self.source == Some(ix) {
            p.lime
        } else if at_cursor {
            p.muted
        } else {
            p.line_strong
        };
        let socket = |tint: Option<Hsla>| {
            div().size(px(12.)).rounded_full().border_2().border_color(tint.unwrap_or(p.faint)).bg(tint.unwrap_or(p.bg))
        };
        let key = match slot {
            Slot::Session(id) => id.to_string(),
            Slot::New(directory) => format!("new-{}", folder(directory)),
        };
        let (title, detail, color) = match slot {
            Slot::Session(id) => {
                let (word, color) = word(store, id, p);
                let agent = store.session(id).and_then(|session| session.info.agent.clone()).unwrap_or_default();
                let detail = if agent.is_empty() { word } else { format!("{word} · {agent}") };
                (name(store, id), detail, color)
            }
            Slot::New(_) => ("New session".to_owned(), "Starts with the message".to_owned(), p.line_strong),
        };
        let agent =
            matches!(slot, Slot::Session(id) if store.session(id).is_some_and(|known| known.info.parent.is_some()));
        let new = matches!(slot, Slot::New(_));
        let tip: SharedString = title.clone().into();
        div()
            .id(SharedString::from(format!("module-{key}")))
            .absolute()
            .left(px(rect.x))
            .top(px(rect.y))
            .w(px(rect.w))
            .h(px(rect.h))
            .rounded(px(7.))
            .border_1()
            .when(new, |module| module.border_dashed())
            .border_color(edge)
            .bg(if target || picked.is_some() { p.lifted } else { p.bg })
            .hover(|module| module.bg(p.lifted))
            .tooltip(move |window, cx| gpui_kit::component::tooltip::Tooltip::new(tip.clone()).build(window, cx))
            .on_click(cx.listener(move |this, event, window, cx| {
                cx.stop_propagation();
                this.click_module(ix, event, window, cx);
            }))
            .child(
                h_flex()
                    .size_full()
                    .pl(px(14.))
                    .pr(px(14.))
                    .gap_2()
                    .child(
                        v_flex()
                            .flex_1()
                            .min_w_0()
                            .gap(px(3.))
                            .child(
                                h_flex()
                                    .gap_1()
                                    .when(agent, |row| {
                                        let icon = Icon::empty().path("icons/corner-down-right.svg");
                                        row.child(icon.xsmall().text_color(p.faint).flex_none())
                                    })
                                    .when(new, |row| {
                                        row.child(Icon::new(IconName::Plus).xsmall().text_color(p.muted).flex_none())
                                    })
                                    .child(
                                        div()
                                            .flex_1()
                                            .min_w_0()
                                            .truncate()
                                            .text_sm()
                                            .when(new, |title| title.text_color(p.muted))
                                            .child(title),
                                    ),
                            )
                            .child(
                                h_flex()
                                    .gap(px(6.))
                                    .when(!new, |row| {
                                        row.child(div().size(px(7.)).flex_none().rounded_full().bg(color))
                                    })
                                    .child(
                                        div()
                                            .flex_1()
                                            .min_w_0()
                                            .truncate()
                                            .text_xs()
                                            .text_color(if new { p.faint } else { p.muted })
                                            .child(detail),
                                    ),
                            ),
                    )
                    .children(picked.map(|place| {
                        div()
                            .size(px(20.))
                            .flex_none()
                            .flex()
                            .items_center()
                            .justify_center()
                            .rounded_full()
                            .bg(p.lime)
                            .text_color(p.bg)
                            .text_xs()
                            .child((place + 1).to_string())
                    })),
            )
            .child(
                div()
                    .id(SharedString::from(format!("in-{key}")))
                    .absolute()
                    .left(px(-7.))
                    .top(px(rect.h / 2.0 - 7.))
                    .child(socket(tint_in)),
            )
            .when(!new, |module| {
                module.child(
                    div()
                        .id(SharedString::from(format!("out-{key}")))
                        .absolute()
                        .right(px(-13.))
                        .top(px(rect.h / 2.0 - 13.))
                        .size(px(26.))
                        .flex()
                        .items_center()
                        .justify_center()
                        .rounded_full()
                        .cursor(CursorStyle::Crosshair)
                        .hover(|socket| socket.bg(p.line_strong))
                        .tooltip(|window, cx| {
                            gpui_kit::component::tooltip::Tooltip::new(
                                "Drag to the agent that should hear from this one",
                            )
                            .build(window, cx)
                        })
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(move |this, event: &gpui_kit::MouseDownEvent, window, cx| {
                                cx.stop_propagation();
                                this.focus.focus(window, cx);
                                (this.cursor, this.picking, this.source) = (ix, None, None);
                                this.drag = Some(Drag { from: ix, at: this.local(event.position) });
                                cx.notify();
                            }),
                        )
                        .on_click(|_, _, cx| cx.stop_propagation())
                        .child(socket(tint_out)),
                )
            })
    }

    /// The knob on a cable: what the wire waits for, and whether a message waits on it.
    fn marker(&self, id: u64, p: Palette, cx: &mut Context<Self>) -> Option<Stateful<Div>> {
        let wire = self.book.wire(id)?;
        let path = &self.cables.iter().find(|cable| cable.wire == id)?.path;
        let at = board::along(path, *self.markers.get(&id)?);
        let tint = self.tint(id, p);
        let solid = wire.held.is_some() || wire.itself && !wire.spent() && !wire.paused;
        let icon = if wire.paused { "pause" } else { ICONS[wire.when.kind()] };
        let tip: SharedString = wire.sentence(&self.state.read(cx).store).into();
        Some(
            div()
                .id(SharedString::from(format!("wire-{id}")))
                .absolute()
                .left(px(at.0 - 11.))
                .top(px(at.1 - 11.))
                .size(px(22.))
                .flex()
                .items_center()
                .justify_center()
                .rounded_full()
                .border_2()
                .border_color(if self.selected == Some(id) { p.text } else { tint })
                .bg(if solid { tint } else { p.raised })
                .text_color(if solid { p.bg } else { p.text })
                .cursor_pointer()
                .hover(|marker| marker.border_color(p.text))
                .tooltip(move |window, cx| gpui_kit::component::tooltip::Tooltip::new(tip.clone()).build(window, cx))
                .on_click(cx.listener(move |this, _, window, cx| {
                    cx.stop_propagation();
                    this.focus.focus(window, cx);
                    this.select(Some(id), window, cx);
                }))
                .child(Icon::empty().path(format!("icons/{icon}.svg")).size(px(12.))),
        )
    }

    fn bay(&self, p: Palette, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let loose = self.drag.as_ref().map(|drag| {
            let out = self.board.modules[drag.from].output();
            let turn = out.0 + board::GUTTER / 2.0;
            vec![out, (turn, out.1), (turn, drag.at.1), drag.at]
        });
        let mut lines: Vec<(Vec<board::Point>, Hsla, f32)> = Vec::new();
        let strong = |id: u64| self.selected == Some(id) || self.over == Some(id);
        for pass in [false, true] {
            for cable in self.cables.iter().filter(|cable| strong(cable.wire) == pass) {
                lines.push((cable.path.clone(), self.tint(cable.wire, p), if pass { 4.0 } else { 2.5 }));
            }
        }
        lines.extend(loose.map(|path| (path, p.lime, 2.5)));
        let mut sparks = Vec::new();
        for pulse in &self.pulses {
            let t = (pulse.since.elapsed().as_secs_f32() / PULSE.as_secs_f32()).min(1.0);
            let share = pulse.from + (pulse.to - pulse.from) * (t * t * (3.0 - 2.0 * t));
            let paths = self.cables.iter().filter(|cable| cable.wire == pulse.wire);
            sparks.extend(paths.map(|cable| board::along(&cable.path, share)));
        }
        let (known, this) = (self.bounds.clone(), cx.entity());
        let cables = canvas(
            move |bounds, window, _| {
                if known.replace(bounds).size.width != bounds.size.width {
                    window.on_next_frame(move |_, cx| {
                        this.update(cx, |this, cx| {
                            (this.width, this.stale) = (f32::from(this.bounds.get().size.width), true);
                            cx.notify();
                        });
                    });
                }
            },
            move |bounds, (), window, _| {
                let mut block = |x: f32, y: f32, w: f32, h: f32, color: Hsla| {
                    let at = point(bounds.origin.x + px(x), bounds.origin.y + px(y));
                    window.paint_quad(fill(Bounds::new(at, size(px(w), px(h))), color));
                };
                for (path, color, width) in &lines {
                    // The rim keeps cables apart where they cross.
                    for (color, half) in [(p.raised, width / 2.0 + 2.0), (*color, width / 2.0)] {
                        for pair in path.windows(2) {
                            let (x, y) = (pair[0].0.min(pair[1].0) - half, pair[0].1.min(pair[1].1) - half);
                            let (w, h) = ((pair[0].0 - pair[1].0).abs(), (pair[0].1 - pair[1].1).abs());
                            block(x, y, w + 2.0 * half, h + 2.0 * half, color);
                        }
                    }
                }
                for (x, y) in &sparks {
                    block(x - 5.0, y - 5.0, 10.0, 10.0, p.text);
                }
            },
        )
        .absolute()
        .size_full();
        let racks = self.racks.iter().zip(&self.board.racks).map(|(rack, rect)| {
            div()
                .absolute()
                .left(px(10.))
                .top(px(rect.y))
                .w(px(rect.w - 20.0))
                .h(px(rect.h))
                .rounded(px(10.))
                .border_1()
                .border_color(p.line)
                .bg(p.raised)
                .child(
                    h_flex()
                        .h(px(30.))
                        .pl(px(board::GUTTER - 10.0))
                        .pr_4()
                        .gap_2()
                        .child(div().flex_none().text_xs().font_semibold().child(rack.name.clone()))
                        .child(div().min_w_0().truncate().text_xs().text_color(p.faint).child(rack.about.clone())),
                )
        });
        let racks: Vec<AnyElement> = racks.map(IntoElement::into_any_element).collect();
        let ids: Vec<u64> = self.book.wires.iter().map(|wire| wire.id).collect();
        div().id("wire-board").flex_1().min_h_0().overflow_y_scroll().child(
            div()
                .id("wire-bay")
                .relative()
                .w_full()
                .h(px(self.board.size.1))
                .when(self.over.is_some(), |bay| bay.cursor_pointer())
                .on_mouse_move(cx.listener(Self::mouse_move))
                .on_mouse_up(MouseButton::Left, cx.listener(|this, _, window, cx| this.drop_wire(window, cx)))
                .on_mouse_up_out(
                    MouseButton::Left,
                    cx.listener(|this, _, _, cx| {
                        if this.drag.take().is_some() {
                            cx.notify();
                        }
                    }),
                )
                .on_click(cx.listener(|this, event: &ClickEvent, window, cx| {
                    this.focus.focus(window, cx);
                    let hit = this.cable_at(this.local(event.position()));
                    this.select(hit, window, cx);
                }))
                .children(racks)
                .child(cables)
                .children((0..self.board.modules.len()).map(|ix| self.module(ix, p, cx)).collect::<Vec<_>>())
                .children(ids.into_iter().filter_map(|id| self.marker(id, p, cx)).collect::<Vec<_>>()),
        )
    }
}

const ICONS: [&str; 6] = ["check", "x", "circle-question-mark", "pencil", "shield-check", "quote"];

fn waits(store: &Store, id: &Id) -> bool {
    store.permissions.iter().any(|ask| ask.session == *id) || store.forms.iter().any(|form| form.session == *id)
}

/// The state of a session in a word or two, with its colour.
fn word(store: &Store, id: &Id, p: Palette) -> (String, Hsla) {
    let Some(session) = store.session(id) else { return ("Gone".into(), p.faint) };
    if waits(store, id) {
        return ("Needs you".into(), p.amber);
    }
    let text = match (session.run, session.info.outcome) {
        (RunState::Thinking, _) => "Thinking",
        (RunState::Writing, _) => "Writing",
        (RunState::Working, _) => "Working",
        (RunState::Retrying, _) => "Retrying",
        (RunState::Failed, _) => "Failed",
        (RunState::Interrupted, _) => "Stopped",
        (RunState::Idle, Some(Outcome::Succeeded)) => "Done",
        (RunState::Idle, _) => "Idle",
    };
    (text.into(), p.run(session.run))
}

fn ago(at: Millis) -> String {
    let past = now() - at;
    if past < 5_000.0 { "now".into() } else { format!("{} ago", words::duration(past)) }
}

impl Render for Wires {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = Palette::of(cx);
        if self.stale {
            self.arrange(cx);
        }
        self.pulses.retain(|pulse| pulse.since.elapsed() < PULSE);
        if !self.pulses.is_empty() {
            window.request_animation_frame();
        }
        let tall = self.selected.is_some();
        v_flex()
            .id("wires")
            .size_full()
            .track_focus(&self.focus)
            .on_key_down(cx.listener(Self::key))
            .bg(p.bg)
            .child(self.header(p, cx))
            .children(self.banner(p, cx))
            .child(self.bay(p, cx))
            .child(
                v_flex()
                    .flex_none()
                    .h(relative(if tall { 0.46 } else { 0.32 }))
                    .border_t_1()
                    .border_color(p.line_strong)
                    .bg(p.bg)
                    .child(if tall { self.editor(p, cx) } else { self.desk(p, cx) }),
            )
    }
}
