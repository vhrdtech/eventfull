//! A track's chunk directory as [EventReads](super::EventReads) search it: the chunks' entries, the leaf nodes known
//! without reading a chunk, the summaries of aligned blocks over them ([Pyramid]), and the cell of each
//! chunk's verdict. The block summaries cost at most two 48-byte entries per leaf node over all
//! levels, added as the nodes are.
//!
//! The directory grows by appending: a writer's chunk list pushes each chunk as it is sealed, and a copy of the
//! directory shares every segment of [SEGMENT] entries, so appending to a copy copies only its last segment and a
//! seal costs O(1) however many chunks came before. A chunk that can't join (ordinals or ticks that can't be, or a
//! chunk out of order in time) fails the directory for good: the failure is kept, not found again at each read.
//!
//! Each chunk's [Verdict] is a cell of the track's [TrackVerdicts], shared by every copy of the directory, every reads
//! over it and every other reader of the store's [VerdictTable](crate::verdicts::VerdictTable). A summary that takes a
//! chunk's items from the leaf nodes without reading it gives a chunk whose verdict answers damage as damage, and
//! counts those no read checked yet, written here or not. Readers of one track see its chunks in the same order,
//! so a directory's cells are most often one stretch of the track's: then a range of chunks is judged a segment of
//! cells at a time, from the segments' counts.

use std::num::NonZeroU32;
use std::ops::Range;
use std::sync::Arc;

use eventfull_core::TrackId;

use super::Damage;
use super::events::LeafNode;
use super::pyramid::Pyramid;
use crate::error::{Refused, StoreError};
use crate::read::group_sums::ChunkSums;
pub(crate) use crate::verdicts::Verdict;
use crate::verdicts::{Answer, CELLS, Cells, TrackVerdicts, VerdictCell, by_segment};

/// Entries a segment of a [Directory] holds.
const SEGMENT: usize = 64;

/// One chunk of the directory.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Entry {
    /// Where its block is, for the damage a bad one gives ([Self::damage])
    pub at: Place,
    pub first_item: u64,
    pub count: u64,
    pub first_tick: i64,
    pub last_tick: i64,
    pub latest_end: i64,
}

/// Where a chunk's block lies: [Damage] without the ordinals its entry holds.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Place {
    pub source: usize,
    pub offset: u64,
    pub len: u64,
}

impl From<Damage> for Place {
    fn from(d: Damage) -> Self {
        Self { source: d.source, offset: d.offset, len: d.len }
    }
}

impl Entry {
    /// The damage the chunk gives when it does not read: where it lies and its items.
    pub(crate) fn damage(&self) -> Damage {
        Damage::new(self.at.source, self.at.offset, self.at.len).with_ordinals(self.first_item, self.end_item())
    }

    /// Past its last item; the directory refuses an entry where this overflows.
    pub(crate) fn end_item(&self) -> u64 {
        self.first_item.saturating_add(self.count)
    }

    /// A mark of what a check holds the chunk's head against, its first item aside (the cell's key): two entries of
    /// one chunk with different marks say different things of it.
    fn mark(&self) -> NonZeroU32 {
        let mut h: u64 = 0xcbf2_9ce4_8422_2325;
        for v in [self.count, self.first_tick as u64, self.last_tick as u64, self.latest_end as u64] {
            h = (h ^ v).wrapping_mul(0x0100_0000_01b3);
        }
        NonZeroU32::new((h ^ (h >> 32)) as u32 | 1).expect("bit 0 is set")
    }
}

/// A growing array kept as shared segments of [SEGMENT] items: a copy shares all of them, and appending to a copy
/// copies only its last segment. Every segment but the last is full.
#[derive(Debug, Clone)]
struct Segmented<T> {
    segments: Vec<Arc<Vec<T>>>,
    len: usize,
}

impl<T> Default for Segmented<T> {
    fn default() -> Self {
        Self { segments: Vec::new(), len: 0 }
    }
}

impl<T: Clone> Segmented<T> {
    fn push(&mut self, t: T) {
        match self.segments.last_mut() {
            Some(last) if last.len() < SEGMENT => Arc::make_mut(last).push(t),
            _ => self.segments.push(Arc::new(vec![t])),
        }
        self.len += 1;
    }

    fn get(&self, i: usize) -> Option<&T> {
        self.segments.get(i / SEGMENT)?.get(i % SEGMENT)
    }

    fn last(&self) -> Option<&T> {
        self.segments.last()?.last()
    }

    /// Keep the first `len` items; a copy shares the segments before the cut.
    fn truncate(&mut self, len: usize) {
        if len >= self.len {
            return;
        }
        self.segments.truncate(len.div_ceil(SEGMENT));
        if let Some(last) = self.segments.last_mut() {
            Arc::make_mut(last).truncate(len - (len - 1) / SEGMENT * SEGMENT);
        }
        self.len = len;
    }

