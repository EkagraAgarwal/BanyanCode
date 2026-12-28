//! Numbers and times as short text, rounded so they never claim more than is true.

use crate::Millis;

const SECOND: Millis = 1_000.0;
const MINUTE: Millis = 60.0 * SECOND;
const HOUR: Millis = 60.0 * MINUTE;
const DAY: Millis = 24.0 * HOUR;

/// Shown in place of a number that is not one.
const UNKNOWN: &str = "?";

/// "1,240,000".
pub fn grouped(number: u64) -> String {
    let digits = number.to_string();
    let mut text = String::with_capacity(digits.len() + digits.len() / 3);
    for (ix, digit) in digits.chars().enumerate() {
        if ix > 0 && (digits.len() - ix).is_multiple_of(3) {
            text.push(',');
        }
        text.push(digit);
    }
    text
}

/// "1 step", "0 steps", "1,240 steps".
pub fn count(number: usize, one: &str, many: &str) -> String {
    format!("{} {}", grouped(number as u64), if number == 1 { one } else { many })
}

/// "1,240", "12.4k", "284k", "1.2M".
pub fn tokens(number: f64) -> String {
    if !number.is_finite() {
        return UNKNOWN.to_owned();
    }
    let number = number.max(0.0);
    match number {
        ..10_000.0 => grouped(number as u64),
        ..1e6 => scaled(number / 1e3, "k"),
        ..1e9 => scaled(number / 1e6, "M"),
        _ => scaled(number / 1e9, "B"),
    }
}

/// Rounds down, so 999,999 stays "999k" and never becomes "1000k".
fn scaled(number: f64, unit: &str) -> String {
    if number >= 100.0 {
        return format!("{}{unit}", grouped(number as u64));
    }
    let tenths = (number * 10.0 + 1e-6) as u64;
    match tenths % 10 {
        0 => format!("{}{unit}", tenths / 10),
        tenth => format!("{}.{tenth}{unit}", tenths / 10),
    }
}

/// "under $0.01", "$3.20", "$1,240". Whole dollars from a thousand on.
pub fn money(dollars: f64) -> String {
    if !dollars.is_finite() {
        return format!("${UNKNOWN}");
    }
    if dollars > 0.0 && dollars < 0.01 {
        return "under $0.01".to_owned();
    }
    let cents = (dollars.abs() * 100.0).round() as u64;
    let sign = if dollars < 0.0 && cents > 0 { "-" } else { "" };
    match cents {
        0..100_000 => format!("{sign}${}.{:02}", cents / 100, cents % 100),
        _ => format!("{sign}${}", grouped((cents + 50) / 100)),
    }
}

/// "0%", "under 1%", "99%", "100%". Says 100% only when nothing is left.
pub fn percent(part: f64) -> String {
    if !part.is_finite() {
        return format!("{UNKNOWN}%");
    }
    if part <= 0.0 {
        return "0%".to_owned();
    }
    // 0.29 is a little less than 29 hundredths as a float.
    match (part * 100.0 + 1e-4) as u64 {
        0 => "under 1%".to_owned(),
        whole => format!("{}%", grouped(if part < 1.0 { whole.min(99) } else { whole })),
    }
}

/// "0s", "under 1s", "12s", "3m 05s", "1h 20m", "2d 3h", "120 days".
pub fn duration(ms: Millis) -> String {
    if !ms.is_finite() {
        return UNKNOWN.to_owned();
    }
    if ms > 0.0 && ms < SECOND {
        return "under 1s".to_owned();
    }
    let seconds = (ms.max(0.0) / SECOND) as u64;
    let (minutes, hours, days) = (seconds / 60, seconds / 3_600, seconds / 86_400);
    match seconds {
        0..60 => format!("{seconds}s"),
        60..3_600 => format!("{minutes}m {:02}s", seconds % 60),
        3_600..86_400 => format!("{hours}h {:02}m", minutes % 60),
        86_400..8_640_000 => format!("{days}d {}h", hours % 24),
        _ => format!("{} days", grouped(days)),
    }
}

