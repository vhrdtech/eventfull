//! The entries of the store journal: current pointer layers, run start and finish times, deletions and gc. They are
//! the store's own, outside eventfull_core's contract.

use shrink_wrap::prelude::*;

use eventfull_core::{RunId, TrackId};
use eventfull_time::{ClockSpan, Tick};

/// One entry of a store journal. `wall` is nanoseconds since the Unix epoch on the writing machine.
///
/// Every session writes its own journal file; readers merge them. `lamport` is larger than that of every entry the
/// writing session had read when it wrote this one, so of two pointer changes of one track the one with the larger
/// `(lamport, session, place in its file)` wins on every machine.
#[derive_shrink_wrap(owned, derive(Debug, Clone, PartialEq, Eq))]
pub struct JournalEntry<'i> {
    pub wall: Tick,
    pub lamport: u64,
    pub kind: JournalKind<'i>,
}

/// The item path the journal's track names: [JournalEntry], this module's type.
pub const JOURNAL_ENTRY_PATH: &str = "JournalEntry";

/// The version of the journal's format a writer names in [JournalKind::Format].
pub const JOURNAL_FORMAT: u32 = 1;

/// What a journal entry records.
#[derive_shrink_wrap(owned, derive(Debug, Clone, PartialEq, Eq), ww_repr = u4)]
pub enum JournalKind<'i> {
    /// The first entry of every run of a journal file: the format of the entries after it ([JOURNAL_FORMAT]).
    Format { version: u32 },
    /// A writer began the run. A run id is its run record's hash, so a deterministic rerun after the run
    /// was collected starts it again: a later start makes it live again.
    Started { run: RunId },
    /// The run's finish record is written.
    Finished { run: RunId, complete: bool },
    /// The layers of the current pointer of each of `tracks` (track identities), oldest first; the newest layer wins
    /// over its range (Q8). No layers: the tracks have no current run.
    SetPointer {
        tracks: RefVec<'i, TrackId>,
        layers: RefVec<'i, Layer>,
    },
    /// The run is deleted: gc may remove its files once no pointer layer and no input of a run not deleted
    /// names it.
    Deleted { run: RunId },
    /// gc removed the files of these deleted runs.
    Collected { runs: RefVec<'i, RunId> },
    /// The files of a deleted run were removed on request though the runs `by` still read it: they are not
    /// rebuildable any more. A [JournalKind::Collected] entry naming it follows.
    Forced { run: RunId, by: RefVec<'i, RunId> },
    /// Part of the merged state of every journal of the root, written by gc before it drops the files it merged:
    /// pointers and runs with the stamps of the entries that set them.
    Snapshot {
        pointers: RefVec<'i, PointerState<'i>>,
        runs: RefVec<'i, RunState>,
    },
    /// The ticks a finished run's items take, written by the store with [JournalKind::Finished]: what its run record
    /// covers, and per clock the span from the first item's start to past the latest end. A reader bounds a missing
    /// run's hole by it once the run's files are gone.
    Extent {
        run: RunId,
        covers: Option<ClockSpan>,
        spans: RefVec<'i, ClockSpan>,
    },
    /// Part of the merged state written by gc beside [JournalKind::Snapshot]: each run's start, finish and extent
    /// as the entries that recorded them, with their stamps.
    Times { runs: RefVec<'i, RunTimes<'i>> },
    /// A straighten wrote run `into` from runs `of`: a run and its backfill runs. Written when the straighten
    /// completes, and kept by gc while `into` is not collected: a reference to an item of `of` resolves through it
    /// and `into`'s origin tracks, also once `of` is collected.
    Straightened { into: RunId, of: RefVec<'i, RunId> },
}

/// A run's times in a [JournalKind::Times]: the stamps of the entries that started and finished it, and its extent.
#[derive_shrink_wrap(owned, derive(Debug, Clone, PartialEq, Eq))]
pub struct RunTimes<'i> {
    pub run: RunId,
    pub started: Option<JournalStamp>,
    pub finished: Option<JournalStamp>,
    pub extent: Option<RunExtent<'i>>,
}

/// A run's [JournalKind::Extent] and the stamp of the entry that recorded it.
#[derive_shrink_wrap(owned, derive(Debug, Clone, PartialEq, Eq))]
pub struct RunExtent<'i> {
    pub stamp: JournalStamp,
    pub covers: Option<ClockSpan>,
    pub spans: RefVec<'i, ClockSpan>,
}

