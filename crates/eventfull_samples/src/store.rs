//! A store in a scratch folder holding sample runs, for what reads a whole store: the timeline widget, its tests.
//!
//! [SampleStore::new] writes one closed run, made current: bursty CAN frames, sparse errors with flags, and a phase
//! current as a series; [SampleStore::with_more_series] adds two series to draw over the phase (TRK-18). [SampleStore::live] starts a second run whose one events track grows while it is written.

use std::sync::Arc;

use eventfull_core::{RunId, TrackId};
use eventfull_store::describe::track_def_id;
use eventfull_store::{CloseAs, EventsWriter, SeriesChain, Store, StoreOptions, StoreRoots, StoreWriter};
use eventfull_time::Tick;
use exact_units::{Magnitude, Ratio64};
use ww_tape::Element;

use crate::{SampleError, def, ns_clock, record};

/// Frames on the CAN track of [SampleStore::new].
pub const FRAMES: usize = 20_000;
/// Samples of the phase track, at 10 kHz: two seconds.
pub const PHASE_SAMPLES: usize = 20_000;
/// One error every this many frames.
const ERROR_EVERY: usize = 97;
/// The ApiHash the errors track's item type names; no bundle with it is in the store.
const ERROR_BUNDLE: [u8; 8] = *b"samples1";

/// The item type of the errors track of [SampleStore::new], for a test to register a decoder under.
pub fn error_type() -> ww_tape::TypeRefOwned {
    ww_tape::TypeRefOwned {
        bundle: ERROR_BUNDLE.to_vec(),
        krate: ww_version::FullVersionOwned::new("samples".into(), ww_version::VersionOwned::new(1, 0, 0)),
        path: "can::Error".to_owned(),
    }
}

/// A store in a scratch folder, deleted with it.
pub struct SampleStore {
    /// The store, shared with what reads it.
    pub store: Arc<Store>,
    /// The closed run.
    pub run: RunId,
    /// Its tracks: CAN frames, errors, phase current.
    pub tracks: [TrackId; 3],
    /// The series [Self::with_more_series] adds: torque, of the phase's value type, and speed, of another.
    pub more: Vec<TrackId>,
    _dir: tempfile::TempDir,
}

/// A run being written, its one events track growing.
pub struct LiveSample {
    events: EventsWriter,
    writer: StoreWriter,
    /// Its events track.
    pub track: TrackId,
    next: i64,
}

impl SampleStore {
    /// The store with its closed run made current, written from `seed`.
    ///
    /// # Errors
    ///
    /// The scratch folder or the store refused.
    pub fn new(seed: u64) -> Result<Self, SampleError> {
        Self::build(seed, false)
    }

    /// [Self::new] with two more series in the run: `motor.torque`, i16 samples as the phase's, and `motor.speed`, i32.
    ///
    /// # Errors
    ///
    /// The scratch folder or the store refused.
    pub fn with_more_series(seed: u64) -> Result<Self, SampleError> {
        Self::build(seed, true)
    }

