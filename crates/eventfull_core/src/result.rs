//! Results: one producer run's immutable output, its run record and its finish record.

use shrink_wrap::prelude::*;
use ww_version::FullVersion;
#[cfg(feature = "std")]
use ww_version::FullVersionOwned;

#[cfg(feature = "std")]
use ww_tape::TypedItemOwned;

use crate::ids::{ContentHash, ResultId, TrackId};
use eventfull_time::{ClockSpan, Tick};
use ww_tape::TypedItem;

/// What a producer run was: who ran, with what settings, on which inputs, over which range.
///
/// Part of the result, written in its describe. Its shrink_wrap bytes, hashed, give the [ResultId] (with a nonce), so
/// it holds nothing that differs between two runs of the same inputs: no wall time (that goes to the store journal),
/// no machine name.
#[derive_shrink_wrap(owned(feature = "std"), derive(Debug, Clone, PartialEq))]
pub struct RunRecord<'i> {
    pub producer: Producer<'i>,
    /// The settings the producer declared, typed by its bundle.
    pub settings: Option<TypedItem<'i>>,
    /// The results read, with what was read of each.
    pub inputs: RefVec<'i, InputRead<'i>>,
    /// The range the result covers, on a named clock; none for "all of what the inputs hold".
    pub covers: Option<ClockSpan>,
    /// What the application wants kept with the run and eventfull doesn't interpret (R7): model hashes, runtime
    /// builds, a "not deterministic" flag.
    pub application: Option<TypedItem<'i>>,
}

/// Who wrote a result.
#[derive_shrink_wrap(owned(feature = "std"), derive(Debug, Clone, PartialEq, Eq))]
pub struct Producer<'i> {
    /// Stable name of the producer (`vad`, `ww link tap`).
    pub id: &'i str,
    pub version: FullVersion<'i>,
    /// Git commit of the producer's build, hex; empty when not known.
    pub git_sha: &'i str,
}

/// One input of a run: a result and, optionally, which of its tracks over which range.
#[derive_shrink_wrap(owned(feature = "std"), derive(Debug, Clone, PartialEq, Eq))]
pub struct InputRead<'i> {
    pub result: ResultId,
    /// The tracks read; empty for all of them.
    pub tracks: RefVec<'i, TrackId>,
    /// The range read; none for all of it.
    pub range: Option<ClockSpan>,
}

/// The last record of a result: how it ended and what it holds. A result without one is live or was cut off.
#[derive_shrink_wrap(owned(feature = "std"), derive(Debug, Clone, PartialEq, Eq))]
pub struct Finish<'i> {
    pub outcome: Outcome<'i>,
    /// Hash of every byte before the finish record, see [ContentHash].
    pub content: ContentHash,
    /// Per track, in ascending order of id: how many items or samples it holds and the ticks they span.
    pub tracks: RefVec<'i, TrackTotals>,
}

/// How a run ended.
#[derive_shrink_wrap(owned(feature = "std"), derive(Debug, Clone, PartialEq, Eq), ww_repr = u4)]
pub enum Outcome<'i> {
    /// Everything the run record promises is written.
    Complete,
    /// The producer stopped early; what is written stays readable.
    Aborted { reason: &'i str },
}

/// What one track of a finished result holds.
#[derive_shrink_wrap(borrowed, owned(feature = "std"), derive(Debug, Clone, Copy, PartialEq, Eq, Hash))]
pub struct TrackTotals {
    pub track: TrackId,
    /// Items of an events track, samples of a series.
    pub count: u64,
    /// First tick of the first item and the last tick reached; none for an empty track.
    pub first: Option<Tick>,
    pub last: Option<Tick>,
}

#[cfg(feature = "std")]
impl RunRecordOwned {
    /// The id of a result of this record with `nonce` (0 in deterministic mode): the first 16 bytes of SHA-256 over
    /// the record's shrink_wrap bytes. `None` when the record doesn't encode.
    pub fn result_id(&self, nonce: u64) -> Option<ResultId> {
        use sha2::Digest;
        let bytes = self.to_ww_bytes_owned().ok()?;
        let digest = sha2::Sha256::digest(&bytes);
        let record = digest.get(..16)?.try_into().ok()?;
        Some(ResultId { record, nonce })
    }
}
