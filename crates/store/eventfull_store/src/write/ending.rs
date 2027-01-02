//! The end of a run: everything sealed, its chains closed, the facts of how it ended written.
//!
//! A close has three steps. The run's open chunks are sealed and its chains closed ([Shared::begin]); what its tracks have in memory
//! only is written to their folders ([ProjectInner::write_windows](crate::project::ProjectInner)); the facts of the close are written
//! ([Shared::finish]). Where the disk refuses the second, what the first one made is kept ([Begun]), and the next close goes on there.

use std::collections::BTreeMap;
use std::sync::Arc;
use std::sync::atomic::Ordering;

use eventfull_core::{RunId, TrackEndOwned, TrackId};
use ww_tape::CloseReason;

use super::{Ending, Parked, RunClosed, Shared, Slot, lock_slot};
use crate::chain::ClosedPiece;
use crate::close_waits::{CloseWaits, OnRefused};
use crate::error::{FirstError, Refused, StoreError};
use crate::input::LINEAGE_TRACK;

/// The pieces of each stream file, by its track.
type Streams = BTreeMap<TrackId, Vec<ClosedPiece>>;

/// What a closed run is, with the first failure of one of its tracks.
type Ended = (RunClosed, Option<StoreError>);

/// A run whose chains are closed, with no entry of its close yet.
pub(super) struct Begun {
    how: Said,
    close: CloseReason,
    streams: Streams,
    /// Where the tracks end, for the entry that says it
    ends: Vec<TrackEndOwned>,
    late: Option<Late>,
    failed: FirstError,
    /// False with a track whose handle is out or dead, whose last items go with it
    is_whole: bool,
}

/// The run late items went to.
enum Late {
    /// It has a window to write, with that of the run it is beside
    Begun(Arc<Shared>, Box<Begun>),
    /// With the first failure of one of its tracks
    Closed(Box<RunClosed>, Option<StoreError>),
}

/// An [Ending] kept between two tries.
#[derive(PartialEq, Eq)]
enum Said {
    Closed,
    Aborted(String),
    Recovered,
}

impl Said {
    fn ending(&self) -> Ending<'_> {
        match self {
            Self::Closed => Ending::Closed,
            Self::Aborted(why) => Ending::Aborted(why),
            Self::Recovered => Ending::Recovered,
        }
    }
}

impl From<Ending<'_>> for Said {
    fn from(how: Ending<'_>) -> Self {
        match how {
            Ending::Closed => Self::Closed,
            Ending::Aborted(why) => Self::Aborted(why.to_owned()),
            Ending::Recovered => Self::Recovered,
        }
    }
}

impl Shared {
    /// Seal everything, write the facts of `how` and close every chain with its reason. [Ending::Closed] is refused
    /// while a handle is out, and nothing changes; else a handle still out is left with what it sealed and refuses
    /// every later call.
    ///
    /// A track that fails to seal or to close keeps no other, nor the run, from closing: the first failure is told
    /// once the run is closed. Data that the disk refuses is dealt with as `on_refused` says.
    pub(crate) fn end(&self, how: Ending<'_>, on_refused: OnRefused) -> Result<RunClosed, StoreError> {
        let (done, failed) = self.end_whole(how, on_refused)?;
        failed.map_or(Ok(done), Err)
    }

    /// [Self::end], with the first failure of a track beside what the closed run is. An error alone says that the run
    /// is not closed: refused with nothing changed, its data refused by the disk ([StoreError::CloseWaits]), or its end not written.
    ///
    /// Of a run that waits, the first close said how it ends: `how` is not looked at.
    pub(super) fn end_whole(&self, how: Ending<'_>, on_refused: OnRefused) -> Result<Ended, StoreError> {
        let mut ending = self.ending.held(ENDING_HELD);
        let mut begun = match ending.take() {
            Some(begun) => begun,
            None => self.begin(how)?,
        };
        // minutes of a fast track may be in memory: the run reads on while they are written
        let windows = match self.project.write_windows(&self.runs_of(&begun), on_refused) {
            Ok(windows) => windows,
            Err(waits) => {
                self.wait_to_close(&begun);
                *ending = Some(begun);
                return Err(waits.into());
            }
        };
        self.waits.held(WAITS_HELD).clear();
        begun.failed.of(windows.failed.take().map_or(Ok(()), Err));
        let is_whole = begun.is_whole && windows.lost.is_empty();
        let done = self.finish(begun);
        drop(ending);
        self.is_ended(is_whole && matches!(done, Ok((_, None))));
        done.map(|(done, failed)| (RunClosed { lost: windows.lost, ..done }, failed))
    }

