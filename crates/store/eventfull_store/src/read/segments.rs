//! Segments of an events track for drawing at a zoom level: an item alone, or a run of items too close together to
//! tell apart, with its count and flags. The port of the removed legacy engine's segmentation (CORE-4) onto
//! [EventReads]: no levels kept beside the track, any window, the same answer for a live snapshot and a finished
//! run however the items are split into chunks.
//!
//! The cut: a block is the items with ordinals `k << s .. (k + 1) << s`, for any `s` and `k`. A block is narrow when
//! the items it holds all start and end less than `window` ticks after the first one's start. The segments of a
//! window are the blocks that are narrow, or hold a single item, and whose parent block (twice as wide, holding them)
//! is neither: each item's coarsest such block. A block holding one item is that item alone, however long; one
//! holding no item gives nothing. What follows from it, for any track, window and range:
//!
//! 1. Nesting: a block narrow at a window is narrow at every wider one, so each segment of a narrower window lies
//!    inside one segment of a wider window. Zooming in only cuts segments finer, zooming out only joins them.
//! 2. Pan invariance: where the cuts fall depends on the items and the window alone, never on the range asked for.
//!    The range picks the segments holding items that start in it; a segment at either end, whose block holds items
//!    outside the range too, gives only its items in the range: their count, ordinals, first start, latest end and
//!    flags. Its cut is still that of the whole block, decided on all of its items.
//! 3. Every segment of two items or more spans less than `window` ticks, from its first start to its latest end: a
//!    block over an idle stretch of a window or more is cut until its pieces don't span it. An item spanning a window
//!    or more is a segment of its own.
//! 4. A segment's count, flags and times are those of its items, exactly, whatever was read to find them.
//!
//! Strict and overview: with [ChunkChecks::Strict] the segments are exactly those above. A block under 2048 items is
//! judged from its items, so a cut at an end of the range may read chunks outside it, in the same 2048-item block,
//! through the one check; where such a chunk does not read, the blocks holding its items are cut finer, down to the
//! chunk's edge, with no error. Pan invariance (2) holds there except within one 2048-item block of a chunk outside the
//! range that does not read, and items before the range in such a chunk are not given as reaching in. Strict
//! segments give [StoreError::Damaged] exactly when the count of their range does:
//! damage outside the range never fails them.
//!
//! With [ChunkChecks::Overview] the answer depends on the zoom. The two differ from strict only in what is verified
//! first and in what is read beyond the range. An item reaching into the range is an item of the range here:
//!
//! - Zoomed out, where no leaf block of 2048 items holding items of the range spans a window or more: no chunk is
//!   read, also at the ends. The cut stops at leaf blocks, each item in its coarsest segment block of 2048 items or
//!   more, else in its leaf block, and every segment is the whole block. So the first and the last segment may reach
//!   past the range, their count, times and flags those of the whole block: the caller clips what it draws. These
//!   cuts do not move with the range and nest across windows as the strict ones do.
//! - Zoomed in, below a leaf block that spans a window or more: the cut goes on as strict does, from the items, but
//!   reads only the chunks holding items of the range, through the one check; an item reaching in is given alone, as
//!   strict gives it. A block that needs a chunk holding no item of the range is cut finer instead, as strict cuts
//!   one over a chunk that does not read, and a segment at an end gives only its items in the range. So overview and
//!   strict agree everywhere except inside the leaf blocks at the range's ends, where the overview may cut finer
//!   because it reads no chunk outside the range.
//! - A chunk no leaf node covers (the item tree did not read) is given whole as a [Segment::Entries], from its
//!   directory entry, nothing read, when the entry spans less than a window or the chunk holds no item of the range;
//!   its flags those of the sums kept of it (a read of the chunk keeps them), else unknown. Else it is read as zoomed
//!   in.
//!
//! Chunks are judged as [EventReads::node] judges them: unchecked ones counted unread, a chunk a read found bad read
//! again for its items. A block over a chunk a read found damaged is cut finer, as a wide one is, so damage outside the
//! range never fails an overview. A block over a chunk a salvage took is cut down to leaf blocks; such a leaf block is
//! given whole from its summary where it spans less than a window, as one over unread chunks, reading nothing, and
//! cut finer from the range's chunks where it spans more. It gives [StoreError::Damaged] when a chunk holding items
//! starting in the range is known damaged or a cut finer than a leaf block reads one; after a count of the range,
//! exactly when the count does. A damaged chunk of items reaching in gives none of them, as with strict checks.
//!
//! Drawing a window: [EventReads::segments] over the visible range, with `window` the ticks of about one pixel. It
//! gives first what starts before the range and reaches into it (a span that began left of the view): with strict
//! checks or zoomed in each such item alone, zoomed out the blocks or chunk entries holding one. Then
//! the segments of the range, in order. A segment is at most a window wide but often narrower, up to the blocks'
//! halving: the view merges adjacent segments whose gap is under its threshold (the prototype's 3 px) into one drawn
//! group and draws their counts as the group's density histogram. A [Segment::Entries] whose flags are unknown is drawn
//! without them.
//!
//! Cost: the segments are found from the largest block on, a block cut in two when it is too wide. A block of 2048
//! items or more is judged from the directory's leaf nodes and [Pyramid](super::pyramid::Pyramid) without reading a
//! chunk wherever they cover it; a narrower one from the sums the parsed chunks keep of their ordinal-aligned blocks of
//! 128 and of 16 items ([read/chunk.rs](super::chunk)), and under 16 items from the items of its block of 16, decoded:
//! a leaf block cut takes its 16 sums of 128, a block of 128 cut its 8 sums of 16, a block of 16 cut its 16 items.
//! With `C` the range's ticks over `window` (the columns) and `L` the items in the range spanning a window or more, the
//! blocks of one size that are cut are at most `C + 2 + L`: such a block spans a window, and the blocks of one size
//! hold items of disjoint stretches of starts. So a frame looks at no more than `2 (C + 2 + L)` blocks per size, over
//! at most 64 sizes (27 for 100 M items), takes at most `16 (C + 2 + L)` sums per size from 2048 down to 16 items, and
//! decodes at most `16 (C + 2 + L)` items: bounded by the columns, not the items, in every regime, given the chunks it
//! reads parsed in the cache ([Segments::visits], [Segments::items_decoded]). The walk for items reaching in looks at
//! the chunk entries without leaf nodes, not at every chunk.
//!
//! Cold, with no chunk parsed: zoomed out, where every leaf block cut spans less than a window, nothing is read; the
//! held ordinals and chunk counts at the blocks' ends come from the directory's facts, no page of entries read. A cut
//! finer than a leaf block reads the chunks of the leaf blocks it cuts, at most `C + 2 + L` of them, each parsed once
//! through the one check and its sums made once (about 2.3 bytes an item, held with it): in an overview at most the
//! chunks holding items of the range, reaching in included, so the items of the range over the chunks' items, plus
//! two; strict checks also read those of the end leaf blocks. That is bounded by the range, not the window: zoomed in,
//! an overview reads them as any query that needs items does, and a view keeps its window narrow there; the iterator
//! is lazy, so the caller can stop. The items reaching in are found lazily, from the widest block down, a block passed
//! over when its known latest end is at or before the range's start: each one given costs at most two blocks per
//! size, the first is given before the next is looked for. What each segment says goes through [EventReads::node],
//! except a segment of under 2048 items, from the sums and items of checked chunks, a leaf block over salvaged chunks,
//! from its summary, and a [Segment::Entries], from the directory.

