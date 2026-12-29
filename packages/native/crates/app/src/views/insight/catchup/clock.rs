//! The local day.

use banyan_client::Millis;

use crate::words;

const DAY: Millis = 86_400_000.0;

/// The last midnight on this computer's clock.
pub fn midnight(now: Millis) -> Millis {
    let offset = words::local_offset(now);
    ((now + offset) / DAY).floor() * DAY - offset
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