/// How long ago something was, in the largest unit that fits.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Age {
    /// Under a minute, or in the future because a clock was set back.
    Now,
    Minutes(u64),
    Hours(u64),
    Days(u64),
}

impl Age {
    pub fn of(then: Millis, now: Millis) -> Self {
        let past = now - then;
        // Not a number compares false everywhere and ends up in the last arm.
        match past {
            MINUTE..HOUR => Self::Minutes((past / MINUTE) as u64),
            HOUR..DAY => Self::Hours((past / HOUR) as u64),
            DAY.. => Self::Days((past / DAY) as u64),
            _ => Self::Now,
        }
    }

    /// Milliseconds until the age of this moment reads differently.
    pub fn next_change(then: Millis, now: Millis) -> Millis {
        let past = now - then;
        let unit = match Self::of(then, now) {
            Self::Now => return if past.is_finite() { MINUTE - past } else { DAY },
            Self::Minutes(_) => MINUTE,
            Self::Hours(_) => HOUR,
            Self::Days(_) => DAY,
        };
        unit - past % unit
    }
}

/// "now", "5m ago", "3h ago", "2d ago", "3w ago", "4mo ago", "2y ago".
pub fn ago(then: Millis, now: Millis) -> String {
    match Age::of(then, now) {
        Age::Now => "now".to_owned(),
        Age::Minutes(minutes) => format!("{minutes}m ago"),
        Age::Hours(hours) => format!("{hours}h ago"),
        Age::Days(days @ ..14) => format!("{days}d ago"),
        Age::Days(days @ 14..61) => format!("{}w ago", days / 7),
        Age::Days(days @ 61..365) => format!("{}mo ago", days * 12 / 365),
        Age::Days(days) => format!("{}y ago", days / 365),
    }
}

