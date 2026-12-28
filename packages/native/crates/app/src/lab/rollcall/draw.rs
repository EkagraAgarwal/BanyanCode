//! How the room, the answers and the composer look.

use banyan_client::lab::rollcall::{
    Decision, Finding, PRESETS, Progress, Reading, Reason, RollCall, Route, SLOTS, Seat, Since, clip, compare, fill,
    parse::is_nothing,
};
use banyan_client::{Id, Millis};
use gpui_kit::component::button::{Button, ButtonGroup, ButtonVariants};
use gpui_kit::component::input::{Input, Textarea};
use gpui_kit::component::kbd::Kbd;
use gpui_kit::component::menu::{DropdownMenu, PopupMenuItem};
use gpui_kit::component::switch::Switch;
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::component::{Icon, IconName, Selectable, Sizable, StyledExt, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{AnyElement, ClickEvent, Context, Div, Hsla, Keystroke, SharedString, Window, canvas, div, px};

use super::{MOST, Mode, Room};
use crate::state::now;
use crate::theme::Palette;

pub fn agents(count: usize) -> String {
    if count == 1 { "1 agent".into() } else { format!("{count} agents") }
}

fn ago(then: Millis, now: Millis) -> String {
    let minutes = ((now - then) / 60_000.0).max(0.0) as u64;
    match minutes {
        0 => "just now".into(),
        1..60 => format!("{minutes} min ago"),
        60..1440 => format!("{} h ago", minutes / 60),
        _ => format!("{} d ago", minutes / 1440),
    }
}

fn seconds(millis: Millis) -> String {
    let seconds = (millis / 1_000.0).max(0.0).round() as u64;
    if seconds < 60 { format!("{seconds} s") } else { format!("{} min {} s", seconds / 60, seconds % 60) }
}

fn lucide(name: &str) -> Icon {
    Icon::empty().path(format!("icons/{name}.svg"))
}

fn state_color(seat: &Seat, p: Palette) -> Hsla {
    if seat.route == Route::Held { p.amber } else { p.run(seat.run) }
}

fn quiet(text: impl Into<SharedString>, p: Palette) -> Div {
    div().text_xs().text_color(p.muted).child(text.into())
}

impl Room {
    fn title(&self, p: Palette, cx: &mut Context<Self>) -> Div {
        let working = self.seats.iter().filter(|seat| seat.run.is_live()).count();
        let view = cx.entity().downgrade();
        let past: Vec<(usize, String)> = self
            .memory
            .calls
            .iter()
            .enumerate()
            .rev()
            .map(|(ix, call)| {
                let asked = ago(call.at, now());
                (ix, format!("{}  ({asked}, {} of {})", clip(&call.question, 48), call.answered(), call.asked.len()))
            })
            .collect();
        let shown = self.shown;
        h_flex()
            .flex_none()
            .px_4()
            .pt_3()
            .pb_2()
            .gap_3()
            .child(
                v_flex()
                    .flex_1()
                    .min_w_0()
                    .child(div().text_base().font_semibold().child("Roll call"))
                    .child(quiet(format!("{} here, {working} working", agents(self.seats.len())), p).truncate()),
            )
            .when(self.mode == Mode::Ask && self.call().is_some(), |row| {
                row.child(
                    ButtonGroup::new("roll-view")
                        .small()
                        .outline()
                        .child(
                            Button::new("roll-room").icon(lucide("layout-grid")).tooltip("Room").selected(!self.table),
                        )
                        .child(Button::new("roll-table").icon(lucide("table")).tooltip("Table").selected(self.table))
                        .on_click(cx.listener(|this, picked: &Vec<usize>, _, cx| {
                            this.table = picked.contains(&1);
                            cx.notify();
                        })),
                )
                .child(
                    Button::new("roll-past")
                        .small()
                        .outline()
                        .icon(lucide("history"))
                        .tooltip("Past roll calls")
                        .accessibility_label("Past roll calls")
                        .dropdown_menu(move |mut menu, _, _| {
                            for (ix, label) in &past {
                                let (view, ix) = (view.clone(), *ix);
                                menu =
                                    menu.item(PopupMenuItem::new(label.clone()).checked(shown == Some(ix)).on_click(
                                        move |_, _, cx| {
                                            view.update(cx, |this, cx| this.show(Some(ix), cx)).ok();
                                        },
                                    ));
                            }
                            menu
                        }),
                )
            })
    }

    fn quick(&self, p: Palette, cx: &mut Context<Self>) -> impl IntoElement {
        let everyone = self.everyone;
        let chips = self.sets.iter().enumerate().map(|(ix, set)| {
            let on = set.ids.len() == self.chosen.len() && set.ids.iter().all(|id| self.chosen.contains(id));
            let ids = set.ids.clone();
            h_flex()
                .id(("roll-set", ix))
                .role(gpui_kit::Role::Button)
                .aria_label(set.label.clone())
                .h(px(24.))
                .px_2()
                .gap_1p5()
                .rounded(px(6.))
                .border_1()
                .border_color(if on { p.lime } else { p.line })
                .bg(if on { p.lifted } else { p.raised })
                .text_xs()
                .cursor_pointer()
                .hover(|chip| chip.border_color(if on { p.lime } else { p.line_strong }).bg(p.lifted))
                .child(set.label.clone())
                .child(div().text_color(p.faint).child(set.ids.len().to_string()))
                .tooltip(|window, cx| Tooltip::new("Ctrl-click adds them to your choice").build(window, cx))
                .on_click(cx.listener(move |this, event: &ClickEvent, _, cx| {
                    let keys = event.modifiers();
                    this.take(ids.clone(), keys.control || keys.platform, cx);
                }))
        });
        h_flex()
            .id("roll-sets")
            .flex_none()
            .flex_wrap()
            .max_h(px(62.))
            .overflow_y_scroll()
            .px_4()
            .pb_2()
            .gap_1p5()
            .children(chips)
            .when(self.left_out > 0 || everyone, |row| {
                row.child(
                    Button::new("roll-older")
                        .ghost()
                        .xsmall()
                        .label(if everyone {
                            "Hide older agents".into()
                        } else {
                            format!("Show {} older", self.left_out)
                        })
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.everyone = !this.everyone;
                            this.refresh(cx);
                        })),
                )
            })
    }

    fn groups(&self, p: Palette, window: &Window, cx: &mut Context<Self>) -> Vec<AnyElement> {
        self.places.borrow_mut().clear();
        let shown = &self.seats[..self.seats.len().min(MOST)];
        let focused = self.focus.is_focused(window);
        let mut groups: Vec<AnyElement> = shown
            .chunk_by(|a, b| a.directory == b.directory)
            .enumerate()
            .map(|(ix, seats)| {
                let ids: Vec<Id> = seats.iter().map(|seat| seat.id.clone()).collect();
                let head = h_flex()
                    .id(("roll-project", ix))
                    .gap_2()
                    .cursor_pointer()
                    .text_xs()
                    .text_color(p.muted)
                    .hover(|head| head.text_color(p.text))
                    .tooltip(|window, cx| Tooltip::new("Choose everyone in this project").build(window, cx))
                    .child(div().font_medium().child(seats[0].project.clone()))
                    .child(div().flex_1().h(px(1.)).bg(p.line))
                    .child(agents(seats.len()))
                    .on_click(cx.listener(move |this, _, _, cx| this.take(ids.clone(), false, cx)));
                let tiles = seats.iter().map(|seat| self.tile(seat, focused, p, cx)).collect::<Vec<_>>();
                v_flex()
                    .gap_2()
                    .child(head)
                    .child(div().flex().flex_wrap().items_start().gap_2().children(tiles))
                    .into_any_element()
            })
            .collect();
        if self.seats.len() > MOST {
            let more = format!("{} more are not drawn. Quick sets still reach them.", self.seats.len() - MOST);
            groups.push(quiet(more, p).into_any_element());
        }
        groups
    }

    fn tile(&self, seat: &Seat, focused: bool, p: Palette, cx: &mut Context<Self>) -> AnyElement {
        let on = self.chosen.contains(&seat.id);
        let here = focused && self.cursor.as_ref() == Some(&seat.id);
        let speech = (self.mode == Mode::Ask).then(|| self.speech(seat, p, cx)).flatten();
        let (id, open) = (seat.id.clone(), seat.id.clone());
        let (places, place) = (self.places.clone(), seat.id.clone());
        let edge = match (on, here) {
            (true, _) => p.lime,
            (_, true) => p.text,
            _ => p.line,
        };
        let group = SharedString::from(format!("seat-{}", seat.id));
        let whole = format!("{}\n{}", seat.name, if seat.task.is_empty() { &seat.now } else { &seat.task });
        v_flex()
            .id(SharedString::from(format!("roll-seat:{}", seat.id)))
            .group(group.clone())
            .role(gpui_kit::Role::Button)
            .aria_label(seat.name.clone())
            .relative()
            .flex_basis(px(if speech.is_some() { 250. } else { 190. }))
            .flex_grow(1.)
            .max_w(px(420.))
            .min_w_0()
            .px_2p5()
            .py_2()
            .gap_1p5()
            .rounded(px(8.))
            .border_1()
            .border_color(edge)
            .bg(if on || here { p.lifted } else { p.raised })
            .cursor_pointer()
            .hover(|tile| tile.bg(p.lifted).border_color(if on { p.lime } else { p.line_strong }))
            .child(
                h_flex()
                    .gap_2()
                    .child(div().size(px(7.)).flex_none().rounded_full().bg(state_color(seat, p)))
                    .child(
                        div()
                            .id("name")
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_sm()
                            .child(seat.name.clone())
                            .tooltip(move |window, cx| Tooltip::new(whole.clone()).build(window, cx)),
                    )
                    .child(
                        div().flex_none().invisible().group_hover(group, |slot| slot.visible()).child(
                            Button::new("open")
                                .ghost()
                                .xsmall()
                                .icon(lucide("arrow-up-right"))
                                .tooltip("Open its chat")
                                .accessibility_label("Open its chat")
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    cx.stop_propagation();
                                    this.look(&open, cx);
                                })),
                        ),
                    )
                    .child(
                        div()
                            .size(px(15.))
                            .flex_none()
                            .flex()
                            .items_center()
                            .justify_center()
                            .rounded(px(4.))
                            .border_1()
                            .border_color(if on { p.lime } else { p.line_strong })
                            .when(on, |mark| {
                                mark.bg(p.lime).child(Icon::new(IconName::Check).size(px(11.)).text_color(p.bg))
                            }),
                    ),
            )
            .child(quiet(seat.now.clone(), p).pl(px(15.)).truncate())
            .children(speech)
            .child(
                canvas(move |bounds, _, _| places.borrow_mut().insert(place, bounds), |_, _, _, _| {})
                    .absolute()
                    .inset_0(),
            )
            .on_click(cx.listener(move |this, _, window, cx| {
                this.focus.focus(window, cx);
                this.toggle(&id, cx);
            }))
            .into_any_element()
    }

    /// What this agent said to the question on screen, or how far it got.
    fn speech(&self, seat: &Seat, p: Palette, cx: &Context<Self>) -> Option<AnyElement> {
        let call = self.call()?;
        call.of(&seat.id)?;
        let card = |edge: Hsla| {
            v_flex().ml(px(15.)).pl_2().py_0p5().gap_1().border_l_2().border_color(edge).text_xs().line_height(px(17.))
        };
        let Some(reading) = self.readings.iter().find(|reading| reading.id == seat.id) else {
            let (text, color) = self.pending(call, seat, p, cx);
            return Some(card(p.line_strong).child(div().text_color(color).child(text)).into_any_element());
        };
        let stuck = blocked(call, reading);
        let mut card = card(if stuck { p.amber } else { p.leaf });
        for (label, value) in said(call, reading) {
            let nothing = is_nothing(&value);
            card = card.child(
                v_flex()
                    .when(!label.is_empty(), |line| line.child(div().text_color(p.faint).child(label)))
                    .child(div().line_clamp(3).text_color(if nothing { p.muted } else { p.text }).child(value)),
            );
        }
        let foot = h_flex().gap_2().text_color(p.faint).child(format!("after {}", seconds(reading.took)));
        Some(card.child(foot.children(self.since(call, &seat.id, p))).into_any_element())
    }

    fn since(&self, call: &RollCall, id: &Id, p: Palette) -> Option<Div> {
        let before = self.memory.before(self.shown?)?;
        match compare(call, before, id)? {
            Since::Still(column) if column.eq_ignore_ascii_case("in the way") => {
                Some(div().text_color(p.amber).child("Still in the way since last time"))
            }
            Since::Still(column) if column.is_empty() => Some(div().child("Same answer as last time")),
            Since::Still(column) => Some(div().child(format!("Same \"{column}\" as last time"))),
            Since::Moved => None,
        }
    }

    fn pending(&self, call: &RollCall, seat: &Seat, p: Palette, cx: &Context<Self>) -> (String, Hsla) {
        let waited = seconds(now() - call.at);
        match call.progress(&seat.id, &self.state.read(cx).store) {
            Progress::Silent => ("Stopped without an answer".into(), p.coral),
            Progress::Sent if seat.route == Route::Held => ("Reads it after you answer its request".into(), p.amber),
            _ if now() - call.at > super::PATIENCE => ("No answer".into(), p.faint),
            Progress::Read => (format!("Read it, no answer yet. {waited}"), p.muted),
            _ => (format!("Has not read it yet. {waited}"), p.muted),
        }
    }

    fn call_head(&self, call: &RollCall, p: Palette) -> Div {
        let count = format!("{} of {} answered", call.answered(), call.asked.len());
        v_flex()
            .gap_0p5()
            .child(div().text_sm().font_medium().line_clamp(2).child(call.question.clone()))
            .child(quiet(format!("{count}, asked {}", ago(call.at, now())), p))
    }

    fn finding(&self, ix: usize, finding: &Finding, p: Palette, cx: &mut Context<Self>) -> Div {
        let list = |ids: &[Id]| {
            let names: Vec<String> = ids.iter().map(|id| self.name(id)).collect();
            match names.split_last() {
                Some((last, rest)) if !rest.is_empty() => format!("{} and {last}", rest.join(", ")),
                _ => names.concat(),
            }
        };
        let (icon, text, why) = match finding {
            Finding::SameFile { file, agents } => {
                ("git-merge-conflict", format!("{} will change the same file next", list(agents)), file.clone())
            }
            Finding::Waits { waits, on, reason } => {
                let why = match reason {
                    Reason::Named => "It names that agent".to_owned(),
                    Reason::File(file) => format!("Both speak of {file}"),
                    Reason::Words(words) => format!("Both speak of {}", words.join(", ")),
                };
                ("hourglass", format!("{} waits on {}", self.name(waits), self.name(on)), why)
            }
            Finding::Deadlock { a, b } => {
                ("repeat", format!("{} and {} wait on each other", self.name(a), self.name(b)), String::new())
            }
        };
        let write = finding.clone();
        h_flex()
            .gap_2p5()
            .px_2p5()
            .py_1p5()
            .rounded(px(8.))
            .border_1()
            .border_color(p.line)
            .bg(p.raised)
            .child(lucide(icon).size(px(15.)).flex_none().text_color(p.amber))
            .child(
                v_flex()
                    .flex_1()
                    .min_w_0()
                    .child(div().text_sm().child(text))
                    .when(!why.is_empty(), |body| body.child(quiet(why, p).truncate())),
            )
            .child(
                Button::new(("roll-finding", ix))
                    .outline()
                    .small()
                    .label("Write to them")
                    .tooltip("Puts a suggested message in the box below")
                    .on_click(cx.listener(move |this, _, window, cx| this.settle_finding(&write, window, cx))),
            )
    }

    fn answers_table(&self, call: &RollCall, p: Palette, cx: &mut Context<Self>) -> AnyElement {
        const NAME: f32 = 140.;
        const TOOK: f32 = 62.;
        const CELL: f32 = 170.;
        let labels = if call.columns.is_empty() { vec!["Answer".to_owned()] } else { call.columns.clone() };
        let cell = || div().flex_1().min_w(px(CELL)).px_2p5().py_2();
        let wide = NAME + TOOK + CELL * labels.len() as f32;
        let head = h_flex()
            .bg(p.raised)
            .border_b_1()
            .border_color(p.line)
            .text_color(p.muted)
            .child(div().w(px(NAME)).flex_none().px_2p5().py_1p5().child("Agent"))
            .children(labels.iter().map(|label| cell().py_1p5().child(label.clone())))
            .child(div().w(px(TOOK)).flex_none().px_2p5().py_1p5().child("Took"));
        let rows = call.asked.iter().enumerate().map(|(ix, asked)| {
            let id = asked.id.clone();
            let on = self.chosen.contains(&id);
            let row = div()
                .id(("roll-row", ix))
                .flex()
                .items_start()
                .cursor_pointer()
                .when(on, |row| row.bg(p.lifted))
                .hover(|row| row.bg(p.lifted))
                .when(ix > 0, |row| row.border_t_1().border_color(p.line))
                .on_click(cx.listener(move |this, _, _, cx| this.toggle(&id, cx)))
                .child(
                    v_flex()
                        .w(px(NAME))
                        .flex_none()
                        .px_2p5()
                        .py_2()
                        .child(div().line_clamp(2).child(asked.name.clone()))
                        .child(div().text_color(p.faint).truncate().child(asked.project.clone())),
                );
            let Some(reading) = self.readings.iter().find(|reading| reading.id == asked.id) else {
                let seat = self.seats.iter().find(|seat| seat.id == asked.id);
                let (text, color) =
                    seat.map_or_else(|| ("No answer".into(), p.faint), |seat| self.pending(call, seat, p, cx));
                return row.child(cell().text_color(color).child(text));
            };
            let row = if reading.is_formed() {
                row.children(call.columns.iter().zip(&reading.cells).map(|(label, value)| {
                    let value = value.clone().unwrap_or_default();
                    let nothing = is_nothing(&value);
                    let stuck = !nothing && label.eq_ignore_ascii_case("in the way");
                    cell()
                        .text_color(if nothing { p.faint } else { p.text })
                        .when(stuck, |cell| cell.border_l_2().border_color(p.amber))
                        .child(if value.is_empty() { "Not said".to_owned() } else { value })
                }))
            } else {
                row.child(cell().line_clamp(4).child(reading.text.clone()))
            };
            row.child(div().w(px(TOOK)).flex_none().px_2p5().py_2().text_color(p.faint).child(seconds(reading.took)))
        });
        div()
            .id("roll-answers")
            .overflow_x_scroll()
            .rounded(px(8.))
            .border_1()
            .border_color(p.line)
            .text_xs()
            .line_height(px(17.))
            .child(v_flex().min_w(px(wide)).child(head).children(rows))
            .into_any_element()
    }

    fn decisions(&self, p: Palette, cx: &mut Context<Self>) -> Div {
        let (standing, retired): (Vec<_>, Vec<_>) =
            self.memory.decisions.iter().enumerate().rev().partition(|(_, decision)| decision.stands());
        let empty = standing.is_empty();
        v_flex()
            .gap_2()
            .child(quiet("Standing decisions", p).font_medium())
            .when(empty, |list| {
                list.child(quiet(
                    "None yet. Write one below. It goes to the chosen agents now, and is offered to every agent that starts later in the same projects.",
                    p,
                ))
            })
            .children(standing.into_iter().map(|(ix, decision)| self.decision(ix, decision, p, cx)))
            .when(!retired.is_empty(), |list| {
                let texts = retired.iter().take(3).map(|(_, decision)| clip(&decision.text, 60)).collect::<Vec<_>>();
                list.child(quiet(format!("Retired: {}", texts.join("; ")), p).text_color(p.faint).truncate())
            })
    }

    fn decision(&self, ix: usize, decision: &Decision, p: Palette, cx: &mut Context<Self>) -> Div {
        let untold = decision.untold(&self.seats).len();
        let projects = decision.projects.values().cloned().collect::<Vec<_>>().join(", ");
        let heard = format!(
            "{projects}, {}. Heard by {} of {}",
            ago(decision.made, now()),
            decision.heard(),
            decision.told.len()
        );
        let names = decision.told.iter().map(|told| {
            let (icon, color) = if told.heard.is_some() { ("check", p.leaf) } else { ("clock", p.faint) };
            h_flex()
                .gap_1()
                .text_xs()
                .text_color(p.muted)
                .child(lucide(icon).size(px(11.)).text_color(color))
                .child(clip(&told.name, 32))
        });
        v_flex()
            .p_2p5()
            .gap_2()
            .rounded(px(8.))
            .border_1()
            .border_color(p.line)
            .bg(p.raised)
            .child(
                h_flex()
                    .items_start()
                    .gap_2()
                    .child(
                        v_flex()
                            .flex_1()
                            .min_w_0()
                            .child(div().text_sm().child(decision.text.clone()))
                            .child(quiet(heard, p)),
                    )
                    .when(untold > 0, |row| {
                        row.child(
                            Button::new(("roll-rest", ix))
                                .outline()
                                .small()
                                .label(format!("Tell {untold} more"))
                                .tooltip("Working agents in these projects that were not told")
                                .on_click(cx.listener(move |this, _, _, cx| this.tell_rest(ix, cx))),
                        )
                    })
                    .child(
                        Button::new(("roll-retire", ix))
                            .ghost()
                            .small()
                            .label("Retire")
                            .tooltip("Stop offering it to new agents")
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.edit_decision(ix, |decision| decision.retired = Some(now()), cx);
                            })),
                    ),
            )
            .child(h_flex().flex_wrap().gap_x_3().gap_y_1().children(names))
            .child(
                h_flex()
                    .gap_2()
                    .child(
                        Switch::new(("roll-auto", ix))
                            .small()
                            .checked(decision.auto)
                            .accessibility_label("Tell new agents without asking me")
                            .on_click(cx.listener(move |this, &on, _, cx| {
                                this.edit_decision(ix, |decision| decision.auto = on, cx);
                            })),
                    )
                    .child(quiet("Tell new agents without asking me", p)),
            )
    }

    fn composer(&self, p: Palette, cx: &mut Context<Self>) -> Div {
        let modes = [(Mode::Tell, "Tell"), (Mode::Ask, "Ask"), (Mode::Decide, "Decide")];
        let switcher = ButtonGroup::new("roll-mode").small().outline().children(modes.map(|(mode, label)| {
            Button::new(label)
                .label(label)
                .selected(self.mode == mode)
                .on_click(cx.listener(move |this, _, window, cx| this.switch(mode, window, cx)))
        }));
        let helpers = match self.mode {
            Mode::Ask => {
                let current = self.text(cx);
                let presets = PRESETS.iter().enumerate().map(|(ix, preset)| {
                    Button::new(("roll-preset", ix))
                        .ghost()
                        .xsmall()
                        .label(preset.name)
                        .tooltip(preset.question)
                        .selected(current == preset.question)
                        .on_click(cx.listener(move |this, _, window, cx| this.preset(ix, window, cx)))
                });
                h_flex().flex_wrap().gap_1().children(presets)
            }
            Mode::Tell => h_flex().flex_wrap().gap_1().children(SLOTS.iter().enumerate().map(|(ix, &slot)| {
                Button::new(("roll-slot", ix))
                    .ghost()
                    .xsmall()
                    .label(slot)
                    .tooltip("Filled in for each agent")
                    .on_click(cx.listener(move |this, _, window, cx| this.insert(slot, window, cx)))
            })),
            Mode::Decide => h_flex().child(quiet("Stands until you retire it", p)),
        };
        v_flex()
            .flex_none()
            .px_4()
            .py_3()
            .gap_2()
            .border_t_1()
            .border_color(p.line)
            .child(h_flex().flex_wrap().gap_2().child(switcher).child(helpers))
            .child(
                div()
                    .px_1()
                    .rounded(px(10.))
                    .border_1()
                    .border_color(p.line_strong)
                    .bg(p.raised)
                    .child(Textarea::new(&self.message).appearance(false).aria_label("Message to the chosen agents")),
            )
            .when(self.mode == Mode::Ask, |body| {
                body.child(
                    h_flex()
                        .gap_2()
                        .child(quiet("Columns", p).flex_none())
                        .child(div().flex_1().min_w_0().child(Input::new(&self.labels).xsmall())),
                )
            })
            .children(self.preview_line(p, cx))
            .child(self.foot(p, cx))
    }

    /// One agent's version of a message with slots in it.
    fn preview_line(&self, p: Palette, cx: &mut Context<Self>) -> Option<Div> {
        let text = self.text(cx);
        if self.mode != Mode::Tell || !SLOTS.iter().any(|slot| text.contains(slot)) {
            return None;
        }
        let picked = self.picked();
        let at = self.preview.min(picked.len().checked_sub(1)?);
        let seat = picked[at];
        let count = picked.len();
        Some(
            h_flex()
                .items_start()
                .gap_1()
                .child(
                    v_flex()
                        .flex_1()
                        .min_w_0()
                        .pl_2()
                        .border_l_2()
                        .border_color(p.line_strong)
                        .child(quiet(format!("{} gets ({} of {count})", seat.name, at + 1), p).text_color(p.faint))
                        .child(quiet(fill(&text, seat), p).text_color(p.text).line_clamp(3)),
                )
                .child(
                    Button::new("roll-preview")
                        .ghost()
                        .xsmall()
                        .icon(IconName::ChevronRight)
                        .tooltip("Next agent")
                        .accessibility_label("Next agent")
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.preview = (at + 1) % count;
                            cx.notify();
                        })),
                ),
        )
    }

    fn foot(&self, p: Palette, cx: &mut Context<Self>) -> Div {
        let count = self.chosen.len();
        let label = match (self.mode, count) {
            (_, 0) => "Choose agents first".to_owned(),
            (Mode::Tell, _) => format!("Send to {}", agents(count)),
            (Mode::Ask, _) => format!("Ask {}", agents(count)),
            (Mode::Decide, _) => format!("Record and send to {}", agents(count)),
        };
        let line = match &self.done {
            Some(done) => done.clone(),
            None => routes(&self.picked()),
        };
        h_flex()
            .gap_2()
            .child(div().flex_1().min_w_0().child(quiet(line, p).line_clamp(2)))
            .when(count > 0, |row| {
                row.child(
                    Button::new("roll-clear")
                        .ghost()
                        .small()
                        .label("Clear")
                        .tooltip("Choose nobody")
                        .on_click(cx.listener(|this, _, _, cx| this.choose([], cx))),
                )
                .children(Keystroke::parse("ctrl-enter").ok().map(Kbd::new))
            })
            .child(
                Button::new("roll-send")
                    .primary()
                    .small()
                    .disabled(!self.can_send(cx))
                    .label(label)
                    .on_click(cx.listener(|this, _, window, cx| this.send(window, cx))),
            )
    }
}

