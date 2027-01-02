//! What is kept of the store between asks, and what moved since.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use eventfull_core::{ActorDefOwned, ActorId, EntryRef, Layer, ProjectId, RunId, RunState, TouchedTracks, TrackId, UserItemOwned};
use eventfull_marks_api::limits::MOVED_MAX;
use eventfull_marks_api::{At, MovedOwned, NewsOwned, RunMovedOwned, RunStage, SessionId};
use eventfull_store::{Apart, Catalogue, Change, Store, StoreError, Subscription, Tracks};

use crate::grant::{Grant, LanesGranted, RunsGranted, UserGranted};

/// The sets of projects kept apart whose tracks are held at once. The one longest unused goes.
const CATALOGUES_MAX: usize = 8;

/// What moved since the last look.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Moves {
    /// By entries, whatever run they show
    tracks: BTreeSet<TrackId>,
    /// By what runs got
    written: BTreeSet<(TrackId, RunId)>,
    /// Any track may have moved
    any: bool,
    runs: BTreeSet<RunId>,
    /// Runs of which any track may have moved
    of_runs: BTreeSet<RunId>,
    lanes: bool,
    project: bool,
}

impl Moves {
    fn add(&mut self, change: &Change) {
        match change {
            // its items may be elsewhere now, whichever tracks it has
            Change::Run { run, .. } => {
                self.runs.insert(*run);
                self.of_runs.insert(*run);
                self.lanes = true;
            }
            Change::Track { run, track, .. } => _ = self.written.insert((*track, *run)),
            Change::Covered { run } => _ = self.of_runs.insert(*run),
            Change::Project { tracks, .. } => {
                self.project = true;
                match tracks {
                    TouchedTracks::Named(tracks) => self.tracks.extend(tracks),
                    TouchedTracks::All => self.any = true,
                }
            }
        }
    }

    /// Takes in those of `other`.
    pub fn join(&mut self, other: Self) {
        self.tracks.extend(other.tracks);
        self.written.extend(other.written);
        self.runs.extend(other.runs);
        self.of_runs.extend(other.of_runs);
        self.any |= other.any;
        self.lanes |= other.lanes;
        self.project |= other.project;
    }

    /// Anything may have moved.
    pub(crate) fn any() -> Self {
        Self { any: true, lanes: true, project: true, ..Self::default() }
    }

    /// Those that a window with `grant` may know of, where the tracks have the layers `shown`.
    pub(crate) fn seen_by(&self, grant: &Grant, shown: &BTreeMap<TrackId, Vec<Layer>>) -> Self {
        let mut seen = self.clone();
        if let LanesGranted::Only(granted) = &grant.lanes {
            // a run that shows in none of its lanes is none of its business, whatever tracks it has
            let of_run = |run: RunId| {
                granted
                    .iter()
                    .copied()
                    .filter(move |t| shown.get(t).is_some_and(|l| l.iter().any(|l| l.run == run)))
            };
            seen.tracks.retain(|t| granted.contains(t));
            seen.written.retain(|(t, run)| of_run(*run).any(|of| of == *t));
            seen.tracks.extend(self.of_runs.iter().flat_map(|run| of_run(*run)));
            if std::mem::take(&mut seen.any) {
                seen.tracks.extend(granted);
            }
            seen.runs.retain(|run| of_run(*run).next().is_some());
            seen.of_runs.clear();
        } else if grant.lanes == LanesGranted::None {
            seen = Self {
                runs: self.runs.clone(),
                project: self.project,
                ..Self::default()
            };
        }
        if grant.runs == RunsGranted::None || grant.lanes == LanesGranted::None {
            seen.runs.clear();
        }
        let is_lane = seen.any || !seen.tracks.is_empty() || !seen.written.is_empty() || !seen.of_runs.is_empty();
        seen.lanes &= is_lane;
        // without the right to every user item, one on no lane is not told of
        seen.project &= is_lane || grant.user == UserGranted::All;
        seen
    }

    /// Whether nothing moved.
    pub fn is_none(&self) -> bool {
        *self == Self::default()
    }

    /// They as news of version `at`.
    pub fn news(&self, at: At) -> NewsOwned {
        let moved: BTreeSet<TrackId> = self.tracks.iter().copied().chain(self.written.iter().map(|(t, _)| *t)).collect();
        let tracks = if self.any || !self.of_runs.is_empty() || moved.len() > MOVED_MAX {
            MovedOwned::Any
        } else {
            MovedOwned::Of(moved.into_iter().collect())
        };
        let runs = if self.runs.len() > MOVED_MAX {
            RunMovedOwned::Any
        } else {
            RunMovedOwned::Of(self.runs.iter().copied().collect())
        };
        NewsOwned { at, tracks, runs, lanes: self.lanes, project: self.project }
    }
}

/// What a list says of a run, of all that the project knows of it.
#[derive(Debug, Clone, Copy)]
pub(crate) struct RunFacts {
    pub began: u64,
    /// How it stands unless it is written now
    pub stage: RunStage,
    pub hidden: bool,
    pub removed: bool,
}

impl RunFacts {
    fn of(run: &RunState) -> Self {
        let stage = match run {
            r if r.recovered => RunStage::Recovered,
            r if r.aborted => RunStage::Aborted,
            r if r.is_closed() => RunStage::Closed,
            _ => RunStage::Left,
        };
        Self {
            began: run.began,
            stage,
            hidden: run.hidden,
            removed: run.removed,
        }
    }
}