use std::ops::Range;

use eventfull_time::TickSpan;

use super::directory::Entry;
use super::events::{Located, narrow};
use super::pyramid::level_shift;
use super::together::Together;
use super::{ChunkChecks, EventReads, EventSummary};
use crate::error::StoreError;
use crate::verdicts::{Verdict, VerdictCell};

/// One piece of an events track to draw, see the module docs of `read/segments.rs`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Segment {
    /// An item alone.
    Single { ordinal: u64, start: i64, end: i64, flags: u32 },
    /// Items with ordinals in `first..past`, `count` of them held (a chunk lost leaves ordinals out), from the first
    /// item's start to the latest end, their flags ORed; `unread` as in [EventSummary::unread].
    Group {
        first: u64,
        past: u64,
        count: u64,
        start: i64,
        end: i64,
        flags: u32,
        unread: u32,
    },
    /// The items of a chunk no leaf node covers, known from its directory entry alone, unread: `count` items with
    /// ordinals in `first..past`, from the chunk's first start to its latest end. `flags` is 0 where the track's
    /// definition says it has none; else the OR of the sums kept of the whole chunk, None where none are kept or the
    /// segment is a part of it. `unread` is 1 when no read checked the chunk yet.
    Entries {
        first: u64,
        past: u64,
        count: u64,
        start: i64,
        end: i64,
        flags: Option<u32>,
        unread: u32,
    },
}

impl Segment {
    /// The start of its first item.
    pub fn start(&self) -> i64 {
        match *self {
            Self::Single { start, .. } | Self::Group { start, .. } | Self::Entries { start, .. } => start,
        }
    }

    /// The latest end of its items.
    pub fn end(&self) -> i64 {
        match *self {
            Self::Single { end, .. } | Self::Group { end, .. } | Self::Entries { end, .. } => end,
        }
    }

    /// The OR of its items' flags; None when they are unknown ([Segment::Entries] of a track that carries flags, no
    /// sums kept of its chunk).
    pub fn flags(&self) -> Option<u32> {
        match *self {
            Self::Single { flags, .. } | Self::Group { flags, .. } => Some(flags),
            Self::Entries { flags, .. } => flags,
        }
    }

    /// Items in it.
    pub fn count(&self) -> u64 {
        match *self {
            Self::Single { .. } => 1,
            Self::Group { count, .. } | Self::Entries { count, .. } => count,
        }
    }

    /// The ordinals it spans.
    pub fn ordinals(&self) -> Range<u64> {
        match *self {
            Self::Single { ordinal, .. } => ordinal..ordinal + 1,
            Self::Group { first, past, .. } | Self::Entries { first, past, .. } => first..past,
        }
    }
}

