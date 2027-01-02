//! What a store keeps of its timeline between two questions (CORE-215): every track's layers, and the tracks built of
//! runs nobody writes. Both hold until the project's version, a memory-only track or an unsaved run's project changes.
//! Of the layers only those of the tracks that the changes touched are made again then, and a put on top of a track's
//! layers is added to them (CORE-289).
//!
//! A track with a run still being written is built for each timeline: it grows with no entry of the project. The kept
//! readers' set ([Readers](crate::parts::Readers)) holds what is kept, so a run let go there is let go here.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use eventfull_core::{Layer, ProjectModel, RunId, TouchedTracks, TrackId};

use crate::marks::Marks;
use crate::project::ProjectInner;
use crate::store::Inner;
use crate::sync::Mutex;
use crate::timeline::TimelineTrack;
use crate::{Apart, LaneTrack};

/// Most sets of kept-apart projects whose layers are kept: one per view, the least recently used goes first.
const APARTS_MAX: usize = 4;

/// Most runs the kept tracks of one timeline read in sum: past them a track is built for each timeline.
const TRACK_RUNS_MAX: usize = 8192;

/// Every lane's layers, oldest first; a lane that nothing touched is shared with the state before.
pub(crate) type LaneLayers = BTreeMap<LaneTrack, Arc<Vec<Layer>>>;

/// What the layers of one project rest on: its version, and the runs of each memory-only track, which no entry names.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ProjectStamp {
    pub version: u64,
    pub memory: BTreeMap<TrackId, BTreeSet<RunId>>,
}

/// The layers of one project as of `stamp`.
#[derive(Debug, Clone)]
pub(crate) struct ProjectLayers {
    pub stamp: ProjectStamp,
    /// [ProjectModel::puts_revision](eventfull_core::ProjectModel::puts_revision) as they were taken
    pub revision: u64,
    pub layers: Arc<LaneLayers>,
}

/// A store's layers by project, and those of all of them.
#[derive(Debug, Clone)]
struct AllLayers {
    project: ProjectLayers,
    /// By unsaved run, in the order they were begun
    unsaved: Vec<(RunId, ProjectLayers)>,
    /// The unsaved runs' over the project's; the project's own where no run is unsaved
    all: Arc<LaneLayers>,
}

/// The lanes whose layers a look changed, and how many layers it made.
#[derive(Debug, Default)]
pub(crate) struct Remade {
    pub lanes: BTreeSet<LaneTrack>,
    pub layers: u64,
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
    layers: AllLayers,
    tracks: Arc<KeptTracks>,
}

/// The layers and tracks a store keeps, the most recently used last.
#[derive(Debug, Default)]
pub(crate) struct KeptTimelines {
    kept: Vec<Kept>,
    /// How often layers were made: what the tests count
    #[cfg(test)]
    pub made: u64,
    /// How many layers were made in sum
    #[cfg(test)]
    pub layers_made: u64,
}

impl KeptTimelines {
    /// The layers and tracks kept for `apart` as of `stamp`.
    fn get(&mut self, apart: &Apart, stamp: &LayersStamp) -> Option<(Arc<LaneLayers>, Arc<KeptTracks>)> {
        let at = self.kept.iter().position(|k| k.apart == *apart && k.stamp == *stamp)?;
        let kept = self.kept.remove(at);
        let found = (Arc::clone(&kept.layers.all), Arc::clone(&kept.tracks));
        self.kept.push(kept);
        Some(found)
    }

    /// The layers kept for `apart`, of whatever state, to go on from: they are kept no more.
    fn take(&mut self, apart: &Apart) -> Option<AllLayers> {
        let at = self.kept.iter().position(|k| k.apart == *apart)?;
        Some(self.kept.remove(at).layers)
    }

    /// Keep `layers`, taken for `apart` after `stamp`; the tracks built of another state go.
    fn put(
        &mut self,
        apart: &Apart,
        (stamp, marks): (LayersStamp, Marks),
        layers: AllLayers,
        layers_made: u64,
    ) -> (Arc<LaneLayers>, Arc<KeptTracks>) {
        #[cfg(test)]
        {
            self.made += 1;
            self.layers_made += layers_made;
        }
        #[cfg(not(test))]
        let _ = layers_made;
        self.kept.retain(|k| k.apart != *apart);
        for k in self.kept.iter_mut().filter(|k| k.stamp != stamp) {
            k.tracks = Arc::new(KeptTracks::new(marks));
        }
        if self.kept.len() >= APARTS_MAX {
            self.kept.remove(0);
        }
        let (all, tracks) = (Arc::clone(&layers.all), Arc::new(KeptTracks::new(marks)));
        self.kept.push(Kept { apart: apart.clone(), stamp, layers, tracks: Arc::clone(&tracks) });
        (all, tracks)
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
        let kept = self.lock_readers().timelines.take(apart);
        let (layers, made) = self.layers_from(kept, apart, &stamp);
        self.lock_readers().timelines.put(apart, (stamp, self.marks()), layers, made)
    }

