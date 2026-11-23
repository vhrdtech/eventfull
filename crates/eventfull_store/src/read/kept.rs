//! Values kept by key up to a byte budget, the least recently used dropped first, a hit allocating nothing: the
//! parsed chunks of a [ChunkCache](crate::ChunkCache).

use std::collections::BTreeMap;
use std::ops::RangeBounds;
use std::sync::Arc;

/// Values kept by key, each with its bytes, the least recently used dropped while past a byte budget.
///
/// A use only stamps its entry, so a hit allocates nothing: the list by use keeps the stamp an entry had when it was
/// listed, and eviction lists an entry used since then again instead of dropping it.
#[derive(Debug)]
pub(crate) struct Kept<K, V> {
    entries: BTreeMap<K, Entry<V>>,
    /// Keys by the use they were listed at, the least recent first; an entry used since is listed again on eviction.
    by_use: BTreeMap<u64, K>,
    bytes: usize,
    uses: u64,
    max_bytes: usize,
}

/// A value kept, its bytes and its uses.
#[derive(Debug)]
struct Entry<V> {
    value: Arc<V>,
    bytes: usize,
    /// The use it is listed at in [Kept::by_use].
    listed: u64,
    /// Its last use.
    used: u64,
}

impl<K: Ord + Copy, V> Kept<K, V> {
    pub(crate) const fn new(max_bytes: usize) -> Self {
        Self {
            entries: BTreeMap::new(),
            by_use: BTreeMap::new(),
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

    /// Keep `v` of `bytes` as `key`; the least recently used are dropped while past the budget, O(log kept) each,
    /// this one too when it alone is past it.
    pub(crate) fn put(&mut self, key: K, v: Arc<V>, bytes: usize) {
        self.remove(&key);
        self.uses += 1;
        self.entries.insert(key, Entry { value: v, bytes, listed: self.uses, used: self.uses });
        self.by_use.insert(self.uses, key);
        self.bytes += bytes;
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
        kept.put(0, Arc::new(0), 30);
        kept.put(1, Arc::new(10), 30);
        kept.put(2, Arc::new(20), 30);
        assert_eq!(kept.get(&0).as_deref(), Some(&0), "three of 30 fit 90");
        // 1 is now the least recently used: a fourth drops it, not 0
        kept.put(3, Arc::new(30), 30);
        assert_eq!(kept.get(&1), None, "dropped");
        assert_eq!([0, 2, 3].map(|k| kept.get(&k).map(|v| *v)), [Some(0), Some(20), Some(30)]);
        assert_eq!(kept.bytes, 90);
        assert_eq!(kept.by_use.len(), kept.entries.len(), "one use per entry kept");
        kept.put(3, Arc::new(31), 30);
        assert_eq!(kept.bytes, 90, "a key kept again replaces its value and bytes");
        // one alone past the budget is not kept: the read that fetched it holds it
        kept.put(4, Arc::new(40), 200);
        assert_eq!((kept.entries.len(), kept.bytes), (0, 0));
    }

    #[test]
    fn a_hit_allocates_nothing_and_counts_as_a_use() {
        let mut kept = Kept::<u32, u32>::new(60);
        kept.put(0, Arc::new(0), 30);
        kept.put(1, Arc::new(10), 30);
        // 0 used after 1 was put: a third drops 1, though 0 is listed first
        assert!(kept.get(&0).is_some());
        kept.put(2, Arc::new(20), 30);
        assert_eq!([0, 1, 2].map(|k| kept.get(&k).map(|v| *v)), [Some(0), None, Some(20)]);
        assert_eq!(kept.by_use.len(), kept.entries.len(), "one listing per entry kept");
    }
}