/// Whether the part `span` of a chunk (the open items: None) is unknown to a leaf tree, see [fill_sums].
type Unknown<'u, 'r> = dyn FnMut(Option<&Located<'r>>, &Range<u64>) -> Result<bool, StoreError> + 'u;

/// Whether the cut may take the items of chunk `ci` with entry `e` (the open items: None), see
/// [Segments::may_items_of].
type MayItems<'m> = dyn Fn(usize, Option<&Entry>) -> Result<bool, StoreError> + 'm;

/// The shift of a leaf block: the blocks below it are judged from its items.
const LEAF_SHIFT: u32 = level_shift(0);
/// Items of a leaf block.
const LEAF: usize = 1 << LEAF_SHIFT;

/// The summary of a block inside a leaf block.
#[derive(Debug, Clone, Copy, Default)]
struct Small {
    first: i64,
    last: i64,
    latest_end: i64,
    flags: u32,
    /// Items held, 0 for none
    count: u32,
    /// Whether it holds ordinals of a chunk the cut may not read
    unknown: bool,
}

impl Small {
    fn join(a: Self, b: Self) -> Self {
        let unknown = a.unknown || b.unknown;
        match (a.count, b.count) {
            (0, _) => Self { unknown, ..b },
            (_, 0) => Self { unknown, ..a },
            _ => Self {
                first: a.first,
                last: b.last,
                latest_end: a.latest_end.max(b.latest_end),
                flags: a.flags | b.flags,
                count: a.count + b.count,
                unknown,
            },
        }
    }

    fn summary(&self) -> EventSummary {
        EventSummary {
            first_start: self.first,
            last_start: self.last,
            flags: self.flags,
            latest_end: self.latest_end,
            unread: 0,
        }
    }
}

/// The shift of a group: the blocks from it to a leaf block are judged from the sums of the ordinal-aligned groups the
/// parsed chunks keep.
const GROUP_SHIFT: u32 = 7;
const _: () = assert!(1 << GROUP_SHIFT == ww_tape::bitpack::GROUP, "a chunk's groups and the cut's are of one size");
/// The shift of a fine block: the blocks from it to a group from the sums of 16 items the parsed chunks keep, those
/// below from the items.
const FINE_SHIFT: u32 = super::chunk::FINE_SHIFT;

/// The blocks of one aligned block of `1 << top` ordinals from its blocks of `1 << lo`: level `m` from offset
/// [LeafTree::offset]`(1 << (top - lo), m - lo)`. `N` is the nodes of the tree, `(2 << (top - lo)) - 1`: held in
/// place, a cut allocates nothing for them.
struct Tier<const N: usize> {
    lo: u32,
    top: u32,
    /// The first ordinal of the block; `u64::MAX` for none
    first: u64,
    nodes: [Small; N],
}

impl<const N: usize> Tier<N> {
    fn new(lo: u32, top: u32) -> Self {
        assert_eq!(N, (2 << (top - lo)) - 1, "a tier holds the nodes of its tree");
        Self { lo, top, first: u64::MAX, nodes: [Small::default(); N] }
    }

    fn leaves(&mut self) -> &mut [Small] {
        let n = 1 << (self.top - self.lo);
        self.nodes.get_mut(..n).expect("the tier holds its leaves")
    }

    /// Join the leaves up, the tier's block now from `first`.
    fn join(&mut self, first: u64) {
        join_levels(&mut self.nodes, 1 << (self.top - self.lo));
        self.first = first;
    }

    /// The block of `1 << m` ordinals from `first`, inside the tier's block, `m` from `lo` to `top`.
    fn get(&self, m: u32, first: u64) -> Small {
        let i = ((first - self.first) >> m) as usize;
        *self
            .nodes
            .get(LeafTree::offset(1 << (self.top - self.lo), m - self.lo) + i)
            .expect("a block inside the tier's")
    }
}

/// The blocks of one leaf block: from a group up, from the group sums of the chunks; from a fine block to a group,
/// from the fine sums of one group, taken when the cut first asks; below, from the items of one fine block, decoded
/// when the cut first asks.
struct LeafTree {
    /// The leaf block's first ordinal
    base: u64,
    /// The ordinals of the chunks the cut may not read, the open items as one, in order
    refused: Vec<Range<u64>>,
    /// The open items' ordinals in the leaf block
    open: Range<u64>,
    upper: Tier<{ (2 << (LEAF_SHIFT - GROUP_SHIFT)) - 1 }>,
    mid: Tier<{ (2 << (GROUP_SHIFT - FINE_SHIFT)) - 1 }>,
    lower: Tier<{ (2 << FINE_SHIFT) - 1 }>,
    /// Items decoded so far
    decoded: usize,
}

impl LeafTree {
    fn new() -> Self {
        Self {
            base: u64::MAX,
            refused: Vec::new(),
            open: 0..0,
            upper: Tier::new(GROUP_SHIFT, LEAF_SHIFT),
            mid: Tier::new(FINE_SHIFT, GROUP_SHIFT),
            lower: Tier::new(0, FINE_SHIFT),
            decoded: 0,
        }
    }

    /// The offset of level `m` in a tree of `n` leaves, its leaves level 0.
    fn offset(n: usize, m: u32) -> usize {
        2 * n - ((2 * n) >> m)
    }

    /// The tree of the leaf block from `base` from its groups, the chunks `may` refuses unknown; the chunks looked up
    /// from `near` where it holds the block's first item.
    fn build<'r>(
        &mut self,
        reads: &'r EventReads<'_>,
        base: u64,
        may: &MayItems<'_>,
        near: Option<&Located<'r>>,
    ) -> Result<(), StoreError> {
        self.base = base;
        (self.mid.first, self.lower.first) = (u64::MAX, u64::MAX);
        self.refused.clear();
        let block = base..base.saturating_add(LEAF as u64);
        let (open_ci, held) = reads.open_part();
        self.open = block.start.max(held.start)..block.end.min(held.end);
        let refused = &mut self.refused;
        let mut judge = |c: Option<&Located<'r>>, span: &Range<u64>| {
            let may = may(c.map_or(open_ci, |c| c.i), c.map(|c| &c.entry))?;
            if !may {
                refused.push(span.clone());
            }
            Ok(!may)
        };
        fill_sums(
            reads,
            (block, GROUP_SHIFT),
            (&self.open, &mut judge),
            (self.upper.leaves(), &mut self.decoded),
            near,
        )?;
        self.upper.join(base);
        Ok(())
    }

    /// The block of `1 << m` items from ordinal `first`, inside the tree's leaf block.
    fn get(&mut self, reads: &EventReads<'_>, m: u32, first: u64) -> Result<Small, StoreError> {
        if m >= GROUP_SHIFT {
            return Ok(self.upper.get(m, first));
        }
        if m >= FINE_SHIFT {
            let group = first >> GROUP_SHIFT << GROUP_SHIFT;
            if self.mid.first != group {
                let block = group..group + (1 << GROUP_SHIFT);
                let refused = &self.refused;
                let mut judge =
                    |_: Option<&Located<'_>>, span: &Range<u64>| Ok(refused.iter().any(|r| r.start < span.end && span.start < r.end));
                fill_sums(reads, (block, FINE_SHIFT), (&self.open, &mut judge), (self.mid.leaves(), &mut self.decoded), None)?;
                self.mid.join(group);
            }
            return Ok(self.mid.get(m, first));
        }
        let fine = first >> FINE_SHIFT << FINE_SHIFT;
        if self.lower.first != fine {
            fill_items(reads, fine..fine + (1 << FINE_SHIFT), &self.refused, self.lower.leaves(), &mut self.decoded)?;
            self.lower.join(fine);
        }
        Ok(self.lower.get(m, first))
    }
}

/// The leaves of the blocks of `1 << shift` ordinals of `block` ([GROUP_SHIFT] or [FINE_SHIFT]), from the sums the
/// parsed chunks keep, else from the items, counted in `decoded`; those of a chunk's part (the open
/// items `open`: None) `judge` finds unknown. The chunks are looked up from `near` where it holds the block's first item.
fn fill_sums<'r>(
    reads: &'r EventReads<'_>,
    (block, shift): (Range<u64>, u32),
    (open, judge): (&Range<u64>, &mut Unknown<'_, 'r>),
    (leaves, decoded): (&mut [Small], &mut usize),
    near: Option<&Located<'r>>,
) -> Result<(), StoreError> {
    leaves.fill(Small::default());
    let base = block.start;
    let unknown = Small { unknown: true, ..Small::default() };
    let each = |span: &Range<u64>, leaves: &mut [Small], f: &mut dyn FnMut(Range<u64>) -> Result<Small, StoreError>| {
        let mut at = span.start;
        while at < span.end {
            let past = ((at >> shift) + 1) << shift;
            let leaf = leaves.get_mut(((at - base) >> shift) as usize).expect("a leaf per block");
            *leaf = Small::join(*leaf, f(at..past.min(span.end))?);
            at = past;
        }
        Ok::<(), StoreError>(())
    };
    let mut fill = |c: Option<&Located<'r>>, span: Range<u64>| {
        if judge(c, &span)? {
            return each(&span, leaves, &mut |_| Ok(unknown));
        }
        let kept = match c {
            Some(c) => reads.block_sums(c, shift, span.clone(), |b, g| {
                let leaf = leaves.get_mut(((b - base) >> shift) as usize).expect("a leaf per block");
                let part = Small {
                    first: g.first,
                    last: g.last,
                    latest_end: g.latest_end,
                    flags: g.flags,
                    count: g.count,
                    unknown: false,
                };
                *leaf = Small::join(*leaf, part);
            })?,
            None => false,
        };
        if kept {
            Ok(())
        } else {
            each(&span, leaves, &mut |part| items_sum(reads, part, decoded))
        }
    };
    reads.each_chunk_span(&block, near, |c, span| fill(Some(c), span))?;
    let open = block.start.max(open.start)..block.end.min(open.end);
    if !open.is_empty() {
        fill(None, open)?;
    }
    Ok(())
}