    /// The items from `i` on, in order.
    fn iter_from(&self, i: usize) -> impl Iterator<Item = &T> {
        (i..self.len).map(|i| self.get(i).expect("below the length"))
    }

    /// The index of the first item for which `pred` is false, `pred` true for a prefix of the items.
    fn partition_point(&self, pred: impl Fn(&T) -> bool) -> usize {
        let s = self.segments.partition_point(|s| s.last().is_some_and(&pred));
        match self.segments.get(s) {
            Some(seg) => s * SEGMENT + seg.partition_point(&pred),
            None => self.len,
        }
    }
}

/// A chunk's verdict cell, reached through its directory.
pub(crate) struct ChunkCell<'d> {
    dir: &'d Directory,
    i: usize,
}

impl VerdictCell for ChunkCell<'_> {
    fn get(&self) -> Verdict {
        self.dir.verdict(self.i)
    }

    fn advance(&self, v: Verdict) {
        self.dir.record(self.i, v);
    }
}

/// Why a directory failed: the first chunk that couldn't join.
#[derive(Debug, Clone, Copy)]
enum Failed {
    /// Ordinals past u64 or a last tick before the first.
    Damaged(Damage),
    /// A chunk starting before the last start of the chunk before it.
    Unordered,
    /// A chunk whose entry says other things of it than the entry its shared verdict was first judged by.
    EntryDiffers { first_item: u64 },
}

/// A track's chunk directory, see the [module docs](self).
#[derive(Debug, Clone)]
pub(crate) struct Directory {
    entries: Segmented<Entry>,
    /// Each chunk's place among the chunks pushed, which a fetch takes
    given: Segmented<usize>,
    /// Items of the chunks before each chunk
    held: Segmented<u64>,
    /// Items of all the chunks
    total: u64,
    /// The chunks with ordinals no chunk holds right before them, past the chunk before or past 0, in order
    gaps: Vec<usize>,
    /// Nodes of sealed items known without reading their chunks, by first item, disjoint, each inside the chunks
    nodes: Segmented<LeafNode>,
    /// The summaries of aligned blocks over `nodes`
    pyramid: Pyramid,
    /// The chunks no node covers an item of, in order
    nodeless: Segmented<usize>,
    verdicts: Arc<TrackVerdicts>,
    /// Each chunk's verdict cell in `verdicts`
    cells: Segmented<u32>,
    /// The segments of `verdicts` up to the last holding a cell of a chunk here
    view: Vec<Arc<Cells>>,
    /// The first chunk's cell, while each chunk's cell follows the one before: a range of chunks is then a range of
    /// cells
    base: Option<u32>,
    stretch: bool,
    /// Chunks pushed, kept or passed over
    pushed: usize,
    /// Whether a chunk starting before the last tick of the one before fails the directory: an events track's rule;
    /// a series' chunks are judged by its timeline's grid instead
    ticks_ordered: bool,
    failed: Option<Failed>,
}

impl Directory {
    /// An empty directory, its chunks' verdicts in `verdicts`.
    pub(crate) fn new(verdicts: Arc<TrackVerdicts>) -> Self {
        Self {
            entries: Segmented::default(),
            given: Segmented::default(),
            held: Segmented::default(),
            total: 0,
            gaps: Vec::new(),
            nodes: Segmented::default(),
            pyramid: Pyramid::default(),
            nodeless: Segmented::default(),
            verdicts,
            cells: Segmented::default(),
            view: Vec::new(),
            base: None,
            stretch: true,
            pushed: 0,
            ticks_ordered: true,
            failed: None,
        }
    }

    /// The directory of chunks `entries` (by first item), see [Self::push], without leaf nodes: what reads of items
    /// take, the nodes added by [Self::with_nodes] for summaries.
    pub(crate) fn build(verdicts: Arc<TrackVerdicts>, entries: Vec<Entry>) -> Self {
        let cells = verdicts.cells_of(entries.iter().map(|e| e.first_item));
        let mut d = Self::new(verdicts);
        for (e, c) in entries.into_iter().zip(cells) {
            d.push_at(e, c, None);
        }
        d
    }

    /// The directory of series chunks `entries` (by first item), see [Self::push]: chunks overlapping in time don't
    /// fail it, the series timeline refuses them.
    pub(crate) fn build_series(verdicts: Arc<TrackVerdicts>, entries: Vec<Entry>) -> Self {
        let cells = verdicts.cells_of(entries.iter().map(|e| e.first_item));
        let mut d = Self::new(verdicts);
        d.ticks_ordered = false;
        for (e, c) in entries.into_iter().zip(cells) {
            d.push_at(e, c, None);
        }
        d
    }

