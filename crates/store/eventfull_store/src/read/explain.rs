//! What a read stands on, for a debug overlay and for tests (CORE-94): the chunks of a range with their
//! places, items, bytes, state and the bytes they hold in memory; the stretches of it that are unread, lost or
//! damaged; the blocks of each summary level over it with what is held of them and when a read last took them
//! (CORE-96); and which store level a segment or a column was answered from. An explain reads nothing: it answers
//! from the chunk directory, the verdict table every read records in, and what the reads already hold parsed, so
//! asking it changes no read count, no verdict and nothing a cache holds.
//!
//! An explain answers for a range at a view's resolution, its columns: the chunks starting in a column are merged
//! into one [ChunkGroup], and a level's blocks are listed one by one only while they are no more than the columns,
//! else joined per column. Every chunk and block of the range is in exactly one entry, so the entries' counts add
//! up to the range's, and the work grows with the columns, not with the range: binary searches and the directory's
//! prefix sums per column, verdict counts per 64 chunks, and one look per chunk or block held in memory.
//!
//! Stretches are cut at [EXPLAIN_STRETCHES_MAX] of each kind; past it they are joined into one last stretch of that
//! kind, from the first left out to the last, that says how many it stands for ([Stretch::stretches]): every
//! unread, lost or damaged part of the range lies under a listed stretch.
//!
//! Memory held ([ChunksExplain::held_bytes]) has one definition: a chunk the reads hold parsed counts what their
//! budget counts for it, its block, decoded payloads and the sums its parse makes, made yet or not
//! ([ChunkCodec::held_bytes]); a chunk a cache or pieces in memory hold unparsed counts its block's bytes; the sums
//! of 128 kept apart count their bytes; an item tree block counts its in-memory size; a series summary block the
//! chain's reader keeps decoded counts its decoded bytes; a grid's blocks count theirs in a run kept in memory, else
//! none. The sums levels show what is made but add no bytes.

use std::ops::Range;

use super::Damage;
use super::directory::{Entry, Verdict};
use super::paged_dir::ChunkDir;
use super::residency::{Residency, ResidencyColumn, column};
use super::segments::Segment;

/// The most columns an explain answers for; more are taken as this many.
pub const EXPLAIN_COLUMNS_MAX: usize = 4096;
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
    /// Bytes it holds in memory parsed, as the reads' budget counts them: the block, its decoded payloads and its
    /// block sums, made yet or not.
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
    /// Bytes it holds in memory: parsed by the reads, what their budget counts ([ChunkCodec::held_bytes]); held by a
    /// chunk cache or in pieces in memory and not parsed by the reads, its block's bytes; else 0.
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

/// The chunks of a range that start in one column, merged: each chunk of the range is in one group, so the groups'
/// counts add up to the range's.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ChunkGroup {
    /// The column its chunks start in.
    pub column: usize,
    /// Chunks in it.
    pub chunks: usize,
    /// Its items' ordinals, of the first chunk to past the last; lost ordinals between them included.
    pub ordinals: (u64, u64),
    /// The first chunk's first start and the last chunk's last start.
    pub ticks: (i64, i64),
    /// Items its chunks hold.
    pub items: u64,
    /// Its chunks' block bytes.
    pub bytes: u64,
    /// The sources (pieces) its first and last chunk are in: chunks lie in pieces in order, so one source when equal.
    pub sources: (usize, usize),
    /// Its chunks by state.
    pub states: ResidencyColumn,
    /// Bytes its chunks hold in memory, the sums kept apart included: see [ChunksExplain::held_bytes].
    pub held_bytes: u64,
    /// Of them, the sums of blocks of 128 items kept apart from the chunks' bodies.
    pub sums_bytes: u64,
    /// The chunk itself when the group holds one.
    pub one: Option<ChunkFacts>,
}

