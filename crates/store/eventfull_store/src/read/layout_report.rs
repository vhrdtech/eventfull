//! What a chain's bytes are used for (CORE-217): each block's owner, kind, place, items and time, and the bytes of a
//! chunk's columns with their codecs, from its head.
//!
//! [ChainReader::layout_spans] walks a stretch of the sources, block after block, as a list of [LayoutSpan]s that
//! touch: their lengths sum to the stretch, whatever lies in it. [ChainReader::fold_layout] walks the whole chain a
//! bounded step at a time into a [LayoutFold]: totals per owner and kind, and at most [LAYOUT_BUCKETS_MAX] buckets in
//! file order, each naming a place a list can start from. A file of a million chunks is a few steps' lists, never one.
//!
//! A chunk's payload is never read. Its head has a CRC of its own, so its length, items and columns are certain; what
//! only its payload tells is not known:
//!
//! - whether the payload is good: [LayoutSpan::damaged] says what the reader had already found, no more;
//! - the bytes per field of an item, packed together in the payloads column;
//! - the length the payloads decode to.
//!
//! The other blocks (records, summaries, indexes, a piece's head and close) are read whole and checked by their CRC.
//! Bytes that are no good block are spans too: [SpanKind::Blank], [SpanKind::Unfinished], [SpanKind::Damaged]. The
//! items a run being written has not sealed are in memory, in no file, and so in no span.

use std::collections::BTreeMap;
use std::ops::Range;

use eventfull_core::TrackId;
use ww_tape::chunk::ColumnKind;
use ww_tape::index::IndexEntry;
use ww_tape::{
    Block, BlockError, BlockKind, ByteSource, CHUNK_HEAD_PREFIX, Checked, ChunkHead, Codec, HEADER_LEN, MAGIC, RecordTrack, block_len,
    is_blank,
};

use super::{ChainReader, source_err};
use crate::error::StoreError;
use crate::sources::PieceSources;

/// The most spans one [ChainReader::layout_spans] lists; more are taken as this many.
pub const LAYOUT_SPANS_MAX: usize = 4096;
/// The most buckets a [LayoutFold] keeps; more are taken as this many.
pub const LAYOUT_BUCKETS_MAX: usize = 4096;
/// Bytes read after which a list ends early, and the most looked through for the next good block in one span.
const LAYOUT_READ_MAX: usize = 16 << 20;
/// Bytes read at a time where a blank or bad stretch is looked through.
const LOOK_BYTES: usize = 64 << 10;

/// A place in a chain's sources: where a block, or bytes that are none, starts.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct BytePlace {
    /// The source, numbered as [PieceAt::source](crate::PieceAt::source).
    pub source: usize,
    /// Bytes from the source's start.
    pub offset: u64,
}

/// Whose bytes a span holds.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum SpanOwner {
    /// A track: its chunks and summaries. Tracks of two runs in one project file may share an id, never a number.
    Track { id: TrackId, number: u32 },
    /// The definitions: clocks, maps, tracks, types and typed items.
    Definitions,
    /// State tracks' records put or copied, of any tracks.
    State,
    /// Records of data, of any tracks.
    Records,
    /// The index blocks.
    Index,
    /// A piece's own head and end.
    Piece,
    /// No one known: bytes that are no good block, or a block of a kind this build does not know.
    Unknown,
}

/// What a span is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum SpanKind {
    /// A chunk of a track's items, samples or cells as written.
    Chunk,
    /// A chunk of a grid's space overview of this level, 1 and up: its cells each cover `2^level` cells as written
    /// along each axis that halves.
    Overview(u8),
    /// A summary block of this level of a track's tree, 0 the finest; a grid has a tree per tile.
    Summary(u8),
    /// A block of records.
    Records,
    /// A checkpoint or final index.
    Index,
    /// The head of a piece, or of what was written on after a piece's close.
    PieceHead,
    /// The close of a piece: its summary, close record and tail.
    PieceEnd,
    /// A block of a kind or version this build does not read, by its number.
    Other(u8),
    /// Bytes never written: zeros or ones.
    Blank,
    /// A block cut off at the end of its piece: being written, or torn by a crash.
    Unfinished,
    /// Bytes that are no good block, up to the next good one or the end of the piece.
    Damaged,
}

