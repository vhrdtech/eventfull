//! What is kept of the store between asks, and what moved since.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use eventfull_core::{ActorDefOwned, EntryRef, ProjectId, ProjectState, RunId, TouchedTracks, TrackId, UserItemOwned};
use eventfull_marks_api::limits::MOVED_MAX;
use eventfull_marks_api::{At, MovedOwned, NewsOwned, RunMovedOwned, SessionId};
use eventfull_store::{Apart, Catalogue, Change, Store, StoreError, Subscription, Tracks};

/// The sets of projects kept apart whose tracks are held at once. The one longest unused goes.
const CATALOGUES_MAX: usize = 8;

/// What moved since the last look.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Moves {
    tracks: BTreeSet<TrackId>,
    /// Any track may have moved
    any: bool,
    runs: BTreeSet<RunId>,
    lanes: bool,
    project: bool,
}

impl Moves {
    fn add(&mut self, change: &Change) {
        match change {
            // its items may be elsewhere now, whichever tracks it has
            Change::Run { run, .. } => {
                self.runs.insert(*run);
                (self.any, self.lanes) = (true, true);
            }
            Change::Track { track, .. } => _ = self.tracks.insert(*track),
            Change::Covered { .. } => self.any = true,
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
        self.runs.extend(other.runs);
        self.any |= other.any;
        self.lanes |= other.lanes;
        self.project |= other.project;
    }

    /// Whether nothing moved.
    pub fn is_none(&self) -> bool {
        *self == Self::default()
    }

    /// They as news of version `at`.
    pub fn news(&self, at: At) -> NewsOwned {
        let tracks = if self.any || self.tracks.len() > MOVED_MAX {
            MovedOwned::Any
        } else {
            MovedOwned::Of(self.tracks.iter().copied().collect())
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
        let facts = Arc::new(Facts { version, items: items.collect(), state: project.state() });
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
