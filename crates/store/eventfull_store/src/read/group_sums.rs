//! The sums of each chunk's ordinal-aligned blocks of [GROUP](ww_tape::bitpack::GROUP) items ([GroupSum]), kept
//! apart from the chunk bodies, so a cut of the segments between 128 and 2048 items a block reads no chunk body, warm
//! or cold, whatever the chunk cache holds (CORE-91).
//!
//! One store per verdict table ([VerdictTable](crate::verdicts::VerdictTable)), so every reader of a run root shares
//! it, by track and verdict cell. A chunk's sums come from its items: the writer's when it seals the chunk, or the first
//! parse of its block, which is its check. They take 32 bytes per 128 items, a quarter of a byte an item, up to
//! [StoreOptions::group_sums_bytes_max](crate::StoreOptions::group_sums_bytes_max), at most [GROUP_SUMS_BYTES_MAX];
//! past it the least recently used chunk's sums go. A read serves a chunk's sums only while its
//! verdict answers items to it: a chunk found bad gives its damage, as its body would.

use std::collections::BTreeMap;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use super::chunk::GroupSum;
use crate::marks::Marks;
use crate::sync::Mutex;

/// Most bytes of sums a store keeps, and its default: 0.25 bytes an item, about 270 M items.
pub const GROUP_SUMS_BYTES_MAX: usize = 64 << 20;

/// Bytes a chunk's sums take besides the sums themselves: the map entry, the order entry, the allocation.
const CHUNK_OVERHEAD: usize = 96;

/// The sums of one chunk's blocks of 128 items, the first holding the chunk's first item, for that first item.
#[derive(Debug)]
pub(crate) struct ChunkSums {
    pub first_item: u64,
    pub groups: Box<[GroupSum]>,
}

impl ChunkSums {
    pub(crate) fn bytes(&self) -> usize {
        self.groups.len() * size_of::<GroupSum>() + CHUNK_OVERHEAD
    }
}

/// What a store holds, see `GroupSums::stats`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct GroupSumsStats {
    /// Chunks whose sums are kept.
    pub chunks: usize,
    /// Bytes they take, at most the store's max.
    pub bytes: usize,
    /// The most bytes it keeps.
    pub bytes_max: usize,
    /// Chunks whose sums were kept since the store was made, and how many of them went to keep the max.
    pub kept: u64,
    pub evicted: u64,
}

/// The store, keyed by `K` (a track of a run) and verdict cell.
#[derive(Debug)]
pub(crate) struct GroupSums<K> {
    inner: Mutex<Inner<K>>,
    max: AtomicUsize,
}

#[derive(Debug)]
struct Inner<K> {
    by_chunk: BTreeMap<(K, u32), (Arc<ChunkSums>, u64)>,
    /// Chunks by when they were last used, oldest first
    by_use: BTreeMap<u64, (K, u32)>,
    clock: u64,
    stats: GroupSumsStats,
}

impl<K: Ord + Copy> GroupSums<K> {
    /// A store of the most bytes, for a store of runs with `marks`.
    pub(crate) fn new(marks: Marks) -> Self {
        Self::with_max(GROUP_SUMS_BYTES_MAX, marks)
    }

    /// A store keeping at most `max` bytes.
    fn with_max(max: usize, marks: Marks) -> Self {
        let inner = Inner {
            by_chunk: BTreeMap::new(),
            by_use: BTreeMap::new(),
            clock: 0,
            stats: GroupSumsStats::default(),
        };
        Self {
            inner: Mutex::new(marks.lock("group_sums"), inner),
            max: AtomicUsize::new(max.min(GROUP_SUMS_BYTES_MAX)),
        }
    }

    /// Keep at most `max` bytes from now on, or what an earlier call asked if less: stores sharing this one each set
    /// their bound, and the least holds. The least recently used chunks' sums past it go now.
    pub(crate) fn limit(&self, max: usize) {
        self.max.fetch_min(max, Ordering::Relaxed);
        let mut g = self.lock();
        self.evict(&mut g);
    }

    fn max(&self) -> usize {
        self.max.load(Ordering::Relaxed)
    }

