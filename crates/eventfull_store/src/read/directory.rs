//! A track's chunk directory as [EventReads](super::EventReads) search it: the chunks' entries, made once and
//! shared by every reads over the same chunks.
//!
//! The directory grows by appending: a writer's chunk list pushes each chunk as it is sealed, and a copy of the
//! directory shares every segment of [SEGMENT] entries, so appending to a copy copies only its last segment and a
//! seal costs O(1) however many chunks came before. A chunk that can't join (ordinals or ticks that can't be, or a
//! chunk out of order in time) fails the directory for good: the failure is kept, not found again at each read.

use std::sync::Arc;

use eventfull_core::TrackId;

use super::Damage;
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
    /// Chunks pushed, kept or passed over
    pushed: usize,
    failed: Option<Failed>,
}

impl Directory {
    /// The directory of `track`'s chunks `entries` (by first item), see [Self::push].
    pub(crate) fn new(track: TrackId, entries: Vec<Entry>) -> Result<Self, StoreError> {
        let mut d = Directory::default();
        for e in entries {
            d.push(e);
        }
        d.checked(track)?;
        Ok(d)
    }

    /// Append chunk `e`, sealed after every chunk pushed so far. A chunk whose items an earlier chunk numbered
    /// already (a copy damage left) is passed over; one whose ordinals or ticks can't be (past u64, last tick before
    /// first), or that starts before the last start of the chunk before it, fails the directory.
    pub(crate) fn push(&mut self, e: Entry) {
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
        self.entries.push(e);
        self.given.push(at);
        self.held.push(self.total);
        // counts of chunks with disjoint ordinals below u64::MAX: no sum overflows
        self.total += e.count;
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

    #[cfg(test)]
    pub(crate) fn entries(&self) -> Vec<Entry> {
        self.entries.iter_from(0).copied().collect()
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

    /// Appending to a copy copies only the last segment; the copies share the rest.
    #[test]
    fn a_copy_shares_segments() {
        let mut d = Directory::default();
        for i in 0..2 * SEGMENT as u64 + 5 {
            d.push(entry(i * 10, 10));
        }
        let copy = d.clone();
        d.push(entry((2 * SEGMENT as u64 + 5) * 10, 10));
        assert!(Arc::ptr_eq(
            d.entries.segments.first().expect("a segment"),
            copy.entries.segments.first().expect("a segment")
        ));
        assert!(!Arc::ptr_eq(
            d.entries.segments.last().expect("a segment"),
            copy.entries.segments.last().expect("a segment")
        ));
        assert_eq!(d.len(), 2 * SEGMENT + 6);
        assert_eq!(d.ending_after(SEGMENT as u64 * 10 + 15), SEGMENT + 1);
        assert_eq!(d.reaching_start(25), 2);
        assert_eq!(d.held_before(d.len()), d.held());
        assert_eq!(d.ending_after(u64::MAX), d.len(), "past every chunk, the last segment not full");
    }

    /// What a chunk costs the directory, as FEATURES states it: a 64 B entry, 8 B of place and 8 B of items before it.
    #[test]
    fn a_chunk_costs_what_the_docs_say() {
        assert_eq!(size_of::<Entry>(), 64);
    }

    /// A chunk out of order fails the directory for good; a copy of a chunk is passed over.
    #[test]
    fn a_failure_is_kept() {
        let mut d = Directory::default();
        d.push(entry(0, 10));
        d.push(entry(0, 10));
        d.push(entry(10, 10));
        assert_eq!(d.len(), 2);
        assert_eq!(d.given(1), 2);
        let mut back = entry(20, 10);
        back.first_tick = 5;
        d.push(back);
        d.push(entry(30, 10));
        assert!(matches!(d.checked(TrackId(1)), Err(StoreError::Refused(Refused::UnorderedTrack { .. }))));
        assert_eq!(d.len(), 2);
    }
}
