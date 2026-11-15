//! Wire forms of the time types of `eventfull_time`, field for field, with conversions both ways.
//!
//! `eventfull_time` is the time model; these types only carry it in shrink_wrap. A conversion into `eventfull_time`
//! checks what the wire can't (a resolution under one tick, overlapping map segments) and refuses instead of guessing.

use eventfull_time as et;
use exact_units::units::{Per, Second, Tick as TickUnit};
use exact_units::{MagnitudeOf, Ratio64};
use shrink_wrap::prelude::*;

/// Stable identity of a clock across files and runs, see `eventfull_time::ClockKey`.
#[derive_shrink_wrap(borrowed, owned(feature = "std"), derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash))]
pub struct ClockKey(pub u64);

/// A point on a clock, in its ticks, see `eventfull_time::Tick`.
#[derive_shrink_wrap(borrowed, owned(feature = "std"), derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash))]
pub struct Tick(pub i64);

/// A half-open span `[start, end)` of ticks on one clock; an instant is `start == end`. A span with `end < start`
/// doesn't decode.
#[derive_shrink_wrap(
    borrowed,
    owned(feature = "std"),
    derive(Debug, Clone, Copy, PartialEq, Eq, Hash),
    validate = TickSpan::validate
)]
pub struct TickSpan {
    pub start: Tick,
    pub end: Tick,
}

impl TickSpan {
    /// `[start, end)`, `None` for `end < start`.
    pub fn new(start: Tick, end: Tick) -> Option<TickSpan> {
        (start <= end).then_some(TickSpan { start, end })
    }

    fn validate(&self) -> Result<(), shrink_wrap::Error> {
        match self.start <= self.end {
            true => Ok(()),
            false => Err(shrink_wrap::Error::SubtypeOutOfRange),
        }
    }
}

/// A tick on a named clock, see `eventfull_time::At`.
#[derive_shrink_wrap(borrowed, owned(feature = "std"), derive(Debug, Clone, Copy, PartialEq, Eq, Hash))]
pub struct At {
    pub clock: ClockKey,
    pub tick: Tick,
}

/// A span on a named clock: what a result covers, what an input was read over, what a pointer layer replaces.
#[derive_shrink_wrap(borrowed, owned(feature = "std"), derive(Debug, Clone, Copy, PartialEq, Eq, Hash))]
pub struct ClockSpan {
    pub clock: ClockKey,
    pub span: TickSpan,
}

/// What tick 0 of a clock is, see `eventfull_time::ClockOrigin`.
#[derive_shrink_wrap(borrowed, owned(feature = "std"), derive(Debug, Clone, Copy, PartialEq, Eq, Hash), ww_repr = u4)]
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
    /// The next epoch of a counter, fixed by an exact offset map to the previous epoch's clock.
    Epoch,
}

/// Ticks per second of a clock, exact and positive.
pub type Rate = MagnitudeOf<Per<TickUnit, Second>>;

/// The shortest step a clock tells apart, in seconds, exact and at least one tick.
pub type Resolution = MagnitudeOf<Second>;

/// A clock, see `eventfull_time::Clock`: the fields of ww_tape's `ClockDef` but its file-local number.
#[derive_shrink_wrap(owned(feature = "std"), derive(Debug, Clone, PartialEq))]
pub struct ClockDef<'i> {
    pub key: ClockKey,
    pub origin: ClockOrigin,
    pub rate: Rate,
    pub resolution: Resolution,
    /// A name for people (`host`, `dev[3].boot[17]`).
    pub label: &'i str,
}

/// `b = b0 + (a - a0) · slope` for `a` in `[a0, a1)` (`a1` None: to the end), within `± error` ticks of the target,
/// see `eventfull_time::MapSegment`. An empty range doesn't decode.
#[derive_shrink_wrap(
    borrowed,
    owned(feature = "std"),
    derive(Debug, Clone, Copy, PartialEq, Eq, Hash),
    validate = MapSegment::validate
)]
pub struct MapSegment {
    pub a0: Tick,
    pub a1: Option<Tick>,
    pub b0: Tick,
    /// Target ticks per source tick, a positive reduced fraction.
    pub slope: Ratio64,
    /// Bound of the error, in ticks of the target clock.
    pub error: u64,
}

