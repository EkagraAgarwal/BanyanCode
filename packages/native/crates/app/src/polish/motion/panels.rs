//! Panels slide in from their own edge and slide back out.
//!
//! The rest of the window is laid out once, at the start, for how it will be at the end. Only the
//! panel moves after that, so a heavy stage is not measured again on every frame.

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use banyan_scene::motion;
use gpui_kit::prelude::*;
use gpui_kit::{AnyElement, App, Div, Window, canvas, div, px};

use super::toward;
use crate::polish::Switch;
use crate::theme::Palette;

pub const SWITCH: Switch = Switch {
    id: "motion-panels",
    label: "Panels slide in and out",
    hint: "The session list, chat, time bar and connection bar slide from their edge.",
};

const SECONDS: f32 = 0.18;

#[derive(Clone, Copy, PartialEq)]
pub enum Side {
    Left,
    Right,
    Top,
    Bottom,
}

impl Side {
    fn lies_flat(self) -> bool {
        matches!(self, Self::Top | Self::Bottom)
    }
}

/// Where a panel is on its way in or out.
pub struct Drawer {
    side: Side,
    open: bool,
    size: f32,
    /// How much of it shows, in pixels, while it moves.
    shown: Option<f32>,
    /// The size it had on screen. The user can drag the chat wider, and it leaves at that size.
    known: Option<Rc<Cell<f32>>>,
    palette: Palette,
}

impl Drawer {
    /// `size` is the panel's width, or its height when it lies at the top or bottom.
    pub fn new(id: &'static str, side: Side, open: bool, size: f32, window: &mut Window, cx: &mut App) -> Self {
        let mut drawer = Self { side, open, size, shown: None, known: None, palette: Palette::of(cx) };
        if !SWITCH.on(cx) {
            return drawer;
        }
        let known = window.use_keyed_state((id, 1usize), cx, |_, _| Rc::new(Cell::new(size))).read(cx).clone();
        if !open {
            drawer.size = known.get();
        }
        let (share, moving) = toward(id, if open { 1.0 } else { 0.0 }, SECONDS, window, cx);
        drawer.shown = moving.then(|| motion::shown(share, drawer.size));
        drawer.known = Some(known);
        drawer
    }

    /// The panel in the layout. Its place is there from the start, and the panel slides into it.
    pub fn slot(&self, panel: impl IntoElement) -> AnyElement {
        let Some(known) = self.known.clone() else { return panel.into_any_element() };
        let (side, size) = (self.side, px(self.size));
        let Some(shown) = self.shown else {
            let measure = canvas(
                move |bounds, _, _| {
                    let side = if side.lies_flat() { bounds.size.height } else { bounds.size.width };
                    known.set(f32::from(side));
                },
                |_, _, _, _| {},
            );
            let rest = div().relative().child(measure.absolute().size_full()).child(panel);
            return match side {
                Side::Left => rest.flex().flex_none(),
                Side::Right => rest.size_full(),
                Side::Top | Side::Bottom => rest.flex_none(),
            }
            .into_any_element();
        };
        let slot = div().relative().overflow_hidden().child(self.held(shown, panel));
        match side {
            Side::Left => slot.flex_none().w(size),
            Side::Right => slot.size_full(),
            Side::Top | Side::Bottom => slot.flex_none().h(size),
        }
        .into_any_element()
    }

    /// The panel on its way out, above what took its place. Goes last into the area it leaves.
    pub fn over(&self, panel: impl IntoElement) -> Option<AnyElement> {
        let shown = self.shown.filter(|_| !self.open)?;
        let p = self.palette;
        let over = div().absolute().overflow_hidden().bg(p.bg).border_color(p.line).child(self.held(shown, panel));
        let over = match self.side {
            Side::Left => over.top_0().bottom_0().left_0().w(px(shown)),
            Side::Right => over.top_0().bottom_0().right_0().w(px(shown)).border_l_1(),
            Side::Top => over.left_0().right_0().top_0().h(px(shown)),
            Side::Bottom => over.left_0().right_0().bottom_0().h(px(shown)),
        };
        Some(over.into_any_element())
    }

    /// The panel at its full size, pushed past its own edge by the part that does not show.
    fn held(&self, shown: f32, panel: impl IntoElement) -> Div {
        let (size, hidden) = (px(self.size), px(shown - self.size));
        let held = div().absolute().flex().child(panel);
        match self.side {
            Side::Left => held.top_0().bottom_0().left(hidden).w(size),
            Side::Right => held.top_0().bottom_0().right(hidden).w(size),
            Side::Top => held.flex_col().left_0().right_0().top(hidden).h(size),
            Side::Bottom => held.flex_col().left_0().right_0().bottom(hidden).h(size),
        }
    }
}

/// The last value worth showing, for a panel that slides out after its reason has gone.
pub fn keep<T: Clone + 'static>(
    id: &'static str,
    now: T,
    worth: impl Fn(&T) -> bool,
    window: &mut Window,
    cx: &mut App,
) -> T {
    if !SWITCH.on(cx) {
        return now;
    }
    let last = window.use_keyed_state((id, 2usize), cx, |_, _| Rc::new(RefCell::new(None::<T>))).read(cx).clone();
    if worth(&now) {
        *last.borrow_mut() = Some(now.clone());
    }
    last.borrow().clone().unwrap_or(now)
}