impl SpanKind {
    /// Whether the span is a good block; else its bytes are blank, unfinished or damaged.
    pub const fn is_block(self) -> bool {
        !matches!(self, Self::Blank | Self::Unfinished | Self::Damaged)
    }
}

/// Bytes a column takes in a chunk, or in all chunks a [LayoutPart] counts.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ColumnBytes {
    pub kind: ColumnKind,
    pub codec: Codec,
    /// The first channel of a samples column, the number of a relation; 0 for another column, and in a
    /// [LayoutPart], which counts them together.
    pub param: u16,
    /// Bytes as stored.
    pub bytes: u64,
}

/// The ticks a block's items lie at, on its track's clock.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SpanTicks {
    /// The first item's start.
    pub first: i64,
    /// The last item's start.
    pub last: i64,
    /// The latest end of any item.
    pub latest_end: i64,
}

/// A block, or bytes that are no block.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LayoutSpan {
    pub at: BytePlace,
    /// Its bytes, header and CRC included.
    pub len: u64,
    /// The piece it lies in, a number of [ChainReader::pieces]; None for bytes of no piece of the chain.
    pub piece: Option<usize>,
    pub owner: SpanOwner,
    pub kind: SpanKind,
    /// The number of its first item or sample, of a chunk or summary; else 0.
    pub first_item: u64,
    /// Items or samples it holds or covers, records of a block of records; else 0.
    pub items: u64,
    /// When its items are; None for a span that is not a track's.
    pub ticks: Option<SpanTicks>,
    /// Bytes of a chunk's head, 0 for another span. What the head and the columns leave of the length is padding and
    /// the block's CRC.
    pub head_bytes: u64,
    /// A chunk's columns in stored order; none for another span.
    pub columns: Vec<ColumnBytes>,
    /// Whether the span is damaged, or a block the reader had found damaged before ([ChainReader::damage]).
    pub damaged: bool,
}

impl LayoutSpan {
    /// Past its last byte.
    pub const fn end(&self) -> u64 {
        self.at.offset.saturating_add(self.len)
    }

    /// `len` bytes at `at` of `kind`, no one's.
    const fn bare(at: BytePlace, len: u64, kind: SpanKind) -> Self {
        Self {
            at,
            len,
            piece: None,
            owner: SpanOwner::Unknown,
            kind,
            first_item: 0,
            items: 0,
            ticks: None,
            head_bytes: 0,
            columns: Vec::new(),
            damaged: matches!(kind, SpanKind::Damaged),
        }
    }

    /// The span of the block `block` at `at`; a chunk's payload may be missing, zeros in its place.
    fn of_block(at: BytePlace, block: &Block<'_>) -> Self {
        let entry = IndexEntry::of_block(at.offset, block);
        let (owner, kind) = what(block, entry.as_ref());
        let mut span = Self::bare(at, block.len() as u64, kind);
        span.owner = owner;
        if let Some(e) = &entry {
            span.items = e.count;
            if matches!(owner, SpanOwner::Track { .. }) {
                span.first_item = e.first_item.get();
                span.ticks = Some(SpanTicks { first: e.first_tick, last: e.last_tick, latest_end: e.latest_end });
            }
        }
        if let Some(chunk) = block.chunk() {
            span.head_bytes = chunk.payload_offset() as u64;
            span.columns = chunk
                .columns()
                .map(|c| ColumnBytes {
                    kind: c.kind,
                    codec: c.codec,
                    param: c.param,
                    bytes: c.bytes.len() as u64,
                })
                .collect();
        }
        span
    }
}

