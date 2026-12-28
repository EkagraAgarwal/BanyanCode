//! How the scoreboard looks.

use banyan_client::lab::scores::board::{Cell, Column, Pick, Row, minutes, money};
use banyan_client::lab::scores::{Facts, Verdict};
use banyan_scene::math::V2;
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::input::Input;
use gpui_kit::component::menu::{DropdownMenu, PopupMenuItem};
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::component::{Icon, Selectable, Sizable, StyledExt, h_flex, v_flex};
use gpui_kit::{AnyElement, Div, Hsla, Role, Stateful, canvas, div, px, relative};

use super::*;
use crate::paint::{Shapes, mix};
use crate::theme::Palette;

/// More columns than this are too narrow to compare. The rest is counted below the grid.
const COLUMNS: usize = 8;
const CELL: f32 = 116.0;
const GAP: f32 = 8.0;
const PICKS: usize = 3;
const SESSIONS: usize = 12;

fn icon(name: &str) -> Icon {
    Icon::empty().path(format!("icons/{name}.svg"))
}

fn percent(share: f64) -> String {
    format!("{:.0}%", share * 100.0)
}

fn sessions(count: usize) -> String {
    if count == 1 { "1 session".into() } else { format!("{count} sessions") }
}

fn ago(ended: Millis, now: Millis) -> String {
    let hours = ((now - ended) / 3_600_000.0).max(0.0) as u64;
    match hours {
        0 => "just now".into(),
        1..24 => format!("{hours}h ago"),
        _ => format!("{}d ago", hours / 24),
    }
}

fn shade(odds: f64, p: Palette) -> Hsla {
    match odds {
        0.65.. => p.leaf,
        0.4.. => p.amber,
        _ => p.coral,
    }
}

fn tell(verdict: Verdict, p: Palette) -> Hsla {
    match verdict {
        Verdict::Good => p.leaf,
        Verdict::Unclear => p.amber,
        Verdict::Bad => p.coral,
    }
}

/// Solid up to where the odds surely reach, light up to where they may reach, a mark at the estimate.
fn gauge(odds: f64, band: (f64, f64), p: Palette) -> Div {
    let color = shade(odds, p);
    let part = |from: f64, to: f64| {
        div().absolute().top_0().h_full().left(relative(from as f32)).w(relative((to - from) as f32))
    };
    div()
        .relative()
        .w_full()
        .h(px(8.))
        .rounded(px(2.))
        .bg(p.lifted)
        .child(part(0.0, band.0).rounded_l(px(2.)).bg(color))
        .child(part(band.0, band.1).bg(mix(p.raised, color, 0.38)))
        .child(div().absolute().top(px(-2.)).h(px(12.)).w(px(2.)).left(relative(odds as f32)).bg(p.text))
}

/// The running average of how sessions went, oldest to newest.
fn curve(column: &Column, p: Palette) -> impl IntoElement + use<> {
    let points: Vec<f32> = column.form.points.iter().map(|point| point.1).collect();
    let color = if column.form.slipping.is_some() { p.coral } else { p.muted };
    canvas(
        |_, _, _| {},
        move |bounds, _, window, _| {
            let (width, height) = (f32::from(bounds.size.width), f32::from(bounds.size.height));
            let step = width / (points.len().max(2) - 1) as f32;
            let at = |ix: usize| V2 { x: ix as f32 * step, y: (height - 2.0) * (1.0 - points[ix]) + 1.0 };
            let mut shapes = Shapes::new(bounds.origin, p);
            for ix in 1..points.len() {
                shapes.line(at(ix - 1), at(ix), 1.5, color);
            }
            shapes.paint(window);
        },
    )
    .w_full()
    .h(px(18.))
}

fn chip(text: impl Into<SharedString>, color: Hsla, p: Palette) -> Div {
    div()
        .flex_none()
        .px(px(5.))
        .rounded(px(4.))
        .border_1()
        .border_color(mix(p.raised, color, 0.6))
        .text_size(px(10.))
        .line_height(px(15.))
        .text_color(color)
        .child(text.into())
}

fn card(p: Palette, cx: &App) -> Div {
    v_flex().w_full().rounded(px(10.)).border_1().border_color(p.line).bg(Palette::sheer(p.raised, cx))
}

