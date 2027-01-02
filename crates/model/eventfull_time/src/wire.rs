//! Wire records of the types that hold a `String` or a `Vec`, which shrink_wrap describes in their borrowed form:
//! [ClockDef] for a [Clock], [ClockMapDef] for a [ClockMap]. Reading one checks what the constructors check.
//! [MomentDef] is the one form of each [Moment], which may hold its fraction in other numbers.

use alloc::vec::Vec;

use shrink_wrap::prelude::*;

use crate::clock::{Clock, ClockError, ClockKey, ClockOrigin, Rate, Resolution};
use crate::map::{ClockMap, MapError, MapSegment};
use crate::moment::Moment;
use crate::tick::Tick;

/// A [Clock] on the wire: the fields of ww_tape's `ClockDef` but its file-local number.
#[derive_shrink_wrap(owned(feature = "std"), derive(Debug, Clone, PartialEq))]
pub struct ClockDef<'i> {
    pub key: ClockKey,
    pub origin: ClockOrigin,
    pub rate: Rate,
    pub resolution: Resolution,
    /// A name for people (`host`, `dev[3].boot[17]`).
    pub label: &'i str,
}

/// A [ClockMap] on the wire: segments in ascending order, strictly increasing unless the map is one-way. A map
/// [ClockMap::new] or [ClockMap::one_way] refuses doesn't decode.
#[derive_shrink_wrap(owned(feature = "std"), derive(Debug, Clone, PartialEq), validate = validate_map)]
pub struct ClockMapDef<'i> {
    pub from: ClockKey,
    pub to: ClockKey,
    pub segments: RefVec<'i, MapSegment>,
    /// The map converts forward only ([ClockMap::is_one_way]).
    #[default = false]
    #[since = "w1.1"]
    pub one_way: bool,
}

/// A [Moment] on the wire: equal moments are written as equal bytes. The fraction is in lowest terms, `0 / 1` at a tick
/// itself; one with a denominator of 0, not below 1 or not in lowest terms doesn't decode.
#[derive_shrink_wrap(borrowed, owned(feature = "std"), validate = MomentDef::validate)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct MomentDef {
    /// The last tick at or before the moment.
    tick: Tick,
    /// The numerator of the fraction of a tick after it.
    num: u128,
    /// Its denominator.
    den: u128,
}

impl MomentDef {
    fn validate(&self) -> Result<(), shrink_wrap::Error> {
        match Moment::new(self.tick, self.num, self.den) {
            Ok(moment) if moment.fraction() == (self.num, self.den) => Ok(()),
            _ => Err(shrink_wrap::Error::SubtypeOutOfRange),
        }
    }
}

impl From<Moment> for MomentDef {
    fn from(moment: Moment) -> Self {
        let (num, den) = moment.fraction();
        Self { tick: moment.floor(), num, den }
    }
}

impl From<MomentDef> for Moment {
    fn from(def: MomentDef) -> Self {
        Self::new(def.tick, def.num, def.den).expect("checked when read, and made of a moment otherwise")
    }
}

/// The segments of a map record, borrowed or owned.
trait Segments {
    fn segments(&self) -> Result<Vec<MapSegment>, shrink_wrap::Error>;
    fn one_way(&self) -> bool;
}

impl Segments for ClockMapDef<'_> {
    fn segments(&self) -> Result<Vec<MapSegment>, shrink_wrap::Error> {
        self.segments.iter().collect()
    }

    fn one_way(&self) -> bool {
        self.one_way
    }
}

#[cfg(feature = "std")]
impl Segments for ClockMapDefOwned {
    fn segments(&self) -> Result<Vec<MapSegment>, shrink_wrap::Error> {
        Ok(self.segments.clone())
    }

    fn one_way(&self) -> bool {
        self.one_way
    }
}

#[expect(
    clippy::map_err_ignore,
    reason = "shrink_wrap's validate hooks return its own error, which holds no source"
)]
fn validate_map(m: &impl Segments) -> Result<(), shrink_wrap::Error> {
    let segments = m.segments()?;
    // the keys don't matter to the order of segments
    ClockMap::of_kind(ClockKey(0), ClockKey(0), segments, m.one_way())
        .map(drop)
        .map_err(|_| shrink_wrap::Error::SubtypeOutOfRange)
}

impl Clock {
    /// The clock as a wire record; refused for one that counts places, which has no rate to record
    /// ([ClockError::PlacesRate]).
    pub fn to_def(&self) -> Result<ClockDef<'_>, ClockError> {
        Ok(ClockDef {
            key: self.key(),
            origin: self.origin(),
            rate: self.rate().ok_or(ClockError::PlacesRate)?,
            resolution: self.resolution().ok_or(ClockError::PlacesRate)?,
            label: self.label(),
        })
    }

    /// The clock of a wire record, refused where [Clock::new] refuses it.
    pub fn from_def(def: &ClockDef<'_>) -> Result<Self, ClockError> {
        Self::new(def.key, def.origin, def.rate, def.resolution, def.label.into())
    }
}

impl ClockMap {
    /// The map as a wire record.
    pub fn to_def(&self) -> ClockMapDef<'_> {
        ClockMapDef {
            from: self.from(),
            to: self.to(),
            segments: RefVec::Slice { slice: self.segments() },
            one_way: self.is_one_way(),
        }
    }

    /// The map of a wire record, refused where [ClockMap::new] (or [ClockMap::one_way]) refuses it; a segment that
    /// doesn't decode is refused as unordered at its index.
    pub fn from_def(def: &ClockMapDef<'_>) -> Result<Self, MapError> {
        #[expect(
            clippy::map_err_ignore,
            reason = "documented: a segment that doesn't decode is refused as unordered at its index"
        )]
        let segments = def
            .segments
            .iter()
            .enumerate()
            .map(|(index, s)| s.map_err(|_| MapError::Unordered { index }))
            .collect::<Result<Vec<_>, _>>()?;
        Self::of_kind(def.from, def.to, segments, def.one_way)
    }
}

#[cfg(feature = "std")]
impl TryFrom<&Clock> for ClockDefOwned {
    type Error = ClockError;

    /// Refused as [Clock::to_def].
    fn try_from(c: &Clock) -> Result<Self, ClockError> {
        c.to_def().map(|def| Self {
            key: def.key,
            origin: def.origin,
            rate: def.rate,
            resolution: def.resolution,
            label: def.label.into(),
        })
    }
}

#[cfg(feature = "std")]
impl TryFrom<&ClockDefOwned> for Clock {
    type Error = ClockError;

    /// Refused where [Clock::new] refuses it.
    fn try_from(def: &ClockDefOwned) -> Result<Self, ClockError> {
        Self::new(def.key, def.origin, def.rate, def.resolution, def.label.clone())
    }
}

#[cfg(feature = "std")]
impl From<&ClockMap> for ClockMapDefOwned {
    fn from(m: &ClockMap) -> Self {
        Self {
            from: m.from(),
            to: m.to(),
            segments: m.segments().to_vec(),
            one_way: m.is_one_way(),
        }
    }
}

#[cfg(feature = "std")]
impl TryFrom<&ClockMapDefOwned> for ClockMap {
    type Error = MapError;

    /// Refused where [ClockMap::new] (or [ClockMap::one_way]) refuses it.
    fn try_from(def: &ClockMapDefOwned) -> Result<Self, MapError> {
        Self::of_kind(def.from, def.to, def.segments.clone(), def.one_way)
    }
}
