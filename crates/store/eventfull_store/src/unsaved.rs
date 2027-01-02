//! Unsaved runs (CORE-188): runs kept in memory until saved or discarded, nothing of them in the project file.
//!
//! A run begun with [Storage::Unsaved](crate::Storage::Unsaved) is written into a memory project of its own, made for
//! it alone: its entries, chunks and puts never reach the project file. The store reads it as any other run: its
//! tracks, run record and state come from its memory project, and its puts' layers lie over the project's own. Its
//! pieces are bounded by the run's bound and, together with every other unsaved run's, by
//! [StoreOptions::unsaved_bytes_max](crate::StoreOptions::unsaved_bytes_max): the oldest pieces go past either, their
//! chunks counted exactly ([UnsavedHeld::tracks]) and read as holes ([HoleWhy::Evicted](crate::HoleWhy::Evicted)).
//!
//! [Store::save_run] keeps it: its pieces are copied byte for byte into a project file in the project's folder of
//! files ([saved_run_file](crate::layout::saved_run_file)), its writer goes on writing there, and the project
//! references the file and puts the run as its memory project put it ([Store::attach]). Its entries keep their wall times, its
//! items their numbers and the run its id. [Store::discard_run] drops it; a close of the store, or a crash, loses
//! every run not saved.
//!
//! Each unsaved run's layers lie in a band of their own over the project's, the bands of a track ordered by where they
//! are placed on the timeline (an unranged band, the whole run, lowest), then by the order the runs were begun: never
//! by their ids, which hash the run records.
//!
//! [Store::take_unsaved] takes the finished ones off a store and [Store::adopt_unsaved] gives them to another, such as
//! a copy of the project ([Store::transfer]) or the file its folder is joined into ([Store::join_into]).
//!
//! A saved run may not read an unsaved one: a run begun saved naming an unsaved input is refused, and so is a save
//! of a run whose input is unsaved ([RunRefused::Unsaved]).

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};

use eventfull_core::{Layer, ProjectId, RunId, RunRecordOwned, StoreNote, TouchedTracks, TrackId};

use crate::error::{Refused, RunRefused, StoreError};
use crate::live::ItemCounts;
use crate::marks::Marks;
use crate::project::memory::DroppedOf;
use crate::project::shared_bound::SharedBound;
use crate::project::touched::TouchedLog;
use crate::store::{Aborted, Entry, Inner, Session, Store, StoreWriter};
use crate::sync::Mutex;
use crate::write::{RunOptions, RunWriter};
use crate::{Attached, MemoryBound, ProjectFile};

/// Default of [StoreOptions::unsaved_bytes_max](crate::StoreOptions::unsaved_bytes_max): 256 MiB.
pub const UNSAVED_TOTAL_BYTES_DEFAULT: u64 = 256 << 20;

/// Default of [StoreOptions::unsaved_warn_percent](crate::StoreOptions::unsaved_warn_percent): 80.
pub const UNSAVED_WARN_PERCENT_DEFAULT: u8 = 80;

/// A store's unsaved runs and the bound they share.
#[derive(Debug)]
pub(crate) struct Unsaved {
    bound: Arc<SharedBound>,
    /// Each unsaved run, and each run saved in this open, by its id and its backfill runs' ids
    runs: Mutex<BTreeMap<RunId, Arc<UnsavedRun>>>,
    /// How often what the unsaved runs show changed: a put of one, one gone from the store or come from another
    /// ([Store::discard_run], [Store::take_unsaved], [Store::adopt_unsaved]). A subscription hears each.
    moves: Mutex<TouchedLog>,
    /// The unsaved runs begun so far: the next one's [UnsavedRun::begun].
    begun: AtomicU64,
}

/// An unsaved run, or one saved in this open: the memory project, in a store of its own, that holds it.
#[derive(Debug)]
pub(crate) struct UnsavedRun {
    /// The run's id
    run: RunId,
    /// The run's id, then its backfill runs' that may come
    claims: Vec<RunId>,
    /// The store of the run's memory project
    pub(crate) store: Arc<Store>,
    /// Saved: its pieces are in its file, the project references it, and its layers are the project's
    saved: AtomicBool,
    /// How many unsaved runs the store began before it: its place among their layers where they start together
    begun: u64,
}

impl UnsavedRun {
    /// Whether the run was saved.
    pub(crate) fn is_saved(&self) -> bool {
        self.saved.load(Ordering::Acquire)
    }

