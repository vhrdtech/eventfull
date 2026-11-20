//! What a read stands on, for a debug overlay and for tests (P2555#19nov-1515b): the chunks of a range with their
//! places, items, bytes, state and the bytes they hold in memory; the stretches of it that are unread, lost or
//! damaged; the blocks of each summary level over it with what is held of them and when a read last took them
//! (CORE-96); and which store level a segment or a column was answered from. An explain reads nothing: it answers from the chunk directory, the verdict
//! table every read records in, and what the reads already hold parsed, so asking it changes no read count, no
//! verdict and nothing a cache holds.
//!
//! Lists are cut at [EXPLAIN_CHUNKS_MAX] and [EXPLAIN_STRETCHES_MAX]; every list comes with its full count beside
//! it, so a cut list never reads as a smaller count. The stretches of a kind past the cut are joined into one last
//! stretch of that kind, from the first left out to the last, that says how many it stands for
//! ([Stretch::stretches]): every unread, lost or damaged part of the range lies under a listed stretch.

use std::ops::Range;

use super::Damage;
use super::directory::{Directory, Entry, Verdict};
use super::residency::{Residency, ResidencyColumn, column};
use super::segments::Segment;

/// The most chunks an explain lists; [ChunksExplain::total] counts them all.
pub const EXPLAIN_CHUNKS_MAX: usize = 256;
/// The most blocks an explain lists per summary level; past it, neighbours are joined evenly
/// ([BlockFacts::joined]) and [LevelBlocks::total] counts them all.
pub const EXPLAIN_BLOCKS_MAX: usize = 256;
/// The most stretches of each kind an explain lists one by one, the rest joined into one more;
/// [ChunksExplain::unread_stretches], [ChunksExplain::lost_stretches] and [ChunksExplain::damaged] count them all.
pub const EXPLAIN_STRETCHES_MAX: usize = 64;
/// Bytes an event item's times and flags take unpacked: a start, an end and the flags.
pub const RAW_ITEM_BYTES: u64 = 8 + 8 + 4;

/// Which store level answered a segment or a column, from the finest: the order compares an events track's levels.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Answered {
    /// Items decoded from a parsed chunk.
    Items,
    /// The sums a parsed chunk keeps of its blocks of 16 items.
    Sums16,
    /// The sums a parsed chunk keeps of its blocks of 128 items.
    Sums128,
    /// The item tree: leaf nodes and the blocks over them, no chunk read.
    Tree,
    /// A chunk's directory entry alone: its items' flags unknown.
    Entry,
    /// Series summary nodes of `level`, folded in merged groups of `2^group` nodes (0: one by one).
    Nodes { level: u8, group: u8 },
    /// Series samples: no summary level is fine enough.
    Samples,
}

impl Answered {
    /// The level a segment's block is judged from (`read/segments.rs`): a block of 2048 items or more from the
    /// item tree, down to 128 from the sums of 128, down to 16 from the sums of 16, below from the items. The block is
    /// the smallest aligned block holding the segment's ordinals; an item alone counts as items.
    pub fn of_segment(s: &Segment) -> Self {
        let o = match *s {
            Segment::Single { .. } => return Self::Items,
            Segment::Entries { .. } => return Self::Entry,
            Segment::Group { first, past, .. } => first..past,
        };
        let size = block_size(&o);
        if size >= super::LEAF_ITEMS {
            Self::Tree
        } else if size >= 1 << 7 {
            Self::Sums128
        } else if size >= 1 << 4 {
            Self::Sums16
        } else {
            Self::Items
        }
    }

    /// A short name: "items", "sum16", "sum128", "tree", "entry", "L2×4", "samples".
    pub fn short(&self) -> String {
        match self {
            Self::Items => "items".to_owned(),
            Self::Sums16 => "sum16".to_owned(),
            Self::Sums128 => "sum128".to_owned(),
            Self::Tree => "tree".to_owned(),
            Self::Entry => "entry".to_owned(),
            Self::Nodes { level, group } => format!("L{level}\u{d7}{}", 1u32 << group),
            Self::Samples => "samples".to_owned(),
        }
    }
}

/// The items of the smallest aligned block of the ordinal tree holding `ordinals`; 1 for one or none.
fn block_size(ordinals: &Range<u64>) -> u64 {
    if ordinals.end <= ordinals.start.saturating_add(1) {
        return 1;
    }
    let differ = ordinals.start ^ (ordinals.end - 1);
    1u64.checked_shl(differ.bit_width()).unwrap_or(u64::MAX)
}

