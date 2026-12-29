//! A thin bar under everything, showing what the user picked and nothing the app does not know.

use std::time::Duration;

use banyan_client::model::{MessageBody, Part};
use banyan_client::store::{Session, Transcript};
use banyan_client::{Change, Id, Millis, RunState};
use gpui_kit::component::button::Button;
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::component::{ActiveTheme, Sizable, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{
    AnyElement, App, Context, Div, Entity, Global, Hsla, Role, SharedString, Subscription, Task, TestSupportExt,
    Window, div, px,
};
use serde::{Deserialize, Serialize};

use super::arrange::{self, Board, Columns, Thing};
use super::{Command, Feature};
use crate::settings::{Appearance, Settings};
use crate::state::{AppState, Connection, Signal, Stage, now};
use crate::theme::{Palette, SCHEMES};
use crate::views::palette;
use crate::words;

const KEY: &str = "status";

pub const FEATURE: Feature = Feature {
    key: KEY,
    name: "Status bar",
    line: "A thin bar at the bottom with the items you choose, such as cost, context, branch and what needs you.",
    commands: &[Command { id: "status.arrange", label: "Arrange the status bar", run: open }],
    open: Some(open),
    start: Some(start),
    footer: Some(footer),
    ..Feature::EMPTY
};

const HEIGHT: f32 = 26.;
const TEXT: f32 = 12.;
/// Space inside an item on each side, and between two marks inside it.
const PAD: f32 = 7.;
const GAP: f32 = 5.;
const METER: f32 = 44.;
/// Asking git about every saved file would keep the disk busy.
const REST: Duration = Duration::from_secs(3);

const THINGS: &[Thing] = &[
    Thing { id: "state", name: "Session state", line: "What the open agent is doing." },
    Thing { id: "working", name: "Agents working", line: "How many agents of this session run. Click for the list." },
    Thing { id: "waiting", name: "Waiting for you", line: "Questions from agents. Click to open the first one." },
    Thing { id: "step", name: "Running step", line: "The step that runs now and for how long." },
    Thing { id: "changes", name: "Changed files", line: "Files not committed yet. Click to review them." },
    Thing { id: "branch", name: "Branch", line: "The branch that is checked out in the project folder." },
    Thing { id: "folder", name: "Project folder", line: "Where agents work. Click to show it on this computer." },
    Thing { id: "title", name: "Session title", line: "The name of the open session." },
    Thing { id: "agent", name: "Agent", line: "Which agent answers. Click to search for another." },
    Thing { id: "model", name: "Model", line: "Which model answers. Click to search for another." },
    Thing { id: "context", name: "Context used", line: "How full the model's memory was after the last step." },
    Thing { id: "tokens", name: "Tokens", line: "Tokens read and written by the open agent." },
    Thing { id: "cost", name: "Cost", line: "What this session and its agents cost so far." },
    Thing { id: "limits", name: "Plan limit", line: "How much of the current usage window is gone." },
    Thing {
        id: "connection",
        name: "Connection",
        line: "Whether the service answers. Click to try again when it does not.",
    },
    Thing { id: "stage", name: "Current view", line: "The view beside the chat. Click for the next one." },
    Thing { id: "scheme", name: "Colour scheme", line: "The colours in use. Click to change between light and dark." },
    Thing { id: "playhead", name: "Live or past", line: "The moment you look at. Click to go back to live." },
    Thing { id: "clock", name: "Clock", line: "The time of day." },
];

/// What stays longest when the window gets narrow, first to last.
const KEEP: &[&str] = &[
    "waiting",
    "state",
    "playhead",
    "context",
    "cost",
    "changes",
    "step",
    "branch",
    "working",
    "model",
    "connection",
    "tokens",
    "clock",
    "agent",
    "limits",
    "folder",
    "stage",
    "scheme",
    "title",
];

const TITLES: &[&str] = &["Left", "Middle", "Right", "Hidden"];

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
struct Options {
    left: Vec<String>,
    middle: Vec<String>,
    right: Vec<String>,
}

impl Default for Options {
    fn default() -> Self {
        let ids = |ids: &[&str]| ids.iter().map(|id| (*id).to_owned()).collect();
        Self {
            left: ids(&["state", "waiting", "step"]),
            middle: Vec::new(),
            right: ids(&["changes", "branch", "model", "tokens", "context", "cost", "playhead"]),
        }
    }
}

fn read(settings: &Settings) -> Columns {
    let options: Options = super::options(settings, KEY);
    vec![options.left, options.middle, options.right, Vec::new()]
}

fn write(settings: &mut Settings, columns: Columns) {
    let mut columns = columns.into_iter();
    let mut next = || columns.next().unwrap_or_default();
    super::set_options(settings, KEY, &Options { left: next(), middle: next(), right: next() });
}

/// What a click on an item does.
#[derive(Clone, Debug, PartialEq)]
enum Act {
    Show(Stage),
    Answer(Id),
    Search,
    Connect,
    Mode,
    Live,
    Reveal(String),
}

impl Act {
    fn run(self, state: &Entity<AppState>, window: &mut Window, cx: &mut App) {
        match self {
            Self::Show(stage) => state.update(cx, |state, cx| state.show(stage, cx)),
            Self::Answer(id) => {
                state.update(cx, |state, cx| state.open(id, cx));
                // The question is asked in the chat, so the click would lead nowhere with it closed.
                Settings::change(cx, |s| s.show_chat = true);
            }
            Self::Search => palette::open(state.clone(), window, cx),
            Self::Connect => state.update(cx, |state, cx| state.connect(cx)),
            Self::Mode => {
                let next = if Palette::of(cx).dark { Appearance::Light } else { Appearance::Dark };
                Settings::change(cx, |s| s.appearance = next);
            }
            Self::Live => state.update(cx, |state, cx| state.seek(None, cx)),
            Self::Reveal(folder) => {
                let path = std::path::PathBuf::from(&folder);
                if path.exists() {
                    return cx.reveal_path(&path);
                }
                state.update(cx, |state, cx| state.notice("That folder is not on this computer.", cx));
            }
        }
    }
}

/// One item as it shows right now.
struct Shown {
    id: &'static str,
    dot: Option<Hsla>,
    texts: Vec<(SharedString, Hsla)>,
    /// Share of a small flat bar, 0 to 1.
    meter: Option<f32>,
    tip: SharedString,
    act: Option<Act>,
}

impl Shown {
    fn new(id: &'static str, text: impl Into<SharedString>, tone: Hsla, tip: impl Into<SharedString>) -> Self {
        Self { id, dot: None, texts: vec![(text.into(), tone)], meter: None, tip: tip.into(), act: None }
    }

    fn act(mut self, act: Act) -> Self {
        self.act = Some(act);
        self
    }

    fn width(&self, measure: &dyn Fn(&SharedString) -> f32) -> f32 {
        let marks = self.texts.len() + usize::from(self.dot.is_some()) + usize::from(self.meter.is_some());
        let texts: f32 = self.texts.iter().map(|(text, _)| measure(text)).sum();
        texts
            + self.dot.map_or(0., |_| 7.)
            + self.meter.map_or(0., |_| METER)
            + GAP * marks.saturating_sub(1) as f32
            + PAD * 2.
    }
}

/// "940", "12k", "1.4M".
fn short(count: f64) -> String {
    match count {
        ..1_000. => format!("{count:.0}"),
        ..999_500. => format!("{:.0}k", count / 1_000.),
        _ => format!("{:.1}M", count / 1_000_000.),
    }
}

/// The step an agent is on, in words, and when it began.
fn running(session: &Session, transcript: Option<&Transcript>) -> Option<(String, Millis)> {
    if !session.run.is_live() {
        return None;
    }
    let (message, assistant) = transcript?.messages.iter().rev().find_map(|message| match &message.body {
        MessageBody::Assistant(assistant) => Some((message, assistant)),
        _ => None,
    })?;
    if message.time.completed.is_some() {
        return None;
    }
    let tool = assistant.content.iter().rev().find_map(|part| match part {
        Part::Tool(part) if part.state.is_live() => Some(part),
        _ => None,
    });
    if let Some(part) = tool {
        let began = part.time.ran.unwrap_or(part.time.created);
        return Some((words::action(part), if began > 0. { began } else { message.time.created }));
    }
    let what = if session.run == RunState::Writing { "Writing" } else { "Thinking" };
    Some((what.to_owned(), message.time.created))
}

/// When the bar next reads differently by itself: a second of the running step, or a new minute.
fn next_change(now: Millis, step: Option<Millis>, clock: bool) -> Option<Millis> {
    let after = |start: Millis, every: Millis| start + (((now - start) / every).floor() + 1.) * every;
    let second = step.map(|began| after(began, 1_000.));
    let minute = clock.then(|| after(0., 60_000.));
    second.into_iter().chain(minute).min_by(f64::total_cmp)
}

fn run_words(run: RunState) -> &'static str {
    match run {
        RunState::Idle => "Ready",
        RunState::Thinking | RunState::Writing | RunState::Working => "Working",
        RunState::Retrying => "Trying again",
        RunState::Failed => "Stopped with an error",
        RunState::Interrupted => "Stopped",
    }
}

