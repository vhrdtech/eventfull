//! [Store::compact] (CORE-134) and [Store::compact_runs] (CORE-262): the bytes of hidden runs, or of those an app names,
//! removed from the project file and their stream files deleted.
//!
//! The project file is written anew without them ([crate::project::compact]); see there for the order of the steps
//! and what a kill leaves. Here the store's side: the runs it may remove, its readers let go, the bytes freed.

use std::collections::{BTreeMap, BTreeSet};

use eventfull_core::RunId;

use crate::check::Undecided;
use crate::error::{Refused, RunRefused, StoreError};
use crate::project::RunHole;
use crate::project::runs_to_remove::{Backfills, NamedRuns, Which};
use crate::store::{Inner, Store};

/// What [Store::compact] or [Store::compact_runs] removed and freed.
#[derive(Debug)]
pub struct Compacted {
    /// The runs whose bytes are removed: every run hidden before the compact but those of [Self::kept], or each run named
    /// once. [Store::restore_run] refuses them now.
    pub runs: Vec<RunId>,
    /// The hidden runs that stay, their bytes with them: [Store::restore_run] takes them. Of [Store::compact] those that a
    /// version of a path names, which can be put back once its run is restored; of [Store::compact_runs] every hidden run
    /// not named.
    pub kept: Vec<RunId>,
    /// The attachments removed ([crate::attachments]): no item names them and no undo brings one back that does.
    pub attachments: Vec<eventfull_core::BlobRef>,
    /// The project file's bytes before and after. Those before count the last summary blocks of runs closed since the last cut,
    /// which the compact places first.
    pub project_bytes: (u64, u64),
    /// The bytes of the stream files removed.
    pub stream_bytes: u64,
    /// The stream files that failed to be removed, by run: the next open removes them.
    pub left: Vec<RunHole>,
    /// The indexes of the project file that did not read, by their place in the file before: they are written anew, found by
    /// a scan until now. No data was lost with them.
    pub repaired: Vec<crate::read::Damage>,
    /// Why it can't be told that the project's state held every call ever made, as in a file whose first pieces were cut
    /// off; empty when it did, or nothing was removed.
    pub unsure: Vec<Undecided>,
}

impl Compacted {
    /// The bytes freed: those the project file lost and those of the stream files removed. A reader still holding
    /// the old project file keeps its bytes until it lets go.
    pub fn bytes_freed(&self) -> u64 {
        let (before, after) = self.project_bytes;
        before.saturating_sub(after).saturating_add(self.stream_bytes)
    }
}

/// What [Store::compact_runs] of a list of runs would remove and free ([Store::bytes_of_compact_runs]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CompactTold {
    /// The runs that would go, each once.
    pub runs: Vec<RunId>,
    /// The hidden runs that would stay.
    pub kept: Vec<RunId>,
    /// The attachments that would go.
    pub attachments: Vec<eventfull_core::BlobRef>,
    /// The bytes the project file would lose, at least: never more than it loses.
    pub project_bytes_min: u64,
    /// The bytes of the runs' stream files, exactly.
    pub stream_bytes: u64,
}

impl CompactTold {
    /// The bytes that would be freed, at least ([Compacted::bytes_freed]).
    pub fn bytes_freed_min(&self) -> u64 {
        self.project_bytes_min.saturating_add(self.stream_bytes)
    }
}

impl Store {
    /// Remove the bytes of every hidden run ([Store::delete_run]) that no version of a path names
    /// ([ProjectModel::runs_of_paths](eventfull_core::ProjectModel::runs_of_paths)) from the project: the project file is written anew
    /// without them and their stream files are deleted. Their entries stay, and the
    /// [Compact](eventfull_core::Call::Compact) entry naming them is written last: [Store::restore_run] refuses them
    /// from then on. Every other run reads as before. A reader of the project file opened before keeps reading the
    /// file it opened.
    /// The attachments nothing needs go the same way, named in a [DropBlobs](eventfull_core::Call::DropBlobs) entry
    /// ([crate::attachments]). So do parts of attachments no entry names, of a put that ended early.
    /// An index of the file that doesn't read, no data lost with it, is repaired so: [Compacted::repaired] tells of it, and
    /// [Check::damaged_indexes](crate::check::Check::damaged_indexes) counts it before. A file that lost data is refused, as a
    /// read of it fails.
    /// With none of these nothing is written.
    ///
    /// A store made by [Store::memory](crate::Store::memory) and spilled ([Store::spill]) is compacted in the file it spilled to,
    /// which opens as the project before and after ([Store::open]). Its unsaved runs and
    /// memory-only tracks ([SeriesChain::Memory](crate::SeriesChain::Memory)) are not in that file and stay as they are. One that
    /// dropped its oldest pieces before it spilled has lost its first entries, so its state can't be told whole:
    /// [Compacted::unsure] says so, or it is refused with [UnsureState::Refuse](crate::check::UnsureState::Refuse). A spill
    /// asked meanwhile waits for the compact.
    ///
    /// The state decides what goes, so it is first held against every call the file holds ([check](crate::check)): the
    /// whole file is read once, with the project's writer held.
    ///
    /// A kill at any step leaves the project as it was or compacted; the next open removes what the compact left (its
    /// part file, or the removed runs' stream files).
    ///
    /// # Errors
    ///
    /// [Refused::ReadOnly] in a store open to read; [Refused::InMemory] for a memory store not spilled, or with pieces left
    /// in memory, or in the file before, by a spill that failed; [Refused::Layout] for
    /// one kept in piece files, whose oldest the caller trims ([ProjectFile::trim](crate::ProjectFile::trim));
    /// [RunRefused::Writing] while any run is written, and [RunRefused::Held] while a reader holds a run to remove (asked
    /// again once it lets go); [Refused::SlotsLeftOut] when the open left out slots of the state, which may name what would go;
    /// [StoreError::State] when the project's state lacks calls its file holds, or, with
    /// [UnsureState::Refuse](crate::check::UnsureState::Refuse), can't be told whole; a veto of the project's [CallHook](crate::CallHook). A failure before the rename leaves
    /// the project file as it was; one after it leaves it compacted, and the project closed in this store when its
    /// writer could not open the new file again (another process took its lock first).
    pub fn compact(&self) -> Result<Compacted, StoreError> {
        self.compact_of(|| Ok(Which::Hidden))
    }

