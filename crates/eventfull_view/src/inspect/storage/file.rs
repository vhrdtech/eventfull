//! What one walk of a file keeps for the Storage section: the file as cells of equal bytes, the track's own chunks
//! with their numbers and times, its summary levels, the bytes of its columns, and what everything takes.

use std::borrow::Cow;
use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
use std::ops::Range;

use eventfull_core::TrackId;
use eventfull_store::{LayoutSpan, SpanKind, SpanOwner};
use ww_tape::Codec;
use ww_tape::chunk::ColumnKind;

use super::joined::{Join, Joined};
use super::time::TimeBox;

/// The most cells a file is drawn from.
pub const FILE_CELLS_MAX: usize = 16_384;
/// The most stretches of the track's own chunks kept: more are joined, neighbour to neighbour.
pub const FILE_CHUNKS_MAX: usize = 1024;
/// The most blocks kept of a summary level, joined past it.
pub const LEVEL_BLOCKS_MAX: usize = 256;
/// Bytes of a cell of a small file.
const CELL_BYTES_MIN: u64 = 16;

/// What a stretch of a file is used for, as the track looked at sees it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum FileUse {
    /// The track's own chunks.
    Chunks,
    /// The track's own summary blocks and overviews.
    Summaries,
    /// Another track's blocks, or this track's of another run.
    Others,
    /// Definitions, records and state.
    Records,
    /// Indexes, and a piece's head and end.
    Index,
    /// Bytes no block takes: blank, or a block not finished.
    Unused,
    /// Bytes that no longer read, or a block a read found bad.
    Damaged,
}

/// How many uses there are.
const USES: usize = 7;

impl FileUse {
    /// Every use, in the order of its number.
    const ALL: [Self; USES] = [
        Self::Chunks,
        Self::Summaries,
        Self::Others,
        Self::Records,
        Self::Index,
        Self::Unused,
        Self::Damaged,
    ];
}

/// Bytes of each use in one cell, in the order of [`FileUse::ALL`]. A cell of a file of 2^46 bytes still counts within a
/// u32.
#[derive(Debug, Clone, Copy, Default)]
struct Cell([u32; USES]);

impl Cell {
    fn add(&mut self, of: FileUse, bytes: u32) {
        for (sum, u) in self.0.iter_mut().zip(FileUse::ALL) {
            if u == of {
                *sum = sum.saturating_add(bytes);
            }
        }
    }

    fn join(&mut self, next: &Self) {
        for (sum, n) in self.0.iter_mut().zip(next.0) {
            *sum = sum.saturating_add(n);
        }
    }

    /// Damage wherever there is some, then the track's own chunks, however few bytes they take of a large cell: they
    /// are what is looked for. Else what most of the bytes are for; the first use of those with as many.
    fn main_use(&self) -> FileUse {
        let held = || FileUse::ALL.into_iter().zip(self.0).filter(|(_, n)| *n > 0);
        let first = [FileUse::Damaged, FileUse::Chunks].into_iter().find(|f| held().any(|(u, _)| u == *f));
        first.or_else(|| held().rev().max_by_key(|(_, n)| *n).map(|(u, _)| u)).unwrap_or(FileUse::Unused)
    }
}

/// A file in cells of equal bytes, each with the bytes of each use in it.
#[derive(Debug, Clone)]
struct Cells {
    /// Bytes a cell covers, a power of two
    per: u64,
    cells: Vec<Cell>,
}

impl Cells {
    fn add(&mut self, bytes: Range<u64>, of: FileUse) {
        while bytes.end.div_ceil(self.per) > FILE_CELLS_MAX as u64 {
            self.per *= 2;
            self.cells = self
                .cells
                .chunks(2)
                .map(|pair| {
                    let mut joined = Cell::default();
                    for c in pair {
                        joined.join(c);
                    }
                    joined
                })
                .collect();
        }
        let mut at = bytes.start;
        while at < bytes.end {
            let i = at / self.per;
            let end = ((i + 1) * self.per).min(bytes.end);
            let slot = usize::try_from(i).expect("at most FILE_CELLS_MAX cells");
            if self.cells.len() <= slot {
                self.cells.resize(slot + 1, Cell::default());
            }
            if let Some(cell) = self.cells.get_mut(slot) {
                cell.add(of, u32::try_from(end - at).unwrap_or(u32::MAX));
            }
            at = end;
        }
    }