/// How a held chunk's block is coded: known only for a chunk the reads hold parsed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ChunkCodec {
    /// The time codec's mode, as the chunk's head says.
    pub time_mode: u8,
    /// Whether item ends are stored.
    pub ends: bool,
    /// Bytes its lz4 payloads decoded to; 0 for raw payloads or none.
    pub lz4_bytes: u64,
    /// Bytes it holds in memory parsed: the block, its decoded payloads and its block sums.
    pub held_bytes: u64,
}

/// One chunk of the range.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ChunkFacts {
    /// Its items' ordinals.
    pub ordinals: (u64, u64),
    /// Its first and last item's start.
    pub ticks: (i64, i64),
    /// The latest end of its items.
    pub latest_end: i64,
    /// The source (piece) its block is in.
    pub source: usize,
    /// Where its block starts in the source, in bytes.
    pub offset: u64,
    /// The block's bytes.
    pub bytes: u64,
    /// Where it is and what reads found of it.
    pub state: Residency,
    /// How it is coded; None when the reads do not hold it parsed.
    pub codec: Option<ChunkCodec>,
    /// Bytes it holds in memory: parsed by the reads, its block, decoded payloads and sums ([ChunkCodec::held_bytes]);
    /// held by a chunk cache or in pieces in memory and not parsed by the reads, its block's bytes; else 0.
    pub held_bytes: u64,
    /// Bytes of the sums of its blocks of 128 items the reads keep apart from its body; 0 for none.
    pub sums_bytes: u64,
}

impl ChunkFacts {
    /// Items in it.
    pub fn items(&self) -> u64 {
        self.ordinals.1 - self.ordinals.0
    }

    /// Its items' times and flags unpacked ([RAW_ITEM_BYTES] an item) over the block's bytes: a block holding
    /// payloads too reads lower than its times' codec alone.
    #[expect(clippy::cast_precision_loss, reason = "a ratio shown")]
    pub fn ratio(&self) -> f64 {
        (self.items() * RAW_ITEM_BYTES) as f64 / self.bytes.max(1) as f64
    }
}

/// What a stretch of a range is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum StretchKind {
    /// Chunks no read checked yet: drawn from the writer's summaries, unverified.
    Unread,
    /// Ordinals no chunk holds: chunks a reader passed over or lost.
    Lost,
    /// A chunk a read found failed, salvaged or damaged.
    Damaged,
}

/// An unread, lost or damaged stretch of a range.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Stretch {
    /// What it is.
    pub kind: StretchKind,
    /// Its ordinals.
    pub ordinals: Range<u64>,
    /// Its ticks: of the chunks' starts, for a lost stretch from the start before it to the start after it.
    pub ticks: (i64, i64),
    /// Where the bytes are, for a damaged chunk.
    pub place: Option<Damage>,
    /// Stretches of its kind it stands for: 1, or more for the stretches past [EXPLAIN_STRETCHES_MAX] joined, from
    /// the first left out to the last; such a stretch holds the parts between them too.
    pub stretches: usize,
}

/// The chunks of a range of a track and what is wrong with them, see the module docs of `read/explain.rs`.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct ChunksExplain {
    /// Chunks of the range.
    pub total: usize,
    /// Items they hold.
    pub items: u64,
    /// The first [EXPLAIN_CHUNKS_MAX] of them, in order.
    pub chunks: Vec<ChunkFacts>,
    /// Bytes of the chunks listed.
    pub bytes_listed: u64,
    /// The range's chunks by state, all of them.
    pub states: ResidencyColumn,
    /// Chunks of the range no read checked yet.
    pub unread: usize,
    /// Stretches of them: runs of unread chunks, cut where ordinals are lost.
    pub unread_stretches: usize,
    /// Ordinals between the range's chunks that no chunk holds.
    pub lost: u64,
    /// Stretches of them.
    pub lost_stretches: usize,
    /// Chunks of the range a read found bad.
    pub damaged: usize,
    /// The first [EXPLAIN_STRETCHES_MAX] stretches of each kind, then the rest of that kind joined in one, in order
    /// of ordinals.
    pub stretches: Vec<Stretch>,
    /// The open items, not in a chunk yet: their count and first and last start.
    pub open: Option<(u64, i64, i64)>,
    /// The summary levels over the range that have blocks, finest first: an events track's sums of 16 and of 128
    /// items and its item tree's levels, a series track's stored summary levels.
    pub levels: Vec<LevelBlocks>,
    /// Items a run kept in memory dropped with its oldest pieces, all before the first held, when the range reaches
    /// before the first chunk held: neither held nor lost.
    pub dropped: u64,
}

