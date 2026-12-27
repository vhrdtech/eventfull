//! Ticks of a clock as nanoseconds, for formats whose times are whole numbers.

use core::time::Duration;
use eventfull_export_api::{Clock, Ratio};

/// The times of one run, as whole nanoseconds.
#[derive(Debug, Clone, Copy)]
pub struct Times {
    /// Nanoseconds a tick, as a fraction without a common divisor.
    num: i128,
    den: i128,
    /// The tick the run starts at.
    start: i64,
    /// Nanoseconds from the Unix epoch to tick 0.
    wall_zero: Option<i64>,
}

impl Times {
    /// The times of what lies on `clock`.
    pub fn of(clock: Clock) -> Self {
        let Ratio { num, den } = clock.ticks_per_second;
        let (nanos, ticks) = (Duration::from_secs(1).as_nanos() * u128::from(den), u128::from(num));
        let common = gcd(nanos, ticks).max(1);
        // a product of 30 and 64 bits, and a number of 64 bits
        let part = |value: u128| i128::try_from(value / common).unwrap_or(i128::MAX);
        Self {
            num: part(nanos),
            den: part(ticks).max(1),
            start: clock.start,
            wall_zero: clock.wall_zero,
        }
    }

    /// Whether every tick is a whole number of nanoseconds.
    pub const fn is_exact(&self) -> bool {
        self.den == 1
    }

    /// Whether the clock has a date.
    pub const fn has_date(&self) -> bool {
        self.wall_zero.is_some()
    }

    /// `ticks` in nanoseconds, a half rounded up; none where they are beyond 64 bits.
    // spirit-level: allow(exact-units-quantity) columns of files take plain i64 nanoseconds, exact_units has no i128 to compute in
    fn nanos(&self, ticks: i128) -> Option<i64> {
        let twice = ticks.checked_mul(self.num)?.checked_mul(2)?.checked_add(self.den)?;
        i64::try_from(twice.div_euclid(self.den.checked_mul(2)?)).ok()
    }

    /// From the start of the run to `tick`; none beyond 64 bits.
    pub fn since_start(&self, tick: i64) -> Option<i64> {
        self.between(self.start, tick)
    }

    /// From tick `from` to tick `to`; none beyond 64 bits.
    pub fn between(&self, from: i64, to: i64) -> Option<i64> {
        self.nanos(i128::from(to) - i128::from(from))
    }

    /// From the Unix epoch to `tick`; none for a clock without a date too.
    pub fn since_epoch(&self, tick: i64) -> Option<i64> {
        self.nanos(tick.into())?.checked_add(self.wall_zero?)
    }

    /// From the Unix epoch to the start of the run.
    pub fn start_since_epoch(&self) -> Option<i64> {
        self.since_epoch(self.start)
    }
}

/// The greatest common divisor.
fn gcd(mut a: u128, mut b: u128) -> u128 {
    while b != 0 {
        (a, b) = (b, a % b);
    }
    a
}

#[cfg(test)]
mod tests {
    use super::*;

    fn times(num: u64, den: u64, start: i64) -> Times {
        Times::of(Clock { ticks_per_second: Ratio { num, den }, start, wall_zero: Some(7) })
    }

    #[test]
    fn whole_nanoseconds_are_exact() {
        let micros = times(1_000_000, 1, 1_000_000);
        assert!(micros.is_exact());
        assert_eq!(micros.since_start(1_250_001), Some(250_001_000));
        assert_eq!(micros.since_start(0), Some(-1_000_000_000));
        assert_eq!(micros.since_epoch(1), Some(1_007));
    }

    #[test]
    fn a_part_of_a_nanosecond_is_rounded_to_the_nearest() {
        let sound = times(48_000, 1, 0);
        assert!(!sound.is_exact());
        // 20833.33 and 41666.67
        assert_eq!((sound.since_start(1), sound.since_start(2)), (Some(20_833), Some(41_667)));
        assert_eq!(sound.since_start(-1), Some(-20_833));
    }

    #[test]
    fn a_time_past_64_bits_is_none() {
        assert_eq!(times(1, 1, i64::MAX).since_start(i64::MIN), None);
        assert_eq!(times(1, u64::MAX, 0).since_start(i64::MAX), None);
        assert_eq!(times(1_000_000_000, 1, 0).since_epoch(i64::MAX), None, "7 past the end");
    }
}
