//! The runs of a job in a store.
//!
//! - An output names its attachment and its input runs from its first moment on ([mark]), so a later start of the app finds
//!   what a crash left.
//! - A recording of a file does the same with the name of its import ([recordings]).
//! - A job is a judge of its live inputs, and what it marks as an error keeps the data around it ([judging]).
//! - An output that nobody needs is hidden by entries of the machine ([shown]): no Undo of a person steps on them.

mod judging;
mod mark;
mod output;
mod recordings;
mod shown;

use std::collections::{BTreeMap, BTreeSet};
use std::error::Error;
use std::sync::Arc;

use eventfull_core::RunId;
use eventfull_feed::{RunTrack, Runs, RunsError};
use eventfull_feed_api::{HowOwned, Input, Position};
use eventfull_store::{CloseAs, Pressure, Store, StoreWriter};
use eventfull_time::Tick;
use exact_units::Bytes;
use ww_tape::{ClockDefOwned, ClockNum, DescribeOwned, TrackDefOwned, TrackNum};

use crate::define::Definer;
use crate::reader::StoreReader;
use crate::sink::{FeedEnd, OUTPUT_BYTES_MAX, StoreSink};
use crate::source::{StoreSource, StoreTrack};

use self::judging::Judging;
use self::output::MayWrite;

pub use self::output::{OutputError, StoreOutput};
pub use self::recordings::{BeginRecording, StoreRecordings, StoredRecording};

/// Begins the run that a job writes.
pub type BeginRun = dyn Fn() -> Result<StoreWriter, Box<dyn Error + Send + Sync>> + Send + Sync;

/// Tracks of a store as the inputs of a job, and runs of a store for what comes out.
///
/// Where the outputs go into another store than the inputs come from, [with_output](Self::with_output) names it: without
/// it no output there can be replaced, taken back or found again.
#[derive(Clone)]
pub struct StoreRuns {
    store: Arc<Store>,
    tracks: Vec<StoreTrack>,
    pressure: Pressure,
    begin: Arc<BeginRun>,
    origin: Vec<(String, String)>,
    bytes_max: Bytes<u64>,
    /// The store of the outputs
    output: Arc<Store>,
    /// Whose outputs they are; None for a job that nobody looks for later
    attachment: Option<String>,
    room: Option<Arc<MayWrite>>,
    /// Its name as a judge, where it is not that of its attachment
    judge_name: Option<String>,
    /// None where no job was begun ([Runs::for_job]): nobody would say then how far the inputs are worked off
    judging: Option<Arc<Judging>>,
}

/// A job's name as a judge where the app gave none.
const JUDGE_NAME: &str = "job";