    /// The use of each cell.
    fn uses(&self) -> Vec<FileUse> {
        self.cells.iter().map(Cell::main_use).collect()
    }
}

/// One of the track's own chunks in the file, or neighbours joined past [`FILE_CHUNKS_MAX`].
///
/// A grid writes a chunk for each tile over the same time steps: those are one entry, one column of the grid.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FileChunk {
    /// The first one's number, counted from 1 in the order of the file.
    pub number: u64,
    /// How many chunks it stands for, a grid's columns each counted once.
    pub chunks: u64,
    /// The blocks they are: more than [`Self::chunks`] for a grid.
    pub blocks: u64,
    /// The numbers of its items, from the first to past the last.
    pub items: Range<u64>,
    /// The first item's start and the latest end of any, on the clock of the run.
    pub ticks: (i64, i64),
    /// Where it lies in the picture: from its first block to the end of its last.
    pub place: Range<u64>,
    /// The bytes of its blocks.
    pub bytes: u64,
    /// Blocks of it a read found bad.
    pub damaged: u64,
}

impl Join for FileChunk {
    fn join(&mut self, next: &Self) {
        self.chunks += next.chunks;
        self.take(next);
    }
}

impl FileChunk {
    /// Takes the blocks of `next`; how many chunks they are is the caller's to say.
    fn take(&mut self, next: &Self) {
        self.blocks += next.blocks;
        self.items = self.items.start.min(next.items.start)..self.items.end.max(next.items.end);
        self.ticks = (self.ticks.0.min(next.ticks.0), self.ticks.1.max(next.ticks.1));
        self.place.end = self.place.end.max(next.place.end);
        self.bytes += next.bytes;
        self.damaged += next.damaged;
    }
}

/// A level of the track's summaries: how coarse, 0 the finest; an overview is a grid's level over its cells.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum SummaryLevel {
    /// Level `l` of the cells joined along a grid's fixed axes.
    Overview(u8),
    /// Level `l` of the samples or time steps joined along time.
    Along(u8),
}

impl fmt::Display for SummaryLevel {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Overview(l) => write!(f, "overview {l}"),
            Self::Along(l) => write!(f, "summary {l}"),
        }
    }
}

/// A block of a summary level, or neighbours joined past [`LEVEL_BLOCKS_MAX`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LevelBlock {
    /// From the first item it covers to the end of the last, on the clock of the run.
    pub ticks: (i64, i64),
    /// Its bytes.
    pub bytes: u64,
}

impl Join for LevelBlock {
    fn join(&mut self, next: &Self) {
        self.ticks = (self.ticks.0.min(next.ticks.0), self.ticks.1.max(next.ticks.1));
        self.bytes += next.bytes;
    }
}

/// The stored blocks of one summary level.
#[derive(Debug, Clone)]
struct Level {
    blocks: u64,
    bytes: u64,
    /// The first tick of the block taken last
    start: Option<i64>,
    list: Joined<LevelBlock>,
}

/// Who a file's bytes are counted for.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Owner {
    /// The track's own chunks.
    Chunks,
    /// The track's own summaries.
    Summaries,
    /// The same track in other runs.
    OtherRuns,
    /// Another track, chunks and summaries.
    Track(TrackId),
    /// Definitions and types.
    Definitions,
    /// Records and state.
    Records,
    /// Indexes, and the pieces' heads and ends.
    Index,
    /// Bytes no block takes.
    Unused,
    /// Bytes that no longer read.
    Damaged,
}

/// What one owner takes of a file.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Taken {
    /// Its blocks.
    pub blocks: u64,
    /// Their bytes.
    pub bytes: u64,
}

