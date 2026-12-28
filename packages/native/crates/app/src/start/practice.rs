//! A lesson with scripted agents: the whole app runs against `banyan_client::practice`,
//! and a bar under it says what to try next.

use banyan_client::practice::{Goal, Lesson, Server};
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::{Disableable, Selectable, Sizable, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{AnyElement, App, Entity, EntityId, FontWeight, Global, Role, Subscription, Task, Window, div, px};

use super::{Command, Piece, host};
use crate::settings::Settings;
use crate::state::{AppState, Signal, Source};
use crate::theme::Palette;

const ID: &str = "practice";

pub const PIECE: Option<Piece> = Some(Piece {
    commands: &[Command {
        label: "Practice with scripted agents",
        about: "Send, steer, allow, answer and stop, in about five minutes. No model runs and no file changes.",
        run: start,
    }],
    begin: Some(begin),
    bar: Some(bar),
    ..Piece::new(ID, "Practice", "Learn to steer agents in a scripted session where nothing is at stake.")
});

/// The practice that is on. It lives outside the window's content, which each launch replaces.
#[derive(Default)]
struct Practice {
    running: Option<Running>,
    /// A server is on its way, so a second click does nothing.
    starting: Option<Task<()>>,
}

impl Global for Practice {}

struct Running {
    server: Server,
    back: Back,
    lesson: Lesson,
    place: bool,
    /// The state that shows this practice, once the app has opened on it.
    shown: Option<EntityId>,
    _lessons: Task<()>,
    _subscriptions: Vec<Subscription>,
}

/// Where the user came from.
#[derive(Clone, Debug, PartialEq)]
enum Back {
    Demo(Option<String>),
    Service(String),
}

impl Back {
    fn from(state: &AppState) -> Self {
        match (&state.demo, state.scenario) {
            (Some(_), scenario) => Self::Demo(scenario.map(|scenario| scenario.id.to_owned())),
            (None, _) => Self::Service(state.directory.clone()),
        }
    }

    fn source(self) -> Source {
        match self {
            Self::Demo(None) => Source::Demo,
            Self::Demo(Some(id)) => Source::Scenario { id, hold: false },
            Self::Service(directory) => {
                Source::Service { directory: Some(directory).filter(|directory| !directory.is_empty()) }
            }
        }
    }

    fn label(&self) -> &'static str {
        match self {
            Self::Demo(_) => "Go back to the demo",
            Self::Service(_) => "Go back to your own sessions",
        }
    }
}

/// Opens the app on a new lesson. Called during one, it starts over.
fn start(state: &Entity<AppState>, window: &mut Window, cx: &mut App) {
    let practice = cx.default_global::<Practice>();
    if practice.starting.is_some() {
        return;
    }
    let known = practice.running.as_ref().map(|running| running.back.clone());
    let back = known.unwrap_or_else(|| Back::from(state.read(cx)));
    let state = state.downgrade();
    let starting = window.spawn(cx, async move |cx| {
        let started = Server::start(1.0).await;
        cx.update(|window, cx| {
            cx.default_global::<Practice>().starting = None;
            match started {
                Ok(server) => open(server, back, window, cx),
                Err(error) => {
                    state.update(cx, |state, cx| state.notice(format!("Could not start practice: {error}"), cx)).ok();
                }
            }
        })
        .ok();
    });
    cx.default_global::<Practice>().starting = Some(starting);
}

fn open(server: Server, back: Back, window: &mut Window, cx: &mut App) {
    let endpoint = server.endpoint();
    let mut lessons = server.lessons();
    let watch = cx.spawn(async move |cx| {
        while lessons.changed().await.is_ok() {
            let lesson = lessons.borrow_and_update().clone();
            cx.update(|cx| {
                if let Some(running) = &mut cx.default_global::<Practice>().running {
                    running.place &= running.lesson.goal == lesson.goal;
                    running.lesson = lesson;
                }
                host::refresh(cx);
            });
        }
    });
    let lesson = server.lesson();
    let running =
        Running { server, back, lesson, place: false, shown: None, _lessons: watch, _subscriptions: Vec::new() };
    let old = cx.default_global::<Practice>().running.replace(running);
    host::launch(Source::Endpoint(endpoint), window, cx);
    // The old window content goes first, so it never sees its server disappear.
    window.defer(cx, move |_, _| drop(old));
}

/// Ties the lesson to the state it shows in, or ends it when the app opened on something else.
fn begin(state: &Entity<AppState>, window: &mut Window, cx: &mut App) {
    let Some(running) = &mut cx.default_global::<Practice>().running else { return };
    if running.shown == Some(state.entity_id()) {
        return;
    }
    if running.shown.is_some() {
        cx.default_global::<Practice>().running = None;
        return;
    }
    running.shown = Some(state.entity_id());
    let directory = running.server.directory();
    state.update(cx, |state, cx| {
        state.directory = directory;
        cx.notify();
    });
    let opened = cx.subscribe(state, |state, signal, cx| {
        let Some(running) = &cx.default_global::<Practice>().running else { return };
        if matches!(signal, Signal::Focus | Signal::Active)
            && let Some(session) = state.read(cx).focus.clone()
        {
            running.server.opened(session);
        }
    });
    // Without its bar there would be no way out, so turning the piece off leaves practice.
    let switched = window.observe_global::<Settings>(cx, |window, cx| {
        if !super::on(ID, cx) {
            leave(window, cx);
        }
    });
    if let Some(running) = &mut cx.default_global::<Practice>().running {
        running._subscriptions = vec![opened, switched];
    }
}

