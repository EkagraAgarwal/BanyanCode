//! Carries out what a run asks for, and shows where it is.

use std::pin::Pin;
use std::time::Duration;

use banyan_client::api::CreateSession;
use banyan_client::lab::playbooks::run::{Effect, End, Hold, Input as Told, Phase, Run};
use banyan_client::lab::playbooks::trace::{Outcome, Verdict};
use banyan_client::lab::playbooks::{Check, Playbook, heading};
use banyan_client::{ApiError, Change, Id, VerifyResult};
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::input::Input;
use gpui_kit::component::{Sizable, StyledExt, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{AnyElement, Context, div, px, relative};

use super::super::{Nudge, Tone};
use super::{ID, Playbooks, clock, icon, panel};
use crate::state::{Signal, now};
use crate::theme::Palette;

type Answer = Pin<Box<dyn Future<Output = Result<VerifyResult, ApiError>>>>;

fn verdict(check: &Check, answer: Result<VerifyResult, ApiError>) -> Verdict {
    let what = match check {
        Check::Typecheck => "The typecheck",
        Check::Lint => "The lint",
        _ => "The test run",
    };
    match answer {
        Ok(result) if result.status == "passed" => Verdict::new(Outcome::Pass, format!("{what} passed.")),
        Ok(result) if result.status == "failed" => {
            Verdict::new(Outcome::Fail, format!("{what} failed.")).detail(&result.raw_output.unwrap_or_default())
        }
        Ok(result) => Verdict::new(Outcome::Unknown, format!("{what} could not run in this project."))
            .detail(&result.raw_output.unwrap_or_default()),
        Err(error) => Verdict::new(Outcome::Unknown, format!("{what} gave no answer: {error}.")),
    }
}

impl Playbooks {
    pub(super) fn begin(&mut self, cx: &mut Context<Self>) {
        let (Some(armed), Some(playbook)) = (&self.armed, self.shelf.playbooks.get(self.picked)) else { return };
        let values = match self.values(armed, cx) {
            Ok(values) => values,
            Err(missing) => return self.say(missing, cx),
        };
        let (fresh, filled) = (armed.fresh, playbook.filled(&values));
        let folder = values.get("folder").cloned().unwrap_or_default();
        if !fresh && let Some(session) = self.state.read(cx).active.clone() {
            return self.launch(filled, session, folder, cx);
        }
        if self.state.read(cx).demo.is_some() {
            return self.say("The demo cannot start a session. Run it in the open one.", cx);
        }
        let view = cx.entity().downgrade();
        self.state.update(cx, |state, cx| {
            let create = CreateSession {
                directory: Some(folder.clone()),
                agent: state.new_agent.clone(),
                model: state.new_model.clone(),
                ..Default::default()
            };
            state.call_then(
                "start a session",
                cx,
                |api| api.create_session(create),
                move |state, info, cx| {
                    let id = info.id.clone();
                    state.store.put_session(info);
                    cx.emit(Signal::Store(Change::Sessions));
                    state.open(id.clone(), cx);
                    cx.defer(move |cx| {
                        view.update(cx, |this, cx| this.launch(filled, id, folder, cx)).ok();
                    });
                },
            );
        });
    }

    fn launch(&mut self, playbook: Playbook, session: Id, folder: String, cx: &mut Context<Self>) {
        self.armed = None;
        self.note = None;
        self.state.update(cx, |state, cx| state.watch(session.clone(), cx));
        self.run = Some(Run::new(playbook, session, &self.state.read(cx).store, folder, now()));
        self.look(cx);
    }

    /// Tells the run what the store shows now and does what it asks.
    pub(super) fn look(&mut self, cx: &mut Context<Self>) {
        let Some(run) = self.run.as_mut().filter(|run| run.over().is_none()) else { return };
        let before = (run.phase.clone(), run.held.clone(), run.spent);
        let effects = run.observe(&self.state.read(cx).store, now());
        let changed = before != (run.phase.clone(), run.held.clone(), run.spent);
        let acted = !effects.is_empty();
        self.carry(effects, cx);
        if acted || changed {
            cx.notify();
        }
        self.tick(cx);
    }

    fn tell(&mut self, told: Told, cx: &mut Context<Self>) {
        let Some(run) = &mut self.run else { return };
        let effects = run.on(told, now());
        self.carry(effects, cx);
        self.look(cx);
        cx.notify();
    }

    fn carry(&mut self, effects: Vec<Effect>, cx: &mut Context<Self>) {
        for effect in effects {
            let Some(run) = &self.run else { return };
            let session = run.session.clone();
            match effect {
                Effect::Send(text) => {
                    self.recall(cx);
                    self.state.update(cx, |state, cx| state.lab_prompt(&session, text, cx));
                }
                Effect::Interrupt => self.state.update(cx, |state, cx| state.lab_stop(&session, cx)),
                Effect::Verify { ticket, gate, check } => self.verify(ticket, gate, check, cx),
                Effect::Hold(Hold::Paused) => {}
                Effect::Hold(hold) => self.call_user(hold.says(), Tone::Warn, cx),
                Effect::Ask(question) => {
                    let text = if question.trim().is_empty() { "Look at the result".into() } else { question };
                    self.call_user(text, Tone::Warn, cx);
                }
                Effect::Finish(end) => {
                    let title = self.state.read(cx).store.session(&session).and_then(|known| known.info.title.clone());
                    if let Some(run) = &self.run {
                        self.shelf.keep(run.record(title.unwrap_or_default()));
                        self.save(cx);
                    }
                    match end {
                        End::Stopped => self.recall(cx),
                        End::Finished => self.call_user(end.says(), Tone::Info, cx),
                        _ => self.call_user(end.says(), Tone::Bad, cx),
                    }
                }
            }
        }
        if self.run.as_ref().is_some_and(|run| !run.needs_user() && run.over().is_none()) {
            self.recall(cx);
        }
    }

    fn verify(&mut self, ticket: u32, gate: usize, check: Check, cx: &mut Context<Self>) {
        let Some(run) = &self.run else { return };
        let (dir, session, started) = (run.folder.clone(), run.session.clone(), run.started);
        let state = self.state.read(cx);
        let answer: Result<Answer, Verdict> = match (&state.api, &check) {
            (None, _) if state.demo.is_some() => {
                Err(Verdict::new(Outcome::Skipped, "Not available in the demo, so not checked."))
            }
            (None, _) => Err(Verdict::new(Outcome::Unknown, "The service is not connected.")),
            (Some(api), Check::Typecheck) => Ok(Box::pin(api.verify_typecheck(&dir))),
            (Some(api), Check::Lint) => Ok(Box::pin(api.verify_lint(&dir))),
            (Some(api), Check::Tests { path }) => {
                let path = if path.trim().is_empty() { "." } else { path.trim() };
                Ok(Box::pin(api.verify_test(&dir, path)))
            }
            _ => return,
        };
        cx.spawn(async move |this, cx| {
            let verdict = match answer {
                Ok(answer) => verdict(&check, answer.await),
                Err(known) => known,
            };
            this.update(cx, |this, cx| {
                let same = this.run.as_ref().is_some_and(|run| run.session == session && run.started == started);
                if same {
                    this.tell(Told::Checked { ticket, gate, verdict }, cx);
                }
            })
            .ok();
        })
        .detach();
    }

    /// A line above the stage, for when the panel is not open.
    fn call_user(&mut self, text: String, tone: Tone, cx: &mut Context<Self>) {
        self.recall(cx);
        let Some(run) = &self.run else { return };
        self.nudges += 1;
        let key = format!("{ID}:{}:{}", run.started, self.nudges);
        self.nudge = Some(key.clone());
        let nudge = Nudge {
            key,
            feature: ID,
            tone,
            text: format!("{}, step {}: {text}", run.book.name, run.step + 1).into(),
            session: run.session.clone(),
            steer: None,
        };
        let lab = self.lab.clone();
        cx.defer(move |cx| {
            lab.update(cx, |lab, cx| lab.offer(nudge, cx)).ok();
        });
    }

    fn recall(&mut self, cx: &mut Context<Self>) {
        let Some(key) = self.nudge.take() else { return };
        let lab = self.lab.clone();
        cx.defer(move |cx| {
            lab.update(cx, |lab, cx| lab.withdraw(&key, cx)).ok();
        });
    }

    /// Counts the seconds while the run is really running, and not a moment longer.
    fn tick(&mut self, cx: &mut Context<Self>) {
        if self.ticking || !self.run.as_ref().is_some_and(Run::is_running) {
            return;
        }
        self.ticking = true;
        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(Duration::from_secs(1)).await;
                let more = this.update(cx, |this, cx| {
                    this.tell(Told::Tick, cx);
                    this.ticking = this.run.as_ref().is_some_and(Run::is_running);
                    this.ticking
                });
                if !more.unwrap_or(false) {
                    return;
                }
            }
        })
        .detach();
    }

    pub(super) fn status(&self, run: &Run, p: Palette, cx: &mut Context<Self>) -> AnyElement {
        let over = run.over();
        let tone = match (over, run.needs_user()) {
            (Some(End::Finished), _) => p.leaf,
            (Some(End::Stopped), _) => p.muted,
            (Some(_), _) => p.coral,
            (None, true) => p.amber,
            (None, false) => p.lime,
        };
        let heading_text = match over {
            Some(End::Finished) => "Finished".to_owned(),
            Some(End::Stopped) => format!("Stopped at step {}", run.step + 1),
            Some(End::Limit(_)) => format!("Stopped by a limit at step {}", run.step + 1),
            Some(End::Failed(_)) => format!("Did not pass at step {}", run.step + 1),
            None if run.needs_user() => format!("Step {} of {} needs you", run.step + 1, run.nodes.len()),
            None => format!("Step {} of {}", run.step + 1, run.nodes.len()),
        };
        let title = self.state.read(cx).store.session(&run.session).and_then(|known| known.info.title.clone());
        let session = run.session.clone();
        let limits = run.book.limits;
        let most = run.book.most_rounds();
        let meters = h_flex()
            .gap_4()
            .child(meter(
                "Time",
                clock(run.elapsed),
                limits.minutes.map(|m| (format!("{m} min"), run.elapsed / (m * 60_000.0))),
                p,
            ))
            .child(meter(
                "Cost",
                format!("${:.2}", run.spent),
                limits.dollars.map(|d| (format!("${d:.2}"), run.spent / d)),
                p,
            ))
            .child(meter(
                "Rounds",
                run.rounds.to_string(),
                Some((most.to_string(), f64::from(run.rounds) / f64::from(most))),
                p,
            ));
        let asking = over.is_none() && run.held.is_none() && run.phase == Phase::Asking;
        let question = run.book.steps[run.step].checks.iter().find_map(|check| match check {
            Check::AskMe { question } if !question.trim().is_empty() => Some(question.clone()),
            _ => None,
        });
        panel(p)
            .border_color(tone)
            .child(
                h_flex()
                    .gap_2()
                    .items_start()
                    .child(div().mt(px(6.)).size(px(9.)).flex_none().rounded_full().bg(tone))
                    .child(
                        v_flex()
                            .flex_1()
                            .min_w_0()
                            .child(div().text_sm().font_semibold().child(heading_text))
                            .child(div().text_sm().text_color(p.muted).child(run.now_doing())),
                    )
                    .child(
                        Button::new("run-session")
                            .ghost()
                            .xsmall()
                            .icon(icon("message-square"))
                            .label(heading(&title.unwrap_or_else(|| "Open session".into())))
                            .tooltip("Show this session in the chat")
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.state.update(cx, |state, cx| state.open(session.clone(), cx));
                            })),
                    ),
            )
            .child(meters)
            .when(asking, |panel| {
                panel.child(
                    v_flex()
                        .gap_2()
                        .pt_3()
                        .border_t_1()
                        .border_color(p.line)
                        .child(div().text_sm().font_semibold().child(question.unwrap_or_else(|| "Go on?".into())))
                        .child(Input::new(&self.answer).small())
                        .child(
                            h_flex()
                                .gap_2()
                                .child(
                                    Button::new("answer-yes")
                                        .primary()
                                        .small()
                                        .label("Yes, go on")
                                        .on_click(cx.listener(|this, _, window, cx| this.answered(true, window, cx))),
                                )
                                .child(
                                    Button::new("answer-no")
                                        .outline()
                                        .small()
                                        .label("No")
                                        .on_click(cx.listener(|this, _, window, cx| this.answered(false, window, cx))),
                                ),
                        ),
                )
            })
            .child(self.controls(run, cx))
            .into_any_element()
    }

    fn answered(&mut self, yes: bool, window: &mut gpui_kit::Window, cx: &mut Context<Self>) {
        let note = self.answer.read(cx).value().trim().to_owned();
        self.answer.update(cx, |input, cx| input.set_value("", window, cx));
        self.tell(Told::Answer { yes, note }, cx);
    }

    fn controls(&self, run: &Run, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        if run.over().is_some() {
            return h_flex()
                .gap_2()
                .child(Button::new("run-done").small().outline().label("Back to the playbook").on_click(cx.listener(
                    |this, _, _, cx| {
                        this.recall(cx);
                        this.run = None;
                        cx.notify();
                    },
                )))
                .child(Button::new("run-again").small().ghost().icon(icon("rotate-ccw")).label("Run again").on_click(
                    cx.listener(|this, _, window, cx| {
                        this.recall(cx);
                        let name = this.run.take().map(|run| run.book.name);
                        let known =
                            this.shelf.playbooks.iter().position(|playbook| Some(&playbook.name) == name.as_ref());
                        this.picked = known.unwrap_or(this.picked);
                        this.arm(window, cx);
                    }),
                ));
        }
        let hold = run.held.clone();
        h_flex()
            .gap_2()
            .map(|row| match hold {
                Some(Hold::Question) => row,
                Some(hold) => row.child(
                    Button::new("run-resume")
                        .primary()
                        .small()
                        .icon(icon("play"))
                        .label(hold.resume())
                        .on_click(cx.listener(|this, _, _, cx| this.tell(Told::Resume, cx))),
                ),
                None => row.child(
                    Button::new("run-pause")
                        .outline()
                        .small()
                        .icon(icon("pause"))
                        .label("Pause")
                        .tooltip("Lets the agent finish, then waits")
                        .on_click(cx.listener(|this, _, _, cx| this.tell(Told::Pause, cx))),
                ),
            })
            .child(
                Button::new("run-skip")
                    .outline()
                    .small()
                    .icon(icon("skip-forward"))
                    .label("Skip step")
                    .tooltip("Goes on without its checks")
                    .on_click(cx.listener(|this, _, _, cx| this.tell(Told::Skip, cx))),
            )
            .child(
                Button::new("run-stop")
                    .outline()
                    .small()
                    .icon(icon("square"))
                    .label("Stop")
                    .tooltip("Ends the run and stops the agent")
                    .on_click(cx.listener(|this, _, _, cx| this.tell(Told::Stop, cx))),
            )
    }
}

fn meter(label: &'static str, value: String, limit: Option<(String, f64)>, p: Palette) -> impl IntoElement {
    let share = limit.as_ref().map_or(0.0, |(_, share)| share.clamp(0.0, 1.0) as f32);
    let color = if share > 0.8 { p.amber } else { p.lime };
    v_flex()
        .flex_1()
        .min_w_0()
        .gap_1()
        .child(
            h_flex()
                .gap_1()
                .text_xs()
                .child(div().text_color(p.muted).child(label))
                .child(div().flex_1())
                .child(value)
                .children(limit.map(|(most, _)| div().text_color(p.muted).child(format!("of {most}")))),
        )
        .child(
            div()
                .h(px(4.))
                .w_full()
                .rounded_full()
                .bg(p.lifted)
                .child(div().h_full().w(relative(share)).rounded_full().bg(color)),
        )
}
