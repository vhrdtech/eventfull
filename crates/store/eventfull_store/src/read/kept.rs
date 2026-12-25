//! Values kept by key up to a byte budget, the least recently used dropped first, a hit allocating nothing: the
//! parsed chunks of a [ChunkCache](crate::ChunkCache). Each value is kept for a group, whose bytes are counted as
//! values come and go: a track's share of the cache, read in O(log groups).

use std::collections::BTreeMap;
use std::ops::RangeBounds;
use std::sync::Arc;

/// Values kept by key, each with its bytes and its group, the least recently used dropped while past a byte budget.
///
/// A use only stamps its entry, so a hit allocates nothing: the list by use keeps the stamp an entry had when it was
/// listed, and eviction lists an entry used since then again instead of dropping it.
#[derive(Debug)]
pub(crate) struct Kept<K, V, G = ()> {
    entries: BTreeMap<K, Entry<V, G>>,
    /// Keys by the use they were listed at, the least recent first; an entry used since is listed again on eviction.
    by_use: BTreeMap<u64, K>,
    /// Bytes kept per group, none for a group without an entry
    groups: BTreeMap<G, usize>,
    bytes: usize,
    uses: u64,
    max_bytes: usize,
}

/// A value kept, its bytes, its group and its uses.
#[derive(Debug)]
struct Entry<V, G> {
    value: Arc<V>,
    bytes: usize,
    group: G,
    /// The use it is listed at in [Kept::by_use].
    listed: u64,
    /// Its last use.
    used: u64,
}

impl<K: Ord + Copy, V, G: Ord + Copy> Kept<K, V, G> {
    pub(crate) const fn new(max_bytes: usize) -> Self {
        Self {
            entries: BTreeMap::new(),
            by_use: BTreeMap::new(),
            groups: BTreeMap::new(),
            bytes: 0,
            uses: 0,
            max_bytes,
        }
    }

    pub(crate) fn get(&mut self, key: &K) -> Option<Arc<V>> {
        let e = self.entries.get_mut(key)?;
        self.uses += 1;
        e.used = self.uses;
        Some(Arc::clone(&e.value))
    }

    /// The value kept as `key`, its use not counted: what a look at what is held takes.
    pub(crate) fn peek(&self, key: &K) -> Option<&Arc<V>> {
        self.entries.get(key).map(|e| &e.value)
    }

    /// Keep `v` of `bytes` as `key`, for `group`; the least recently used are dropped while past the budget,
    /// O(log kept) each, this one too when it alone is past it.
    pub(crate) fn put(&mut self, key: K, v: Arc<V>, (bytes, group): (usize, G)) {
        self.remove(&key);
        self.uses += 1;
        self.entries.insert(key, Entry { value: v, bytes, group, listed: self.uses, used: self.uses });
        self.by_use.insert(self.uses, key);
        self.bytes += bytes;
        *self.groups.entry(group).or_default() += bytes;
        self.shrink();
    }

    /// Keep at most `bytes` from now on, the least recently used dropped at once past it; whether one went.
    pub(crate) fn set_max_bytes(&mut self, bytes: usize) -> bool {
        self.max_bytes = bytes;
        self.shrink()
    }

    /// Drop the least recently used while past the budget; whether one went.
    fn shrink(&mut self) -> bool {
        let mut dropped = false;
        while self.bytes > self.max_bytes && !self.entries.is_empty() {
            let (listed, oldest) = self.by_use.pop_first().expect("one listing per entry kept");
            let Some(e) = self.entries.get_mut(&oldest) else { continue };
            if e.used > listed {
                e.listed = e.used;
                self.by_use.insert(e.used, oldest);
                continue;
            }
            self.remove(&oldest);
            dropped = true;
        }
        dropped
    }

    /// Bytes kept now.
    pub(crate) fn bytes(&self) -> usize {
        self.bytes
    }

    /// Bytes kept now for the groups in `groups`: O(log groups) and one step per group in it.
    pub(crate) fn group_bytes(&self, groups: impl RangeBounds<G>) -> usize {
        self.groups.range(groups).map(|(_, b)| *b).sum()
    }

