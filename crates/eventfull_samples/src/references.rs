//! A project that shows runs of other projects (CORE-160), for a lane head's source badge and its layers (TL-204).
//!
//! It references the sample's run whole, puts a run of another project over a span and one of a project gone
//! missing, and puts a rerun of its own that hides a referenced layer.

use std::path::Path;
use std::sync::Arc;

use eventfull_core::{ClockSpan, ProjectId, RunId, TrackId};
use eventfull_store::describe::track_def_id;
use eventfull_store::{Aborted, CloseAs, MissingReferences, ProjectOptions, RunOptions, SeriesChain, Store, StoreOptions};
use eventfull_time::{Tick, TickSpan};
use exact_units::{Magnitude, Ratio64};
use ww_tape::Element;

use crate::store::{Extras, SampleStore, numbered, triangle};
use crate::{SampleError, def, ns_clock, record};

/// The file of the project the sample run lies in, referenced whole.
pub const BENCH_FILE: &str = "run.wwt";
/// The file of the project whose phase run is put over [RIG_SPAN].
pub const RIG_FILE: &str = "rig-a.wwt";
/// The file of the project whose errors run is put over [LOST_SPAN], removed before the open: it is missing.
pub const LOST_FILE: &str = "rig-b.wwt";
/// The file of the project that references them, the one opened.
pub const TOP_FILE: &str = "top.wwt";
/// The host ticks the rig's phase run is put over.
pub const RIG_SPAN: (Tick, Tick) = (Tick(500_000_000), Tick(1_000_000_000));
/// The host ticks the lost project's errors run is put over.
pub const LOST_SPAN: (Tick, Tick) = (Tick(1_200_000_000), Tick(1_600_000_000));
/// The rig's phase samples: the sample's phase plus this.
pub const RIG_OFFSET: i16 = 3000;

/// The projects of [SampleStore::with_references], by role.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Referenced {
    /// The open project's own.
    pub top: ProjectId,
    /// The project of the sample run, referenced whole.
    pub bench: ProjectId,
    /// The project of the phase run put over [RIG_SPAN].
    pub rig: ProjectId,
    /// The project of the errors run put over [LOST_SPAN], missing.
    pub lost: ProjectId,
    /// The top's own run of the CAN frames, put over every tick: it hides the bench's.
    pub own_frames: RunId,
}

/// Options that give a project an id of its own: every other call deterministic.
fn own_id() -> StoreOptions {
    StoreOptions::new(ProjectOptions { deterministic: false, ..ProjectOptions::deterministic() })
}

/// The run options of a sample run numbered `nonce`: deterministic, a run id of its own.
fn run_options(nonce: u64) -> RunOptions {
    RunOptions { nonce, ..RunOptions::deterministic() }
}

/// A closed run of one track `def` written by `write` in project `path`, put over every tick; the project's id and the
/// run.
fn one_run_project(
    path: &Path,
    nonce: u64,
    write: impl FnOnce(&mut eventfull_store::StoreWriter, u32) -> Result<TrackId, SampleError>,
) -> Result<(ProjectId, RunId), SampleError> {
    let store = Store::open(path, own_id())?;
    let mut w = store.begin_run(&record(), run_options(nonce))?;
    let number = w.add_clock(&ns_clock()?)?;
    let track = write(&mut w, number)?;
    let run = w.id();
    w.close(CloseAs::Closed)?;
    store.put(run, &[track], None, Aborted::Refuse)?;
    let id = store.project().id();
    store.close()?;
    Ok((id, run))
}

/// A span of host ticks.
fn host_span((start, end): (Tick, Tick)) -> Result<ClockSpan, SampleError> {
    let span = TickSpan::new(start, end).ok_or(SampleError::Empty)?;
    Ok(ClockSpan { clock: crate::HOST, span })
}

