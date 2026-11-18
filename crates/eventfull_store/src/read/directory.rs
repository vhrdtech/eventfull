//! A track's chunk directory as [EventReads](super::EventReads) search it: the chunks' entries, the leaf nodes known
//! without reading a chunk, and what reads found out about each chunk's block.
//!
//! The directory grows by appending: a writer's chunk list pushes each chunk as it is sealed, and a copy of the
//! directory shares every segment of [SEGMENT] entries, so appending to a copy copies only its last segment and a
//! seal costs O(1) however many chunks came before. A chunk that can't join (ordinals or ticks that can't be, or a
//! chunk out of order in time) fails the directory for good: the failure is kept, not found again at each read.
//!
//! Each chunk has a [Verdict], shared by every copy of the directory and every reads over it: unverified until a read
//! checks its block, then intact, salvaged or damaged. A summary that takes a chunk's items from the leaf nodes
//! without reading it reports a damaged chunk as damage and counts the unverified ones.

use std::ops::Range;
use std::sync::Arc;
use std::sync::atomic::{AtomicU8, Ordering};

use eventfull_core::TrackId;

use super::Damage;
use super::events::LeafNode;
use crate::error::{Refused, StoreError};

/// Entries a segment of a [Directory] holds.
const SEGMENT: usize = 64;

/// One chunk of the directory.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Entry {
    /// Where its block is, for the damage a bad one gives
    pub at: Damage,
    pub first_item: u64,
    pub count: u64,
    pub first_tick: i64,
    pub last_tick: i64,
    pub latest_end: i64,
}

impl Entry {
    /// Past its last item; the directory refuses an entry where this overflows.
    pub(crate) fn end_item(&self) -> u64 {
        self.first_item.saturating_add(self.count)
    }
}

/// What reads found out about a chunk's block.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Verdict {
    /// No read checked it yet.
    Unverified = 0,
    /// It passed its check and its head says what its entry says.
    Intact = 1,
    /// It failed its check and a salvaging read took what it could.
    Salvaged = 2,
    /// It doesn't read: its damage is its entry's place.
    Damaged = 3,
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
        Segmented { segments: Vec::new(), len: 0 }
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

/// The verdicts of a directory's chunks, in segments of [SEGMENT] that every copy shares and none copies.
#[derive(Debug, Clone, Default)]
struct Verdicts {
    segments: Vec<Arc<[AtomicU8]>>,
}

impl Verdicts {
    /// Make room for chunk `i`, the next one.
    fn grow(&mut self, i: usize) {
        if i == self.segments.len() * SEGMENT {
            self.segments.push((0..SEGMENT).map(|_| AtomicU8::new(Verdict::Unverified as u8)).collect());
        }
    }

    fn cell(&self, i: usize) -> &AtomicU8 {
        let seg = self.segments.get(i / SEGMENT).expect("i names a chunk of the directory");
        seg.get(i % SEGMENT).expect("a segment holds SEGMENT verdicts")
    }
}

/// Why a directory failed: the first chunk that couldn't join.
#[derive(Debug, Clone, Copy)]
enum Failed {
    /// Ordinals past u64 or a last tick before the first.
    Damaged(Damage),
    /// A chunk starting before the last start of the chunk before it.
    Unordered,
}

/// A track's chunk directory, see the [module docs](self).
#[derive(Debug, Clone, Default)]
pub(crate) struct Directory {
    entries: Segmented<Entry>,
    /// Each chunk's place among the chunks pushed, which a fetch takes
    given: Segmented<usize>,
    /// Items of the chunks before each chunk
    held: Segmented<u64>,
    /// Items of all the chunks
    total: u64,
    /// Nodes of sealed items known without reading their chunks, by first item, disjoint, each inside the chunks
    nodes: Segmented<LeafNode>,
    verdicts: Verdicts,
    /// Chunks pushed, kept or passed over
    pushed: usize,
    failed: Option<Failed>,
}

impl Directory {
    /// The directory of `track`'s chunks `entries` (by first item) and its `nodes` (by first item), see [Self::push].
    /// A node is kept only where the chunks hold all its items, apart from the nodes before it.
    pub(crate) fn new(track: TrackId, entries: Vec<Entry>, nodes: Vec<LeafNode>) -> Result<Self, StoreError> {
        let mut d = Directory::default();
        for e in entries {
            d.push(e, None);
        }
        d.checked(track)?;
        // stretches of ordinals the chunks hold, adjacent chunks joined
        let mut held_runs: Vec<Range<u64>> = Vec::new();
        for e in d.entries.iter_from(0) {
            match held_runs.last_mut() {
                Some(r) if r.end == e.first_item => r.end = e.end_item(),
                _ => held_runs.push(e.first_item..e.end_item()),
            }
        }
        let mut runs = held_runs.iter().peekable();
        for n in nodes {
            let Some(n_end) = d.node_end(&n) else { continue };
            while runs.next_if(|r| r.end <= n.first_item).is_some() {}
            if runs.peek().is_some_and(|r| r.start <= n.first_item && n_end <= r.end) {
                d.nodes.push(n);
            }
        }
        Ok(d)
    }

