//! A project with a lane in one state of its status light (TL-243).
//!
//! The lane is a recording being written, a derived run being computed, done, stale, unsaved, or one whose job a host
//! says failed. It sits beside the closed recording `rx.level` that the derived runs read.

use std::sync::Arc;

use eventfull_core::{InputReadOwned, RunId, RunRecordOwned, TrackId, TrackIdentityOwned, TrackReadOwned};
use eventfull_spectrogram::{Producer, Settings, Threads};
use eventfull_store::{Aborted, HeldRun, RunOptions, Storage, Store, StoreOptions};
use eventfull_time::{ClockSpan, Tick, TickSpan, Ticks};
use exact_units::{Magnitude, Ratio64};
use ww_tape::Element;

use crate::store::LiveSeries;
use crate::{HOST, SampleError, record};

/// The input's samples: 0.4 s at 10 kHz.
pub const INPUT_SAMPLES: usize = 4_000;
/// A sample to the next, on the 1 ns clock.
pub const SAMPLE_PERIOD: Ticks = Ticks(100_000);
/// The samples a derived run being computed holds when the sample is made: a quarter of its input's.
pub const COMPUTED_SAMPLES: usize = 1_000;
/// The input's samples a rerun replaces in [Shown::Stale]: from 0.1 s to 0.2 s.
pub const RERUN: (usize, usize) = (1_000, 2_000);

/// The state the lane of a [StatusSample] is in.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Shown {
    /// A recording being written, reading nothing.
    Live,
    /// A run computed from the input, being written: a quarter of it so far.
    Computing,
    /// A run computed from the input, closed.
    Done,
    /// A run computed from the input, closed, a part of its input since replaced by a rerun.
    Stale,
    /// A closed recording kept in RAM only (CORE-188).
    Unsaved,
    /// A run computed from the input, closed; the host says its job failed.
    Failed,
}

/// A file project of the closed recording `rx.level` and a lane in the state [Shown] names.
pub struct StatusSample {
    /// The store, shared with what reads it.
    pub store: Arc<Store>,
    /// The closed recording's track: the input of the derived runs.
    pub input: TrackId,
    /// The lane's track.
    pub lane: TrackId,
    /// The lane's run.
    pub run: RunId,
    /// The lane's run while it is written: [Shown::Live] and [Shown::Computing].
    pub writing: Option<LiveSeries>,
    _dir: tempfile::TempDir,
}

impl StatusSample {
    /// The project with a lane in state `shown`, in a scratch folder of its own.
    ///
    /// # Errors
    ///
    /// The scratch folder or the store refused.
    pub fn new(shown: Shown) -> Result<Self, SampleError> {
        let dir = tempfile::tempdir().map_err(SampleError::Io)?;
        let store = Store::open(&dir.path().join("status.wwt"), StoreOptions::deterministic())?;
        let options = |nonce| RunOptions { nonce, ..RunOptions::deterministic() };
        let mut input = LiveSeries::begin(&store, (&record(), options(0)), "rx.level", Tick(0))?;
        input.push(INPUT_SAMPLES)?;
        let (input_run, input_track) = (input.run(), input.track);
        input.close()?;
        store.put(input_run, &[input_track], None, Aborted::Refuse)?;
        let derived = derived_record(input_run)?;
        let (r, storage) = match shown {
            Shown::Live => (record(), Storage::Saved),
            Shown::Unsaved => (record(), Storage::unsaved()),
            Shown::Computing | Shown::Done | Shown::Stale | Shown::Failed => (derived, Storage::Saved),
        };
        let mut lane = LiveSeries::begin(&store, (&r, RunOptions { storage, ..options(1) }), "rx.derived", Tick(0))?;
        let (run, track) = (lane.run(), lane.track);
        let writing = match shown {
            Shown::Live | Shown::Computing => {
                lane.push(COMPUTED_SAMPLES)?;
                lane.cover_to(Tick(sample_tick(COMPUTED_SAMPLES - 1)));
                Some(lane)
            }
            Shown::Done | Shown::Stale | Shown::Unsaved | Shown::Failed => {
                lane.push(INPUT_SAMPLES)?;
                lane.close()?;
                None
            }
        };
        store.put(run, &[track], None, Aborted::Refuse)?;
        if shown == Shown::Stale {
            let (from, to) = RERUN;
            let mut rerun = LiveSeries::begin(&store, (&record(), options(2)), "rx.level", Tick(sample_tick(from)))?;
            rerun.push(to - from)?;
            let rerun_run = rerun.run();
            rerun.close()?;
            let span = TickSpan::new(Tick(sample_tick(from)), Tick(sample_tick(to))).ok_or(SampleError::Empty)?;
            store.put(rerun_run, &[input_track], Some(ClockSpan { clock: HOST, span }), Aborted::Refuse)?;
        }
        Ok(Self {
            store: Arc::new(store),
            input: input_track,
            lane: track,
            run,
            writing,
            _dir: dir,
        })
    }
}

