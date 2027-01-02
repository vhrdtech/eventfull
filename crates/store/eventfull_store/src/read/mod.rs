//! Reading a run back: its chains of tape pieces, a directory of every track's chunks, its items.
//!
//! A [ChainReader] takes the piece sources of one chain ([PieceSources]: files, bytes) and finds their pieces with
//! ww_tape's [TapeReader]: a finished piece by its tail, an unfinished one from its newest checkpoint or a scan, so a
//! file cut anywhere reads up to its last good block. [check_chain](ww_tape::piece::check_chain) orders the pieces and
//! says whether the chain is whole, cut at its head (the first pieces deleted) or open. A source is open only while
//! it is read, so a chain of thousands of pieces holds a bounded number of files open ([OpenFiles]).
//!
//! [ReadMode::Prefix], the default, trusts each piece's index and reads every block it lists that reads. A piece's
//! definitions and typed items are looked up by the index's state entries ([TapeReader::definitions_at]), each
//! slot's newest record that reads, so a bad block of definitions costs the copy behind it; a bad record block of
//! data costs its records and the live logs it may have held ([ChainReader::damage]), a bad chunk ends a read of items or samples, which returns what came
//! before it and says where it stopped ([ItemsRead::stopped]). Damage never fails the open.
//! [ReadMode::Salvage] walks every byte instead ([Recovery::Resync]): it reads on after damage, takes chunk blocks
//! whose payload is damaged but whose head is good, and marks the items that may be wrong ([EventItem::suspect],
//! [SampleRun::suspect]).
//!
//! A series track's samples are timed by the grids their chunk heads carry, followed through the index entries
//! ([ChainReader::series_timeline]), and read as runs of consecutive samples ([ChainReader::samples]), or zoomed out as their stored summary nodes
//! ([ChainReader::series_summaries]). A [RunReader] opens every chain of a run.

use std::collections::{BTreeMap, BTreeSet};
use std::io::Read;
use std::ops::Range;
use std::sync::Arc;
use std::sync::atomic::AtomicBool;

use eventfull_core::{ChainRef, RunId, TrackId};
use eventfull_time::{Tick, TickSpan};
use ww_tape::index::IndexEntry;
use ww_tape::piece::{ChainEnd, ChainReport};
use ww_tape::{
    Block, BlockKind, ByteSource, CHUNK_HEAD_PREFIX, ChunkHead, FileBlocks, FileError, HEADER_LEN, ItemHash, PieceInfo, Recovery, Sample,
    SampleShape, Samples, SeriesGrid, SeriesTimeline, TapeReader, TrackKindOwned,
};
use ww_tape::{EntrySpan, ItemNum, TrackHash};
use ww_tape_codecs::samples::SampleError as SampleColumnError;

use crate::describe::{Described, Logged, Passed, TrackOwner, Wires};
use crate::error::{CodecError, Refused, StoreError};
use crate::files::away::whole;
use crate::files::{FileSystem, StoreFiles};
use crate::held_pieces::HeldPieces;
use crate::keep_hole::Gone;
use crate::kinds::is_chunk;
use crate::live::{ChunkCache, ChunkKey, Dropped, OpenChunk};
use crate::livelog::{LIVE_LOG_TRACK, LogReader, LogStep, LoggedBlocks};
use crate::marks::Marks;
use crate::open_series::OpenSeries;
use crate::relations::StoredValues;
use crate::short::ShortFile;
use crate::sync::Mutex;
use crate::verdicts::VerdictTable;
use known::KnownDefinitions;

mod bytes;
pub(crate) mod check;
pub(crate) mod chunk;
mod chunk_list;
mod digest;
mod directory;
mod event_nodes;
mod event_tree;
mod events;
mod explain;
mod further;
mod grid;
pub(crate) mod group_sums;
pub mod held;
pub(crate) mod joined;
pub(crate) mod kept;
mod keyed;
pub(crate) mod known;
mod layout_report;
mod numbers;
mod paged_dir;
pub(crate) mod project_index;
mod pyramid;
mod refresh;
mod relations;
mod residency;
mod rule_holes;
mod sealed;
mod segmented;
mod segments;
mod series_bits;
mod series_columns;
mod series_flags;
mod series_reads;
mod series_summaries;
mod series_tail;
mod series_timeline;
mod shared_pages;
mod state_ordinals;
mod state_puts;
mod together;
mod work;
use crate::sources::{ChainPlace, OpenFiles, PieceBytes, PieceFiles, PieceSources, ProjectPieces};
use crate::stream_place::StreamPlace;
pub use bytes::TrackBytes;
pub(crate) use check::{Copy, Fetched, Keep};
pub(crate) use chunk::{ChunkTimes, ItemColumns, ParsedChunk, decode_items, read_items};
pub use chunk_list::INDEX_PAGES_BYTES_DEFAULT;
pub(crate) use chunk_list::Lists;
pub(crate) use directory::{Directory, Entry};
pub use event_tree::{TreeNode, TreeRead, tree_node_items};
pub(crate) use events::{Access, EventDir, Fetch, FetchPrefix, HeldBy, OpenItems, Paged, Ram};
pub use events::{
    ChunkChecks, DamagedChunk, EventCount, EventReads, EventSummary, ITEMS_BATCH, ITEMS_BATCH_FIRST, ItemTimes, LEAF_ITEMS, LOST_SPANS_MAX,
    LackingTimes, LeafNode, TimesBatch, TimesIter, Verified,
};
pub use explain::{
    Answered, BlockFacts, ChunkCodec, ChunkFacts, ChunkGroup, ChunksExplain, EXPLAIN_COLUMNS_MAX, EXPLAIN_STRETCHES_MAX, LevelBlocks,
    RAW_ITEM_BYTES, ReadCounters, Rung, Stretch, StretchKind,
};
pub use grid::{GridBlocks, GridCells, GridIndex, GridNode, GridShape, GridStretch, GridValues, GridVisit};
pub use group_sums::{GROUP_SUMS_BYTES_MAX, GroupSumsStats};
pub use held::{Held, Numbered};
pub use joined::{
    JoinedItems, JoinedReads, JoinedRun, JoinedSegments, JoinedTimes, LATE_INDEX_BYTES_DEFAULT, LATE_ITEMS_FRAME_MAX, LATE_ITEMS_MAX, Late,
    LateRead, LateSeen,
};
pub use keyed::{KeyAt, KeyValue, KeysAt};
pub use layout_report::{
    BytePlace, ColumnBytes, LAYOUT_BUCKETS_MAX, LAYOUT_SPANS_MAX, LayoutBucket, LayoutFold, LayoutPart, LayoutSpan, LayoutSpans, SpanKind,
    SpanOwner, SpanTicks,
};
pub use numbers::{NumberBufs, zero_of};
pub use refresh::Refreshed;
pub(crate) use relations::BoundsKept;
pub use relations::{
    CONTEXT, ContextAt, PARENT, Placed, RELATION_BOUNDS_KEPT_MAX, RELATION_SCAN_CHUNKS_MAX, Related, Relations, Scanned, TARGET_RUN_LEN,
    target_run,
};
pub use residency::{Residency, ResidencyColumn, ResidencyRead, ResidencyVersion};
pub use sealed::SealedEnd;
pub use segments::{Segment, Segments};
pub use series_bits::BitsPart;
pub use series_columns::{ColumnStats, SeriesColumns};
pub use series_reads::SeriesReads;
pub use series_summaries::{GROUP_SHIFT_MAX, NodeView, SERIES_BLOCKS_KEPT, SummaryNode, SummaryRead};
pub use series_tail::TAIL_NODES_MAX;
use series_timeline::SeriesRead;
pub(crate) use state_puts::StatePart;
pub use work::ReaderWork;

/// How a reader takes damage.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum ReadMode {
    /// Each piece by its index: blocks that don't read are passed over.
    #[default]
    Prefix,
    /// Every good block of every piece, damaged chunks salvaged.
    Salvage,
}

/// One chunk of a track: where it is and what it holds.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ChunkRef {
    /// Index into [ChainReader::pieces].
    pub piece: usize,
    /// Where the block starts in its piece's source.
    pub offset: u64,
    pub len: u32,
    pub first_item: u64,
    pub count: u64,
    pub first_tick: i64,
    pub last_tick: i64,
    pub latest_end: i64,
    /// The smallest and the largest value of the track's range relation in the chunk, from its index entry
    pub range: Option<(u64, u64)>,
    /// A relation that never decreases starts again in this chunk (an accepted break)
    pub relation_break: bool,
    /// A series chunk marked a grid start: its grid or scale isn't the one of the chunk before it in its piece
    /// ([ww_tape::GridFollow] reads its head)
    pub grid_start: bool,
}

impl ChunkRef {
    /// Whether this chunk is `other` written again elsewhere, by all their index entries say: the same items, ticks,
    /// length and marks. A gather writes a scattered track's chunks again in a row (CORE-252).
    pub(crate) fn is_again(&self, other: &Self) -> bool {
        Self { piece: other.piece, offset: other.offset, ..*self } == *other
    }

    /// Whether this chunk and `other` say they are the same one of their track: the same first item. A quiet chunk of a
    /// bank of digital signals, in which no signal changed, has the first item of the chunk after it too: its start tells
    /// it apart.
    pub(crate) fn is_same(&self, other: &Self) -> bool {
        self.first_item == other.first_item && (self.first_tick == other.first_tick || (self.count > 0 && other.count > 0))
    }

    /// Past its last item.
    pub fn end_item(&self) -> u64 {
        self.first_item.saturating_add(self.count)
    }

    /// What its index entry tells of a series chunk, as [GridFollow] takes it.
    fn span(&self) -> EntrySpan {
        EntrySpan {
            offset: self.offset,
            first_item: ItemNum::new(self.first_item),
            count: self.count,
            first_tick: self.first_tick,
            last_tick: self.last_tick,
            grid_start: self.grid_start,
        }
    }
}

/// A piece of the chain: which source, which of the pieces ww_tape found in it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PieceAt {
    pub source: usize,
    pub piece: usize,
}

/// One item of an events track.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EventItem {
    /// Its number in the track, 0 for the first item of the run.
    pub ordinal: u64,
    pub start: i64,
    /// The start for an instant.
    pub end: i64,
    pub flags: u32,
    pub payload: Vec<u8>,
    /// Read from a damaged chunk where its group or payload failed a check: may be wrong.
    pub suspect: bool,
}

/// Consecutive samples of a series track, frames interleaved as they were written.
#[derive(Debug, Clone, PartialEq)]
pub struct SampleRun<T> {
    /// Index of the first sample in the track.
    pub first_index: u64,
    /// Every channel of each sample, a complex value as its two parts.
    pub values: Vec<T>,
    /// Read from a damaged column ([ReadMode::Salvage]): may be wrong.
    pub suspect: bool,
}

/// Bytes a reader passed over, or a block a [ReadMode::Prefix] read passed over.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Damage {
    pub source: usize,
    pub offset: u64,
    /// Bytes passed over; for a salvaged chunk or a bad block its length.
    pub len: u64,
    /// The ordinals of the chunk's items, where the damage is a chunk's and its entry is known; None for bytes a
    /// scan passed over and blocks no entry names.
    pub ordinals: Option<Ordinals>,
}

impl Damage {
    /// Whether `other` lies within it, both of one source.
    pub(crate) fn holds(&self, other: &Self) -> bool {
        self.source == other.source && self.offset <= other.offset && other.end() <= self.end()
    }

    /// Whether the two share bytes, both of one source.
    pub(crate) fn meets(&self, other: &Self) -> bool {
        self.source == other.source && self.offset < other.end() && other.offset < self.end()
    }

    /// Where its bytes end.
    fn end(&self) -> u64 {
        self.offset.saturating_add(self.len)
    }

    /// `len` bytes at `offset` of source `source`, no ordinals known.
    pub fn new(source: usize, offset: u64, len: u64) -> Self {
        Self { source, offset, len, ordinals: None }
    }

    /// The damage of a chunk holding items `first..past`.
    pub fn with_ordinals(self, first: u64, past: u64) -> Self {
        Self { ordinals: Some(Ordinals { first, past }), ..self }
    }
}

/// A stretch of a piece that none of its lists covers: bytes that don't read, or a piece whose index gave nothing.
#[derive(Debug, Clone, Copy)]
pub(crate) struct LostStretch {
    pub at: Damage,
    /// How many blocks of data went with it, by the count each block carries: chunks, summaries, records, definitions.
    /// None where that can't be told.
    pub blocks: Option<u64>,
    /// Whether indexes and closes fill it: puts lost there are in no count
    pub is_structure: bool,
}

impl LostStretch {
    /// Whether nothing but indexes and closes was there: the entries found by a scan are all.
    pub(crate) fn is_index_alone(&self) -> bool {
        self.blocks == Some(0) && self.is_structure
    }
}

/// Where pass one puts what it can't read of a source.
pub(crate) struct PassedOver<'a> {
    pub damage: &'a mut Vec<Damage>,
    pub stretches: &'a mut Vec<LostStretch>,
}

impl PassedOver<'_> {
    /// Note `lost` of the piece starting at `start` of source `source`, once each: among the damage too unless it held
    /// an index or a close alone.
    fn note(&mut self, (source, start): (usize, u64), lost: impl IntoIterator<Item = LostStretch>) {
        // pieces are taken in file order: those of this one noted before, if any, are the newest
        let of_piece = self.stretches.iter().rev().take_while(|s| s.at.source == source && s.at.offset >= start);
        let noted: BTreeSet<u64> = of_piece.map(|s| s.at.offset).collect();
        for s in lost.into_iter().filter(|s| !noted.contains(&s.at.offset)) {
            if !s.is_index_alone() {
                self.damage.push(s.at);
            }
            self.stretches.push(s);
        }
    }
}

/// Ordinals of a track's items: from `first` to before `past`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Ordinals {
    pub first: u64,
    pub past: u64,
}

/// The items a read found, and where a [ReadMode::Prefix] read stopped at damage.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ItemsRead {
    /// The items, in order, up to the damage.
    pub items: Vec<EventItem>,
    /// The first bad chunk; None when every chunk read.
    pub stopped: Option<Damage>,
}

/// The samples a read found, and where a [ReadMode::Prefix] read stopped at damage.
#[derive(Debug, Clone, PartialEq)]
pub struct SamplesRead<T> {
    /// The runs of samples, in order, up to the damage.
    pub runs: Vec<SampleRun<T>>,
    /// The first bad chunk; None when every chunk read.
    pub stopped: Option<Damage>,
    /// The chunks the read looked at: those holding an item of the range.
    pub chunks_visited: usize,
}

/// How a [ChainReader::visit_samples] ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SamplesVisited {
    /// The first bad chunk; None when every chunk read.
    pub stopped: Option<Damage>,
    /// The chunks the read looked at, as [SamplesRead::chunks_visited] counts them.
    pub chunks_visited: usize,
}

/// The pieces of one chain, see the [module docs](self).
pub struct ChainReader<P: PieceSources> {
    sources: P,
    mode: ReadMode,
    /// What ww_tape found in each source held, by source number; empty for one that didn't open
    infos: Numbered<Arc<Vec<KeptPiece>>>,
    /// Length of each source held when it was opened
    lens: Numbered<u64>,
    /// The pieces holding data, in chain order, numbered from the first source held: a [ChunkRef] names its piece by
    /// that number, which stays when the pieces before it are dropped
    pieces: Numbered<PieceAt>,
    report: ChainReport,
    /// Shared with the run's index ([crate::parts::RunIndex::described]): one copy of what a closed run says
    described: Arc<Described>,
    /// Chunks of every track by identity id, by first item
    chunks: BTreeMap<u64, Held<ChunkRef>>,
    /// Summary blocks by (track id, level), by first item: read by [series_summaries] and [event_tree]
    summaries: BTreeMap<(u64, u8), Held<ChunkRef>>,
    /// Series tracks' chunks and summary blocks in closed pieces, by identity id, as pages of their index entries read
    /// on demand: those held of other pieces are in [Self::chunks] and [Self::summaries]
    paged: BTreeMap<u64, chunk_list::ChunkList>,
    /// The pages read for ranges of items, up to a budget
    page_cache: Mutex<chunk_list::PageCache>,
    /// The index pages of each source whose index was given, shared with its other readers
    shared_pages: BTreeMap<usize, Arc<shared_pages::SharedPages>>,
    /// The lists a samples read lists its chunks into, reused
    range_scratch: Mutex<chunk_list::RangeScratch>,
    /// Pages whose entries didn't read when a read needed them
    late_damage: Mutex<Vec<Damage>>,
    /// The pages of the indexes found damaged by a read, their entries found without them
    late_indexes: Mutex<Vec<Damage>>,
    /// The first place of each chunk held whole that the file holds twice, by track id and first item: the second is
    /// read ([one_per_first_item]), this one where that fails
    twice: BTreeMap<(u64, u64), ChunkRef>,
    /// The pages of tracks' chunks among them, by (track id, piece number, page)
    bad_pages: Mutex<BTreeSet<chunk_list::PageKey>>,
    /// Records of every track by number, as (tick, item), in the order found: record blocks of data; the puts of
    /// state tracks are in [Self::puts]
    records: BTreeMap<u32, Vec<(i64, Vec<u8>)>>,
    /// The puts of state tracks, by their index entries or as a walk read them
    puts: state_puts::StatePuts,
    /// The entry tracks' records in file order across tracks, by track number: the n-th of a number is its n-th
    /// record ([Self::entry_order])
    entry_order: Vec<u32>,
    /// Per piece by number, the records of each track found before it: where a dropped piece's records end
    record_marks: Numbered<BTreeMap<u32, usize>>,
    /// The hashes of the definitions taken from the last piece read by its index, ascending: each piece repeats those
    /// in force, decoded once
    definitions: Arc<[ItemHash]>,
    /// The definitions read of the chain's pieces by hash: a piece naming only these reads none
    known: KnownDefinitions,
    /// Items of the live log not in a chunk
    log: LogReader,
    damage: Vec<Damage>,
    /// What none of the lists of the pieces covers, in file order: those that held data are in [Self::damage] too
    stretches: Vec<LostStretch>,
    /// Places of [Self::damage] whose bytes are known to be a block: a head or an index named it
    attributed: BTreeSet<(usize, u64)>,
    /// Per events or series track id, the end of its items as chunk heads and index entries a salvaging walk read
    /// name them, chunks taken or not
    named_end: BTreeMap<u64, u64>,
    /// Sources that didn't open or hold no tape ww_tape reads, with why
    unread: Vec<(usize, StoreError)>,
    /// Each series track's timeline, built from its chunk heads as far as reads needed, each head once per reader: a
    /// refresh extends it, open frames lie over it until the next ones replace them
    timelines: Mutex<BTreeMap<TrackId, Arc<SeriesRead>>>,
    /// A chunk's head spoke against a stated end ([Self::unstate]): the reader takes no stated end from then on
    unstated: AtomicBool,
    /// Each events track's whole chunk directory ([Self::directory_kept]), made once per reader, kept also when a
    /// chunk failed it
    directories: Mutex<BTreeMap<TrackId, Arc<Directory>>>,
    /// The blocks of puts read, those found lost, and each state track's order of its puts
    state_reads: Mutex<state_puts::StateReads>,
    /// The gaps of state tracks ([RunReader::set_gaps]); none for a track without
    state_gaps: BTreeMap<TrackId, StateGaps>,
    /// What keep rules let go of in files ([RunReader::set_gaps]).
    rule_holes: rule_holes::RuleHoles,
    /// Each track's chunk directory over its pages, made once per reader ([paged_dir])
    paged_dirs: Mutex<BTreeMap<TrackId, paged_dir::DirKept>>,
    /// Each events track's leaf nodes for its paged directory ([Self::event_nodes])
    event_nodes: Mutex<BTreeMap<TrackId, event_nodes::NodesKept>>,
    /// Each grid track's blocks by the index of each piece ([grid]), listed on after a refresh that added to it
    grids: Mutex<BTreeMap<TrackId, grid::GridKept>>,
    /// The series summary blocks read, decoded, up to a bound ([series_summaries::SERIES_BLOCKS_KEPT])
    series_blocks: Mutex<series_summaries::SeriesBlocks>,
    /// Each series track's newest samples summarised by this reader ([series_tail])
    tails: Mutex<series_tail::Tails>,
    /// Bytes of each track's summary blocks, every level, summed on first ask after a refresh ([bytes])
    summary_bytes: Mutex<BTreeMap<TrackId, u64>>,
    /// What the caches above took, kept across a reopen
    work: work::WorkCounts,
    /// Where the chunks' verdicts are kept, the run they are kept as, and the generation of its files read
    verdicts: Arc<VerdictTable>,
    run: RunId,
    generation: u64,
    /// Where the chunks its reads parse are kept for the reads after them, and the place they are keyed by; None for
    /// sources of no known run, which keep nothing
    cache: Option<(Arc<ChunkCache>, ChainPlace)>,
    /// Bounds of the relation columns read, by (track, piece, offset, relation)
    relation_bounds: Mutex<relations::BoundsKept<(TrackId, usize, u64, u16)>>,
    /// The piece still being written that [Self::refresh] reads on, and where
    walk: Option<refresh::Walk>,
    /// Tracks a drop changed that no refresh reported yet
    unreported: BTreeSet<TrackId>,
    /// Series tracks' open frames past their chunks, from the writer in this process ([Self::set_open_series])
    open: BTreeMap<TrackId, OpenSeries>,
    /// The chain is a pruned track's head ([crate::head]): every chunk's payload is gone
    pruned: bool,
}

/// State records a read didn't get, for [state_items].
#[derive(Debug, Default, Clone)]
pub(crate) struct LostStates {
    /// Records of each state track by number, as (tick, item hash), whose block of puts didn't read
    records: BTreeMap<u32, Vec<(i64, ItemHash)>>,
    /// Part of the chain whose state records are not known (a piece's index doesn't read or doesn't cover all of
    /// it, a salvage walk skipped bytes): any state may be missing
    unknown: bool,
}

