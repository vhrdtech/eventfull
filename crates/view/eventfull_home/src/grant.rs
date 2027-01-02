//! What a window on another PC may see and do.

use std::collections::BTreeSet;

use eventfull_core::TrackId;
use eventfull_marks_api::May;

/// What one window may see and do. The default is nothing, and what is not named here is not allowed.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Grant {
    /// The lanes, and their items.
    pub lanes: LanesGranted,
    /// The runs that show in those lanes; of every lane, each run.
    pub runs: RunsGranted,
    /// Markers, comments, clips.
    pub user: UserGranted,
    /// Questions. They read the whole project, so they are allowed only beside [is_whole](Self::is_whole).
    pub questions: bool,
    /// Requests to the application, which judges each by itself.
    pub call: bool,
}

/// The lanes of a [Grant].
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub enum LanesGranted {
    /// None.
    #[default]
    None,
    /// Those of these tracks. To the window there are no others: no list, count, map or refusal tells of one.
    /// News may say that one of them moved when a run has it that shows nowhere; the run is not named.
    Only(BTreeSet<TrackId>),
    /// Every one.
    All,
}

/// The runs of a [Grant].
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum RunsGranted {
    /// None: the window does not see what its lanes are made of.
    #[default]
    None,
    /// Where each shows.
    Bare,
    /// What each was made from, too. Where only some lanes are granted that is its producer and the time it covers,
    /// never its settings or what it read.
    WithRecords,
}

/// The user items of a [Grant].
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum UserGranted {
    /// None.
    #[default]
    None,
    /// Those that are about granted lanes alone, in every place that they name.
    OfLanes,
    /// Every one.
    All,
}

impl Grant {
    /// Everything, as for a member of the household.
    pub fn everything() -> Self {
        Self {
            lanes: LanesGranted::All,
            runs: RunsGranted::WithRecords,
            user: UserGranted::All,
            questions: true,
            call: true,
        }
    }

    /// Whether it allows nothing at all.
    pub fn is_nothing(&self) -> bool {
        *self == Self::default()
    }

    /// Whether the window may see all of the project.
    pub fn is_whole(&self) -> bool {
        self.lanes == LanesGranted::All && self.runs == RunsGranted::WithRecords && self.user == UserGranted::All
    }

    /// What the window is told that it may do.
    pub fn may(&self) -> May {
        May { question: self.questions && self.is_whole(), call: self.call }
    }

    /// Whether the lanes of `track` are granted.
    pub fn has(&self, track: TrackId) -> bool {
        match &self.lanes {
            LanesGranted::None => false,
            LanesGranted::Only(tracks) => tracks.contains(&track),
            LanesGranted::All => true,
        }
    }

    /// Whether some lanes are not granted.
    pub(crate) fn is_narrow(&self) -> bool {
        self.lanes != LanesGranted::All
    }
}
