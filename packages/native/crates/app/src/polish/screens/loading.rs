//! Quiet shapes where sessions and messages are about to appear.

use std::time::Duration;

use gpui_kit::component::v_flex;
use gpui_kit::prelude::*;
use gpui_kit::{
    Animation, AnimationExt, AnyElement, App, Context, Div, ElementId, Entity, Hsla, SharedString, Task, Window, div,
    ease_in_out, px, relative, rems,
};

use crate::polish::Switch;
use crate::settings::Settings;
use crate::state::{AppState, Connection, Load};
use crate::theme::Palette;

pub const SWITCH: Switch = Switch {
    id: "loading-shapes",
    label: "Show shapes while things load",
    hint: "The session list and chat keep their outline until their content is here.",
};

/// Anything quicker than this is swapped in without a placeholder flashing by.
const PATIENCE: Duration = Duration::from_millis(200);
/// After this the shapes stop moving and say that it takes long.
const LONG: Duration = Duration::from_secs(8);

/// The switcher, the new session button and the search field above the rows.
const LIST_TOP: f32 = 6.5;
const HEADER: f32 = 28.0;
const ROW: f32 = 50.0;
/// The bar with the way back above a subagent's messages.
const AGENT_BAR: f32 = 44.0;
const MEASURE: f32 = 760.0;

#[derive(Clone, Copy, Default, PartialEq)]
enum Phase {
    #[default]
    Fresh,
    Shown,
    Long,
}

struct Wait {
    phase: Phase,
    _clock: Task<()>,
}

impl Wait {
    fn new(cx: &mut Context<Self>) -> Self {
        let clock = cx.spawn(async move |this, cx| {
            for (delay, phase) in [(PATIENCE, Phase::Shown), (LONG, Phase::Long)] {
                cx.background_executor().timer(delay).await;
                let told = this.update(cx, |this, cx| {
                    this.phase = phase;
                    cx.notify();
                });
                if told.is_err() {
                    return;
                }
            }
        });
        Self { phase: Phase::Fresh, _clock: clock }
    }

    /// The state goes away with the element, so the next wait starts from zero.
    fn phase(id: impl Into<ElementId>, window: &mut Window, cx: &mut App) -> Phase {
        window.use_keyed_state(id, cx, |_, cx| Self::new(cx)).read(cx).phase
    }
}

pub fn sessions(state: &Entity<AppState>, window: &mut Window, cx: &mut App) -> Option<AnyElement> {
    if !SWITCH.on(cx) || state.read(cx).list_load() != Load::Waiting {
        return None;
    }
    let p = Palette::of(cx);
    let settings = Settings::get(cx);
    let row = settings.density.row(ROW);
    // Not connected is not loading: say so instead of promising rows.
    let rows = match state.read(cx).connection {
        Connection::Starting(_) | Connection::Live => {
            let phase = Wait::phase("wait-sessions", window, cx);
            let rows = [(62, 48), (78, 56), (45, 40), (70, 52), (55, 60), (82, 44), (50, 50)];
            let shapes = v_flex()
                .px_1()
                .child(div().h(px(HEADER)).px_3().pb_1().flex().items_end().child(line(0.22, p.lifted).text_xs()))
                .children(rows.into_iter().map(|(title, detail)| {
                    div().h(px(row)).px_2().flex().items_center().gap_2().child(dot(p)).child(
                        v_flex()
                            .flex_1()
                            .child(line(title as f32 / 100.0, p.line).text_sm())
                            .child(line(detail as f32 / 100.0, p.lifted).text_xs()),
                    )
                }));
            settle(shapes, phase, "The service is slow to answer.", p, cx)
        }
        _ => div()
            .px_3()
            .text_sm()
            .text_color(p.faint)
            .child("Your sessions show here once BanyanCode is connected.")
            .into_any_element(),
    };
    Some(
        div()
            .absolute()
            .top(rems(LIST_TOP))
            .left_0()
            .right_0()
            .bottom_0()
            .overflow_hidden()
            .bg(p.raised)
            .child(rows)
            .into_any_element(),
    )
}

pub fn chat(state: &Entity<AppState>, window: &mut Window, cx: &mut App) -> Option<AnyElement> {
    let known = state.read(cx);
    if !SWITCH.on(cx) || known.chat_load() != Load::Waiting || known.playhead.is_some() {
        return None;
    }
    let id = known.shown()?.clone();
    let top = if known.focus.is_some() { AGENT_BAR } else { 0.0 };
    let p = Palette::of(cx);
    let phase = Wait::phase(SharedString::from(format!("wait-{id}")), window, cx);
    let step = |width: f32| {
        div().h(px(24.)).px_1().flex().items_center().gap_2().child(dot(p)).child(line(width, p.lifted).text_sm())
    };
    let shapes = v_flex()
        .mx_auto()
        .w_full()
        .max_w(px(MEASURE + 32.0))
        .px_4()
        .gap(px(10.))
        .child(
            v_flex().pt_2().items_end().child(
                v_flex()
                    .w(relative(0.7))
                    .px_3()
                    .py_2()
                    .rounded(px(12.))
                    .bg(p.lifted)
                    .child(line(1.0, p.line_strong))
                    .child(line(0.55, p.line_strong)),
            ),
        )
        .child(v_flex().children([0.94, 0.88, 0.4].map(|width| line(width, p.line))))
        .child(v_flex().children([0.42, 0.56, 0.36].map(step)))
        .child(v_flex().children([0.9, 0.62].map(|width| line(width, p.line))));
    Some(
        div()
            .absolute()
            .top(px(top))
            .left_0()
            .right_0()
            // Covers the word in the middle of the messages and ends above the input, which stays usable.
            .h(relative(0.62))
            .overflow_hidden()
            .bg(p.bg)
            .child(settle(shapes, phase, "Still loading. The service is slow to answer.", p, cx))
            .into_any_element(),
    )
}

/// Nothing at first, then the shapes breathing, then still shapes and a word about the wait.
fn settle(shapes: Div, phase: Phase, long: &'static str, p: Palette, cx: &App) -> AnyElement {
    match phase {
        Phase::Fresh => div().into_any_element(),
        Phase::Shown if Settings::get(cx).effects.motion => shapes
            .with_animation(
                "breathe",
                Animation::new(Duration::from_millis(1800)).repeat().with_max_fps(24.0),
                |shapes, delta| {
                    let away = 1.0 - (delta * 2.0 - 1.0).abs();
                    shapes.opacity(1.0 - 0.45 * ease_in_out(away))
                },
            )
            .into_any_element(),
        Phase::Shown => shapes.into_any_element(),
        Phase::Long => shapes.child(div().px_3().pt_2().text_sm().text_color(p.faint).child(long)).into_any_element(),
    }
}

/// A bar as wide as a line of text and exactly as tall, so the words take its place without a jump.
fn line(width: f32, color: Hsla) -> Div {
    div().relative().w_full().child("\u{a0}").child(
        div()
            .absolute()
            .inset_0()
            .flex()
            .items_center()
            .child(div().w(relative(width)).h(px(8.)).rounded(px(4.)).bg(color)),
    )
}

fn dot(p: Palette) -> Div {
    div().size(px(7.)).flex_none().rounded_full().bg(p.line_strong)
}
