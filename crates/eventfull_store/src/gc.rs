//! Deleting runs and collecting their files.
//!
//! [Store::delete] marks a run deleted in the journal, at any time and from any opener. [Store::gc] removes the
//! files of deleted runs, and only with the run root to itself ([holds](crate::holds)). Both keep a run
//! that a current pointer names, that this process writes or holds, or that a kept run reads: every input, at
//! any depth, of every run not deleted or kept. Anchors of user items keep no run (R3).
//!
//! What gc can't read or prove stops it, nothing is assumed absent: a journal that may say more than this build read,
//! a run it would have to follow whose run record doesn't read. Both refuse naming the cause.
//!
//! A backfill run belongs to its run, as the store noted in its files ([StoreNote::Backfill](eventfull_core::StoreNote)):
//! it is kept while its run is, deleting it alone is refused while its run is here and not deleted
//! ([Kept::Backfill]), and deleting its run deletes it too. One whose run is collected or never here is deleted alone.
//!
//! A deleted run kept as an input stays deleted: no pointer and no run may name it, and a rerun of it is refused
//! while its folder is there. [Store::collect_forced] removes such a run on request; the runs that read it are
//! then not rebuildable, and [Store::missing_inputs] names what they lack.
//!
//! gc also removes the scratch folders that straightens which stopped left ([SCRATCH_DIR]), and compacts the journal:
//! it writes the merged state to this session's file and removes every other session's file. Decisions are taken under the journal state's lock; file work runs outside it.

use std::collections::{BTreeMap, BTreeSet};

use crate::journal::{JournalKindOwned, RunStatus};
use eventfull_core::{RunId, TrackId};
use ww_tape::SessionTag;

use crate::error::{RunRefused, StoreError, io};
use crate::journal::{ENTRY_ITEMS_MAX, JOURNAL_DIR, JournalState, journal_name};
use crate::layout::{RunDir, parse_run_dir_name};
use crate::origin::SCRATCH_DIR;
use crate::pointers::{backfill_of, run_of};
use crate::read::{ReadMode, RunReader};
use crate::store::{Inner, Store};

/// Why a deleted run is kept.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kept {
    /// A current pointer of this track names it.
    Pointed { track: TrackId },
    /// The run record of this kept run names it as an input.
    Input { by: RunId },
    /// A reader or snapshot of this process holds it.
    Held,
    /// A writer holds it: this process, or another through the run's writer lock.
    Writing,
    /// It is a backfill run of this run, not deleted: it goes with its run.
    Backfill { of: RunId },
}

/// What a gc run did.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct GcReport {
    /// Deleted runs whose files are gone now, by id.
    pub collected: Vec<RunId>,
    /// Deleted runs kept, by id, with why.
    pub kept: Vec<(RunId, Kept)>,
    /// Journal files of other sessions merged into this session's and removed.
    pub journals_merged: usize,
    /// Scratch folders of straightens that stopped ([SCRATCH_DIR]), removed.
    pub scratch_removed: usize,
}

/// What a run folder's run record says it read.
#[derive(Debug, Clone)]
pub(crate) enum Inputs {
    Read(Vec<RunId>),
    /// The run record doesn't read: what it read is not known.
    Unreadable,
    /// The run's files are of a ww_tape format or layout this build doesn't read: the refusal.
    OtherFormat(RunRefused),
}

/// The inputs of every run folder of the root.
type Graph = BTreeMap<RunId, Inputs>;

impl Store {
    /// Mark run `id` deleted: [Self::gc] may remove its files later. Readers keep reading it until then, and no new
    /// pointer or run may name it. Refused when a current pointer names it, a run kept reads it, a writer in any
    /// process holds it, or the run record of a run it would have to follow doesn't read. Deleting a deleted run does
    /// nothing.
    pub fn delete(&self, id: RunId) -> Result<(), StoreError> {
        self.delete_as(id, None)
    }

    /// [Self::delete] of run `id`, whose writer lock the caller holds as `lock`.
    pub(crate) fn delete_locked(&self, id: RunId, lock: &crate::recover::WriterLock) -> Result<(), StoreError> {
        self.delete_as(id, Some(lock))
    }

