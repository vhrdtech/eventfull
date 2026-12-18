//! [Store::spill] (CORE-180): a store kept in memory whole moves to a folder of piece files while it is written.
//!
//! The project's side is [crate::project::spill]: the pieces copied, the writer switched at a cut. Here the store's
//! side: who may spill, and the readers told.

use std::path::{Path, PathBuf};

use crate::error::{Refused, StoreError};
use crate::store::Store;

impl Store {
    /// Move the store's pieces into folder `dir`, which must not exist, and write its next pieces there: a store made
    /// by [Store::memory]. Runs go on being written meanwhile; every reader reads on, the pieces moved read from their
    /// files. Once it returns, the memory the moved pieces held is freed, the store is no longer full, and `dir` reads
    /// as a project kept in piece files ([Store::open]) once the store closes.
    ///
    /// A store that drops its oldest pieces ([MemoryBound::dropping](crate::MemoryBound::dropping)) moves the pieces
    /// it still holds and keeps every piece from then on; what it dropped before reads as evicted holes, in the store
    /// and in `dir`. [MemoryHeld::dropped_bytes](crate::MemoryHeld::dropped_bytes) goes on counting it.
    ///
    /// A store spilled before moves its piece files from the folder it spilled to last into `dir`: renamed where both
    /// are on one file system, else copied. That folder is the caller's to remove once this returns.
    ///
    /// # Errors
    ///
    /// [Refused::ReadOnly] in a store open to read; [Refused::Layout] for a store of a file or a folder; an I/O error
    /// making `dir` (it exists) or moving a piece. A failure before the writer switched to `dir` removes it and
    /// leaves the store as it was, one that dropped dropping again; a later one is the writer's and stops it.
    pub fn spill(&self, dir: &Path) -> Result<(), StoreError> {
        if self.is_read_only() {
            return Err(StoreError::Refused(Refused::ReadOnly));
        }
        self.inner.project.inner().spill(dir)?;
        self.inner.raise();
        Ok(())
    }

    /// The folder a memory store spilled to last ([Store::spill]); None for a store not spilled, or not in memory.
    pub fn spilled_to(&self) -> Option<PathBuf> {
        let project = self.inner.project.inner();
        let folder = project.ring()?.tapes.folder()?;
        Some(folder.dir().to_path_buf())
    }

    /// Where the project lives on disk: its file or folder ([Store::path]), or the folder a memory store spilled to
    /// last, which opens as the project once the store closes. None for a memory store not spilled.
    pub(crate) fn home(&self) -> Option<PathBuf> {
        self.path().map(Path::to_path_buf).or_else(|| self.spilled_to())
    }

    /// What a memory store's pieces in memory hold now and what its bound dropped; None for a store of a file or a
    /// folder.
    pub fn memory_held(&self) -> Option<Result<crate::MemoryHeld, StoreError>> {
        let project = self.inner.project.inner();
        let ring = project.ring()?;
        Some(ring.held())
    }
}
