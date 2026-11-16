//! Deleting results and collecting their files.
//!
//! [Store::delete] marks a result deleted in the journal; [Store::gc] removes the files of deleted results. Both
//! refuse a result that a current pointer names or that the run record of a result not deleted names as an input;
//! gc also leaves a result that a session holds ([holds](crate::holds)) or this process writes. Anchors of user items
//! keep no result (R3).
//!
//! gc runs under the result root's gc lock, one at a time. It moves a result's folder aside (`<id>.gc`), reads the
//! holds and the journal again, and then removes the folder or moves it back. A folder left aside by a gc that
//! stopped is taken up by the next one.

use std::collections::{BTreeMap, BTreeSet};
use std::fs::{File, TryLockError};

use eventfull_core::{JournalKindOwned, ResultId, TrackId};

use crate::error::{ResultRefused, StoreError, io};
use crate::holds::{GC_LOCK, collecting_path, others_held, parse_collecting_name};
use crate::journal::{COLLECTED_PER_ENTRY_MAX, JournalState};
use crate::layout::{ResultDir, parse_result_dir_name};
use crate::pointers::run_of;
use crate::read::{ReadMode, ResultReader};
use crate::store::{Inner, Store};

/// Why gc kept a deleted result.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kept {
    /// A current pointer of this track names it.
    Pointed { track: TrackId },
    /// The run record of this result, not deleted, names it as an input.
    Input { by: ResultId },
    /// A store session holds it: a reader, a snapshot, or a writer reading it.
    Held,
    /// This process writes it.
    Writing,
}

/// What a gc run did.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct GcReport {
    /// Deleted results whose files are gone now, by id.
    pub collected: Vec<ResultId>,
    /// Deleted results kept, by id, with why.
    pub kept: Vec<(ResultId, Kept)>,
}

impl Store {
    /// Mark result `id` deleted: [Self::gc] may remove its files later. Readers keep reading it until then, and no new
    /// pointer may name it. Refused when a current pointer or the run record of a result not deleted names it, or
    /// this process writes it. Deleting a deleted result does nothing.
    pub fn delete(&self, id: ResultId) -> Result<(), StoreError> {
        if self.inner.writes(id) {
            return Err(StoreError::Results(ResultRefused::Writing { result: id }));
        }
        let mut state = self.inner.lock_state();
        self.inner.refresh_journal(&mut state)?;
        if state.is_deleted(id) {
            return Ok(());
        }
        let dir = ResultDir::new(&self.inner.roots.results, id);
        if state.is_collected(id) || !(dir.path().is_dir() || collecting_path(&dir).is_dir()) {
            return Err(StoreError::Results(ResultRefused::NotFound { result: id }));
        }
        if let Some(track) = state.named_by(id) {
            return Err(StoreError::Results(ResultRefused::Pointed { result: id, track }));
        }
        if let Some(by) = self.inner.input_index(&state)?.get(&id) {
            return Err(StoreError::Results(ResultRefused::Input { result: id, by: *by }));
        }
        self.inner.journal_locked(&mut state, JournalKindOwned::Deleted { result: id })?;
        drop(state);
        self.inner.raise();
        Ok(())
    }