    /// Begin the close of a run with windows to write, if it is not begun, for the project's close, which writes those of every run at
    /// once: the runs to write, none for a run that is closed or has no folder. The next [Self::end] goes on from there.
    pub(crate) fn begin_to_end(&self, how: Ending<'_>) -> Result<Vec<RunId>, StoreError> {
        let mut ending = self.ending.held(ENDING_HELD);
        if ending.is_none() {
            let has_folders = self.runs_written().into_iter().any(|run| self.project.has_folders(run));
            if self.check_open().is_err() || !has_folders {
                return Ok(Vec::new());
            }
            *ending = Some(self.begin(how)?);
        }
        let begun = ending.as_ref().expect("begun above");
        self.wait_to_close(begun);
        Ok(self.runs_of(begun))
    }

    /// The run, and that of its late items, while no close is begun.
    pub(crate) fn runs_written(&self) -> Vec<RunId> {
        let late = self.backfill.held("no panic holds the backfill slot").as_ref().map(|late| late.id);
        std::iter::once(self.id).chain(late).collect()
    }

    /// Whether the run is closed for good; waits for a close under way.
    pub(crate) fn has_ended(&self) -> bool {
        let ending = self.ending.held(ENDING_HELD);
        ending.is_none() && self.check_open().is_err()
    }

    /// Whether the run's close is begun and waits until the disk takes the run's data.
    pub(crate) fn is_waiting(&self) -> bool {
        !self.waits.held(WAITS_HELD).is_empty()
    }

    /// What a close that the disk refused has left to write now; None where none waits.
    pub(crate) fn close_waits(&self) -> Option<CloseWaits> {
        let runs = self.waits.held(WAITS_HELD).clone();
        (!runs.is_empty()).then(|| CloseWaits { tracks: self.project.left_in_memory(&runs), runs })
    }

    fn wait_to_close(&self, begun: &Begun) {
        *self.waits.held(WAITS_HELD) = self.runs_of(begun);
    }

    /// The run, and that of its late items where it is not closed yet.
    fn runs_of(&self, begun: &Begun) -> Vec<RunId> {
        let late = begun.late.as_ref().and_then(|late| match late {
            Late::Begun(late, _) => Some(late.id),
            Late::Closed(..) => None,
        });
        std::iter::once(self.id).chain(late).collect()
    }

    /// [Self::end] of the run of late items: whole, as its run is not closed yet, or begun where it has a window to write too.
    fn begin_late(self: Arc<Self>, how: Ending<'_>) -> Result<Late, StoreError> {
        let begun = Box::new(self.begin(how)?);
        if self.project.has_folders(self.id) {
            return Ok(Late::Begun(self, begun));
        }
        let (done, late) = self.finish_late(*begun)?;
        Ok(Late::Closed(Box::new(done), late))
    }

    /// Finish the close of a run of late items; a failure of one of its tracks is told with the run's own.
    fn finish_late(&self, begun: Begun) -> Result<Ended, StoreError> {
        let is_whole = begun.is_whole;
        let done = self.finish(begun);
        self.is_ended(is_whole && matches!(done, Ok((_, None))));
        done
    }

    /// Say that the run is ended; `is_whole` where all it was handed is in files.
    fn is_ended(&self, is_whole: bool) {
        if is_whole {
            self.live.end_whole();
        }
        // marks of judges that wait for this run: what of it is in files is known while it is here
        self.project.settle_waiting_for(self.id);
        if !self.live.is_whole() {
            self.project.was_left(self.id);
        }
    }

    /// Seal everything and close every chain as `how` says: from here on the run takes no data. An error says that nothing changed.
    fn begin(&self, how: Ending<'_>) -> Result<Begun, StoreError> {
        self.check_open()?;
        if self.options.lineage.is_some() {
            // the last fold reads the sources' files: outside the shared lock
            let inputs = self.core().inputs.clone();
            crate::input::fold_all(&inputs)?;
        }
        let numbers: Vec<u32> = self.core().describe.track_numbers().collect();
        let slots: BTreeMap<u32, Slot> = self.slots().into_iter().collect();
        if how == Ending::Closed {
            // the lineage track is the run's own, held by no handle
            let held = numbers
                .iter()
                .filter(|n| **n != LINEAGE_TRACK)
                .find(|n| slots.get(n).is_none_or(|s| lock_slot(s).is_none()));
            if let Some(held) = held {
                return Err(StoreError::Refused(Refused::TrackHeld { number: *held }));
            }
        }
        // what a keep rule stopped is no run that ended whole
        let stopped = self.live.stopped().filter(|_| how == Ending::Closed).map(crate::live::Stopped::reason);
        let how = stopped.as_deref().map_or(how, Ending::Aborted);
        let close = how.close();
        // a handle out from here on refuses its next call
        self.closed.store(true, Ordering::Release);
        let mut failed = FirstError::default();
        let mut is_whole = true;
        let late = self.backfill.held("no panic holds the backfill slot").take();
        let late = late.and_then(|late| failed.of(late.begin_late(how)));
        let mut own = Vec::new();
        for slot in slots.values() {
            let taken = lock_slot(slot).take();
            match taken {
                Some(Parked::Events(mut t)) => {
                    failed.of(t.seal_all(self));
                    own.push(Parked::Events(t));
                }
                Some(Parked::Series(mut t)) => {
                    failed.of(t.seal(self));
                    own.push(Parked::Series(t));
                }
                Some(Parked::Bank(mut t)) => {
                    failed.of(t.seal_all(self));
                    own.push(Parked::Bank(t));
                }
                // in the project file only: placed once flushed, nothing of its own to finish
                Some(Parked::Grid(mut t)) => {
                    failed.of(t.complete());
                }
                Some(Parked::Dead) | None => is_whole = false,
            }
        }
        let (streams, ends) = self.close_chains(own, close, &mut failed);
        Ok(Begun { how: how.into(), close, streams, ends, late, failed, is_whole })
    }

