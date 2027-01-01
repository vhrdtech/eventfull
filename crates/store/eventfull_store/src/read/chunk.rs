//! A chunk block parsed once, and its items decoded into columns for reads that hand items out in order.
//!
//! [ParsedChunk::parse] checks a block (every CRC: [Block::read]) or salvages it, and parses its times and payload
//! columns in place over its bytes. A [ChunkCache](crate::ChunkCache) keeps chunks in this form, so a chunk it holds
//! is checked once however many snapshots read it. Items are decoded a group of 128 at a time; payloads are walked
//! in order where a read takes a run of them, each group of lengths unpacked once.
//!
//! The times of each ordinal-aligned block of [GROUP] items and of 16 items (count, first and last start, latest end
//! and flags OR: [GroupSum], [BlockSums]) are summed once, at the first read that asks, and kept with the parsed chunk,
//! so a cut of the segments that needs a block of 16 items or more reads no item
//! ([EventReads::segments](super::EventReads::segments)); they take about 2.3 bytes an item, counted held. The sums of
//! 128 are also kept apart from the chunk bodies ([group_sums](super::group_sums)), so a cut of those blocks needs no
//! body once the chunk was parsed or sealed.
//! The chunk's own groups of 128 count from its first item: their headers hold the first start and the flags OR,
//! and a bound of the durations, not the latest end, and they line up with ordinal blocks only when the chunk's first
//! item is a multiple of 128; the sums are made from the decoded groups instead.

use std::ops::Range;
use std::sync::{Arc, OnceLock};

use eventfull_time::TickSpan;
use ww_tape::bitpack::GROUP;
use ww_tape::payloads::{Payloads, PayloadsError};
use ww_tape::times::{EventTimes, RelationColumn, StoredRelations, TimesError};
use ww_tape::{Block, BlockKind, ChunkHead, ColumnKind, ColumnSpec, FlagRuns, FlagRunsError};

use super::group_sums::ChunkSums;
use super::{EventItem, overlaps};
use crate::error::{CodecError, StoreError};
use crate::marks::Marks;
use crate::read_times;

/// The shift of the finer blocks whose sums a parsed chunk keeps: 16 items, 8 to a group.
pub(crate) const FINE_SHIFT: u32 = 4;
/// Items of a finer block.
const FINE: usize = 1 << FINE_SHIFT;

/// The sums of the ordinal-aligned blocks of [GROUP] and of [FINE] items of `t`, whose first item is at ordinal
/// `first_item`.
fn sum_blocks(t: &EventTimes<'_>, first_item: u64) -> BlockSums {
    let skew = (first_item % FINE as u64) as usize;
    let mut fines = vec![GroupSum::default(); (skew + t.len()).div_ceil(FINE)];
    let (mut starts, mut ends, mut flags) = ([0i64; GROUP], [0i64; GROUP], [0u32; GROUP]);
    for k in 0..t.len().div_ceil(GROUP) {
        let n = t.decode_group_ends(k, &mut ends);
        t.starts().decode_group(k, &mut starts);
        match t.flags() {
            Some(f) => {
                f.decode_group(k, &mut flags);
            }
            None => flags = [0; GROUP],
        }
        let items = starts.iter().zip(&ends).zip(&flags).take(n).enumerate();
        for (j, ((&start, &end), &flag)) in items {
            let sum = fines.get_mut((skew + k * GROUP + j) / FINE).expect("a sum per block the items reach");
            *sum = GroupSum::join(
                *sum,
                GroupSum {
                    first: start,
                    last: start,
                    latest_end: end.max(start),
                    flags: flag,
                    count: 1,
                },
            );
        }
    }
    // the fines from the one holding `first_item`, each inside one group
    let (fine0, group0) = (first_item >> FINE_SHIFT, first_item / GROUP as u64);
    let mut groups =
        vec![GroupSum::default(); ((fine0 + fines.len() as u64) * FINE as u64).div_ceil(GROUP as u64) as usize - group0 as usize];
    for (f, sum) in fines.iter().enumerate() {
        let g = (((fine0 + f as u64) << FINE_SHIFT) / GROUP as u64 - group0) as usize;
        let at = groups.get_mut(g).expect("a group per fine block");
        *at = GroupSum::join(*at, *sum);
    }
    BlockSums {
        at: first_item,
        groups: groups.into_boxed_slice(),
        fines: fines.into_boxed_slice(),
    }
}

/// The sums of the ordinal-aligned blocks of [GROUP] items of a chunk whose items, from ordinal `first_item`, have
/// starts `starts`, ends `ends` and flags `flags`: what a writer keeps when it seals the chunk.
pub(crate) fn group_sums_of(first_item: u64, starts: &[i64], ends: &[i64], flags: &[u32]) -> ChunkSums {
    let group0 = first_item / GROUP as u64;
    let n = (first_item + starts.len() as u64).div_ceil(GROUP as u64) - group0;
    let mut groups = vec![GroupSum::default(); n as usize];
    for (o, ((&start, &end), &flag)) in (first_item..).zip(starts.iter().zip(ends).zip(flags)) {
        let at = groups.get_mut((o / GROUP as u64 - group0) as usize).expect("a sum per group the items reach");
        *at = GroupSum::join(
            *at,
            GroupSum {
                first: start,
                last: start,
                latest_end: end.max(start),
                flags: flag,
                count: 1,
            },
        );
    }
    ChunkSums { first_item, groups: groups.into_boxed_slice() }
}

