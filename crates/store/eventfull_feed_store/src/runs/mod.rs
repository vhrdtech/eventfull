//! The runs of a job in a store.

use std::collections::BTreeMap;
use std::error::Error;
use std::sync::Arc;

use eventfull_core::RunId;
use eventfull_feed::{RunTrack, Runs, RunsError};
use eventfull_feed_api::{HowOwned, Input, Position};
use eventfull_store::{Pressure, Store, StoreWriter};
use exact_units::Bytes;
use ww_tape::{ClockDefOwned, ClockNum, DescribeOwned, TrackDefOwned, TrackNum};

use crate::define::Definer;
use crate::reader::StoreReader;
use crate::sink::{FeedEnd, OUTPUT_BYTES_MAX, StoreSink};
use crate::source::{StoreSource, StoreTrack};

/// Begins the run that a job writes.
pub type BeginRun = dyn Fn() -> Result<StoreWriter, Box<dyn Error + Send + Sync>> + Send + Sync;

/// Tracks of a store as the inputs of a job, and runs of a store for what comes out.
pub struct StoreRuns {
    store: Arc<Store>,
    tracks: Vec<StoreTrack>,
    pressure: Pressure,
    begin: Arc<BeginRun>,
    origin: Vec<(String, String)>,
    bytes_max: Bytes<u64>,
}

impl StoreRuns {
    /// `tracks` of `store` go in, and `begin` begins each run that comes out, in this store or another.
    pub fn new(
        store: Arc<Store>,
        tracks: Vec<StoreTrack>,
        pressure: Pressure,
        begin: impl Fn() -> Result<StoreWriter, Box<dyn Error + Send + Sync>> + Send + Sync + 'static,
    ) -> Self {
        Self {
            store,
            tracks,
            pressure,
            begin: Arc::new(begin),
            origin: Vec::new(),
            bytes_max: OUTPUT_BYTES_MAX,
        }
    }

    /// Each track that comes out states `rows` as its origin ([StoreSink::with_origin]).
    #[must_use]
    pub fn with_origin(self, rows: Vec<(String, String)>) -> Self {
        Self { origin: rows, ..self }
    }

    /// Each run that comes out takes at most `max` ([StoreSink::with_bytes_max]).
    #[must_use]
    pub fn with_bytes_max(self, max: Bytes<u64>) -> Self {
        Self { bytes_max: max, ..self }
    }

    fn defined(&self) -> Result<Vec<RunTrack>, Box<dyn Error + Send + Sync>> {
        let mut definer = Definer::default();
        let mut tracks: BTreeMap<TrackNum, (TrackDefOwned, bool)> = BTreeMap::new();
        let mut clocks: BTreeMap<ClockNum, ClockDefOwned> = BTreeMap::new();
        for track in &self.tracks {
            let described = self.store.described(track.run)?;
            for record in definer.records(track.run, &[*track], &described)? {
                match record {
                    DescribeOwned::Clock(clock) => drop(clocks.insert(clock.number, clock)),
                    DescribeOwned::Track(def) => drop(tracks.insert(def.number, (def, self.is_live(track.run)))),
                    _ => {}
                }
            }
        }
        let of = |track: &StoreTrack| {
            let (def, live) = tracks.get(&track.number)?.clone();
            let clock = clocks.get(&def.clock)?.clone();
            Some(RunTrack { def, clock, live })
        };
        let all: Option<Vec<RunTrack>> = self.tracks.iter().map(of).collect();
        all.ok_or_else(|| "a track of the job has no definition".into())
    }

    fn is_live(&self, run: RunId) -> bool {
        self.store.run_state(run).is_some_and(|state| !state.is_closed() && !state.ended_aborted())
    }
}

/// `error` as a cause.
fn runs(error: impl Into<Box<dyn Error + Send + Sync>>) -> RunsError {
    RunsError(error.into())
}

impl Runs for StoreRuns {
    type Source = StoreSource;
    type Reader = StoreReader;
    type Writer = StoreSink;

    fn tracks(&self) -> Result<Vec<RunTrack>, RunsError> {
        self.defined().map_err(RunsError)
    }

    fn inputs(&self) -> Result<Vec<Input>, RunsError> {
        self.source()?.inputs().map_err(runs)
    }

    fn source(&self) -> Result<StoreSource, RunsError> {
        Ok(StoreSource::new(Arc::clone(&self.store), self.tracks.clone(), self.pressure))
    }

    fn reader(&self) -> Result<StoreReader, RunsError> {
        StoreReader::new(&self.store, &self.tracks, self.pressure).map_err(runs)
    }

    fn begin(&self) -> Result<(eventfull_feed_api::RunId, StoreSink), RunsError> {
        let writer = (self.begin)().map_err(RunsError)?;
        let RunId { record, nonce } = writer.id();
        let sink = StoreSink::for_module(writer, &self.inputs()?).map_err(runs)?;
        let sink = sink.with_origin(self.origin.clone()).with_bytes_max(self.bytes_max);
        Ok((eventfull_feed_api::RunId { record, nonce }, sink))
    }

    fn end(&self, writer: StoreSink, how: &HowOwned) -> Result<(), RunsError> {
        let end = match how {
            HowOwned::Finished => FeedEnd::Finished,
            HowOwned::Failed(why) => FeedEnd::Stopped { why },
            _ => FeedEnd::Stopped { why: "it was stopped" },
        };
        writer.close(end).map(drop).map_err(runs)
    }

    fn after(&self, done: &[Position]) -> Result<Self, RunsError> {
        let inputs = self.inputs()?;
        let mut tracks = self.tracks.clone();
        for at in done {
            let of_run = inputs.iter().any(|input| input.track == at.track && input.run == at.run);
            match tracks.iter_mut().find(|track| track.number == at.track) {
                Some(track) if of_run => track.first_item = track.first_item.max(at.next_item),
                _ => return Err(runs(format!("track {} of this run does not go into the job", at.track.get()))),
            }
        }
        Ok(Self {
            store: Arc::clone(&self.store),
            tracks,
            pressure: self.pressure,
            begin: Arc::clone(&self.begin),
            origin: self.origin.clone(),
            bytes_max: self.bytes_max,
        })
    }
}
