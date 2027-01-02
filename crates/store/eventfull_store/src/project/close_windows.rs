//! The windows that tracks have in memory, written as their runs are closed (CORE-277): first what kept stretches name, of every track,
//! then the rest. So a disk with little room gets what somebody asked to keep.
//!
//! Where the disk refuses, nothing is let go of: each piece written is a file already, the rest stays in memory and reads on, and the
//! close is tried again ([CloseWaits]). Until then nothing is written to the project file, whose writer a full disk would end. So a
//! stop meanwhile is one of a run that was being written: the next open to write names what was in memory ([super::lost_in_memory]).
//! What kept stretches name is tried again beside, by the thread that moves pieces, at the last as the project is let go of.
//!
//! Only a close that is asked to lose what the disk refuses lets go of it ([OnRefused::Lose]): entries name it, with its overview.

use std::sync::Arc;

use eventfull_core::{CallOwned, DROPPED_SPANS_MAX, DropWhyOwned, DroppedOwned, KeepRule, KeepWindow, NotOnDisk, RunId, TrackId};
use exact_units::Bytes;

use super::ProjectInner;
use super::overview_make::Small;
use super::own_chains::{OwnChain, OwnKey, ToWrite};
use super::piece_deleter::Job;
use crate::close_waits::{CloseWaits, LeftInMemory, OnRefused};
use crate::error::{FirstError, Refused, StoreError};

/// The windows of closed chains, each written or let go of.
#[derive(Default)]
pub(crate) struct Windows {
    /// What was let go of, as the disk refused it
    pub lost: Vec<LeftInMemory>,
    /// The first entry that could not be written
    pub failed: FirstError,
}

/// What of a track is written in one pass over all.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Part {
    /// What kept stretches name
    Kept,
    Rest,
}

impl ProjectInner {
    /// Write what the tracks of `runs`, whose chains are closed, have in memory only to their folders: piece by piece, each let go of
    /// here once it is on the disk. The tracks read as before meanwhile, as no lock is held.
    ///
    /// # Errors
    ///
    /// The disk refused, and `on_refused` says to wait: what is on it stays, and the rest is in memory as before.
    pub(crate) fn write_windows(&self, runs: &[RunId], on_refused: OnRefused) -> Result<Windows, CloseWaits> {
        let mut windows = Windows::default();
        match self.try_windows(runs) {
            Some(why) if on_refused == OnRefused::Wait => return Err(self.waits_to_write(runs, &why)),
            Some(_) => {
                // without what is kept the rest was not tried
                for (key, to) in &self.folders_of(runs) {
                    self.write_or_tell(*key, to, Part::Rest);
                }
                windows.lost = self.left_in_memory(runs);
            }
            None => {}
        }
        let tracks = self.folders_of(runs);
        for (key, to) in &tracks {
            let is_lost = windows.lost.iter().any(|l| (l.run, l.track.0) == *key);
            if is_lost {
                windows.failed.of(self.drop_unwritten(*key, to));
            }
            windows.failed.of(self.hold_in_memory(*key, None));
            if !is_lost {
                windows.failed.of(self.give_rest(to));
            }
        }
        Ok(windows)
    }

    /// Write what kept stretches name of `runs`, then the rest of them if none of it was refused: why the disk refused some.
    fn try_windows(&self, runs: &[RunId]) -> Option<Arc<str>> {
        let tracks = self.folders_of(runs);
        for (_, to) in &tracks {
            self.deleter.end_moves(&to.dir);
            // a handle still out writes no chunk from here on
            let _no_chunk = to.told.gate();
            to.held.end();
        }
        [Part::Kept, Part::Rest].into_iter().find_map(|part| {
            let refused: Vec<_> = tracks.iter().filter_map(|(key, to)| self.write_or_tell(*key, to, part)).collect();
            refused.into_iter().next()
        })
    }