    /// Remove the bytes of the runs `runs` and of no other, as [Store::compact] removes those of every hidden run: the same
    /// steps, the same whole read of the file, the same attachments let go. Every other hidden run keeps its bytes and is
    /// told in [Compacted::kept].
    ///
    /// A run named is hidden, or closed with no put in force: one never put, or put withheld and shown by nothing. One not
    /// hidden yet is hidden in the same step, by an entry of the store's own actor that nobody's undo steps on: a kill leaves
    /// it as it was, or hidden and removed. A run named twice counts once. With no run named nothing is done: nothing is
    /// written, and no attachment let go.
    ///
    /// A run's late items lie in its backfill run, which a timeline reads through that run alone. The two are named
    /// together: one without the other is refused, so that no bytes stay behind unseen.
    ///
    /// An undo or a redo that needs a removed run is stepped over from then on
    /// ([ProjectModel::undo_step](eventfull_core::ProjectModel::undo_step)).
    ///
    /// # Errors
    ///
    /// Those of [Store::compact], and one for the first run that can't go; nothing is written then, and no run named is
    /// hidden. [RunRefused::Needed] with the reason ([RunNeeded](crate::RunNeeded)): it is shown, pinned, named by a version of a path, not
    /// closed, of another project, removed already, or named without its backfill run or the run it is the backfill run of.
    /// [RunRefused::NotFound] for a run the project doesn't know, [RunRefused::Unsaved] for an unsaved one,
    /// [RunRefused::Unreadable] for one not hidden whose definitions don't read.
    /// The host's hook is asked of each run to hide and of the compact.
    pub fn compact_runs(&self, runs: &[RunId]) -> Result<Compacted, StoreError> {
        self.compact_of(|| self.inner.named_runs(runs).map(Which::Named))
    }

    /// What [Store::compact_runs] of `runs` would remove and free now. Nothing is written.
    ///
    /// The bytes of stream files are exact. Those of the project file are a lower bound from its index, no block of data
    /// read: the chunks of the runs, the summaries over them and the attachments let go, less what the compact writes: its
    /// entries, the slots they change and the index of a last piece not closed yet. Not counted is what the index doesn't
    /// list by run: definitions in blocks that other runs share, index rows, slots of the state put more than once, of
    /// which the copy keeps the newest, and what small pieces repeat, which the copy joins. A run with little data beside its definitions may be told to free nothing in the
    /// project file.
    ///
    /// # Errors
    ///
    /// Those of [Store::compact_runs], the host's hook asked too, but for the two that take a read of the whole file:
    /// [StoreError::State] for a state that lacks calls or can't be told whole, and for logged items no read shows. The
    /// compact can still be refused with these.
    pub fn bytes_of_compact_runs(&self, runs: &[RunId]) -> Result<CompactTold, StoreError> {
        self.compactable()?;
        let inner = &self.inner;
        let which = Which::Named(inner.named_runs(runs)?);
        let says = inner.names_and_says().1;
        let told = inner.project.inner().bytes_of_compact(&which, &inner.files, |runs| {
            inner.let_go_of(runs)?;
            Ok(crate::clock_names::removed_clocks(runs, &says))
        })?;
        Ok(CompactTold {
            runs: told.runs,
            kept: told.kept,
            attachments: told.attachments,
            project_bytes_min: told.project_bytes_min,
            stream_bytes: told.stream_bytes,
        })
    }

