//! Deleting results and collecting their files.
//!
//! [Store::delete] marks a result deleted in the journal, at any time and from any opener. [Store::gc] removes the
//! files of deleted results, and only with the result root to itself ([holds](crate::holds)). Both keep a result
//! that a current pointer names, that this process writes or holds, or that a kept result reads: every input, at
//! any depth, of every result not deleted or kept. Anchors of user items keep no result (R3).
//!
//! What gc can't read or prove stops it, nothing is assumed absent: a journal that may say more than this build read,
//! a result it would have to follow whose run record doesn't read. Both refuse naming the cause.
//!
//! A deleted result kept as an input stays deleted: no pointer and no run may name it, and a rerun of it is refused
//! while its folder is there. [Store::collect_forced] removes such a result on request; the results that read it are
//! then not rebuildable, and [Store::missing_inputs] names what they lack.
//!
//! gc also compacts the journal: it writes the merged state to this session's file and removes every other
//! session's file. Decisions are taken under the journal state's lock; file work runs outside it.

use std::collections::{BTreeMap, BTreeSet};

use eventfull_core::{JournalKindOwned, ResultId, ResultStatus, TrackId};
use ww_tape::{RunTag, TapeWriter};

use crate::error::{ResultRefused, StoreError, io};
use crate::journal::{ENTRY_ITEMS_MAX, JOURNAL_DIR, JournalState, journal_name};
use crate::layout::{ResultDir, parse_result_dir_name};
use crate::pointers::run_of;
use crate::read::{ReadMode, ResultReader};
use crate::store::{Inner, Store};

/// Why a deleted result is kept.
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

/// What a result folder's run record says it read.
#[derive(Debug, Clone)]
pub(crate) enum Inputs {
    Read(Vec<ResultId>),
    /// The run record doesn't read: what it read is not known.
    Unreadable,
}

/// The inputs of every result folder of the root.
type Graph = BTreeMap<ResultId, Inputs>;

impl Store {
    /// Mark result `id` deleted: [Self::gc] may remove its files later. Readers keep reading it until then, and no new
    /// pointer or run may name it. Refused when a current pointer names it, a result kept reads it, this process
    /// writes it, or the run record of a result it would have to follow doesn't read. Deleting a deleted result does
    /// nothing.
    pub fn delete(&self, id: ResultId) -> Result<(), StoreError> {
        let graph = self.inner.input_graph()?;
        let mut state = self.inner.lock_state();
        self.inner.refresh_journal(&mut state)?;
        let graph = self.inner.with_cached(graph);
        let kept = |why| Err(StoreError::Results(ResultRefused::Kept { result: id, why }));
        if self.inner.writes(id) {
            return kept(Kept::Writing);
        }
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
            return kept(Kept::Pointed { track });
        }
        let roots: Vec<ResultId> = graph.keys().copied().filter(|r| *r != id && !state.is_deleted(*r)).collect();
        let reach = closure(&graph, &state, roots, Some(id))?;
        if let Some(by) = reach.get(&id) {
            return kept(Kept::Input { by: *by });
        }
        self.inner.journal_locked(&mut state, JournalKindOwned::Deleted { result: id })?;
        drop(state);
        self.inner.raise();
        Ok(())
    }

    /// Remove the files of every deleted result nothing keeps, see the [module docs](self). Refused, without
    /// waiting, while another opener has the result root open or runs gc ([ResultRefused::InUse]), while the journal
    /// is unsure ([ResultRefused::JournalUnsure]) and while a result it must follow doesn't read
    /// ([ResultRefused::Unreadable]).
    pub fn gc(&self) -> Result<GcReport, StoreError> {
        self.inner.store_lock.exclusive(|| self.inner.collect())
    }

    /// Remove the files of deleted result `id` though results kept read it, as [Self::gc] would otherwise keep it:
    /// a large input goes while a small derived result stays. The journal records which results read it; they are
    /// not rebuildable any more ([Self::missing_inputs]). Refused as gc is, and when `id` is not deleted or is kept
    /// for another reason than an input.
    pub fn collect_forced(&self, id: ResultId) -> Result<(), StoreError> {
        self.inner.store_lock.exclusive(|| self.inner.collect_forced(id))
    }

    /// The inputs, at any depth, of result `id` that the result root doesn't hold, each with the result that names
    /// it: empty when `id` can be rebuilt from what is here. Refused when a run record on the way doesn't read.
    pub fn missing_inputs(&self, id: ResultId) -> Result<Vec<(ResultId, ResultId)>, StoreError> {
        let graph = self.inner.input_graph()?;
        let graph = {
            let _state = self.inner.lock_state();
            self.inner.with_cached(graph)
        };
        if !graph.contains_key(&id) {
            return Err(StoreError::Results(ResultRefused::NotFound { result: id }));
        }
        let mut out = Vec::new();
        let mut seen = BTreeSet::new();
        let mut stack = vec![id];
        while let Some(r) = stack.pop() {
            if !seen.insert(r) {
                continue;
            }
            match graph.get(&r) {
                Some(Inputs::Read(inputs)) => {
                    for i in inputs {
                        if graph.contains_key(i) {
                            stack.push(*i);
                        } else {
                            out.push((r, *i));
                        }
                    }
                }
                Some(Inputs::Unreadable) => return Err(StoreError::Results(ResultRefused::Unreadable { result: r })),
                None => {}
            }
        }
        out.sort();
        Ok(out)
    }
}