impl StoreRuns {
    /// `tracks` of `store` go in, and `begin` begins each run that comes out, in this store or another.
    pub fn new(
        store: Arc<Store>,
        tracks: Vec<StoreTrack>,
        pressure: Pressure,
        begin: impl Fn() -> Result<StoreWriter, Box<dyn Error + Send + Sync>> + Send + Sync + 'static,
    ) -> Self {
        Self {
            output: Arc::clone(&store),
            attachment: None,
            room: None,
            store,
            tracks,
            pressure,
            begin: Arc::new(begin),
            origin: Vec::new(),
            bytes_max: OUTPUT_BYTES_MAX,
            judge_name: None,
            judging: None,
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

    /// The outputs go into `store`, which is where `begin` begins them. Without this it is the store of the inputs.
    #[must_use]
    pub fn with_output(self, store: Arc<Store>) -> Self {
        Self { output: store, ..self }
    }

    /// The outputs are those of the attachment `name`: the place where the app has this pipeline attached, by a name that is
    /// the same at the next start.
    ///
    /// Each output says so from its beginning, with the runs that go in. That is how [left_over](Runs::left_over) finds it
    /// again, also after a crash. A name takes 1 to [TRACK_ORIGIN_VALUE_MAX](eventfull_core::TRACK_ORIGIN_VALUE_MAX) bytes;
    /// no output begins under another.
    #[must_use]
    pub fn of_attachment(self, name: impl Into<String>) -> Self {
        Self { attachment: Some(name.into()), ..self }
    }

    /// Asks `may_write` before each write of an output whether there is room for that many bytes more, on the disk for
    /// example. They are counted as they come, not as the store packs them.
    ///
    /// A no ends the job as failed. Nothing is written after it, and what was written stays. The limit of each run
    /// ([with_bytes_max](Self::with_bytes_max)) holds beside it.
    #[must_use]
    pub fn with_room(self, may_write: impl Fn(Bytes<u64>) -> bool + Send + Sync + 'static) -> Self {
        Self { room: Some(Arc::new(may_write)), ..self }
    }

    /// The job is called `name` as a judge of its live inputs, where a keep rule names whom it waits for. Without this it has the
    /// name of its attachment. A name in use gets a number.
    ///
    /// A job that ended in an error leaves its place and its mark to the next of its name, so a name is the same at each start.
    #[must_use]
    pub fn with_judge_name(self, name: impl Into<String>) -> Self {
        Self { judge_name: Some(name.into()), ..self }
    }

    /// What the hidden runs of the outputs' store take, on disk or in memory: replaced outputs, those taken back, and runs
    /// hidden by others. A [compact](Store::compact) frees it.
    ///
    /// It reads the list of chunks of each hidden run, so it is for a page of settings and not for each frame.
    ///
    /// # Errors
    ///
    /// A run does not read.
    pub fn hidden_bytes(&self) -> Result<Bytes<u64>, RunsError> {
        shown::hidden_bytes(&self.output).map_err(runs)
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

    /// The runs that go in, each once.
    fn input_runs(&self) -> BTreeSet<RunId> {
        self.tracks.iter().map(|track| track.run).collect()
    }

    fn is_live(&self, run: RunId) -> bool {
        self.store.run_state(run).is_some_and(|state| !state.is_closed() && !state.ended_aborted())
    }
}

/// The id of a run as a feed has it.
fn of_feed(run: RunId) -> eventfull_feed_api::RunId {
    eventfull_feed_api::RunId { record: run.record, nonce: run.nonce }
}

/// The id of a run as the store has it.
fn of_store(run: eventfull_feed_api::RunId) -> RunId {
    RunId { record: run.record, nonce: run.nonce }
}

/// `error` as a cause.
fn runs(error: impl Into<Box<dyn Error + Send + Sync>>) -> RunsError {
    RunsError(error.into())
}

impl Runs for StoreRuns {
    type Source = StoreSource;
    type Reader = StoreReader;
    type Writer = StoreOutput;

    fn tracks(&self) -> Result<Vec<RunTrack>, RunsError> {
        self.defined().map_err(RunsError)
    }

    fn inputs(&self) -> Result<Vec<Input>, RunsError> {
        self.source()?.inputs().map_err(runs)
    }

    fn source(&self) -> Result<StoreSource, RunsError> {
        let source = StoreSource::new(Arc::clone(&self.store), self.tracks.clone(), self.pressure);
        Ok(match &self.judging {
            Some(judging) => source.noting(judging.notes()),
            None => source,
        })
    }

    fn reader(&self) -> Result<StoreReader, RunsError> {
        let notes = self.judging.as_ref().map(|judging| judging.notes());
        StoreReader::noting(&self.store, &self.tracks, self.pressure, notes).map_err(runs)
    }

    fn begin(&self) -> Result<(eventfull_feed_api::RunId, StoreOutput), RunsError> {
        let inputs = self.inputs()?;
        let mark = self.attachment.as_deref().map(|name| mark::rows(name, &self.input_runs())).transpose()?;
        if let Some(judging) = &self.judging {
            let live: Vec<StoreTrack> = self.tracks.iter().filter(|t| self.is_live(t.run)).copied().collect();
            let name = self.judge_name.as_deref().or(self.attachment.as_deref()).unwrap_or(JUDGE_NAME);
            judging.begin(&self.store, &live, name).map_err(runs)?;
        }
        let mut writer = (self.begin)().map_err(RunsError)?;
        if let Some(rows) = mark
            && let Err(refused) = writer.origin(mark::MARK, &rows)
        {
            // nobody could find it again; the first error is the one to tell
            drop(writer.close(CloseAs::Aborted { why: "it could not be marked as an output" }));
            return Err(runs(refused));
        }
        let run = writer.id();
        let sink = StoreSink::for_module(writer, &inputs).map_err(runs)?;
        let sink = sink.with_origin(self.origin.clone()).with_bytes_max(self.bytes_max);
        Ok((of_feed(run), StoreOutput::new(sink, self.room.clone()).judged_by(self.judging.clone())))
    }

    fn end(&self, writer: StoreOutput, how: &HowOwned) -> Result<(), RunsError> {
        writer.close(FeedEnd::of(how)).map_err(runs)
    }

    fn after(&self, done: &[Position]) -> Result<Self, RunsError> {
        let inputs = self.inputs()?;
        let mut tracks = self.tracks.clone();
        for at in done {
            let of_run = inputs.iter().any(|input| input.track == at.track && input.run == at.run);
            match tracks.iter_mut().find(|track| track.number == at.track) {
                Some(track) if of_run => {
                    track.first_item = track.first_item.max(at.next_item);
                    track.known_to = track.known_to.max(at.known_to);
                }
                _ => return Err(runs(format!("track {} of this run does not go into the job", at.track.get()))),
            }
        }
        Ok(Self { tracks, ..self.clone() })
    }

    fn for_job(&self) -> Result<Self, RunsError> {
        Ok(Self { judging: Some(Arc::default()), ..self.clone() })
    }

    fn worked(&self, done: &[Position]) -> Result<(), RunsError> {
        self.judging.as_ref().map_or(Ok(()), |judging| judging.worked(done)).map_err(runs)
    }

    fn over(&self, how: &HowOwned) -> Result<(), RunsError> {
        self.judging.as_ref().map_or(Ok(()), |judging| judging.over(how)).map_err(runs)
    }

    fn newest(&self) -> Result<Vec<(TrackNum, Tick)>, RunsError> {
        let mut newest = Vec::with_capacity(self.tracks.len());
        for track in &self.tracks {
            if let Some(start) = self.store.newest_final(track.run, track.id).map_err(runs)? {
                newest.push((track.number, start));
            }
        }
        Ok(newest)
    }

    /// Shows `new` over each track where a run of `old` is shown, below what lies above that one, then hides `old`: at no
    /// moment is neither shown. Where an item of two parts starts at one tick, that of the later part shows.
    ///
    /// The same call again changes nothing. Refused where the last of `new` is not whole or a named path holds a run of
    /// `old`. After an error nothing is changed. The project takes one entry per call, so a crash in between can leave both
    /// in view.
    fn replace(&self, old: &[eventfull_feed_api::RunId], new: &[eventfull_feed_api::RunId]) -> Result<(), RunsError> {
        let of_stores = |ids: &[eventfull_feed_api::RunId]| ids.iter().copied().map(of_store).collect::<Vec<_>>();
        shown::replace(&self.output, &of_stores(old), &of_stores(new))
    }

    /// Hides `run`, and ends it first where a crash of its job left it open. The same call again changes nothing. Refused
    /// while it is written, and where a named path holds it.
    fn take_back(&self, run: eventfull_feed_api::RunId) -> Result<(), RunsError> {
        shown::take_back(&self.output, of_store(run))
    }

    /// The outputs of this attachment over the same input runs that nobody writes and nobody closed: an open of the project
    /// ended them, or their writer went in this process. One whose writer went before it defined a track is found from the
    /// next open on. None without [of_attachment](StoreRuns::of_attachment).
    fn left_over(&self) -> Result<Vec<eventfull_feed_api::RunId>, RunsError> {
        let Some(name) = &self.attachment else {
            return Ok(Vec::new());
        };
        let rows = mark::rows(name, &self.input_runs())?;
        let left = mark::left_over(&self.output, &rows).map_err(runs)?;
        Ok(left.into_iter().map(of_feed).collect())
    }
}