/// The sums of a chunk's ordinal-aligned blocks of [GROUP] and of [FINE] items, made for one first item: each list
/// from the block holding the chunk's first item, the parts in the chunk of the blocks at its ends.
pub(crate) struct BlockSums {
    at: u64,
    groups: Box<[GroupSum]>,
    fines: Box<[GroupSum]>,
}

impl BlockSums {
    /// The sums of the blocks of `1 << shift` items ([GROUP] or [FINE]), the first holding the chunk's first item.
    pub(crate) fn of(&self, shift: u32) -> &[GroupSum] {
        if shift == FINE_SHIFT {
            &self.fines
        } else {
            debug_assert_eq!(1 << shift, GROUP, "groups or fines");
            &self.groups
        }
    }

    /// Bytes of the sums of the blocks of `1 << shift` items ([GROUP] or [FINE]).
    pub(crate) fn bytes_of(&self, shift: u32) -> usize {
        size_of_val(self.of(shift))
    }

    /// The sums of the blocks of [GROUP] items, as the store apart from the chunk bodies keeps them.
    pub(crate) fn chunk_sums(&self) -> ChunkSums {
        ChunkSums { first_item: self.at, groups: self.groups.clone() }
    }

    /// Bytes they take for a chunk of `items` items: what the parsed chunk counts held before they are made.
    fn bytes(items: usize) -> usize {
        (items / FINE + items / GROUP + 4) * size_of::<GroupSum>()
    }
}

/// The columns of a chunk block, parsed over its bytes.
struct Columns<'b> {
    /// The chunk itself, its relation columns checked against a track's relations on each read
    chunk: ww_tape::Chunk<'b>,
    /// Each relation column, by relation place, opened once: every group record checked, a column in the starts
    /// codec never decreasing
    relations: Vec<(u16, Result<RelationColumn<'b>, TimesError>)>,
    head: ChunkHead,
    times: Result<EventTimes<'b>, TimesError>,
    /// None when the chunk has no payload columns: every payload is empty
    payloads: Result<Option<Payloads<'b>>, PayloadsError>,
    /// The payloads' bytes, decoded: an lz4 column's decoded length, a raw one's length
    payload_bytes: usize,
    /// The bytes an lz4 payloads column decodes to; 0 for a raw one or none
    lz4_bytes: usize,
    /// A series chunk's samples column, and whether a salvage left bytes of it bad; None for an events chunk or a
    /// series one without the column
    samples: Option<(ww_tape::chunk::Column<'b>, bool)>,
    /// A series chunk's flag runs, checked, no run for one without the column; None for an events chunk and for a
    /// column a salvage left bytes of bad
    flag_runs: Option<Result<FlagRuns<'b>, FlagRunsError>>,
}

/// A block read from its bytes, checked or salvaged.
#[derive(yoke::Yokeable)]
struct Views<'b> {
    /// None for a block that is not a chunk this reader reads
    columns: Option<Columns<'b>>,
    /// False for a block a salvage took: its items may be suspect
    intact: bool,
}

/// A chunk block, checked (or salvaged) once and its columns parsed in place over its bytes, held side by side.
pub(crate) struct ParsedChunk {
    /// The columns, parsed over the block's bytes: the block's own, or the piece in memory holding it
    views: yoke::Yoke<Views<'static>, Arc<[u8]>>,
    /// Bytes of the block
    len: usize,
    /// The sums of its ordinal-aligned blocks, for the chunk's first item they were made for
    sums: OnceLock<BlockSums>,
    /// Whether decoding its items is marked, as its parse was
    marks: Marks,
}

/// The times of the items of one ordinal-aligned block of [GROUP] items in a chunk, or of its part in the chunk.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) struct GroupSum {
    pub first: i64,
    pub last: i64,
    /// The latest end, no earlier than a start
    pub latest_end: i64,
    pub flags: u32,
    /// Items held, 0 for none
    pub count: u32,
}

impl GroupSum {
    /// The sum of `a` and of `b`, whose items follow `a`'s.
    pub(crate) fn join(a: Self, b: Self) -> Self {
        match (a.count, b.count) {
            (0, _) => b,
            (_, 0) => a,
            _ => Self {
                first: a.first,
                last: b.last,
                latest_end: a.latest_end.max(b.latest_end),
                flags: a.flags | b.flags,
                count: a.count + b.count,
            },
        }
    }
}

impl core::fmt::Debug for ParsedChunk {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("ParsedChunk")
            .field("bytes", &self.bytes_len())
            .field("intact", &self.is_intact())
            .finish_non_exhaustive()
    }
}

impl ParsedChunk {
    /// Check block `bytes` and parse its columns; a block that fails its check is salvaged with `salvage`. None when
    /// it doesn't read.
    pub(crate) fn parse(bytes: Arc<[u8]>, (salvage, marks): (bool, Marks)) -> Option<Self> {
        let all = 0..bytes.len();
        Self::parse_in(bytes, all, (salvage, marks))
    }