/// The item of a state events track in force at a tick, see [ChainReader::state_at].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StateAt {
    /// The item in force; None when no item starts at or before the tick, and where the value is unknown.
    pub item: Option<StateValue>,
    /// Where the value is unknown since, when the tick lies in a gap of the track
    /// ([EventsWriter::gap_from](crate::EventsWriter::gap_from)): the item before the gap says nothing of it. Known to a
    /// run read from a store ([RunReader::set_gaps]).
    pub unknown_since: Option<Tick>,
    /// Whether no lost record can be the one in force: false when a block of puts that didn't read held a record of
    /// the track between the item's start and the tick, or the chain has state records not known at all.
    pub whole: bool,
}

/// The item of a state events track in force, see [StateAt]. Its ordinal is the lane's: the last item starting at
/// `start` in [ChainReader::event_reads], `lower_bound(start + 1) - 1`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StateValue {
    pub start: i64,
    pub payload: Vec<u8>,
    /// A block of puts that didn't read held a record of the track between its start and the next item's: it may
    /// have ended early.
    pub suspect: bool,
}

/// The gaps of a state track, as its project's entries say.
#[derive(Debug, Clone, Default)]
struct StateGaps {
    /// In order, apart
    closed: Vec<TickSpan>,
    /// Where one starts that lasts until the first item starting there or later
    open: Option<Tick>,
}

/// A failure of the byte source, for an [std::io::Read] over it.
#[derive(Debug)]
struct SourceFailure<E>(E);

impl<E: core::fmt::Debug> core::fmt::Display for SourceFailure<E> {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        write!(f, "byte source: {:?}", self.0)
    }
}

impl<E: core::fmt::Debug + 'static> std::error::Error for SourceFailure<E> {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        crate::files::away::as_error(&self.0)
    }
}

/// An [std::io::Read] over a [ByteSource] from its start.
struct SourceRead<'s, S: ?Sized> {
    src: &'s S,
    at: u64,
    len: u64,
}

impl<S: ByteSource + ?Sized> Read for SourceRead<'_, S>
where
    S::Error: Send + Sync + 'static,
{
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        let left = self.len.saturating_sub(self.at);
        let n = usize::try_from(left).unwrap_or(usize::MAX).min(buf.len());
        let Some(dst) = buf.get_mut(..n) else { return Ok(0) };
        self.src.read_at(self.at, dst).map_err(|e| std::io::Error::other(SourceFailure(e)))?;
        self.at += n as u64;
        Ok(n)
    }
}

/// A failed tape read as a store error: a piece of another ww_tape format is [Refused::OtherFormat], a tape of a newer
/// ww_tape wire line [Refused::WireLine], naming the line.
pub(crate) fn read_err<E: core::fmt::Debug + Send + Sync + 'static>(e: ww_tape::ReadError<E>) -> StoreError {
    match e {
        ww_tape::ReadError::Version { found, .. } => StoreError::Refused(Refused::OtherFormat { version: found }),
        ww_tape::ReadError::WireLine { error, .. }
            if error.krate == crate::describe::TAPE_CRATE
                && let Some(r) = error.wire.and_then(crate::describe::tape_line_refusal) =>
        {
            StoreError::Refused(r)
        }
        e => StoreError::read(e),
    }
}

pub(crate) fn source_err<E: core::fmt::Debug + Send + Sync + 'static>(e: E) -> StoreError {
    StoreError::read(SourceFailure(e))
}

/// What pass one found of a piece in [ReadMode::Prefix]: its index entries and the definitions in force at its end.
#[derive(Debug, Clone)]
pub(crate) struct PieceFound {
    pub(crate) entries: Vec<IndexEntry>,
    /// The pages of the chunk tracks' lists whose entries were not read ([chunk_list]): a closed piece's, read for
    /// a reader of its chunks
    pub(crate) pages: chunk_list::PagesFound,
    /// Each definition slot's newest record that reads, as ww_tape looks them up by the index ([TapeReader::definitions_at]):
    /// its items, in slot order (tracks, clocks, maps, then bundles and typed items)
    pub(crate) definitions: Arc<Vec<Arc<[u8]>>>,
    /// The hash of each of [Self::definitions], in their order, as the index names them
    pub(crate) hashes: Arc<Vec<ItemHash>>,
    /// What each of [Self::definitions] is to a reader of another owner's tracks, read once for all the readers of a
    /// project file ([project_index]); empty where each reader decodes them all
    pub(crate) passed: Arc<Vec<Option<Passed>>>,
    /// The wires all the piece's definitions state, also those left out of [Self::definitions] for a reader of one owner's
    /// tracks ([project_index]); nothing where each reader decodes them all
    pub(crate) wires: Wires,
    /// The API bundles among [Self::definitions], read once for all the readers of a project file
    /// ([project_index]); empty where each reader decodes them
    pub(crate) bundles: Arc<project_index::Bundles>,
    /// Blocks of definitions that didn't read, offsets in the piece: an older record of their slots was taken
    pub(crate) lost: Arc<[u64]>,
    /// Whether the index leaves part of the piece uncovered, or ran out of its read budget: state records may lie there
    pub(crate) partial: bool,
    /// The blocks of state records an open checks, offsets in the piece, ascending ([known::PieceDefinitions::check])
    pub(crate) check: Arc<Vec<u64>>,
    /// What the blocks of live log records did, by offset in the piece, as the project file's index read them
    /// ([project_index]): a reader takes them unread. Empty where each reader reads the blocks
    pub(crate) logged: Arc<LoggedBlocks>,
}

impl PieceFound {
    /// Leave out of [Self::check] the blocks whose definitions `named` holds all, those of the pieces before it, as a
    /// reader reading the piece itself does ([KnownDefinitions::at_end]); its own go to `named`.
    fn pass_known(&mut self, named: &mut BTreeSet<ItemHash>) {
        if !named.is_empty() && !self.check.is_empty() {
            let mut check: Vec<u64> = Vec::with_capacity(self.check.len());
            for e in self.entries.iter().filter(|e| self.check.binary_search(&e.offset).is_ok()) {
                let new = e.state().is_none_or(|s| s.slot.is_definition() && !named.contains(&s.hash));
                if new && check.last() != Some(&e.offset) {
                    check.push(e.offset);
                }
            }
            self.check = check.into();
        }
        named.extend(self.hashes.iter().copied());
    }

    /// How many definitions, entries, pages, stretches and lost blocks it lists: what taking the piece walks.
    fn listed(&self) -> u64 {
        let pages = self.pages.pages.len() + self.pages.puts.len() + self.pages.stretches.len();
        (self.definitions.len() + self.entries.len() + pages + self.lost.len()) as u64
    }
}

/// What pass one found of a source: its pieces, its length, and in [ReadMode::Prefix] what each piece holds (None
/// where its index doesn't read).
pub(crate) type SourceFound = (Arc<Vec<KeptPiece>>, u64, Vec<Option<PieceFound>>);

/// A piece as a reader keeps it: as ww_tape found it, without its entries, its head read
/// ([PieceInfo::head_read]), and what linking the chain needs of it.
#[derive(Debug, Clone)]
pub(crate) struct KeptPiece {
    pub info: PieceInfo,
    pub summary: Option<ww_tape::piece::PieceSummary>,
}

impl std::ops::Deref for KeptPiece {
    type Target = PieceInfo;

    fn deref(&self) -> &PieceInfo {
        &self.info
    }
}

/// The pieces of `t` as a reader keeps them. Reads each head the open left for later: linking the chain needs it.
pub(crate) fn kept_pieces<S: ByteSource + ?Sized>(t: &TapeReader<&S>) -> Result<Arc<Vec<KeptPiece>>, StoreError>
where
    S::Error: core::fmt::Debug + Send + Sync + 'static,
{
    let kept = t.pieces().iter().enumerate().map(|(i, p)| {
        // the head first: the copy keeps it
        let summary = t.summary(i).map_err(read_err)?;
        Ok(KeptPiece { info: p.without_entries(), summary })
    });
    kept.collect::<Result<Vec<_>, StoreError>>().map(Arc::new)
}

impl<P: PieceSources> ChainReader<P> {
    /// Read the pieces of `sources`, the files of one chain in any order, taking the pieces' own tracks
    /// ([TrackOwner::Piece]). Damage never fails it: a source that doesn't open is [unread](Self::unread), and a bad block
    /// stops its piece there ([Self::damage]).
    pub fn open(sources: P, mode: ReadMode) -> Result<Self, StoreError> {
        Self::open_as(sources, mode, TrackOwner::Piece)
    }

    /// Read the pieces of `sources` as [Self::open] does, taking the tracks of `owner` alone: those of one run in a
    /// chain holding many. In [ReadMode::Prefix] the index of a piece file ([PieceSources::file]) is read once for all
    /// the owners a process reads it for.
    pub fn open_as(sources: P, mode: ReadMode, owner: TrackOwner) -> Result<Self, StoreError> {
        let indexes = match (mode, owner) {
            (ReadMode::Salvage, _) | (_, TrackOwner::Piece) => Vec::new(),
            (ReadMode::Prefix, _) => project_index::indexes_of(&sources, true),
        };
        Self::open_indexed(sources, mode, owner, &indexes)
    }

    /// [Self::open_as], in [ReadMode::Prefix] the pieces of the sources from [PieceSources::first] on taken from `indexes`
    /// where one is given and `owner` is not the pieces': the project file's index read once for the readers of all its runs,
    /// each given only its own.
    ///
    /// Bytes that are away ([StoreError::is_away]) are the one failure of a source that fails it: a chain read without them
    /// would pass for a damaged one.
    pub(crate) fn open_indexed(
        sources: P,
        mode: ReadMode,
        owner: TrackOwner,
        indexes: &[Option<Arc<project_index::ProjectIndex>>],
    ) -> Result<Self, StoreError> {
        whole(|| Self::open_with(sources, mode, owner, indexes))
    }

    /// [Self::open_indexed], a source that doesn't open [unread](Self::unread) whatever the reason.
    fn open_with(
        sources: P,
        mode: ReadMode,
        owner: TrackOwner,
        indexes: &[Option<Arc<project_index::ProjectIndex>>],
    ) -> Result<Self, StoreError> {
        let first = sources.first();
        let place = sources.place();
        // the table a store gives brings the store's own ([Self::with_verdicts])
        let marks = Marks::On;
        let mut r = Self {
            sources,
            mode,
            infos: Numbered::starting_at(first),
            lens: Numbered::starting_at(first),
            pieces: Numbered::starting_at(first),
            report: ww_tape::piece::check_chain(&[]),
            described: Arc::new(Described::of(owner)),
            chunks: BTreeMap::new(),
            summaries: BTreeMap::new(),
            paged: BTreeMap::new(),
            page_cache: Mutex::new(marks.lock("run.page_cache"), Default::default()),
            shared_pages: BTreeMap::new(),
            range_scratch: Mutex::new(marks.lock("run.range_scratch"), Default::default()),
            late_damage: Mutex::new(marks.lock("run.late_damage"), Default::default()),
            late_indexes: Mutex::new(marks.lock("run.late_indexes"), Default::default()),
            twice: BTreeMap::new(),
            bad_pages: Mutex::new(marks.lock("run.bad_pages"), Default::default()),
            records: BTreeMap::new(),
            puts: state_puts::StatePuts::default(),
            entry_order: Vec::new(),
            record_marks: Numbered::starting_at(first),
            definitions: Arc::from([]),
            known: KnownDefinitions::default(),
            log: LogReader::default(),
            damage: Vec::new(),
            stretches: Vec::new(),
            attributed: BTreeSet::new(),
            named_end: BTreeMap::new(),
            unread: Vec::new(),
            timelines: Mutex::new(marks.lock("run.timelines"), Default::default()),
            unstated: AtomicBool::new(false),
            directories: Mutex::new(marks.lock("run.directories"), Default::default()),
            state_reads: Mutex::new(marks.lock("run.state_reads"), Default::default()),
            state_gaps: BTreeMap::new(),
            rule_holes: rule_holes::RuleHoles::default(),
            paged_dirs: Mutex::new(marks.lock("run.paged_dirs"), Default::default()),
            event_nodes: Mutex::new(marks.lock("run.event_nodes"), Default::default()),
            grids: Mutex::new(marks.lock("run.grids"), Default::default()),
            series_blocks: Mutex::new(marks.lock("run.series_blocks"), Default::default()),
            tails: Mutex::new(marks.lock("run.tails"), Default::default()),
            summary_bytes: Mutex::new(marks.lock("run.summary_bytes"), Default::default()),
            work: work::WorkCounts::default(),
            verdicts: VerdictTable::new(),
            run: RunId { record: [0; 16], nonce: 0 },
            generation: 0,
            cache: None,
            relation_bounds: Mutex::new(marks.lock("run.relation_bounds"), Default::default()),
            walk: None,
            open: BTreeMap::new(),
            unreported: BTreeSet::new(),
            pruned: false,
        };
        // pass one, in source order: the pieces of every source, each source open only while it is read
        let mut entries = Numbered::starting_at(first);
        // the entries of every run lie in blocks over the whole file: each is read once, in file order
        let holds = mode == ReadMode::Prefix && owner == TrackOwner::Entries;
        let mut hold = None;
        let mut named = BTreeSet::new();
        // one dropped in between is none that doesn't read: the pieces past it are the chain's all the same
        for (at, i) in r.sources.held().into_iter().flatten().enumerate() {
            let file = if holds { r.sources.file(i) } else { None };
            let held = file.as_ref().map(crate::sources::PieceFile::hold);
            let index = indexes.get(at).and_then(Option::as_ref).filter(|_| mode == ReadMode::Prefix);
            let whole = index.map(|index| whole_for(index, owner, || r.sources.file(i))).transpose()?.flatten();
            let index = whole.as_ref().or(index);
            let found = match index.and_then(|index| Some((index, index.taken_by(owner)?))) {
                Some((index, (infos, len, mut found))) => {
                    r.shared_pages.insert(i, index.pages());
                    let here = |d: &Damage| Damage { source: i, ..*d };
                    r.damage.extend(index.damage().iter().map(here));
                    r.stretches.extend(index.stretches().iter().map(|s| LostStretch { at: here(&s.at), ..*s }));
                    found.iter_mut().flatten().for_each(|f| f.pass_known(&mut named));
                    Ok((infos, len, found))
                }
                None => r.find(i, true, file.as_deref()),
            };
            // kept until the blocks are taken below; of many files each is let go, and its blocks are read again there
            if r.sources.count() - first == 1 {
                hold = held;
            }
            let (infos, len, found) = match found {
                Ok(f) => f,
                // a piece of another format is never read in part, nor passed over as a source that doesn't read
                Err(e @ StoreError::Refused(Refused::OtherFormat { .. })) => return Err(e),
                Err(e) => {
                    r.unread.push((i, e));
                    (Arc::default(), 0, Vec::new())
                }
            };
            r.infos.push_at(i, infos);
            r.lens.push_at(i, len);
            entries.push_at(i, found);
        }
        // a piece of another format is never read in part: its run's definitions are not where this build looks
        if let Some(version) = r.infos.iter().flat_map(|p| p.iter()).find_map(|p| p.version) {
            return Err(StoreError::Refused(Refused::OtherFormat { version }));
        }
        // nor a piece whose good head or close record doesn't read: ww_tape's layout before its format change
        if let Some(error) = r
            .infos
            .iter()
            .flat_map(|p| p.iter())
            .find_map(|p| p.head_read().and_then(|h| h.error).or(p.close_error))
        {
            return Err(StoreError::Refused(Refused::OtherLayout { error }));
        }
        let mut all: Vec<PieceAt> = Vec::new();
        let mut summaries = Vec::new();
        let mut headless = Vec::new();
        for (source, infos) in r.infos.numbered() {
            for (piece, p) in infos.iter().enumerate() {
                match p.summary.clone() {
                    Some(s) => {
                        summaries.push(s);
                        all.push(PieceAt { source, piece });
                    }
                    None => headless.push(PieceAt { source, piece }),
                }
            }
        }
        r.report = ww_tape::piece::check_chain(&summaries);
        let mut order: Vec<PieceAt> = r.report.order.iter().filter_map(|&i| all.get(i).copied()).collect();
        if mode == ReadMode::Salvage {
            // a piece whose head is lost still holds self-locating chunks
            order.extend(headless);
        } else if let [lone] = headless[..]
            && all.is_empty()
            && r.infos.get(lone.source).and_then(|i| i.get(lone.piece)).is_some_and(|p| is_lone(p))
        {
            // a lone tape is a whole recording: a chain of one piece, read by its index
            order.push(lone);
        }
        r.pieces = r.number(order);
        // the piece a refresh walks on needs its index read
        let found = |at: &PieceAt| entries.get(at.source).and_then(|e| e.get(at.piece));
        let indexed = r.pieces.last().is_some_and(|(_, at)| found(at).is_some_and(Option::is_some));
        // pass two, in chain order: definitions and records, so the newest of each wins
        match mode {
            ReadMode::Prefix => r.index_by_entries(entries, holds)?,
            ReadMode::Salvage => r.index_by_walk()?,
        }
        drop(hold);
        // nor a file holding eventfull_core's types on a wire this build doesn't read: nothing of it is taken
        if let Some(refused) = r.described.refused() {
            return Err(StoreError::Refused(refused));
        }
        Arc::make_mut(&mut r.described).pack();
        let twice = &mut r.twice;
        for (track, list) in &mut r.chunks {
            let mut v = std::mem::take(list).into_vec();
            v.sort_by_key(|c| c.first_item);
            // the same chunk found twice: the one written again last is read (a gather's), else the first one stays
            one_per_first_item(&mut v, |first| {
                twice.entry((*track, first.first_item)).or_insert(first);
            });
            *list = Held::from(v);
        }
        for list in r.summaries.values_mut() {
            let mut v = std::mem::take(list).into_vec();
            series_summaries::keep_fullest(&mut v);
            *list = Held::from(v);
        }
        r.walk = r.open_piece(indexed);
        // sources that know their run keep their chunks in the process' cache, shared by the readers of those pieces;
        // others under a place of their own, their reader's own verdict table, which no other reader's keys share
        let own = ChainPlace {
            run: r.run,
            chain: 0,
            files: (r.verdicts.id() << 20) ^ r.generation,
        };
        r.cache = Some((ChunkCache::process(), place.unwrap_or(own)));
        Ok(r)
    }

    /// The pieces `order`, in chain order, each with its number: counted from the first source held, or its source's own where
    /// sources in between were dropped, each of which was one piece.
    fn number(&self, order: Vec<PieceAt>) -> Numbered<PieceAt> {
        let by_source = self.has_holes() || self.sources.numbers_pieces();
        let mut pieces = Numbered::starting_at(self.infos.first());
        for at in order {
            let number = if by_source { at.source } else { pieces.end() };
            pieces.push_at(number, at);
        }
        pieces
    }

    /// Whether sources between those read were dropped.
    fn has_holes(&self) -> bool {
        self.infos.end() - self.infos.first() > self.infos.len()
    }

    /// The pieces ww_tape finds in source `i`, its length, and in [ReadMode::Prefix] each piece's index entries, a
    /// closed piece's chunk tracks' lists as their pages when `paged`. The blocks of `file`, the source held, are read ahead.
    fn find(&mut self, i: usize, paged: bool, file: Option<&crate::sources::PieceFile>) -> Result<SourceFound, StoreError> {
        let src = self.sources.open(i)?;
        let entries = match self.mode {
            ReadMode::Salvage => Entries::None,
            ReadMode::Prefix if paged => Entries::Paged,
            ReadMode::Prefix => Entries::Whole,
        };
        let ahead = |info: &PieceInfo, entries: &[IndexEntry]| {
            if let Some(file) = file {
                file.read_ahead(opened_blocks(info, entries, CopiesRead::First));
            }
        };
        let mut passed = PassedOver { damage: &mut self.damage, stretches: &mut self.stretches };
        find_pieces(&*src, i, entries, &ahead, (&mut self.known, &mut passed))
    }

    /// The chunk and record blocks each piece's index lists, see [index_piece]; read ahead from a piece file when `holds`.
    /// Blocks of live log records the index read already are taken as it read them. Where an item of theirs is in no
    /// chunk (a run not closed), its bytes are needed: the pieces are taken again, those blocks read.
    fn index_by_entries(&mut self, mut entries: Numbered<Vec<Option<PieceFound>>>, holds: bool) -> Result<(), StoreError> {
        let (described, damage) = (Arc::clone(&self.described), self.damage.clone());
        self.index_pieces(&entries, holds)?;
        if !self.log.lacks_items() {
            return Ok(());
        }
        entries.iter_mut().flatten().flatten().for_each(|f| f.logged = Arc::default());
        (self.described, self.damage) = (described, damage);
        (self.log, self.puts) = (LogReader::default(), state_puts::StatePuts::default());
        self.records.clear();
        self.entry_order.clear();
        self.record_marks = Numbered::starting_at(self.pieces.first());
        self.definitions = Arc::from([]);
        self.index_pieces(&entries, holds)
    }

