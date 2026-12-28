//! Where a closed run's tracks end, kept in its describe item as a hint ([RunDescribe::ends](crate::RunDescribe::ends)).
//!
//! A reader that trusts it reads no chunk head for a series track's timeline and opens no stream file for a run's end.
//! It is a hint: written once at the run's close, it may be older than the data, so a reader uses an entry only where
//! the track's index still holds the items the entry was made at, and reads the track as it does without one elsewhere.
//! A build that does not know the field passes it over.

use exact_units::Magnitude;
use shrink_wrap::prelude::*;

use crate::ids::TrackId;
use crate::run::ChainRef;

/// Most stretches a [TrackEnd] holds: a track of more (a recording restarted that often) gets no entry and is read by
/// its chunks. One stretch takes about 30 bytes, so an entry stays below 2 KiB.
pub const TRACK_END_STRETCHES_MAX: usize = 64;

/// Most bytes of a run's ends as encoded: tracks past it get no entry. A piece holds them among its definitions, which
/// an opening reads whole.
pub const RUN_ENDS_BYTES_MAX: usize = 64 << 10;

/// Where track `track` ends in chain `chain`, as it was when the entry was made.
#[derive_shrink_wrap(owned(feature = "std"), derive(Debug, Clone, PartialEq, Eq))]
pub struct TrackEnd<'i> {
    pub track: TrackId,
    pub chain: ChainRef,
    /// The first sealed item the chain held (a series' first sample) and one past its last: the entry holds only for a
    /// track whose index says the same.
    pub first_item: u64,
    pub end_item: u64,
    /// The start of the newest sealed item, or the tick of the last sample, on the track's clock; None without items.
    pub last_tick: Option<i64>,
    /// The latest end of any sealed item, or the tick of the last sample; None without items.
    pub latest_end: Option<i64>,
    /// A series' samples by grid, in order, none overlapping, all of `first_item..end_item`; empty for another track.
    pub stretches: RefVec<'i, EndStretch>,
    /// The chain's files, for a track in a stream file: the entry holds unopened only for files as long.
    pub files: RefVec<'i, FileEnd>,
}

/// Samples `first_item..end_item` of a series track on one grid at one scale.
#[derive_shrink_wrap(borrowed, owned(feature = "std"), derive(Debug, Clone, Copy, PartialEq, Eq))]
pub struct EndStretch {
    pub first_item: u64,
    /// One past the last sample.
    pub end_item: u64,
    /// The sample the grid counts from, and its tick.
    pub grid_index: u64,
    pub grid_tick: i64,
    /// What a stored number is worth in the sample type's unit.
    pub scale: Magnitude,
}

/// A file of a chain as it was when its run closed.
#[derive_shrink_wrap(borrowed, owned(feature = "std"), derive(Debug, Clone, Copy, PartialEq, Eq))]
pub struct FileEnd {
    /// Its length in bytes.
    pub bytes: u64,
}
