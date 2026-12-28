//! Relative times that move on by themselves while the app is otherwise still.

use std::time::Duration;

use banyan_client::numbers::Age;
use banyan_client::{Change, Millis};
use gpui_kit::{Context, Entity, EntityId};

use crate::polish::Switch;
use crate::settings::Settings;
use crate::shell::Shell;
use crate::state::{AppState, Signal, now};

pub const SWITCH: Switch = Switch {
    id: "numbers-clock",
    label: "Times that keep up",
    hint: "The ages in the session list move on by themselves, without drawing anything in between.",
};

/// The longest sleep, so a computer that slept or a changed list is noticed soon.
const LONGEST: Millis = 60_000.0;
/// Midnight falls on a quarter of an hour in every time zone.
const QUARTER: Millis = 900_000.0;

/// What the list said at the last look.
#[derive(Default)]
struct Shown {
    ages: Vec<Age>,
    quarter: i64,
}

#[derive(Debug, PartialEq)]
enum Turn {
    Nothing,
    /// An age reads differently now.
    Redraw,
    /// Midnight may have passed, which moves sessions from Today to Yesterday.
    Regroup,
}

impl Shown {
    /// What to do now, and how long to sleep afterwards.
    fn look(&mut self, updated: &[Millis], now: Millis) -> (Turn, Millis) {
        let ages: Vec<Age> = updated.iter().map(|&then| Age::of(then, now)).collect();
        let quarter = (now / QUARTER).floor() as i64;
        let turn = match self {
            // The first look only takes note.
            Self { ages, .. } if ages.is_empty() => Turn::Nothing,
            Self { quarter: last, .. } if *last != quarter => Turn::Regroup,
            Self { ages: last, .. } if *last != ages => Turn::Redraw,
            _ => Turn::Nothing,
        };
        *self = Self { ages, quarter };
        let next = updated.iter().map(|&then| Age::next_change(then, now)).fold(LONGEST, f64::min);
        // Several sessions rarely turn together; a second apart is close enough to draw them as one.
        (turn, next.max(0.0) + 1_000.0)
    }
}

/// Redraws the session list whenever one of its ages turns over.
pub fn keep_times(state: &Entity<AppState>, list: EntityId, cx: &mut Context<Shell>) {
    let state = state.downgrade();
    cx.spawn(async move |_, cx| {
        let mut shown = Shown::default();
        loop {
            let wait = state.update(cx, |state, cx| {
                if !SWITCH.on(cx) || !Settings::get(cx).show_sessions {
                    shown = Shown::default();
                    return LONGEST;
                }
                let updated: Vec<Millis> = state.store.roots().iter().map(|root| root.info.time.updated).collect();
                let (turn, wait) = shown.look(&updated, now());
                match turn {
                    Turn::Nothing => {}
                    Turn::Redraw => gpui_kit::App::notify(cx, list),
                    Turn::Regroup => cx.emit(Signal::Store(Change::Sessions)),
                }
                wait
            });
            let Ok(wait) = wait else { return };
            cx.background_executor().timer(Duration::from_millis(wait as u64)).await;
        }
    })
    .detach();
}

#[cfg(test)]
mod tests {
    use super::*;

    const MINUTE: Millis = 60_000.0;
    const HOUR: Millis = 60.0 * MINUTE;

    #[test]
    fn sleeps_until_the_first_age_turns() {
        let mut shown = Shown::default();
        let now = 10.0 * HOUR + 1_000.0;
        let updated = [now - 90.0 * MINUTE, now - 5.0 * MINUTE - 40_000.0];
        assert_eq!(shown.look(&updated, now), (Turn::Nothing, 21_000.0));
        assert_eq!(shown.look(&updated, now + 10_000.0).0, Turn::Nothing);
        assert_eq!(shown.look(&updated, now + 21_000.0).0, Turn::Redraw);
        assert_eq!(shown.look(&updated, now + 22_000.0).0, Turn::Nothing);
    }

    #[test]
    fn old_sessions_draw_nothing_for_hours() {
        let mut shown = Shown::default();
        let start = 100.0 * 24.0 * HOUR + 1_000.0;
        let updated = [start - 30.5 * 24.0 * HOUR];
        let mut turns = Vec::new();
        let mut now = start;
        while now < start + 0.2 * HOUR {
            let (turn, wait) = shown.look(&updated, now);
            assert!(wait <= LONGEST + 1_000.0);
            turns.push(turn);
            now += wait;
        }
        assert!(turns.iter().all(|turn| *turn == Turn::Nothing));
    }

    #[test]
    fn groups_again_on_the_quarter_hour() {
        let mut shown = Shown::default();
        let midnight = 48.0 * HOUR;
        shown.look(&[midnight - HOUR], midnight - 10_000.0);
        assert_eq!(shown.look(&[midnight - HOUR], midnight + 10_000.0).0, Turn::Regroup);
    }

    #[test]
    fn a_clock_set_back_does_not_wake_in_a_loop() {
        let mut shown = Shown::default();
        let (_, wait) = shown.look(&[5.0 * HOUR], HOUR);
        assert_eq!(wait, LONGEST + 1_000.0);
        assert!(Shown::default().look(&[f64::NAN], HOUR).1 >= 1_000.0);
        assert_eq!(Shown::default().look(&[], HOUR), (Turn::Nothing, LONGEST + 1_000.0));
    }
}
