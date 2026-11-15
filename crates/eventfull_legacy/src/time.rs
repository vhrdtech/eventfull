use human_repr::HumanDuration;
use std::fmt::{Debug, Formatter};
use std::ops::{Add, RangeInclusive, Sub};

/// Instant represent a point in time, stored in `i64` nanoseconds.
/// Enough to represent -294.47 to +294.47 years.
///
/// Signed integer is used to allow for prepending a bunch of events to a group of existing ones,
/// without shifting.
#[derive(Copy, Clone, PartialOrd, Ord, PartialEq, Eq)]
pub struct Instant(pub i64);

impl Instant {
    pub fn ns(ns: i64) -> Instant {
        Instant(ns)
    }
}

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

    pub fn as_std_duration(&self) -> std::time::Duration {
        std::time::Duration::from_nanos(self.0)
    }
}

impl Debug for Instant {
    fn fmt(&self, f: &mut Formatter<'_>) -> std::fmt::Result {
        if f.alternate() {
            let secs = (self.0 as f32) / 1e9;
            write!(f, "{}", secs.human_duration())
        } else {
            write!(f, "{}ns", self.0)
        }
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

impl Instant {
    pub fn range(range: RangeInclusive<i64>) -> RangeInclusive<Instant> {
        Instant(*range.start())..=Instant(*range.end())
    }

    pub fn delta(instant: i64) -> RangeInclusive<Instant> {
        Instant(instant)..=Instant(instant)
    }
}