/// Which entry set a pointer or a run's status: of two, the larger wins.
#[derive_shrink_wrap(borrowed, owned, derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash))]
pub struct JournalStamp {
    pub lamport: u64,
    pub session: u64,
    /// The entry's place in its session's journal.
    pub seq: u64,
}

/// A track's current pointer in a [JournalKind::Snapshot].
#[derive_shrink_wrap(owned, derive(Debug, Clone, PartialEq, Eq))]
pub struct PointerState<'i> {
    pub track: TrackId,
    pub stamp: JournalStamp,
    pub layers: RefVec<'i, Layer>,
}

/// A run's status in a [JournalKind::Snapshot].
#[derive_shrink_wrap(borrowed, owned, derive(Debug, Clone, Copy, PartialEq, Eq))]
pub struct RunState {
    pub run: RunId,
    pub stamp: JournalStamp,
    pub status: RunStatus,
}

/// Where a run stands in the journal.
#[derive_shrink_wrap(borrowed, owned, derive(Debug, Clone, Copy, PartialEq, Eq, Hash), ww_repr = u4)]
pub enum RunStatus {
    Live,
    Deleted,
    Collected,
}

/// One layer of a current pointer: a run, over a range or over everything it holds.
#[derive_shrink_wrap(borrowed, owned, derive(Debug, Clone, Copy, PartialEq, Eq, Hash))]
pub struct Layer {
    pub run: RunId,
    pub range: Option<ClockSpan>,
}

#[cfg(test)]
mod tests {
    use super::*;
    use eventfull_core::{ClockKey, ClockSpan, Tick, TickSpan};

    fn run(n: u8) -> RunId {
        RunId { record: [n; 16], nonce: u64::from(n) << 40 }
    }

    fn span(a: i64, b: i64) -> TickSpan {
        TickSpan::new(Tick(a), Tick(b)).expect("start <= end")
    }

    fn rt(value: &JournalEntryOwned) {
        let bytes = value.to_ww_bytes_owned().expect("encodes");
        let back = JournalEntryOwned::from_ww_bytes_owned(&bytes).expect("decodes");
        assert_eq!(&back, value);
        assert_eq!(back.to_ww_bytes_owned().expect("encodes again"), bytes, "one encoding per value");
    }

    #[test]
    fn journal() {
        let entries = [
            JournalKindOwned::Started { run: run(1) },
            JournalKindOwned::Finished { run: run(1), complete: true },
            JournalKindOwned::SetPointer {
                tracks: vec![TrackId(5), TrackId(6)],
                layers: vec![
                    Layer { run: run(1), range: None },
                    Layer {
                        run: run(2),
                        range: Some(ClockSpan { clock: ClockKey(1), span: span(5, 9) }),
                    },
                ],
            },
            JournalKindOwned::Deleted { run: run(0) },
            JournalKindOwned::Collected { runs: vec![run(0), run(3)] },
            JournalKindOwned::Format { version: JOURNAL_FORMAT },
            JournalKindOwned::Snapshot {
                pointers: vec![PointerStateOwned {
                    track: TrackId(5),
                    stamp: JournalStamp { lamport: 3, session: 9, seq: 4 },
                    layers: vec![Layer { run: run(1), range: None }],
                }],
                runs: vec![RunState {
                    run: run(2),
                    stamp: JournalStamp { lamport: 2, session: 9, seq: 1 },
                    status: RunStatus::Deleted,
                }],
            },
        ];
        for kind in entries {
            rt(&JournalEntryOwned { wall: Tick(1_763_200_000_000_000_000), lamport: 7, kind });
        }
    }
}