/// Whose the good block `block` is, listed as `entry`, and what it is.
fn what(block: &Block<'_>, entry: Option<&IndexEntry>) -> (SpanOwner, SpanKind) {
    if !block.body_known() {
        return (SpanOwner::Unknown, SpanKind::Other(block.kind.to_u8()));
    }
    let track = entry
        .and_then(|e| Some(SpanOwner::Track { id: TrackId(e.track_id.get()), number: e.track()?.get() }))
        .unwrap_or(SpanOwner::Unknown);
    let level = entry.map_or(0, |e| e.level);
    match block.kind {
        BlockKind::Events | BlockKind::Series if level == 0 => (track, SpanKind::Chunk),
        BlockKind::Events | BlockKind::Series => (track, SpanKind::Overview(level)),
        BlockKind::Levels => (track, SpanKind::Chunk),
        BlockKind::Summary | BlockKind::TileSummary => (track, SpanKind::Summary(level)),
        BlockKind::Records | BlockKind::CodedRecords | BlockKind::KeyedPuts => (records_owner(block), SpanKind::Records),
        BlockKind::Index => (SpanOwner::Index, SpanKind::Index),
        BlockKind::PieceHead | BlockKind::AppendHead => (SpanOwner::Piece, SpanKind::PieceHead),
        BlockKind::Close | BlockKind::Tail | BlockKind::CloseSummary => (SpanOwner::Piece, SpanKind::PieceEnd),
        BlockKind::Parity | BlockKind::Other(_) => (SpanOwner::Unknown, SpanKind::Other(block.kind.to_u8())),
    }
}

/// Whose the records of `block` are: a block holds definitions alone, or none.
fn records_owner(block: &Block<'_>) -> SpanOwner {
    let mut buf = Vec::new();
    let first = block.decode(&mut buf).ok().and_then(|b| b.first_track());
    match first {
        Some(RecordTrack::Definitions) => SpanOwner::Definitions,
        _ if block.is_repeat() => SpanOwner::State,
        _ => SpanOwner::Records,
    }
}

/// A stretch of a chain's bytes, see [ChainReader::layout_spans].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LayoutSpans {
    /// The spans in file order, each starting where the one before ends or at the start of the next source.
    pub spans: Vec<LayoutSpan>,
    /// Where the next stretch starts; None at the end of the chain.
    pub next: Option<BytePlace>,
}

/// Whether a good block is looked for where one must start, or past damage.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Looking {
    /// Where the block before ends.
    InPlace,
    /// At bytes that look like a block's start.
    PastDamage,
}

/// What lies where a block may start.
enum Tried {
    /// A good block.
    Block(LayoutSpan),
    /// A chunk whose head is good and whose end is past the piece's.
    CutOff,
    /// Nothing good.
    Nothing,
}

/// A walk over one source's bytes.
struct Walk<'s, S: ?Sized> {
    src: &'s S,
    source: usize,
    /// Bytes read so far
    read: usize,
    /// The block or window read last
    buf: Vec<u8>,
    /// Zeros but while a chunk's head is parsed in it: ww_tape gives a chunk's columns from a whole block, so the head
    /// stands before zeros in the payload's place. Zeros never touched take no memory.
    zeros: Vec<u8>,
}