fn connection_words(connection: &Connection) -> &'static str {
    match connection {
        Connection::Live => "Connected",
        Connection::Demo => "Demo",
        Connection::Starting(_) => "Connecting",
        Connection::Lost(_) => "Reconnecting",
        Connection::Failed(_) => "Not connected",
    }
}

/// What git says about the project folder. Empty until it answered.
#[derive(Clone, Debug, Default, PartialEq)]
struct Repo {
    branch: Option<String>,
    /// Files, added lines, removed lines.
    changes: Option<(usize, u32, u32)>,
}

pub struct Status {
    state: Entity<AppState>,
    repo: Repo,
    /// The folder `repo` belongs to.
    folder: String,
    asking: Option<Task<()>>,
    ask_again: bool,
    /// Waits for the next second or minute, and only while an item needs it.
    tick: Option<(Millis, Task<()>)>,
    _subscriptions: Vec<Subscription>,
}

struct Current(Entity<Status>);

impl Global for Current {}

fn start(state: &Entity<AppState>, _: &mut Window, cx: &mut App) {
    let status = cx.new(|cx| Status::new(state.clone(), cx));
    cx.set_global(Current(status));
}

fn footer(_: &Entity<AppState>, window: &mut Window, cx: &mut App) -> Option<AnyElement> {
    let status = cx.try_global::<Current>()?.0.clone();
    let room = f32::from(window.viewport_size().width) - 8.;
    let p = Palette::of(cx);
    let bar = status.update(cx, |status, cx| status.bar(room, window, cx));
    Some(
        bar.id("status-bar")
            .role(Role::Status)
            .aria_label("Status bar")
            .border_t_1()
            .border_color(p.line)
            .bg(Palette::sheer(p.raised, cx))
            .into_any_element(),
    )
}

