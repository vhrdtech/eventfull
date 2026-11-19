//! Runs: one producer run's immutable output: its run record, and why it was aborted when it was.

use shrink_wrap::prelude::*;
use ww_version::FullVersion;
#[cfg(feature = "std")]
use ww_version::FullVersionOwned;

#[cfg(feature = "std")]
use ww_tape::TypedItemOwned;

#[cfg(feature = "std")]
use crate::ids::TrackIdentityOwned;

use crate::ids::{RunId, TrackId, TrackIdentity};
use eventfull_time::ClockSpan;
use ww_tape::TypedItem;

/// What a producer run was: who ran, with what settings, on which inputs, over which range.
///
/// Part of the run, written in its describe. Its shrink_wrap bytes, hashed, give the [RunId] (with a nonce), so
/// it holds nothing that differs between two runs of the same inputs: no wall time (that goes to the store journal),
/// no machine name.
#[derive_shrink_wrap(owned(feature = "std"), derive(Debug, Clone, PartialEq))]
pub struct RunRecord<'i> {
    pub producer: Producer<'i>,
    /// The settings the producer declared, typed by its bundle.
    pub settings: Option<TypedItem<'i>>,
    /// The runs read, with the tracks read of each and their ranges (lineage).
    pub inputs: RefVec<'i, InputRead<'i>>,
    /// The range the run covers, on a named clock; none for "all of what the inputs hold".
    pub covers: Option<ClockSpan>,
    /// What the application wants kept with the run and eventfull doesn't interpret (R7): model hashes, runtime
    /// builds, a "not deterministic" flag.
    pub application: Option<TypedItem<'i>>,
    /// The ids the run had before it was copied under a new one (a project import that renames runs): a relation
    /// target, an input or a checkpoint naming one of them resolves to this run. Two runs claiming one id make a
    /// reference to it ambiguous, shown as such, never picked. Empty for a run written where it is. Part of the
    /// record, so a copy's id differs from the original's.
    #[default = Default::default()]
    pub aliases: RefVec<'i, RunId>,
}

/// Who wrote a run.
#[derive_shrink_wrap(owned(feature = "std"), derive(Debug, Clone, PartialEq, Eq))]
pub struct Producer<'i> {
    /// Stable name of the producer (`vad`, `ww link tap`).
    pub id: &'i str,
    pub version: FullVersion<'i>,
    /// Git commit of the producer's build, hex; empty when not known.
    pub git_sha: &'i str,
}

/// One input of a run: a run and each of its tracks the run read, with the range read.
///
/// A run named here is kept by gc while the run naming it is not deleted.
#[derive_shrink_wrap(owned(feature = "std"), derive(Debug, Clone, PartialEq, Eq))]
pub struct InputRead<'i> {
    pub run: RunId,
    /// The tracks read; empty when the run read none of its items (a backfill run names the run it is the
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

/// One input of a run read up to a point: an item of the run's lineage track, written as the run goes, so a run that
/// never finishes, or whose old pieces are removed, still says what it read. The checkpoints of one reader follow
/// each other without gaps or overlaps; a gap is a range the run skipped, named as such by the next checkpoint's
/// [Self::first].
///
/// A checkpoint states what was READ, never what the run's output was derived from: reading more than was used is
/// harmless. After a crash the output that survives may rest on reads past the last checkpoint written; those reads
/// are not known, and a run whose reader has no checkpoint with [Self::at_finish] says so.
///
/// It names the source track by run and track id, as a relation target does (ww_tape `RelationTarget`): exact for
/// runs eventfull writes, whose tracks have their piece's owner (zeros). In a ww_tape file whose tracks carry owners
/// of their own a track id alone may name several tracks, so such a reference is absent: resolving it gives a typed
/// error, never a guess by id alone.
#[derive_shrink_wrap(borrowed, owned(feature = "std"), derive(Debug, Clone, Copy, PartialEq, Eq, Hash))]
pub struct InputCheckpoint {
    pub run: RunId,
    pub track: TrackId,
    /// Which reader of the run: its place in the order the run opened its inputs, from 0. One input read twice has
    /// two readers, each with its own checkpoints.
    pub reader: u32,
    /// The first source item read whole since the reader's last checkpoint: the first item of a whole chunk.
    pub first: u64,
    /// The end of the items read whole: the end of the last whole chunk read; [Self::first] when none was.
    pub end: u64,
    /// The hash of the chunks of `first..end`, or why there is none.
    pub hash: RangeHashed,
    /// Items read past `end`: final items whose chunks were not hashed yet, or, for a reader past the final items,
    /// open items; None when none was.
    pub tail: Option<OpenRead>,
    /// The reader reads past the source's final items, whose ordinals may still change.
    pub past_final: bool,
    /// Late items found in the source among those an earlier checkpoint's tail read past the final items: the items
    /// read were read before them.
    pub late: u64,
    /// The source track's items that came late and went to its backfill run, as its writer counted them when this
    /// checkpoint was written: a reader of the track's own items never sees them.
    pub source_late: u64,
    /// Written at the run's finish: the reader's reads end here, every one named.
    pub at_finish: bool,
}