/// The chunks of a range of a track and what is wrong with them, see the module docs of `read/explain.rs`.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct ChunksExplain {
    /// The range explained: ticks of an events track, samples of a series track, time steps of a grid track.
    pub span: (i128, i128),
    /// The columns of equal parts of [Self::span] it answers at.
    pub columns: usize,
    /// Chunks of the range.
    pub total: usize,
    /// Items they hold.
    pub items: u64,
    /// Their block bytes.
    pub bytes: u64,
    /// The block bytes of the track's largest chunk, in the range or not: a scale that does not move with the range.
    pub largest: u64,
    /// The range's chunks grouped by the column they start in, in order; a column where none starts has no group.
    pub groups: Vec<ChunkGroup>,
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
    /// Chunks of the range pruned: gone on purpose, not bad.
    pub pruned: usize,
    /// Chunks of the range a read found bad.
    pub damaged: usize,
    /// The first [EXPLAIN_STRETCHES_MAX] stretches of each kind, then the rest of that kind joined in one, in order
    /// of ordinals.
    pub stretches: Vec<Stretch>,
    /// The open items, not in a chunk yet: their count and first and last start.
    pub open: Option<(u64, i64, i64)>,
    /// The summary levels over the range that have blocks, finest first: an events track's sums of 16 and of 128
    /// items and its item tree's levels, a series track's stored summary levels, a grid track's space overviews and then
    /// its tiles' summary levels.
    pub levels: Vec<LevelBlocks>,
    /// Items a run kept in memory dropped: those with its oldest pieces, all before the first held, when the range reaches
    /// before the first chunk held, and those a keep rule let go of between the chunks of the range (CORE-277). Neither
    /// held nor lost.
    pub dropped: u64,
    /// Bytes held in memory for the range per column, see [Self::held_bytes]: a group's in its column, a block's in
    /// the column its first ordinal is in.
    pub memory: Vec<u64>,
    /// Bytes held in memory for the range, each byte counted once: the chunks' ([ChunkFacts::held_bytes]), the sums
    /// kept apart, and the blocks of the levels not part of a chunk ([Rung::in_chunks]). The sums of a parsed chunk
    /// are part of its held bytes.
    pub held_bytes: u64,
    /// Bytes the reads hold in memory for the whole track, any range, as [Self::held_bytes] counts them: a scale
    /// that moves only when the reads hold more or less, not with the range.
    pub track_held_bytes: u64,
}

impl ChunksExplain {
    /// Where column `c` starts in [Self::span]: `start + w c / n`, as the columns were cut.
    pub fn column_start(&self, c: usize) -> i128 {
        let (a, b) = self.span;
        let n = self.columns.max(1) as i128;
        a + (b - a).max(0) * (c as i128).min(n) / n
    }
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
    /// Space overview level `l` of a grid track, 1 and up: chunks of cells each covering `2^l` cells as written along
    /// each axis that halves. A grid's [Self::Series] blocks are each of one tile.
    Overview(u8),
}

impl Rung {
    /// A short name: "sum16", "sum128", "tree L0", "L2", "overview 1".
    pub fn short(&self) -> String {
        match self {
            Self::Sums16 => "sum16".to_owned(),
            Self::Sums128 => "sum128".to_owned(),
            Self::Tree(j) => format!("tree L{j}"),
            Self::Series(l) => format!("L{l}"),
            Self::Overview(l) => format!("overview {l}"),
        }
    }

    /// Whether its blocks' bytes are part of their chunks' held bytes: the sums are, a memory total adds them once,
    /// with the chunks.
    pub fn in_chunks(&self) -> bool {
        matches!(self, Self::Sums16 | Self::Sums128)
    }
}

