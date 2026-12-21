//! `CLOCK_MONOTONIC`, the clock ALSA stamps blocks with when asked: the host clock on Linux.

use std::time::Duration;

use exact_units::Nanos;
use rustix::time::{ClockId, clock_gettime};

/// The time now.
pub(crate) fn now() -> Nanos<u64> {
    let time = clock_gettime(ClockId::Monotonic);
    since_boot(time.tv_sec, time.tv_nsec).unwrap_or(Nanos::new(0))
}

/// The time `whole` seconds and `part` nanoseconds after boot; `None` for the zero time ALSA gives a stream it could
/// not stamp, and for a time before boot.
pub(crate) fn since_boot(whole: i64, part: i64) -> Option<Nanos<u64>> {
    let whole = Duration::from_secs(u64::try_from(whole).ok()?);
    let time = whole.checked_add(Duration::from_nanos(u64::try_from(part).ok()?))?;
    let nanos = u64::try_from(time.as_nanos()).ok()?;
    (nanos > 0).then_some(Nanos::new(nanos))
}

#[cfg(test)]
mod tests {
    use exact_units::Nanos;

    use super::{now, since_boot};

    #[test]
    fn reads_times() {
        assert_eq!(since_boot(3, 5), Some(Nanos::new(3_000_000_005)));
        assert_eq!(since_boot(0, 0), None);
        assert_eq!(since_boot(-1, 0), None);
        assert!(now().get() > 0, "the monotonic clock runs from boot");
    }
}
