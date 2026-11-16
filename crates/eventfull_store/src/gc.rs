//! Deleting results and collecting their files.
//!
//! [Store::delete] marks a result deleted in the journal, at any time and from any opener. [Store::gc] removes the
//! files of deleted results, and only with the result root to itself ([holds](crate::holds)). Both keep a result
//! that a current pointer names, that this process writes or holds, or that a kept result reads: every input, at
//! any depth, of every result not deleted or kept. Anchors of user items keep no result (R3).
//!
//! gc also compacts the journal: it writes the merged state to this session's file and removes every other
//! session's file. It refuses while the journal may say more than this build read.

use std::collections::{BTreeMap, BTreeSet};

use eventfull_core::{JournalKindOwned, ResultId, ResultStatus, TrackId};
use ww_tape::{RunTag, TapeWriter};

use crate::error::{ResultRefused, StoreError, io};
use crate::journal::{ENTRY_ITEMS_MAX, JOURNAL_DIR, JournalState, journal_name};
use crate::layout::{ResultDir, parse_result_dir_name};
use crate::pointers::run_of;
use crate::read::{ReadMode, ResultReader};
use crate::store::{Inner, Store};

/// Why gc kept a deleted result.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kept {
    /// A current pointer of this track names it.
    Pointed { track: TrackId },
    /// The run record of this kept result names it as an input.
    Input { by: ResultId },
    /// A reader or snapshot of this process holds it.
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
    /// Journal files of other sessions merged into this session's and removed.
    pub journals_merged: usize,
}

impl Store {
    /// Mark result `id` deleted: [Self::gc] may remove its files later. Readers keep reading it until then, and no new
    /// pointer or run may name it. Refused when a current pointer names it, a result kept reads it, or this process
    /// writes it. Deleting a deleted result does nothing.
    pub fn delete(&self, id: ResultId) -> Result<(), StoreError> {
        if self.inner.writes(id) {
            return Err(StoreError::Results(ResultRefused::Writing { result: id }));
        }
        let mut state = self.inner.lock_state();
        self.inner.refresh_journal(&mut state)?;
        match state.status(id) {
            ResultStatus::Deleted => return Ok(()),
            ResultStatus::Collected => return Err(StoreError::Results(ResultRefused::NotFound { result: id })),
            // a status of a later kind never reaches the state, see JournalState::apply
            ResultStatus::Live | ResultStatus::Unknown(_) => {}
        }
        if !ResultDir::new(&self.inner.roots.results, id).path().is_dir() {
            return Err(StoreError::Results(ResultRefused::NotFound { result: id }));
        }
        if let Some(track) = state.named_by(id) {
            return Err(StoreError::Results(ResultRefused::Pointed { result: id, track }));
        }
        let graph = self.inner.input_graph()?;
        let roots = graph.keys().copied().filter(|r| *r != id && !state.is_deleted(*r)).map(|r| (r, None));
        if let Some(by) = reached(&graph, &state, roots, id) {
            return Err(StoreError::Results(ResultRefused::Input { result: id, by }));
        }
        self.inner.journal_locked(&mut state, JournalKindOwned::Deleted { result: id })?;
        drop(state);
        self.inner.raise();
        Ok(())
    }

    /// Remove the files of every deleted result nothing keeps, see the [module docs](self). Refused, without
    /// waiting, while another opener has the result root open or runs gc ([ResultRefused::InUse]), and while the
    /// journal is unsure ([ResultRefused::JournalUnsure]).
    pub fn gc(&self) -> Result<GcReport, StoreError> {
        self.inner.store_lock.exclusive(|| self.inner.collect())
    }
}

/// The result of `roots` (each with the result that led to it) by whose inputs, at any depth, `target` is reached,
/// if any.
fn reached(
    graph: &BTreeMap<ResultId, Vec<ResultId>>,
    state: &JournalState,
    roots: impl Iterator<Item = (ResultId, Option<ResultId>)>,
    target: ResultId,
) -> Option<ResultId> {
    let mut seen = BTreeSet::new();
    let mut stack: Vec<ResultId> = roots.map(|(r, _)| r).collect();
    while let Some(r) = stack.pop() {
        if !seen.insert(r) {
            continue;
        }
        for i in graph.get(&r).into_iter().flatten() {
            if *i == target {
                return Some(r);
            }
            if state.status(*i) != ResultStatus::Collected {
                stack.push(*i);
            }
        }
    }
    None
}

