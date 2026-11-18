//! Segments of an events track for drawing at a zoom level: an item alone, or a run of items too close together to
//! tell apart, with its count and flags. The port of `eventfull_legacy`'s segmentation (P2555#17nov-2314b) onto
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
//!   directory entry, its flags unknown and nothing read, when the entry spans less than a window or the chunk holds
//!   no item of the range. Else it is read as zoomed in.
//!
//! Chunks are judged as [EventReads::node] judges them: unchecked ones counted unread, a chunk a read found bad read
//! again for its items. A block over a chunk a read found bad, salvaged included, is cut finer, as a wide one is, so
//! damage outside the range never fails an overview. It gives [StoreError::Damaged] when a chunk holding items starting
//! in the range is known damaged; after a count of the range, exactly when strict does. A damaged chunk of items
//! reaching in gives none of them, as with strict checks.
//!
//! Drawing a window: [EventReads::segments] over the visible range, with `window` the ticks of about one pixel. It
//! gives first what starts before the range and reaches into it (a span that began left of the view): with strict
//! checks or zoomed in each such item alone, zoomed out the blocks or chunk entries holding one. Then
//! the segments of the range, in order. A segment is at most a window wide but often narrower, up to the blocks'
//! halving: the view merges adjacent segments whose gap is under its threshold (the prototype's 3 px) into one drawn
//! group and draws their counts as the group's density histogram. A [Segment::Entries] is drawn without flags.
//!
//! Cost: the segments are found from the largest block on, a block cut in two when it is too wide. A block of 2048
//! items or more is judged from the directory's leaf nodes and [Pyramid](super::pyramid::Pyramid) without reading a
//! chunk wherever they cover it; a narrower one from the items of its 2048-item block, decoded once, which reads that
//! block's chunks (in an overview only those holding items of the range, reaching in included). With `C` the range's
//! ticks over `window` and `L` the items in the range spanning a window or more, the blocks of one size that are cut
//! are at most `C + 2 + L`: such a block spans a window, and the blocks of one size hold items of disjoint stretches of
//! starts. So a range looks at no more than `2 (C + 2 + L)` blocks per size, over at most 64 sizes (about 24 for 10 M
//! items), and reads chunks only for 2048-item blocks that are cut: at most `C + 2 + L`, none where every such block
//! spans less than a window, as zoomed out. Zoomed in, an overview reads at most the chunks holding items of the range,
//! reaching in included, a number bounded by the range, not the window: a window narrower than a leaf block over a huge
//! range is the caller's mistake, and the iterator is lazy, so the caller can stop. The items reaching in are found
//! lazily, from the widest block down, a block passed over when its known latest end is at or before the range's start:
//! each one given costs at most two blocks per size, the first is given before the next is looked for. The counts do
//! not grow with the number of items. What each segment says goes through [EventReads::node], except a segment of under
//! 2048 items, whose items were just read from checked chunks, and a [Segment::Entries], from the directory.

use std::ops::Range;

use eventfull_time::TickSpan;

use super::events::{MayRead, narrow};
use super::pyramid::level_shift;
use super::{ChunkChecks, EventReads, EventSummary};
use crate::error::StoreError;

/// One piece of an events track to draw, see the [module docs](self).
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
    /// ordinals in `first..past`, from the chunk's first start to its latest end; their flags unknown. `unread` is 1
    /// when no read checked the chunk yet.
    Entries {
        first: u64,
        past: u64,
        count: u64,
        start: i64,
        end: i64,
        unread: u32,
    },
}

impl Segment {
    /// The start of its first item.
    pub fn start(&self) -> i64 {
        match *self {
            Segment::Single { start, .. } | Segment::Group { start, .. } | Segment::Entries { start, .. } => start,
        }
    }

    /// The latest end of its items.
    pub fn end(&self) -> i64 {
        match *self {
            Segment::Single { end, .. } | Segment::Group { end, .. } | Segment::Entries { end, .. } => end,
        }
    }