    /// One pass of [Self::index_by_entries] over the pieces.
    fn index_pieces(&mut self, entries: &Numbered<Vec<Option<PieceFound>>>, holds: bool) -> Result<(), StoreError> {
        let mut added = refresh::Added::default();
        for (i, at) in self.pieces.clone().numbered() {
            self.mark_records(i);
            let Some(found) = entries.get(at.source).and_then(|e| e.get(at.piece)).and_then(Option::as_ref) else {
                // a piece whose index doesn't read: its state records are not known
                self.puts.unknown = true;
                continue;
            };
            let file = if holds { self.sources.file(at.source) } else { None };
            let held = file.as_ref().map(crate::sources::PieceFile::hold);
            if let Some(file) = &file
                && let Some(info) = self.piece_info(i)
            {
                let state = |e: &&IndexEntry| e.track_id == ww_tape::index::STATE_TRACK_ID;
                let listed = found.entries.iter().filter(|e| !state(e) || found.check.binary_search(&e.offset).is_ok());
                file.read_ahead(opened_blocks(info, listed, CopiesRead::First));
            }
            self.index_found(i, found, &mut added)?;
            drop(held);
        }
        self.chunks = added.chunks.into_iter().map(|(k, v)| (k, Held::from(v))).collect();
        self.summaries = added.summaries.into_iter().map(|(k, v)| (k, Held::from(v))).collect();
        self.paged = added.pages.into_iter().map(|(k, v)| (k, chunk_list::ChunkList::new(v))).collect();
        Ok(())
    }

    /// Two good blocks of one run and seq with other bytes, in the piece of `source` starting at `start`.
    ///
    /// The first was taken at `first`, the second is at `o`, both from the piece's start. A salvage can't tell which
    /// is the block, so neither is taken: the first one's chunk or summary is let go, and both are damage. Records it
    /// held stay taken; state reads say they may be unsure.
    fn conflict(&mut self, source: usize, start: u64, (first, o): (u64, u64), block: &[u8]) {
        let first = start + first;
        let mut first_len = 0;
        // the first block's track and items, when it was a chunk
        let mut items = None;
        let chunks = self.chunks.iter_mut().map(|(t, r)| (r, Some(*t)));
        for (refs, track) in chunks.chain(self.summaries.values_mut().map(|r| (r, None))) {
            refs.retain(|c| {
                let other = c.offset != first;
                if !other {
                    first_len = u64::from(c.len);
                    items = items.or(track.map(|t| (t, c.first_item, c.end_item())));
                }
                other
            });
        }
        let d = Damage::new(source, first, first_len);
        self.damage.push(items.map_or(d, |(_, a, b)| d.with_ordinals(a, b)));
        self.attributed.insert((source, first));
        if let Some((t, _, end)) = items {
            named(&mut self.named_end, t, end);
        }
        let d = Damage::new(source, start + o, block.len() as u64);
        let head = Block::read(block).ok().and_then(|b| IndexEntry::of_block(o, &b));
        let items = head
            .filter(|e| is_chunk(e.kind))
            .map(|e| (e.track_id.get(), e.first_item.get(), e.first_item.get().saturating_add(e.count)));
        self.damage.push(items.map_or(d, |(_, a, b)| d.with_ordinals(a, b)));
        if head.is_some() {
            self.attributed.insert((source, start + o));
        }
        if let Some((t, _, end)) = items {
            named(&mut self.named_end, t, end);
        }
        self.puts.unknown = true;
    }

    /// Every block of every piece, read one after the other with resync after damage.
    fn index_by_walk(&mut self) -> Result<(), StoreError> {
        // the blocks index blocks list, (source, offset): bytes passed over that hold one are that block's
        let mut listed: Vec<(usize, u64)> = Vec::new();
        for (i, at) in self.pieces.clone().numbered() {
            self.mark_records(i);
            let at = *at;
            let Some(infos) = self.infos.get(at.source) else { continue };
            // owned, so the walk can hand the reader itself to what it takes
            let Some(info) = infos.get(at.piece).cloned() else { continue };
            let next_start = infos.get(at.piece + 1).map(|p| p.start);
            let len = next_start.unwrap_or(self.lens.get(at.source).copied().unwrap_or(0));
            let src = self.sources.open(at.source)?;
            Arc::make_mut(&mut self.described).at_piece(piece_owner(&info));
            let rd = SourceRead { src: &*src, at: info.start, len };
            let mut blocks = FileBlocks::with_recovery(rd, Recovery::Resync);
            // the track of the chunk block just taken, so a replacing copy of it takes its place
            let mut last_chunk: Option<u64> = None;
            loop {
                // the block borrows the walk: its bytes are taken out before the walk says where it was
                let next = match blocks.next_block() {
                    None => break,
                    Some(Ok(block)) => Ok(block.bytes().to_vec()),
                    Some(Err(e)) => Err(e),
                };
                let offset = info.start + blocks.offset();
                let bytes = match next {
                    Ok(bytes) => bytes,
                    Err(FileError::Bad { offset: o, skipped, .. }) => {
                        self.damage.push(Damage::new(at.source, info.start + o, skipped));
                        self.puts.unknown = true;
                        continue;
                    }
                    Err(FileError::Truncated { offset: o, len } | FileError::Gap { offset: o, len }) => {
                        self.damage.push(Damage::new(at.source, info.start + o, len));
                        self.puts.unknown = true;
                        continue;
                    }
                    Err(FileError::Stale { offset: o, len, .. }) => {
                        // a good block of an earlier life of the medium: never data of this chain
                        self.damage.push(Damage::new(at.source, info.start + o, len));
                        self.attributed.insert((at.source, info.start + o));
                        self.puts.unknown = true;
                        continue;
                    }
                    Err(FileError::Replaced { .. }) => {
                        // the block before had the same run and seq; the copy that comes next wins
                        if let Some(track) = last_chunk.take() {
                            self.chunks.get_mut(&track).and_then(Held::pop);
                        }
                        continue;
                    }
                    Err(FileError::Conflict { first, offset: o, block, .. }) => {
                        self.conflict(at.source, info.start, (first, o), &block);
                        last_chunk = None;
                        continue;
                    }
                    Err(FileError::Io(e)) => return Err(StoreError::read(e)),
                    Err(FileError::Cut { .. }) => break,
                    Err(e) => return Err(StoreError::read(e)),
                };
                last_chunk = None;
                let block = Block::read(&bytes).or_else(|_| Block::salvage(&bytes)).map_err(StoreError::Block)?;
                if !block.is_intact() {
                    let d = Damage::new(at.source, offset, block.len() as u64);
                    // a salvaged chunk's head names its items
                    let items = IndexEntry::of_block(offset - info.start, &block)
                        .filter(|e| is_chunk(e.kind))
                        .map(|e| (e.first_item.get(), e.first_item.get().saturating_add(e.count)));
                    self.damage.push(items.map_or(d, |(a, b)| d.with_ordinals(a, b)));
                    // its head read: the bytes are that block's
                    self.attributed.insert((at.source, offset));
                    self.puts.unknown = true;
                }
                match block.kind {
                    BlockKind::Records | BlockKind::KeyedPuts if is_state_block(&block) => {
                        // puts added after the last extend what is made of them: [StatePuts] tells
                        take_state(Arc::make_mut(&mut self.described), (&mut self.puts, i), &block, true)?;
                    }
                    BlockKind::Records => {
                        take_records(&self.described, (&mut self.records, &mut self.entry_order), &mut self.log, &block)?;
                    }
                    // no writer of this crate codes records: what one holds is told as lost, never passed over
                    BlockKind::CodedRecords => self.damage.push(Damage::new(at.source, offset, block.len() as u64)),
                    BlockKind::Summary => {
                        if let Some(e) = IndexEntry::of_block(offset - info.start, &block).filter(|e| self.described.reads(e.number)) {
                            self.summaries.entry((e.track_id.get(), e.level)).or_default().push(chunk_ref(i, info.start, &e));
                        }
                    }
                    BlockKind::Index => {
                        // the piece's own list of its blocks: where each track's chunks end, even one that no longer reads
                        if let Ok(ix) = ww_tape::IndexBlock::read(&block) {
                            for e in ix.entries() {
                                listed.push((at.source, info.start + e.offset));
                                if is_chunk(e.kind) && self.described.lists_chunks(e.number) {
                                    named(&mut self.named_end, e.track_id.get(), e.first_item.get().saturating_add(e.count));
                                }
                            }
                        }
                    }
                    BlockKind::Events | BlockKind::Series | BlockKind::Levels => {
                        if let Some(e) = IndexEntry::of_block(offset - info.start, &block).filter(|e| self.described.lists_chunks(e.number))
                        {
                            named(&mut self.named_end, e.track_id.get(), e.first_item.get().saturating_add(e.count));
                            if e.kind == BlockKind::Events {
                                self.log.chunk(e.number, e.first_item.get(), e.count);
                            }
                            self.chunks.entry(e.track_id.get()).or_default().push(chunk_ref(i, info.start, &e));
                            last_chunk = Some(e.track_id.get());
                        }
                    }
                    // what the writer keeps of a piece itself, and a grid's tile summaries, which its own index lists
                    BlockKind::Parity
                    | BlockKind::Close
                    | BlockKind::Tail
                    | BlockKind::PieceHead
                    | BlockKind::AppendHead
                    | BlockKind::CloseSummary
                    | BlockKind::KeyedPuts
                    | BlockKind::TileSummary
                    | BlockKind::Other(_) => {}
                }
            }
        }
        for d in &self.damage {
            if listed
                .iter()
                .any(|(src, o)| *src == d.source && (d.offset..d.offset.saturating_add(d.len)).contains(o))
            {
                self.attributed.insert((d.source, d.offset));
            }
        }
        Ok(())
    }

    /// The reader keeping the chunks its reads parse in `cache`, as those of chain `chain` of run `run`, the files of
    /// its verdict table's generation ([Self::with_verdicts] first).
    pub(crate) fn with_cache(mut self, cache: &Arc<ChunkCache>, (run, chain): (RunId, u64)) -> Self {
        let files = (self.verdicts.id() << 20) ^ self.generation;
        self.cache = Some((Arc::clone(cache), ChainPlace { run, chain, files }));
        self
    }

    /// Whether the store the reader is of marks its operations.
    pub(crate) fn marks(&self) -> Marks {
        self.verdicts.marks()
    }

    /// The chain read as a pruned track's head: each chunk's verdict is [Pruned](crate::verdicts::Verdict::Pruned)
    /// from its directory's making on, so no read asks for a payload.
    pub(crate) fn into_pruned(mut self) -> Self {
        self.pruned = true;
        self.directories = Mutex::new(self.marks().lock("run.directories"), Default::default());
        self.paged_dirs = Mutex::new(self.marks().lock("run.paged_dirs"), Default::default());
        self.event_nodes = Mutex::new(self.marks().lock("run.event_nodes"), Default::default());
        self
    }

    /// Whether the chain is a pruned track's head ([Store::prune_track](crate::Store::prune_track)): its chunks'
    /// heads and summaries read, their items and samples are gone.
    pub fn is_pruned(&self) -> bool {
        self.pruned
    }

    /// The reader with its chunks' verdicts kept in `table` as run `run`'s, files of generation `generation`
    /// ([VerdictTable::generation]), shared with every other reader of the table and those files: a reader opened
    /// alone keeps them in a table of its own, which no other reader sees.
    pub(crate) fn with_verdicts(mut self, table: Arc<VerdictTable>, run: RunId, generation: u64) -> Self {
        self.verdicts = table;
        self.run = run;
        self.generation = generation;
        self.directories = Mutex::new(self.marks().lock("run.directories"), Default::default());
        self.paged_dirs = Mutex::new(self.marks().lock("run.paged_dirs"), Default::default());
        self.event_nodes = Mutex::new(self.marks().lock("run.event_nodes"), Default::default());
        self
    }

    /// How the pieces link up.
    pub fn report(&self) -> &ChainReport {
        &self.report
    }

    /// The pieces read, in chain order (in [ReadMode::Salvage] those without a head after them), numbered from the
    /// first source held: of a chain whose first pieces were dropped, the first is not number 0.
    pub fn pieces(&self) -> &Numbered<PieceAt> {
        &self.pieces
    }

    /// What ww_tape found of piece number `i` of [Self::pieces].
    pub fn piece_info(&self, i: usize) -> Option<&PieceInfo> {
        let at = self.pieces.get(i)?;
        self.infos.get(at.source)?.get(at.piece).map(|p| &p.info)
    }

    /// How the chain ends: its last piece closed for a reason, continued in a piece not there, or unclosed (live or
    /// cut off).
    pub fn end(&self) -> ChainEnd {
        self.report.end
    }