/// The columns of one kind and codec over all the track's chunks.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct ColumnSum {
    pub(super) kind: ColumnKind,
    /// The relation's place in the track's definition; 0 for another kind.
    pub(super) relation: u16,
    pub(super) codec: Codec,
    /// Bytes as stored.
    pub(super) stored: u64,
    /// Bytes of the plain numbers; None where the file doesn't say.
    pub(super) plain: Option<u64>,
}

/// How the bytes of a sample column compare with plain numbers.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum SampleBytes {
    /// Bytes of one sample, all its channels.
    Each(u64),
    /// Not known from one chunk alone: a grid's chunk holds a tile's cells, and says not how many.
    Unknown,
}

/// Where the source being walked lies in the picture.
#[derive(Debug, Clone, Copy)]
struct SourceAt {
    source: usize,
    /// The offset in the source of its first span: a pruned track's or a memory run's may start past 0
    offset: u64,
    /// Where that span lies in the picture
    at: u64,
}

/// What a walk over a file's spans has kept so far for one track of one run. Bounded, whatever the file's size.
#[derive(Debug, Clone)]
pub(super) struct FileFold {
    track: TrackId,
    /// The track's numbers in the run read
    numbers: BTreeSet<u32>,
    samples: SampleBytes,
    source: Option<SourceAt>,
    /// Bytes walked
    end: u64,
    cells: Cells,
    chunks: Joined<FileChunk>,
    counted: u64,
    levels: BTreeMap<SummaryLevel, Level>,
    columns: Vec<ColumnSum>,
    /// Bytes of the track's chunks outside their columns: heads, padding, checksums
    around: u64,
    taken: BTreeMap<Owner, Taken>,
}

impl FileFold {
    pub(super) fn new(track: TrackId, numbers: BTreeSet<u32>, samples: SampleBytes) -> Self {
        Self {
            track,
            numbers,
            samples,
            source: None,
            end: 0,
            cells: Cells { per: CELL_BYTES_MIN, cells: Vec::new() },
            chunks: Joined::new(FILE_CHUNKS_MAX),
            counted: 0,
            levels: BTreeMap::new(),
            columns: Vec::new(),
            around: 0,
            taken: BTreeMap::new(),
        }
    }

    /// Whose `span` is, for the track of this run.
    fn owner(&self, span: &LayoutSpan) -> Owner {
        match (span.owner, span.kind) {
            (_, SpanKind::Damaged) => Owner::Damaged,
            (_, SpanKind::Blank | SpanKind::Unfinished) => Owner::Unused,
            (SpanOwner::Track { id, number }, kind) if id == self.track => {
                if !self.numbers.contains(&number) {
                    Owner::OtherRuns
                } else if kind == SpanKind::Chunk {
                    Owner::Chunks
                } else {
                    Owner::Summaries
                }
            }
            (SpanOwner::Track { id, .. }, _) => Owner::Track(id),
            (SpanOwner::Definitions, _) => Owner::Definitions,
            (SpanOwner::State | SpanOwner::Records, _) => Owner::Records,
            (SpanOwner::Index | SpanOwner::Piece | SpanOwner::Unknown, _) => Owner::Index,
        }
    }

    /// Takes `span`, the one after the last taken.
    pub(super) fn add(&mut self, span: &LayoutSpan) {
        let here = SourceAt { source: span.at.source, offset: span.at.offset, at: self.end };
        let source = self.source.filter(|s| s.source == here.source).unwrap_or(here);
        self.source = Some(source);
        let start = source.at + span.at.offset.saturating_sub(source.offset);
        let place = start..start + span.len;
        self.end = place.end;
        let owner = self.owner(span);
        let of = match owner {
            _ if span.damaged => FileUse::Damaged,
            Owner::Chunks => FileUse::Chunks,
            Owner::Summaries => FileUse::Summaries,
            Owner::OtherRuns | Owner::Track(_) => FileUse::Others,
            Owner::Definitions | Owner::Records => FileUse::Records,
            Owner::Index => FileUse::Index,
            Owner::Unused => FileUse::Unused,
            Owner::Damaged => FileUse::Damaged,
        };
        self.cells.add(place.clone(), of);
        let taken = self.taken.entry(owner).or_default();
        taken.blocks += 1;
        taken.bytes += span.len;
        match owner {
            Owner::Chunks => self.add_chunk(span, place),
            Owner::Summaries => self.add_level(span),
            _ => {}
        }
    }