/// The range hash of a checkpoint's whole chunks from `TrackHash::START`: equal to ww_tape's `TapeReader::range_hash`
/// over the same chunks, the same in any file holding them, checked alone, without the checkpoints before it.
#[derive_shrink_wrap(borrowed, owned(feature = "std"), derive(Debug, Clone, Copy, PartialEq, Eq, Hash), ww_repr = u4)]
pub enum RangeHashed {
    /// Folded over every chunk of the range: `stated` chunks by the unit hash the source's writer stated for them at
    /// seal (what their index entries state too), a statement that only a verify read proves; `read` chunks read and
    /// hashed. The store's writer folds stated units only: `read` is 0.
    Folded { hash: [u8; 32], stated: u64, read: u64 },
    /// No hash: a fold over a finished source piece met what it can't vouch for. The store's writer, whose fold reads
    /// no file, never writes it.
    NotFolded { why: Unfolded },
}

/// Why a checkpoint's range has no hash.
#[derive_shrink_wrap(borrowed, owned(feature = "std"), derive(Debug, Clone, Copy, PartialEq, Eq, Hash), ww_repr = u4)]
pub enum Unfolded {
    /// Bytes of the source's pieces walked without their index that no block explains: chunks of the range may be lost.
    Skipped { bytes: u64 },
    /// Pieces whose head doesn't read: no head vouches for the track's number there.
    Headless { pieces: u64 },
    /// The source's pieces don't read as the range needs: an index that names other chunks, overlapping chunks.
    Unreadable,
}

/// What a reader read past the items it hashed: how many, and the start of the last one. For a reader past the final
/// items, when a later checkpoint hashes that stretch, more source items starting at or before `last_start` than
/// `count` means late items went in among those read.
#[derive_shrink_wrap(borrowed, owned(feature = "std"), derive(Debug, Clone, Copy, PartialEq, Eq, Hash))]
pub struct OpenRead {
    pub count: u64,
    pub last_start: i64,
}

/// A run that read inputs and kept no lineage of them (eventfull_store's `RunOptions::lineage` off): a typed describe
/// item written when it opens its first input, so what it read is known to be unknown, never taken for nothing read.
#[derive_shrink_wrap(borrowed, owned(feature = "std"), derive(Debug, Clone, Copy, PartialEq, Eq, Hash))]
pub struct LineageOff {
    /// The first input opened: its run and track.
    pub run: RunId,
    pub track: TrackId,
}

/// Why a producer stopped a run early: a typed describe item written just before ww_tape's finish block in state
/// aborted. How a run ended, its content hash and what each track holds are the finish block's own (ww_tape `Finish`,
/// `TrackRange`); this is the one thing it doesn't carry.
#[derive_shrink_wrap(owned(feature = "std"), derive(Debug, Clone, PartialEq, Eq))]
pub struct Abort<'i> {
    pub reason: &'i str,
}

/// The chains of a run as of the describe set holding it: a typed describe item every chain carries, so any one
/// file names its siblings and a reader finds a chain that is missing. It names chains and tracks by id only; each
/// track's definition is in the chain that holds it. It only grows: a chain started later is in every manifest
/// written after it, and a reader takes the union. It is not part of the [RunRecord], so the [RunId] doesn't
/// depend on it.
#[derive_shrink_wrap(owned(feature = "std"), derive(Debug, Clone, PartialEq, Eq))]
pub struct RunManifest<'i> {
    pub run: RunId,
    pub chains: RefVec<'i, ChainEntry<'i>>,
}

/// One chain of a run and the tracks it holds.
#[derive_shrink_wrap(owned(feature = "std"), derive(Debug, Clone, PartialEq, Eq))]
pub struct ChainEntry<'i> {
    pub chain: ChainRef,
    /// The shared chain's tracks: events, spans and the series slow enough to share it; empty for a series track's
    /// own chain, whose one track the chain names.
    pub tracks: RefVec<'i, TrackId>,
}

/// Which chain of a run: the shared one (event and span tracks, slow series), or a high-rate series track's own.
#[derive_shrink_wrap(borrowed, owned(feature = "std"), derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash), ww_repr = u4)]
pub enum ChainRef {
    Events,
    Series(TrackId),
}

