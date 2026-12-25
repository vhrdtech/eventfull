//! A store of runs of a robot driving figure-eights, for the XY view (TL-150).
//!
//! Its pose is three f32 series at 1 kHz: `pose.x` and `pose.y` in metres and `pose.heading` in radians. Each run drives
//! one variant of `eventfull_datagen::pose`, the last made current; the XY view draws the current run's path and the
//! others as ghosts.

use std::sync::Arc;

use eventfull_core::{RunId, TrackId};
use eventfull_datagen::pose::{POSE_RATE_HZ, Pose, figure_eight};
use eventfull_store::describe::track_def_id;
use eventfull_store::{CloseAs, SeriesChain, SeriesWriter, Store, StoreOptions, StoreWriter};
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
        let mut ids = Vec::new();
        let mut tracks = None;
        for variant in 0..runs {
            let mut run = PoseRun::begin(&store, variant)?;
            for to in (BLOCK_SAMPLES..samples).step_by(BLOCK_SAMPLES).chain([samples]) {
                run.push(to)?;
            }
            tracks.get_or_insert(run.tracks);
            ids.push(run.close()?);
        }
        let last = *ids.last().ok_or(SampleError::Empty)?;
        store.set_current(last)?;
        let tracks = tracks.ok_or(SampleError::Empty)?;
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

/// One series of the pose, as [POSE_LABELS] names them.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PoseSeries {
    /// `pose.x`, metres.
    X,
    /// `pose.y`, metres.
    Y,
    /// `pose.heading`, radians.
    Heading,
}

impl PoseSeries {
    /// Every series, in the order of [POSE_LABELS].
    pub const ALL: [Self; 3] = [Self::X, Self::Y, Self::Heading];

    /// Its value in pose `p`.
    pub fn of(self, p: &Pose) -> f64 {
        match self {
            Self::X => p.x_m,
            Self::Y => p.y_m,
            Self::Heading => p.heading_rad,
        }
    }
}

/// A run of the pose being written, its three series open: a path that grows while a view shows it.
pub struct PoseRun {
    writer: StoreWriter,
    /// The series of x, y and heading, as [POSE_LABELS] names them; none once closed.
    series: Vec<SeriesWriter>,
    /// The poses each series holds.
    written: [usize; 3],
    variant: u32,
    /// The pose's tracks, as [POSE_LABELS] names them.
    pub tracks: [TrackId; 3],
}

impl PoseRun {
    /// A run of `store` driving variant `variant` of the figure-eight from tick 0 of the 1 ns clock, no pose written yet.
    ///
    /// # Errors
    ///
    /// The store refused the run or a track.
    pub fn begin(store: &Store, variant: u32) -> Result<Self, SampleError> {
        let clock = ns_clock()?;
        let (n, d) = clock.ticks_per_second().ok_or(SampleError::Empty)?.parts();
        let period = d
            .checked_mul(u64::from(POSE_RATE_HZ))
            .and_then(|den| Ratio64::new(n, den))
            .ok_or(SampleError::Empty)?;
        let mut r = record();
        r.producer.git_sha = format!("pose-{variant}");
        let mut writer = store.begin_run(&r, eventfull_store::RunOptions::deterministic())?;
        let number = writer.add_clock(&clock)?;
        let mut defs = Vec::new();
        for (k, label) in POSE_LABELS.iter().enumerate() {
            let mut def = crate::series::def(label, number, (1, Element::F32), period, Magnitude::ONE)?;
            def.number = ww_tape::TrackNum::new(k as u32 + 1);
            defs.push(def);
        }
        let mut series = Vec::new();
        for def in &defs {
            series.push(writer.add_series_track(def, Tick(0), None, SeriesChain::Own)?);
        }
        let mut tracks = [TrackId(0); 3];
        for (t, def) in tracks.iter_mut().zip(&defs) {
            *t = track_def_id(def);
        }
        Ok(Self { writer, series, written: [0; 3], variant, tracks })
    }

    /// The run.
    pub fn id(&self) -> RunId {
        self.writer.id()
    }

    /// Writes every series on up to pose `to`, x first.
    ///
    /// # Errors
    ///
    /// The store refused the samples.
    pub fn push(&mut self, to: usize) -> Result<(), SampleError> {
        PoseSeries::ALL.into_iter().try_for_each(|s| self.push_one(s, to))
    }

    /// Writes series `series` on up to pose `to`: one series ahead of the others.
    ///
    /// # Errors
    ///
    /// The store refused the samples.
    pub fn push_one(&mut self, series: PoseSeries, to: usize) -> Result<(), SampleError> {
        let variant = self.variant;
        let all = self.series.iter_mut().zip(&mut self.written).zip(PoseSeries::ALL);
        for ((writer, written), which) in all.filter(|(_, which)| *which == series) {
            let block: Vec<f32> = (*written..to).map(|i| which.of(&figure_eight(variant, i as u64)) as f32).collect();
            writer.push_samples(&block)?;
            *written = to.max(*written);
        }
        Ok(())
    }

    /// Seals every series' open frames into the files.
    ///
    /// # Errors
    ///
    /// The store refused the seal.
    pub fn seal(&mut self) -> Result<(), SampleError> {
        self.series.iter_mut().try_for_each(SeriesWriter::seal)?;
        Ok(())
    }

    /// Closes the run; its id.
    ///
    /// # Errors
    ///
    /// The store refused the close.
    pub fn close(mut self) -> Result<RunId, SampleError> {
        self.series.clear();
        let id = self.writer.id();
        self.writer.close(CloseAs::Closed)?;
        Ok(id)
    }
}