    fn add_chunk(&mut self, span: &LayoutSpan, place: Range<u64>) {
        let ticks = span.ticks.map_or((0, 0), |t| (t.first, t.last.max(t.latest_end)));
        let mut one = FileChunk {
            number: self.counted + 1,
            chunks: 1,
            blocks: 1,
            items: span.first_item..span.first_item.saturating_add(span.items),
            ticks,
            place,
            bytes: span.len,
            damaged: u64::from(span.damaged),
        };
        // the tiles of a grid's column hold the same time steps, written one after another
        if let Some(last) = self.chunks.last_mut().filter(|c| c.items.end > one.items.start && c.items.start <= one.items.start) {
            last.take(&one);
        } else {
            self.counted += 1;
            one.number = self.counted;
            self.chunks.push(one);
        }
        let samples = span.columns.iter().filter(|c| c.kind == ColumnKind::Samples).count() as u64;
        let mut inside = 0;
        for c in &span.columns {
            inside += c.bytes;
            let plain = match (c.kind, self.samples) {
                (ColumnKind::Starts | ColumnKind::Ends | ColumnKind::Relation, _) => span.items.checked_mul(8),
                (ColumnKind::Flags | ColumnKind::PayloadLengths, _) => span.items.checked_mul(4),
                (ColumnKind::Payloads, _) if c.codec == Codec::RAW => Some(c.bytes),
                (ColumnKind::Samples, SampleBytes::Each(n)) => span.items.checked_mul(n).and_then(|b| b.checked_div(samples)),
                _ => None,
            };
            let relation = if c.kind == ColumnKind::Relation { c.param } else { 0 };
            match self.columns.iter_mut().find(|s| (s.kind, s.relation, s.codec) == (c.kind, relation, c.codec)) {
                Some(s) => {
                    s.stored += c.bytes;
                    s.plain = s.plain.zip(plain).map(|(a, b)| a.saturating_add(b));
                }
                None => self.columns.push(ColumnSum { kind: c.kind, relation, codec: c.codec, stored: c.bytes, plain }),
            }
        }
        self.around += span.len.saturating_sub(inside);
    }

    fn add_level(&mut self, span: &LayoutSpan) {
        let level = match span.kind {
            SpanKind::Overview(l) => SummaryLevel::Overview(l),
            SpanKind::Summary(l) => SummaryLevel::Along(l),
            _ => return,
        };
        let level = self.levels.entry(level).or_insert_with(|| Level {
            blocks: 0,
            bytes: 0,
            start: None,
            list: Joined::new(LEVEL_BLOCKS_MAX),
        });
        level.blocks += 1;
        level.bytes += span.len;
        let Some(t) = span.ticks else { return };
        let one = LevelBlock { ticks: (t.first, t.last.max(t.latest_end)), bytes: span.len };
        // a grid's tiles have a block each over the same time; an entry may start before it, once blocks are joined
        let same = level.start.replace(t.first) == Some(t.first);
        match level.list.last_mut().filter(|_| same) {
            Some(last) => last.join(&one),
            None => level.list.push(one),
        }
    }

    pub(super) fn columns(&self) -> &[ColumnSum] {
        &self.columns
    }

    pub(super) fn around(&self) -> u64 {
        self.around
    }

    pub(super) fn taken(&self) -> &BTreeMap<Owner, Taken> {
        &self.taken
    }

    /// The summary levels that have stored blocks, overviews first, each from the finest.
    pub(super) fn levels(&self) -> Vec<LevelStrip> {
        let strip = |(level, l): (&SummaryLevel, &Level)| LevelStrip {
            level: *level,
            blocks: l.blocks,
            bytes: l.bytes,
            list: l.list.iter().cloned().collect(),
        };
        self.levels.iter().map(strip).collect()
    }

