//! The local day. The standard library only knows UTC.

use banyan_client::Millis;

const DAY: Millis = 86_400_000.0;

/// The last midnight on this computer's clock.
pub fn midnight(now: Millis) -> Millis {
    let offset = offset(now);
    ((now + offset) / DAY).floor() * DAY - offset
}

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
    if converted == 0 { 0.0 } else { ((local as i64 - utc as i64) / 10_000) as Millis }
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
    fn midnight_is_within_the_last_day() {
        let now = 1_790_000_000_000.0;
        assert!((0.0..DAY).contains(&(now - midnight(now))));
        assert_eq!(midnight(midnight(now)), midnight(now));
    }
}