    /// The block at `at` in `piece`, bytes already in memory, checked and parsed where it lies: nothing is copied,
    /// the parse borrows the piece. A block that fails its check is salvaged with `salvage`. None when it doesn't read.
    pub(crate) fn parse_in(piece: Arc<[u8]>, at: Range<usize>, (salvage, marks): (bool, Marks)) -> Option<Self> {
        read_times::parse(marks, || {
            let parsed = Self::parse_window(piece, at, (salvage, marks));
            let items = parsed.as_ref().and_then(Self::head).map_or(0, |h| u64::from(h.count));
            (parsed, items)
        })
    }

    /// [Self::parse] without counting its time.
    fn parse_untimed(bytes: Arc<[u8]>, (salvage, marks): (bool, Marks)) -> Option<Self> {
        let all = 0..bytes.len();
        Self::parse_window(bytes, all, (salvage, marks))
    }

    /// The block at `at` in `bytes`, parsed where it lies.
    fn parse_window(bytes: Arc<[u8]>, at: Range<usize>, (salvage, marks): (bool, Marks)) -> Option<Self> {
        let len = at.len();
        yoke::Yoke::try_attach_to_cart(bytes, |all: &[u8]| {
            let b = all.get(at).ok_or(())?;
            let block = match Block::read(b) {
                Ok(block) => block,
                Err(_) if salvage => Block::salvage(b).map_err(|_e| ())?,
                Err(_) => return Err(()),
            };
            Ok(views(&block))
        })
        .ok()
        .map(|views| Self { views, len, sums: OnceLock::new(), marks })
    }

    /// `bytes` as a block that is not a chunk, not checked: for tests of what holds chunks.
    #[cfg(test)]
    pub(crate) fn bare(bytes: Arc<[u8]>) -> Self {
        let len = bytes.len();
        let views = yoke::Yoke::attach_to_cart(bytes, |_b: &[u8]| Views { columns: None, intact: true });
        Self { views, len, sums: OnceLock::new(), marks: Marks::On }
    }

    fn views(&self) -> &Views<'_> {
        self.views.get()
    }

    /// Whether decoding its items is marked.
    pub(crate) fn marks(&self) -> Marks {
        self.marks
    }

    /// Bytes of the block.
    pub(crate) fn bytes_len(&self) -> usize {
        self.len
    }

    /// Bytes an lz4 payloads column decoded to, held beside the block; 0 for a raw one or none.
    pub(crate) fn lz4_bytes(&self) -> usize {
        self.views().columns.as_ref().map_or(0, |c| c.lz4_bytes)
    }

    /// Bytes it holds: the block's, its decoded payloads' and its block sums', made or not. What a cache or a parse
    /// budget counts.
    pub(crate) fn held_bytes(&self) -> usize {
        let sums = self.times().and_then(Result::ok).map_or(0, |t| BlockSums::bytes(t.len()));
        self.bytes_len() + self.lz4_bytes() + sums
    }

    /// False for a block a salvage took.
    pub(crate) fn is_intact(&self) -> bool {
        self.views().intact
    }

    /// The chunk's head; None for a block that is not a chunk.
    pub(crate) fn head(&self) -> Option<ChunkHead> {
        self.views().columns.as_ref().map(|c| c.head)
    }

    /// A copy of the chunk's columns as they are stored; None for a block that is not a chunk.
    pub(crate) fn columns_owned(&self) -> Option<Vec<(ColumnSpec, Vec<u8>)>> {
        let chunk = &self.views().columns.as_ref()?.chunk;
        let spec = |c: &ww_tape::chunk::Column<'_>| ColumnSpec { kind: c.kind, codec: c.codec, param: c.param, len: c.bytes.len() };
        Some(chunk.columns().map(|c| (spec(&c), c.bytes.to_vec())).collect())
    }

    /// The times column; None for a block that is not a chunk.
    pub(crate) fn times(&self) -> Option<Result<&EventTimes<'_>, TimesError>> {
        self.views().columns.as_ref().map(|c| c.times.as_ref().map_err(|e| *e))
    }

    /// The items from number `from` on that have a flag of `bits`: number, start, end and flags of each. None where the times do
    /// not read.
    pub(crate) fn flagged(&self, from: u64, bits: u32) -> Option<Vec<(u64, i64, i64, u32)>> {
        let first_item = self.head()?.first_item.get();
        let times = self.times()?.ok()?;
        let mut out = Vec::new();
        let Some(all_flags) = times.flags() else { return Some(out) };
        let (mut starts, mut ends, mut flags) = ([0i64; GROUP], [0i64; GROUP], [0u32; GROUP]);
        for k in 0..times.len().div_ceil(GROUP) {
            all_flags.decode_group(k, &mut flags);
            if flags.iter().all(|f| f & bits == 0) {
                continue;
            }
            let n = times.decode_group_ends(k, &mut ends);
            times.starts().decode_group(k, &mut starts);
            let numbers = first_item.saturating_add((k * GROUP) as u64)..;
            let items = numbers.zip(starts.iter().zip(&ends).zip(&flags).take(n));
            let items = items.filter(|(number, (_, flags))| *number >= from && *flags & bits != 0);
            out.extend(items.map(|(number, ((start, end), flags))| (number, *start, *end, *flags)));
        }
        Some(out)
    }

    /// The block sums when a read made them; makes none.
    pub(crate) fn block_sums_made(&self) -> Option<&BlockSums> {
        self.sums.get()
    }

    /// The sums of the chunk's ordinal-aligned blocks with its first item at ordinal `first_item`; made once and kept.
    /// None for a block that is not an events chunk, or when they were made for another first item.
    pub(crate) fn block_sums(&self, first_item: u64) -> Option<&BlockSums> {
        let t = self.times()?.ok()?;
        let sums = self.sums.get_or_init(|| sum_blocks(t, first_item));
        (sums.at == first_item).then_some(sums)
    }

    /// A series chunk's samples column and whether its bytes may be wrong (a salvage left some bad); None for a block
    /// that is not a chunk or a chunk without the column.
    pub(crate) fn samples(&self) -> Option<(ww_tape::chunk::Column<'_>, bool)> {
        self.views().columns.as_ref().and_then(|c| c.samples)
    }

    /// A series chunk's flag runs, no run when no sample is flagged; None for a block that is no series chunk, or whose
    /// flags column a salvage left bytes of bad.
    pub(crate) fn flag_runs(&self) -> Option<Result<FlagRuns<'_>, FlagRunsError>> {
        self.views().columns.as_ref().and_then(|c| c.flag_runs)
    }

    /// Whether it is a levels chunk with its columns, the directory whole: a salvage may have left bytes of its frame or
    /// its stretches bad, which its reader tells per signal.
    pub(crate) fn has_levels(&self) -> bool {
        self.chunk().is_some_and(|chunk| {
            let column = |i, kind| chunk.column(i).filter(|c| c.kind == kind);
            chunk.head().kind == BlockKind::Levels
                && column(0, ColumnKind::LEVEL_FRAME).is_some()
                && column(1, ColumnKind::LEVEL_DIRECTORY).is_some_and(|d| !chunk.column_damaged(&d))
                && column(2, ColumnKind::LEVEL_STRETCHES).is_some()
        })
    }

    /// The chunk itself, checked or salvaged; None for a block of anything else.
    pub(crate) fn chunk(&self) -> Option<ww_tape::Chunk<'_>> {
        self.views().columns.as_ref().map(|c| c.chunk)
    }

    /// The values of relation `relation` (its place in the track's relations) of a track keeping `stored`: None for
    /// a block that is not a chunk, inside None for a relation without a column. The chunk's relation columns are
    /// checked against `stored` first; a salvaged chunk's column may hold suspect items.
    pub(crate) fn relation(&self, stored: StoredRelations, relation: u16) -> Option<Result<Option<&RelationColumn<'_>>, TimesError>> {
        self.views().columns.as_ref().map(|c| {
            stored.check(&c.chunk)?;
            c.relations
                .iter()
                .find(|(r, _)| *r == relation)
                .map(|(_, col)| col.as_ref().map_err(|e| *e))
                .transpose()
        })
    }

    /// The payload columns (None inside: the chunk has none); None for a block that is not a chunk.
    pub(crate) fn payloads(&self) -> Option<Result<Option<&Payloads<'_>>, PayloadsError>> {
        self.views().columns.as_ref().map(|c| c.payloads.as_ref().map(Option::as_ref).map_err(|e| *e))
    }
}

