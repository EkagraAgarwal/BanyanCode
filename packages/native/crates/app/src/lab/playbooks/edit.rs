//! Changing a playbook in place: its head, or one step at a time.

use banyan_client::lab::playbooks::{Check, Limits, OnFail, Playbook, Step, Variable};
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::input::{Input, InputEvent, InputState, Textarea, TextareaState};
use gpui_kit::component::menu::{DropdownMenu, PopupMenu, PopupMenuItem};
use gpui_kit::component::switch::Switch;
use gpui_kit::component::{Disableable, Sizable, StyledExt, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{AnyElement, Context, Entity, SharedString, Subscription, Window, div, px};

use super::{Playbooks, icon, panel};
use crate::theme::Palette;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Place {
    Head,
    Step(usize),
}

pub(super) struct Editing {
    pub place: Place,
    title: Entity<InputState>,
    about: Entity<InputState>,
    prompt: Entity<TextareaState>,
    checks: Vec<Entity<InputState>>,
    dollars: Entity<InputState>,
    minutes: Entity<InputState>,
    rounds: Entity<InputState>,
    variables: Vec<(String, Entity<InputState>, Entity<InputState>)>,
    _subscriptions: Vec<Subscription>,
}

fn number(value: Option<f64>) -> String {
    value.map(|value| value.to_string()).unwrap_or_default()
}

/// An empty or unreadable limit is no limit. Zero would end a run at once.
fn limit(text: &str) -> Option<f64> {
    text.trim().trim_start_matches('$').parse::<f64>().ok().filter(|value| value.is_finite() && *value > 0.0)
}

impl Playbooks {
    pub(super) fn edit(&mut self, place: Place, window: &mut Window, cx: &mut Context<Self>) {
        if self.is_running() {
            return;
        }
        let Some(playbook) = self.shelf.playbooks.get(self.picked).cloned() else { return };
        let step = match place {
            Place::Head => Step { title: playbook.name.clone(), ..Default::default() },
            Place::Step(ix) => match playbook.steps.get(ix) {
                Some(step) => step.clone(),
                None => return,
            },
        };
        let mut subscriptions = Vec::new();
        let mut line = |value: String, hint: &str, cx: &mut Context<Self>| {
            let hint = SharedString::from(hint.to_owned());
            let input = cx.new(|cx| {
                let mut input = InputState::new(window, cx).placeholder(hint);
                input.set_value(value, window, cx);
                input
            });
            subscriptions.push(cx.subscribe(&input, |this, _, event, cx| {
                if matches!(event, InputEvent::Change) {
                    this.collect(cx);
                }
            }));
            input
        };
        let title = line(step.title.clone(), if place == Place::Head { "Name" } else { "Step title" }, cx);
        let about = line(playbook.about.clone(), "What it does, in one sentence", cx);
        let checks = step
            .checks
            .iter()
            .map(|check| {
                let (value, hint) = check.value().unwrap_or_default();
                line(value.to_owned(), hint, cx)
            })
            .collect();
        let limits = playbook.limits;
        let dollars = line(number(limits.dollars), "No limit", cx);
        let minutes = line(number(limits.minutes), "No limit", cx);
        let rounds = line(limits.rounds.map(|rounds| rounds.to_string()).unwrap_or_default(), "60 at most", cx);
        let variables = playbook
            .used()
            .into_iter()
            .map(|variable| {
                let hint = line(variable.hint, "What to fill in", cx);
                let default = line(variable.default.unwrap_or_default(), "Default, optional", cx);
                (variable.name, hint, default)
            })
            .collect();
        let prompt = cx.new(|cx| {
            let mut input = TextareaState::new(window, cx)
                .auto_grow(3, 14)
                .placeholder("What the agent should do. Write {{name}} for a value you fill in at each run.");
            input.set_value(step.prompt.clone(), window, cx);
            input
        });
        subscriptions.push(cx.subscribe(&prompt, |this, _, event, cx| {
            if matches!(event, InputEvent::Change) {
                this.collect(cx);
            }
        }));
        match place {
            Place::Head => title.update(cx, |input, cx| input.focus(window, cx)),
            Place::Step(_) => prompt.update(cx, |input, cx| input.focus(window, cx)),
        }
        self.armed = None;
        self.run = None;
        self.editing = Some(Editing {
            place,
            title,
            about,
            prompt,
            checks,
            dollars,
            minutes,
            rounds,
            variables,
            _subscriptions: subscriptions,
        });
        cx.notify();
    }

    /// Writes what the fields say into the playbook.
    fn collect(&mut self, cx: &mut Context<Self>) {
        let (Some(editing), Some(playbook)) = (&self.editing, self.shelf.playbooks.get_mut(self.picked)) else {
            return;
        };
        let text = |input: &Entity<InputState>| input.read(cx).value().to_string();
        match editing.place {
            Place::Head => {
                playbook.name = text(&editing.title).trim().to_owned();
                if playbook.name.is_empty() {
                    playbook.name = "Untitled".into();
                }
                playbook.about = text(&editing.about);
                playbook.limits = Limits {
                    dollars: limit(&text(&editing.dollars)),
                    minutes: limit(&text(&editing.minutes)),
                    rounds: limit(&text(&editing.rounds)).map(|rounds| rounds.ceil() as u32),
                    ..playbook.limits
                };
                playbook.variables = editing
                    .variables
                    .iter()
                    .map(|(name, hint, default)| Variable {
                        name: name.clone(),
                        hint: text(hint),
                        default: Some(text(default)).filter(|default| !default.trim().is_empty()),
                    })
                    .collect();
            }
            Place::Step(ix) => {
                let Some(step) = playbook.steps.get_mut(ix) else { return };
                step.title = text(&editing.title);
                step.prompt = editing.prompt.read(cx).value().to_string();
                for (check, input) in step.checks.iter_mut().zip(&editing.checks) {
                    *check = check.with(text(input));
                }
            }
        }
        self.save(cx);
        cx.notify();
    }

    /// Changes the shape of a playbook, then opens the fields again to match it.
    fn reshape(
        &mut self,
        place: Place,
        window: &mut Window,
        cx: &mut Context<Self>,
        change: impl FnOnce(&mut Playbook),
    ) {
        if let Some(playbook) = self.shelf.playbooks.get_mut(self.picked) {
            change(playbook);
            self.save(cx);
            self.edit(place, window, cx);
        }
    }

    fn close_editor(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.editing = None;
        self.focus.focus(window, cx);
        cx.notify();
    }

    pub(super) fn add_step(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(at) = self.shelf.playbooks.get(self.picked).map(|playbook| playbook.steps.len()) else { return };
        self.reshape(Place::Step(at), window, cx, |playbook| {
            playbook.steps.push(Step { title: format!("Step {}", at + 1), ..Default::default() });
        });
    }

    fn move_step(&mut self, from: usize, to: usize, window: &mut Window, cx: &mut Context<Self>) {
        self.reshape(Place::Step(to), window, cx, |playbook| {
            playbook.steps.swap(from, to);
            for step in &mut playbook.steps {
                if let OnFail::Goto { step: target } = &mut step.on_fail {
                    *target = if *target == from {
                        to
                    } else if *target == to {
                        from
                    } else {
                        *target
                    };
                }
            }
        });
    }

    fn remove_step(&mut self, ix: usize, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(playbook) = self.shelf.playbooks.get_mut(self.picked).filter(|book| ix < book.steps.len()) {
            playbook.steps.remove(ix);
            for step in &mut playbook.steps {
                match step.on_fail {
                    OnFail::Goto { step: target } if target == ix => step.on_fail = OnFail::Stop,
                    OnFail::Goto { step: target } if target > ix => step.on_fail = OnFail::Goto { step: target - 1 },
                    _ => {}
                }
            }
            self.save(cx);
        }
        self.close_editor(window, cx);
    }

    pub(super) fn head_editor(
        &self,
        editing: &Editing,
        playbook: &Playbook,
        p: Palette,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let field = |label: &'static str, input: &Entity<InputState>| {
            v_flex()
                .flex_1()
                .min_w(px(96.))
                .gap_1()
                .child(div().text_xs().text_color(p.muted).child(label))
                .child(Input::new(input).small())
        };
        let variables = editing.variables.iter().map(|(name, hint, default)| {
            h_flex()
                .gap_2()
                .child(div().w(px(96.)).flex_none().truncate().text_sm().child(name.clone()))
                .child(div().flex_1().min_w_0().child(Input::new(hint).small()))
                .child(div().flex_1().min_w_0().child(Input::new(default).small()))
        });
        let stall = playbook.limits.stall;
        panel(p)
            .border_color(p.line_strong)
            .child(field("Name", &editing.title))
            .child(field("About", &editing.about))
            .child(
                h_flex()
                    .flex_wrap()
                    .gap_3()
                    .child(field("Stop at, in dollars", &editing.dollars))
                    .child(field("Stop after, in minutes", &editing.minutes))
                    .child(field("Stop after, in rounds", &editing.rounds)),
            )
            .child(
                h_flex()
                    .gap_2()
                    .child(Switch::new("stall").small().checked(stall).accessibility_label("Stop when nothing changes").on_click(
                        cx.listener(|this, on: &bool, _, cx| {
                            if let Some(playbook) = this.shelf.playbooks.get_mut(this.picked) {
                                playbook.limits.stall = *on;
                            }
                            this.save(cx);
                            cx.notify();
                        }),
                    ))
                    .child(div().flex_1().min_w_0().text_sm().child(
                        "Stop when a round edits no file and fails the same way as the one before",
                    )),
            )
            .child(
                v_flex()
                    .gap_2()
                    .child(div().text_xs().text_color(p.muted).child(
                        "Variables come from the prompts: write {{name}} there. {{folder}}, {{project}} and {{session}} are filled in for you.",
                    ))
                    .children(variables),
            )
            .child(
                h_flex().child(
                    Button::new("close-head")
                        .small()
                        .outline()
                        .label("Done")
                        .on_click(cx.listener(|this, _, window, cx| this.close_editor(window, cx))),
                ),
            )
            .into_any_element()
    }

    pub(super) fn step_editor(
        &self,
        ix: usize,
        editing: &Editing,
        playbook: &Playbook,
        p: Palette,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let step = &playbook.steps[ix];
        let count = playbook.steps.len();
        let small = |id: &'static str, name: &str, tip: &'static str| {
            Button::new(id).ghost().xsmall().icon(icon(name)).tooltip(tip)
        };
        let checks = step.checks.iter().zip(&editing.checks).enumerate().map(|(at, (check, input))| {
            let label = Check::KINDS.iter().find(|(kind, _)| *kind == check.kind()).map_or("", |(_, label)| label);
            h_flex()
                .gap_2()
                .child(div().w(px(148.)).flex_none().text_sm().child(label))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .when(check.value().is_some(), |slot| slot.child(Input::new(input).small())),
                )
                .child(
                    Button::new(("remove-check", at))
                        .ghost()
                        .xsmall()
                        .icon(icon("x"))
                        .tooltip("Remove this check")
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.reshape(Place::Step(ix), window, cx, |playbook| {
                                playbook.steps[ix].checks.remove(at);
                            });
                        })),
                )
        });
        let view = cx.entity().downgrade();
        let add = Button::new("add-check").ghost().small().icon(icon("plus")).label("Add a check").dropdown_menu(
            move |menu: PopupMenu, _, _| {
                Check::KINDS.iter().fold(menu, |menu, &(kind, label)| {
                    let view = view.clone();
                    menu.item(PopupMenuItem::new(label).on_click(move |_, window, cx| {
                        view.update(cx, |this, cx| {
                            this.reshape(Place::Step(ix), window, cx, |playbook| {
                                playbook.steps[ix].checks.extend(Check::new(kind, String::new()));
                            });
                        })
                        .ok();
                    }))
                })
            },
        );
        v_flex()
            .gap_3()
            .child(
                h_flex()
                    .gap_1()
                    .child(div().flex_1().min_w_0().child(Input::new(&editing.title).small()))
                    .child(small("step-up", "arrow-up", "Move up").disabled(ix == 0).on_click(
                        cx.listener(move |this, _, window, cx| this.move_step(ix, ix.saturating_sub(1), window, cx)),
                    ))
                    .child(
                        small("step-down", "arrow-down", "Move down")
                            .disabled(ix + 1 >= count)
                            .on_click(cx.listener(move |this, _, window, cx| this.move_step(ix, ix + 1, window, cx))),
                    )
                    .child(
                        small("step-remove", "trash", "Remove this step")
                            .on_click(cx.listener(move |this, _, window, cx| this.remove_step(ix, window, cx))),
                    ),
            )
            .child(Textarea::new(&editing.prompt).aria_label("Prompt"))
            .child(
                v_flex()
                    .gap_2()
                    .child(div().text_xs().font_semibold().child("Go on only when"))
                    .when(step.checks.is_empty(), |list| {
                        list.child(
                            div().text_sm().text_color(p.muted).child("No check: the next step follows at once."),
                        )
                    })
                    .children(checks)
                    .child(h_flex().child(add)),
            )
            .when(!step.checks.is_empty(), |card| {
                card.child(
                    h_flex().gap_2().text_sm().child("If not").child(self.otherwise(ix, playbook, cx)).when_some(
                        match step.on_fail {
                            OnFail::Retry { times } => Some(times),
                            _ => None,
                        },
                        |row, times| {
                            let set = move |times: u32| {
                                move |this: &mut Self, window: &mut Window, cx: &mut Context<Self>| {
                                    this.reshape(Place::Step(ix), window, cx, |playbook| {
                                        playbook.steps[ix].on_fail = OnFail::Retry { times };
                                    });
                                }
                            };
                            let (less, more) = (set(times.saturating_sub(1).max(1)), set((times + 1).min(20)));
                            row.child(
                                small("fewer", "minus", "Fewer tries")
                                    .disabled(times <= 1)
                                    .on_click(cx.listener(move |this, _, window, cx| less(this, window, cx))),
                            )
                            .child(if times == 1 { "1 time".into() } else { format!("{times} times") })
                            .child(
                                small("more", "plus", "More tries")
                                    .on_click(cx.listener(move |this, _, window, cx| more(this, window, cx))),
                            )
                        },
                    ),
                )
            })
            .child(
                h_flex().child(
                    Button::new("close-step")
                        .small()
                        .outline()
                        .label("Done")
                        .on_click(cx.listener(|this, _, window, cx| this.close_editor(window, cx))),
                ),
            )
            .into_any_element()
    }

    fn otherwise(&self, ix: usize, playbook: &Playbook, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let current = playbook.steps[ix].on_fail;
        let label = match current {
            OnFail::Stop => "stop the run".to_owned(),
            OnFail::Retry { .. } => "try again, up to".to_owned(),
            OnFail::Goto { step } => format!("go back to step {}", step + 1),
        };
        let mut choices = vec![
            ("Stop the run".to_owned(), OnFail::Stop),
            ("Try again with the reason".to_owned(), OnFail::Retry { times: 3 }),
        ];
        choices.extend((0..ix).map(|step| {
            (format!("Go back to step {}: {}", step + 1, playbook.steps[step].title), OnFail::Goto { step })
        }));
        let view = cx.entity().downgrade();
        Button::new("otherwise").outline().small().label(label).dropdown_caret(true).dropdown_menu(
            move |menu: PopupMenu, _, _| {
                choices.iter().fold(menu, |menu, (label, choice)| {
                    let (view, choice) = (view.clone(), *choice);
                    menu.item(PopupMenuItem::new(label.clone()).on_click(move |_, window, cx| {
                        view.update(cx, |this, cx| {
                            this.reshape(Place::Step(ix), window, cx, |playbook| playbook.steps[ix].on_fail = choice);
                        })
                        .ok();
                    }))
                })
            },
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_limit_is_a_positive_number_or_none() {
        assert_eq!((limit("$2.50"), limit(" 12 ")), (Some(2.5), Some(12.0)));
        assert_eq!((limit(""), limit("0"), limit("soon"), limit("inf")), (None, None, None, None));
    }
}