    /// The tracks the chain holds chunks of, or held chunks of that a run kept in memory dropped ([Self::dropped]),
    /// by id, with their definitions where the definitions have them.
    pub fn tracks(&self) -> impl Iterator<Item = (TrackId, Option<&ww_tape::TrackDefOwned>)> + '_ {
        let dropped = self
            .first_starts()
            .iter()
            .filter(|s| s.next_item > ww_tape::ItemNum::ZERO && self.described.reads(s.track_number.get()))
            .map(|s| s.track_id.get());
        let ids: BTreeSet<u64> = self.listed_track_ids().into_iter().chain(dropped).collect();
        ids.into_iter().map(|id| (TrackId(id), self.described.track_by_id(TrackId(id))))
    }

    /// The tracks' rows in the head of the first piece held: where each one's items go on from.
    fn first_starts(&self) -> &[ww_tape::TrackStart] {
        self.piece_info(self.pieces.first())
            .and_then(|p| p.head_read()?.head.as_ref())
            .map_or(&[], |(_, starts)| starts.as_slice())
    }

    /// Past the last item of track `track` that the chain's dropped pieces held, and that item's start: from the head
    /// of the first piece held, which names every track written before it; None when none was dropped.
    fn dropped_end(&self, track: TrackId) -> Option<(u64, i64)> {
        let start = self.starts_of(self.pieces.first(), track)?;
        Some((start.next_item.get(), start.from_tick))
    }

    /// The items of track `track` that a keep rule let go of with pieces between those held (CORE-277), in order: what
    /// [Self::dropped] is for the oldest ones.
    pub fn dropped_between(&self, track: TrackId) -> Vec<core::ops::Range<u64>> {
        self.holes(track).ranges().map(|(first, end)| first..end).collect()
    }

    /// The items of [Self::dropped_between], for a chain in files as the project's entries say: from the end of the track's
    /// chunks before each gap in the pieces to where the head of the piece after it goes on.
    pub(crate) fn holes(&self, track: TrackId) -> Gone {
        let said = self.rule_holes.of(track).filter(|_| !self.has_holes() || self.sources.numbers_pieces());
        said.unwrap_or_else(|| self.gaps_between(track).map(|(_, _, items)| items).collect())
    }

    /// The items of track `track` in pieces missing between two held: how many pieces are held before the earlier one, its
    /// number, and the items.
    fn gaps_between(&self, track: TrackId) -> impl Iterator<Item = (usize, usize, (u64, u64))> + '_ {
        let numbers = self.pieces.numbers();
        let gaps = numbers.iter().zip(numbers.iter().skip(1)).enumerate().filter(|(_, (a, b))| **a + 1 < **b);
        let (listed, paged) = (self.chunks.get(&track.0), self.paged.get(&track.0));
        let end_by = move |piece: usize| {
            let listed = listed.and_then(|l| l.get(l.partition_point(|c| c.piece <= piece).checked_sub(1)?));
            let paged = paged.and_then(|l| l.end_by(piece));
            listed.map(ChunkRef::end_item).into_iter().chain(paged).max()
        };
        let front = self.dropped_end(track).map_or(0, |(end, _)| end);
        gaps.filter_map(move |(at, (a, b))| Some((at, *a, (end_by(*a).unwrap_or(front), self.starts_of(*b, track)?.next_item.get()))))
    }

    /// [Self::holes] without what is lost, each with the start of its last item; where no head says it, the start of the chunk after it.
    pub(crate) fn holes_with_ticks(&self, track: TrackId) -> Result<Vec<(core::ops::Range<u64>, i64)>, StoreError> {
        let chunks = self.chunks(track)?;
        let of = |(first, end): (u64, u64)| {
            let next = chunks.get(chunks.partition_point(|c| c.first_item < end));
            let said = next.and_then(|c| self.starts_of(c.piece, track)).filter(|s| s.next_item.get() == end);
            let tick = said.map(|s| s.from_tick).or_else(|| next.map(|c| c.first_tick));
            (first..end, tick.unwrap_or(i64::MAX))
        };
        let lost = self.rule_holes.lost_of(track);
        Ok(self.holes(track).ranges().flat_map(|range| lost.left_of(range)).map(of).collect())
    }

    /// Where the items of track `track` go on from in the head of piece `piece`; None where it names none before.
    fn starts_of(&self, piece: usize, track: TrackId) -> Option<&ww_tape::TrackStart> {
        let (_, starts) = self.piece_info(piece)?.head_read()?.head.as_ref()?;
        let is_it = |s: &&ww_tape::TrackStart| {
            s.track_id.get() == track.0 && s.next_item > ww_tape::ItemNum::ZERO && self.described.reads(s.track_number.get())
        };
        starts.iter().find(is_it)
    }

    /// The items of track `track` that a run kept in memory dropped with its oldest pieces; None when none was. The
    /// writer's [TrackSnapshot::dropped](crate::TrackSnapshot::dropped) names the same.
    pub fn dropped(&self, track: TrackId) -> Result<Option<Dropped>, StoreError> {
        let Some((end, last_tick_dropped)) = self.dropped_end(track) else {
            return Ok(None);
        };
        Ok(Some(Dropped {
            items: 0..end,
            last_tick_dropped,
            first_tick_held: self.first_chunk(track)?.map(|c| c.first_tick),
        }))
    }

    /// What the block sums kept for this reader's run root hold: chunks, bytes, the most bytes kept.
    pub fn group_sums(&self) -> crate::GroupSumsStats {
        self.verdicts.group_sums()
    }

    /// Chunks and summary blocks whose verdict cells this reader's table holds ([VerdictTable::cells_held]).
    pub fn verdict_cells(&self) -> usize {
        self.verdicts.cells_held()
    }

    /// What the definitions and typed items of all pieces say.
    pub fn described(&self) -> &Described {
        &self.described
    }

    /// [Self::described], shared: it is copied only when a refresh changes it while it is shared.
    pub(crate) fn described_shared(&self) -> Arc<Described> {
        Arc::clone(&self.described)
    }

    /// Whether the chain knows track `track`: by its definition, its chunks, or the manifest (a piece holds the
    /// definitions only of the tracks it has data of).
    fn knows(&self, track: TrackId) -> bool {
        self.described.track_by_id(track).is_some()
            || self.has_chunks(track)
            || self.described.manifest.values().any(|t| t.contains(&track))
    }

    /// Bytes skipped and chunks salvaged ([ReadMode::Salvage]); blocks of puts and record blocks a [ReadMode::Prefix]
    /// read passed over, pieces whose index doesn't read, and pages of a piece's index whose entries didn't read when
    /// a read needed them.
    pub fn damage(&self) -> Vec<Damage> {
        [self.data_damage(), self.index_damage()].concat()
    }

    /// [Self::damage] but for [Self::index_damage]: where data may have been lost.
    pub(crate) fn data_damage(&self) -> Vec<Damage> {
        let late = self.late_damage.held("no panic holds the pages' damage");
        self.damage.iter().chain(late.iter()).copied().chain(self.rule_holes.lost()).collect()
    }

    /// Whether bytes that may have held data don't read, as far as a read met them.
    pub(crate) fn has_lost_data(&self) -> bool {
        !self.data_damage().is_empty() || self.stretches.iter().any(|s| !s.is_index_alone())
    }

    /// The bytes of indexes and closes that don't read, no data among them, as far as a read met them: what they listed
    /// was found without them, and nothing is missing for them. A compact writes the indexes again.
    pub fn index_damage(&self) -> Vec<Damage> {
        let mut found: Vec<Damage> = self.stretches.iter().filter(|s| s.is_index_alone()).map(|s| s.at).collect();
        let late = self.late_indexes.held("no panic holds the indexes' damage");
        let more: Vec<Damage> = late.iter().filter(|p| !found.iter().any(|f| f.holds(p))).copied().collect();
        found.extend(more);
        found
    }

    /// Sources that didn't open or hold no tape ww_tape reads, by index, with why.
    pub fn unread(&self) -> &[(usize, StoreError)] {
        &self.unread
    }

    /// Why the first of [Self::unread] did not open, taken out of them.
    pub(crate) fn take_unread(&mut self) -> Option<StoreError> {
        (!self.unread.is_empty()).then(|| self.unread.remove(0).1)
    }

    /// The chain's sources.
    pub fn sources(&self) -> &P {
        &self.sources
    }

    /// The first source holding a closed piece that doesn't hold up, None when each does: ww_tape's
    /// [TapeReader::verify], its content hash over the blocks walked against each close's, its final index the same
    /// set as the blocks walked, its monotone relations in order. Stronger than the chunk checks a read makes (a CRC
    /// per chunk): it finds a block a CRC can't, one swapped or left out. Reads every closed piece whole, a source
    /// at a time.
    pub fn verify_pieces(&self) -> Result<Option<usize>, StoreError> {
        for (source, infos) in self.infos.numbered() {
            if infos.iter().all(|p| p.close.is_none()) {
                continue;
            }
            let src = self.sources.open(source)?;
            let t = TapeReader::open(&*src).map_err(read_err)?;
            for (i, p) in t.pieces().iter().enumerate() {
                if p.close.is_none() {
                    continue;
                }
                match t.verify(i) {
                    Ok(v) if v.holds => {}
                    Ok(_) | Err(ww_tape::ReadError::RelationOrder { .. }) => return Ok(Some(source)),
                    Err(e) => return Err(read_err(e)),
                }
            }
        }
        Ok(None)
    }

    /// Reads of events track `track` on its packed chunks ([EventReads]), with the items of the live log past its
    /// last chunk ([Self::unsealed]) after them; a state track's items are all open items, those a lost block of puts
    /// may hide suspect. Refuses a track of another kind, and a track whose chunks overlap in time (a backfill run's).
    /// A chunk that doesn't read is [StoreError::Damaged] for the queries that reach it, in either [ReadMode]: unlike
    /// [Self::items], a [ReadMode::Prefix] read doesn't stop there (see [EventReads]).
    ///
    /// # Panics
    ///
    /// Only on a broken invariant of this crate: the directory is made of the track's chunks.
    pub fn event_reads(&self, track: TrackId) -> Result<EventReads<'_>, StoreError>
    where
        P: Sync,
    {
        if self.described.track_by_id(track).is_some() {
            self.events_number(track)?;
        } else if !self.knows(track) {
            return Err(StoreError::Refused(Refused::UnknownTrackId { id: track }));
        }
        if let Some(reads) = self.clustered_reads(track)? {
            return Ok(reads);
        }
        if let Some(part) = self.state_part(track)? {
            // a state track's items are its puts: times from their entries, each payload read when asked (TL-194)
            let fetch: events::Fetch<'_, usize> = Box::new(|_, _, _| unreachable!("a state track has no chunks"));
            let open = OpenItems { chunk: Arc::default(), first: 0, suspect: part.suspect.clone() };
            let dir = Directory::new(self.verdicts.track_in(self.run, self.generation, track));
            let dir = EventDir::Whole { dir: Arc::new(dir), access: Access::new(fetch) };
            let clustered = part.clustered();
            let payload: events::OpenFetch<'_> = Box::new(move |at| self.state_payload(&part, at));
            let reads = EventReads::new(track, dir, open, false)?.with_clustered(clustered);
            return Ok(reads.with_open_fetch(payload));
        }
        let dir = self.paged_dir(track)?;
        dir.checked(track)?;
        let pages = paged_dir::TrackPages { chain: self, track };
        let nodes = self.event_nodes(track, &dir, &pages)?;
        let last = match dir.len().checked_sub(1) {
            Some(l) => paged_dir::PagedView { dir: &dir, open: &pages }
                .open_at(l)?
                .and_then(|(o, k)| o.refs.get(k).copied()),
            None => None,
        };
        let dropped = self.dropped_end(track);
        let (open_first, open) = match self.unsealed(track) {
            Some((first, open)) => (first, open),
            None => (last.map_or_else(|| dropped.map_or(0, |(end, _)| end), |c| c.end_item()), OpenChunk::default()),
        };
        // the bytes read are the backing's own: a fresh copy is another read of them
        let fetch: events::Fetch<'_, ChunkRef> = Box::new(move |c, copy, _keep| match copy {
            Copy::Other | Copy::OtherToo => self.other_block(track, &c, copy),
            Copy::Any | Copy::Fresh | Copy::Backing => self.chunk_block(&c),
        });
        let prefix: events::FetchPrefix<'_, ChunkRef> = Box::new(move |c, n, buf| self.chunk_prefix(&c, n, buf));
        let mut access = Access::new(fetch).with_prefix(prefix);
        if self.may_be_away() {
            let (ask, lacking) = (Box::new(|refs: &[ChunkRef]| self.ask_times(refs)), Box::new(|r| self.times_lacking(&r)));
            access = access.with_away(events::AwayTimes { ask, lacking });
        }
        // the chunks parsed are kept in the reader's cache, shared with its other reads of the run
        if self.cache.is_some() {
            access = access.with_key(Box::new(move |c| self.cached(&c).map(|(_, key)| key)));
        }
        let paged = Paged {
            dir,
            open: Box::new(pages),
            nodes,
            access,
            dropped_last_tick: dropped.map(|(_, t)| t),
        };
        let open = OpenItems { chunk: Arc::new(open), first: open_first, suspect: Vec::new() };
        let ram = if self.sources.in_memory() {
            events::Ram::All
        } else {
            events::Ram::Own
        };
        let (lost, unknown, places) = self.lost_tail(track, last.as_ref())?;
        let flagged = match self.described.track_by_id(track).map(|d| &d.kind) {
            Some(ww_tape::TrackKindOwned::Events(e)) => e.flags,
            _ => true,
        };
        let reads = EventReads::new(track, EventDir::Paged(paged), open, self.mode == ReadMode::Salvage)?
            .with_pruned(self.pruned)
            .with_away(self.may_be_away())
            .with_flags(flagged)
            .with_ram(ram)
            .with_lost_tail(lost, unknown, places);
        Ok(match &self.cache {
            Some((cache, _)) => reads.with_kept(Arc::clone(cache)),
            None => reads,
        })
    }

    /// Items of events track `track` lost past its last chunk, to the furthest end its item tree, an index entry or
    /// a chunk head names; and the damage after its last chunk and tree blocks that nothing ties to a block, after
    /// which the track may go on.
    fn lost_tail(&self, track: TrackId, last: Option<&ChunkRef>) -> Result<LostTail, StoreError> {
        let held = last.map_or(0, ChunkRef::end_item);
        let tree: Vec<&ChunkRef> = self.summary_levels(track)?.filter_map(|(_, v)| v.last()).collect();
        let named = tree.iter().map(|c| c.end_item()).chain(self.named_end.get(&track.0).copied()).max();
        let lost = named.filter(|e| *e > held).map(|e| held..e);
        let place = |c: &ChunkRef| self.pieces.get(c.piece).map(|p| (p.source, c.offset));
        let after = last.into_iter().chain(tree).filter_map(place).max();
        let (unknown, places) = unowned_after(&self.damage, &self.attributed, after);
        Ok((lost, unknown, places))
    }

    /// What the chain tells of where the items of `track`, an events or series track, end behind damage.
    pub(crate) fn end_told(&self, track: TrackId) -> Result<EndTold, StoreError> {
        let last = self.chunks(track)?.last();
        // after the list, which finds the pages that don't read
        let pages: Vec<chunk_list::PageKey> = self.bad_pages.held("no panic holds the bad pages").iter().copied().collect();
        let cut = self.pieces.last().and_then(|(p, _)| self.piece_info(p)).is_some_and(|p| p.cut.is_some());
        if pages.is_empty() && self.stretches.is_empty() && !cut {
            return Ok(EndTold { named: None, is_lost: false, is_lost_after_chunk: false });
        }
        let tree: Vec<&ChunkRef> = if self.is_series(track) {
            Vec::new()
        } else {
            self.summary_levels(track)?.filter_map(|(_, v)| v.last()).collect()
        };
        let of_page = |(id, piece, k): chunk_list::PageKey| self.page_damage(id, piece, k)?.ordinals.map(|o| o.past);
        let pages = pages.into_iter().filter(|(id, ..)| *id == track.0).filter_map(of_page);
        let named = tree.iter().map(|c| c.end_item()).chain(self.named_end.get(&track.0).copied()).chain(pages).max();
        let place = |c: &ChunkRef| self.pieces.get(c.piece).map(|p| (p.source, c.offset));
        let chunk = last.and_then(place);
        let block = tree.into_iter().filter_map(place).chain(chunk).max();
        let lost_after = |after: Option<(usize, u64)>| {
            let is_after = |s: &&LostStretch| after.is_none_or(|a| (s.at.source, s.at.offset) > a);
            cut || self.stretches.iter().filter(is_after).any(|s| !s.is_index_alone())
        };
        Ok(EndTold {
            named,
            is_lost: lost_after(block),
            is_lost_after_chunk: lost_after(chunk),
        })
    }

    /// How many blocks of data the chain lost in all; None where that can't be told.
    pub(crate) fn blocks_lost(&self) -> Option<u64> {
        self.stretches.iter().try_fold(0_u64, |sum, s| Some(sum.saturating_add(s.blocks?)))
    }

    /// The chunk directory of events track `track`, made at its first reads and kept, also when a chunk failed it:
    /// it gives each chunk of the track its verdict cell, in order of first item, as the whole list lists them: what
    /// the timeline's merge and relations take. [EventReads] search the track's [Self::paged_dir].
    pub(crate) fn directory_kept(&self, track: TrackId) -> Result<Arc<Directory>, StoreError> {
        debug_assert!(!self.is_apart(track), "a series has a directory of its own, a bank one in each chunk");
        let lock = || self.directories.held("no panic holds the directories");
        if let Some(d) = lock().get(&track) {
            return Ok(Arc::clone(d));
        }
        let entries = self.chunks(track)?.iter().map(|c| self.entry(c)).collect::<Vec<_>>();
        let verdicts = self.verdicts.track_in(self.run, self.generation, track);
        let mut d = Directory::build(verdicts, entries);
        if let Some((end, last_tick)) = self.dropped_end(track) {
            d.set_dropped(end, last_tick);
        }
        d.set_holes(self.holes(track));
        if self.pruned {
            for i in 0..d.len() {
                d.record(i, crate::verdicts::Verdict::Pruned);
            }
        }
        let d = Arc::new(d);
        Ok(Arc::clone(lock().entry(track).or_insert(d)))
    }

    /// Mark where the records found before piece number `piece` end, as the piece is taken.
    fn mark_records(&mut self, piece: usize) {
        self.record_marks.push_at(piece, self.records.iter().map(|(n, r)| (*n, r.len())).collect());
    }

    /// Chunk `c` as the directory takes it.
    fn entry(&self, c: &ChunkRef) -> Entry {
        Entry {
            at: self.chunk_damage(c).into(),
            first_item: c.first_item,
            count: c.count,
            first_tick: c.first_tick,
            last_tick: c.last_tick,
            latest_end: c.latest_end,
        }
    }

    /// The level-0 nodes of events track `track`'s item tree covering `items`, in order; None when the tree doesn't
    /// read.
    fn leaf_nodes_of(&self, track: TrackId, items: Range<u64>) -> Option<Vec<LeafNode>> {
        let tree = self.event_tree(track, 0, items).ok()?;
        Some(
            tree.nodes
                .iter()
                .filter(|n| n.level == 0)
                .map(|n| LeafNode { first_item: n.first_item, items: n.items, summary: n.node })
                .collect(),
        )
    }

    /// Items of events track `track` that overlap `range` (all of them for None), in order of start, then ordinal.
    /// A [ReadMode::Prefix] read stops at the first chunk that doesn't read and says which; the items are those
    /// before it. Chunks that overlap in time (a backfill run's) are read in order of first start, so the items are
    /// those starting before the bad chunk's first start, held whole and sorted: a large range of such a track is
    /// read with the timeline's [Cursor](crate::Cursor) instead.
    pub fn items(&self, track: TrackId, range: Option<TickSpan>) -> Result<ItemsRead, StoreError> {
        if !self.knows(track) {
            return Err(StoreError::Refused(Refused::UnknownTrackId { id: track }));
        }
        if let Some(items) = self.state_items(track, range)? {
            return Ok(ItemsRead { items, stopped: None });
        }
        let chunks = self.chunks(track)?;
        let ordered = chunks.iter().zip(chunks.iter().skip(1)).all(|(a, b)| a.last_tick <= b.first_tick);
        let by_start;
        let chunks: Box<dyn Iterator<Item = &ChunkRef>> = if ordered {
            Box::new(chunks.iter())
        } else {
            by_start = crate::parts::ChunkOrder::new(chunks.iter());
            Box::new(by_start.chunks().iter())
        };
        let mut items = Vec::new();
        let mut next_item = None;
        for c in chunks {
            if let Some(r) = range
                && (c.first_tick >= r.end().0 || c.latest_end.max(c.last_tick) < r.start().0)
            {
                continue;
            }
            // a chunk overlapping one read before (damage made two claim the same items) gives only its new items
            let skip = if ordered {
                next_item.map_or(0, |n: u64| n.saturating_sub(c.first_item))
            } else {
                0
            };
            match self.parsed_chunk(track, c)? {
                ChunkParsed::Stop(d) => {
                    if !ordered {
                        ordered_prefix(&mut items, Some(c.first_tick));
                    }
                    return Ok(ItemsRead { items, stopped: Some(d) });
                }
                ChunkParsed::Skip => {}
                ChunkParsed::Read(parsed) => read_items(&parsed, skip, range, &mut items)?,
            }
            next_item = Some(next_item.map_or(c.end_item(), |n: u64| n.max(c.end_item())));
        }
        if !ordered {
            ordered_prefix(&mut items, None);
        }
        Ok(ItemsRead { items, stopped: None })
    }

    /// The items of events track `track`, its chunks in item order, each chunk read alone: one that doesn't read is
    /// named with the ordinals of its items and where it lies, and the chunks after it are read still. Items no chunk
    /// holds between two that do are named with no place. For a track whose items each stand alone, as the lineage
    /// track's checkpoints do.
    pub(crate) fn items_each_chunk(&self, track: TrackId) -> Result<(Vec<EventItem>, ChunkFaults), StoreError> {
        let mut items = Vec::new();
        let mut faults = Vec::new();
        let mut next = 0u64;
        let holes = self.holes(track);
        for c in self.chunks(track)? {
            // what a keep rule let go of is known to be gone
            if c.first_item > next {
                faults.extend(holes.left_of((next, c.first_item)).into_iter().map(|(a, b)| (a..b, None)));
            }
            let skip = next.saturating_sub(c.first_item);
            next = next.max(c.end_item());
            if skip >= c.count {
                continue;
            }
            match self.parsed_chunk(track, c)? {
                ChunkParsed::Stop(d) => faults.push((c.first_item..c.end_item(), Some(d))),
                ChunkParsed::Skip => {
                    let source = self.pieces.get(c.piece).map_or(usize::MAX, |p| p.source);
                    let d = Damage::new(source, c.offset, u64::from(c.len)).with_ordinals(c.first_item, c.end_item());
                    faults.push((c.first_item..c.end_item(), Some(d)));
                }
                ChunkParsed::Read(parsed) => read_items(&parsed, skip, None, &mut items)?,
            }
        }
        Ok((items, faults))
    }

    /// Items of chunk `c` of events track `track` from its item at place `from` on that overlap `range` and whose start `shows`, as columns
    /// ([decode_items]); the damage when a [ReadMode::Prefix] read stops at it.
    pub(crate) fn chunk_columns(
        &self,
        track: TrackId,
        c: &ChunkRef,
        from: usize,
        range: Option<TickSpan>,
        shows: &dyn Fn(i64) -> bool,
    ) -> Result<Result<ItemColumns, Damage>, StoreError> {
        let (mut items, block_bytes, lz4_bytes) = match self.parsed_chunk(track, c)? {
            ChunkParsed::Stop(d) => return Ok(Err(d)),
            ChunkParsed::Skip => (ItemColumns::default(), c.len as usize, 0),
            ChunkParsed::Read(parsed) => (decode_items(&parsed, from, range, shows)?, parsed.bytes_len(), parsed.lz4_bytes()),
        };
        items.block_bytes = block_bytes;
        items.lz4_bytes = lz4_bytes;
        Ok(Ok(items))
    }

    /// Reads of chunk `c` of events track `track` alone, as [Self::event_reads] reads each of a track whose chunks follow
    /// each other: for a track whose chunks overlap.
    pub(crate) fn chunk_reads(&self, track: TrackId, c: &ChunkRef) -> Result<EventReads<'_>, StoreError>
    where
        P: Sync,
    {
        let c = *c;
        let fetch: events::Fetch<'_, usize> = Box::new(move |_, copy, _keep| match copy {
            Copy::Other | Copy::OtherToo => self.other_block(track, &c, copy),
            Copy::Any | Copy::Fresh | Copy::Backing => self.chunk_block(&c),
        });
        let prefix: events::FetchPrefix<'_, usize> = Box::new(move |_, n, buf| self.chunk_prefix(&c, n, buf));
        let mut access = Access::new(fetch).with_prefix(prefix);
        if self.cache.is_some() {
            access = access.with_key(Box::new(move |_| self.cached(&c).map(|(_, key)| key)));
        }
        let verdicts = self.verdicts.track_in(self.run, self.generation, track);
        let dir = Directory::build(verdicts, vec![self.entry(&c)]);
        dir.checked(track)?;
        let open = OpenItems { chunk: Arc::default(), first: 0, suspect: Vec::new() };
        let reads = EventReads::new(track, EventDir::Whole { dir: Arc::new(dir), access }, open, self.mode == ReadMode::Salvage)?;
        Ok(match &self.cache {
            Some((cache, _)) => reads.with_kept(Arc::clone(cache)),
            None => reads,
        })
    }

    /// Drop what was made of the records and the puts: they changed.
    fn records_changed(&mut self) {
        self.state_reads.get_mut().unwrap_or_else(std::sync::PoisonError::into_inner).changed();
    }

    /// The records of the track numbered `number`, as (tick, item), in the order found; those of the live log are
    /// [Self::unsealed], a state track's puts [Self::state_records].
    pub fn records(&self, number: u32) -> &[(i64, Vec<u8>)] {
        self.records.get(&number).map_or(&[], Vec::as_slice)
    }

    /// How many records of track `number` [Self::records] lists before piece number `piece` of [Self::pieces].
    pub(crate) fn record_mark(&self, piece: usize, number: u32) -> usize {
        self.record_marks.get(piece).map_or(0, |m| m.get(&number).copied().unwrap_or(0))
    }

    /// Whether the first piece held is the chain's first: false where its head doesn't read.
    pub(crate) fn holds_first_piece(&self) -> bool {
        let first = self.piece_info(self.pieces.first()).and_then(|p| p.head_read()?.head.as_ref());
        first.is_some_and(|(head, _)| head.prev.is_none())
    }

    /// The records of track `number` found in piece number `piece` of [Self::pieces].
    pub(crate) fn piece_records(&self, piece: usize, number: u32) -> &[(i64, Vec<u8>)] {
        let all = self.records(number);
        let mark = |p: usize| self.record_marks.get(p).map(|m| m.get(&number).copied().unwrap_or(0));
        let from = mark(piece).unwrap_or(0);
        let to = mark(piece + 1).unwrap_or(all.len());
        all.get(from..to).unwrap_or_default()
    }

    /// The entry tracks' records in file order across tracks, as track numbers: the n-th time a number comes, it is
    /// that track's n-th record ([Self::records]). Empty once a refresh dropped a piece.
    pub fn entry_order(&self) -> &[u32] {
        &self.entry_order
    }

    /// Items of events track `track` the live log holds past its last chunk, sorted as the writer's open chunk, and
    /// the ordinal of the first: what a writer that stopped without finishing had not sealed yet. None when there are
    /// none.
    pub fn unsealed(&self, track: TrackId) -> Option<(u64, OpenChunk)> {
        let def = self.described.track_by_id(track)?;
        let TrackKindOwned::Events(kind) = def.kind else { return None };
        self.log.open(def.number.get(), kind, StoredValues::of(def).len())
    }

    /// The live log as read: what [Self::unsealed] gives, and the tracks whose log was damaged.
    pub fn log(&self) -> &LogReader {
        &self.log
    }

    /// The definition of series track `track`: its number, shape and the series definition's period.
    fn series_def(&self, track: TrackId) -> Result<(u32, SampleShape, ww_tape::Ratio64), StoreError> {
        let def = self
            .described
            .track_by_id(track)
            .ok_or(StoreError::Refused(Refused::UnknownTrackId { id: track }))?;
        match &def.kind {
            TrackKindOwned::Series(s) if s.axes.is_empty() => Ok((
                def.number.get(),
                crate::series::series_shape(def).ok_or(StoreError::Refused(Refused::WrongKind { number: def.number.get() }))?,
                s.period,
            )),
            _ => Err(StoreError::Refused(Refused::WrongKind { number: def.number.get() })),
        }
    }

    /// The grids of series track `track`, checked between neighbours ([SeriesTimeline]): from each closed piece's
    /// stretches, and from the index entries and the heads they don't tell of the chunks of other pieces. Each chunk
    /// whose head doesn't read, or that the timeline refused (off its grid, overlapping another, a new grid too close),
    /// is damage naming it, beside the timeline. That damage is of the heads read alone, no clean bill for the samples:
    /// a chunk whose samples are bad, or whose head says another grid than the one it was taken on, is found by the
    /// reads of it ([Self::samples], [SeriesReads]).
    ///
    /// A closed piece's final index states its stretches: the timeline takes them whole, no entry or head read, so it
    /// costs the pieces times the grids. A piece that states none (one a scan read, the piece being written) gives its
    /// chunks one at a time, each going on from the grid of the chunk before it by its index entry, its head unread, by
    /// the rule of [ww_tape::GridFollow]: a head is read only at a grid start mark, a piece's first chunk, lost
    /// samples, a chunk out of file order or ticks that don't fit. The reader keeps the result; a samples read, a
    /// strict summary and a verify build it up to their range's end alone.
    pub fn series_timeline(&self, track: TrackId) -> Result<(SeriesTimeline, Vec<Damage>), StoreError> {
        let read = self.series_read(track)?;
        Ok((read.timeline.clone(), read.damage.clone()))
    }

    /// Parts of events track `track` that reads found bad so far, chunks and blocks of puts: it only grows while the reader
    /// lives.
    pub(crate) fn faults_found(&self, track: TrackId) -> u64 {
        let chunks = self.verdicts.track_in(self.run, self.generation, track).bad_chunks();
        u64::from(chunks) + self.lost_found() as u64
    }

    /// Reads of series track `track` by its chunks' verdicts: summaries, checks and verify ([SeriesReads]).
    pub fn series_reads(&self, track: TrackId) -> Result<SeriesReads<'_, P>, StoreError> {
        self.series_def(track)?;
        SeriesReads::new(self, track)
    }

    /// The timeline of series track `track`, all of it ([Self::series_timeline]).
    fn series_read(&self, track: TrackId) -> Result<Arc<SeriesRead>, StoreError> {
        self.series_read_to(track, u64::MAX)
    }

    /// The grid the kept timeline of series track `track` took chunk `c` on, and whether that timeline is a stated one
    /// ([SeriesRead::stated]); None for a chunk it holds no grid of: an events chunk, one not reached yet or refused.
    /// Over a chunk taken by its index entry alone, the one check finds a head that says otherwise.
    fn taken_grid(&self, track: TrackId, c: &ChunkRef) -> Option<(SeriesGrid, bool)> {
        let held = self.timelines.held("no panic holds the timelines");
        let read = held.get(&track)?;
        let d = self.chunk_damage(c);
        if read.refused.contains(&(d.source, d.offset)) {
            return None;
        }
        let stretches = read.timeline.stretches();
        let s = stretches.get(stretches.partition_point(|s| s.end_item.get() <= c.first_item))?;
        (s.first_item.get() <= c.first_item && c.end_item() <= s.end_item.get()).then_some((s.grid, read.stated))
    }

    /// Where chunk `c` lies, as damage names it.
    pub(crate) fn chunk_damage(&self, c: &ChunkRef) -> Damage {
        let at = self.pieces.get(c.piece).expect("chunk refs name pieces of this reader");
        Damage::new(at.source, c.offset, u64::from(c.len)).with_ordinals(c.first_item, c.end_item())
    }

    /// The head of chunk `c`, its payload not read, using `buf`; damage when it doesn't read.
    fn chunk_head(&self, c: &ChunkRef, buf: &mut Vec<u8>) -> Result<Result<ChunkHead, Damage>, StoreError> {
        let at = self.pieces.get(c.piece).expect("chunk refs name pieces of this reader");
        let len = c.len as usize;
        if len < CHUNK_HEAD_PREFIX {
            return Ok(Err(self.chunk_damage(c)));
        }
        let src = self.sources.open(at.source)?;
        buf.resize(CHUNK_HEAD_PREFIX, 0);
        src.read_at(c.offset, buf).map_err(source_err)?;
        let Some(head_len) = ChunkHead::head_len(buf).ok().filter(|n| *n <= len) else {
            return Ok(Err(self.chunk_damage(c)));
        };
        buf.resize(head_len, 0);
        src.read_at(c.offset, buf).map_err(source_err)?;
        Ok(ChunkHead::read_head(buf).map_err(|_e| self.chunk_damage(c)))
    }

    /// Samples of series track `track` whose indexes are in `range` (all of them for None), as runs of consecutive
    /// samples: a sample missing from the chain (a cut, a lost chunk) ends a run. `T` is the scalar of the track's
    /// element. A [ReadMode::Prefix] read stops at the first chunk that doesn't read, or that the [series
    /// timeline](Self::series_timeline) refuses (overlapping, off its grid, a new grid too close), and says which; a
    /// [ReadMode::Salvage] read leaves such a chunk out. The samples' ticks are the timeline's. The first read of a track
    /// builds its timeline up to the range's end: [Self::series_timeline] says what that costs.
    pub fn samples<T: Sample>(&self, track: TrackId, range: Option<Range<u64>>) -> Result<SamplesRead<T>, StoreError> {
        let (_, lanes) = self.sample_shape(track)?;
        let mut runs: Vec<SampleRun<T>> = Vec::new();
        let mut buf = Vec::new();
        let visited = self.visit_samples(track, range, &mut buf, |first_index, values, suspect| match runs.last_mut() {
            Some(r) if r.first_index + (r.values.len() / lanes) as u64 == first_index && r.suspect == suspect => {
                r.values.extend_from_slice(values);
            }
            _ => runs.push(SampleRun { first_index, values: values.to_vec(), suspect }),
        })?;
        Ok(SamplesRead {
            runs,
            stopped: visited.stopped,
            chunks_visited: visited.chunks_visited,
        })
    }

    /// Series track `track`'s sample shape and the values a sample holds: every channel, a complex value as its two
    /// parts.
    fn sample_shape(&self, track: TrackId) -> Result<(SampleShape, usize), StoreError> {
        let (_, shape, _) = self.series_def(track)?;
        let lanes = shape
            .lanes()
            .and_then(|l| usize::try_from(l).ok())
            .ok_or(StoreError::Codec(CodecError::Samples(ww_tape::SampleError::BadShape)))?;
        Ok((shape, lanes))
    }

    /// The samples [Self::samples] reads, each chunk's part handed to `f` as it is decoded into `buf`: its first
    /// sample's index, every channel of each sample (a complex value as its two parts), and whether it was read from a
    /// damaged column. `buf` is the caller's, kept across reads, so a read of chunks kept parsed allocates nothing.
    /// Parts come in sample order; a part that does not follow the one before starts a new run.
    pub fn visit_samples<T: Sample>(
        &self,
        track: TrackId,
        range: Option<Range<u64>>,
        buf: &mut Vec<T>,
        mut f: impl FnMut(u64, &[T], bool),
    ) -> Result<SamplesVisited, StoreError> {
        let (shape, lanes) = self.sample_shape(track)?;
        let range = range.unwrap_or(0..u64::MAX);
        let series = self.series_read_to(track, range.end)?;
        let mut next = range.start;
        // the chunks holding an item of the range, one the timeline refused among them however far it reaches: a
        // paged list read by the pages that hold them, into lists the reader keeps, so a warm read allocates nothing
        let mut scratch = chunk_list::Scratch::take(&self.range_scratch);
        self.chunks_in_to(track, range.clone(), &mut scratch)?;
        let mut visited = 0;
        for c in &scratch.chunks {
            visited += 1;
            let from = c.first_item.max(next);
            let to = c.end_item().min(range.end);
            if from >= to {
                continue;
            }
            let d = self.chunk_damage(c);
            if series.refused.contains(&(d.source, d.offset)) {
                match self.mode {
                    ReadMode::Prefix => return Ok(SamplesVisited { stopped: Some(d), chunks_visited: visited }),
                    ReadMode::Salvage => continue,
                }
            }
            let chunk = match self.parsed_chunk(track, c)? {
                ChunkParsed::Stop(d) => return Ok(SamplesVisited { stopped: Some(d), chunks_visited: visited }),
                ChunkParsed::Skip => continue,
                ChunkParsed::Read(chunk) => chunk,
            };
            let Some(suspect) = read_samples::<T>(&chunk, self.mode, (shape, lanes), (from - c.first_item, to - from), buf)? else {
                continue;
            };
            f(from, buf, suspect);
            next = to;
        }
        if let Some(o) = self.open.get(&track).filter(|_| series.open) {
            let from = o.read((range.start.max(next))..range.end, buf)?;
            if !buf.is_empty() {
                f(from, buf, false);
            }
        }
        Ok(SamplesVisited { stopped: None, chunks_visited: visited })
    }

    /// Give series track `track` the open frames `open` its writer in this process holds past its chunks: its
    /// timeline and samples reads take them after its last chunk, its summary and column reads leave them uncovered
    /// (no summary covers them yet). Frames the chain holds already are left out. Take `open` before the chain is
    /// opened or refreshed: a seal writes its chunk before it lets the frames go, so no frame falls between the two.
    /// A [Self::refresh] lets them go: give the ones taken since again. The timeline built so far stays: the frames
    /// given before are lifted off it, the new ones go on top on the next read. A grid track's open time steps are given
    /// the same way: its index takes them in ([Self::grid_index]).
    ///
    /// # Panics
    ///
    /// When another thread panicked while holding the reader's timelines (a poisoned lock).
    pub fn set_open_series(&mut self, track: TrackId, open: OpenSeries) -> Result<(), StoreError> {
        let sealed = self.last_chunk(track)?.map_or(0, |c| c.end_item());
        if let Some(read) = self.timelines.get_mut().expect("no panic holds the timelines").get_mut(&track) {
            series_timeline::lift_open(read);
        }
        match open.after(sealed) {
            Some(o) => self.open.insert(track, o),
            None => self.open.remove(&track),
        };
        Ok(())
    }

    /// The open frames of series track `track` this reader was given ([Self::set_open_series]).
    pub fn open_series(&self, track: TrackId) -> Option<&OpenSeries> {
        self.open.get(&track)
    }

    /// Let every open frame given go, lifted off the timelines that took them.
    pub(crate) fn drop_open(&mut self) {
        if self.open.is_empty() {
            return;
        }
        self.open.clear();
        self.timelines
            .get_mut()
            .expect("no panic holds the timelines")
            .values_mut()
            .for_each(series_timeline::lift_open);
    }

    /// What this reader's kept caches took so far: a refresh of a growing chain adds what was added.
    pub fn work(&self) -> ReaderWork {
        self.work.now()
    }

    /// The bytes of chunk `c`'s block, read into `buf`: where a chain's chunk bytes are fetched.
    pub(crate) fn chunk_bytes(&self, c: &ChunkRef, buf: &mut Vec<u8>) -> Result<(), StoreError> {
        let at = self.pieces.get(c.piece).expect("chunk refs name pieces of this reader");
        let src = self.sources.open(at.source)?;
        buf.resize(c.len as usize, 0);
        src.read_at(c.offset, buf).map_err(source_err)
    }

    /// The first `n` bytes of chunk `c`'s block into `buf`, the bytes it holds already kept: what a read of its
    /// times fetches (`read/events/timed.rs`).
    fn chunk_prefix(&self, c: &ChunkRef, n: usize, buf: &mut Vec<u8>) -> Result<(), StoreError> {
        let at = self.pieces.get(c.piece).expect("chunk refs name pieces of this reader");
        let src = self.sources.open(at.source)?;
        let have = buf.len().min(n);
        // the first bytes asked for tell how many there are: over another PC they bring the times with them
        let to = if have == 0 {
            (n as u64).max(u64::from(together::times_len(c)))
        } else {
            n as u64
        };
        let _asked = self.ask_inside(c, have as u64..to);
        buf.resize(n, 0);
        let rest = buf.get_mut(have..).expect("resized to n");
        src.read_at(c.offset + have as u64, rest).map_err(source_err)
    }

    /// Chunk `c`'s block, to check and parse: where it lies in a piece already in memory, else read into a buffer of
    /// its own.
    fn chunk_block(&self, c: &ChunkRef) -> Result<Fetched, StoreError> {
        let at = self.pieces.get(c.piece).expect("chunk refs name pieces of this reader");
        let block = usize::try_from(c.offset).ok().and_then(|from| Some(from..from.checked_add(c.len as usize)?));
        if let (Some(piece), Some(block)) = (self.sources.in_place(at.source), block) {
            return Ok(Fetched::InPiece(piece, block));
        }
        let mut buf = Vec::new();
        self.chunk_bytes(c, &mut buf)?;
        Ok(Fetched::Bytes(Arc::from(buf)))
    }

    /// Chunk `c` of track `track` as the file holds it a second time ([Self::other_place]), read and held to its entry
    /// there: [Fetched::Bad] where it is held once or the second one doesn't read. The damage of the one that failed
    /// is noted among the reader's: `c`'s when the second reads in its place ([Copy::Other]), the second's when a verify
    /// reads both ([Copy::OtherToo]).
    fn other_block(&self, track: TrackId, c: &ChunkRef, copy: Copy) -> Result<Fetched, StoreError> {
        let Some(other) = self.other_place(track, c)? else {
            return Ok(Fetched::Bad);
        };
        let parsed = match self.chunk_block(&other)? {
            Fetched::Bytes(bytes) => ParsedChunk::parse(bytes, (false, self.marks())),
            Fetched::InPiece(piece, at) => ParsedChunk::parse_in(piece, at, (false, self.marks())),
            Fetched::Parsed(_) | Fetched::Bad => None,
        };
        let read = parsed.filter(|p| p.is_intact() && check::matches(p, track, &self.entry(&other), None));
        match (read, copy) {
            (Some(p), Copy::Other) => {
                self.page_failed(self.chunk_damage(c));
                Ok(Fetched::Parsed(Arc::new(p)))
            }
            (Some(p), _) => Ok(Fetched::Parsed(Arc::new(p))),
            (None, Copy::OtherToo) => {
                self.page_failed(self.chunk_damage(&other));
                Ok(Fetched::Bad)
            }
            (None, _) => Ok(Fetched::Bad),
        }
    }

    /// Where the file holds chunk `c` of track `track` a second time: an entry of the track's that says all `c`'s
    /// says, at another place (CORE-252). Looked for among the chunks an open found twice and in the pages whose rows
    /// hold its first item; None for a chunk held once.
    pub(crate) fn other_place(&self, track: TrackId, c: &ChunkRef) -> Result<Option<ChunkRef>, StoreError> {
        let other = |o: &ChunkRef| o.is_again(c) && (o.piece, o.offset) != (c.piece, c.offset);
        if let Some(o) = self.twice.get(&(track.0, c.first_item)).filter(|o| other(o)) {
            return Ok(Some(*o));
        }
        let held = self.held_chunks(track);
        let at = held.partition_point(|o| o.first_item < c.first_item);
        if let Some(o) = held.get(at).filter(|o| other(o)) {
            return Ok(Some(*o));
        }
        self.paged_other(track, c.first_item, &other)
    }

    /// The block of chunk `c` read into `buf`: checked, or salvaged in [ReadMode::Salvage].
    fn read_block<'b>(&self, c: &ChunkRef, buf: &'b mut Vec<u8>) -> Result<ChunkBlock<'b>, StoreError> {
        self.chunk_bytes(c, buf)?;
        Ok(self.block_of(c, buf))
    }

    /// The block of chunk `c` from its bytes `buf`: checked, or salvaged in [ReadMode::Salvage].
    fn block_of<'b>(&self, c: &ChunkRef, buf: &'b [u8]) -> ChunkBlock<'b> {
        match (Block::read(buf), self.mode) {
            (Ok(b), _) => ChunkBlock::Read(b),
            (Err(_), ReadMode::Salvage) => Block::salvage(buf).map_or(ChunkBlock::Skip, ChunkBlock::Read),
            (Err(_), ReadMode::Prefix) => ChunkBlock::Stop(self.chunk_damage(c)),
        }
    }

    /// Whether chunk `c` of events track `track` still reads, asked of its verdict as this reader's mode answers it:
    /// what a part held by the timeline's merge is asked while it is handed out.
    pub(crate) fn readable(&self, track: TrackId, c: &ChunkRef) -> Result<crate::merge::Readable, StoreError> {
        let cell = self.directory_kept(track)?.verdicts().cell(c.first_item);
        let salvage = self.mode == ReadMode::Salvage;
        Ok(Box::new(move || {
            crate::verdicts::VerdictCell::get(&cell).answer(salvage) == crate::verdicts::Answer::Read
        }))
    }

    /// Chunk `c` of events track `track` read and checked ([read_checked](check::read_checked)), salvaged in
    /// [ReadMode::Salvage]; what was found moves its verdict forward.
    /// Record that chunk `c` of track `track`, whose bytes passed the one check, fails it: the series timeline refused
    /// its head. The cell is the one [Self::parsed_chunk] records in.
    fn chunk_failed(&self, track: TrackId, c: &ChunkRef) -> Result<(), StoreError> {
        use crate::verdicts::{Verdict, VerdictCell};
        if self.is_apart(track) {
            self.series_cell(track, c).advance(Verdict::Failed);
            return Ok(());
        }
        let d = self.directory_kept(track)?;
        let i = d.ending_after(c.first_item);
        if d.entry(i).is_some_and(|e| e.first_item == c.first_item) {
            d.cell(i).advance(Verdict::Failed);
        } else {
            d.verdicts().cell(c.first_item).advance(Verdict::Failed);
        }
        Ok(())
    }

    /// Chunk `c` of track `track` read and checked, kept parsed in the reader's [ChunkCache] for the reads after it:
    /// a lane reading the same window each frame parses and copies nothing, and readers of one run share one copy. A
    /// kept chunk's verdict is asked on each read.
    fn parsed_chunk(&self, track: TrackId, c: &ChunkRef) -> Result<ChunkParsed, StoreError> {
        if self.is_apart(track) {
            return self.parsed_chunk_in(track, c, None, Keep::Yes);
        }
        self.parsed_chunk_in(track, c, Some(&*self.directory_kept(track)?), Keep::Yes)
    }

    /// Chunk `c` of bank `track` read and checked; None where it does not read. Damage in it that a reader can tell by
    /// signal is no reason to leave it out.
    pub(crate) fn levels_chunk(&self, track: TrackId, c: &ChunkRef) -> Result<Option<Arc<ParsedChunk>>, StoreError> {
        Ok(match self.parsed_chunk(track, c)? {
            ChunkParsed::Read(chunk) if chunk.has_levels() => Some(chunk),
            ChunkParsed::Read(_) | ChunkParsed::Skip | ChunkParsed::Stop(_) => None,
        })
    }

    /// Chunk `c` of track `track` checked from its backing, an intact one too, keeping nothing and leaving a kept copy
    /// as it is: what a verify and a strict check read. What was found moves its verdict for every reader.
    pub(crate) fn check_chunk(&self, track: TrackId, c: &ChunkRef) -> Result<(), StoreError> {
        if self.is_apart(track) {
            return self.parsed_chunk_in(track, c, None, Keep::No).map(drop);
        }
        self.parsed_chunk_in(track, c, Some(&*self.directory_kept(track)?), Keep::No).map(drop)
    }

    /// Chunk `c` of track `track` read and checked as [Self::check_chunk] reads it, for a reader that holds it itself.
    pub(crate) fn chunk_apart(&self, track: TrackId, c: &ChunkRef) -> Result<Arc<ParsedChunk>, StoreError> {
        let kept = if self.is_apart(track) {
            None
        } else {
            Some(self.directory_kept(track)?)
        };
        match self.parsed_chunk_in(track, c, kept.as_deref(), Keep::No)? {
            ChunkParsed::Read(chunk) if chunk.is_intact() => Ok(chunk),
            ChunkParsed::Stop(damage) => Err(StoreError::Damaged(damage)),
            ChunkParsed::Read(_) | ChunkParsed::Skip => Err(StoreError::Damaged(self.chunk_damage(c))),
        }
    }

    /// Whether track `track` is a series by its definition.
    fn is_series(&self, track: TrackId) -> bool {
        self.described.track_by_id(track).is_some_and(|d| matches!(d.kind, TrackKindOwned::Series(_)))
    }

    /// Whether track `track` is a bank of digital signals by its definition.
    fn is_bank(&self, track: TrackId) -> bool {
        self.described.track_by_id(track).is_some_and(|d| matches!(d.kind, TrackKindOwned::Levels(_)))
    }

    /// Whether the chunks of `track` are in no events directory ([Self::directory_kept]): a series' or a bank's.
    fn is_apart(&self, track: TrackId) -> bool {
        let def = self.described.track_by_id(track);
        def.is_some_and(|d| matches!(d.kind, TrackKindOwned::Series(_) | TrackKindOwned::Levels(_)))
    }

    /// The verdict cell of chunk `c` of a series or a bank, given now when it has none: by its first item, so a copy of
    /// one first item shares it. A pruned track's chunk is pruned, its payload gone, never read.
    fn series_cell(&self, track: TrackId, c: &ChunkRef) -> crate::verdicts::Cell {
        let cell = self.verdicts.track_in(self.run, self.generation, track).cell(c.first_item);
        if self.pruned {
            crate::verdicts::VerdictCell::advance(&cell, crate::verdicts::Verdict::Pruned);
        }
        cell
    }

    /// Chunk `c`'s key in the reader's cache, and the cache; None for a reader that keeps nothing.
    fn cached(&self, c: &ChunkRef) -> Option<(&ChunkCache, ChunkKey)> {
        let (cache, p) = self.cache.as_ref()?;
        let at = self.pieces.get(c.piece)?;
        Some((cache, (p.run, p.chain, p.files, self.sources.seq(at.source), c.offset)))
    }

    /// [Self::parsed_chunk] with the events track's directory `d`, None for a chunk of a series or a bank, judged by its
    /// cell ([Self::series_cell]); `keep` says whether it goes through the chunks kept.
    fn parsed_chunk_in(&self, track: TrackId, c: &ChunkRef, d: Option<&Directory>, keep: Keep) -> Result<ChunkParsed, StoreError> {
        let salvage = self.mode == ReadMode::Salvage;
        let cached = self.cached(c).filter(|_| keep == Keep::Yes);
        let hit = std::cell::Cell::new(false);
        // the bytes read are the backing's own: a fresh copy is another read of them
        let fetch = |copy| {
            hit.set(false);
            match (copy, &cached) {
                (Copy::Any, Some((cache, key))) => {
                    if let Some(p) = cache.parsed(key) {
                        hit.set(true);
                        return Ok(Fetched::Parsed(p));
                    }
                }
                (Copy::Fresh, Some((cache, key))) => cache.forget(key),
                (Copy::Other | Copy::OtherToo, _) => return self.other_block(track, c, copy),
                _ => {}
            }
            self.chunk_block(c)
        };
        let entry = self.entry(c);
        let taken = self.taken_grid(track, c);
        let checked = |grid: Option<SeriesGrid>| {
            let check = |cell: &dyn crate::verdicts::VerdictCell| check::read_checked(track, (&entry, grid), salvage, cell, &fetch);
            // a chunk the directory passed over (a copy) shares the verdict of the chunk it copies
            match d {
                // its first item is that of the chunk after it too, whose verdict is its own
                None if c.count == 0 => check(&crate::verdicts::Alone::new(self.verdicts.marks(), self.pruned)),
                None => check(&self.series_cell(track, c)),
                Some(d) => {
                    let i = d.ending_after(c.first_item);
                    if d.entry(i).is_some_and(|e| e.first_item == c.first_item) {
                        check(&d.cell(i))
                    } else {
                        check(&d.verdicts().cell(c.first_item))
                    }
                }
            }
        };
        // a stated grid is a hint, no ground to fail a chunk on: the chunk is checked without it, then its head held
        // to it
        let mut read = checked(taken.filter(|(_, stated)| !stated).map(|(grid, _)| grid))?;
        let head_grid = read.as_ref().ok().and_then(|good| good.chunk.head()).and_then(|h| h.grid);
        if let Some((stated, true)) = taken
            && read.is_ok()
            && head_grid != Some(stated)
        {
            // the hint is let go: the chunk is judged on the timeline its track's chunks give, as without one
            self.unstate(track)?;
            let grid = self.taken_grid(track, c).map(|(grid, _)| grid);
            if grid.is_some_and(|g| head_grid != Some(g)) {
                read = checked(grid)?;
            }
        }
        // a kept copy that read again is kept already, its use counted by the fetch
        if let Some((cache, key)) = cached.filter(|_| !(hit.get() && read.is_ok())) {
            match &read {
                Ok(good) => {
                    cache.keep_parsed((track, key), Arc::clone(&good.chunk));
                }
                Err(_) => cache.forget(&key),
            }
        }
        if keep == Keep::No && read.is_ok() {
            // a verify reads a chunk the file holds twice at both places: the second one's damage is the reader's
            let _second = self.other_block(track, c, Copy::OtherToo)?;
        }
        Ok(match read {
            Ok(good) => ChunkParsed::Read(good.chunk),
            Err(_) if salvage => ChunkParsed::Skip,
            Err(d) => ChunkParsed::Stop(d),
        })
    }
}

