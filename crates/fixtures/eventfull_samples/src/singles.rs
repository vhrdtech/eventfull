//! Many plain series of one channel under one parent, in a run being written: what a recorder of a project's sensors makes.

use std::sync::Arc;

use eventfull_core::{ClockSpan, TrackId};
use eventfull_store::describe::track_def_id;
use eventfull_store::{Aborted, PUT_TRACKS_MAX, RunOptions, SeriesChain, SeriesWriter, Store, StoreOptions, StoreWriter};
use eventfull_time::{Tick, TickSpan, Ticks};
use exact_units::{Magnitude, Ratio64};
use ww_tape::{Element, TrackNum};

use crate::store::triangle;
use crate::{HOST, SampleError, ns_clock, record};

/// Ticks between two samples: 1 kHz on the 1 ns clock.
pub const SINGLES_PERIOD: Ticks = Ticks(1_000_000);

/// A store in a scratch folder, deleted with it, and its run of series `plain.s0000` and on, i16 of one channel each.
pub struct Singles {
    /// The store.
    pub store: Arc<Store>,
    /// Its tracks, in the order written.
    pub tracks: Vec<TrackId>,
    series: Vec<SeriesWriter>,
    /// Keeps the run being written.
    _run: StoreWriter,
    written: usize,
    _dir: tempfile::TempDir,
}

impl Singles {
    /// `count` series in a folder in `scratch`, shown over every tick from 0 on while written; no sample yet.
    ///
    /// # Errors
    ///
    /// The scratch folder or the store refused.
    pub fn new(scratch: &std::path::Path, count: u32) -> Result<Self, SampleError> {
        let dir = tempfile::tempdir_in(scratch)?;
        let store = Store::open(&dir.path().join(crate::cache::PROJECT_FILE), StoreOptions::deterministic())?;
        let mut run = store.begin_run(&record(), RunOptions::deterministic())?;
        let clock = run.add_clock(&ns_clock()?)?;
        let period = Ratio64::new(SINGLES_PERIOD.0.unsigned_abs(), 1).ok_or(SampleError::Empty)?;
        let (mut tracks, mut series) = (Vec::new(), Vec::new());
        for k in 0..count {
            let mut def = crate::series::def(&format!("plain.s{k:04}"), clock, (1, Element::I16), period, Magnitude::pow10(-3))?;
            def.number = TrackNum::new(k + 1);
            series.push(run.add_series_track(&def, Tick(0), None, SeriesChain::Shared)?);
            tracks.push(track_def_id(&def));
        }
        let span = TickSpan::new(Tick(0), Tick(i64::MAX)).ok_or(SampleError::Empty)?;
        for part in tracks.chunks(PUT_TRACKS_MAX) {
            store.put(run.id(), part, Some(ClockSpan { clock: HOST, span }), Aborted::Refuse)?;
        }
        Ok(Self {
            store: Arc::new(store),
            tracks,
            series,
            _run: run,
            written: 0,
            _dir: dir,
        })
    }

    /// Pushes `n` more samples to every series, left open: readers in this process see them.
    ///
    /// # Errors
    ///
    /// The store refused.
    pub fn push(&mut self, n: usize) -> Result<(), SampleError> {
        let samples: Vec<i16> = (self.written..self.written + n).map(triangle).collect();
        for series in &mut self.series {
            series.push_samples(&samples)?;
        }
        self.written += n;
        Ok(())
    }
}
