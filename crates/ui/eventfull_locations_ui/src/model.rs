//! What the widget draws: each location with its state and its projects, filled by the app every frame.

use std::path::PathBuf;

use eventfull_locations::{LocationId, LocationState};
use exact_units::Bytes;
use exact_units::origins::UnixSecs;

/// What the widget draws: the locations, base first, as [`Locations::states`](eventfull_locations::Locations::states)
/// lists them, each with its projects.
#[derive(Debug, Clone)]
pub struct LocationsModel {
    /// The locations, base first.
    pub locations: Vec<LocationRow>,
    /// Now, for the age of each project.
    pub now: UnixSecs<i64>,
    /// The free space a location keeps for new projects
    /// ([`Locations::free_min`](eventfull_locations::Locations::free_min)): below it, its bar is in the warning tone.
    pub free_min: Bytes<u64>,
    /// Why the app takes no new location now, which turns Add off; none while it takes one.
    pub add_off: Option<String>,
}

/// A location: its state and the projects the app found in it.
#[derive(Debug, Clone)]
pub struct LocationRow {
    /// Its state: online or why not, free space, the size of its drive, whether new projects go to it.
    pub state: LocationState,
    /// Its projects, in the order shown.
    pub projects: Vec<ProjectRow>,
}

/// A project in a location.
#[derive(Debug, Clone)]
pub struct ProjectRow {
    /// Its path relative to the location's folder: it names the project in an [`Intent`](crate::Intent).
    pub path: PathBuf,
    /// The name shown.
    pub name: String,
    /// What it takes on its drive, where that was measured.
    pub size: Option<Bytes<u64>>,
    /// When it last changed, where that reads.
    pub changed: Option<UnixSecs<i64>>,
    /// Why the app holds it where it is now (open in a session, say), which turns Move off; none while it may move.
    pub held: Option<String>,
    /// Its move, while one runs.
    pub moving: Option<MoveRow>,
    /// How its last move ended, where it did not finish.
    pub ended: Option<MoveEnded>,
}

/// A running move: the snapshot of its progress the app copies in each frame.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MoveRow {
    /// The location it moves to.
    pub to: LocationId,
    /// The step it took last, in words; none before the first.
    pub step: Option<String>,
    /// The bytes copied so far.
    pub done: Bytes<u64>,
    /// The bytes it copies in all.
    pub total: Bytes<u64>,
    /// Whether a cancel is still honoured: a move whose copy is placed finishes by itself.
    pub cancellable: bool,
}

/// How a move ended that did not finish.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MoveEnded {
    /// It failed; the project stayed where it was.
    Failed {
        /// The location it moved to.
        to: LocationId,
        /// Why.
        why: String,
    },
    /// It was cancelled; the project stayed where it was.
    Cancelled {
        /// The location it moved to.
        to: LocationId,
    },
}

impl LocationsModel {
    /// The location `id`; none for an id the model does not hold.
    pub fn location(&self, id: LocationId) -> Option<&LocationRow> {
        self.locations.iter().find(|l| l.state.location.id == id)
    }

    /// The name of the location `id`, or its id where the model does not hold it.
    pub(crate) fn name_of(&self, id: LocationId) -> String {
        self.location(id).map_or_else(|| id.to_string(), |l| l.state.location.name.clone())
    }
}

impl LocationRow {
    /// The projects' sizes summed: those measured.
    pub fn projects_size(&self) -> Bytes<u64> {
        Bytes::new(self.projects.iter().filter_map(|p| p.size).map(Bytes::get).sum())
    }
}
