//! Layout rules: "when an agent needs an answer, show the chat". The user builds them from two
//! choices. A rule never moves the view while the user is busy, and says what it did with an undo.

use std::collections::{BTreeMap, BTreeSet};
use std::time::Duration;

use banyan_client::store::Store;
use banyan_client::{Change, Id, Millis, RunState};
use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::dialog::Dialog;
use gpui_kit::component::menu::{DropdownMenu, PopupMenuItem};
use gpui_kit::component::switch::Switch;
use gpui_kit::component::{Icon, Selectable, Sizable, WindowExt, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{
    AnyElement, App, Context, Entity, Global, MouseDownEvent, MouseMoveEvent, ScrollWheelEvent, SharedString,
    Subscription, Task, Window, canvas, div, px,
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::own::{self, Command, Feature, RunCommand};
use crate::settings::Settings;
use crate::state::{AppState, Signal, Stage, now};
use crate::theme::Palette;

const KEY: &str = "rules";
/// Where saved layouts live. Only their names are read here.
const LAYOUTS: &str = "layouts";
const SPLIT: &str = "split";

pub const FEATURE: Feature = Feature {
    key: KEY,
    name: "Layout rules",
    line: "Let the window arrange itself: when something happens, then do this. You write the rules.",
    commands: &[
        Command { id: "rules", label: "Layout rules", run: open },
        Command { id: "rules-back", label: "Put back what the rules changed", run: put_back },
    ],
    open: Some(open),
    start: Some(start),
    overlay: Some(overlay),
    ..Feature::EMPTY
};

const NARROW: f32 = 1100.0;
/// Changes that arrive together are looked at once.
const GATHER: f64 = 90.0;
/// An action waits this long for a quiet moment and is then dropped as old news.
const STALE: f64 = 120_000.0;
/// The same rule does not act again within this time.
const COOL: f64 = 15_000.0;
const COOL_BY_HAND: f64 = 1_000.0;
const LINE_STAYS: f64 = 9_000.0;
const QUIET_CHOICES: [u32; 4] = [3, 5, 10, 30];

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
enum When {
    NeedsAnswer,
    Answered,
    Finishes,
    Fails,
    Subagent,
    Narrow,
    Wide,
    Review,
    Past,
    Live,
}

impl When {
    const ALL: [(Self, &'static str); 10] = [
        (Self::NeedsAnswer, "an agent needs an answer"),
        (Self::Answered, "all questions are answered"),
        (Self::Finishes, "a run finishes"),
        (Self::Fails, "a run fails"),
        (Self::Subagent, "a subagent starts"),
        (Self::Narrow, "the window gets narrow"),
        (Self::Wide, "the window gets wide"),
        (Self::Review, "I open Review"),
        (Self::Past, "I move the time bar"),
        (Self::Live, "I go back to live"),
    ];

    fn label(self) -> &'static str {
        Self::ALL.iter().find(|(when, _)| *when == self).map_or("", |(_, label)| label)
    }

    /// The user did it with their own hands, so acting at once is what they asked for.
    fn by_hand(self) -> bool {
        matches!(self, Self::Answered | Self::Narrow | Self::Wide | Self::Review | Self::Past | Self::Live)
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
enum Then {
    ShowChat,
    HideChat,
    Review,
    Agents,
    Grove,
    HideSessions,
    ShowSessions,
    /// Use the saved layout with this name.
    Layout(String),
    PutBack,
}

impl Then {
    const FIXED: [Self; 8] = [
        Self::ShowChat,
        Self::HideChat,
        Self::Review,
        Self::Agents,
        Self::Grove,
        Self::HideSessions,
        Self::ShowSessions,
        Self::PutBack,
    ];

    fn label(&self) -> String {
        match self {
            Self::ShowChat => "show the chat".into(),
            Self::HideChat => "hide the chat".into(),
            Self::Review => "go to Review".into(),
            Self::Agents => "go to Agents".into(),
            Self::Grove => "go to the grove".into(),
            Self::HideSessions => "hide the sessions list".into(),
            Self::ShowSessions => "show the sessions list".into(),
            Self::Layout(name) => format!("use layout {name}"),
            Self::PutBack => "put things back".into(),
        }
    }

    fn done(&self) -> String {
        match self {
            Self::ShowChat => "Opened the chat.".into(),
            Self::HideChat => "Closed the chat.".into(),
            Self::Review => "Went to Review.".into(),
            Self::Agents => "Went to Agents.".into(),
            Self::Grove => "Went to the grove.".into(),
            Self::HideSessions => "Hid the sessions list.".into(),
            Self::ShowSessions => "Opened the sessions list.".into(),
            Self::Layout(name) => format!("Switched to {name}."),
            Self::PutBack => "Put things back.".into(),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
struct Rule {
    when: When,
    then: Then,
    #[serde(default = "yes")]
    active: bool,
}

fn yes() -> bool {
    true
}

impl Rule {
    fn new(when: When, then: Then) -> Self {
        Self { when, then, active: true }
    }
}

fn suggestions() -> [Rule; 4] {
    [
        Rule::new(When::NeedsAnswer, Then::ShowChat),
        Rule::new(When::Finishes, Then::Review),
        Rule::new(When::Narrow, Then::HideSessions),
        Rule::new(When::Wide, Then::PutBack),
    ]
}

#[derive(Clone, Debug, PartialEq)]
struct Options {
    rules: Vec<Rule>,
    /// Seconds without a touch before a rule may move the view.
    quiet: u32,
}

fn options(settings: &Settings) -> Options {
    let stored = settings.extras.get(KEY);
    let rules = stored.and_then(|stored| stored.get("rules")).and_then(Value::as_array);
    // One rule this version does not know costs only itself.
    let rules = rules.into_iter().flatten().filter_map(|rule| serde_json::from_value(rule.clone()).ok()).collect();
    let quiet = stored.and_then(|stored| stored.get("quiet")).and_then(Value::as_u64).unwrap_or(5);
    Options { rules, quiet: quiet.clamp(1, 600) as u32 }
}

fn change(cx: &mut App, edit: impl FnOnce(&mut Options)) {
    let mut next = options(Settings::get(cx));
    edit(&mut next);
    Settings::change(cx, |settings| {
        own::set_options(settings, KEY, &json!({ "rules": next.rules, "quiet": next.quiet }));
    });
}

/// What the rules look at, in the open session only.
#[derive(Clone, Debug, Default, PartialEq)]
struct Sample {
    session: Option<Id>,
    waiting: BTreeSet<String>,
    running: bool,
    failed: bool,
    /// Subagents at work that were made after the session was opened here.
    agents: BTreeSet<Id>,
    narrow: bool,
    review: bool,
    past: bool,
}

impl Sample {
    fn take(store: &Store, family: &[Id], since: Millis) -> Self {
        let root = family.first().and_then(|id| store.session(id));
        let permissions = store.permissions.iter().map(|ask| (&ask.id, &ask.session));
        let forms = store.forms.iter().map(|form| (&form.id, &form.session));
        Self {
            session: family.first().cloned(),
            waiting: permissions
                .chain(forms)
                .filter(|(_, session)| family.contains(session))
                .map(|(id, _)| id.to_string())
                .collect(),
            running: root.is_some_and(|root| root.run.is_live()),
            failed: root.is_some_and(|root| root.run == RunState::Failed),
            agents: family
                .iter()
                .skip(1)
                .filter_map(|id| store.session(id))
                .filter(|agent| agent.run.is_live() && agent.info.time.created >= since)
                .map(|agent| agent.info.id.clone())
                .collect(),
            ..Self::default()
        }
    }

    /// Whether the reason for a rule still stands after waiting for a quiet moment.
    fn still(&self, when: When) -> bool {
        match when {
            When::NeedsAnswer => !self.waiting.is_empty(),
            When::Finishes | When::Fails => !self.running,
            _ => true,
        }
    }
}

/// What happened between two samples. Opening another session is not an event.
fn events(last: &Sample, next: &Sample) -> Vec<When> {
    let mut events = Vec::new();
    let mut add = |happened: bool, when: When| {
        if happened {
            events.push(when);
        }
    };
    if last.session == next.session {
        add(!next.waiting.is_subset(&last.waiting), When::NeedsAnswer);
        add(!last.waiting.is_empty() && next.waiting.is_empty(), When::Answered);
        let ended = last.running && !next.running;
        add(ended && !next.failed, When::Finishes);
        add(ended && next.failed, When::Fails);
        add(!next.agents.is_subset(&last.agents), When::Subagent);
        add(!last.past && next.past, When::Past);
        add(last.past && !next.past, When::Live);
    }
    add(!last.narrow && next.narrow, When::Narrow);
    add(last.narrow && !next.narrow, When::Wide);
    add(!last.review && next.review, When::Review);
    events
}

/// Turns changes into actions: once per change, never twice in a row, and never while the user is busy.
#[derive(Default)]
struct Engine {
    last: Option<Sample>,
    acted: Vec<(Rule, f64)>,
    waiting: Vec<(Rule, f64)>,
}

impl Engine {
    /// `idle` is how long ago the user last touched the app, in milliseconds like `at`.
    fn step(&mut self, options: &Options, next: Sample, at: f64, idle: f64) -> Vec<Rule> {
        let events = self.last.as_ref().map(|last| events(last, &next)).unwrap_or_default();
        self.acted.retain(|(rule, when)| at - when < if rule.when.by_hand() { COOL_BY_HAND } else { COOL });
        self.waiting.retain(|(rule, since)| {
            at - since < STALE && next.still(rule.when) && options.rules.contains(rule)
        });
        let mut act = Vec::new();
        for rule in options.rules.iter().filter(|rule| rule.active && events.contains(&rule.when)) {
            let known = self.acted.iter().chain(&self.waiting).any(|(other, _)| other == rule);
            if known || act.contains(rule) {
                continue;
            }
            if rule.when.by_hand() {
                act.push(rule.clone());
            } else {
                self.waiting.push((rule.clone(), at));
            }
        }
        if idle >= f64::from(options.quiet) * 1000.0 {
            act.extend(self.waiting.drain(..).map(|(rule, _)| rule));
        }
        self.acted.extend(act.iter().map(|rule| (rule.clone(), at)));
        self.last = Some(next);
        act
    }

    /// Takes the window as it is after an action, so what a rule did cannot set off another.
    fn settle(&mut self, next: Sample) {
        self.last = Some(next);
    }

    /// Milliseconds until a waiting action may run.
    fn due(&self, options: &Options, idle: f64) -> Option<f64> {
        (!self.waiting.is_empty()).then(|| (f64::from(options.quiet) * 1000.0 - idle).max(GATHER))
    }
}

/// How the window is arranged, by name of each part.
type Arrangement = BTreeMap<&'static str, Value>;
/// Parts that a rule changed: how each was before and what the rule made of it.
type Changes = BTreeMap<&'static str, (Value, Value)>;

fn arrangement(settings: &Settings, stage: Stage) -> Arrangement {
    let stage = Stage::ALL.iter().position(|(known, _)| *known == stage).unwrap_or_default();
    BTreeMap::from([
        ("stage", json!(stage)),
        ("sessions", json!(settings.show_sessions)),
        ("chat", json!(settings.show_chat)),
        ("timeline", json!(settings.show_timeline)),
        ("chat-width", json!(settings.chat_width)),
        ("density", json!(settings.density)),
        ("scheme", json!(settings.scheme)),
        ("split", settings.extras.get(SPLIT).cloned().unwrap_or_default()),
    ])
}

fn changes(before: &Arrangement, after: &Arrangement) -> Changes {
    before
        .iter()
        .filter_map(|(part, old)| {
            let new = after.get(part)?;
            (old != new).then(|| (*part, (old.clone(), new.clone())))
        })
        .collect()
}

/// Adds a later rule's changes, and keeps how things were before the first one.
fn remember(kept: &mut Changes, more: Changes) {
    for (part, (before, after)) in more {
        match kept.get_mut(part) {
            Some(known) => known.1 = after,
            None => {
                kept.insert(part, (before, after));
            }
        }
    }
    kept.retain(|_, (before, after)| before != after);
}

/// What to put back: only the parts that still are as the rules left them.
fn untouched(kept: &Changes, now: &Arrangement) -> Arrangement {
    kept.iter()
        .filter(|(part, (_, after))| now.get(*part) == Some(after))
        .map(|(part, (before, _))| (*part, before.clone()))
        .collect()
}

fn arrange(settings: &mut Settings, parts: &Arrangement) {
    let flag = |part: &str, old: bool| parts.get(part).and_then(Value::as_bool).unwrap_or(old);
    settings.show_sessions = flag("sessions", settings.show_sessions);
    settings.show_chat = flag("chat", settings.show_chat);
    settings.show_timeline = flag("timeline", settings.show_timeline);
    if let Some(width) = parts.get("chat-width").and_then(Value::as_f64) {
        settings.chat_width = width as f32;
    }
    if let Some(density) = parts.get("density").and_then(|value| serde_json::from_value(value.clone()).ok()) {
        settings.density = density;
    }
    if let Some(scheme) = parts.get("scheme").and_then(Value::as_str) {
        settings.scheme = scheme.to_owned();
    }
    match parts.get("split") {
        Some(Value::Null) => {
            settings.extras.remove(SPLIT);
        }
        Some(split) => {
            settings.extras.insert(SPLIT.into(), split.clone());
        }
        None => {}
    }
}

/// The names of the saved layouts, in the order of their shortcuts.
fn layout_names(settings: &Settings) -> Vec<String> {
    if !own::is_on(settings, LAYOUTS) {
        return Vec::new();
    }
    let items = settings.extras.get(LAYOUTS).and_then(|layouts| layouts.get("items")).and_then(Value::as_array);
    let name = |item: &Value| item.get("name").and_then(Value::as_str).map(ToOwned::to_owned);
    items.into_iter().flatten().filter_map(name).take(9).collect()
}

/// The small line that says what a rule just did.
struct Line {
    text: SharedString,
    changes: Changes,
    until: f64,
}

struct Rules {
    engine: Engine,
    touched: f64,
    narrow: bool,
    /// When the open session was opened, to tell new subagents from ones that load late.
    since: Millis,
    /// Everything the rules changed and have not put back.
    kept: Changes,
    /// A rule is acting: changes seen now are its own.
    acting: bool,
    line: Option<Line>,
    check: Option<(f64, Task<()>)>,
    hide: Option<Task<()>>,
}

impl Global for Rules {}

fn is_on(cx: &App) -> bool {
    own::is_on(Settings::get(cx), KEY)
}

fn touch(cx: &mut App) {
    cx.global_mut::<Rules>().touched = now();
}

fn start(state: &Entity<AppState>, window: &mut Window, cx: &mut App) {
    cx.set_global(Rules {
        engine: Engine::default(),
        touched: now(),
        narrow: false,
        since: now(),
        kept: Changes::new(),
        acting: false,
        line: None,
        check: None,
        hide: None,
    });
    cx.intercept_keystrokes(|_, _, cx| touch(cx)).detach();
    window
        .subscribe(state, cx, |state, signal, window, cx| {
            let matters = matches!(
                signal,
                Signal::Active
                    | Signal::Stage
                    | Signal::Playhead
                    | Signal::Store(Change::Sessions | Change::Session(_) | Change::Permissions | Change::Forms)
            );
            if !matters || !is_on(cx) {
                return;
            }
            let opened = cx.global::<Rules>().engine.last.as_ref().map(|last| &last.session)
                != Some(&state.read(cx).active);
            if *signal == Signal::Active && opened {
                cx.global_mut::<Rules>().since = now();
            }
            check_in(&state, GATHER, *signal == Signal::Stage, window, cx);
        })
        .detach();
    let (state, mut was) = (state.clone(), false);
    let was = std::cell::Cell::new(std::mem::take(&mut was));
    window
        .observe_global::<Settings>(cx, move |window, cx| {
            let on = is_on(cx);
            if was.replace(on) == on {
                return;
            }
            // Whatever happened while the rules were off is not theirs to act on.
            let rules = cx.global_mut::<Rules>();
            (rules.engine, rules.line, rules.kept, rules.since) = (Engine::default(), None, Changes::new(), now());
            if on {
                check_in(&state, GATHER, true, window, cx);
            }
        })
        .detach();
}

/// Looks at the state after `delay` milliseconds. An earlier look that is already planned is kept.
fn check_in(state: &Entity<AppState>, delay: f64, restart: bool, window: &mut Window, cx: &mut App) {
    let due = now() + delay;
    if !restart && cx.global::<Rules>().check.as_ref().is_some_and(|(planned, _)| *planned <= due) {
        return;
    }
    let state = state.clone();
    let task = window.spawn(cx, async move |cx| {
        cx.background_executor().timer(Duration::from_millis(delay as u64)).await;
        cx.update(|window, cx| {
            cx.global_mut::<Rules>().check = None;
            check(&state, window, cx);
        })
        .ok();
    });
    cx.global_mut::<Rules>().check = Some((due, task));
}

fn sample(state: &Entity<AppState>, window: &Window, cx: &App) -> Sample {
    let state = state.read(cx);
    Sample {
        narrow: f32::from(window.viewport_size().width) < NARROW,
        review: state.stage == Stage::Review,
        past: state.playhead.is_some(),
        ..Sample::take(&state.store, &state.family(), cx.global::<Rules>().since)
    }
}

fn check(state: &Entity<AppState>, window: &mut Window, cx: &mut App) {
    if !is_on(cx) || cx.global::<Rules>().acting {
        return;
    }
    let (options, next) = (options(Settings::get(cx)), sample(state, window, cx));
    // A dialog is something the user is in the middle of.
    if window.has_active_dialog(cx) {
        touch(cx);
    }
    let at = now();
    let rules = cx.global_mut::<Rules>();
    let idle = at - rules.touched;
    let act = rules.engine.step(&options, next, at, idle);
    let due = rules.engine.due(&options, idle);
    if let Some(due) = due {
        check_in(state, due, false, window, cx);
    }
    perform(state, act, window, cx);
}

fn perform(state: &Entity<AppState>, act: Vec<Rule>, window: &mut Window, cx: &mut App) {
    if act.is_empty() {
        return;
    }
    let before = arrangement(Settings::get(cx), state.read(cx).stage);
    cx.global_mut::<Rules>().acting = true;
    let puts_back = act.iter().any(|rule| rule.then == Then::PutBack);
    for rule in &act {
        run(state, &rule.then, cx);
    }
    let state = state.clone();
    window
        .spawn(cx, async move |cx| {
            // A layout is switched by its own command, which runs a moment later.
            cx.background_executor().timer(Duration::from_millis(60)).await;
            cx.update(|window, cx| {
                let next = sample(&state, window, cx);
                let after = arrangement(Settings::get(cx), state.read(cx).stage);
                let rules = cx.global_mut::<Rules>();
                rules.acting = false;
                rules.engine.settle(next);
                let done = changes(&before, &after);
                if done.is_empty() {
                    return;
                }
                if puts_back {
                    rules.kept.clear();
                } else {
                    remember(&mut rules.kept, done.clone());
                }
                let mut why = act[0].when.label().to_owned();
                if let Some(first) = why.get_mut(0..1) {
                    first.make_ascii_uppercase();
                }
                let what: Vec<String> = act.iter().map(|rule| rule.then.done()).collect();
                say(format!("{why}. {}", what.join(" ")), done, window, cx);
            })
            .ok();
        })
        .detach();
}

fn run(state: &Entity<AppState>, then: &Then, cx: &mut App) {
    let show = |stage: Stage, cx: &mut App| {
        if state.read(cx).stage != stage {
            state.update(cx, |state, cx| state.show(stage, cx));
        }
    };
    match then {
        Then::ShowChat => Settings::change(cx, |settings| settings.show_chat = true),
        Then::HideChat => Settings::change(cx, |settings| settings.show_chat = false),
        Then::HideSessions => Settings::change(cx, |settings| settings.show_sessions = false),
        Then::ShowSessions => Settings::change(cx, |settings| settings.show_sessions = true),
        Then::Review => show(Stage::Review, cx),
        Then::Agents => show(Stage::Fleet, cx),
        Then::Grove => show(Stage::Grove, cx),
        Then::Layout(name) => {
            let Some(at) = layout_names(Settings::get(cx)).iter().position(|known| known == name) else { return };
            cx.dispatch_action(&RunCommand(format!("layout-{}", at + 1).into()));
        }
        Then::PutBack => restore(state, &cx.global::<Rules>().kept.clone(), cx),
    }
}

fn restore(state: &Entity<AppState>, kept: &Changes, cx: &mut App) {
    let parts = untouched(kept, &arrangement(Settings::get(cx), state.read(cx).stage));
    Settings::change(cx, |settings| arrange(settings, &parts));
    let stage = parts.get("stage").and_then(Value::as_u64).and_then(|at| Stage::ALL.get(at as usize));
    if let Some((stage, _)) = stage {
        state.update(cx, |state, cx| state.show(*stage, cx));
    }
}

/// Restores without waking any rule.
fn take_back(state: &Entity<AppState>, kept: &Changes, window: &mut Window, cx: &mut App) {
    restore(state, kept, cx);
    let next = sample(state, window, cx);
    let rules = cx.global_mut::<Rules>();
    rules.engine.settle(next);
    rules.line = None;
    window.refresh();
}

fn put_back(state: &Entity<AppState>, window: &mut Window, cx: &mut App) {
    let kept = std::mem::take(&mut cx.global_mut::<Rules>().kept);
    take_back(state, &kept, window, cx);
}

fn say(text: String, changes: Changes, window: &mut Window, cx: &mut App) {
    let hide = window.spawn(cx, async move |cx| {
        cx.background_executor().timer(Duration::from_millis(LINE_STAYS as u64)).await;
        cx.update(|window, cx| {
            cx.global_mut::<Rules>().line = None;
            window.refresh();
        })
        .ok();
    });
    let rules = cx.global_mut::<Rules>();
    rules.line = Some(Line { text: text.into(), changes, until: now() + LINE_STAYS });
    rules.hide = Some(hide);
    window.refresh();
}

fn overlay(state: &Entity<AppState>, window: &mut Window, cx: &mut App) -> Option<AnyElement> {
    if !cx.has_global::<Rules>() {
        return None;
    }
    let narrow = f32::from(window.viewport_size().width) < NARROW;
    if std::mem::replace(&mut cx.global_mut::<Rules>().narrow, narrow) != narrow {
        let state = state.clone();
        window.defer(cx, move |window, cx| check_in(&state, GATHER, true, window, cx));
    }
    let watch = canvas(
        |_, _, _| {},
        |_, _, window, _| {
            window.on_mouse_event(|_: &MouseDownEvent, phase, _, cx| {
                if phase.capture() {
                    touch(cx);
                }
            });
            window.on_mouse_event(|_: &ScrollWheelEvent, phase, _, cx| {
                if phase.capture() {
                    touch(cx);
                }
            });
            window.on_mouse_event(|event: &MouseMoveEvent, phase, _, cx| {
                if phase.capture() && event.pressed_button.is_some() {
                    touch(cx);
                }
            });
        },
    )
    .absolute()
    .size_0();
    let line = cx.global::<Rules>().line.as_ref().filter(|line| line.until > now());
    let line = line.map(|line| (line.text.clone(), line.changes.clone())).map(|(text, changes)| {
        let (p, settings, state) = (Palette::of(cx), Settings::get(cx), state.clone());
        let left = if settings.show_sessions { 250. } else { 0. };
        let right = if settings.show_chat { settings.chat_width } else { 0. };
        h_flex()
            .absolute()
            .left(px(left))
            .right(px(right))
            .bottom(px(if settings.show_timeline { 132. } else { 16. }))
            .px_3()
            .justify_center()
            .child(
                h_flex()
                    .id("rule-line")
                    .occlude()
                    .min_w_0()
                    .gap_2()
                    .pl_3()
                    .pr_1()
                    .py_1()
                    .rounded(px(9.))
                    .border_1()
                    .border_color(p.line_strong)
                    .bg(p.raised)
                    .text_sm()
                    .child(div().min_w_0().child(text))
                    .child(Button::new("rule-undo").small().flex_none().label("Undo").on_click(move |_, window, cx| {
                        for part in changes.keys() {
                            cx.global_mut::<Rules>().kept.remove(part);
                        }
                        take_back(&state, &changes, window, cx);
                    }))
                    .child(
                        Button::new("rule-dismiss")
                            .ghost()
                            .small()
                            .flex_none()
                            .icon(Icon::new(IconName::X))
                            .tooltip("Keep it and hide this line")
                            .on_click(|_, window, cx| {
                                cx.global_mut::<Rules>().line = None;
                                window.refresh();
                            }),
                    ),
            )
    });
    Some(div().absolute().top_0().left_0().size_full().child(watch).children(line).into_any_element())
}

struct RulesView {
    state: Entity<AppState>,
    _subscription: Subscription,
}

fn open(state: &Entity<AppState>, window: &mut Window, cx: &mut App) {
    if window.has_active_dialog(cx) {
        window.close_all_dialogs(cx);
    }
    let state = state.clone();
    let view = cx.new(|cx| RulesView {
        state,
        _subscription: cx.observe_global::<Settings>(|_, cx| cx.notify()),
    });
    window.open_dialog(cx, move |dialog: Dialog, window, _| {
        let size = window.viewport_size();
        let height = (size.height - px(150.)).clamp(px(280.), px(480.));
        dialog
            .title("Layout rules")
            .w((size.width - px(48.)).min(px(760.)))
            .margin_top(((size.height - height - px(90.)) / 2.).max(px(12.)))
            .child(div().h(height).child(view.clone()))
    });
}

impl RulesView {
    fn row(&self, ix: usize, rule: &Rule, layouts: &[String], p: Palette) -> impl IntoElement {
        let id = |part: &str| SharedString::from(format!("rule-{ix}-{part}"));
        let edit = move |cx: &mut App, edit: &dyn Fn(&mut Rule)| {
            change(cx, |options| {
                if let Some(rule) = options.rules.get_mut(ix) {
                    edit(rule);
                }
            });
        };
        let (when, then) = (rule.when, rule.then.clone());
        let mut choices: Vec<Then> = Then::FIXED.to_vec();
        choices.extend(layouts.iter().cloned().map(Then::Layout));
        let lost = matches!(&rule.then, Then::Layout(name) if !layouts.contains(name));
        let state = self.state.clone();
        let test = rule.clone();
        v_flex()
            .py_2()
            .gap_1()
            .border_b_1()
            .border_color(p.line)
            .child(
                h_flex()
                    .gap_2()
                    .child(
                        Switch::new(id("on"))
                            .checked(rule.active)
                            .accessibility_label(format!("Rule {} on", ix + 1))
                            .on_click(move |&on: &bool, _, cx| edit(cx, &|rule| rule.active = on)),
                    )
                    .child(
                        h_flex()
                            .flex_1()
                            .min_w_0()
                            .gap_2()
                            .text_sm()
                            .text_color(if rule.active { p.text } else { p.faint })
                            .child("When")
                            .child(
                                Button::new(id("when"))
                                    .small()
                                    .label(when.label())
                                    .dropdown_caret(true)
                                    .dropdown_menu(move |menu, _, _| {
                                        When::ALL.into_iter().fold(menu, |menu, (choice, label)| {
                                            menu.item(
                                                PopupMenuItem::new(label)
                                                    .checked(choice == when)
                                                    .on_click(move |_, _, cx| edit(cx, &|rule| rule.when = choice)),
                                            )
                                        })
                                    }),
                            )
                            .child("then")
                            .child(
                                Button::new(id("then"))
                                    .small()
                                    .label(rule.then.label())
                                    .dropdown_caret(true)
                                    .dropdown_menu(move |menu, _, _| {
                                        choices.iter().cloned().fold(menu, |menu, choice| {
                                            menu.item(
                                                PopupMenuItem::new(choice.label())
                                                    .checked(choice == then)
                                                    .on_click(move |_, _, cx| edit(cx, &|rule| rule.then = choice.clone())),
                                            )
                                        })
                                    }),
                            ),
                    )
                    .child(
                        Button::new(id("try"))
                            .ghost()
                            .small()
                            .icon(Icon::new(IconName::Play))
                            .tooltip("Try it now")
                            .on_click(move |_, window, cx| {
                                window.close_dialog(cx);
                                perform(&state, vec![test.clone()], window, cx);
                            }),
                    )
                    .child(
                        Button::new(id("delete"))
                            .ghost()
                            .small()
                            .icon(Icon::new(IconName::Trash))
                            .tooltip("Delete this rule")
                            .on_click(move |_, _, cx| {
                                change(cx, |options| {
                                    if ix < options.rules.len() {
                                        options.rules.remove(ix);
                                    }
                                });
                            }),
                    ),
            )
            .when(lost, |row| {
                row.child(div().pl(px(44.)).text_sm().text_color(p.amber).child(
                    "There is no layout with that name now, so this rule does nothing.",
                ))
            })
    }
}

impl Render for RulesView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = Palette::of(cx);
        let settings = Settings::get(cx);
        let (options, layouts) = (options(settings), layout_names(settings));
        let rows: Vec<AnyElement> = options
            .rules
            .iter()
            .enumerate()
            .map(|(ix, rule)| self.row(ix, rule, &layouts, p).into_any_element())
            .collect();
        let ideas: Vec<Rule> = suggestions()
            .into_iter()
            .filter(|idea| !options.rules.iter().any(|rule| rule.when == idea.when && rule.then == idea.then))
            .collect();
        let heading = |text: &'static str| div().pt_3().text_sm().text_color(p.muted).child(text);
        v_flex().id("rules-body").size_full().pr_3().overflow_y_scroll().child(
            v_flex()
                .gap_1()
                .child(div().text_sm().text_color(p.muted).child(
                    "Rules look at the open session. A small line says what a rule did, with a way back.",
                ))
                .children(rows)
                .child(
                    h_flex().pt_2().child(
                        Button::new("rule-add")
                            .small()
                            .icon(Icon::new(IconName::Plus))
                            .label("Add a rule")
                            .on_click(|_, _, cx| {
                                change(cx, |options| {
                                    options.rules.push(Rule::new(When::NeedsAnswer, Then::ShowChat));
                                });
                            }),
                    ),
                )
                .when(!ideas.is_empty(), |body| {
                    body.child(heading("Ideas")).children(ideas.into_iter().enumerate().map(|(ix, idea)| {
                        h_flex()
                            .gap_2()
                            .h(px(32.))
                            .child(div().flex_1().min_w_0().truncate().text_sm().child(format!(
                                "When {}, {}",
                                idea.when.label(),
                                idea.then.label()
                            )))
                            .child(
                                Button::new(("rule-idea", ix))
                                    .small()
                                    .label("Add")
                                    .accessibility_label(format!("Add: {}", idea.when.label()))
                                    .on_click(move |_, _, cx| change(cx, |options| options.rules.push(idea.clone()))),
                            )
                    }))
                })
                .child(heading("Wait until you have not touched the app for"))
                .child(h_flex().gap_1().children(QUIET_CHOICES.map(|seconds| {
                    let chosen = options.quiet == seconds;
                    let button = Button::new(("rule-quiet", seconds as usize))
                        .small()
                        .label(format!("{seconds} seconds"))
                        .selected(chosen)
                        .on_click(move |_, _, cx| change(cx, |options| options.quiet = seconds));
                    if chosen { button } else { button.ghost() }
                })))
                .child(div().text_sm().text_color(p.faint).child(
                    "Typing, clicking and scrolling count. Rules about something you do yourself act at once.",
                )),
        )
    }
}

#[cfg(test)]
mod tests {
    use banyan_client::demo;

    use super::*;

    fn with(rules: &[Rule]) -> Options {
        Options { rules: rules.to_vec(), quiet: 5 }
    }

    fn quiet() -> Sample {
        Sample { session: Some(Id::from("a")), running: true, ..Sample::default() }
    }

    fn asking() -> Sample {
        Sample { waiting: BTreeSet::from(["q".to_owned()]), ..quiet() }
    }

    const LONG: f64 = 60_000.0;

    #[test]
    fn acts_once_when_something_changes_and_not_at_the_start() {
        let rule = Rule::new(When::NeedsAnswer, Then::ShowChat);
        let options = with(std::slice::from_ref(&rule));
        let mut engine = Engine::default();
        assert_eq!(engine.step(&options, asking(), 0.0, LONG), []);
        assert_eq!(engine.step(&options, quiet(), 1.0, LONG), []);
        assert_eq!(engine.step(&options, asking(), 2.0, LONG), [rule]);
        assert_eq!(engine.step(&options, asking(), 3.0, LONG), []);
    }

    #[test]
    fn waits_for_a_quiet_moment_and_drops_what_no_longer_matters() {
        let rule = Rule::new(When::NeedsAnswer, Then::ShowChat);
        let options = with(std::slice::from_ref(&rule));
        let mut engine = Engine::default();
        engine.step(&options, quiet(), 0.0, 0.0);
        assert_eq!(engine.step(&options, asking(), 100.0, 200.0), []);
        assert_eq!(engine.due(&options, 200.0), Some(4_800.0));
        assert_eq!(engine.step(&options, asking(), 5_000.0, 5_000.0), [rule]);
        assert_eq!(engine.due(&options, 5_000.0), None);

        let mut engine = Engine::default();
        engine.step(&options, quiet(), 0.0, 0.0);
        engine.step(&options, asking(), 100.0, 0.0);
        assert_eq!(engine.step(&options, quiet(), 6_000.0, 6_000.0), []);
        assert_eq!(engine.due(&options, 6_000.0), None);
    }

    #[test]
    fn a_rule_about_the_user_acts_at_once() {
        let rule = Rule::new(When::Review, Then::HideChat);
        let mut engine = Engine::default();
        engine.step(&with(std::slice::from_ref(&rule)), quiet(), 0.0, 0.0);
        let open = Sample { review: true, ..quiet() };
        assert_eq!(engine.step(&with(std::slice::from_ref(&rule)), open, 1.0, 0.0), [rule]);
    }

    #[test]
    fn rules_cannot_set_each_other_off() {
        let options = with(&[Rule::new(When::Finishes, Then::Review), Rule::new(When::Review, Then::Grove)]);
        let mut engine = Engine::default();
        engine.step(&options, quiet(), 0.0, LONG);
        let done = Sample { running: false, ..quiet() };
        assert_eq!(engine.step(&options, done.clone(), 1.0, LONG), [options.rules[0].clone()]);
        engine.settle(Sample { review: true, ..done.clone() });
        assert_eq!(engine.step(&options, Sample { review: true, ..done }, 2.0, LONG), []);
    }

    #[test]
    fn the_same_rule_cools_down() {
        let options = with(&[Rule::new(When::Finishes, Then::Review)]);
        let done = Sample { running: false, ..quiet() };
        let mut engine = Engine::default();
        let mut acted = Vec::new();
        for at in [0.0, 1_000.0, 17_000.0] {
            engine.step(&options, quiet(), at, LONG);
            acted.push(engine.step(&options, done.clone(), at + 10.0, LONG).len());
        }
        assert_eq!(acted, [1, 0, 1]);
    }

    #[test]
    fn a_rule_that_is_off_or_deleted_does_nothing() {
        let rule = Rule::new(When::Finishes, Then::Review);
        let done = Sample { running: false, ..quiet() };
        let mut engine = Engine::default();
        let off = with(&[Rule { active: false, ..rule.clone() }]);
        engine.step(&off, quiet(), 0.0, LONG);
        assert_eq!(engine.step(&off, done.clone(), 1.0, LONG), []);
        engine.step(&with(std::slice::from_ref(&rule)), quiet(), 2.0, 0.0);
        engine.step(&with(&[rule]), done.clone(), 3.0, 0.0);
        assert_eq!(engine.step(&with(&[]), done, 9_000.0, LONG), []);
    }

    #[test]
    fn opening_another_session_is_not_an_event() {
        let other = Sample { session: Some(Id::from("b")), running: false, ..asking() };
        assert_eq!(events(&quiet(), &other), []);
        let failed = Sample { running: false, failed: true, ..quiet() };
        assert_eq!(events(&quiet(), &failed), [When::Fails]);
        assert_eq!(events(&asking(), &quiet()), [When::Answered]);
    }

    #[test]
    fn samples_the_open_session_and_its_new_subagents() {
        let seed = demo::seed(1_000_000.0);
        let mut store = Store::default();
        store.set_sessions(seed.sessions);
        let child = store.children(&seed.active)[0].info.id.clone();
        for session in store.sessions.values_mut() {
            session.run = RunState::Idle;
        }
        store.sessions.get_mut(&child).unwrap().run = RunState::Working;
        let family = [seed.active.clone(), child.clone()];
        let seen = Sample::take(&store, &family, 0.0);
        assert_eq!((seen.running, seen.agents.len()), (false, 1));
        assert!(Sample::take(&store, &family, 2_000_000.0).agents.is_empty());
        assert!(Sample::take(&store, &[], 0.0).session.is_none());
    }

    #[test]
    fn puts_back_only_what_the_user_left_alone() {
        let mut settings = Settings::default();
        let start = arrangement(&settings, Stage::Grove);
        settings.show_sessions = false;
        let first = arrangement(&settings, Stage::Review);
        let mut kept = changes(&start, &first);
        settings.show_chat = false;
        let second = arrangement(&settings, Stage::Fleet);
        remember(&mut kept, changes(&first, &second));
        assert_eq!(kept["stage"], (json!(0), json!(2)));

        settings.show_chat = true;
        let parts = untouched(&kept, &arrangement(&settings, Stage::Fleet));
        assert_eq!(parts.keys().copied().collect::<Vec<_>>(), ["sessions", "stage"]);
        arrange(&mut settings, &parts);
        assert_eq!(arrangement(&settings, Stage::Grove), start);
    }

    #[test]
    fn an_unknown_rule_costs_only_itself() {
        let mut settings = Settings::default();
        let rules = json!([
            { "when": "finishes", "then": "review" },
            { "when": "moon-rises", "then": "review" },
            { "when": "narrow", "then": { "layout": "Small screen" }, "active": false },
            4
        ]);
        settings.extras.insert(KEY.into(), json!({ "on": true, "rules": rules, "quiet": "x" }));
        let options = options(&settings);
        assert_eq!((options.rules.len(), options.quiet), (2, 5));
        assert_eq!(options.rules[1].then, Then::Layout("Small screen".into()));
        assert!(options.rules[0].active && !options.rules[1].active);
        settings.extras.insert(KEY.into(), json!([]));
        assert_eq!(super::options(&settings).rules, []);
    }

    #[test]
    fn layout_names_come_only_from_a_feature_that_is_on() {
        let mut settings = Settings::default();
        let items = json!([{ "name": "Watch" }, { "nome": 1 }, { "name": "Pair" }]);
        settings.extras.insert(LAYOUTS.into(), json!({ "on": true, "items": items }));
        assert_eq!(layout_names(&settings), ["Watch", "Pair"]);
        own::switch(&mut settings, LAYOUTS, false);
        assert!(layout_names(&settings).is_empty());
    }
}