    /// The run's id.
    fn run(&self) -> RunId {
        self.run
    }

    /// Every track of the run and its backfill runs.
    fn tracks(&self) -> TouchedTracks {
        let project = self.store.project().inner();
        let mut tracks = TouchedTracks::NONE;
        for run in &self.claims {
            project.with_run(*run, |r| tracks.add(r.tracks.iter().copied()));
            tracks.add(project.memory_tracks().tracks_of(*run));
        }
        tracks
    }
}

/// What an unsaved run holds in memory and what its bounds dropped ([Store::unsaved_held]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UnsavedHeld {
    /// Bytes its pieces hold, the one being written too.
    pub bytes: u64,
    /// Bytes its pieces may hold ([Store::set_unsaved_bytes_max]).
    pub bytes_max: u64,
    /// Pieces dropped since it began, by its bound or by the bound every unsaved run shares.
    pub dropped_pieces: u64,
    /// Bytes of the pieces dropped.
    pub dropped_bytes: u64,
    /// What the pieces dropped held of each track: whole chunks, counted exactly.
    pub tracks: BTreeMap<TrackId, DroppedOf>,
    /// It holds more than [StoreOptions::unsaved_warn_percent](crate::StoreOptions::unsaved_warn_percent) of its
    /// bound, or every unsaved run together of theirs: its oldest data is about to go.
    pub near_limit: bool,
}

impl Unsaved {
    /// No unsaved run yet, every one bounded by `bytes_max` together.
    pub(crate) fn new(bytes_max: u64, marks: Marks) -> Self {
        Self {
            bound: SharedBound::new(bytes_max, marks),
            runs: Mutex::new(marks.lock("unsaved_runs"), Default::default()),
            moves: Mutex::new(marks.lock("unsaved_moves"), TouchedLog::default()),
            begun: AtomicU64::new(0),
        }
    }

    /// How often what the unsaved runs show changed so far.
    pub(crate) fn moves(&self) -> u64 {
        self.moves.held("no panic holds the unsaved runs' changes").newest()
    }

    /// What the unsaved runs show of `tracks` changed: the next look of a subscription hears it.
    pub(crate) fn moved(&self, tracks: TouchedTracks) {
        self.moves.held("no panic holds the unsaved runs' changes").note(tracks);
    }

    /// The tracks of the changes after the first `from` up to the first `to` ([Self::moves]).
    pub(crate) fn touched_since(&self, from: u64, to: u64) -> TouchedTracks {
        self.moves.held("no panic holds the unsaved runs' changes").since(from, to)
    }

    /// The unsaved run `id` is, or a backfill run of, or that was saved in this open.
    pub(crate) fn of(&self, id: RunId) -> Option<Arc<UnsavedRun>> {
        self.runs.held("no panic holds the unsaved runs").get(&id).cloned()
    }

    /// The unsaved runs, saved ones left out, each once, in the order they were begun.
    fn unsaved(&self) -> Vec<Arc<UnsavedRun>> {
        let runs = self.runs.held("no panic holds the unsaved runs");
        let mut unsaved: Vec<_> = runs.iter().filter(|(id, u)| **id == u.run() && !u.is_saved()).map(|(_, u)| Arc::clone(u)).collect();
        unsaved.sort_by_key(|u| u.begun);
        unsaved
    }

    /// Every run of the list, saved ones too, each once.
    fn all(&self) -> Vec<Arc<UnsavedRun>> {
        let runs = self.runs.held("no panic holds the unsaved runs");
        runs.iter().filter(|(id, u)| **id == u.run()).map(|(_, u)| Arc::clone(u)).collect()
    }

    /// Take run `id` and its backfill runs off the list.
    fn forget(&self, id: RunId) {
        let mut runs = self.runs.held("no panic holds the unsaved runs");
        if let Some(u) = runs.get(&id).cloned() {
            for c in &u.claims {
                runs.remove(c);
            }
        }
    }
}

/// The id of the memory project of unsaved run `run`: the run's own, so that two runs' never meet and a
/// deterministic store makes the same bytes.
fn project_of(run: RunId) -> ProjectId {
    let mut h = blake3::Hasher::new();
    h.update(b"eventfull unsaved run");
    h.update(&run.record);
    h.update(&run.nonce.to_be_bytes());
    let mut id = [0; 16];
    id.copy_from_slice(&h.finalize().as_bytes()[..16]);
    ProjectId(id)
}