    /// Remove the files of every deleted result nothing names any more, see the [module docs](self). Refused when
    /// another gc runs on the result root.
    pub fn gc(&self) -> Result<GcReport, StoreError> {
        let root = &self.inner.roots.results;
        let lock_path = root.join(GC_LOCK);
        let lock = File::create(&lock_path).map_err(io("creating the gc lock", &lock_path))?;
        match lock.try_lock() {
            Ok(()) => {}
            Err(TryLockError::WouldBlock) => return Err(StoreError::Results(ResultRefused::GcRunning)),
            Err(TryLockError::Error(e)) => return Err(io("locking", &lock_path)(e)),
        }
        let mut report = GcReport::default();
        // folders a stopped gc left aside are decided again with the others
        let mut aside = left_aside(root)?;
        let held = self.inner.all_held()?;
        {
            let mut state = self.inner.lock_state();
            self.inner.refresh_journal(&mut state)?;
            let index = self.inner.input_index(&state)?;
            for id in state.to_collect() {
                let dir = ResultDir::new(root, id);
                if aside.contains(&id) {
                    continue;
                }
                if let Some(why) = self.inner.keeps(&state, &index, &held, id) {
                    report.kept.push((id, why));
                } else if dir.path().is_dir() {
                    let to = collecting_path(&dir);
                    std::fs::rename(dir.path(), &to).map_err(io("moving a result aside", dir.path()))?;
                    aside.insert(id);
                } else {
                    report.collected.push(id);
                }
            }
        }
        let held = self.inner.all_held()?;
        let mut state = self.inner.lock_state();
        self.inner.refresh_journal(&mut state)?;
        let index = self.inner.input_index(&state)?;
        for id in aside {
            let dir = ResultDir::new(root, id);
            let from = collecting_path(&dir);
            let why = if state.is_deleted(id) {
                self.inner.keeps(&state, &index, &held, id)
            } else {
                Some(Kept::Held)
            };
            match why {
                Some(why) => {
                    std::fs::rename(&from, dir.path()).map_err(io("moving a result back", &from))?;
                    if state.is_deleted(id) {
                        report.kept.push((id, why));
                    }
                }
                None => {
                    std::fs::remove_dir_all(&from).map_err(io("removing a result", &from))?;
                    report.collected.push(id);
                }
            }
        }
        report.collected.sort();
        report.kept.sort_by_key(|(id, _)| *id);
        for part in report.collected.chunks(COLLECTED_PER_ENTRY_MAX) {
            self.inner.journal_locked(&mut state, JournalKindOwned::Collected { results: part.to_vec() })?;
        }
        drop(state);
        self.inner.lock_inputs().retain(|id, _| !report.collected.contains(id));
        if !report.collected.is_empty() {
            self.inner.raise();
        }
        Ok(report)
    }
}

/// The results whose folders a gc left aside.
fn left_aside(root: &std::path::Path) -> Result<BTreeSet<ResultId>, StoreError> {
    let mut out = BTreeSet::new();
    for e in std::fs::read_dir(root).map_err(io("listing the result root", root))? {
        let name = e.map_err(io("listing the result root", root))?.file_name();
        if let Some(id) = name.to_str().and_then(parse_collecting_name) {
            out.insert(id);
        }
    }
    Ok(out)
}

impl Inner {
    /// Every result a session of the result root holds, this one's included. Read before the journal, so a pointer
    /// set after its hold was let go is in the journal read after.
    fn all_held(&self) -> Result<BTreeSet<ResultId>, StoreError> {
        let mut held = self.holds.held();
        held.extend(others_held(&self.roots.results, self.session)?);
        Ok(held)
    }

    /// Why deleted result `id` must be kept, if it must.
    fn keeps(&self, state: &JournalState, index: &BTreeMap<ResultId, ResultId>, held: &BTreeSet<ResultId>, id: ResultId) -> Option<Kept> {
        if self.writes(id) {
            return Some(Kept::Writing);
        }
        if let Some(track) = state.named_by(id) {
            return Some(Kept::Pointed { track });
        }
        if let Some(by) = index.get(&id) {
            return Some(Kept::Input { by: *by });
        }
        held.contains(&id).then_some(Kept::Held)
    }

    /// For every result named as an input by a result of the root that is not deleted, the first such result by id.
    /// Run records are read once per result and kept. A result whose run record doesn't read names nothing: one being
    /// written holds its inputs instead.
    pub(crate) fn input_index(&self, state: &JournalState) -> Result<BTreeMap<ResultId, ResultId>, StoreError> {
        let root = &self.roots.results;
        let mut results = Vec::new();
        for e in std::fs::read_dir(root).map_err(io("listing the result root", root))? {
            let name = e.map_err(io("listing the result root", root))?.file_name();
            let Some(name) = name.to_str() else { continue };
            if let Some(id) = parse_result_dir_name(name).or_else(|| parse_collecting_name(name)) {
                results.push(id);
            }
        }
        results.sort();
        let mut index = BTreeMap::new();
        for by in results {
            if state.is_deleted(by) {
                continue;
            }
            let known = self.lock_inputs().get(&by).cloned();
            let inputs = match known {
                Some(i) => i,
                None => {
                    let read = ResultReader::open_with(&ResultDir::new(root, by), ReadMode::Prefix, std::sync::Arc::clone(self.files()));
                    let Some(inputs) = read
                        .ok()
                        .and_then(|r| run_of(&r).map(|run| run.inputs.iter().map(|i| i.result).collect::<Vec<_>>()))
                    else {
                        continue;
                    };
                    self.lock_inputs().insert(by, inputs.clone());
                    inputs
                }
            };
            for input in inputs {
                index.entry(input).or_insert(by);
            }
        }
        Ok(index)
    }
}