    /// What was walked so far with `tail` after it: the bytes that are no block yet. The next walk looks at them again,
    /// so they are never counted into this one.
    pub(super) fn with_tail(&self, tail: &[LayoutSpan]) -> Cow<'_, Self> {
        if tail.is_empty() {
            return Cow::Borrowed(self);
        }
        let mut whole = self.clone();
        for s in tail {
            whole.add(s);
        }
        Cow::Owned(whole)
    }

    /// The file as walked so far.
    pub(super) fn picture(&self) -> FilePicture {
        FilePicture {
            bytes: self.end,
            cell_bytes: self.cells.per,
            cells: self.cells.uses(),
            chunks: self.chunks.iter().cloned().collect(),
            chunk_count: self.counted,
        }
    }
}

/// A file from its first byte to its last.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FilePicture {
    /// Its bytes.
    pub bytes: u64,
    /// Bytes each of [`Self::cells`] covers, the last one fewer.
    pub cell_bytes: u64,
    /// What each cell is used for, at most [`FILE_CELLS_MAX`].
    pub cells: Vec<FileUse>,
    /// The track's own chunks in the order of the file, at most [`FILE_CHUNKS_MAX`].
    pub chunks: Vec<FileChunk>,
    /// How many chunks they stand for.
    pub chunk_count: u64,
}

impl FilePicture {
    /// The place in [`Self::chunks`] of the one holding item `item`.
    pub fn index_of(&self, item: u64) -> Option<usize> {
        let i = self.chunks.partition_point(|c| c.items.end <= item);
        self.chunks.get(i).filter(|c| c.items.start <= item).map(|_| i)
    }

    /// Marks the chunks a read of `boxes` found bad: a chunk's head reads on where its payload does not, so the walk of
    /// the file alone does not see it.
    pub(super) fn mark_damaged(&mut self, boxes: &[TimeBox]) {
        let mut found: BTreeMap<usize, u64> = BTreeMap::new();
        for b in boxes.iter().filter(|b| b.states.damaged > 0) {
            if let Some(i) = b.chunk {
                *found.entry(i).or_default() += u64::from(b.states.damaged);
            }
        }
        for (i, n) in found {
            if let Some(c) = self.chunks.get_mut(i) {
                // the walk may have seen some of the same
                c.damaged = c.damaged.max(n);
            }
        }
    }

    /// The place in [`Self::chunks`] of the first one with blocks in `bytes`.
    pub fn index_in(&self, bytes: &Range<u64>) -> Option<usize> {
        let i = self.chunks.partition_point(|c| c.place.end <= bytes.start);
        self.chunks.get(i).filter(|c| c.place.start < bytes.end).map(|_| i)
    }

    /// The place in [`Self::chunks`] of the last one that starts at or before `tick` of the lane's clock.
    pub fn index_when(&self, tick: i64) -> Option<usize> {
        self.chunks.partition_point(|c| c.ticks.0 <= tick).checked_sub(1)
    }
}

/// One level of a track's summaries along time.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LevelStrip {
    /// Which level.
    pub level: SummaryLevel,
    /// Its stored blocks.
    pub blocks: u64,
    /// Their bytes.
    pub bytes: u64,
    /// Them along time, at most [`LEVEL_BLOCKS_MAX`].
    pub list: Vec<LevelBlock>,
}

#[cfg(test)]
mod tests {
    use std::time::Instant;

    use eventfull_store::{BytePlace, ColumnBytes, SpanTicks};

    use super::*;

    const TRACK: TrackId = TrackId(7);
    /// Bytes of every span here.
    const LEN: u64 = 1000;
    /// Items of every chunk, a tick each.
    const ITEMS: u64 = 50;

    fn fold() -> FileFold {
        FileFold::new(TRACK, BTreeSet::from([1]), SampleBytes::Unknown)
    }

