//! How the fuel gauge looks.

use std::collections::BTreeSet;

use banyan_client::lab::fuel::*;
use banyan_client::{Id, ModelRef};
use banyan_scene::math::v2;
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::input::{Input, Textarea};
use gpui_kit::component::menu::{DropdownMenu, PopupMenu, PopupMenuItem};
use gpui_kit::component::switch::Switch;
use gpui_kit::component::{Disableable, Icon, IconName, Selectable, Sizable, StyledExt, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{AnyElement, App, Context, Div, FontWeight, Hsla, SharedString, Window, canvas, div, px, relative};

use super::clock::offset;
use super::{Fuel, Gauge, amount, tank};
use crate::paint::{Shapes, mix};
use crate::settings::Settings;
use crate::state::now;
use crate::theme::Palette;
use tank::Chart;

/// Below this window width the lists drop their less important columns.
const NARROW: f32 = 1200.;

fn when(at: f64) -> String {
    clock(at, now(), offset(at))
}

fn icon(name: &str) -> Icon {
    Icon::empty().path(format!("icons/{name}.svg"))
}

fn card(p: Palette) -> Div {
    v_flex().w_full().p_4().gap_3().rounded(px(10.)).border_1().border_color(p.line).bg(p.raised)
}

fn heading(title: &str, note: impl Into<SharedString>, p: Palette) -> Div {
    v_flex()
        .gap_0p5()
        .child(div().text_sm().font_semibold().child(title.to_owned()))
        .child(div().text_xs().text_color(p.muted).child(note.into()))
}

/// The last part of a path, which is how people call a folder.
fn folder(path: &str) -> String {
    path.rsplit(['/', '\\']).find(|part| !part.is_empty()).unwrap_or(path).to_owned()
}

impl Gauge {
    /// The state of a meter in a few words, with its colour.
    fn says(&self, p: Palette) -> (String, Hsla) {
        match self.forecast.verdict {
            Verdict::Empty => ("Empty".into(), p.coral),
            Verdict::Due => ("Reset is due".into(), p.muted),
            Verdict::Still => (format!("{:.0}% left", 100.0 - self.forecast.percent), p.muted),
            Verdict::RunsOut { likely, .. } => (format!("Runs out {}", when(likely)), p.coral),
            Verdict::Tight => ("Close to the edge".into(), p.amber),
            Verdict::Lasts => ("Lasts over a day".into(), p.leaf),
            Verdict::Spare { unused, .. } => (format!("{unused:.0}% to spare"), p.leaf),
        }
    }
}

impl Fuel {
    fn headline(&self, shown: Option<Tank>, p: Palette, cx: &mut Context<Self>) -> Div {
        let words = match shown.and_then(|tank| self.gauges.get(&tank)) {
            Some(gauge) => verdict(&gauge.forecast, &self.burners, &self.off, now(), offset(now())),
            None => {
                let pace: f64 = self.burners.iter().map(|burner| burner.pace).sum();
                let head = if pace > 0.0 {
                    format!("{} spend about ${pace:.2} a minute.", plural(self.burners.len(), "agent"))
                } else {
                    "No usage limits to watch here.".to_owned()
                };
                (head, Some("This provider reports no limits. Set your own budget to get a forecast.".to_owned()))
            }
        };
        let color = shown.and_then(|tank| self.gauges.get(&tank)).map_or(p.muted, |gauge| gauge.says(p).1);
        let bar = div().w(px(3.)).flex_none().self_stretch().rounded_full().bg(color);
        let text = v_flex()
            .flex_1()
            .min_w_0()
            .gap_1()
            .child(div().text_xl().font_weight(FontWeight::MEDIUM).line_height(relative(1.3)).child(words.0))
            .children(words.1.map(|advice| div().text_sm().text_color(p.muted).child(advice)));
        let what_if = (!self.off.is_empty()).then(|| {
            h_flex()
                .gap_3()
                .px_3()
                .py_1p5()
                .rounded(px(8.))
                .bg(p.lifted)
                .child(div().flex_1().min_w_0().text_sm().child(format!(
                    "What if: {} left out of the forecast. Nothing was stopped.",
                    plural(self.off.len(), "agent")
                )))
                .child(Button::new("fuel-what-if").small().ghost().label("Count them again").on_click(cx.listener(
                    |this, _, _, cx| {
                        this.off = BTreeSet::new();
                        this.refresh(cx);
                        cx.notify();
                    },
                )))
        });
        v_flex().gap_3().child(h_flex().gap_3().child(bar).child(text)).children(what_if)
    }

    fn glass(&self, tank: Tank, gauge: &Gauge, on: bool, p: Palette, cx: &mut Context<Self>) -> AnyElement {
        let glass = gauge.glass(Settings::get(cx).effects.motion);
        let (says, color) = gauge.says(p);
        let reset = when(gauge.forecast.resets_at);
        let label = format!("{}: {:.0}% used, {says}", tank.name(), gauge.forecast.percent);
        v_flex()
            .id(SharedString::from(format!("fuel-{}", tank.name())))
            .role(gpui_kit::Role::Button)
            .aria_label(label)
            .tab_index(0)
            .flex_1()
            .min_w(px(150.))
            .p_3()
            .gap_3()
            .rounded(px(10.))
            .border_1()
            .border_color(if on { p.line_strong } else { p.line })
            .bg(if on { p.lifted } else { p.raised })
            .cursor_pointer()
            .hover(|style| style.border_color(p.line_strong))
            .focus_visible(|style| style.border_color(p.lime))
            .on_click(cx.listener(move |this, _, _, cx| {
                this.picked = Some(tank);
                cx.notify();
            }))
            .child(
                h_flex()
                    .justify_between()
                    .gap_2()
                    .child(div().text_sm().font_semibold().truncate().child(tank.name()))
                    .child(div().text_sm().text_color(p.muted).child(format!("{:.0}%", gauge.forecast.percent))),
            )
            .child(
                canvas(
                    |_, _, _| {},
                    move |bounds, _, window, _| {
                        let mut shapes = Shapes::new(bounds.origin, p);
                        let size = v2(f32::from(bounds.size.width), f32::from(bounds.size.height));
                        tank::hourglass(&mut shapes, size, &glass, p);
                        shapes.paint(window);
                    },
                )
                .w_full()
                .h(px(208.)),
            )
            .child(
                v_flex()
                    .gap_0p5()
                    .items_center()
                    .child(div().text_sm().font_weight(FontWeight::MEDIUM).text_color(color).child(says))
                    .child(div().text_xs().text_color(p.muted).child(match tank {
                        Tank::Own => format!("ends {reset}"),
                        _ => format!("resets {reset}"),
                    })),
            )
            .into_any_element()
    }

    fn budget_card(&self, p: Palette, cx: &mut Context<Self>) -> AnyElement {
        let body = if self.budgeting {
            v_flex()
                .gap_2()
                .child(div().text_sm().font_semibold().child("Your budget"))
                .child(div().text_xs().text_color(p.muted).child("Counts what every session spends from now on."))
                .child(Input::new(&self.dollars).small())
                .child(Input::new(&self.until).small())
                .child(
                    h_flex()
                        .gap_2()
                        .child(
                            Button::new("fuel-budget-set")
                                .small()
                                .primary()
                                .label("Set")
                                .on_click(cx.listener(|this, _, _, cx| this.set_budget(cx))),
                        )
                        .child(Button::new("fuel-budget-cancel").small().ghost().label("Cancel").on_click(
                            cx.listener(|this, _, _, cx| {
                                this.budgeting = false;
                                cx.notify();
                            }),
                        )),
                )
        } else {
            v_flex()
                .gap_3()
                .items_center()
                .text_center()
                .child(icon("fuel").text_color(p.faint).with_size(px(22.)))
                .child(div().text_sm().text_color(p.muted).child("Credits that end at a set time?"))
                .child(Button::new("fuel-budget").small().outline().label("Set a budget").on_click(cx.listener(
                    |this, _, window, cx| {
                        this.budgeting = true;
                        this.dollars.update(cx, |input, cx| input.focus(window, cx));
                        cx.notify();
                    },
                )))
        };
        v_flex()
            .flex_1()
            .min_w(px(150.))
            .p_3()
            .justify_center()
            .rounded(px(10.))
            .border_1()
            .border_dashed()
            .border_color(p.line)
            .child(body)
            .into_any_element()
    }

    fn glasses(&self, shown: Option<Tank>, p: Palette, cx: &mut Context<Self>) -> Div {
        let mut row = h_flex().flex_wrap().items_stretch().gap_3();
        for (tank, gauge) in &self.gauges {
            row = row.child(self.glass(*tank, gauge, shown == Some(*tank), p, cx));
        }
        if self.memory.budget.is_none() || self.budgeting {
            row = row.child(self.budget_card(p, cx));
        }
        let key = |color: Hsla, text: &'static str| {
            h_flex().gap_1p5().child(div().size(px(9.)).rounded(px(2.)).bg(color)).child(text)
        };
        let running = self.gauges.values().any(|gauge| gauge.forecast.rate.likely > 0.0);
        let short = self.gauges.values().any(|gauge| gauge.forecast.alarming());
        v_flex().gap_2().child(row).when(!self.gauges.is_empty(), |all| {
            all.child(
                h_flex()
                    .flex_wrap()
                    .gap_4()
                    .text_xs()
                    .text_color(p.muted)
                    .child("One block is one percent")
                    .child(key(mix(p.wood, p.bg, 0.12), "used"))
                    .when(running, |keys| keys.child(key(p.lime, "used by the reset at this pace")))
                    .when(running && short, |keys| keys.child(key(p.coral, "gone before the reset")))
                    .child(key(p.moss, "left over")),
            )
        })
    }

    fn chart(&self, tank: Tank, gauge: &Gauge, p: Palette, cx: &mut Context<Self>) -> Div {
        let chart = Chart::new(gauge.forecast, gauge.past.clone(), gauge.read_from, now());
        let (now_x, out) = (chart.x(chart.now), chart.runs_out());
        let guessed = tank != Tank::Own && gauge.read_from > chart.from + 0.05 * (chart.now - chart.from);
        let assumed = tank != Tank::Own && self.memory.history.current(tank).len() < 3;
        let note = match (guessed, assumed) {
            (_, true) => {
                "Worked out from step costs and the published plan size, until the meter has moved a few times."
            }
            (true, false) => "The thin line is worked out from step costs, the thick one is what the meter read.",
            _ => "The cone is where this pace leads, at its slowest and fastest.",
        };
        let paint = chart.clone();
        let tick = |at: f32, text: String, color: Hsla| {
            let label = div().absolute().whitespace_nowrap().text_xs().text_color(color).child(text);
            if at > 0.8 { label.right(relative(1.0 - at)) } else { label.left(relative(at)) }
        };
        let ends = if tank == Tank::Own { "Ends" } else { "Resets" };
        let remove = (tank == Tank::Own).then(|| {
            Button::new("fuel-budget-clear").small().ghost().label("Remove budget").on_click(cx.listener(
                |this, _, _, cx| {
                    (this.memory.budget, this.picked) = (None, None);
                    this.save(cx);
                    this.refresh(cx);
                    cx.notify();
                },
            ))
        });
        let scale = v_flex()
            .h(px(150.))
            .w(px(34.))
            .flex_none()
            .justify_between()
            .items_end()
            .text_xs()
            .text_color(p.faint)
            .children(["100%", "50%", "0%"].map(|text| div().my(px(-8.)).child(text)));
        let plot = v_flex()
            .flex_1()
            .min_w_0()
            .gap_1()
            .child(
                div()
                    .relative()
                    .h(px(18.))
                    .children(out.map(|at| tick(chart.x(at).max(now_x), format!("Runs out {}", when(at)), p.coral))),
            )
            .child(
                canvas(
                    |_, _, _| {},
                    move |bounds, _, window, _| {
                        let mut shapes = Shapes::new(bounds.origin, p);
                        paint.paint(&mut shapes, v2(f32::from(bounds.size.width), f32::from(bounds.size.height)), p);
                        shapes.paint(window);
                    },
                )
                .w_full()
                .h(px(150.)),
            )
            .child(div().relative().h(px(18.)).child(tick(now_x, "Now".into(), p.muted)).child(tick(
                1.0,
                format!("{ends} {}", when(chart.to)),
                p.leaf,
            )));
        card(p)
            .child(h_flex().justify_between().child(heading(tank.name(), note, p)).children(remove))
            .child(h_flex().items_start().gap_2().child(scale.mt(px(22.))).child(plot))
    }

    fn agents(&self, shown: Option<Tank>, narrow: bool, p: Palette, cx: &mut Context<Self>) -> Div {
        let top = self.burners.iter().map(|burner| burner.pace).fold(0.0, f64::max);
        let list = card(p).child(heading(
            "What burns the fuel",
            "Switch an agent off to see the forecast without it. The agent itself keeps running.",
            p,
        ));
        if self.burners.is_empty() {
            return list.child(div().text_sm().text_color(p.muted).child("No agent is running."));
        }
        let rows = self.burners.iter().map(|burner| self.agent(burner, top, shown, narrow, p, cx)).collect::<Vec<_>>();
        list.child(v_flex().children(rows))
    }

    fn agent(
        &self,
        burner: &Burner,
        top: f64,
        shown: Option<Tank>,
        narrow: bool,
        p: Palette,
        cx: &mut Context<Self>,
    ) -> Div {
        let id = burner.id.clone();
        let on = !self.off.contains(&id);
        let name = |part: &str| SharedString::from(format!("fuel-{part}-{id}"));
        let counted = burner.metered || shown.is_none_or(|tank| tank == Tank::Own);
        let share = if top > 0.0 { (burner.pace / top) as f32 } else { 0.0 };
        let mut about = burner.model.clone();
        if !counted {
            about.push_str(" · does not use this limit");
        } else if let Some(lead) = &burner.lead {
            about.push_str(&format!(" · for {lead}"));
        }
        let got = match (burner.edits, burner.checks) {
            (0, 0) => "nothing to show yet".to_owned(),
            (edits, 0) => plural(edits, "edit"),
            (0, checks) => format!("{} passed", plural(checks, "check")),
            (edits, checks) => format!("{}, {} passed", plural(edits, "edit"), plural(checks, "check")),
        };
        let toggled = id.clone();
        let switch = Switch::new(name("switch"))
            .checked(on)
            .accessibility_label(format!("Count {} in the forecast", burner.title))
            .on_click(cx.listener(move |this, on: &bool, _, cx| {
                if *on {
                    this.off.remove(&toggled);
                } else {
                    this.off.insert(toggled.clone());
                }
                this.refresh(cx);
                cx.notify();
            }));
        let opened = id.clone();
        let title = v_flex()
            .id(name("open"))
            .flex_1()
            .min_w(px(120.))
            .cursor_pointer()
            .hover(|style| style.text_color(p.lime))
            .on_click(cx.listener(move |this, _, _, cx| {
                let id = opened.clone();
                this.state.update(cx, |state, cx| state.open(id, cx));
            }))
            .child(div().text_sm().truncate().child(burner.title.clone()))
            .child(div().text_xs().text_color(p.muted).truncate().child(about));
        let bar = v_flex()
            .w(px(if narrow { 84. } else { 120. }))
            .flex_none()
            .gap_1()
            .child(
                h_flex()
                    .justify_between()
                    .text_xs()
                    .child(format!("${:.2}/min", burner.pace))
                    .when(!narrow, |row| row.child(div().text_color(p.faint).child(format!("${:.2}", burner.total)))),
            )
            .child(div().h(px(5.)).w_full().rounded(px(2.)).bg(p.line).child(
                div().h_full().w(relative(share.max(0.02))).rounded(px(2.)).bg(if on && counted {
                    p.lime
                } else {
                    p.line_strong
                }),
            ));
        let editing = self.leashing.as_ref() == Some(&id);
        let leash = self.memory.leashes.get(&id);
        let set = id.clone();
        let leashed = Button::new(name("leash"))
            .small()
            .ghost()
            .icon(icon("timer"))
            .selected(editing || leash.is_some())
            .tooltip(if leash.is_some() { "Change the budget" } else { "Set a budget for this session" })
            .on_click(cx.listener(move |this, _, window, cx| {
                this.leashing = (this.leashing.as_ref() != Some(&set)).then(|| set.clone());
                if this.leashing.is_some() {
                    this.amount.update(cx, |input, cx| input.focus(window, cx));
                }
                cx.notify();
            }));
        v_flex()
            .border_t_1()
            .border_color(p.line)
            .py_2()
            .gap_2()
            .child(
                h_flex()
                    .gap_3()
                    .child(switch)
                    .child(title.when(!on, |title| title.opacity(0.6)))
                    .when(!narrow, |row| {
                        row.child(div().w(px(150.)).flex_none().text_xs().text_color(p.muted).truncate().child(got))
                    })
                    .child(bar)
                    .child(leashed),
            )
            .when(editing, |row| row.child(self.leash_form(p, cx)))
            .children(leash.filter(|_| !editing).map(|leash| self.leash_bar(&id, leash, p, cx)))
    }

    fn leash_form(&self, p: Palette, cx: &mut Context<Self>) -> Div {
        let units = Unit::ALL.map(|(unit, label)| {
            Button::new(label).small().outline().label(label).selected(self.unit == unit).on_click(cx.listener(
                move |this, _, _, cx| {
                    this.unit = unit;
                    cx.notify();
                },
            ))
        });
        let ready = amount(&self.amount.read(cx).value()).is_some();
        h_flex()
            .flex_wrap()
            .gap_2()
            .p_2()
            .rounded(px(8.))
            .bg(p.lifted)
            .child(div().text_sm().child("It may use"))
            .child(div().w(px(70.)).child(Input::new(&self.amount).small()))
            .children(units)
            .child(div().text_sm().child("more, its subagents included."))
            .child(div().flex_1())
            .child(
                Button::new("fuel-leash-set")
                    .small()
                    .primary()
                    .label("Set budget")
                    .disabled(!ready)
                    .on_click(cx.listener(|this, _, _, cx| this.leash(cx))),
            )
    }

    fn leash_bar(&self, id: &Id, leash: &Leash, p: Palette, cx: &mut Context<Self>) -> Div {
        let used = self.pulled.iter().find(|pulled| pulled.id == *id).map_or(0.0, |pulled| pulled.used);
        let share = (used / leash.limit).clamp(0.0, 1.0) as f32;
        let color = if share >= 1.0 {
            p.coral
        } else if share >= 0.8 {
            p.amber
        } else {
            p.leaf
        };
        let (stops, stopped, removed) = (id.clone(), id.clone(), id.clone());
        let text = if share >= 1.0 {
            format!("Budget of {} used up", leash.unit.say(leash.limit))
        } else {
            format!("{} of {} used", leash.unit.say(used), leash.unit.say(leash.limit))
        };
        h_flex()
            .flex_wrap()
            .gap_3()
            .p_2()
            .rounded(px(8.))
            .bg(p.lifted)
            .child(
                div()
                    .w(px(90.))
                    .h(px(5.))
                    .flex_none()
                    .rounded(px(2.))
                    .bg(p.line_strong)
                    .child(div().h_full().w(relative(share)).rounded(px(2.)).bg(color)),
            )
            .child(div().text_xs().text_color(if share >= 0.8 { color } else { p.text }).child(text))
            .child(div().flex_1())
            .child(
                Switch::new(SharedString::from(format!("fuel-stops-{id}")))
                    .xsmall()
                    .checked(leash.stops)
                    .label("Stop it by itself")
                    .on_click(cx.listener(move |this, on: &bool, _, cx| {
                        if let Some(leash) = this.memory.leashes.get_mut(&stops) {
                            leash.stops = *on;
                        }
                        this.save(cx);
                        this.refresh(cx);
                        cx.notify();
                    })),
            )
            .when(share >= 1.0, |bar| {
                bar.child(
                    Button::new(SharedString::from(format!("fuel-stop-{id}")))
                        .xsmall()
                        .danger()
                        .label("Stop now")
                        .on_click(cx.listener(move |this, _, _, cx| this.stop(&stopped, cx))),
                )
            })
            .child(
                Button::new(SharedString::from(format!("fuel-unleash-{id}")))
                    .xsmall()
                    .ghost()
                    .icon(IconName::Close)
                    .tooltip("Remove the budget")
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.drop_leash(&removed, cx);
                        cx.notify();
                    })),
            )
    }

    fn parking(&self, p: Palette, cx: &mut Context<Self>) -> Div {
        let list = card(p).child(heading(
            "Hold until the reset",
            "Parked prompts start by themselves once the meter has dropped, 20 seconds apart. BanyanCode has to be open.",
            p,
        ));
        let rows = self.memory.parked.iter().map(|parked| self.parked(parked, p, cx)).collect::<Vec<_>>();
        let done = self.started.iter().rev().take(3).map(|(title, session, at)| {
            let id = session.clone();
            h_flex()
                .gap_3()
                .py_2()
                .border_t_1()
                .border_color(p.line)
                .child(div().size(px(8.)).flex_none().rounded(px(2.)).bg(p.leaf))
                .child(div().flex_1().min_w_0().text_sm().truncate().child(title.clone()))
                .child(div().text_xs().text_color(p.muted).child(format!("Started {}", when(*at))))
                .child(
                    Button::new(SharedString::from(format!("fuel-started-{id}")))
                        .xsmall()
                        .ghost()
                        .label("Open")
                        .on_click(cx.listener(move |this, _, _, cx| {
                            let id = id.clone();
                            this.state.update(cx, |state, cx| state.open(id, cx));
                        })),
                )
        });
        let done: Vec<_> = done.collect();
        let list =
            list.when(!rows.is_empty() || !done.is_empty(), |list| list.child(v_flex().children(rows).children(done)));
        let Some(next) = self.awaited() else {
            return list.child(
                div()
                    .text_sm()
                    .text_color(p.muted)
                    .child("There is no reset to wait for. Set a budget with an end time above to park prompts."),
            );
        };
        let limits = self.state.read(cx);
        let mut folders: Vec<(String, String)> = limits
            .store
            .projects
            .iter()
            .map(|project| (project.label().to_owned(), project.canonical.clone()))
            .collect();
        let chosen = self.folder.clone().unwrap_or_else(|| limits.directory.clone());
        if !folders.iter().any(|(_, path)| *path == chosen) {
            folders.insert(0, (folder(&chosen), chosen.clone()));
        }
        let models: Vec<ModelRef> = limits
            .store
            .models
            .iter()
            .filter(|model| model.enabled)
            .map(|model| ModelRef { id: model.id.clone(), provider: model.provider.clone(), variant: None })
            .collect();
        let named =
            |model: &ModelRef| limits.store.model(model).map_or_else(|| model.id.clone(), |known| known.name.clone());
        let names: Vec<_> = models.iter().map(|model| (named(model), model.clone())).collect();
        let model = self.model.as_ref().map_or_else(|| "Default model".to_owned(), named);
        let (view, picked) = (cx.weak_entity(), self.model.clone());
        let folder_view = view.clone();
        let label = folders.iter().find(|(_, path)| *path == chosen).map(|(name, _)| name.clone()).unwrap_or_default();
        list.child(Textarea::new(&self.prompt)).child(
            h_flex()
                .flex_wrap()
                .gap_2()
                .child(
                    Button::new("fuel-folder")
                        .small()
                        .outline()
                        .label(label)
                        .dropdown_caret(true)
                        .tooltip(chosen.clone())
                        .dropdown_menu(move |mut menu: PopupMenu, _, _| {
                            for (name, path) in &folders {
                                let (view, to) = (folder_view.clone(), path.clone());
                                let item = PopupMenuItem::new(name.clone()).checked(*path == chosen);
                                menu = menu.item(item.on_click(move |_, _, cx| {
                                    view.update(cx, |this, cx| {
                                        this.folder = Some(to.clone());
                                        cx.notify();
                                    })
                                    .ok();
                                }));
                            }
                            menu
                        }),
                )
                .child(
                    Button::new("fuel-model")
                        .small()
                        .outline()
                        .label(model)
                        .dropdown_caret(true)
                        .tooltip("The model it starts with")
                        .dropdown_menu(move |menu: PopupMenu, _, _| {
                            let entry = |name: String, model: Option<ModelRef>| {
                                let view = view.clone();
                                PopupMenuItem::new(name).checked(model == picked).on_click(move |_, _, cx| {
                                    view.update(cx, |this, cx| {
                                        this.model = model.clone();
                                        cx.notify();
                                    })
                                    .ok();
                                })
                            };
                            let mut menu =
                                menu.scrollable(true).max_h(px(320.)).item(entry("Default model".into(), None));
                            for (name, model) in &names {
                                menu = menu.item(entry(name.clone(), Some(model.clone())));
                            }
                            menu
                        }),
                )
                .child(div().flex_1())
                .child(
                    Button::new("fuel-park")
                        .small()
                        .primary()
                        .icon(icon("hourglass"))
                        .label(format!("Start after {}", when(next.resets_at)))
                        .on_click(cx.listener(|this, _, window, cx| this.park(window, cx))),
                ),
        )
    }

    fn parked(&self, parked: &Parked, p: Palette, cx: &mut Context<Self>) -> Div {
        let id = parked.id;
        let starting = self.starting.is_some_and(|(starting, _)| starting == id);
        let stuck = self.stuck.get(&id);
        let (says, color): (SharedString, Hsla) = match (stuck, starting) {
            (Some(reason), _) => (reason.clone(), p.amber),
            (_, true) => ("Starting".into(), p.lime),
            _ => match self.step_of(parked, cx) {
                Launch::Wait => {
                    let left = stretch(parked.after - now());
                    (format!("Starts after {}, in {left}", when(parked.after)).into(), p.muted)
                }
                Launch::Read => ("Reading the meter before it starts".into(), p.lime),
                Launch::Held(percent) => {
                    let text = format!("Held: the meter still reads {percent:.0}%. Checked again every minute.");
                    (text.into(), p.amber)
                }
                Launch::Queue => ("Next in line".into(), p.lime),
                Launch::Go => ("Starting".into(), p.lime),
            },
        };
        let mut about = folder(&parked.directory);
        if let Some(model) = &parked.model {
            about.push_str(&format!(" · {}", model.id));
        }
        h_flex()
            .gap_3()
            .py_2()
            .border_t_1()
            .border_color(p.line)
            .child(icon("hourglass").text_color(color).with_size(px(15.)))
            .child(
                v_flex()
                    .flex_1()
                    .min_w_0()
                    .child(div().text_sm().truncate().child(parked.text.lines().next().unwrap_or_default().to_owned()))
                    .child(
                        h_flex()
                            .gap_2()
                            .text_xs()
                            .child(div().flex_none().text_color(color).child(says))
                            .child(div().text_color(p.faint).truncate().child(about)),
                    ),
            )
            .child(
                Button::new(SharedString::from(format!("fuel-now-{id}")))
                    .xsmall()
                    .ghost()
                    .label("Start now")
                    .disabled(starting)
                    .on_click(cx.listener(move |this, _, _, cx| this.launch_now(id, cx))),
            )
            .child(
                Button::new(SharedString::from(format!("fuel-unpark-{id}")))
                    .xsmall()
                    .ghost()
                    .icon(IconName::Close)
                    .tooltip("Take it off the list")
                    .disabled(starting)
                    .on_click(cx.listener(move |this, _, _, cx| this.unpark(id, cx))),
            )
    }

    fn checked(&self, cx: &App) -> String {
        if let Some(error) = &self.failed {
            return format!("The meter could not be read: {error}");
        }
        if self.reading {
            return "Reading the meter".into();
        }
        match (self.read_at, self.state.read(cx).demo.is_some()) {
            (_, true) => "Demo limits, real step costs".into(),
            (Some(at), _) => format!("Meter read {}", when(at)),
            _ => "No meter to read".into(),
        }
    }
}

