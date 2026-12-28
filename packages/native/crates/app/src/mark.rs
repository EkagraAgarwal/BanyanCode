//! The small status mark, told apart by shape as well as colour when the user asks for that.

use banyan_client::RunState;
use gpui_kit::prelude::*;
use gpui_kit::{AnyElement, App, Hsla, PathBuilder, canvas, div, point, px};

use crate::settings::Settings;

/// What a status mark says, apart from its colour.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Cue {
    /// Something runs: a full dot.
    Working,
    /// It waits for the user or for a connection: a triangle.
    Waiting,
    /// It failed: a square.
    Failed,
    /// The user stopped it: a bar.
    Stopped,
    /// Finished, or nothing to do: a ring.
    Quiet,
}

impl From<RunState> for Cue {
    fn from(run: RunState) -> Self {
        match run {
            RunState::Thinking | RunState::Writing | RunState::Working => Self::Working,
            RunState::Retrying => Self::Waiting,
            RunState::Failed => Self::Failed,
            RunState::Interrupted => Self::Stopped,
            RunState::Idle => Self::Quiet,
        }
    }
}

/// A status mark `size` pixels wide: always a round dot, unless "shapes" is on in the settings.
pub fn mark(cue: impl Into<Cue>, size: f32, color: Hsla, cx: &App) -> AnyElement {
    let place = div().size(px(size)).flex_none();
    if !Settings::get(cx).access.shapes {
        return place.rounded_full().bg(color).into_any_element();
    }
    match cue.into() {
        Cue::Working => place.rounded_full().bg(color).into_any_element(),
        Cue::Quiet => place.rounded_full().border_2().border_color(color).into_any_element(),
        Cue::Failed => place.bg(color).into_any_element(),
        Cue::Stopped => {
            let bar = div().w_full().h(px((size / 3.0).round().max(2.0))).bg(color);
            place.flex().items_center().child(bar).into_any_element()
        }
        Cue::Waiting => place.child(triangle(color).size_full()).into_any_element(),
    }
}

fn triangle(color: Hsla) -> impl IntoElement + Styled {
    canvas(
        |_, _, _| {},
        move |bounds, _, window, _| {
            let (left, top) = (bounds.origin.x, bounds.origin.y);
            let (right, bottom) = (left + bounds.size.width, top + bounds.size.height);
            let mut path = PathBuilder::fill();
            path.move_to(point(left + bounds.size.width * 0.5, top));
            path.line_to(point(right, bottom));
            path.line_to(point(left, bottom));
            path.close();
            if let Ok(path) = path.build() {
                window.paint_path(path, color);
            }
        },
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn states_that_need_different_answers_look_different() {
        let cues = [RunState::Working, RunState::Retrying, RunState::Failed, RunState::Interrupted, RunState::Idle]
            .map(Cue::from);
        for (ix, cue) in cues.iter().enumerate() {
            assert!(!cues[..ix].contains(cue), "{cue:?} is used twice");
        }
    }
}