impl<S: ByteSource + ?Sized> Walk<'_, S>
where
    S::Error: Send + Sync + 'static,
{
    /// Read `len` bytes at `at` into the buffer.
    fn fill(&mut self, at: u64, len: usize) -> Result<(), StoreError> {
        self.buf.resize(len, 0);
        self.src.read_at(at, &mut self.buf).map_err(source_err)?;
        self.read = self.read.saturating_add(len);
        Ok(())
    }

    /// The bytes of `at..end`, `max` at most, as a length to read.
    fn left(at: u64, end: u64, max: usize) -> usize {
        usize::try_from(end.saturating_sub(at)).unwrap_or(usize::MAX).min(max)
    }

    /// The span at `at` in the stretch `at..end` of a piece, `at < end`.
    fn span(&mut self, at: u64, end: u64) -> Result<LayoutSpan, StoreError> {
        let place = BytePlace { source: self.source, offset: at };
        let blank = self.blank_until(at, end)?;
        if blank > at {
            return Ok(LayoutSpan::bare(place, blank - at, SpanKind::Blank));
        }
        match self.block(at, end, Looking::InPlace)? {
            Tried::Block(span) => return Ok(span),
            Tried::CutOff => return Ok(LayoutSpan::bare(place, end - at, SpanKind::Unfinished)),
            Tried::Nothing => {}
        }
        // a length that leads to a good block, or to the end, is a damaged block's own
        self.fill(at, Self::left(at, end, HEADER_LEN))?;
        let stated = block_len(&self.buf);
        let cut = match &stated {
            Ok(len) => *len as u64 > end - at,
            Err(BlockError::Short { .. }) => true,
            Err(_) => false,
        };
        if let Ok(len) = stated
            && !cut
        {
            let next = at.saturating_add(len as u64);
            if next == end || !matches!(self.block(next, end, Looking::PastDamage)?, Tried::Nothing) {
                return Ok(LayoutSpan::bare(place, len as u64, SpanKind::Damaged));
            }
        }
        let next = self.good_after(at, end)?;
        let kind = if next == end && cut {
            SpanKind::Unfinished
        } else {
            SpanKind::Damaged
        };
        Ok(LayoutSpan::bare(place, next - at, kind))
    }

    /// Where the blank bytes from `at` on end, looking through [LAYOUT_READ_MAX] of them at most.
    fn blank_until(&mut self, at: u64, end: u64) -> Result<u64, StoreError> {
        let mut to = at;
        // most calls find a block's first byte
        let mut window = 1;
        while to < end && to - at < LAYOUT_READ_MAX as u64 {
            self.fill(to, Self::left(to, end, window))?;
            if let Some(i) = self.buf.iter().position(|b| !is_blank(*b)) {
                return Ok(to + i as u64);
            }
            to += self.buf.len() as u64;
            window = LOOK_BYTES;
        }
        Ok(to)
    }

    /// Where the next good block after the bad byte at `at` starts; `end` when there is none, or where the look
    /// stopped after [LAYOUT_READ_MAX] bytes.
    fn good_after(&mut self, at: u64, end: u64) -> Result<u64, StoreError> {
        let until = self.read.saturating_add(LAYOUT_READ_MAX);
        let mut from = at + 1;
        while end - from >= MAGIC.len() as u64 {
            self.fill(from, Self::left(from, end, LOOK_BYTES))?;
            let found: Vec<u64> = (from..).zip(self.buf.windows(MAGIC.len())).filter(|(_, w)| *w == MAGIC).map(|(o, _)| o).collect();
            // the next window starts at the first place this one was too short for
            from += (self.buf.len() - MAGIC.len() + 1) as u64;
            for o in found {
                if !matches!(self.block(o, end, Looking::PastDamage)?, Tried::Nothing) {
                    return Ok(o);
                }
                if self.read >= until {
                    return Ok(o + 1);
                }
            }
            if self.read >= until {
                return Ok(from);
            }
        }
        Ok(end)
    }

    /// The good block at `at`, ending at `end` or before: a chunk by its head alone, another read whole.
    fn block(&mut self, at: u64, end: u64, looking: Looking) -> Result<Tried, StoreError> {
        if end - at < CHUNK_HEAD_PREFIX as u64 {
            return Ok(Tried::Nothing);
        }
        self.fill(at, CHUNK_HEAD_PREFIX)?;
        let Ok(len) = block_len(&self.buf) else { return Ok(Tried::Nothing) };
        let place = BytePlace { source: self.source, offset: at };
        let fits = len as u64 <= end - at;
        match ChunkHead::head_len(&self.buf) {
            Ok(head) if head as u64 <= end - at => {
                self.fill(at, head)?;
                if !fits {
                    let good = ChunkHead::read_head(&self.buf).is_ok();
                    return Ok(if good { Tried::CutOff } else { Tried::Nothing });
                }
                Ok(self.chunk(place, len).map_or(Tried::Nothing, Tried::Block))
            }
            // not a chunk of this version
            Err(BlockError::NotChunk) if fits => {
                self.fill(at, len)?;
                let block = Block::read(&self.buf).ok();
                let good = block.filter(|b| looking == Looking::InPlace || b.checked() != Checked::Unchecked);
                Ok(good.map_or(Tried::Nothing, |b| Tried::Block(LayoutSpan::of_block(place, &b))))
            }
            _ => Ok(Tried::Nothing),
        }
    }

    /// The span of the chunk block of `len` bytes at `place` whose head is in the buffer; None for a bad head.
    fn chunk(&mut self, place: BytePlace, len: usize) -> Option<LayoutSpan> {
        if self.zeros.len() < len {
            self.zeros = vec![0; len];
        }
        let block = self.zeros.get_mut(..len)?;
        block.get_mut(..self.buf.len())?.copy_from_slice(&self.buf);
        // the head's CRC and ranges are checked; the zeros past it are never looked at
        let span = Block::read_unverified(block).ok().map(|b| LayoutSpan::of_block(place, &b));
        block.get_mut(..self.buf.len())?.fill(0);
        span
    }
}

