//! The switch for unattended mode, its rules, and what it did.

use banyan_client::PermissionReply;
use banyan_client::lab::away::rules::Mode;
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::input::Input;
use gpui_kit::component::switch::Switch;
use gpui_kit::component::{Icon, Selectable, Sizable, StyledExt, WindowExt, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{Context, Div, SharedString, Window, div, px};

use super::summary::count;
use super::{Away, CARRY_ON, Entry, Options, clock, ends, mono, section};
use crate::state::now;
use crate::theme::Palette;

/// Older entries stay in the file but not on the page.
const SHOWN: usize = 40;

impl Away {
    /// Stays on both pages while the mode is on.
    pub(super) fn banner(&self, p: Palette, cx: &mut Context<Self>) -> Option<Div> {
        let mode = self.mode.as_ref()?;
        let (held, allowed) = self.counts(mode, cx);
        let over = mode.over(self.spent);
        let money = match mode.budget {
            Some(budget) => format!("${:.2} of ${budget:.2} spent", self.spent),
            None => format!("${:.2} spent, no limit", self.spent),
        };
        let color = if over { p.amber } else { p.lime };
        Some(
            h_flex()
                .flex_none()
                .flex_wrap()
                .gap_4()
                .px_5()
                .py_4()
                .border_b_1()
                .border_color(p.line)
                .bg(p.raised)
                .child(
                    div()
                        .flex_none()
                        .size(px(36.))
                        .rounded_full()
                        .border_1()
                        .border_color(color)
                        .flex()
                        .items_center()
                        .justify_center()
                        .child(Icon::empty().path("icons/moon.svg").size(px(18.)).text_color(color)),
                )
                .child(
                    v_flex()
                        .flex_1()
                        .min_w(px(200.))
                        .gap(px(2.))
                        .child(div().font_semibold().child(format!("Unattended mode is on {}", ends(mode))))
                        .child(div().text_sm().text_color(p.muted).child(if over {
                            format!("{money}. The budget is spent, so every request is held. Agents keep running.")
                        } else {
                            format!("{} held, {} allowed. {money}.", count(held, "request"), allowed)
                        })),
                )
                .child(
                    Button::new("away-stop")
                        .outline()
                        .label("I am back")
                        .tooltip("Switch unattended mode off")
                        .on_click(cx.listener(|this, _, _, cx| this.stop(cx))),
                ),
        )
    }

    pub(super) fn unattended(&self, p: Palette, cx: &mut Context<Self>) -> Div {
        let (held, allowed): (Vec<&Entry>, Vec<&Entry>) =
            self.memory.log.iter().rev().take(SHOWN).partition(|entry| !entry.allowed);
        v_flex()
            .w_full()
            .gap_6()
            .when(self.mode.is_none(), |page| page.child(self.switch(p, cx)))
            .when(!held.is_empty(), |page| {
                let waiting = held.iter().filter(|entry| self.open(entry, cx)).count();
                let note = if waiting == 0 { "All answered".into() } else { format!("{waiting} still open") };
                let rows: Vec<_> = held.iter().enumerate().map(|(ix, entry)| self.held(ix, entry, p, cx)).collect();
                page.child(section("Held back for you", Some(note.into()), p).child(boxed(p).children(rows)))
            })
            .when(!allowed.is_empty(), |page| {
                let rows: Vec<_> =
                    allowed.iter().enumerate().map(|(ix, entry)| allowed_row(ix, entry, p, cx)).collect();
                page.child(section("Allowed for you", Some("Each one once".into()), p).child(boxed(p).children(rows)))
            })
            .child(self.rules(p, cx))
            .child(self.never(p))
    }

    /// What would happen, and the way in.
    fn switch(&self, p: Palette, cx: &mut Context<Self>) -> Div {
        let choice =
            |id: &'static str, label: &'static str, on: bool, edit: fn(&mut Options), cx: &mut Context<Self>| {
                Button::new(id)
                    .small()
                    .outline()
                    .selected(on)
                    .label(label)
                    .on_click(cx.listener(move |this, _, _, cx| this.change(cx, edit)))
            };
        let row = |label: &'static str| {
            h_flex().flex_wrap().gap_2().child(div().w(px(72.)).flex_none().text_sm().text_color(p.muted).child(label))
        };
        let options = &self.options;
        v_flex()
            .w_full()
            .gap_4()
            .p_4()
            .rounded(px(12.))
            .border_1()
            .border_color(p.line_strong)
            .bg(p.raised)
            .child(
                v_flex()
                    .gap_1()
                    .child(div().font_semibold().child("Unattended mode is off"))
                    .child(div().text_sm().text_color(p.muted).child(
                        "While it is on, harmless requests on your list are allowed once each. Everything else stays open until you are back.",
                    )),
            )
            .child(
                row("Until")
                    .child(choice("until-back", "I am back", !options.timed, |options| options.timed = false, cx))
                    .child(choice("until-time", "A time", options.timed, |options| options.timed = true, cx))
                    .when(options.timed, |row| {
                        row.child(div().w(px(76.)).child(Input::new(&self.until).small().aria_label("End time")))
                    }),
            )
            .child(
                row("Budget")
                    .child(choice("budget-some", "Limit", options.limited, |options| options.limited = true, cx))
                    .child(choice("budget-none", "No limit", !options.limited, |options| options.limited = false, cx))
                    .when(options.limited, |row| {
                        row.child(
                            div().w(px(84.)).child(
                                Input::new(&self.budget)
                                    .small()
                                    .aria_label("Budget in dollars")
                                    .prefix(div().text_sm().text_color(p.muted).child("$")),
                            ),
                        )
                    }),
            )
            .children(self.problem.clone().map(|problem| div().text_sm().text_color(p.coral).child(problem)))
            .child(
                h_flex().child(
                    Button::new("away-start")
                        .primary()
                        .label("Switch on...")
                        .on_click(cx.listener(|this, _, window, cx| this.confirm(window, cx))),
                ),
            )
    }

    /// Says exactly what will happen and waits for a yes.
    fn confirm(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let mode = match self.plan() {
            Ok(mode) => mode,
            Err(problem) => {
                self.problem = Some(problem);
                return cx.notify();
            }
        };
        let points = self.promise(&mode, cx);
        let (away, p) = (cx.weak_entity(), Palette::of(cx));
        window.open_alert_dialog(cx, move |dialog, _, _| {
            let (away, mode) = (away.clone(), mode.clone());
            let points = points.iter().map(|(good, text)| {
                let (icon, color) = if *good { ("check", p.leaf) } else { ("hand", p.amber) };
                h_flex()
                    .items_start()
                    .gap_2()
                    .child(
                        div()
                            .flex_none()
                            .mt(px(3.))
                            .child(Icon::empty().path(format!("icons/{icon}.svg")).size(px(14.)).text_color(color)),
                    )
                    .child(div().flex_1().min_w_0().child(text.clone()))
            });
            dialog
                .confirm()
                .title("Switch on unattended mode?")
                .description(v_flex().pt_1().gap_2().text_sm().children(points))
                .ok_text("Switch on")
                .on_ok(move |_, _, cx| {
                    let mode = Mode { since: now(), ..mode.clone() };
                    away.update(cx, |away, cx| away.begin(mode, cx)).ok();
                    true
                })
        });
    }

    fn promise(&self, mode: &Mode, cx: &Context<Self>) -> Vec<(bool, SharedString)> {
        let policy = &self.options.policy;
        let mut allowed: Vec<String> = Vec::new();
        if policy.reading {
            allowed.push("reading".into());
        }
        if policy.searching {
            allowed.push("searching".into());
        }
        if !policy.commands.is_empty() {
            allowed.push(count(policy.commands.len(), "command"));
        }
        let mut points = vec![if allowed.is_empty() {
            (false, "Nothing is on your list, so every request is held.".to_owned())
        } else {
            (true, format!("The app answers requests in your name, once each: {} on your list.", allowed.join(", ")))
        }];
        points.push((false, "Everything else stays open. Its agent waits until you answer.".into()));
        let waiting = self.state.read(cx).store.permissions.len();
        if waiting > 0 {
            points.push((false, format!("{} open now will be sorted right away.", count(waiting, "request"))));
        }
        points.push((
            true,
            match mode.until {
                Some(_) => format!("It ends {}, or when you close the app.", ends(mode).replace("until", "at")),
                None => "It ends when you return after three minutes or more, or when you close the app.".into(),
            },
        ));
        points.push(match mode.budget {
            Some(budget) => {
                (true, format!("After ${budget:.2} of new spending every request is held. No agent is stopped."))
            }
            None => (false, "There is no limit on spending.".into()),
        });
        if self.options.tell {
            points.push((true, "Agents with a held request get one message to carry on with other work.".into()));
        }
        points.into_iter().map(|(good, text)| (good, text.into())).collect()
    }

    fn held(&self, ix: usize, entry: &Entry, p: Palette, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let open = self.open(entry, cx);
        let question = self.state.read(cx).store.forms.iter().any(|form| form.id == entry.request);
        let answer = |reply: PermissionReply, cx: &mut Context<Self>| {
            let (session, request) = (entry.session.clone(), entry.request.clone());
            cx.listener(move |this, _, _, cx| {
                this.state.update(cx, |state, cx| state.lab_permission(&session, &request, reply, None, cx));
            })
        };
        let look = entry.session.clone();
        let look = cx.listener(move |this, _: &gpui_kit::ClickEvent, _, cx| {
            this.state.update(cx, |state, cx| state.open(look.clone(), cx));
        });
        entry_row(ix, entry, p, cx)
            .child(
                div().w_full().text_sm().text_color(if open { p.amber } else { p.muted }).child(entry.reason.clone()),
            )
            .child(if open {
                h_flex()
                    .pt_1()
                    .gap_2()
                    .when(!question, |row| {
                        row.child(
                            Button::new(("held-allow", ix))
                                .small()
                                .outline()
                                .label("Allow once")
                                .on_click(answer(PermissionReply::Once, cx)),
                        )
                        .child(
                            Button::new(("held-deny", ix))
                                .small()
                                .ghost()
                                .label("Deny")
                                .on_click(answer(PermissionReply::Reject, cx)),
                        )
                    })
                    .child(
                        Button::new(("held-look", ix))
                            .small()
                            .ghost()
                            .label(if question { "Open and answer" } else { "Open" })
                            .on_click(look),
                    )
            } else {
                h_flex().text_xs().text_color(p.faint).child("Answered since")
            })
    }

    fn rules(&self, p: Palette, cx: &mut Context<Self>) -> Div {
        let toggle =
            |id: &'static str,
             title: &'static str,
             note: String,
             on: bool,
             edit: fn(&mut Options, bool),
             cx: &mut Context<Self>| {
                h_flex()
                    .items_start()
                    .gap_3()
                    .child(Switch::new(id).checked(on).accessibility_label(title).on_click(
                        cx.listener(move |this, on: &bool, _, cx| this.change(cx, |options| edit(options, *on))),
                    ))
                    .child(
                        v_flex()
                            .flex_1()
                            .min_w_0()
                            .child(div().text_sm().child(title))
                            .child(div().text_sm().text_color(p.muted).child(note)),
                    )
            };
        let options = &self.options;
        let chips: Vec<_> = options
            .policy
            .commands
            .iter()
            .enumerate()
            .map(|(ix, command)| {
                let gone = command.clone();
                h_flex()
                    .id(("away-command", ix))
                    .pl_2()
                    .pr_1()
                    .gap_1()
                    .rounded(px(6.))
                    .border_1()
                    .border_color(p.line)
                    .bg(p.raised)
                    .child(mono(cx).child(command.clone()))
                    .child(
                        Button::new(("away-remove", ix))
                            .xsmall()
                            .ghost()
                            .icon(Icon::empty().path("icons/x.svg"))
                            .tooltip("Take it off the list")
                            .accessibility_label(format!("Remove {command}"))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.change(cx, |options| options.policy.commands.retain(|known| *known != gone));
                            })),
                    )
            })
            .collect();
        v_flex()
            .w_full()
            .gap_4()
            .child(
                section("Allowed by itself", None, p)
                    .gap_3()
                    .child(toggle(
                        "away-reading",
                        "Reading files",
                        "Only inside the project folder, and never files that may hold secrets, such as .env.".into(),
                        options.policy.reading,
                        |options, on| options.policy.reading = on,
                        cx,
                    ))
                    .child(toggle(
                        "away-searching",
                        "Searching",
                        "File names and text inside the project folder.".into(),
                        options.policy.searching,
                        |options, on| options.policy.searching = on,
                        cx,
                    ))
                    .child(
                        v_flex()
                            .gap_2()
                            .child(div().text_sm().child("Commands that start with"))
                            .child(h_flex().flex_wrap().gap_2().children(chips))
                            .child(
                                h_flex()
                                    .max_w(px(460.))
                                    .gap_2()
                                    .child(
                                        div()
                                            .flex_1()
                                            .min_w_0()
                                            .child(Input::new(&self.command).small().aria_label("Command to allow")),
                                    )
                                    .child(Button::new("away-add").small().outline().label("Add").on_click(
                                        cx.listener(|this, _, window, cx| this.add_command(window, cx)),
                                    )),
                            )
                            .when(self.mode.is_some(), |list| list.children(self.problem.clone().map(|problem| {
                                div().text_sm().text_color(p.coral).child(problem)
                            })))
                            .child(div().text_sm().text_color(p.muted).child(
                                "The rules check the command, not what a script of your project does when it runs.",
                            )),
                    ),
            )
            .child(
                section("Also", None, p)
                    .gap_3()
                    .child(toggle(
                        "away-tell",
                        "Tell agents to carry on",
                        format!("Sends \"{CARRY_ON}\" once to each agent with a held request. An agent that is stuck on that request reads it only after your answer."),
                        options.tell,
                        |options, on| options.tell = on,
                        cx,
                    ))
                    .child(toggle(
                        "away-open",
                        "Open the report when I return",
                        "After three minutes or more in another window, or five minutes without a key or the mouse.".into(),
                        options.open,
                        |options, on| options.open = on,
                        cx,
                    )),
            )
    }

    fn never(&self, p: Palette) -> Div {
        let never = [
            "Deleting, moving or resetting files",
            "Push, publish and deploy",
            "Installing anything",
            "Sudo and other shells",
            "Going online",
            "Paths outside the project folder",
            "Chained commands, variables and redirects",
            "Options the rules do not know",
        ];
        section("Always held, whatever the list says", None, p).child(h_flex().flex_wrap().gap_2().children(never.map(
            |text| {
                h_flex()
                    .gap(px(6.))
                    .px_2()
                    .py(px(3.))
                    .rounded(px(6.))
                    .border_1()
                    .border_color(p.line)
                    .text_sm()
                    .text_color(p.muted)
                    .child(Icon::empty().path("icons/hand.svg").size(px(12.)).text_color(p.amber))
                    .child(text)
            },
        )))
    }
}

fn boxed(p: Palette) -> Div {
    v_flex().w_full().rounded(px(10.)).border_1().border_color(p.line).overflow_hidden()
}

fn entry_row(ix: usize, entry: &Entry, p: Palette, cx: &Context<Away>) -> Div {
    v_flex()
        .w_full()
        .gap_1()
        .px_3()
        .py_2()
        .when(ix > 0, |row| row.border_t_1().border_color(p.line))
        .child(
            h_flex()
                .gap_2()
                .child(div().flex_1().min_w_0().truncate().text_sm().child(entry.title.clone()))
                .child(div().flex_none().text_xs().text_color(p.muted).child(clock::at(entry.at, now()))),
        )
        .child(mono(cx).w_full().truncate().child(entry.what.lines().next().unwrap_or_default().to_owned()))
}

fn allowed_row(ix: usize, entry: &Entry, p: Palette, cx: &Context<Away>) -> Div {
    entry_row(ix, entry, p, cx)
        .child(div().text_xs().text_color(p.muted).child(format!("Allowed by the rule \"{}\"", entry.reason)))
}