/// A summary level of a track.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Rung {
    /// An events chunk's sums of its blocks of 16 items, made when it is parsed: a block of this level is a
    /// chunk's set of them.
    Sums16,
    /// An events chunk's sums of its blocks of 128 items, made at its parse or kept apart from its body: a block of
    /// this level is a chunk's set of them.
    Sums128,
    /// Level `j` of an events track's item tree in memory, made from the directory: blocks of `2048 << j` items.
    Tree(u8),
    /// Stored summary level `l` of a series track: blocks of nodes of `16^l` times the base node's samples.
    Series(u8),
}

impl Rung {
    /// A short name: "sum16", "sum128", "tree L0", "L2".
    pub fn short(&self) -> String {
        match self {
            Rung::Sums16 => "sum16".to_owned(),
            Rung::Sums128 => "sum128".to_owned(),
            Rung::Tree(j) => format!("tree L{j}"),
            Rung::Series(l) => format!("L{l}"),
        }
    }
}

/// One block of a summary level, or neighbours joined past [EXPLAIN_BLOCKS_MAX].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BlockFacts {
    /// The items (samples) it covers, of the first block to past the last.
    pub ordinals: (u64, u64),
    /// Its first and last item's start; None where only the ordinals are known (series).
    pub ticks: Option<(i64, i64)>,
    /// Blocks it stands for: 1, more when joined.
    pub joined: u32,
    /// Of them, those held in memory.
    pub held: u32,
    /// Their bytes: stored for a series block, in memory for the others.
    pub bytes: u64,
    /// Bytes of them held in memory.
    pub held_bytes: u64,
    /// The latest read stamp of them ([SeriesReads::stamp](super::SeriesReads::stamp)); 0 for never or where the
    /// reads keep no stamps (events).
    pub stamp: u64,
}

impl BlockFacts {
    /// `self` and the next block `b` as one.
    fn join(&mut self, b: &BlockFacts) {
        self.ordinals.1 = b.ordinals.1;
        self.ticks = self.ticks.zip(b.ticks).map(|(a, b)| (a.0, b.1));
        self.joined += b.joined;
        self.held += b.held;
        self.bytes += b.bytes;
        self.held_bytes += b.held_bytes;
        self.stamp = self.stamp.max(b.stamp);
    }
}

/// The blocks of one summary level over a range.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LevelBlocks {
    /// The level.
    pub rung: Rung,
    /// Blocks reaching into the range.
    pub total: usize,
    /// Of them, those held in memory.
    pub held: usize,
    /// Their bytes.
    pub bytes: u64,
    /// Their bytes held in memory.
    pub held_bytes: u64,
    /// The blocks in order, neighbours joined evenly when there are more than [EXPLAIN_BLOCKS_MAX].
    pub blocks: Vec<BlockFacts>,
}

impl LevelBlocks {
    /// The level `rung` of the `total` blocks `blocks`, in order; None when there is none.
    pub(crate) fn of(rung: Rung, total: usize, blocks: impl Iterator<Item = BlockFacts>) -> Option<LevelBlocks> {
        if total == 0 {
            return None;
        }
        let per = total.div_ceil(EXPLAIN_BLOCKS_MAX);
        let mut out = LevelBlocks {
            rung,
            total,
            held: 0,
            bytes: 0,
            held_bytes: 0,
            blocks: Vec::with_capacity(total.min(EXPLAIN_BLOCKS_MAX)),
        };
        for (i, b) in blocks.enumerate() {
            out.held += b.held as usize;
            out.bytes += b.bytes;
            out.held_bytes += b.held_bytes;
            match out.blocks.last_mut() {
                Some(last) if i % per != 0 => last.join(&b),
                _ => out.blocks.push(b),
            }
        }
        Some(out)
    }
}

/// The read counters of an [EventReads](super::EventReads), all calls so far: a view takes the difference over a
/// frame.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct ReadCounters {
    /// Blocks checked and parsed by the reads, not those a cache gave.
    pub parses: usize,
    /// Bytes of the blocks they fetched to check.
    pub bytes_read: u64,
    /// Summary pieces taken: blocks, leaf nodes and stretches of items.
    pub pieces: usize,
    /// Bytes of parsed chunks kept by the reads.
    pub kept_bytes: usize,
}