    /// A copy of this directory, which holds no node, with `nodes` (by first item); a directory a chunk failed asks
    /// for no node. A node is kept only where the chunks hold all its items, apart from the nodes before it.
    pub(crate) fn with_nodes(&self, nodes: impl FnOnce() -> Vec<LeafNode>) -> Self {
        debug_assert!(self.nodes.len == 0, "nodes are added once, to a directory built without them");
        let mut d = self.clone();
        if d.failed.is_some() {
            return d;
        }
        // stretches of ordinals the chunks hold, adjacent chunks joined
        let mut held_runs: Vec<Range<u64>> = Vec::new();
        for e in d.entries.iter_from(0) {
            match held_runs.last_mut() {
                Some(r) if r.end == e.first_item => r.end = e.end_item(),
                _ => held_runs.push(e.first_item..e.end_item()),
            }
        }
        let mut runs = held_runs.iter().peekable();
        for n in nodes() {
            let Some(n_end) = d.node_end(&n) else { continue };
            while runs.next_if(|r| r.end <= n.first_item).is_some() {}
            if runs.peek().is_some_and(|r| r.start <= n.first_item && n_end <= r.end) {
                d.keep_node(n);
            }
        }
        d.nodeless = Segmented::default();
        for i in 0..d.len() {
            if d.covers_none(i) {
                d.nodeless.push(i);
            }
        }
        d
    }

    /// Add leaf nodes `nodes` (by first item) to a directory that took its nodes ([Self::with_nodes]) and chunks
    /// since, as [Self::with_nodes] would have kept them: a node after the last one kept whose items the chunks hold
    /// all. Only the chunks from the first node added on are looked at again, so the cost is that of the nodes added.
    pub(crate) fn add_nodes(&mut self, nodes: impl IntoIterator<Item = LeafNode>) {
        if self.failed.is_some() {
            return;
        }
        let mut first = None;
        for n in nodes {
            let Some(n_end) = self.node_end(&n) else { continue };
            if self.holds_all(n.first_item..n_end) {
                first.get_or_insert(n.first_item);
                self.keep_node(n);
            }
        }
        let Some(first) = first else { return };
        // a chunk ending at or before the first node added is covered as it was
        let from = self.ending_after(first);
        self.nodeless.truncate(self.nodeless.partition_point(|c| *c < from));
        for i in from..self.len() {
            if self.covers_none(i) {
                self.nodeless.push(i);
            }
        }
    }

    /// The end of the last leaf node kept, 0 for none.
    pub(crate) fn nodes_end(&self) -> u64 {
        self.nodes.last().map_or(0, |n| n.first_item.saturating_add(n.items))
    }

    /// Whether the chunks hold every item of `items`, adjacent chunks joined.
    fn holds_all(&self, items: Range<u64>) -> bool {
        let i = self.ending_after(items.start);
        let mut end = match self.entry(i) {
            Some(e) if e.first_item <= items.start => e.end_item(),
            _ => return false,
        };
        for e in self.entries.iter_from(i + 1) {
            if end >= items.end || e.first_item != end {
                break;
            }
            end = e.end_item();
        }
        end >= items.end
    }

    /// Past the last item of `n` when it may follow the nodes kept: it holds an item, its ordinals can be, and it
    /// starts at or after the last one's end.
    fn node_end(&self, n: &LeafNode) -> Option<u64> {
        let end = n.first_item.checked_add(n.items).filter(|_| n.items > 0)?;
        let after = self.nodes.last().is_none_or(|l| l.first_item + l.items <= n.first_item);
        after.then_some(end)
    }

    /// Append chunk `e`, sealed after every chunk pushed so far, with `written` the leaf nodes of a chunk this process
    /// wrote (by first item, inside the chunk). Its verdict stays unverified: the writer knows its items, not the
    /// bytes its backing holds, so an overview counts it unread like any other. A chunk whose items an earlier chunk
    /// numbered already (a copy damage left) is passed over, and so are its nodes; one whose ordinals or ticks can't
    /// be (past u64, last tick before first), or that starts before the last start of the chunk before it, fails the
    /// directory. Every chunk gets its verdict cell, kept or not, so the track's readers see its chunks in one order.
    pub(crate) fn push(&mut self, e: Entry, written: Option<&[LeafNode]>) {
        let [c] = self.verdicts.cells_of([e.first_item])[..] else {
            unreachable!("one cell for one chunk")
        };
        self.push_at(e, c, written);
    }

