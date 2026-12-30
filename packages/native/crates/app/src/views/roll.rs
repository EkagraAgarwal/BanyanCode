//! A number whose digits roll to their new value, like the wheels of a counter.
//!
//! Only digits that changed move, and only for a moment, so a quiet number costs nothing.

use std::time::{Duration, Instant};

use gpui_kit::prelude::*;
use gpui_kit::{Div, Pixels, SharedString, Window, div, px};

const TURN: Duration = Duration::from_millis(320);
/// Each wheel starts a little after the one to its right.
const LAG: Duration = Duration::from_millis(35);

pub struct Roll {
    text: String,
    before: String,
    since: Option<Instant>,
    up: bool,
}

impl Roll {
    pub fn new(text: String) -> Self {
        Self { before: text.clone(), text, since: None, up: true }
    }

    /// Shows another number. `up` is whether it grew, which decides the way the wheels turn.
    pub fn set(&mut self, text: String, up: bool) -> bool {
        if text == self.text {
            return false;
        }
        self.before = std::mem::replace(&mut self.text, text);
        self.up = up;
        self.since = Some(Instant::now());
        true
    }

    /// Another number altogether, such as another session's, is not a change to watch.
    pub fn jump(&mut self, text: String) {
        *self = Self::new(text);
    }

    fn moving(&self) -> bool {
        self.since.is_some_and(|since| since.elapsed() < TURN + LAG * self.text.len() as u32)
    }

    /// Draws the number in the inherited font at `size`, and asks for the next frame while a wheel turns.
    pub fn draw(&self, size: Pixels, motion: bool, window: &mut Window) -> Div {
        let row = div().flex().flex_none().text_size(size);
        let tall = (size * 1.5).round();
        if !motion || !self.moving() {
            return row.h(tall).line_height(tall).child(SharedString::from(self.text.clone()));
        }
        window.request_animation_frame();
        let since = self.since.map(|since| since.elapsed()).unwrap_or(TURN);
        let wheels = pair(&self.before, &self.text).into_iter().enumerate().map(|(ix, (old, new))| {
            let place = self.text.chars().count() - ix - 1;
            let t = turned(since, place);
            let cell = |digit: char| div().h(tall).line_height(tall).child(digit.to_string());
            if old == Some(new) || t >= 1.0 {
                return cell(new).into_any_element();
            }
            let (first, second, from) = if self.up { (old, Some(new), 0.0) } else { (Some(new), old, -1.0) };
            let offset = if self.up { -t } else { from + t };
            let half = |digit: Option<char>, share: f32| cell(digit.unwrap_or('\u{2007}')).opacity(share);
            let (before, after) = (1.0 - t, t);
            div()
                .h(tall)
                .overflow_hidden()
                .child(
                    div()
                        .relative()
                        .top(tall * offset)
                        .child(half(first, if self.up { before } else { after }))
                        .child(half(second, if self.up { after } else { before })),
                )
                .into_any_element()
        });
        row.h(tall).children(wheels.collect::<Vec<_>>())
    }
}

/// Lines two numbers up at their right ends, one entry for each character of the new one.
fn pair(before: &str, text: &str) -> Vec<(Option<char>, char)> {
    let (before, text): (Vec<char>, Vec<char>) = (before.chars().collect(), text.chars().collect());
    let shift = before.len() as isize - text.len() as isize;
    text.iter()
        .enumerate()
        .map(|(ix, new)| (usize::try_from(ix as isize + shift).ok().and_then(|ix| before.get(ix)).copied(), *new))
        .collect()
}

/// How far the wheel `place` places from the right has turned, slowing down as it arrives.
fn turned(since: Duration, place: usize) -> f32 {
    let own = since.saturating_sub(LAG * place as u32);
    let t = (own.as_secs_f32() / TURN.as_secs_f32()).min(1.0);
    1.0 - (1.0 - t).powi(3)
}

/// The size of small figures in bars and rows.
pub const SMALL: Pixels = px(13.);

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn numbers_line_up_at_the_right() {
        assert_eq!(pair("$9.99", "$10.00").last(), Some(&(Some('9'), '0')));
        assert_eq!(pair("$9.99", "$10.00")[0], (None, '$'));
        assert_eq!(pair("$10.00", "$9.99")[0], (Some('1'), '$'));
        assert_eq!(pair("", "7"), [(None, '7')]);
    }

    #[test]
    fn wheels_start_one_after_the_other_and_all_arrive() {
        let early = LAG * 2;
        assert!(turned(early, 0) > turned(early, 1));
        assert_eq!(turned(early, 2), 0.0);
        assert_eq!(turned(TURN + LAG * 5, 5), 1.0);
    }

    #[test]
    fn the_same_number_does_not_move() {
        let mut roll = Roll::new("$1.20".to_owned());
        assert!(!roll.set("$1.20".to_owned(), true));
        assert!(!roll.moving());
        assert!(roll.set("$1.24".to_owned(), true));
        assert!(roll.moving());
    }
}
