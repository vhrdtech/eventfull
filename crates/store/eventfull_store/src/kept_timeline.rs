//! What a store keeps of its timeline between two questions (CORE-215): every track's layers, and the tracks built of
//! runs nobody writes. Both hold until the project's version, a memory-only track or an unsaved run's project changes.
//!
//! A track with a run still being written is built for each timeline: it grows with no entry of the project. The kept
//! readers' set ([Readers](crate::parts::Readers)) holds what is kept, so a run let go there is let go here.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use eventfull_core::{Layer, RunId, TrackId};

use crate::marks::Marks;
use crate::store::Inner;
use crate::sync::Mutex;
use crate::timeline::TimelineTrack;
use crate::{Apart, LaneTrack};

/// Most sets of kept-apart projects whose layers are kept: one per view, the least recently used goes first.
const APARTS_MAX: usize = 4;

/// Most runs the kept tracks of one timeline read in sum: past them a track is built for each timeline.
const TRACK_RUNS_MAX: usize = 8192;

/// Every lane's layers, oldest first.
pub(crate) type LaneLayers = BTreeMap<LaneTrack, Vec<Layer>>;

/// What the layers of one project rest on: its version, and the runs of each memory-only track, which no entry names.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ProjectStamp {
    pub version: u64,
    pub memory: BTreeMap<TrackId, BTreeSet<RunId>>,
}

/// What a store's layers rest on: its project, then its unsaved runs' projects in the order they were begun.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct LayersStamp {
    pub project: ProjectStamp,
    pub unsaved: Vec<(RunId, ProjectStamp)>,
    /// What the names of the runs' clocks rest on: a run being written may define a clock with no entry. Not the names,
    /// which read every run
    pub names: crate::clock_names::NamesOf,
    /// How often a run opened short was found changed ([crate::short]): its tracks are built again
    pub renewed: u64,
}

/// The tracks built of one state of the project.
#[derive(Debug)]
pub(crate) struct KeptTracks(Mutex<Built>);

#[derive(Debug, Default)]
struct Built {
    tracks: BTreeMap<LaneTrack, Arc<TimelineTrack>>,
    /// Runs the tracks read, in sum
    runs: usize,
}

impl KeptTracks {
    fn new(marks: Marks) -> Self {
        Self(Mutex::new(marks.lock("timeline.kept"), Built::default()))
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, Built> {
        self.0.held("no panic holds the kept tracks")
    }

    /// Part `lane` of a track as built before, when it is kept.
    pub(crate) fn get(&self, lane: LaneTrack) -> Option<Arc<TimelineTrack>> {
        self.lock().tracks.get(&lane).cloned()
    }

    /// Keep `track` as part `lane`, while the kept tracks read at most [TRACK_RUNS_MAX] runs.
    pub(crate) fn put(&self, lane: LaneTrack, track: &Arc<TimelineTrack>) {
        let of_track = track.reads().count();
        let mut built = self.lock();
        let runs = built.runs + of_track;
        if runs <= TRACK_RUNS_MAX && built.tracks.insert(lane, Arc::clone(track)).is_none() {
            built.runs = runs;
        }
    }

    /// Let the tracks reading run `id` go.
    fn let_go(&self, id: RunId) {
        let mut built = self.lock();
        built.tracks.retain(|_, t| !t.reads().any(|r| r == id));
        built.runs = built.tracks.values().map(|t| t.reads().count()).sum();
    }
}

/// The layers of one state of the project for one set of kept-apart projects, and the tracks built of them.
#[derive(Debug, Clone)]
struct Kept {
    apart: Apart,
    stamp: LayersStamp,
    layers: Arc<LaneLayers>,
    tracks: Arc<KeptTracks>,
}

/// The layers and tracks a store keeps, the most recently used last.
#[derive(Debug, Default)]
pub(crate) struct KeptTimelines {
    kept: Vec<Kept>,
    /// How often layers were made: what the tests count
    #[cfg(test)]
    pub made: u64,
}

impl KeptTimelines {
    /// The layers and tracks kept for `apart` as of `stamp`.
    fn get(&mut self, apart: &Apart, stamp: &LayersStamp) -> Option<(Arc<LaneLayers>, Arc<KeptTracks>)> {
        let at = self.kept.iter().position(|k| k.apart == *apart && k.stamp == *stamp)?;
        let kept = self.kept.remove(at);
        let found = (Arc::clone(&kept.layers), Arc::clone(&kept.tracks));
        self.kept.push(kept);
        Some(found)
    }

    /// Keep `layers`, taken for `apart` after `stamp`; those of another state go.
    fn put(&mut self, apart: &Apart, (stamp, marks): (LayersStamp, Marks), mut layers: LaneLayers) -> (Arc<LaneLayers>, Arc<KeptTracks>) {
        #[cfg(test)]
        {
            self.made += 1;
        }
        self.kept.retain(|k| k.apart != *apart && k.stamp == stamp);
        // most tracks have one layer, and a list grown by one has room for four
        layers.values_mut().for_each(Vec::shrink_to_fit);
        if self.kept.len() >= APARTS_MAX {
            self.kept.remove(0);
        }
        let (layers, tracks) = (Arc::new(layers), Arc::new(KeptTracks::new(marks)));
        self.kept.push(Kept {
            apart: apart.clone(),
            stamp,
            layers: Arc::clone(&layers),
            tracks: Arc::clone(&tracks),
        });
        (layers, tracks)
    }

    /// Let the tracks reading run `id` go.
    pub(crate) fn let_go(&mut self, id: RunId) {
        for k in &self.kept {
            k.tracks.let_go(id);
        }
    }

    /// Let everything go.
    pub(crate) fn clear(&mut self) {
        self.kept.clear();
    }
}

impl Inner {
    /// Every lane's layers as of now ([Inner::layers_apart]), and the tracks built of them so far.
    pub(crate) fn kept_layers(&self, apart: &Apart) -> (Arc<LaneLayers>, Arc<KeptTracks>) {
        // taken before the layers: a change between the two makes the next question take them anew
        let stamp = self.layers_stamp();
        if let Some(kept) = self.lock_readers().timelines.get(apart, &stamp) {
            return kept;
        }
        let layers = self.make_layers_apart(apart);
        self.lock_readers().timelines.put(apart, (stamp, self.marks()), layers)
    }
}