    /// The keys in `range`, in order.
    pub(crate) fn keys_in(&self, range: impl RangeBounds<K>) -> impl Iterator<Item = K> + '_ {
        self.entries.range(range).map(|(k, _)| *k)
    }

    /// Drop the entries whose keys are in `range`; whether one went.
    pub(crate) fn remove_range(&mut self, range: impl RangeBounds<K>) -> bool {
        let gone: Vec<K> = self.keys_in(range).collect();
        for k in &gone {
            self.remove(k);
        }
        !gone.is_empty()
    }

    pub(crate) fn remove(&mut self, key: &K) {
        if let Some(e) = self.entries.remove(key) {
            self.by_use.remove(&e.listed);
            self.bytes -= e.bytes;
            if let std::collections::btree_map::Entry::Occupied(mut g) = self.groups.entry(e.group) {
                *g.get_mut() -= e.bytes;
                if *g.get() == 0 {
                    g.remove();
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use super::Kept;

    #[test]
    fn kept_entries_drop_the_least_recently_used_past_the_budget() {
        let mut kept = Kept::<u32, u32>::new(90);
        kept.put(0, Arc::new(0), (30, ()));
        kept.put(1, Arc::new(10), (30, ()));
        kept.put(2, Arc::new(20), (30, ()));
        assert_eq!(kept.get(&0).as_deref(), Some(&0), "three of 30 fit 90");
        // 1 is now the least recently used: a fourth drops it, not 0
        kept.put(3, Arc::new(30), (30, ()));
        assert_eq!(kept.get(&1), None, "dropped");
        assert_eq!([0, 2, 3].map(|k| kept.get(&k).map(|v| *v)), [Some(0), Some(20), Some(30)]);
        assert_eq!(kept.bytes, 90);
        assert_eq!(kept.by_use.len(), kept.entries.len(), "one use per entry kept");
        kept.put(3, Arc::new(31), (30, ()));
        assert_eq!(kept.bytes, 90, "a key kept again replaces its value and bytes");
        // one alone past the budget is not kept: the read that fetched it holds it
        kept.put(4, Arc::new(40), (200, ()));
        assert_eq!((kept.entries.len(), kept.bytes), (0, 0));
    }

    #[test]
    fn each_group_counts_the_bytes_kept_for_it_as_entries_come_and_go() {
        let mut kept = Kept::<u32, u32, (u8, u8)>::new(100);
        kept.put(0, Arc::new(0), (30, (1, 1)));
        kept.put(1, Arc::new(1), (20, (1, 2)));
        kept.put(2, Arc::new(2), (10, (1, 1)));
        kept.put(3, Arc::new(3), (5, (2, 1)));
        assert_eq!(kept.group_bytes((1, 1)..=(1, 1)), 40);
        assert_eq!(kept.group_bytes((1, 0)..=(1, u8::MAX)), 60, "the groups of a range add up");
        kept.put(2, Arc::new(2), (15, (1, 2)));
        assert_eq!([(1, 1), (1, 2)].map(|g| kept.group_bytes(g..=g)), [30, 35], "a key kept again moves its bytes");
        // past the budget the least recently used, 0, goes: its group's bytes with it
        kept.put(4, Arc::new(4), (40, (2, 1)));
        assert_eq!([(1, 1), (1, 2), (2, 1)].map(|g| kept.group_bytes(g..=g)), [0, 35, 45]);
        assert!(!kept.groups.contains_key(&(1, 1)), "a group without entries is let go");
        kept.remove_range(..);
        assert_eq!((kept.group_bytes(..), kept.groups.len()), (0, 0));
    }

    #[test]
    fn a_hit_allocates_nothing_and_counts_as_a_use() {
        let mut kept = Kept::<u32, u32>::new(60);
        kept.put(0, Arc::new(0), (30, ()));
        kept.put(1, Arc::new(10), (30, ()));
        // 0 used after 1 was put: a third drops 1, though 0 is listed first
        assert!(kept.get(&0).is_some());
        kept.put(2, Arc::new(20), (30, ()));
        assert_eq!([0, 1, 2].map(|k| kept.get(&k).map(|v| *v)), [Some(0), None, Some(20)]);
        assert_eq!(kept.by_use.len(), kept.entries.len(), "one listing per entry kept");
    }
}
