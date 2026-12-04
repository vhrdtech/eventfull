//! A store of runs of a robot driving figure-eights, for the XY view (TL-150).
//!
//! Its pose is three f32 series at 1 kHz: `pose.x` and `pose.y` in metres and `pose.heading` in radians. Each run drives
//! one variant of `eventfull_datagen::pose`, the last made current; the XY view draws the current run's path and the
//! others as ghosts.

use std::sync::Arc;

use eventfull_core::{RunId, TrackId};
use eventfull_datagen::pose::{POSE_RATE_HZ, figure_eight};
use eventfull_store::describe::track_def_id;
use eventfull_store::{CloseAs, SeriesChain, Store, StoreOptions};
use eventfull_time::Tick;
use exact_units::{Magnitude, Ratio64};
use ww_tape::Element;

use crate::{SampleError, ns_clock, record};

/// The labels of the pose's tracks: x, y and heading.
pub const POSE_LABELS: [&str; 3] = ["pose.x", "pose.y", "pose.heading"];
/// Samples written per push.
const BLOCK_SAMPLES: usize = 4096;

/// A store in a scratch folder holding runs of the pose, deleted with it.
pub struct PoseStore {
    /// The store, shared with what reads it.
    pub store: Arc<Store>,
    /// The runs in the order written, variant 0 first; the last is current.
    pub runs: Vec<RunId>,
    /// The pose's tracks, as [POSE_LABELS] names them: the same in every run.
    pub tracks: [TrackId; 3],
    _dir: tempfile::TempDir,
}

impl PoseStore {
    /// `runs` closed runs of `samples` poses each from tick 0 of the 1 ns clock, run `i` driving variant `i`; the last
    /// made current.
    ///
    /// # Errors
    ///
    /// The scratch folder or the store refused, or `runs` is 0.
    pub fn new(runs: u32, samples: usize) -> Result<Self, SampleError> {
        let dir = tempfile::tempdir()?;
        let store = Store::open(&dir.path().join(crate::cache::PROJECT_FILE), StoreOptions::deterministic())?;
        let clock = ns_clock()?;
        let (n, d) = clock.ticks_per_second().parts();
        let period = d
            .checked_mul(u64::from(POSE_RATE_HZ))
            .and_then(|den| Ratio64::new(n, den))
            .ok_or(SampleError::Empty)?;
        let mut ids = Vec::new();
        let mut tracks = None;
        for variant in 0..runs {
            let mut r = record();
            r.producer.git_sha = format!("pose-{variant}");
            let mut w = store.begin_run(&r, eventfull_store::RunOptions::deterministic())?;
            let number = w.add_clock(&clock)?;
            let mut defs = Vec::new();
            for (k, label) in POSE_LABELS.iter().enumerate() {
                let mut def = crate::series::def(label, number, (1, Element::F32), period, Magnitude::ONE)?;
                def.number = ww_tape::TrackNum::new(k as u32 + 1);
                defs.push(def);
            }
            let mut writers = Vec::new();
            for def in &defs {
                writers.push(w.add_series_track(def, Tick(0), None, SeriesChain::Own)?);
            }
            let mut block: [Vec<f32>; 3] = Default::default();
            for from in (0..samples).step_by(BLOCK_SAMPLES) {
                block.iter_mut().for_each(Vec::clear);
                for k in from..(from + BLOCK_SAMPLES).min(samples) {
                    let p = figure_eight(variant, k as u64);
                    for (b, v) in block.iter_mut().zip([p.x_m, p.y_m, p.heading_rad]) {
                        b.push(v as f32);
                    }
                }
                for (s, b) in writers.iter_mut().zip(&block) {
                    s.push_samples(b)?;
                }
            }
            drop(writers);
            let run = w.id();
            w.close(CloseAs::Closed)?;
            ids.push(run);
            tracks.get_or_insert_with(|| defs.iter().map(track_def_id).collect::<Vec<_>>());
        }
        let last = *ids.last().ok_or(SampleError::Empty)?;
        store.set_current(last)?;
        let tracks: [TrackId; 3] = tracks.and_then(|t| t.try_into().ok()).ok_or(SampleError::Empty)?;
        Ok(Self { store: Arc::new(store), runs: ids, tracks, _dir: dir })
    }

    /// The current run: the last written.
    ///
    /// # Panics
    ///
    /// Never: a pose store holds a run.
    pub fn current(&self) -> RunId {
        *self.runs.last().expect("a pose store holds a run")
    }
}
