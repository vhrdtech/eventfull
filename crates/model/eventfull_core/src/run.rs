//! Runs: one producer run's output: its run record, its chains, and what the store notes about it.

use shrink_wrap::prelude::*;
use ww_version::FullVersion;
#[cfg(feature = "std")]
use ww_version::FullVersionOwned;

#[cfg(feature = "std")]
use ww_tape::TypedItemOwned;

#[cfg(feature = "std")]
use crate::ids::TrackIdentityOwned;

use crate::ends::TrackEnd;
#[cfg(feature = "std")]
use crate::ends::TrackEndOwned;
use crate::ids::{ContentHash, ItemRef, RunId, TrackId, TrackIdentity};
use eventfull_time::{ClockSpan, TickSpan};
use ww_tape::TypedItem;

/// What a producer run was: who ran, with what settings, on which inputs, over which range.
///
/// Part of the run, written in its describe. Its [id bytes](RunRecordOwned::id_bytes), hashed, give the [RunId]
/// (with a nonce), so it holds nothing that differs between two runs of the same inputs: no wall time (that is the
/// [began](crate::Call::Began) entry's), no machine name.
#[derive_shrink_wrap(owned(feature = "std"), derive(Debug, Clone, PartialEq))]
pub struct RunRecord<'i> {
    pub producer: Producer<'i>,
    /// The settings the producer declared, typed by its bundle.
    pub settings: Option<TypedItem<'i>>,
    /// The runs read, with the tracks read of each and their ranges (lineage).
    pub inputs: RefVec<'i, InputRead<'i>>,
    /// The range the run covers, on a named clock; none for "all of what the inputs hold". With
    /// [Self::covers_parts], their hull: a reader that knows only this field takes the whole range.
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
    /// The parts of [Self::covers] the run covers, on its clock, when it covers several separate ranges: sorted, apart
    /// (no two touch), none an instant, their hull `covers`. The ticks between them are not covered: the run is not
    /// current there. Empty for all of `covers`. [RunRecordOwned::covers_gaps] checks them.
    #[default = Default::default()]
    #[since = "w4.9"]
    pub covers_parts: RefVec<'i, TickSpan>,
}

/// [RunRecord] as it was at w4.8, before the fields appended since: the first of a record's [id
/// bytes](RunRecordOwned::id_bytes). Frozen: a field appended to [RunRecord] gets an [IdAppended] variant instead.
#[derive_shrink_wrap(owned(feature = "std"), derive(Debug, Clone, PartialEq))]
struct RunRecordIdBase<'i> {
    producer: Producer<'i>,
    settings: Option<TypedItem<'i>>,
    inputs: RefVec<'i, InputRead<'i>>,
    covers: Option<ClockSpan>,
    application: Option<TypedItem<'i>>,
    #[default = Default::default()]
    aliases: RefVec<'i, RunId>,
}

/// A field appended to [RunRecord] after w4.8, in a record's [id bytes](RunRecordOwned::id_bytes) when it is not at
/// its default.
#[derive_shrink_wrap(owned(feature = "std"), derive(Debug, Clone, PartialEq), ww_repr = u4)]
enum IdAppended<'i> {
    /// [RunRecord::covers_parts], not empty.
    CoversParts { parts: RefVec<'i, TickSpan> },
}

/// Most [RunRecord::covers_parts] a record holds: a run over a few thousand separate ranges at most.
pub const COVERS_PARTS_MAX: usize = 1 << 16;

/// Why a run record's [RunRecord::covers_parts] state no set of ranges.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CoversPartsRefused {
    /// Parts without [RunRecord::covers].
    NoCovers,
    /// More parts than [COVERS_PARTS_MAX].
    AboveMax { parts: usize },
    /// Part `index` is an instant.
    Instant { index: usize },
    /// Part `index` starts before the end of the part before it, or at it: parts are sorted and apart.
    NotApart { index: usize },
    /// The parts' hull is not [RunRecord::covers]'s span.
    NotHull,
}

