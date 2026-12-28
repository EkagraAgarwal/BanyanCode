//! The names under the pointer ease in and out.

use std::cell::RefCell;
use std::rc::Rc;

use gpui_kit::{App, Window};

use super::toward;
use crate::polish::Switch;

pub const SWITCH: Switch = Switch {
    id: "motion-notes",
    label: "Names on the tree ease in and out",
    hint: "The name under the pointer fades in and out instead of blinking.",
};

const SECONDS: f32 = 0.14;

/// A note, and how much of it shows. One that is gone stays until it has faded.
pub fn linger<T: Clone + 'static>(
    id: &'static str,
    note: Option<T>,
    window: &mut Window,
    cx: &mut App,
) -> Option<(T, f32)> {
    if !SWITCH.on(cx) {
        return note.map(|note| (note, 1.0));
    }
    let last = window.use_keyed_state((id, 1usize), cx, |_, _| Rc::new(RefCell::new(None::<T>))).read(cx).clone();
    let (share, moving) = toward(id, if note.is_some() { 1.0 } else { 0.0 }, SECONDS, window, cx);
    if note.is_some() {
        *last.borrow_mut() = note;
    } else if !moving {
        *last.borrow_mut() = None;
    }
    let note = last.borrow().clone();
    note.map(|note| (note, share))
}
