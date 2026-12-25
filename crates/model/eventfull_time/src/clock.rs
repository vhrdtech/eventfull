//! Clocks: an identity, an origin, an exact rate and an exact resolution.

use alloc::string::String;
use core::fmt;

use exact_units::units::{Per, Second, Tick as TickUnit};
use exact_units::{Exact, Magnitude, MagnitudeOf, Ratio64, Rounded, Rounding};

use crate::arith::div_round;
use crate::tick::{Tick, Ticks};
#[cfg(feature = "shrink_wrap")]
use shrink_wrap::prelude::*;

/// Ticks per second of a clock, exact and positive.
pub type Rate = MagnitudeOf<Per<TickUnit, Second>>;

/// The shortest step a clock tells apart, in seconds, exact and at least one tick.
pub type Resolution = MagnitudeOf<Second>;

/// Stable identity of a clock across files and runs.
///
/// Made like a track key: the API root and the resource path of the thing that counts, plus an epoch such as a boot
/// count (ww_tape's `clock_key`). A device restart is a new clock with a new key.
#[cfg_attr(feature = "shrink_wrap", derive_shrink_wrap(borrowed, owned(feature = "std")))]
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct ClockKey(pub u64);

/// What tick 0 of a clock is, as an identity, never as a number.
///
/// On the wire an origin a later version adds doesn't decode (`no_future_version`), so the enum is the same with and
/// without the `shrink_wrap` feature.
#[cfg_attr(feature = "shrink_wrap", derive_shrink_wrap(borrowed, owned(feature = "std"), ww_repr = u4, no_future_version))]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ClockOrigin {
    /// A counter with no known start.
    Free,
    /// A device's boot; the boot count is the epoch in the clock's key.
    Boot,
    /// The Unix epoch, 1970-01-01T00:00:00 UTC.
    UnixEpoch,
    /// The start of a media file or stream (its time base).
    MediaStart,
    /// The start of the producer's run.
    RunStart,
    /// The next epoch of a counter: tick 0 is fixed by an exact offset map to the previous epoch's clock, see
    /// [EpochChain](crate::EpochChain).
    Epoch,
    /// None: the clock counts places in an order, such as the rows of a table, and no time. It has no rate and no
    /// resolution, and no map leads to or from it.
    #[cfg_attr(feature = "shrink_wrap", since = "w1.2")]
    Order,
}

impl ClockOrigin {
    /// Whether a clock of this origin counts time: all but [Self::Order] do.
    pub fn counts_time(self) -> bool {
        self != Self::Order
    }
}

/// Why a clock was refused.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ClockError {
    /// The rate is not a fraction of two `u64`s (π in it, or a part past `u64`).
    RateNotRational,
    /// The resolution is under one tick (`resolution · rate < 1`), or the product can't be formed.
    ResolutionUnderTick,
    /// A clock of [ClockOrigin::Order] has no rate and no resolution: a record of one holds 1 for each.
    OrderRate,
}

impl fmt::Display for ClockError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::RateNotRational => f.write_str("clock rate is not a fraction of two u64"),
            Self::ResolutionUnderTick => f.write_str("clock resolution is under one tick"),
            Self::OrderRate => f.write_str("a clock that counts places has no rate and no resolution"),
        }
    }
}

impl core::error::Error for ClockError {}

/// A clock: what the ticks of the tracks on it count.
///
/// Wall time is one more clock (origin [ClockOrigin::UnixEpoch], rate 10⁹/1). How clocks relate is said only by
/// [ClockMap](crate::ClockMap)s.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Clock {
    key: ClockKey,
    origin: ClockOrigin,
    /// None for a clock of [ClockOrigin::Order]
    pace: Option<Pace>,
    label: String,
}

/// How a clock counts time.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Pace {
    rate: Rate,
    resolution: Resolution,
    /// `rate` as a fraction, for the integer conversions.
    per_second: Ratio64,
}

impl Clock {
    /// What a record of a clock of [ClockOrigin::Order] holds for its rate: a filler, never a rate.
    pub(crate) const ORDER_RATE: Rate = Rate::new(Magnitude::ONE);
    /// What a record of a clock of [ClockOrigin::Order] holds for its resolution: a filler, never a resolution.
    pub(crate) const ORDER_RESOLUTION: Resolution = Resolution::new(Magnitude::ONE);