/// Finished unsaved runs taken off a store ([Store::take_unsaved]), held in memory for another to take
/// ([Store::adopt_unsaved]): a drop loses them.
#[derive(Debug, Default)]
pub struct UnsavedRuns {
    /// In the order they were begun
    runs: Vec<TakenRun>,
    /// When the store taken from wrote its runs
    sessions: BTreeMap<RunId, Session>,
}

impl UnsavedRuns {
    /// The runs' ids.
    pub fn ids(&self) -> BTreeSet<RunId> {
        self.runs.iter().map(|r| r.unsaved.run()).collect()
    }

    /// Whether it holds no run.
    pub fn is_empty(&self) -> bool {
        self.runs.is_empty()
    }

    /// Every track of the runs.
    fn tracks(&self) -> TouchedTracks {
        let mut tracks = TouchedTracks::NONE;
        for run in &self.runs {
            tracks.join(&run.unsaved.tracks());
        }
        tracks
    }
}

/// One of [UnsavedRuns].
#[derive(Debug)]
struct TakenRun {
    unsaved: Arc<UnsavedRun>,
    /// The run, then those of its backfill runs that were begun
    known: Vec<KnownRun>,
}

impl TakenRun {
    /// The runs these read, their own ids left out.
    fn inputs(&self) -> impl Iterator<Item = RunId> + '_ {
        let read = self.known.iter().flat_map(|k| k.inputs.iter().copied());
        read.filter(|input| !self.unsaved.claims.contains(input))
    }
}

/// What a store knows of a closed run beside its files.
#[derive(Debug)]
struct KnownRun {
    id: RunId,
    record: Option<RunRecordOwned>,
    inputs: Vec<RunId>,
    /// Its tracks' item counts at its close
    counts: Option<BTreeMap<TrackId, ItemCounts>>,
    backfill_of: Option<RunId>,
}

impl Inner {
    /// Forget runs `ids`, gone from the store with no entry: what it knew of them, their readers and waits.
    pub(crate) fn forget_runs(&self, ids: &[RunId]) {
        for id in ids {
            self.lock_readers().remove(*id);
            self.lock_runs().remove(id);
            self.lock_closed().remove(id);
            self.lock_sessions().remove(id);
            self.lock_records().remove(id);
            self.lock_inputs().remove(id);
            self.lock_pending().remove(id);
            self.lock_index().forget(*id);
        }
        self.others.wake_if(|w| ids.contains(&w.run), |_| None);
    }

    /// The layers of every track some put shows, oldest first, the unsaved runs' over the project's.
    pub(crate) fn layers(&self) -> BTreeMap<TrackId, Vec<Layer>> {
        self.layers_apart(&crate::Apart::new()).iter().map(|(lane, l)| (lane.track, l.clone())).collect()
    }

    /// The layers of every part of every track some put shows, oldest first, with the layers of each project in
    /// `apart` kept apart ([LaneTrack](crate::LaneTrack)): the unsaved runs' over the project's, each run's a band
    /// ordered by where it starts on the timeline, then by the order the runs were begun. Kept until one of them
    /// changes ([Inner::kept_layers]).
    pub(crate) fn layers_apart(&self, apart: &crate::Apart) -> Arc<crate::kept_timeline::LaneLayers> {
        self.kept_layers(apart).0
    }

    /// What [Self::layers_apart] rests on as of now.
    pub(crate) fn layers_stamp(&self) -> crate::kept_timeline::LayersStamp {
        self.short.look(&*self.options.files);
        crate::kept_timeline::LayersStamp {
            project: self.project.inner().layers_stamp(),
            unsaved: self.unsaved.unsaved().iter().map(|u| (u.run(), u.store.project().inner().layers_stamp())).collect(),
            names: self.names_of(),
            renewed: self.short.renewed(),
        }
    }

    /// [Self::layers_apart] taken anew.
    pub(crate) fn make_layers_apart(&self, apart: &crate::Apart) -> crate::kept_timeline::LaneLayers {
        let mut bands: BTreeMap<crate::LaneTrack, Vec<Vec<Layer>>> = BTreeMap::new();
        for unsaved in self.unsaved_layers(apart) {
            for (lane, l) in unsaved {
                bands.entry(lane).or_default().push(l);
            }
        }
        let mut layers = self.project.inner().layers_apart(apart);
        for (lane, mut bands) in bands {
            // stable: bands that start together keep the order their runs were begun
            bands.sort_by_key(|band| band.first().map(|l| l.range.map(|r| r.span.start())));
            layers.entry(lane).or_default().extend(bands.into_iter().flatten());
        }
        layers
    }