    /// [Self::delete], the writer lock of run `id` held by the caller when `lock` is given.
    fn delete_as(&self, id: RunId, lock: Option<&crate::recover::WriterLock>) -> Result<(), StoreError> {
        let writer_on = |r: RunId| {
            if r == id && lock.is_some() {
                Ok(self.inner.writes(r))
            } else {
                self.inner.writer_on(r)
            }
        };
        let graph = self.inner.input_graph()?;
        let mut state = self.inner.lock_state();
        self.inner.refresh_journal(&mut state)?;
        let graph = self.inner.with_cached(graph);
        let kept = |why| Err(StoreError::Runs(RunRefused::Kept { run: id, why }));
        if writer_on(id)? {
            return kept(Kept::Writing);
        }
        match state.status(id) {
            RunStatus::Deleted => return Ok(()),
            RunStatus::Collected => return Err(StoreError::Runs(RunRefused::NotFound { run: id })),
            // a status of a later kind never reaches the state, see JournalState::apply
            RunStatus::Live | RunStatus::Unknown(_) => {}
        }
        if !RunDir::new(&self.inner.roots.runs, id).path().is_dir() {
            return Err(StoreError::Runs(RunRefused::NotFound { run: id }));
        }
        let backfills = self.inner.backfills();
        // kept with a parent that is still here; one whose parent is collected or never here goes alone
        let parent_here = |p: &RunId| !state.is_deleted(*p) && RunDir::new(&self.inner.roots.runs, *p).path().is_dir();
        if let Some(of) = backfills.parent(id).filter(parent_here) {
            return kept(Kept::Backfill { of });
        }
        // the run and its backfill runs, at any depth, go together
        let group = backfills.group(id);
        for r in &group {
            if let Some(track) = state.named_by(*r) {
                return kept(Kept::Pointed { track });
            }
            if writer_on(*r)? {
                return kept(Kept::Writing);
            }
        }
        let roots: Vec<RunId> = graph.keys().copied().filter(|r| !group.contains(r) && !state.is_deleted(*r)).collect();
        let reach = closure(&graph, &state, &backfills, roots, &group)?;
        if let Some(by) = group.iter().find_map(|r| reach.get(r)) {
            return kept(Kept::Input { by: *by });
        }
        // backfill runs that never came have no folder
        let here = |r: &RunId| *r == id || RunDir::new(&self.inner.roots.runs, *r).path().is_dir();
        let live: Vec<RunId> = group.iter().copied().filter(|r| here(r) && state.status(*r) == RunStatus::Live).collect();
        for r in live {
            self.inner.journal_locked(&mut state, JournalKindOwned::Deleted { run: r })?;
        }
        drop(state);
        self.inner.raise();
        Ok(())
    }

    /// Remove the files of every deleted run nothing keeps, see the [module docs](self). Refused, without
    /// waiting, while another opener has the run root open or runs gc ([RunRefused::InUse]), while the journal
    /// is unsure ([RunRefused::JournalUnsure]) and while a run it must follow doesn't read
    /// ([RunRefused::Unreadable]).
    pub fn gc(&self) -> Result<GcReport, StoreError> {
        self.inner.store_lock.exclusive(|| self.inner.collect())
    }

    /// Remove the files of deleted run `id` though runs kept read it, as [Self::gc] would otherwise keep it:
    /// a large input goes while a small derived run stays. The journal records which runs read it; they are
    /// not rebuildable any more ([Self::missing_inputs]). Refused as gc is, and when `id` is not deleted or is kept
    /// for another reason than an input.
    pub fn collect_forced(&self, id: RunId) -> Result<(), StoreError> {
        self.inner.store_lock.exclusive(|| self.inner.collect_forced(id))
    }

    /// The inputs, at any depth, of run `id` that the run root doesn't hold, each with the run that names
    /// it: empty when `id` can be rebuilt from what is here. Refused when a run record on the way doesn't read.
    pub fn missing_inputs(&self, id: RunId) -> Result<Vec<(RunId, RunId)>, StoreError> {
        let graph = self.inner.input_graph()?;
        let graph = {
            let _state = self.inner.lock_state();
            self.inner.with_cached(graph)
        };
        if !graph.contains_key(&id) {
            return Err(StoreError::Runs(RunRefused::NotFound { run: id }));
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
                Some(Inputs::Unreadable) => return Err(StoreError::Runs(RunRefused::Unreadable { run: r })),
                Some(Inputs::OtherFormat(refused)) => return Err(StoreError::Runs(refused.clone())),
                None => {}
            }
        }
        out.sort();
        Ok(out)
    }
}

