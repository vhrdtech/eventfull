//! Reading a run back: its chains of tape pieces, a directory of every track's chunks, its items.
//!
//! A [ChainReader] takes the piece sources of one chain ([PieceSources]: files, bytes) and finds their pieces with
//! ww_tape's [TapeReader]: a finished piece by its tail, an unfinished one from its newest checkpoint or a scan, so a
//! file cut anywhere reads up to its last good block. [check_chain](ww_tape::piece::check_chain) orders the pieces and
//! says whether the chain is whole, cut at its head (the first pieces deleted) or open. A source is open only while
//! it is read, so a chain of thousands of pieces holds a bounded number of files open ([OpenFiles]).
//!
//! [ReadMode::Prefix], the default, trusts each piece's index and reads up to the first bad block. A piece's
//! definitions and typed items are looked up by the index's state entries ([TapeReader::definitions_at]), each
//! slot's newest record that reads, so a bad block of definitions costs the copy behind it; a bad record block of
//! data ends its piece ([ChainReader::damage]), a bad chunk ends a read of items or samples, which returns what came
//! before it and says where it stopped ([ItemsRead::stopped]). Damage never fails the open.
//! [ReadMode::Salvage] walks every byte instead ([Recovery::Resync]): it reads on after damage, takes chunk blocks
//! whose payload is damaged but whose head is good, and marks the items that may be wrong ([EventItem::suspect],
//! [SampleRun::suspect]).
//!
//! A series track's samples are timed by the grids their chunk heads carry ([ChainReader::series_timeline]), and read as runs of consecutive samples ([ChainReader::samples]), or zoomed out as their stored summary nodes
//! ([ChainReader::series_summaries]). A [RunReader] opens every chain of a run.

use std::collections::{BTreeMap, BTreeSet};
use std::io::Read;
use std::ops::Range;
use std::sync::{Arc, Mutex};

use eventfull_core::{ChainRef, TrackId};
use eventfull_time::{Tick, TickSpan};
use ww_tape::index::IndexEntry;
use ww_tape::payloads::Payloads;
use ww_tape::piece::ChainReport;
use ww_tape::times::EventTimes;
use ww_tape::{
    Block, BlockKind, ByteSource, CHUNK_HEAD_PREFIX, ChunkHead, ColumnKind, FileBlocks, FileError, FinishState, ItemHash, PieceInfo,
    Recovery, Sample, SampleShape, Samples, SeriesTimeline, Slot, TapeReader, TrackKindOwned,
};

use crate::describe::Described;
use crate::error::{CodecError, Refused, StoreError};
use crate::layout::RunDir;
use crate::live::OpenChunk;
use crate::livelog::{LIVE_LOG_TRACK, LogReader};

mod event_tree;
mod events;
mod segments;
mod series_summaries;
use crate::sources::{OpenFiles, PieceBytes, PieceFiles, PieceSources, default_open_files};
pub use event_tree::{TreeNode, TreeRead, tree_node_items};
pub(crate) use events::{Entry, Fetch, Fetched, OpenItems};
pub use events::{EventReads, EventSummary, ItemTimes, PARSED_BYTES_DEFAULT, TimesBatch, TimesIter};
pub use segments::{Segment, Segments};
pub use series_summaries::{SummaryNode, SummaryRead};

/// How a reader takes damage.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum ReadMode {
    /// Each piece up to its first bad block, by its index.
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
}

impl ChunkRef {
    fn end_item(&self) -> u64 {
        self.first_item.saturating_add(self.count)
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

/// Bytes a reader passed over, or a block where a [ReadMode::Prefix] read stopped.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Damage {
    pub source: usize,
    pub offset: u64,
    /// Bytes passed over; for a salvaged chunk or a bad block its length.
    pub len: u64,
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
}

/// The pieces of one chain, see the [module docs](self).
pub struct ChainReader<P: PieceSources> {
    sources: P,
    mode: ReadMode,
    /// What ww_tape found in each source; empty for one that didn't open
    infos: Vec<Vec<PieceInfo>>,
    /// Length of each source when it was opened
    lens: Vec<u64>,
    /// The pieces holding data, in chain order
    pieces: Vec<PieceAt>,
    report: ChainReport,
    described: Described,
    /// Chunks of every track by identity id, by first item
    chunks: BTreeMap<u64, Vec<ChunkRef>>,
    /// Summary blocks by (track id, level), by first item: read by [series_summaries] and [event_tree]
    summaries: BTreeMap<(u64, u8), Vec<ChunkRef>>,
    /// Records of every track by number, as (tick, item), in the order found: record blocks of data, and the puts of
    /// state tracks (an item once per piece and copy)
    records: BTreeMap<u32, Vec<(i64, Vec<u8>)>>,
    /// Items of the live log not in a chunk
    log: LogReader,
    damage: Vec<Damage>,
    /// State records the chain lost: where a [Self::state_at] may miss the item in force
    lost_states: LostStates,
    /// Sources that didn't open or hold no tape ww_tape reads, with why
    unread: Vec<(usize, StoreError)>,
    /// Each series track's timeline, built from its chunk heads once per reader: the chain doesn't change after open
    timelines: Mutex<BTreeMap<TrackId, Arc<SeriesRead>>>,
}

/// A series track's timeline as a reader built it, see [ChainReader::series_timeline].
#[derive(Debug)]
struct SeriesRead {
    timeline: SeriesTimeline,
    /// The chunks whose head doesn't read or that the timeline refused, in order found
    damage: Vec<Damage>,
    /// The same chunks by (source, offset)
    refused: BTreeSet<(usize, u64)>,
}

/// State records a read didn't get, for [ChainReader::state_at].
#[derive(Debug, Default)]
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
    /// The item in force; None when no item starts at or before the tick.
    pub item: Option<EventItem>,
    /// Whether no lost record can be the one in force: false when a block of puts that didn't read held a record of
    /// the track between the item's start and the tick, or the chain has state records not known at all.
    pub whole: bool,
}

/// A failure of the byte source, for an [std::io::Read] over it.
#[derive(Debug)]
struct SourceFailure<E>(E);

impl<E: core::fmt::Debug> core::fmt::Display for SourceFailure<E> {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        write!(f, "byte source: {:?}", self.0)
    }
}

impl<E: core::fmt::Debug> std::error::Error for SourceFailure<E> {}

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

pub(crate) fn read_err<E: core::fmt::Debug + Send + Sync + 'static>(e: ww_tape::ReadError<E>) -> StoreError {
    StoreError::Read(Box::new(e))
}

fn source_err<E: core::fmt::Debug + Send + Sync + 'static>(e: E) -> StoreError {
    StoreError::Read(Box::new(SourceFailure(e)))
}