    /// Begin run `run`, of ids `claims`, as an unsaved run bounded by `bytes_max`: in a memory project of its own.
    pub(crate) fn begin_unsaved(
        &self,
        run: &RunRecordOwned,
        claims: &[RunId],
        (options, note): (RunOptions, Option<StoreNote>),
        bytes_max: u64,
    ) -> Result<RunWriter, StoreError> {
        let id = *claims.first().expect("a run's claims start with its own id");
        let project = ProjectFile::memory_as(self.options.project.clone(), MemoryBound::dropping(bytes_max), project_of(id))?;
        let store = Arc::new(Store::of_memory(project, &self.options, Arc::clone(&self.verdicts)));
        self.unsaved.bound.join(store.project().inner());
        let writer = RunWriter::begin_noted_in(store.project(), run, options, note, Arc::clone(&self.verdicts))?;
        let unsaved = Arc::new(UnsavedRun {
            run: id,
            claims: claims.to_vec(),
            store,
            saved: AtomicBool::new(false),
            begun: self.unsaved.begun.fetch_add(1, Ordering::AcqRel),
        });
        let mut runs = self.unsaved.runs.held("no panic holds the unsaved runs");
        runs.extend(claims.iter().map(|c| (*c, Arc::clone(&unsaved))));
        Ok(writer)
    }

    /// Forget unsaved run `id` begun or claimed here: its begin failed.
    pub(crate) fn unclaim_unsaved(&self, id: RunId) {
        if let Some(u) = self.unsaved.of(id) {
            self.unsaved.forget(id);
            u.store.project().inner().leave_bound();
        }
    }

    /// Refused when one of `inputs` is an unsaved run: a saved run may not read one.
    pub(crate) fn refuse_unsaved_inputs(&self, inputs: impl IntoIterator<Item = RunId>) -> Result<(), StoreError> {
        for input in inputs {
            if self.unsaved.of(input).is_some_and(|u| !u.is_saved()) {
                return Err(StoreError::Runs(RunRefused::Unsaved { run: input }));
            }
        }
        Ok(())
    }

    /// The store that holds run `id` when it is unsaved, or saved in this open.
    pub(crate) fn unsaved_store(&self, id: RunId) -> Option<Arc<Store>> {
        self.unsaved.of(id).map(|u| Arc::clone(&u.store))
    }

    /// The layers of every part of every track the puts of the unsaved runs show, oldest first, as
    /// [ProjectInner::layers_apart](crate::project::ProjectInner) gives them: a map per run, in the order they were
    /// begun.
    pub(crate) fn unsaved_layers(&self, apart: &crate::Apart) -> Vec<BTreeMap<crate::LaneTrack, Vec<eventfull_core::Layer>>> {
        self.unsaved.unsaved().iter().map(|u| u.store.project().inner().layers_apart(apart)).collect()
    }

    /// Every run [Self::unsaved_store] finds, saved ones and backfill runs too, with the place of the unsaved run it is of
    /// in the order they began and its store.
    pub(crate) fn unsaved_now(&self) -> Vec<(RunId, u64, Arc<Store>)> {
        let runs = self.unsaved.runs.held("no panic holds the unsaved runs");
        runs.iter().map(|(id, u)| (*id, u.begun, Arc::clone(&u.store))).collect()
    }

    /// Pieces the bounds dropped of unsaved run `id`'s memory project: a change means its readers read anew.
    pub(crate) fn unsaved_dropped(&self, id: RunId) -> u64 {
        self.unsaved
            .of(id)
            .and_then(|u| u.store.project().inner().ring_held())
            .and_then(Result::ok)
            .map_or(0, |h| h.dropped_pieces)
    }