impl MapSegment {
    fn validate(&self) -> Result<(), shrink_wrap::Error> {
        match self.a1.is_some_and(|a1| a1 <= self.a0) {
            true => Err(shrink_wrap::Error::SubtypeOutOfRange),
            false => Ok(()),
        }
    }
}

/// A clock map, see `eventfull_time::ClockMap`: segments in ascending order, strictly increasing.
#[derive_shrink_wrap(owned(feature = "std"), derive(Debug, Clone, PartialEq))]
pub struct ClockMapDef<'i> {
    pub from: ClockKey,
    pub to: ClockKey,
    pub segments: RefVec<'i, MapSegment>,
}

/// Ticks per sample of a series, an exact positive fraction, see `eventfull_time::Period`.
#[derive_shrink_wrap(borrowed, owned(feature = "std"), derive(Debug, Clone, Copy, PartialEq, Eq, Hash))]
pub struct Period(pub Ratio64);

impl From<et::ClockKey> for ClockKey {
    fn from(k: et::ClockKey) -> Self {
        ClockKey(k.0)
    }
}

impl From<ClockKey> for et::ClockKey {
    fn from(k: ClockKey) -> Self {
        et::ClockKey(k.0)
    }
}

impl From<et::Tick> for Tick {
    fn from(t: et::Tick) -> Self {
        Tick(t.0)
    }
}

impl From<Tick> for et::Tick {
    fn from(t: Tick) -> Self {
        et::Tick(t.0)
    }
}

impl From<et::TickSpan> for TickSpan {
    fn from(s: et::TickSpan) -> Self {
        TickSpan { start: s.start().into(), end: s.end().into() }
    }
}

impl TryFrom<TickSpan> for et::TickSpan {
    type Error = Refused;

    /// Refused for `end < start`, which only fields set by hand can hold.
    fn try_from(s: TickSpan) -> Result<Self, Refused> {
        et::TickSpan::new(s.start.into(), s.end.into()).ok_or(Refused::EmptySpan)
    }
}

impl From<et::At> for At {
    fn from(a: et::At) -> Self {
        At { clock: a.clock.into(), tick: a.tick.into() }
    }
}

impl From<At> for et::At {
    fn from(a: At) -> Self {
        et::At::new(a.clock.into(), a.tick.into())
    }
}

impl From<et::ClockOrigin> for ClockOrigin {
    fn from(o: et::ClockOrigin) -> Self {
        match o {
            et::ClockOrigin::Free => ClockOrigin::Free,
            et::ClockOrigin::Boot => ClockOrigin::Boot,
            et::ClockOrigin::UnixEpoch => ClockOrigin::UnixEpoch,
            et::ClockOrigin::MediaStart => ClockOrigin::MediaStart,
            et::ClockOrigin::RunStart => ClockOrigin::RunStart,
            et::ClockOrigin::Epoch => ClockOrigin::Epoch,
        }
    }
}

impl TryFrom<ClockOrigin> for et::ClockOrigin {
    type Error = Refused;

    /// Refused for an origin a later schema added.
    fn try_from(o: ClockOrigin) -> Result<Self, Refused> {
        Ok(match o {
            ClockOrigin::Free => et::ClockOrigin::Free,
            ClockOrigin::Boot => et::ClockOrigin::Boot,
            ClockOrigin::UnixEpoch => et::ClockOrigin::UnixEpoch,
            ClockOrigin::MediaStart => et::ClockOrigin::MediaStart,
            ClockOrigin::RunStart => et::ClockOrigin::RunStart,
            ClockOrigin::Epoch => et::ClockOrigin::Epoch,
            ClockOrigin::Unknown(_) => return Err(Refused::UnknownOrigin),
        })
    }
}