/// Join the levels of a tree of `n` leaves (a power of two) laid out as [LeafTree] lays them, from its leaves up.
fn join_levels(nodes: &mut [Small], n: usize) {
    for m in 1..=n.trailing_zeros() {
        let (below, here) = (LeafTree::offset(n, m - 1), LeafTree::offset(n, m));
        for i in 0..n >> m {
            let a = *nodes.get(below + 2 * i).expect("within the level below");
            let b = *nodes.get(below + 2 * i + 1).expect("within the level below");
            *nodes.get_mut(here + i).expect("within the level") = Small::join(a, b);
        }
    }
}

/// The items of ordinals `span`, read and counted in `decoded`, as one block.
fn items_sum(reads: &EventReads<'_>, span: Range<u64>, decoded: &mut usize) -> Result<Small, StoreError> {
    let mut sum = Small::default();
    reads.scan(span, false, |b| {
        *decoded += b.starts.len();
        for ((s, e), f) in b.starts.iter().zip(b.ends).zip(b.flags) {
            let one = Small {
                first: *s,
                last: *s,
                latest_end: (*e).max(*s),
                flags: *f,
                count: 1,
                unknown: false,
            };
            sum = Small::join(sum, one);
        }
        core::ops::ControlFlow::Continue(())
    })?;
    Ok(sum)
}

/// The leaves of the items of ordinals `block`, each an item, an empty ordinal or one of `refused` (unknown); the items
/// read counted in `decoded`.
fn fill_items(
    reads: &EventReads<'_>,
    block: Range<u64>,
    refused: &[Range<u64>],
    leaves: &mut [Small],
    decoded: &mut usize,
) -> Result<(), StoreError> {
    let base = block.start;
    let mut next = 0usize;
    let mut at = block.start;
    let unknown = Small { unknown: true, ..Small::default() };
    let inside = refused.iter().filter(|r| r.start < block.end && block.start < r.end);
    let ends = inside
        .map(|r| r.start.max(block.start)..r.end.min(block.end))
        .chain(std::iter::once(block.end..block.end));
    for r in ends {
        reads.scan(at..r.start, false, |b| {
            // ordinals from `base` on, below the block's end
            let from = (b.first - base) as usize;
            fill(leaves, &mut next, from, Small::default());
            for (n, ((s, e), f)) in leaves.iter_mut().skip(from).zip(b.starts.iter().zip(b.ends).zip(b.flags)) {
                *n = Small {
                    first: *s,
                    last: *s,
                    latest_end: (*e).max(*s),
                    flags: *f,
                    count: 1,
                    unknown: false,
                };
            }
            next = from + b.starts.len();
            *decoded += b.starts.len();
            core::ops::ControlFlow::Continue(())
        })?;
        fill(leaves, &mut next, (r.start - base) as usize, Small::default());
        fill(leaves, &mut next, (r.end - base) as usize, unknown);
        at = r.end;
    }
    fill(leaves, &mut next, leaves.len(), Small::default());
    Ok(())
}

/// Set `leaves` from `*next` up to `to` to `n`, and move `*next` there.
fn fill(leaves: &mut [Small], next: &mut usize, to: usize, n: Small) {
    for l in leaves.iter_mut().take(to).skip(*next) {
        *l = n;
    }
    *next = (*next).max(to);
}

/// What a block holds, for the cut.
enum Reach {
    Empty,
    /// One item, or items spanning less than a window: a segment.
    Segment,
    Wide,
}

/// The chunks an overview gives whole from their directory entries: no leaf node covers them, and they span less than
/// a window or hold no item of the range, reaching in included.
#[derive(Debug, Clone, Copy)]
struct Units {
    window: u64,
    /// Under which a chunk on another PC is given whole, its times not here
    leaf_window: u64,
    from: i64,
    past: Option<i64>,
}

impl Units {
    /// Whether chunk `ci` is a unit, its entry looked up once.
    fn is(&self, reads: &EventReads<'_>, ci: usize) -> Result<bool, StoreError> {
        Ok(reads.chunk_entry(ci)?.is_some_and(|e| self.is_entry(reads, ci, &e)))
    }

    /// Whether chunk `ci`, with entry `e`, is a unit.
    fn is_entry(&self, reads: &EventReads<'_>, ci: usize, e: &Entry) -> bool {
        let span = i128::from(e.latest_end.max(e.last_tick)) - i128::from(e.first_tick);
        let narrow = span < i128::from(self.window);
        // a look that fails leaves it to the read, which says why
        let is_coarse = || span < i128::from(self.leaf_window) && reads.lacks_times(&(e.first_item..e.end_item())).unwrap_or(false);
        // a pruned chunk is given whole, however wide: its items are not there to cut it finer
        reads.nodeless(e) && (narrow || reads.is_pruned() || !self.holds(reads, ci, Some(e)) || is_coarse())
    }

    /// Whether chunk `ci` with entry `e` (the open items past the last, no entry) may hold an item of the range: one
    /// starting in it or reaching into it.
    fn holds(&self, reads: &EventReads<'_>, ci: usize, e: Option<&Entry>) -> bool {
        reads.may_hold_items(ci, e, self.from, self.past)
    }
}

/// The most leaf blocks whose chunks are asked for at once.
const LEAVES_ASKED_MAX: usize = 64;
/// The most leaf blocks looked at to find them.
const LEAVES_LOOKED_AT_MAX: usize = 4096;

/// The most blocks [Blocks] holds: a walk down from a block of `1 << 63` ordinals holds the block it looks at and one
/// sibling a level at most, 65.
const BLOCKS_MAX: usize = 2 * u64::BITS as usize;

/// Blocks still to look at, the next on top, held in place: a walk allocates nothing.
struct Blocks {
    blocks: [(u32, u64); BLOCKS_MAX],
    len: usize,
}

impl Blocks {
    /// The stack holding `b` alone.
    fn of(b: (u32, u64)) -> Self {
        let mut s = Self { blocks: [(0, 0); BLOCKS_MAX], len: 0 };
        s.push(b);
        s
    }