impl<P: PieceSources> ChainReader<P> {
    /// The spans of the chain's bytes from `from` on: at most `spans_max` of them ([LAYOUT_SPANS_MAX] and at least one),
    /// fewer where they took many reads.
    ///
    /// `from` is where a span starts: the default place for the chain's start, a [LayoutSpans::next], a span's or a
    /// bucket's place; bytes from another place on count as damaged up to the next good block. A place in a source a
    /// run in memory dropped goes on at the first one held. The bytes are those of the reader's last refresh.
    ///
    /// Reads a head per chunk and every other block whole, so off the thread that draws.
    pub fn layout_spans(&self, from: BytePlace, spans_max: usize) -> Result<LayoutSpans, StoreError> {
        let spans_max = spans_max.clamp(1, LAYOUT_SPANS_MAX);
        let mut out = LayoutSpans { spans: Vec::new(), next: None };
        let mut read = 0;
        for source in from.source.max(self.lens.first())..self.lens.end() {
            let len = self.lens.get(source).copied().unwrap_or(0);
            let mut at = if source == from.source { from.offset } else { 0 };
            if at >= len {
                continue;
            }
            let src = self.sources.open(source)?;
            at = at.max(src.start().map_err(source_err)?);
            let damage = self.damage_from(source, at);
            let numbers: BTreeMap<usize, usize> =
                self.pieces.numbered().filter(|(_, p)| p.source == source).map(|(i, p)| (p.piece, i)).collect();
            let mut walk = Walk { src: &*src, source, read, buf: Vec::new(), zeros: Vec::new() };
            while at < len {
                let (piece, stretch) = self.piece_stretch(source, at, len);
                let piece = piece.and_then(|p| numbers.get(&p).copied());
                while at < stretch.end {
                    if out.spans.len() >= spans_max || (walk.read >= LAYOUT_READ_MAX && !out.spans.is_empty()) {
                        out.next = Some(BytePlace { source, offset: at });
                        return Ok(out);
                    }
                    let mut span = walk.span(at, stretch.end)?;
                    span.piece = piece;
                    at = span.end();
                    span.damaged |= touches(&damage, &(span.at.offset..at));
                    out.spans.push(span);
                }
            }
            read = walk.read;
        }
        Ok(out)
    }

    /// Take the next spans of the chain into `fold`, as [Self::layout_spans] lists them; whether the whole chain is in
    /// it.
    ///
    /// After a refresh of a chain still being written a further call takes what was added.
    pub fn fold_layout(&self, fold: &mut LayoutFold, spans_max: usize) -> Result<bool, StoreError> {
        self.fold_layout_with(fold, spans_max, |_| ())
    }