/// A chunk's block as a read takes it.
enum ChunkBlock<'b> {
    /// Checked, or salvaged ([Block::is_intact] says which).
    Read(Block<'b>),
    /// Not even salvaged: a salvaging read goes on without it.
    Skip,
    /// Bad: a prefix read stops here.
    Stop(Damage),
}

/// Stretches of a track's items that don't read: by ordinal, with the damage where the chunk lies, none where no
/// chunk holds them.
pub(crate) type ChunkFaults = Vec<(Range<u64>, Option<Damage>)>;

/// A chunk as a read of items takes it.
enum ChunkParsed {
    /// Checked, or salvaged ([ParsedChunk::is_intact] says which), and parsed.
    Read(Arc<ParsedChunk>),
    /// Not even salvaged: a salvaging read goes on without it.
    Skip,
    /// Bad: a prefix read stops here.
    Stop(Damage),
}

/// `count` samples from sample `skip` of series chunk `chunk`, checked; None for a chunk a salvaging read can't
/// decode.
fn read_samples<T: Sample>(
    chunk: &ParsedChunk,
    mode: ReadMode,
    shape: (SampleShape, usize),
    span: (u64, u64),
    out: &mut Vec<T>,
) -> Result<Option<bool>, StoreError> {
    crate::read_times::parse(chunk.marks(), || (read_samples_untimed(chunk, mode, shape, span, out), span.1))
}

