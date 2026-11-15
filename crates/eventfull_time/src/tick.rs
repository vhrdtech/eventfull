//! Ticks on a clock: points ([Tick], [At]), amounts ([Ticks]) and half-open spans ([TickSpan]).

use core::fmt;

use crate::clock::ClockKey;
#[cfg(feature = "shrink_wrap")]
use shrink_wrap::prelude::*;

/// A point on a clock, in its ticks; signed, so data may come before tick 0.
///
/// Which clock is said by the context (a track names its clock) or by [At]. At 1 GHz an `i64` spans 292 years;
/// longer captures at fine ticks use [EpochChain](crate::EpochChain)s.
#[cfg_attr(feature = "shrink_wrap", derive_shrink_wrap(borrowed, owned(feature = "std")))]
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default)]
pub struct Tick(pub i64);

/// An amount of ticks on one clock: the difference of two [Tick]s.
#[cfg_attr(feature = "shrink_wrap", derive_shrink_wrap(borrowed, owned(feature = "std")))]
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default)]
pub struct Ticks(pub i64);

impl Tick {
    /// `self + d`, `None` past `i64`.
    #[must_use]
    pub fn checked_add(self, d: Ticks) -> Option<Tick> {
        self.0.checked_add(d.0).map(Tick)
    }

    /// `self - d`, `None` past `i64`.
    #[must_use]
    pub fn checked_sub(self, d: Ticks) -> Option<Tick> {
        self.0.checked_sub(d.0).map(Tick)
    }

    /// `self - earlier` as an amount, `None` past `i64`.
    #[must_use]
    pub fn checked_since(self, earlier: Tick) -> Option<Ticks> {
        self.0.checked_sub(earlier.0).map(Ticks)
    }
}

impl Ticks {
    /// `self + d`, `None` past `i64`.
    #[must_use]
    pub fn checked_add(self, d: Ticks) -> Option<Ticks> {
        self.0.checked_add(d.0).map(Ticks)
    }

    /// `self - d`, `None` past `i64`.
    #[must_use]
    pub fn checked_sub(self, d: Ticks) -> Option<Ticks> {
        self.0.checked_sub(d.0).map(Ticks)
    }
}

/// Why two points don't combine.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TimeError {
    /// The points are on different clocks; only a [ClockMap](crate::ClockMap) relates them.
    ClockMismatch {
        /// Clock of the left operand.
        left: ClockKey,
        /// Clock of the right operand.
        right: ClockKey,
    },
    /// The result leaves `i64`.
    Overflow,
}

impl fmt::Display for TimeError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            TimeError::ClockMismatch { left, right } => {
                write!(f, "clock {:#x} and clock {:#x} don't mix without a map", left.0, right.0)
            }
            TimeError::Overflow => f.write_str("ticks leave i64"),
        }
    }
}

impl core::error::Error for TimeError {}

/// A point on a named clock.
///
/// `At - At` is an amount, `At + Ticks` is a point, `At + At` does not exist. Points on different clocks don't mix.
#[cfg_attr(feature = "shrink_wrap", derive_shrink_wrap(borrowed, owned(feature = "std")))]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct At {
    /// The clock the tick counts.
    pub clock: ClockKey,
    /// The tick on it.
    pub tick: Tick,
}

impl At {
    /// `tick` on `clock`.
    pub fn new(clock: ClockKey, tick: Tick) -> At {
        At { clock, tick }
    }

    /// `self + d` on the same clock.
    pub fn checked_add(self, d: Ticks) -> Result<At, TimeError> {
        let tick = self.tick.checked_add(d).ok_or(TimeError::Overflow)?;
        Ok(At { tick, ..self })
    }

    /// `self - earlier`, refused for points on different clocks.
    pub fn checked_since(self, earlier: At) -> Result<Ticks, TimeError> {
        if self.clock != earlier.clock {
            return Err(TimeError::ClockMismatch { left: self.clock, right: earlier.clock });
        }
        self.tick.checked_since(earlier.tick).ok_or(TimeError::Overflow)
    }
}