fn hint(element: Stateful<Div>, text: impl Into<SharedString>) -> Stateful<Div> {
    let text = text.into();
    element.tooltip(move |window, cx| Tooltip::new(text.clone()).build(window, cx))
}

impl Scores {
    fn title(&self, p: Palette, cx: &mut Context<Self>) -> impl IntoElement {
        let count = self.shown.board.facts.len();
        let about = match count {
            0 => "Learned from your own finished sessions".to_owned(),
            count => format!(
                "Learned from {} of yours, not from public tests",
                sessions(count).replace("sessions", "finished sessions")
            ),
        };
        let lenses = Lens::ALL.map(|lens| {
            let on = lens == self.lens;
            hint(
                div()
                    .id(lens.name())
                    .role(Role::Tab)
                    .aria_label(lens.name())
                    .aria_selected(on)
                    .tab_index(0)
                    .px_3()
                    .h(px(26.))
                    .flex()
                    .flex_none()
                    .items_center()
                    .rounded(px(6.))
                    .border_1()
                    .border_color(gpui_kit::transparent_black())
                    .focus_visible(|tab| tab.border_color(p.lime))
                    .text_sm()
                    .cursor_pointer()
                    .text_color(if on { p.text } else { p.muted })
                    .when(on, |tab| tab.bg(p.bg))
                    .hover(|tab| tab.text_color(p.text))
                    .child(lens.name())
                    .on_click(cx.listener(move |this, _, _, cx| this.look(lens, cx))),
                lens.about(),
            )
        });
        h_flex()
            .flex_none()
            .flex_wrap()
            .justify_between()
            .gap_3()
            .px_5()
            .py_3()
            .border_b_1()
            .border_color(p.line)
            .child(
                v_flex()
                    .min_w_0()
                    .child(div().text_base().font_semibold().child(FEATURE.name))
                    .child(div().text_sm().text_color(p.muted).child(about)),
            )
            .child(
                h_flex()
                    .flex_none()
                    .p(px(3.))
                    .gap(px(2.))
                    .rounded(px(9.))
                    .bg(p.lifted)
                    .border_1()
                    .border_color(p.line_strong)
                    .children(lenses),
            )
    }

    fn progress(&self, p: Palette, cx: &mut Context<Self>) -> Option<AnyElement> {
        let (read, all) = self.round;
        if !self.queue.is_empty() || !self.reading.is_empty() {
            let share = read as f32 / all.max(1) as f32;
            return Some(
                h_flex()
                    .gap_3()
                    .text_sm()
                    .text_color(p.muted)
                    .child(div().flex_none().child(format!("Reading your sessions, {read} of {all}")))
                    .child(
                        div()
                            .flex_1()
                            .h(px(4.))
                            .rounded_full()
                            .bg(p.lifted)
                            .child(div().h_full().w(relative(share)).rounded_full().bg(p.lime)),
                    )
                    .into_any_element(),
            );
        }
        (!self.failed.is_empty()).then(|| {
            h_flex()
                .gap_3()
                .text_sm()
                .text_color(p.muted)
                .child(format!("{} could not be read.", sessions(self.failed.len())))
                .child(
                    Button::new("scores-retry")
                        .xsmall()
                        .label("Try again")
                        .on_click(cx.listener(|this, _, _, cx| this.retry(cx))),
                )
                .into_any_element()
        })
    }

    fn adviser(&self, p: Palette, cx: &mut Context<Self>) -> impl IntoElement {
        let answer = self.suggestion.as_ref().map(|answer| {
            let picks = answer.picks.iter().take(PICKS).enumerate().map(|(ix, pick)| self.pick(ix, pick, p, cx));
            v_flex()
                .gap_1()
                .child(
                    h_flex()
                        .flex_wrap()
                        .gap_2()
                        .pb_1()
                        .text_sm()
                        .child(div().text_color(p.muted).child("Reads as"))
                        .child(chip(answer.kind.name(), p.text, p))
                        .child(div().text_xs().text_color(p.muted).child(answer.why.clone())),
                )
                .children(picks)
        });
        card(p, cx)
            .p_3()
            .gap_3()
            .child(Input::new(&self.task).cleanable(true).prefix(icon("wand-sparkles").small().text_color(p.muted)))
            .children(answer)
    }

