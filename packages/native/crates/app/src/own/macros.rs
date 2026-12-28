//! Macros: several steps with one command, made by doing them once or picked from a list.

mod steps;

use std::cell::RefCell;
use std::time::Duration;

use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::dialog::Dialog;
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::{Disableable, Icon, Selectable, Sizable, StyledExt, WindowExt, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{
    AnyElement, App, Context, Div, Entity, Global, Role, SharedString, Stateful, Subscription, Window, div, px,
};
use serde::{Deserialize, Serialize};

use self::steps::{Panel, Runner, Scene, Step, Turn, World};
use super::{Command, Feature, Run, RunCommand};
use crate::settings::{Appearance, Settings};
use crate::state::{AppState, Stage, now};
use crate::theme::{self, Palette, SCHEMES};

const KEY: &str = "macros";
/// As many as there are commands ready for them, see [`SLOTS`].
const MOST: usize = 24;
const MOST_STEPS: usize = 40;

pub const FEATURE: Feature = Feature {
    key: KEY,
    name: "Macros",
    line: "Record a few steps, or pick them from a list, and run them again with one command.",
    commands: &[
        Command { id: "macros.open", label: "Edit macros", run: open },
        Command { id: "macros.record", label: "Record a macro", run: |state, _, cx| record(state, cx) },
        Command { id: "macros.stop", label: "Stop the macro", run: |_, _, cx| stop(cx) },
    ],
    dynamic: Some(runnable),
    open: Some(open),
    start: Some(start),
    overlay: Some(bar),
    ..Feature::EMPTY
};

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
struct Options {
    macros: Vec<Macro>,
    /// Where the search for a free id begins, so that an id is not given out again soon and a
    /// shortcut of a deleted macro does not start a new one.
    next: usize,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
struct Macro {
    id: usize,
    name: String,
    #[serde(default, deserialize_with = "steps::known")]
    steps: Vec<Step>,
}

impl Options {
    /// Adds a macro and says its id, or nothing when there is no room.
    fn add(&mut self, name: String, steps: Vec<Step>) -> Option<usize> {
        let id = (0..MOST)
            .map(|ahead| (self.next + ahead) % MOST)
            .find(|id| self.macros.iter().all(|other| other.id != *id))?;
        self.next = (id + 1) % MOST;
        self.macros.push(Macro { id, name, steps });
        Some(id)
    }

    fn get(&self, id: usize) -> Option<&Macro> {
        self.macros.iter().find(|one| one.id == id)
    }

    fn free_name(&self, wanted: &str) -> String {
        let taken = |name: &str| self.macros.iter().any(|one| one.name == name);
        std::iter::once(wanted.to_owned())
            .chain((2..).map(|n| format!("{wanted} {n}")))
            .find(|name| !taken(name))
            .unwrap_or_default()
    }
}

fn options(cx: &App) -> Options {
    super::options(Settings::get(cx), KEY)
}

fn change<R>(cx: &mut App, edit: impl FnOnce(&mut Options) -> R) -> R {
    let mut options = options(cx);
    let answer = edit(&mut options);
    Settings::change(cx, |s| super::set_options(s, KEY, &options));
    answer
}

/// A command is a plain function, so each id has one of its own.
fn slot<const ID: usize>(state: &Entity<AppState>, window: &mut Window, cx: &mut App) {
    play(ID, state, window, cx);
}

const SLOTS: [Run; MOST] = [
    slot::<0>, slot::<1>, slot::<2>, slot::<3>, slot::<4>, slot::<5>, slot::<6>, slot::<7>, slot::<8>, slot::<9>,
    slot::<10>, slot::<11>, slot::<12>, slot::<13>, slot::<14>, slot::<15>, slot::<16>, slot::<17>, slot::<18>,
    slot::<19>, slot::<20>, slot::<21>, slot::<22>, slot::<23>,
];

thread_local! {
    /// Commands live as long as the app. The same name is kept once however often it is asked for.
    static KNOWN: RefCell<Vec<&'static Command>> = const { RefCell::new(Vec::new()) };
}

/// The user's macros as commands. Their ids stay the same when a macro is renamed or moved.
fn runnable(settings: &Settings) -> Vec<&'static Command> {
    let options: Options = super::options(settings, KEY);
    let made = options.macros.iter().filter(|one| !one.steps.is_empty()).filter_map(|one| {
        let run = *SLOTS.get(one.id)?;
        let (id, label) = (format!("macros.run-{}", one.id), format!("Run {}", one.name));
        KNOWN.with_borrow_mut(|known| {
            if let Some(command) = known.iter().find(|command| command.id == id && command.label == label) {
                return Some(*command);
            }
            let command: &'static Command = Box::leak(Box::new(Command { id: id.leak(), label: label.leak(), run }));
            known.push(command);
            Some(command)
        })
    });
    made.collect()
}

#[derive(Default)]
struct Stagehand {
    running: Option<Running>,
    recording: Option<Recording>,
    /// Counts runs, so that a stopped one does not go on when its timer ends.
    run: u64,
}

struct Running {
    name: SharedString,
    runner: Runner,
}

struct Recording {
    before: Scene,
    steps: Vec<Step>,
}

impl Global for Stagehand {}

fn start(state: &Entity<AppState>, _: &mut Window, cx: &mut App) {
    cx.set_global(Stagehand::default());
    cx.subscribe(state, |state, _, cx| note(&state, cx)).detach();
    let shared = state.clone();
    cx.observe_global::<Settings>(move |cx| note(&shared, cx)).detach();
    cx.on_action(|RunCommand(id): &RunCommand, cx| {
        if let Some(recording) = &mut cx.global_mut::<Stagehand>().recording {
            steps::push(&mut recording.steps, Step::Command { id: id.to_string() });
        }
    });
}

fn scene(state: &AppState, settings: &Settings) -> Scene {
    let title = |id: &banyan_client::Id| state.store.session(id)?.info.title.clone();
    Scene {
        stage: state.stage,
        session: state.active.as_ref().map(|id| (id.to_string(), title(id).unwrap_or_default())),
        live: state.is_live(),
        scheme: settings.scheme.clone(),
        mode: settings.appearance,
        sessions: settings.show_sessions,
        chat: settings.show_chat,
        timeline: settings.show_timeline,
    }
}

/// While recording, turns what just changed into steps, however the user did it.
fn note(state: &Entity<AppState>, cx: &mut App) {
    if cx.global::<Stagehand>().recording.is_none() {
        return;
    }
    let after = scene(state.read(cx), Settings::get(cx));
    let Some(recording) = &mut cx.global_mut::<Stagehand>().recording else { return };
    let new = steps::between(&recording.before, &after);
    recording.before = after;
    if new.is_empty() {
        return;
    }
    for step in new {
        steps::push(&mut recording.steps, step);
    }
    cx.refresh_windows();
}

fn record(state: &Entity<AppState>, cx: &mut App) {
    stop(cx);
    let before = scene(state.read(cx), Settings::get(cx));
    cx.global_mut::<Stagehand>().recording = Some(Recording { before, steps: Vec::new() });
    cx.refresh_windows();
}

/// Keeps what was recorded and opens it, so it can be named and changed.
fn finish(state: &Entity<AppState>, window: &mut Window, cx: &mut App) {
    let Some(recording) = cx.global_mut::<Stagehand>().recording.take() else { return };
    cx.refresh_windows();
    if recording.steps.is_empty() {
        return;
    }
    let added = change(cx, |options| {
        let name = options.free_name("My macro");
        options.add(name, recording.steps)
    });
    if added.is_none() {
        let text = format!("{MOST} macros is the most. Delete one first.");
        return state.update(cx, |state, cx| state.notice(text, cx));
    }
    show(added, state, window, cx);
}

/// Ends a macro that runs and drops a recording.
fn stop(cx: &mut App) {
    let hand = cx.global_mut::<Stagehand>();
    if hand.running.take().is_none() && hand.recording.take().is_none() {
        return;
    }
    cx.refresh_windows();
}

fn play(id: usize, state: &Entity<AppState>, window: &mut Window, cx: &mut App) {
    let Some(one) = options(cx).get(id).cloned() else { return };
    let hand = cx.global_mut::<Stagehand>();
    // What a macro does is not something the user does.
    hand.recording = None;
    hand.run += 1;
    let run = hand.run;
    hand.running = Some(Running { name: one.name.into(), runner: Runner::new(one.steps, now()) });
    cx.refresh_windows();
    let (state, window) = (state.downgrade(), window.window_handle());
    cx.spawn(async move |cx| {
        loop {
            let wait = window.update(cx, |_, window, cx| {
                let state = state.upgrade()?;
                turn(run, &state, window, cx)
            });
            let Ok(Some(wait)) = wait else { return };
            cx.background_executor().timer(wait).await;
        }
    })
    .detach();
}

/// Does what is due now and says when to look again.
fn turn(run: u64, state: &Entity<AppState>, window: &mut Window, cx: &mut App) -> Option<Duration> {
    let shared = state.read(cx);
    let working = shared.family().iter().filter_map(|id| shared.store.session(id)).any(|session| session.run.is_live());
    let hand = cx.global_mut::<Stagehand>();
    if hand.run != run {
        return None;
    }
    let running = hand.running.as_mut()?;
    let name = running.name.clone();
    let failed = match running.runner.turn(World { now: now(), working }) {
        Turn::Do(step) => match perform(&step, state, window, cx) {
            Ok(()) => {
                cx.refresh_windows();
                // Long enough to see each step happen.
                return Some(Duration::from_millis(220));
            }
            Err(why) => Some(why),
        },
        Turn::Wait(wait) => return Some(Duration::from_millis(wait)),
        Turn::Done => None,
        Turn::GaveUp => Some("the run did not finish within two hours".into()),
    };
    cx.global_mut::<Stagehand>().running = None;
    cx.refresh_windows();
    if let Some(why) = failed {
        state.update(cx, |state, cx| state.notice(format!("{name} stopped: {why}."), cx));
    }
    None
}

/// Every step only moves the view or changes how things look. None can send a prompt, run a
/// shell command, merge or delete.
fn perform(step: &Step, state: &Entity<AppState>, window: &mut Window, cx: &mut App) -> Result<(), String> {
    match step {
        Step::Go { stage } => {
            let stage = steps::stage(stage).ok_or("that view does not exist here")?;
            state.update(cx, |state, cx| state.show(stage, cx));
        }
        Step::Panel { panel, on } => Settings::change(cx, |s| match panel {
            Panel::Sessions => s.show_sessions = *on,
            Panel::Chat => s.show_chat = *on,
            Panel::Timeline => s.show_timeline = *on,
        }),
        Step::Scheme { id } => {
            let own = Settings::get(cx).custom_schemes.iter().any(|own| own.id() == *id);
            if !own && !SCHEMES.iter().any(|scheme| scheme.id == id) {
                return Err("that colour scheme is gone".into());
            }
            Settings::change(cx, |s| s.scheme.clone_from(id));
        }
        Step::Mode { mode } => Settings::change(cx, |s| s.appearance = *mode),
        Step::Session { title } => {
            let shared = state.read(cx);
            let roots = shared.store.roots();
            let titles: Vec<&str> = roots.iter().map(|root| root.info.title.as_deref().unwrap_or_default()).collect();
            let found = steps::closest(&titles, title).map(|at| roots[at].info.id.clone());
            let id = found.ok_or_else(|| format!("no session is named {title}"))?;
            state.update(cx, |state, cx| state.open(id, cx));
        }
        Step::NewSession => state.update(cx, |state, cx| state.close(cx)),
        Step::Live => state.update(cx, |state, cx| state.seek(None, cx)),
        Step::Command { id } => {
            let known = super::commands(Settings::get(cx)).find(|command| command.id == id);
            let command =
                known.filter(|_| !steps::own(id)).ok_or("one of its commands is not there. Is its feature on?")?;
            (command.run)(state, window, cx);
        }
        Step::WaitDone | Step::Pause { .. } => {}
    }
    Ok(())
}

/// A step in words.
fn words(step: &Step, settings: &Settings) -> String {
    match step {
        Step::Go { stage } => {
            let label = Stage::ALL.iter().find(|(known, _)| steps::stage(stage) == Some(*known));
            format!("Go to {}", label.map_or(stage.as_str(), |(_, label)| label))
        }
        Step::Panel { panel, on } => format!("{} {}", if *on { "Show" } else { "Hide" }, panel.label()),
        Step::Scheme { id } => {
            let own = settings.custom_schemes.iter().find(|own| own.id() == *id).map(|own| own.name.clone());
            format!("Colours: {}", own.unwrap_or_else(|| theme::Scheme::find(id).name.into()))
        }
        Step::Mode { mode } => match mode {
            Appearance::System => "Mode: as the system",
            Appearance::Light => "Mode: light",
            Appearance::Dark => "Mode: dark",
        }
        .into(),
        Step::Session { title } => format!("Open the session {title}"),
        Step::NewSession => "Start with a new session".into(),
        Step::Live => "Back to live".into(),
        Step::Command { id } => super::commands(settings)
            .find(|command| command.id == id)
            .map_or_else(|| format!("{id} (its feature is off)"), |command| command.label.into()),
        Step::WaitDone => "Wait until the run finishes".into(),
        Step::Pause { seconds: 1 } => "Wait 1 second".into(),
        Step::Pause { seconds } => format!("Wait {seconds} seconds"),
    }
}

/// Says over the stage that a macro runs or is being recorded, with the way out.
fn bar(state: &Entity<AppState>, _: &mut Window, cx: &mut App) -> Option<AnyElement> {
    let settings = Settings::get(cx);
    let hand = cx.global::<Stagehand>();
    let p = Palette::of(cx);
    let button = |id: &'static str, label: &'static str| Button::new(id).small().label(label);
    let (dot, title, detail, buttons): (_, SharedString, String, Vec<Button>) = match (&hand.running, &hand.recording) {
        (Some(running), _) => {
            let (at, of) = running.runner.progress();
            let step = running.runner.step().map(|step| words(step, settings)).unwrap_or_default();
            let stop = button("macro-stop", "Stop").on_click(|_, _, cx| stop(cx));
            (p.lime, running.name.clone(), format!("{at} of {of}: {step}"), vec![stop])
        }
        (None, Some(recording)) => {
            let last = recording.steps.last().map(|step| words(step, settings));
            let said = match (recording.steps.len(), last) {
                (_, None) => "Do the steps now: change the view, open a session, pick colours.".to_owned(),
                (1, Some(last)) => format!("1 step: {last}"),
                (count, Some(last)) => format!("{count} steps, last: {last}"),
            };
            let wait = button("macro-wait", "Add a wait").ghost().tooltip("Wait here until the run finishes").on_click(
                |_, _, cx| {
                    if let Some(recording) = &mut cx.global_mut::<Stagehand>().recording {
                        steps::push(&mut recording.steps, Step::WaitDone);
                    }
                    cx.refresh_windows();
                },
            );
            let cancel = button("macro-cancel", "Cancel").ghost().on_click(|_, _, cx| stop(cx));
            let state = state.clone();
            let done = button("macro-done", "Done")
                .primary()
                .disabled(recording.steps.is_empty())
                .on_click(move |_, window, cx| finish(&state, window, cx));
            (p.coral, "Recording".into(), said, vec![wait, cancel, done])
        }
        (None, None) => return None,
    };
    let left = if settings.show_sessions { 250. } else { 0. };
    let right = if settings.show_chat { settings.chat_width } else { 0. };
    let bottom = if settings.show_timeline { 116. } else { 0. };
    Some(
        h_flex()
            .absolute()
            .left(px(left))
            .right(px(right))
            .bottom(px(bottom + 14.))
            .px_3()
            .justify_center()
            .child(
                h_flex()
                    .id("macro-bar")
                    .min_w_0()
                    .max_w(px(620.))
                    .min_h(px(44.))
                    .py_1()
                    .pl_3()
                    .pr_2()
                    .gap_2()
                    .rounded(px(10.))
                    .border_1()
                    .border_color(p.line_strong)
                    .bg(p.raised)
                    .occlude()
                    .child(div().size(px(8.)).flex_none().rounded_full().bg(dot))
                    .child(
                        v_flex()
                            .min_w_0()
                            .child(div().truncate().text_sm().font_medium().child(title))
                            .child(div().truncate().text_xs().text_color(p.muted).child(detail)),
                    )
                    .child(h_flex().flex_none().pl_2().gap_1().children(buttons)),
            )
            .into_any_element(),
    )
}

pub fn open(state: &Entity<AppState>, window: &mut Window, cx: &mut App) {
    show(None, state, window, cx);
}

fn show(id: Option<usize>, state: &Entity<AppState>, window: &mut Window, cx: &mut App) {
    if window.has_active_dialog(cx) {
        window.close_all_dialogs(cx);
    }
    let state = state.clone();
    let view = cx.new(|cx| Editor::new(id, state, window, cx));
    window.open_dialog(cx, move |dialog: Dialog, window, _| {
        let size = window.viewport_size();
        let height = (size.height - px(150.)).clamp(px(300.), px(600.));
        dialog
            .title("Macros")
            .w((size.width - px(48.)).min(px(920.)))
            .margin_top(((size.height - height - px(90.)) / 2.).max(px(12.)))
            .child(div().h(height).child(view.clone()))
    });
}

struct Editor {
    state: Entity<AppState>,
    chosen: Option<usize>,
    name: Entity<InputState>,
    session: Entity<InputState>,
    /// The delete button was pressed once.
    sure: bool,
    _subscriptions: Vec<Subscription>,
}

impl Editor {
    fn new(id: Option<usize>, state: Entity<AppState>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let name = cx.new(|cx| InputState::new(window, cx).placeholder("Name"));
        let session = cx.new(|cx| InputState::new(window, cx).placeholder("Session name, or a part of it"));
        let subscriptions = vec![
            cx.observe_global::<Settings>(|_, cx| cx.notify()),
            cx.subscribe(&name, |this, input, event: &InputEvent, cx| {
                let InputEvent::Change = event else { return };
                let typed: String = input.read(cx).value().trim().chars().take(40).collect();
                if typed.is_empty() {
                    return;
                }
                this.edit(cx, |one| one.name = typed);
            }),
            cx.subscribe_in(&session, window, |this, _, event: &InputEvent, window, cx| {
                if let InputEvent::PressEnter { .. } = event {
                    this.add_session(window, cx);
                }
            }),
        ];
        let mut this = Self { state, chosen: None, name, session, sure: false, _subscriptions: subscriptions };
        let first = id.or_else(|| options(cx).macros.first().map(|one| one.id));
        this.choose(first, window, cx);
        this
    }

    fn choose(&mut self, id: Option<usize>, window: &mut Window, cx: &mut Context<Self>) {
        self.chosen = None;
        self.sure = false;
        let name = id.and_then(|id| options(cx).get(id).map(|one| one.name.clone())).unwrap_or_default();
        self.name.update(cx, |input, cx| input.set_value(name, window, cx));
        self.chosen = id;
        cx.notify();
    }

    fn edit(&self, cx: &mut App, edit: impl FnOnce(&mut Macro)) {
        let Some(id) = self.chosen else { return };
        change(cx, |options| {
            if let Some(one) = options.macros.iter_mut().find(|one| one.id == id) {
                edit(one);
            }
        });
    }

    fn add(&mut self, name: &str, steps: Vec<Step>, window: &mut Window, cx: &mut Context<Self>) {
        let added = change(cx, |options| {
            let name = options.free_name(name);
            options.add(name, steps)
        });
        if added.is_some() {
            self.choose(added, window, cx);
        }
    }

    fn add_step(&mut self, step: Step, cx: &mut Context<Self>) {
        self.edit(cx, |one| {
            if one.steps.len() < MOST_STEPS {
                one.steps.push(step);
            }
        });
    }

    fn add_session(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let title: String = self.session.read(cx).value().trim().chars().take(120).collect();
        if title.is_empty() {
            return;
        }
        self.add_step(Step::Session { title }, cx);
        self.session.update(cx, |input, cx| input.set_value("", window, cx));
    }

    fn list(&self, p: Palette, cx: &mut Context<Self>) -> Div {
        let options = options(cx);
        let full = options.macros.len() >= MOST;
        let rows = options.macros.iter().map(|one| {
            let id = one.id;
            let count = one.steps.len();
            h_flex()
                .id(("macro", id))
                .role(Role::Button)
                .aria_label(one.name.clone())
                .tab_index(0)
                .h(px(34.))
                .flex_none()
                .px_2()
                .gap_2()
                .rounded(px(7.))
                .border_1()
                .border_color(gpui_kit::transparent_black())
                .focus_visible(|row| row.border_color(p.lime))
                .cursor_pointer()
                .when(self.chosen == Some(id), |row| row.bg(p.lifted))
                .hover(|row| row.bg(p.lifted))
                .child(div().flex_1().min_w_0().truncate().text_sm().child(one.name.clone()))
                .child(div().flex_none().text_xs().text_color(p.faint).child(count.to_string()))
                .on_click(cx.listener(move |this, _, window, cx| this.choose(Some(id), window, cx)))
        });
        v_flex()
            .w(px(220.))
            .flex_none()
            .h_full()
            .gap_2()
            .pr_3()
            .border_r_1()
            .border_color(p.line)
            .child(
                h_flex()
                    .gap_2()
                    .child(
                        Button::new("macro-record")
                            .small()
                            .icon(Icon::empty().path("icons/circle-dot.svg"))
                            .label("Record")
                            .tooltip("Close this and do the steps once")
                            .disabled(full)
                            .on_click(cx.listener(|this, _, window, cx| {
                                window.close_dialog(cx);
                                record(&this.state, cx);
                            })),
                    )
                    .child(
                        Button::new("macro-new")
                            .small()
                            .ghost()
                            .label("New")
                            .disabled(full)
                            .on_click(cx.listener(|this, _, window, cx| this.add("My macro", Vec::new(), window, cx))),
                    ),
            )
            .child(v_flex().id("macro-list").flex_1().min_h_0().overflow_y_scroll().gap(px(2.)).children(rows))
    }

    fn empty(&self, p: Palette, cx: &mut Context<Self>) -> Div {
        let examples = steps::examples().into_iter().enumerate().map(|(ix, (name, line, made))| {
            h_flex()
                .gap_3()
                .py_2()
                .border_b_1()
                .border_color(p.line)
                .child(
                    v_flex()
                        .flex_1()
                        .min_w_0()
                        .child(div().text_sm().child(name))
                        .child(div().text_sm().text_color(p.muted).child(line)),
                )
                .child(
                    Button::new(("macro-example", ix))
                        .small()
                        .label("Add")
                        .accessibility_label(format!("Add {name}"))
                        .on_click(cx.listener(move |this, _, window, cx| this.add(name, made.clone(), window, cx))),
                )
        });
        v_flex()
            .flex_1()
            .min_w_0()
            .gap_1()
            .child(div().font_medium().child("No macros yet"))
            .child(
                div().text_sm().text_color(p.muted).child(
                    "Record one: press Record, do the steps in the app, press Done. Or start from one of these.",
                ),
            )
            .children(examples)
    }

    fn steps(&self, one: &Macro, p: Palette, cx: &mut Context<Self>) -> Stateful<Div> {
        let settings = Settings::get(cx);
        let last = one.steps.len().saturating_sub(1);
        let tool = |id: SharedString, icon: &'static str, tip: String| {
            Button::new(id).ghost().xsmall().icon(Icon::empty().path(icon)).tooltip(tip)
        };
        let rows: Vec<_> = one.steps.iter().map(|step| words(step, settings)).enumerate().collect();
        let rows = rows.into_iter().map(|(ix, text)| {
            let waits = matches!(one.steps[ix], Step::WaitDone | Step::Pause { .. });
            h_flex()
                .h(px(32.))
                .flex_none()
                .gap_2()
                .border_b_1()
                .border_color(p.line)
                .child(div().w(px(20.)).flex_none().text_xs().text_color(p.faint).child((ix + 1).to_string()))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .text_sm()
                        .when(waits, |text| text.text_color(p.muted))
                        .child(text.clone()),
                )
                .child(
                    tool(format!("step-up-{ix}").into(), "icons/arrow-up.svg", format!("Move up: {text}"))
                        .disabled(ix == 0)
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.edit(cx, |one| steps::swap(&mut one.steps, ix, ix.wrapping_sub(1)));
                        })),
                )
                .child(
                    tool(format!("step-down-{ix}").into(), "icons/arrow-down.svg", format!("Move down: {text}"))
                        .disabled(ix == last)
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.edit(cx, |one| steps::swap(&mut one.steps, ix, ix + 1));
                        })),
                )
                .child(tool(format!("step-out-{ix}").into(), "icons/x.svg", format!("Remove: {text}")).on_click(
                    cx.listener(move |this, _, _, cx| {
                        this.edit(cx, |one| {
                            if ix < one.steps.len() {
                                one.steps.remove(ix);
                            }
                        });
                    }),
                ))
        });
        v_flex()
            .id("macro-steps")
            .flex_1()
            .min_h(px(96.))
            .overflow_y_scroll()
            .children(rows)
            .when(one.steps.is_empty(), |list| {
                list.child(div().py_2().text_sm().text_color(p.muted).child("No steps yet. Add some below."))
            })
    }

    fn choices(&self, full: bool, p: Palette, cx: &mut Context<Self>) -> Stateful<Div> {
        let settings = Settings::get(cx);
        let group = |title: &'static str, choices: Vec<(String, Step)>, cx: &mut Context<Self>| {
            let chips = choices.into_iter().map(|(label, step)| {
                let said = words(&step, Settings::get(cx));
                Button::new(SharedString::from(format!("add-{title}-{label}")))
                    .xsmall()
                    .label(label)
                    .accessibility_label(format!("Add: {said}"))
                    .disabled(full)
                    .on_click(cx.listener(move |this, _, _, cx| this.add_step(step.clone(), cx)))
            });
            h_flex()
                .items_start()
                .gap_3()
                .child(div().w(px(70.)).flex_none().text_xs().line_height(px(22.)).text_color(p.muted).child(title))
                .child(h_flex().flex_1().min_w_0().flex_wrap().gap_1().children(chips))
        };
        let go = Stage::ALL.map(|(stage, label)| (label.to_owned(), Step::Go { stage: steps::stage_id(stage).into() }));
        let panels = Panel::ALL
            .into_iter()
            .flat_map(|panel| [true, false].map(|on| Step::Panel { panel, on }))
            .map(|step| (words(&step, settings), step))
            .collect();
        let modes = [("Light", Appearance::Light), ("Dark", Appearance::Dark), ("As the system", Appearance::System)]
            .map(|(label, mode)| (label.to_owned(), Step::Mode { mode }));
        let schemes = SCHEMES.iter().map(|scheme| (scheme.name.to_owned(), scheme.id.to_owned()));
        let own = settings.custom_schemes.iter().map(|own| (own.name.clone(), own.id()));
        let colours =
            modes.into_iter().chain(schemes.chain(own).map(|(name, id)| (name, Step::Scheme { id }))).collect();
        let sessions = vec![("New session".to_owned(), Step::NewSession), ("Back to live".to_owned(), Step::Live)];
        let waits = std::iter::once(("Until the run finishes".to_owned(), Step::WaitDone))
            .chain([2, 5, 30].map(|seconds| (format!("{seconds} seconds"), Step::Pause { seconds })))
            .collect();
        let others: Vec<(String, Step)> = super::commands(settings)
            .filter(|command| !steps::own(command.id))
            .map(|command| (command.label.to_owned(), Step::Command { id: command.id.to_owned() }))
            .collect();
        v_flex()
            .id("macro-choices")
            .flex_none()
            .max_h(px(250.))
            .overflow_y_scroll()
            .gap_2()
            .pt_2()
            .border_t_1()
            .border_color(p.line)
            .child(group("Go to", go.into(), cx))
            .child(group("Panels", panels, cx))
            .child(group("Colours", colours, cx))
            .child(group("Wait", waits, cx))
            .child(group("Sessions", sessions, cx))
            .child(
                h_flex().gap_2().pl(px(82.)).child(div().w(px(250.)).child(Input::new(&self.session).xsmall())).child(
                    Button::new("add-session-step")
                        .xsmall()
                        .label("Open")
                        .tooltip("Add a step that opens the session with this name")
                        .disabled(full)
                        .on_click(cx.listener(|this, _, window, cx| this.add_session(window, cx))),
                ),
            )
            .when(!others.is_empty(), |list| list.child(group("Features", others, cx)))
    }

    fn editor(&self, p: Palette, cx: &mut Context<Self>) -> Option<Div> {
        let one = options(cx).get(self.chosen?)?.clone();
        let id = one.id;
        Some(
            v_flex()
                .flex_1()
                .min_w_0()
                .h_full()
                .gap_2()
                .child(
                    h_flex()
                        .flex_none()
                        .gap_2()
                        .child(div().w(px(240.)).child(Input::new(&self.name).small().aria_label("Macro name")))
                        .child(div().flex_1())
                        .child(
                            Button::new("macro-delete")
                                .small()
                                .ghost()
                                .label(if self.sure { "Really delete?" } else { "Delete" })
                                .selected(self.sure)
                                .on_click(cx.listener(move |this, _, window, cx| {
                                    if !this.sure {
                                        this.sure = true;
                                        return cx.notify();
                                    }
                                    change(cx, |options| options.macros.retain(|one| one.id != id));
                                    let next = options(cx).macros.first().map(|one| one.id);
                                    this.choose(next, window, cx);
                                })),
                        )
                        .child(
                            Button::new("macro-run")
                                .small()
                                .primary()
                                .label("Run")
                                .disabled(one.steps.is_empty())
                                .on_click(cx.listener(move |this, _, window, cx| {
                                    window.close_dialog(cx);
                                    play(id, &this.state, window, cx);
                                })),
                        ),
                )
                .child(self.steps(&one, p, cx))
                .child(self.choices(one.steps.len() >= MOST_STEPS, p, cx)),
        )
    }
}

