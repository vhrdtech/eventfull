//! The store journal (R2): what belongs to one result root and travels only with its results.
//!
//! Current pointer layers set by producers, run start and finish times, deletions and gc. User edits are in the user
//! log ([Op](crate::Op)); a journal never names a result its root doesn't hold.

use shrink_wrap::prelude::*;

use crate::ids::{ResultId, TrackId};
use eventfull_time::{ClockSpan, Tick};

/// One entry of a store journal. `wall` is nanoseconds since the Unix epoch on the writing machine.
///
/// Every session writes its own journal file; readers merge them. `lamport` is larger than that of every entry the
/// writing session had read when it wrote this one, so of two pointer changes of one track the one with the larger
/// `(lamport, session, place in its file)` wins on every machine.
#[derive_shrink_wrap(owned(feature = "std"), derive(Debug, Clone, PartialEq, Eq))]
pub struct JournalEntry<'i> {
    pub wall: Tick,
    pub lamport: u64,
    pub kind: JournalKind<'i>,
}

/// What a journal entry records.
#[derive_shrink_wrap(owned(feature = "std"), derive(Debug, Clone, PartialEq, Eq), ww_repr = u4)]
pub enum JournalKind<'i> {
    /// A writer began the result.
    Started { result: ResultId },
    /// The result's finish record is written.
    Finished { result: ResultId, complete: bool },
    /// The layers of the current pointer of each of `tracks` (track identities), oldest first; the newest layer wins
    /// over its range (Q8). No layers: the tracks have no current result.
    SetPointer {
        tracks: RefVec<'i, TrackId>,
        layers: RefVec<'i, Layer>,
    },
    /// The result is deleted: gc may remove its files once no pointer layer and no input of a result not deleted
    /// names it.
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