    /// [Self::fold_layout], with `each` given every span as it is counted, in file order and once: a caller keeps more
    /// than the fold does from one walk. The bytes at the end that are no block yet are [LayoutFold::tail]'s until a
    /// block follows them.
    pub fn fold_layout_with(&self, fold: &mut LayoutFold, spans_max: usize, each: impl FnMut(&LayoutSpan)) -> Result<bool, StoreError> {
        let step = self.layout_spans(fold.start(), spans_max)?;
        fold.take(step, each);
        Ok(fold.is_done())
    }

    /// The piece of source `source` byte `at` lies in, by its place in the source, and the bytes up to the next piece,
    /// or `len`.
    fn piece_stretch(&self, source: usize, at: u64, len: u64) -> (Option<usize>, Range<u64>) {
        let infos = self.infos.get(source).map_or(&[][..], |p| p.as_slice());
        let next = infos.partition_point(|p| p.start <= at);
        let end = infos.get(next).map_or(len, |p| p.start.min(len));
        (next.checked_sub(1), at..end)
    }

    /// The bytes of source `source` past `at` the reader found damaged, ascending and apart.
    fn damage_from(&self, source: usize, at: u64) -> Vec<Range<u64>> {
        let mut found: Vec<Range<u64>> = self
            .damage()
            .iter()
            .filter(|d| d.source == source && d.len > 0)
            .map(|d| d.offset..d.offset.saturating_add(d.len))
            .filter(|d| d.end > at)
            .collect();
        found.sort_unstable_by_key(|d| d.start);
        found.dedup_by(|next, before| {
            let joins = next.start <= before.end;
            if joins {
                before.end = before.end.max(next.end);
            }
            joins
        });
        found
    }
}

/// Whether one of the stretches `damage`, ascending and apart, has a byte of `span`.
fn touches(damage: &[Range<u64>], span: &Range<u64>) -> bool {
    let i = damage.partition_point(|d| d.end <= span.start);
    damage.get(i).is_some_and(|d| d.start < span.end)
}

/// What one owner's blocks of one kind take in a chain.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct LayoutPart {
    pub blocks: u64,
    /// Items or samples the blocks hold or cover, or records.
    pub items: u64,
    /// The blocks' bytes, headers and CRCs included.
    pub bytes: u64,
    /// Bytes of the chunks' heads.
    pub head_bytes: u64,
    /// Bytes per kind of column and codec, in the order met.
    pub columns: Vec<ColumnBytes>,
    /// Blocks found damaged before ([LayoutSpan::damaged]), of the blocks.
    pub damaged: u64,
}

impl LayoutPart {
    fn add(&mut self, span: &LayoutSpan) {
        self.blocks += 1;
        self.items = self.items.saturating_add(span.items);
        self.bytes += span.len;
        self.head_bytes += span.head_bytes;
        self.damaged += u64::from(span.damaged);
        for c in &span.columns {
            match self.columns.iter_mut().find(|h| (h.kind, h.codec) == (c.kind, c.codec)) {
                Some(held) => held.bytes += c.bytes,
                None => self.columns.push(ColumnBytes { param: 0, ..*c }),
            }
        }
    }
}

/// Consecutive spans counted together.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LayoutBucket {
    /// Where its first span starts: [ChainReader::layout_spans] lists its spans from here.
    pub at: BytePlace,
    pub spans: u64,
    pub bytes: u64,
    /// Bytes of its spans that are damaged ([LayoutSpan::damaged]).
    pub damaged_bytes: u64,
    /// Whose its spans are and what, where all are the same; None for a mix.
    pub of: Option<(SpanOwner, SpanKind)>,
}

impl LayoutBucket {
    fn of_span(span: &LayoutSpan) -> Self {
        Self {
            at: span.at,
            spans: 1,
            bytes: span.len,
            damaged_bytes: if span.damaged { span.len } else { 0 },
            of: Some((span.owner, span.kind)),
        }
    }

    /// Add `next`, which follows this one.
    fn join(&mut self, next: &Self) {
        self.spans += next.spans;
        self.bytes += next.bytes;
        self.damaged_bytes += next.damaged_bytes;
        self.of = self.of.filter(|of| next.of == Some(*of));
    }
}

