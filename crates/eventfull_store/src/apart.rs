//! Lanes per project: a track's layers kept apart by the project they come from.
//!
//! A project that attaches others ([Store::attach](crate::Store::attach)) shows the same track of each in one track:
//! their layers merge, the newest owning its reach. A view comparing projects keeps the layers of the projects it
//! names apart instead: each such project's layers of a track are a part of their own, merged on read as that
//! project's reruns are, and every other project's layers are the part none ([Layer::part]). Each part reads as a
//! track of its own ([Timeline::lane](crate::Timeline::lane)), keyed by a [LaneTrack].

use std::collections::BTreeSet;

use eventfull_core::{Layer, ProjectId, RunId, TrackId};

/// The projects whose layers a view keeps apart, each a part of its own, in the order they were kept apart: a
/// project's id is random (TRK-21), so a stable lane order needs this order, never the id's.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Apart(Vec<ProjectId>);

impl Apart {
    /// No projects kept apart.
    pub fn new() -> Self {
        Self::default()
    }

    /// Whether `project` is kept apart.
    pub fn contains(&self, project: &ProjectId) -> bool {
        self.0.contains(project)
    }

    /// Whether no project is kept apart.
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    /// How many projects are kept apart.
    pub fn len(&self) -> usize {
        self.0.len()
    }

    /// The projects kept apart, in the order they were.
    pub fn iter(&self) -> impl ExactSizeIterator<Item = ProjectId> + '_ {
        self.0.iter().copied()
    }

    /// Where `project` sorts among the projects kept apart, the order they were kept apart in; none when it is not
    /// one of them. A lane's tie-break among a track's parts reads this, never `project`'s own bytes (TRK-21).
    pub fn rank(&self, project: ProjectId) -> Option<usize> {
        self.0.iter().position(|p| *p == project)
    }

    /// `self` as the plain set [Layer::part] and the model's reads take: membership alone, its order dropped.
    pub(crate) fn as_set(&self) -> BTreeSet<ProjectId> {
        self.0.iter().copied().collect()
    }
}

impl FromIterator<ProjectId> for Apart {
    fn from_iter<I: IntoIterator<Item = ProjectId>>(iter: I) -> Self {
        let mut v = Vec::new();
        for p in iter {
            if !v.contains(&p) {
                v.push(p);
            }
        }
        Self(v)
    }
}

impl<const N: usize> From<[ProjectId; N]> for Apart {
    fn from(projects: [ProjectId; N]) -> Self {
        projects.into_iter().collect()
    }
}

/// A track as one part of a view reads it: its identity and the project whose layers it takes alone; none takes the
/// layers of every project not kept apart.
///
/// A run pins it to that run alone, read in place of its merged layers (TRK-23): a lane's own ask is never pinned,
/// only a layer drawn over it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct LaneTrack {
    /// The track's identity.
    pub track: TrackId,
    /// The project kept apart whose layers it reads; none for the others'.
    pub project: Option<ProjectId>,
    /// The run it is pinned to, read alone; none for its merged layers.
    pub run: Option<RunId>,
}

impl LaneTrack {
    /// `track` with the layers of every project not kept apart: a view keeping none apart reads only these.
    pub const fn of(track: TrackId) -> Self {
        Self { track, project: None, run: None }
    }

    /// `track` with the layers of `project` alone, kept apart.
    pub const fn apart(track: TrackId, project: ProjectId) -> Self {
        Self { track, project: Some(project), run: None }
    }

    /// `track` in the part `layer` lies in.
    pub fn of_layer(track: TrackId, layer: &Layer, apart: &Apart) -> Self {
        Self { track, project: layer.part(&apart.as_set()), run: None }
    }

    /// `self` pinned to `run` alone, read in place of its merged layers (TRK-23).
    pub const fn pinned(self, run: RunId) -> Self {
        Self { run: Some(run), ..self }
    }
}

impl From<TrackId> for LaneTrack {
    fn from(track: TrackId) -> Self {
        Self::of(track)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Two projects kept apart whose ids sort the other way than they were: `Apart` iterates and ranks them in the
    /// order they were kept apart, never by the ids' own bytes (TRK-21).
    #[test]
    fn apart_keeps_insert_order_not_project_id_order() {
        let (first, second) = (ProjectId([1; 16]), ProjectId([9; 16]));
        assert!(first < second, "the second kept apart must sort after the first by raw id for this test to matter");

        let apart = Apart::from([second, first]);

        assert_eq!(apart.iter().collect::<Vec<_>>(), [second, first], "insert order wins over the id's own bytes");
        assert_eq!(apart.rank(second), Some(0));
        assert_eq!(apart.rank(first), Some(1));
    }
}