#[cfg(feature = "std")]
impl RunRecordOwned {
    /// The bytes a [RunId] hashes: the record as it was at w4.8, then each field appended since that is not at its
    /// default, tagged. A record whose appended fields are at their defaults keeps the id it had before they existed.
    ///
    /// # Errors
    ///
    /// The record doesn't encode.
    pub fn id_bytes(&self) -> Result<Vec<u8>, shrink_wrap::Error> {
        let base = RunRecordIdBaseOwned {
            producer: self.producer.clone(),
            settings: self.settings.clone(),
            inputs: self.inputs.clone(),
            covers: self.covers,
            application: self.application.clone(),
            aliases: self.aliases.clone(),
        };
        let mut bytes = base.to_ww_bytes_owned()?;
        if !self.covers_parts.is_empty() {
            let parts = IdAppendedOwned::CoversParts { parts: self.covers_parts.clone() };
            bytes.extend(parts.to_ww_bytes_owned()?);
        }
        Ok(bytes)
    }

    /// The ticks of [RunRecord::covers] its [RunRecord::covers_parts] leave out, sorted and apart; empty without parts.
    ///
    /// # Errors
    ///
    /// [CoversPartsRefused] when the parts break a rule of [RunRecord::covers_parts].
    pub fn covers_gaps(&self) -> Result<Vec<TickSpan>, CoversPartsRefused> {
        let parts = self.covers_parts.as_slice();
        let (Some(first), Some(last)) = (parts.first(), parts.last()) else {
            return Ok(Vec::new());
        };
        let Some(covers) = self.covers else {
            return Err(CoversPartsRefused::NoCovers);
        };
        if parts.len() > COVERS_PARTS_MAX {
            return Err(CoversPartsRefused::AboveMax { parts: parts.len() });
        }
        if let Some(index) = parts.iter().position(|p| p.is_instant()) {
            return Err(CoversPartsRefused::Instant { index });
        }
        let mut gaps = Vec::with_capacity(parts.len() - 1);
        for (index, (before, after)) in parts.iter().zip(parts.iter().skip(1)).enumerate() {
            match TickSpan::new(before.end(), after.start()).filter(|g| !g.is_instant()) {
                Some(gap) => gaps.push(gap),
                None => return Err(CoversPartsRefused::NotApart { index: index + 1 }),
            }
        }
        if first.start() != covers.span.start() || last.end() != covers.span.end() {
            return Err(CoversPartsRefused::NotHull);
        }
        Ok(gaps)
    }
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
    /// The content hash of the input's last close record when the run opened it: what was read is the input's bytes up
    /// to that close. None when the input had no close record then (it was read from an unclosed tail), or for a
    /// backfill run's parent.
    #[default = Default::default()]
    pub last_close: Option<ContentHash>,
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
}

/// Why a source's pieces don't fold over a range.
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
    /// The run that kept no lineage: one file holds many runs.
    pub of: RunId,
    /// The first input opened: its run and track.
    pub run: RunId,
    pub track: TrackId,
}

/// A run as its files describe it: its whole id, its record, what the store noted about it and its chains. A typed
/// item of track 0 of every file holding the run's tracks, whose [TrackDef](ww_tape::TrackDefOwned)s name the run as
/// their owner ([RunId::to_tape]).
///
/// A run may have several: one written when it begins, then one for each thing added later (a note, a stream chain,
/// shared tracks). All hold the same id and record; a reader takes the union of their notes and manifests, and a
/// writer writes only what is new. Only the record is part of the [RunId].
#[derive_shrink_wrap(owned(feature = "std"), derive(Debug, Clone, PartialEq))]
pub struct RunDescribe<'i> {
    pub id: RunId,
    pub record: RunRecord<'i>,
    /// Each once.
    pub notes: RefVec<'i, StoreNote>,
    /// The run's chains and their tracks, by id only: each track's definition is in the chain that holds it.
    pub manifest: RefVec<'i, ChainEntry<'i>>,
    /// Where the closed run's series tracks and its tracks in stream files end, a hint ([TrackEnd]): at most one for a
    /// track and chain over all of the run's describe items, else a reader ignores those of that track and chain.
    #[default = Default::default()]
    #[since = "w4.21"]
    pub ends: RefVec<'i, TrackEnd<'i>>,
}

/// One chain of a run and the tracks it holds.
#[derive_shrink_wrap(owned(feature = "std"), derive(Debug, Clone, PartialEq, Eq))]
pub struct ChainEntry<'i> {
    pub chain: ChainRef,
    /// The shared chain's tracks: events, spans and the series slow enough to share it; empty for a stream chain,
    /// whose one track the chain names.
    pub tracks: RefVec<'i, TrackId>,
}

