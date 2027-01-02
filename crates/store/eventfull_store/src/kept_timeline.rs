//! What a store keeps of its timeline between two questions (CORE-215): every track's layers, and the tracks built of
//! runs nobody writes. Both hold until the project's version, a memory-only track or an unsaved run's project changes.
//! Of the layers only those of the tracks that the changes touched are made again then, and a put on top of a track's
//! layers is added to them (CORE-289).
//!
//! A track with a run still being written is built for each timeline: it grows with no entry of the project. The kept
//! readers' set ([Readers](crate::parts::Readers)) holds what is kept, so a run let go there is let go here.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use eventfull_core::{Layer, ProjectModel, PutsRevision, RunId, TouchedTracks, TrackId};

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

/// The layers of one project as of `stamp`: its version, its layers and their revision are of one moment.
#[derive(Debug, Clone)]
pub(crate) struct ProjectLayers {
    pub stamp: ProjectStamp,
    /// [ProjectModel::puts_revision](eventfull_core::ProjectModel::puts_revision) as they were taken
    pub revision: PutsRevision,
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

    /// Every layer for `apart` as of now, with the memory-only tracks of `stamp`.
    pub(crate) fn layers_as_of(&self, apart: &Apart, stamp: &ProjectStamp) -> ProjectLayers {
        self.with_model(|model| {
            let tracks: BTreeSet<TrackId> = model.shown_tracks().into_iter().chain(stamp.memory.keys().copied()).collect();
            ProjectLayers {
                stamp: ProjectStamp { version: self.applied_version(), memory: stamp.memory.clone() },
                revision: model.puts_revision(),
                layers: Arc::new(tracks.into_iter().flat_map(|t| lanes_of(model, t, apart, stamp)).collect()),
            }
        })
    }

