//! Reading a result back: its chains of tape pieces, a directory of every track's chunks, its items.
//!
//! A [ChainReader] takes the piece files of one chain (any [ByteSource]) and finds their pieces with ww_tape's
//! [TapeReader]: a finished piece by its tail, an unfinished one from its newest checkpoint or a scan, so a file cut
//! anywhere reads up to its last good block. [check_chain](ww_tape::piece::check_chain) orders the pieces and says
//! whether the chain is whole, cut at its head (the first pieces deleted) or open.
//!
//! [ReadMode::Prefix], the default, trusts each piece's index and stops a piece at its first bad block.
//! [ReadMode::Salvage] walks every byte instead ([Recovery::Resync]): it reads on after damage, takes chunk blocks
//! whose payload is damaged but whose head is good, and marks the items that may be wrong ([EventItem::suspect],
//! [SampleRun::suspect]).
//!
//! A series track's samples are timed by its segments ([ChainReader::series_timeline]), the records of its chain,
//! and read as runs of consecutive samples ([ChainReader::samples]). A [ResultReader] opens every chain of a result.

use std::collections::{BTreeMap, BTreeSet};
use std::io::Read;
use std::ops::Range;

use eventfull_core::{ChainRef, TrackId};
use eventfull_time::TickSpan;
use ww_tape::index::IndexEntry;
use ww_tape::payloads::Payloads;
use ww_tape::piece::ChainReport;
use ww_tape::times::EventTimes;
use ww_tape::{
    Block, BlockKind, ByteSource, ColumnKind, FileBlocks, FileError, FinishState, PieceInfo, Recovery, Sample, SampleShape, Samples,
    SeriesError, SeriesTimeline, TapeReader, TrackKindOwned,
};

use crate::describe::Described;
use crate::error::{CodecError, Refused, StoreError};
use crate::layout::ResultDir;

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

/// Bytes a salvaging read skipped.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Damage {
    pub source: usize,
    pub offset: u64,
    /// Bytes passed over; for a salvaged chunk its length.
    pub len: u64,
}

/// One item of an events track.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EventItem {
    /// Its number in the track, 0 for the first item of the result.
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

/// The pieces of one chain, see the [module docs](self).
pub struct ChainReader<S> {
    sources: Vec<TapeReader<S>>,
    mode: ReadMode,
    /// The pieces holding data, in chain order
    pieces: Vec<PieceAt>,
    report: ChainReport,
    described: Described,
    /// Chunks of every track by identity id, by first item
    chunks: BTreeMap<u64, Vec<ChunkRef>>,
    /// Records of every track by number, as (tick, item), in the order found: record blocks and sticky repeats
    records: BTreeMap<u32, Vec<(i64, Vec<u8>)>>,
    damage: Vec<Damage>,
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
struct SourceRead<'s, S> {
    src: &'s S,
    at: u64,
    len: u64,
}

impl<S: ByteSource> Read for SourceRead<'_, S>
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

fn read_err<E: core::fmt::Debug + Send + Sync + 'static>(e: ww_tape::ReadError<E>) -> StoreError {
    StoreError::Read(Box::new(e))
}