/// Every sample of series chunk `chunk`, checked whole, decoded into `out`; None for a chunk without a samples column.
pub(crate) fn whole_samples<T: Sample>(
    chunk: &ParsedChunk,
    shape: (SampleShape, usize),
    out: &mut Vec<T>,
) -> Result<Option<()>, StoreError> {
    let Some(head) = chunk.head() else { return Ok(None) };
    Ok(read_samples(chunk, ReadMode::Prefix, shape, (0, u64::from(head.count)), out)?.map(|_| ()))
}

/// [read_samples] without counting its time.
fn read_samples_untimed<T: Sample>(
    chunk: &ParsedChunk,
    mode: ReadMode,
    (shape, lanes): (SampleShape, usize),
    (skip, count): (u64, u64),
    out: &mut Vec<T>,
) -> Result<Option<bool>, StoreError> {
    let salvage = mode == ReadMode::Salvage;
    let samples_err = |e| StoreError::Codec(CodecError::Samples(e));
    // the check took only chunks with a samples column
    let (Some(head), Some((column, damaged))) = (chunk.head(), chunk.samples()) else {
        return if salvage {
            Ok(None)
        } else {
            Err(samples_err(ww_tape::SampleError::Column { shape, error: SampleColumnError::BadLength { len: 0 } }))
        };
    };
    let suspect = !chunk.is_intact() || damaged;
    let total = usize::try_from(head.count).expect("a chunk counts at most u32::MAX samples");
    let decoded = Samples::of(&column, shape, total).and_then(|samples| {
        let out_of_range = |_e| ww_tape::SampleError::Column { shape, error: SampleColumnError::OutOfRange };
        let n = usize::try_from(count).map_err(out_of_range)?;
        let first = usize::try_from(skip).map_err(out_of_range)?;
        out.clear();
        out.resize(n.checked_mul(lanes).ok_or(ww_tape::SampleError::BadShape)?, T::default());
        samples.decode(first, out)
    });
    match decoded {
        Ok(()) => Ok(Some(suspect)),
        Err(_) if salvage => Ok(None),
        Err(e) => Err(samples_err(e)),
    }
}

/// Items of chunks read in order of first start made an ordered prefix: those starting before `stop`, the first
/// start of the chunk a read stopped at, sorted by start, then ordinal, each item once.
pub(crate) fn ordered_prefix(items: &mut Vec<EventItem>, stop: Option<i64>) {
    if let Some(stop) = stop {
        items.retain(|i| i.start < stop);
    }
    items.sort_by_key(|i| (i.start, i.ordinal));
    items.dedup_by_key(|i| (i.start, i.ordinal));
}

/// Whether an item from `start` to `end` overlaps `range` (every item overlaps None): a span that ends where the range
/// starts doesn't, an instant there does.
/// Whether an item from `start` to `end` (an instant when equal) shows in `range`: they share a tick, or the item is
/// an instant inside it; an instant `range` at `t` holds the items that contain `t`, instants at `t` included
/// ([TickSpan::overlaps]).
pub(crate) fn overlaps(start: i64, end: i64, range: Option<TickSpan>) -> bool {
    range.is_none_or(|r| {
        if r.is_instant() {
            let t = r.start().0;
            if start == end { start == t } else { start <= t && t < end }
        } else {
            start < r.end().0 && (end > r.start().0 || (end == r.start().0 && start == end))
        }
    })
}

/// Keep one chunk per first item of `chunks`, but for quiet ones ([ChunkRef::is_same]), which are in order of first item and of one first item in chain order:
/// the first, or the last that is the first one written again ([ChunkRef::is_again]), which is read in its place. A
/// chunk of the same first item that differs from the first is passed over, as damage leaves one.
/// `first` is given each first one a later one is read for.
pub(crate) fn one_per_first_item(chunks: &mut Vec<ChunkRef>, mut first: impl FnMut(ChunkRef)) {
    chunks.dedup_by(|later, kept| {
        if !later.is_same(kept) {
            return false;
        }
        if later.is_again(kept) {
            first(core::mem::replace(kept, *later));
        }
        true
    });
}

/// The chunk ref of index entry `e` of piece `piece` of [ChainReader::pieces], which starts at `start` in its source.
pub(crate) fn chunk_ref(piece: usize, start: u64, e: &IndexEntry) -> ChunkRef {
    ChunkRef {
        piece,
        offset: start + e.offset,
        len: e.len,
        first_item: e.first_item.get(),
        count: e.count,
        first_tick: e.first_tick,
        last_tick: e.last_tick,
        latest_end: e.latest_end,
        range: e.range,
        relation_break: e.relation_break,
        grid_start: e.grid_start,
    }
}

/// The places of `damage` after `after` (source, offset; all of them for None) that `attributed` does not tie to a
/// block: the first [LOST_SPANS_MAX], and how many there are.
pub(crate) fn unowned_after(damage: &[Damage], attributed: &BTreeSet<(usize, u64)>, after: Option<(usize, u64)>) -> (Vec<Damage>, u64) {
    let mut places = 0;
    let mut first = Vec::new();
    for d in damage
        .iter()
        .filter(|d| !attributed.contains(&(d.source, d.offset)) && after.is_none_or(|a| (d.source, d.offset) > a))
    {
        places += 1;
        if first.len() < LOST_SPANS_MAX {
            first.push(*d);
        }
    }
    (first, places)
}

/// What [ChainReader::lost_tail] finds: the items lost, the damage nothing ties to a block, and its places.
type LostTail = (Option<Range<u64>>, Vec<Damage>, u64);

/// What a chain tells of a track's end ([ChainReader::end_told]).
pub(crate) struct EndTold {
    /// The furthest end a tree block, a page of an index or a chunk's head names, chunks lost or not
    pub named: Option<u64>,
    /// Data was lost after the last of the track's blocks that read: items of it may have been there
    pub is_lost: bool,
    /// Data was lost after the last of the track's chunks that read. A tree block behind it names no end for certain: one
    /// written while the run went on stops short of the newest items
    pub is_lost_after_chunk: bool,
}

/// Take `end` as the end of track `track`'s items in `ends` when it is further.
fn named(ends: &mut BTreeMap<u64, u64>, track: u64, end: u64) {
    let e = ends.entry(track).or_insert(end);
    *e = (*e).max(end);
}

/// Which index entries [find_pieces] reads of each piece.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum Entries {
    /// None: a salvage walks the blocks
    None,
    /// Every entry
    Whole,
    /// Every entry but a closed piece's chunk tracks' lists, given as their pages ([chunk_list])
    Paged,
}

/// Told of a piece's index entries once they are read, before the blocks they list are: where those are read ahead
/// ([opened_blocks]).
pub(crate) type Ahead<'a> = &'a dyn Fn(&PieceInfo, &[IndexEntry]);

/// Reads nothing ahead.
pub(crate) fn not_ahead(_: &PieceInfo, _: &[IndexEntry]) {}

/// The records of a definition said again and again that an open reads ahead.
#[derive(Debug, Clone, Copy)]
pub(crate) enum CopiesRead {
    /// The first alone, all that a reader takes ([known])
    First,
    /// Each: ww_tape's follower and its resumed writer take the last ones
    All,
    /// The last alone, which the follower takes too
    Last,
}

/// Where the blocks an open reads of piece `info` lie in its source, by the piece's index entries `entries`: those of
/// records, and of state records those holding a definition or a record the index doesn't name, the copies of a definition as
/// `copies` says. Blocks of puts are not read.
pub(crate) fn opened_blocks<'a>(
    info: &PieceInfo,
    entries: impl IntoIterator<Item = &'a IndexEntry>,
    copies: CopiesRead,
) -> Vec<Range<u64>> {
    let mut out: Vec<Range<u64>> = Vec::new();
    let mut said = BTreeMap::new();
    let entries: Vec<&IndexEntry> = entries.into_iter().collect();
    // where the last copy of each definition lies
    let mut last = BTreeMap::new();
    if matches!(copies, CopiesRead::Last) {
        let states = entries.iter().filter_map(|e| Some((e.offset, e.state()?)));
        last.extend(states.map(|(offset, s)| ((s.slot, s.hash), offset)));
    }
    for e in entries {
        let is_state = e.track_id == ww_tape::index::STATE_TRACK_ID;
        let mut first = |s: ww_tape::StateEntry| {
            let is_new = said.insert(s.slot, s.hash) != Some(s.hash);
            let is_read = match copies {
                CopiesRead::First => is_new,
                CopiesRead::All => true,
                CopiesRead::Last => last.get(&(s.slot, s.hash)) == Some(&e.offset),
            };
            s.slot.is_definition() && is_read
        };
        let read = matches!(e.kind, BlockKind::Records | BlockKind::KeyedPuts) && (!is_state || e.state().is_none_or(&mut first));
        let start = info.start.saturating_add(e.offset);
        // a block of state records has an entry per record
        if read && out.last().is_none_or(|b| b.start != start) {
            out.push(start..start.saturating_add(u64::from(e.len)));
        }
    }
    out
}

