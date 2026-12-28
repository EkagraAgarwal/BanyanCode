//! What happened while the user was gone, and a mode that answers harmless requests meanwhile.

mod clock;
mod summary;
mod unattended;

use std::collections::HashSet;
use std::rc::Rc;
use std::time::Duration;

use banyan_client::lab::away::Waits;
use banyan_client::lab::away::report::{self, Report, Span, Topic};
use banyan_client::lab::away::rules::{self, Meter, Mode, Policy, Verdict};
use banyan_client::{Change, Id, Millis, PermissionReply};
use gpui_kit::component::button::Button;
use gpui_kit::component::input::{InputEvent, InputState};
use gpui_kit::component::{ActiveTheme, Selectable, Sizable, StyledExt, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{
    App, Context, Div, Entity, FocusHandle, Pixels, Point, SharedString, Subscription, Task, WeakEntity, Window, div,
    px,
};
use serde::{Deserialize, Serialize};

use super::{Badge, Feature, Lab, Nudge, Running, Tone};
use crate::settings::Settings;
use crate::state::{AppState, Signal, now};
use crate::theme::Palette;

pub const FEATURE: Feature = Feature {
    id: ID,
    name: "While you were away",
    about: "Leave the desk and come back to a short report: what finished, what failed, what waited for you and how much time that cost. Can also allow harmless requests while you are gone.",
    icon: "moon",
    key: "alt-w",
    start,
};

const ID: &str = "away";
const MINUTE: Millis = 60_000.0;
/// No key and no mouse for this long means the user left.
const QUIET: Millis = 5.0 * MINUTE;
/// A shorter absence is not worth a report.
const SHORT: Millis = 3.0 * MINUTE;
const MORNING: u32 = 6 * 60;
const KEPT: usize = 200;
const CARRY_ON: &str = "Someone will answer in the morning. Carry on with what does not need it.";
const UNSEEN: &str = "The whole command cannot be seen.";

fn start(state: Entity<AppState>, lab: WeakEntity<Lab>, window: &mut Window, cx: &mut App) -> Running {
    let view = cx.new(|cx| Away::new(state, lab, window, cx));
    super::focus_with(ID, view.read(cx).focus.clone(), cx);
    Running::new(view, |view: &Away, _| view.badge())
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Range {
    /// From when the user left to when they came back.
    Away(Span),
    Hour,
    Morning,
    Since(Millis),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Tab {
    Summary,
    Unattended,
}

/// What the user set up, kept in the settings.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
struct Options {
    policy: Policy,
    /// Send a line to an agent whose request is held.
    tell: bool,
    /// Open the report by itself when the user is back.
    open: bool,
    /// End unattended mode at a time instead of on return.
    timed: bool,
    until: String,
    limited: bool,
    budget: String,
}

impl Default for Options {
    fn default() -> Self {
        Self {
            policy: Policy::default(),
            tell: false,
            open: true,
            timed: false,
            until: "08:00".into(),
            limited: true,
            budget: "5".into(),
        }
    }
}

impl Options {
    fn load(cx: &App) -> Self {
        let stored = Settings::get(cx).lab_options.get(ID).cloned().unwrap_or_default();
        serde_json::from_value(stored).unwrap_or_default()
    }
}

/// One request that came in while unattended mode was on.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
struct Entry {
    request: String,
    session: Id,
    title: String,
    what: String,
    at: Millis,
    allowed: bool,
    /// The rule that let it through, or why it was held.
    reason: String,
}

/// Kept in a file, so a report can cover the time the app was closed.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
struct Memory {
    waits: Waits,
    log: Vec<Entry>,
    seen: Millis,
}

struct Away {
    state: Entity<AppState>,
    lab: WeakEntity<Lab>,
    focus: FocusHandle,
    tab: Tab,
    range: Range,
    /// The last absence, offered as a range.
    absence: Option<Span>,
    left: Option<Millis>,
    input_at: Millis,
    mouse: Point<Pixels>,
    options: Options,
    memory: Memory,
    saved: Millis,
    report: Rc<Report>,
    mode: Option<Mode>,
    meter: Meter,
    spent: f64,
    /// Sessions that were told to carry on, so each hears it once.
    told: HashSet<Id>,
    problem: Option<SharedString>,
    since: Entity<InputState>,
    command: Entity<InputState>,
    until: Entity<InputState>,
    budget: Entity<InputState>,
    refresh: Option<Task<()>>,
    _tick: Task<()>,
    _subscriptions: Vec<Subscription>,
}

impl Away {
    fn new(state: Entity<AppState>, lab: WeakEntity<Lab>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let options = Options::load(cx);
        let mut field = |placeholder: &'static str, value: String, window: &mut Window, cx: &mut Context<Self>| {
            cx.new(|cx| InputState::new(window, cx).placeholder(placeholder).default_value(value))
        };
        let since = field("09:30", String::new(), window, cx);
        let command = field("Start of a command, such as bun run test:e2e", String::new(), window, cx);
        let until = field("08:00", options.until.clone(), window, cx);
        let budget = field("5", options.budget.clone(), window, cx);
        let subscriptions = vec![
            cx.subscribe(&state, |this, _, signal, cx| this.follow(signal, cx)),
            cx.observe_window_activation(window, |this, window, cx| {
                if window.is_window_active() {
                    this.back(cx);
                } else {
                    this.left.get_or_insert_with(now);
                }
            }),
            cx.observe_keystrokes(|this, _, _, cx| this.touched(cx)),
            cx.subscribe(&since, |this, _, event, cx| {
                if matches!(event, InputEvent::PressEnter { .. }) {
                    this.pick_since(cx);
                }
            }),
            cx.subscribe_in(&command, window, |this, _, event, window, cx| {
                if matches!(event, InputEvent::PressEnter { .. }) {
                    this.add_command(window, cx);
                }
            }),
            cx.subscribe(&until, |this, input, event, cx| {
                if *event == InputEvent::Change {
                    let value = input.read(cx).value().to_string();
                    this.change(cx, |options| options.until = value);
                }
            }),
            cx.subscribe(&budget, |this, input, event, cx| {
                if *event == InputEvent::Change {
                    let value = input.read(cx).value().to_string();
                    this.change(cx, |options| options.budget = value);
                }
            }),
        ];
        let tick = cx.spawn_in(window, async move |this, cx| {
            loop {
                let Ok(wait) = this.update(cx, |this, _| if this.busy() { 5 } else { 20 }) else { return };
                cx.background_executor().timer(Duration::from_secs(wait)).await;
                if this.update_in(cx, |this, window, cx| this.tick(window, cx)).is_err() {
                    return;
                }
            }
        });
        let demo = state.read(cx).demo.is_some();
        let mut this = Self {
            state,
            lab,
            focus: cx.focus_handle(),
            tab: Tab::Summary,
            range: Range::Hour,
            absence: None,
            left: None,
            input_at: now(),
            mouse: window.mouse_position(),
            options,
            memory: Memory::default(),
            saved: 0.0,
            report: Rc::new(empty()),
            mode: None,
            meter: Meter::default(),
            spent: 0.0,
            told: HashSet::new(),
            problem: None,
            since,
            command,
            until,
            budget,
            refresh: None,
            _tick: tick,
            _subscriptions: subscriptions,
        };
        if demo {
            this.rebuild(cx);
        } else {
            this.restore(cx);
        }
        this
    }

    /// Reads what an earlier run of the app left. The demo keeps nothing.
    fn restore(&mut self, cx: &mut Context<Self>) {
        let read = cx.background_executor().spawn(async move {
            let text = std::fs::read_to_string(super::file(ID)?).ok()?;
            serde_json::from_str::<Memory>(&text).ok()
        });
        cx.spawn(async move |this, cx| {
            let stored = read.await;
            this.update(cx, |this, cx| {
                if let Some(mut stored) = stored {
                    stored.waits.close(stored.seen);
                    stored.waits.0.append(&mut this.memory.waits.0);
                    stored.log.append(&mut this.memory.log);
                    let span = Span { from: stored.seen, to: now() };
                    if stored.seen > 0.0 && span.length() >= SHORT {
                        this.absence = Some(span);
                        this.range = Range::Away(span);
                    }
                    this.memory = stored;
                }
                this.rebuild(cx);
            })
            .ok();
        })
        .detach();
    }

    fn save(&mut self, cx: &mut Context<Self>) {
        if self.state.read(cx).demo.is_some() {
            return;
        }
        self.saved = now();
        self.memory.seen = self.left.unwrap_or(self.saved);
        let extra = self.memory.log.len().saturating_sub(KEPT);
        self.memory.log.drain(..extra);
        let Some((path, text)) = super::file(ID).zip(serde_json::to_string(&self.memory).ok()) else { return };
        cx.background_executor()
            .spawn(async move {
                if let Err(error) = std::fs::write(&path, text) {
                    tracing::warn!(%error, "could not save the away log");
                }
            })
            .detach();
    }

    /// Whether the clock has to look more often: to notice a return, or the end of unattended mode.
    fn busy(&self) -> bool {
        self.left.is_some() || self.mode.is_some()
    }

    fn tick(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (mouse, now) = (window.mouse_position(), now());
        if mouse != self.mouse {
            self.mouse = mouse;
            self.touched(cx);
        } else if self.left.is_none() && now - self.input_at >= QUIET {
            self.left = Some(self.input_at);
        }
        if self.mode.is_some() {
            self.sort(cx);
        }
        if now - self.saved >= MINUTE {
            self.save(cx);
        }
    }

    fn touched(&mut self, cx: &mut Context<Self>) {
        self.input_at = now();
        if self.left.is_some() {
            self.back(cx);
        }
    }

    fn back(&mut self, cx: &mut Context<Self>) {
        let to = now();
        self.input_at = to;
        let Some(from) = self.left.take() else { return };
        let span = Span { from, to };
        if span.length() < SHORT {
            return;
        }
        if self.mode.as_ref().is_some_and(|mode| mode.until.is_none()) {
            self.stop(cx);
        }
        self.absence = Some(span);
        self.range = Range::Away(span);
        self.tab = Tab::Summary;
        self.load(cx);
        self.rebuild(cx);
        self.save(cx);
        if self.options.open && !(self.report.lines.is_empty() && self.report.folders.is_empty()) {
            let lab = self.lab.clone();
            cx.defer(move |cx| {
                lab.update(cx, |lab, cx| {
                    if !lab.is_open() {
                        lab.open = Some(ID);
                        cx.notify();
                    }
                })
                .ok();
            });
        }
    }

    fn follow(&mut self, signal: &Signal, cx: &mut Context<Self>) {
        let soon = match signal {
            Signal::Store(Change::Permissions | Change::Forms) => {
                let at = now();
                self.memory.waits.sync(&self.state.read(cx).store, at);
                self.sort(cx);
                300
            }
            Signal::Store(Change::Sessions | Change::Session(_)) | Signal::Playhead => 600,
            Signal::Store(Change::Transcript(_) | Change::Message { .. }) => {
                if self.mode.is_some() && self.memory.log.iter().any(|entry| entry.reason == UNSEEN) {
                    self.sort(cx);
                }
                2_000
            }
            _ => return,
        };
        if self.refresh.is_some() {
            return;
        }
        self.refresh = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(Duration::from_millis(soon)).await;
            this.update(cx, |this, cx| {
                this.refresh = None;
                this.rebuild(cx);
            })
            .ok();
        }));
    }

    fn span(&self, moment: Millis) -> Span {
        match self.range {
            Range::Away(span) => span,
            Range::Hour => Span { from: moment - 60.0 * MINUTE, to: moment },
            Range::Morning => Span { from: clock::last(MORNING, moment), to: moment },
            Range::Since(from) => Span { from, to: moment.max(from) },
        }
    }

    fn rebuild(&mut self, cx: &mut Context<Self>) {
        let at = now();
        let state = self.state.read(cx);
        self.memory.waits.sync(&state.store, at);
        let span = self.span(state.moment());
        let next = report::report(&state.store, &self.memory.waits, span, &|moment| clock::at(moment, at));
        if *self.report != next {
            self.report = Rc::new(next);
            cx.notify();
        }
    }

    /// Fetches the steps of every session that did something in the range.
    fn load(&mut self, cx: &mut Context<Self>) {
        self.state.update(cx, |state, cx| {
            let span = self.span(state.moment());
            let active = state.store.sessions.values().filter(|session| session.info.time.updated >= span.from);
            for id in active.map(|session| session.info.id.clone()).take(40).collect::<Vec<_>>() {
                state.watch(id, cx);
            }
        });
    }

    fn pick(&mut self, range: Range, cx: &mut Context<Self>) {
        self.range = range;
        self.problem = None;
        self.load(cx);
        self.rebuild(cx);
        cx.notify();
    }

    fn pick_since(&mut self, cx: &mut Context<Self>) {
        match clock::parse(&self.since.read(cx).value()) {
            Some(minutes) => self.pick(Range::Since(clock::last(minutes, now())), cx),
            None => {
                self.problem = Some("Write a time such as 09:30.".into());
                cx.notify();
            }
        }
    }

    fn change(&mut self, cx: &mut Context<Self>, edit: impl FnOnce(&mut Options)) {
        edit(&mut self.options);
        self.problem = None;
        if let Ok(value) = serde_json::to_value(&self.options) {
            Settings::change(cx, |settings| {
                settings.lab_options.insert(ID.to_owned(), value);
            });
        }
        cx.notify();
    }

    fn add_command(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let text = self.command.read(cx).value().trim().to_owned();
        match rules::check_rule(&text) {
            Ok(_) => {
                self.command.update(cx, |input, cx| input.set_value("", window, cx));
                self.change(cx, |options| {
                    if !options.policy.commands.contains(&text) {
                        options.policy.commands.push(text);
                    }
                });
            }
            Err(why) => {
                self.problem = Some(why.into());
                cx.notify();
            }
        }
    }

    /// The mode the user set up, or what is wrong with it.
    fn plan(&self) -> Result<Mode, SharedString> {
        let since = now();
        let until = match clock::parse(&self.options.until) {
            _ if !self.options.timed => None,
            Some(minutes) => Some(clock::next(minutes, since)),
            None => return Err("Write an end time such as 08:00.".into()),
        };
        let budget = match self.options.budget.trim().trim_start_matches('$').parse::<f64>() {
            _ if !self.options.limited => None,
            Ok(budget) if budget.is_finite() && budget > 0.0 => Some(budget),
            _ => return Err("Write a budget in dollars, such as 5.".into()),
        };
        Ok(Mode { since, until, budget })
    }

    fn begin(&mut self, mode: Mode, cx: &mut Context<Self>) {
        self.meter = Meter::default();
        self.spent = 0.0;
        self.told.clear();
        self.mode = Some(mode);
        self.sort(cx);
        self.announce(cx);
        cx.notify();
    }

    fn stop(&mut self, cx: &mut Context<Self>) {
        let Some(mode) = self.mode.take() else { return };
        let lab = self.lab.clone();
        cx.defer(move |cx| {
            lab.update(cx, |lab, cx| lab.withdraw(&key(&mode), cx)).ok();
        });
        self.save(cx);
        cx.notify();
    }

    /// Answers what the rules allow and writes down why the rest is held.
    fn sort(&mut self, cx: &mut Context<Self>) {
        let at = now();
        let Some(mode) = self.mode.clone() else { return };
        if mode.ended(at) {
            return self.stop(cx);
        }
        let state = self.state.read(cx);
        self.spent = self.meter.spent(&state.store, mode.since);
        let over = mode.over(self.spent);
        let known = |id: &str| {
            self.memory.log.iter().any(|entry| entry.request == id && (entry.allowed || entry.reason != UNSEEN))
        };
        let title = |id: &Id| {
            state
                .store
                .session(id)
                .and_then(|session| session.info.title.clone())
                .unwrap_or_else(|| "Untitled session".into())
        };
        let mut fresh: Vec<Entry> = Vec::new();
        for ask in state.store.permissions.iter().filter(|ask| !known(&ask.id)) {
            let calls = rules::calls(&state.store, ask);
            let folder = state.store.session(&ask.session).map(|session| session.info.location.directory.as_str());
            let verdict = if over {
                Verdict::Hold { why: "The budget is spent.".into() }
            } else {
                rules::judge(ask, &calls, folder.unwrap_or_default(), &self.options.policy)
            };
            let (allowed, reason) = match verdict {
                Verdict::Allow { rule } => (true, rule),
                Verdict::Hold { why } => (false, why),
            };
            fresh.push(Entry {
                request: ask.id.clone(),
                session: ask.session.clone(),
                title: title(&ask.session),
                what: rules::subject(ask, &calls),
                at,
                allowed,
                reason,
            });
        }
        for form in state.store.forms.iter().filter(|form| !known(&form.id)) {
            fresh.push(Entry {
                request: form.id.clone(),
                session: form.session.clone(),
                title: title(&form.session),
                what: form.title.clone(),
                at,
                allowed: false,
                reason: "Questions always wait for you.".into(),
            });
        }
        fresh.retain(|entry| entry.allowed || !self.memory.log.iter().any(|known| known.request == entry.request));
        if fresh.is_empty() {
            return;
        }
        for entry in fresh {
            self.memory.log.retain(|known| known.request != entry.request);
            if entry.allowed {
                self.state.update(cx, |state, cx| {
                    state.lab_permission(&entry.session, &entry.request, PermissionReply::Once, None, cx);
                });
            } else if self.options.tell && !over && self.told.insert(entry.session.clone()) {
                self.state.update(cx, |state, cx| state.steer(&entry.session, CARRY_ON.into(), cx));
            }
            self.memory.log.push(entry);
        }
        self.announce(cx);
        self.save(cx);
        cx.notify();
    }

    /// The line above the stage that says the mode is on.
    fn announce(&self, cx: &mut Context<Self>) {
        let Some(mode) = self.mode.clone() else { return };
        let (held, allowed) = self.counts(&mode, cx);
        let latest = self.memory.log.iter().rev().find(|entry| !entry.allowed).map(|entry| entry.session.clone());
        let state = self.state.read(cx);
        let Some(session) = latest.or_else(|| state.shown().cloned()) else { return };
        let end = ends(&mode);
        let text = format!("Unattended mode is on {end}. {held} held for you, {allowed} allowed.").into();
        let nudge = Nudge { key: key(&mode), feature: ID, tone: Tone::Info, text, session, steer: None };
        let lab = self.lab.clone();
        cx.defer(move |cx| {
            lab.update(cx, |lab, cx| lab.offer(nudge, cx)).ok();
        });
    }

    fn counts(&self, mode: &Mode, cx: &App) -> (usize, usize) {
        let recent = || self.memory.log.iter().filter(|entry| entry.at >= mode.since);
        (
            recent().filter(|entry| !entry.allowed && self.open(entry, cx)).count(),
            recent().filter(|entry| entry.allowed).count(),
        )
    }

    /// Whether a held request still waits for an answer.
    fn open(&self, entry: &Entry, cx: &App) -> bool {
        let store = &self.state.read(cx).store;
        store.permissions.iter().any(|ask| ask.id == entry.request)
            || store.forms.iter().any(|form| form.id == entry.request)
    }

    fn badge(&self) -> Option<Badge> {
        let waiting = |entry: &&Entry| {
            !entry.allowed && self.memory.waits.0.iter().any(|wait| wait.id == entry.request && wait.to.is_none())
        };
        let held = self.memory.log.iter().filter(waiting).count();
        if held > 0 {
            return Some(Badge { count: held, tone: Tone::Warn });
        }
        matches!(self.range, Range::Away(_)).then(|| {
            let news = self.report.lines.iter().filter(|line| line.topic != Topic::Working).count();
            Badge { count: news, tone: Tone::Info }
        })
    }

    fn head(&self, p: Palette, cx: &mut Context<Self>) -> Div {
        let on = self.mode.is_some();
        let tab = |id: &'static str, label: &'static str, tab: Tab, cx: &mut Context<Self>| {
            Button::new(id).small().outline().selected(self.tab == tab).label(label).on_click(cx.listener(
                move |this, _, _, cx| {
                    this.tab = tab;
                    this.problem = None;
                    cx.notify();
                },
            ))
        };
        h_flex()
            .flex_none()
            .flex_wrap()
            .gap_3()
            .px_5()
            .py_3()
            .border_b_1()
            .border_color(p.line)
            .child(div().flex_1().min_w(px(170.)).font_semibold().child(FEATURE.name))
            .child(h_flex().gap_1().child(tab("away-summary", "Summary", Tab::Summary, cx)).child(tab(
                "away-unattended",
                if on { "Unattended: on" } else { "Unattended" },
                Tab::Unattended,
                cx,
            )))
    }
}

