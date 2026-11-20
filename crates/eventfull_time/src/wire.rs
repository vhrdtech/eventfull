//! Wire records of the types that hold a `String` or a `Vec`, which shrink_wrap describes in their borrowed form:
//! [ClockDef] for a [Clock], [ClockMapDef] for a [ClockMap]. Reading one checks what the constructors check.

use alloc::vec::Vec;

use shrink_wrap::prelude::*;

use crate::clock::{Clock, ClockError, ClockKey, ClockOrigin, Rate, Resolution};
use crate::map::{ClockMap, MapError, MapSegment};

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

/// A [ClockMap] on the wire: segments in ascending order, strictly increasing. A map [ClockMap::new] refuses doesn't
/// decode.
#[derive_shrink_wrap(owned(feature = "std"), derive(Debug, Clone, PartialEq), validate = validate_map)]
pub struct ClockMapDef<'i> {
    pub from: ClockKey,
    pub to: ClockKey,
    pub segments: RefVec<'i, MapSegment>,
}

/// The segments of a map record, borrowed or owned.
trait Segments {
    fn segments(&self) -> Result<Vec<MapSegment>, shrink_wrap::Error>;
}

impl Segments for ClockMapDef<'_> {
    fn segments(&self) -> Result<Vec<MapSegment>, shrink_wrap::Error> {
        self.segments.iter().collect()
    }
}

#[cfg(feature = "std")]
impl Segments for ClockMapDefOwned {
    fn segments(&self) -> Result<Vec<MapSegment>, shrink_wrap::Error> {
        Ok(self.segments.clone())
    }
}

#[expect(
    clippy::map_err_ignore,
    reason = "shrink_wrap's validate hooks return its own error, which holds no source"
)]
fn validate_map(m: &impl Segments) -> Result<(), shrink_wrap::Error> {
    let segments = m.segments()?;
    // the keys don't matter to the order of segments
    ClockMap::new(ClockKey(0), ClockKey(0), segments)
        .map(drop)
        .map_err(|_| shrink_wrap::Error::SubtypeOutOfRange)
}

impl Clock {
    /// The clock as a wire record.
    pub fn to_def(&self) -> ClockDef<'_> {
        ClockDef {
            key: self.key(),
            origin: self.origin(),
            rate: self.rate(),
            resolution: self.resolution(),
            label: self.label(),
        }
    }

    /// The clock of a wire record, refused where [Clock::new] refuses it.
    pub fn from_def(def: &ClockDef<'_>) -> Result<Clock, ClockError> {
        Clock::new(def.key, def.origin, def.rate, def.resolution, def.label.into())
    }
}

impl ClockMap {
    /// The map as a wire record.
    pub fn to_def(&self) -> ClockMapDef<'_> {
        ClockMapDef {
            from: self.from(),
            to: self.to(),
            segments: RefVec::Slice { slice: self.segments() },
        }
    }

    /// The map of a wire record, refused where [ClockMap::new] refuses it; a segment that doesn't decode is refused as
    /// unordered at its index.
    pub fn from_def(def: &ClockMapDef<'_>) -> Result<ClockMap, MapError> {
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
        ClockMap::new(def.from, def.to, segments)
    }
}

#[cfg(feature = "std")]
impl From<&Clock> for ClockDefOwned {
    fn from(c: &Clock) -> Self {
        ClockDefOwned {
            key: c.key(),
            origin: c.origin(),
            rate: c.rate(),
            resolution: c.resolution(),
            label: c.label().into(),
        }
    }
}

#[cfg(feature = "std")]
impl TryFrom<&ClockDefOwned> for Clock {
    type Error = ClockError;

    /// Refused where [Clock::new] refuses it.
    fn try_from(def: &ClockDefOwned) -> Result<Self, ClockError> {
        Clock::new(def.key, def.origin, def.rate, def.resolution, def.label.clone())
    }
}

#[cfg(feature = "std")]
impl From<&ClockMap> for ClockMapDefOwned {
    fn from(m: &ClockMap) -> Self {
        ClockMapDefOwned { from: m.from(), to: m.to(), segments: m.segments().to_vec() }
    }
}

#[cfg(feature = "std")]
impl TryFrom<&ClockMapDefOwned> for ClockMap {
    type Error = MapError;

    /// Refused where [ClockMap::new] refuses it.
    fn try_from(def: &ClockMapDefOwned) -> Result<Self, MapError> {
        ClockMap::new(def.from, def.to, def.segments.clone())
    }
}
