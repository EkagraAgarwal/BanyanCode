//! The comparison in one or two plain sentences that only state facts.

use super::attempt::{Attempt, Totals};
use super::pairs::shared;
use crate::Outcome;
use crate::model::Millis;

/// Differences below this share are called the same.
const SAME: f64 = 0.02;

pub fn verdict(left: &Attempt, right: &Attempt) -> String {
    let (a, b) = (left.after(f64::INFINITY), right.after(f64::INFINITY));
    let files = files(&a, &b);
    let run = match (left.running, right.running) {
        (true, true) => "Both still work.".to_owned(),
        (true, false) => format!("The left one still works, the right one {}.", ended(right)),
        (false, true) => format!("The right one still works, the left one {}.", ended(left)),
        (false, false) => finished(left, right, &a, &b),
    };
    format!("{run} {files}")
}

fn stopped(attempt: &Attempt) -> Option<&'static str> {
    match attempt.outcome? {
        Outcome::Failed => Some("stopped with an error"),
        Outcome::Interrupted => Some("was stopped"),
        Outcome::Succeeded => None,
    }
}

fn ended(attempt: &Attempt) -> String {
    format!("{} after {}", stopped(attempt).unwrap_or("finished"), span(attempt.total))
}

fn finished(left: &Attempt, right: &Attempt, a: &Totals, b: &Totals) -> String {
    match (stopped(left), stopped(right)) {
        (None, None) => {}
        (Some(_), Some(_)) => return format!("The left one {}, the right one {}.", ended(left), ended(right)),
        (Some(_), None) => return format!("The left one {}, the right one {}.", ended(left), ended(right)),
        (None, Some(_)) => return format!("The right one {}, the left one {}.", ended(right), ended(left)),
    }
    let apart = (a.time - b.time).abs();
    if apart < 1000.0 || apart <= a.time.max(b.time) * SAME {
        let cheaper = if a.cost <= b.cost { ("left", a.cost, b.cost) } else { ("right", b.cost, a.cost) };
        return match price(cheaper.1, cheaper.2) {
            Some(price) if price != ALIKE => {
                format!("Both took about the same time, and the {} one {price}.", cheaper.0)
            }
            Some(_) => "Both took about the same time and cost about the same.".to_owned(),
            None => "Both took about the same time.".to_owned(),
        };
    }
    let (side, own, other) = if a.time < b.time { ("left", a.cost, b.cost) } else { ("right", b.cost, a.cost) };
    let price = price(own, other).map(|price| format!(" and {price}")).unwrap_or_default();
    format!("The {side} one finished {} sooner{price}.", span(apart))
}

const ALIKE: &str = "cost about the same";

/// "cost 40 percent more". None when a side has no price, as with a local model.
fn price(own: f64, other: f64) -> Option<String> {
    if own <= 0.0 || other <= 0.0 {
        return None;
    }
    let share = own / other;
    Some(if (share - 1.0).abs() <= SAME {
        ALIKE.to_owned()
    } else if share >= 3.0 {
        format!("cost {share:.0} times as much")
    } else if share > 1.0 {
        format!("cost {:.0} percent more", (share - 1.0) * 100.0)
    } else {
        format!("cost {:.0} percent less", (1.0 - share) * 100.0)
    })
}

fn files(a: &Totals, b: &Totals) -> String {
    let both = shared(&a.files, &b.files).len();
    let noun = if both == 1 { "file" } else { "files" };
    match (a.files.len(), b.files.len()) {
        (0, 0) => "Neither edited a file.".to_owned(),
        (_, 0) => "Only the left one edited files.".to_owned(),
        (0, _) => "Only the right one edited files.".to_owned(),
        _ if both == 0 => "They edited no file in common.".to_owned(),
        (1, 1) => "Both edited the same file.".to_owned(),
        (left, right) if both == left && both == right => format!("Both edited the same {both} files."),
        _ => format!("{both} {noun} {} edited by both.", if both == 1 { "was" } else { "were" }),
    }
}

/// "40 seconds", "3 minutes", "1 hour 5 minutes".
pub fn span(ms: Millis) -> String {
    let count = |number: u64, unit: &str| format!("{number} {unit}{}", if number == 1 { "" } else { "s" });
    let seconds = (ms.max(0.0) / 1000.0).round() as u64;
    if seconds < 60 {
        return count(seconds, "second");
    }
    let minutes = (seconds + 30) / 60;
    match (minutes / 60, minutes % 60) {
        (0, minutes) => count(minutes, "minute"),
        (hours, 0) => count(hours, "hour"),
        (hours, minutes) => format!("{} {}", count(hours, "hour"), count(minutes, "minute")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::lab::twins::attempt::Step;
    use crate::model::ToolKind;

    fn attempt(minutes: f64, cost: f64, files: &[&str]) -> Attempt {
        let steps = files.iter().map(|file| Step {
            key: (*file).into(),
            agent: 0,
            kind: ToolKind::Edit,
            at: 1.0,
            failed: false,
            edits: Some((*file).into()),
        });
        Attempt { total: minutes * 60_000.0, cost, steps: steps.collect(), ..Default::default() }
    }

    #[test]
    fn says_who_was_sooner_and_what_it_cost() {
        let (left, right) = (attempt(5.0, 1.4, &["a", "b"]), attempt(8.0, 1.0, &["b", "a"]));
        assert_eq!(
            verdict(&left, &right),
            "The left one finished 3 minutes sooner and cost 40 percent more. Both edited the same 2 files."
        );
        assert_eq!(
            verdict(&right, &left),
            "The right one finished 3 minutes sooner and cost 40 percent more. Both edited the same 2 files."
        );
    }

    #[test]
    fn close_calls_and_missing_prices_are_not_dressed_up() {
        assert_eq!(
            verdict(&attempt(5.0, 1.0, &[]), &attempt(5.01, 1.005, &[])),
            "Both took about the same time and cost about the same. Neither edited a file."
        );
        assert_eq!(
            verdict(&attempt(5.0, 2.0, &["a"]), &attempt(5.0, 1.0, &["b"])),
            "Both took about the same time, and the right one cost 50 percent less. They edited no file in common."
        );
        assert_eq!(
            verdict(&attempt(1.0, 0.0, &["a"]), &attempt(3.0, 1.0, &["a", "b"])),
            "The left one finished 2 minutes sooner. 1 file was edited by both."
        );
        assert_eq!(
            verdict(&attempt(1.0, 4.0, &["a"]), &attempt(3.0, 1.0, &[])),
            "The left one finished 2 minutes sooner and cost 4 times as much. Only the left one edited files."
        );
    }

    #[test]
    fn an_attempt_that_failed_or_still_works_wins_nothing() {
        let (mut left, right) = (attempt(2.0, 1.0, &["a"]), attempt(3.0, 1.0, &["a"]));
        left.outcome = Some(Outcome::Failed);
        assert_eq!(
            verdict(&left, &right),
            "The left one stopped with an error after 2 minutes, the right one finished after 3 minutes. Both edited the same file."
        );
        left.running = true;
        assert_eq!(
            verdict(&left, &right),
            "The left one still works, the right one finished after 3 minutes. Both edited the same file."
        );
    }

    #[test]
    fn spans_read_naturally() {
        assert_eq!(
            [900.0, 61_000.0, 3_600_000.0, 3_900_000.0].map(span),
            ["1 second", "1 minute", "1 hour", "1 hour 5 minutes"]
        );
    }
}
