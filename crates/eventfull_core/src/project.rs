//! Why a call of the [Project](crate::Project) trait is refused.

use shrink_wrap::prelude::*;

use crate::entry::{EntryRef, FileId};
use crate::ids::{RunId, TrackId};

/// Why a call is refused; nothing is written.
#[derive_shrink_wrap(borrowed, owned(feature = "std"), derive(Debug, Clone, Copy, PartialEq, Eq, Hash), ww_repr = u4)]
pub enum Refusal {
    /// The call names something the project doesn't hold.
    Missing(Missing),
    /// The run began already.
    BeganAlready { run: RunId },
    /// The run is hidden.
    Hidden { run: RunId },
    /// The run is not hidden.
    NotHidden { run: RunId },
    /// A compact or a prune removed the run's bytes.
    Removed { run: RunId },
    /// A range on another clock than the track's.
    OtherClock { run: RunId, track: TrackId },
    /// Another process writes the run.
    WrittenElsewhere { run: RunId },
    /// A put of the run is shown.
    Shown { run: RunId },
    /// The entry has no inverse, or is undone already.
    NotUndoable { of: EntryRef },
    /// A list of the call is longer than its limit.
    TooMany,
    /// A session writes the run: it began or was reopened, and is not closed since.
    Open { run: RunId },
}

/// What a refused call names that the project doesn't hold.
#[derive_shrink_wrap(borrowed, owned(feature = "std"), derive(Debug, Clone, Copy, PartialEq, Eq, Hash), ww_repr = u4)]
pub enum Missing {
    Run(RunId),
    Track { run: RunId, track: TrackId },
    Entry(EntryRef),
    File(FileId),
}