    /// [Self::push] of chunk `e` whose verdict is cell `c`.
    fn push_at(&mut self, e: Entry, c: u32, written: Option<&[LeafNode]>) {
        let at = self.pushed;
        self.pushed += 1;
        if self.failed.is_some() {
            return;
        }
        if e.first_item.checked_add(e.count).is_none() || e.last_tick < e.first_tick {
            self.failed = Some(Failed::Damaged(e.damage()));
            return;
        }
        let end = self.entries.last().map_or(0, Entry::end_item);
        if e.count == 0 || e.first_item < end {
            return;
        }
        if self.ticks_ordered && self.entries.last().is_some_and(|l| l.last_tick > e.first_tick) {
            self.failed = Some(Failed::Unordered);
            return;
        }
        if self.view.len() * CELLS <= c as usize {
            let more = self.verdicts.segments_from(self.view.len());
            self.view.extend(more);
        }
        let seg = self.view.get(c as usize / CELLS).expect("the view holds every cell's segment");
        if !seg.claim(c as usize % CELLS, e.mark()) {
            self.failed = Some(Failed::EntryDiffers { first_item: e.first_item });
            return;
        }
        let i = self.entries.len;
        if e.first_item > end {
            self.gaps.push(i);
        }
        self.stretch &= self.base.is_none_or(|b| b as usize + i == c as usize);
        self.base.get_or_insert(c);
        self.cells.push(c);
        self.entries.push(e);
        self.given.push(at);
        self.held.push(self.total);
        // counts of chunks with disjoint ordinals below u64::MAX: no sum overflows
        self.total += e.count;
        for n in written.unwrap_or_default() {
            if let Some(n_end) = self.node_end(n)
                && n.first_item >= e.first_item
                && n_end <= e.end_item()
            {
                self.keep_node(*n);
            }
        }
        // a later chunk's nodes are inside it: whether a node covers this one is known now
        if self.covers_none(i) {
            self.nodeless.push(i);
        }
    }

    /// Whether no node covers an item of chunk `i`.
    fn covers_none(&self, i: usize) -> bool {
        let Some(e) = self.entry(i) else { return false };
        self.node_holding(e.first_item).is_none() && self.nodes_from(e.first_item).next().is_none_or(|n| n.first_item >= e.end_item())
    }

    /// Whether no leaf node covers an item of chunk `i`, as when the item tree does not read.
    pub(crate) fn nodeless(&self, i: usize) -> bool {
        let at = self.nodeless.partition_point(|c| *c < i);
        self.nodeless.get(at) == Some(&i)
    }

    /// The chunks of `chunks` no leaf node covers an item of, in order.
    pub(crate) fn nodeless_in(&self, chunks: Range<usize>) -> impl Iterator<Item = usize> {
        self.nodeless
            .iter_from(self.nodeless.partition_point(|c| *c < chunks.start))
            .copied()
            .take_while(move |c| *c < chunks.end)
    }

    /// The directory as reads take it: refused when a chunk failed it.
    pub(crate) fn checked(&self, track: TrackId) -> Result<(), StoreError> {
        match self.failed {
            None => Ok(()),
            Some(Failed::Damaged(d)) => Err(StoreError::Damaged(d)),
            Some(Failed::Unordered) => Err(StoreError::Refused(Refused::UnorderedTrack { id: track })),
            Some(Failed::EntryDiffers { first_item }) => Err(StoreError::Refused(Refused::EntriesDiffer { id: track, first_item })),
        }
    }

    /// Chunks kept.
    pub(crate) fn len(&self) -> usize {
        self.entries.len
    }

    pub(crate) fn entry(&self, i: usize) -> Option<&Entry> {
        self.entries.get(i)
    }

    pub(crate) fn first(&self) -> Option<&Entry> {
        self.entries.get(0)
    }

    pub(crate) fn last(&self) -> Option<&Entry> {
        self.entries.last()
    }

    /// The entries from chunk `i` on, with their indices.
    pub(crate) fn entries_from(&self, i: usize) -> impl Iterator<Item = (usize, &Entry)> {
        (i..).zip(self.entries.iter_from(i))
    }

    /// Chunk `i`'s place among the chunks pushed.
    pub(crate) fn given(&self, i: usize) -> usize {
        *self.given.get(i).expect("i names a chunk of the directory")
    }

    /// Items of the chunks before chunk `i`; all of them for `i` past the last.
    pub(crate) fn held_before(&self, i: usize) -> u64 {
        self.held.get(i).copied().unwrap_or(self.total)
    }

    /// The chunks of `chunks` with ordinals no chunk holds right before them, in order.
    pub(crate) fn gaps_in(&self, chunks: Range<usize>) -> &[usize] {
        let from = self.gaps.partition_point(|g| *g < chunks.start);
        let to = self.gaps.partition_point(|g| *g < chunks.end);
        self.gaps.get(from..to.max(from)).unwrap_or_default()
    }

    /// Items of all the chunks.
    pub(crate) fn held(&self) -> u64 {
        self.total
    }