    fn use_button(&self, id: impl Into<gpui_kit::ElementId>, model: &ModelRef, cx: &mut Context<Self>) -> Button {
        let chosen = self.chosen(&model.id, cx);
        let model = model.clone();
        Button::new(id)
            .small()
            .when(chosen, |button| button.ghost().icon(icon("check")))
            .label(if chosen { "Next session" } else { "Use next" })
            .tooltip(if chosen {
                "Your next new session uses this model"
            } else {
                "Use this model for your next new session"
            })
            .on_click(cx.listener(move |this, _, _, cx| this.choose(model.clone(), cx)))
    }

    fn pick(&self, ix: usize, pick: &Pick, p: Palette, cx: &mut Context<Self>) -> AnyElement {
        let cost = format!("{} to {}", money(pick.cost.0), money(pick.cost.1));
        let cost = if money(pick.cost.0) == money(pick.cost.1) { money(pick.cost.0) } else { cost };
        h_flex()
            .gap_3()
            .py_2()
            .border_t_1()
            .border_color(p.line)
            .child(div().w(px(14.)).flex_none().text_sm().text_color(p.muted).child((ix + 1).to_string()))
            .child(
                v_flex()
                    .flex_1()
                    .min_w_0()
                    .child(div().text_sm().font_medium().truncate().child(pick.model.id.clone()))
                    .child(div().text_xs().text_color(p.muted).truncate().child(pick.reason.clone())),
            )
            .child(
                v_flex()
                    .w(px(96.))
                    .flex_none()
                    .gap(px(5.))
                    .child(div().text_xs().child(format!("{} odds", percent(pick.odds))))
                    .child(gauge(pick.odds, pick.band, p)),
            )
            .child(
                v_flex()
                    .w(px(108.))
                    .flex_none()
                    .child(div().text_xs().child(cost))
                    .child(div().text_xs().text_color(p.muted).child(format!("about {}", minutes(pick.minutes)))),
            )
            .child(self.use_button(("scores-pick", ix), &pick.model, cx))
            .into_any_element()
    }

    fn idea(&self, p: Palette, cx: &mut Context<Self>) -> Option<AnyElement> {
        let ideas = &self.shown.ideas;
        let idea = ideas.get(self.idea % ideas.len().max(1))?;
        Some(
            h_flex()
                .gap_3()
                .px_3()
                .py_2()
                .rounded(px(10.))
                .border_1()
                .border_color(p.line)
                .child(icon("flask-conical").small().text_color(p.sky))
                .child(
                    v_flex()
                        .flex_1()
                        .min_w_0()
                        .child(div().text_xs().text_color(p.muted).child("Worth a try"))
                        .child(div().text_sm().child(idea.text.clone())),
                )
                .when(ideas.len() > 1, |row| {
                    row.child(Button::new("scores-idea-next").ghost().small().label("Another").on_click(cx.listener(
                        |this, _, _, cx| {
                            this.idea += 1;
                            cx.notify();
                        },
                    )))
                })
                .child(self.use_button("scores-idea", &idea.model, cx))
                .into_any_element(),
        )
    }

    fn heads(&self, columns: &[Column], p: Palette) -> impl IntoElement + use<> {
        let heads = columns.iter().enumerate().map(|(ix, column)| {
            let form = column
                .form
                .slipping
                .clone()
                .unwrap_or_else(|| "How its sessions went over time, newest on the right.".into());
            let about = format!("{} ({}). {form}", column.model.id, column.model.provider);
            hint(
                v_flex()
                    .id(("scores-head", ix))
                    .flex_1()
                    .w(px(CELL))
                    .min_w(px(CELL))
                    .px(px(9.))
                    .gap_1()
                    .child(div().text_xs().font_medium().truncate().child(column.model.id.clone()))
                    .child(curve(column, p))
                    .child(match &column.form.slipping {
                        Some(_) => div().text_xs().text_color(p.coral).child("Slipping"),
                        None => div().text_xs().text_color(p.muted).child(sessions(column.sessions)),
                    }),
                about,
            )
        });
        h_flex().items_start().gap(px(GAP)).children(heads.collect::<Vec<_>>())
    }