    fn span(n: u64, owner: SpanOwner, kind: SpanKind) -> LayoutSpan {
        LayoutSpan {
            at: BytePlace { source: 0, offset: n * LEN },
            len: LEN,
            piece: Some(0),
            owner,
            kind,
            first_item: 0,
            items: 0,
            ticks: None,
            head_bytes: 0,
            columns: Vec::new(),
            damaged: kind == SpanKind::Damaged,
        }
    }

    /// Chunk `c` of the track numbered `number`, the `n`th span of the file.
    fn chunk(n: u64, c: u64, number: u32) -> LayoutSpan {
        let first = (c * ITEMS).cast_signed();
        let last = first + (ITEMS - 1).cast_signed();
        LayoutSpan {
            first_item: c * ITEMS,
            items: ITEMS,
            ticks: Some(SpanTicks { first, last, latest_end: last }),
            head_bytes: 60,
            columns: vec![
                ColumnBytes {
                    kind: ColumnKind::Starts,
                    codec: Codec::STARTS,
                    param: 0,
                    bytes: 100,
                },
                ColumnBytes {
                    kind: ColumnKind::Payloads,
                    codec: Codec::RAW,
                    param: 0,
                    bytes: 800,
                },
            ],
            ..span(n, SpanOwner::Track { id: TRACK, number }, SpanKind::Chunk)
        }
    }

    const CHUNKS: u64 = 1_000_000;

    /// A fold of [`CHUNKS`] chunks, each with a summary block after it.
    fn long_fold() -> FileFold {
        let mut f = fold();
        let start = Instant::now();
        for c in 0..CHUNKS {
            f.add(&chunk(2 * c, c, 1));
            f.add(&LayoutSpan { kind: SpanKind::Summary(0), ..chunk(2 * c + 1, c, 1) });
        }
        eprintln!("{CHUNKS} chunks and as many summary blocks: {:.3} s", start.elapsed().as_secs_f64());
        f
    }

    /// A million chunks keep the picture and the levels within their bounds, and lose no byte and no chunk.
    #[test]
    fn a_million_chunks_stay_bounded() {
        let f = long_fold();
        let p = f.picture();
        assert_eq!((p.bytes, p.chunk_count), (2 * CHUNKS * LEN, CHUNKS));
        assert!(p.cells.len() <= FILE_CELLS_MAX && p.cells.len() * 4 > FILE_CELLS_MAX, "{} cells", p.cells.len());
        assert_eq!(p.cells.len() as u64, p.bytes.div_ceil(p.cell_bytes));
        assert!(p.chunks.len() <= FILE_CHUNKS_MAX, "{} chunks", p.chunks.len());
        assert_eq!(p.chunks.iter().map(|c| c.chunks).sum::<u64>(), CHUNKS);
        assert_eq!(p.chunks.iter().map(|c| c.bytes).sum::<u64>(), CHUNKS * LEN);

        let levels = f.levels();
        let [level] = &levels[..] else {
            panic!("one level: {}", levels.len())
        };
        assert_eq!((level.level, level.blocks, level.bytes), (SummaryLevel::Along(0), CHUNKS, CHUNKS * LEN));
        assert!(level.list.len() <= LEVEL_BLOCKS_MAX);
        assert_eq!(level.list.iter().map(|b| b.bytes).sum::<u64>(), level.bytes);
    }

    /// Joined chunks keep their numbers, and each item and byte finds its chunk.
    #[test]
    fn a_chunk_of_a_million_is_found() {
        let p = long_fold().picture();
        let mut number = 1;
        for c in &p.chunks {
            assert_eq!(c.number, number, "each says the number of its first chunk");
            assert_eq!(c.items.start, (number - 1) * ITEMS);
            number += c.chunks;
        }
        for item in [0, 1, ITEMS * (CHUNKS - 1), ITEMS * CHUNKS - 1] {
            let i = p.index_of(item).expect("a chunk holds it");
            let c = p.chunks.get(i).expect("its index is in the list");
            assert!(c.items.contains(&item));
            assert_eq!(p.index_in(&(c.place.start..c.place.start + 1)), Some(i));
        }
        assert_eq!(p.index_of(ITEMS * CHUNKS), None);
    }

