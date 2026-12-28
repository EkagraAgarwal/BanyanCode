//! Drift compass: each agent's path drawn around what it was asked to do.

mod chart;
mod panel;

use std::cell::Cell;
use std::rc::Rc;
use std::time::Duration;

use banyan_client::lab::drift::{self, Alarm, Chart, Course, Detour, EXAMPLE, Links, Verdict};
use banyan_client::{Change, Id, MessageBody, Part, Session, Store};
use gpui_kit::{App, AppContext, Bounds, Context, Entity, FocusHandle, Pixels, Subscription, Task, WeakEntity, Window};
use rustc_hash::{FxHashMap, FxHashSet};
use serde_json::{Value, json};

use super::{Badge, Feature, Lab, Nudge, Running, Tone};
use crate::settings::Settings;
use crate::state::{AppState, Signal, now};

pub const FEATURE: Feature = Feature {
    id: ID,
    name: "Drift compass",
    about: "Shows how far each agent has moved from what you asked for, with its detours, limits and open parts",
    icon: "compass",
    key: "alt-d",
    start,
};

const ID: &str = "drift";
/// Streaming text arrives many times a second, and none of it moves the compass.
const SETTLE: Duration = Duration::from_millis(450);
const FRAME: Duration = Duration::from_millis(33);
/// Sessions with a remembered "this is fine".
const REMEMBERED: usize = 60;
/// Large projects have more links than the rules need.
const GRAPH: usize = 40_000;

fn start(state: Entity<AppState>, lab: WeakEntity<Lab>, window: &mut Window, cx: &mut App) -> Running {
    let view = cx.new(|cx| Compass::new(state, lab, window, cx));
    super::focus_with(ID, view.read(cx).focus.clone(), cx);
    Running::new(view, |compass, cx| {
        let state = compass.state.read(cx);
        let live = |id: &Id| state.store.session(id).is_some_and(|session| session.run.is_live());
        let off: Vec<Verdict> = compass
            .paths
            .iter()
            .filter(|(id, path)| live(id) && path.course.verdict.is_off())
            .map(|(_, path)| path.course.verdict)
            .collect();
        let tone = if off.contains(&Verdict::OffLimits) { Tone::Bad } else { Tone::Warn };
        Some(Badge { count: off.len(), tone })
    })
}

/// One agent's path, and what it was computed from.
struct Track {
    stamp: Stamp,
    course: Rc<Course>,
    chart: Rc<Chart>,
}

#[derive(Clone, Copy, PartialEq)]
struct Stamp {
    messages: usize,
    tools: usize,
    settled: usize,
    allowed: usize,
    linked: bool,
    older: bool,
    until: f64,
}

/// A message the user is about to send, below the detour it is about.
struct Draft {
    detour: usize,
    text: String,
    split: bool,
}

struct Compass {
    state: Entity<AppState>,
    lab: WeakEntity<Lab>,
    focus: FocusHandle,
    paths: FxHashMap<Id, Track>,
    /// Agents in the order of their chips.
    order: Vec<Id>,
    picked: Option<Id>,
    example: Option<(Rc<Course>, Rc<Chart>)>,
    /// The code graph of each folder. None while it loads or when there is none.
    links: FxHashMap<String, Option<Rc<Links>>>,
    hover: Option<usize>,
    pinned: Option<usize>,
    /// How many steps are drawn while the path plays.
    playing: Option<f32>,
    draft: Option<Draft>,
    offered: FxHashSet<String>,
    size: Rc<Cell<Bounds<Pixels>>>,
    sea: Rc<Cell<Bounds<Pixels>>>,
    settling: Option<Task<()>>,
    player: Option<Task<()>>,
    _subscriptions: Vec<Subscription>,
}

impl Compass {
    fn new(state: Entity<AppState>, lab: WeakEntity<Lab>, _: &mut Window, cx: &mut Context<Self>) -> Self {
        let subscriptions = vec![cx.subscribe(&state, |this, _, signal, cx| match signal {
            Signal::Store(Change::Sessions | Change::Session(_) | Change::Transcript(_) | Change::Message { .. })
            | Signal::Playhead => this.settle(cx),
            Signal::Active | Signal::Focus => cx.notify(),
            _ => {}
        })];
        let mut this = Self {
            state,
            lab,
            focus: cx.focus_handle(),
            paths: FxHashMap::default(),
            order: Vec::new(),
            picked: None,
            example: None,
            links: FxHashMap::default(),
            hover: None,
            pinned: None,
            playing: None,
            draft: None,
            offered: FxHashSet::default(),
            size: Rc::default(),
            sea: Rc::default(),
            settling: None,
            player: None,
            _subscriptions: subscriptions,
        };
        this.settle(cx);
        this
    }