/// A half-open span `[start, end)` of ticks on one clock; an instant is `start == end`. On the wire a span with
/// `end < start` doesn't decode.
#[cfg_attr(feature = "shrink_wrap", derive_shrink_wrap(borrowed, owned(feature = "std"), validate = TickSpan::validate))]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct TickSpan {
    start: Tick,
    end: Tick,
}

impl TickSpan {
    #[cfg(feature = "shrink_wrap")]
    fn validate(&self) -> Result<(), shrink_wrap::Error> {
        match self.start <= self.end {
            true => Ok(()),
            false => Err(shrink_wrap::Error::SubtypeOutOfRange),
        }
    }

    /// `[start, end)`, `None` for `end < start`.
    pub fn new(start: Tick, end: Tick) -> Option<TickSpan> {
        (start <= end).then_some(TickSpan { start, end })
    }

    /// The instant at `t`: `[t, t)`.
    pub fn instant(t: Tick) -> TickSpan {
        TickSpan { start: t, end: t }
    }

    /// First tick of the span.
    pub fn start(self) -> Tick {
        self.start
    }

    /// First tick after the span.
    pub fn end(self) -> Tick {
        self.end
    }

    /// `end - start`, `None` past `i64`.
    pub fn len(self) -> Option<Ticks> {
        self.end.checked_since(self.start)
    }

    /// Whether the span is an instant.
    pub fn is_instant(self) -> bool {
        self.start == self.end
    }

    /// Whether `t` is in `[start, end)`; an instant holds its own tick.
    pub fn contains(self, t: Tick) -> bool {
        if self.is_instant() {
            t == self.start
        } else {
            self.start <= t && t < self.end
        }
    }

    /// Whether an item spanning `self` shows in the query `q`: they share a tick, or `self` is an instant inside
    /// `q`, or `q` is an instant inside `self`.
    pub fn overlaps(self, q: TickSpan) -> bool {
        match (self.is_instant(), q.is_instant()) {
            (true, true) => self.start == q.start,
            (true, false) => q.contains(self.start),
            (false, true) => self.contains(q.start),
            (false, false) => self.start < q.end && q.start < self.end,
        }
    }

    /// The ticks both spans hold, `None` where they share none; two spans that only touch give the instant there.
    pub fn intersect(self, other: TickSpan) -> Option<TickSpan> {
        TickSpan::new(self.start.max(other.start), self.end.min(other.end))
    }

    /// The smallest span holding both.
    pub fn hull(self, other: TickSpan) -> TickSpan {
        TickSpan { start: self.start.min(other.start), end: self.end.max(other.end) }
    }
}

/// A span on a named clock: what a result covers, what an input was read over, what a pointer layer replaces.
#[cfg_attr(feature = "shrink_wrap", derive_shrink_wrap(borrowed, owned(feature = "std")))]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct ClockSpan {
    /// The clock the span counts.
    pub clock: ClockKey,
    pub span: TickSpan,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn points_on_two_clocks_dont_mix() {
        let a = At::new(ClockKey(1), Tick(10));
        let b = At::new(ClockKey(2), Tick(3));
        assert_eq!(a.checked_since(b), Err(TimeError::ClockMismatch { left: ClockKey(1), right: ClockKey(2) }));
        assert_eq!(a.checked_since(At::new(ClockKey(1), Tick(3))), Ok(Ticks(7)));
        assert_eq!(At::new(ClockKey(1), Tick(i64::MAX)).checked_add(Ticks(1)), Err(TimeError::Overflow));
    }

    #[test]
    fn spans_are_half_open() {
        let s = TickSpan::new(Tick(10), Tick(20)).expect("ordered");
        assert!(s.contains(Tick(10)));
        assert!(!s.contains(Tick(20)));
        assert_eq!(TickSpan::new(Tick(2), Tick(1)), None);
        let next = TickSpan::new(Tick(20), Tick(30)).expect("ordered");
        assert!(!s.overlaps(next), "back to back spans don't overlap");
        assert!(TickSpan::instant(Tick(10)).overlaps(s));
        assert!(!TickSpan::instant(Tick(20)).overlaps(s));
        assert_eq!(s.intersect(next), Some(TickSpan::instant(Tick(20))));
        assert_eq!(s.hull(next), TickSpan::new(Tick(10), Tick(30)).expect("ordered"));
    }
}