    fn cell(&self, kind: Kind, cell: &Cell, best: Option<bool>, p: Palette, cx: &mut Context<Self>) -> AnyElement {
        let model = self.shown.board.columns[cell.model].model.id.clone();
        let open = self.open.as_ref().is_some_and(|(row, column)| *row == kind && *column == model);
        let cost = cell.cost.map(money);
        let time = cell.minutes.map(minutes);
        let odds = percent(cell.odds);
        let (big, small) = match self.lens {
            Lens::Odds => (Some(odds), [cost.clone(), time.clone()]),
            Lens::Value => (cost.clone(), [Some(odds), time.clone()]),
            Lens::Speed => (time.clone(), [Some(odds), cost.clone()]),
        };
        let small = small.into_iter().flatten().collect::<Vec<_>>().join(" · ");
        let about = format!(
            "{model}: {} went well, {} badly. Odds {} to {}. Per finished task {}, {}. Click for the sessions.",
            cell.good,
            cell.bad,
            percent(cell.band.0),
            percent(cell.band.1),
            cost.unwrap_or_else(|| "no cost yet".into()),
            time.unwrap_or_else(|| "no time yet".into()),
        );
        let label = format!("{}, {model}", kind.name());
        let edge = if open {
            p.text
        } else if best == Some(true) {
            p.lime
        } else {
            p.line
        };
        hint(
            v_flex()
                .id(SharedString::from(format!("scores-{kind:?}-{model}")))
                .role(Role::Button)
                .aria_label(label)
                .aria_expanded(open)
                .tab_index(0)
                .flex_1()
                .w(px(CELL))
                .min_w(px(CELL))
                .p(px(8.))
                .gap(px(6.))
                .rounded(px(8.))
                .border_1()
                .border_color(edge)
                .bg(if open { p.lifted } else { Palette::sheer(p.raised, cx) })
                .cursor_pointer()
                .hover(|cell| cell.bg(p.lifted))
                .focus_visible(|cell| cell.border_color(p.text))
                .child(
                    h_flex()
                        .h(px(20.))
                        .justify_between()
                        .gap_1()
                        .child(match big {
                            Some(big) => div().text_base().font_semibold().child(big),
                            None => div().text_xs().text_color(p.muted).child("None finished"),
                        })
                        .children(best.map(
                            |sure| {
                                if sure { chip("Best", p.lime, p) } else { chip("Ahead", p.muted, p) }
                            },
                        )),
                )
                .child(gauge(cell.odds, cell.band, p))
                .child(
                    v_flex()
                        .text_xs()
                        .text_color(p.muted)
                        .child(div().truncate().child(small))
                        .child(div().truncate().child(sessions(cell.count()))),
                )
                .on_click(cx.listener(move |this, _, _, cx| this.toggle(kind, model.clone(), cx))),
            about,
        )
        .into_any_element()
    }

    fn row(&self, ix: usize, row: &Row, p: Palette, cx: &mut Context<Self>) -> AnyElement {
        let lens = Lens::ALL.iter().position(|lens| *lens == self.lens).unwrap_or_default();
        let said = self.shown.rows.get(ix).map(|said| said[lens].clone()).unwrap_or_default();
        let cells = row.cells.iter().take(COLUMNS).map(|cell| match cell {
            Some(cell) => {
                let best = said.best.filter(|(column, _)| *column == cell.model).map(|(_, sure)| sure);
                self.cell(row.kind, cell, best, p, cx)
            }
            None => div()
                .flex_1()
                .w(px(CELL))
                .min_w(px(CELL))
                .flex()
                .items_center()
                .justify_center()
                .rounded(px(8.))
                .border_1()
                .border_dashed()
                .border_color(p.line)
                .text_xs()
                .text_color(p.faint)
                .child("Not tried")
                .into_any_element(),
        });
        let cells = cells.collect::<Vec<_>>();
        let open = self.open.as_ref().filter(|open| open.0 == row.kind);
        let open = open.and_then(|(_, model)| Some((model, self.shown.board.cell(row.kind, model)?)));
        v_flex()
            .gap_2()
            .child(
                h_flex()
                    .items_baseline()
                    .gap_3()
                    .child(div().flex_none().text_sm().font_semibold().child(row.kind.name()))
                    .child(div().flex_1().min_w_0().text_sm().text_color(p.muted).child(said.line)),
            )
            .child(h_flex().items_stretch().gap(px(GAP)).children(cells))
            .children(open.map(|(model, cell)| self.behind(model, cell, p, cx)))
            .into_any_element()
    }