impl SampleStore {
    /// A project that shows the sample run of [Self::new] and runs of other projects (CORE-160), opened with its
    /// missing reference listed ([MissingReferences::Listed]); its projects by role. In one scratch folder:
    ///
    /// - [BENCH_FILE]: the sample run, referenced whole.
    /// - [RIG_FILE]: a phase run, the sample's plus [RIG_OFFSET], put over [RIG_SPAN].
    /// - [LOST_FILE]: an errors run put over [LOST_SPAN], then removed: its layer is missing.
    /// - [TOP_FILE], the store: those references and puts, and a rerun of the CAN frames of its own put over every
    ///   tick, which hides the bench's.
    ///
    /// # Errors
    ///
    /// The scratch folder or a store refused.
    pub fn with_references(seed: u64) -> Result<(Self, Referenced), SampleError> {
        let base = Self::build(seed, Extras::default(), None)?;
        let Self { store, run, tracks, _dir: dir, .. } = base;
        let bench = store.project().id();
        // the sample's store is held by nothing else
        if let Ok(s) = Arc::try_unwrap(store) {
            s.close()?;
        }
        let [frames, errors, phase] = tracks;
        let folder = dir.path();
        let (rig, rig_run) = one_run_project(&folder.join(RIG_FILE), 1, |w, number| {
            let period = Ratio64::new(100_000, 1).ok_or(SampleError::Empty)?;
            let d = numbered(crate::series::def("motor.phase", number, (1, Element::I16), period, Magnitude::pow10(-3))?, 3);
            let mut s = w.add_series_track(&d, Tick(0), None, SeriesChain::Own)?;
            let samples: Vec<i16> = (0..crate::store::PHASE_SAMPLES).map(|i| triangle(i).saturating_add(RIG_OFFSET)).collect();
            s.push_samples(&samples)?;
            Ok(track_def_id(&d))
        })?;
        let (lost, lost_run) = one_run_project(&folder.join(LOST_FILE), 2, |w, number| {
            let d = numbered(def("can0.errors", number), 2);
            let mut e = w.add_events_track(&d)?;
            for k in 0..40 {
                let at = Tick(LOST_SPAN.0.0 + k * 10_000_000);
                e.push(at, at, 1, b"lost")?;
            }
            Ok(track_def_id(&d))
        })?;
        let top = Store::open(&folder.join(TOP_FILE), own_id())?;
        top.refer(bench, BENCH_FILE, true)?;
        top.refer(rig, RIG_FILE, false)?;
        top.refer(lost, LOST_FILE, false)?;
        top.put_from(rig, rig_run, &[phase], Some(host_span(RIG_SPAN)?), Aborted::Refuse)?;
        top.put_from(lost, lost_run, &[errors], Some(host_span(LOST_SPAN)?), Aborted::Refuse)?;
        let mut w = top.begin_run(&record(), run_options(3))?;
        let number = w.add_clock(&ns_clock()?)?;
        let d = numbered(def("can0.frames", number), 1);
        let mut h = w.add_events_track(&d)?;
        for k in 0..200 {
            let at = Tick(k * 10_000_000);
            h.push(at, at, 0, b"own")?;
        }
        drop(h);
        let own_frames = w.id();
        w.close(CloseAs::Closed)?;
        top.put(own_frames, &[frames], None, Aborted::Refuse)?;
        let top_id = top.project().id();
        top.close()?;
        std::fs::remove_file(folder.join(LOST_FILE))?;
        let files = folder.join(LOST_FILE.replace(".wwt", ".files"));
        if files.exists() {
            std::fs::remove_dir_all(files)?;
        }
        let listed = StoreOptions { missing_references: MissingReferences::Listed, ..own_id() };
        let store = Store::open(&folder.join(TOP_FILE), listed)?;
        let sample = Self {
            store: Arc::new(store),
            run,
            tracks,
            more: Vec::new(),
            device: None,
            media: None,
            edit: None,
            callsites: None,
            hosts: None,
            _dir: dir,
        };
        Ok((sample, Referenced { top: top_id, bench, rig, lost, own_frames }))
    }
}