    /// Past the last item of `n` when it may follow the nodes kept: it holds an item, its ordinals can be, and it
    /// starts at or after the last one's end.
    fn node_end(&self, n: &LeafNode) -> Option<u64> {
        let end = n.first_item.checked_add(n.items).filter(|_| n.items > 0)?;
        let after = self.nodes.last().is_none_or(|l| l.first_item + l.items <= n.first_item);
        after.then_some(end)
    }

    /// Append chunk `e`, sealed after every chunk pushed so far: unverified, or with `written` the leaf nodes of a
    /// chunk this process wrote (by first item, inside the chunk), which starts intact: it is what the writer wrote,
    /// and its nodes come from the same items. A chunk whose items an earlier chunk numbered already (a copy damage
    /// left) is passed over, and so are its nodes; one whose ordinals or ticks can't be (past u64, last tick before
    /// first), or that starts before the last start of the chunk before it, fails the directory.
    pub(crate) fn push(&mut self, e: Entry, written: Option<&[LeafNode]>) {
        let at = self.pushed;
        self.pushed += 1;
        if self.failed.is_some() {
            return;
        }
        if e.first_item.checked_add(e.count).is_none() || e.last_tick < e.first_tick {
            self.failed = Some(Failed::Damaged(e.at));
            return;
        }
        let end = self.entries.last().map_or(0, Entry::end_item);
        if e.count == 0 || e.first_item < end {
            return;
        }
        if self.entries.last().is_some_and(|l| l.last_tick > e.first_tick) {
            self.failed = Some(Failed::Unordered);
            return;
        }
        self.verdicts.grow(self.entries.len);
        if written.is_some() {
            self.record(self.entries.len, Verdict::Intact);
        }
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
                self.nodes.push(*n);
            }
        }
    }

    /// The directory as reads take it: refused when a chunk failed it.
    pub(crate) fn checked(&self, track: TrackId) -> Result<(), StoreError> {
        match self.failed {
            None => Ok(()),
            Some(Failed::Damaged(d)) => Err(StoreError::Damaged(d)),
            Some(Failed::Unordered) => Err(StoreError::Refused(Refused::UnorderedTrack { id: track })),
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

    /// Items of all the chunks.
    pub(crate) fn held(&self) -> u64 {
        self.total
    }

    /// The index of the first chunk ending after `ordinal`.
    pub(crate) fn ending_after(&self, ordinal: u64) -> usize {
        self.entries.partition_point(|e| e.end_item() <= ordinal)
    }

    /// The index of the first chunk whose last start is at or after `tick`.
    pub(crate) fn reaching_start(&self, tick: i64) -> usize {
        self.entries.partition_point(|e| e.last_tick < tick)
    }

    /// The nodes from the first starting at or after `ordinal`, in order.
    pub(crate) fn nodes_from(&self, ordinal: u64) -> impl Iterator<Item = &LeafNode> {
        self.nodes.iter_from(self.nodes.partition_point(|n| n.first_item < ordinal))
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

    pub(crate) fn verdict(&self, i: usize) -> Verdict {
        match self.verdicts.cell(i).load(Ordering::Relaxed) {
            1 => Verdict::Intact,
            2 => Verdict::Salvaged,
            3 => Verdict::Damaged,
            _ => Verdict::Unverified,
        }
    }

    /// Record what a read of chunk `i` found, for every copy of the directory.
    pub(crate) fn record(&self, i: usize, v: Verdict) {
        self.verdicts.cell(i).store(v as u8, Ordering::Relaxed);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(first_item: u64, count: u64) -> Entry {
        Entry {
            at: Damage { source: 0, offset: first_item, len: 1 },
            first_item,
            count,
            first_tick: first_item as i64,
            last_tick: (first_item + count - 1) as i64,
            latest_end: (first_item + count - 1) as i64,
        }
    }

    /// Appending to a copy copies only the last segment; the copies share the rest and every verdict.
    #[test]
    fn a_copy_shares_segments_and_verdicts() {
        let mut d = Directory::default();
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

    /// What a chunk costs the directory, as FEATURES states it: a 64 B entry, 8 B of place and 8 B of items before it,
    /// a 1 B verdict, and 48 B per leaf node.
    #[test]
    fn a_chunk_costs_what_the_docs_say() {
        assert_eq!(size_of::<Entry>(), 64);
        assert_eq!(size_of::<LeafNode>(), 48);
        assert_eq!(size_of::<usize>() + size_of::<u64>() + size_of::<AtomicU8>(), 17);
    }

    /// A chunk out of order fails the directory for good; a copy of a chunk is passed over.
    #[test]
    fn a_failure_is_kept() {
        let mut d = Directory::default();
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
}