fn leave(window: &mut Window, cx: &mut App) {
    let Some(running) = cx.default_global::<Practice>().running.take() else { return };
    host::launch(running.back.clone().source(), window, cx);
    window.defer(cx, move |_, _| drop(running));
}

fn skip(state: &Entity<AppState>, cx: &mut App) {
    let Some(running) = &cx.default_global::<Practice>().running else { return };
    let first = running.lesson.goal == Some(Goal::Send);
    running.server.skip();
    if first && let Some(lead) = running.server.lead() {
        state.update(cx, |state, cx| state.open(lead, cx));
    }
}

/// Shows where the goal is, and opens the chat it happens in.
fn show_place(state: &Entity<AppState>, cx: &mut App) {
    let Some(running) = &mut cx.default_global::<Practice>().running else { return };
    running.place = !running.place;
    if running.place {
        let session = running.lesson.session.clone();
        Settings::change(cx, |settings| settings.show_chat = true);
        if let Some(session) = session {
            state.update(cx, |state, cx| state.open(session, cx));
        }
    }
    host::refresh(cx);
}

fn bar(state: &Entity<AppState>, _: &mut Window, cx: &mut App) -> Option<AnyElement> {
    let practice = cx.try_global::<Practice>()?;
    let running = practice.running.as_ref().filter(|running| running.shown == Some(state.entity_id()))?;
    let p = Palette::of(cx);
    let Lesson { goal, help, done, skipped, .. } = running.lesson.clone();
    let (place, starting, back) = (running.place, practice.starting.is_some(), running.back.label());
    let total = Goal::ALL.len();
    let title = goal.map_or("Practice is done", Goal::title);
    let progress = match goal {
        Some(goal) => format!("{} of {total}", goal.number()),
        None => format!("{done} of {total} done"),
    };
    let marks = Goal::ALL.map(|step| {
        let now = goal == Some(step);
        let past = goal.is_none_or(|goal| step < goal);
        div().flex_1().h(px(4.)).rounded(px(2.)).bg(if now {
            p.lime
        } else if past {
            p.moss
        } else {
            p.line_strong
        })
    });
    let left = v_flex()
        .flex_none()
        .w(px(132.))
        .gap(px(6.))
        .child(
            h_flex()
                .justify_between()
                .text_xs()
                .child(div().font_weight(FontWeight::MEDIUM).child("Practice"))
                .child(div().text_color(p.muted).child(progress.clone())),
        )
        .child(h_flex().gap(px(3.)).children(marks))
        .child(div().text_xs().text_color(p.muted).child("The agents are scripted"));
    let words = v_flex()
        .id("practice-goal")
        .role(Role::Status)
        .aria_label(format!("Practice, {progress}. {title}. {help}"))
        .flex_1()
        .min_w_0()
        .child(div().text_sm().font_weight(FontWeight::SEMIBOLD).child(title))
        .child(div().text_sm().child(help))
        .children(goal.filter(|_| place).map(|goal| div().pt_1().text_sm().text_color(p.muted).child(goal.place())));
    let leaving = Button::new("practice-leave")
        .small()
        .label("Leave practice")
        .tooltip(back)
        .on_click(|_, window, cx| leave(window, cx));
    let buttons = h_flex().flex_none().gap_2();
    let buttons = if goal.is_some() {
        let (shown, skipping) = (state.clone(), state.clone());
        buttons
            .child(
                Button::new("practice-place")
                    .small()
                    .label("Show me where")
                    .selected(place)
                    .on_click(move |_, _, cx| show_place(&shown, cx)),
            )
            .child(
                Button::new("practice-skip")
                    .small()
                    .ghost()
                    .label("Skip")
                    .tooltip("Go on without this step")
                    .on_click(move |_, _, cx| skip(&skipping, cx)),
            )
            .child(leaving.ghost())
    } else {
        let again = state.clone();
        buttons
            .child(
                Button::new("practice-again")
                    .small()
                    .label("Start again")
                    .disabled(starting)
                    .on_click(move |_, window, cx| start(&again, window, cx)),
            )
            .child(if skipped == 0 { leaving.primary() } else { leaving })
    };
    Some(
        h_flex()
            .id("practice-bar")
            .flex_none()
            .w_full()
            .items_center()
            .gap_4()
            .px_4()
            .py_3()
            .border_t_1()
            .border_color(p.line_strong)
            .bg(p.raised)
            .text_color(p.text)
            .child(left)
            .child(words)
            .child(buttons)
            .into_any_element(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn leaving_goes_back_to_where_the_user_was() {
        let demo = Back::Demo(Some("race".into())).source();
        assert!(matches!(demo, Source::Scenario { id, hold: false } if id == "race"));
        assert!(matches!(Back::Demo(None).source(), Source::Demo));
        let folder = Back::Service("C:\\work".into()).source();
        assert!(matches!(folder, Source::Service { directory: Some(directory) } if directory == "C:\\work"));
        assert!(matches!(Back::Service(String::new()).source(), Source::Service { directory: None }));
    }
}