    /// The OR of its items' flags; None when they are unknown ([Segment::Entries]).
    pub fn flags(&self) -> Option<u32> {
        match *self {
            Segment::Single { flags, .. } | Segment::Group { flags, .. } => Some(flags),
            Segment::Entries { .. } => None,
        }
    }

    /// Items in it.
    pub fn count(&self) -> u64 {
        match *self {
            Segment::Single { .. } => 1,
            Segment::Group { count, .. } | Segment::Entries { count, .. } => count,
        }
    }

    /// The ordinals it spans.
    pub fn ordinals(&self) -> Range<u64> {
        match *self {
            Segment::Single { ordinal, .. } => ordinal..ordinal + 1,
            Segment::Group { first, past, .. } | Segment::Entries { first, past, .. } => first..past,
        }
    }
}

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
    fn join(a: Small, b: Small) -> Small {
        let unknown = a.unknown || b.unknown;
        match (a.count, b.count) {
            (0, _) => Small { unknown, ..b },
            (_, 0) => Small { unknown, ..a },
            _ => Small {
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

/// The blocks of one leaf block, from its items: level `m` holds its blocks of `1 << m` items, from offset
/// `2 * LEAF - (2 * LEAF >> m)`.
struct LeafTree {
    /// The leaf block's first ordinal
    base: u64,
    nodes: Vec<Small>,
}

impl LeafTree {
    fn offset(m: u32) -> usize {
        2 * LEAF - ((2 * LEAF) >> m)
    }

    /// The tree of the leaf block from `base`, its items read by `reads` where `may` lets it, the ordinals of the
    /// chunks it doesn't unknown.
    fn build(&mut self, reads: &EventReads<'_>, base: u64, may: &MayRead<'_>) -> Result<(), StoreError> {
        self.base = base;
        self.nodes.resize(2 * LEAF - 1, Small::default());
        let block = base..base.saturating_add(LEAF as u64);
        // the chunks `may` refuses, the open items as one, in order
        let mut refused: Vec<Range<u64>> = Vec::new();
        for (ci, span) in reads.chunk_spans(&block) {
            if !may(ci)? {
                refused.push(span);
            }
        }
        let (open, held) = reads.open_part();
        let open_span = block.start.max(held.start)..block.end.min(held.end);
        if !open_span.is_empty() && !may(open)? {
            refused.push(open_span);
        }
        // every leaf written once: held items, unknown ordinals, and empty ones between
        let leaves = self.nodes.get_mut(..LEAF).expect("the tree holds its leaves");
        let mut next = 0usize;
        let mut at = block.start;
        let unknown = Small { unknown: true, ..Small::default() };
        for r in refused.into_iter().chain(std::iter::once(block.end..block.end)) {
            reads.scan(at..r.start, false, |b| {
                // ordinals from `base` on, below `base + LEAF`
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
                core::ops::ControlFlow::Continue(())
            })?;
            fill(leaves, &mut next, (r.start - base) as usize, Small::default());
            fill(leaves, &mut next, (r.end - base) as usize, unknown);
            at = r.end;
        }
        for m in 1..=LEAF_SHIFT {
            let (below, here) = (Self::offset(m - 1), Self::offset(m));
            for i in 0..LEAF >> m {
                let a = *self.nodes.get(below + 2 * i).expect("within the level below");
                let b = *self.nodes.get(below + 2 * i + 1).expect("within the level below");
                *self.nodes.get_mut(here + i).expect("within the level") = Small::join(a, b);
            }
        }
        Ok(())
    }

    /// The block of `1 << m` items from ordinal `first`, inside the tree's leaf block.
    fn get(&self, m: u32, first: u64) -> Small {
        let i = ((first - self.base) >> m) as usize;
        *self.nodes.get(Self::offset(m) + i).expect("a block inside the leaf block")
    }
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
    from: i64,
    past: Option<i64>,
}

impl Units {
    fn is(&self, reads: &EventReads<'_>, ci: usize) -> bool {
        let Some(e) = reads.chunk_entry(ci) else { return false };
        let narrow = i128::from(e.latest_end.max(e.last_tick)) - i128::from(e.first_tick) < i128::from(self.window);
        reads.nodeless(ci) && (narrow || !self.holds(reads, ci))
    }

    /// Whether chunk `ci` may hold an item of the range: one starting in it or reaching into it.
    fn holds(&self, reads: &EventReads<'_>, ci: usize) -> bool {
        reads.may_hold_items(ci, self.from, self.past)
    }
}

/// The segments of [EventReads::segments], in order; after an error, none.
pub struct Segments<'r, 'a> {
    reads: &'r EventReads<'a>,
    window: u64,
    /// [ChunkChecks::Overview]: summaries where they answer, the range's chunks read only to cut finer than a leaf block
    overview: bool,
    span: TickSpan,
    /// The range's start tick: items ending after it reach into the range
    from: i64,
    /// The tick past the range's starts; None for every tick from `from` on
    past: Option<i64>,
    /// Blocks before `limit` still to look at for items reaching into the range, the next on top
    stack: Vec<(u32, u64)>,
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
    /// Past the last chunk unit given as reaching in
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
    /// Blocks looked at
    visits: usize,
    failed: bool,
}

impl<'a> EventReads<'a> {
    /// The chunks holding items `ordinals`, the open items counted as the chunk past the last ([Self::open_part]).
    fn cut_chunks(&self, ordinals: &Range<u64>) -> Range<usize> {
        let chunks = self.chunks_in(ordinals);
        let (open, held) = self.open_part();
        match ordinals.start.max(held.start) < ordinals.end.min(held.end) {
            true => chunks.start.min(open)..open + 1,
            false => chunks,
        }
    }

    /// The segments to draw `range` with, where items closer than `window` ticks can't be told apart: those holding
    /// items that start before `range` and end after its start, then the segments of the items starting in `range`
    /// (an instant range: those starting at its tick). See the [module docs](self) for the rule, what each checks
    /// mode reads and gives at the ends, the bound and how a view draws a window. Window 0 gives every item alone:
    /// take what fits from the iterator.
    pub fn segments(&self, range: TickSpan, window: u64) -> Result<Segments<'_, 'a>, StoreError> {
        let overview = self.checks() == ChunkChecks::Overview;
        let (ordinals, exact) = match overview {
            true => (self.leaf_ordinals(range)?, None),
            false => {
                let o = self.span_ordinals(range)?;
                (o.clone(), Some(o))
            }
        };
        let past = match range.is_instant() {
            true => range.start().0.checked_add(1),
            false => Some(range.end().0),
        };
        let top = match self.end_ordinal() {
            0 | 1 => 0,
            end => (u64::BITS - (end - 1).leading_zeros()).min(u64::BITS - 1),
        };
        // an overview judges blocks from a leaf block up, from summaries
        let top = if overview { top.max(LEAF_SHIFT) } else { top };
        let mut s = Segments {
            reads: self,
            window,
            overview,
            span: range,
            from: range.start().0,
            past,
            stack: vec![(top, 0)],
            limit: ordinals.start,
            straddle: None,
            at: ordinals.start,
            inside: exact.as_ref().map_or(0..0, |e| self.cut_chunks(e)),
            exact,
            range: ordinals,
            units_done: 0,
            not_unit: 0..0,
            first: true,
            top,
            leaf: None,
            visits: 0,
            failed: false,
        };
        if overview && s.at < self.end_ordinal() && s.unit_at(s.at).is_none() {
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

impl Segments<'_, '_> {
    /// Blocks looked at so far: what the [module docs](self) bound.
    pub fn visits(&self) -> usize {
        self.visits
    }

    /// The chunk units of an overview; None for strict checks.
    fn units(&self) -> Option<Units> {
        self.overview.then_some(Units { window: self.window, from: self.from, past: self.past })
    }

    /// The chunk unit holding ordinal `at`.
    fn unit_at(&mut self, at: u64) -> Option<usize> {
        let units = self.units()?;
        if self.not_unit.contains(&at) {
            return None;
        }
        let ci = self.reads.chunk_index(at)?;
        if units.is(self.reads, ci) {
            return Some(ci);
        }
        self.not_unit = self.reads.chunk_entry(ci).map_or(0..0, |e| e.first_item..e.end_item());
        None
    }

    /// The ordinals of the items starting in the range: an overview finds them the first time it cuts finer than a
    /// leaf block, reading the chunks holding the range's ends.
    fn exact(&mut self) -> Result<Range<u64>, StoreError> {
        if let Some(e) = &self.exact {
            return Ok(e.clone());
        }
        let e = self.reads.span_ordinals(self.span)?;
        self.inside = self.reads.cut_chunks(&e);
        self.exact = Some(e.clone());
        Ok(e)
    }

    /// Whether the cut may take the items of chunk `ci` to cut finer than a leaf block, with the range's chunks `inside`
    /// and an overview's `units`: those of the range's chunks, read as any query reads them, but a chunk unit; another's
    /// read through the one check, false when it does not read: with strict checks any, in an overview one holding an
    /// item reaching into the range.
    fn may_items_of<'r>(
        reads: &'r EventReads<'_>,
        inside: Range<usize>,
        units: Option<Units>,
    ) -> impl Fn(usize) -> Result<bool, StoreError> + use<'r> {
        move |ci| match (units, inside.contains(&ci)) {
            (Some(u), true) => Ok(!u.is(reads, ci)),
            (_, true) => Ok(true),
            (Some(u), false) if u.holds(reads, ci) && !u.is(reads, ci) => reads.try_read(ci),
            (Some(_), false) => Ok(false),
            (None, false) => reads.try_read(ci),
        }
    }

    /// Whether the cut may take the items of chunk `ci` to judge a block of a leaf block or more: an overview none.
    fn may_cut(&self) -> Box<dyn Fn(usize) -> Result<bool, StoreError> + '_> {
        match self.overview {
            true => Box::new(|_| Ok(false)),
            false => Box::new(Self::may_items_of(self.reads, self.inside.clone(), None)),
        }
    }

    /// What block `first..` of `1 << s` ordinals holds.
    fn reach(&mut self, s: u32, first: u64) -> Result<Reach, StoreError> {
        let reads = self.reads;
        let end = first.saturating_add(1 << s).min(reads.end_ordinal());
        if s >= LEAF_SHIFT {
            return Ok(match reads.held_between(first, end) {
                0 => Reach::Empty,
                1 => Reach::Segment,
                // an overview takes no summary over a chunk a read found bad: such a block is cut finer, and under a
                // leaf block only the range's chunks are read
                _ if self.overview && reads.over_found_bad(&(first..end)) => Reach::Wide,
                _ => match reads.narrower(first..end, self.window, &*self.may_cut())? {
                    None => Reach::Empty,
                    Some(true) => Reach::Segment,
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
        let reads = self.reads;
        let may = Self::may_items_of(reads, self.inside.clone(), self.units());
        let tree = self.leaf.get_or_insert_with(|| LeafTree { base: u64::MAX, nodes: Vec::new() });
        if tree.base != base || tree.nodes.is_empty() {
            tree.build(reads, base, &may)?;
        }
        Ok(tree.get(s, first))
    }

    /// The segment's block holding ordinal `at`, looked for from blocks of `1 << widest`: its shift,
    /// first ordinal and whether it holds items.
    fn locate(&mut self, at: u64, widest: u32) -> Result<(u32, u64, bool), StoreError> {
        for s in (0..=widest).rev() {
            let first = at >> s << s;
            self.visits += 1;
            match self.reach(s, first)? {
                Reach::Wide => continue,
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
            let halves = |stack: &mut Vec<(u32, u64)>| {
                if s > 0 {
                    stack.extend([(s - 1, first + (1 << (s - 1))), (s - 1, first)]);
                }
            };
            // a block crossing the limit is wider than a segment before it
            if end > self.limit {
                halves(&mut self.stack);
                continue;
            }
            if self.overview {
                // a block inside a chunk unit gives the chunk once; one over such a chunk and others is cut
                let chunks = self.reads.chunks_in(&(first..end));
                let units = self.units().expect("an overview has units");
                if let Some(ci) = chunks.clone().find(|ci| units.is(self.reads, *ci)) {
                    if chunks.len() > 1 {
                        // passed over when the chunks' entries say nothing reaches in
                        if self.reads.known_end(first..end, &|_| Ok(false), true)?.is_some_and(|e| e > self.from) {
                            halves(&mut self.stack);
                        }
                        continue;
                    }
                    let unit = self.unit(ci, first)?;
                    self.units_done = self.reads.chunk_entry(ci).map_or(end, |e| e.end_item());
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
        let known = self.reads.known_end(first..end, &*self.may_cut(), self.overview)?;
        Ok(known.is_some_and(|e| e > self.from))
    }

    /// The segment of the items from `self.at` on; None past the range.
    fn next_in_range(&mut self) -> Result<Option<Segment>, StoreError> {
        loop {
            // past the range's last item, once found, no block holds an item of the range
            if self.at >= self.range.end || self.exact.as_ref().is_some_and(|e| self.at >= e.end) {
                return Ok(None);
            }
            if let Some(ci) = self.unit_at(self.at) {
                let seg = self.unit(ci, self.at)?;
                self.first = false;
                self.at = self.reads.chunk_entry(ci).map_or(self.range.end, |e| e.end_item());
                match seg {
                    Some(seg) => return Ok(Some(seg)),
                    None => continue,
                }
            }
            // blocks wider than `at`'s alignment hold segments given already: cut before
            let widest = match self.first {
                true => self.top,
                false => self.at.trailing_zeros().min(self.top),
            };
            let (s, first, items) = self.locate(self.at, widest)?;
            self.first = false;
            let end = first.saturating_add(1 << s);
            if self.overview && s < LEAF_SHIFT {
                // cut finer than a leaf block before the range's first item: go on from that item, as strict starts
                let start = self.exact()?.start;
                if end <= start {
                    (self.at, self.first) = (start, true);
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
    /// that holds no item of the range, its damage for one that does.
    fn unit(&self, ci: usize, from: u64) -> Result<Option<Segment>, StoreError> {
        let reads = self.reads;
        let e = reads.chunk_entry(ci).expect("a unit is a chunk");
        if reads.known_damaged(ci) {
            return match reads.may_hold_ticks(ci, self.from, self.past) {
                true => Err(StoreError::Damaged(e.at)),
                false => Ok(None),
            };
        }
        let first = from.max(e.first_item);
        Ok(Some(Segment::Entries {
            first,
            past: e.end_item(),
            count: e.end_item() - first,
            start: e.first_tick,
            end: e.latest_end.max(e.last_tick),
            unread: u32::try_from(reads.unverified_in(ci..ci + 1)).expect("one chunk"),
        }))
    }

    /// The segment of all the items of block `first..end`, through [EventReads::node].
    fn whole(&self, first: u64, end: u64) -> Result<Option<Segment>, StoreError> {
        let reads = self.reads;
        let end = end.min(reads.end_ordinal());
        let Some(a) = reads.next_held(first).filter(|a| *a < end) else {
            return Ok(None);
        };
        let past = reads.prev_held(end).map_or(end, |o| o + 1);
        Ok(reads.node(a..past)?.map(|n| make(a, past, reads.held_between(a, past), n)))
    }

    /// The segment of block `first..end` of `1 << s` ordinals: its items starting in the range.
    fn segment(&mut self, s: u32, first: u64, end: u64) -> Result<Option<Segment>, StoreError> {
        let reads = self.reads;
        let exact = self.exact()?;
        let (from, to) = (first.max(exact.start), end.min(exact.end));
        let Some(a) = reads.next_held(from).filter(|a| *a < to) else {
            return Ok(None);
        };
        let past = reads.prev_held(to).map_or(to, |o| o + 1);
        let count = reads.held_between(a, past);
        let inside = from == first && to == end;
        let n = match s < LEAF_SHIFT && inside {
            true => Some(self.small(s, first)?.summary()),
            false => reads.node(a..past)?,
        };
        Ok(n.map(|n| make(a, past, count, n)))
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