/// Bytes of a chunk block from which a read of its times fetches only the head and the segments of its time columns
/// ([ChunkTimes::from_prefix]): two payload segments. A smaller block costs about what such a prefix does, and is read
/// whole.
pub(crate) const TIMES_PREFIX_FROM_BYTES: usize = 2 << ww_tape::chunk::SEGMENT_SHIFT;

/// The id of the blocks [ChunkTimes] makes: they are never written, only parsed where they are made.
const TIMES_BLOCK_ID: ww_tape::BlockId = ww_tape::BlockId::new(ww_tape::SessionTag::writable(1), 0);

/// Whether a column of an events chunk holds its items' times: what [ChunkTimes] keeps.
pub(crate) fn is_time_column(kind: ColumnKind) -> bool {
    matches!(kind, ColumnKind::Starts | ColumnKind::Ends | ColumnKind::Flags)
}

/// An events chunk's head and times without its payloads: its time columns, checked, copied into a block of their own
/// and parsed there. Made from a chunk's checked body, or read from a prefix of its block without its payload bytes,
/// and kept apart from the bodies, so a read of item times needs no payload (CORE-149).
#[derive(Debug)]
pub(crate) struct ChunkTimes(ParsedChunk);

impl ChunkTimes {
    /// The time columns of `chunk`, a chunk checked whole or by prefix, in a block of their own; None for a chunk that
    /// is not an events chunk or whose times don't read.
    fn of(chunk: &ww_tape::Chunk<'_>, marks: Marks) -> Option<Self> {
        let head = chunk.head();
        if head.kind != ww_tape::BlockKind::Events {
            return None;
        }
        let columns: Vec<(ColumnSpec, &[u8])> = chunk
            .columns()
            .filter(|c| is_time_column(c.kind))
            .map(|c| (ColumnSpec { kind: c.kind, codec: c.codec, param: c.param, len: c.bytes.len() }, c.bytes))
            .collect();
        let specs: Vec<ColumnSpec> = columns.iter().map(|c| c.0).collect();
        let mut block = vec![0u8; ww_tape::chunk::chunk_len(&head, &specs, 0)];
        let len = ww_tape::chunk::write_chunk(&mut block, TIMES_BLOCK_ID, &head, &columns, 0).ok()?;
        block.truncate(len);
        let parsed = ParsedChunk::parse_untimed(Arc::from(block), (false, marks))?;
        parsed.times()?.ok()?;
        Some(Self(parsed))
    }