    fn settle(&mut self, cx: &mut Context<Self>) {
        if self.settling.is_some() {
            return;
        }
        self.settling = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(SETTLE).await;
            this.update(cx, |this, cx| {
                this.settling = None;
                this.refresh(cx);
            })
            .ok();
        }));
    }

    fn refresh(&mut self, cx: &mut Context<Self>) {
        let state = self.state.clone();
        let state = state.read(cx);
        let until = state.playhead.unwrap_or(f64::MAX);
        let mut changed = false;
        let mut folders: Vec<String> = Vec::new();
        for (id, session) in &state.store.sessions {
            let folder = &session.info.location.directory;
            if session.run.is_live()
                && !folder.is_empty()
                && !self.links.contains_key(folder)
                && !folders.contains(folder)
            {
                folders.push(folder.clone());
            }
            let links = self.links.get(folder).cloned().flatten();
            let allowed = allowed(id, cx);
            let Some(stamp) = stamp(&state.store, id, allowed.len(), links.is_some(), until) else { continue };
            if self.paths.get(id).is_some_and(|path| path.stamp == stamp) {
                continue;
            }
            changed = true;
            match drift::course(&state.store, id, links.as_deref().unwrap_or(&Links::default()), &allowed, until) {
                Some(course) => {
                    let chart = Rc::new(drift::chart(&course.steps));
                    self.paths.insert(id.clone(), Track { stamp, course: Rc::new(course), chart });
                }
                None => {
                    self.paths.remove(id);
                }
            }
        }
        let gone = self.paths.len();
        self.paths.retain(|id, _| state.store.sessions.contains_key(id));
        changed |= gone != self.paths.len();
        let order = order(&state.store, &self.paths);
        changed |= order != self.order;
        self.order = order;
        for folder in folders {
            self.load_links(folder, cx);
        }
        self.raise(cx);
        if changed {
            cx.notify();
        }
    }

    fn load_links(&mut self, folder: String, cx: &mut Context<Self>) {
        self.links.insert(folder.clone(), None);
        let state = self.state.read(cx);
        if let Some(seed) = &state.demo {
            // The demo has one code graph, for the project it opens with.
            let known =
                state.store.session(&seed.active).is_some_and(|session| session.info.location.directory == folder);
            if known {
                self.links.insert(folder, Some(Rc::new(Links::new(&seed.files, &seed.nodes, &seed.edges))));
                self.settle(cx);
            }
            return;
        }
        let Some(api) = state.api.clone() else {
            self.links.remove(&folder);
            return;
        };
        cx.spawn(async move |this, cx| {
            let files = api.graph_files(&folder).await.unwrap_or_default();
            if files.is_empty() {
                return;
            }
            let nodes = api.graph_nodes(&folder, GRAPH).await.unwrap_or_default();
            let edges = api.graph_edges(&folder, GRAPH).await.unwrap_or_default();
            let links = cx.background_executor().spawn(async move { Links::new(&files, &nodes, &edges) }).await;
            this.update(cx, |this, cx| {
                if !links.is_empty() {
                    this.links.insert(folder, Some(Rc::new(links)));
                    this.settle(cx);
                }
            })
            .ok();
        })
        .detach();
    }

    /// Offers a line for each live agent that crossed a limit or stays away for long.
    fn raise(&mut self, cx: &mut Context<Self>) {
        let state = self.state.read(cx);
        if !state.is_live() {
            return;
        }
        let nudges: Vec<Nudge> = self
            .order
            .iter()
            .filter_map(|id| {
                let session = state.store.session(id).filter(|session| session.run.is_live())?;
                nudge(session, &self.paths.get(id)?.course)
            })
            .collect();
        let keys: FxHashSet<String> = nudges.iter().map(|nudge| nudge.key.clone()).collect();
        let gone: Vec<String> = self.offered.difference(&keys).cloned().collect();
        self.offered = keys;
        if nudges.is_empty() && gone.is_empty() {
            return;
        }
        let lab = self.lab.clone();
        cx.defer(move |cx| {
            lab.update(cx, |lab, cx| {
                gone.iter().for_each(|key| lab.withdraw(key, cx));
                nudges.into_iter().for_each(|nudge| lab.offer(nudge, cx));
            })
            .ok();
        });
    }

    /// The agent on the chart: the picked one, else one off course, else the open one.
    fn shown(&self, cx: &App) -> Option<Id> {
        let known = |id: &Id| &**id == EXAMPLE || self.paths.contains_key(id);
        if let Some(id) = self.picked.clone().filter(known) {
            return Some(id);
        }
        let state = self.state.read(cx);
        let live = |id: &&Id| state.store.session(id).is_some_and(|session| session.run.is_live());
        let off = |id: &&Id| self.paths.get(*id).is_some_and(|path| path.course.verdict.is_off());
        let open = || state.shown().filter(|id| known(id)).cloned();
        self.order.iter().filter(live).find(off).cloned().or_else(open).or_else(|| self.order.first().cloned())
    }

    fn path(&self, id: &Id) -> Option<(Rc<Course>, Rc<Chart>)> {
        if &**id == EXAMPLE {
            return self.example.clone();
        }
        self.paths.get(id).map(|path| (path.course.clone(), path.chart.clone()))
    }

    fn pick(&mut self, id: Id, cx: &mut Context<Self>) {
        if &*id == EXAMPLE && self.example.is_none() {
            let store = drift::example(now());
            self.example = drift::course(&store, EXAMPLE, &Links::default(), &[], f64::MAX).map(|course| {
                let chart = drift::chart(&course.steps);
                (Rc::new(course), Rc::new(chart))
            });
        }
        self.picked = Some(id);
        self.hover = None;
        self.pinned = None;
        self.draft = None;
        self.halt();
        cx.notify();
    }

    fn step_agent(&mut self, by: isize, cx: &mut Context<Self>) {
        let shown = self.shown(cx);
        let at = shown.and_then(|shown| self.order.iter().position(|id| *id == shown)).unwrap_or(0);
        let next = at.saturating_add_signed(by).min(self.order.len().saturating_sub(1));
        if let Some(id) = self.order.get(next).cloned() {
            self.pick(id, cx);
        }
    }

    fn halt(&mut self) {
        self.playing = None;
        self.player = None;
    }

    fn play(&mut self, steps: usize, cx: &mut Context<Self>) {
        if self.playing.is_some() {
            self.halt();
            return cx.notify();
        }
        if steps < 2 || !Settings::get(cx).effects.motion {
            return;
        }
        self.pinned = None;
        self.playing = Some(0.0);
        let end = (steps - 1) as f32;
        let seconds = (steps as f32 * 0.3).clamp(2.0, 9.0);
        let by = end * FRAME.as_secs_f32() / seconds;
        self.player = Some(cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(FRAME).await;
                let more = this.update(cx, |this, cx| {
                    let at = this.playing.unwrap_or(end) + by;
                    this.playing = (at < end).then_some(at);
                    cx.notify();
                    this.playing.is_some()
                });
                if !matches!(more, Ok(true)) {
                    return;
                }
            }
        }));
        cx.notify();
    }

    fn allow(&mut self, id: &Id, detour: &Detour, cx: &mut Context<Self>) {
        let mut folders = allowed(id, cx);
        // The project root is no folder of its own, so its files stay judged one by one.
        folders.extend(detour.folders.iter().filter(|folder| !folder.is_empty()).cloned());
        folders.sort();
        folders.dedup();
        remember(id, folders, cx);
        self.draft = None;
        self.refresh(cx);
        cx.notify();
    }

    fn forget(&mut self, id: &Id, folder: &str, cx: &mut Context<Self>) {
        let mut folders = allowed(id, cx);
        folders.retain(|known| known != folder);
        remember(id, folders, cx);
        self.refresh(cx);
        cx.notify();
    }

    fn send(&mut self, id: &Id, text: String, cx: &mut Context<Self>) {
        self.draft = None;
        self.state.update(cx, |state, cx| {
            let live = state.store.session(id).is_some_and(|session| session.run.is_live());
            if live { state.steer(id, text, cx) } else { state.lab_prompt(id, text, cx) }
        });
        cx.notify();
    }

    fn split_off(&mut self, id: &Id, text: String, cx: &mut Context<Self>) {
        self.state.update(cx, |state, cx| {
            let Some(session) = state.store.session(id) else { return };
            let (folder, model) = (session.info.location.directory.clone(), session.info.model.clone());
            state.lab_start(folder, model, text, cx, |state, _, cx| {
                state.notice("Started a session for the detour. It is in the session list.", cx);
            });
        });
    }
}

