//! `CLOCK_MONOTONIC`, the clock ALSA stamps blocks with when asked: the host clock on Linux.

use exact_units::Nanos;
use rustix::time::{ClockId, clock_gettime};

/// Nanoseconds in a second.
const NANOS_PER_SECOND: i128 = 1_000_000_000;

/// The time now.
pub(crate) fn now() -> Nanos<u64> {
    let time = clock_gettime(ClockId::Monotonic);
    nanos(time.tv_sec, time.tv_nsec).map_or(Nanos::new(0), |n| Nanos::new(u64::try_from(n).unwrap_or(0)))
}

/// A time in nanoseconds; `None` for the zero time ALSA gives a stream it could not stamp.
pub(crate) fn nanos(seconds: i64, nanoseconds: i64) -> Option<i128> {
    let nanos = i128::from(seconds) * NANOS_PER_SECOND + i128::from(nanoseconds);
    (nanos > 0).then_some(nanos)
}

#[cfg(test)]
mod tests {
    use super::{nanos, now};

    #[test]
    fn reads_times() {
        assert_eq!(nanos(3, 5), Some(3_000_000_005));
        assert_eq!(nanos(0, 0), None);
        assert!(now().get() > 0, "the monotonic clock runs from boot");
    }
}