    fn build(seed: u64, more: bool) -> Result<Self, SampleError> {
        let dir = tempfile::tempdir()?;
        let store = Store::open(StoreRoots::one(dir.path()), StoreOptions { session: Some(1), ..StoreOptions::deterministic() })?;
        let clock = ns_clock()?;
        let mut w = store.begin_run(&record(), eventfull_store::RunOptions::deterministic())?;
        let number = w.add_clock(&clock)?;
        let frames = numbered(def("can0.frames", number), 1);
        let mut errors = numbered(def("can0.errors", number), 2);
        if let ww_tape::ItemsOwned::WireWeaver { item, .. } = &mut errors.items {
            *item = Some(error_type());
        }
        let phase = numbered(
            crate::series::def(
                "motor.phase",
                number,
                (1, Element::I16),
                Ratio64::new(100_000, 1).ok_or(SampleError::Empty)?,
                Magnitude::pow10(-3),
            )?,
            3,
        );
        let mut h = w.add_events_track(&frames)?;
        let mut e = w.add_events_track(&errors)?;
        let load = eventfull_datagen::bursty(FRAMES, seed);
        for (i, s) in load.starts.iter().enumerate() {
            let at = Tick(*s);
            h.push(at, at, 0, &[(i % 251) as u8])?;
            if i % ERROR_EVERY == 0 {
                e.push(at, at, 1, b"crc")?;
            }
        }
        let mut s = w.add_series_track(&phase, Tick(0), None, SeriesChain::Own)?;
        let samples: Vec<i16> = (0..PHASE_SAMPLES).map(triangle).collect();
        s.push_samples(&samples)?;
        drop((h, e, s));
        let mut more_tracks = Vec::new();
        if more {
            let period = Ratio64::new(100_000, 1).ok_or(SampleError::Empty)?;
            let torque = numbered(crate::series::def("motor.torque", number, (1, Element::I16), period, Magnitude::pow10(-3))?, 4);
            let speed = numbered(crate::series::def("motor.speed", number, (1, Element::I32), period, Magnitude::pow10(-3))?, 5);
            let mut t = w.add_series_track(&torque, Tick(0), None, SeriesChain::Own)?;
            let half: Vec<i16> = (0..PHASE_SAMPLES).map(|i| triangle(i) / 2).collect();
            t.push_samples(&half)?;
            let mut v = w.add_series_track(&speed, Tick(0), None, SeriesChain::Own)?;
            let fast: Vec<i32> = (0..PHASE_SAMPLES).map(|i| i32::from(triangle(i)) * 50).collect();
            v.push_samples(&fast)?;
            drop((t, v));
            more_tracks = vec![track_def_id(&torque), track_def_id(&speed)];
        }
        let run = w.id();
        w.close(CloseAs::Closed)?;
        store.set_current(run)?;
        let tracks = [track_def_id(&frames), track_def_id(&errors), track_def_id(&phase)];
        Ok(Self {
            store: Arc::new(store),
            run,
            tracks,
            more: more_tracks,
            _dir: dir,
        })
    }

    /// Starts a run of one events track `label` and pushes nothing yet.
    ///
    /// # Errors
    ///
    /// The store refused.
    pub fn live(&self, label: &str) -> Result<LiveSample, SampleError> {
        let clock = ns_clock()?;
        let mut r = record();
        r.producer.git_sha = label.to_owned();
        let mut writer = self.store.begin_run(&r, eventfull_store::RunOptions::deterministic())?;
        let number = writer.add_clock(&clock)?;
        let d = def(label, number);
        let events = writer.add_events_track(&d)?;
        Ok(LiveSample { events, writer, track: track_def_id(&d), next: 0 })
    }
}

impl LiveSample {
    /// Pushes `n` items 1 ms apart after the last one.
    ///
    /// # Errors
    ///
    /// The store refused.
    pub fn push(&mut self, n: usize) -> Result<(), SampleError> {
        for _ in 0..n {
            let at = Tick(self.next);
            self.events.push(at, at, 0, b"live")?;
            self.next += 1_000_000;
        }
        Ok(())
    }

    /// Closes the run.
    ///
    /// # Errors
    ///
    /// The store refused.
    pub fn close(self) -> Result<(), SampleError> {
        let Self { events, mut writer, .. } = self;
        drop(events);
        writer.close(CloseAs::Closed)?;
        Ok(())
    }
}

/// `def` as track number `n`.
fn numbered(mut def: ww_tape::TrackDefOwned, n: u32) -> ww_tape::TrackDefOwned {
    def.number = ww_tape::TrackNum::new(n);
    if let ww_tape::ItemsOwned::WireWeaver { path, .. } = &mut def.items {
        *path = vec![shrink_wrap::prelude::UNib32(n)];
    }
    def
}

/// A 50 Hz triangle of amplitude 1000 at sample `i` of 10 kHz.
fn triangle(i: usize) -> i16 {
    const PERIOD: usize = 200;
    let phase = i % PERIOD;
    let v = if phase < PERIOD / 2 { phase } else { PERIOD - phase };
    i16::try_from(v * 20).expect("at most 2000") - 1000
}
