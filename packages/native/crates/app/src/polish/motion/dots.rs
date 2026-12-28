//! A state dot changes colour and swells once when its state changes, and is still otherwise.

use std::cell::Cell;
use std::rc::Rc;
use std::time::Instant;

use banyan_scene::anim::{ease_out, progress};
use banyan_scene::motion::settle;
use gpui_kit::prelude::*;
use gpui_kit::{App, Div, ElementId, Hsla, Window, div, px};

use crate::paint::mix;
use crate::polish::Switch;
use crate::settings::Settings;

pub const SWITCH: Switch = Switch {
    id: "motion-dots",
    label: "Dots settle on a change",
    hint: "A state dot swells once when an agent starts, stops, waits or fails.",
};

const SECONDS: f32 = 0.22;

#[derive(Clone, Copy)]
struct Change<T> {
    from: T,
    to: T,
    since: Option<Instant>,
}

/// A round dot for a state. States of one colour count as the same.
pub fn dot<T: Copy + 'static>(
    id: impl Into<ElementId>,
    size: f32,
    state: T,
    color: impl Fn(T) -> Hsla,
    window: &mut Window,
    cx: &mut App,
) -> Div {
    let still = div().size(px(size)).flex_none().rounded_full().bg(color(state));
    if !SWITCH.on(cx) {
        return still;
    }
    let change =
        window.use_keyed_state(id, cx, |_, _| Rc::new(Cell::new(Change { from: state, to: state, since: None })));
    let change = change.read(cx).clone();
    let mut now = change.get();
    // Both colours come from today's palette, so another theme is not a change.
    if color(now.to) != color(state) {
        now = Change { from: now.to, to: state, since: Some(Instant::now()) };
    }
    now.to = state;
    let t = now.since.map_or(1.0, |since| progress(since.elapsed().as_secs_f32(), 0.0, SECONDS));
    if t >= 1.0 || !Settings::get(cx).effects.motion {
        now.since = None;
    }
    change.set(now);
    if now.since.is_none() {
        return still;
    }
    window.request_animation_frame();
    let grown = size * settle(t);
    let edge = px((size - grown) / 2.0);
    let tone = mix(color(now.from), color(state), ease_out(t));
    div()
        .size(px(size))
        .flex_none()
        .relative()
        .child(div().absolute().top(edge).left(edge).size(px(grown)).rounded_full().bg(tone))
}
