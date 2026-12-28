//! The tab highlight slides to the new tab, and the new view comes in from that side.

use std::cell::Cell;
use std::rc::Rc;

use banyan_scene::anim::{ease_out, progress};
use banyan_scene::motion;
use gpui_kit::prelude::*;
use gpui_kit::{App, Div, Window, div, px};
use std::time::Instant;

use super::toward;
use crate::polish::Switch;
use crate::settings::Settings;
use crate::theme::Palette;

pub const SWITCH: Switch = Switch {
    id: "motion-stage",
    label: "Views slide with their tab",
    hint: "The highlight slides to the tab you pick, and its view comes in from the same side.",
};

const SECONDS: f32 = 0.18;
const REACH: f32 = 14.0;

/// The left edge and width of the active tab, measured from the first tab.
type Place = Rc<Cell<Option<(f32, f32)>>>;

/// Puts a sliding highlight behind the tabs. True while it moves: the active tab then leaves out its own.
pub fn strip(
    active: usize,
    count: usize,
    window: &mut Window,
    cx: &mut App,
) -> (bool, impl FnOnce(Div, Palette) -> Div + use<>) {
    let places = SWITCH.on(cx).then(|| {
        window
            .use_keyed_state("motion-tabs", cx, |_, _| (0..count).map(|_| Place::default()).collect::<Vec<_>>())
            .read(cx)
            .clone()
    });
    let place = places.as_ref().and_then(|places| places.get(active)?.get());
    let highlight = place.and_then(|(left, width)| {
        let from = window.use_keyed_state("motion-tab-left", cx, |_, _| Rc::new(Cell::new(left))).read(cx).clone();
        let (left_seconds, right_seconds) = motion::edges(from.replace(left), left, SECONDS);
        let (start, starting) = toward("motion-tab-start", left, left_seconds, window, cx);
        let (end, ending) = toward("motion-tab-end", left + width, right_seconds, window, cx);
        (starting || ending).then_some((start, end))
    });
    let paint = move |strip: Div, p: Palette| {
        let Some(places) = places else { return strip };
        let Some((start, end)) = highlight else {
            return strip.on_children_prepainted(move |tabs, _, _| {
                let Some(first) = tabs.first() else { return };
                for (place, tab) in places.iter().zip(&tabs) {
                    place.set(Some((f32::from(tab.origin.x - first.origin.x), f32::from(tab.size.width))));
                }
            });
        };
        // The strip keeps 3 pixels around its tabs.
        let highlight = div().absolute().top(px(3.)).bottom(px(3.)).left(px(3. + start)).w(px((end - start).max(0.0)));
        strip.relative().child(highlight.rounded(px(7.)).bg(p.bg))
    };
    (highlight.is_some(), paint)
}

#[derive(Clone, Copy)]
struct Turn {
    from: usize,
    to: usize,
    since: Option<Instant>,
}

/// Holds the view of the picked tab, and brings it in when it is a new one.
pub fn enter(tab: usize, view: impl IntoElement, window: &mut Window, cx: &mut App) -> Div {
    let place = div().flex_1().min_h_0();
    if !SWITCH.on(cx) {
        return place.child(view);
    }
    let turn =
        window.use_keyed_state("motion-view", cx, |_, _| Rc::new(Cell::new(Turn { from: tab, to: tab, since: None })));
    let turn = turn.read(cx).clone();
    if turn.get().to != tab {
        turn.set(Turn { from: turn.get().to, to: tab, since: Some(Instant::now()) });
    }
    let Turn { from, to, since } = turn.get();
    let t = since.map_or(1.0, |since| progress(since.elapsed().as_secs_f32(), 0.0, SECONDS));
    if t >= 1.0 || !Settings::get(cx).effects.motion {
        turn.set(Turn { from: tab, to: tab, since: None });
        return place.child(view);
    }
    window.request_animation_frame();
    // A cover that clears, not a see-through view: the tree is made of overlapping faces.
    let cover = Palette::sheer(Palette::of(cx).bg, cx).opacity(1.0 - ease_out(t));
    place
        .relative()
        .overflow_hidden()
        .child(div().relative().size_full().left(px(motion::entry(from, to, REACH, t))).child(view))
        .child(div().absolute().size_full().top_0().left_0().bg(cover))
}