/// The pieces ww_tape finds in `src`, source number `source`, its length, and each piece's index entries and
/// definitions as `which` says; a piece whose index doesn't read is damage, a source that fails an error.
pub(crate) fn find_pieces<S: ByteSource + ?Sized>(
    src: &S,
    source: usize,
    which: Entries,
    ahead: Ahead<'_>,
    (known, passed): (&mut KnownDefinitions, &mut PassedOver<'_>),
) -> Result<SourceFound, StoreError>
where
    S::Error: core::fmt::Debug + Send + Sync + 'static,
{
    let mut t = TapeReader::open(src).map_err(read_err)?;
    let mut entries = Vec::new();
    if which != Entries::None {
        for piece in 0..t.pieces().len() {
            entries.push(piece_found(&mut t, (piece, source), which == Entries::Paged, ahead, (known, passed))?);
        }
    }
    // the entries go with each piece found: a reader keeps the pieces without them
    Ok((kept_pieces(&t)?, t.len(), entries))
}

/// What pass one finds of piece `piece` of `t`, source `source`. A closed piece whose index doesn't read is damaged: it
/// is taken by its blocks up to the first bytes that are none, in `t` too ([TapeReader::walk_piece]), so what was closed
/// before still reads. None where that gives nothing either.
/// With `paged`, a closed piece's events and series tracks' lists are given as their pages ([chunk_list]), their
/// entries unread. `ahead` is told of the entries before their blocks are read. The definitions in force at its end as `known` gives them ([KnownDefinitions::at_end]).
pub(crate) fn piece_found<S: ByteSource + ?Sized>(
    t: &mut TapeReader<&S>,
    (piece, source): (usize, usize),
    paged: bool,
    ahead: Ahead<'_>,
    (known, passed): (&mut KnownDefinitions, &mut PassedOver<'_>),
) -> Result<Option<PieceFound>, StoreError>
where
    S::Error: core::fmt::Debug + Send + Sync + 'static,
{
    let Some(info) = t.pieces().get(piece) else { return Ok(None) };
    // a piece found by its tail has its entries in its final index only, in pages a later read takes alone
    let found = if paged && info.found == ww_tape::reader::Found::Tail && info.close.is_some() {
        chunk_list::paged_entries(t, piece, known, ahead)
    } else {
        t.entries(piece).map_err(chunk_list::Found::Read).and_then(|e| {
            if let Some(info) = t.pieces().get(piece) {
                ahead(info, &e);
            }
            let at = known.at_end(t, piece, &e).map_err(chunk_list::Found::Definitions)?;
            Ok((e, chunk_list::PagesFound::default(), at))
        })
    };
    match found {
        Ok(found) => {
            let mut found = PieceFound::of(found);
            // after the entries: what a scan passed over for a damaged index is known then. A whole piece costs no read
            let lost = lost_of(t, piece, source)?;
            found.partial |= lost.iter().any(|l| !l.is_index_alone());
            passed.note((source, t.pieces().get(piece).map_or(0, |p| p.start)), lost);
            Ok(Some(found))
        }
        // the source failing is no fact of the piece: the read fails, and the next one reads it again
        Err(chunk_list::Found::Read(ww_tape::ReadError::Source(e))) => Err(source_err(e)),
        Err(chunk_list::Found::Definitions(e)) => Err(read_err(e)),
        // any other error is of the piece's bytes
        Err(chunk_list::Found::Read(_)) => {
            let (start, end, by_tail) = (info.start, info.end, info.found == ww_tape::reader::Found::Tail);
            if by_tail {
                t.walk_piece(piece).map_err(read_err)?;
            }
            let walked = t.pieces().get(piece).filter(|p| by_tail && p.found != ww_tape::reader::Found::Tail);
            let from = walked.map_or(start, |p| p.end);
            let lost = LostStretch {
                at: Damage::new(source, from, end.saturating_sub(from)),
                blocks: None,
                is_structure: false,
            };
            passed.note((source, start), [lost]);
            // found by a scan now: this goes one call deep
            if walked.is_some() {
                piece_found(t, (piece, source), paged, ahead, (known, passed))
            } else {
                Ok(None)
            }
        }
    }
}

/// What none of the lists of piece `piece` of `t`, source `source`, covers, its damaged index among it, in file order.
fn lost_of<S: ByteSource + ?Sized>(t: &TapeReader<&S>, piece: usize, source: usize) -> Result<Vec<LostStretch>, StoreError>
where
    S::Error: core::fmt::Debug + Send + Sync + 'static,
{
    let lost = t.lost_stretches(piece).map_err(read_err)?;
    let at = |start, len| Damage::new(source, start, len);
    let told = |l: ww_tape::reader::LostStretch| -> Result<LostStretch, StoreError> {
        let is_structure = l.blocks == Some(0) && crate::gaps::is_structure(*t.source(), l.start..l.start.saturating_add(l.len))?;
        Ok(LostStretch { at: at(l.start, l.len), blocks: l.blocks, is_structure })
    };
    let mut lost: Vec<LostStretch> = lost.into_iter().map(told).collect::<Result<_, _>>()?;
    if let Some(info) = t.pieces().get(piece) {
        lost.extend(index_lost(*t.source(), info, source)?.filter(|i| !lost.iter().any(|l| l.at.meets(&i.at))));
        lost.extend(end_lost(t, piece, info, source)?);
    }
    Ok(lost)
}

/// The index and the close that end piece `piece` of `t`, the last of source `source`, where they don't read and their tail
/// does ([crate::gaps::lost_end]).
fn end_lost<S: ByteSource + ?Sized>(
    t: &TapeReader<&S>,
    piece: usize,
    info: &PieceInfo,
    source: usize,
) -> Result<Option<LostStretch>, StoreError>
where
    S::Error: core::fmt::Debug + Send + Sync + 'static,
{
    if info.cut.is_none() || piece + 1 != t.pieces().len() {
        return Ok(None);
    }
    let entries = t.entries(piece).map_err(read_err)?;
    let blocks = entries
        .iter()
        .map(|e| info.start.saturating_add(e.offset)..info.start.saturating_add(e.offset).saturating_add(u64::from(e.len)));
    let Some(last) = blocks.filter(|b| b.end == info.end).max_by_key(|b| b.start) else {
        return Ok(None);
    };
    let gap = crate::gaps::lost_end(*t.source(), last, info.end)?;
    Ok(gap.map(|g| LostStretch {
        at: Damage::new(source, g.start, g.end - g.start),
        blocks: Some(0),
        is_structure: true,
    }))
}

/// The final index of piece `info` of `src`, source `source`, a lookup so far did without: bytes in it don't read, with its
/// head whole or not.
fn index_lost<S: ByteSource + ?Sized>(src: &S, info: &PieceInfo, source: usize) -> Result<Option<LostStretch>, StoreError>
where
    S::Error: core::fmt::Debug + Send + Sync + 'static,
{
    let Some(loss) = info.index_loss() else { return Ok(None) };
    let from = info.start.saturating_add(loss.index_at);
    let mut head = vec![0; HEADER_LEN];
    let room = info.end.saturating_sub(from);
    if room < HEADER_LEN as u64 {
        return Ok(None);
    }
    src.read_at(from, &mut head).map_err(source_err)?;
    // a head that doesn't read states no length: it is damage by itself
    let len = ww_tape::block_len(&head).map_or(HEADER_LEN as u64, |len| room.min(len as u64));
    Ok(Some(LostStretch {
        at: Damage::new(source, from, len),
        blocks: Some(0),
        is_structure: true,
    }))
}

/// Note the pieces of `src`, the whole of source `source`, and its indexes that don't read in `into`: each index is read
/// whole.
pub(crate) fn structure_of<S: ByteSource + ?Sized>(src: &S, source: usize, into: &mut crate::gaps::Structure) -> Result<(), StoreError>
where
    S::Error: core::fmt::Debug + Send + Sync + 'static,
{
    let t = TapeReader::open(src).map_err(read_err)?;
    for (piece, info) in t.pieces().iter().enumerate() {
        into.pieces.push(Damage::new(source, info.start, info.end.saturating_sub(info.start)));
        match t.entries(piece) {
            Err(ww_tape::ReadError::Source(e)) => return Err(source_err(e)),
            // a piece with no list at all: what it lost is more than its index
            Err(_) => {}
            Ok(entries) => {
                let lost = lost_of(&t, piece, source)?;
                // the bytes of an end that doesn't read are the piece's, though its blocks stop before them
                let past = lost.iter().map(|l| l.at.offset.saturating_add(l.at.len)).max().unwrap_or(0).max(info.end);
                if let Some(at) = into.pieces.last_mut() {
                    at.len = past.saturating_sub(info.start);
                }
                into.unlisted.extend(unlisted_of(info, &entries, &lost, source));
                into.indexes.extend(lost.into_iter().filter(LostStretch::is_index_alone).map(|l| l.at));
            }
        }
    }
    Ok(())
}

/// The stretches of closed piece `info` of source `source` up to its close that none of `entries`, all its lists name, lies
/// in: indexes and closes alone. Not those that meet one of `lost` that may have held more. None of a piece found by a
/// scan, which lists what it finds.
fn unlisted_of(info: &PieceInfo, entries: &[IndexEntry], lost: &[LostStretch], source: usize) -> Vec<Damage> {
    let Some(close) = info.close_offset.filter(|_| info.found == ww_tape::reader::Found::Tail) else {
        return Vec::new();
    };
    let mut listed: Vec<(u64, u64)> = entries.iter().map(|e| (e.offset, e.offset.saturating_add(u64::from(e.len)))).collect();
    listed.sort_unstable();
    let mut out = Vec::new();
    let mut at = 0;
    for (from, end) in listed.into_iter().filter(|(from, _)| *from < close).chain([(close, close)]) {
        if from > at {
            out.push(Damage::new(source, info.start.saturating_add(at), from - at));
        }
        at = end.max(at);
    }
    out.retain(|u| !lost.iter().any(|l| !l.is_index_alone() && l.at.meets(u)));
    out
}

/// The index of every block of `file`, where the newest piece doesn't tell of the log of `owner`'s run. None: `index` does.
fn whole_for(
    index: &Arc<project_index::ProjectIndex>,
    owner: TrackOwner,
    file: impl FnOnce() -> Option<Arc<crate::sources::PieceFile>>,
) -> Result<Option<Arc<project_index::ProjectIndex>>, StoreError> {
    match owner {
        TrackOwner::Of(of) if !index.tells_log_of(of) => file().map(|file| index.whole(&file)).transpose(),
        _ => Ok(None),
    }
}

/// The owner a piece names in its head or its close; none when neither reads.
pub(crate) fn piece_owner(p: &PieceInfo) -> Option<ww_tape::OwnerId> {
    let head = p.head_read().and_then(|h| h.head.as_ref()).map(|(h, _)| h.ident.owner);
    head.or_else(|| p.close.as_ref().and_then(|(c, _)| c.ident).map(|i| i.owner))
}

/// Whether a piece is a lone tape, one a writer started without a piece head and closed: its close names no ident.
/// A piece whose head is lost to damage has a close that names its ident.
fn is_lone(p: &PieceInfo) -> bool {
    p.head_read().is_some_and(|h| h.head.is_none() && h.error.is_none()) && p.close.as_ref().is_some_and(|(c, _)| c.ident.is_none())
}

/// Where [index_piece] puts what it takes.
pub(crate) struct Taken<'a> {
    pub described: &'a mut Described,
    pub records: &'a mut TrackRecords,
    /// The entry tracks' records in file order, by track number
    pub entries: &'a mut Vec<u32>,
    pub log: &'a mut LogReader,
    pub damage: &'a mut Vec<Damage>,
    pub stretches: &'a mut Vec<LostStretch>,
    /// The state tracks' puts, and the piece's number among the reader's pieces
    pub puts: (&'a mut state_puts::StatePuts, usize),
    /// The hashes of the definitions taken from the piece before, ascending: a definition of one of them is in force
    /// already
    pub known: &'a [ItemHash],
}

impl PieceFound {
    /// What is found of a piece's entries, pages and definitions, not classified yet.
    fn of((entries, pages, at): chunk_list::FoundEntries) -> Self {
        let (hashes, definitions): (Vec<ItemHash>, Vec<Arc<[u8]>>) = at.items.into_iter().map(|(h, k)| (h, k.item)).unzip();
        Self {
            entries,
            pages,
            definitions: definitions.into(),
            hashes: hashes.into(),
            passed: Arc::default(),
            wires: Wires::default(),
            bundles: Arc::default(),
            lost: at.lost.into(),
            partial: at.partial,
            check: at.check.into(),
            logged: Arc::default(),
        }
    }

    /// Give `d` the definition `item` of hash `hash`, number `n` of [Self::definitions]; false for another owner's track
    /// or run item, which passes: read once for every reader of the file, nothing of it is decoded.
    fn give(&self, (n, item, hash): (usize, &[u8], &ItemHash), d: &mut Described) -> Result<bool, StoreError> {
        if self.passed.get(n).and_then(Option::as_ref).is_some_and(|p| d.pass(p)) {
            return Ok(false);
        }
        match self.bundles.get(hash) {
            Some((name, bytes)) => d.take_bundle(name, bytes),
            None => d.take(item)?,
        }
        Ok(true)
    }
}

/// The chunk and record blocks a piece's index lists: its definitions as looked up by the index first, then each
/// block in file order. A block of state records is not read: each of its puts is taken from its entry
/// ([state_puts]), a block the index lists as lost is damage. A record block of data that doesn't read is damage: its
/// records are lost, and the live log of every track switched on before it ([LogReader::gap]). Each chunk block's entry goes to `chunk`. Returns the hashes of the
/// definitions taken or in force, for the next piece's [Taken::known]: another owner's pass and stay out, so a run's
/// reader keeps a few hashes, not the file's definitions of the index it was opened by.
pub(crate) fn index_piece<S: ByteSource + ?Sized>(
    src: &S,
    source: usize,
    info: &PieceInfo,
    found: &PieceFound,
    mut into: Taken<'_>,
    mut chunk: impl FnMut(&IndexEntry),
) -> Result<Arc<[ItemHash]>, StoreError>
where
    S::Error: core::fmt::Debug + Send + Sync + 'static,
{
    into.described.at_piece(piece_owner(info));
    into.described.take_wires(&found.wires);
    assert_eq!(found.hashes.len(), found.definitions.len(), "the index names each definition by its hash");
    let mut taken = Vec::new();
    for (n, (item, hash)) in found.definitions.iter().zip(found.hashes.iter()).enumerate() {
        if into.known.binary_search(hash).is_ok() {
            taken.push(*hash);
            continue;
        }
        if found.give((n, item, hash), into.described)? {
            taken.push(*hash);
        }
    }
    taken.sort_unstable();
    taken.dedup();
    into.puts.0.unknown |= found.partial;
    // a closed piece's chunks are in its index pages, taken after its records; else each comes in its place among them
    into.log.piece(!found.pages.pages.is_empty());
    let mut buf = Vec::new();
    let mut last_read = None;
    // blocks of state records holding a definition no piece before named are checked, other blocks are not read
    let mut bad = None;
    let mut bad_blocks = Vec::new();
    for e in &found.entries {
        if is_chunk(e.kind) {
            if !into.described.lists_chunks(e.number) {
                continue;
            }
            if e.kind == BlockKind::Events {
                into.log.chunk(e.number, e.first_item.get(), e.count);
            }
            chunk(e);
            continue;
        }
        // a block of state records has an entry per record: its puts are taken from them, the block left unread
        if matches!(e.kind, BlockKind::Records | BlockKind::KeyedPuts) && e.track_id == ww_tape::index::STATE_TRACK_ID {
            if last_read != Some(e.offset) {
                last_read = Some(e.offset);
                let offset = info.start + e.offset;
                let lost = found.lost.contains(&e.offset)
                    || (found.check.binary_search(&e.offset).is_ok() && !state_block_reads(src, offset, e.len, &mut buf)?);
                bad = lost.then_some(e.offset);
                if lost {
                    into.damage.push(Damage::new(source, offset, u64::from(e.len)));
                    bad_blocks.push(e.offset);
                }
            }
            let lost = bad == Some(e.offset);
            let described = &*into.described;
            into.puts.0.listed((into.puts.1, source, info.start), e, lost, |t| described.reads(t));
            continue;
        }
        if last_read != Some(e.offset) {
            last_read = Some(e.offset);
            into.log.block(e.offset);
            take_listed_records(src, (source, info.start), e, found.logged.get(&e.offset).map(|s| &**s), &mut buf, &mut into)?;
            seal_logged(src, (info, found), into.described, into.log)?;
        }
    }
    into.log.piece_end();
    take_paged_puts(src, (source, info), found, &bad_blocks, into)?;
    Ok(taken.into())
}

/// Let each track's log that holds more items than a reader keeps take the track's chunks written before the block the log
/// is at, by the piece's index pages: they hold most of the items. One still past the limit is dropped as damaged.
fn seal_logged<S: ByteSource + ?Sized>(
    src: &S,
    piece: (&PieceInfo, &PieceFound),
    described: &Described,
    log: &mut LogReader,
) -> Result<(), StoreError>
where
    S::Error: core::fmt::Debug + Send + Sync + 'static,
{
    for (track, base) in log.over() {
        seal_track(src, piece, (track, base), (described, log))?;
        log.drop_over(track);
    }
    Ok(())
}

/// The log of track `track` takes the track's chunks written before the block it is at, from item `base` on. A page that
/// doesn't read is told as damage once the piece's chunks are taken.
fn seal_track<S: ByteSource + ?Sized>(
    src: &S,
    (info, found): (&PieceInfo, &PieceFound),
    (track, base): (u32, u64),
    (described, log): (&Described, &mut LogReader),
) -> Result<(), StoreError>
where
    S::Error: core::fmt::Debug + Send + Sync + 'static,
{
    let Some(id) = described.tracks.get(&track).map(crate::describe::track_def_id) else {
        return Ok(());
    };
    let at = log.place();
    let mut pages: Vec<_> = (found.pages.pages.iter())
        .filter(|p| p.track_id.get() == id.0 && p.key.kind == BlockKind::Events && p.row.end_item.get() > base)
        .collect();
    pages.sort_by_key(|p| p.row.first_item.get());
    for page in pages {
        let entries = match shared_pages::read_entries(src, info, page, Marks::On) {
            Ok(entries) => entries,
            Err(ww_tape::ReadError::Source(e)) => return Err(source_err(e)),
            Err(_) => return Ok(()),
        };
        for e in entries.iter().filter(|e| e.kind == BlockKind::Events && e.number == track) {
            if e.offset > at {
                return Ok(());
            }
            log.chunk_at(e.number, (e.first_item.get(), e.count), e.offset);
        }
    }
    Ok(())
}

/// Take the records of the block that index entry `e` lists, of the piece at `start` of source `source`: by the steps
/// `logged` when the index read them and they do, the block unread; none for a block of another kind. One that doesn't read is damage, and so is a coded one, which no writer of this crate makes: its
/// records are lost, and the live log of every track loses its place.
fn take_listed_records<S: ByteSource + ?Sized>(
    src: &S,
    (source, start): (usize, u64),
    e: &IndexEntry,
    logged: Option<&[LogStep]>,
    buf: &mut Vec<u8>,
    into: &mut Taken<'_>,
) -> Result<(), StoreError>
where
    S::Error: core::fmt::Debug + Send + Sync + 'static,
{
    if logged.is_some_and(|steps| into.log.take_steps(into.described, steps)) {
        return Ok(());
    }
    let offset = start + e.offset;
    let block = match e.kind {
        BlockKind::Records => {
            buf.resize(e.len as usize, 0);
            src.read_at(offset, buf).map_err(source_err)?;
            Block::read(buf).ok()
        }
        BlockKind::CodedRecords => None,
        _ => return Ok(()),
    };
    let Some(block) = block else {
        into.damage.push(Damage::new(source, offset, u64::from(e.len)));
        into.log.gap();
        return Ok(());
    };
    take_records(into.described, (into.records, into.entries), into.log, &block)
}

/// Take the pages of the state tracks' puts `found` gives of piece `info` of source `source`: unread for a whole piece;
/// read now for one whose index lists a lost block, covers only part of it or has a bad block of definitions at the
/// offsets `bad`, each lost put listed and its block damage. A page that doesn't read is damage, and its puts not known.
fn take_paged_puts<S: ByteSource + ?Sized>(
    src: &S,
    (source, info): (usize, &PieceInfo),
    found: &PieceFound,
    bad: &[u64],
    #[expect(clippy::needless_pass_by_value, reason = "a bundle of borrows, reborrowed whole by each caller")] into: Taken<'_>,
) -> Result<(), StoreError>
where
    S::Error: core::fmt::Debug + Send + Sync + 'static,
{
    let described = &*into.described;
    let at = (into.puts.1, source, info.start);
    if !found.partial && found.lost.is_empty() && bad.is_empty() {
        into.puts.0.paged(at, &found.pages.puts, |t| described.reads(t));
        return Ok(());
    }
    let mut damaged: BTreeSet<u64> = bad.iter().copied().collect();
    for page in found.pages.puts.iter().filter(|p| described.reads(p.key.state_track)) {
        let entries = match shared_pages::read_entries(src, info, page, Marks::On) {
            Ok(entries) => {
                if !shared_pages::is_sound(src, info, page).map_err(source_err)? {
                    let mut passed = PassedOver { damage: &mut *into.damage, stretches: &mut *into.stretches };
                    let at = chunk_list::page_bytes_damage(source, info, page);
                    passed.note((source, info.start), [LostStretch { at, blocks: Some(0), is_structure: true }]);
                }
                entries
            }
            Err(ww_tape::ReadError::Source(e)) => return Err(source_err(e)),
            Err(_) => {
                into.damage.push(chunk_list::page_bytes_damage(source, info, page));
                into.puts.0.unknown = true;
                continue;
            }
        };
        for e in &entries {
            let lost = found.lost.contains(&e.offset) || damaged.contains(&e.offset);
            if found.lost.contains(&e.offset) && damaged.insert(e.offset) {
                into.damage.push(Damage::new(source, info.start + e.offset, u64::from(e.len)));
            }
            into.puts.0.listed(at, e, lost, |t| described.reads(t));
        }
    }
    Ok(())
}

/// Whether the block of state records of `len` bytes at `offset` of `src` reads and decodes.
fn state_block_reads<S: ByteSource + ?Sized>(src: &S, offset: u64, len: u32, buf: &mut Vec<u8>) -> Result<bool, StoreError>
where
    S::Error: core::fmt::Debug + Send + Sync + 'static,
{
    buf.resize(len as usize, 0);
    src.read_at(offset, buf).map_err(source_err)?;
    let Ok(block) = Block::read(buf) else { return Ok(false) };
    let mut decoded = Vec::new();
    Ok(block.decode(&mut decoded).is_ok_and(|b| b.records().all(|r| r.is_ok())))
}

impl LostStates {
    /// Whether a lost record of track `number` may be the item in force at `at` instead of one starting at `from`
    /// (None: no item): one starting in `from..=at` that `kept` (the track's records that read) holds no copy of.
    fn hides(&self, number: u32, from: Option<i64>, at: i64, kept: &[(i64, Vec<u8>)]) -> bool {
        if self.unknown {
            return true;
        }
        let Some(lost) = self.records.get(&number) else { return false };
        lost.iter().any(|(tick, hash)| {
            from.is_none_or(|f| f <= *tick) && *tick <= at && !kept.iter().any(|(t, item)| t == tick && ItemHash::of(item) == *hash)
        })
    }
}

/// The items of state events track `track` in order of start, then write order, each the track's state from its start
/// on; None for a track that is not one. A record put again (a copy, or at a new piece's start) is the item once. An
/// item is [suspect](EventItem::suspect) when a block of puts that didn't read may have ended its state early
/// ([StateAt::whole]).
pub(crate) fn state_items(described: &Described, records: &TrackRecords, lost: &LostStates, track: TrackId) -> Option<Vec<EventItem>> {
    let number = state_number(described, track)?;
    let records = records.get(&number).map_or(&[][..], Vec::as_slice);
    let order = state_order(records);
    Some((0..order.len()).map(|n| state_item(records, lost, number, &order, n)).collect())
}

/// The number of state events track `track`; None for a track that is not one.
fn state_number(described: &Described, track: TrackId) -> Option<u32> {
    let def = described.track_by_id(track)?;
    (matches!(def.kind, TrackKindOwned::Events(_)) && def.repeat.state().is_some()).then(|| def.number.get())
}

/// A state track's items as (start, place in `records`, its records in the order found), in order of start, then
/// write order: of items with one start the last written is the one in force. A record put again right after itself
/// (a copy, or at a new piece's start) is the item once.
pub(crate) fn state_order(records: &[(i64, Vec<u8>)]) -> Vec<(i64, usize)> {
    let mut order: Vec<(i64, usize)> = Vec::new();
    for (place, (tick, payload)) in records.iter().enumerate() {
        let again = order.last().and_then(|(_, p)| records.get(*p)).is_some_and(|(t, l)| t == tick && l == payload);
        if !again {
            order.push((*tick, place));
        }
    }
    // places ascend: sorted by start alone, the order found stays
    order.sort_by_key(|(start, _)| *start);
    order
}

/// Item `n` of `order` ([state_order]) of the state track numbered `number` with records `records`: the track's state
/// from its start until the next start, suspect where `lost` may hide a record in that time.
fn state_item(records: &[(i64, Vec<u8>)], lost: &LostStates, number: u32, order: &[(i64, usize)], n: usize) -> EventItem {
    let (start, place) = *order.get(n).expect("n names an item of the order");
    let next = order.partition_point(|(s, _)| *s <= start);
    let until = order.get(next).map_or(i64::MAX, |(s, _)| s - 1);
    let payload = records.get(place).expect("the order names places of the records").1.clone();
    EventItem {
        ordinal: n as u64,
        start,
        end: start,
        flags: 0,
        payload,
        suspect: lost.hides(number, Some(start), until, records),
    }
}

/// State items ([state_items]) as an open chunk, sorted by start, and the ordinals of those that are suspect: how a
/// reader takes a track no chunk holds.
pub(crate) fn state_part(items: Vec<EventItem>) -> (OpenChunk, Vec<u64>) {
    let mut open = OpenChunk::default();
    let mut suspect = Vec::new();
    for i in items {
        if i.suspect {
            suspect.push(i.ordinal);
        }
        open.insert((i.start, i.end, i.flags, &i.payload), &[]);
    }
    (open, suspect)
}

/// Records of every track by number, as (tick, item).
pub(crate) type TrackRecords = BTreeMap<u32, Vec<(i64, Vec<u8>)>>;

/// Whether record block `block` holds state records: puts (marked [FLAG_REPEAT](ww_tape::FLAG_REPEAT)), or
/// definitions on track 0 first.
pub(crate) fn is_state_block(block: &Block<'_>) -> bool {
    if block.is_repeat() {
        return true;
    }
    let mut buf = Vec::new();
    block
        .decode(&mut buf)
        .ok()
        .and_then(|b| b.records().next().and_then(Result::ok).map(|r| r.track == ww_tape::RecordTrack::Definitions))
        .unwrap_or(false)
}

/// Take a block of state records: the records of state tracks into `puts` as puts of the piece numbered `piece`, and
/// with `definitions` the definitions and typed items on track 0 into `d`, in file order.
pub(crate) fn take_state(
    d: &mut Described,
    (puts, piece): (&mut state_puts::StatePuts, usize),
    block: &Block<'_>,
    definitions: bool,
) -> Result<(), StoreError> {
    let mut buf = Vec::new();
    let block = block.decode(&mut buf).map_err(StoreError::Block)?;
    for r in block.records() {
        let r = r.map_err(StoreError::Block)?;
        if r.track == ww_tape::RecordTrack::Definitions {
            if definitions {
                d.take(r.item)?;
            }
        } else if let (Some(at), ww_tape::RecordTrack::Data(track)) = (r.at, r.track)
            && d.reads(track.get())
        {
            let keyed = d.tracks.get(&track.get()).is_some_and(|t| t.repeat.is_keyed());
            puts.held(track.get(), at.ticks, r.item, (piece, keyed));
        }
    }
    Ok(())
}

/// Take a record block's records of every track: the live log's (marks, and items of events tracks `d` describes)
/// into `log`, the others into `records`.
pub(crate) fn take_records(
    d: &Described,
    (records, entries): (&mut TrackRecords, &mut Vec<u32>),
    log: &mut LogReader,
    block: &Block<'_>,
) -> Result<(), StoreError> {
    let mut buf = Vec::new();
    let block = block.decode(&mut buf).map_err(StoreError::Block)?;
    for r in block.records() {
        let r = r.map_err(StoreError::Block)?;
        let (Some(at), ww_tape::RecordTrack::Data(track)) = (r.at, r.track) else {
            continue;
        };
        let track = track.get();
        if !d.reads(track) {
            continue;
        }
        if let Some(logged) = d.logged(track) {
            // the log reader names the mark track by the store's number for it, whatever the file numbers it
            let mark = logged == Logged::Marks;
            log.record(if mark { LIVE_LOG_TRACK } else { track }, at.ticks, r.item);
        } else {
            if d.is_entry_track(track) {
                entries.push(track);
            }
            records.entry(track).or_default().push((at.ticks, r.item.to_vec()));
        }
    }
    Ok(())
}

impl ChainReader<PieceBytes> {
    /// Read the pieces in `sources`, byte strings of one chain in any order.
    pub fn from_bytes(sources: Vec<Vec<u8>>, mode: ReadMode) -> Result<Self, StoreError> {
        Self::open(PieceBytes::from(sources), mode)
    }
}

/// Every chain of one run: its tracks in the project file (events tracks and slow series) and each stream file (a
/// high-rate series, an events track of its own).
///
/// The run's manifest names its chains and their tracks by id. A stream file the manifest names that is not there is
/// [missing](Self::missing). Damage in one chain stops only that chain's reads ([ChainReader::damage]); a stream file
/// that can't be opened is [failed](Self::failed). The chains share one bounded set of open files.
pub struct RunReader {
    /// The run's tracks in the project file.
    pub events: ChainReader<ProjectPieces>,
    /// Each stream file, by the id of its track.
    pub streams: BTreeMap<TrackId, ChainReader<ProjectPieces>>,
    /// The run's chains and their tracks, the union of every chain's manifest.
    pub manifest: BTreeMap<ChainRef, BTreeSet<TrackId>>,
    /// Stream files the manifest names that are not there.
    pub missing: Vec<ChainRef>,
    /// Chains that could not be read, with why.
    pub failed: Vec<(ChainRef, StoreError)>,
    /// Tracks pruned ([Store::prune_track](crate::Store::prune_track)): their chain in [Self::streams] is their head.
    pub pruned: BTreeSet<TrackId>,
    /// Memory-only tracks ([SeriesChain::Memory](crate::SeriesChain::Memory)): their chain in [Self::streams] is the
    /// one the project holds in memory, which no file has.
    pub memory: BTreeSet<TrackId>,
    /// Stream files as long as the run's close states them ([Described::stated_end]).
    pub(crate) as_stated: BTreeSet<TrackId>,
    /// Stream files of a closed run that were not whole when they were opened, or not there.
    pub(crate) short: BTreeMap<TrackId, ShortFile>,
    /// Stream files there and not opened: the project file defines their tracks ([OpenStreams::Untold]).
    pub(crate) unopened: BTreeSet<TrackId>,
    /// What the project file says of the tracks of [Self::unopened].
    pub(crate) beside: Option<Box<Described>>,
    /// The project file's numbers of the run's stream tracks, those that have one.
    pub(crate) numbers: crate::parts::StreamNumbers,
    /// The open changes of its banks of digital signals, from the writer in this process, and their chunks read so far
    pub(crate) banks: crate::bank::Banks,
}

/// Which stream files of a run an open reads.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum OpenStreams {
    /// Every one.
    All,
    /// Those whose track the project file does not tell whole: defined there with its clock and its type, in a file as long
    /// as the run's close states. The others are left unopened.
    Untold,
    /// Those of [Self::Untold] and this track's.
    With(TrackId),
}

/// How often a track's folder is listed again in one open, as pieces went from it meanwhile. Later ones read as unread.
const FOLDER_LISTED_AGAIN_MAX: u32 = 4;

/// Where a run's stream files are opened from, and what their readers keep.
pub(crate) struct StreamFiles<'a> {
    /// The project file, or the folder of its piece files.
    pub path: &'a std::path::Path,
    pub mode: ReadMode,
    pub open: &'a Arc<OpenFiles>,
    pub cache: &'a Arc<ChunkCache>,
    pub verdicts: &'a Arc<VerdictTable>,
    /// Whether this process writes the project file.
    pub growing: bool,
    /// Whether nobody writes the run: its stream files grow no more, and each is read whole or not at all.
    pub is_closed: bool,
    /// The pieces of its tracks' folders that this process has in memory.
    pub held: BTreeMap<TrackId, HeldPieces>,
}

