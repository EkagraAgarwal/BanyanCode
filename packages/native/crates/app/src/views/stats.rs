//! Usage stats: the totals and activity calendar behind the terminal's /stats.

use std::collections::HashMap;

use gpui_kit::component::dialog::Dialog;
use gpui_kit::component::{WindowExt, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{App, Context, Entity, FontWeight, SharedString, Window, div, px};
use serde_json::Value;

use crate::state::AppState;
use crate::theme::Palette;
use crate::views::fleet::card::{compact, money};

const WEEKS: usize = 26;
const DAY_MS: f64 = 86_400_000.0;

#[derive(Debug, Default, PartialEq)]
struct Stats {
    tokens: f64,
    cost: f64,
    sessions: f64,
    prompts: f64,
    active_days: f64,
    streak: f64,
    /// Monday first, oldest week first. None is a day after the last one.
    weeks: Vec<[Option<u8>; 7]>,
}

enum Loaded {
    Loading,
    Ready(Stats),
    Failed(SharedString),
}

struct StatsView {
    stats: Loaded,
}

pub fn open(state: &Entity<AppState>, window: &mut Window, cx: &mut App) {
    if state.read(cx).demo.is_some() {
        return state.update(cx, |state, cx| state.notice("Usage stats are not available in the demo.", cx));
    }
    let Some(api) = state.read(cx).api.clone() else {
        return state
            .update(cx, |state, cx| state.notice("Could not read usage stats: the service is not connected.", cx));
    };
    let view = cx.new(|cx: &mut Context<StatsView>| {
        cx.spawn(async move |this, cx| {
            let answer = api.session_stats().await;
            this.update(cx, |this, cx| {
                this.stats = match answer {
                    Ok(value) => Loaded::Ready(read(&value)),
                    Err(error) => Loaded::Failed(format!("Could not read usage stats: {error}").into()),
                };
                cx.notify();
            })
            .ok();
        })
        .detach();
        StatsView { stats: Loaded::Loading }
    });
    window.open_dialog(cx, move |dialog: Dialog, window, _| {
        dialog
            .title("Usage stats")
            .shadow(Vec::new())
            .on_ok(|_, _, _| false)
            .w((window.viewport_size().width - px(48.)).min(px(560.)))
            .child(view.clone())
    });
}

impl Render for StatsView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = Palette::of(cx);
        let stats = match &self.stats {
            Loaded::Loading => return div().text_sm().text_color(p.muted).child("Reading usage stats"),
            Loaded::Failed(message) => return div().text_sm().text_color(p.coral).child(message.clone()),
            Loaded::Ready(stats) => stats,
        };
        let count = |value: f64| compact(value);
        let numbers = [
            (count(stats.tokens), "tokens"),
            (money(stats.cost), "cost"),
            (count(stats.sessions), "sessions"),
            (count(stats.prompts), "prompts"),
            (count(stats.active_days), "active days"),
            (count(stats.streak), "best streak, days"),
        ];
        let days = v_flex().gap_1().children((0..7).map(|day| {
            h_flex().gap_1().children(stats.weeks.iter().map(move |week| {
                let square = div().size(px(13.)).rounded(px(2.));
                match week[day] {
                    None => square,
                    Some(0) => square.bg(p.lifted),
                    Some(level) => square.bg(p.leaf.opacity(f32::from(level) * 0.25)),
                }
            }))
        }));
        div().child(
            v_flex()
                .gap_4()
                .child(h_flex().gap_4().flex_wrap().children(numbers.map(|(value, label)| {
                    v_flex()
                        .min_w(px(136.))
                        .child(div().text_lg().font_weight(FontWeight::MEDIUM).child(value))
                        .child(div().text_sm().text_color(p.muted).child(label))
                })))
                .child(
                    v_flex()
                        .gap_2()
                        .child(div().text_sm().text_color(p.muted).child(format!("Activity in the last {WEEKS} weeks")))
                        .child(days),
                ),
        )
    }
}

fn read(value: &Value) -> Stats {
    let number = |path: &str| value.pointer(path).and_then(Value::as_f64).unwrap_or(0.0);
    let steps: HashMap<i64, f64> = value
        .get("activity")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|day| Some((day_number(day.get("date")?.as_str()?)?, day.get("steps")?.as_f64()?)))
        .collect();
    let until = ((number("/range/to") - 1.0) / DAY_MS).floor() as i64;
    let last = steps.keys().copied().max().unwrap_or(0).max(until);
    // Day 0, the first of January 1970, was a Thursday.
    let monday = last - (last + 3).rem_euclid(7);
    let most = steps.values().copied().fold(1.0, f64::max);
    let weeks = (0..WEEKS as i64)
        .rev()
        .map(|back| {
            std::array::from_fn(|day| {
                let date = monday - back * 7 + day as i64;
                (date <= last).then(|| (steps.get(&date).copied().unwrap_or(0.0) / most * 4.0).ceil() as u8)
            })
        })
        .collect();
    Stats {
        tokens: ["input", "output", "reasoning", "cache/read", "cache/write"]
            .map(|kind| number(&format!("/tokens/{kind}")))
            .iter()
            .sum(),
        cost: number("/cost"),
        sessions: number("/sessions"),
        prompts: number("/prompts"),
        active_days: number("/activeDays"),
        streak: number("/streak"),
        weeks,
    }
}

/// Days since 1970 of a `YYYY-MM-DD` date.
fn day_number(date: &str) -> Option<i64> {
    let mut parts = date.splitn(3, '-').map(|part| part.parse::<i64>().ok());
    let (year, month, day) = (parts.next()??, parts.next()??, parts.next()??);
    if !(1970..=9999).contains(&year) || !(1..=12).contains(&month) || !(1..=31).contains(&day) {
        return None;
    }
    // Counting years from March puts the leap day last.
    let (year, month) = if month > 2 { (year, month - 3) } else { (year - 1, month + 9) };
    Some(year * 365 + year / 4 - year / 100 + year / 400 + (153 * month + 2) / 5 + day - 1 - 719_468)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn dates_become_day_numbers() {
        assert_eq!(day_number("1970-01-01"), Some(0));
        assert_eq!(day_number("2000-03-01"), Some(11_017));
        assert_eq!(day_number("2026-12-29"), Some(20_816));
        assert_eq!(day_number("2026-13-01"), None);
        assert_eq!(day_number("soon"), None);
    }

    #[test]
    fn the_calendar_ends_on_the_last_day() {
        let to = 20_817.0 * DAY_MS;
        let stats = read(&json!({
            "range": { "from": 0, "to": to }, "sessions": 2, "cost": 1.5, "activeDays": 2, "streak": 1,
            "tokens": { "input": 10, "output": 5, "reasoning": 1, "cache": { "read": 100, "write": 4 } },
            "activity": [{ "date": "2026-12-28", "steps": 1 }, { "date": "2026-12-29", "steps": 8 }],
        }));
        assert_eq!(stats.tokens, 120.0);
        assert_eq!(stats.weeks.len(), WEEKS);
        // The 29th of December 2026 is a Tuesday.
        assert_eq!(stats.weeks[WEEKS - 1], [Some(1), Some(4), None, None, None, None, None]);
    }

    #[test]
    fn odd_answers_do_not_crash() {
        assert_eq!(read(&json!(null)).tokens, 0.0);
        assert_eq!(read(&json!({ "activity": [3, { "date": 1 }], "range": { "to": "x" } })).weeks.len(), WEEKS);
    }
}
