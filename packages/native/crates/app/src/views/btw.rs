//! Side questions: ask the open session's model without adding anything to the conversation.

use banyan_client::Id;
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::dialog::Dialog;
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::text::TextView;
use gpui_kit::component::{Sizable, WindowExt, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{App, ClipboardItem, Context, ElementId, Entity, SharedString, Subscription, Window, div, px};

use crate::state::AppState;
use crate::theme::Palette;

const INSTRUCTIONS: &str = "The user is asking a quick side question about the conversation so far. Answer directly and concisely in markdown from what you already know. Do not call any tools and do not take any actions.";

enum Phase {
    Editing,
    Thinking { question: String },
    Answered { question: String, answer: String },
}

struct BtwView {
    state: Entity<AppState>,
    session: Id,
    input: Entity<InputState>,
    phase: Phase,
    error: Option<SharedString>,
    _subscription: Subscription,
}

/// False when nothing opened, after a notice that says why.
pub fn open(state: &Entity<AppState>, question: Option<String>, window: &mut Window, cx: &mut App) -> bool {
    let read = state.read(cx);
    let refusal = if read.demo.is_some() {
        Some("Side questions are not available in the demo.")
    } else if read.api.is_none() {
        Some("Could not ask a side question: the service is not connected.")
    } else {
        None
    };
    let session = read.shown().cloned().ok_or("Open a session first.");
    let session = match refusal.map_or(session, Err) {
        Ok(session) => session,
        Err(reason) => {
            state.update(cx, |state, cx| state.notice(reason, cx));
            return false;
        }
    };
    let question = question.map(|text| text.trim().to_owned()).filter(|text| !text.is_empty());
    let initial = question.clone().unwrap_or_default();
    let state_for_view = state.clone();
    let view = cx.new(|cx| {
        let input =
            cx.new(|cx| InputState::new(window, cx).placeholder("Ask a short side question").default_value(initial));
        let subscription = cx.subscribe(&input, |this: &mut BtwView, _, event, cx| {
            if matches!(event, InputEvent::PressEnter { .. }) {
                this.ask(cx);
            }
        });
        BtwView {
            state: state_for_view,
            session: session.clone(),
            input,
            phase: Phase::Editing,
            error: None,
            _subscription: subscription,
        }
    });
    if let Some(question) = question {
        view.update(cx, |view, cx| view.start(question, cx));
    } else {
        let field = view.read(cx).input.clone();
        window.defer(cx, move |window, cx| field.update(cx, |input, cx| input.focus(window, cx)));
    }
    window.open_dialog(cx, move |dialog: Dialog, window, _| {
        dialog
            .title("Ask a side question")
            .shadow(Vec::new())
            .close_button(true)
            .on_ok(|_, _, _| false)
            .w((window.viewport_size().width - px(48.)).min(px(620.)))
            .child(view.clone())
    });
    true
}

impl BtwView {
    fn ask(&mut self, cx: &mut Context<Self>) {
        let question = self.input.read(cx).value().trim().to_owned();
        if question.is_empty() {
            self.error = Some("Type a question first.".into());
            cx.notify();
            return;
        }
        self.start(question, cx);
    }

    fn start(&mut self, question: String, cx: &mut Context<Self>) {
        let Some(api) = self.state.read(cx).api.clone() else {
            self.phase = Phase::Editing;
            self.error = Some("Could not ask a side question: the service is not connected.".into());
            cx.notify();
            return;
        };
        let session = self.session.clone();
        self.error = None;
        self.phase = Phase::Thinking { question: question.clone() };
        cx.notify();
        cx.spawn(async move |this, cx| {
            let answer = api.generate(&session, format!("{INSTRUCTIONS}\n\n{question}")).await;
            this.update(cx, |this, cx| {
                match answer {
                    Ok(answer) if answer.trim().is_empty() => {
                        this.phase = Phase::Editing;
                        this.error = Some("The model gave no answer. Try asking again.".into());
                    }
                    Ok(answer) => {
                        this.phase = Phase::Answered { question, answer: answer.trim().to_owned() };
                    }
                    Err(error) => {
                        this.phase = Phase::Editing;
                        this.error = Some(format!("Could not ask the question: {error}").into());
                    }
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    fn another(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.phase = Phase::Editing;
        self.error = None;
        self.input.update(cx, |input, cx| {
            input.set_value("", window, cx);
            input.focus(window, cx);
        });
        cx.notify();
    }
}

impl Render for BtwView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = Palette::of(cx);
        let mut column = v_flex().gap_2();
        match &self.phase {
            Phase::Editing => {
                column = column.child(Input::new(&self.input));
            }
            Phase::Thinking { question } => {
                column = column
                    .child(div().text_xs().text_color(p.faint).child("Question"))
                    .child(div().text_sm().child(question.clone()))
                    .child(div().text_sm().text_color(p.muted).child("Thinking"));
            }
            Phase::Answered { question, answer } => {
                column =
                    column
                        .child(div().text_xs().text_color(p.faint).child("Question"))
                        .child(div().text_sm().child(question.clone()))
                        .child(div().text_xs().text_color(p.faint).child("Answer"))
                        .child(div().id("btw-answer-scroll").max_h(px(420.)).overflow_y_scroll().child(
                            TextView::markdown(ElementId::from("btw-answer"), SharedString::from(answer.clone())),
                        ));
            }
        }
        if let Some(error) = &self.error {
            column = column.child(div().text_sm().text_color(p.coral).child(error.clone()));
        }
        let footer = h_flex().gap_2();
        match &self.phase {
            Phase::Editing => column.child(
                footer.child(
                    Button::new("btw-ask")
                        .primary()
                        .small()
                        .label("Ask")
                        .on_click(cx.listener(|this, _, _, cx| this.ask(cx))),
                ),
            ),
            Phase::Thinking { .. } => column.child(footer),
            Phase::Answered { answer, .. } => column.child(
                footer
                    .child({
                        let copy = answer.clone();
                        Button::new("btw-copy")
                            .small()
                            .icon(gpui_kit::component::IconName::Copy)
                            .label("Copy")
                            .on_click(move |_, _, cx| cx.write_to_clipboard(ClipboardItem::new_string(copy.clone())))
                    })
                    .child(
                        Button::new("btw-another")
                            .small()
                            .label("Ask another")
                            .on_click(cx.listener(|this, _, window, cx| this.another(window, cx))),
                    ),
            ),
        }
    }
}