fn stamp(store: &Store, id: &Id, allowed: usize, linked: bool, until: f64) -> Option<Stamp> {
    let known = store.transcript(id).filter(|known| !known.messages.is_empty())?;
    let (mut tools, mut settled) = (0, 0);
    for message in &known.messages {
        let MessageBody::Assistant(assistant) = &message.body else { continue };
        for part in &assistant.content {
            let Part::Tool(tool) = part else { continue };
            tools += usize::from(tool.state.input().is_some());
            settled += usize::from(!tool.state.is_live());
        }
        settled += usize::from(assistant.cost.is_some());
    }
    Some(Stamp { messages: known.messages.len(), tools, settled, allowed, linked, older: known.older.is_some(), until })
}

/// Working agents first, each lead before its subagents, then finished ones from new to old.
fn order(store: &Store, paths: &FxHashMap<Id, Track>) -> Vec<Id> {
    let mut known: Vec<&Session> =
        store.sessions.values().filter(|session| paths.contains_key(&session.info.id)).collect();
    known.sort_by(|a, b| {
        let live = b.run.is_live().cmp(&a.run.is_live());
        let created = |session: &Session| session.info.time.created;
        let lead = |session: &Session| store.root_of(&session.info.id).map_or(0.0, created);
        let key = |session: &Session| (lead(session), created(session));
        live.then_with(|| {
            if a.run.is_live() { key(a).partial_cmp(&key(b)) } else { key(b).partial_cmp(&key(a)) }
                .unwrap_or(std::cmp::Ordering::Equal)
        })
    });
    known.into_iter().map(|session| session.info.id.clone()).collect()
}

