//! What is kept of the store between asks, and what moved since.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use eventfull_core::{ActorDefOwned, EntryRef, Layer, ProjectId, ProjectState, RunId, TouchedTracks, TrackId, UserItemOwned};
use eventfull_marks_api::limits::MOVED_MAX;
use eventfull_marks_api::{At, MovedOwned, NewsOwned, RunMovedOwned, SessionId};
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

/// The state of a project at one version, taken once for all asks of it.
#[derive(Debug)]
pub(crate) struct Facts {
    pub version: u64,
    pub state: ProjectState,
    /// The layers of each track, the oldest first
    pub layers: BTreeMap<TrackId, Vec<Layer>>,
    /// Every user item with the entry that last changed it, by id, its clocks as views name them
    pub items: BTreeMap<EntryRef, (UserItemOwned, EntryRef)>,
}

impl Facts {
    pub fn actor(&self, id: eventfull_core::ActorId) -> Option<&ActorDefOwned> {
        self.state.actors.get(&id)
    }
}

pub(crate) struct Known {
    changes: Subscription,
    /// The one used last is the last
    catalogues: Vec<Catalogue>,
    facts: Option<Arc<Facts>>,
    moves: Moves,
}

impl Known {
    pub fn of(store: &Store) -> Self {
        Self {
            changes: store.subscribe(),
            catalogues: Vec::new(),
            facts: None,
            moves: Moves::default(),
        }
    }

    pub fn on_change(&self, wake: Arc<dyn Fn() + Send + Sync>) {
        self.changes.on_change(move || wake());
    }

    /// Takes in what changed in `store`.
    pub fn catch_up(&mut self, store: &Store) {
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

    /// The state at the version now. None when it moved meanwhile.
    pub fn facts(&mut self, store: &Store) -> Result<Option<Arc<Facts>>, StoreError> {
        let project = store.project();
        let version = project.version();
        if let Some(facts) = self.facts.as_ref().filter(|f| f.version == version) {
            return Ok(Some(Arc::clone(facts)));
        }
        let tracks = self.tracks(store, &[])?;
        let names = tracks.clock_graph().names();
        let items = project.user_items().into_iter().map(|(item, changed)| (item.id, (names.shown_item(item), changed)));
        let layers = store.all_layers();
        let facts = Arc::new(Facts { version, items: items.collect(), state: project.state(), layers });
        if project.version() != version {
            return Ok(None);
        }
        self.facts = Some(Arc::clone(&facts));
        Ok(Some(facts))
    }
}

/// Version `version` in session `session`.
pub(crate) fn at(session: SessionId, version: u64) -> At {
    At { session, version }
}