/// One block of a summary level, or the blocks of a level that start in one column joined.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BlockFacts {
    /// The column it starts in; blocks reaching in from before the range in column 0.
    pub column: usize,
    /// The items (samples) it covers, of the first block to past the last.
    pub ordinals: (u64, u64),
    /// Its first and last item's start; None where only the ordinals are known (series).
    pub ticks: Option<(i64, i64)>,
    /// Blocks it stands for: 1, more when joined.
    pub joined: usize,
    /// Of them, those held in memory.
    pub held: usize,
    /// Bytes of them held in memory.
    pub held_bytes: u64,
    /// A series block's stored bytes; None for one joined or not stored (events).
    pub stored: Option<u64>,
    /// The latest read stamp of them ([SeriesReads::stamp](super::SeriesReads::stamp)); 0 for never or where the
    /// reads keep no stamps (events).
    pub stamp: u64,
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
    /// Their bytes held in memory.
    pub held_bytes: u64,
    /// The blocks in order: one by one when they are no more than the columns, else those of each column joined.
    pub blocks: Vec<BlockFacts>,
}

impl LevelBlocks {
    /// The level `rung` of `blocks`, in order; None when there is none.
    pub(crate) fn of(rung: Rung, blocks: Vec<BlockFacts>) -> Option<Self> {
        let total = blocks.iter().map(|b| b.joined).sum();
        (total > 0).then(|| Self {
            rung,
            total,
            held: blocks.iter().map(|b| b.held).sum(),
            held_bytes: blocks.iter().map(|b| b.held_bytes).sum(),
            blocks,
        })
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
    /// Bytes of parsed chunks kept by the reads, as their budget counts them.
    pub kept_bytes: usize,
    /// Bytes of the sums of blocks of 128 items the reads keep apart from the chunks' bodies.
    pub sums_bytes: usize,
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
            sums_bytes: self.sums_bytes,
        }
    }

    /// Whether the reads parsed nothing: everything came from what was held.
    pub fn warm(&self) -> bool {
        self.parses == 0
    }
}

/// Where the columns of an explain start: column `c` holds the chunks `chunks[c]..chunks[c + 1]`, those starting in
/// it, and the ordinals `ordinals[c]..ordinals[c + 1]`; one more bound than columns, each ascending.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Columns {
    pub chunks: Vec<usize>,
    pub ordinals: Vec<u64>,
}

impl Columns {
    /// Columns asked for.
    pub fn len(&self) -> usize {
        self.chunks.len().saturating_sub(1)
    }

    /// All the chunks.
    pub fn all(&self) -> Range<usize> {
        self.chunks.first().copied().unwrap_or(0)..self.chunks.last().copied().unwrap_or(0)
    }

    /// The ordinals of column `c`.
    pub fn ordinals(&self, c: usize) -> Range<u64> {
        let at = |c: usize| self.ordinals.get(c).copied().unwrap_or(0);
        at(c)..at(c + 1)
    }