/// A chain's bytes counted, filled by [ChainReader::fold_layout].
///
/// Its size is bounded by the tracks and [LAYOUT_BUCKETS_MAX], whatever the chain's length.
#[derive(Debug, Clone)]
pub struct LayoutFold {
    buckets_max: usize,
    /// Spans per bucket, the last one's fewer: doubled each time the buckets are full
    per: u64,
    buckets: Vec<LayoutBucket>,
    parts: BTreeMap<(SpanOwner, SpanKind), LayoutPart>,
    /// Bytes that are no block, with no block after them yet: a chain being written may still write there
    tail: Vec<LayoutSpan>,
    /// Where the next step starts; None when the chain's end was reached
    next: Option<BytePlace>,
    /// Where the end of the chain was
    end: BytePlace,
}

impl LayoutFold {
    /// A count of nothing yet, of at most `buckets_max` buckets (2 to [LAYOUT_BUCKETS_MAX]).
    pub fn new(buckets_max: usize) -> Self {
        Self {
            buckets_max: buckets_max.clamp(2, LAYOUT_BUCKETS_MAX),
            per: 1,
            buckets: Vec::new(),
            parts: BTreeMap::new(),
            tail: Vec::new(),
            next: Some(BytePlace::default()),
            end: BytePlace::default(),
        }
    }

    /// Whether the last step reached the end of the chain.
    pub const fn is_done(&self) -> bool {
        self.next.is_none()
    }

    /// The buckets in file order: every span before [Self::tail] is in exactly one.
    pub fn buckets(&self) -> &[LayoutBucket] {
        &self.buckets
    }

    /// What each owner's spans of each kind take, before [Self::tail].
    pub fn parts(&self) -> impl Iterator<Item = (SpanOwner, SpanKind, &LayoutPart)> {
        self.parts.iter().map(|((owner, kind), part)| (*owner, *kind, part))
    }

    /// The bytes after the last good block so far, no block themselves, in no bucket and no part.
    pub fn tail(&self) -> &[LayoutSpan] {
        &self.tail
    }

    /// The bytes counted, the tail's too: those of the whole chain once [Self::is_done].
    pub fn bytes(&self) -> u64 {
        self.buckets.iter().map(|b| b.bytes).chain(self.tail.iter().map(|s| s.len)).sum()
    }

    /// Where the next step starts: past the end reached, over the bytes that were no block then.
    fn start(&mut self) -> BytePlace {
        if let Some(next) = self.next {
            return next;
        }
        let from = self.tail.first().map_or(self.end, |s| s.at);
        self.tail.clear();
        self.next = Some(from);
        from
    }

    /// Count the step `step`, from [Self::start].
    fn take(&mut self, step: LayoutSpans, mut each: impl FnMut(&LayoutSpan)) {
        for span in step.spans {
            self.end = BytePlace { offset: span.end(), ..span.at };
            if span.kind.is_block() {
                for s in std::mem::take(&mut self.tail) {
                    self.count(&s);
                    each(&s);
                }
                self.count(&span);
                each(&span);
                continue;
            }
            // one stretch a step's end cut in two
            match self.tail.last_mut() {
                Some(t) if t.kind == span.kind && t.at.source == span.at.source && t.end() == span.at.offset && t.piece == span.piece => {
                    t.len += span.len;
                }
                _ => self.tail.push(span),
            }
        }
        self.next = step.next;
    }

    fn count(&mut self, span: &LayoutSpan) {
        self.parts.entry((span.owner, span.kind)).or_default().add(span);
        let one = LayoutBucket::of_span(span);
        if let Some(last) = self.buckets.last_mut().filter(|b| b.spans < self.per) {
            last.join(&one);
            return;
        }
        if self.buckets.len() >= self.buckets_max {
            self.halve();
            // an odd number of buckets leaves the last one half full
            if let Some(last) = self.buckets.last_mut().filter(|b| b.spans < self.per) {
                last.join(&one);
                return;
            }
        }
        self.buckets.push(one);
    }