fn blocked(call: &RollCall, reading: &Reading) -> bool {
    let cells = call.columns.iter().zip(&reading.cells);
    cells.into_iter().any(|(column, value)| {
        column.eq_ignore_ascii_case("in the way") && value.as_ref().is_some_and(|value| !is_nothing(value))
    })
}

fn said(call: &RollCall, reading: &Reading) -> Vec<(String, String)> {
    if !reading.is_formed() {
        return vec![(String::new(), reading.text.clone())];
    }
    let cells = call.columns.iter().zip(&reading.cells);
    cells.filter_map(|(label, value)| Some((label.clone(), value.clone().filter(|value| !value.is_empty())?))).collect()
}

/// How the message reaches the chosen agents, since that differs by what each does.
fn routes(picked: &[&Seat]) -> String {
    let count = |route: Route| picked.iter().filter(|seat| seat.route == route).count();
    let parts = [
        (count(Route::Steer), "at the next step"),
        (count(Route::Held), "after you answer the request"),
        (count(Route::Prompt), "as a new turn"),
    ];
    let parts: Vec<String> =
        parts.iter().filter(|(count, _)| *count > 0).map(|(count, how)| format!("{count} {how}")).collect();
    match parts.is_empty() {
        true => "Pick a set above, or press on agents.".into(),
        false => format!("Read by {}.", parts.join(", ")),
    }
}

