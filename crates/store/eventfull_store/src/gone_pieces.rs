//! Which pieces of a chain in memory are gone (CORE-277): shared by the chain's writer, its run's live tracks and the caches, so
//! that none names a chunk of a dropped piece.

use std::ops::Range;
use std::sync::atomic::{AtomicU64, Ordering};

use crate::marks::Marks;
use crate::sync::Mutex;

/// The pieces that went from a chain, by seq: every one before the first held, and those in between that a keep rule let go of.
#[derive(Debug)]
pub(crate) struct GonePieces {
    /// Every piece before it is gone
    first: AtomicU64,
    /// Counts the drops in between
    changes: AtomicU64,
    /// The pieces gone behind the first held: ranges in order, apart. At most one per piece held
    between: Mutex<Vec<Range<u64>>>,
}

impl Default for GonePieces {
    fn default() -> Self {
        Self {
            first: AtomicU64::new(0),
            changes: AtomicU64::new(0),
            between: Mutex::new(Marks::default().lock("gone_pieces"), Vec::new()),
        }
    }
}

impl GonePieces {
    /// The first piece that may be held.
    pub(crate) fn first(&self) -> u64 {
        self.first.load(Ordering::Acquire)
    }

    /// Changes with every drop in between; 0 before the first one.
    pub(crate) fn changes(&self) -> u64 {
        self.changes.load(Ordering::Acquire)
    }

    /// Whether piece `seq` is gone.
    pub(crate) fn has(&self, seq: u64) -> bool {
        seq < self.first() || (self.changes() > 0 && self.between().iter().any(|r| r.contains(&seq)))
    }

    /// The pieces gone behind the first held.
    pub(crate) fn between(&self) -> Vec<Range<u64>> {
        self.between.held("no panic holds the pieces gone").clone()
    }

    /// Every piece before `seq` is gone.
    pub(crate) fn drop_before(&self, seq: u64) {
        let first = self.first.fetch_max(seq, Ordering::AcqRel).max(seq);
        if self.changes() > 0 {
            self.between.held("no panic holds the pieces gone").retain(|r| r.end > first);
        }
    }

    /// The pieces `seqs` are gone, ranges in order that lie behind the first piece held.
    pub(crate) fn drop_between(&self, seqs: impl IntoIterator<Item = Range<u64>>) {
        let mut between = self.between.held("no panic holds the pieces gone");
        let mut all = std::mem::take(&mut *between);
        all.extend(seqs);
        all.sort_by_key(|r| r.start);
        for r in all {
            match between.last_mut() {
                Some(last) if r.start <= last.end => last.end = last.end.max(r.end),
                _ => between.push(r),
            }
        }
        drop(between);
        self.changes.fetch_add(1, Ordering::AcqRel);
    }

    /// The chain's pieces are numbered anew: none is gone.
    pub(crate) fn clear(&self) {
        self.between.held("no panic holds the pieces gone").clear();
        self.first.store(0, Ordering::Release);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Drops in between join where they touch, and those before the first piece held are forgotten.
    #[test]
    fn pieces_gone_in_between_join() {
        let gone = GonePieces::default();
        gone.drop_between([5..6, 8..9]);
        gone.drop_between([6..7, 7..8, 20..21]);
        assert_eq!(gone.between(), [5..9, 20..21]);
        let of = |seqs: Range<u64>| seqs.filter(|s| gone.has(*s)).collect::<Vec<_>>();
        assert_eq!(of(0..12), [5, 6, 7, 8]);
        gone.drop_before(10);
        assert_eq!(gone.first(), 10);
        assert_eq!(of(0..30), (0..10).chain(20..21).collect::<Vec<_>>());
    }
}