impl<S: ByteSource> ChainReader<S>
where
    S::Error: Send + Sync + 'static,
{
    /// Read the pieces in `sources`, the files of one chain in any order.
    pub fn open(sources: Vec<S>, mode: ReadMode) -> Result<Self, StoreError> {
        let sources = sources.into_iter().map(|s| TapeReader::open(s).map_err(read_err)).collect::<Result<Vec<_>, _>>()?;
        let mut all: Vec<PieceAt> = Vec::new();
        let mut summaries = Vec::new();
        let mut headless = Vec::new();
        for (source, r) in sources.iter().enumerate() {
            for (piece, p) in r.pieces().iter().enumerate() {
                match p.summary() {
                    Some(s) => {
                        summaries.push(s);
                        all.push(PieceAt { source, piece });
                    }
                    None => headless.push(PieceAt { source, piece }),
                }
            }
        }
        let report = ww_tape::piece::check_chain(&summaries);
        let mut pieces: Vec<PieceAt> = report.order.iter().filter_map(|&i| all.get(i).copied()).collect();
        if mode == ReadMode::Salvage {
            // a piece whose head is lost still holds self-locating chunks
            pieces.extend(headless);
        }
        let mut r = ChainReader {
            sources,
            mode,
            pieces,
            report,
            described: Described::default(),
            chunks: BTreeMap::new(),
            records: BTreeMap::new(),
            damage: Vec::new(),
        };
        match mode {
            ReadMode::Prefix => r.index_by_entries()?,
            ReadMode::Salvage => r.index_by_walk()?,
        }
        for list in r.chunks.values_mut() {
            list.sort_by_key(|c| c.first_item);
            // the same chunk found twice (a concatenated copy, a salvaged headless piece): the first one stays
            list.dedup_by_key(|c| c.first_item);
        }
        Ok(r)
    }

    /// The chunk and describe blocks each piece's index lists.
    fn index_by_entries(&mut self) -> Result<(), StoreError> {
        for (i, at) in self.pieces.iter().enumerate() {
            let Some(src) = self.sources.get(at.source) else { continue };
            let Some(info) = src.pieces().get(at.piece) else { continue };
            let entries = src.entries(at.piece).map_err(read_err)?;
            let mut buf = Vec::new();
            for e in &entries {
                match e.kind {
                    BlockKind::Describe => {
                        let block = src.read_block(at.piece, e, &mut buf).map_err(read_err)?;
                        take_describe(&mut self.described, &mut self.records, &block)?;
                    }
                    BlockKind::Records => {
                        let block = src.read_block(at.piece, e, &mut buf).map_err(read_err)?;
                        take_records(&mut self.records, &block)?;
                    }
                    BlockKind::Events | BlockKind::Series => {
                        self.chunks.entry(e.track_id).or_default().push(chunk_ref(i, info, e));
                    }
                    _ => {}
                }
            }
        }
        Ok(())
    }

    /// Every block of every piece, read one after the other with resync after damage.
    fn index_by_walk(&mut self) -> Result<(), StoreError> {
        for (i, at) in self.pieces.clone().into_iter().enumerate() {
            let Some(src) = self.sources.get(at.source) else { continue };
            let Some(info) = src.pieces().get(at.piece) else { continue };
            let next_start = src.pieces().get(at.piece + 1).map(|p| p.start);
            let len = next_start.unwrap_or(src.len());
            let rd = SourceRead { src: src.source(), at: info.start, len };
            let mut blocks = FileBlocks::with_recovery(rd, Recovery::Resync);
            let mut damage = Vec::new();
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
                        damage.push(Damage { source: at.source, offset: info.start + o, len: skipped });
                        continue;
                    }
                    Err(FileError::Truncated { offset: o, len }) => {
                        damage.push(Damage { source: at.source, offset: info.start + o, len });
                        continue;
                    }
                    Err(FileError::Io(e)) => return Err(StoreError::Read(Box::new(e))),
                    Err(FileError::Cut { .. }) => break,
                };
                let block = Block::read(&bytes).or_else(|_| Block::salvage(&bytes)).map_err(StoreError::Block)?;
                if !block.is_intact() {
                    damage.push(Damage { source: at.source, offset, len: block.len() as u64 });
                }
                match block.kind {
                    BlockKind::Describe => take_describe(&mut self.described, &mut self.records, &block)?,
                    BlockKind::Records => take_records(&mut self.records, &block)?,
                    BlockKind::Events | BlockKind::Series => {
                        if let Some(e) = IndexEntry::of_block(offset - info.start, &block) {
                            self.chunks.entry(e.track_id).or_default().push(chunk_ref(i, info, &e));
                        }
                    }
                    _ => {}
                }
            }
            self.damage.extend(damage);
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
        self.sources.get(at.source)?.pieces().get(at.piece)
    }

    /// How the chain's last piece ended; None when it has no finish (live or cut off).
    pub fn finish_state(&self) -> Option<FinishState> {
        // the chain's pieces come first in `pieces`, in order
        let last = self.report.order.len().checked_sub(1)?;
        let info = self.piece_info(last)?;
        info.finish.as_ref().map(|(f, _)| f.state).or(info.tail.map(|t| t.state))
    }

    /// The tracks the chain holds chunks of, by id, with their definitions where the describe records have them.
    pub fn tracks(&self) -> impl Iterator<Item = (TrackId, Option<&ww_tape::TrackDefOwned>)> + '_ {
        self.chunks.keys().map(|id| (TrackId(*id), self.described.track_by_id(TrackId(*id))))
    }

    /// What the describe records of all pieces say.
    pub fn described(&self) -> &Described {
        &self.described
    }

    /// Bytes skipped and chunks salvaged ([ReadMode::Salvage]).
    pub fn damage(&self) -> &[Damage] {
        &self.damage
    }

    /// The chunks of track `track`, by first item.
    pub fn chunks(&self, track: TrackId) -> &[ChunkRef] {
        self.chunks.get(&track.0).map_or(&[], Vec::as_slice)
    }

    /// Items of events track `track` that overlap `range` (all of them for None), in order.
    pub fn items(&self, track: TrackId, range: Option<TickSpan>) -> Result<Vec<EventItem>, StoreError> {
        if self.described.track_by_id(track).is_none() && self.chunks(track).is_empty() {
            return Err(StoreError::Refused(Refused::UnknownTrackId { id: track }));
        }
        let mut out = Vec::new();
        let mut buf = Vec::new();
        let mut next_item = None;
        for c in self.chunks(track) {
            if let Some(r) = range
                && (c.first_tick >= r.end().0 || c.latest_end.max(c.last_tick) < r.start().0)
            {
                continue;
            }
            // a chunk overlapping one read before (damage made two claim the same items) gives only its new items
            let skip = next_item.map_or(0, |n: u64| n.saturating_sub(c.first_item));
            self.read_chunk(c, &mut buf, skip, range, &mut out)?;
            next_item = Some(next_item.map_or(c.end_item(), |n: u64| n.max(c.end_item())));
        }
        Ok(out)
    }

    /// The records of the track numbered `number`, as (tick, item), in the order found.
    pub fn records(&self, number: u32) -> &[(i64, Vec<u8>)] {
        self.records.get(&number).map_or(&[], Vec::as_slice)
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

    /// The segments of series track `track` from its records, checked; the records that failed a check are left out
    /// and their errors returned beside the timeline.
    pub fn series_timeline(&self, track: TrackId) -> Result<(SeriesTimeline, Vec<SeriesError>), StoreError> {
        let (number, _, period) = self.series_def(track)?;
        Ok(SeriesTimeline::from_records(
            period,
            self.records(number).iter().map(|(t, item)| (*t, item.as_slice())),
        ))
    }

    /// Samples of series track `track` whose indexes are in `range` (all of them for None), as runs of consecutive
    /// samples: a sample missing from the chain (a cut, a lost chunk) ends a run. `T` is the scalar of the track's
    /// element.
    pub fn samples<T: Sample>(&self, track: TrackId, range: Option<Range<u64>>) -> Result<Vec<SampleRun<T>>, StoreError> {
        let (_, shape, _) = self.series_def(track)?;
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
            let Some((values, suspect)) = self.read_samples::<T>(c, shape, lanes, from - c.first_item, to - from, &mut buf)? else {
                continue;
            };
            match runs.last_mut() {
                Some(r) if r.first_index + (r.values.len() / lanes) as u64 == from && r.suspect == suspect => r.values.extend(values),
                _ => runs.push(SampleRun { first_index: from, values, suspect }),
            }
            next = to;
        }
        Ok(runs)
    }

    /// `count` samples from sample `skip` of chunk `c`; None for a chunk a salvaging read can't decode.
    fn read_samples<T: Sample>(
        &self,
        c: &ChunkRef,
        shape: SampleShape,
        lanes: usize,
        skip: u64,
        count: u64,
        buf: &mut Vec<u8>,
    ) -> Result<Option<(Vec<T>, bool)>, StoreError> {
        let Some(block) = self.read_block(c, buf)? else { return Ok(None) };
        let salvage = self.mode == ReadMode::Salvage;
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

    /// The block of chunk `c` read into `buf`: checked, or salvaged in [ReadMode::Salvage] (None when not even that
    /// reads).
    fn read_block<'b>(&self, c: &ChunkRef, buf: &'b mut Vec<u8>) -> Result<Option<Block<'b>>, StoreError> {
        let at = self.pieces.get(c.piece).expect("chunk refs name pieces of this reader");
        let src = self.sources.get(at.source).expect("pieces name sources of this reader");
        buf.resize(c.len as usize, 0);
        src.source().read_at(c.offset, buf).map_err(|e| StoreError::Read(Box::new(SourceFailure(e))))?;
        match (Block::read(buf), self.mode) {
            (Ok(b), _) => Ok(Some(b)),
            (Err(_), ReadMode::Salvage) => Ok(Block::salvage(buf).ok()),
            (Err(error), ReadMode::Prefix) => Err(StoreError::Read(Box::new(ww_tape::ReadError::<SourceFailure<S::Error>>::Block {
                offset: c.offset,
                error,
            }))),
        }
    }

    fn read_chunk(
        &self,
        c: &ChunkRef,
        buf: &mut Vec<u8>,
        skip: u64,
        range: Option<TickSpan>,
        out: &mut Vec<EventItem>,
    ) -> Result<(), StoreError> {
        let Some(block) = self.read_block(c, buf)? else { return Ok(()) };
        let Some(chunk) = block.chunk() else { return Ok(()) };
        let times = if block.is_intact() {
            EventTimes::read(&chunk)
        } else {
            EventTimes::salvage(&chunk)
        };
        let times = match times {
            Ok(t) => t,
            Err(_) if !block.is_intact() => return Ok(()),
            Err(e) => return Err(StoreError::Codec(CodecError::TimesRead(e))),
        };
        let n = times.len();
        let payloads = match if block.is_intact() {
            Payloads::read(&chunk)
        } else {
            Payloads::salvage(&chunk)
        } {
            Ok(p) => p.map(|p| p.iter().map(|item| (item.bytes.to_vec(), item.suspect)).collect::<Vec<_>>()),
            Err(_) if !block.is_intact() => Some(vec![(Vec::new(), true); n]),
            Err(e) => return Err(StoreError::Codec(CodecError::PayloadsRead(e))),
        };
        let first_item = chunk.head().first_item;
        let from = usize::try_from(skip).unwrap_or(usize::MAX).min(n);
        for i in from..n {
            let (start, end) = (times.start(i), times.end(i));
            if let Some(r) = range
                && (start >= r.end().0 || (end < r.start().0 || (end == r.start().0 && start < end)))
            {
                continue;
            }
            let (payload, payload_suspect) = match payloads.as_ref().map(|p| p.get(i)) {
                Some(Some((bytes, suspect))) => (bytes.clone(), *suspect),
                // a chunk whose payload columns hold fewer items than its times
                Some(None) => (Vec::new(), true),
                None => (Vec::new(), false),
            };
            out.push(EventItem {
                ordinal: first_item + i as u64,
                start,
                end,
                flags: times.flag(i),
                payload,
                suspect: times.is_suspect(i) || payload_suspect,
            });
        }
        Ok(())
    }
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

