//! Stuck agents: a trace of the last ten minutes per agent, what went wrong and a message that could help.

use std::collections::VecDeque;
use std::rc::Rc;
use std::time::Duration;

use banyan_client::lab::pulse::{Level, Norms, Reading, Remedy, Tick, Trail, read, remedies, span, trace};
use banyan_client::{Change, Id, Millis, ToolKind};
use banyan_scene::math::V2;
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::input::{Textarea, TextareaState};
use gpui_kit::component::switch::Switch;
use gpui_kit::component::{ActiveTheme, Icon, Sizable, StyledExt, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{
    AnyElement, App, Context, Div, Entity, FocusHandle, Hsla, SharedString, Subscription, Task, WeakEntity, Window,
    canvas, div, px,
};
use rustc_hash::{FxHashMap, FxHashSet};
use serde::{Deserialize, Serialize};
use serde_json::json;

use super::{Badge, Feature, Lab, Nudge, Running, Tone, file, focus_with};
use crate::paint::{Shapes, mix};
use crate::settings::Settings;
use crate::state::{AppState, Signal, now};
use crate::theme::Palette;

const ID: &str = "pulse";
const WINDOW: f64 = 10.0 * 60_000.0;
const MINUTE: f64 = 60_000.0;
const REST: f64 = 10.0 * MINUTE;
const ON_SCREEN: Duration = Duration::from_secs(1);
const OFF_SCREEN: Duration = Duration::from_secs(10);
/// How long "Press again to stop" waits for the second press.
const ARMED: Duration = Duration::from_secs(4);
/// Past transcripts read per tick, so a long list never holds up the window.
const LEARN_AT_ONCE: usize = 2;
const KEEP: usize = 60;
const NARROW: f32 = 560.0;

pub const FEATURE: Feature = Feature {
    id: ID,
    name: "Stuck agents",
    about: "Shows a trace of every running agent, finds the ones that go nowhere and suggests what to tell them.",
    icon: "activity",
    key: "alt-s",
    start: |state, lab, window, cx| {
        let view = cx.new(|cx| Pulse::new(state, lab, window, cx));
        Running::new(view, Pulse::badge)
    },
};

struct Row {
    id: Id,
    name: SharedString,
    place: SharedString,
    reading: Reading,
    ticks: Rc<[Tick]>,
    /// Where in the trace the agent was last heard, 0 to 1.
    heard: f32,
    loaded: bool,
}

struct Draft {
    input: Entity<TextareaState>,
    /// The suggestion in the box. Text that differs is the user's own and stays.
    given: String,
}

/// A message sent from this panel and what came of it.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
struct Sent {
    at: Millis,
    session: String,
    name: String,
    problem: String,
    kind: String,
    text: String,
    alone: bool,
    /// Time until the next real edit or passing check.
    helped: Option<f64>,
    came_back: bool,
}

impl Default for Sent {
    fn default() -> Self {
        Self {
            at: 0.0,
            session: String::new(),
            name: String::new(),
            problem: String::new(),
            kind: String::new(),
            text: String::new(),
            alone: false,
            helped: None,
            came_back: false,
        }
    }
}

struct Pulse {
    state: Entity<AppState>,
    lab: WeakEntity<Lab>,
    rows: Vec<Row>,
    trails: FxHashMap<Id, Trail>,
    changed: FxHashSet<Id>,
    past: FxHashMap<Id, Trail>,
    norms: Norms,
    learned: Millis,
    lessons: Vec<(&'static str, Remedy)>,
    drafts: FxHashMap<Id, Draft>,
    /// When each open problem was first seen.
    held: FxHashMap<(Id, String), Millis>,
    resting: FxHashMap<Id, Millis>,
    armed: Option<Id>,
    sent: VecDeque<Sent>,
    /// The log is read from disk first, so nothing is sent twice after a restart.
    ready: bool,
    offered: Option<String>,
    /// Painted since the last tick, so the panel is on screen.
    drawn: bool,
    slow: bool,
    narrow: bool,
    timer: Option<Task<()>>,
    disarm: Option<Task<()>>,
    focus: FocusHandle,
    _subscriptions: Vec<Subscription>,
}

impl Pulse {
    fn new(state: Entity<AppState>, lab: WeakEntity<Lab>, _: &mut Window, cx: &mut Context<Self>) -> Self {
        let subscriptions = vec![
            cx.subscribe(&state, |this, _, signal, cx| match signal {
                Signal::Store(Change::Transcript(id) | Change::Session(id) | Change::Message { session: id, .. }) => {
                    this.changed.insert(id.clone());
                    this.wake(cx);
                }
                Signal::Store(Change::Sessions) => this.wake(cx),
                Signal::Playhead => {
                    this.changed.extend(this.trails.keys().cloned());
                    this.wake(cx);
                }
                _ => {}
            }),
            cx.observe_global::<Settings>(|_, cx| cx.notify()),
        ];
        let focus = cx.focus_handle();
        focus_with(ID, focus.clone(), cx);
        let mut this = Self {
            state,
            lab,
            rows: Vec::new(),
            trails: FxHashMap::default(),
            changed: FxHashSet::default(),
            past: FxHashMap::default(),
            norms: Norms::default(),
            learned: 0.0,
            lessons: Vec::new(),
            drafts: FxHashMap::default(),
            held: FxHashMap::default(),
            resting: FxHashMap::default(),
            armed: None,
            sent: VecDeque::new(),
            ready: false,
            offered: None,
            drawn: true,
            slow: false,
            narrow: false,
            timer: None,
            disarm: None,
            focus,
            _subscriptions: subscriptions,
        };
        this.load(cx);
        this.wake(cx);
        this
    }

    fn badge(&self, _: &App) -> Option<Badge> {
        Some(Badge { count: self.stuck().count(), tone: Tone::Bad })
    }

    fn stuck(&self) -> impl Iterator<Item = &Row> {
        self.rows.iter().filter(|row| row.reading.level == Level::Stuck && !self.resting.contains_key(&row.id))
    }

    fn load(&mut self, cx: &mut Context<Self>) {
        let Some(path) = file(ID) else {
            self.ready = true;
            return;
        };
        let text = cx.background_executor().spawn(async move { std::fs::read_to_string(path).unwrap_or_default() });
        cx.spawn(async move |this, cx| {
            let text = text.await;
            this.update(cx, |this, cx| {
                let known: VecDeque<Sent> = serde_json::from_str(&text).unwrap_or_default();
                this.sent.extend(known);
                this.ready = true;
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    fn save(&mut self, cx: &mut Context<Self>) {
        self.sent.truncate(KEEP);
        let (Some(path), Ok(text)) = (file(ID), serde_json::to_string_pretty(&self.sent)) else { return };
        cx.background_executor()
            .spawn(async move {
                if let Err(error) = std::fs::write(path, text) {
                    tracing::warn!(%error, "the list of sent messages was not saved");
                }
            })
            .detach();
    }

    /// Starts the clock if it stands still. It stops by itself once no agent runs.
    fn wake(&mut self, cx: &mut Context<Self>) {
        if self.timer.is_none() {
            self.run_clock(Duration::from_millis(150), cx);
        }
    }

    fn run_clock(&mut self, first: Duration, cx: &mut Context<Self>) {
        self.timer = Some(cx.spawn(async move |this, cx| {
            let mut wait = first;
            loop {
                cx.background_executor().timer(wait).await;
                match this.update(cx, |this, cx| this.tick(cx)) {
                    Ok(Some(next)) => wait = next,
                    _ => return,
                }
            }
        }));
    }

    fn tick(&mut self, cx: &mut Context<Self>) -> Option<Duration> {
        let on_screen = std::mem::take(&mut self.drawn);
        let before = (self.stuck().count(), self.rows.len());
        self.refresh(cx);
        self.offer(on_screen, cx);
        self.send_alone(cx);
        if on_screen || before != (self.stuck().count(), self.rows.len()) {
            cx.notify();
        }
        if self.rows.is_empty() {
            self.timer = None;
            return None;
        }
        self.slow = !on_screen;
        Some(if on_screen { ON_SCREEN } else { OFF_SCREEN })
    }

    fn refresh(&mut self, cx: &mut Context<Self>) {
        let state = self.state.read(cx);
        let (store, live) = (&state.store, state.is_live());
        self.learn(state);
        let mut rows = Vec::new();
        for session in store.sessions.values().filter(|session| session.run.is_live()) {
            let id = session.info.id.clone();
            // The server's clock may run ahead of this one.
            let at = if live { state.moment().max(session.last_activity) } else { state.moment() };
            let transcript = store.transcript(&id);
            if self.changed.remove(&id) || !live || !self.trails.contains_key(&id) {
                let trail = transcript.map(|known| Trail::read(known, at)).unwrap_or_default();
                self.trails.insert(id.clone(), trail);
            }
            let Some(trail) = self.trails.get(&id) else { continue };
            let Some(reading) = read(store, &id, trail, at, live, &self.norms) else { continue };
            let title = |title: &Option<String>| title.clone().filter(|title| !title.trim().is_empty());
            let name = title(&session.info.title).unwrap_or_else(|| "New session".into());
            let folder = session.info.location.directory.rsplit(['/', '\\']).find(|part| !part.is_empty());
            let root = store.root_of(&id).filter(|root| root.info.id != id);
            let place = root.and_then(|root| title(&root.info.title)).or(folder.map(str::to_owned));
            let place = [place, session.info.agent.clone()].into_iter().flatten().collect::<Vec<_>>().join(", ");
            let last = if live { session.last_activity.max(trail.last) } else { trail.last };
            rows.push(Row {
                name: name.into(),
                place: place.into(),
                ticks: trace(trail, at, WINDOW).into(),
                heard: (1.0 - (at - last) / WINDOW).clamp(0.0, 1.0) as f32,
                loaded: transcript.is_some_and(|known| known.loaded),
                reading,
                id,
            });
        }
        let moment = now();
        self.resting.retain(|_, until| *until > moment);
        rows.sort_by(|a, b| {
            let rank = |row: &Row| (self.resting.contains_key(&row.id), row.reading.level, row.reading.momentum);
            rank(a).cmp(&rank(b))
        });
        self.changed.clear();
        let here: FxHashSet<&Id> = rows.iter().map(|row| &row.id).collect();
        self.trails.retain(|id, _| here.contains(id));
        self.drafts.retain(|id, _| here.contains(id));
        self.rows = rows;
        if live {
            self.follow(moment, cx);
        }
    }

    /// Keeps how long each problem has lasted, and whether a sent message helped.
    fn follow(&mut self, moment: Millis, cx: &mut Context<Self>) {
        let mut open = FxHashMap::default();
        for row in self.rows.iter().filter(|row| row.reading.level == Level::Stuck) {
            let Some(problem) = &row.reading.problem else { continue };
            let key = (row.id.clone(), problem.clone());
            let since = self.held.get(&key).copied().unwrap_or(moment);
            open.insert(key, since);
        }
        let mut news = false;
        for sent in self.sent.iter_mut().filter(|sent| sent.helped.is_none() && !sent.came_back) {
            let Some(trail) = self.trails.get(sent.session.as_str()) else { continue };
            if let Some(moved) = trail.progress().filter(|moved| *moved > sent.at) {
                sent.helped = Some(moved - sent.at);
                news = true;
            } else if self.rows.iter().any(|row| {
                *row.id == *sent.session
                    && row.reading.level == Level::Stuck
                    && row.reading.problem.as_deref() == Some(&sent.problem)
                    && moment - sent.at > MINUTE / 4.0
            }) {
                sent.came_back = true;
                news = true;
            }
        }
        self.held = open;
        if news {
            self.save(cx);
        }
    }

    /// Reads finished sessions a few at a time: how long work takes, and what helped before.
    fn learn(&mut self, state: &AppState) {
        let mut found = false;
        let store = &state.store;
        self.past.retain(|id, _| store.session(id).is_some_and(|session| !session.run.is_live()));
        let new: Vec<_> = store
            .transcripts
            .iter()
            .filter(|(id, known)| {
                known.loaded
                    && !self.past.contains_key(*id)
                    && store.session(id).is_some_and(|session| !session.run.is_live())
            })
            .take(LEARN_AT_ONCE)
            .collect();
        for (id, transcript) in new {
            let trail = Trail::read(transcript, f64::MAX);
            self.lessons.retain(|(_, lesson)| lesson.session != *id);
            for kind in ["loop", "flip", "reread"] {
                self.lessons.extend(remedies(id, &trail, kind).into_iter().map(|lesson| (kind, lesson)));
            }
            self.past.insert(id.clone(), trail);
            found = true;
        }
        let moment = now();
        if found || moment - self.learned > MINUTE {
            self.norms = Norms::learn(self.past.values().chain(self.trails.values()));
            self.learned = moment;
        }
    }

    fn offer(&mut self, on_screen: bool, cx: &mut Context<Self>) {
        let live = self.state.read(cx).is_live();
        let nudge = self.stuck().next().filter(|_| live && !on_screen).and_then(|row| {
            let problem = row.reading.problem.as_ref()?;
            Some(Nudge {
                key: format!("{ID}:{}:{problem}", row.id),
                feature: ID,
                tone: Tone::Bad,
                text: format!("{}: {}", row.name, row.reading.reason).into(),
                session: row.id.clone(),
                steer: row.reading.steer.clone().map(SharedString::from),
            })
        });
        let key = nudge.as_ref().map(|nudge| nudge.key.clone());
        let old = std::mem::replace(&mut self.offered, key.clone()).filter(|old| Some(old) != key.as_ref());
        if old.is_none() && nudge.is_none() {
            return;
        }
        self.lab
            .update(cx, |lab, cx| {
                old.iter().for_each(|old| lab.withdraw(old, cx));
                nudge.into_iter().for_each(|nudge| lab.offer(nudge, cx));
            })
            .ok();
    }

    fn send_alone(&mut self, cx: &mut Context<Self>) {
        let options = Options::get(cx);
        if !options.alone || !self.ready || !self.state.read(cx).is_live() {
            return;
        }
        let moment = now();
        let due: Vec<_> = self
            .stuck()
            .filter(|row| row.loaded && !self.edited(row, cx))
            .filter_map(|row| {
                let problem = row.reading.problem.clone()?;
                // The agent cannot read anything while its provider fails.
                if problem == "retry"
                    || self.sent.iter().any(|sent| *sent.session == *row.id && sent.problem == problem)
                {
                    return None;
                }
                let since = *self.held.get(&(row.id.clone(), problem))?;
                (moment - since >= options.wait * MINUTE).then(|| (row.id.clone(), row.reading.steer.clone()))
            })
            .collect();
        for (id, text) in due {
            if let Some(text) = text {
                self.send(&id, text, true, cx);
            }
        }
    }

    fn edited(&self, row: &Row, cx: &App) -> bool {
        self.drafts.get(&row.id).is_some_and(|draft| *draft.input.read(cx).value() != *draft.given)
    }

    fn send(&mut self, id: &Id, text: String, alone: bool, cx: &mut Context<Self>) {
        let text = text.trim().to_owned();
        let Some(row) = self.rows.iter().find(|row| row.id == *id).filter(|_| !text.is_empty()) else { return };
        self.sent.push_front(Sent {
            at: now(),
            session: id.to_string(),
            name: row.name.to_string(),
            problem: row.reading.problem.clone().unwrap_or_default(),
            kind: row.reading.signals.first().map_or(String::new(), |signal| signal.name().to_owned()),
            text: text.clone(),
            alone,
            helped: None,
            came_back: false,
        });
        self.drafts.remove(id);
        self.save(cx);
        self.state.update(cx, |state, cx| state.steer(id, text, cx));
        cx.notify();
    }

    fn stop(&mut self, id: &Id, cx: &mut Context<Self>) {
        if self.armed.as_ref() == Some(id) {
            self.armed = None;
            self.state.update(cx, |state, cx| state.lab_stop(id, cx));
            return cx.notify();
        }
        self.armed = Some(id.clone());
        self.disarm = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(ARMED).await;
            this.update(cx, |this, cx| {
                this.armed = None;
                cx.notify();
            })
            .ok();
        }));
        cx.notify();
    }

    fn rest(&mut self, id: &Id, cx: &mut Context<Self>) {
        if self.resting.remove(id).is_none() {
            self.resting.insert(id.clone(), now() + REST);
        }
        self.refresh(cx);
        cx.notify();
    }

    /// Puts new suggestions into the boxes the user has not touched.
    fn fill(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        for row in &self.rows {
            let Some(steer) = &row.reading.steer else { continue };
            let draft = self.drafts.entry(row.id.clone()).or_insert_with(|| Draft {
                input: cx.new(|cx| TextareaState::new(window, cx).auto_grow(2, 6).placeholder("What should it do?")),
                given: String::new(),
            });
            if draft.given != *steer && *draft.input.read(cx).value() == *draft.given {
                draft.given = steer.clone();
                draft.input.update(cx, |input, cx| input.set_value(steer.clone(), window, cx));
            }
        }
    }

    fn remedy(&self, row: &Row) -> Option<(String, f64)> {
        let kind = row.reading.signals.first()?.name();
        let own = self.sent.iter().find(|sent| sent.kind == kind && sent.helped.is_some());
        let own = own.map(|sent| (sent.text.clone(), sent.helped.unwrap_or_default()));
        own.or_else(|| {
            let lessons = self.lessons.iter().filter(|(known, _)| *known == kind).map(|(_, lesson)| lesson);
            lessons.max_by(|a, b| a.at.total_cmp(&b.at)).map(|lesson| (lesson.text.clone(), lesson.took))
        })
    }
}

/// The feature's switches, kept with the settings.
#[derive(Clone, Copy)]
struct Options {
    alone: bool,
    /// Minutes a problem lasts before a message goes out.
    wait: f64,
}

impl Options {
    fn get(cx: &App) -> Self {
        let stored = Settings::get(cx).lab_options.get(ID);
        let field = |key: &str| stored.and_then(|stored| stored.get(key));
        Self {
            alone: field("alone").and_then(|value| value.as_bool()).unwrap_or(false),
            wait: field("wait").and_then(|value| value.as_f64()).unwrap_or(2.0).clamp(1.0, 30.0),
        }
    }

    fn set(self, cx: &mut App) {
        Settings::change(cx, |settings| {
            settings.lab_options.insert(ID.into(), json!({ "alone": self.alone, "wait": self.wait }));
        });
    }
}

fn tone(level: Level, p: Palette) -> Hsla {
    match level {
        Level::Stuck => p.coral,
        Level::Slowing => p.amber,
        Level::Waiting => p.sky,
        Level::Moving => p.lime,
    }
}

fn count(many: usize, word: &str) -> Option<String> {
    (many > 0).then(|| format!("{many} {word}"))
}

/// The heartbeat: up for a call, down for one that failed, flat for nothing.
fn heartbeat(row: &Row, p: Palette, back: Hsla) -> impl IntoElement + use<> {
    let (ticks, heard, silent) = (row.ticks.clone(), row.heard, row.reading.level == Level::Stuck);
    let ends = tone(row.reading.level, p);
    canvas(
        |_, _, _| {},
        move |bounds, _, window, _| {
            let (width, height) = (f32::from(bounds.size.width) - 4.0, f32::from(bounds.size.height));
            let base = (height * 0.62).round();
            let (up, down) = (base - 2.0, height - base - 2.0);
            let mut shapes = Shapes::new(bounds.origin, p);
            let at = |x: f32, y: f32| V2 { x, y };
            for minute in 1..10 {
                let x = (width * minute as f32 / 10.0).round() + 0.5;
                shapes.line(at(x, height - 4.0), at(x, height), 1.0, p.line_strong);
            }
            shapes.line(at(0.0, base), at(width * heard, base), 1.0, p.line_strong);
            let quiet = if silent && heard < 0.9 { p.coral } else { p.line_strong };
            shapes.line(at(width * heard, base), at(width, base), if silent && heard < 0.9 { 2.0 } else { 1.0 }, quiet);
            for tick in ticks.iter() {
                let color = if tick.failed { p.coral } else { p.tool(tick.kind) };
                let color = mix(back, color, 0.3 + 0.7 * tick.fresh);
                let x = (tick.from * width).max(3.0);
                let peak = if tick.failed { base + down * tick.height } else { base - up * tick.height };
                let back = if tick.failed { base - 3.0 * tick.fresh } else { base + 4.0 * tick.fresh };
                let beat = [at(x - 3.0, base), at(x, peak), at(x + 2.5, back), at(x + 5.0, base)];
                for pair in beat.windows(2) {
                    shapes.line(pair[0], pair[1], 1.7, color);
                }
                if tick.running && !silent {
                    shapes.line(at(x + 5.0, base), at((tick.to * width).max(x + 5.0), base), 2.0, color);
                }
            }
            let (x, size) = (width, 2.5);
            shapes.face(
                [
                    at(x - size, base - size),
                    at(x + size, base - size),
                    at(x + size, base + size),
                    at(x - size, base + size),
                ],
                ends,
            );
            shapes.paint(window);
        },
    )
    .size_full()
}

impl Pulse {
    fn header(&self, p: Palette, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let of = |level: Level| {
            let here = |row: &&Row| row.reading.level == level && !self.resting.contains_key(&row.id);
            self.rows.iter().filter(here).count()
        };
        let summary: Vec<String> = [
            count(of(Level::Stuck), "stuck"),
            count(of(Level::Slowing), "slowing down"),
            count(of(Level::Waiting), "waiting"),
            count(of(Level::Moving), "moving"),
            count(self.resting.len(), "left alone"),
        ]
        .into_iter()
        .flatten()
        .collect();
        let summary = if summary.is_empty() { "No agent is running.".into() } else { summary.join(", ") };
        let options = Options::get(cx);
        let step = |id: &'static str, icon: &str, label: &'static str, by: f64| {
            Button::new(id)
                .ghost()
                .xsmall()
                .icon(Icon::empty().path(format!("icons/{icon}.svg")))
                .tooltip(label)
                .accessibility_label(label)
                .on_click(move |_, _, cx| {
                    let options = Options::get(cx);
                    Options { wait: (options.wait + by).clamp(1.0, 30.0), ..options }.set(cx);
                })
        };
        let alone = h_flex()
            .flex_none()
            .gap_2()
            .text_sm()
            .child(
                Switch::new("pulse-alone")
                    .small()
                    .checked(options.alone)
                    .accessibility_label("Send the first steer by itself")
                    .tooltip("One message per agent and problem. Each one is listed below.")
                    .on_click(|&on, _, cx| Options { alone: on, ..Options::get(cx) }.set(cx)),
            )
            .child(div().text_color(p.muted).child("Send the first steer by itself"))
            .when(options.alone, |row| {
                row.child(
                    h_flex()
                        .gap_1()
                        .child(step("pulse-sooner", "minus", "Wait a minute less", -1.0))
                        .child(div().min_w(px(64.)).text_center().child(format!("after {}m", options.wait)))
                        .child(step("pulse-later", "plus", "Wait a minute more", 1.0)),
                )
            });
        let key = |name: &'static str, kind: ToolKind| {
            h_flex().gap_1().child(div().w(px(8.)).h(px(3.)).rounded_full().bg(p.tool(kind))).child(name)
        };
        v_flex()
            .flex_none()
            .gap_3()
            .px_5()
            .pt_4()
            .pb_3()
            .border_b_1()
            .border_color(p.line)
            .child(
                h_flex()
                    .flex_wrap()
                    .justify_between()
                    .gap_x_4()
                    .gap_y_2()
                    .child(
                        v_flex()
                            .child(div().text_lg().font_semibold().child("Stuck agents"))
                            .child(div().text_sm().text_color(p.muted).child(summary)),
                    )
                    .child(alone),
            )
            .when(!self.rows.is_empty(), |header| {
                header.child(
                    h_flex()
                        .flex_wrap()
                        .gap_x_4()
                        .gap_y_1()
                        .text_xs()
                        .text_color(p.muted)
                        .child("The last 10 minutes")
                        .child(key("Read", ToolKind::Read))
                        .child(key("Search", ToolKind::Search))
                        .child(key("Edit", ToolKind::Edit))
                        .child(key("Command", ToolKind::Shell))
                        .child(
                            h_flex()
                                .gap_1()
                                .child(div().w(px(8.)).h(px(3.)).rounded_full().bg(p.coral))
                                .child("Failed, below the line"),
                        )
                        .when(!self.narrow, |keys| keys.child("Repeats fade, silence is flat")),
                )
            })
    }

    fn heading(&self, row: &Row, p: Palette, cx: &mut Context<Self>) -> Div {
        let (id, resting) = (row.id.clone(), self.resting.get(&row.id));
        let level = match row.reading.level {
            _ if resting.is_some() => "Left alone",
            Level::Stuck => "Stuck",
            Level::Slowing => "Slowing down",
            Level::Waiting => "Waiting",
            Level::Moving => "Moving",
        };
        let color = if resting.is_some() { p.faint } else { tone(row.reading.level, p) };
        h_flex()
            .gap_3()
            .child(
                div()
                    .id(SharedString::from(format!("pulse-open-{id}")))
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .items_baseline()
                    .gap_2()
                    .cursor_pointer()
                    .hover(|name| name.text_color(p.accent))
                    .child(div().min_w_0().truncate().text_sm().font_semibold().child(row.name.clone()))
                    .child(div().min_w(px(40.)).truncate().text_xs().text_color(p.muted).child(row.place.clone()))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        let id = id.clone();
                        this.state.update(cx, |state, cx| state.open(id, cx));
                    })),
            )
            .child(
                h_flex()
                    .id(SharedString::from(format!("pulse-level-{}", row.id)))
                    .flex_none()
                    .gap_2()
                    .text_xs()
                    .child(div().size(px(7.)).rounded_full().bg(color))
                    .child(div().text_color(p.muted).child(level))
                    .when(row.reading.level != Level::Waiting && row.loaded, |chip| {
                        chip.child(
                            div()
                                .w(px(24.))
                                .text_right()
                                .text_sm()
                                .font_semibold()
                                .child(row.reading.momentum.to_string()),
                        )
                    })
                    .tooltip(|window, cx| {
                        let text = "Momentum: 0 is going nowhere, 100 is moving well";
                        gpui_kit::component::tooltip::Tooltip::new(text).build(window, cx)
                    }),
            )
    }

    /// A healthy or waiting agent: one quiet line.
    fn line(&self, row: &Row, p: Palette, cx: &mut Context<Self>) -> AnyElement {
        let resting = self.resting.get(&row.id).map(|until| {
            let id = row.id.clone();
            h_flex().gap_2().child(format!("Looks again in {}.", span(until - now()))).child(
                Button::new(SharedString::from(format!("pulse-again-{id}")))
                    .ghost()
                    .xsmall()
                    .label("Look now")
                    .on_click(cx.listener(move |this, _, _, cx| this.rest(&id, cx))),
            )
        });
        let reason = if row.loaded { row.reading.reason.clone() } else { "Loading what it did.".into() };
        v_flex()
            .gap_1()
            .px_4()
            .py_3()
            .border_b_1()
            .border_color(p.line)
            .child(self.heading(row, p, cx))
            .child(div().h(px(34.)).child(heartbeat(row, p, p.bg)))
            .child(
                h_flex()
                    .gap_2()
                    .text_xs()
                    .text_color(p.muted)
                    .child(div().min_w_0().truncate().child(reason))
                    .children(resting),
            )
            .into_any_element()
    }

    /// An agent in trouble: what happened, and what to do about it.
    fn card(&self, row: &Row, p: Palette, cx: &mut Context<Self>) -> AnyElement {
        let id = &row.id;
        let button = |name: &str| Button::new(SharedString::from(format!("pulse-{name}-{id}"))).small();
        let (send, stop, rest) = (id.clone(), id.clone(), id.clone());
        let armed = self.armed.as_ref() == Some(id);
        let live = self.state.read(cx).is_live();
        let draft = self.drafts.get(id);
        let own = draft.is_some_and(|draft| *draft.input.read(cx).value() != *draft.given);
        let also: Vec<String> = row.reading.signals.iter().skip(1).map(|signal| signal.say()).collect();
        let silent = matches!(
            row.reading.signals.first(),
            Some(banyan_client::lab::pulse::Signal::Silence { what: Some(_), .. })
        );
        v_flex()
            .gap_3()
            .p_4()
            .rounded(cx.theme().radius)
            .border_1()
            .border_color(if row.reading.level == Level::Stuck { mix(p.line_strong, p.coral, 0.55) } else { p.line })
            .bg(p.raised)
            .child(self.heading(row, p, cx))
            .child(div().h(px(54.)).child(heartbeat(row, p, p.raised)))
            .child(
                v_flex()
                    .gap_1()
                    .child(div().text_sm().child(row.reading.reason.clone()))
                    .children(also.into_iter().map(|text| div().text_xs().text_color(p.muted).child(text))),
            )
            .children(self.remedy(row).map(|(text, took)| {
                h_flex()
                    .items_start()
                    .gap_2()
                    .text_xs()
                    .text_color(p.muted)
                    .child(Icon::empty().path("icons/history.svg").size(px(13.)).mt(px(2.)))
                    .child(div().min_w_0().child(format!(
                        "Last time this got an agent moving again in {}: \"{}\"",
                        span(took),
                        brief(&text)
                    )))
            }))
            .when(live, |card| {
                card.children(
                    draft.map(|draft| {
                        Textarea::new(&draft.input).aria_label(format!("Message to {}", row.name)).text_sm()
                    }),
                )
                .when(silent, |card| {
                    let note = "It reads this only after the command ends. Stop the agent to get through sooner.";
                    card.child(div().text_xs().text_color(p.muted).child(note))
                })
                .child(
                    h_flex()
                        .flex_wrap()
                        .gap_2()
                        .child(button("send").primary().label("Send").on_click(cx.listener(move |this, _, _, cx| {
                            let text = this.drafts.get(&send).map(|draft| draft.input.read(cx).value().to_string());
                            this.send(&send, text.unwrap_or_default(), false, cx);
                        })))
                        .child(
                            button("stop")
                                .when(armed, |stop| stop.danger())
                                .label(if armed { "Press again to stop" } else { "Stop agent" })
                                .on_click(cx.listener(move |this, _, _, cx| this.stop(&stop, cx))),
                        )
                        .child(
                            button("rest")
                                .ghost()
                                .label("Leave it for 10 minutes")
                                .on_click(cx.listener(move |this, _, _, cx| this.rest(&rest, cx))),
                        )
                        .when(own, |row| {
                            row.child(
                                div().text_xs().text_color(p.muted).child("Your wording. It is not sent by itself."),
                            )
                        }),
                )
            })
            .into_any_element()
    }

    fn log(&self, p: Palette) -> Option<Div> {
        if self.sent.is_empty() {
            return None;
        }
        let moment = now();
        let lines = self.sent.iter().take(12).enumerate().map(|(ix, sent)| {
            let (color, outcome) = match (sent.helped, sent.came_back) {
                (Some(took), _) => (p.leaf, format!("Moving again after {}", span(took))),
                (_, true) => (p.coral, "The problem came back".into()),
                _ => (p.faint, "No progress yet".into()),
            };
            let by = if sent.alone { "sent by itself" } else { "sent by you" };
            v_flex()
                .id(("pulse-sent", ix))
                .gap_1()
                .py_2()
                .border_b_1()
                .border_color(p.line)
                .child(
                    h_flex()
                        .gap_2()
                        .text_xs()
                        .text_color(p.muted)
                        .child(div().min_w_0().truncate().text_color(p.text).child(sent.name.clone()))
                        .child(div().flex_none().child(format!("{by} {} ago", span(moment - sent.at))))
                        .child(div().flex_1())
                        .child(div().size(px(6.)).flex_none().rounded_full().bg(color))
                        .child(div().flex_none().child(outcome)),
                )
                .child(div().text_xs().text_color(p.muted).truncate().child(sent.text.clone()))
        });
        Some(
            v_flex()
                .pt_3()
                .px_4()
                .child(div().text_sm().font_semibold().child("Messages sent from here"))
                .children(lines),
        )
    }

    fn empty(&self, p: Palette) -> Div {
        v_flex()
            .py(px(72.))
            .items_center()
            .gap_2()
            .text_center()
            .child(Icon::empty().path("icons/activity.svg").size(px(28.)).text_color(p.faint))
            .child(div().text_sm().font_semibold().child("No agent is running"))
            .child(div().max_w(px(380.)).text_sm().text_color(p.muted).child(
                "Each running agent gets a trace here. One that repeats itself, undoes its own edits or goes silent moves to the top, with a message you can send.",
            ))
    }
}

