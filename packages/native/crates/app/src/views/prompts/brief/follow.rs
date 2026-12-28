//! The checks once the agent is done: tick what is met, ask for the rest.

use std::time::Duration;

use banyan_client::prompts::brief::{End, Ran, Section, last_run};
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::checkbox::Checkbox;
use gpui_kit::component::input::Input;
use gpui_kit::component::{Disableable, Sizable, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{AnyElement, App, Context, SharedString, div};

use super::{View, shown};
use crate::theme::Palette;
use crate::views::prompts::kit;

/// Streaming changes messages many times a second; the runs of a command do not.
const LOOK_AGAIN: Duration = Duration::from_millis(600);

impl View {
    pub fn go_through(&mut self, cx: &mut Context<Self>) {
        self.follow = true;
        self.asking = None;
        self.note = None;
        self.look(cx);
    }

    pub fn is_working(&self, cx: &App) -> bool {
        let state = self.desk.read(cx).state.read(cx);
        state.shown().and_then(|id| state.store.session(id)).is_some_and(|session| session.run.is_live())
    }

    /// Notices when the agent stops, which is when the checks are due.
    pub fn watch(&mut self, cx: &mut Context<Self>) {
        let working = self.is_working(cx);
        if working == self.working {
            return;
        }
        self.stopped = self.working && self.key == self.session_key(cx);
        self.working = working;
        if self.follow {
            self.look(cx);
        }
        cx.notify();
    }

    pub fn look_later(&mut self, cx: &mut Context<Self>) {
        if self.looking.is_some() {
            return;
        }
        self.looking = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(LOOK_AGAIN).await;
            this.update(cx, |this, cx| {
                this.looking = None;
                this.look(cx);
            })
            .ok();
        }));
    }

    /// Finds how the commands went, in this session and the agents it started.
    fn look(&mut self, cx: &mut Context<Self>) {
        let state = self.desk.read(cx).state.read(cx);
        let mut ids: Vec<_> = state.shown().cloned().into_iter().collect();
        ids.extend(state.family().into_iter().filter(|id| Some(id) != state.shown()));
        let ran = self
            .rows
            .iter()
            .filter(|row| row.section == Section::Checks && row.run)
            .filter_map(|row| {
                let command = row.input.read(cx).value();
                let ran = ids.iter().find_map(|id| last_run(&state.store.transcript(id)?.messages, &command))?;
                Some((row.id, ran))
            })
            .collect();
        self.ran = ran;
        cx.notify();
    }

    pub fn checks(&self, p: Palette, cx: &mut Context<Self>) -> AnyElement {
        let rows: Vec<_> = self
            .rows
            .iter()
            .filter(|row| row.section == Section::Checks && !row.input.read(cx).value().trim().is_empty())
            .collect();
        if rows.is_empty() {
            return kit::empty("There are no checks yet. Add some in the form, under how to check it is done.", p)
                .into_any_element();
        }
        let (all, met) = (rows.len(), rows.iter().filter(|row| row.met).count());
        let agent = match (self.working, self.desk.read(cx).state.read(cx).shown().is_some()) {
            (_, false) => "No session is open yet.",
            (true, _) => "The agent is still working.",
            (false, _) => "The agent has stopped.",
        };
        let checks: Vec<_> = rows
            .into_iter()
            .map(|row| {
                let id = row.id;
                let text = row.input.read(cx).value();
                let label: SharedString = if row.run { format!("Run {}", text.trim()).into() } else { text };
                kit::card(p)
                    .child(Checkbox::new(("check-met", id)).label(label).checked(row.met).on_click(cx.listener(
                        move |this, met: &bool, _, cx| {
                            let Some(at) = this.at(id) else { return };
                            this.rows[at].met = *met;
                            this.changed(cx);
                        },
                    )))
                    .when(row.run, |card| {
                        let (text, color) = run_note(self.ran.get(&id), text_of(row, cx).as_str(), p);
                        card.child(kit::small(text, p).pl_6().text_color(color))
                    })
                    .when_some(row.saw.as_ref().filter(|_| !row.met), |card, saw| {
                        card.child(div().pl_6().child(Input::new(saw).small().aria_label("What you saw instead")))
                    })
            })
            .collect();
        let follow_up = self.brief.follow_up().map(SharedString::from);
        v_flex()
            .w_full()
            .min_w_0()
            .gap_2()
            .child(kit::small(format!("{agent} {met} of {all} checks are met."), p))
            .children(checks)
            .child(match follow_up {
                None => kit::hint("Every check is met. There is nothing left to ask for.", p).into_any_element(),
                Some(text) => {
                    let there = self.desk.read(cx).text(cx).contains(text.as_ref());
                    let used = text.clone();
                    v_flex()
                        .w_full()
                        .min_w_0()
                        .gap_2()
                        .child(
                            kit::bar().child(kit::heading("Follow-up")).child(div().flex_1()).child(
                                Button::new("brief-use-follow-up")
                                    .primary()
                                    .small()
                                    .label(if there { "In the draft" } else { "Use this" })
                                    .tooltip("Put this text in the draft below")
                                    .disabled(there)
                                    .on_click(cx.listener(move |this, _, window, cx| {
                                        this.use_prompt(used.clone(), window, cx);
                                    })),
                            ),
                        )
                        .child(kit::quote(shown(&text), p, cx))
                        .into_any_element()
                }
            })
            .into_any_element()
    }
}

fn text_of(row: &super::Row, cx: &App) -> String {
    row.input.read(cx).value().trim().to_owned()
}

fn run_note(ran: Option<&Ran>, wanted: &str, p: Palette) -> (String, gpui_kit::Hsla) {
    let Some(ran) = ran else {
        return ("No run of this was found in the loaded messages.".into(), p.faint);
    };
    let what = if ran.command == wanted { "this".to_owned() } else { ran.command.clone() };
    let (text, color) = match ran.end {
        End::Running => (format!("The agent is running {what} now"), p.lime),
        End::Passed => (format!("The agent ran {what} and it passed"), p.leaf),
        End::Failed => (format!("The agent ran {what} and it failed"), p.coral),
        End::Unknown => (format!("The agent ran {what}, but the result is not known"), p.muted),
    };
    if ran.stale && ran.end != End::Running {
        return (format!("{text}. Files changed after that, so run it again."), p.amber);
    }
    (format!("{text}."), color)
}
