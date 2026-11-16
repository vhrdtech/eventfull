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

/// The version of the journal's format a writer names in [JournalKind::Format].
pub const JOURNAL_FORMAT: u32 = 1;

/// What a journal entry records.
#[derive_shrink_wrap(owned(feature = "std"), derive(Debug, Clone, PartialEq, Eq), ww_repr = u4)]
pub enum JournalKind<'i> {
    /// The first entry of every run of a journal file: the format of the entries after it ([JOURNAL_FORMAT]).
    Format { version: u32 },
    /// A writer began the result. A result id is its run record's hash, so a deterministic rerun after the result
    /// was collected starts it again: a later start makes it live again.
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
    /// The files of a deleted result were removed on request though the results `by` still read it: they are not
    /// rebuildable any more. A [JournalKind::Collected] entry naming it follows.
    Forced { result: ResultId, by: RefVec<'i, ResultId> },
    /// Part of the merged state of every journal of the root, written by gc before it drops the files it merged:
    /// pointers and results with the stamps of the entries that set them.
    Snapshot {
        pointers: RefVec<'i, PointerState<'i>>,
        results: RefVec<'i, ResultState>,
    },
}

/// Which entry set a pointer or a result's status: of two, the larger wins.
#[derive_shrink_wrap(borrowed, owned(feature = "std"), derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash))]
pub struct JournalStamp {
    pub lamport: u64,
    pub session: u64,
    /// The entry's place in its session's journal.
    pub seq: u64,
}

/// A track's current pointer in a [JournalKind::Snapshot].
#[derive_shrink_wrap(owned(feature = "std"), derive(Debug, Clone, PartialEq, Eq))]
pub struct PointerState<'i> {
    pub track: TrackId,
    pub stamp: JournalStamp,
    pub layers: RefVec<'i, Layer>,
}

/// A result's status in a [JournalKind::Snapshot].
#[derive_shrink_wrap(borrowed, owned(feature = "std"), derive(Debug, Clone, Copy, PartialEq, Eq))]
pub struct ResultState {
    pub result: ResultId,
    pub stamp: JournalStamp,
    pub status: ResultStatus,
}

/// Where a result stands in the journal.
#[derive_shrink_wrap(borrowed, owned(feature = "std"), derive(Debug, Clone, Copy, PartialEq, Eq, Hash), ww_repr = u4)]
pub enum ResultStatus {
    Live,
    Deleted,
    Collected,
}

/// One layer of a current pointer: a result, over a range or over everything it holds.
#[derive_shrink_wrap(borrowed, owned(feature = "std"), derive(Debug, Clone, Copy, PartialEq, Eq, Hash))]
pub struct Layer {
    pub result: ResultId,
    pub range: Option<ClockSpan>,
}
