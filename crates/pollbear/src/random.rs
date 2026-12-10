//! Random numbers without a dependency.
//!
//! The randomness comes from the standard library's hash seeds, which the
//! operating system supplies. That is plenty for an id that only has to be
//! unique, or for deciding whether to ask this time; it is not meant to be
//! unguessable.

use std::hash::{BuildHasher, Hasher};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

pub(crate) fn random_u64() -> u64 {
    static COUNTER: AtomicU64 = AtomicU64::new(0);
    // Each `RandomState` carries fresh keys seeded by the operating system.
    let mut hasher = std::collections::hash_map::RandomState::new().build_hasher();
    hasher.write_u64(COUNTER.fetch_add(1, Ordering::Relaxed));
    hasher.write_u128(
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos(),
    );
    hasher.finish()
}

/// A number from 0 up to, but not including, 1.
pub(crate) fn unit() -> f64 {
    // The top 53 bits fill a double's mantissa exactly.
    (random_u64() >> 11) as f64 / (1u64 << 53) as f64
}

/// A random version-4 UUID.
#[cfg(any(feature = "http", test))]
pub(crate) fn uuid_v4() -> String {
    let high = random_u64();
    let low = random_u64();
    let mut bytes = [0u8; 16];
    bytes[..8].copy_from_slice(&high.to_be_bytes());
    bytes[8..].copy_from_slice(&low.to_be_bytes());
    bytes[6] = (bytes[6] & 0x0f) | 0x40; // version 4
    bytes[8] = (bytes[8] & 0x3f) | 0x80; // RFC 4122 variant
    let hex: String = bytes.iter().map(|b| format!("{b:02x}")).collect();
    format!(
        "{}-{}-{}-{}-{}",
        &hex[0..8],
        &hex[8..12],
        &hex[12..16],
        &hex[16..20],
        &hex[20..32]
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashSet;

    #[test]
    fn ids_look_like_version_4_uuids_and_do_not_repeat() {
        let mut seen = HashSet::new();
        for _ in 0..2_000 {
            let id = uuid_v4();
            assert_eq!(id.len(), 36);
            let bytes = id.as_bytes();
            assert_eq!(bytes[14], b'4', "version nibble in {id}");
            assert!(
                matches!(bytes[19], b'8' | b'9' | b'a' | b'b'),
                "variant in {id}"
            );
            for (i, b) in bytes.iter().enumerate() {
                if matches!(i, 8 | 13 | 18 | 23) {
                    assert_eq!(*b, b'-');
                } else {
                    assert!(b.is_ascii_hexdigit());
                }
            }
            assert!(seen.insert(id), "duplicate id");
        }
    }

    #[test]
    fn unit_stays_in_range_and_spreads_out() {
        let rolls: Vec<f64> = (0..4_000).map(|_| unit()).collect();
        assert!(rolls.iter().all(|r| (0.0..1.0).contains(r)));
        // A fair source puts close to half below one half. These bounds are
        // nearly eight standard deviations wide, so a fair source passes.
        let low = rolls.iter().filter(|r| **r < 0.5).count();
        assert!((1_750..=2_250).contains(&low), "{low} of 4000 below 0.5");
    }
}