impl From<et::MapSegment> for MapSegment {
    fn from(s: et::MapSegment) -> Self {
        MapSegment {
            a0: s.a0().into(),
            a1: s.a1().map(Into::into),
            b0: s.b0().into(),
            slope: s.slope(),
            error: s.error(),
        }
    }
}

impl TryFrom<MapSegment> for et::MapSegment {
    type Error = Refused;

    /// Refused for an empty range, which only fields set by hand can hold.
    fn try_from(s: MapSegment) -> Result<Self, Refused> {
        et::MapSegment::new(s.a0.into(), s.a1.map(Into::into), s.b0.into(), s.slope, s.error).ok_or(Refused::EmptySegment)
    }
}

/// Why a wire value is not a value of `eventfull_time`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Refused {
    /// A span with `end < start`.
    EmptySpan,
    /// A map segment with `a1 <= a0`.
    EmptySegment,
    /// A clock `eventfull_time` refuses.
    Clock(et::ClockError),
    /// A map `eventfull_time` refuses; for an empty segment, its index.
    Map(et::MapError),
    EmptySegmentAt {
        index: usize,
    },
    /// A clock origin a later schema added.
    UnknownOrigin,
}

impl core::fmt::Display for Refused {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        match self {
            Refused::EmptySpan => f.write_str("span ends before it starts"),
            Refused::EmptySegment => f.write_str("map segment is empty"),
            Refused::Clock(e) => write!(f, "{e}"),
            Refused::Map(e) => write!(f, "{e}"),
            Refused::EmptySegmentAt { index } => write!(f, "map segment {index} is empty"),
            Refused::UnknownOrigin => f.write_str("clock origin unknown to this schema"),
        }
    }
}

impl core::error::Error for Refused {}

impl From<et::Period> for Period {
    fn from(p: et::Period) -> Self {
        Period(p.ticks_per_sample())
    }
}

impl From<Period> for et::Period {
    fn from(p: Period) -> Self {
        et::Period::new(p.0)
    }
}

#[cfg(feature = "std")]
mod owned {
    use super::*;
    use std::string::ToString;
    use std::vec::Vec;

    impl From<&et::Clock> for ClockDefOwned {
        fn from(c: &et::Clock) -> Self {
            ClockDefOwned {
                key: c.key().into(),
                origin: c.origin().into(),
                rate: c.rate(),
                resolution: c.resolution(),
                label: c.label().to_string(),
            }
        }
    }

    impl TryFrom<&ClockDefOwned> for et::Clock {
        type Error = Refused;

        /// Refused where the rate is not a fraction of two `u64`s or the resolution is under one tick.
        fn try_from(c: &ClockDefOwned) -> Result<Self, Refused> {
            et::Clock::new(c.key.into(), c.origin.try_into()?, c.rate, c.resolution, c.label.clone()).map_err(Refused::Clock)
        }
    }

    impl From<&et::ClockMap> for ClockMapDefOwned {
        fn from(m: &et::ClockMap) -> Self {
            ClockMapDefOwned {
                from: m.from().into(),
                to: m.to().into(),
                segments: m.segments().iter().map(|s| (*s).into()).collect(),
            }
        }
    }

    impl TryFrom<&ClockMapDefOwned> for et::ClockMap {
        type Error = Refused;

        /// Refused where a segment is empty, segments overlap or the map would decrease.
        fn try_from(m: &ClockMapDefOwned) -> Result<Self, Refused> {
            let segments = m
                .segments
                .iter()
                .enumerate()
                .map(|(index, s)| et::MapSegment::try_from(*s).map_err(|_| Refused::EmptySegmentAt { index }))
                .collect::<Result<Vec<_>, _>>()?;
            et::ClockMap::new(m.from.into(), m.to.into(), segments).map_err(Refused::Map)
        }
    }
}