    /// Saved run `id` closed: the project takes its memory project's model again and records what it covers.
    pub(crate) fn saved_closed(&self, id: RunId) -> Result<(), StoreError> {
        let Some(u) = self.unsaved.of(id).filter(|u| u.is_saved()) else {
            return Ok(());
        };
        let project = u.store.project().id();
        self.project.inner().offer_again(project, crate::references::model_of(&u.store));
        let reference = self.project.inner().with_model(|m| m.state.references.get(&project).cloned());
        let Some(reference) = reference else { return Ok(()) };
        let extents = crate::attach::extents_of(&u.store)?;
        if extents != reference.extents {
            self.project.call(eventfull_core::CallOwned::Reference(eventfull_core::ReferenceOwned {
                extents,
                ..reference.call(project)
            }))?;
        }
        self.raise();
        Ok(())
    }

    /// Close every unsaved run's memory project, the runs still written ended: saved ones go on in their files,
    /// the others are lost with the store.
    pub(crate) fn close_unsaved(&self) -> Result<(), StoreError> {
        let mut first = None;
        for u in self.unsaved.all() {
            let closed = u.store.project().inner().close().and_then(|()| self.saved_closed(u.run()));
            if let Err(e) = closed {
                first.get_or_insert(e);
            }
        }
        first.map_or(Ok(()), Err)
    }

    /// Take the unsaved runs off the store that are closed and read no unsaved run that stays, as this store knows them.
    fn take_unsaved(&self) -> UnsavedRuns {
        let mut taken = UnsavedRuns::default();
        let mut stay = BTreeSet::new();
        for unsaved in self.unsaved.unsaved() {
            let run = TakenRun { known: self.known_of(&unsaved.claims), unsaved };
            // a run is begun after those it reads: each that stays is found before its readers
            if run.unsaved.claims.iter().any(|c| self.writes(*c)) || run.inputs().any(|i| stay.contains(&i)) {
                stay.extend(run.unsaved.claims.iter().copied());
            } else {
                taken.runs.push(run);
            }
        }
        if !taken.runs.is_empty() {
            // a saved run stays, and reads the same inputs: it is ordered by them in the next open too
            taken.sessions = self.lock_sessions().clone();
        }
        for run in &taken.runs {
            self.unsaved.forget(run.unsaved.run());
            run.unsaved.store.project().inner().leave_bound();
            self.forget_runs(&run.unsaved.claims);
        }
        if !taken.is_empty() {
            self.unsaved.moved(taken.tracks());
            self.raise();
        }
        taken
    }

    /// What this store knows of each run of `claims` that was begun.
    fn known_of(&self, claims: &[RunId]) -> Vec<KnownRun> {
        let begun = claims.iter().copied().filter(|id| self.holds(*id));
        begun
            .map(|id| {
                // each lock let go before the next is taken
                let inputs = self.lock_inputs().get(&id).cloned().unwrap_or_default();
                let counts = self.lock_closed().get(&id).cloned();
                let backfill_of = self.lock_backfills().get(&id).copied();
                KnownRun { id, record: self.record_of(id), inputs, counts, backfill_of }
            })
            .collect()
    }

    /// Hold the runs `taken` off another store as this one's unsaved runs, begun after its own.
    fn adopt_unsaved(&self, taken: UnsavedRuns) -> Result<BTreeSet<RunId>, StoreError> {
        let ids = taken.ids();
        if self.project.inner().is_read_only() {
            return Err(StoreError::Refused(Refused::ReadOnly));
        }
        for run in &taken.runs {
            if run.unsaved.claims.iter().any(|c| self.writes(*c) || self.knows(*c)) {
                return Err(StoreError::Refused(Refused::Exists));
            }
            for input in run.inputs().filter(|i| !ids.contains(i)) {
                if !self.knows(input) {
                    return Err(StoreError::Runs(RunRefused::NotFound { run: input }));
                }
                if self.run_state(input).is_some_and(|state| state.hidden || state.removed) {
                    return Err(StoreError::Runs(RunRefused::Deleted { run: input }));
                }
            }
        }
        if taken.is_empty() {
            return Ok(ids);
        }
        let tracks = taken.tracks();
        for (id, session) in taken.sessions {
            // a run this store wrote itself keeps what it knows
            self.lock_sessions().entry(id).or_insert(session);
        }
        for run in taken.runs {
            self.adopt(run);
        }
        self.unsaved.moved(tracks);
        self.raise();
        self.unsaved.bound.enforce()?;
        Ok(ids)
    }

    /// Whether run `id` is in the store: held, or named by the project's entries.
    fn knows(&self, id: RunId) -> bool {
        self.holds(id) || self.run_state(id).is_some()
    }

