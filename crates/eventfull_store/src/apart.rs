//! Lanes per project: a track's layers kept apart by the project they come from.
//!
//! A project that attaches others ([Store::attach](crate::Store::attach)) shows the same track of each in one track:
//! their layers merge, the newest owning its reach. A view comparing projects keeps the layers of the projects it
//! names apart instead: each such project's layers of a track are a part of their own, merged on read as that
//! project's reruns are, and every other project's layers are the part none ([Layer::part]). Each part reads as a
//! track of its own ([Timeline::lane](crate::Timeline::lane)), keyed by a [LaneTrack].

use std::collections::BTreeSet;

use eventfull_core::{Layer, ProjectId, TrackId};

/// The projects whose layers a view keeps apart, each a part of its own.
pub type Apart = BTreeSet<ProjectId>;

/// A track as one part of a view reads it: its identity and the project whose layers it takes alone; none takes the
/// layers of every project not kept apart.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct LaneTrack {
    /// The track's identity.
    pub track: TrackId,
    /// The project kept apart whose layers it reads; none for the others'.
    pub project: Option<ProjectId>,
}

impl LaneTrack {
    /// `track` with the layers of every project not kept apart: a view keeping none apart reads only these.
    pub const fn of(track: TrackId) -> Self {
        Self { track, project: None }
    }

    /// `track` with the layers of `project` alone, kept apart.
    pub const fn apart(track: TrackId, project: ProjectId) -> Self {
        Self { track, project: Some(project) }
    }

    /// `track` in the part `layer` lies in.
    pub fn of_layer(track: TrackId, layer: &Layer, apart: &Apart) -> Self {
        Self { track, project: layer.part(apart) }
    }
}

impl From<TrackId> for LaneTrack {
    fn from(track: TrackId) -> Self {
        Self::of(track)
    }
}