    /// A clock that counts places in an order, such as the rows of a table, and no time.
    pub fn order(key: ClockKey, label: String) -> Self {
        Self { key, origin: ClockOrigin::Order, pace: None, label }
    }

    /// A clock, refused where the rate is not a fraction of two `u64`s or the resolution is under one tick; one of
    /// [ClockOrigin::Order], which has neither, where they are not both 1.
    pub fn new(key: ClockKey, origin: ClockOrigin, rate: Rate, resolution: Resolution, label: String) -> Result<Self, ClockError> {
        if !origin.counts_time() {
            let filled = (rate, resolution) == (Self::ORDER_RATE, Self::ORDER_RESOLUTION);
            return if filled {
                Ok(Self::order(key, label))
            } else {
                Err(ClockError::OrderRate)
            };
        }
        let per_second = rate.to_ratio64().ok_or(ClockError::RateNotRational)?;
        if !resolution_ok(rate.magnitude(), resolution.magnitude()) {
            return Err(ClockError::ResolutionUnderTick);
        }
        Ok(Self {
            key,
            origin,
            pace: Some(Pace { rate, resolution, per_second }),
            label,
        })
    }

    /// A clock whose resolution is one tick.
    pub fn with_tick_resolution(key: ClockKey, origin: ClockOrigin, rate: Rate, label: String) -> Result<Self, ClockError> {
        #[expect(
            clippy::map_err_ignore,
            reason = "a positive magnitude's reciprocal fails only past the exponent range: a rate with a part past u64"
        )]
        let resolution = Resolution::new(rate.magnitude().checked_recip().map_err(|_| ClockError::RateNotRational)?);
        Self::new(key, origin, rate, resolution, label)
    }

    /// Stable identity.
    pub fn key(&self) -> ClockKey {
        self.key
    }

    /// What tick 0 is.
    pub fn origin(&self) -> ClockOrigin {
        self.origin
    }

    /// Ticks per second; none for a clock that counts places.
    pub fn rate(&self) -> Option<Rate> {
        self.pace.map(|p| p.rate)
    }

    /// Shortest step the clock tells apart; none for a clock that counts places.
    pub fn resolution(&self) -> Option<Resolution> {
        self.pace.map(|p| p.resolution)
    }

    /// Ticks per second as a fraction of two `u64`s; none for a clock that counts places.
    pub fn ticks_per_second(&self) -> Option<Ratio64> {
        self.pace.map(|p| p.per_second)
    }

    /// A name for people.
    pub fn label(&self) -> &str {
        &self.label
    }

    /// This clock under the key `key`: what a store calls it where runs define one key as different clocks.
    #[must_use]
    pub fn with_key(self, key: ClockKey) -> Self {
        Self { key, ..self }
    }

    /// `ticks` in seconds, exactly; `None` past `i128`, as here below for a clock that counts places.
    pub fn seconds(&self, ticks: Ticks) -> Option<Exact<Second>> {
        let (num, den) = self.ticks_per_second()?.parts();
        Exact::checked_new(i128::from(ticks.0).checked_mul(i128::from(den))?, u128::from(num))
    }

    /// Ticks in `s` seconds, rounded by `r`; `None` past `i64`.
    pub fn ticks_in(&self, s: Exact<Second>, r: Rounding) -> Option<Ticks> {
        let f = s.get();
        let (neg, num, den) = (f.is_negative(), f.abs().numer()?, f.denom()?);
        let (rn, rd) = self.ticks_per_second()?.parts();
        let n = i128::try_from(num.checked_mul(u128::from(rn))?).ok()?;
        let d = i128::try_from(den.checked_mul(u128::from(rd))?).ok()?;
        let q = div_round(if neg { n.checked_neg()? } else { n }, d, r)?;
        i64::try_from(q).ok().map(Ticks)
    }

    /// `tick` in seconds from tick 0, rounded to the digits the clock's resolution gives (`12.35 ms` on a 32 kHz
    /// crystal); `None` past `i128`.
    pub fn display(&self, tick: Tick, r: Rounding) -> Option<Rounded<Second>> {
        self.seconds(Ticks(tick.0))?.rounded_to(self.resolution()?, r)
    }

    /// `ticks` in seconds rounded to a whole number of `10^decade` seconds, for a ruler level.
    pub fn display_at(&self, ticks: Ticks, decade: i32, r: Rounding) -> Option<Rounded<Second>> {
        Some(self.seconds(ticks)?.rounded_at(decade, r))
    }
}