/// The input's samples a [GrowingGrid] computes at each [GrowingGrid::grow]: a quarter of them.
pub const GROW_SAMPLES: u64 = 1_000;

/// A spectrogram of the closed recording `rx.level`, computed into its store a batch at a time (CORE-178).
///
/// It is shown over its track: a heat-map lane of it fills in with each batch, before a chunk holds it.
pub struct GrowingGrid {
    /// The store, shared with what reads it.
    pub store: Arc<Store>,
    /// The recording the spectrogram reads.
    pub input: TrackId,
    /// The spectrogram's track.
    pub track: TrackId,
    producer: Producer,
    held: HeldRun,
    _dir: tempfile::TempDir,
}

impl GrowingGrid {
    /// The recording and its spectrogram's first batch, not sealed, in a scratch folder of its own.
    ///
    /// # Errors
    ///
    /// The scratch folder, the store or the producer refused.
    pub fn new() -> Result<Self, SampleError> {
        let dir = tempfile::tempdir().map_err(SampleError::Io)?;
        let store = Arc::new(Store::open(&dir.path().join("grid.wwt"), StoreOptions::deterministic())?);
        let mut input = LiveSeries::begin(&store, (&record(), RunOptions::deterministic()), "rx.level", Tick(0))?;
        input.push(INPUT_SAMPLES)?;
        let (input_run, input_track) = (input.run(), input.track);
        input.close()?;
        store.put(input_run, &[input_track], None, Aborted::Refuse)?;
        let held = store.read_run(input_run)?;
        let options = RunOptions { nonce: 1, ..RunOptions::deterministic() };
        let mut producer = Producer::begin_on(
            &store,
            input_run,
            held.chain_of(input_track),
            input_track,
            Settings::stft(64, 32),
            options,
            Threads::caller(),
        )?;
        producer.catch_up_by(held.chain_of(input_track), GROW_SAMPLES)?;
        let track = producer.track();
        store.set_current(producer.run().id())?;
        Ok(Self { store, input: input_track, track, producer, held, _dir: dir })
    }

    /// The project file, for a reader in another process ([Store::open_read]).
    pub fn path(&self) -> std::path::PathBuf {
        self._dir.path().join("grid.wwt")
    }

    /// Seals the batches computed: a reader of the file sees them.
    ///
    /// # Errors
    ///
    /// The producer refused.
    pub fn seal(&mut self) -> Result<(), SampleError> {
        Ok(self.producer.seal()?)
    }

    /// Computes [GROW_SAMPLES] more of the input, sealing nothing; whether any of the input is left.
    ///
    /// # Errors
    ///
    /// The producer refused.
    pub fn grow(&mut self) -> Result<bool, SampleError> {
        let p = self.producer.catch_up_by(self.held.chain_of(self.input), GROW_SAMPLES)?;
        Ok(p.read < p.sealed)
    }
}

/// The tick of sample `i` of a track from tick 0.
fn sample_tick(i: usize) -> i64 {
    i64::try_from(i).expect("a sample of the sample's own few").saturating_mul(SAMPLE_PERIOD.0)
}

/// The record of a run computed from all of `rx.level` of run `input`.
fn derived_record(input: RunId) -> Result<RunRecordOwned, SampleError> {
    let period = Ratio64::new(SAMPLE_PERIOD.0.unsigned_abs(), 1).ok_or(SampleError::Empty)?;
    // the identity is the key and dimensions alone: any clock number gives it
    let d = crate::series::def("rx.level", 1, (1, Element::I16), period, Magnitude::pow10(-3))?;
    let dims = d.dimensions.iter().map(|x| (x.name.clone(), x.value.clone()));
    let identity = TrackIdentityOwned::new(d.key.0, dims).ok_or(SampleError::Empty)?;
    let mut r = record();
    r.producer.git_sha = "derived".to_owned();
    r.inputs.push(InputReadOwned {
        run: input,
        tracks: vec![TrackReadOwned { identity, range: None }],
        last_close: None,
    });
    Ok(r)
}
