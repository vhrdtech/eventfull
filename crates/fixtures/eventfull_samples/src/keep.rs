//! A run being written in memory whose track may have a keep rule (TL-395): what a lane shows of its window, of the
//! stretches kept past it, and of what went.

use std::sync::Arc;

use eventfull_core::{KeepRule, KeepWindow, RunId, TrackId};
use eventfull_store::describe::track_def_id;
use eventfull_store::{EventsChain, EventsOptions, EventsWriter, MemoryBound, RunOptions, SeriesChain, Store, StoreOptions, StoreWriter};
use eventfull_time::{Tick, Ticks};
use exact_units::{Bytes, Nanos};
use ww_tape::{Element, Magnitude};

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

/// Items of [KeepHour], from one to the next in a burst.
const HOUR_ITEM_EVERY: Ticks = Ticks(50_000_000);
/// Bytes of a chunk of [KeepHour]: 16 s of its samples, so that what it holds is close to its window.
const HOUR_CHUNK_BYTES: usize = 64 << 10;

/// A run whose two tracks hold their newest minute and leave an overview of what went: `current`, a sample each millisecond whose
/// swing goes up and down over some minutes, and `requests`, items in bursts.
pub struct KeepHour {
    /// The store, shared with what reads it.
    pub store: Arc<Store>,
    /// The series.
    pub current: TrackId,
    /// The events.
    pub requests: TrackId,
    run: RunId,
    _writer: StoreWriter,
}

impl KeepHour {
    /// An hour of it recorded into `store`, a minute held by `rule_of` a window of one.
    ///
    /// # Errors
    ///
    /// The store refused.
    pub fn record(store: Store, rule_of: impl Fn(KeepRule) -> KeepRule) -> Result<Self, SampleError> {
        let options = RunOptions { chunk_bytes: HOUR_CHUNK_BYTES, ..RunOptions::deterministic() };
        let mut writer = store.begin_run(&record(), options)?;
        let clock = writer.add_clock(&ns_clock()?)?;
        let period = eventfull_time::Ratio64::new(1_000_000, 1).ok_or(SampleError::Empty)?;
        let current = crate::series::def("current", clock, (1, Element::I32), period, Magnitude::pow10(-3))?;
        let requests = ww_tape::TrackDefOwned { number: ww_tape::TrackNum::new(2), ..def("requests", clock) };
        let mut series = writer.add_series_track(&current, Tick(0), None, SeriesChain::Pieces)?;
        let mut events = writer.add_events_track_with(&requests, EventsOptions { window: None, chain: EventsChain::Pieces })?;
        let run = writer.id();
        store.set_current(run)?;
        let (current, requests) = (track_def_id(&current), track_def_id(&requests));
        let minute = KeepWindow { age: Some(Nanos::new(60_000_000_000)), bytes: None };
        for track in [current, requests] {
            let rule = KeepRule::new(minute, Bytes::new(1), Bytes::new(64 << 20));
            store.set_keep_rule(None, (run, track), rule_of(rule))?;
        }
        for second in 0..3600_i64 {
            let swing = 200 + 1500 * (second % 700) / 700;
            let samples: Vec<i32> = (0..1000_i64).map(|ms| swing * ((ms * 37) % 21 - 10) / 10 + second / 2).map(saturated).collect();
            series.push_samples(&samples)?;
            let from = second * 1_000_000_000;
            let bursts = if (second / 90) % 3 == 0 { 1 } else { 20 };
            for n in 0..bursts {
                let at = Tick(from + n * HOUR_ITEM_EVERY.0);
                events.push(at, at, 0, &[7; 64])?;
            }
            if second % 30 == 29 {
                writer.seal_all()?;
            }
        }
        Ok(Self { store: Arc::new(store), current, requests, run, _writer: writer })
    }

    /// The run.
    pub fn run(&self) -> RunId {
        self.run
    }
}

fn saturated(v: i64) -> i32 {
    i32::try_from(v).unwrap_or(i32::MAX)
}