    #[test]
    fn a_small_file_is_drawn_byte_true() {
        let other = TrackId(8);
        let mut f = fold();
        f.add(&span(0, SpanOwner::Piece, SpanKind::PieceHead));
        f.add(&chunk(1, 0, 1));
        f.add(&chunk(2, 0, 2));
        f.add(&LayoutSpan {
            owner: SpanOwner::Track { id: other, number: 3 },
            ..chunk(3, 0, 3)
        });
        f.add(&span(4, SpanOwner::Unknown, SpanKind::Damaged));
        f.add(&chunk(5, 1, 1));
        f.add(&span(6, SpanOwner::Definitions, SpanKind::Records));
        let whole = f.with_tail(&[span(7, SpanOwner::Unknown, SpanKind::Blank)]);
        let p = whole.picture();
        assert_eq!(p.bytes, 8 * LEN, "with the bytes that are no block yet");
        let at = |n: u64| *p.cells.get(usize::try_from((n * LEN + LEN / 2) / p.cell_bytes).expect("small")).expect("a cell");
        assert_eq!(
            [0, 1, 2, 3, 4, 5, 6, 7].map(at),
            [
                FileUse::Index,
                FileUse::Chunks,
                FileUse::Others,
                FileUse::Others,
                FileUse::Damaged,
                FileUse::Chunks,
                FileUse::Records,
                FileUse::Unused,
            ]
        );
        let chunks: Vec<_> = p.chunks.iter().map(|c| (c.number, c.place.clone())).collect();
        assert_eq!(chunks, [(1, LEN..2 * LEN), (2, 5 * LEN..6 * LEN)], "this run's alone, counted from 1");
        assert_eq!(p.index_in(&(3 * LEN..4 * LEN)), None, "between them");
        let one = Taken { blocks: 1, bytes: LEN };
        assert_eq!(f.taken()[&Owner::Chunks], Taken { blocks: 2, bytes: 2 * LEN });
        assert_eq!(f.taken()[&Owner::OtherRuns], one);
        assert_eq!(f.taken()[&Owner::Track(other)], one);
        assert_eq!(f.taken()[&Owner::Damaged], one);
        assert_eq!(whole.taken().get(&Owner::Unused), Some(&one));
        assert_eq!(whole.taken().values().map(|t| t.bytes).sum::<u64>(), p.bytes, "every byte has an owner");
        assert_eq!(f.taken().get(&Owner::Unused), None, "a tail is not counted until a block follows");
    }

    /// The chunks of a track that takes little of a large file still have their cells.
    #[test]
    fn small_chunks_between_large_blocks_keep_their_cells() {
        const FOREIGN: u64 = 1 << 20;
        const OWN: u64 = 200;
        let mut f = fold();
        for c in 0..OWN {
            let at = c * (FOREIGN + LEN);
            f.add(&LayoutSpan {
                at: BytePlace { source: 0, offset: at },
                len: FOREIGN,
                ..chunk(0, c, 2)
            });
            f.add(&LayoutSpan {
                at: BytePlace { source: 0, offset: at + FOREIGN },
                ..chunk(0, c, 1)
            });
        }
        let p = f.picture();
        assert!(p.cell_bytes > LEN, "a cell of {} bytes holds more than a chunk", p.cell_bytes);
        for c in &p.chunks {
            let cell = usize::try_from(c.place.start / p.cell_bytes).expect("small");
            assert_eq!(p.cells.get(cell), Some(&FileUse::Chunks), "chunk {}", c.number);
            assert_eq!(p.index_in(&(c.place.start..c.place.end)).and_then(|i| p.chunks.get(i)), Some(c));
        }
    }