impl Status {
    fn new(state: Entity<AppState>, cx: &mut Context<Self>) -> Self {
        let subscriptions = vec![
            cx.observe(&state, |this: &mut Self, _, cx| this.follow(cx)),
            cx.subscribe(&state, |this: &mut Self, _, signal, cx| {
                if matches!(signal, Signal::Connection | Signal::Store(Change::Files)) {
                    this.ask(cx);
                }
            }),
            cx.observe_global::<Settings>(|this: &mut Self, cx| {
                if this.repo == Repo::default() {
                    this.ask(cx);
                }
                this.follow(cx);
            }),
        ];
        let mut this = Self {
            state,
            repo: Repo::default(),
            folder: String::new(),
            asking: None,
            ask_again: false,
            tick: None,
            _subscriptions: subscriptions,
        };
        this.ask(cx);
        this.follow(cx);
        this
    }

    fn uses(ids: &[&str], cx: &App) -> bool {
        let settings = Settings::get(cx);
        super::is_on(settings, KEY) && read(settings).iter().flatten().any(|id| ids.iter().any(|wanted| wanted == id))
    }

    /// Keeps the timer and the folder in step with the app.
    fn follow(&mut self, cx: &mut Context<Self>) {
        if !super::is_on(Settings::get(cx), KEY) {
            self.tick = None;
            return;
        }
        if self.folder != self.state.read(cx).directory {
            self.ask(cx);
        }
        let step = Self::uses(&["step"], cx).then(|| self.running(cx)).flatten().map(|(_, began)| began);
        let Some(due) = next_change(now(), step, Self::uses(&["clock"], cx)) else {
            self.tick = None;
            return;
        };
        if self.tick.as_ref().is_some_and(|(set, _)| *set <= due && *set > now()) {
            return;
        }
        let wait = Duration::from_secs_f64((due - now()).max(20.) / 1000.);
        let task = cx.spawn(async move |this, cx| {
            cx.background_executor().timer(wait).await;
            this.update(cx, |this, cx| {
                this.tick = None;
                // Only the shell draws this bar, and it follows the shared state.
                this.state.update(cx, |_, cx| cx.notify());
            })
            .ok();
        });
        self.tick = Some((due, task));
    }