impl Render for Fuel {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = Palette::of(cx);
        if self.moving(cx) {
            window.request_animation_frame();
        }
        let narrow = window.viewport_size().width < px(NARROW);
        let shown = self.shown();
        let demo = self.state.read(cx).demo.is_some();
        let title = h_flex()
            .flex_none()
            .h(px(48.))
            .px_4()
            .gap_2()
            .border_b_1()
            .border_color(p.line)
            .child(icon("fuel").text_color(p.muted).with_size(px(16.)))
            .child(div().flex_none().text_sm().font_semibold().child("Fuel gauge"))
            .child(
                div().flex_1().min_w_0().text_right().text_xs().text_color(p.muted).truncate().child(self.checked(cx)),
            )
            .child(
                Button::new("fuel-read")
                    .small()
                    .ghost()
                    .icon(icon("refresh-cw"))
                    .tooltip("Read the meter now")
                    .disabled(demo || self.reading)
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.read(true, cx);
                        cx.notify();
                    })),
            );
        let chart = shown.and_then(|tank| Some((tank, self.gauges.get(&tank)?)));
        let chart = chart.map(|(tank, gauge)| self.chart(tank, gauge, p, cx));
        let body = v_flex()
            .w_full()
            .max_w(px(1040.))
            .mx_auto()
            .p_4()
            .gap_4()
            .child(self.headline(shown, p, cx))
            .child(self.glasses(shown, p, cx))
            .children(chart)
            .child(self.agents(shown, narrow, p, cx))
            .child(self.parking(p, cx));
        v_flex()
            .size_full()
            .bg(Palette::sheer(p.bg, cx))
            .child(title)
            .child(div().id("fuel-body").flex_1().min_h_0().overflow_y_scroll().child(body))
    }
}