    fn push(&mut self, b: (u32, u64)) {
        let slot = self.blocks.get_mut(self.len).expect("a walk holds a block and a sibling a level at most");
        *slot = b;
        self.len += 1;
    }

    fn pop(&mut self) -> Option<(u32, u64)> {
        self.len = self.len.checked_sub(1)?;
        self.blocks.get(self.len).copied()
    }
}

/// The segments of [EventReads::segments], in order; after an error, none.
pub struct Segments<'r, 'a> {
    reads: &'r EventReads<'a>,
    window: u64,
    /// A leaf block spanning less is given whole while its times are on another PC; `window` for none
    leaf_window: u64,
    /// Before this ordinal the chunks to be read were asked for
    asked_to: u64,
    /// What was asked for of another PC, held until the segments are read
    asked: Vec<Together>,
    /// [ChunkChecks::Overview]: summaries where they answer, the range's chunks read only to cut finer than a leaf block
    overview: bool,
    span: TickSpan,
    /// The range's start tick: items ending after it reach into the range
    from: i64,
    /// The tick past the range's starts; None for every tick from `from` on
    past: Option<i64>,
    /// Blocks before `limit` still to look at for items reaching into the range, the next on top
    stack: Blocks,
    /// Where the segments of the range start: what reaching in is looked for before
    limit: u64,
    /// An overview's block holding the range's first leaf block when the range holds no item: given when it reaches
    straddle: Option<(u32, u64)>,
    /// The ordinals the walk covers: those of the items starting in the range (strict), of the units holding them
    /// (overview)
    range: Range<u64>,
    /// The ordinals of the items starting in the range, once known: from the start (strict), from the first read
    /// (overview)
    exact: Option<Range<u64>>,
    /// The chunks holding them, once known
    inside: Range<usize>,
    /// Before this ordinal nothing is looked at for items reaching in: past the last chunk unit given, or the items the
    /// walk gave
    units_done: u64,
    /// The ordinals of the last chunk found not a chunk unit
    not_unit: Range<u64>,
    /// The first ordinal no segment given covers
    at: u64,
    /// Whether the first segment is to be found yet: its block may start before `at`
    first: bool,
    /// The shift of the block holding every ordinal
    top: u32,
    leaf: Option<LeafTree>,
    /// The chunk the walk is in: what lies inside it is not looked up
    held: Option<Located<'r>>,
    /// Blocks looked at
    visits: usize,
    failed: bool,
}

impl<'a> EventReads<'a> {
    /// The chunks holding items `ordinals`, the open items counted as the chunk past the last ([Self::open_part]).
    fn cut_chunks(&self, ordinals: &Range<u64>) -> Result<Range<usize>, StoreError> {
        let chunks = self.chunks_in(ordinals)?;
        let (open, held) = self.open_part();
        Ok(if ordinals.start.max(held.start) < ordinals.end.min(held.end) {
            chunks.start.min(open)..open + 1
        } else {
            chunks
        })
    }

    /// The segments to draw `range` with, where items closer than `window` ticks can't be told apart: those holding
    /// items that start before `range` and end after its start, then the segments of the items starting in `range`
    /// (an instant range: those starting at its tick). See the module docs of `read/segments.rs` for the rule, what each checks
    /// mode reads and gives at the ends, the bound and how a view draws a window. Window 0 gives every item alone:
    /// take what fits from the iterator.
    pub fn segments(&self, range: TickSpan, window: u64) -> Result<Segments<'_, 'a>, StoreError> {
        self.segments_by_leaf(range, window, window)
    }

    /// [Self::segments], an overview's leaf blocks spanning less than `leaf_window` ticks given whole from the item tree
    /// while their chunks' times are on another PC and not here ([Self::lacking_times]), though they span `window` or
    /// more. Such a segment is coarse: a group of `window` ticks or more, as no other is. Its count, times and flags
    /// are exact, how its items lie inside is unknown. Where the times are here the segments are those of
    /// [Self::segments].
    pub fn segments_by_leaf(&self, range: TickSpan, window: u64, leaf_window: u64) -> Result<Segments<'_, 'a>, StoreError> {
        let overview = self.checks() == ChunkChecks::Overview;
        let (ordinals, exact) = if overview {
            (self.leaf_ordinals(range)?, None)
        } else {
            let o = self.span_ordinals(range)?;
            (o.clone(), Some(o))
        };
        let past = if range.is_instant() {
            range.start().0.checked_add(1)
        } else {
            Some(range.end().0)
        };
        let top = match self.end_ordinal() {
            0 | 1 => 0,
            end => (end - 1).bit_width().min(u64::BITS - 1),
        };
        // an overview judges blocks from a leaf block up, from summaries
        let top = if overview { top.max(LEAF_SHIFT) } else { top };
        let mut s = Segments {
            reads: self,
            window,
            leaf_window: leaf_window.max(window),
            asked_to: 0,
            asked: Vec::new(),
            overview,
            span: range,
            from: range.start().0,
            past,
            stack: Blocks::of((top, 0)),
            limit: ordinals.start,
            straddle: None,
            at: ordinals.start,
            inside: match &exact {
                Some(e) => self.cut_chunks(e)?,
                None => 0..0,
            },
            exact,
            range: ordinals,
            units_done: 0,
            not_unit: 0..0,
            first: true,
            top,
            leaf: None,
            held: None,
            visits: 0,
            failed: false,
        };
        if overview && s.at < self.end_ordinal() && s.unit_at(s.at)?.is_none() {
            match s.locate(s.at, top)? {
                (sh, first, _) if sh >= LEAF_SHIFT => {
                    s.limit = first;
                    if s.range.is_empty() && first < s.at {
                        s.straddle = Some((sh, first));
                    }
                }
                // cut finer than a leaf block at the range's start: what starts before it is looked at as strict does
                _ => s.limit = s.exact()?.start,
            }
        }
        Ok(s)
    }
}