    /// A source whose first block lies past its start, as a memory run's does once pieces were dropped, leaves no hole.
    #[test]
    fn a_source_starting_past_its_first_byte_leaves_no_hole() {
        const FROM: u64 = 1 << 20;
        let mut f = fold();
        for (source, n) in [(0, 0), (0, 1), (1, 0), (1, 1)] {
            f.add(&LayoutSpan {
                at: BytePlace { source, offset: FROM + n * LEN },
                ..span(0, SpanOwner::Definitions, SpanKind::Records)
            });
        }
        let p = f.picture();
        assert_eq!(p.bytes, 4 * LEN);
        assert!(p.cells.iter().all(|c| *c == FileUse::Records));
        assert_eq!(Cell::default().main_use(), FileUse::Unused, "nothing is no chunk");
    }

    /// Two damaged chunks in one entry count twice, and one the walk saw as well counts once.
    #[test]
    fn damaged_chunks_are_added_up() {
        let mut f = fold();
        for c in 0..3 {
            f.add(&LayoutSpan { damaged: c == 2, ..chunk(c, c, 1) });
        }
        let mut p = f.picture();
        let bad = |chunk| TimeBox {
            items: (0, 1),
            ticks: (0, 1),
            blocks: 1,
            bytes: LEN,
            states: eventfull_store::ResidencyColumn { damaged: 1, ..Default::default() },
            chunk: Some(chunk),
        };
        p.mark_damaged(&[bad(0), bad(0), bad(2)]);
        assert_eq!(p.chunks.iter().map(|c| c.damaged).collect::<Vec<_>>(), [2, 0, 1]);
    }

    /// The blocks of a grid's tiles over the same time stay in one entry, also once entries are joined.
    #[test]
    fn a_level_of_many_tiles_joins_whole_steps() {
        const TILES: u64 = 129;
        const STEPS: u64 = 3 * LEVEL_BLOCKS_MAX as u64;
        let mut f = fold();
        for n in 0..STEPS * TILES {
            f.add(&LayoutSpan { kind: SpanKind::Summary(0), ..chunk(n, n / TILES, 1) });
        }
        let levels = f.levels();
        let list = &levels.first().expect("a level").list;
        assert!(list.len() > LEVEL_BLOCKS_MAX / 2, "{} entries of {STEPS} steps", list.len());
        assert_eq!(list.iter().map(|b| b.bytes).sum::<u64>(), STEPS * TILES * LEN);
        let next = list.iter().skip(1);
        assert!(list.iter().zip(next).all(|(a, b)| a.ticks.1 < b.ticks.0), "no two over the same time");
    }

    /// The tiles of a grid over the same time steps are one chunk of the picture: a column of the grid.
    #[test]
    fn a_grids_tiles_are_one_chunk() {
        const TILES: u64 = 129;
        let mut f = fold();
        for n in 0..3 * TILES {
            f.add(&chunk(n, n / TILES, 1));
        }
        let p = f.picture();
        assert_eq!(p.chunk_count, 3);
        for (c, number) in p.chunks.iter().zip(1..) {
            assert_eq!((c.number, c.chunks, c.blocks, c.bytes), (number, 1, TILES, TILES * LEN));
        }
    }

    #[test]
    fn columns_are_summed_by_kind_and_codec() {
        let mut f = fold();
        f.add(&chunk(0, 0, 1));
        f.add(&chunk(1, 1, 1));
        f.add(&LayoutSpan {
            columns: vec![ColumnBytes {
                kind: ColumnKind::Payloads,
                codec: Codec::LZ4,
                param: 0,
                bytes: 300,
            }],
            ..chunk(2, 2, 1)
        });
        let columns: Vec<_> = f.columns().iter().map(|c| (c.kind, c.codec, c.stored, c.plain)).collect();
        assert_eq!(
            columns,
            [
                (ColumnKind::Starts, Codec::STARTS, 200, Some(2 * ITEMS * 8)),
                (ColumnKind::Payloads, Codec::RAW, 1600, Some(1600)),
                (ColumnKind::Payloads, Codec::LZ4, 300, None),
            ]
        );
        assert_eq!(f.around(), 3 * LEN - 2100, "heads, padding and checksums");
    }
}
