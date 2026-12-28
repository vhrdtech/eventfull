//! [Store::compact] (CORE-134): the hidden runs' bytes removed from the project file and their stream files deleted.
//!
//! The project file is written anew without them ([crate::project::compact]); see there for the order of the steps
//! and what a kill leaves. Here the store's side: the runs it may remove, its readers let go, the bytes freed.

use eventfull_core::RunId;

use crate::check::Undecided;
use crate::error::{Refused, RunRefused, StoreError};
use crate::project::RunHole;
use crate::store::Store;

/// What [Store::compact] removed and freed.
#[derive(Debug)]
pub struct Compacted {
    /// The runs whose bytes are removed: every run hidden before the compact but those of [Self::kept].
    /// [Store::restore_run] refuses them now.
    pub runs: Vec<RunId>,
    /// The hidden runs that stay, as an older version of a path names them: [Store::restore_run] takes them, and then the
    /// version can be put back.
    pub kept: Vec<RunId>,
    /// The attachments removed ([crate::attachments]): no item names them and no undo brings one back that does.
    pub attachments: Vec<eventfull_core::BlobRef>,
    /// The project file's bytes before and after.
    pub project_bytes: (u64, u64),
    /// The bytes of the stream files removed.
    pub stream_bytes: u64,
    /// The stream files that failed to be removed, by run: the next open removes them.
    pub left: Vec<RunHole>,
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

impl Store {
    /// Remove the bytes of every hidden run ([Store::delete_run]) that no version of a path names
    /// ([ProjectModel::runs_of_paths](eventfull_core::ProjectModel::runs_of_paths)) from the project: the project file is written anew
    /// without them and their stream files are deleted. Their entries stay, and the
    /// [Compact](eventfull_core::Call::Compact) entry naming them is written last: [Store::restore_run] refuses them
    /// from then on. Every other run reads as before. A reader of the project file opened before keeps reading the
    /// file it opened.
    /// The attachments nothing needs go the same way, named in a [DropBlobs](eventfull_core::Call::DropBlobs) entry
    /// ([crate::attachments]). So do parts of attachments no entry names, of a put that ended early.
    /// With none of these nothing is written.
    ///
    /// The state decides what goes, so it is first held against every call the file holds ([check](crate::check)): the
    /// whole file is read once, with the project's writer held.
    ///
    /// A kill at any step leaves the project as it was or compacted; the next open removes what the compact left (its
    /// part file, or the removed runs' stream files).
    ///
    /// # Errors
    ///
    /// [Refused::ReadOnly] in a store open to read, [Refused::InMemory] for a memory project, [Refused::Layout] for
    /// one kept in piece files, whose oldest the caller trims ([ProjectFile::trim](crate::ProjectFile::trim));
    /// [RunRefused::Writing] while any run is written, and [RunRefused::Held] while a reader holds a run to remove (asked
    /// again once it lets go); [Refused::SlotsLeftOut] when the open left out slots of the state, which may name what would go;
    /// [StoreError::State] when the project's state lacks calls its file holds, or, with
    /// [UnsureState::Refuse](crate::check::UnsureState::Refuse), can't be told whole; a veto of the project's [CallHook](crate::CallHook). A failure before the rename leaves
    /// the project file as it was; one after it leaves it compacted, and the project closed in this store when its
    /// writer could not open the new file again (another process took its lock first).
    pub fn compact(&self) -> Result<Compacted, StoreError> {
        let _hushed = self.inner.marks().hush();
        if self.is_read_only() {
            return Err(StoreError::Refused(Refused::ReadOnly));
        }
        let inner = &self.inner;
        let project = inner.project.inner();
        if project.folder().is_some() {
            return Err(StoreError::Refused(Refused::Layout { what: "a compact" }));
        }
        let says = inner.names_and_says().1;
        // asked with the project's writer held: no run begins or reopens meanwhile
        let done = project.compact((inner.options.unsure_state, inner.options.lost_items), |runs| {
            if let Some(run) = inner.writing() {
                return Err(StoreError::Runs(RunRefused::Writing { run }));
            }
            if let Some(run) = runs.iter().find(|r| inner.held_out(**r)) {
                return Err(StoreError::Runs(RunRefused::Held { run: *run }));
            }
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
                unsure: Vec::new(),
            });
        }
        // every run's bytes are at other places now: the kept readers read the old file
        inner.lock_readers().clear();
        if let Some(path) = project.path() {
            inner.files.forget(path);
        }
        for run in &done.runs {
            inner.verdicts.forget(*run);
        }
        // committed: a failure from here on is a run's hole, its files removed by the next open
        let mut gone = crate::project::compact::StreamFilesGone::default();
        if let (Some(files), Some(first)) = (project.files_dir(), done.runs.first()) {
            match crate::project::compact::remove_stream_files(&files, &done.runs, |f| inner.files.forget(f)) {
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
            unsure: done.unsure,
        })
    }
}