impl Inner {
    /// [Store::gc] with the result root to this opener alone.
    fn collect(&self) -> Result<GcReport, StoreError> {
        let mut state = self.lock_state();
        self.refresh_journal(&mut state)?;
        if let Some((session, why)) = state.unsure() {
            return Err(StoreError::Results(ResultRefused::JournalUnsure { session, why }));
        }
        let graph = self.input_graph()?;
        let mut report = GcReport::default();
        let mut kept: BTreeMap<ResultId, Kept> = BTreeMap::new();
        let mut claimed = Vec::new();
        for id in state.deleted() {
            if self.writes(id) {
                kept.insert(id, Kept::Writing);
            } else if let Some(track) = state.named_by(id) {
                kept.insert(id, Kept::Pointed { track });
            } else if self.holds.claim(id) {
                claimed.push(id);
            } else {
                kept.insert(id, Kept::Held);
            }
        }
        // every input, at any depth, of a result not deleted or kept
        let mut stack: Vec<ResultId> = graph.keys().copied().filter(|r| !state.is_deleted(*r)).chain(kept.keys().copied()).collect();
        let mut seen = BTreeSet::new();
        while let Some(r) = stack.pop() {
            if !seen.insert(r) {
                continue;
            }
            for i in graph.get(&r).into_iter().flatten() {
                if state.is_deleted(*i) {
                    kept.entry(*i).or_insert(Kept::Input { by: r });
                }
                stack.push(*i);
            }
        }
        let mut failed = None;
        for id in claimed {
            if !kept.contains_key(&id) && failed.is_none() {
                let dir = ResultDir::new(&self.roots.results, id);
                match std::fs::remove_dir_all(dir.path()) {
                    Ok(()) => report.collected.push(id),
                    Err(e) if e.kind() == std::io::ErrorKind::NotFound => report.collected.push(id),
                    Err(e) => failed = Some(io("removing a result", dir.path())(e)),
                }
            }
            self.holds.unclaim(id);
        }
        report.kept = kept.into_iter().collect();
        for part in report.collected.chunks(ENTRY_ITEMS_MAX) {
            self.journal_locked(&mut state, JournalKindOwned::Collected { results: part.to_vec() })?;
        }
        self.lock_inputs().retain(|id, _| !report.collected.contains(id));
        self.forget_results(&report.collected);
        if let Some(e) = failed {
            return Err(e);
        }
        report.journals_merged = self.compact(&mut state)?;
        drop(state);
        if !report.collected.is_empty() {
            self.raise();
        }
        Ok(report)
    }

    /// Write the merged state as this session's journal file and remove every other session's; returns how many were
    /// removed. Runs with the root to this opener alone, so no other session writes a journal meanwhile.
    fn compact(&self, state: &mut JournalState) -> Result<usize, StoreError> {
        let dir = self.roots.results.join(JOURNAL_DIR);
        let own = dir.join(journal_name(self.session));
        let aside = dir.join(format!("{:016x}.compact.wwt", self.session));
        self.close_journal()?;
        if aside.exists() {
            std::fs::remove_file(&aside).map_err(io("removing a stopped compaction", &aside))?;
        }
        let mut tape = TapeWriter::create(&aside, self.journal_sync())?;
        tape.set_run(RunTag::from_seed(&self.session.to_le_bytes()))?;
        crate::store::write_head(&mut tape)?;
        let mut writer = crate::store::JournalWriter::detached(tape);
        let entries = std::iter::once(JournalKindOwned::Format { version: eventfull_core::JOURNAL_FORMAT }).chain(state.snapshot_entries());
        for kind in entries {
            crate::store::write_entry(&mut writer, self.wall_ns(), state.next_lamport(), &kind)?;
        }
        writer.finish()?;
        std::fs::rename(&aside, &own).map_err(io("naming the compacted journal", &own))?;
        let mut removed = BTreeSet::new();
        for e in std::fs::read_dir(&dir).map_err(io("listing the journal", &dir))? {
            let path = e.map_err(io("listing the journal", &dir))?.path();
            let session = path
                .file_name()
                .and_then(|n| n.to_str())
                .and_then(|n| n.strip_suffix(".wwt"))
                .filter(|s| s.len() == 16)
                .and_then(|s| u64::from_str_radix(s, 16).ok());
            if let Some(session) = session.filter(|s| *s != self.session) {
                std::fs::remove_file(&path).map_err(io("removing a merged journal", &path))?;
                removed.insert(session);
            }
        }
        let merged = removed.len();
        removed.insert(self.session);
        state.forget(&removed);
        self.refresh_journal(state)?;
        Ok(merged)
    }

    /// For every result folder in the root, the results its run record names as inputs. Run records are read once
    /// per result and kept. A result whose run record doesn't read names nothing; one this process writes was put in
    /// when it began.
    pub(crate) fn input_graph(&self) -> Result<BTreeMap<ResultId, Vec<ResultId>>, StoreError> {
        let root = &self.roots.results;
        let mut graph = BTreeMap::new();
        for e in std::fs::read_dir(root).map_err(io("listing the result root", root))? {
            let name = e.map_err(io("listing the result root", root))?.file_name();
            let Some(id) = name.to_str().and_then(parse_result_dir_name) else {
                continue;
            };
            let known = self.lock_inputs().get(&id).cloned();
            let inputs = match known {
                Some(i) => i,
                None => {
                    let read = ResultReader::open_with(&ResultDir::new(root, id), ReadMode::Prefix, std::sync::Arc::clone(self.files()));
                    let Some(inputs) = read
                        .ok()
                        .and_then(|r| run_of(&r).map(|run| run.inputs.iter().map(|i| i.result).collect::<Vec<_>>()))
                    else {
                        graph.insert(id, Vec::new());
                        continue;
                    };
                    self.lock_inputs().insert(id, inputs.clone());
                    inputs
                }
            };
            graph.insert(id, inputs);
        }
        Ok(graph)
    }
}