    fn running(&self, cx: &App) -> Option<(String, Millis)> {
        let state = self.state.read(cx);
        let id = state.shown().filter(|_| state.is_live())?;
        running(state.store.session(id)?, state.store.transcript(id))
    }

    /// Reads the branch and the changed files again, one question at a time.
    fn ask(&mut self, cx: &mut Context<Self>) {
        let folder = self.state.read(cx).directory.clone();
        if self.folder != folder {
            self.folder = folder.clone();
            self.repo = Repo::default();
            self.asking = None;
        }
        if !Self::uses(&["branch", "changes"], cx) {
            return;
        }
        if self.asking.is_some() {
            self.ask_again = true;
            return;
        }
        self.ask_again = false;
        let state = self.state.read(cx);
        if let Some(seed) = &state.demo {
            let lines = seed.diffs.iter().map(|diff| (diff.additions, diff.deletions));
            self.repo.changes = tally(lines);
            return;
        }
        let Some(api) = &state.api else { return };
        let (branch, status) = (api.vcs_branch(&folder), api.vcs_status(&folder));
        self.asking = Some(cx.spawn(async move |this, cx| {
            // A folder without git answers with an error, and then there is nothing to show.
            let branch = branch.await.ok().and_then(|(current, _)| current);
            let changes = status.await.ok();
            let changes = changes.and_then(|files| tally(files.iter().map(|file| (file.additions, file.deletions))));
            let shown = this.update(cx, |this, cx| {
                let repo = Repo { branch, changes };
                if this.repo != repo {
                    this.repo = repo;
                    this.state.update(cx, |_, cx| cx.notify());
                }
            });
            if shown.is_err() {
                return;
            }
            cx.background_executor().timer(REST).await;
            this.update(cx, |this, cx| {
                this.asking = None;
                if this.ask_again {
                    this.ask(cx);
                }
            })
            .ok();
        }));
    }

