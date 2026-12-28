//! The cursors that read a store's runs, and what each does when it is slow.

use std::sync::{Arc, MutexGuard, Weak};

use eventfull_core::{RunId, TrackId};

use crate::live::LiveRun;
use crate::marks::Marks;
use crate::sync::Mutex;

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
    /// How many items are final: now, for a run this process writes or wrote since the cursor's last look, so a cursor
    /// that nobody reads shows how far it is behind; else when it looked last.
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
        self.stats.held("no reader panics while it holds its numbers")
    }

    /// The run is written by `live`, or by nobody in this process.
    pub(crate) fn follow(&self, live: Option<&Arc<LiveRun>>) {
        *self.live() = live.map_or_else(Weak::new, Arc::downgrade);
    }

    fn live(&self) -> MutexGuard<'_, Weak<LiveRun>> {
        self.live.held("nothing panics while it holds the run")
    }

    /// What it says, with the items that are final now. Asked of the writer here only, so the writer never pays for a
    /// cursor that is not asked about.
    fn now(&self) -> ReaderStats {
        let live = self.live().upgrade();
        let mut stats = self.lock().clone();
        let Some(live) = live else { return stats };
        count(&mut stats, &live);
        stats
    }

    /// Keeps the items `run` ends with, when it follows that one: nobody can ask the run later.
    fn ended(&self, run: &Arc<LiveRun>) {
        if Weak::as_ptr(&self.live()) != Arc::as_ptr(run) {
            return;
        }
        // the run takes locks of its own to count, so none is held here meanwhile
        let mut counted = self.lock().clone();
        count(&mut counted, run);
        {
            let mut stats = self.lock();
            for (lag, counted) in stats.tracks.iter_mut().zip(&counted.tracks) {
                lag.final_items = lag.final_items.max(counted.final_items);
            }
        }
        // only once they are kept: who asks in between counts them in the run
        let mut live = self.live();
        if Weak::as_ptr(&live) == Arc::as_ptr(run) {
            *live = Weak::new();
        }
    }
}

/// The items that are final in `live`, into `stats`.
fn count(stats: &mut ReaderStats, live: &LiveRun) {
    for lag in &mut stats.tracks {
        lag.final_items = lag.final_items.max(live.final_items(lag.track).unwrap_or(0));
    }
}

/// The cursors of a store.
#[derive(Debug)]
pub(crate) struct Cursors(Mutex<Vec<Weak<Reader>>>);

impl Cursors {
    /// Those of a store with `marks`: none yet.
    pub(crate) fn new(marks: Marks) -> Self {
        Self(Mutex::new(marks.lock("readers"), Vec::new()))
    }

    /// Lists a cursor until the last handle of it is gone.
    pub(crate) fn add(&self, stats: ReaderStats) -> Arc<Reader> {
        let marks = self.0.marks();
        let reader = Arc::new(Reader {
            stats: Mutex::new(marks.lock("reader.stats"), stats),
            live: Mutex::new(marks.lock("reader.live"), Weak::new()),
        });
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

    /// `run` is closed: each cursor that follows it keeps how many items it has.
    pub(crate) fn ended(&self, run: &Arc<LiveRun>) {
        let there: Vec<Arc<Reader>> = self.lock().iter().filter_map(Weak::upgrade).collect();
        for reader in there {
            reader.ended(run);
        }
    }

    fn lock(&self) -> MutexGuard<'_, Vec<Weak<Reader>>> {
        self.0.held("nothing panics while it holds the list")
    }
}