    /// Let the least recently used chunks' sums go until the rest fit the max.
    fn evict(&self, inner: &mut Inner<K>) {
        while inner.stats.bytes > self.max() {
            let Some((_, oldest)) = inner.by_use.pop_first() else { break };
            if let Some((s, _)) = inner.by_chunk.remove(&oldest) {
                inner.stats.bytes -= s.bytes();
                inner.stats.chunks -= 1;
                inner.stats.evicted += 1;
            }
        }
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, Inner<K>> {
        self.inner.held("no panic holds the group sums")
    }

    /// The sums of the chunk of `track` with cell `cell`, made for first item `first_item`; None when none are kept.
    pub(crate) fn get(&self, track: K, cell: u32, first_item: u64) -> Option<Arc<ChunkSums>> {
        let mut g = self.lock();
        let inner = &mut *g;
        inner.clock += 1;
        let (sums, used) = inner.by_chunk.get_mut(&(track, cell)).filter(|(s, _)| s.first_item == first_item)?;
        inner.by_use.remove(used);
        *used = inner.clock;
        inner.by_use.insert(inner.clock, (track, cell));
        Some(Arc::clone(sums))
    }

    /// Keep `sums` for the chunk of `track` with cell `cell`, letting the least recently used go past the max.
    pub(crate) fn keep(&self, track: K, cell: u32, sums: ChunkSums) {
        let bytes = sums.bytes();
        if bytes > self.max() {
            return;
        }
        let mut g = self.lock();
        let inner = &mut *g;
        inner.clock += 1;
        if let Some((old, used)) = inner.by_chunk.insert((track, cell), (Arc::new(sums), inner.clock)) {
            inner.by_use.remove(&used);
            inner.stats.bytes -= old.bytes();
            inner.stats.chunks -= 1;
        }
        inner.by_use.insert(inner.clock, (track, cell));
        inner.stats.bytes += bytes;
        inner.stats.chunks += 1;
        inner.stats.kept += 1;
        self.evict(inner);
    }

    /// Drop the sums of the tracks `gone` says.
    pub(crate) fn forget(&self, gone: impl Fn(&K) -> bool) {
        let mut g = self.lock();
        let inner = &mut *g;
        let dropped: Vec<_> = inner.by_chunk.keys().filter(|(k, _)| gone(k)).copied().collect();
        for key in dropped {
            if let Some((s, used)) = inner.by_chunk.remove(&key) {
                inner.by_use.remove(&used);
                inner.stats.bytes -= s.bytes();
                inner.stats.chunks -= 1;
            }
        }
    }

    /// Drop the sums of the chunks of `track` with cells `cells`: chunks dropped with their piece.
    pub(crate) fn forget_cells(&self, track: K, cells: impl IntoIterator<Item = u32>) {
        let mut g = self.lock();
        let inner = &mut *g;
        for cell in cells {
            if let Some((s, used)) = inner.by_chunk.remove(&(track, cell)) {
                inner.by_use.remove(&used);
                inner.stats.bytes -= s.bytes();
                inner.stats.chunks -= 1;
            }
        }
    }

    pub(crate) fn stats(&self) -> GroupSumsStats {
        GroupSumsStats { bytes_max: self.max(), ..self.lock().stats }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sums(first_item: u64, groups: usize) -> ChunkSums {
        ChunkSums {
            first_item,
            groups: vec![GroupSum::default(); groups].into_boxed_slice(),
        }
    }

    /// Past its max the store lets the least recently used chunk's sums go, and counts what it holds.
    #[test]
    fn the_least_recently_used_sums_go_past_the_max() {
        let one = sums(0, 32).bytes();
        let s: GroupSums<u8> = GroupSums::with_max(3 * one, Marks::On);
        for c in 0..3 {
            s.keep(1, c, sums(u64::from(c) * 4096, 32));
        }
        assert!(s.get(1, 0, 0).is_some(), "chunk 0 used last");
        s.keep(1, 3, sums(3 * 4096, 32));
        assert!(s.get(1, 1, 4096).is_none(), "chunk 1, least recently used, went");
        assert!(s.get(1, 0, 0).is_some() && s.get(1, 2, 8192).is_some() && s.get(1, 3, 12288).is_some());
        assert_eq!(
            s.stats(),
            GroupSumsStats {
                chunks: 3,
                bytes: 3 * one,
                bytes_max: 3 * one,
                kept: 4,
                evicted: 1
            }
        );
        assert!(s.get(1, 0, 1).is_none(), "made for another first item");
        s.limit(4 * one);
        assert_eq!(s.stats().bytes_max, 3 * one, "the least bound holds");
        s.limit(one);
        assert_eq!((s.stats().chunks, s.stats().evicted), (1, 3), "the least recently used go at once");
        assert!(s.get(1, 3, 12288).is_some(), "chunk 3 used last");
        s.forget(|k| *k == 1);
        assert_eq!((s.stats().chunks, s.stats().bytes), (0, 0));
    }
}