fn title(session: Option<&Session>) -> String {
    session
        .and_then(|session| session.info.title.clone())
        .filter(|title| !title.is_empty())
        .unwrap_or("Untitled session".into())
}

fn nudge(session: &Session, course: &Course) -> Option<Nudge> {
    let (id, name) = (&session.info.id, title(Some(session)));
    let (key, tone, text, detour) = match course.alarm()? {
        Alarm::Crossed { limit, step } => {
            let (step_at, limit) = (course.steps.get(step)?, course.ask.limits.get(limit)?);
            let detour = course.detours.iter().find(|detour| (detour.from..=detour.to).contains(&step))?;
            let text = format!("{name}: {}. Your limit was \"{}\"", step_at.text, limit.text);
            (format!("drift:limit:{id}:{}", step_at.at), Tone::Bad, text, detour)
        }
        Alarm::Lost { detour } => {
            let detour = course.detours.get(detour)?;
            let text = format!("{name} has been away from the ask for {} steps, in {}", detour.steps, detour.place());
            (format!("drift:lost:{id}:{}", detour.from), Tone::Warn, text, detour)
        }
    };
    let steer = Some(course.bring_back(detour).into());
    Some(Nudge { key, feature: ID, tone, text: text.into(), session: id.clone(), steer })
}

fn allowed(id: &str, cx: &App) -> Vec<String> {
    let known =
        Settings::get(cx).lab_options.get(ID).and_then(|options| options.pointer("/allowed")?.get(id)?.as_array());
    known.into_iter().flatten().filter_map(Value::as_str).map(str::to_owned).collect()
}

fn remember(id: &str, folders: Vec<String>, cx: &mut App) {
    Settings::change(cx, |settings| {
        let options = settings.lab_options.entry(ID.into()).or_insert_with(|| json!({}));
        let mut all = options.get("allowed").and_then(Value::as_object).cloned().unwrap_or_default();
        all.remove(id);
        if !folders.is_empty() {
            while all.len() >= REMEMBERED {
                let Some(first) = all.keys().next().cloned() else { break };
                all.remove(&first);
            }
            all.insert(id.to_owned(), json!(folders));
        }
        *options = json!({ "allowed": all });
    });
}
