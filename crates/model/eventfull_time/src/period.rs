//! Exact sample periods of fixed-rate series, in ticks of the track's clock.

use exact_units::units::{Per, Sample, Second};
use exact_units::{Index, MagnitudeOf, Ratio64, Rounding};

use crate::arith::{div_round, mul_slope, mul_slope_rounded};
use crate::clock::Clock;
use crate::tick::{Tick, Ticks};
#[cfg(feature = "shrink_wrap")]
use shrink_wrap::prelude::*;

/// Samples per second of a series, exact and positive.
pub type SampleRate = MagnitudeOf<Per<Sample, Second>>;

/// Ticks per sample, an exact positive fraction: 48 kHz on a 1 ns clock is `62500/3`.
#[cfg_attr(feature = "shrink_wrap", derive_shrink_wrap(borrowed, owned(feature = "std")))]
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Period(Ratio64);

impl Period {
    /// `ticks_per_sample` ticks per sample.
    pub fn new(ticks_per_sample: Ratio64) -> Self {
        Self(ticks_per_sample)
    }

    /// The period of `rate` on `clock`: the clock's ticks per second over samples per second. `None` where the
    /// quotient is not a fraction of two `u64`s, and on a clock that counts places.
    pub fn of_rate(clock: &Clock, rate: SampleRate) -> Option<Self> {
        let per_sample = Ratio64::of_magnitude(&rate.magnitude())?;
        clock.ticks_per_second()?.checked_div(per_sample).map(Period)
    }

    /// Ticks per sample.
    pub fn ticks_per_sample(self) -> Ratio64 {
        self.0
    }

    /// Ticks from sample 0 to sample `i`, exactly; `None` where that is not a whole tick or leaves `i64`.
    pub fn offset(self, i: u64) -> Option<Ticks> {
        let (whole, rem) = mul_slope(i128::from(i), self.0)?;
        if rem != 0 {
            return None;
        }
        i64::try_from(whole).ok().map(Ticks)
    }

    /// Ticks from sample 0 to sample `i`, rounded by `r`; `None` past `i64`.
    pub fn offset_rounded(self, i: u64, r: Rounding) -> Option<Ticks> {
        i64::try_from(mul_slope_rounded(i128::from(i), self.0, r)?).ok().map(Ticks)
    }

    /// The sample index at `d` ticks from sample 0, rounded by `r`: `Floor` gives the sample at or before, `Ceil`
    /// the one at or after. `None` before sample 0 or past `u64`.
    pub fn index_at(self, d: Ticks, r: Rounding) -> Option<u64> {
        let (num, den) = self.0.parts();
        let q = div_round(i128::from(d.0).checked_mul(i128::from(den))?, i128::from(num), r)?;
        u64::try_from(q).ok()
    }
}

/// Where the samples of a series segment sit: sample `i` is at `start + i · period`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct SeriesTiming {
    /// Tick of sample 0 of the segment.
    pub start: Tick,
    /// Ticks per sample.
    pub period: Period,
}

impl SeriesTiming {
    /// Tick of sample `i`, exactly; `None` where it is not a whole tick or leaves `i64`.
    pub fn tick_of(self, i: Index<Sample, u64>) -> Option<Tick> {
        self.start.checked_add(self.period.offset(i.get())?)
    }

    /// Tick of sample `i` rounded by `r`.
    pub fn tick_of_rounded(self, i: Index<Sample, u64>, r: Rounding) -> Option<Tick> {
        self.start.checked_add(self.period.offset_rounded(i.get(), r)?)
    }

    /// The sample at `t`, rounded by `r`; `None` before sample 0.
    pub fn index_at(self, t: Tick, r: Rounding) -> Option<Index<Sample, u64>> {
        self.period.index_at(t.checked_since(self.start)?, r).map(Index::new)
    }
}

#[cfg(test)]
mod tests {
    use alloc::borrow::ToOwned;

    use exact_units::Magnitude;

    use super::*;
    use crate::clock::{ClockKey, ClockOrigin, Rate};

    fn ns_clock() -> Clock {
        Clock::with_tick_resolution(ClockKey(1), ClockOrigin::Free, Rate::new(Magnitude::pow10(9)), "host".to_owned()).expect("valid clock")
    }

    #[test]
    fn audio_at_48_khz_on_a_ns_clock_is_exact() {
        let p = Period::of_rate(&ns_clock(), SampleRate::new(Magnitude::ratio(48_000, 1))).expect("fits");
        assert_eq!(p.ticks_per_sample().parts(), (62_500, 3));
        let s = SeriesTiming { start: Tick(1_000), period: p };
        assert_eq!(s.tick_of(Index::new(3)), Some(Tick(63_500)));
        assert_eq!(s.tick_of(Index::new(48_000)), Some(Tick(1_000_001_000)));
        assert_eq!(s.tick_of(Index::new(1)), None, "20833.3 ns is not a whole tick");
        assert_eq!(s.tick_of_rounded(Index::new(1), Rounding::Floor), Some(Tick(21_833)));
        assert_eq!(s.tick_of_rounded(Index::new(1), Rounding::Ceil), Some(Tick(21_834)));
        assert_eq!(s.index_at(Tick(21_833), Rounding::Floor).map(Index::get), Some(0));
        assert_eq!(s.index_at(Tick(21_834), Rounding::Floor).map(Index::get), Some(1));
        assert_eq!(s.index_at(Tick(999), Rounding::Floor), None);
    }
}