/// Records of every track by number, as (tick, item).
type TrackRecords = BTreeMap<u32, Vec<(i64, Vec<u8>)>>;

/// Take a describe block's records: describe records into `d`, the sticky records after them as each track's newest
/// and among its records.
fn take_describe(d: &mut Described, records: &mut TrackRecords, block: &Block<'_>) -> Result<(), StoreError> {
    for r in block.records() {
        let r = r.map_err(StoreError::Block)?;
        if r.track == ww_tape::DESCRIBE_TRACK {
            d.take(r.item)?;
        } else if let Some(at) = r.at {
            d.sticky.insert(r.track, (at.ticks, r.item.to_vec()));
            records.entry(r.track).or_default().push((at.ticks, r.item.to_vec()));
        }
    }
    Ok(())
}

/// Take a record block's records of every track.
fn take_records(records: &mut TrackRecords, block: &Block<'_>) -> Result<(), StoreError> {
    for r in block.records() {
        let r = r.map_err(StoreError::Block)?;
        if let Some(at) = r.at {
            records.entry(r.track).or_default().push((at.ticks, r.item.to_vec()));
        }
    }
    Ok(())
}

impl ChainReader<std::fs::File> {
    /// Read the chain in folder `dir`: every piece file in it, finished or not.
    pub fn open_dir(dir: &std::path::Path, mode: ReadMode) -> Result<Self, StoreError> {
        let files = crate::layout::piece_files(dir).map_err(crate::error::io("listing the pieces", dir))?;
        let sources = files
            .iter()
            .map(|p| std::fs::File::open(p).map_err(crate::error::io("opening a piece", p)))
            .collect::<Result<Vec<_>, _>>()?;
        Self::open(sources, mode)
    }
}

