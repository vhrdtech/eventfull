use std::fmt::{Debug, Formatter};
use std::ops::{Add, RangeInclusive, Sub};

/// Instant represent a point in time, stored in `i64` nanoseconds.
/// Enough to represent -294.47 to +294.47 years.
///
/// Signed integer is used to allow for prepending a bunch of events to a group of existing ones,
/// without shifting.
#[derive(Copy, Clone, PartialOrd, Ord, PartialEq, Eq)]
pub struct Instant(pub i64);

/// Duration between two instants, stored as `u64` nanoseconds.
#[derive(Copy, Clone, PartialOrd, Ord, PartialEq, Eq, Debug)]
pub struct Duration(pub u64);

impl Duration {
    pub fn ns(ns: u64) -> Self {
        Duration(ns)
    }

    pub fn us(us: u64) -> Self {
        Duration(us * 1_000)
    }

    pub fn ms(ms: u64) -> Self {
        Duration(ms * 1_000_000)
    }
}

impl Debug for Instant {
    fn fmt(&self, f: &mut Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}ns", self.0)
    }
}

impl Add<Duration> for Instant {
    type Output = Instant;

    fn add(self, dt: Duration) -> Self::Output {
        // TODO: Is it possible to implement better?
        let dt = i64::try_from(dt.0).unwrap();
        let instant = self.0.checked_add(dt).unwrap();
        Instant(instant)
    }
}

impl Sub<Instant> for Instant {
    type Output = Duration;

    fn sub(self, rhs: Instant) -> Self::Output {
        let dt = self.0 - rhs.0;
        if let Ok(duration) = u64::try_from(dt) {
            Duration(duration)
        } else {
            // TODO: Log negative duration?
            Duration(0)
        }
    }
}

/// Linearly remap a timestamp from time range to index range,
/// so that when `x <= from.start()` returns `to.start()` and when `x >= from.end()` returns `to.end()`.
pub fn remap_clamp(
    x: Instant,
    from: impl Into<RangeInclusive<Instant>>,
    to: impl Into<RangeInclusive<usize>>,
) -> usize {
    let from = from.into();
    let to = to.into();
    if x <= *from.start() {
        *to.start()
    } else if x >= *from.end() {
        *to.end()
    } else {
        let to_span = (to.end() - to.start()) as i64;
        let t = (to_span * (x.0 - from.start().0)) / (from.end().0 - from.start().0);
        usize::try_from(t).unwrap()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn remap_clamp_sanity() {
        assert_eq!(
            remap_clamp(Instant(-10), Instant(0)..=Instant(100), 0..=10),
            0
        );
        assert_eq!(
            remap_clamp(Instant(0), Instant(0)..=Instant(100), 0..=10),
            0
        );
        assert_eq!(
            remap_clamp(Instant(101), Instant(0)..=Instant(100), 0..=10),
            10
        );
        assert_eq!(
            remap_clamp(Instant(50), Instant(0)..=Instant(100), 0..=10),
            5
        );
        assert_eq!(
            remap_clamp(Instant(5), Instant(0)..=Instant(10), 0..=100),
            50
        );
    }
}