/// Whether `resolution · rate >= 1`, exactly where both are rational, as ww_tape's describe set checks it.
fn resolution_ok(rate: Magnitude, resolution: Magnitude) -> bool {
    let Ok(ticks) = rate.checked_mul(resolution) else {
        return false;
    };
    match ticks.to_ratio() {
        Some((num, den)) => num >= den,
        // irrational (π in it) or too wide for u128: never exactly 1, so the approximation decides
        None => ticks.checked_to_f64().is_some_and(|t| t >= 1.0),
    }
}

#[cfg(test)]
mod tests {
    use alloc::{borrow::ToOwned, string::ToString};

    use super::*;

    fn clock(num: u64, den: u64) -> Clock {
        Clock::with_tick_resolution(ClockKey(1), ClockOrigin::Free, Rate::new(Magnitude::ratio(num, den)), "c".to_owned())
            .expect("valid clock")
    }

    #[test]
    fn resolution_under_a_tick_is_refused() {
        let rate = Rate::new(Magnitude::ratio(1_000_000_000, 1));
        let fine = Resolution::new(Magnitude::ratio(1, 2_000_000_000));
        assert_eq!(
            Clock::new(ClockKey(1), ClockOrigin::Free, rate, fine, "ns".to_owned()),
            Err(ClockError::ResolutionUnderTick)
        );
        let crystal = Resolution::new(Magnitude::ratio(1, 32_768));
        assert!(Clock::new(ClockKey(1), ClockOrigin::Free, rate, crystal, "ns".to_owned()).is_ok());
    }

    #[test]
    fn a_clock_of_places_has_no_time() {
        let rows = Clock::order(ClockKey(1), "rows".to_owned());
        assert_eq!((rows.rate(), rows.resolution(), rows.ticks_per_second()), (None, None, None));
        assert_eq!(rows.seconds(Ticks(5)), None);
        assert_eq!(rows.ticks_in(Exact::<Second>::int(1), Rounding::Floor), None);
        assert!(rows.display(Tick(5), Rounding::NearestEven).is_none());
        assert!(rows.display_at(Ticks(5), 0, Rounding::NearestEven).is_none());
        let of = |rate: u64| {
            let rate = Rate::new(Magnitude::ratio(rate, 1));
            Clock::with_tick_resolution(ClockKey(1), ClockOrigin::Order, rate, "rows".to_owned())
        };
        assert_eq!(of(1), Ok(rows));
        assert_eq!(of(2), Err(ClockError::OrderRate));
    }

    #[test]
    fn camera_ticks_are_exact_seconds() {
        let c = clock(60_000, 1001);
        assert_eq!(c.seconds(Ticks(60_000)), Some(Exact::<Second>::int(1001)));
        assert_eq!(c.seconds(Ticks(1)), Some(Exact::<Second>::new(1001, 60_000)));
        assert_eq!(c.ticks_in(Exact::<Second>::int(1001), Rounding::Floor), Some(Ticks(60_000)));
        assert_eq!(c.ticks_in(Exact::<Second>::new(-1, 1), Rounding::Floor), Some(Ticks(-60)));
        assert_eq!(c.ticks_in(Exact::<Second>::new(-1, 1), Rounding::Ceil), Some(Ticks(-59)));
    }

    #[test]
    fn display_follows_the_resolution() {
        let rate = Rate::new(Magnitude::ratio(1_000_000_000, 1));
        let crystal = Resolution::new(Magnitude::ratio(1, 32_768));
        let c = Clock::new(ClockKey(1), ClockOrigin::Free, rate, crystal, "ns".to_owned()).expect("valid clock");
        let shown = c.display(Tick(12_345_678), Rounding::NearestEven).expect("fits");
        assert_eq!(shown.to_string(), "12.35 ms");
        let ruler = c.display_at(Ticks(12_345_678), -4, Rounding::NearestEven).expect("fits");
        assert_eq!(ruler.to_string(), "12.3 ms");
    }
}