    /// The column ordinal `o` is in: column 0 below the first, the last at or past the end.
    pub fn of(&self, o: u64) -> usize {
        self.ordinals.partition_point(|b| *b <= o).saturating_sub(1).min(self.len().saturating_sub(1))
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
    /// The chunks of a range whose sums of blocks of 128 items the reads keep apart, with their bytes, ascending
    pub sums: &'h dyn Fn(Range<usize>) -> Vec<(usize, u64)>,
}

/// The explain of the chunks of `cols` in `dir`, grouped by column. Its work: per column two lookups in the
/// directory's prefix sums and its verdict counts per 64 chunks; per chunk held, one look; per stretch a search.
pub(crate) fn chunks<D: ChunkDir + ?Sized>(dir: &D, cols: &Columns, holding: &Holding<'_>) -> ChunksExplain {
    let all = cols.all();
    let chunks = all.start..all.end.min(dir.len());
    let dropped = if chunks.start == 0 { dir.dropped() } else { 0 };
    let mut out = ChunksExplain {
        columns: cols.len(),
        total: chunks.len(),
        largest: dir.largest(),
        dropped,
        ..ChunksExplain::default()
    };
    let (Some(first), Some(last)) = (dir.entry(chunks.start), chunks.end.checked_sub(1).and_then(|i| dir.entry(i))) else {
        return out;
    };
    out.items = dir.held_before(chunks.end) - dir.held_before(chunks.start);
    out.bytes = dir.bytes_before(chunks.end) - dir.bytes_before(chunks.start);
    let between = dir.holes().part_of((first.first_item, last.end_item())).map(|(first, end)| end - first);
    let between: u64 = between.sum();
    out.dropped += between;
    out.lost = (last.end_item() - first.first_item).saturating_sub(out.items + between);
    let gaps: Vec<usize> = dir.gaps_in(chunks.start + 1..chunks.end);
    // a gap a keep rule let go of is no loss
    let lost = |g: &&usize| {
        let (before, after) = (g.checked_sub(1).and_then(|p| dir.entry(p)), dir.entry(**g));
        before.zip(after).is_none_or(|(a, b)| !dir.holes().left_of((a.end_item(), b.first_item)).is_empty())
    };
    out.lost_stretches = if dir.holes().is_empty() {
        gaps.len()
    } else {
        gaps.iter().filter(lost).count()
    };
    let held = (holding.held)(chunks.clone());
    let sums = (holding.sums)(chunks.clone());
    let (mut h, mut k) = (0, 0);
    for c in 0..cols.len() {
        let g = cols.chunks.get(c).copied().unwrap_or(0).max(chunks.start)..cols.chunks.get(c + 1).copied().unwrap_or(0).min(chunks.end);
        let held_here = take_below(&held, &mut h, g.end, |i| *i);
        let sums_here = take_below(&sums, &mut k, g.end, |s| s.0);
        if let Some(group) = group(dir, c, g, held_here, sums_here, holding) {
            out.states.ram += group.states.ram;
            out.states.disk += group.states.disk;
            out.states.unread += group.states.unread;
            out.states.pruned += group.states.pruned;
            out.states.damaged += group.states.damaged;
            out.groups.push(group);
        }
    }
    let tally = dir.tally(chunks.clone());
    (out.unread, out.pruned, out.damaged) = (tally.unverified, tally.pruned, tally.bad);
    out.unread_stretches = stretches(dir, chunks, &gaps, &mut out.stretches);
    out
}

/// The entries of `list` from `*at` below `end` by `key`, moving `*at` past them.
fn take_below<'l, T>(list: &'l [T], at: &mut usize, end: usize, key: impl Fn(&T) -> usize) -> &'l [T] {
    let from = (*at).min(list.len());
    let rest = list.get(from..).unwrap_or_default();
    let n = rest.partition_point(|t| key(t) < end);
    *at = from + n;
    rest.get(..n).unwrap_or_default()
}

/// The group of chunks `g` starting in column `c`, `held` those of them held, `sums` those with sums kept apart.
fn group<D: ChunkDir + ?Sized>(
    dir: &D,
    c: usize,
    g: Range<usize>,
    held: &[usize],
    sums: &[(usize, u64)],
    holding: &Holding<'_>,
) -> Option<ChunkGroup> {
    if g.is_empty() {
        return None;
    }
    let (a, b) = (dir.entry(g.start)?, dir.entry(g.end.checked_sub(1)?)?);
    let bytes = dir.bytes_before(g.end) - dir.bytes_before(g.start);
    let held_of = |i: usize| match (holding.codec)(i) {
        Some(c) => c.held_bytes,
        None => dir.entry(i).map_or(0, |e| e.at.len),
    };
    let chunk_bytes = if holding.all {
        bytes + held.iter().map(|i| held_of(*i).saturating_sub(dir.entry(*i).map_or(0, |e| e.at.len))).sum::<u64>()
    } else {
        held.iter().map(|i| held_of(*i)).sum()
    };
    let sums_bytes = sums.iter().map(|s| s.1).sum();
    let one = (g.len() == 1).then(|| {
        let i = g.start;
        let ram = holding.all || held.contains(&i);
        let mut f = facts(&a, state(dir.verdict(i), ram), (holding.codec)(i));
        f.held_bytes = if ram { held_of(i) } else { 0 };
        f.sums_bytes = sums_bytes;
        f
    });
    Some(ChunkGroup {
        column: c,
        chunks: g.len(),
        ordinals: (a.first_item, b.end_item()),
        ticks: (a.first_tick, b.last_tick),
        items: dir.held_before(g.end) - dir.held_before(g.start),
        bytes,
        sources: (a.at.source, b.at.source),
        states: if holding.all {
            super::residency::column_all(dir, g)
        } else {
            column(dir, g, held.iter().copied())
        },
        held_bytes: chunk_bytes + sums_bytes,
        sums_bytes,
        one,
    })
}