    fn describe(&self, id: &str, p: Palette, cx: &App) -> Option<Shown> {
        let state = self.state.read(cx);
        let store = &state.store;
        let session = state.shown().and_then(|id| store.session(id));
        let family = || state.family().into_iter().filter_map(|id| store.session(&id));
        Some(match id {
            "state" => {
                let run = session?.run;
                let mut shown = Shown::new("state", run_words(run), p.muted, "Session state");
                shown.dot = Some(p.run(run));
                shown
            }
            "working" => {
                let count = family().filter(|session| session.run.is_live()).count();
                if count == 0 {
                    return None;
                }
                let text = if count == 1 { "1 agent".into() } else { format!("{count} agents") };
                Shown::new("working", format!("{text} working"), p.lime, "Show the agents").act(Act::Show(Stage::Fleet))
            }
            "waiting" => {
                let asks = store.permissions.iter().map(|ask| &ask.session);
                let mut asks = asks.chain(store.forms.iter().map(|form| &form.session));
                let first = asks.next()?.clone();
                let count = 1 + asks.count();
                let mut shown = Shown::new("waiting", format!("{count} waiting for you"), p.amber, "Open the question");
                shown.dot = Some(p.amber);
                shown.act(Act::Answer(first))
            }
            "step" => {
                let (what, began) = self.running(cx)?;
                let mut shown = Shown::new("step", brief(&what, 44), p.muted, what);
                shown.texts.push((words::duration(now() - began).into(), p.faint));
                shown
            }
            "changes" => {
                let (files, added, removed) = self.repo.changes?;
                let text = if files == 1 { "1 file".into() } else { format!("{files} files") };
                let mut shown = Shown::new("changes", text, p.muted, "Changes not committed yet. Click to review");
                shown.texts.push((format!("+{added}").into(), p.leaf));
                shown.texts.push((format!("-{removed}").into(), p.coral));
                shown.act(Act::Show(Stage::Review))
            }
            "branch" => {
                let branch = self.repo.branch.clone()?;
                Shown::new("branch", brief(&branch, 32), p.muted, format!("Branch {branch}"))
            }
            "folder" => {
                let path = &state.directory;
                let name = path.rsplit(['/', '\\']).find(|part| !part.is_empty())?;
                Shown::new("folder", brief(name, 28), p.muted, path.clone()).act(Act::Reveal(path.clone()))
            }
            "title" => {
                let title = session?.info.title.clone()?;
                Shown::new("title", brief(&title, 40), p.muted, title)
            }
            "agent" => {
                let agent = match session {
                    Some(session) => session.info.agent.clone(),
                    None => state.new_agent.clone(),
                }?;
                Shown::new("agent", agent, p.muted, "Agent. Click to search for another").act(Act::Search)
            }
            "model" => {
                let reference = match session {
                    Some(session) => session.info.model.clone(),
                    None => state.new_model.clone(),
                }?;
                let name = store.model(&reference).map(|model| model.name.clone()).filter(|name| !name.is_empty());
                let tip = format!("{}. Click to search for another", reference.label());
                Shown::new("model", brief(&name.unwrap_or(reference.id), 28), p.muted, tip).act(Act::Search)
            }
            "context" => {
                let used = store.context_used(state.shown()?)?;
                let tone = if used >= 0.9 { p.coral } else { p.muted };
                let mut shown = Shown::new("context", format!("{:.0}%", used * 100.), tone, "Context used");
                shown.meter = Some(used);
                shown
            }
            "tokens" => {
                let tokens = session?.info.tokens;
                if tokens.total() <= 0. {
                    return None;
                }
                let read = tokens.input + tokens.cache.read + tokens.cache.write;
                let written = tokens.output + tokens.reasoning;
                let tip = format!("{read:.0} tokens in, {written:.0} tokens out");
                Shown::new("tokens", format!("{} in, {} out", short(read), short(written)), p.muted, tip)
            }
            "cost" => {
                let cost: f64 = family().map(|session| session.info.cost).sum();
                if cost <= 0. {
                    return None;
                }
                Shown::new("cost", format!("${cost:.2}"), p.muted, "Cost of this session and its agents")
            }
            "limits" => {
                let meter = &store.limits.as_ref()?.go.as_ref()?.rolling;
                let tone = if meter.limited || meter.percent >= 90. { p.amber } else { p.muted };
                Shown::new("limits", format!("{:.0}% of limit", meter.percent), tone, "Used in the current window")
            }
            "connection" => {
                let (tone, retry) = match &state.connection {
                    Connection::Live | Connection::Demo => (p.moss, false),
                    Connection::Starting(_) => (p.amber, false),
                    Connection::Lost(_) => (p.amber, true),
                    Connection::Failed(_) => (p.coral, true),
                };
                let tip = if retry { "Click to try again" } else { "Connection to the service" };
                let mut shown = Shown::new("connection", connection_words(&state.connection), p.muted, tip);
                shown.dot = Some(tone);
                if retry { shown.act(Act::Connect) } else { shown }
            }
            "stage" => {
                let at = Stage::ALL.iter().position(|(stage, _)| *stage == state.stage)?;
                let (next, name) = Stage::ALL[(at + 1) % Stage::ALL.len()];
                Shown::new("stage", Stage::ALL[at].1, p.muted, format!("Go to {name}")).act(Act::Show(next))
            }
            "scheme" => {
                let settings = Settings::get(cx);
                let own = settings.custom_schemes.iter().find(|own| own.id() == settings.scheme);
                let built_in = || SCHEMES.iter().find(|scheme| scheme.id == settings.scheme).unwrap_or(&SCHEMES[0]);
                let name = own.map_or_else(|| built_in().name.to_owned(), |own| own.name.clone());
                let tip = if p.dark { "Change to light" } else { "Change to dark" };
                let mode = if p.dark { "dark" } else { "light" };
                Shown::new("scheme", format!("{}, {mode}", brief(&name, 24)), p.muted, tip).act(Act::Mode)
            }
            "playhead" => {
                let Some(at) = state.playhead else {
                    let mut shown = Shown::new("playhead", "Live", p.muted, "You see what happens now");
                    shown.dot = Some(p.lime);
                    return Some(shown);
                };
                Shown::new("playhead", format!("At {}", clock(at)), p.amber, "Back to live").act(Act::Live)
            }
            "clock" => Shown::new("clock", clock(now()), p.muted, "Time of day"),
            _ => return None,
        })
    }

