//! Results: one producer run's immutable output: its run record, and why it was aborted when it was.

use shrink_wrap::prelude::*;
use ww_version::FullVersion;
#[cfg(feature = "std")]
use ww_version::FullVersionOwned;

#[cfg(feature = "std")]
use ww_tape::TypedItemOwned;

#[cfg(feature = "std")]
use crate::ids::TrackIdentityOwned;

use crate::ids::{ResultId, TrackId, TrackIdentity};
use eventfull_time::ClockSpan;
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
    /// The results read, with the tracks read of each and their ranges (lineage).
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

/// One input of a run: a result and each of its tracks the run read, with the range read.
///
/// A result named here is kept by gc while the result naming it is not deleted.
#[derive_shrink_wrap(owned(feature = "std"), derive(Debug, Clone, PartialEq, Eq))]
pub struct InputRead<'i> {
    pub result: ResultId,
    /// The tracks read; empty when the run read none of its items (a backfill result names the result it is the
    /// backfill of).
    pub tracks: RefVec<'i, TrackRead<'i>>,
}

/// One track a run read: its identity and the range read.
#[derive_shrink_wrap(owned(feature = "std"), derive(Debug, Clone, PartialEq, Eq))]
pub struct TrackRead<'i> {
    pub identity: TrackIdentity<'i>,
    /// The range read, on a named clock; none for all of the track.
    pub range: Option<ClockSpan>,
}

/// Why a producer stopped a run early: a typed describe item written just before ww_tape's finish block in state
/// aborted. How a run ended, its content hash and what each track holds are the finish block's own (ww_tape `Finish`,
/// `TrackRange`); this is the one thing it doesn't carry.
#[derive_shrink_wrap(owned(feature = "std"), derive(Debug, Clone, PartialEq, Eq))]
pub struct Abort<'i> {
    pub reason: &'i str,
}

/// The chains of a result as of the describe set holding it: a typed describe item every chain carries, so any one
/// file names its siblings and a reader finds a chain that is missing. It names chains and tracks by id only; each
/// track's definition is in the chain that holds it. It only grows: a chain started later is in every manifest
/// written after it, and a reader takes the union. It is not part of the [RunRecord], so the [ResultId] doesn't
/// depend on it.
#[derive_shrink_wrap(owned(feature = "std"), derive(Debug, Clone, PartialEq, Eq))]
pub struct ResultManifest<'i> {
    pub result: ResultId,
    pub chains: RefVec<'i, ChainEntry<'i>>,
}

/// One chain of a result and the tracks it holds.
#[derive_shrink_wrap(owned(feature = "std"), derive(Debug, Clone, PartialEq, Eq))]
pub struct ChainEntry<'i> {
    pub chain: ChainRef,
    /// The shared chain's tracks: events, spans and the series slow enough to share it; empty for a series track's
    /// own chain, whose one track the chain names.
    pub tracks: RefVec<'i, TrackId>,
}

/// Which chain of a result: the shared one (event and span tracks, slow series), or a high-rate series track's own.
#[derive_shrink_wrap(borrowed, owned(feature = "std"), derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash), ww_repr = u4)]
pub enum ChainRef {
    Events,
    Series(TrackId),
}

/// What the store says about a result that its run record doesn't: a typed describe item every chain carries, written
/// by the store, never by a producer. Not part of the [RunRecord], so the [ResultId] doesn't depend on it.
#[derive_shrink_wrap(borrowed, owned(feature = "std"), derive(Debug, Clone, Copy, PartialEq, Eq, Hash), ww_repr = u4)]
pub enum StoreNote {
    /// A series track holds floats. Fixed point is the default for data a producer controls, so float use stays a
    /// visible choice.
    FloatSeries { track: TrackId },
}

/// A switch of an events track's live log: the record blocks of an events chain that carry the items of slow tracks
/// before their chunks are sealed. Switched on, the log holds every item of the track not yet in a chunk, from item
/// `first_ordinal` on; switched off, it holds none once the track's next chunk is sealed.
#[derive_shrink_wrap(borrowed, owned(feature = "std"), derive(Debug, Clone, Copy, PartialEq, Eq, Hash))]
pub struct LiveLogMark {
    /// The track's number in the result.
    pub track: u32,
    pub on: bool,
    /// Ordinal of the first item of the track not yet in a chunk.
    pub first_ordinal: u64,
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