    /// The layers as of `stamp`, going on from those `kept`, and how many of them were made.
    fn layers_from(&self, kept: Option<AllLayers>, apart: &Apart, stamp: &LayersStamp) -> (AllLayers, u64) {
        let Some(mut kept) = kept else {
            return self.layers_anew(apart, stamp);
        };
        // the layers of all projects are let go of before they change, so that a list grows in place where nobody reads it
        let (of_project, mut was) = (self.project.inner(), kept.unsaved);
        let was_shared = Arc::ptr_eq(&kept.all, &kept.project.layers);
        if was_shared {
            kept.all = Arc::default();
        }
        let Some(mut remade) = of_project.take_touched(&mut kept.project, apart, &stamp.project, &mut kept.all) else {
            return self.layers_anew(apart, stamp);
        };
        let stores = self.unsaved_projects();
        let mut unsaved = Vec::with_capacity(stamp.unsaved.len());
        for (run, now) in &stamp.unsaved {
            // saved or discarded meanwhile: the next question finds another stamp
            let Some((_, store)) = stores.iter().find(|(r, _)| r == run) else {
                continue;
            };
            let of = store.project().inner();
            let before = was.iter().position(|(r, _)| r == run).map(|at| was.remove(at).1);
            let layers = match before {
                Some(mut layers) => {
                    if let Some(more) = of.take_touched(&mut layers, apart, now, &mut kept.all) {
                        remade.lanes.extend(more.lanes);
                        remade.layers += more.layers;
                        layers
                    } else {
                        remade.lanes.extend(layers.layers.keys());
                        remade.take_all(of.layers_as_of(apart, now))
                    }
                }
                None => remade.take_all(of.layers_as_of(apart, now)),
            };
            unsaved.push((*run, layers));
        }
        // those of the runs that are unsaved no more
        remade.lanes.extend(was.into_iter().flat_map(|(_, l)| l.layers.keys().copied().collect::<Vec<_>>()));
        if unsaved.is_empty() {
            kept.all = Arc::clone(&kept.project.layers);
        } else if was_shared || !remade.lanes.is_empty() {
            if was_shared {
                // the lanes of the runs unsaved since are among those made
                kept.all = Arc::new(LaneLayers::clone(&kept.project.layers));
            }
            let all = Arc::make_mut(&mut kept.all);
            for lane in &remade.lanes {
                match joined(*lane, &kept.project, &unsaved) {
                    Some(layers) => _ = all.insert(*lane, layers),
                    None => _ = all.remove(lane),
                }
            }
        }
        (AllLayers { project: kept.project, unsaved, all: kept.all }, remade.layers)
    }

    /// Every layer as of `stamp`, made from nothing.
    fn layers_anew(&self, apart: &Apart, stamp: &LayersStamp) -> (AllLayers, u64) {
        let mut remade = Remade::default();
        let project = remade.take_all(self.project.inner().layers_as_of(apart, &stamp.project));
        let stores = self.unsaved_projects();
        let of_run = |(run, now): &(RunId, ProjectStamp)| {
            let (_, store) = stores.iter().find(|(r, _)| r == run)?;
            Some((*run, store.project().inner().layers_as_of(apart, now)))
        };
        let unsaved: Vec<_> = stamp.unsaved.iter().filter_map(of_run).map(|(run, l)| (run, remade.take_all(l))).collect();
        let all = if unsaved.is_empty() {
            Arc::clone(&project.layers)
        } else {
            let lanes = remade.lanes.iter();
            Arc::new(lanes.filter_map(|lane| Some((*lane, joined(*lane, &project, &unsaved)?))).collect())
        };
        (AllLayers { project, unsaved, all }, remade.layers)
    }

    /// The layers of every lane for `apart`, made from nothing: what the kept ones are compared with.
    #[cfg(feature = "fakes")]
    pub(crate) fn layers_from_nothing(&self, apart: &Apart) -> Arc<LaneLayers> {
        self.layers_anew(apart, &self.layers_stamp()).0.all
    }
}

impl Remade {
    /// Count all of `layers`, made anew.
    fn take_all(&mut self, layers: ProjectLayers) -> ProjectLayers {
        self.lanes.extend(layers.layers.keys());
        self.layers += layers.layers.values().map(|l| l.len() as u64).sum::<u64>();
        layers
    }
}