/// What the store says about a run that its run record doesn't: a typed describe item every chain carries, written
/// by the store, never by a producer. Not part of the [RunRecord], so the [RunId] doesn't depend on it.
#[derive_shrink_wrap(borrowed, owned(feature = "std"), derive(Debug, Clone, Copy, PartialEq, Eq, Hash), ww_repr = u4)]
pub enum StoreNote {
    /// A series track holds floats. Fixed point is the default for data a producer controls, so float use stays a
    /// visible choice.
    FloatSeries { track: TrackId },
    /// The run is a backfill run of run `of`: it holds late items of it, is read in its layers and is kept and
    /// deleted with it.
    Backfill { of: RunId },
    /// The run holds run `of`'s events tracks merged with its backfill runs, strictly ordered: written by a straighten
    /// on the user's command, with `of`'s run record.
    Straightened { of: RunId },
    /// Events track `map` of a straightened run maps the items of its events track `of` to the items they came
    /// from: one [OriginStretch] per item, in order of [OriginStretch::first].
    OriginMap { map: TrackId, of: TrackId },
    /// Events track `map` of a straightened run holds the [OriginStretch]es of its events track `of` in order of
    /// source run, then [OriginStretch::source_first]: what an item of a source became.
    OriginBySource { map: TrackId, of: TrackId },
}

/// What a read found of one chunk's stored bytes: a store keeps verdicts in memory only and never writes them, and an
/// application that wants them kept appends this record to a track of its own.
#[derive_shrink_wrap(borrowed, owned(feature = "std"), derive(Debug, Clone, Copy, PartialEq, Eq, Hash))]
pub struct ChunkVerdictRecord {
    pub run: RunId,
    pub track: TrackId,
    /// Ordinal of the chunk's first item.
    pub first_item: u64,
    /// Which stored copy of the bytes: 0 for the chunk's piece.
    pub backing: u8,
    pub verdict: ChunkVerdictKind,
}

/// What a check found of a chunk's stored bytes.
#[derive_shrink_wrap(borrowed, owned(feature = "std"), derive(Debug, Clone, Copy, PartialEq, Eq, Hash), ww_repr = u4)]
pub enum ChunkVerdictKind {
    /// They passed their check.
    Intact,
    /// They failed it, and no salvaging read tried them yet.
    Failed,
    /// They failed it and a salvaging read took what it could.
    Salvaged,
    /// They failed it and a salvaging read found nothing to take.
    Damaged,
}

/// Consecutive items of a straightened run that came, in the same order, from consecutive items of one run: an item
/// of a [StoreNote::OriginMap] track, from the start of the stretch's first item to that of its last.
#[derive_shrink_wrap(borrowed, owned(feature = "std"), derive(Debug, Clone, Copy, PartialEq, Eq, Hash))]
pub struct OriginStretch {
    /// Ordinal in the straightened run of the stretch's first item.
    pub first: u64,
    /// Items in the stretch, at least one.
    pub count: u64,
    /// The run they came from: the run straightened or one of its backfill runs.
    pub source: RunId,
    /// Ordinal in `source` of the stretch's first item.
    pub source_first: u64,
}

/// A sequence of items that came several times in a row in an events track: the payload of an item of a track of
/// repeats, which spans the repeated items.
#[derive_shrink_wrap(owned(feature = "std"), derive(Debug, Clone, PartialEq, Eq))]
pub struct RepeatedSequence<'i> {
    /// Times the sequence came in a row, at least 2.
    pub cycles: u64,
    /// The payloads of the sequence's items, in order.
    pub sequence: RefVec<'i, RefVec<'i, u8>>,
}

/// A switch of an events track's live log: the record blocks of an events chain that carry the items of slow tracks
/// before their chunks are sealed. Switched on, the log holds every item of the track not yet in a chunk, from item
/// `first_ordinal` on; switched off, it holds none once the track's next chunk is sealed.
#[derive_shrink_wrap(borrowed, owned(feature = "std"), derive(Debug, Clone, Copy, PartialEq, Eq, Hash))]
pub struct LiveLogMark {
    /// The track's number in the run.
    pub track: u32,
    pub on: bool,
    /// Ordinal of the first item of the track not yet in a chunk.
    pub first_ordinal: u64,
}

#[cfg(feature = "std")]
impl RunRecordOwned {
    /// The id of a run of this record with `nonce` (0 in deterministic mode): the first 16 bytes of SHA-256 over
    /// the record's shrink_wrap bytes. `None` when the record doesn't encode.
    pub fn run_id(&self, nonce: u64) -> Option<RunId> {
        use sha2::Digest;
        let bytes = self.to_ww_bytes_owned().ok()?;
        let digest = sha2::Sha256::digest(&bytes);
        let record = digest.get(..16)?.try_into().ok()?;
        Some(RunId { record, nonce })
    }

    /// The id of a run the store writes from this record with its `note` and `nonce`: the first 16 bytes of SHA-256
    /// over the record's shrink_wrap bytes, then the note's. A producer's run of any record hashes the record alone,
    /// so the two never meet. `None` when the record or the note doesn't encode.
    pub fn run_id_noted(&self, nonce: u64, note: &StoreNote) -> Option<RunId> {
        use sha2::Digest;
        let mut h = sha2::Sha256::new();
        h.update(self.to_ww_bytes_owned().ok()?);
        h.update(note.to_ww_bytes_owned().ok()?);
        let record = h.finalize().get(..16)?.try_into().ok()?;
        Some(RunId { record, nonce })
    }
}