/// What pass one found of a piece in [ReadMode::Prefix]: its index entries and the definitions in force at its end.
pub(crate) struct PieceFound {
    entries: Vec<IndexEntry>,
    /// Each definition slot's newest record that reads, as ww_tape looks them up by the index ([TapeReader::definitions_at]):
    /// its items, in slot order (tracks, clocks, maps, then bundles and typed items)
    definitions: Vec<Vec<u8>>,
    /// Blocks of definitions that didn't read, offsets in the piece: an older record of their slots was taken
    lost: Vec<u64>,
    /// Whether the index leaves part of the piece uncovered, or ran out of its read budget: state records may lie there
    partial: bool,
}

/// What pass one found of a source: its pieces, its length, and in [ReadMode::Prefix] what each piece holds (None
/// where its index doesn't read).
pub(crate) type SourceFound = (Vec<PieceInfo>, u64, Vec<Option<PieceFound>>);

impl<P: PieceSources> ChainReader<P> {
    /// Read the pieces of `sources`, the files of one chain in any order. Damage never fails it: a source that
    /// doesn't open is [unread](Self::unread), and a bad block stops its piece there ([Self::damage]).
    pub fn open(sources: P, mode: ReadMode) -> Result<Self, StoreError> {
        let mut r = ChainReader {
            sources,
            mode,
            infos: Vec::new(),
            lens: Vec::new(),
            pieces: Vec::new(),
            report: ww_tape::piece::check_chain(&[]),
            described: Described::default(),
            chunks: BTreeMap::new(),
            summaries: BTreeMap::new(),
            records: BTreeMap::new(),
            log: LogReader::default(),
            damage: Vec::new(),
            lost_states: LostStates::default(),
            unread: Vec::new(),
            timelines: Mutex::default(),
        };
        // pass one, in source order: the pieces of every source, each source open only while it is read
        let mut entries = Vec::new();
        for i in 0..r.sources.count() {
            let (infos, len, found) = match r.find(i) {
                Ok(f) => f,
                Err(e) => {
                    r.unread.push((i, e));
                    (Vec::new(), 0, Vec::new())
                }
            };
            r.infos.push(infos);
            r.lens.push(len);
            entries.push(found);
        }
        // a piece of another format is never read in part: its run's definitions are not where this build looks
        if let Some(version) = r.infos.iter().flatten().find_map(|p| p.version) {
            return Err(StoreError::Refused(Refused::OtherFormat { version }));
        }
        let mut all: Vec<PieceAt> = Vec::new();
        let mut summaries = Vec::new();
        let mut headless = Vec::new();
        for (source, infos) in r.infos.iter().enumerate() {
            for (piece, p) in infos.iter().enumerate() {
                match p.summary() {
                    Some(s) => {
                        summaries.push(s);
                        all.push(PieceAt { source, piece });
                    }
                    None => headless.push(PieceAt { source, piece }),
                }
            }
        }
        r.report = ww_tape::piece::check_chain(&summaries);
        r.pieces = r.report.order.iter().filter_map(|&i| all.get(i).copied()).collect();
        if mode == ReadMode::Salvage {
            // a piece whose head is lost still holds self-locating chunks
            r.pieces.extend(headless);
        }
        // pass two, in chain order: definitions and records, so the newest of each wins
        match mode {
            ReadMode::Prefix => r.index_by_entries(entries)?,
            ReadMode::Salvage => r.index_by_walk()?,
        }
        for list in r.chunks.values_mut() {
            list.sort_by_key(|c| c.first_item);
            // the same chunk found twice (a concatenated copy, a salvaged headless piece): the first one stays
            list.dedup_by_key(|c| c.first_item);
        }
        r.summaries.values_mut().for_each(series_summaries::keep_fullest);
        Ok(r)
    }

    /// The pieces ww_tape finds in source `i`, its length, and in [ReadMode::Prefix] each piece's index entries.
    fn find(&mut self, i: usize) -> Result<SourceFound, StoreError> {
        let src = self.sources.open(i)?;
        find_pieces(&*src, i, self.mode == ReadMode::Prefix, &mut self.damage)
    }

    /// The chunk and record blocks each piece's index lists, see [index_piece].
    fn index_by_entries(&mut self, mut entries: Vec<Vec<Option<PieceFound>>>) -> Result<(), StoreError> {
        for (i, at) in self.pieces.iter().enumerate() {
            let Some(found) = entries.get_mut(at.source).and_then(|e| e.get_mut(at.piece)).and_then(Option::take) else {
                // a piece whose index doesn't read: its state records are not known
                self.lost_states.unknown = true;
                continue;
            };
            let info = self.infos.get(at.source).and_then(|p| p.get(at.piece)).expect("pieces name pieces of this reader");
            let src = self.sources.open(at.source)?;
            let into = Taken {
                described: &mut self.described,
                records: &mut self.records,
                log: &mut self.log,
                damage: &mut self.damage,
                lost_states: &mut self.lost_states,
            };
            let chunks = &mut self.chunks;
            index_piece(&*src, at.source, info, &found, into, |e| {
                chunks.entry(e.track_id).or_default().push(chunk_ref(i, info, e))
            })?;
            // summary blocks: series summaries and item trees
            for e in found.entries.iter().filter(|e| e.kind == BlockKind::Summary) {
                self.summaries.entry((e.track_id, e.level)).or_default().push(chunk_ref(i, info, e));
            }
        }
        Ok(())
    }

