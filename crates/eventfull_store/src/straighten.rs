//! Straighten: a run's events tracks merged with its backfill runs and written again as one run, strictly ordered,
//! on the user's command ([Store::straighten]).
//!
//! A backfill run keeps every late item, but its chunks may overlap, and a read merges them with the run's on every
//! read ([Cursor](crate::Cursor)). A straighten reads each events track of a finished run through that merge and writes
//! the items, in order of start, to a new run: the run's record with the run's nonce, the run's clocks and maps, each
//! events track's definition, and [StoreNote::Straightened] naming the run. Bundles embedded in the run are not
//! copied; each track's definition names its own.
//!
//! A straightened run replaces the run's events tracks only, not the run:
//!
//! - Series tracks take no late samples and are not copied ([Straightened::series_left]); they stay in the run.
//! - An item's ordinal in the new run is its place in order of start, not the one it had in the run or its backfill
//!   run: a reference to an item by run and ordinal names another item there.
//!
//! Nothing is deleted or pointed at by a straighten. [Store::set_current] of the new run moves the pointers of the
//! events tracks only, as it holds no other ([Straightened::events]); a series track's pointer stays on the run, and
//! [Store::set_pointer] of a series track to the new run is refused. The run, with its series data, stays until the
//! application deletes it; [Store::delete] refuses while a pointer names it.

use std::num::NonZeroUsize;

use std::path::PathBuf;

use eventfull_core::{ChainRef, RunId, StoreNote, TrackId};
use eventfull_time::Tick;
use ww_tape::TrackKindOwned;

use crate::error::{RunRefused, StoreError};
use crate::layout::RunDir;
use crate::pointers::{backfill_of, run_of};
use crate::read::RunReader;
use crate::store::Store;
use crate::timeline::TrackState;
use crate::write::{RunOptions, run_id_of};

/// Items a straighten reads in one batch.
const BATCH_ITEMS: usize = 4096;

/// What a straighten wrote.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Straightened {
    /// The new run, finished. Its id is the run's record hashed with [StoreNote::Straightened] and the run's nonce:
    /// the same for every straighten of the run, never a producer's.
    pub run: RunId,
    /// False when an earlier straighten wrote it: it is returned as it is.
    pub written: bool,
    /// The events tracks the new run holds, sorted: the tracks whose pointers may move to it.
    pub events: Vec<TrackId>,
    /// The run's series tracks, sorted, not copied: they stay in the run, and deleting the run deletes them.
    pub series_left: Vec<TrackId>,
}