    /// [Self::write_part], and say of what is left of the track that it is in memory: why the disk refused it.
    fn write_or_tell(&self, key: OwnKey, to: &ToWrite, part: Part) -> Option<Arc<str>> {
        let refused = self.write_part(key, to, part).err()?;
        let why: Arc<str> = crate::error::with_causes(&refused).into();
        // one whose pieces can't be listed is told without them
        to.told.not_moved(to.held.only_here().unwrap_or_default(), &why);
        Some(why)
    }

    /// Write the windows of every run that is still written, for the project's close: those runs are begun to close, and what kept
    /// stretches name goes first, whichever run it is of. Runs without a window are left as they are.
    ///
    /// # Errors
    ///
    /// The project is to stay open, as [OnRefused::Wait] asks: the disk refused, or a run with a window can't begin its close, as where
    /// an input it read does not read any more. [OnRefused::Lose] writes the window of such a run as it is, without its open items.
    pub(crate) fn write_all_windows(&self, on_refused: OnRefused) -> Result<(), StoreError> {
        let mut runs = Vec::new();
        let mut failed = FirstError::default();
        for shared in self.writers_held() {
            let begun = failed.of(super::closed_or_aborted(|how| shared.begin_to_end(how)));
            match begun {
                Some(begun) => runs.extend(begun),
                None if on_refused == OnRefused::Lose => runs.extend(shared.runs_written()),
                None => {}
            }
        }
        let refused = self.try_windows(&runs);
        if on_refused == OnRefused::Lose {
            // what is left is let go of as each run ends, which tells why one can't
            return Ok(());
        }
        if let Some(why) = refused {
            return Err(self.waits_to_write(&runs, &why).into());
        }
        failed.take().map_or(Ok(()), Err)
    }

    /// What closes that wait have left to write now; None where none waits.
    pub(crate) fn close_waits(&self) -> Option<CloseWaits> {
        let waits = self.writers_held().into_iter().filter_map(|shared| shared.close_waits());
        waits.reduce(|mut all, more| {
            all.runs.extend(more.runs);
            all.tracks.extend(more.tracks);
            all
        })
    }

    /// The writers of this open that are held still.
    pub(super) fn writers_held(&self) -> Vec<Arc<crate::write::Shared>> {
        let writers = self.writers.held(super::WRITERS_HELD);
        writers.iter().filter_map(std::sync::Weak::upgrade).collect()
    }

    /// Whether a track of run `run` has a folder, so that a close of it may have a window to write.
    pub(crate) fn has_folders(&self, run: RunId) -> bool {
        !self.folders_of(&[run]).is_empty()
    }

    fn folders_of(&self, runs: &[RunId]) -> Vec<(OwnKey, ToWrite)> {
        let own = self.own_chains();
        let of = |run: RunId| own.of_run(run).filter_map(move |(track, c)| Some(((run, track.0), c.folder()?)));
        runs.iter().copied().flat_map(of).collect()
    }

    /// Write `part` of what the track `key` has in memory only to its folder.
    fn write_part(&self, key: OwnKey, to: &ToWrite, part: Part) -> Result<(), StoreError> {
        let (kept, rest) = self.own_chains().get(key).map_or(Ok(Default::default()), OwnChain::left)?;
        let seqs = if part == Part::Kept { kept } else { rest };
        self.deleter.move_now((&to.dir, &to.held), seqs, Arc::downgrade(&to.told))
    }

    /// The closes of `runs` wait: what is left of each track is told as in memory, `why` where it was not tried itself, and what kept
    /// stretches name of it is tried again beside.
    fn waits_to_write(&self, runs: &[RunId], why: &Arc<str>) -> CloseWaits {
        for (key, to) in &self.folders_of(runs) {
            let its_own = to.told.unwritten().map(|u| u.why.into());
            to.told.not_moved(to.held.only_here().unwrap_or_default(), its_own.as_ref().unwrap_or(why));
            let left = self.own_chains().get(*key).map(OwnChain::left);
            if let Some(Ok((kept, _))) = left
                && !kept.is_empty()
            {
                // without a thread the next close tries
                _ = self.deleter.give(Job::moving((to.dir.clone(), to.held.clone()), kept, Arc::downgrade(&to.told)));
            }
        }
        CloseWaits { runs: runs.to_vec(), tracks: self.left_in_memory(runs) }
    }

