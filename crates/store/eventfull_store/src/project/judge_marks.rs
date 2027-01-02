//! The marks of judges as the project file keeps them over a restart (CORE-277): written by an entry, and only once all that the
//! judge made up to there is on the disk.
//!
//! A judge whose output a kill can lose must not count as past the data it was made from: that data would go, and the output could
//! not be made again. So a judge names the tracks it writes ([Judge::makes](crate::Judge::makes)). As its mark moves, how far
//! each of them is handed over is noted ([Made]); the mark counts once that much of them is in files, and is written down once
//! those files are synced.
//!
//! A run left without a close loses what it was not through with, and nothing tells which part. So what was handed to it never
//! counts as in files, and no later mark of the judge counts past it: one of its name that begins again makes it anew. A project
//! counts for that how often each run was left ([ProjectInner::was_left]).
//!
//! Marks are written as a judge begins and finishes, before each batch of pieces they let go, and as the run closes. What a stop
//! leaves unwritten is read by the judge again.

use std::collections::BTreeSet;
use std::sync::{Arc, Weak};

use eventfull_core::{CallOwned, JudgeMarksOwned, MarkOfJudgeOwned, RunId, TrackId};
use eventfull_time::Tick;
use ww_tape_mux::TapeMux;

use super::judges::{Judges, NoJudge};
use super::own_chains::OwnKey;
use super::{ProjectInner, Written};
use crate::error::{Refused, RunRefused, StoreError, io};
use crate::live::LiveRun;
use crate::sink::RunTapes;

/// A track that a judge writes, from when it said so.
#[derive(Debug, Clone)]
pub(crate) struct Output {
    run: RunId,
    track: TrackId,
    /// How often its run had been left then
    left: u64,
}

impl Output {
    pub(crate) fn is_of(&self, of: (RunId, TrackId)) -> bool {
        (self.run, self.track) == of
    }
}

/// How far a track that a judge writes was handed over when its mark moved.
#[derive(Debug, Clone)]
pub(crate) struct Made {
    run: RunId,
    track: TrackId,
    /// The run it was declared of, which `run` may take the late items of, and how often that had been left
    of: (RunId, u64),
    /// One past the last item; of a bank of digital signals the tick it is known to
    to: i64,
    /// The run as it was written then; none once it was not
    live: Weak<LiveRun>,
}

impl Made {
    /// Whether it was declared of run `run`.
    pub(super) fn is_of_run(&self, run: RunId) -> bool {
        self.of.0 == run
    }

    /// The track it is of.
    pub(super) fn track(&self) -> (RunId, TrackId) {
        (self.run, self.track)
    }

    /// Whether its run is still written in this process.
    pub(super) fn is_written(&self) -> bool {
        self.live.upgrade().is_some_and(|l| !l.is_left() && !l.is_whole())
    }

    /// Whether what it names is part of what `later` names.
    pub(super) fn is_in(&self, later: &Self) -> bool {
        self.track() == later.track() && self.of == later.of && Weak::ptr_eq(&self.live, &later.live) && self.to <= later.to
    }
}

const LEFT_HELD: &str = "no panic holds how often runs were left";

impl ProjectInner {
    /// How far each of `outputs` is handed over now, with the late items of its run. One that nothing writes now is named as a
    /// whole, unless all of it is in files.
    pub(crate) fn made_now(&self, outputs: &[Output]) -> Vec<Made> {
        let mut made = Vec::new();
        for Output { run, track, left } in outputs {
            let of = (*run, *left);
            let Some(shared) = self.writer_of(*run) else {
                let all = Made { run: *run, track: *track, of, to: i64::MAX, live: Weak::new() };
                if !self.is_in_files(&all) {
                    made.push(all);
                }
                continue;
            };
            for s in [Some(Arc::clone(&shared)), shared.backfill_now()].into_iter().flatten() {
                if let Some(to) = s.live.handed_to(*track) {
                    made.push(Made { run: s.id, track: *track, of, to, live: Arc::downgrade(&s.live) });
                }
            }
        }
        made
    }