    /// The times of `body`, an intact chunk's block parsed, apart from its payloads. None for a salvaged chunk, a
    /// block that is not an events chunk, or one whose times take half its bytes or more: its body is as cheap to
    /// keep.
    pub(crate) fn of_body(body: &ParsedChunk) -> Option<Self> {
        let v = body.views();
        let c = v.columns.as_ref().filter(|_| v.intact)?;
        let times = Self::of(&c.chunk, body.marks)?;
        (2 * times.held_bytes() < body.held_bytes()).then_some(times)
    }

    /// The times read from `prefix`, the first bytes of a chunk's block that [ww_tape::chunk::prefix_len] gives for its
    /// time columns: the head and each payload segment it holds checked. None when it doesn't read.
    pub(crate) fn from_prefix(prefix: &[u8], marks: Marks) -> Option<Self> {
        read_times::parse(marks, || {
            let times = ww_tape::Chunk::read_prefix(prefix).ok().and_then(|chunk| Self::of(&chunk, marks));
            let items = times.as_ref().map_or(0, |t| t.times().len() as u64);
            (times, items)
        })
    }

    /// The chunk's head.
    pub(crate) fn head(&self) -> ChunkHead {
        self.0.head().expect("made from a chunk")
    }

    /// The times column.
    pub(crate) fn times(&self) -> &EventTimes<'_> {
        match self.0.times() {
            Some(Ok(t)) => t,
            _ => unreachable!("made only where the times read"),
        }
    }

    /// The sums of the chunk's ordinal-aligned blocks, as [ParsedChunk::block_sums] gives them.
    pub(crate) fn block_sums(&self, first_item: u64) -> Option<&BlockSums> {
        self.0.block_sums(first_item)
    }

    /// Bytes it holds, its block sums counted made or not: what a cache counts.
    pub(crate) fn held_bytes(&self) -> usize {
        self.0.held_bytes()
    }
}

/// The views of `block`: its chunk's columns, parsed as checked or salvaged.
fn views<'b>(block: &Block<'b>) -> Views<'b> {
    let intact = block.is_intact();
    let columns = block.chunk().map(|chunk| {
        let lz4_bytes = lz4_bytes(&chunk);
        Columns {
            chunk,
            head: chunk.head(),
            times: if intact {
                EventTimes::read(&chunk)
            } else {
                EventTimes::salvage(&chunk)
            },
            payloads: if intact {
                Payloads::read(&chunk)
            } else {
                Payloads::salvage(&chunk)
            },
            payload_bytes: match chunk.columns().find(|c| c.kind == ww_tape::ColumnKind::Payloads) {
                Some(c) if c.codec == ww_tape::Codec::LZ4 => lz4_bytes,
                Some(c) => c.bytes.len(),
                None => 0,
            },
            lz4_bytes,
            relations: open_relations(&chunk, intact),
            samples: chunk
                .columns()
                .find(|c| c.kind == ww_tape::ColumnKind::Samples)
                .map(|c| (c, !intact && chunk.column_damaged(&c))),
            flag_runs: flag_runs(&chunk, intact),
        }
    });
    Views { columns, intact }
}

/// The flag runs of `chunk`, a series chunk whose column a salvage (not `intact`) left whole.
pub(super) fn flag_runs<'b>(chunk: &ww_tape::Chunk<'b>, intact: bool) -> Option<Result<FlagRuns<'b>, FlagRunsError>> {
    let bad = || chunk.find(ColumnKind::Flags, 0).is_some_and(|c| chunk.column_damaged(&c));
    (chunk.head().kind == BlockKind::Series && (intact || !bad())).then(|| chunk.flag_runs())
}

