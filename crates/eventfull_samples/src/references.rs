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

/// Project `path` of closed runs numbered `nonces`, each of the one track `write` writes into it with the clock it
/// numbers, put over every tick in turn; the project's id and its runs.
fn runs_project<const N: usize>(
    path: &Path,
    nonces: [u64; N],
    mut write: impl FnMut(&mut eventfull_store::StoreWriter, u32, u64) -> Result<TrackId, SampleError>,
) -> Result<(ProjectId, [RunId; N]), SampleError> {
    let store = Store::open(path, own_id())?;
    let mut runs = [RunId { record: [0; 16], nonce: 0 }; N];
    for (slot, nonce) in runs.iter_mut().zip(nonces) {
        let mut w = store.begin_run(&record(), run_options(nonce))?;
        let number = w.add_clock(&ns_clock()?)?;
        let track = write(&mut w, number, nonce)?;
        *slot = w.id();
        w.close(CloseAs::Closed)?;
        store.put(*slot, &[track], None, Aborted::Refuse)?;
    }
    let id = store.project().id();
    store.close()?;
    Ok((id, runs))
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
        let (rig, [rig_run]) = runs_project(&folder.join(RIG_FILE), [1], |w, number, _| {
            let period = Ratio64::new(100_000, 1).ok_or(SampleError::Empty)?;
            let d = numbered(crate::series::def("motor.phase", number, (1, Element::I16), period, Magnitude::pow10(-3))?, 3);
            let mut s = w.add_series_track(&d, Tick(0), None, SeriesChain::Own)?;
            let samples: Vec<i16> = (0..crate::store::PHASE_SAMPLES).map(|i| triangle(i).saturating_add(RIG_OFFSET)).collect();
            s.push_samples(&samples)?;
            Ok(track_def_id(&d))
        })?;
        let (lost, [lost_run]) = runs_project(&folder.join(LOST_FILE), [2], |w, number, _| {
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

/// The file of [AttachedPair::a], two passes of the CAN frames.
pub const PASS_A_FILE: &str = "pass-a.wwt";
/// The file of [AttachedPair::b], one pass of the CAN frames.
pub const PASS_B_FILE: &str = "pass-b.wwt";
/// The file of the project that attaches both, the one opened.
pub const COMPARE_FILE: &str = "compare.wwt";
/// CAN frames each pass of [AttachedPair] writes.
pub const PASS_FRAMES: [u16; 3] = [30, 20, 25];

/// A project that attaches two projects holding the same track (TRK-21): a comparison of two passes. In one scratch
/// folder, deleted with it.
pub struct AttachedPair {
    /// The project of [COMPARE_FILE], open, shared with what reads it.
    pub store: Arc<Store>,
    /// The CAN frames track both attached projects hold.
    pub frames: TrackId,
    /// The open project's own.
    pub host: ProjectId,
    /// The project of [PASS_A_FILE]: two runs of the frames, the second, put last, hiding the first.
    pub a: ProjectId,
    /// [Self::a]'s runs, in order.
    pub a_runs: [RunId; 2],
    /// The project of [PASS_B_FILE]: one run of the frames, attached after [Self::a]; its id always sorts after
    /// [Self::a]'s, so a view keeping both apart lists a's lane first every run.
    pub b: ProjectId,
    /// [Self::b]'s run.
    pub b_run: RunId,
    _dir: tempfile::TempDir,
}

impl AttachedPair {
    /// Writes both passes and attaches them, [PASS_A_FILE] first: run `k` of the three holds [PASS_FRAMES]`[k]` CAN
    /// frames 10 ms apart, from `k` ms on.
    ///
    /// # Errors
    ///
    /// The scratch folder or a store refused.
    pub fn new() -> Result<Self, SampleError> {
        let dir = tempfile::tempdir()?;
        let folder = dir.path();
        let mut frames = None;
        let mut pass = |w: &mut eventfull_store::StoreWriter, number: u32, nonce: u64| {
            let d = numbered(def("can0.frames", number), 1);
            let mut e = w.add_events_track(&d)?;
            let count = PASS_FRAMES.get(nonce as usize).copied().ok_or(SampleError::Empty)?;
            for k in 0..i64::from(count) {
                let at = Tick(k * 10_000_000 + nonce.cast_signed() * 1_000_000);
                e.push(at, at, 0, b"pass")?;
            }
            frames = Some(track_def_id(&d));
            Ok(track_def_id(&d))
        };
        let (a, a_runs) = runs_project(&folder.join(PASS_A_FILE), [0, 1], &mut pass)?;
        // Each project's id is random (own_id()), so its lane sorts ahead of or behind the other's by chance; a
        // fixed snapshot of the gallery's project colours page needs one order every run, so b is remade until it
        // sorts after a (TRK-21).
        let pass_b_path = folder.join(PASS_B_FILE);
        let (b, [b_run]) = loop {
            let (id, runs) = runs_project(&pass_b_path, [2], &mut pass)?;
            if id > a {
                break (id, runs);
            }
            std::fs::remove_file(&pass_b_path)?;
        };
        let frames = frames.ok_or(SampleError::Empty)?;
        let store = Store::open(&folder.join(COMPARE_FILE), own_id())?;
        store.attach(&folder.join(PASS_A_FILE))?;
        store.attach(&folder.join(PASS_B_FILE))?;
        let host = store.project().id();
        Ok(Self {
            store: Arc::new(store),
            frames,
            host,
            a,
            a_runs,
            b,
            b_run,
            _dir: dir,
        })
    }
}