impl ReadCounters {
    /// What happened since `before`.
    #[must_use]
    pub fn since(&self, before: &Self) -> Self {
        Self {
            parses: self.parses.saturating_sub(before.parses),
            bytes_read: self.bytes_read.saturating_sub(before.bytes_read),
            pieces: self.pieces.saturating_sub(before.pieces),
            kept_bytes: self.kept_bytes,
        }
    }

    /// Whether the reads parsed nothing: everything came from what was held.
    pub fn warm(&self) -> bool {
        self.parses == 0
    }
}

/// What holds a directory's chunks, as an explain asks it.
pub(crate) struct Holding<'h> {
    /// Every chunk is in memory: pieces in memory, the only copy
    pub all: bool,
    /// The chunks of a range held in memory, ascending, once each
    pub held: &'h dyn Fn(Range<usize>) -> Vec<usize>,
    /// The codec of a chunk the reads hold parsed
    pub codec: &'h dyn Fn(usize) -> Option<ChunkCodec>,
    /// Bytes of the sums of a chunk's blocks of 128 items the reads keep apart
    pub sums_bytes: &'h dyn Fn(usize) -> u64,
}

/// The explain of chunks `chunks` of `dir`.
pub(crate) fn chunks(dir: &Directory, chunks: Range<usize>, holding: &Holding<'_>) -> ChunksExplain {
    let chunks = chunks.start..chunks.end.min(dir.len());
    let dropped = if chunks.start == 0 { dir.dropped() } else { 0 };
    let mut out = ChunksExplain { total: chunks.len(), dropped, ..ChunksExplain::default() };
    let (Some(first), Some(last)) = (dir.entry(chunks.start), chunks.end.checked_sub(1).and_then(|i| dir.entry(i))) else {
        return out;
    };
    out.items = dir.held_before(chunks.end) - dir.held_before(chunks.start);
    out.lost = (last.end_item() - first.first_item).saturating_sub(out.items);
    let gaps: Vec<usize> = dir.gaps_in(chunks.start + 1..chunks.end).collect();
    out.lost_stretches = gaps.len();
    let listed = chunks.start..chunks.end.min(chunks.start + EXPLAIN_CHUNKS_MAX);
    let held = (holding.held)(listed.clone());
    for (i, e) in dir.entries_from(listed.start).take(listed.len()) {
        let ram = holding.all || held.binary_search(&i).is_ok();
        let mut f = facts(e, state(dir.verdict(i), ram), (holding.codec)(i));
        f.held_bytes = match f.codec {
            Some(c) => c.held_bytes,
            None if ram => e.at.len,
            None => 0,
        };
        f.sums_bytes = (holding.sums_bytes)(i);
        out.chunks.push(f);
        out.bytes_listed += e.at.len;
    }
    out.states = if holding.all {
        super::residency::column_all(dir, chunks.clone())
    } else {
        column(dir, chunks.clone(), (holding.held)(chunks.clone()).into_iter())
    };
    let tally = dir.tally(chunks.clone());
    (out.unread, out.damaged) = (tally.unverified, tally.bad);
    out.unread_stretches = stretches(dir, chunks, &gaps, &mut out.stretches);
    out
}

/// What a chunk's verdict and holding say of it.
fn state(v: Verdict, ram: bool) -> Residency {
    match v {
        _ if v.is_bad() => Residency::Damaged,
        _ if ram => Residency::Ram,
        Verdict::Unverified => Residency::Unread,
        _ => Residency::Disk,
    }
}

fn facts(e: &Entry, state: Residency, codec: Option<ChunkCodec>) -> ChunkFacts {
    ChunkFacts {
        ordinals: (e.first_item, e.end_item()),
        ticks: (e.first_tick, e.last_tick),
        latest_end: e.latest_end,
        source: e.at.source,
        offset: e.at.offset,
        bytes: e.at.len,
        state,
        codec,
        held_bytes: 0,
        sums_bytes: 0,
    }
}