impl Render for Editor {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = Palette::of(cx);
        let row = h_flex().size_full().items_stretch().gap_4().child(self.list(p, cx));
        match self.editor(p, cx) {
            Some(editor) => row.child(editor),
            None => row.child(self.empty(p, cx)),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn step() -> Vec<Step> {
        vec![Step::Live]
    }

    #[test]
    fn ids_stay_and_are_not_reused_at_once() {
        let mut options = Options::default();
        let first = options.add("A".into(), step()).unwrap();
        let second = options.add("B".into(), step()).unwrap();
        options.macros.retain(|one| one.id != second);
        let third = options.add("C".into(), step()).unwrap();
        assert!(first != second && third != second);
        while options.add("More".into(), step()).is_some() {}
        assert_eq!(options.macros.len(), MOST);
        let mut ids: Vec<_> = options.macros.iter().map(|one| one.id).collect();
        ids.sort_unstable();
        ids.dedup();
        assert_eq!(ids.len(), MOST);
    }

    #[test]
    fn names_do_not_clash() {
        let mut options = Options::default();
        for expected in ["Tidy", "Tidy 2", "Tidy 3"] {
            let name = options.free_name("Tidy");
            assert_eq!(name, expected);
            options.add(name, step());
        }
    }

    #[test]
    fn macros_are_commands_only_while_the_feature_is_on() {
        let mut settings = Settings::default();
        let mut options = Options::default();
        options.add("Morning".into(), step());
        options.add("Empty".into(), Vec::new());
        crate::own::set_options(&mut settings, KEY, &options);
        let ids = |settings: &Settings| -> Vec<(&str, &str)> {
            let made = crate::own::commands(settings).filter(|command| command.id.starts_with("macros.run-"));
            made.map(|command| (command.id, command.label)).collect()
        };
        assert!(ids(&settings).is_empty());
        crate::own::switch(&mut settings, KEY, true);
        assert_eq!(ids(&settings), [("macros.run-0", "Run Morning")]);
        let known = KNOWN.with_borrow(Vec::len);
        assert_eq!(ids(&settings), ids(&settings));
        assert_eq!(KNOWN.with_borrow(Vec::len), known);

        options.macros[0].name = "Evening".into();
        crate::own::set_options(&mut settings, KEY, &options);
        assert_eq!(ids(&settings), [("macros.run-0", "Run Evening")]);
    }

    #[test]
    fn one_unknown_step_does_not_cost_the_macro() {
        let mut settings = Settings::default();
        let file = json!({ "on": true, "macros": [{ "id": 3, "name": "A", "steps": [
            { "do": "live" }, { "do": "shell", "text": "rm" }, { "do": "pause", "seconds": "x" }, { "do": "go", "stage": "map" }
        ] }] });
        settings.extras.insert(KEY.into(), file);
        let options: Options = crate::own::options(&settings, KEY);
        assert_eq!(options.macros[0].steps, [Step::Live, Step::Go { stage: "map".into() }]);
        settings.extras.insert(KEY.into(), json!({ "on": true, "macros": 4 }));
        assert_eq!(crate::own::options::<Options>(&settings, KEY), Options::default());
    }

    #[test]
    fn an_id_from_a_changed_file_cannot_reach_past_the_slots() {
        let mut settings = Settings::default();
        let file = json!({ "on": true, "macros": [{ "id": 9999, "name": "A", "steps": [{ "do": "live" }] }] });
        settings.extras.insert(KEY.into(), file);
        assert!(runnable(&settings).is_empty());
    }
}