/// Every run reached from `roots` through inputs and backfill runs, at any depth, with the run that names it
/// first; refused at a run on the way whose run record doesn't read. A `stop` run is reached but not followed.
fn closure(
    graph: &Graph,
    state: &JournalState,
    backfills: &Backfills,
    roots: Vec<RunId>,
    stop: &BTreeSet<RunId>,
) -> Result<BTreeMap<RunId, RunId>, StoreError> {
    let mut by = BTreeMap::new();
    let mut seen = BTreeSet::new();
    let mut stack = roots;
    while let Some(r) = stack.pop() {
        if !seen.insert(r) || stop.contains(&r) {
            continue;
        }
        for b in backfills.children(r) {
            by.entry(b).or_insert(r);
            stack.push(b);
        }
        match graph.get(&r) {
            Some(Inputs::Read(inputs)) => {
                for i in inputs {
                    by.entry(*i).or_insert(r);
                    if state.status(*i) != RunStatus::Collected {
                        stack.push(*i);
                    }
                }
            }
            Some(Inputs::Unreadable) => return Err(StoreError::Runs(RunRefused::Unreadable { run: r })),
            Some(Inputs::OtherFormat(refused)) => return Err(StoreError::Runs(refused.clone())),
            // an input this root doesn't hold: nothing here to follow
            None => {}
        }
    }
    Ok(by)
}

/// Which runs are backfill runs of which, as this process has read their notes or begun them.
pub(crate) struct Backfills {
    parents: BTreeMap<RunId, RunId>,
    children: BTreeMap<RunId, Vec<RunId>>,
}

impl Backfills {
    /// The run `id` is a backfill run of.
    fn parent(&self, id: RunId) -> Option<RunId> {
        self.parents.get(&id).copied()
    }

    /// The backfill runs of `id`, one level down.
    fn children(&self, id: RunId) -> impl Iterator<Item = RunId> + '_ {
        self.children.get(&id).into_iter().flatten().copied()
    }

    /// `id` and its backfill runs at any depth.
    fn group(&self, id: RunId) -> BTreeSet<RunId> {
        let mut out = BTreeSet::from([id]);
        let mut stack = vec![id];
        while let Some(r) = stack.pop() {
            for b in self.children(r) {
                if out.insert(b) {
                    stack.push(b);
                }
            }
        }
        out
    }
}

impl Inner {
    /// Which runs are backfill runs of which, as known now.
    pub(crate) fn backfills(&self) -> Backfills {
        let parents = self.lock_backfills().clone();
        let mut children: BTreeMap<RunId, Vec<RunId>> = BTreeMap::new();
        for (b, p) in &parents {
            children.entry(*p).or_default().push(*b);
        }
        Backfills { parents, children }
    }
}

/// What gc decided under the state lock.
struct Decision {
    kept: BTreeMap<RunId, Kept>,
    /// Claimed and to be removed
    remove: Vec<RunId>,
}

