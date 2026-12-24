//! The cursors that read a store's runs, and what each does when it is slow.

use std::sync::{Arc, Mutex, MutexGuard, Weak};

use eventfull_core::{RunId, TrackId};

use crate::live::LiveRun;

/// What a [RunCursor](crate::RunCursor) does when its reader is slower than the run grows.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Pressure {
    /// It gives every item the store still has, however late.
    #[default]
    Everything,
    /// It goes on at the newest final item once it is too far behind, and says which it left out. Items the reader left
    /// open on purpose are given first ([RunCursor::open_items_due](crate::RunCursor::open_items_due)).
    RealTime {
        /// How far it may be behind.
        behind_max: Behind,
    },
}

/// How far a reader is behind the newest final item of a track.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Behind {
    /// By so many items, the newest one counted: 0 is as 1.
    Items(u64),
    /// By so many ticks of the track's clock, a negative number as 0.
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
    /// How many items are final: now, for a run this process writes, so a cursor that nobody reads shows how far it
    /// falls behind; else when it looked last.
    pub final_items: u64,
    /// Items it left out because it was too far behind.
    pub skipped: u64,
    /// Items the memory limit of the run dropped before it gave them.
    pub dropped: u64,
}

impl TrackLag {
    /// How many items it is behind.
    pub fn behind(&self) -> u64 {
        self.final_items.saturating_sub(self.next_item)
    }
}

/// What a cursor says of itself, for as long as it is there.
#[derive(Debug)]
pub(crate) struct Reader {
    stats: Mutex<ReaderStats>,
    /// The writer's side of the run as of the last look; it holds nothing of the run
    live: Mutex<Weak<LiveRun>>,
}

impl Reader {
    pub(crate) fn lock(&self) -> MutexGuard<'_, ReaderStats> {
        self.stats.lock().expect("no reader panics while it holds its numbers")
    }

    /// The run is written by `live`, or by nobody in this process.
    pub(crate) fn follow(&self, live: Option<&Arc<LiveRun>>) {
        *self.live() = live.map_or_else(Weak::new, Arc::downgrade);
    }

    fn live(&self) -> MutexGuard<'_, Weak<LiveRun>> {
        self.live.lock().expect("nothing panics while it holds the run")
    }

    /// What it says, with the items that are final now. Asked of the writer here only, so the writer never pays for a
    /// cursor that is not asked about.
    fn now(&self) -> ReaderStats {
        let live = self.live().upgrade();
        let mut stats = self.lock().clone();
        let Some(live) = live else { return stats };
        let series = live.series_snapshot();
        for lag in &mut stats.tracks {
            let events = live.track(lag.track).map(|t| t.counts().stable);
            let samples = series.get(&lag.track).map(|s| s.samples().end);
            lag.final_items = lag.final_items.max(events.or(samples).unwrap_or(0));
        }
        stats
    }
}

/// The cursors of a store.
#[derive(Debug, Default)]
pub(crate) struct Cursors(Mutex<Vec<Weak<Reader>>>);

impl Cursors {
    /// Lists a cursor until the last handle of it is gone.
    pub(crate) fn add(&self, stats: ReaderStats) -> Arc<Reader> {
        let reader = Arc::new(Reader { stats: Mutex::new(stats), live: Mutex::new(Weak::new()) });
        let mut all = self.lock();
        all.retain(|r| r.strong_count() > 0);
        all.push(Arc::downgrade(&reader));
        reader
    }

    /// What each cursor there is says.
    pub(crate) fn stats(&self) -> Vec<ReaderStats> {
        let there: Vec<Arc<Reader>> = self.lock().iter().filter_map(Weak::upgrade).collect();
        there.iter().map(|r| r.now()).collect()
    }

    fn lock(&self) -> MutexGuard<'_, Vec<Weak<Reader>>> {
        self.0.lock().expect("nothing panics while it holds the list")
    }
}