    /// Track `track` of run `run` as one that a judge makes; refused unless this process writes it.
    pub(crate) fn check_makes(&self, (run, track): (RunId, TrackId)) -> Result<Output, StoreError> {
        // before the look at its writer: one left in between counts
        let left = self.times_left(run);
        let writes = self.writer_of(run).is_some_and(|s| s.live.handed_to(track).is_some());
        if writes {
            Ok(Output { run, track, left })
        } else {
            Err(StoreError::Runs(RunRefused::NoTrack { run, track }))
        }
    }

    fn writer_of(&self, run: RunId) -> Option<Arc<crate::write::Shared>> {
        let writers = self.writers.held("no panic holds the project's list of writers");
        // the newest first: a handle may hold the writer of an earlier session still
        let of_run = writers.iter().rev().filter_map(Weak::upgrade).find(|s| s.id == run);
        of_run.filter(|s| !s.live.is_left() && !s.live.is_whole())
    }

    /// Run `run` was left before all it was handed was in files: by a writer that went without a close, a close that failed, or
    /// one that left a handle out.
    pub(crate) fn was_left(&self, run: RunId) {
        *self.left.held(LEFT_HELD).entry(run).or_default() += 1;
    }

    fn times_left(&self, run: RunId) -> u64 {
        self.left.held(LEFT_HELD).get(&run).copied().unwrap_or(0)
    }

    /// Whether what `made` names is in files: of a run closed since all is, of one left nothing is known.
    fn is_in_files(&self, made: &Made) -> bool {
        let (run, left) = made.of;
        if self.times_left(run) != left {
            return false;
        }
        match made.live.upgrade().filter(|l| !l.is_whole()) {
            Some(live) => live.in_files_to(made.track).is_some_and(|to| to >= made.to),
            // nobody deletes the run of a writer, so one that is gone was closed before
            None => self.with_run(run, |r| r.is_closed() || r.closes > 0 && self.writer_of(run).is_some()) != Some(false),
        }
    }

    /// Let the marks that wait for what run `run` was handed count as far as that is in files: it ends.
    pub(crate) fn settle_waiting_for(&self, run: RunId) {
        let keys = self.own_chains().judges_waiting_for(run);
        for key in keys {
            self.settle_marks(key);
        }
    }

    /// Let the marks of the judges of the track `key` count as far as what they made is in files.
    pub(super) fn settle_marks(&self, key: OwnKey) {
        // asked for at each chunk: nothing is copied while no mark waits
        let waits = self.own_chains().change_judges(key, |j| j.waiting()).unwrap_or_default();
        // a mark counts only once those before it do: what they wait for may be lost
        let mut held = BTreeSet::new();
        for (handle, tick, made) in waits {
            if held.contains(&handle) {
                continue;
            }
            if made.iter().all(|m| self.is_in_files(m)) {
                self.own_chains().change_judges(key, |j| j.settle(handle, tick));
            } else {
                held.insert(handle);
            }
        }
    }

    /// Bring to the disk what the judges of the track `key` made, up to their marks as they count now: those may be written down
    /// then. Nothing for a project in memory.
    pub(super) fn sync_made(&self, mux: &TapeMux<RunTapes>, key: OwnKey) -> Result<(), StoreError> {
        let Some((marks, made)) = self.own_chains().change_judges(key, |j| j.take_unsynced()) else {
            return Ok(());
        };
        if marks.is_empty() {
            return Ok(());
        }
        if let Some(files) = self.files_dir() {
            for m in &made {
                let folder = self.own_chains().get((m.run, m.track.0)).and_then(super::own_chains::OwnChain::folder);
                folder.map_or(Ok(()), |f| f.held.wait_synced()).map_err(crate::error::fs_err)?;
                let place = crate::stream_place::find_stream(&**self.through(), &files, m.run, m.track)?;
                let newest = place.newest(&**self.through());
                // a track of the project file has neither
                let path = newest.path.clone();
                if newest.exists()? {
                    crate::sink::noted(&path, crate::sink::Doing::Sync).map_err(crate::error::sink_err)?;
                    let file = std::fs::OpenOptions::new().append(true).open(&path);
                    file.and_then(|f| f.sync_all()).map_err(io("syncing a judge's output", &path))?;
                }
            }
        }
        // the stretches they named lie in the project file
        mux.sync().map_err(StoreError::Mux)?;
        self.own_chains().change_judges(key, |j| j.synced(&marks));
        Ok(())
    }

