//! The time as PollBear remembers it: whole milliseconds since 1970.

use std::time::{Duration, SystemTime, UNIX_EPOCH};

pub(crate) fn now_ms() -> u64 {
    to_ms(
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default(),
    )
}

/// A span in whole milliseconds, stopping at the largest number that fits.
pub(crate) fn to_ms(span: Duration) -> u64 {
    u64::try_from(span.as_millis()).unwrap_or(u64::MAX)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn spans_convert_without_wrapping() {
        assert_eq!(to_ms(Duration::from_secs(2)), 2_000);
        assert_eq!(to_ms(Duration::MAX), u64::MAX);
        // Some time after this was written, and long before the number runs out.
        assert!(now_ms() > 1_700_000_000_000);
    }
}
