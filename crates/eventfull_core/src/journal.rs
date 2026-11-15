//! The store journal (R2): what belongs to one result root and travels only with its results.
//!
//! Current pointer layers set by producers, run start and finish times, deletions and gc. User edits are in the user
//! log ([Op](crate::Op)); a journal never names a result its root doesn't hold.

use shrink_wrap::prelude::*;

use crate::ids::{ResultId, TrackId};
use eventfull_time::{ClockSpan, Tick};

/// One entry of a store journal. `wall` is nanoseconds since the Unix epoch on the writing machine.
#[derive_shrink_wrap(owned(feature = "std"), derive(Debug, Clone, PartialEq, Eq))]
pub struct JournalEntry<'i> {
    pub wall: Tick,
    pub kind: JournalKind<'i>,
}

/// What a journal entry records.
#[derive_shrink_wrap(owned(feature = "std"), derive(Debug, Clone, PartialEq, Eq), ww_repr = u4)]
pub enum JournalKind<'i> {
    /// A writer began the result.
    Started { result: ResultId },
    /// The result's finish record is written.
    Finished { result: ResultId, complete: bool },
    /// The layers of a track identity's current pointer, oldest first; the newest layer wins over its range (Q8).
    SetPointer { track: TrackId, layers: RefVec<'i, Layer> },
    /// The result is deleted: no pointer layer names it any more, gc may remove its files.
    Deleted { result: ResultId },
    /// gc removed the files of these deleted results.
    Collected { results: RefVec<'i, ResultId> },
}

/// One layer of a current pointer: a result, over a range or over everything it holds.
#[derive_shrink_wrap(borrowed, owned(feature = "std"), derive(Debug, Clone, Copy, PartialEq, Eq, Hash))]
pub struct Layer {
    pub result: ResultId,
    pub range: Option<ClockSpan>,
}