    /// Refused for a store open to read and for a project in piece files.
    fn compactable(&self) -> Result<(), StoreError> {
        if self.is_read_only() {
            return Err(StoreError::Refused(Refused::ReadOnly));
        }
        if self.inner.project.inner().folder().is_some() {
            return Err(StoreError::Refused(Refused::Layout { what: "a compact" }));
        }
        Ok(())
    }

    /// Remove the runs `which` tells ([Store::compact]).
    fn compact_of(&self, which: impl FnOnce() -> Result<Which, StoreError>) -> Result<Compacted, StoreError> {
        let _hushed = self.inner.marks().hush();
        self.compactable()?;
        let inner = &self.inner;
        let project = inner.project.inner();
        let which = which()?;
        let says = inner.names_and_says().1;
        // asked with the project's writer held: no run begins or reopens meanwhile
        let done = project.compact(&which, (inner.options.unsure_state, inner.options.lost_items), |runs| {
            inner.let_go_of(runs)?;
            Ok(crate::clock_names::removed_clocks(runs, &says))
        })?;
        if !done.rewritten {
            return Ok(Compacted {
                runs: done.runs,
                kept: done.kept,
                attachments: done.attachments,
                project_bytes: (done.bytes_before, done.bytes_after),
                stream_bytes: 0,
                left: Vec::new(),
                repaired: Vec::new(),
                unsure: Vec::new(),
            });
        }
        // every run's bytes are at other places now: the kept readers read the old file
        inner.lock_readers().clear();
        if let Some(path) = self.home() {
            inner.files.forget(&path);
        }
        // the chunks kept for a run's writer are named by their place alone
        for run in project.with_model(|m| m.state.runs.keys().copied().collect::<Vec<_>>()) {
            inner.cache.forget_run(run);
        }
        for run in &done.runs {
            inner.verdicts.forget(*run);
        }
        // committed: a failure from here on is a run's hole, its files removed by the next open
        let mut gone = crate::project::compact::StreamFilesGone::default();
        if let (Some(files), Some(first)) = (project.files_dir(), done.runs.first()) {
            match crate::project::compact::remove_stream_files(&files, &done.runs, |place| place.forget(&inner.files)) {
                Ok(g) => gone = g,
                Err(why) => gone.left.push(RunHole { run: *first, why }),
            }
        }
        // the file is another: what every run says of clocks is read from it here, not by the view that asks next
        inner.make_clock_names();
        inner.raise();
        Ok(Compacted {
            runs: done.runs,
            kept: done.kept,
            attachments: done.attachments,
            project_bytes: (done.bytes_before, done.bytes_after),
            stream_bytes: gone.bytes,
            left: gone.left,
            repaired: done.repaired,
            unsure: done.unsure,
        })
    }
}

impl Inner {
    /// Refused while any run is written, or a reader holds one of `runs`.
    fn let_go_of(&self, runs: &[RunId]) -> Result<(), StoreError> {
        if let Some(run) = self.writing() {
            return Err(StoreError::Runs(RunRefused::Writing { run }));
        }
        if let Some(run) = runs.iter().find(|r| self.held_out(**r)) {
            return Err(StoreError::Runs(RunRefused::Held { run: *run }));
        }
        Ok(())
    }

    /// The runs `runs` an app names, with whose backfill run each run of the project is. Refused by name for one written
    /// now or unsaved.
    fn named_runs(&self, runs: &[RunId]) -> Result<NamedRuns, StoreError> {
        if runs.is_empty() {
            return Ok(NamedRuns::new(runs, Backfills::default()));
        }
        let written: BTreeSet<RunId> = self.unclosed_runs().into_iter().collect();
        if let Some(run) = runs.iter().find(|r| self.unsaved.of(**r).is_some_and(|u| !u.is_saved())) {
            return Err(StoreError::Runs(RunRefused::Unsaved { run: *run }));
        }
        if let Some(run) = runs.iter().find(|r| written.contains(r)) {
            return Err(StoreError::Runs(RunRefused::Writing { run: *run }));
        }
        let of_project: Vec<RunId> = self.project.inner().with_model(|m| {
            let runs = m.state.runs.iter().filter(|(run, r)| !r.removed && !m.is_foreign(**run));
            runs.map(|(run, _)| *run).collect()
        });
        let mut backfills = Backfills::default();
        for run in of_project {
            match self.run_clocks(run) {
                Ok(Some(clocks)) => _ = backfills.of.insert(run, clocks.backfill_of),
                Ok(None) | Err(_) => _ = backfills.unread.insert(run, None),
            }
        }
        if !backfills.unread.is_empty() {
            let ids: BTreeMap<RunId, RunId> = runs
                .iter()
                .filter_map(|run| {
                    Some((crate::write::run_id(&crate::write::backfill_run(&*self.record_of(*run)?, *run), run.nonce)?, *run))
                })
                .collect();
            for (run, of) in &mut backfills.unread {
                *of = ids.get(run).copied();
            }
        }
        Ok(NamedRuns::new(runs, backfills))
    }
}