    /// Join the buckets two by two.
    fn halve(&mut self) {
        self.per = self.per.saturating_mul(2);
        self.buckets = self
            .buckets
            .chunks(2)
            .filter_map(|pair| {
                let (first, rest) = pair.split_first()?;
                let mut joined = *first;
                for b in rest {
                    joined.join(b);
                }
                Some(joined)
            })
            .collect();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn span(i: u64, kind: SpanKind) -> LayoutSpan {
        LayoutSpan::bare(BytePlace { source: 0, offset: i * 10 }, 10, kind)
    }

    fn step(spans: Vec<LayoutSpan>, next: Option<u64>) -> LayoutSpans {
        LayoutSpans { spans, next: next.map(|offset| BytePlace { source: 0, offset }) }
    }

    /// However many spans are counted, the buckets stay within their bound, in order, and hold every one.
    #[test]
    fn a_fold_keeps_its_buckets_bounded() {
        for (buckets_max, spans) in [(2, 1), (2, 1000), (3, 1000), (5, 999), (8, 8), (8, 9)] {
            let mut fold = LayoutFold::new(buckets_max);
            fold.take(step((0..spans).map(|i| span(i, SpanKind::Index)).collect(), None), |_| ());
            assert!(fold.buckets().len() <= buckets_max, "{buckets_max} buckets of {spans}: {}", fold.buckets().len());
            assert_eq!(fold.bytes(), spans * 10);
            let mut at = 0;
            for b in fold.buckets() {
                assert_eq!(b.at.offset, at, "each starts where the one before ends");
                at += b.bytes;
            }
            assert_eq!(fold.buckets().iter().map(|b| b.spans).sum::<u64>(), spans);
        }
    }

    /// A bucket of one kind says so; a mix says none.
    #[test]
    fn a_bucket_names_what_all_its_spans_are() {
        let mut fold = LayoutFold::new(2);
        let kinds = [SpanKind::Index, SpanKind::Index, SpanKind::Index, SpanKind::Records];
        fold.take(step((0..).zip(kinds).map(|(i, k)| span(i, k)).collect(), None), |_| ());
        let of: Vec<_> = fold.buckets().iter().map(|b| b.of).collect();
        assert_eq!(of, [Some((SpanOwner::Unknown, SpanKind::Index)), None]);
    }

    /// Bytes that are no block count only once a block follows them: at the end they are looked at again.
    #[test]
    fn a_tail_is_read_again_until_a_block_follows() {
        let mut fold = LayoutFold::new(8);
        fold.take(step(vec![span(0, SpanKind::Index), span(1, SpanKind::Blank)], Some(20)), |_| ());
        assert_eq!(fold.start().offset, 20, "the walk goes on");
        fold.take(step(vec![span(2, SpanKind::Blank)], None), |_| ());
        assert_eq!((fold.tail().len(), fold.bytes()), (1, 30), "one stretch, counted in the bytes");
        assert_eq!(fold.start().offset, 10, "from the start of the tail");
        assert!(!fold.is_done(), "a step that fails here is taken again from the same place");
        assert_eq!((fold.start().offset, fold.bytes()), (10, 10));
        fold.take(
            step(vec![span(1, SpanKind::Index), span(2, SpanKind::Damaged), span(3, SpanKind::Index)], None),
            |_| (),
        );
        assert_eq!(fold.tail(), []);
        assert_eq!((fold.bytes(), fold.parts().count()), (40, 2), "the damage is a part of its own");
        assert_eq!(fold.start().offset, 40, "past the end");
    }

    #[test]
    fn a_span_touches_the_damage_it_shares_a_byte_with() {
        let damage = [10..20, 30..40];
        let hits: Vec<u64> = (0..5).filter(|i| touches(&damage, &(i * 10..i * 10 + 10))).collect();
        assert_eq!(hits, [1, 3]);
    }
}