/// Fill `out`'s memory per column and its total from its groups and the levels not part of a chunk.
pub(crate) fn count_memory(out: &mut ChunksExplain) {
    let mut memory = vec![0u64; out.columns.max(1)];
    let mut add = |c: usize, bytes: u64| {
        if let Some(m) = memory.get_mut(c.min(out.columns.saturating_sub(1))) {
            *m += bytes;
        }
    };
    for g in &out.groups {
        add(g.column, g.held_bytes);
    }
    for l in out.levels.iter().filter(|l| !l.rung.in_chunks()) {
        for b in &l.blocks {
            add(b.column, b.held_bytes);
        }
    }
    out.held_bytes = memory.iter().sum();
    out.memory = memory;
}

/// What a chunk's verdict and holding say of it.
pub(super) fn state(v: Verdict, ram: bool) -> Residency {
    match v {
        Verdict::Pruned => Residency::Pruned,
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
fn stretches<D: ChunkDir + ?Sized>(dir: &D, chunks: Range<usize>, gaps: &[usize], out: &mut Vec<Stretch>) -> usize {
    let mut list = Listed::default();
    let mut at = chunks.start;
    while let Some(i) = dir.first_unverified(at..chunks.end) {
        let checked = dir.first_verified(i + 1..chunks.end).unwrap_or(chunks.end);
        let gap = gaps.get(gaps.partition_point(|g| *g <= i)).copied().unwrap_or(chunks.end);
        let j = checked.min(gap);
        at = j;
        // a series directory's group that doesn't open again lists no entry
        let (Some(a), Some(b)) = (dir.entry(i), dir.entry(j - 1)) else {
            continue;
        };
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
    }
    let unread = list.finish(out);
    for &g in gaps {
        let (Some(a), Some(b)) = (g.checked_sub(1).and_then(|p| dir.entry(p)), dir.entry(g)) else {
            continue;
        };
        let lost = dir.holes().left_of((a.end_item(), b.first_item));
        let (Some((first, _)), Some((_, end))) = (lost.first().copied(), lost.last().copied()) else {
            continue;
        };
        list.add(
            out,
            Stretch {
                kind: StretchKind::Lost,
                ordinals: first..end,
                ticks: (a.last_tick, b.first_tick),
                place: None,
                stretches: 1,
            },
        );
    }
    list.finish(out);
    let mut at = chunks.start;
    while let Some(i) = dir.first_bad(at..chunks.end) {
        at = i + 1;
        let Some(e) = dir.entry(i) else { continue };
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
    }
    list.finish(out);
    out.sort_by_key(|s| (s.ordinals.start, s.kind as u8));
    unread
}

/// The stretches of one kind as they are found: the first [EXPLAIN_STRETCHES_MAX] listed, the rest joined.
#[derive(Default)]
pub(super) struct Listed {
    listed: usize,
    rest: Option<Stretch>,
}

impl Listed {
    /// Take `s`, the next of the kind in order.
    pub(super) fn add(&mut self, out: &mut Vec<Stretch>, s: Stretch) {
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
    pub(super) fn finish(&mut self, out: &mut Vec<Stretch>) -> usize {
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