/// The widest text a number may grow to without a new digit before the point,
/// with room for two: "$3.20" gives "$00.00", "7% of context" gives "00% of context".
pub fn widest(text: &str) -> String {
    let start = text.len() - text.trim_start_matches('$').len();
    let digits = text[start..].bytes().take_while(u8::is_ascii_digit).count();
    let zeros = text.chars().map(|c| if c.is_ascii_digit() { '0' } else { c });
    if digits != 1 {
        return zeros.collect();
    }
    let mut wide: String = zeros.collect();
    wide.insert(start, '0');
    wide
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn groups_thousands() {
        assert_eq!([0, 999, 1_000, 1_234_567].map(grouped), ["0", "999", "1,000", "1,234,567"]);
        assert_eq!(grouped(u64::MAX), "18,446,744,073,709,551,615");
    }

    #[test]
    fn counts_with_the_right_plural() {
        assert_eq!(
            [0, 1, 2, 1_240].map(|n| count(n, "step", "steps")),
            ["0 steps", "1 step", "2 steps", "1,240 steps"]
        );
    }

    #[test]
    fn tokens_shorten_and_never_round_up_a_unit() {
        assert_eq!([0.0, 1.0, 1_240.0, 9_999.0].map(tokens), ["0", "1", "1,240", "9,999"]);
        assert_eq!([10_000.0, 12_449.0, 99_999.0, 284_300.0].map(tokens), ["10k", "12.4k", "99.9k", "284k"]);
        assert_eq!([999_999.0, 1e6, 1_250_000.0, 999_999_999.0].map(tokens), ["999k", "1M", "1.2M", "999M"]);
        assert_eq!([1e9, 5e12].map(tokens), ["1B", "5,000B"]);
        assert_eq!([f64::NAN, f64::INFINITY, -5.0].map(tokens), ["?", "?", "0"]);
    }

    #[test]
    fn money_shows_cents_until_they_do_not_matter() {
        assert_eq!(
            [0.0, 0.004, 0.0099, 0.01, 3.2].map(money),
            ["$0.00", "under $0.01", "under $0.01", "$0.01", "$3.20"]
        );
        assert_eq!([0.999, 999.994, 999.996, 1_239.5].map(money), ["$1.00", "$999.99", "$1,000", "$1,240"]);
        assert_eq!([-1.2, -0.001].map(money), ["-$1.20", "$0.00"]);
        assert_eq!([f64::NAN, f64::INFINITY].map(money), ["$?", "$?"]);
    }

    #[test]
    fn percent_is_full_only_when_full() {
        assert_eq!([0.0, 0.001, 0.01, 0.5, 0.996].map(percent), ["0%", "under 1%", "1%", "50%", "99%"]);
        assert_eq!([0.999_999_999, 1.0, 1.5, -0.2].map(percent), ["99%", "100%", "150%", "0%"]);
        assert_eq!(percent(f64::NAN), "?%");
        for whole in 1..=100_u32 {
            let part = whole as f32 / 100.0;
            assert_eq!(percent(f64::from(part)), format!("{whole}%"));
            assert_eq!(percent(f64::from(whole) / 100.0), format!("{whole}%"));
        }
    }

    #[test]
    fn durations_keep_two_units() {
        assert_eq!([0.0, 400.0, 12_900.0, 185_000.0].map(duration), ["0s", "under 1s", "12s", "3m 05s"]);
        assert_eq!([HOUR - 1.0, 80.0 * MINUTE, DAY - 1.0].map(duration), ["59m 59s", "1h 20m", "23h 59m"]);
        assert_eq!([DAY, 51.0 * HOUR, 120.0 * DAY].map(duration), ["1d 0h", "2d 3h", "120 days"]);
        assert_eq!([-5.0, f64::NAN, f64::INFINITY].map(duration), ["0s", "?", "?"]);
    }

    #[test]
    fn ages_use_the_largest_unit() {
        let day = |days: f64| ago(0.0, days * DAY);
        assert_eq!(
            [0.0, 59_999.0, MINUTE, HOUR, DAY - 1.0].map(|now| ago(0.0, now)),
            ["now", "now", "1m ago", "1h ago", "23h ago"]
        );
        assert_eq!([1.0, 13.0, 14.0, 60.0].map(day), ["1d ago", "13d ago", "2w ago", "8w ago"]);
        assert_eq!([61.0, 364.0, 365.0, 800.0].map(day), ["2mo ago", "11mo ago", "1y ago", "2y ago"]);
    }

    #[test]
    fn a_clock_set_back_reads_as_now() {
        assert_eq!(ago(DAY, 0.0), "now");
        assert_eq!(ago(f64::NAN, 0.0), "now");
        assert_eq!(Age::next_change(DAY, 0.0), DAY + MINUTE);
        assert_eq!(Age::next_change(f64::NAN, 0.0), DAY);
    }

    #[test]
    fn the_next_change_is_exactly_when_the_age_turns() {
        for now in [0.0, 1.0, 59_000.0, MINUTE, 61.5 * SECOND, 59.9 * MINUTE, HOUR, 5.5 * HOUR, DAY, 9.3 * DAY] {
            let wait = Age::next_change(0.0, now);
            assert!(wait > 0.0);
            assert_eq!(Age::of(0.0, now), Age::of(0.0, now + wait - 1.0), "{now}");
            assert_ne!(Age::of(0.0, now), Age::of(0.0, now + wait + 1.0), "{now}");
        }
    }

    #[test]
    fn room_is_kept_for_one_more_digit() {
        assert_eq!(widest("$3.20"), "$00.00");
        assert_eq!(widest("$12.45"), "$00.00");
        assert_eq!(widest("7% of context"), "00% of context");
        assert_eq!(widest("100% of context"), "000% of context");
        assert_eq!(widest("under $0.01"), "under $0.00");
        assert_eq!(widest(""), "");
    }
}