impl StreamFiles<'_> {
    /// The chain of track `track` of run `run` at `place`, its newest file `newest`.
    fn chain(
        &self,
        run: RunId,
        track: TrackId,
        (place, newest): (&StreamPlace, &std::path::Path),
    ) -> Result<ChainReader<ProjectPieces>, StoreError> {
        if self.is_closed {
            let grown = self.open.through().bring_grown(newest);
            grown.map_err(crate::error::io("looking for the newest bytes of", newest))?;
        }
        for left in (0..=FOLDER_LISTED_AGAIN_MAX).rev() {
            let held = self.held.get(&track).cloned().unwrap_or_default();
            let pieces = place.pieces(self.open, held)?;
            let name = place.path().file_name().unwrap_or_default();
            let generation = if let ProjectPieces::Track(folder) = &pieces {
                let look = |(seq, path): (u64, &std::path::PathBuf)| Some((seq, self.open.look(path, self.growing && path == newest)?));
                self.verdicts
                    .generation_of_folder(run, name, folder.seqs().zip(folder.paths()).filter_map(look).collect())
            } else {
                self.verdicts.generation(run, name, self.open.look(newest, self.growing).into_iter().collect())
            };
            let chain = ChainReader::open_indexed(pieces, self.mode, TrackOwner::Of(run.to_tape()), &[None])?;
            // a keep rule let go of a piece after the folder was listed
            let went = |(_, why): &(usize, StoreError)| matches!(why, StoreError::NoLongerHeld { .. });
            if left == 0 || !chain.unread().iter().any(went) {
                return Ok(chain
                    .with_verdicts(Arc::clone(self.verdicts), run, generation)
                    .with_cache(self.cache, (run, track.0)));
            }
        }
        unreachable!("the last look at the folder returns")
    }
}

/// A stream file as long as the project file states, which holds no such track: another file lies in its place.
#[derive(Debug)]
struct OtherFile {
    path: std::path::PathBuf,
}

impl core::fmt::Display for OtherFile {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        write!(
            f,
            "{} is another file than the one the project file names: it does not hold the track",
            self.path.display()
        )
    }
}

impl std::error::Error for OtherFile {}

/// Whether `told`, the definitions the project file holds of a run's stream tracks, tells all that `d`, the run's own, needs
/// of `track`: its definition, its clock and the bundle of its type.
fn tells_whole(d: &Described, told: &Described, track: TrackId) -> bool {
    let Some(def) = told.track_by_id(track) else { return false };
    let has = |hash: &Vec<u8>| hash.is_empty() || d.bundles.contains_key(hash);
    let has_types = match &def.items {
        ww_tape::ItemsOwned::WireWeaver { bundle, item, .. } => has(bundle) && item.as_ref().is_none_or(|ty| has(&ty.bundle)),
        ww_tape::ItemsOwned::ShrinkWrap(ty) => has(&ty.bundle),
        _ => true,
    };
    has_types && told.clocks.contains_key(&def.clock.get()) && d.track_by_id(track).is_none()
}

/// Whether the stream file of a closed run that gave `opened` lacks its end: it is shorter than `stated`, what the run's
/// close states, or where that states nothing its last piece is not closed. One that did not open was listed `len` long.
fn is_short(opened: &Result<ChainReader<ProjectPieces>, StoreError>, (len, stated): (Option<u64>, Option<u64>)) -> bool {
    match (opened, stated) {
        (Ok(stream), Some(stated)) => stream.lens.last().is_none_or(|(_, len)| *len < stated),
        (Ok(stream), None) => stream.end() == ChainEnd::Unclosed,
        (Err(_), stated) => stated.is_none_or(|stated| len.is_some_and(|len| len < stated)),
    }
}

impl RunReader {
    /// Whether the store the reader is of marks its operations.
    pub(crate) fn marks(&self) -> Marks {
        self.events.marks()
    }

    /// Read run `run` of the project file at `path`, at most [OPEN_FILES_MAX](crate::OPEN_FILES_MAX) files open at
    /// once. A [ReadMode::Prefix] reader keeps its chunks' verdicts in the project's table, which its stores share; a
    /// [ReadMode::Salvage] reader, which takes its entries from the blocks, in a table of its own.
    pub fn open(path: &std::path::Path, run: RunId, mode: ReadMode) -> Result<Self, StoreError> {
        Self::open_in(&FileSystem::shared(), path, run, mode)
    }

    /// [Self::open] of the project file at `path` of `files`.
    pub(crate) fn open_in(files: &Arc<dyn StoreFiles>, path: &std::path::Path, run: RunId, mode: ReadMode) -> Result<Self, StoreError> {
        let verdicts = match mode {
            ReadMode::Prefix => VerdictTable::of_project_in(files, path, Marks::On),
            ReadMode::Salvage => VerdictTable::new(),
        };
        let open = crate::sources::open_files_over(files);
        // the process's cache reads the file system
        let cache = if files.is_file_system() {
            ChunkCache::process()
        } else {
            ChunkCache::new(crate::live::CHUNK_CACHE_BYTES_DEFAULT, Arc::clone(&open))
        };
        Self::open_project(path, run, mode, (&open, &cache), &verdicts, false)
    }

    /// Read run `run` of the project file at `path`, or of the project kept in the folder at `path` as its piece
    /// files are now (the oldest perhaps trimmed: read as cut there): its tracks in the file, read by owner, and each
    /// of its tracks in a stream file of its own, their chunks' verdicts kept in `verdicts`, their files opened through `open`. A
    /// stream file the run's manifest names that is not there is [missing](Self::missing); one that can't be read is
    /// [failed](Self::failed). `growing` says this process writes the project file: a reader of its grown bytes
    /// keeps the verdicts of what it read before, where a file of another length or change time is read anew.
    pub fn open_project(
        path: &std::path::Path,
        run: RunId,
        mode: ReadMode,
        (open, cache): (&Arc<OpenFiles>, &Arc<ChunkCache>),
        verdicts: &Arc<VerdictTable>,
        growing: bool,
    ) -> Result<Self, StoreError> {
        let files = StreamFiles {
            path,
            mode,
            open,
            cache,
            verdicts,
            growing,
            is_closed: false,
            held: BTreeMap::new(),
        };
        Self::open_project_streams(&files, run, OpenStreams::All)
    }

    /// [Self::open_project] of the project file `files` names, its stream files opened as `which` says.
    pub(crate) fn open_project_streams(files: &StreamFiles<'_>, run: RunId, which: OpenStreams) -> Result<Self, StoreError> {
        let &StreamFiles { path, mode, open, cache, verdicts, growing, .. } = files;
        let mut told_by = None;
        let mut numbers = crate::parts::StreamNumbers::new();
        let events = if open.through().is_dir(path) {
            // a folder of piece files, the first ones perhaps trimmed: a reader of the run reads it as cut there
            let place = ChainPlace { run, chain: crate::write::EVENTS_CHAIN, files: verdicts.id() };
            let pieces = crate::sources::FolderChain::new(path.to_path_buf(), Arc::clone(open), Some(place))?;
            let ids = pieces.paths().iter().filter_map(|p| open.look(p, growing)).collect();
            let generation = verdicts.generation(run, path.file_name().unwrap_or_default(), ids);
            let pieces = ProjectPieces::Folder(pieces);
            // each piece file's index, read once for the readers of all the runs
            let indexes = match mode {
                ReadMode::Prefix => project_index::indexes_of(&pieces, growing),
                ReadMode::Salvage => Vec::new(),
            };
            for index in indexes.iter().flatten() {
                numbers.extend(index.stream_numbers(run));
            }
            ChainReader::open_indexed(pieces, mode, TrackOwner::Of(run.to_tape()), &indexes)?
                .with_verdicts(Arc::clone(verdicts), run, generation)
                .with_cache(cache, (run, crate::write::EVENTS_CHAIN))
        } else {
            // another file put in its place meanwhile is opened anew
            open.look(path, growing);
            // the project file pinned, its verdicts of the file held: a compact renames a new one over it
            let files = PieceFiles::pinned(path.to_path_buf(), Arc::clone(open))?;
            let id = files.pinned_id(growing);
            // the project file's index, read once for the readers of all its runs
            told_by = match (&id, mode) {
                (Some(id), ReadMode::Prefix) => Some(project_index::kept(id, growing, || files.open(0))?),
                _ => None,
            };
            numbers.extend(told_by.iter().flat_map(|index| index.stream_numbers(run)));
            let name = path.file_name().unwrap_or_default();
            let generation = verdicts.generation(run, name, id.into_iter().collect());
            ChainReader::open_indexed(ProjectPieces::File(files), mode, TrackOwner::Of(run.to_tape()), &[told_by.clone()])?
                .with_verdicts(Arc::clone(verdicts), run, generation)
                .with_cache(cache, (run, crate::write::EVENTS_CHAIN))
        };
        let mut manifest: BTreeMap<ChainRef, BTreeSet<TrackId>> = BTreeMap::new();
        for (c, tracks) in &events.described().manifest {
            manifest.entry(*c).or_default().extend(tracks.iter().copied());
        }
        let beside = match (which, told_by) {
            (OpenStreams::Untold | OpenStreams::With(_), Some(index)) if events.described().run.is_some() => index.beside(run),
            _ => None,
        };
        let chains: Vec<ChainRef> = manifest.keys().copied().collect();
        let mut reader = Self {
            events,
            streams: BTreeMap::new(),
            manifest,
            missing: Vec::new(),
            failed: Vec::new(),
            pruned: BTreeSet::new(),
            memory: BTreeSet::new(),
            as_stated: BTreeSet::new(),
            short: BTreeMap::new(),
            unopened: BTreeSet::new(),
            beside: beside.map(Box::new),
            numbers,
            banks: crate::bank::Banks::default(),
        };
        reader.open_streams(files, which, chains.into_iter())?;
        Ok(reader)
    }

    /// Opens the stream files of `chains`, of the run's manifest, as `which` says.
    fn open_streams(
        &mut self,
        files: &StreamFiles<'_>,
        which: OpenStreams,
        chains: impl Iterator<Item = ChainRef>,
    ) -> Result<(), StoreError> {
        use crate::stream_place::{Newest, find_stream};
        let run = self.events.run;
        let folder = crate::layout::files_dir(files.path);
        let mut away = None;
        // left where its length is the one stated and the project file tells the rest of it
        let is_left = |d: &Described, id: TrackId| {
            let is_untold = match which {
                OpenStreams::All => false,
                OpenStreams::Untold => true,
                OpenStreams::With(track) => track != id,
            };
            is_untold && self.beside.as_ref().is_some_and(|told| tells_whole(d, told, id))
        };
        let chains: Vec<ChainRef> = chains.collect();
        let through = &**files.open.through();
        let places = chains.iter().filter_map(|c| match c {
            ChainRef::Stream(id) => Some((*c, *id, find_stream(through, &folder, run, *id))),
            _ => None,
        });
        let places: Vec<_> = places.collect();
        let to_open = places.iter().filter(|(_, id, _)| !is_left(self.events.described(), *id));
        let to_open = to_open.filter_map(|(_, _, place)| place.as_ref().ok()?.files(through).ok());
        let _asked = files.open.ask_ends(to_open.flatten());
        for (c, id, place) in places {
            self.short.remove(&id);
            let place = match place {
                Ok(place) => place,
                Err(e) => {
                    self.failed.push((c, e));
                    continue;
                }
            };
            // before the open: a file listed longer while it is opened has changed since
            let Newest { path: file, stat: listed } = place.newest(through);
            let len = match &listed {
                Ok(s) => (s.kind == crate::files::FileKind::File).then_some(s.len),
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                    self.as_stated.remove(&id);
                    if files.is_closed {
                        self.short.insert(id, ShortFile { path: file, listed: None });
                    }
                    self.missing.push(c);
                    continue;
                }
                Err(_) => None,
            };
            let d = self.events.described();
            let stated = d.stated_end(id, c).and_then(|end| end.files.last()).map(|f| f.bytes);
            if stated.is_some() && stated == len {
                self.as_stated.insert(id);
                if is_left(d, id) {
                    self.unopened.insert(id);
                    continue;
                }
            } else {
                self.as_stated.remove(&id);
            }
            let opened = files.chain(run, id, (&place, &file));
            if files.is_closed
                && let Ok(listed) = listed
                && is_short(&opened, (len, stated))
            {
                self.short.insert(id, ShortFile { path: file.clone(), listed: Some(listed.into()) });
            }
            match opened {
                // the listing takes a file of the same length for the one that was closed: its definitions tell
                Ok(r) if self.as_stated.contains(&id) && r.damage().is_empty() && r.described().track_by_id(id).is_none() => {
                    self.failed.push((c, StoreError::Read(Box::new(OtherFile { path: file }))));
                }
                Ok(r) => {
                    self.streams.insert(id, r);
                }
                // the other files are opened first, which asks for what they lack too
                Err(e) if e.is_away() => away = away.or(Some(e)),
                Err(e) => self.failed.push((c, e)),
            }
        }
        if let Some(e) = away {
            return Err(e);
        }
        if self.unopened.is_empty() {
            self.beside = None;
        }
        Ok(())
    }

    /// Read run `run` of a memory project whose pieces are `tapes`: every track of it is in the project's pieces, a
    /// memory project keeping no stream files. Pieces its bound dropped read as a head cut of the
    /// chain. Its chunks' verdicts are kept in `verdicts`, its chunks in `cache`.
    pub(crate) fn open_memory(
        tapes: crate::sink::MemTapes,
        run: RunId,
        mode: ReadMode,
        (open, cache): (&Arc<crate::sources::OpenFiles>, &Arc<ChunkCache>),
        verdicts: &Arc<VerdictTable>,
    ) -> Result<Self, StoreError> {
        let generation = tapes.generation();
        let place = ChainPlace { run, chain: crate::write::EVENTS_CHAIN, files: verdicts.id() };
        let pieces = ProjectPieces::Memory(crate::sources::MemoryChain::new(tapes, place, Arc::clone(open))?);
        let events = ChainReader::open_as(pieces, mode, TrackOwner::Of(run.to_tape()))?
            .with_verdicts(Arc::clone(verdicts), run, generation)
            .with_cache(cache, (run, crate::write::EVENTS_CHAIN));
        let mut manifest: BTreeMap<ChainRef, BTreeSet<TrackId>> = BTreeMap::new();
        for (c, tracks) in &events.described().manifest {
            manifest.entry(*c).or_default().extend(tracks.iter().copied());
        }
        // a memory project writes no stream file: a manifest naming one names what is not there
        let missing = manifest.keys().filter(|c| matches!(c, ChainRef::Stream(_))).copied().collect();
        Ok(Self {
            events,
            streams: BTreeMap::new(),
            manifest,
            missing,
            failed: Vec::new(),
            pruned: BTreeSet::new(),
            memory: BTreeSet::new(),
            as_stated: BTreeSet::new(),
            short: BTreeMap::new(),
            unopened: BTreeSet::new(),
            beside: None,
            numbers: crate::parts::StreamNumbers::new(),
            banks: crate::bank::Banks::default(),
        })
    }

    /// Read each track of `heads` from its head in the project file, as its prune entry names it, in place of its
    /// stream file (CORE-133): one whose file is still there too (a prune whose open has not removed it yet), so a
    /// pruned track reads the same before and after. A head that doesn't read is a [failed](Self::failed) chain.
    pub fn with_heads(mut self, heads: &BTreeMap<TrackId, eventfull_core::HeadRef>) -> Self {
        let run = self.events.run;
        for (&track, &head) in heads {
            let chain = ChainRef::Stream(track);
            self.missing.retain(|c| *c != chain);
            self.failed.retain(|(c, _)| *c != chain);
            self.streams.remove(&track);
            self.unopened.remove(&track);
            self.as_stated.remove(&track);
            self.short.remove(&track);
            let name = std::ffi::OsString::from(format!("head {:016x}", track.0));
            let generation = self.events.verdicts.generation(run, &name, Vec::new());
            let opened = crate::head::read(&self.events.sources, run, track, head).and_then(|image| {
                ChainReader::open_as(ProjectPieces::Head(Arc::new(image)), ReadMode::Prefix, TrackOwner::Of(run.to_tape()))
            });
            match opened {
                Ok(r) => {
                    self.streams
                        .insert(track, r.with_verdicts(Arc::clone(&self.events.verdicts), run, generation).into_pruned());
                    self.pruned.insert(track);
                }
                Err(e) => self.failed.push((chain, e)),
            }
        }
        self
    }

    /// Read each memory-only track of `chains` from the pieces the project holds of it, as a stream file
    /// ([SeriesChain::Memory](crate::SeriesChain::Memory)): pieces its bound dropped read as a head cut of the chain,
    /// its chunks kept in `cache`. One that doesn't read is a [failed](Self::failed) chain.
    pub(crate) fn with_memory(mut self, chains: Vec<(TrackId, ww_tape::sink::MemPieces)>, cache: &Arc<ChunkCache>) -> Self {
        let run = self.events.run;
        for (track, tapes) in chains {
            let chain = ChainRef::Stream(track);
            let name = std::ffi::OsString::from(format!("memory {:016x}", track.0));
            let generation = self.events.verdicts.generation(run, &name, Vec::new());
            let place = crate::sources::ChainPlace { run, chain: track.0, files: self.events.verdicts.id() };
            let tapes = crate::sink::MemTapes::new(tapes, self.marks());
            let opened = crate::sources::MemoryChain::new(
                tapes,
                place,
                OpenFiles::marking(crate::files::FileSystem::shared(), crate::sources::OPEN_FILES_MAX, self.marks()),
            )
            .and_then(|m| ChainReader::open_as(ProjectPieces::Memory(m), ReadMode::Prefix, TrackOwner::Of(run.to_tape())));
            match opened {
                Ok(r) => {
                    let r = r
                        .with_verdicts(Arc::clone(&self.events.verdicts), run, generation)
                        .with_cache(cache, (run, track.0));
                    self.streams.insert(track, r);
                    self.unopened.remove(&track);
                    self.short.remove(&track);
                    self.manifest.entry(chain).or_default().insert(track);
                    self.memory.insert(track);
                }
                Err(e) => self.failed.push((chain, e)),
            }
        }
        self
    }

    /// The chain holding track `track`: its stream file, else the shared one.
    pub fn chain_of(&self, track: TrackId) -> &ChainReader<ProjectPieces> {
        self.streams.get(&track).unwrap_or(&self.events)
    }

    /// The digest of track `track`'s content ([ChainReader::track_digest]): equal for two runs whose track holds the
    /// same items in the same chunks, however their pieces were cut; any item that differs changes it. Each chunk of
    /// the track is read once and hashed, its writer's stated hash not trusted.
    pub fn track_digest(&self, track: TrackId) -> Result<TrackHash, StoreError> {
        self.chain_of(track).track_digest(track)
    }

    /// Keep at most `bytes` bytes of index pages in each chain's page cache
    /// ([ChainReader::set_index_pages_bytes_max]).
    pub fn set_index_pages_bytes_max(&mut self, bytes: usize) {
        self.events.set_index_pages_bytes_max(bytes);
        for chain in self.streams.values_mut() {
            chain.set_index_pages_bytes_max(bytes);
        }
    }

    /// Take the gaps of the run's state tracks from its state in the project, in place of those given before: they are
    /// entries of the project, not items of the run. A state read at a tick in one says so
    /// ([StateAt::unknown_since]). A store gives them to each run it opens and refreshes
    /// ([Store::read_run](crate::Store::read_run), [Store::refresh_held](crate::Store::refresh_held)); a reader made
    /// from a path knows none until given them. So are the stretches that keep rules let go of in files, which else read as lost
    /// (CORE-277).
    pub fn set_gaps(&mut self, state: &eventfull_core::RunState) {
        let mut gaps: BTreeMap<TrackId, StateGaps> = BTreeMap::new();
        let described = &self.events.described;
        for (track, closed) in state.gaps.iter().filter(|(t, _)| state_number(described, **t).is_some()) {
            gaps.entry(*track).or_default().closed.clone_from(closed);
        }
        for (track, from) in &state.open_gaps {
            gaps.entry(*track).or_default().open = Some(*from);
        }
        self.events.state_gaps = gaps;
        self.set_rule_holes(state);
    }

    /// Give each series and grid track of `open` its open frames, in the chain that holds the track
    /// ([ChainReader::set_open_series]).
    pub fn set_open_series(&mut self, open: BTreeMap<TrackId, OpenSeries>) -> Result<(), StoreError> {
        for (track, o) in open {
            let chain = match self.streams.get_mut(&track) {
                Some(c) => c,
                None => &mut self.events,
            };
            chain.set_open_series(track, o)?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A tape the reader refuses for a newer ww_tape line is the store's refusal by that line; another crate's is not.
    #[test]
    fn a_tape_of_a_newer_line_reads_as_a_refusal_by_its_line() {
        let newer = ww_tape::WireVersion::new(ww_tape::WIRE.line.0 + 1, 0);
        let error = |krate: &str| ww_tape::WireLineError {
            krate: krate.to_owned(),
            version: String::new(),
            path: "Describe".to_owned(),
            wire: Some(newer),
            read: Some(ww_tape::WIRE),
        };
        let e = read_err::<std::io::Error>(ww_tape::ReadError::WireLine { piece: 0, error: Box::new(error("ww_tape")) });
        let want = Refused::WireLine { krate: "ww_tape", file: Some(newer), reads: ww_tape::WIRE };
        assert!(matches!(&e, StoreError::Refused(r) if *r == want), "{e}");
        let other = read_err::<std::io::Error>(ww_tape::ReadError::WireLine { piece: 0, error: Box::new(error("other")) });
        assert!(matches!(other, StoreError::Read(_)), "{other}");
    }
}
