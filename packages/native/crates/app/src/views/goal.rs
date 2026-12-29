//! The open session's goal and to-do list, and the dialog behind the status strip.

use banyan_client::Id;
use banyan_client::api::Prompt;
use banyan_client::goal::{GoalState, GoalStatus};
use banyan_client::todo::{self, Todo, TodoStatus};
use gpui_kit::component::button::Button;
use gpui_kit::component::dialog::Dialog;
use gpui_kit::component::{Icon, IconName, Sizable, WindowExt, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{App, Context, Entity, FontWeight, SharedString, Subscription, Window, div, px};

use crate::state::{AppState, Signal};
use crate::theme::Palette;

struct GoalView {
    state: Entity<AppState>,
    session: Id,
    _subscriptions: Vec<Subscription>,
}

pub fn open(state: &Entity<AppState>, window: &mut Window, cx: &mut App) {
    let Some(session) = state.read(cx).shown().cloned() else {
        return state.update(cx, |state, cx| state.notice("Open a session first.", cx));
    };
    let state_for_view = state.clone();
    let view = cx.new(|cx| {
        let subscriptions = vec![cx.subscribe(&state_for_view, |_: &mut GoalView, _, signal, cx| match signal {
            Signal::Goal(_) | Signal::Active | Signal::Focus => cx.notify(),
            Signal::Store(
                banyan_client::Change::Session(_)
                | banyan_client::Change::Transcript(_)
                | banyan_client::Change::Message { .. },
            ) => cx.notify(),
            _ => {}
        })];
        GoalView { state: state_for_view, session, _subscriptions: subscriptions }
    });
    window.open_dialog(cx, move |dialog: Dialog, window, _| {
        dialog
            .title("Goal and to-do")
            .shadow(Vec::new())
            .close_button(true)
            .on_ok(|_, _, _| false)
            .w((window.viewport_size().width - px(48.)).min(px(620.)))
            .child(view.clone())
    });
}

impl GoalView {
    fn command(&mut self, command: &'static str, cx: &mut Context<Self>) {
        let session = self.session.clone();
        self.state.update(cx, |state, cx| {
            state.call("update the goal", cx, |api| {
                api.run_command(&session, "goal", Prompt { text: command.to_owned(), ..Default::default() })
            });
        });
    }
}

pub fn todos_for(state: &AppState, session: &Id) -> Vec<Todo> {
    let revert = state
        .store
        .session(session)
        .and_then(|session| session.info.revert.as_ref().map(|revert| revert.message.clone()));
    state
        .store
        .transcript(session)
        .map(|transcript| todo::session_todos(&transcript.messages, revert.as_deref()))
        .unwrap_or_default()
}

fn todo_icon(status: TodoStatus) -> IconName {
    match status {
        TodoStatus::Completed => IconName::CircleCheck,
        TodoStatus::InProgress => IconName::LoaderCircle,
        TodoStatus::Pending => IconName::Square,
        TodoStatus::Cancelled => IconName::CircleX,
    }
}

fn todo_colour(status: TodoStatus, p: &Palette) -> gpui_kit::Hsla {
    match status {
        TodoStatus::Completed => p.leaf,
        TodoStatus::InProgress => p.sky,
        TodoStatus::Pending => p.muted,
        TodoStatus::Cancelled => p.faint,
    }
}

impl Render for GoalView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = Palette::of(cx);
        let state = self.state.read(cx);
        let goal = state.goal(&self.session).cloned();
        let todos = todos_for(state, &self.session);
        let demo = state.demo.is_some();

        let mut column = v_flex().gap_4();
        column = column.child(match &goal {
            Some(goal) => goal_section(goal, demo, &p, cx),
            None => v_flex()
                .gap_1()
                .child(div().text_xs().text_color(p.faint).child("Goal"))
                .child(div().text_sm().text_color(p.muted).child("No goal is set.")),
        });
        column.child(todo_section(&todos, &p))
    }
}

fn goal_section(goal: &GoalState, demo: bool, p: &Palette, cx: &mut Context<GoalView>) -> gpui_kit::Div {
    let mut section = v_flex()
        .gap_2()
        .child(
            h_flex()
                .gap_2()
                .items_center()
                .child(div().text_sm().font_weight(FontWeight::MEDIUM).text_color(p.text).child(goal.label())),
        )
        .child(v_flex().gap_1().child(div().text_sm().child(goal.objective.clone())));
    if let Some(reason) = &goal.reason {
        section = section.child(
            v_flex()
                .gap_1()
                .child(div().text_xs().text_color(p.faint).child("Reason"))
                .child(div().text_sm().text_color(p.muted).child(reason.clone())),
        );
    }
    if goal.max_rounds > 0 {
        section = section.child(
            v_flex()
                .gap_1()
                .child(div().text_xs().text_color(p.faint).child("Rounds"))
                .child(div().text_sm().child(format!("{} of {}", goal.rounds, goal.max_rounds))),
        );
    }
    if !demo {
        section = section.child(
            h_flex()
                .gap_2()
                .when(goal.status == GoalStatus::Active, |row| {
                    row.child(
                        Button::new("goal-pause")
                            .small()
                            .label("Pause")
                            .on_click(cx.listener(|this, _, _, cx| this.command("pause", cx))),
                    )
                })
                .when(goal.status == GoalStatus::Paused, |row| {
                    row.child(
                        Button::new("goal-resume")
                            .small()
                            .label("Resume")
                            .on_click(cx.listener(|this, _, _, cx| this.command("resume", cx))),
                    )
                })
                .child(
                    Button::new("goal-clear")
                        .small()
                        .label("Clear")
                        .on_click(cx.listener(|this, _, _, cx| this.command("clear", cx))),
                ),
        );
    }
    section
}

fn todo_section(todos: &[Todo], p: &Palette) -> gpui_kit::Div {
    let summary = todo::progress(todos);
    let heading =
        if summary.total == 0 { "To-do".to_owned() } else { format!("To-do {} of {}", summary.done, summary.total) };
    let section = v_flex().gap_2().child(div().text_xs().text_color(p.faint).child(heading));
    if todos.is_empty() {
        return section.child(div().text_sm().text_color(p.muted).child("No to-do list."));
    }
    section.child(div().id("goal-todos").max_h(px(360.)).overflow_y_scroll().child(v_flex().gap_2().children(
        todos.iter().enumerate().map(|(ix, item)| {
            let colour = todo_colour(item.status, p);
            h_flex()
                .id(SharedString::from(format!("goal-todo-{ix}")))
                .gap_2()
                .items_start()
                .child(Icon::new(todo_icon(item.status)).size(px(14.)).text_color(colour))
                .child(div().flex_1().min_w_0().text_sm().text_color(colour).child(item.content.clone()))
        }),
    )))
}