    /// Close the chains of the tracks `own`: the pieces of each stream file, and where the tracks end.
    fn close_chains(&self, own: Vec<Parked>, close: CloseReason, failed: &mut FirstError) -> (Streams, Vec<TrackEndOwned>) {
        let mut streams = BTreeMap::new();
        let mut ends = Vec::new();
        let core = self.core();
        for t in own {
            let (id, finished, memory, end) = match t {
                Parked::Events(t) => {
                    let end = t.noted_end();
                    (TrackId(t.id), failed.of(t.finish_own(&core.describe, close)), false, end)
                }
                Parked::Series(t) => {
                    let (memory, end) = (t.is_memory(), t.noted_end());
                    (TrackId(t.id), failed.of(t.finish_own(&core.describe, close)), memory, end)
                }
                Parked::Bank(t) => (TrackId(t.id), failed.of(t.finish_own(&core.describe, close)), false, None),
                Parked::Grid(_) | Parked::Dead => continue,
            };
            // a memory chain is no stream file: its pieces stay with the project's memory-only tracks
            if memory {
                failed.of(core.project.project().memory_tracks().closed((self.id, id)));
                continue;
            }
            match (finished, end) {
                // a track of the project file
                (Some(None), Some(end)) => ends.push(end),
                (Some(Some(pieces)), end) => {
                    ends.extend(end.map(|e| crate::run_ends::in_stream(e, &pieces)));
                    streams.insert(id, pieces);
                }
                _ => {}
            }
        }
        (streams, ends)
    }

    /// Write the facts of a close, every chain being closed and its data written.
    fn finish(&self, begun: Begun) -> Result<Ended, StoreError> {
        let Begun { how, close, streams, ends, late, mut failed, .. } = begun;
        let late = late.and_then(|late| match late {
            Late::Closed(done, late) => Some((done, late)),
            Late::Begun(late, begun) => failed.of(late.finish_late(*begun)).map(|(done, late)| (Box::new(done), late)),
        });
        let backfill = late.map(|(done, late)| {
            failed.of(late.map_or(Ok(()), Err));
            done
        });
        let project = &self.project;
        failed.of(project.save_marks_of(self.id));
        let mut core = self.core();
        if let Some(log) = self.log_at() {
            failed.of(core.write_log(&log));
        }
        failed.of(core.write_checkpoints(true));
        // those the project's writer refused as they were added, tried again: a definition that can't be made fails no close
        if let Ok(defs) = core.describe.tracks_of(streams.keys()) {
            failed.of(core.project.define_streams(&defs));
        }
        // for an opening's sake alone too, and of a run closed whole: ends that can't be put fail no close
        if how == Said::Closed && failed.is_none() && !self.ends_said.load(Ordering::Acquire) {
            let ends = crate::run_ends::within_bytes(ends);
            if !ends.is_empty()
                && let Ok(Some(record)) = core.describe.ends_record(ends)
            {
                _ = core.project.put_ends(record);
            }
        }
        let facts = how.ending().facts_of(self.id, &self.options).into_iter().map(|e| e.call).collect();
        if let Err(e) = core.project.end(facts) {
            return Err(failed.take().unwrap_or(e));
        }
        drop(core);
        let tracks = self.live.tracks();
        let late_items = tracks.iter().map(|t| (t.id, t.late_items())).filter(|(_, n)| *n > 0).collect();
        Ok((
            RunClosed {
                id: self.id,
                close,
                streams,
                backfill,
                late_items,
                lost: Vec::new(),
            },
            failed.take(),
        ))
    }
}

const ENDING_HELD: &str = "no panic holds a run's end";

const WAITS_HELD: &str = "no panic holds the runs that wait";