impl Store {
    /// Write run `run`'s events tracks, merged with its backfill runs, as one strictly ordered run, see the
    /// [module docs](crate::straighten). None when the run has no backfill run: it is ordered already. A call the
    /// application makes on the user's command, never on its own: it reads every item of the run.
    ///
    /// # Errors
    ///
    /// [RunRefused::NotFinished] for a run still written or with unfinished files, [RunRefused::IsBackfill] for a
    /// backfill run, [RunRefused::Unreadable] when a backfill run is gone or a chunk doesn't read: a straighten
    /// copies every item or none, [RunRefused::NotWhole] when a chain of the run or a backfill run doesn't read whole.
    /// A failed write is aborted and deleted; its id is free again once gc collects it.
    pub fn straighten(&self, run: RunId) -> Result<Option<Straightened>, StoreError> {
        let refused = |r| Err(StoreError::Runs(r));
        if self.inner.live_of(run).is_some() {
            return refused(RunRefused::NotFinished { run });
        }
        let index = self.inner.run_index(run)?;
        if !index.finished() {
            return refused(RunRefused::NotFinished { run });
        }
        if let Some(of) = backfill_of(&index.reader) {
            return refused(RunRefused::IsBackfill { run, of });
        }
        let Some(record) = run_of(&index.reader).cloned() else {
            return refused(RunRefused::Unreadable { run });
        };
        let described = index.reader.events.described();
        let timeline = self.timeline()?;
        let mut events = Vec::new();
        let mut series_left: Vec<TrackId> = index.reader.series.keys().copied().collect();
        let mut backfilled = false;
        let runs = &self.inner.roots.runs;
        check_whole(&index.reader, &RunDir::new(runs, run))?;
        let mut checked = vec![run];
        for def in described.tracks.values() {
            let id = crate::describe::track_def_id(def);
            if matches!(def.kind, TrackKindOwned::Series(_)) {
                series_left.push(id);
                continue;
            }
            let track = timeline.run_track(run, id)?;
            for (_, state, sources) in track.source_runs() {
                match state {
                    TrackState::Present => backfilled |= sources.len() > 1,
                    TrackState::Partial { backfill, .. } => return refused(RunRefused::Unreadable { run: backfill }),
                    TrackState::Missing(_) => return refused(RunRefused::Unreadable { run }),
                }
                // a backfill run's lost piece gives no hole to a read: its files are checked whole, as the run's
                for s in sources {
                    if !checked.contains(&s) {
                        check_whole(&self.inner.run_index(s)?.reader, &RunDir::new(runs, s))?;
                        checked.push(s);
                    }
                }
            }
            events.push((def, track));
        }
        let mut copied_tracks: Vec<TrackId> = events.iter().map(|(def, _)| crate::describe::track_def_id(def)).collect();
        copied_tracks.sort_unstable();
        if !backfilled {
            return Ok(None);
        }
        series_left.sort_unstable();
        series_left.dedup();
        let note = StoreNote::Straightened { of: run };
        let id = run_id_of(&record, run.nonce, Some(&note))?;
        if self.straightened_before(id, run)? {
            return Ok(Some(Straightened { run: id, written: false, events: copied_tracks, series_left }));
        }
        let options = RunOptions {
            nonce: run.nonce,
            embed_bundles: false,
            ..RunOptions::deterministic()
        };
        let mut w = self.begin_noted(&record, options, Some(note))?;
        debug_assert_eq!(w.dir().id(), id, "the writer derives the same id");
        let copied = (|| {
            for (number, clock) in &described.clocks {
                if w.add_clock(clock)? != *number {
                    // the definitions name clocks by number: a run whose numbers have gaps can't be copied as is
                    return Err(StoreError::Runs(RunRefused::Unreadable { run }));
                }
            }
            for map in described.maps.values() {
                w.add_map(map)?;
            }
            let step = NonZeroUsize::new(BATCH_ITEMS).expect("not zero");
            for (def, track) in &events {
                let mut h = w.add_events_track(def)?;
                let mut cursor = track.cursor(None)?;
                while let Some(batch) = cursor.next_batch(step)? {
                    if let Some(hole) = batch.holes.first() {
                        return Err(StoreError::Runs(RunRefused::Unreadable { run: hole.run }));
                    }
                    for i in batch.items {
                        h.push(Tick(i.item.start), Tick(i.item.end), i.item.flags, &i.item.payload)?;
                    }
                }
            }
            Ok(())
        })();
        match copied {
            Ok(()) => {
                w.finish()?;
                Ok(Some(Straightened { run: id, written: true, events: copied_tracks, series_left }))
            }
            Err(e) => {
                // a part copy is no straightened run: it goes, and the error says why
                w.abort("straighten failed")?;
                self.delete(id)?;
                Err(e)
            }
        }
    }
}

impl Store {
    /// Whether run `id` is a whole, finished straighten of run `of`, not deleted: a straighten done before.
    fn straightened_before(&self, id: RunId, of: RunId) -> Result<bool, StoreError> {
        if !RunDir::new(&self.inner.roots.runs, id).path().is_dir() || self.inner.lock_state().status(id) != eventfull_core::RunStatus::Live
        {
            return Ok(false);
        }
        let index = self.inner.run_index(id)?;
        let noted = index.reader.events.described().notes.contains(&StoreNote::Straightened { of });
        Ok(noted && index.finished() && check_whole(&index.reader, &RunDir::new(&self.inner.roots.runs, id)).is_ok())
    }
}

/// Refused unless every chain of run `run` reads whole: none missing or failed, every piece read and linked from the
/// first to a finished end, nothing damaged. A prefix read passes over a piece whose index doesn't read, so a read
/// of the run's items alone would not see it gone.
fn check_whole(r: &RunReader, dir: &RunDir) -> Result<(), StoreError> {
    let run = dir.id();
    let folder = |c: &ChainRef| match c {
        ChainRef::Series(id) => dir.series(*id),
        ChainRef::Events | ChainRef::Unknown(_) => dir.events(),
    };
    let not_whole = |path: PathBuf| Err(StoreError::Runs(RunRefused::NotWhole { run, path }));
    if let Some(c) = r.missing.first().or(r.failed.first().map(|(c, _)| c)) {
        return not_whole(folder(c));
    }
    let chains = std::iter::once((ChainRef::Events, &r.events)).chain(r.series.iter().map(|(id, c)| (ChainRef::Series(*id), c)));
    for (chain, c) in chains {
        let piece = |source: usize| c.sources().paths().get(source).cloned().unwrap_or_else(|| folder(&chain));
        if let Some(d) = c.damage().first() {
            return not_whole(piece(d.source));
        }
        if let Some((source, _)) = c.unread().first() {
            return not_whole(piece(*source));
        }
        if !c.report().is_whole() || c.finish_state().is_none() {
            return not_whole(folder(&chain));
        }
    }
    Ok(())
}