/// Every result reached from `roots` through inputs, at any depth, with the result that names it first; refused at
/// a result on the way whose run record doesn't read. A `stop` result is reached but not followed.
fn closure(
    graph: &Graph,
    state: &JournalState,
    roots: Vec<ResultId>,
    stop: Option<ResultId>,
) -> Result<BTreeMap<ResultId, ResultId>, StoreError> {
    let mut by = BTreeMap::new();
    let mut seen = BTreeSet::new();
    let mut stack = roots;
    while let Some(r) = stack.pop() {
        if !seen.insert(r) || Some(r) == stop {
            continue;
        }
        match graph.get(&r) {
            Some(Inputs::Read(inputs)) => {
                for i in inputs {
                    by.entry(*i).or_insert(r);
                    if state.status(*i) != ResultStatus::Collected {
                        stack.push(*i);
                    }
                }
            }
            Some(Inputs::Unreadable) => return Err(StoreError::Results(ResultRefused::Unreadable { result: r })),
            // an input this root doesn't hold: nothing here to follow
            None => {}
        }
    }
    Ok(by)
}

/// What gc decided under the state lock.
struct Decision {
    kept: BTreeMap<ResultId, Kept>,
    /// Claimed and to be removed
    remove: Vec<ResultId>,
}

impl Inner {
    /// [Store::gc] with the result root to this opener alone.
    fn collect(&self) -> Result<GcReport, StoreError> {
        let graph = self.input_graph()?;
        let decision = self.decide(graph, None)?;
        let mut report = GcReport { kept: decision.kept.into_iter().collect(), ..GcReport::default() };
        let removed = self.remove(&decision.remove);
        report.collected = removed.as_ref().map_or_else(|(done, _)| done.clone(), Clone::clone);
        self.record_collected(&report.collected, None)?;
        if let Err((_, e)) = removed {
            return Err(e);
        }
        report.journals_merged = self.compact()?;
        Ok(report)
    }

    /// [Store::collect_forced] with the result root to this opener alone.
    fn collect_forced(&self, id: ResultId) -> Result<(), StoreError> {
        let graph = self.input_graph()?;
        let by: Vec<ResultId> = graph
            .iter()
            .filter(|(_, inputs)| matches!(inputs, Inputs::Read(i) if i.contains(&id)))
            .map(|(r, _)| *r)
            .collect();
        let decision = self.decide(graph, Some(id))?;
        if let Some(why) = decision.kept.get(&id).filter(|k| !matches!(k, Kept::Input { .. })) {
            return Err(StoreError::Results(ResultRefused::Kept { result: id, why: *why }));
        }
        let removed = self.remove(&decision.remove).map_err(|(_, e)| e)?;
        self.record_collected(&removed, Some((id, by)))?;
        Ok(())
    }