    /// The bar itself, as wide as `room`. The settings screen draws the same one as its preview.
    fn bar(&self, room: f32, window: &mut Window, cx: &mut Context<Self>) -> Div {
        let p = Palette::of(cx);
        let columns = arrange::tidy(read(Settings::get(cx)), THINGS);
        let items: Vec<(usize, Shown)> = columns
            .iter()
            .take(3)
            .enumerate()
            .flat_map(|(side, ids)| ids.iter().map(move |id| (side, id)))
            .filter_map(|(side, id)| Some((side, self.describe(id, p, cx)?)))
            .collect();
        let measure = arrange::measure(TEXT, window);
        let widths: Vec<(&str, f32)> = items.iter().map(|(_, item)| (item.id, item.width(&measure))).collect();
        // The sides keep a little air between them.
        let kept = arrange::fit(&widths, KEEP, room - 24.);
        let mut sides: [Vec<AnyElement>; 3] = Default::default();
        for ((side, item), kept) in items.into_iter().zip(kept) {
            if kept {
                sides[side].push(self.item(item, p, cx.theme().radius));
            }
        }
        let [left, middle, right] = sides;
        h_flex()
            .h(px(HEIGHT))
            .w_full()
            .flex_none()
            .px_1()
            .overflow_hidden()
            .text_size(px(TEXT))
            .child(h_flex().h_full().flex_1().children(left))
            .child(h_flex().h_full().flex_none().children(middle))
            .child(h_flex().h_full().flex_1().justify_end().children(right))
    }

    fn item(&self, item: Shown, p: Palette, radius: gpui_kit::Pixels) -> AnyElement {
        let label = item.texts.iter().map(|(text, _)| text.as_ref()).collect::<Vec<_>>().join(" ");
        let tip = item.tip;
        let body = h_flex()
            .id(SharedString::from(format!("status-{}", item.id)))
            .test_support()
            .aria_label(SharedString::from(format!("{tip}: {label}")))
            .h(px(20.))
            .flex_none()
            .px(px(PAD))
            .gap(px(GAP))
            .rounded(radius)
            .whitespace_nowrap()
            .children(item.dot.map(|tone| div().size(px(7.)).flex_none().rounded_full().bg(tone)))
            .children(item.meter.map(|used| meter(used, p)))
            .children(item.texts.into_iter().map(|(text, tone)| div().text_color(tone).child(text)))
            .tooltip(move |window, cx| Tooltip::new(tip.clone()).build(window, cx));
        let Some(act) = item.act else { return body.role(Role::Label).into_any_element() };
        let state = self.state.clone();
        body.role(Role::Button)
            .tab_index(0)
            .cursor_pointer()
            .hover(|item| item.bg(p.lifted))
            .focus_visible(|item| item.bg(p.lifted))
            .on_click(move |_, window, cx| act.clone().run(&state, window, cx))
            .into_any_element()
    }
}