pub(crate) type UserItems = BTreeMap<EntryRef, (UserItemOwned, EntryRef)>;

/// The user items of a project.
#[derive(Debug)]
pub(crate) struct UserFacts {
    /// Each with the entry that last changed it, by id, its clocks as views name them
    pub items: UserItems,
    pub actors: BTreeMap<ActorId, ActorDefOwned>,
}

pub(crate) type Runs = BTreeMap<RunId, RunFacts>;
/// The layers of each track, the oldest first.
pub(crate) type Layers = BTreeMap<TrackId, Vec<Layer>>;

/// What was taken of a project at one version, for all asks of it that need it.
#[derive(Debug)]
struct Taken<T>(Option<(u64, Arc<T>)>);

impl<T> Taken<T> {
    /// It at `version`, taken now unless it was before; None when the project moved meanwhile.
    fn at<E>(&mut self, store: &Store, version: u64, take: impl FnOnce() -> Result<T, E>) -> Result<Option<Arc<T>>, E> {
        if let Some((_, taken)) = self.0.as_ref().filter(|(at, _)| *at == version) {
            return Ok(Some(Arc::clone(taken)));
        }
        let taken = Arc::new(take()?);
        if store.project().version() != version {
            return Ok(None);
        }
        self.0 = Some((version, Arc::clone(&taken)));
        Ok(Some(taken))
    }
}

pub(crate) struct Known {
    changes: Subscription,
    /// Set by the store at a change after a look: a look compares every run, so none is made without need
    is_moved: Arc<AtomicBool>,
    /// The version at the last look
    looked_at: Option<u64>,
    /// The one used last is the last
    catalogues: Vec<Catalogue>,
    runs: Taken<Runs>,
    user: Taken<UserFacts>,
    layers: Taken<Layers>,
    moves: Moves,
}

impl Known {
    pub fn of(store: &Store) -> Self {
        let (changes, is_moved) = (store.subscribe(), Arc::new(AtomicBool::new(true)));
        let moved = Arc::clone(&is_moved);
        changes.on_change(move || moved.store(true, Ordering::Release));
        Self {
            changes,
            is_moved,
            looked_at: None,
            catalogues: Vec::new(),
            runs: Taken(None),
            user: Taken(None),
            layers: Taken(None),
            moves: Moves::default(),
        }
    }

    pub fn on_change(&self, wake: Arc<dyn Fn() + Send + Sync>) {
        self.changes.on_change(move || wake());
    }

    /// Takes in what changed in `store`.
    pub fn catch_up(&mut self, store: &Store) {
        // an entry counts before the store tells of it
        let version = store.project().version();
        if !self.is_moved.swap(false, Ordering::AcqRel) && self.looked_at == Some(version) {
            return;
        }
        self.looked_at = Some(version);
        let changes = self.changes.take();
        if changes.is_empty() {
            return;
        }
        for change in &changes {
            self.moves.add(change);
        }
        self.moves.lanes |= self.catalogues.iter().any(|c| c.structural(&changes));
        // one that does not read now is made anew by the next ask, which says why
        self.catalogues.retain_mut(|c| c.refresh(store, &changes).is_ok());
    }

    pub fn take_moves(&mut self) -> Moves {
        std::mem::take(&mut self.moves)
    }

    /// The tracks of `store`, the layers of the projects in `apart` on lanes of their own.
    pub fn tracks(&mut self, store: &Store, apart: &[ProjectId]) -> Result<Arc<Tracks>, StoreError> {
        let apart: Apart = apart.iter().copied().collect();
        let held = self.catalogues.iter().position(|c| *c.apart() == apart);
        let mut of = held.map_or_else(Catalogue::new, |at| self.catalogues.remove(at));
        of.set_apart(&apart);
        // also takes in what came from another PC since
        of.refresh(store, &[])?;
        let tracks = Arc::clone(of.tracks());
        self.catalogues.push(of);
        if self.catalogues.len() > CATALOGUES_MAX {
            self.catalogues.remove(0);
        }
        Ok(tracks)
    }

    /// The runs at `version`; None when the project is at another one.
    pub fn runs(&mut self, store: &Store, version: u64) -> Result<Option<Arc<Runs>>, StoreError> {
        let of = || store.project().with_state(|s| s.runs.iter().map(|(id, run)| (*id, RunFacts::of(run))).collect());
        self.runs.at(store, version, || Ok(of()))
    }

    /// The user items at `version`; None when the project is at another one.
    pub fn user(&mut self, store: &Store, version: u64) -> Result<Option<Arc<UserFacts>>, StoreError> {
        let tracks = self.tracks(store, &[])?;
        self.user.at(store, version, || {
            let names = tracks.clock_graph().names();
            let items = store.project().user_items().into_iter();
            Ok(UserFacts {
                items: items.map(|(item, changed)| (item.id, (names.shown_item(item), changed))).collect(),
                actors: store.project().with_state(|s| s.actors.clone()),
            })
        })
    }

    /// The layers at `version`; None when the project is at another one.
    pub fn layers(&mut self, store: &Store, version: u64) -> Result<Option<Arc<Layers>>, StoreError> {
        self.layers.at(store, version, || Ok(store.all_layers()))
    }
}

/// Version `version` in session `session`.
pub(crate) fn at(session: SessionId, version: u64) -> At {
    At { session, version }
}