    /// Decide under the state lock which deleted results are kept and claim the others; `force` is also claimed
    /// when it is kept only as an input, and only it then. The claims hold off new holds until [Self::remove].
    fn decide(&self, graph: Graph, force: Option<ResultId>) -> Result<Decision, StoreError> {
        let mut state = self.lock_state();
        self.refresh_journal(&mut state)?;
        if let Some((session, why)) = state.unsure() {
            return Err(StoreError::Results(ResultRefused::JournalUnsure { session, why }));
        }
        let graph = self.with_cached(graph);
        if let Some(id) = force {
            match state.status(id) {
                ResultStatus::Deleted => {}
                ResultStatus::Collected => return Err(StoreError::Results(ResultRefused::NotFound { result: id })),
                ResultStatus::Live | ResultStatus::Unknown(_) => return Err(StoreError::Results(ResultRefused::Live { result: id })),
            }
        }
        let candidates: Vec<ResultId> = match force {
            Some(id) => vec![id],
            None => state.deleted(),
        };
        let mut kept: BTreeMap<ResultId, Kept> = BTreeMap::new();
        let mut claimed = Vec::new();
        for id in candidates {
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
        let roots: Vec<ResultId> = graph
            .keys()
            .copied()
            .filter(|r| !state.is_deleted(*r) && Some(*r) != force)
            .chain(kept.keys().copied())
            .collect();
        let reach = match closure(&graph, &state, roots, None) {
            Ok(r) => r,
            Err(e) => {
                claimed.iter().for_each(|id| self.holds.unclaim(*id));
                return Err(e);
            }
        };
        let mut remove = Vec::new();
        for id in claimed {
            match reach.get(&id) {
                Some(by) if Some(id) != force => {
                    kept.insert(id, Kept::Input { by: *by });
                    self.holds.unclaim(id);
                }
                Some(by) => {
                    kept.insert(id, Kept::Input { by: *by });
                    remove.push(id);
                }
                None => remove.push(id),
            }
        }
        Ok(Decision { kept, remove })
    }

    /// Remove the folders of `ids`, claimed, and let the claims go; the ones removed, or those and the first error.
    fn remove(&self, ids: &[ResultId]) -> Result<Vec<ResultId>, (Vec<ResultId>, StoreError)> {
        let mut done = Vec::new();
        let mut failed = None;
        for id in ids {
            if failed.is_none() {
                let dir = ResultDir::new(&self.roots.results, *id);
                match std::fs::remove_dir_all(dir.path()) {
                    Ok(()) => done.push(*id),
                    Err(e) if e.kind() == std::io::ErrorKind::NotFound => done.push(*id),
                    Err(e) => failed = Some(io("removing a result", dir.path())(e)),
                }
            }
            self.holds.unclaim(*id);
        }
        done.sort();
        match failed {
            None => Ok(done),
            Some(e) => Err((done, e)),
        }
    }

    /// Journal the results whose files are gone, after a forced removal's record when there was one.
    fn record_collected(&self, collected: &[ResultId], forced: Option<(ResultId, Vec<ResultId>)>) -> Result<(), StoreError> {
        let mut state = self.lock_state();
        if let Some((result, by)) = forced
            && collected.contains(&result)
        {
            for part in by.chunks(ENTRY_ITEMS_MAX) {
                self.journal_locked(&mut state, JournalKindOwned::Forced { result, by: part.to_vec() })?;
            }
        }
        for part in collected.chunks(ENTRY_ITEMS_MAX) {
            self.journal_locked(&mut state, JournalKindOwned::Collected { results: part.to_vec() })?;
        }
        drop(state);
        self.lock_inputs().retain(|id, _| !collected.contains(id));
        self.forget_results(collected);
        if !collected.is_empty() {
            self.raise();
        }
        Ok(())
    }

    /// Write the merged state as this session's journal file and remove every other session's; returns how many were
    /// removed. Runs with the root to this opener alone, so no other session writes a journal meanwhile; when this
    /// session wrote an entry while the file was made, the compaction is left for the next gc.
    fn compact(&self) -> Result<usize, StoreError> {
        let dir = self.roots.results.join(JOURNAL_DIR);
        let own = dir.join(journal_name(self.session));
        let aside = dir.join(format!("{:016x}.compact.wwt", self.session));
        let (entries, version, own_entries, lamport) = {
            let mut state = self.lock_state();
            self.refresh_journal(&mut state)?;
            (state.snapshot_entries(), state.version(), state.entries_of(self.session), state.next_lamport())
        };
        if aside.exists() {
            std::fs::remove_file(&aside).map_err(io("removing a stopped compaction", &aside))?;
        }
        let mut tape = TapeWriter::create(&aside, self.journal_sync())?;
        tape.set_run(RunTag::from_seed(&self.session.to_le_bytes()))?;
        crate::store::write_head(&mut tape)?;
        let mut writer = crate::store::JournalWriter::detached(tape);
        let all = std::iter::once(JournalKindOwned::Format { version: eventfull_core::JOURNAL_FORMAT }).chain(entries);
        for kind in all {
            crate::store::write_entry(&mut writer, self.wall_ns(), lamport, &kind)?;
        }
        writer.finish()?;
        let mut state = self.lock_state();
        self.refresh_journal(&mut state)?;
        if state.version() != version || state.entries_of(self.session) != own_entries {
            drop(state);
            std::fs::remove_file(&aside).map_err(io("removing a stale compaction", &aside))?;
            return Ok(0);
        }
        // every journal write takes the state lock: none runs from here on
        self.close_journal()?;
        std::fs::rename(&aside, &own).map_err(io("naming the compacted journal", &own))?;
        // the new file is in place on disk before any file it replaces goes
        std::fs::File::open(&dir)
            .and_then(|d| d.sync_all())
            .map_err(io("syncing the journal folder", &dir))?;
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
        self.refresh_journal(&mut state)?;
        Ok(merged)
    }

    /// For every result folder in the root, what its run record names as inputs. Run records are read once per result
    /// and kept; one that doesn't read is [Inputs::Unreadable], read again next time.
    pub(crate) fn input_graph(&self) -> Result<Graph, StoreError> {
        let root = &self.roots.results;
        let mut graph = BTreeMap::new();
        for e in std::fs::read_dir(root).map_err(io("listing the result root", root))? {
            let name = e.map_err(io("listing the result root", root))?.file_name();
            let Some(id) = name.to_str().and_then(parse_result_dir_name) else {
                continue;
            };
            let known = self.lock_inputs().get(&id).cloned();
            let inputs = match known {
                Some(i) => Inputs::Read(i),
                None => {
                    let read = ResultReader::open_with(&ResultDir::new(root, id), ReadMode::Prefix, std::sync::Arc::clone(self.files()));
                    match read
                        .ok()
                        .and_then(|r| run_of(&r).map(|run| run.inputs.iter().map(|i| i.result).collect::<Vec<_>>()))
                    {
                        Some(inputs) => {
                            self.lock_inputs().insert(id, inputs.clone());
                            Inputs::Read(inputs)
                        }
                        None => Inputs::Unreadable,
                    }
                }
            };
            graph.insert(id, inputs);
        }
        Ok(graph)
    }

    /// `graph` with the run records this process put in since it was read: its own results begun meanwhile. Called
    /// under the state lock, which [Store::begin_result](crate::Store::begin_result) registers a result under.
    pub(crate) fn with_cached(&self, mut graph: Graph) -> Graph {
        for (id, inputs) in self.lock_inputs().iter() {
            graph.insert(*id, Inputs::Read(inputs.clone()));
        }
        graph
    }
}