fn meter(used: f32, p: Palette) -> Div {
    let tone = if used >= 0.9 { p.coral } else { p.lime };
    div()
        .w(px(METER))
        .h(px(4.))
        .flex_none()
        .rounded(p.corners.small)
        .bg(p.line_strong)
        .child(div().h_full().w(px(METER * used.clamp(0., 1.))).rounded(p.corners.small).bg(tone))
}

/// Files, added and removed lines. None when nothing changed, so the item stays away.
fn tally(files: impl Iterator<Item = (u32, u32)>) -> Option<(usize, u32, u32)> {
    let sum = files.fold((0, 0, 0), |sum, (added, removed)| (sum.0 + 1, sum.1 + added, sum.2 + removed));
    (sum.0 > 0).then_some(sum)
}

/// At most `most` characters, cut with an ellipsis.
fn brief(text: &str, most: usize) -> String {
    let line = text.lines().next().unwrap_or_default();
    if line.chars().count() <= most {
        return line.to_owned();
    }
    let head: String = line.chars().take(most.saturating_sub(1)).collect();
    format!("{}…", head.trim_end())
}

/// The local time of day, as `14:05`. The standard library only knows UTC.
fn clock(at: Millis) -> String {
    let minutes = ((at / 1000.) as i64 + offset_seconds(at)).div_euclid(60).rem_euclid(24 * 60);
    format!("{:02}:{:02}", minutes / 60, minutes % 60)
}

#[cfg(windows)]
fn offset_seconds(at: Millis) -> i64 {
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn FileTimeToLocalFileTime(utc: *const u64, local: *mut u64) -> i32;
    }
    // Windows counts 100 ns ticks from 1601.
    let utc = (at as i64 + 11_644_473_600_000) as u64 * 10_000;
    let mut local = utc;
    // SAFETY: both pointers are to live, aligned values of the size FILETIME has.
    let converted = unsafe { FileTimeToLocalFileTime(&utc, &mut local) };
    if converted == 0 { 0 } else { (local as i64 - utc as i64) / 10_000_000 }
}

#[cfg(unix)]
fn offset_seconds(at: Millis) -> i64 {
    #[repr(C)]
    struct Tm {
        fields: [i32; 9],
        offset: core::ffi::c_long,
        zone: *const u8,
    }
    unsafe extern "C" {
        // Other views declare this with a struct of their own.
        #[allow(clashing_extern_declarations)]
        fn localtime_r(time: *const i64, out: *mut Tm) -> *mut Tm;
    }
    let time = (at / 1000.) as i64;
    let mut out = Tm { fields: [0; 9], offset: 0, zone: std::ptr::null() };
    // SAFETY: `Tm` matches the layout of `struct tm` on Linux and macOS.
    let filled = unsafe { localtime_r(&time, &mut out) };
    if filled.is_null() { 0 } else { out.offset }
}

/// The screen that arranges the bar, with the bar itself on top.
struct Screen {
    status: Entity<Status>,
    board: Entity<Board>,
}

fn open(_: &Entity<AppState>, window: &mut Window, cx: &mut App) {
    let Some(status) = cx.try_global::<Current>().map(|current| current.0.clone()) else { return };
    let state = status.read(cx).state.clone();
    let view = cx.new(|cx| {
        cx.observe(&state, |_, _, cx| cx.notify()).detach();
        Screen { status, board: cx.new(|cx| Board::new(TITLES, THINGS, read, write, cx)) }
    });
    arrange::open_screen("Status bar", 600., view, window, cx);
}

impl Render for Screen {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = Palette::of(cx);
        let width = (window.viewport_size().width - px(48.)).min(px(900.)) - px(50.);
        let room = f32::from(width);
        let bar = self.status.update(cx, |status, cx| status.bar(room, window, cx));
        let changed = read(Settings::get(cx)) != read(&Settings::default());
        v_flex()
            .size_full()
            .gap_3()
            .child(
                div()
                    .id("status-preview")
                    .test_support()
                    .flex_none()
                    .rounded(p.corners.normal)
                    .border_1()
                    .border_color(p.line_strong)
                    .bg(p.raised)
                    .overflow_hidden()
                    .child(bar),
            )
            .child(
                h_flex()
                    .flex_none()
                    .min_h(px(28.))
                    .gap_3()
                    .child(div().flex_1().min_w_0().text_sm().text_color(p.muted).child(
                        "This is your bar right now. An item with nothing to say stays away, and a narrow window drops the least important ones.",
                    ))
                    .when(changed, |row| {
                        row.child(Button::new("status-reset").small().label("Reset").tooltip("Back to the standard items").on_click(
                            |_, _, cx| Settings::change(cx, |s| super::set_options(s, KEY, &Options::default())),
                        ))
                    }),
            )
            .child(div().flex_1().min_h_0().child(self.board.clone()))
    }
}

