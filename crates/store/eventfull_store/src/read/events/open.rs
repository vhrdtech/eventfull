//! The open items of [EventReads](super::EventReads): held in memory, or a state track's puts in clusters numbered
//! from their index page rows, each cluster's starts read on first need and kept by the reads (TL-194).
//!
//! Clusters come in order of start: every start of a cluster is at most every start of the clusters after it, so a
//! cluster's ordinals are known from the counts before it, and a search by tick reads one cluster.

use std::sync::{Arc, OnceLock};

use super::ItemTimes;
use crate::error::StoreError;
use crate::live::OpenChunk;

/// Items a batch of a cluster's times holds at most: their flags are all 0, taken from [NO_FLAGS].
const CLUSTER_BATCH: usize = 4096;

static NO_FLAGS: [u32; CLUSTER_BATCH] = [0; CLUSTER_BATCH];

/// Reads the starts of cluster `c` of a state track's items, in order of start: exactly as many as the cluster counts.
pub(crate) type LoadStarts<'a> = Box<dyn Fn(usize) -> Result<Arc<[i64]>, StoreError> + Send + Sync + 'a>;

/// A state track's items in clusters: their ordinals from counts, their starts read a cluster at a time.
pub(crate) struct Clustered<'a> {
    /// Each cluster's first ordinal, then the number of items
    bases: Vec<u64>,
    /// Bounds of each cluster's starts: at most its first, at least its last
    ticks: Vec<(i64, i64)>,
    /// The first and the last start of all the items
    extent: Option<(i64, i64)>,
    load: LoadStarts<'a>,
    loaded: Box<[OnceLock<Arc<[i64]>>]>,
}

impl<'a> Clustered<'a> {
    /// Clusters of `counts` items each, whose starts lie within `ticks`, the items' first and last start `extent`,
    /// their starts read by `load`.
    ///
    /// # Panics
    ///
    /// When `counts` and `ticks` differ in length, or the counts pass u64: a broken invariant of this crate.
    pub(crate) fn new(counts: &[u64], ticks: Vec<(i64, i64)>, extent: Option<(i64, i64)>, load: LoadStarts<'a>) -> Self {
        assert_eq!(counts.len(), ticks.len(), "a tick span per cluster");
        let mut bases = Vec::with_capacity(counts.len() + 1);
        let mut at = 0u64;
        bases.push(at);
        for n in counts {
            at = at.checked_add(*n).expect("a track's puts fit u64");
            bases.push(at);
        }
        Self {
            bases,
            loaded: (0..ticks.len()).map(|_| OnceLock::new()).collect(),
            ticks,
            extent,
            load,
        }
    }

    fn len(&self) -> usize {
        // the items are listed in memory as index entries: their number fits usize
        usize::try_from(self.bases.last().copied().unwrap_or(0)).expect("a track's puts fit usize")
    }

    /// The cluster holding item `at`, and its first ordinal.
    fn holding(&self, at: usize) -> (usize, usize) {
        let c = self.bases.partition_point(|b| *b <= at as u64) - 1;
        (c, self.base(c))
    }

    fn base(&self, c: usize) -> usize {
        usize::try_from(*self.bases.get(c).expect("c names a cluster")).expect("a track's puts fit usize")
    }

    /// The starts of cluster `c`, read on first need.
    fn starts(&self, c: usize) -> Result<&[i64], StoreError> {
        let slot = self.loaded.get(c).expect("c names a cluster");
        if let Some(s) = slot.get() {
            return Ok(s);
        }
        let s = (self.load)(c)?;
        let want = self.base(c + 1) - self.base(c);
        assert_eq!(s.len(), want, "the loader of a cluster checks its count");
        Ok(slot.get_or_init(|| s))
    }

    /// The number of items starting before `t`.
    fn lower_bound(&self, t: i64) -> Result<usize, StoreError> {
        let c = self.ticks.partition_point(|(_, last)| *last < t);
        let Some((first, _)) = self.ticks.get(c) else {
            return Ok(self.len());
        };
        if t <= *first {
            return Ok(self.base(c));
        }
        Ok(self.base(c) + self.starts(c)?.partition_point(|s| *s < t))
    }
}

/// Times of consecutive items: the first one's place among the open items, their starts, ends and flags.
pub(super) type TimesRun<'r> = (usize, &'r [i64], &'r [i64], &'r [u32]);

/// The open items of [EventReads](super::EventReads), ordered by start.
pub(crate) struct Open<'a> {
    /// Held in memory: none when `clustered` is
    held: Arc<OpenChunk>,
    clustered: Option<Clustered<'a>>,
}

impl<'a> Open<'a> {
    pub(super) fn held(chunk: Arc<OpenChunk>) -> Self {
        Self { held: chunk, clustered: None }
    }

    pub(super) fn clustered(c: Clustered<'a>) -> Self {
        Self { held: Arc::default(), clustered: Some(c) }
    }

    /// The items held in memory: their payloads and relations; empty for clusters.
    pub(super) fn chunk(&self) -> &OpenChunk {
        &self.held
    }

    pub(super) fn len(&self) -> usize {
        self.clustered.as_ref().map_or_else(|| self.held.len(), Clustered::len)
    }

    pub(super) fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// The first start, and the last; None when there are no items.
    pub(super) fn extent(&self) -> Option<(i64, i64)> {
        match &self.clustered {
            Some(c) => c.extent,
            None => Some((*self.held.starts.first()?, *self.held.starts.last()?)),
        }
    }

    /// The largest end; None when there are no items.
    pub(super) fn latest_end(&self) -> Option<i64> {
        match &self.clustered {
            // a state track's items are instants
            Some(c) => c.extent.map(|e| e.1),
            None => self.held.ends.iter().copied().max(),
        }
    }