    /// Hold `taken` as an unsaved run of this store.
    fn adopt(&self, taken: TakenRun) {
        let TakenRun { unsaved, known } = taken;
        self.unsaved.bound.join(unsaved.store.project().inner());
        let adopted = Arc::new(UnsavedRun {
            run: unsaved.run,
            claims: unsaved.claims.clone(),
            store: Arc::clone(&unsaved.store),
            saved: AtomicBool::new(false),
            begun: self.unsaved.begun.fetch_add(1, Ordering::AcqRel),
        });
        self.unsaved
            .runs
            .held("no panic holds the unsaved runs")
            .extend(adopted.claims.iter().map(|c| (*c, Arc::clone(&adopted))));
        for KnownRun { id, record, inputs, counts, backfill_of } in known {
            if let Some(record) = record {
                self.learn_record(id, &record);
            }
            self.lock_inputs().insert(id, inputs);
            if let Some(counts) = counts {
                self.lock_closed().insert(id, counts);
            }
            if let Some(of) = backfill_of {
                self.lock_backfills().insert(id, of);
            }
            // last: from here on the run shows
            self.lock_runs().insert(id, Entry::Closed);
        }
    }

    /// Drop unsaved run `id` and its backfill runs: what this store knows of them goes with its memory project.
    pub(crate) fn discard_unsaved(&self, id: RunId) -> Result<(), StoreError> {
        let u = self
            .unsaved
            .of(id)
            .filter(|u| !u.is_saved())
            .ok_or(StoreError::Runs(RunRefused::NotUnsaved { run: id }))?;
        if let Some(c) = u.claims.iter().find(|c| self.writes(**c)) {
            return Err(StoreError::Runs(RunRefused::Writing { run: *c }));
        }
        self.unsaved.forget(id);
        self.unsaved.moved(u.tracks());
        u.store.project().inner().leave_bound();
        self.forget_runs(&u.claims);
        let closed = u.store.project().inner().close();
        self.raise();
        closed
    }

    /// What unsaved run `id` holds and dropped; refused for a run not unsaved.
    fn unsaved_held(&self, id: RunId) -> Result<UnsavedHeld, StoreError> {
        let u = self
            .unsaved
            .of(id)
            .filter(|u| !u.is_saved())
            .ok_or(StoreError::Runs(RunRefused::NotUnsaved { run: id }))?;
        let project = u.store.project().inner();
        let held = project.ring_held().ok_or(StoreError::Refused(Refused::Layout { what: "an unsaved run" }))??;
        let bytes_max = project.ring_bytes_max().unwrap_or(u64::MAX);
        let warn = u128::from(self.options.unsaved_warn_percent);
        let near = |held: u64, max: u64| u128::from(held) * 100 >= u128::from(max) * warn;
        let near_limit = near(held.bytes, bytes_max) || near(self.unsaved.bound.held()?, self.unsaved.bound.bytes_max());
        let mut tracks = BTreeMap::new();
        for c in &u.claims {
            // a backfill run's tracks are the run's own: their drops add up
            for (track, d) in project.ring_dropped_of(*c) {
                let sum: &mut DroppedOf = tracks.entry(track).or_default();
                sum.items += d.items;
                sum.chunks += d.chunks;
            }
        }
        Ok(UnsavedHeld {
            bytes: held.bytes,
            bytes_max,
            dropped_pieces: held.dropped_pieces,
            dropped_bytes: held.dropped_bytes,
            tracks,
            near_limit,
        })
    }
}

impl Store {
    /// The store of memory project `project`, made for an unsaved run of a store of `options`, its checks' verdicts
    /// `verdicts`.
    pub(crate) fn of_memory(project: ProjectFile, options: &crate::StoreOptions, verdicts: Arc<crate::VerdictTable>) -> Self {
        let registry = crate::references::Registry::new(options, crate::Follow::OnRefresh);
        let inner = Inner::new(project, BTreeMap::new(), (None, verdicts), (options.clone(), registry));
        Self {
            inner: Arc::new(inner).into(),
            watcher: Mutex::new(options.project.marks.lock("store.watcher"), None),
        }
    }

    /// Run `id` as its entries say: closed, aborted, hidden, when it began. An unsaved run's are its memory project's
    /// ([Storage::Unsaved](crate::Storage::Unsaved)). None for a run the store doesn't hold.
    pub fn run_state(&self, id: RunId) -> Option<eventfull_core::RunState> {
        self.inner.run_state(id)
    }

