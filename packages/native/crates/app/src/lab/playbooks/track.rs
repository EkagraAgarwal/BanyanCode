//! The steps as a vertical track: a node a step, a gate for its checks, arrows for the ways back.
//!
//! The same track is the editor and the live view. Nodes and gates note where they were laid out,
//! and one canvas behind them draws the line, the gates and the arrows from those places.

use std::cell::RefCell;
use std::rc::Rc;

use banyan_client::lab::playbooks::run::{Node, Status};
use banyan_client::lab::playbooks::trace::{Outcome, Verdict};
use banyan_client::lab::playbooks::{Check, OnFail, Playbook};
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::{ActiveTheme, Sizable, StyledExt, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{
    AnyElement, Bounds, Context, HighlightStyle, Hsla, PathBuilder, Pixels, Point, StyledText, Window, canvas, div,
    point, px,
};

use super::edit::Place;
use super::{Playbooks, clock, icon, panel};
use crate::theme::Palette;

/// Room for the arrows, the line and the nodes.
const GUTTER: f32 = 78.0;
const NODE: f32 = 30.0;

/// Where the nodes and gates were laid out in this frame, by step.
#[derive(Clone, Default)]
pub(super) struct Marks(Rc<RefCell<Vec<[Option<Bounds<Pixels>>; 2]>>>);

impl Marks {
    fn note(&self, step: usize, slot: usize) -> impl IntoElement + use<> {
        let marks = self.0.clone();
        canvas(
            move |bounds, _, _| {
                let mut marks = marks.borrow_mut();
                if marks.len() <= step {
                    marks.resize(step + 1, [None; 2]);
                }
                marks[step][slot] = Some(bounds);
            },
            |_, _, _, _| {},
        )
        .absolute()
        .size_full()
    }
}

/// What the canvas needs to know about one step.
#[derive(Clone, Copy)]
struct Look {
    status: Status,
    gate: Gate,
    on_fail: OnFail,
    checked: bool,
    /// It came back at least once in this run.
    looped: bool,
}

#[derive(Clone, Copy, PartialEq)]
enum Gate {
    Shut,
    Open,
    Failed,
}

fn gate_of(node: Option<&Node>) -> Gate {
    let Some(node) = node else { return Gate::Shut };
    match node.status {
        Status::Passed | Status::Skipped => Gate::Open,
        _ if node.gates.iter().flatten().any(|verdict| verdict.outcome == Outcome::Fail) => Gate::Failed,
        _ => Gate::Shut,
    }
}

fn status_color(status: Status, p: Palette) -> Hsla {
    match status {
        Status::Waiting | Status::Skipped => p.line_strong,
        Status::Active => p.lime,
        Status::Passed => p.leaf,
        Status::Failed => p.coral,
    }
}

impl Playbooks {
    pub(super) fn track(&self, playbook: &Playbook, p: Palette, cx: &mut Context<Self>) -> AnyElement {
        let run = self.run.as_ref();
        let locked = run.is_some();
        self.marks.0.borrow_mut().clear();
        let looks: Vec<Look> = playbook
            .steps
            .iter()
            .enumerate()
            .map(|(ix, step)| {
                let node = run.and_then(|run| run.nodes.get(ix));
                Look {
                    status: node.map(|node| node.status).unwrap_or_default(),
                    gate: gate_of(node),
                    on_fail: step.on_fail,
                    checked: !step.checks.is_empty(),
                    looped: node.is_some_and(|node| node.tries > 1),
                }
            })
            .collect();
        let marks = self.marks.0.clone();
        let lines = canvas(|_, _, _| {}, move |_, _, window, _| paint(&marks.borrow(), &looks, p, window))
            .absolute()
            .size_full();
        let steps = (0..playbook.steps.len()).map(|ix| self.step(ix, playbook, p, cx));
        v_flex()
            .relative()
            .child(lines)
            .children(steps)
            .when(!locked, |track| {
                track.child(
                    h_flex().pl(px(GUTTER)).pt_1().child(
                        Button::new("add-step")
                            .ghost()
                            .small()
                            .icon(icon("plus"))
                            .label("Add a step")
                            .on_click(cx.listener(|this, _, window, cx| this.add_step(window, cx))),
                    ),
                )
            })
            .into_any_element()
    }

    fn step(&self, ix: usize, playbook: &Playbook, p: Palette, cx: &mut Context<Self>) -> AnyElement {
        let step = &playbook.steps[ix];
        let node = self.run.as_ref().and_then(|run| run.nodes.get(ix));
        let status = node.map(|node| node.status).unwrap_or_default();
        let color = status_color(status, p);
        let filled = matches!(status, Status::Active | Status::Passed | Status::Failed);
        let mark = match status {
            Status::Passed => icon("check").size(px(15.)).into_any_element(),
            Status::Failed => icon("x").size(px(15.)).into_any_element(),
            Status::Skipped => icon("skip-forward").size(px(13.)).into_any_element(),
            _ => div().text_sm().font_semibold().child((ix + 1).to_string()).into_any_element(),
        };
        let circle = div()
            .relative()
            .size(px(NODE))
            .flex()
            .items_center()
            .justify_center()
            .rounded_full()
            .border_2()
            .border_color(color)
            .bg(if filled { color } else { p.bg })
            .text_color(if filled { p.bg } else { p.text })
            .child(self.marks.note(ix, 0))
            .child(mark);
        let editing = self.editing.as_ref().filter(|editing| editing.place == Place::Step(ix));
        let card = match editing {
            Some(editing) => panel(p)
                .border_color(p.line_strong)
                .child(self.step_editor(ix, editing, playbook, p, cx))
                .into_any_element(),
            None => self.card(ix, playbook, node, p, cx),
        };
        v_flex()
            .child(h_flex().items_start().child(gutter().child(circle)).child(div().flex_1().min_w_0().child(card)))
            .child(if step.checks.is_empty() {
                div().h(px(18.)).into_any_element()
            } else {
                self.gate(ix, playbook, node, p, cx)
            })
            .into_any_element()
    }

    fn card(
        &self,
        ix: usize,
        playbook: &Playbook,
        node: Option<&Node>,
        p: Palette,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let step = &playbook.steps[ix];
        let locked = self.run.is_some();
        let active = node.is_some_and(|node| node.status == Status::Active);
        let title = if step.title.trim().is_empty() { format!("Step {}", ix + 1) } else { step.title.clone() };
        let facts = node.filter(|node| node.tries > 0).map(|node| {
            let tries = if node.tries > 1 { format!("{} tries, ", node.tries) } else { String::new() };
            format!("{tries}{}, ${:.2}", clock(node.elapsed), node.spent)
        });
        let prompt = step.prompt.split_whitespace().collect::<Vec<_>>().join(" ");
        let empty = prompt.is_empty();
        let (text, marks) = highlight(if empty { "No prompt yet" } else { &prompt }, p);
        panel(p)
            .id(("step", ix))
            .aria_label(title.clone())
            .py_3()
            .gap_1()
            .when(active, |card| card.border_color(p.lime))
            .when(!locked, |card| {
                card.cursor_pointer()
                    .hover(|card| card.border_color(p.line_strong).bg(p.lifted))
                    .on_click(cx.listener(move |this, _, window, cx| this.edit(Place::Step(ix), window, cx)))
            })
            .child(
                h_flex()
                    .gap_2()
                    .child(div().flex_1().min_w_0().truncate().text_sm().font_semibold().child(title))
                    .children(facts.map(|facts| div().flex_none().text_xs().text_color(p.muted).child(facts)))
                    .when(!locked, |row| row.child(icon("pencil").size(px(12.)).text_color(p.faint))),
            )
            .child(
                div().text_sm().text_color(p.muted).line_clamp(3).child(StyledText::new(text).with_highlights(marks)),
            )
            .into_any_element()
    }

    /// The checks beside the gate, and what happens when one fails.
    fn gate(
        &self,
        ix: usize,
        playbook: &Playbook,
        node: Option<&Node>,
        p: Palette,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let step = &playbook.steps[ix];
        let rows = step.checks.iter().enumerate().map(|(at, check)| {
            let verdict = node.and_then(|node| node.gates.get(at)).and_then(Option::as_ref);
            self.verdict(check, verdict, p, cx)
        });
        let otherwise = match step.on_fail {
            OnFail::Stop => "If not, the run stops".to_owned(),
            OnFail::Retry { times: 1 } => "If not, try once more with the reason".to_owned(),
            OnFail::Retry { times } => format!("If not, try again with the reason, up to {times} times"),
            OnFail::Goto { step } => format!("If not, back to step {}", step + 1),
        };
        h_flex()
            .items_center()
            .py_3()
            .child(gutter().child(div().relative().w(px(NODE)).h(px(26.)).child(self.marks.note(ix, 1))))
            .child(
                v_flex()
                    .flex_1()
                    .min_w_0()
                    .gap_1()
                    .pl_1()
                    .children(rows)
                    .child(div().text_xs().text_color(p.muted).child(otherwise)),
            )
            .into_any_element()
    }

    fn verdict(&self, check: &Check, verdict: Option<&Verdict>, p: Palette, cx: &mut Context<Self>) -> AnyElement {
        let (name, color) = match verdict.map(|verdict| verdict.outcome) {
            None => {
                (if matches!(check, Check::AskMe { .. }) { "circle-question-mark" } else { "circle-dashed" }, p.faint)
            }
            Some(Outcome::Pass) => ("circle-check", p.leaf),
            Some(Outcome::Fail) => ("circle-x", p.coral),
            Some(Outcome::Skipped) => ("circle-slash", p.faint),
            Some(Outcome::Unknown) => ("circle-alert", p.amber),
        };
        let says = match check {
            Check::AskMe { question } if question.trim().is_empty() => "Ask me before going on".to_owned(),
            Check::AskMe { question } => format!("Ask me: {question}"),
            _ => check.says(),
        };
        let bad = verdict.filter(|verdict| verdict.outcome != Outcome::Pass);
        let detail = bad.filter(|verdict| verdict.outcome == Outcome::Fail && !verdict.detail.is_empty());
        let last = detail.map(|verdict| {
            let lines: Vec<&str> = verdict.detail.lines().filter(|line| !line.trim().is_empty()).collect();
            lines[lines.len().saturating_sub(4)..].join("\n")
        });
        v_flex()
            .gap_1()
            .child(
                h_flex()
                    .gap_2()
                    .items_start()
                    .child(icon(name).size(px(15.)).mt(px(2.)).flex_none().text_color(color))
                    .child(div().flex_1().min_w_0().text_sm().child(says)),
            )
            .children(bad.map(|verdict| div().pl(px(23.)).text_xs().text_color(color).child(verdict.text.clone())))
            .children(last.map(|last| {
                div()
                    .ml(px(23.))
                    .px_2()
                    .py_1()
                    .rounded(px(6.))
                    .border_1()
                    .border_color(p.line)
                    .bg(p.bg)
                    .font_family(cx.theme().mono_font_family.clone())
                    .text_size(px(11.5))
                    .text_color(p.muted)
                    .overflow_hidden()
                    .child(last)
            }))
            .into_any_element()
    }
}

/// The nodes sit at the right end of the gutter, the arrows run to their left.
fn gutter() -> gpui_kit::Div {
    h_flex().w(px(GUTTER)).flex_none().justify_end().pr(px(20.))
}

/// The text with its `{{variables}}` in the colour of what is alive.
fn highlight(text: &str, p: Palette) -> (String, Vec<(std::ops::Range<usize>, HighlightStyle)>) {
    let mut marks = Vec::new();
    let mut from = 0;
    while let Some(open) = text[from..].find("{{").map(|at| from + at) {
        let Some(close) = text[open..].find("}}").map(|at| open + at + 2) else { break };
        marks.push((open..close, HighlightStyle { color: Some(p.lime), ..Default::default() }));
        from = close;
    }
    (text.to_owned(), marks)
}

fn stroke(points: &[Point<Pixels>], width: f32, color: Hsla, window: &mut Window) {
    let [first, rest @ ..] = points else { return };
    let mut path = PathBuilder::stroke(px(width));
    path.move_to(*first);
    rest.iter().for_each(|&to| path.line_to(to));
    if let Ok(path) = path.build() {
        window.paint_path(path, color);
    }
}

fn paint(marks: &[[Option<Bounds<Pixels>>; 2]], looks: &[Look], p: Palette, window: &mut Window) {
    for (ix, look) in looks.iter().enumerate() {
        let Some([Some(node), gate]) = marks.get(ix) else { continue };
        let x = node.center().x;
        let below = marks.get(ix + 1).and_then(|next| next[0]);
        let gone = matches!(look.status, Status::Passed | Status::Skipped);
        let line = if gone { p.leaf } else { p.line_strong };
        let Some(gate) = gate.filter(|_| look.checked) else {
            if let Some(next) = below {
                stroke(&[point(x, node.bottom()), point(x, next.top())], 2.0, line, window);
            }
            continue;
        };
        let y = gate.center().y;
        let reached = if look.gate == Gate::Failed { p.coral } else { line };
        stroke(&[point(x, node.bottom()), point(x, y - px(5.))], 2.0, reached, window);
        if let Some(next) = below {
            stroke(&[point(x, y + px(5.)), point(x, next.top())], 2.0, line, window);
        }
        paint_gate(point(x, y), look.gate, p, window);

        let (target, reach) = match look.on_fail {
            OnFail::Stop => continue,
            OnFail::Retry { .. } => (Some(*node), 18.0),
            OnFail::Goto { step } => (marks.get(step).and_then(|mark| mark[0]), 30.0),
        };
        let Some(target) = target else { continue };
        let color = if look.looped || look.gate == Gate::Failed { p.amber } else { p.faint };
        back(point(x - px(15.), y), target, reach, color, window);
    }
}

/// Two posts and a bar. The bar swings up when the checks pass.
fn paint_gate(at: Point<Pixels>, gate: Gate, p: Palette, window: &mut Window) {
    let color = match gate {
        Gate::Shut => p.muted,
        Gate::Open => p.leaf,
        Gate::Failed => p.coral,
    };
    let (left, right) = (at.x - px(12.), at.x + px(12.));
    for post in [left, right] {
        stroke(&[point(post, at.y - px(7.)), point(post, at.y + px(7.))], 3.0, color, window);
    }
    if gate == Gate::Open {
        stroke(&[point(at.x, at.y - px(6.)), point(at.x, at.y + px(6.))], 2.0, color, window);
        stroke(&[point(left, at.y + px(4.)), point(left + px(8.), at.y - px(9.))], 3.0, color, window);
        return;
    }
    stroke(&[point(left, at.y), point(right, at.y)], 4.0, color, window);
}

/// An arrow from a gate out to the left and up to the node it returns to.
fn back(from: Point<Pixels>, node: Bounds<Pixels>, reach: f32, color: Hsla, window: &mut Window) {
    let to = point(node.left() - px(3.), node.center().y);
    let far = node.left() - px(reach);
    let bend = px(10.);
    let mut path = PathBuilder::stroke(px(1.5));
    path.move_to(from);
    path.line_to(point(far + bend, from.y));
    path.curve_to(point(far, from.y - bend), point(far, from.y));
    path.line_to(point(far, to.y + bend));
    path.curve_to(point(far + bend, to.y), point(far, to.y));
    path.line_to(to);
    if let Ok(path) = path.build() {
        window.paint_path(path, color);
    }
    stroke(&[point(to.x - px(5.), to.y - px(4.)), to, point(to.x - px(5.), to.y + px(4.))], 1.5, color, window);
}