impl Inner {
    /// [Store::gc] with the run root to this opener alone.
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
        report.scratch_removed = self.remove_scratch()?;
        report.journals_merged = self.compact()?;
        Ok(report)
    }

    /// Remove every folder in [SCRATCH_DIR] but those of straightens this process runs: no other opener runs one
    /// while gc has the run root to itself. Returns how many went.
    fn remove_scratch(&self) -> Result<usize, StoreError> {
        let root = self.roots.runs.join(SCRATCH_DIR);
        let list = match std::fs::read_dir(&root) {
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(0),
            list => list.map_err(io("listing the scratch folder", &root))?,
        };
        let mut removed = 0;
        for e in list {
            let path = e.map_err(io("listing the scratch folder", &root))?.path();
            let running = path
                .file_name()
                .and_then(|n| n.to_str())
                .and_then(parse_run_dir_name)
                .is_some_and(|id| self.writes(id));
            if !running {
                std::fs::remove_dir_all(&path).map_err(io("removing a scratch folder", &path))?;
                removed += 1;
            }
        }
        Ok(removed)
    }

    /// [Store::collect_forced] with the run root to this opener alone.
    fn collect_forced(&self, id: RunId) -> Result<(), StoreError> {
        let graph = self.input_graph()?;
        let by: Vec<RunId> = graph
            .iter()
            .filter(|(_, inputs)| matches!(inputs, Inputs::Read(i) if i.contains(&id)))
            .map(|(r, _)| *r)
            .collect();
        let decision = self.decide(graph, Some(id))?;
        if let Some(why) = decision.kept.get(&id).filter(|k| !matches!(k, Kept::Input { .. })) {
            return Err(StoreError::Runs(RunRefused::Kept { run: id, why: *why }));
        }
        let removed = self.remove(&decision.remove).map_err(|(_, e)| e)?;
        self.record_collected(&removed, Some((id, by)))?;
        Ok(())
    }

    /// Decide under the state lock which deleted runs are kept and claim the others; `force` is also claimed
    /// when it is kept only as an input, and only it then. The claims hold off new holds until [Self::remove].
    fn decide(&self, graph: Graph, force: Option<RunId>) -> Result<Decision, StoreError> {
        let mut state = self.lock_state();
        self.refresh_journal(&mut state)?;
        if let Some((session, why)) = state.unsure() {
            return Err(StoreError::Runs(RunRefused::JournalUnsure { session, why }));
        }
        let graph = self.with_cached(graph);
        if let Some(id) = force {
            match state.status(id) {
                RunStatus::Deleted => {}
                RunStatus::Collected => return Err(StoreError::Runs(RunRefused::NotFound { run: id })),
                RunStatus::Live | RunStatus::Unknown(_) => return Err(StoreError::Runs(RunRefused::Live { run: id })),
            }
        }
        let candidates: Vec<RunId> = match force {
            Some(id) => vec![id],
            None => state.deleted(),
        };
        let mut kept: BTreeMap<RunId, Kept> = BTreeMap::new();
        let mut claimed = Vec::new();
        for id in candidates {
            if self.writer_on(id)? {
                kept.insert(id, Kept::Writing);
            } else if let Some(track) = state.named_by(id) {
                kept.insert(id, Kept::Pointed { track });
            } else if self.holds.claim(id) {
                claimed.push(id);
            } else {
                kept.insert(id, Kept::Held);
            }
        }
        // every input, at any depth, of a run not deleted or kept
        let roots: Vec<RunId> = graph
            .keys()
            .copied()
            .filter(|r| !state.is_deleted(*r) && Some(*r) != force)
            .chain(kept.keys().copied())
            .collect();
        let backfills = self.backfills();
        let reach = match closure(&graph, &state, &backfills, roots, &BTreeSet::new()) {
            Ok(r) => r,
            Err(e) => {
                for id in &claimed {
                    self.holds.unclaim(*id);
                }
                return Err(e);
            }
        };
        let mut remove = Vec::new();
        for id in claimed {
            match reach.get(&id) {
                Some(by) if Some(id) != force => {
                    let why = if backfills.parent(id) == Some(*by) {
                        Kept::Backfill { of: *by }
                    } else {
                        Kept::Input { by: *by }
                    };
                    kept.insert(id, why);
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
    pub(crate) fn remove(&self, ids: &[RunId]) -> Result<Vec<RunId>, (Vec<RunId>, StoreError)> {
        let mut done = Vec::new();
        let mut failed = None;
        for id in ids {
            if failed.is_none() {
                let dir = RunDir::new(&self.roots.runs, *id);
                match std::fs::remove_dir_all(dir.path()) {
                    Ok(()) => done.push(*id),
                    Err(e) if e.kind() == std::io::ErrorKind::NotFound => done.push(*id),
                    Err(e) => failed = Some(io("removing a run", dir.path())(e)),
                }
                if done.last() == Some(id) {
                    // the bytes the verdicts were of are gone; a run made again under the id starts unverified
                    self.verdicts.forget(*id);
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

    /// Journal the runs whose files are gone, after a forced removal's record when there was one.
    pub(crate) fn record_collected(&self, collected: &[RunId], forced: Option<(RunId, Vec<RunId>)>) -> Result<(), StoreError> {
        let mut state = self.lock_state();
        if let Some((run, by)) = forced
            && collected.contains(&run)
        {
            for part in by.chunks(ENTRY_ITEMS_MAX) {
                self.journal_locked(&mut state, JournalKindOwned::Forced { run, by: part.to_vec() })?;
            }
        }
        for part in collected.chunks(ENTRY_ITEMS_MAX) {
            self.journal_locked(&mut state, JournalKindOwned::Collected { runs: part.to_vec() })?;
        }
        drop(state);
        self.lock_inputs().retain(|id, _| !collected.contains(id));
        self.forget_runs(collected);
        if !collected.is_empty() {
            self.raise();
        }
        Ok(())
    }

    /// Write the merged state as this session's journal file and remove every other session's; returns how many were
    /// removed. Runs with the root to this opener alone, so no other session writes a journal meanwhile; when this
    /// session wrote an entry while the file was made, the compaction is left for the next gc.
    fn compact(&self) -> Result<usize, StoreError> {
        let dir = self.roots.runs.join(JOURNAL_DIR);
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
        let mut tape = ww_tape_fs::writer::create(&aside, self.journal_sync())?;
        tape.set_session(SessionTag::from_seed(&self.session.to_le_bytes()))?;
        let mut writer = crate::store::JournalWriter::detached(tape)?;
        let all = std::iter::once(JournalKindOwned::Format { version: crate::journal::JOURNAL_FORMAT }).chain(entries);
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
                // the lock file a session that stopped without closing left beside its journal; no writer holds it
                let lock = crate::layout::lock_name(&path);
                match std::fs::remove_file(&lock) {
                    Err(e) if e.kind() != std::io::ErrorKind::NotFound => return Err(io("removing a merged journal's lock", &lock)(e)),
                    _ => {}
                }
                removed.insert(session);
            }
        }
        let merged = removed.len();
        removed.insert(self.session);
        state.forget(&removed);
        self.refresh_journal(&mut state)?;
        Ok(merged)
    }

    /// For every run folder in the root, what its run record names as inputs. Run records are read once per run
    /// and kept; one that doesn't read is [Inputs::Unreadable], read again next time.
    pub(crate) fn input_graph(&self) -> Result<Graph, StoreError> {
        let root = &self.roots.runs;
        let mut graph = BTreeMap::new();
        for e in std::fs::read_dir(root).map_err(io("listing the run root", root))? {
            let name = e.map_err(io("listing the run root", root))?.file_name();
            let Some(id) = name.to_str().and_then(parse_run_dir_name) else {
                continue;
            };
            let known = self.lock_inputs().get(&id).cloned();
            let inputs = if let Some(i) = known {
                Inputs::Read(i)
            } else {
                let read = RunReader::open_in(&RunDir::new(root, id), ReadMode::Prefix, (self.files(), &self.cache), &self.verdicts);
                if let Err(StoreError::Runs(refused)) = &read
                    && refused.is_other_format()
                {
                    graph.insert(id, Inputs::OtherFormat(refused.clone()));
                    continue;
                }
                let read = read.ok();
                if let Some(parent) = read.as_ref().and_then(backfill_of) {
                    self.lock_backfills().insert(id, parent);
                }
                let record = read.as_ref().and_then(|r| run_of(r).cloned());
                if let Some(run) = &record {
                    self.learn_record(id, run);
                }
                match record.map(|run| run.inputs.iter().map(|i| i.run).collect::<Vec<_>>()) {
                    Some(inputs) => {
                        self.lock_inputs().insert(id, inputs.clone());
                        Inputs::Read(inputs)
                    }
                    None => Inputs::Unreadable,
                }
            };
            graph.insert(id, inputs);
        }
        Ok(graph)
    }

    /// `graph` with the run records this process put in since it was read: its own runs begun meanwhile. Called
    /// under the state lock, which [Store::begin_run](crate::Store::begin_run) registers a run under.
    pub(crate) fn with_cached(&self, mut graph: Graph) -> Graph {
        for (id, inputs) in self.lock_inputs().iter() {
            graph.insert(*id, Inputs::Read(inputs.clone()));
        }
        graph
    }
}