    /// The start of item `at`; None past the last.
    pub(super) fn start(&self, at: usize) -> Result<Option<i64>, StoreError> {
        let Some(c) = &self.clustered else {
            return Ok(self.held.starts.get(at).copied());
        };
        if at >= c.len() {
            return Ok(None);
        }
        let (k, base) = c.holding(at);
        Ok(c.starts(k)?.get(at - base).copied())
    }

    /// The times of item `at`, numbered `ordinal`; None past the last.
    pub(super) fn times(&self, at: usize, ordinal: u64) -> Result<Option<ItemTimes>, StoreError> {
        if self.clustered.is_some() {
            return Ok(self.start(at)?.map(|start| ItemTimes { ordinal, start, end: start, flags: 0 }));
        }
        let h = &self.held;
        Ok((|| {
            Some(ItemTimes {
                ordinal,
                start: *h.starts.get(at)?,
                end: *h.ends.get(at)?,
                flags: *h.flags.get(at)?,
            })
        })())
    }

    /// The number of items starting before `t`.
    pub(super) fn lower_bound(&self, t: i64) -> Result<usize, StoreError> {
        match &self.clustered {
            Some(c) => c.lower_bound(t),
            None => Ok(self.held.starts.partition_point(|s| *s < t)),
        }
    }

    /// Times of consecutive items of `lo..hi`, from `lo` on, or back from `hi` with `back`: all of them where held,
    /// else those of one cluster, at most [CLUSTER_BATCH].
    pub(super) fn run(&self, lo: usize, hi: usize, back: bool) -> Result<TimesRun<'_>, StoreError> {
        let Some(c) = &self.clustered else {
            let h = &self.held;
            let starts = h.starts.get(lo..hi).unwrap_or(&[]);
            return Ok((lo, starts, h.ends.get(lo..hi).unwrap_or(&[]), h.flags.get(lo..hi).unwrap_or(&[])));
        };
        if lo >= hi {
            return Ok((lo, &[], &[], &[]));
        }
        let (k, base) = c.holding(if back { hi - 1 } else { lo });
        let starts = c.starts(k)?;
        let (from, to) = if back {
            (lo.max(base).max(hi.saturating_sub(CLUSTER_BATCH)), hi.min(base + starts.len()))
        } else {
            (lo, hi.min(base + starts.len()).min(lo + CLUSTER_BATCH))
        };
        let starts = starts.get(from - base..to - base).expect("within the cluster");
        Ok((
            from,
            starts,
            starts,
            NO_FLAGS.get(..starts.len()).expect("a batch holds at most CLUSTER_BATCH items"),
        ))
    }

    /// Whether an item may start before `past` (None: any) and end after `from`: false only when none does. Clusters
    /// answer by their bounds, reading nothing.
    pub(super) fn may_reach(&self, from: i64, past: Option<i64>) -> bool {
        let before = |s: i64| past.is_none_or(|p| s < p);
        match &self.clustered {
            Some(c) => c
                .ticks
                .iter()
                .zip(c.bases.iter().zip(c.bases.iter().skip(1)))
                .any(|((first, last), (a, b))| a < b && *last > from && before(*first)),
            None => self.held.starts.iter().zip(&self.held.ends).any(|(s, e)| *e > from && before(*s)),
        }
    }

    /// Bytes the items take in memory: held, or the starts of the clusters read.
    pub(super) fn held_bytes(&self) -> u64 {
        match &self.clustered {
            Some(c) => c.loaded.iter().filter_map(OnceLock::get).map(|s| (s.len() * size_of::<i64>()) as u64).sum(),
            None => self.held.held_bytes(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Clusters of starts 0..10, 10..20 and 20..25, each start counting how often its cluster was read.
    fn three(reads: &Arc<std::sync::atomic::AtomicUsize>) -> Open<'static> {
        let reads = Arc::clone(reads);
        let load: LoadStarts<'static> = Box::new(move |c| {
            reads.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            let (a, b) = *[(0, 10), (10, 20), (20, 25)].get(c).expect("three clusters");
            Ok((a..b).map(|s| s * 10).collect())
        });
        Open::clustered(Clustered::new(&[10, 10, 5], vec![(0, 90), (100, 190), (200, 240)], Some((0, 240)), load))
    }

    /// A search by tick reads only the cluster it falls in; one at a cluster's first start reads none.
    #[test]
    fn a_search_reads_one_cluster() {
        let reads = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let open = three(&reads);
        assert_eq!(open.lower_bound(100).expect("reads"), 10);
        assert_eq!(reads.load(std::sync::atomic::Ordering::Relaxed), 0, "a cluster's first start reads nothing");
        assert_eq!(open.lower_bound(155).expect("reads"), 16);
        assert_eq!(open.lower_bound(1000).expect("reads"), 25);
        assert_eq!(reads.load(std::sync::atomic::Ordering::Relaxed), 1, "one cluster read");
        assert_eq!(open.start(24).expect("reads"), Some(240));
        assert_eq!(open.start(25).expect("reads"), None);
    }

    /// Batches stop at a cluster's edge, both ways.
    #[test]
    fn batches_stop_at_cluster_edges() {
        let open = three(&Arc::default());
        let (at, starts, ends, flags) = open.run(5, 25, false).expect("reads");
        assert_eq!((at, starts.len(), ends, flags.len()), (5, 5, starts, 5));
        let (at, starts, ..) = open.run(5, 22, true).expect("reads");
        assert_eq!((at, starts), (20, &[200, 210][..]));
        assert!(!open.may_reach(240, None), "nothing ends after the last start");
        assert!(open.may_reach(195, Some(201)));
    }
}