#[cfg(test)]
mod tests {
    use banyan_client::demo;
    use banyan_client::store::Store;
    use serde_json::json;

    use super::*;

    #[test]
    fn every_item_has_a_place_in_the_order_of_importance() {
        let mut ids: Vec<_> = THINGS.iter().map(|thing| thing.id).collect();
        let mut kept = KEEP.to_vec();
        ids.sort_unstable();
        kept.sort_unstable();
        assert_eq!(ids, kept);
        let options = Options::default();
        assert!(options.left.iter().chain(&options.right).all(|id| ids.contains(&id.as_str())));
    }

    #[test]
    fn wakes_once_a_second_for_a_step_and_once_a_minute_for_the_clock() {
        let minute = 60_000. * 1_000.;
        assert_eq!(next_change(minute + 10., None, false), None);
        assert_eq!(next_change(minute + 10., None, true), Some(minute + 60_000.));
        assert_eq!(next_change(minute, None, true), Some(minute + 60_000.));
        assert_eq!(next_change(minute + 1_500., Some(minute + 200.), true), Some(minute + 2_200.));
        assert_eq!(next_change(minute + 59_900., Some(minute + 300.), true), Some(minute + 60_000.));
    }

    #[test]
    fn numbers_and_names_stay_short() {
        assert_eq!([0., 940., 12_300., 999_700., 1_420_000.].map(short), ["0", "940", "12k", "1.0M", "1.4M"]);
        assert_eq!(brief("short", 10), "short");
        assert_eq!(brief("one two three", 9), "one two…");
        assert_eq!(brief("überlänge", 4), "übe…");
        assert_eq!(brief("two\nlines", 20), "two");
        assert_eq!(tally([(3, 1), (2, 0)].into_iter()), Some((2, 5, 1)));
        assert_eq!(tally(std::iter::empty()), None);
        assert_eq!(clock(0.).len(), 5);
    }

    #[test]
    fn a_step_shows_only_while_its_agent_runs() {
        let seed = demo::seed(1_000_000.);
        let mut store = Store::default();
        store.set_sessions(seed.sessions.clone());
        for (id, messages) in &seed.messages {
            store.set_messages(id, messages.clone(), None);
        }
        let step = |store: &Store| {
            let session = store.session(&seed.active)?;
            running(session, store.transcript(&seed.active))
        };
        assert_eq!(step(&store), None);
        let mut known = false;
        for beat in demo::script(1_000_000.) {
            store.apply(&beat.event);
            let live = store.session(&seed.active).is_some_and(|session| session.run.is_live());
            assert!(live || step(&store).is_none());
            known |= step(&store).is_some_and(|(text, began)| !text.is_empty() && began > 0.);
        }
        assert!(known);
    }

    #[test]
    fn damaged_options_mean_the_standard_bar() {
        let mut settings = Settings::default();
        settings.extras.insert(KEY.into(), json!({ "on": true, "left": "nope" }));
        assert_eq!(read(&settings), read(&Settings::default()));
        settings.extras.insert(KEY.into(), json!({ "on": true, "left": ["cost", "gone", "cost"], "right": [] }));
        let columns = arrange::tidy(read(&settings), THINGS);
        assert_eq!(columns[0], ["cost"]);
        assert_eq!(columns[3].len(), THINGS.len() - 1);
        write(&mut settings, columns.clone());
        assert!(super::super::is_on(&settings, KEY));
        assert_eq!(arrange::tidy(read(&settings), THINGS), columns);
    }
}
