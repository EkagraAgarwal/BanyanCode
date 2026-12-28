//! What keyboard and screen reader users need from the parts we draw ourselves.
//! Buttons, inputs and switches of the component kit bring all of this along.

use gpui_kit::accesskit::Live;
use gpui_kit::prelude::*;
use gpui_kit::{Div, Keystroke, Role, SharedString, div, px};

use crate::theme::Palette;

pub trait Access: StatefulInteractiveElement + Styled {
    /// Makes a clickable, bordered div a button: a tab stop with a name that shows where the focus is.
    /// Its `on_click` already answers to Enter and Space once it can hold the focus.
    fn acts_as_button(self, name: impl Into<SharedString>, p: Palette) -> Self {
        self.role(Role::Button).aria_label(name).tab_index(0).cursor_pointer().focus_border(p)
    }

    /// The focus ring for something that already has a border. Mouse users never see it.
    fn focus_border(self, p: Palette) -> Self {
        self.focus_visible(|it| it.border_color(p.lime).border_2())
    }

    /// Gives text to a screen reader. A string drawn in a div is only pixels to it.
    fn says(self, role: Role, text: impl Into<SharedString>) -> Self {
        self.role(role).aria_label(text)
    }

    /// Reads the element out whenever its text changes: at once when `urgent`, else when there is a pause.
    fn announced(self, urgent: bool) -> Self {
        let live = if urgent { Live::Assertive } else { Live::Polite };
        self.a11y_synthetic_children(move |tree| tree.parent_node().set_live(live))
    }
}

impl<E: StatefulInteractiveElement + Styled> Access for E {}

/// The focus ring for a large area, drawn over it so nothing in it moves.
pub fn ring(p: Palette) -> Div {
    div().absolute().inset_0().border_2().border_color(p.lime).rounded(px(3.))
}

/// Where an arrow key, Home or End leads in a row of `len` things that starts over at its ends.
pub fn step(key: &Keystroke, at: usize, len: usize) -> Option<usize> {
    if key.modifiers.modified() || len == 0 {
        return None;
    }
    match key.key.as_str() {
        "left" | "up" => Some((at + len - 1) % len),
        "right" | "down" => Some((at + 1) % len),
        "home" => Some(0),
        "end" => Some(len - 1),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn press(key: &'static str, at: usize, len: usize) -> Option<usize> {
        step(&Keystroke::parse(key).unwrap(), at, len)
    }

    #[test]
    fn arrows_go_around_and_home_and_end_jump() {
        assert_eq!(press("right", 4, 5), Some(0));
        assert_eq!(press("left", 0, 5), Some(4));
        assert_eq!(press("down", 1, 5), Some(2));
        assert_eq!(press("home", 3, 5), Some(0));
        assert_eq!(press("end", 0, 5), Some(4));
    }

    #[test]
    fn other_keys_and_shortcuts_are_left_alone() {
        assert_eq!(press("a", 0, 5), None);
        assert_eq!(press("ctrl-right", 0, 5), None);
        assert_eq!(press("right", 0, 0), None);
    }
}