/// Every chain of one result: the events chain and each series track's.
///
/// Every chain carries the result's manifest, the chains of the result and their tracks by id; the reader takes the
/// union of all it finds. A chain a manifest names that is not in the folder is [missing](Self::missing); an absent
/// or empty events chain reads as an empty chain beside whatever series chains there are; a chain that can't be read
/// at all is [failed](Self::failed) and hides no other.
pub struct ResultReader {
    /// The events chain; empty when the folder has none.
    pub events: ChainReader<std::fs::File>,
    /// The chain of each series track, by track id.
    pub series: BTreeMap<TrackId, ChainReader<std::fs::File>>,
    /// The result's chains and their tracks, the union of every chain's manifest.
    pub manifest: BTreeMap<ChainRef, BTreeSet<TrackId>>,
    /// Chains the manifest names that are not in the folder (the events chain when it has no piece).
    pub missing: Vec<ChainRef>,
    /// Chains that could not be read, with why.
    pub failed: Vec<(ChainRef, StoreError)>,
}

impl ResultReader {
    /// Read the chains of the result in `dir`: its events chain and every folder named as a series track's. Fails only
    /// when the result's folder can't be listed.
    pub fn open(dir: &ResultDir, mode: ReadMode) -> Result<Self, StoreError> {
        let mut failed = Vec::new();
        let events_dir = dir.events();
        let opened = if events_dir.is_dir() {
            ChainReader::open_dir(&events_dir, mode)
        } else {
            ChainReader::open(Vec::new(), mode)
        };
        let events = match opened {
            Ok(r) => r,
            Err(e) => {
                failed.push((ChainRef::Events, e));
                ChainReader::open(Vec::new(), mode)?
            }
        };
        let mut series = BTreeMap::new();
        for (id, path) in dir.series_chains().map_err(crate::error::io("listing the series chains", dir.path()))? {
            match ChainReader::open_dir(&path, mode) {
                Ok(r) => {
                    series.insert(id, r);
                }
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
        Ok(ResultReader { events, series, manifest, missing, failed })
    }
}
