//! Clock epochs: one long capture at fine ticks as clocks of `i64` ticks joined by exact offsets, read through one
//! wide coordinate.

use alloc::vec::Vec;
use core::fmt;

use exact_units::Exact;
use exact_units::units::Second;

use crate::clock::{Clock, ClockKey, ClockOrigin, Rate, Resolution};
use crate::map::ClockMap;
use crate::tick::{At, Tick, Ticks};

/// A tick of an epoch chain counted from tick 0 of its first epoch, in `i128`: past what an `i64` covers at fine
/// ticks (106 days at 1 ps).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default)]
pub struct WideTick(pub i128);

/// One epoch of a chain: its clock and where its tick 0 sits in the wide coordinate.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Epoch {
    /// The epoch's clock.
    pub clock: ClockKey,
    /// The wide tick of its tick 0.
    pub base: WideTick,
}

/// Why an epoch was refused.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EpochError {
    /// A later epoch's clock does not have origin [ClockOrigin::Epoch].
    NotAnEpoch(ClockKey),
    /// The clock's rate or resolution differs from the chain's.
    RateDiffers(ClockKey),
    /// The clock is already in the chain.
    Repeated(ClockKey),
    /// The link is not one exact offset from the new clock's tick 0 to the chain's last clock, to the end.
    NotAnOffset,
    /// The new epoch's tick 0 is not after the last epoch's.
    NotAfter,
    /// The wide coordinate leaves `i128`.
    Overflow,
}

impl fmt::Display for EpochError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NotAnEpoch(c) => write!(f, "clock {:#x} is not an epoch clock", c.0),
            Self::RateDiffers(c) => write!(f, "clock {:#x} has another rate or resolution than the chain", c.0),
            Self::Repeated(c) => write!(f, "clock {:#x} is already an epoch of the chain", c.0),
            Self::NotAnOffset => f.write_str("epoch link is not one exact offset from tick 0 on"),
            Self::NotAfter => f.write_str("epoch starts at or before the previous one"),
            Self::Overflow => f.write_str("wide tick leaves i128"),
        }
    }
}

impl core::error::Error for EpochError {}

/// Clocks of one counter joined end to end: epoch `k + 1`'s tick 0 is a tick of epoch `k`, by an exact offset map.
///
/// On the wire the chain is its clocks (every later one with origin [ClockOrigin::Epoch]) and one offset map per
/// link, from the new epoch's clock to the previous one: `b = b0 + a` from `a = 0` on, slope 1, error 0.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EpochChain {
    /// None where the first clock counts places: no epoch follows it
    rate: Option<Rate>,
    resolution: Option<Resolution>,
    epochs: Vec<Epoch>,
}

impl EpochChain {
    /// A chain of one epoch, `first`, its tick 0 at wide tick 0.
    pub fn new(first: &Clock) -> Self {
        Self {
            rate: first.rate(),
            resolution: first.resolution(),
            epochs: alloc::vec![Epoch { clock: first.key(), base: WideTick(0) }],
        }
    }

    /// The epochs, oldest first.
    pub fn epochs(&self) -> &[Epoch] {
        &self.epochs
    }

    fn last(&self) -> Epoch {
        *self.epochs.last().expect("a chain has its first epoch")
    }

    /// Add `clock` as the next epoch, joined by `link`, a map from `clock` to the chain's last clock.
    pub fn push(&mut self, clock: &Clock, link: &ClockMap) -> Result<(), EpochError> {
        self.check(clock)?;
        let last = self.last();
        let [s] = link.segments() else {
            return Err(EpochError::NotAnOffset);
        };
        let exact = s.a0() == Tick(0) && s.a1().is_none() && s.slope() == exact_units::Ratio64::ONE && s.error() == 0;
        if link.from() != clock.key() || link.to() != last.clock || !exact || link.is_one_way() {
            return Err(EpochError::NotAnOffset);
        }
        if s.b0() <= Tick(0) {
            return Err(EpochError::NotAfter);
        }
        let base = last.base.0.checked_add(i128::from(s.b0().0)).ok_or(EpochError::Overflow)?;
        self.epochs.push(Epoch { clock: clock.key(), base: WideTick(base) });
        Ok(())
    }

    /// Add `clock` as the next epoch, its tick 0 at `start` of the chain's last clock, and return the link map to
    /// write beside it.
    pub fn extend(&mut self, clock: &Clock, start: Tick) -> Result<ClockMap, EpochError> {
        let link = ClockMap::offset(clock.key(), self.last().clock, Tick(0), start);
        self.push(clock, &link)?;
        Ok(link)
    }

    fn check(&self, clock: &Clock) -> Result<(), EpochError> {
        let key = clock.key();
        if clock.origin() != ClockOrigin::Epoch {
            return Err(EpochError::NotAnEpoch(key));
        }
        if clock.rate() != self.rate || clock.resolution() != self.resolution {
            return Err(EpochError::RateDiffers(key));
        }
        if self.epochs.iter().any(|e| e.clock == key) {
            return Err(EpochError::Repeated(key));
        }
        Ok(())
    }

