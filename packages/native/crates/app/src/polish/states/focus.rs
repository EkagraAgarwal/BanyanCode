//! Where the keyboard is: a ring on the shell's own controls, and arrow keys between the stage tabs.

use gpui_kit::prelude::*;
use gpui_kit::{App, BoxShadow, Div, Entity, FocusHandle, Global, MouseButton, Stateful, StyleRefinement, point, px};

use crate::polish::Switch;
use crate::state::{AppState, Stage};
use crate::theme::Palette;

pub const FOCUS: Switch = Switch {
    id: "keyboard-focus",
    label: "Show where the keyboard is",
    hint: "Tab reaches the stage tabs and the names on the tree, arrow keys move between tabs, and a ring marks the place. The mouse never shows it.",
};

/// One handle per stage tab, so an arrow key can hand the focus on.
struct Tabs([FocusHandle; Stage::ALL.len()]);

impl Global for Tabs {}

fn handles(cx: &mut App) -> [FocusHandle; Stage::ALL.len()] {
    if let Some(tabs) = cx.try_global::<Tabs>() {
        return tabs.0.clone();
    }
    let tabs = Stage::ALL.map(|_| cx.focus_handle());
    cx.set_global(Tabs(tabs.clone()));
    tabs
}

/// Where a key goes from tab `at` of `len`, wrapping at both ends.
fn step(key: &str, at: usize, len: usize) -> Option<usize> {
    match key {
        "left" => Some((at + len - 1) % len),
        "right" => Some((at + 1) % len),
        "home" => Some(0),
        "end" => Some(len - 1),
        _ => None,
    }
}

/// A line inside the edge: it moves nothing and nothing cuts it off.
fn ring(style: StyleRefinement, p: Palette) -> StyleRefinement {
    style.shadow(vec![BoxShadow {
        color: p.lime,
        offset: point(px(0.), px(0.)),
        blur_radius: px(0.),
        spread_radius: px(2.),
        inset: true,
    }])
}

/// Makes a control of our own a stop for the Tab key. Enter and Space press it.
pub fn stop(control: Stateful<Div>, p: Palette, cx: &App) -> Stateful<Div> {
    if !FOCUS.on(cx) {
        return control;
    }
    control
        .tab_index(0)
        .focus_visible(|style| ring(style, p))
        // A click must not take the focus out of the chat input.
        .on_mouse_down(MouseButton::Left, |_, window, _| window.prevent_default())
}

/// The stage tabs are one stop: Tab lands on the open one, the arrow keys open the others.
pub fn tab(
    tab: Stateful<Div>,
    stage: Stage,
    current: Stage,
    state: &Entity<AppState>,
    p: Palette,
    cx: &mut App,
) -> Stateful<Div> {
    let at = Stage::ALL.iter().position(|(one, _)| *one == stage);
    let Some(at) = at.filter(|_| FOCUS.on(cx)) else { return tab };
    let (handles, state) = (handles(cx), state.clone());
    stop(tab, p, cx).track_focus(&handles[at]).tab_stop(stage == current).on_key_down(move |event, window, cx| {
        if event.keystroke.modifiers.modified() {
            return;
        }
        let Some(next) = step(&event.keystroke.key, at, handles.len()) else { return };
        cx.stop_propagation();
        handles[next].focus(window, cx);
        state.update(cx, |state, cx| state.show(Stage::ALL[next].0, cx));
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn arrows_walk_the_tabs_and_wrap() {
        assert_eq!(step("right", 0, 5), Some(1));
        assert_eq!(step("right", 4, 5), Some(0));
        assert_eq!(step("left", 0, 5), Some(4));
        assert_eq!((step("home", 3, 5), step("end", 1, 5)), (Some(0), Some(4)));
        assert_eq!((step("up", 1, 5), step("a", 1, 5)), (None, None));
    }
}