impl Render for Room {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = Palette::of(cx);
        self.unseen = 0;
        let live = self.state.read(cx).is_live();
        let call = self.call().filter(|_| self.mode == Mode::Ask).cloned();
        let findings: Vec<Div> = if call.is_some() {
            self.findings.iter().enumerate().map(|(ix, finding)| self.finding(ix, finding, p, cx)).collect()
        } else {
            Vec::new()
        };
        let table = call.as_ref().filter(|_| self.table).map(|call| self.answers_table(call, p, cx));
        let body = match table {
            Some(table) => vec![table],
            None => self.groups(p, window, cx),
        };
        let empty = self.seats.is_empty();
        v_flex()
            .size_full()
            .bg(Palette::sheer(p.bg, cx))
            .text_color(p.text)
            .child(self.title(p, cx))
            .child(self.quick(p, cx))
            .child(
                v_flex()
                    .id("roll-body")
                    .track_focus(&self.focus)
                    .track_scroll(&self.scroll)
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .px_4()
                    .py_2()
                    .gap_4()
                    .border_t_1()
                    .border_color(p.line)
                    .on_key_down(cx.listener(Self::key))
                    .when(!live, |body| {
                        body.child(quiet("You are looking at the past. This room shows agents as they are now.", p))
                    })
                    .children(call.as_ref().map(|call| self.call_head(call, p)))
                    .when(!findings.is_empty(), |body| body.child(v_flex().gap_1p5().children(findings)))
                    .when(self.mode == Mode::Decide, |body| body.child(self.decisions(p, cx)))
                    .when(empty, |body| {
                        body.child(
                            v_flex()
                                .py_8()
                                .gap_1()
                                .items_center()
                                .child(div().text_sm().child("Nobody is here yet"))
                                .child(quiet("Agents show up as soon as they run or were active today.", p)),
                        )
                    })
                    .children(body),
            )
            .child(self.composer(p, cx))
    }
}