    /// Whether run `id` is unsaved: kept in memory, nothing of it in the project file ([Storage::Unsaved](crate::Storage::Unsaved)).
    pub fn is_unsaved(&self, id: RunId) -> bool {
        self.inner.unsaved.of(id).is_some_and(|u| !u.is_saved())
    }

    /// Whether the store holds an unsaved run: what a timeline asks each frame before [Self::unsaved_tracks].
    pub fn has_unsaved(&self) -> bool {
        !self.inner.unsaved.unsaved().is_empty()
    }

    /// Each track an unsaved run is put on, with that run: its lanes show it unsaved.
    pub fn unsaved_tracks(&self) -> BTreeMap<TrackId, RunId> {
        let mut tracks = BTreeMap::new();
        for u in self.inner.unsaved.unsaved() {
            for (lane, layers) in u.store.project().inner().layers_apart(&crate::Apart::new()) {
                if layers.iter().any(|l| l.run == u.run()) {
                    tracks.insert(lane.track, u.run());
                }
            }
        }
        tracks
    }

    /// Whether this process writes run `id` now: begun or reopened here and not closed. An unsaved run so written is
    /// discarded through its writer ([StoreWriter::discard]), not [Self::discard_run].
    pub fn is_written(&self, id: RunId) -> bool {
        self.inner.writes(id)
    }

    /// Whether run `id` may still get data: written by this process ([Self::is_written]) or by the one whose project this
    /// store follows. What a reader taken after a false here holds is all there is, until the run is reopened.
    pub fn may_grow(&self, id: RunId) -> bool {
        self.inner.is_changing(id)
    }

    /// The unsaved runs, by id.
    pub fn unsaved_runs(&self) -> BTreeSet<RunId> {
        self.inner.unsaved.unsaved().iter().map(|u| u.run()).collect()
    }

    /// What unsaved run `id` holds in memory and what its bounds dropped. Refused for a run not unsaved
    /// ([RunRefused::NotUnsaved]).
    pub fn unsaved_held(&self, id: RunId) -> Result<UnsavedHeld, StoreError> {
        self.inner.unsaved_held(id)
    }

    /// Bound unsaved run `id`'s pieces by `bytes_max` from now on, while it is written or after: past it the oldest go
    /// at once. Refused below [MEMORY_BYTES_MIN](crate::MEMORY_BYTES_MIN) and for a run not unsaved.
    pub fn set_unsaved_bytes_max(&self, id: RunId, bytes_max: u64) -> Result<(), StoreError> {
        let u = self
            .inner
            .unsaved
            .of(id)
            .filter(|u| !u.is_saved())
            .ok_or(StoreError::Runs(RunRefused::NotUnsaved { run: id }))?;
        u.store.project().inner().set_ring_bytes_max(bytes_max)?;
        self.inner.raise();
        Ok(())
    }

    /// The bytes every unsaved run's pieces hold together, and the most they may.
    pub fn unsaved_total(&self) -> Result<(u64, u64), StoreError> {
        Ok((self.inner.unsaved.bound.held()?, self.inner.unsaved.bound.bytes_max()))
    }

    /// Bound every unsaved run's pieces together by `bytes_max` from now on: past it the oldest pieces of the run
    /// begun first go at once.
    pub fn set_unsaved_total_bytes_max(&self, bytes_max: u64) -> Result<(), StoreError> {
        self.inner.unsaved.bound.set_bytes_max(bytes_max)?;
        self.inner.raise();
        Ok(())
    }