    /// Write down the marks of the judges of the track `key` that differ from those in the file; nothing for a project in memory.
    pub(super) fn put_marks(&self, mux: &TapeMux<RunTapes>, w: &mut Written, key: OwnKey) -> Result<bool, StoreError> {
        let own = self.own_chains();
        if !own.in_files() {
            return Ok(false);
        }
        let ((run, track), Some(judges)) = (own.judged_as(key), own.judges_to_write(key)) else {
            return Ok(false);
        };
        drop(own);
        self.put_judges(mux, w, (run, TrackId(track)), judges)
    }

    fn put_judges(
        &self,
        mux: &TapeMux<RunTapes>,
        w: &mut Written,
        (run, track): (RunId, TrackId),
        judges: Vec<MarkOfJudgeOwned>,
    ) -> Result<bool, StoreError> {
        let written = w.model.state.runs.get(&run).and_then(|r| r.keep.judges.get(&track));
        if written.map_or(&[][..], Vec::as_slice) == judges {
            return Ok(false);
        }
        self.call_unchecked(mux, w, self.options.actor, CallOwned::JudgeMarks(JudgeMarksOwned { run, track, judges }))?;
        Ok(true)
    }

    /// Write down the marks of the judges of the track `key` as they are, synced, with what they made.
    pub(crate) fn save_marks(&self, key: OwnKey) -> Result<(), StoreError> {
        if !self.own_chains().in_files() {
            return Ok(());
        }
        self.settle_marks(key);
        let mux = self.mux()?;
        self.sync_made(&mux, key)?;
        let wrote = self.put_marks(&mux, &mut self.lock(), key)?;
        if wrote {
            mux.sync().map(drop).map_err(StoreError::Mux)
        } else {
            Ok(())
        }
    }

    /// [Self::save_marks] of every track of run `run`.
    pub(crate) fn save_marks_of(&self, run: RunId) -> Result<(), StoreError> {
        let tracks: Vec<TrackId> = self.own_chains().of_run(run).map(|(t, _)| t).collect();
        tracks.into_iter().try_for_each(|t| self.save_marks((run, t.0)))
    }

    /// The judge `name` of track `track` of run `run`, at work in no handle, holds nothing any more: whether there was one.
    pub(crate) fn let_judge_go(&self, (run, track): (RunId, TrackId), name: &str) -> Result<bool, StoreError> {
        let key = (run, track.0);
        let refused = |why: NoJudge| StoreError::Refused(Refused::NoJudge { track, why });
        let held = self.own_chains().change_judges(key, |j: &mut Judges| j.let_go(name));
        if let Some(was_there) = held {
            let was_there = was_there.map_err(refused)?;
            self.save_marks(key)?;
            return Ok(was_there);
        }
        // of a run that nothing writes: its entry alone
        let mux = self.mux()?;
        let mut w = self.lock();
        let Some(mut judges) = w.model.state.runs.get(&run).and_then(|r| r.keep.judges.get(&track)).cloned() else {
            return Ok(false);
        };
        judges.retain(|j| j.name != name);
        let wrote = self.put_judges(&mux, &mut w, (run, track), judges)?;
        drop(w);
        if wrote {
            mux.sync().map_err(StoreError::Mux)?;
        }
        Ok(wrote)
    }
}

/// How far a judge's mark is, as one written down says it.
pub(super) fn mark_of(name: &str, mark: Option<Tick>) -> MarkOfJudgeOwned {
    MarkOfJudgeOwned { name: name.to_owned(), mark }
}