impl Render for Away {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = Palette::of(cx);
        let body = match self.tab {
            Tab::Summary => self.summary(p, cx),
            Tab::Unattended => self.unattended(p, cx),
        };
        v_flex()
            .id("away")
            .track_focus(&self.focus)
            .size_full()
            .bg(Palette::sheer(p.bg, cx))
            .text_color(p.text)
            .child(self.head(p, cx))
            .children(self.banner(p, cx))
            .child(
                div()
                    .id("away-body")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .child(v_flex().w_full().max_w(px(900.)).mx_auto().px_5().py_4().gap_5().child(body)),
            )
    }
}

fn empty() -> Report {
    Report {
        span: Span { from: 0.0, to: 0.0 },
        headline: String::new(),
        lines: Vec::new(),
        lanes: Vec::new(),
        gap: None,
        lost: None,
        folders: Vec::new(),
        files: 0,
        spent: 0.0,
        partial: 0,
    }
}

fn key(mode: &Mode) -> String {
    format!("away:{}", mode.since)
}

fn ends(mode: &Mode) -> String {
    mode.until.map_or_else(|| "until you are back".into(), |until| format!("until {}", clock::at(until, mode.since)))
}

fn section(title: impl Into<SharedString>, note: Option<SharedString>, p: Palette) -> Div {
    v_flex().w_full().gap_2().child(
        h_flex()
            .gap_2()
            .child(div().text_sm().font_semibold().child(title.into()))
            .children(note.map(|note| div().text_xs().text_color(p.muted).child(note))),
    )
}

fn mono(cx: &App) -> Div {
    div().font_family(cx.theme().mono_font_family.clone()).text_size(cx.theme().mono_font_size)
}