    /// Save unsaved run `id`, its backfill runs with it: its pieces copied into
    /// [saved_run_file](crate::layout::saved_run_file) and its writer, if any, writing there from now on; the project
    /// references that file and puts the run as its puts showed it ([Attached]). A memory store spilled to a file
    /// saves beside that file, as a store opened from it would.
    ///
    /// # Errors
    ///
    /// [RunRefused::NotUnsaved] for a run not unsaved, [RunRefused::Unsaved] while it reads another unsaved run,
    /// [Refused::InMemory] in a memory store not spilled ([Store::spill]), [Refused::ReadOnly] in a store open to read,
    /// and the I/O error of the copy.
    pub fn save_run(&self, id: RunId) -> Result<Attached, StoreError> {
        let u = self
            .inner
            .unsaved
            .of(id)
            .filter(|u| !u.is_saved())
            .ok_or(StoreError::Runs(RunRefused::NotUnsaved { run: id }))?;
        if self.is_read_only() {
            return Err(StoreError::Refused(Refused::ReadOnly));
        }
        let Some(home) = self.home() else {
            return Err(StoreError::Refused(Refused::InMemory { what: "a save of an unsaved run" }));
        };
        let inputs: Vec<RunId> = self.inner.lock_inputs().get(&u.run()).cloned().unwrap_or_default();
        self.inner.refuse_unsaved_inputs(inputs.into_iter().filter(|i| !u.claims.contains(i)))?;
        let files = crate::layout::files_dir(&home);
        std::fs::create_dir_all(&files).map_err(crate::error::io("making the project's folder of files", &files))?;
        let file = crate::layout::saved_run_file(&files, u.run());
        u.store.project().inner().save_to(&file)?;
        self.inner.references.register(Arc::clone(&u.store));
        u.saved.store(true, Ordering::Release);
        let shown = self.show_saved(&u, &file);
        self.inner.raise();
        shown
    }

    /// Reference saved run `u`'s project file `file` and put its runs as its memory project's puts show them.
    fn show_saved(&self, u: &UnsavedRun, file: &std::path::Path) -> Result<Attached, StoreError> {
        let project = u.store.project().id();
        let recorded = self.recorded_path(file)?;
        self.refer(project, &recorded, false)?;
        let mut runs = Vec::new();
        for (at, put) in u.store.project().state().puts.into_iter().filter(|(at, _)| u.claims.contains(&at.run)) {
            let tracks: Vec<TrackId> = put.tracks.into_iter().collect();
            self.put_from(project, at.run, &tracks, put.range, Aborted::Allow)?;
            runs.push((at.run, tracks));
        }
        let extents = crate::attach::extents_of(&u.store)?;
        if !extents.is_empty() {
            self.refer_with(eventfull_core::ReferenceOwned { project, path: recorded.clone(), whole: false, extents })?;
        }
        Ok(Attached { project, path: recorded, runs })
    }

    /// Take the finished unsaved runs off this store, with their backfill runs, for another open of the project to hold
    /// ([Self::adopt_unsaved]): this store holds them no more. A run still written stays, as does one that reads it.
    /// Asked before the store closes: a close ends its unsaved runs.
    pub fn take_unsaved(&self) -> UnsavedRuns {
        self.inner.take_unsaved()
    }

    /// Hold the unsaved runs `taken` off another store ([Self::take_unsaved]) as this store's, over its own: each keeps
    /// its id, items, puts and what its bound dropped, and nothing is copied. They count into this store's bound for
    /// all unsaved runs ([Self::set_unsaved_total_bytes_max]), to be set before. Returns their ids.
    ///
    /// # Errors
    ///
    /// Each refusal holds none of them, and they are lost: [Refused::ReadOnly] in a store open to read,
    /// [Refused::Exists] for a run this store holds, [RunRefused::NotFound] for one that reads a run neither this store
    /// nor `taken` holds, [RunRefused::Deleted] for one that reads a deleted run.
    pub fn adopt_unsaved(&self, taken: UnsavedRuns) -> Result<BTreeSet<RunId>, StoreError> {
        self.inner.adopt_unsaved(taken)
    }

    /// Discard unsaved run `id` and its backfill runs: their memory is let go, nothing of them kept. Refused for a run
    /// not unsaved ([RunRefused::NotUnsaved]) and while it is written ([RunRefused::Writing]):
    /// [StoreWriter::discard](crate::StoreWriter::discard) ends its writer and discards it.
    pub fn discard_run(&self, id: RunId) -> Result<(), StoreError> {
        self.inner.discard_unsaved(id)
    }
}

impl StoreWriter {
    /// End the writer of an unsaved run and discard the run ([Store::discard_run]): nothing of it is kept. Refused
    /// for a run not unsaved ([RunRefused::NotUnsaved]).
    pub fn discard(mut self) -> Result<(), StoreError> {
        let id = self.writer.id();
        if self.inner.unsaved.of(id).is_none_or(|u| u.is_saved()) {
            return Err(StoreError::Runs(RunRefused::NotUnsaved { run: id }));
        }
        self.end_as(crate::write::Ending::Aborted("discarded"), crate::close_waits::OnRefused::Lose)?;
        self.inner.discard_unsaved(id)
    }
}