    /// The index of the first chunk ending after `ordinal`.
    pub(crate) fn ending_after(&self, ordinal: u64) -> usize {
        // chunks of one size, the common case, are found by division
        if let Some(first) = self.entries.get(0)
            && let Some(k) = ordinal.checked_sub(first.first_item)
            && let Ok(i) = usize::try_from(k / first.count)
            && let Some(e) = self.entries.get(i)
            && e.first_item <= ordinal
            && ordinal < e.end_item()
        {
            return i;
        }
        self.entries.partition_point(|e| e.end_item() <= ordinal)
    }

    /// The index of the first chunk whose last start is at or after `tick`.
    pub(crate) fn reaching_start(&self, tick: i64) -> usize {
        self.entries.partition_point(|e| e.last_tick < tick)
    }

    /// The index of the first chunk whose first start is at or after `tick`.
    pub(crate) fn starting_from(&self, tick: i64) -> usize {
        self.entries.partition_point(|e| e.first_tick < tick)
    }

    /// The index of the chunk the directory took as chunk `given` of those pushed; None for one passed over.
    pub(crate) fn index_of(&self, given: usize) -> Option<usize> {
        let i = self.given.partition_point(|g| *g < given);
        (self.given.get(i) == Some(&given)).then_some(i)
    }

    /// The nodes from the first starting at or after `ordinal`, in order.
    pub(crate) fn nodes_from(&self, ordinal: u64) -> impl Iterator<Item = &LeafNode> {
        self.nodes.iter_from(self.nodes.partition_point(|n| n.first_item < ordinal))
    }

    /// The first node holding an item that starts at or after `tick`, with the node before it; nodes come in order of
    /// start as their chunks do.
    pub(crate) fn node_reaching(&self, tick: i64) -> (Option<&LeafNode>, Option<&LeafNode>) {
        let i = self.nodes.partition_point(|n| n.summary.last_start < tick);
        (i.checked_sub(1).and_then(|p| self.nodes.get(p)), self.nodes.get(i))
    }

    /// Keep leaf node `n`, after every node kept so far, and merge it into the block summaries.
    fn keep_node(&mut self, n: LeafNode) {
        self.nodes.push(n);
        self.pyramid.add(&n);
    }

    /// The summaries of aligned blocks over the leaf nodes.
    pub(crate) fn pyramid(&self) -> &Pyramid {
        &self.pyramid
    }

    /// The node holding `ordinal`; None when no node does.
    pub(crate) fn node_holding(&self, ordinal: u64) -> Option<&LeafNode> {
        let i = self.nodes.partition_point(|n| n.first_item <= ordinal).checked_sub(1)?;
        self.nodes.get(i).filter(|n| ordinal - n.first_item < n.items)
    }

    #[cfg(test)]
    pub(crate) fn node_count(&self) -> usize {
        self.nodes.len
    }

    #[cfg(test)]
    pub(crate) fn entries(&self) -> Vec<Entry> {
        self.entries.iter_from(0).copied().collect()
    }

    #[cfg(test)]
    pub(crate) fn nodes(&self) -> Vec<LeafNode> {
        self.nodes.iter_from(0).copied().collect()
    }

    /// Chunk `i`'s verdict cell: its segment and place in it.
    fn cell_at(&self, i: usize) -> (&Cells, usize) {
        let c = *self.cells.get(i).expect("i names a chunk of the directory") as usize;
        (self.view.get(c / CELLS).expect("the view holds every chunk's segment"), c % CELLS)
    }

    /// The sums kept apart of chunk `i`'s blocks of 128 items, made for its first item.
    pub(crate) fn group_sums(&self, i: usize) -> Option<Arc<ChunkSums>> {
        let e = self.entries.get(i)?;
        self.verdicts.group_sums(*self.cells.get(i)?, e.first_item)
    }

    /// Keep `sums` as chunk `i`'s, unless sums of it are kept.
    pub(crate) fn keep_group_sums(&self, i: usize, sums: impl FnOnce() -> Option<ChunkSums>) {
        let Some(&c) = self.cells.get(i) else { return };
        if self.group_sums(i).is_none()
            && let Some(s) = sums()
        {
            self.verdicts.keep_group_sums(c, s);
        }
    }

    pub(crate) fn verdict(&self, i: usize) -> Verdict {
        let (cells, off) = self.cell_at(i);
        cells.get(off)
    }

    /// Move chunk `i`'s verdict forward to what a read of it found, for every reader of the track.
    pub(crate) fn record(&self, i: usize, v: Verdict) {
        let (cells, off) = self.cell_at(i);
        self.verdicts.advance(cells, off, v);
    }

    /// What a read in mode `salvage` answers of chunk `i` ([Verdict::answer]).
    pub(crate) fn answer(&self, i: usize, salvage: bool) -> Answer {
        self.verdict(i).answer(salvage)
    }