/// The stretches of chunks `chunks`, `gaps` the chunks after a lost stretch, in order: runs of unread chunks joined
/// (a lost stretch cuts a run), each damaged chunk alone; of each kind the first [EXPLAIN_STRETCHES_MAX], then the
/// rest joined in one. Returns the unread stretches counted. A run's end is found by skipping the directory's
/// segments and by binary search in `gaps`: O(stretches) searches, not O(chunks).
fn stretches(dir: &Directory, chunks: Range<usize>, gaps: &[usize], out: &mut Vec<Stretch>) -> usize {
    let entry = |i: usize| dir.entry(i).expect("a chunk of the range");
    let mut list = Listed::default();
    let mut at = chunks.start;
    while let Some(i) = dir.first_unverified(at..chunks.end) {
        let checked = dir.first_verified(i + 1..chunks.end).unwrap_or(chunks.end);
        let gap = gaps.get(gaps.partition_point(|g| *g <= i)).copied().unwrap_or(chunks.end);
        let j = checked.min(gap);
        let (a, b) = (entry(i), entry(j - 1));
        list.add(
            out,
            Stretch {
                kind: StretchKind::Unread,
                ordinals: a.first_item..b.end_item(),
                ticks: (a.first_tick, b.last_tick),
                place: None,
                stretches: 1,
            },
        );
        at = j;
    }
    let unread = list.finish(out);
    for &g in gaps {
        let (Some(a), Some(b)) = (g.checked_sub(1).and_then(|p| dir.entry(p)), dir.entry(g)) else {
            continue;
        };
        list.add(
            out,
            Stretch {
                kind: StretchKind::Lost,
                ordinals: a.end_item()..b.first_item,
                ticks: (a.last_tick, b.first_tick),
                place: None,
                stretches: 1,
            },
        );
    }
    list.finish(out);
    let mut at = chunks.start;
    while let Some(i) = dir.first_bad(at..chunks.end) {
        let e = entry(i);
        list.add(
            out,
            Stretch {
                kind: StretchKind::Damaged,
                ordinals: e.first_item..e.end_item(),
                ticks: (e.first_tick, e.last_tick),
                place: Some(e.damage()),
                stretches: 1,
            },
        );
        at = i + 1;
    }
    list.finish(out);
    out.sort_by_key(|s| (s.ordinals.start, s.kind as u8));
    unread
}

/// The stretches of one kind as they are found: the first [EXPLAIN_STRETCHES_MAX] listed, the rest joined.
#[derive(Default)]
struct Listed {
    listed: usize,
    rest: Option<Stretch>,
}

impl Listed {
    fn add(&mut self, out: &mut Vec<Stretch>, s: Stretch) {
        if self.listed < EXPLAIN_STRETCHES_MAX {
            out.push(s);
            self.listed += 1;
            return;
        }
        match &mut self.rest {
            Some(r) => {
                r.ordinals.end = s.ordinals.end;
                r.ticks.1 = s.ticks.1;
                r.place = None;
                r.stretches += 1;
            }
            None => self.rest = Some(s),
        }
    }

    /// The kind is done: its joined rest goes out; the stretches of the kind counted.
    fn finish(&mut self, out: &mut Vec<Stretch>) -> usize {
        let rest = self.rest.take();
        let n = self.listed + rest.as_ref().map_or(0, |r| r.stretches);
        out.extend(rest);
        *self = Self::default();
        n
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn block_size_is_the_smallest_aligned_block() {
        assert_eq!(block_size(&(0..1)), 1);
        assert_eq!(block_size(&(0..2)), 2);
        assert_eq!(block_size(&(4..8)), 4);
        assert_eq!(block_size(&(6..8)), 2);
        assert_eq!(block_size(&(7..9)), 16);
        assert_eq!(block_size(&(2048..4096)), 2048);
    }

    #[test]
    fn segments_name_their_level() {
        let g = |first, past| Segment::Group {
            first,
            past,
            count: past - first,
            start: 0,
            end: 0,
            flags: 0,
            unread: 0,
        };
        assert_eq!(Answered::of_segment(&g(0, 4096)), Answered::Tree);
        assert_eq!(Answered::of_segment(&g(128, 256)), Answered::Sums128);
        assert_eq!(Answered::of_segment(&g(16, 32)), Answered::Sums16);
        assert_eq!(Answered::of_segment(&g(16, 20)), Answered::Items);
        assert_eq!(Answered::of_segment(&Segment::Single { ordinal: 3, start: 0, end: 0, flags: 0 }), Answered::Items);
        assert_eq!(Answered::Nodes { level: 2, group: 3 }.short(), "L2\u{d7}8");
    }
}
