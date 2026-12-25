//! What a reader's kept caches took as its chain grew: the counts a test or a bench reads to show that a refresh
//! costs what was added, not the length of the track.

use std::sync::atomic::{AtomicU64, Ordering};

/// The entries a reader's caches took since it opened ([ChainReader::work](super::ChainReader::work)), summed over
/// its refreshes, a reopen included.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct ReaderWork {
    /// Definitions, index entries, pages, stretches and lost blocks of the pieces' indexes walked to take the pieces:
    /// a run's reader of a project file is given its own and those of no known owner.
    pub indexed: u64,
    /// Chunks and paged pieces taken into series timelines, and open frames pushed after them.
    pub series_taken: u64,
    /// Chunks and summary blocks listed into a paged track's whole lists, and its pages sorted to find its last
    /// chunk.
    pub listed: u64,
    /// Blocks and time grids of grid tracks listed by the index of each piece.
    pub grid_listed: u64,
    /// Puts of state tracks taken into a track's whole list, placed in its orders by tick or counted into its
    /// clusters, and pages of puts placed by tick.
    pub state_ordered: u64,
}

impl ReaderWork {
    /// The work done since `earlier`, a count of the same reader.
    #[must_use]
    pub fn since(&self, earlier: &Self) -> Self {
        Self {
            indexed: self.indexed.saturating_sub(earlier.indexed),
            series_taken: self.series_taken.saturating_sub(earlier.series_taken),
            listed: self.listed.saturating_sub(earlier.listed),
            grid_listed: self.grid_listed.saturating_sub(earlier.grid_listed),
            state_ordered: self.state_ordered.saturating_sub(earlier.state_ordered),
        }
    }
}

/// The counters behind [ReaderWork], added to by reads through a shared reference.
#[derive(Debug, Default)]
pub(super) struct WorkCounts {
    indexed: AtomicU64,
    series_taken: AtomicU64,
    listed: AtomicU64,
    grid_listed: AtomicU64,
    state_ordered: AtomicU64,
}

impl WorkCounts {
    /// Count `n` definitions, entries or pages of a piece's index walked.
    pub(super) fn indexed(&self, n: u64) {
        self.indexed.fetch_add(n, Ordering::Relaxed);
    }

    /// Count `n` chunks, paged pieces or open frames taken into a series timeline.
    pub(super) fn series_taken(&self, n: u64) {
        self.series_taken.fetch_add(n, Ordering::Relaxed);
    }

    /// Count `n` blocks listed or pages put in order for a paged track.
    pub(super) fn listed(&self, n: u64) {
        self.listed.fetch_add(n, Ordering::Relaxed);
    }

    /// Count `n` blocks or time grids of a grid track listed.
    pub(super) fn grid_listed(&self, n: u64) {
        self.grid_listed.fetch_add(n, Ordering::Relaxed);
    }

    /// Count `n` puts or pages of puts of a state track taken, placed or counted.
    pub(super) fn state_ordered(&self, n: u64) {
        self.state_ordered.fetch_add(n, Ordering::Relaxed);
    }

    /// The counts so far.
    pub(super) fn now(&self) -> ReaderWork {
        ReaderWork {
            indexed: self.indexed.load(Ordering::Relaxed),
            series_taken: self.series_taken.load(Ordering::Relaxed),
            listed: self.listed.load(Ordering::Relaxed),
            grid_listed: self.grid_listed.load(Ordering::Relaxed),
            state_ordered: self.state_ordered.load(Ordering::Relaxed),
        }
    }
}