    /// Bring `kept` to now, with the memory-only tracks of `stamp`: the tracks touched since are made again, and a put on top of
    /// one is added to it. Entries made after `stamp` was taken are of it: the version is read with the model. The lanes changed
    /// leave `all`, which shares their lists. None when every track may be touched: all is to be made anew.
    fn take_touched(&self, kept: &mut ProjectLayers, apart: &Apart, stamp: &ProjectStamp, all: &mut Arc<LaneLayers>) -> Option<Remade> {
        let mut remade = Remade::default();
        if kept.stamp == *stamp {
            return Some(remade);
        }
        let (was, now) = (&kept.stamp.memory, &stamp.memory);
        let of_memory = |t: TrackId| was.contains_key(&t) || now.contains_key(&t);
        let was_at = kept.revision.clone();
        let version = self.with_model(|model| {
            let version = self.applied_version();
            let TouchedTracks::Named(mut tracks) = self.touched_since(kept.stamp.version, version) else {
                return None;
            };
            tracks.extend(was.iter().filter(|(t, runs)| now.get(t) != Some(runs)).map(|(t, _)| *t));
            tracks.extend(now.keys().filter(|t| !was.contains_key(t)));
            let lists = Arc::make_mut(&mut kept.layers);
            for &track in &tracks {
                if let Some(more) = model.layers_on_top(track, &was_at).filter(|_| !of_memory(track)) {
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
            Some(version)
        })?;
        kept.stamp = ProjectStamp { version, memory: stamp.memory.clone() };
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

#[cfg(test)]
mod tests {
    use eventfull_core::ClockSpan;
    use eventfull_time::{ClockKey, Tick, TickSpan};

    use super::*;
    use crate::store::tests::{instants_track, live_writer};
    use crate::{Aborted, CloseAs, RunOptions, Storage, Store, StoreOptions};

    /// A closed run with tracks `rx` and `tx`.
    fn run_of_two(store: &Store, nonce: u64) -> (RunId, [TrackId; 2]) {
        run_of_two_in(store, RunOptions { nonce, ..RunOptions::deterministic() })
    }

    fn run_of_two_in(store: &Store, options: RunOptions) -> (RunId, [TrackId; 2]) {
        let (mut writer, rx) = live_writer(store, options);
        let tx = writer.add_events_track(&instants_track(2, "tx")).expect("track");
        let tracks = [rx.borrow().id(), tx.id()];
        drop((rx, tx));
        (writer.close(CloseAs::Closed).expect("closed").id, tracks)
    }

    /// Put `run` on `track` over a stretch of its own, the `n`th.
    fn put(store: &Store, run: RunId, track: TrackId, n: i64) {
        let span = TickSpan::new(Tick(n * 10), Tick(n * 10 + 5)).expect("a span");
        store.put(run, &[track], Some(ClockSpan { clock: ClockKey(1), span }), Aborted::Allow).expect("put");
    }

    /// The layers kept are those made from nothing.
    fn assert_as_from_nothing(store: &Store, what: &str) {
        let inner = &store.inner;
        let made = inner.layers_anew(&Apart::new(), &inner.layers_stamp()).0.all;
        assert_eq!(*inner.kept_layers(&Apart::new()).0, *made, "{what}");
    }

    /// A question takes its stamp, and entries come before it has the model: what they put is shown, once each.
    #[test]
    fn a_put_between_the_stamp_and_the_model_is_shown_once() {
        let root = tempfile::tempdir().expect("scratch");
        let store = Store::open(&root.path().join("p.wwt"), StoreOptions::deterministic()).expect("store");
        let (run, [a, b]) = run_of_two(&store, 1);
        let apart = Apart::new();
        // puts there when the layers are first kept, those before the stamp, and those after it
        for (there, before, after) in [
            (0, vec![a], vec![b]),
            (1, vec![a], vec![b]),
            (2, vec![a], vec![a, b, a]),
            (1, vec![a, a], vec![b, b]),
        ] {
            for n in 0..there {
                put(&store, run, a, n);
                put(&store, run, b, n);
            }
            let inner = store.project().inner();
            let mut kept = inner.layers_as_of(&apart, &inner.layers_stamp());
            for (n, track) in (10..).zip(&before) {
                put(&store, run, *track, n);
            }
            let stamp = inner.layers_stamp();
            for (n, track) in (20..).zip(&after) {
                put(&store, run, *track, n);
            }
            for stamp in [stamp, inner.layers_stamp()] {
                assert!(inner.take_touched(&mut kept, &apart, &stamp, &mut Arc::default()).is_some(), "gone on with");
            }
            let made = inner.layers_as_of(&apart, &inner.layers_stamp());
            assert_eq!(kept.layers, made.layers, "{there} there, {before:?} before the stamp, {after:?} after");
        }
    }

    /// A question of the entries before a gathered file's slots reads them, and the model they make takes the place of the one
    /// opened: layers kept of either are gone on with as the state is.
    #[test]
    fn layers_kept_go_on_when_the_entries_are_read_again() {
        let root = tempfile::tempdir().expect("scratch");
        let mut options = StoreOptions::deterministic();
        options.project.gather = crate::GatherOptions {
            bytes_min: exact_units::Bytes::new(0),
            times_min: 0,
            ..Default::default()
        };
        let path = root.path().join("p.wwt");
        let store = Store::open(&path, options.clone()).expect("store");
        let (run, [a, b]) = run_of_two(&store, 1);
        for n in 0..5 {
            put(&store, run, a, n);
            put(&store, run, b, n);
        }
        store.close().expect("closed");
        drop(store);
        let store = Store::open(&path, options).expect("store");
        let swapped = |swap: &dyn Fn(), n: i64| {
            // changes that the state keeps nothing of: a model made of the state alone counts fewer
            for _ in 0..10 {
                put(&store, run, a, n);
                store.undo().expect("undone");
            }
            assert_as_from_nothing(&store, "kept");
            swap();
            put(&store, run, a, n);
            assert_as_from_nothing(&store, "a put after the model was replaced");
            put(&store, run, b, n);
            assert_as_from_nothing(&store, "a put on the other track");
        };
        let is_from_slots = || store.project().inner().with_model(ProjectModel::starts_from_slots);
        assert!(is_from_slots(), "opened from the slots");
        swapped(&|| _ = store.project().undo_next(), 10);
        assert!(!is_from_slots(), "the entries were read");
        swapped(&|| store.project().inner().end_undo().expect("ended"), 20);
    }

    /// Entries made beside a thread that asks leave it, once it asks after them, with the layers made from nothing.
    #[test]
    fn layers_asked_for_beside_a_writer_miss_no_put() {
        const PUTS: i64 = 200;
        let root = tempfile::tempdir().expect("scratch");
        let store = Store::open(&root.path().join("p.wwt"), StoreOptions::deterministic()).expect("store");
        let unsaved = Storage::Unsaved { bytes_max: 1 << 20 };
        let (saved, [a, b]) = run_of_two(&store, 1);
        let (unsaved, _) = run_of_two_in(&store, RunOptions { nonce: 2, storage: unsaved, ..RunOptions::deterministic() });
        let store = Arc::new(store);
        let writer = {
            let store = Arc::clone(&store);
            std::thread::spawn(move || {
                for n in 0..PUTS {
                    let track = if n % 3 == 0 { a } else { b };
                    put(&store, if n % 2 == 0 { saved } else { unsaved }, track, n);
                }
            })
        };
        while !writer.is_finished() {
            store.inner.kept_layers(&Apart::new());
        }
        writer.join().expect("the writer");
        assert_as_from_nothing(&store, "after the writer's last put");
        let layers = store.inner.kept_layers(&Apart::new()).0;
        assert_eq!(layers.values().map(|l| l.len()).sum::<usize>(), 200, "each put is one layer");
    }
}