    /// What each track of `runs` has in memory only now.
    pub(crate) fn left_in_memory(&self, runs: &[RunId]) -> Vec<LeftInMemory> {
        let left_of = |(key, to): (OwnKey, ToWrite)| {
            let (kept, rest) = self.own_chains().get(key)?.left().ok()?;
            let bytes = |seqs: &[u64]| to.held.bytes_of(seqs).unwrap_or(0);
            let kept_bytes = bytes(&kept);
            (!kept.is_empty() || !rest.is_empty()).then(|| LeftInMemory {
                run: key.0,
                track: TrackId(key.1),
                bytes: Bytes::new(kept_bytes + bytes(&rest)),
                kept: Bytes::new(kept_bytes),
                why: to.told.unwritten().map(|u| u.why).unwrap_or_default(),
            })
        };
        self.folders_of(runs).into_iter().filter_map(left_of).collect()
    }

    /// Delete the file that stayed last in the folder of a closed chain while the window was in memory.
    fn give_rest(&self, to: &ToWrite) -> Result<(), StoreError> {
        let rest = to.told.take_let_go();
        if rest.is_empty() {
            return Ok(());
        }
        self.deleter.give(Job::of_closed(to.dir.clone(), rest, Arc::downgrade(&to.told)))
    }

    /// Let go of what the track `key` has in memory only, as the disk refused it.
    fn drop_unwritten(&self, key: OwnKey, to: &ToWrite) -> Result<(), StoreError> {
        let (run, track) = (key.0, TrackId(key.1));
        let said = self.with_run(run, |r| {
            let by = r.keep.in_memory.get(&track)?.rule;
            let rules = r.keep.rules.get(&track).map_or(&[][..], Vec::as_slice);
            Some((by, rules.iter().find(|r| r.by == by).map(|r| r.rule.clone())))
        });
        let (by, rule) = said.flatten().unzip();
        // one turned off since asks for no overview
        let rule = rule.flatten().unwrap_or_else(|| KeepRule {
            overview: false,
            ..KeepRule::new(KeepWindow { age: None, bytes: None }, Bytes::new(0), Bytes::new(0))
        });
        let (seqs, left) = self.own_chains().get(key).map_or(Ok(Default::default()), |c| c.in_memory_only(&rule))?;
        let mut overviews = self.make_overviews(key, &left);
        let mux = self.mux()?;
        {
            let mut w = self.lock();
            for pieces in left.chunks(DROPPED_SPANS_MAX) {
                let by = by.ok_or(StoreError::Refused(Refused::UnknownTrackId { id: track }))?;
                let made = pieces.iter().filter_map(|p| overviews.remove(&p.seq).flatten()).collect();
                // the disk that refused the data may refuse a long overview too: the hole is told all the same
                let overview = self.write_overview(&mux, &w.model, key, (made, Small::default())).ok().flatten();
                let entry = DroppedOwned {
                    run,
                    track,
                    rule: by,
                    spans: pieces.iter().map(|p| p.gone).collect(),
                    why: DropWhyOwned::NotOnDisk(NotOnDisk::DiskRefused),
                    overview,
                };
                self.call_unchecked(&mux, &mut w, self.options.actor, CallOwned::Dropped(entry))?;
            }
        }
        mux.sync().map_err(StoreError::Mux)?;
        self.own_chains().let_go(key, &seqs)?;
        // a close may start a piece that holds no item, which no entry names
        for seq in to.held.only_here()? {
            to.held.remove(seq)?;
            to.told.is_moved(seq);
        }
        Ok(())
    }
}