    /// `at` in the wide coordinate; `None` for a clock not in the chain.
    pub fn to_wide(&self, at: At) -> Option<WideTick> {
        let e = self.epochs.iter().find(|e| e.clock == at.clock)?;
        e.base.0.checked_add(i128::from(at.tick.0)).map(WideTick)
    }

    /// `w` on the newest epoch whose tick 0 is at or before it; `None` before the first epoch's tick 0 by more than
    /// an `i64`, or past the newest epoch's range.
    pub fn at(&self, w: WideTick) -> Option<At> {
        let i = self.epochs.partition_point(|e| e.base <= w);
        let e = self.epochs.get(i.saturating_sub(1))?;
        let tick = i64::try_from(w.0.checked_sub(e.base.0)?).ok()?;
        Some(At::new(e.clock, Tick(tick)))
    }

    /// `w` in seconds from the first epoch's tick 0, exactly; `None` past `i128`.
    pub fn seconds(&self, w: WideTick) -> Option<Exact<Second>> {
        let (num, den) = self.rate?.to_ratio64()?.parts();
        Exact::checked_new(w.0.checked_mul(i128::from(den))?, u128::from(num))
    }

    /// Ticks from `earlier` to `later`, `None` past `i64`.
    pub fn ticks_between(earlier: WideTick, later: WideTick) -> Option<Ticks> {
        i64::try_from(later.0.checked_sub(earlier.0)?).ok().map(Ticks)
    }
}

#[cfg(test)]
mod tests {
    use alloc::borrow::ToOwned;

    use exact_units::Magnitude;

    use super::*;

    fn ps_clock(key: u64, origin: ClockOrigin) -> Clock {
        Clock::with_tick_resolution(ClockKey(key), origin, Rate::new(Magnitude::pow10(12)), "ps".to_owned()).expect("valid")
    }

    #[test]
    fn a_year_at_picoseconds_reads_through_epochs() {
        let first = ps_clock(1, ClockOrigin::RunStart);
        let mut chain = EpochChain::new(&first);
        // each epoch starts 100 days into the previous one: 8.64e18 ps
        let day_ps = 86_400 * 1_000_000_000_000_i64;
        let mut keys = alloc::vec![1];
        for k in 2..=4 {
            let link = chain.extend(&ps_clock(k, ClockOrigin::Epoch), Tick(100 * day_ps)).expect("next epoch");
            assert_eq!((link.from(), link.to()), (ClockKey(k), ClockKey(*keys.last().expect("one"))));
            keys.push(k);
        }
        let end = At::new(ClockKey(4), Tick(5 * day_ps));
        let w = chain.to_wide(end).expect("in the chain");
        assert_eq!(w, WideTick(i128::from(day_ps) * 305));
        assert_eq!(chain.at(w), Some(end));
        assert_eq!(chain.seconds(w), Some(Exact::<Second>::int(305 * 86_400)));
        // a tick of epoch 2 past the start of epoch 3 reads back on epoch 3
        let late = chain.to_wide(At::new(ClockKey(2), Tick(101 * day_ps))).expect("in the chain");
        assert_eq!(chain.at(late), Some(At::new(ClockKey(3), Tick(day_ps))));
        assert_eq!(chain.at(WideTick(-1)), Some(At::new(ClockKey(1), Tick(-1))));
    }

    #[test]
    fn only_exact_offsets_join_epochs() {
        let mut chain = EpochChain::new(&ps_clock(1, ClockOrigin::Free));
        assert_eq!(chain.extend(&ps_clock(2, ClockOrigin::Free), Tick(10)), Err(EpochError::NotAnEpoch(ClockKey(2))));
        let next = ps_clock(2, ClockOrigin::Epoch);
        assert_eq!(chain.extend(&next, Tick(0)), Err(EpochError::NotAfter));
        let stretched = ClockMap::new(
            ClockKey(2),
            ClockKey(1),
            alloc::vec![
                crate::MapSegment::new(Tick(0), None, Tick(10), exact_units::Ratio64::new(2, 1).expect("non-zero"), 0).expect("non-empty")
            ],
        )
        .expect("valid");
        assert_eq!(chain.push(&next, &stretched), Err(EpochError::NotAnOffset));
        let ns =
            Clock::with_tick_resolution(ClockKey(3), ClockOrigin::Epoch, Rate::new(Magnitude::pow10(9)), "ns".to_owned()).expect("valid");
        assert_eq!(chain.extend(&ns, Tick(10)), Err(EpochError::RateDiffers(ClockKey(3))));
        assert!(chain.extend(&next, Tick(10)).is_ok());
        assert_eq!(chain.extend(&next, Tick(10)), Err(EpochError::Repeated(ClockKey(2))));
    }
}