    /// Every block of every piece, read one after the other with resync after damage.
    fn index_by_walk(&mut self) -> Result<(), StoreError> {
        for (i, at) in self.pieces.clone().into_iter().enumerate() {
            let Some(infos) = self.infos.get(at.source) else { continue };
            let Some(info) = infos.get(at.piece) else { continue };
            let next_start = infos.get(at.piece + 1).map(|p| p.start);
            let len = next_start.unwrap_or(self.lens.get(at.source).copied().unwrap_or(0));
            let src = self.sources.open(at.source)?;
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
                        self.damage.push(Damage { source: at.source, offset: info.start + o, len: skipped });
                        self.lost_states.unknown = true;
                        continue;
                    }
                    Err(
                        FileError::Truncated { offset: o, len }
                        | FileError::Gap { offset: o, len }
                        | FileError::Stale { offset: o, len, .. },
                    ) => {
                        self.damage.push(Damage { source: at.source, offset: info.start + o, len });
                        self.lost_states.unknown = true;
                        continue;
                    }
                    Err(FileError::Replaced { .. }) => {
                        // the block before had the same run and seq; the copy that comes next wins
                        if let Some(track) = last_chunk.take() {
                            self.chunks.get_mut(&track).and_then(Vec::pop);
                        }
                        continue;
                    }
                    Err(FileError::Io(e)) => return Err(StoreError::Read(Box::new(e))),
                    Err(FileError::Cut { .. }) => break,
                    Err(e) => return Err(StoreError::Read(Box::new(e))),
                };
                last_chunk = None;
                let block = Block::read(&bytes).or_else(|_| Block::salvage(&bytes)).map_err(StoreError::Block)?;
                if !block.is_intact() {
                    self.damage.push(Damage { source: at.source, offset, len: block.len() as u64 });
                    self.lost_states.unknown = true;
                }
                match block.kind {
                    BlockKind::Records if is_state_block(&block) => take_state(&mut self.described, &mut self.records, &block, true)?,
                    BlockKind::Records => take_records(&self.described, &mut self.records, &mut self.log, &block)?,
                    BlockKind::Summary => {
                        if let Some(e) = IndexEntry::of_block(offset - info.start, &block) {
                            self.summaries.entry((e.track_id, e.level)).or_default().push(chunk_ref(i, info, &e));
                        }
                    }
                    BlockKind::Events | BlockKind::Series => {
                        if let Some(e) = IndexEntry::of_block(offset - info.start, &block) {
                            if e.kind == BlockKind::Events {
                                self.log.chunk(e.track_number, e.first_item, e.count);
                            }
                            self.chunks.entry(e.track_id).or_default().push(chunk_ref(i, info, &e));
                            last_chunk = Some(e.track_id);
                        }
                    }
                    _ => {}
                }
            }
        }
        Ok(())
    }

    /// How the pieces link up.
    pub fn report(&self) -> &ChainReport {
        &self.report
    }

    /// The pieces read, in chain order (in [ReadMode::Salvage] those without a head after them).
    pub fn pieces(&self) -> &[PieceAt] {
        &self.pieces
    }

    /// What ww_tape found of piece `i` of [Self::pieces].
    pub fn piece_info(&self, i: usize) -> Option<&PieceInfo> {
        let at = self.pieces.get(i)?;
        self.infos.get(at.source)?.get(at.piece)
    }

    /// How the chain's last piece ended; None when it has no finish (live or cut off).
    pub fn finish_state(&self) -> Option<FinishState> {
        // the chain's pieces come first in `pieces`, in order
        let last = self.report.order.len().checked_sub(1)?;
        let info = self.piece_info(last)?;
        info.finish.as_ref().map(|(f, _)| f.state).or(info.tail.map(|t| t.state))
    }

    /// The tracks the chain holds chunks of, by id, with their definitions where the definitions have them.
    pub fn tracks(&self) -> impl Iterator<Item = (TrackId, Option<&ww_tape::TrackDefOwned>)> + '_ {
        self.chunks.keys().map(|id| (TrackId(*id), self.described.track_by_id(TrackId(*id))))
    }

    /// What the definitions and typed items of all pieces say.
    pub fn described(&self) -> &Described {
        &self.described
    }

    /// Whether the chain knows track `track`: by its definition, its chunks, or the manifest (a piece holds the
    /// definitions only of the tracks it has data of).
    fn knows(&self, track: TrackId) -> bool {
        self.described.track_by_id(track).is_some()
            || !self.chunks(track).is_empty()
            || self.described.manifest.values().any(|t| t.contains(&track))
    }

    /// Bytes skipped and chunks salvaged ([ReadMode::Salvage]); blocks of puts passed over and record blocks a [ReadMode::Prefix]
    /// read stopped a piece at, and pieces whose index doesn't read.
    pub fn damage(&self) -> &[Damage] {
        &self.damage
    }

    /// Sources that didn't open or hold no tape ww_tape reads, by index, with why.
    pub fn unread(&self) -> &[(usize, StoreError)] {
        &self.unread
    }

    /// The chain's sources.
    pub fn sources(&self) -> &P {
        &self.sources
    }

    /// The chunks of track `track`, by first item.
    pub fn chunks(&self, track: TrackId) -> &[ChunkRef] {
        self.chunks.get(&track.0).map_or(&[], Vec::as_slice)
    }

    /// Reads of events track `track` on its packed chunks ([EventReads]), with the items of the live log past its
    /// last chunk ([Self::unsealed]) after them; a state track's items are all open items, those a lost block of puts
    /// may hide suspect. Refuses a track of another kind, and a track whose chunks overlap in time (a backfill run's).
    /// A chunk that doesn't read is [StoreError::Damaged] for the queries that reach it, in either [ReadMode]: unlike
    /// [Self::items], a [ReadMode::Prefix] read doesn't stop there (see [EventReads]).
    pub fn event_reads(&self, track: TrackId) -> Result<EventReads<'_>, StoreError>
    where
        P: Sync,
    {
        if self.described.track_by_id(track).is_some() {
            self.events_number(track)?;
        } else if !self.knows(track) {
            return Err(StoreError::Refused(Refused::UnknownTrackId { id: track }));
        }
        if let Some((open, suspect)) = self.state_part(track) {
            let fetch: events::Fetch<'_> = Box::new(|_| unreachable!("a state track has no chunks"));
            let open = OpenItems { chunk: Arc::new(open), first: 0, suspect };
            return EventReads::new(track, Vec::new(), fetch, open, false);
        }
        let chunks = self.chunks(track);
        let dir = chunks
            .iter()
            .map(|c| Entry {
                at: Damage {
                    source: self.pieces.get(c.piece).map_or(0, |p| p.source),
                    offset: c.offset,
                    len: u64::from(c.len),
                },
                first_item: c.first_item,
                count: c.count,
                first_tick: c.first_tick,
                last_tick: c.last_tick,
                latest_end: c.latest_end,
            })
            .collect::<Vec<_>>();
        let (open_first, open) = match self.unsealed(track) {
            Some((first, open)) => (first, open),
            None => (chunks.last().map_or(0, ChunkRef::end_item), OpenChunk::default()),
        };
        let fetch: events::Fetch<'_> = Box::new(move |i| {
            let c = chunks.get(i).expect("the directory is made of these chunks");
            let at = self.pieces.get(c.piece).expect("chunk refs name pieces of this reader");
            let src = self.sources.open(at.source)?;
            let mut buf = vec![0u8; c.len as usize];
            src.read_at(c.offset, &mut buf).map_err(source_err)?;
            Ok(Fetched::Bytes(Arc::from(buf)))
        });
        let open = OpenItems { chunk: Arc::new(open), first: open_first, suspect: Vec::new() };
        EventReads::new(track, dir, fetch, open, self.mode == ReadMode::Salvage)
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
        if let Some(items) = self.state_items(track) {
            let shown = |i: &EventItem| range.is_none_or(|r| i.start >= r.start().0 && i.start < r.end().0);
            return Ok(ItemsRead { items: items.into_iter().filter(shown).collect(), stopped: None });
        }
        let chunks = self.chunks(track);
        let ordered = chunks.windows(2).all(|w| matches!(w, [a, b] if a.last_tick <= b.first_tick));
        let by_start;
        let chunks = if ordered {
            chunks
        } else {
            by_start = crate::parts::ChunkOrder::new(chunks.iter());
            by_start.chunks()
        };
        let mut items = Vec::new();
        let mut buf = Vec::new();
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
            match self.read_block(c, &mut buf)? {
                ChunkBlock::Stop(d) => {
                    if !ordered {
                        ordered_prefix(&mut items, Some(c.first_tick));
                    }
                    return Ok(ItemsRead { items, stopped: Some(d) });
                }
                ChunkBlock::Skip => {}
                ChunkBlock::Read(block) => read_items(&block, skip, range, &mut items)?,
            }
            next_item = Some(next_item.map_or(c.end_item(), |n: u64| n.max(c.end_item())));
        }
        if !ordered {
            ordered_prefix(&mut items, None);
        }
        Ok(ItemsRead { items, stopped: None })
    }

    /// Items of chunk `c` from its item at place `from` on that overlap `range` and whose start `shows`, as columns
    /// ([decode_items]); the damage when a [ReadMode::Prefix] read stops at it.
    pub(crate) fn chunk_columns(
        &self,
        c: &ChunkRef,
        from: usize,
        range: Option<TickSpan>,
        shows: &dyn Fn(i64) -> bool,
    ) -> Result<Result<ItemColumns, Damage>, StoreError> {
        let mut buf = Vec::new();
        let mut items = match self.read_block(c, &mut buf)? {
            ChunkBlock::Stop(d) => return Ok(Err(d)),
            ChunkBlock::Skip => ItemColumns::default(),
            ChunkBlock::Read(block) => decode_items(&block, from, range, shows)?,
        };
        items.block_bytes = buf.capacity();
        Ok(Ok(items))
    }

    /// The items of state events track `track`, see [state_items]; None for a track that is not one.
    fn state_items(&self, track: TrackId) -> Option<Vec<EventItem>> {
        state_items(&self.described, &self.records, &self.lost_states, track)
    }

    /// The items of state events track `track` as an open part, see [state_part]; None for a track that is not one.
    pub(crate) fn state_part(&self, track: TrackId) -> Option<(OpenChunk, Vec<u64>)> {
        self.state_items(track).map(state_part)
    }

    /// The item of state events track `track` in force at tick `at`: of those starting at or before `at`, the one with
    /// the newest start, the last written of those with the same start. Not [whole](StateAt::whole) when a block of
    /// puts that didn't read may have held a newer one. None when the track is not a state events track.
    pub fn state_at(&self, track: TrackId, at: Tick) -> Option<StateAt> {
        let number = self.described.track_by_id(track)?.number.0;
        let mut best: Option<EventItem> = None;
        for i in self.state_items(track)? {
            if i.start <= at.0 && best.as_ref().is_none_or(|b| i.start >= b.start) {
                best = Some(i);
            }
        }
        let whole = !self.lost_states.hides(number, best.as_ref().map(|b| b.start), at.0, self.records(number));
        Some(StateAt { item: best, whole })
    }

    /// The records of the track numbered `number`, as (tick, item), in the order found; those of the live log are
    /// [Self::unsealed].
    pub fn records(&self, number: u32) -> &[(i64, Vec<u8>)] {
        self.records.get(&number).map_or(&[], Vec::as_slice)
    }

    /// Items of events track `track` the live log holds past its last chunk, sorted as the writer's open chunk, and
    /// the ordinal of the first: what a writer that stopped without finishing had not sealed yet. None when there are
    /// none.
    pub fn unsealed(&self, track: TrackId) -> Option<(u64, OpenChunk)> {
        let def = self.described.track_by_id(track)?;
        let TrackKindOwned::Events(kind) = def.kind else { return None };
        self.log.open(def.number.0, kind)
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
            TrackKindOwned::Series(s) => Ok((def.number.0, s.shape, s.period)),
            _ => Err(StoreError::Refused(Refused::WrongKind { number: def.number.0 })),
        }
    }

    /// The grids of series track `track` from the heads of its chunks alone, checked between neighbours
    /// ([SeriesTimeline::from_chunks]); each chunk whose head doesn't read, or that the timeline refused (off its grid,
    /// overlapping another, a new grid too close), is damage naming it, beside the timeline.
    ///
    /// The first call for a track reads the head of every chunk of it, and the reader keeps the result. At the default
    /// [chunk_bytes](crate::RunOptions::chunk_bytes) that is one head per MiB of samples: about 300 bytes each in the
    /// shared chain, about 4 KiB each in an aligned chain of its own. An hour of 48 kHz `i32` (660 chunks) in its own
    /// chain reads about 2.6 MiB of heads.
    pub fn series_timeline(&self, track: TrackId) -> Result<(SeriesTimeline, Vec<Damage>), StoreError> {
        let read = self.series_read(track)?;
        Ok((read.timeline.clone(), read.damage.clone()))
    }

    /// The timeline of series track `track`, built on the first call ([Self::series_timeline]).
    fn series_read(&self, track: TrackId) -> Result<Arc<SeriesRead>, StoreError> {
        let lock = || self.timelines.lock().expect("no panic holds the timelines");
        if let Some(read) = lock().get(&track) {
            return Ok(Arc::clone(read));
        }
        // built without the lock: two threads may build it at once, the first one kept
        let (_, _, period) = self.series_def(track)?;
        let mut buf = Vec::new();
        let mut heads = Vec::new();
        let mut damage = Vec::new();
        for c in self.chunks(track) {
            match self.chunk_head(c, &mut buf)? {
                Ok(h) => heads.push((h, self.chunk_damage(c))),
                Err(d) => damage.push(d),
            }
        }
        // sorted by first sample, as from_chunks pushes them, so a refused head is known by its place
        heads.sort_by_key(|(h, _)| h.first_item);
        let mut timeline = SeriesTimeline::new(period);
        for (h, d) in heads {
            if timeline.push_chunk(&h).is_err() {
                damage.push(d);
            }
        }
        let refused = damage.iter().map(|d| (d.source, d.offset)).collect();
        let read = Arc::new(SeriesRead { timeline, damage, refused });
        Ok(Arc::clone(lock().entry(track).or_insert(read)))
    }

    /// Where chunk `c` lies, as damage names it.
    fn chunk_damage(&self, c: &ChunkRef) -> Damage {
        let at = self.pieces.get(c.piece).expect("chunk refs name pieces of this reader");
        Damage { source: at.source, offset: c.offset, len: u64::from(c.len) }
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
    /// builds its timeline from every chunk head, whatever the range: [Self::series_timeline] says what that costs.
    pub fn samples<T: Sample>(&self, track: TrackId, range: Option<Range<u64>>) -> Result<SamplesRead<T>, StoreError> {
        let (_, shape, _) = self.series_def(track)?;
        let series = self.series_read(track)?;
        let lanes = shape
            .lanes()
            .and_then(|l| usize::try_from(l).ok())
            .ok_or(StoreError::Codec(CodecError::Samples(ww_tape::SampleError::BadShape)))?;
        let range = range.unwrap_or(0..u64::MAX);
        let mut runs: Vec<SampleRun<T>> = Vec::new();
        let mut buf = Vec::new();
        let mut next = range.start;
        for c in self.chunks(track) {
            let from = c.first_item.max(next);
            let to = c.end_item().min(range.end);
            if from >= to {
                continue;
            }
            let d = self.chunk_damage(c);
            if series.refused.contains(&(d.source, d.offset)) {
                match self.mode {
                    ReadMode::Prefix => return Ok(SamplesRead { runs, stopped: Some(d) }),
                    ReadMode::Salvage => continue,
                }
            }
            let block = match self.read_block(c, &mut buf)? {
                ChunkBlock::Stop(d) => return Ok(SamplesRead { runs, stopped: Some(d) }),
                ChunkBlock::Skip => continue,
                ChunkBlock::Read(block) => block,
            };
            let Some((values, suspect)) = read_samples::<T>(&block, self.mode, shape, lanes, from - c.first_item, to - from)? else {
                continue;
            };
            match runs.last_mut() {
                Some(r) if r.first_index + (r.values.len() / lanes) as u64 == from && r.suspect == suspect => r.values.extend(values),
                _ => runs.push(SampleRun { first_index: from, values, suspect }),
            }
            next = to;
        }
        Ok(SamplesRead { runs, stopped: None })
    }

    /// The block of chunk `c` read into `buf`: checked, or salvaged in [ReadMode::Salvage].
    fn read_block<'b>(&self, c: &ChunkRef, buf: &'b mut Vec<u8>) -> Result<ChunkBlock<'b>, StoreError> {
        let at = self.pieces.get(c.piece).expect("chunk refs name pieces of this reader");
        let src = self.sources.open(at.source)?;
        buf.resize(c.len as usize, 0);
        src.read_at(c.offset, buf).map_err(source_err)?;
        drop(src);
        match (Block::read(buf), self.mode) {
            (Ok(b), _) => Ok(ChunkBlock::Read(b)),
            (Err(_), ReadMode::Salvage) => Ok(Block::salvage(buf).map_or(ChunkBlock::Skip, ChunkBlock::Read)),
            (Err(_), ReadMode::Prefix) => Ok(ChunkBlock::Stop(Damage { source: at.source, offset: c.offset, len: u64::from(c.len) })),
        }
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

