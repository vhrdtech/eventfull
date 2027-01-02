//! The end of a run: everything sealed, its chains closed, the facts of how it ended written.

use std::collections::BTreeMap;
use std::sync::Arc;
use std::sync::atomic::Ordering;

use eventfull_core::TrackId;

use super::{Ending, Parked, RunClosed, Shared, Slot, lock_slot};
use crate::error::{FirstError, Refused, StoreError};
use crate::input::LINEAGE_TRACK;

impl Shared {
    /// Seal everything, write the facts of `how` and close every chain with its reason. [Ending::Closed] is refused
    /// while a handle is out, and nothing changes; else a handle still out is left with what it sealed and refuses
    /// every later call.
    ///
    /// A track that fails to seal or to close keeps no other, nor the run, from closing: the first failure is told
    /// once the run is closed.
    pub(crate) fn end(&self, how: Ending<'_>) -> Result<RunClosed, StoreError> {
        let (done, failed) = self.end_whole(how)?;
        failed.map_or(Ok(done), Err)
    }

    /// [Self::end], with the first failure of a track beside what the closed run is. An error alone says that the run
    /// is not closed: refused with nothing changed, or its end not written.
    pub(super) fn end_whole(&self, how: Ending<'_>) -> Result<(RunClosed, Option<StoreError>), StoreError> {
        let mut is_whole = true;
        let done = self.end_tracks(how, &mut is_whole);
        if !self.closed.load(Ordering::Acquire) {
            return done;
        }
        let project = Arc::clone(self.core().project.project());
        if is_whole && matches!(done, Ok((_, None))) {
            self.live.end_whole();
        }
        // marks of judges that wait for this run: what of it is in files is known while it is here
        project.settle_waiting_for(self.id);
        if !self.live.is_whole() {
            project.was_left(self.id);
        }
        done
    }

    /// [Self::end_whole]; `is_whole` turns false for a track whose handle is out or dead, whose last items go with it.
    fn end_tracks(&self, how: Ending<'_>, is_whole: &mut bool) -> Result<(RunClosed, Option<StoreError>), StoreError> {
        let _ending = self.ending.held("no panic holds a run's end");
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
        let backfill = self.backfill.held("no panic holds the backfill slot").take();
        let backfill = backfill.and_then(|b| failed.of(b.end_whole(how))).map(|(done, late)| {
            failed.of(late.map_or(Ok(()), Err));
            Box::new(done)
        });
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
                Some(Parked::Dead) | None => *is_whole = false,
            }
        }
        let mut streams = BTreeMap::new();
        let mut ends = Vec::new();
        {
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
        }
        let project = Arc::clone(self.core().project.project());
        // minutes of a fast track may be in memory: the run reads on while they are written
        let in_folders: Vec<TrackId> = project.own_chains().of_run(self.id).map(|(t, _)| t).collect();
        for track in in_folders {
            failed.of(project.write_window((self.id, track.0)));
        }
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
        if how == Ending::Closed && failed.is_none() && !self.ends_said.load(Ordering::Acquire) {
            let ends = crate::run_ends::within_bytes(ends);
            if !ends.is_empty()
                && let Ok(Some(record)) = core.describe.ends_record(ends)
            {
                _ = core.project.put_ends(record);
            }
        }
        let facts = how.facts_of(self.id, &self.options).into_iter().map(|e| e.call).collect();
        if let Err(e) = core.project.end(facts) {
            return Err(failed.take().unwrap_or(e));
        }
        drop(core);
        let tracks = self.live.tracks();
        let late_items = tracks.iter().map(|t| (t.id, t.late_items())).filter(|(_, n)| *n > 0).collect();
        Ok((RunClosed { id: self.id, close, streams, backfill, late_items }, failed.take()))
    }
}
