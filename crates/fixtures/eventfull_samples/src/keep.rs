//! A run being written in memory whose track may have a keep rule (TL-395): what a lane shows of its window, of the
//! stretches kept past it, and of what went.

use std::sync::Arc;

use eventfull_core::{RunId, TrackId};
use eventfull_store::describe::track_def_id;
use eventfull_store::{EventsChain, EventsOptions, EventsWriter, MemoryBound, RunOptions, Store, StoreOptions, StoreWriter};
use eventfull_time::{Tick, Ticks};

use crate::{SampleError, def, ns_clock, record};

/// From one item to the next.
pub const KEEP_ITEM_EVERY: Ticks = Ticks(100_000);
/// The payload of an item, in bytes: a second of them is 10 MB.
const ITEM_BYTES: usize = 1024;

/// A memory project of one run being written, its events track `i2c` in pieces of its own, as a keep rule needs; no rule yet.
pub struct KeepSample {
    /// The store, shared with what reads it.
    pub store: Arc<Store>,
    /// The track.
    pub track: TrackId,
    events: EventsWriter,
    writer: StoreWriter,
    pushed: usize,
}

impl KeepSample {
    /// The project, nothing pushed yet.
    ///
    /// # Errors
    ///
    /// The store refused.
    pub fn new() -> Result<Self, SampleError> {
        let store = Store::memory(StoreOptions::deterministic(), MemoryBound::keeping(1 << 30, 1 << 29))?;
        let mut writer = store.begin_run(&record(), RunOptions::deterministic())?;
        let d = def("i2c", writer.add_clock(&ns_clock()?)?);
        let events = writer.add_events_track_with(&d, EventsOptions { window: None, chain: EventsChain::Pieces })?;
        store.set_current(writer.id())?;
        Ok(Self {
            store: Arc::new(store),
            track: track_def_id(&d),
            events,
            writer,
            pushed: 0,
        })
    }

    /// Pushes `n` items [KEEP_ITEM_EVERY] apart after the last one.
    ///
    /// # Errors
    ///
    /// The store refused: also once the track's rule stopped the recording.
    pub fn push(&mut self, n: usize) -> Result<(), SampleError> {
        for _ in 0..n {
            let at = self.edge();
            self.events.push(at, at, 0, &[7; ITEM_BYTES])?;
            self.pushed += 1;
        }
        Ok(())
    }

    /// Where the next item goes.
    pub fn edge(&self) -> Tick {
        Tick(i64::try_from(self.pushed).unwrap_or(i64::MAX).saturating_mul(KEEP_ITEM_EVERY.0))
    }

    /// The run.
    pub fn run(&self) -> RunId {
        self.writer.id()
    }
}