/// `count` samples from sample `skip` of chunk block `block`; None for a chunk a salvaging read can't decode.
fn read_samples<T: Sample>(
    block: &Block<'_>,
    mode: ReadMode,
    shape: SampleShape,
    lanes: usize,
    skip: u64,
    count: u64,
) -> Result<Option<(Vec<T>, bool)>, StoreError> {
    let salvage = mode == ReadMode::Salvage;
    let Some(chunk) = block.chunk() else { return Ok(None) };
    let samples_err = |e| StoreError::Codec(CodecError::Samples(e));
    let Some(column) = chunk.columns().find(|col| col.kind == ColumnKind::Samples) else {
        return if salvage {
            Ok(None)
        } else {
            Err(samples_err(ww_tape::SampleError::BadLength { len: 0 }))
        };
    };
    let suspect = !block.is_intact() || chunk.column_damaged(&column);
    let total = usize::try_from(chunk.head().count).expect("a chunk counts at most u32::MAX samples");
    let decoded = Samples::of(&column, shape, total).and_then(|samples| {
        let n = usize::try_from(count).map_err(|_e| ww_tape::SampleError::OutOfRange)?;
        let first = usize::try_from(skip).map_err(|_e| ww_tape::SampleError::OutOfRange)?;
        let mut out = vec![T::default(); n.checked_mul(lanes).ok_or(ww_tape::SampleError::BadShape)?];
        samples.decode(first, &mut out).map(|()| out)
    });
    match decoded {
        Ok(values) => Ok(Some((values, suspect))),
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

/// The items of chunk block `block` from item `skip` on that overlap `range`, into `out`.
pub(crate) fn read_items(block: &Block<'_>, skip: u64, range: Option<TickSpan>, out: &mut Vec<EventItem>) -> Result<(), StoreError> {
    let from = usize::try_from(skip).unwrap_or(usize::MAX);
    let items = decode_items(block, from, range, &|_| true)?;
    out.extend((0..items.len()).map(|i| items.item(i)));
    Ok(())
}

/// Some items of one chunk as columns, in order: a part of a read decoded once, each item made when handed out
/// ([Self::item]). It holds [Self::bytes] bytes, as allocated; its decode took [Self::decode_bytes] more for a while.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub(crate) struct ItemColumns {
    /// Each item's place in its chunk: a decode from there gives it first
    places: Vec<u32>,
    ordinals: Vec<u64>,
    starts: Vec<i64>,
    ends: Vec<i64>,
    flags: Vec<u32>,
    suspect: Vec<bool>,
    /// Where each item's payload ends in `payload`
    payload_ends: Vec<usize>,
    payload: Vec<u8>,
    /// Bytes of the block its decode read, let go after it; 0 for one shared through a cache
    pub(crate) block_bytes: usize,
    /// Bytes its decode decompressed, an lz4 payloads column, let go after it
    pub(crate) lz4_bytes: usize,
}

impl ItemColumns {
    /// Items read some other way, as columns, the first at place `first_place`, the others after it.
    pub(crate) fn from_items(items: Vec<EventItem>, first_place: usize) -> Self {
        let mut c = ItemColumns::default();
        c.reserve_exact(items.len(), items.iter().map(|i| i.payload.len()).sum());
        for (place, i) in (first_place..).zip(items) {
            c.push(place, i.ordinal, i.start, i.end, i.flags, i.suspect, &i.payload);
        }
        c
    }

    /// Mark the items numbered as in `ordinals` (sorted) suspect.
    pub(crate) fn mark_suspect(&mut self, ordinals: &[u64]) {
        for (o, suspect) in self.ordinals.iter().zip(self.suspect.iter_mut()) {
            if ordinals.binary_search(o).is_ok() {
                *suspect = true;
            }
        }
    }

    #[expect(clippy::too_many_arguments, reason = "one per column")]
    fn push(&mut self, place: usize, ordinal: u64, start: i64, end: i64, flags: u32, suspect: bool, payload: &[u8]) {
        self.places.push(u32::try_from(place).expect("a chunk counts its items in u32"));
        self.ordinals.push(ordinal);
        self.starts.push(start);
        self.ends.push(end);
        self.flags.push(flags);
        self.suspect.push(suspect);
        self.payload.extend_from_slice(payload);
        self.payload_ends.push(self.payload.len());
    }

    pub(crate) fn len(&self) -> usize {
        self.starts.len()
    }

    /// Room for `items` more items holding `payload_bytes` more payload bytes, and no more.
    fn reserve_exact(&mut self, items: usize, payload_bytes: usize) {
        self.places.reserve_exact(items);
        self.ordinals.reserve_exact(items);
        self.starts.reserve_exact(items);
        self.ends.reserve_exact(items);
        self.flags.reserve_exact(items);
        self.suspect.reserve_exact(items);
        self.payload_ends.reserve_exact(items);
        self.payload.reserve_exact(payload_bytes);
    }

    /// The start and ordinal of item `i`, None past the last.
    pub(crate) fn key(&self, i: usize) -> Option<(i64, u64)> {
        Some((*self.starts.get(i)?, *self.ordinals.get(i)?))
    }

    /// The place in its chunk of item `i`: what a decode from there gives first.
    pub(crate) fn place(&self, i: usize) -> usize {
        *self.places.get(i).expect("i is within the items") as usize
    }

    /// Item `i`, made now.
    ///
    /// # Panics
    ///
    /// When `i` is past the last item.
    pub(crate) fn item(&self, i: usize) -> EventItem {
        let from = i.checked_sub(1).map_or(0, |p| *self.payload_ends.get(p).expect("i is within the items"));
        let to = *self.payload_ends.get(i).expect("i is within the items");
        EventItem {
            ordinal: *self.ordinals.get(i).expect("i is within the items"),
            start: *self.starts.get(i).expect("i is within the items"),
            end: *self.ends.get(i).expect("i is within the items"),
            flags: *self.flags.get(i).expect("i is within the items"),
            payload: self.payload.get(from..to).expect("payload ends rise").to_vec(),
            suspect: *self.suspect.get(i).expect("i is within the items"),
        }
    }

    /// The bytes it holds, as allocated: each column's capacity.
    pub(crate) fn bytes(&self) -> usize {
        use core::mem::size_of;
        self.places.capacity() * size_of::<u32>()
            + self.ordinals.capacity() * size_of::<u64>()
            + self.starts.capacity() * size_of::<i64>()
            + self.ends.capacity() * size_of::<i64>()
            + self.flags.capacity() * size_of::<u32>()
            + self.suspect.capacity() * size_of::<bool>()
            + self.payload_ends.capacity() * size_of::<usize>()
            + self.payload.capacity()
    }

    /// The bytes its items use: [Self::bytes] with no spare room.
    fn used_bytes(&self) -> usize {
        use core::mem::size_of;
        self.len() * (size_of::<u32>() * 2 + size_of::<u64>() + size_of::<i64>() * 2 + size_of::<bool>() + size_of::<usize>())
            + self.payload.len()
    }

    /// Give back what the columns allocated past their items.
    fn shrink(&mut self) {
        self.places.shrink_to_fit();
        self.ordinals.shrink_to_fit();
        self.starts.shrink_to_fit();
        self.ends.shrink_to_fit();
        self.flags.shrink_to_fit();
        self.suspect.shrink_to_fit();
        self.payload_ends.shrink_to_fit();
        self.payload.shrink_to_fit();
    }

    /// Bytes the decode that made it allocated and let go: the block read and an lz4 payloads column.
    pub(crate) fn decode_bytes(&self) -> usize {
        self.block_bytes + self.lz4_bytes
    }
}

/// The items of chunk block `block` from its item `from` on that overlap `range` and whose start `shows`, as
/// columns. Only those items are decoded: an intact chunk is entered at the first item that may overlap `range`,
/// found by binary search where its ends allow, and left at the first starting past it; a payload is read only for
/// an item kept. An lz4 payloads column is still decoded whole: its bytes count in [ItemColumns::decode_bytes]. Each
/// column is allocated once, for every item up to the first past the range; most of it unused, it is shrunk.
pub(crate) fn decode_items(
    block: &Block<'_>,
    from: usize,
    range: Option<TickSpan>,
    shows: &dyn Fn(i64) -> bool,
) -> Result<ItemColumns, StoreError> {
    let Some(chunk) = block.chunk() else {
        return Ok(ItemColumns::default());
    };
    let intact = block.is_intact();
    let first_item = chunk.head().first_item;
    let mut out = ItemColumns::default();
    let times = if intact {
        EventTimes::read(&chunk)
    } else {
        EventTimes::salvage(&chunk)
    };
    let times = match times {
        Ok(t) => t,
        Err(_) if !intact => return Ok(out),
        Err(e) => return Err(StoreError::Codec(CodecError::TimesRead(e))),
    };
    let n = times.len();
    let mut at = from.min(n);
    if let Some(r) = range
        && intact
    {
        let first = times.starts().lower_bound(r.start().0);
        let first = match times.ends() {
            ww_tape::times::Ends::Absent => first,
            // an item ends where the next starts: the one before the first starting there may reach into it
            ww_tape::times::Ends::NextStart { .. } => first.saturating_sub(1),
            ww_tape::times::Ends::Durations(_) => 0,
        };
        at = at.max(first);
    }
    // None when the payload columns don't read in a salvaged chunk: every item suspect, no payload
    let payloads = match if intact {
        Payloads::read(&chunk)
    } else {
        Payloads::salvage(&chunk)
    } {
        Ok(p) => Some(p),
        Err(_) if !intact => None,
        Err(e) => return Err(StoreError::Codec(CodecError::PayloadsRead(e))),
    };
    // the items kept end at the first starting past the range, found by binary search in an intact chunk
    let past = |r: TickSpan| {
        if r.is_instant() {
            r.start().0.checked_add(1)
        } else {
            Some(r.end().0)
        }
    };
    let to = match range.filter(|_| intact).map(past) {
        Some(Some(tick)) => times.starts().lower_bound(tick).max(at),
        Some(None) | None => n,
    };
    let payload_of = |i: usize| match &payloads {
        Some(Some(p)) => match p.get(i) {
            Some(bytes) => (bytes, p.is_suspect(i)),
            // a chunk whose payload columns hold fewer items than its times
            None => (&[][..], true),
        },
        Some(None) => (&[][..], false),
        None => (&[][..], true),
    };
    // room for every item up to `to`, each with its share of the chunk's payload bytes: an ordered read keeps them
    // all, and no column grows or is copied
    let span = to - at;
    let payload_share = payload_column_bytes(&chunk).checked_mul(span).map_or(0, |b| b.checked_div(n).unwrap_or(0));
    out.reserve_exact(span, payload_share);
    for i in at..to {
        let (start, end) = (times.start(i), times.end(i));
        if !overlaps(start, end, range) || !shows(start) {
            continue;
        }
        let (payload, payload_suspect) = payload_of(i);
        out.push(i, first_item + i as u64, start, end, times.flag(i), times.is_suspect(i) || payload_suspect, payload);
    }
    // most of the room unused, items left out or payloads smaller than their share: given back, so a held part
    // counts about what it holds
    if out.bytes() > 2 * out.used_bytes() {
        out.shrink();
    }
    out.lz4_bytes = lz4_bytes(&chunk);
    Ok(out)
}

/// The bytes of `chunk`'s payloads, decoded: an lz4 column's decoded length, a raw one's length, 0 for none.
fn payload_column_bytes(chunk: &ww_tape::Chunk<'_>) -> usize {
    match chunk.columns().find(|c| c.kind == ww_tape::ColumnKind::Payloads) {
        Some(c) if c.codec == ww_tape::Codec::LZ4 => lz4_bytes(chunk),
        Some(c) => c.bytes.len(),
        None => 0,
    }
}

/// The bytes an lz4 payloads column of `chunk` decodes to; 0 for a raw one, read in place, or none.
fn lz4_bytes(chunk: &ww_tape::Chunk<'_>) -> usize {
    chunk
        .columns()
        .find(|c| c.kind == ww_tape::ColumnKind::Payloads && c.codec == ww_tape::Codec::LZ4)
        // a length that doesn't read decodes nothing: the read refuses the column, a salvage marks it suspect
        .and_then(|c| ww_tape::lz4::lz4_decoded_len(c.bytes).ok())
        .unwrap_or(0)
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

fn chunk_ref(piece: usize, info: &PieceInfo, e: &IndexEntry) -> ChunkRef {
    ChunkRef {
        piece,
        offset: info.start + e.offset,
        len: e.len,
        first_item: e.first_item,
        count: e.count,
        first_tick: e.first_tick,
        last_tick: e.last_tick,
        latest_end: e.latest_end,
    }
}

/// The pieces ww_tape finds in `src`, source number `source`, its length, and with `prefix` each piece's index entries
/// and its definitions; a piece whose index doesn't read is damage.
pub(crate) fn find_pieces<S: ByteSource + ?Sized>(
    src: &S,
    source: usize,
    prefix: bool,
    damage: &mut Vec<Damage>,
) -> Result<SourceFound, StoreError>
where
    S::Error: core::fmt::Debug + Send + Sync + 'static,
{
    let t = TapeReader::open(src).map_err(read_err)?;
    let mut entries = Vec::new();
    if prefix {
        for (piece, info) in t.pieces().iter().enumerate() {
            match t.entries(piece) {
                Ok(e) => {
                    // a lookup never fails on damage: what didn't read is listed, an older record taken
                    let at = t.definitions_at(piece, u64::MAX).map_err(read_err)?;
                    let lost = at.lost.iter().map(|l| l.offset).collect();
                    let partial = !at.uncovered.is_empty() || at.spent;
                    let definitions = at.items.into_values().map(|s| s.item).collect();
                    entries.push(Some(PieceFound { entries: e, definitions, lost, partial }));
                }
                Err(_) => {
                    // an index that doesn't read: the piece gives nothing after its head
                    damage.push(Damage { source, offset: info.start, len: info.end - info.start });
                    entries.push(None);
                }
            }
        }
    }
    Ok((t.pieces().to_vec(), t.len(), entries))
}

/// Where [index_piece] puts what it takes.
pub(crate) struct Taken<'a> {
    pub described: &'a mut Described,
    pub records: &'a mut TrackRecords,
    pub log: &'a mut LogReader,
    pub damage: &'a mut Vec<Damage>,
    pub lost_states: &'a mut LostStates,
}

/// The chunk and record blocks a piece's index lists: its definitions as looked up by the index first, then each
/// block in file order up to a record block of data that doesn't read. A block of puts that doesn't read is passed
/// over: its records have copies, or older records stand. Each chunk block's entry goes to `chunk`.
pub(crate) fn index_piece<S: ByteSource + ?Sized>(
    src: &S,
    source: usize,
    info: &PieceInfo,
    found: &PieceFound,
    into: Taken<'_>,
    mut chunk: impl FnMut(&IndexEntry),
) -> Result<(), StoreError>
where
    S::Error: core::fmt::Debug + Send + Sync + 'static,
{
    for item in &found.definitions {
        into.described.take(item)?;
    }
    into.lost_states.unknown |= found.partial;
    let mut buf = Vec::new();
    let mut last_read = None;
    for e in &found.entries {
        if matches!(e.kind, BlockKind::Events | BlockKind::Series) {
            if e.kind == BlockKind::Events {
                into.log.chunk(e.track_number, e.first_item, e.count);
            }
            chunk(e);
            continue;
        }
        // a block of state records has an entry per record: it is read once
        if e.kind != BlockKind::Records || last_read == Some(e.offset) {
            continue;
        }
        last_read = Some(e.offset);
        let state = e.track_id == ww_tape::index::STATE_TRACK_ID;
        let offset = info.start + e.offset;
        if state && found.lost.contains(&e.offset) {
            into.damage.push(Damage { source, offset, len: u64::from(e.len) });
            into.lost_states.block(&found.entries, e.offset);
            continue;
        }
        buf.resize(e.len as usize, 0);
        src.read_at(offset, &mut buf).map_err(source_err)?;
        let Ok(block) = Block::read(&buf) else {
            into.damage.push(Damage { source, offset, len: u64::from(e.len) });
            if state {
                into.lost_states.block(&found.entries, e.offset);
                continue;
            }
            // a prefix read takes nothing of the piece past a bad block of data
            break;
        };
        if state {
            take_state(into.described, into.records, &block, false)?;
        } else {
            take_records(into.described, into.records, into.log, &block)?;
        }
    }
    Ok(())
}

impl LostStates {
    /// The state records of the block of puts at `offset` in a piece, from its index `entries`, as lost.
    fn block(&mut self, entries: &[IndexEntry], offset: u64) {
        for s in entries.iter().filter(|e| e.offset == offset).filter_map(IndexEntry::state) {
            if let Slot::State { track } = s.slot {
                self.records.entry(track).or_default().push((s.ticks, s.hash));
            }
        }
    }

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
    let def = described.track_by_id(track)?;
    if !matches!(def.kind, TrackKindOwned::Events(_)) || def.repeat.state().is_none() {
        return None;
    }
    let number = def.number.0;
    let records = records.get(&number).map_or(&[][..], Vec::as_slice);
    let mut items: Vec<EventItem> = Vec::new();
    for (tick, payload) in records {
        if items.last().is_some_and(|l| l.start == *tick && l.payload == *payload) {
            continue;
        }
        items.push(EventItem {
            ordinal: 0,
            start: *tick,
            end: *tick,
            flags: 0,
            payload: payload.clone(),
            suspect: false,
        });
    }
    // stable: of items with one start, the last written is the one in force
    items.sort_by_key(|i| i.start);
    for n in 0..items.len() {
        let start = items.get(n).expect("n is within the items").start;
        let until = items
            .get(n + 1..)
            .and_then(|rest| rest.iter().find(|i| i.start > start))
            .map_or(i64::MAX, |i| i.start - 1);
        let item = items.get_mut(n).expect("n is within the items");
        item.ordinal = n as u64;
        item.suspect = lost.hides(number, Some(start), until, records);
    }
    Some(items)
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
        open.insert(i.start, i.end, i.flags, &i.payload);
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
        .and_then(|b| b.records().next().and_then(Result::ok).map(|r| r.track == ww_tape::DESCRIBE_TRACK))
        .unwrap_or(false)
}

/// Take a block of state records: the records of state tracks into `records`, and with
/// `definitions` the definitions and typed items on track 0 into `d`, in file order.
pub(crate) fn take_state(d: &mut Described, records: &mut TrackRecords, block: &Block<'_>, definitions: bool) -> Result<(), StoreError> {
    let mut buf = Vec::new();
    let block = block.decode(&mut buf).map_err(StoreError::Block)?;
    for r in block.records() {
        let r = r.map_err(StoreError::Block)?;
        if r.track == ww_tape::DESCRIBE_TRACK {
            if definitions {
                d.take(r.item)?;
            }
        } else if let Some(at) = r.at {
            records.entry(r.track).or_default().push((at.ticks, r.item.to_vec()));
        }
    }
    Ok(())
}

/// Take a record block's records of every track: the live log's (marks, and items of events tracks `d` describes)
/// into `log`, the others into `records`.
pub(crate) fn take_records(d: &Described, records: &mut TrackRecords, log: &mut LogReader, block: &Block<'_>) -> Result<(), StoreError> {
    let mut buf = Vec::new();
    let block = block.decode(&mut buf).map_err(StoreError::Block)?;
    for r in block.records() {
        let r = r.map_err(StoreError::Block)?;
        let Some(at) = r.at else { continue };
        let logged = r.track == LIVE_LOG_TRACK || d.tracks.get(&r.track).is_some_and(|t| matches!(t.kind, TrackKindOwned::Events(_)));
        if logged {
            log.record(r.track, at.ticks, r.item);
        } else {
            records.entry(r.track).or_default().push((at.ticks, r.item.to_vec()));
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

impl ChainReader<PieceFiles> {
    /// Read the chain in folder `dir`: every piece file in it, finished or not, at most [OPEN_FILES_MAX](crate::OPEN_FILES_MAX) open at once.
    pub fn open_dir(dir: &std::path::Path, mode: ReadMode) -> Result<Self, StoreError> {
        Self::open(PieceFiles::in_dir(dir, default_open_files())?, mode)
    }
}

/// Every chain of one run: the shared chain (events tracks and slow series) and each high-rate series' own.
///
/// Every chain carries the run's manifest, the chains of the run and their tracks by id; the reader takes the
/// union of all it finds. A chain a manifest names that is not in the folder is [missing](Self::missing); an absent
/// or empty events chain reads as an empty chain beside whatever series chains there are. Damage in one chain stops
/// only that chain's reads ([ChainReader::damage]); a chain whose folder can't be listed is [failed](Self::failed).
/// The chains share one bounded set of open files.
pub struct RunReader {
    /// The events chain; empty when the folder has none.
    pub events: ChainReader<PieceFiles>,
    /// The chain of each series track, by track id.
    pub series: BTreeMap<TrackId, ChainReader<PieceFiles>>,
    /// The run's chains and their tracks, the union of every chain's manifest.
    pub manifest: BTreeMap<ChainRef, BTreeSet<TrackId>>,
    /// Chains the manifest names that are not in the folder (the events chain when it has no piece).
    pub missing: Vec<ChainRef>,
    /// Chains that could not be read, with why.
    pub failed: Vec<(ChainRef, StoreError)>,
}

impl RunReader {
    /// Read the chains of the run in `dir`, at most [OPEN_FILES_MAX](crate::OPEN_FILES_MAX) files open at once.
    pub fn open(dir: &RunDir, mode: ReadMode) -> Result<Self, StoreError> {
        Self::open_with(dir, mode, default_open_files())
    }

    /// Read the chains of the run in `dir`: its events chain and every folder named as a series track's, their
    /// files opened through `open`. Fails only when the run's folder can't be listed.
    pub fn open_with(dir: &RunDir, mode: ReadMode, open: Arc<OpenFiles>) -> Result<Self, StoreError> {
        let mut failed = Vec::new();
        let empty = || ChainReader::open(PieceFiles::new(Vec::new(), Arc::clone(&open)), mode);
        let events_dir = dir.events();
        let opened = if events_dir.is_dir() {
            PieceFiles::in_dir(&events_dir, Arc::clone(&open)).and_then(|files| ChainReader::open(files, mode))
        } else {
            empty()
        };
        let other = |version| StoreError::Runs(crate::RunRefused::OtherFormat { run: dir.id(), version });
        let events = match opened {
            Ok(r) => r,
            Err(StoreError::Refused(Refused::OtherFormat { version })) => return Err(other(version)),
            Err(e) => {
                failed.push((ChainRef::Events, e));
                empty()?
            }
        };
        let mut series = BTreeMap::new();
        for (id, path) in dir.series_chains().map_err(crate::error::io("listing the series chains", dir.path()))? {
            match PieceFiles::in_dir(&path, Arc::clone(&open)).and_then(|files| ChainReader::open(files, mode)) {
                Ok(r) => {
                    series.insert(id, r);
                }
                Err(StoreError::Refused(Refused::OtherFormat { version })) => return Err(other(version)),
                Err(e) => failed.push((ChainRef::Series(id), e)),
            }
        }
        let mut manifest: BTreeMap<ChainRef, BTreeSet<TrackId>> = BTreeMap::new();
        for r in std::iter::once(&events).chain(series.values()) {
            for (chain, tracks) in &r.described().manifest {
                manifest.entry(*chain).or_default().extend(tracks.iter().copied());
            }
        }
        let present = |c: &ChainRef| match c {
            ChainRef::Events => !events.pieces().is_empty(),
            ChainRef::Series(id) => series.contains_key(id),
            _ => true,
        };
        let missing = manifest.keys().filter(|c| !present(c) && !failed.iter().any(|(f, _)| f == *c)).copied().collect();
        Ok(RunReader { events, series, manifest, missing, failed })
    }

    /// The chain holding track `track`: a series' own chain, else the shared one (events and slow series).
    pub fn chain_of(&self, track: TrackId) -> &ChainReader<PieceFiles> {
        self.series.get(&track).unwrap_or(&self.events)
    }
}