fn brief(text: &str) -> String {
    let line = text.trim().lines().next().unwrap_or_default();
    if line.chars().count() <= 140 { line.to_owned() } else { line.chars().take(140).collect::<String>() + "..." }
}

impl Render for Pulse {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.drawn = true;
        if std::mem::take(&mut self.slow) && self.timer.is_some() {
            self.run_clock(Duration::ZERO, cx);
        }
        self.fill(window, cx);
        let p = Palette::of(cx);
        let past = !self.state.read(cx).is_live();
        let trouble = |row: &&Row| row.loaded && row.reading.steer.is_some() && !self.resting.contains_key(&row.id);
        let cards: Vec<_> = self.rows.iter().filter(trouble).map(|row| self.card(row, p, cx)).collect();
        let lines: Vec<_> = self.rows.iter().filter(|row| !trouble(row)).map(|row| self.line(row, p, cx)).collect();
        let (measure, narrow) = (cx.weak_entity(), self.narrow);
        v_flex()
            .id("pulse")
            .track_focus(&self.focus)
            .relative()
            .size_full()
            .child(
                canvas(
                    move |bounds, _, cx| {
                        let next = f32::from(bounds.size.width) < NARROW;
                        if next != narrow {
                            let measure = measure.clone();
                            cx.defer(move |cx| {
                                measure
                                    .update(cx, |this, cx| {
                                        this.narrow = next;
                                        cx.notify();
                                    })
                                    .ok();
                            });
                        }
                    },
                    |_, _, _, _| {},
                )
                .absolute()
                .size_full(),
            )
            .child(self.header(p, cx))
            .when(past, |panel| {
                panel.child(
                    div()
                        .flex_none()
                        .px_5()
                        .py_2()
                        .border_b_1()
                        .border_color(p.line)
                        .text_xs()
                        .text_color(p.amber)
                        .child("You are looking at the past. Go back to live to send messages."),
                )
            })
            .child(
                v_flex()
                    .id("pulse-list")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .p_4()
                    .gap_3()
                    .when(self.rows.is_empty(), |list| list.child(self.empty(p)))
                    .children(cards)
                    .when(!lines.is_empty(), |list| list.child(v_flex().children(lines)))
                    .children(self.log(p)),
            )
    }
}
