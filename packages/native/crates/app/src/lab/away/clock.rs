//! The user's time of day. The standard library only knows UTC.

use banyan_client::Millis;

const MINUTE: Millis = 60_000.0;
const DAY: Millis = 24.0 * 60.0 * MINUTE;

/// "14:05", and the weekday count only matters for spans longer than a day: "2 days ago, 14:05".
pub fn at(moment: Millis, now: Millis) -> String {
    let offset = offset(moment);
    let minutes = ((moment + offset) / MINUTE).floor().rem_euclid(24.0 * 60.0) as u32;
    let time = format!("{:02}:{:02}", minutes / 60, minutes % 60);
    let day = |at: Millis| ((at + offset) / DAY).floor();
    match (day(now) - day(moment)) as i64 {
        0 => time,
        1 => format!("yesterday {time}"),
        days if days > 1 => format!("{days} days ago {time}"),
        _ => format!("tomorrow {time}"),
    }
}

/// Reads "7:30", "07:30" or "7" as minutes after midnight.
pub fn parse(text: &str) -> Option<u32> {
    let text = text.trim();
    let (hours, minutes) = text.split_once([':', '.']).unwrap_or((text, "0"));
    let (hours, minutes) = (hours.parse::<u32>().ok()?, minutes.parse::<u32>().ok()?);
    (hours < 24 && minutes < 60).then_some(hours * 60 + minutes)
}

/// The last moment the user's clock showed this time.
pub fn last(minutes: u32, now: Millis) -> Millis {
    let offset = offset(now);
    let midnight = ((now + offset) / DAY).floor() * DAY - offset;
    let today = midnight + f64::from(minutes) * MINUTE;
    if today > now { today - DAY } else { today }
}

/// The next moment the user's clock will show this time.
pub fn next(minutes: u32, now: Millis) -> Millis {
    last(minutes, now) + DAY
}

/// Local time minus UTC.
#[cfg(windows)]
fn offset(at: Millis) -> Millis {
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn FileTimeToLocalFileTime(utc: *const u64, local: *mut u64) -> i32;
    }
    // Windows counts 100 ns ticks from 1601.
    let utc = (at as i64 + 11_644_473_600_000) as u64 * 10_000;
    let mut local = utc;
    // SAFETY: both pointers are to live, aligned values of the size FILETIME has.
    let converted = unsafe { FileTimeToLocalFileTime(&utc, &mut local) };
    if converted == 0 { 0.0 } else { (local as i64 - utc as i64) as Millis / 10_000.0 }
}

#[cfg(unix)]
fn offset(at: Millis) -> Millis {
    #[repr(C)]
    struct Tm {
        fields: [i32; 9],
        offset: core::ffi::c_long,
        zone: *const u8,
    }
    unsafe extern "C" {
        fn localtime_r(time: *const i64, out: *mut Tm) -> *mut Tm;
    }
    let time = (at / 1000.0) as i64;
    let mut out = Tm { fields: [0; 9], offset: 0, zone: std::ptr::null() };
    // SAFETY: `Tm` matches the layout of `struct tm` on Linux and macOS.
    let filled = unsafe { localtime_r(&time, &mut out) };
    if filled.is_null() { 0.0 } else { out.offset as Millis * 1000.0 }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_typed_time_is_found_before_and_after_now() {
        assert_eq!(parse("7"), Some(420));
        assert_eq!(parse(" 07:30 "), Some(450));
        assert_eq!((parse("24:00"), parse("7:60"), parse("soon")), (None, None, None));
        let now = 1_800_000_000_000.0;
        let past = last(450, now);
        assert!(past <= now && now - past < DAY);
        assert!(next(450, now) > now && at(past, now).ends_with("07:30"));
    }
}