/// Each relation column of `chunk`, opened as the columns it holds say (which track's relations they are is checked
/// on each read): read when `intact`, else salvaged.
fn open_relations<'b>(chunk: &ww_tape::Chunk<'b>, intact: bool) -> Vec<(u16, Result<RelationColumn<'b>, TimesError>)> {
    let relations = || chunk.columns().filter(|c| c.kind == ww_tape::ColumnKind::Relation);
    // a param past the 16 relations a track holds has no bit: the check refuses its column
    let present = relations().fold(0u16, |m, c| m | 1u16.checked_shl(u32::from(c.param)).unwrap_or(0));
    let held = StoredRelations {
        stored: ww_tape::RelationSet::from_bits(present),
        monotone: ww_tape::RelationSet::from_bits(0),
    };
    relations()
        .map(|c| {
            let opened = if intact {
                RelationColumn::read(chunk, held, c.param)
            } else {
                RelationColumn::salvage(chunk, held, c.param)
            };
            (c.param, opened.and_then(|col| col.ok_or(TimesError::Relation { relation: c.param })))
        })
        .collect()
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

/// Items a read takes from a run of payloads before walking them in order beats a lookup per item: a lookup unpacks
/// the item's group of lengths, a walk unpacks each group once but steps over every item before the first.
const WALK_PER_ITEM: usize = 32;

/// The payloads of items `at..to` of a chunk, asked in order: walked where the run is long, looked up one by one
/// where it is short.
pub(crate) struct PayloadRun<'p, 'b> {
    payloads: Option<&'p Payloads<'b>>,
    /// The walk and the index of the item it gives next
    walk: Option<(ww_tape::payloads::Iter<'p, 'b>, usize)>,
    /// Payloads may be suspect: the chunk was salvaged
    salvaged: bool,
}

impl<'p, 'b> PayloadRun<'p, 'b> {
    /// The payloads of items `at..to` of `payloads` (None: the chunk has none), of a chunk salvaged or not.
    pub(crate) fn new(payloads: Option<&'p Payloads<'b>>, at: usize, to: usize, salvaged: bool) -> Self {
        let walk = payloads
            .filter(|_| to.saturating_sub(at).saturating_mul(WALK_PER_ITEM) >= at)
            .map(|p| (p.iter(), 0));
        PayloadRun { payloads, walk, salvaged }
    }

    /// Item `i`'s payload and whether it may be wrong; `i` rises from call to call.
    pub(crate) fn get(&mut self, i: usize) -> (&'p [u8], bool) {
        let Some(p) = self.payloads else { return (&[], false) };
        if let Some((walk, next)) = &mut self.walk {
            debug_assert!(i >= *next, "payloads are asked in order: {i} after {next}");
            let item = walk.nth(i - *next);
            *next = i + 1;
            return match item {
                Some(item) => (item.bytes, item.suspect),
                // a salvaged chunk whose payload columns hold fewer items than its times
                None => (&[], true),
            };
        }
        match p.get(i) {
            // an intact chunk's payloads are never suspect
            Some(bytes) => (bytes, self.salvaged && p.is_suspect(i)),
            None => (&[], true),
        }
    }
}

/// Where decoded items go.
pub(crate) trait ItemSink {
    /// Room for `items` more items holding `payload_bytes` more payload bytes.
    fn reserve(&mut self, items: usize, payload_bytes: usize);

    /// Item at place `place` of its chunk.
    fn push(&mut self, place: usize, item: (u64, i64, i64, u32), suspect: bool, payload: &[u8]);
}

impl ItemSink for Vec<EventItem> {
    fn reserve(&mut self, items: usize, _payload_bytes: usize) {
        Self::reserve(self, items);
    }

    fn push(&mut self, _place: usize, item: (u64, i64, i64, u32), suspect: bool, payload: &[u8]) {
        let (ordinal, start, end, flags) = item;
        Self::push(self, EventItem { ordinal, start, end, flags, payload: payload.to_vec(), suspect });
    }
}

/// The items of chunk `parsed` from item `skip` on that overlap `range`, into `out`.
pub(crate) fn read_items(parsed: &ParsedChunk, skip: u64, range: Option<TickSpan>, out: &mut Vec<EventItem>) -> Result<(), StoreError> {
    let from = usize::try_from(skip).unwrap_or(usize::MAX);
    decode_into(parsed, from, range, &|_| true, out)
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
    /// Each item's start and end on its own clock where `starts` and `ends` count another ([Self::map_times]); empty
    /// when they count its own
    own: Vec<(i64, i64)>,
    /// Bytes of the block its decode read, let go after it; 0 for one shared through a cache
    pub(crate) block_bytes: usize,
    /// Bytes its decode decompressed, an lz4 payloads column, let go after it; 0 for a chunk shared through a cache,
    /// which counts them as held
    pub(crate) lz4_bytes: usize,
}

impl ItemColumns {
    /// Items read some other way, as columns, the first at place `first_place`, the others after it.
    pub(crate) fn from_items(items: Vec<EventItem>, first_place: usize) -> Self {
        let mut c = Self::default();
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

    /// Each item's start and end taken to another clock by `to`, their own kept ([Self::own]): an item `to` takes
    /// nowhere is dropped. `to` keeps the order of starts, as a two-way clock map does.
    pub(crate) fn map_times(&mut self, mut to: impl FnMut(i64, i64) -> Option<(i64, i64)>) {
        let mut out = Self {
            block_bytes: self.block_bytes,
            lz4_bytes: self.lz4_bytes,
            ..Self::default()
        };
        let mut from = 0;
        for i in 0..self.len() {
            let item = self.item_at(i);
            let payload = self.payload.get(from..item.payload_end).expect("payload ends rise");
            from = item.payload_end;
            let own = self.own(i).unwrap_or((item.start, item.end));
            let Some((start, end)) = to(item.start, item.end) else { continue };
            out.push(self.place(i), item.ordinal, start, end, item.flags, item.suspect, payload);
            out.own.push(own);
        }
        out.shrink();
        *self = out;
    }

    /// Item `i`'s columns but its payload.
    fn item_at(&self, i: usize) -> Fixed {
        Fixed {
            ordinal: *self.ordinals.get(i).expect("i is within the items"),
            start: *self.starts.get(i).expect("i is within the items"),
            end: *self.ends.get(i).expect("i is within the items"),
            flags: *self.flags.get(i).expect("i is within the items"),
            suspect: *self.suspect.get(i).expect("i is within the items"),
            payload_end: *self.payload_ends.get(i).expect("i is within the items"),
        }
    }

    /// Item `i`'s start and end on its own clock, where [Self::map_times] took them to another; None when not.
    pub(crate) fn own(&self, i: usize) -> Option<(i64, i64)> {
        self.own.get(i).copied()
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
            + self.own.capacity() * size_of::<(i64, i64)>()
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
        self.own.shrink_to_fit();
    }

    /// Bytes the decode that made it allocated and let go: the block read and an lz4 payloads column.
    pub(crate) fn decode_bytes(&self) -> usize {
        self.block_bytes + self.lz4_bytes
    }
}

/// An item's columns of fixed size, of [ItemColumns::item_at].
struct Fixed {
    ordinal: u64,
    start: i64,
    end: i64,
    flags: u32,
    suspect: bool,
    payload_end: usize,
}

impl ItemSink for ItemColumns {
    fn reserve(&mut self, items: usize, payload_bytes: usize) {
        self.reserve_exact(items, payload_bytes);
    }

    fn push(&mut self, place: usize, item: (u64, i64, i64, u32), suspect: bool, payload: &[u8]) {
        let (ordinal, start, end, flags) = item;
        Self::push(self, place, ordinal, start, end, flags, suspect, payload);
    }
}

/// The items of chunk `parsed` from its item `from` on that overlap `range` and whose start `shows`, as columns.
/// Only those items are decoded: an intact chunk is entered at the first item that may overlap `range`, found by
/// binary search where its ends allow, and left at the first starting past it; times are decoded a group at a time
/// and a payload is read only for an item kept. An lz4 payloads column was decoded whole when the chunk was parsed:
/// its bytes count in [ItemColumns::decode_bytes]. Each column is allocated once, for every item up to the first past
/// the range; most of it unused, it is shrunk.
pub(crate) fn decode_items(
    parsed: &ParsedChunk,
    from: usize,
    range: Option<TickSpan>,
    shows: &dyn Fn(i64) -> bool,
) -> Result<ItemColumns, StoreError> {
    let mut out = ItemColumns::default();
    read_times::parse(parsed.marks, || {
        let decoded = decode_into(parsed, from, range, shows, &mut out);
        (decoded, out.len() as u64)
    })?;
    // most of the room unused, items left out or payloads smaller than their share: given back, so a held part
    // counts about what it holds
    if out.bytes() > 2 * out.used_bytes() {
        out.shrink();
    }
    Ok(out)
}

/// The items of chunk `parsed` from its item `from` on that overlap `range` and whose start `shows`, into `out`, see
/// [decode_items].
fn decode_into(
    parsed: &ParsedChunk,
    from: usize,
    range: Option<TickSpan>,
    shows: &dyn Fn(i64) -> bool,
    out: &mut impl ItemSink,
) -> Result<(), StoreError> {
    let v = parsed.views();
    let Some(c) = &v.columns else { return Ok(()) };
    let intact = v.intact;
    let first_item = c.head.first_item;
    let times = match &c.times {
        Ok(t) => t,
        Err(_) if !intact => return Ok(()),
        Err(e) => return Err(StoreError::Codec(CodecError::TimesRead(*e))),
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
    let payloads = match &c.payloads {
        Ok(p) => Some(p.as_ref()),
        Err(_) if !intact => None,
        Err(e) => return Err(StoreError::Codec(CodecError::PayloadsRead(*e))),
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
    // room for every item up to `to`, each with its share of the chunk's payload bytes: an ordered read keeps them
    // all, and no column grows or is copied
    let span = to - at;
    let payload_share = c.payload_bytes.checked_mul(span).map_or(0, |b| b.checked_div(n).unwrap_or(0));
    out.reserve(span, payload_share);
    let mut run = payloads.map(|p| PayloadRun::new(p, at, to, !intact));
    let (mut starts, mut ends, mut flags) = ([0i64; GROUP], [0i64; GROUP], [0u32; GROUP]);
    let mut i = at;
    while i < to {
        let g = i / GROUP;
        let g_from = g * GROUP;
        times.decode_group_ends(g, &mut ends);
        times.starts().decode_group(g, &mut starts);
        match times.flags() {
            Some(f) => {
                f.decode_group(g, &mut flags);
            }
            None => flags = [0; GROUP],
        }
        let times_suspect = !intact && times.is_suspect_group(g);
        let end = (g_from + GROUP).min(to);
        let (lo, hi) = (i - g_from, end - g_from);
        let group_starts = starts.get(lo..hi).expect("a group holds at most GROUP items");
        let group_ends = ends.get(lo..hi).expect("a group holds at most GROUP items");
        let group_flags = flags.get(lo..hi).expect("a group holds at most GROUP items");
        for (j, ((&start, &item_end), &flag)) in (i..end).zip(group_starts.iter().zip(group_ends).zip(group_flags)) {
            if !overlaps(start, item_end, range) || !shows(start) {
                continue;
            }
            let (payload, payload_suspect) = run.as_mut().map_or((&[][..], true), |r| r.get(j));
            out.push(j, (first_item.get() + j as u64, start, item_end, flag), times_suspect || payload_suspect, payload);
        }
        i = end;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use crate::CloseAs;
    use eventfull_core::{Ends, EventsDef, ProducerOwned, RunRecordOwned};
    use eventfull_time::{Clock, ClockKey, ClockOrigin, Rate, Tick};
    use exact_units::Magnitude;
    use shrink_wrap::prelude::UNib32;
    use ww_tape::{TrackDefOwned, TrackKindOwned};
    use ww_version::{FullVersionOwned, VersionOwned};

    use super::*;
    use crate::{ReadMode, RunOptions};

    /// One chunk of 1000 spans with payloads of 0 to 6 bytes and flags, read back from a closed run.
    fn chunk() -> ParsedChunk {
        let root = tempfile::tempdir().expect("scratch");
        let rec = RunRecordOwned {
            producer: ProducerOwned {
                id: "t".into(),
                version: FullVersionOwned::new("x".into(), VersionOwned::new(0, 1, 0)),
                git_sha: "0".into(),
            },
            settings: None,
            inputs: vec![],
            covers: None,
            application: None,
            aliases: Vec::new(),
            covers_parts: Vec::new(),
        };
        let def = TrackDefOwned {
            number: ww_tape::TrackNum::new(1),
            key: ww_tape::track_key(0xabc, &[ww_tape::Segment::Name("rx")]),
            clock: ww_tape::ClockNum::new(1),
            dimensions: vec![],
            items: ww_tape::ItemsOwned::WireWeaver {
                api: FullVersionOwned::new("test_api".into(), VersionOwned::new(1, 0, 0)),
                bundle: vec![],
                path: vec![UNib32(1)],
                keys: vec![],
                item: None,
                wire: Some(ww_tape::WireVersion::new(1, 0)),
            },
            label: "rx".into(),
            repeat: ww_tape::TrackRepeat::Stream,
            kind: TrackKindOwned::Events(EventsDef { ends: Ends::Spans, flags: true }),
            owner: [0; 32],
            relations: Vec::new(),
            defined_twice: false,
        };
        let mut o = RunOptions::deterministic();
        o.chunk_items = 1000;
        o.window = 0;
        let mut w = crate::project::unit_projects::Alone::begin(root.path(), &rec, o);
        let c =
            Clock::with_tick_resolution(ClockKey(0x4057), ClockOrigin::Boot, Rate::new(Magnitude::pow10(9)), "h".into()).expect("clock");
        w.add_clock(&c).expect("clock");
        let mut ev = w.add_events_track(&def).expect("track");
        for i in 0..1000i64 {
            let payload: Vec<u8> = (0..i % 7).map(|k| (i + k) as u8).collect();
            ev.push(Tick(i * 10), Tick(i * 10 + (i % 5) * 15), (i % 3) as u32, &payload).expect("push");
        }
        drop(ev);
        let path = w.path.clone();
        let id = w.close(CloseAs::Closed);
        let r = crate::RunReader::open(&path, id, ReadMode::Prefix).expect("open").events;
        let c = *r.chunks(crate::describe::track_def_id(&def)).unwrap().first().expect("a chunk");
        let mut buf = Vec::new();
        r.chunk_bytes(&c, &mut buf).expect("bytes");
        ParsedChunk::parse(Arc::from(buf), (false, Marks::On)).expect("a good chunk")
    }

    #[test]
    fn flagged_items_are_those_with_a_bit_asked_for() {
        let chunk = chunk();
        let first = chunk.head().expect("a chunk").first_item.get();
        for (from, bits) in [(0u64, 1u32), (0, 3), (130, 2), (999, 1), (1000, 3), (0, 4)] {
            let expect: Vec<_> = (from..1000)
                .map(|n| (n, i64::try_from(n).expect("below 1000")))
                .filter(|(_, i)| (i % 3) as u32 & bits != 0)
                .map(|(n, i)| (first + n, i * 10, i * 10 + (i % 5) * 15, (i % 3) as u32))
                .collect();
            assert_eq!(chunk.flagged(first + from, bits), Some(expect), "{bits} from {from}");
        }
    }

    /// The items from `from` on that overlap `range`, decoded one by one.
    fn naive(p: &ParsedChunk, from: usize, range: Option<TickSpan>) -> Vec<EventItem> {
        let times = p.times().expect("a chunk").expect("times");
        let payloads = p.payloads().expect("a chunk").expect("payloads").expect("payload columns");
        (from..times.len())
            .filter(|i| overlaps(times.start(*i), times.end(*i), range))
            .map(|i| EventItem {
                ordinal: i as u64,
                start: times.start(i),
                end: times.end(i),
                flags: times.flag(i),
                payload: payloads.get(i).expect("a payload").to_vec(),
                suspect: false,
            })
            .collect()
    }

    /// Decoding by group, payloads walked or looked up, gives what an item-by-item decode gives.
    #[test]
    fn a_decode_by_group_gives_the_items_one_by_one() {
        let p = chunk();
        let span = |a: i64, b: i64| TickSpan::new(Tick(a), Tick(b));
        let ranges = [
            None,
            span(1275, 1300),
            span(1280, 1280),
            span(0, 9000),
            span(5000, 20_000),
            span(-5, 3),
        ];
        for from in [0usize, 1, 127, 128, 129, 500, 999, 1000] {
            for range in ranges {
                let got = decode_items(&p, from, range, &|_| true).expect("decode");
                let got: Vec<EventItem> = (0..got.len()).map(|i| got.item(i)).collect();
                assert_eq!(got, naive(&p, from, range), "from {from}, range {range:?}");
            }
        }
    }
}