    /// The sessions behind a cell, with why each one counted as it did.
    fn behind(&self, model: &str, cell: &Cell, p: Palette, cx: &mut Context<Self>) -> impl IntoElement {
        let board = &self.shown.board;
        let known = cell.sessions.iter().filter_map(|session| board.facts.get(session));
        let rows = known.take(SESSIONS).map(|facts| self.session(facts, p, cx)).collect::<Vec<_>>();
        let more = cell.sessions.len().saturating_sub(SESSIONS);
        card(p, cx)
            .px_3()
            .child(
                h_flex()
                    .py_2()
                    .justify_between()
                    .text_xs()
                    .text_color(p.muted)
                    .child(format!(
                        "{} with {model}. Correct a verdict or a kind and the board follows.",
                        sessions(cell.count())
                    ))
                    .child(Button::new("scores-close").ghost().xsmall().icon(icon("x")).tooltip("Close").on_click(
                        cx.listener(|this, _, _, cx| {
                            this.open = None;
                            cx.notify();
                        }),
                    )),
            )
            .children(rows)
            .when(more > 0, |list| {
                list.child(
                    div().py_2().text_xs().text_color(p.muted).child(format!("{more} older ones are not listed.")),
                )
            })
    }

    fn session(&self, facts: &Facts, p: Palette, cx: &mut Context<Self>) -> AnyElement {
        let id: SharedString = facts.session.clone().into();
        let verdict = Verdict::of(facts.odds);
        let said = self.book.corrections.get(&facts.session).copied().unwrap_or_default();
        let button = |name: &str| Button::new(SharedString::from(format!("{id}:{name}"))).xsmall();
        let judge = |good: bool, name: &str, picture: &str| {
            let session = facts.session.clone();
            let on = said.good == Some(good);
            button(name)
                .ghost()
                .icon(icon(picture))
                .selected(on)
                .tooltip(if on {
                    "Take your verdict back"
                } else if good {
                    "It went well"
                } else {
                    "It went badly"
                })
                .accessibility_label(if good { "It went well" } else { "It went badly" })
                .on_click(cx.listener(move |this, _, _, cx| this.judge(&session, good, cx)))
        };
        let reasons = facts.reasons.iter().map(|reason| {
            h_flex()
                .items_start()
                .gap_2()
                .child(
                    div()
                        .flex_none()
                        .w(px(10.))
                        .text_color(if reason.good { p.leaf } else { p.coral })
                        .child(if reason.good { "+" } else { "-" }),
                )
                .child(div().flex_1().min_w_0().child(reason.text.clone()))
        });
        let (view, session, kind) = (cx.weak_entity(), facts.session.clone(), facts.kind);
        let kinds = button("kind")
            .label(kind.name())
            .dropdown_caret(true)
            .tooltip("Change the kind of task")
            .dropdown_menu(move |menu, _, _| {
                Kind::ALL.into_iter().fold(menu, |menu, choice| {
                    let (view, session) = (view.clone(), session.clone());
                    menu.item(PopupMenuItem::new(choice.name()).checked(choice == kind).on_click(move |_, _, cx| {
                        view.update(cx, |this, cx| this.sort(&session, choice, cx)).ok();
                    }))
                })
            });
        let known = self.state.read(cx).store.session(&facts.session).map(|session| session.info.id.clone());
        let open = match known {
            Some(id) => button("open")
                .ghost()
                .label("Open")
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.state.update(cx, |state, cx| state.open(id.clone(), cx));
                }))
                .into_any_element(),
            None if self.demo => div().text_xs().text_color(p.faint).child("Made up").into_any_element(),
            None => div().into_any_element(),
        };
        let mut detail = vec![ago(facts.ended, now()), money(facts.cost), minutes(facts.minutes)];
        if facts.helpers > 0 {
            detail.push(format!("with {} helpers", facts.helpers));
        }
        if facts.models.len() > 1 {
            detail.push(format!("{} models", facts.models.len()));
        }
        if facts.partial {
            detail.push("only the last part was read".into());
        }
        h_flex()
            .items_start()
            .gap_3()
            .py(px(10.))
            .border_t_1()
            .border_color(p.line)
            .child(div().w(px(52.)).flex_none().child(chip(verdict.name(), tell(verdict, p), p).w_full().text_center()))
            .child(
                v_flex()
                    .flex_1()
                    .min_w_0()
                    .gap_1()
                    .child(div().text_sm().truncate().child(facts.title.clone()))
                    .child(div().text_xs().text_color(p.muted).child(detail.join(" · ")))
                    .child(v_flex().text_xs().children(reasons))
                    .child(div().text_xs().text_color(p.muted).child(format!("{}: {}", kind.name(), facts.kind_why))),
            )
            .child(
                v_flex()
                    .flex_none()
                    .items_end()
                    .gap_1()
                    .child(
                        h_flex()
                            .gap_1()
                            .child(judge(true, "good", "thumbs-up"))
                            .child(judge(false, "bad", "thumbs-down"))
                            .child(open),
                    )
                    .child(kinds),
            )
            .into_any_element()
    }

    fn grid(&self, p: Palette, cx: &mut Context<Self>) -> AnyElement {
        let board = &self.shown.board;
        let columns = &board.columns[..board.columns.len().min(COLUMNS)];
        let width = columns.len() as f32 * (CELL + GAP) - GAP;
        let rows = board.rows.iter().enumerate().map(|(ix, row)| self.row(ix, row, p, cx)).collect::<Vec<_>>();
        div()
            .id("scores-grid")
            .w_full()
            .overflow_x_scroll()
            .restrict_scroll_to_axis()
            .child(v_flex().w_full().min_w(px(width)).gap_5().child(self.heads(columns, p)).children(rows))
            .into_any_element()
    }

    fn legend(&self, p: Palette) -> impl IntoElement + use<> {
        let board = &self.shown.board;
        let missing = board.missing();
        let hidden = board.columns.len().saturating_sub(COLUMNS);
        let mut lines = vec![
            "The solid bar is what the odds surely reach, the light part is how far they may go, and the mark is the estimate. Few sessions give a long light part. Cost and time are per finished task, with failed tries included."
                .to_owned(),
        ];
        if !missing.is_empty() {
            let names = missing.iter().map(|kind| kind.name().to_lowercase()).collect::<Vec<_>>().join(", ");
            lines.push(format!("No finished sessions yet: {names}."));
        }
        if hidden > 0 {
            lines.push(format!("Not shown: {hidden} more models you used less."));
        }
        if self.demo {
            lines.push("This is the demo, so most of these sessions are made up.".into());
        }
        v_flex().gap_1().text_xs().text_color(p.muted).children(lines)
    }

    fn empty(&self, past: bool, p: Palette) -> impl IntoElement + use<> {
        let text = if !self.ready || !self.queue.is_empty() || !self.reading.is_empty() {
            "Your finished sessions are being read. The board fills up as they come in."
        } else if past {
            "No session had finished at the moment you are looking at."
        } else {
            "No finished sessions yet. Let an agent finish a task and its result shows up here."
        };
        v_flex()
            .w_full()
            .py_8()
            .gap_3()
            .items_center()
            .child(icon("trophy").large().text_color(p.faint))
            .child(div().max_w(px(380.)).text_center().text_sm().text_color(p.muted).child(text))
    }
}

impl Render for Scores {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = Palette::of(cx);
        self.seen(cx);
        let empty = self.shown.board.rows.is_empty();
        let past = !self.state.read(cx).is_live();
        let title = self.title(p, cx).into_any_element();
        let body = v_flex()
            .p_5()
            .gap_4()
            .children(self.progress(p, cx))
            .when(!empty, |body| {
                body.child(self.adviser(p, cx))
                    .children(self.idea(p, cx))
                    .child(div().pt_1().child(self.grid(p, cx)))
                    .child(self.legend(p))
            })
            .when(empty, |body| body.child(self.empty(past, p)));
        v_flex()
            .size_full()
            .min_w_0()
            .child(title)
            .child(div().id("scores-body").flex_1().min_h_0().w_full().overflow_y_scroll().child(body))
    }
}