/// The layers of `lane`: the project's, then each unsaved run's as a band, by where it starts on the timeline, then by the
/// order the runs were begun. None for a lane without any.
fn joined(lane: LaneTrack, project: &ProjectLayers, unsaved: &[(RunId, ProjectLayers)]) -> Option<Arc<Vec<Layer>>> {
    let own = project.layers.get(&lane);
    let mut bands: Vec<&Arc<Vec<Layer>>> = unsaved.iter().filter_map(|(_, l)| l.layers.get(&lane)).collect();
    if bands.is_empty() {
        return own.cloned();
    }
    // stable: bands that start together keep the order their runs were begun
    bands.sort_by_key(|band| band.first().map(|l| l.range.map(|r| r.span.start())));
    Some(list(own.into_iter().chain(bands).flat_map(|l| l.iter().cloned()).collect()))
}

impl ProjectInner {
    /// What the layers rest on as of now: the entries applied, also those not shown yet, and the memory-only tracks.
    pub(crate) fn layers_stamp(&self) -> ProjectStamp {
        ProjectStamp {
            version: self.applied_version(),
            memory: self.memory_tracks().runs_by_track(),
        }
    }

    /// Every layer for `apart`, taken after `stamp`.
    pub(crate) fn layers_as_of(&self, apart: &Apart, stamp: &ProjectStamp) -> ProjectLayers {
        self.with_model(|model| {
            let tracks: BTreeSet<TrackId> = model.shown_tracks().into_iter().chain(stamp.memory.keys().copied()).collect();
            ProjectLayers {
                stamp: stamp.clone(),
                revision: model.puts_revision(),
                layers: Arc::new(tracks.into_iter().flat_map(|t| lanes_of(model, t, apart, stamp)).collect()),
            }
        })
    }

    /// Bring `kept` to `stamp`: the tracks touched since are made again, and a put on top of one is added to it. The lanes
    /// changed leave `all`, which shares their lists. None when every track may be touched: all is to be made anew.
    fn take_touched(&self, kept: &mut ProjectLayers, apart: &Apart, stamp: &ProjectStamp, all: &mut Arc<LaneLayers>) -> Option<Remade> {
        let mut remade = Remade::default();
        if kept.stamp == *stamp {
            return Some(remade);
        }
        let TouchedTracks::Named(mut tracks) = self.touched_since(kept.stamp.version, stamp.version) else {
            return None;
        };
        let (was, now) = (&kept.stamp.memory, &stamp.memory);
        tracks.extend(was.iter().filter(|(t, runs)| now.get(t) != Some(runs)).map(|(t, _)| *t));
        tracks.extend(now.keys().filter(|t| !was.contains_key(t)));
        let of_memory = |t: TrackId| was.contains_key(&t) || now.contains_key(&t);
        let lists = Arc::make_mut(&mut kept.layers);
        let was_at = kept.revision;
        self.with_model(|model| {
            for &track in &tracks {
                if let Some(more) = model.layers_on_top(track, was_at).filter(|_| !of_memory(track)) {
                    for layer in more {
                        let lane = LaneTrack::of_layer(track, &layer, apart);
                        if remade.lanes.insert(lane) && all.contains_key(&lane) {
                            Arc::make_mut(all).remove(&lane);
                        }
                        Arc::make_mut(lists.entry(lane).or_default()).push(layer);
                        remade.layers += 1;
                    }
                    continue;
                }
                for project in std::iter::once(None).chain(apart.as_set().into_iter().map(Some)) {
                    let lane = LaneTrack { track, project, run: None };
                    if lists.remove(&lane).is_some() {
                        remade.lanes.insert(lane);
                    }
                }
                for (lane, layers) in lanes_of(model, track, apart, stamp) {
                    remade.lanes.insert(lane);
                    remade.layers += layers.len() as u64;
                    lists.insert(lane, layers);
                }
            }
            kept.revision = model.puts_revision();
        });
        kept.stamp = stamp.clone();
        Some(remade)
    }
}

/// The layers of every part of `track`. A memory-only track is shown wherever its runs are put: no entry names it.
fn lanes_of(model: &ProjectModel, track: TrackId, apart: &Apart, stamp: &ProjectStamp) -> LaneLayers {
    let parts = model.layers_apart(track, &apart.as_set());
    let mut lanes: BTreeMap<LaneTrack, Vec<Layer>> =
        parts.into_iter().map(|(project, l)| (LaneTrack { track, project, run: None }, l)).collect();
    if let Some(runs) = stamp.memory.get(&track) {
        let mut shown: BTreeMap<LaneTrack, Vec<Layer>> = BTreeMap::new();
        for l in model.run_layers(runs) {
            shown.entry(LaneTrack::of_layer(track, &l, apart)).or_default().push(l);
        }
        for (lane, l) in shown {
            lanes.entry(lane).or_insert(l);
        }
    }
    lanes.into_iter().map(|(lane, l)| (lane, list(l))).collect()
}

/// A lane's layers as they are kept: most lanes have one, for which a list that grew holds room for four.
fn list(mut layers: Vec<Layer>) -> Arc<Vec<Layer>> {
    layers.shrink_to_fit();
    Arc::new(layers)
}