    /// Chunk `i`'s verdict cell, for a read that records through it.
    pub(crate) fn cell(&self, i: usize) -> ChunkCell<'_> {
        ChunkCell { dir: self, i }
    }

    /// The track's verdicts.
    pub(crate) fn verdicts(&self) -> &Arc<TrackVerdicts> {
        &self.verdicts
    }

    /// The first chunk of `chunks` whose verdict `wanted`, segments that `skip` passed over whole.
    fn find(&self, chunks: Range<usize>, skip: impl Fn(&Cells) -> bool, wanted: impl Fn(Verdict) -> bool) -> Option<usize> {
        let chunks = chunks.start..chunks.end.min(self.len());
        match self.base.filter(|_| self.stretch) {
            Some(base) => {
                let base = base as usize;
                let mut found = None;
                by_segment(&self.view, base + chunks.start..base + chunks.end, |seg, cells, whole| {
                    if whole && skip(seg) {
                        return true;
                    }
                    found = cells.clone().find(|c| wanted(seg.get(*c)));
                    found.is_none()
                });
                found.map(|c| c - base)
            }
            None => chunks.into_iter().find(|i| wanted(self.verdict(*i))),
        }
    }

    /// The first chunk of `chunks` whose verdict answers damage to a read in mode `salvage` ([Verdict::answer]).
    pub(crate) fn first_unreadable(&self, chunks: Range<usize>, salvage: bool) -> Option<usize> {
        if !self.verdicts.any_bad() {
            return None;
        }
        if salvage {
            self.find(chunks, |seg| seg.damaged() == 0, |v| v.answer(true) == Answer::Damage)
        } else {
            self.find(chunks, |seg| seg.bad() == 0, |v| v.answer(false) == Answer::Damage)
        }
    }

    /// The first chunk of `chunks` that a read found failed, salvaged or damaged.
    pub(crate) fn first_bad(&self, chunks: Range<usize>) -> Option<usize> {
        if !self.verdicts.any_bad() {
            return None;
        }
        self.find(chunks, |seg| seg.bad() == 0, Verdict::is_bad)
    }

    /// The first chunk of `chunks` no read checked yet, written here or not.
    pub(crate) fn first_unverified(&self, chunks: Range<usize>) -> Option<usize> {
        self.find(chunks, |seg| seg.known() as usize == CELLS, |v| v == Verdict::Unverified)
    }

    /// The first chunk of `chunks` some read checked, whatever it found.
    pub(crate) fn first_verified(&self, chunks: Range<usize>) -> Option<usize> {
        self.find(chunks, |seg| seg.known() == 0, |v| v != Verdict::Unverified)
    }

    /// Chunks of `chunks` no read checked yet: what an overview counts unread, written here or not.
    pub(crate) fn unverified(&self, chunks: Range<usize>) -> usize {
        let chunks = chunks.start..chunks.end.min(self.len());
        match self.base.filter(|_| self.stretch) {
            Some(base) => {
                let base = base as usize;
                let mut n = 0;
                by_segment(&self.view, base + chunks.start..base + chunks.end, |seg, cells, whole| {
                    n += if whole {
                        CELLS - seg.known() as usize
                    } else {
                        cells.filter(|c| seg.get(*c) == Verdict::Unverified).count()
                    };
                    true
                });
                n
            }
            None => chunks
                .filter(|i| {
                    let (cells, off) = self.cell_at(*i);
                    cells.get(off) == Verdict::Unverified
                })
                .count(),
        }
    }
}

/// The chunks of a range by what reads found of them.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) struct Tally {
    pub unverified: usize,
    pub intact: usize,
    /// Failed, salvaged or damaged
    pub bad: usize,
}