/// The definitions of a track no block of its chain names: a typed describe item a chain puts at each close for such a
/// track, since a tape writes a track's definition only with the track's data. They are the track's and what it names
/// (its clocks, the maps between them, its bundles), in the order a tape puts them. A reader takes each where its
/// chain holds no definition of that slot.
#[derive_shrink_wrap(owned(feature = "std"), derive(Debug, Clone, PartialEq, Eq))]
pub struct Declared<'i> {
    /// Each a ww_tape `Describe` record's bytes: kept as bytes, so this crate's bundle, which every piece holds,
    /// doesn't take in ww_tape's describe types.
    pub definitions: RefVec<'i, RefVec<'i, u8>>,
}

/// That a piece of a project file holds every definition of the pieces before it: a typed describe item, put last by a
/// store that gathered what an opening needs in that piece. A reader of a file that ends with the piece takes them there, and
/// leaves the definitions of the pieces before unread.
///
/// It is a hint: a reader that doesn't know it reads every piece and finds the same. It counts in the piece it names alone, so
/// a copy of it in another file or piece says nothing. What the pieces before say again, in items the piece holds as one (a
/// run's [RunDescribe]s), or in definitions replaced since, is not held as it was.
#[derive_shrink_wrap(borrowed, owned(feature = "std"), derive(Debug, Clone, Copy, PartialEq, Eq, Hash))]
pub struct DefinitionsGathered {
    /// The piece's id, ww_tape's `PieceId`: made from all that the chain holds before the piece.
    pub piece: [u8; 16],
}

/// Which chain of a run: the shared one, in the project file or the run's own file (event and span tracks, slow
/// series), or the stream chain of a high-rate series track, in a stream file of its own.
#[derive_shrink_wrap(borrowed, owned(feature = "std"), derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash), ww_repr = u4)]
pub enum ChainRef {
    Shared,
    Stream(TrackId),
}

/// What the store says about a run that its run record doesn't, in its [RunDescribe]: written by the store, never by
/// a producer. Not part of the [RunRecord], so the [RunId] doesn't depend on it.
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
    /// The run read all of track `track` of run `run`, which held `items` sealed items (samples, time steps, state
    /// puts), its backfill runs' among them, when this run closed: more of them later is what this run lacks. Of
    /// several notes on one track the one of most items holds.
    #[since = "w4.16"]
    ReadUpTo { run: RunId, track: TrackId, items: u64 },
    /// Events track `map` tells which numbers the items of track `of` had in the feed they came through, where those
    /// differ from their own: one [FeedStretch] at each item from which on the difference changes. Written with the
    /// first of them, not at the close, so a run that a crash ended has it.
    #[since = "w4.18"]
    FeedNumbers { map: TrackId, of: TrackId },
    /// The run holds what a module put out, or a copy of that. Its clock maps count for clocks that only it knows, never
    /// between two clocks of other runs: a module is not trusted with the time of recordings.
    #[since = "w4.18"]
    ByModule,
}

/// Where the numbers of a track that came through a feed change against those it had there: an item of a
/// [StoreNote::FeedNumbers] track.
#[derive_shrink_wrap(borrowed, owned(feature = "std"), derive(Debug, Clone, PartialEq, Eq))]
pub struct FeedStretch<'i> {
    /// The run and track it came from, and the number there of the first item from here on.
    pub item: ItemRef,
    /// What was left out just before that item, a cause after the other in order. Empty where the feed began at a later
    /// item than the first.
    pub left_out: RefVec<'i, LeftOut>,
}

/// Items of a feed that did not come, for one cause.
#[derive_shrink_wrap(borrowed, owned(feature = "std"), derive(Debug, Clone, Copy, PartialEq, Eq, Hash))]
pub struct LeftOut {
    pub cause: LeftOutCause,
    /// How many, at least one.
    pub items: u64,
}

/// Why items of a feed did not come.
#[derive_shrink_wrap(borrowed, owned(feature = "std"), derive(Debug, Clone, Copy, PartialEq, Eq, Hash), ww_repr = unib32)]
pub enum LeftOutCause {
    /// The reader was too slow for a feed in real time, which went on at the newest item.
    FellBehind,
    /// The store they came from dropped them from memory before they were read.
    MemoryLimit,
    /// They were deleted there.
    Removed,
    /// Their block was damaged where it was kept.
    Damaged,
    /// Each alone was larger than a block that the reader took.
    TooLarge,
    /// A live source lost them before anybody could keep them.
    #[since = "w4.23"]
    SourceLost,
    /// A live source lost items and did not know how many. Each item left out stands for one such loss, of any size.
    #[since = "w4.23"]
    SourceLostUncounted,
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
