//! The line under the open tab, which slides to the next one, and the fade between two screens.

use std::cell::RefCell;
use std::rc::Rc;
use std::time::{Duration, Instant};

use banyan_scene::anim::{Follow, frame_dt};
use gpui_kit::prelude::*;
use gpui_kit::{Bounds, Pixels, canvas, div, fill, point, px, size};

use crate::state::Stage;
use crate::theme::Palette;

const THICK: Pixels = px(2.);
/// About how many times a second the line closes the way to its tab.
const SPEED: f32 = 22.0;
const FADE: Duration = Duration::from_millis(150);

#[derive(Default)]
struct Inner {
    /// Where each tab was drawn last, by its place in [`Stage::ALL`].
    tabs: [Option<Bounds<Pixels>>; Stage::ALL.len()],
    wide: Pixels,
    /// The line's left end and width, from the left of the strip.
    line: Option<(Follow, Follow)>,
    last: Option<Instant>,
    shown: Option<Stage>,
    since: Option<Instant>,
}

#[derive(Clone, Default)]
pub struct Strip(Rc<RefCell<Inner>>);

impl Strip {
    /// The width of the whole strip when it was last drawn. Zero before that.
    pub fn wide(&self) -> f32 {
        self.0.borrow().wide.into()
    }

    /// Remembers where a tab is. For the tab's `on_prepaint`.
    pub fn tab(&self, ix: usize) -> impl Fn(Bounds<Pixels>) + 'static {
        let strip = self.0.clone();
        move |bounds| strip.borrow_mut().tabs[ix] = Some(bounds)
    }

    /// The line itself. It goes last inside the strip, which has to be `relative`.
    pub fn line(&self, active: Option<usize>, motion: bool, p: Palette) -> impl IntoElement + use<> {
        let (measured, strip) = (self.0.clone(), self.0.clone());
        canvas(
            move |bounds, window, _| {
                if std::mem::replace(&mut measured.borrow_mut().wide, bounds.size.width) != bounds.size.width {
                    window.request_animation_frame();
                }
            },
            move |bounds, _, window, _| {
                let mut strip = strip.borrow_mut();
                let Some(tab) = active.and_then(|ix| strip.tabs[ix]) else {
                    strip.line = None;
                    return;
                };
                let (left, wide) = (f32::from(tab.left() - bounds.left()), f32::from(tab.size.width));
                let dt = strip.last.replace(Instant::now()).map_or(0.0, |last| frame_dt(last.elapsed().as_secs_f32()));
                let line = strip.line.get_or_insert((Follow::at(left), Follow::at(wide)));
                (line.0.target, line.1.target) = (left, wide);
                // A frame long after the last one is the start of a move, not a part of it.
                let dt = if motion { dt.min(1.0 / 30.0) } else { 10.0 };
                let moving = line.0.step(dt, SPEED) | line.1.step(dt, SPEED);
                let at = point(bounds.left() + px(line.0.value), bounds.bottom() - THICK);
                window.paint_quad(fill(Bounds::new(at, size(px(line.1.value), THICK)), p.text));
                if moving {
                    window.request_animation_frame();
                }
            },
        )
        .absolute()
        .size_full()
    }

    /// Lets the next screen appear as if it had just been chosen.
    pub fn reveal(&self) {
        self.0.borrow_mut().since = Some(Instant::now());
    }

    /// Covers a screen that has just opened and clears away. Nothing once it has.
    pub fn veil(&self, stage: Stage, motion: bool, p: Palette) -> Option<impl IntoElement + use<>> {
        let mut strip = self.0.borrow_mut();
        if strip.shown.replace(stage).is_some_and(|before| before != stage) {
            strip.since = Some(Instant::now());
        }
        let left = strip.since.map(|since| since.elapsed()).filter(|since| motion && *since < FADE);
        let Some(since) = left else {
            strip.since = None;
            return None;
        };
        let t = since.as_secs_f32() / FADE.as_secs_f32();
        Some(
            div()
                .absolute()
                .size_full()
                .bg(p.bg.opacity((1.0 - t).powi(2)))
                .child(canvas(|_, window, _| window.request_animation_frame(), |_, _, _, _| {}).size_full()),
        )
    }
}