impl Directory {
    /// The chunks of `chunks` by verdict: from the segments' counts, cell by cell only at a range's ends, so a range of
    /// n chunks costs n / 64 segments.
    pub(crate) fn tally(&self, chunks: Range<usize>) -> Tally {
        let chunks = chunks.start..chunks.end.min(self.len());
        let mut t = Tally::default();
        let mut one = |v: Verdict| match v {
            Verdict::Unverified => t.unverified += 1,
            Verdict::Intact => t.intact += 1,
            _ => t.bad += 1,
        };
        match self.base.filter(|_| self.stretch) {
            Some(base) => {
                let base = base as usize;
                let mut whole = Tally::default();
                by_segment(&self.view, base + chunks.start..base + chunks.end, |seg, cells, all| {
                    if all {
                        whole.unverified += CELLS - seg.known() as usize;
                        whole.bad += seg.bad() as usize;
                        whole.intact += seg.known() as usize - seg.bad() as usize;
                    } else {
                        cells.for_each(|c| one(seg.get(c)));
                    }
                    true
                });
                t.unverified += whole.unverified;
                t.intact += whole.intact;
                t.bad += whole.bad;
            }
            None => chunks.for_each(|i| one(self.verdict(i))),
        }
        t
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::verdicts::VerdictTable;

    fn dir() -> Directory {
        Directory::new(VerdictTable::new().track(eventfull_core::RunId { record: [1; 16], nonce: 0 }, TrackId(1)))
    }

    fn entry(first_item: u64, count: u64) -> Entry {
        Entry {
            at: Place { source: 0, offset: first_item, len: 1 },
            first_item,
            count,
            first_tick: first_item.cast_signed(),
            last_tick: (first_item + count - 1).cast_signed(),
            latest_end: (first_item + count - 1).cast_signed(),
        }
    }

    /// Appending to a copy copies only the last segment; the copies share the rest and every verdict.
    #[test]
    fn a_copy_shares_segments_and_verdicts() {
        let mut d = dir();
        for i in 0..2 * SEGMENT as u64 + 5 {
            d.push(entry(i * 10, 10), None);
        }
        let copy = d.clone();
        d.push(entry((2 * SEGMENT as u64 + 5) * 10, 10), None);
        assert!(Arc::ptr_eq(
            d.entries.segments.first().expect("a segment"),
            copy.entries.segments.first().expect("a segment")
        ));
        assert!(!Arc::ptr_eq(
            d.entries.segments.last().expect("a segment"),
            copy.entries.segments.last().expect("a segment")
        ));
        copy.record(3, Verdict::Damaged);
        assert_eq!(d.verdict(3), Verdict::Damaged);
        assert_eq!(d.len(), 2 * SEGMENT + 6);
        assert_eq!(d.ending_after(SEGMENT as u64 * 10 + 15), SEGMENT + 1);
        assert_eq!(d.reaching_start(25), 2);
        assert_eq!(d.held_before(d.len()), d.held());
        assert_eq!(d.ending_after(u64::MAX), d.len(), "past every chunk, the last segment not full");
    }

    /// What a chunk costs the directory, as FEATURES states it: a 64 B entry, 8 B of place, 8 B of items before it
    /// and 4 B of verdict cell, and 48 B per leaf node; the track's verdicts hold 1 B of verdict and 16 B of first
    /// item and cell per chunk.
    #[test]
    fn a_chunk_costs_what_the_docs_say() {
        assert_eq!(size_of::<Entry>(), 64);
        assert_eq!(size_of::<LeafNode>(), 48);
        assert_eq!(size_of::<usize>() + size_of::<u64>() + size_of::<u32>(), 20);
        assert_eq!(size_of::<(u64, u32)>(), 16);
    }

    /// A directory whose cells are one stretch judges ranges by segment; one whose chunks were first seen in another
    /// order judges them chunk by chunk, alike.
    #[test]
    fn ranges_judged_alike_by_segment_and_by_chunk() {
        let n = 3 * CELLS as u64;
        let table = VerdictTable::new();
        let run = eventfull_core::RunId { record: [1; 16], nonce: 0 };
        let mut stretch = Directory::new(table.track(run, TrackId(1)));
        let scattered_verdicts = table.track(run, TrackId(2));
        scattered_verdicts.cells_of((0..n).rev().map(|i| i * 10));
        let mut scattered = Directory::new(scattered_verdicts);
        for i in 0..n {
            stretch.push(entry(i * 10, 10), None);
            scattered.push(entry(i * 10, 10), None);
        }
        assert!(stretch.base.is_some() && stretch.stretch);
        assert!(!scattered.stretch);
        for d in [&stretch, &scattered] {
            for i in (0..n as usize).step_by(7) {
                d.record(i, Verdict::Intact);
            }
            d.record(100, Verdict::Damaged);
            d.record(150, Verdict::Salvaged);
            d.record(160, Verdict::Failed);
        }
        for d in [&stretch, &scattered] {
            judged(d);
        }
    }

    /// The verdicts `ranges_judged_alike_by_segment_and_by_chunk` recorded, as `d` judges ranges of them.
    fn judged(d: &Directory) {
        assert_eq!(d.first_unreadable(0..d.len(), false), Some(100));
        assert_eq!(d.first_unreadable(101..d.len(), false), Some(150));
        assert_eq!(d.first_unreadable(151..d.len(), false), Some(160));
        assert_eq!(d.first_unreadable(161..d.len(), false), None);
        assert_eq!(d.first_unreadable(0..d.len(), true), Some(100));
        assert_eq!(d.first_unreadable(101..d.len(), true), None, "a salvaging read reads failed and salvaged chunks");
        assert_eq!(d.first_unverified(0..d.len()), Some(1));
        assert_eq!(d.first_unverified(2..3), Some(2));
        assert_eq!(d.first_unverified(CELLS..2 * CELLS), Some(CELLS));
        let slow = |r: Range<usize>| r.filter(|i| d.verdict(*i) == Verdict::Unverified).count();
        for r in [0..d.len(), 3..CELLS + 5, CELLS..2 * CELLS, 5..5, 0..3] {
            assert_eq!(d.unverified(r.clone()), slow(r));
        }
    }

    /// A chunk out of order fails the directory for good; a copy of a chunk is passed over.
    #[test]
    fn a_failure_is_kept() {
        let mut d = dir();
        d.push(entry(0, 10), None);
        d.push(entry(0, 10), None);
        d.push(entry(10, 10), None);
        assert_eq!(d.len(), 2);
        assert_eq!(d.given(1), 2);
        let mut back = entry(20, 10);
        back.first_tick = 5;
        d.push(back, None);
        d.push(entry(30, 10), None);
        assert!(matches!(d.checked(TrackId(1)), Err(StoreError::Refused(Refused::UnorderedTrack { .. }))));
        assert_eq!(d.len(), 2);
    }

    /// Two directories of one track's verdicts whose entries say different things of a chunk: the second is
    /// refused, not judged by the first's verdict; the address of a block is no part of what is compared.
    #[test]
    fn an_entry_differing_from_the_first_is_refused() {
        let table = VerdictTable::new();
        let run = eventfull_core::RunId { record: [1; 16], nonce: 0 };
        let mut first = Directory::new(table.track(run, TrackId(1)));
        first.push(entry(0, 10), None);
        first.push(entry(10, 10), None);
        let mut moved = Directory::new(table.track(run, TrackId(1)));
        let mut elsewhere = entry(10, 10);
        elsewhere.at.offset = 99;
        moved.push(entry(0, 10), None);
        moved.push(elsewhere, None);
        assert!(moved.checked(TrackId(1)).is_ok(), "the same chunk, read from another place");
        let mut other = Directory::new(table.track(run, TrackId(1)));
        let mut wrong = entry(10, 10);
        wrong.latest_end += 1;
        other.push(entry(0, 10), None);
        other.push(wrong, None);
        assert!(matches!(
            other.checked(TrackId(1)),
            Err(StoreError::Refused(Refused::EntriesDiffer { first_item: 10, .. }))
        ));
        assert!(first.checked(TrackId(1)).is_ok(), "the first reader reads on");
    }

    /// A tally from the segments' counts is the count cell by cell, over whole segments, their ends and none.
    #[test]
    fn a_tally_counts_as_the_cells_do() {
        let mut d = dir();
        for i in 0..300 {
            d.push(entry(i * 10, 10), None);
        }
        for i in (0..300).step_by(7) {
            d.record(i, Verdict::Intact);
        }
        for i in [3, 64, 65, 127, 128, 200, 299] {
            d.record(i, Verdict::Failed);
        }
        d.record(150, Verdict::Damaged);
        for r in [0..300, 0..64, 1..63, 60..130, 64..128, 128..300, 5..5, 290..400] {
            let mut want = Tally::default();
            for i in r.start..r.end.min(300) {
                match d.verdict(i) {
                    Verdict::Unverified => want.unverified += 1,
                    Verdict::Intact => want.intact += 1,
                    _ => want.bad += 1,
                }
            }
            assert_eq!(d.tally(r.clone()), want, "{r:?}");
        }
    }

    /// Leaf nodes added as chunks come, a few at a time, keep what nodes added at once to all the chunks keep: the
    /// same nodes, the same chunks no node covers, a gap's node left out.
    #[test]
    fn nodes_added_in_steps_are_those_added_at_once() {
        let summary = crate::EventSummary {
            first_start: 0,
            last_start: 0,
            flags: 0,
            latest_end: 0,
            unread: 0,
        };
        let node = |k: u64| LeafNode { first_item: k * 2048, items: 2048, summary };
        // chunks of 20 items, the 500th lost
        let chunks: Vec<Entry> = (0..2000u64).filter(|i| *i != 500).map(|i| entry(i * 20, 20)).collect();
        let nodes: Vec<LeafNode> = (0..2000 * 20 / 2048).map(node).collect();
        let at_once = Directory::build(dir().verdicts, chunks.clone()).with_nodes(|| nodes.clone());
        let mut steps = dir().with_nodes(Vec::new);
        for (i, c) in chunks.iter().enumerate() {
            steps.push(*c, None);
            if i % 37 == 0 {
                let end = c.end_item();
                let from = steps.nodes_end();
                steps.add_nodes(nodes.iter().copied().filter(|n| n.first_item >= from && n.first_item < end));
            }
        }
        let from = steps.nodes_end();
        steps.add_nodes(nodes.iter().copied().filter(|n| n.first_item >= from));
        assert_eq!(steps.nodes(), at_once.nodes());
        assert!(at_once.node_count() < nodes.len(), "the node over the gap is left out");
        let nodeless = |d: &Directory| d.nodeless_in(0..d.len()).collect::<Vec<_>>();
        assert_eq!(nodeless(&steps), nodeless(&at_once));
        assert!(!nodeless(&at_once).is_empty());
    }
}
