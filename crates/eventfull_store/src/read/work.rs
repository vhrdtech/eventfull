//! What a reader's kept caches took as its chain grew: the counts a test or a bench reads to show that a refresh
//! costs what was added, not the length of the track.

use std::sync::atomic::{AtomicU64, Ordering};

/// The entries a reader's caches took since it opened ([ChainReader::work](super::ChainReader::work)), summed over
/// its refreshes, a reopen included.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct ReaderWork {
    /// Chunks and paged pieces taken into series timelines, and open frames pushed after them.
    pub series_taken: u64,
}

impl ReaderWork {
    /// The work done since `earlier`, a count of the same reader.
    #[must_use]
    pub fn since(&self, earlier: &Self) -> Self {
        Self {
            series_taken: self.series_taken.saturating_sub(earlier.series_taken),
        }
    }
}

/// The counters behind [ReaderWork], added to by reads through a shared reference.
#[derive(Debug, Default)]
pub(super) struct WorkCounts {
    series_taken: AtomicU64,
}

impl WorkCounts {
    /// Count `n` chunks, paged pieces or open frames taken into a series timeline.
    pub(super) fn series_taken(&self, n: u64) {
        self.series_taken.fetch_add(n, Ordering::Relaxed);
    }

    /// The counts so far.
    pub(super) fn now(&self) -> ReaderWork {
        ReaderWork { series_taken: self.series_taken.load(Ordering::Relaxed) }
    }
}