impl<'w> Segments<'w, '_> {
    /// Blocks and chunk entries looked at so far: what the module docs of `read/segments.rs` bound.
    pub fn visits(&self) -> usize {
        self.visits
    }

    /// Items decoded so far to cut blocks under a leaf block: those of the blocks of 16 items it cuts finer, and of
    /// the open items, whose sums are not kept. The cut takes coarser blocks from the sums the parsed chunks keep.
    pub fn items_decoded(&self) -> usize {
        self.leaf.as_ref().map_or(0, |t| t.decoded)
    }

    /// The chunk holding ordinal `o`: the one held where it holds it, else looked up and held, so the segments of one
    /// chunk look it up once. None when no chunk holds it.
    fn chunk_holding(&mut self, o: u64) -> Result<Option<&Located<'w>>, StoreError> {
        if !self.held.as_ref().is_some_and(|c| c.holds(o)) {
            let Some(c) = self.reads.located_of(o)? else { return Ok(None) };
            self.held = Some(c);
        }
        Ok(self.held.as_ref())
    }

    /// The chunk held, where it holds each ordinal of `first..end`.
    fn held_over(&self, first: u64, end: u64) -> Option<&Located<'w>> {
        self.held.as_ref().filter(|c| c.holds(first) && end <= c.entry.end_item())
    }

    /// Items held with ordinals `first..end`: inside the chunk held, each of them, looked up only outside it.
    fn held_between(&self, first: u64, end: u64) -> Result<u64, StoreError> {
        match self.held_over(first, end) {
            Some(_) => Ok(end - first),
            None => self.reads.held_between(first, end),
        }
    }

    /// The chunk units of an overview; None for strict checks.
    fn units(&self) -> Option<Units> {
        self.overview.then_some(Units {
            window: self.window,
            leaf_window: self.leaf_window,
            from: self.from,
            past: self.past,
        })
    }

    /// The chunk unit holding ordinal `at`.
    fn unit_at(&mut self, at: u64) -> Result<Option<usize>, StoreError> {
        let Some(units) = self.units() else { return Ok(None) };
        if self.not_unit.contains(&at) {
            return Ok(None);
        }
        // a leaf node over `at` covers an item of each chunk it overlaps, none of them a unit: nothing looked up
        if let Some(n) = self.reads.nodes_over(at) {
            self.not_unit = n;
            return Ok(None);
        }
        let Some((ci, e)) = self.chunk_holding(at)?.map(|c| (c.i, c.entry)) else {
            return Ok(None);
        };
        if units.is_entry(self.reads, ci, &e) {
            return Ok(Some(ci));
        }
        self.not_unit = e.first_item..e.end_item();
        Ok(None)
    }

    /// The ordinals of the items starting in the range: an overview finds them the first time it cuts finer than a
    /// leaf block, reading the chunks holding the range's ends.
    fn exact(&mut self) -> Result<Range<u64>, StoreError> {
        if let Some(e) = &self.exact {
            return Ok(e.clone());
        }
        let e = self.reads.span_ordinals(self.span)?;
        self.inside = self.reads.cut_chunks(&e)?;
        self.exact = Some(e.clone());
        Ok(e)
    }

    /// Whether the cut may take the items of chunk `ci` to cut finer than a leaf block, with the range's chunks `inside`
    /// and an overview's `units`: those of the range's chunks, read as any query reads them, but a chunk unit; another's
    /// read through the one check, false when it does not read: with strict checks any, in an overview one holding an
    /// item reaching into the range.
    /// It takes the chunk's entry, None for the open items: an overview's units judge by it.
    fn may_items_of<'r>(
        reads: &'r EventReads<'_>,
        inside: Range<usize>,
        units: Option<Units>,
    ) -> impl Fn(usize, Option<&Entry>) -> Result<bool, StoreError> + use<'r> {
        move |ci, e| match (units, inside.contains(&ci)) {
            (Some(u), true) => Ok(!e.is_some_and(|e| u.is_entry(reads, ci, e))),
            (_, true) => Ok(true),
            (Some(u), false) => {
                if u.holds(reads, ci, e) && !e.is_some_and(|e| u.is_entry(reads, ci, e)) {
                    reads.try_read(ci)
                } else {
                    Ok(false)
                }
            }
            (None, false) => reads.try_read(ci),
        }
    }

    /// Whether the cut may take the items of chunk `ci` to judge a block of a leaf block or more: an overview none.
    fn may_cut(&self) -> impl Fn(usize) -> Result<bool, StoreError> + use<'_> {
        let strict = Self::may_items_of(self.reads, self.inside.clone(), None);
        let overview = self.overview;
        // strict checks have no units, which alone take the entry
        move |ci| if overview { Ok(false) } else { strict(ci, None) }
    }

    /// Whether leaf block `block`, wide as it is, is given whole: it is narrower than the leaf window, and the times that
    /// would cut it are on another PC.
    fn is_coarse(&self, block: &Range<u64>) -> Result<bool, StoreError> {
        Ok(self.overview
            && self.leaf_window > self.window
            && self.reads.narrower(block.clone(), self.leaf_window, &|_| Ok(false))? == Some(true)
            && self.reads.lacks_times(block)?)
    }

    /// Ask another PC at once for the times of the chunks the cut reads from leaf block `base` on, up to
    /// [LEAVES_ASKED_MAX] wide leaf blocks: one after another each would cost a way there and back.
    fn ask_ahead(&mut self, base: u64) -> Result<(), StoreError> {
        let reads = self.reads;
        if !self.overview || !reads.may_be_away() || base < self.asked_to {
            return Ok(());
        }
        let past = self.exact()?.end.min(reads.end_ordinal());
        let mut chunks: Vec<Located<'_>> = Vec::new();
        let (mut at, mut wide) = (base, 0);
        for _ in 0..LEAVES_LOOKED_AT_MAX {
            if at >= past.max(base + 1) || wide >= LEAVES_ASKED_MAX {
                break;
            }
            let end = at.saturating_add(LEAF as u64);
            let block = at..end.min(reads.end_ordinal());
            let is_cut = at == base || reads.narrower(block.clone(), self.window, &|_| Ok(false))? == Some(false);
            if is_cut && !self.is_coarse(&block)? {
                wide += 1;
                let near = chunks.last().cloned();
                reads.each_chunk_span(&block, near.as_ref(), |c, _| {
                    if chunks.last().is_none_or(|l| l.i < c.i) {
                        chunks.push(c.clone());
                    }
                    Ok(())
                })?;
            }
            at = end;
        }
        self.asked_to = at;
        self.asked.push(reads.ask_times(&chunks));
        Ok(())
    }

    /// What block `first..` of `1 << s` ordinals holds.
    fn reach(&mut self, s: u32, first: u64) -> Result<Reach, StoreError> {
        let reads = self.reads;
        let end = first.saturating_add(1 << s).min(reads.end_ordinal());
        if s >= LEAF_SHIFT {
            return Ok(match self.held_between(first, end)? {
                0 => Reach::Empty,
                1 => Reach::Segment,
                // a pruned track's leaf block is given whole from its summary, however wide
                _ if s == LEAF_SHIFT && reads.is_pruned() => Reach::Segment,
                // an overview cuts a block over a chunk a read found bad down to leaf blocks, and finer, from the
                // range's chunks, a leaf block over one found damaged or spanning a window or more; a leaf block over
                // salvaged chunks narrower than a window is given whole from its summary
                _ if self.overview
                    && reads.over_found_bad(&(first..end))?
                    && (s > LEAF_SHIFT || reads.over_known_damaged(&(first..end))?) =>
                {
                    Reach::Wide
                }
                _ => match reads.narrower(first..end, self.window, &self.may_cut())? {
                    None => Reach::Empty,
                    Some(true) => Reach::Segment,
                    Some(false) if s == LEAF_SHIFT && self.is_coarse(&(first..end))? => Reach::Segment,
                    Some(false) => Reach::Wide,
                },
            });
        }
        let n = self.small(s, first)?;
        Ok(match n.count {
            // ordinals of a chunk the cut may not take: none known is nothing to give; else cut down to them
            0 => Reach::Empty,
            _ if n.unknown => Reach::Wide,
            1 => Reach::Segment,
            _ if narrow(&n.summary().into(), self.window) => Reach::Segment,
            _ => Reach::Wide,
        })
    }

    /// The block `first..` of `1 << s` ordinals, under a leaf block, from its leaf block's items.
    fn small(&mut self, s: u32, first: u64) -> Result<Small, StoreError> {
        if self.overview {
            self.exact()?;
        }
        let base = first >> LEAF_SHIFT << LEAF_SHIFT;
        self.ask_ahead(base)?;
        let reads = self.reads;
        let may = Self::may_items_of(reads, self.inside.clone(), self.units());
        if self.leaf.as_ref().is_none_or(|t| t.base != base) {
            let tree = self.leaf.get_or_insert_with(LeafTree::new);
            tree.build(reads, base, &may, self.held.as_ref())?;
        }
        let tree = self.leaf.get_or_insert_with(LeafTree::new);
        tree.get(reads, s, first)
    }

    /// The segment's block holding ordinal `at`, looked for from blocks of `1 << widest`: its shift,
    /// first ordinal and whether it holds items.
    fn locate(&mut self, at: u64, widest: u32) -> Result<(u32, u64, bool), StoreError> {
        for s in (0..=widest).rev() {
            let first = at >> s << s;
            self.visits += 1;
            match self.reach(s, first)? {
                Reach::Wide => {}
                Reach::Empty => return Ok((s, first, false)),
                Reach::Segment => return Ok((s, first, true)),
            }
        }
        unreachable!("a block of one ordinal is never wide")
    }

    /// The next segment of the items before `limit` that reach into the range: the blocks are looked at from the
    /// widest down, a block passed over when what is known of its items ends at or before the range's start.
    fn next_reaching(&mut self) -> Result<Option<Segment>, StoreError> {
        while let Some((s, first)) = self.stack.pop() {
            if first >= self.limit {
                continue;
            }
            self.visits += 1;
            let end = first.saturating_add(1 << s).min(self.reads.end_ordinal());
            if end <= self.units_done {
                continue;
            }
            let halves = |stack: &mut Blocks| {
                if s > 0 {
                    stack.push((s - 1, first + (1 << (s - 1))));
                    stack.push((s - 1, first));
                }
            };
            // a block crossing the limit is wider than a segment before it, one over items given already is cut to the others
            if end > self.limit || first < self.units_done {
                halves(&mut self.stack);
                continue;
            }
            if self.overview {
                // a block inside a chunk unit gives the chunk once; one over such a chunk and others is cut
                let (reads, chunks) = (self.reads, self.reads.chunks_in(&(first..end))?);
                let units = self.units().expect("an overview has units");
                // each chunk entry looked at is a visit: those without leaf nodes, not every chunk of the block
                let mut looked = 0;
                let unit = reads.find_nodeless(chunks.clone(), |ci| {
                    looked += 1;
                    units.is(reads, ci)
                });
                self.visits += looked;
                let unit = unit?;
                if let Some(ci) = unit {
                    // the open items and lost ones are of no chunk: a block over them too is cut
                    let past = self.reads.chunk_entry(ci)?.map_or(end, |e| e.end_item());
                    if chunks.len() > 1 || past < end {
                        // passed over when the chunks' entries say nothing reaches in
                        if self.reads.known_end(first..end, &|_| Ok(false), true)?.is_some_and(|e| e > self.from) {
                            halves(&mut self.stack);
                        }
                        continue;
                    }
                    let unit = self.unit(ci, first)?;
                    self.units_done = past;
                    match unit.filter(|g| g.end() > self.from) {
                        Some(g) => return Ok(Some(g)),
                        None => continue,
                    }
                }
            }
            if !self.may_reach(s, first, end)? {
                continue;
            }
            if self.overview && s >= LEAF_SHIFT {
                match self.reach(s, first)? {
                    Reach::Empty => {}
                    Reach::Wide => halves(&mut self.stack),
                    Reach::Segment => {
                        if let Some(seg) = self.whole(first, end)?.filter(|g| g.end() > self.from) {
                            return Ok(Some(seg));
                        }
                    }
                }
                continue;
            }
            if s > 0 {
                halves(&mut self.stack);
                continue;
            }
            let n = self.small(0, first)?;
            return Ok(Some(Segment::Single {
                ordinal: first,
                start: n.first,
                end: n.latest_end,
                flags: n.flags,
            }));
        }
        if let Some((s, first)) = self.straddle.take() {
            let end = first.saturating_add(1 << s);
            return Ok(self.whole(first, end)?.filter(|g| g.end() > self.from));
        }
        Ok(None)
    }

    /// Whether what is known of the items of block `first..end` of `1 << s` ordinals, without judging a chunk, may
    /// end after the range's start: items the cut may not take are left out, which it never gives one by one; an
    /// overview takes a block of a leaf block or more from summaries, a chunk without leaf nodes at its directory
    /// entry's latest end.
    fn may_reach(&mut self, s: u32, first: u64, end: u64) -> Result<bool, StoreError> {
        if s < LEAF_SHIFT {
            let n = self.small(s, first)?;
            return Ok(n.count > 0 && n.latest_end > self.from);
        }
        let end = end.min(self.reads.end_ordinal());
        let known = self.reads.known_end(first..end, &self.may_cut(), self.overview)?;
        Ok(known.is_some_and(|e| e > self.from))
    }

    /// The segment of the items from `self.at` on; None past the range.
    fn next_in_range(&mut self) -> Result<Option<Segment>, StoreError> {
        loop {
            // past the range's last item, once found, no block holds an item of the range
            if self.at >= self.range.end || self.exact.as_ref().is_some_and(|e| self.at >= e.end) {
                return Ok(None);
            }
            if let Some(ci) = self.unit_at(self.at)? {
                let seg = self.unit(ci, self.at)?;
                self.first = false;
                self.at = self.reads.chunk_entry(ci)?.map_or(self.range.end, |e| e.end_item());
                match seg {
                    Some(seg) => return Ok(Some(seg)),
                    None => continue,
                }
            }
            // blocks wider than `at`'s alignment hold segments given already: cut before
            let widest = if self.first {
                self.top
            } else {
                self.at.trailing_zeros().min(self.top)
            };
            let (s, first, items) = self.locate(self.at, widest)?;
            self.first = false;
            let end = first.saturating_add(1 << s);
            if self.overview && s < LEAF_SHIFT {
                // cut finer than a leaf block before the range's first item: go on from that item, as strict starts
                let start = self.exact()?.start;
                if end <= start {
                    let at = std::mem::replace(&mut self.at, start);
                    self.first = true;
                    if self.limit < start {
                        // the walk began with a chunk unit: what follows it before that item was not looked at for items
                        // reaching in
                        (self.stack, self.limit, self.units_done) = (Blocks::of((self.top, 0)), start, at);
                        if let Some(seg) = self.next_reaching()? {
                            return Ok(Some(seg));
                        }
                    }
                    continue;
                }
            }
            self.at = end;
            let seg = match (items, self.overview && s >= LEAF_SHIFT) {
                (false, _) => None,
                (true, true) => self.whole(first, end)?,
                (true, false) => self.segment(s, first, end)?,
            };
            if seg.is_some() {
                return Ok(seg);
            }
        }
    }

    /// Chunk unit `ci` from ordinal `from` on, as its directory entry says: nothing for a chunk a read found damaged
    /// that holds no item of the range, its damage for one that does. A whole chunk's flags come from the sums kept
    /// of it; a part's are unknown on a track that carries flags.
    fn unit(&self, ci: usize, from: u64) -> Result<Option<Segment>, StoreError> {
        let reads = self.reads;
        let e = reads.chunk_entry(ci)?.expect("a unit is a chunk");
        if reads.known_damaged(ci)? {
            return if reads.may_hold_ticks(ci, Some(&e), self.from, self.past) {
                Err(StoreError::Damaged(e.damage()))
            } else {
                Ok(None)
            };
        }
        let first = from.max(e.first_item);
        let flags = match (reads.flagged(), first == e.first_item) {
            (false, _) => Some(0),
            (true, true) => reads.kept_flags(ci)?,
            (true, false) => None,
        };
        Ok(Some(Segment::Entries {
            first,
            past: e.end_item(),
            count: e.end_item() - first,
            start: e.first_tick,
            end: e.latest_end.max(e.last_tick),
            flags,
            unread: u32::try_from(reads.unverified_in(ci..ci + 1)?).expect("one chunk"),
        }))
    }

    /// The segment of all the items of block `first..end`, through [EventReads::node].
    fn whole(&self, first: u64, end: u64) -> Result<Option<Segment>, StoreError> {
        let reads = self.reads;
        let end = end.min(reads.end_ordinal());
        let Some(a) = reads.next_held(first)?.filter(|a| *a < end) else {
            return Ok(None);
        };
        let past = reads.prev_held(end)?.map_or(end, |o| o + 1);
        // a leaf block over salvaged chunks, from its summary as over unread chunks: no chunk read
        if self.overview
            && reads.over_found_bad(&(a..past))?
            && !reads.over_known_damaged(&(a..past))?
            && let Some(n) = reads.taken(a..past)?
        {
            return Ok(Some(make(a, past, self.held_between(a, past)?, n)));
        }
        match reads.node(a..past)? {
            Some(n) => Ok(Some(make(a, past, self.held_between(a, past)?, n))),
            None => Ok(None),
        }
    }

    /// The segment of block `first..end` of `1 << s` ordinals: its items starting in the range.
    fn segment(&mut self, s: u32, first: u64, end: u64) -> Result<Option<Segment>, StoreError> {
        let reads = self.reads;
        let exact = self.exact()?;
        let (from, to) = (first.max(exact.start), end.min(exact.end));
        if s < LEAF_SHIFT && from == first && to == end {
            // a block holding an item at each of its ordinals, as most do: its ends known without the directory
            let n = self.small(s, first)?;
            if u64::from(n.count) == end - first {
                return Ok(Some(make(first, end, end - first, self.unread_under(n, first, end)?)));
            }
        }
        let Some(a) = reads.next_held(from)?.filter(|a| *a < to) else {
            return Ok(None);
        };
        let past = reads.prev_held(to)?.map_or(to, |o| o + 1);
        let count = self.held_between(a, past)?;
        let inside = from == first && to == end;
        let n = if s < LEAF_SHIFT && inside {
            let n = self.small(s, first)?;
            Some(self.unread_under(n, first, end)?)
        } else {
            reads.node(a..past)?
        };
        Ok(n.map(|n| make(a, past, count, n)))
    }

    /// The summary of block `first..end` from its small summary `n`, the chunks under it no read checked counted
    /// unread as [EventReads::node] counts them: sums kept apart answer it without reading those chunks.
    fn unread_under(&mut self, n: Small, first: u64, end: u64) -> Result<EventSummary, StoreError> {
        self.chunk_holding(first)?;
        let unread = match self.held_over(first, end) {
            Some(c) => usize::from(c.get() == Verdict::Unverified),
            None => self.reads.unverified_over(&(first..end))?,
        };
        Ok(EventSummary { unread: u32::try_from(unread).unwrap_or(u32::MAX), ..n.summary() })
    }
}

/// The segment of `count` items with ordinals `a..past` and summary `n`.
fn make(a: u64, past: u64, count: u64, n: EventSummary) -> Segment {
    match count {
        1 => Segment::Single {
            ordinal: a,
            start: n.first_start,
            end: n.latest_end,
            flags: n.flags,
        },
        _ => Segment::Group {
            first: a,
            past,
            count,
            start: n.first_start,
            end: n.latest_end,
            flags: n.flags,
            unread: n.unread,
        },
    }
}

impl Iterator for Segments<'_, '_> {
    type Item = Result<Segment, StoreError>;

    fn next(&mut self) -> Option<Self::Item> {
        if self.failed {
            return None;
        }
        let next = match self.next_reaching() {
            Ok(None) => self.next_in_range(),
            other => other,
        };
        match next {
            Ok(s) => s.map(Ok),
            Err(e) => {
                self.failed = true;
                Some(Err(e))
            }
        }
    }
}
