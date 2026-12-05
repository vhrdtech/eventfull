//! Map tracks: a producer's estimate of a clock map, as an events track of its run (CORE-28).
//!
//! A map track counts ticks of the map's source clock and holds one [MapItem] per segment. Its identity is one per
//! ordered clock pair ([map_track_identity]), so the current pointers pick the estimate a reader sees like any other
//! result, and a rerun over a range layers over the old estimate there. A project's manual segments override it where
//! they lie ([PutMapSegment](crate::PutMapSegment)).

use eventfull_time::{ClockKey, MapSegment, Ratio64, Tick};
#[cfg(feature = "std")]
use eventfull_time::{ClockMap, MapError};
use shrink_wrap::prelude::*;

/// The API root a map track's key comes from (ww_tape's `api_root_id`).
pub const MAP_TRACK_ROOT: &str = "eventfull";

/// The name of a map track's resource under [MAP_TRACK_ROOT].
pub const MAP_TRACK_NAME: &str = "clock_map";

/// The dimension naming a map track's source clock, its key in 16 hex digits.
pub const MAP_FROM_DIMENSION: &str = "eventfull.map.from";

/// The dimension naming a map track's target clock, its key in 16 hex digits.
pub const MAP_TO_DIMENSION: &str = "eventfull.map.to";

/// Path of [MapItem] in this crate's bundle: the item type of a map track.
pub const MAP_ITEM_PATH: &str = "MapItem";

/// One segment of a map track. The item's start is the segment's first source tick; its end is the first tick past
/// the segment, or the start itself for a segment that runs on until the next item's start (to the end for the last
/// item), as a live estimator appends.
#[derive_shrink_wrap(borrowed, owned(feature = "std"), derive(Debug, Clone, Copy, PartialEq, Eq, Hash))]
pub struct MapItem {
    /// The target tick of the item's start.
    pub b0: Tick,
    /// Target ticks per source tick.
    pub slope: Ratio64,
    /// Bound of the error, in target ticks.
    pub error: u64,
    /// The map converts forward only ([ClockMap::one_way](eventfull_time::ClockMap::one_way)); one such item makes
    /// the whole map one-way.
    pub one_way: bool,
}

impl MapItem {
    /// The item of `segment`: its start, its end and its payload.
    pub fn of_segment(segment: &MapSegment, one_way: bool) -> (Tick, Tick, Self) {
        let item = Self {
            b0: segment.b0(),
            slope: segment.slope(),
            error: segment.error(),
            one_way,
        };
        (segment.a0(), segment.a1().unwrap_or(segment.a0()), item)
    }
}

/// The key of every map track: [MAP_TRACK_NAME] under [MAP_TRACK_ROOT].
pub const fn map_track_key() -> ww_tape::TrackKey {
    ww_tape::track_key(ww_tape::api_root_id(MAP_TRACK_ROOT), &[ww_tape::Segment::Name(MAP_TRACK_NAME)])
}

/// The identity of the map track from clock `from` to clock `to`.
///
/// # Panics
///
/// Never: its two dimensions have distinct names.
#[cfg(feature = "std")]
pub fn map_track_identity(from: ClockKey, to: ClockKey) -> crate::TrackIdentityOwned {
    let dims = [
        (MAP_FROM_DIMENSION.to_owned(), clock_hex(from)),
        (MAP_TO_DIMENSION.to_owned(), clock_hex(to)),
    ];
    crate::TrackIdentityOwned::new(map_track_key().get(), dims).expect("two dimensions of distinct names")
}

/// A clock key as a map track's dimension value: 16 hex digits.
#[cfg(feature = "std")]
pub fn clock_hex(key: ClockKey) -> std::string::String {
    std::format!("{:016x}", key.0)
}

/// The clock pair of a track with `key` and `dimensions` (name, value): Some for a map track, whose two dimensions
/// name its clocks in hex.
pub fn map_track_pair<'a>(key: u64, dimensions: impl IntoIterator<Item = (&'a str, &'a str)>) -> Option<(ClockKey, ClockKey)> {
    if key != map_track_key().get() {
        return None;
    }
    let (mut from, mut to) = (None, None);
    for (name, value) in dimensions {
        let parsed = || u64::from_str_radix(value, 16).ok().map(ClockKey);
        match name {
            MAP_FROM_DIMENSION => from = parsed(),
            MAP_TO_DIMENSION => to = parsed(),
            _ => {}
        }
    }
    from.zip(to)
}

/// The map from `from` to `to` of a map track's items (start, end, item), in order of start.
///
/// An item whose end is its start runs on to the next item's start. The map is one-way when an item is. It is refused
/// as [ClockMap::new] or [ClockMap::one_way] refuses its segments.
#[cfg(feature = "std")]
pub fn map_of_items(from: ClockKey, to: ClockKey, items: impl IntoIterator<Item = (Tick, Tick, MapItem)>) -> Result<ClockMap, MapError> {
    let items: std::vec::Vec<(Tick, Tick, MapItem)> = items.into_iter().collect();
    let mut one_way = false;
    let mut segments = std::vec::Vec::with_capacity(items.len());
    for (index, &(start, end, item)) in items.iter().enumerate() {
        one_way |= item.one_way;
        let a1 = if end > start {
            Some(end)
        } else {
            items.get(index + 1).map(|next| next.0)
        };
        let segment = MapSegment::new(start, a1, item.b0, item.slope, item.error).ok_or(MapError::Unordered { index })?;
        segments.push(segment);
    }
    ClockMap::of_kind(from, to, segments, one_way)
}
