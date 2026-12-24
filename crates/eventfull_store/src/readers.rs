//! The cursors that read a store's runs, and what each does when it is slow.

use std::sync::{Arc, Mutex, MutexGuard, Weak};

use eventfull_core::{RunId, TrackId};

/// What a [RunCursor](crate::RunCursor) does when its reader is slower than the run grows.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Pressure {
    /// It gives every item the store still has, however late.
    #[default]
    Everything,
    /// It goes on at the newest items once it is too far behind, and says which it left out.
    RealTime {
        /// How far it may be behind.
        behind_max: Behind,
    },
}

/// How far a reader is behind the newest final item of a track.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Behind {
    /// By so many items.
    Items(u64),
    /// By so many ticks of the track's clock.
    Ticks(i64),
}

/// A cursor that reads a run of a store ([Store::readers](crate::Store::readers)).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReaderStats {
    /// The run.
    pub run: RunId,
    /// What it does when it is slow.
    pub pressure: Pressure,
    /// Its tracks, in the order it was given them.
    pub tracks: Vec<TrackLag>,
}

/// How far a cursor is in a track.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TrackLag {
    /// The track.
    pub track: TrackId,
    /// The next item it gives.
    pub next_item: u64,
    /// How many items were final when it looked last.
    pub final_items: u64,
    /// Items it left out because it was too far behind.
    pub skipped: u64,
    /// Items the memory limit of the run dropped before it gave them.
    pub dropped: u64,
}

impl TrackLag {
    /// How many items it is behind, as of its last look.
    pub fn behind(&self) -> u64 {
        self.final_items.saturating_sub(self.next_item)
    }
}

/// What a cursor says of itself, for as long as it is there.
#[derive(Debug)]
pub(crate) struct Reader(Mutex<ReaderStats>);

impl Reader {
    pub(crate) fn lock(&self) -> MutexGuard<'_, ReaderStats> {
        self.0.lock().expect("no reader panics while it holds its numbers")
    }
}

/// The cursors of a store.
#[derive(Debug, Default)]
pub(crate) struct Cursors(Mutex<Vec<Weak<Reader>>>);

impl Cursors {
    /// Lists a cursor until the last handle of it is gone.
    pub(crate) fn add(&self, stats: ReaderStats) -> Arc<Reader> {
        let reader = Arc::new(Reader(Mutex::new(stats)));
        let mut all = self.lock();
        all.retain(|r| r.strong_count() > 0);
        all.push(Arc::downgrade(&reader));
        reader
    }

    /// What each cursor there is says.
    pub(crate) fn stats(&self) -> Vec<ReaderStats> {
        let there: Vec<Arc<Reader>> = self.lock().iter().filter_map(Weak::upgrade).collect();
        there.iter().map(|r| r.lock().clone()).collect()
    }

    fn lock(&self) -> MutexGuard<'_, Vec<Weak<Reader>>> {
        self.0.lock().expect("nothing panics while it holds the list")
    }
}
