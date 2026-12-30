//! A memory project kept whole moves to one file while it is written (CORE-180).
//!
//! A memory project's pieces are, byte for byte, the pieces of a project file
//! ([ProjectLayout::File](crate::ProjectLayout::File)) laid back to back. A spill copies each closed piece to the end
//! of a new file while the writer goes on, switches the writer at a cut to make its next pieces there
//! ([SpillFile]), and the piece the cut closed is copied before the new one starts; then the copies in memory are let
//! go. A piece keeps its seq and its bytes, so every place a reader holds stays true, and the file opens as a project
//! file once the store closes.
//!
//! From the switch on the writer cuts as that of a project file does ([ProjectOptions::cut](crate::ProjectOptions::cut)); until
//! then its pieces are small ([ProjectOptions::memory_cut_bytes](crate::ProjectOptions::memory_cut_bytes), CORE-198).
//!
//! A spill of a project spilled before renames the file where both names are on one file system: its writer and its
//! readers go on with the file they hold open. Elsewhere it copies the closed pieces into a new file and switches the
//! writer there at a cut as a first spill does; the old file is the caller's to remove once the spill returns.
//!
//! A project that drops its oldest pieces moves the pieces it still holds and keeps every piece from then on: it
//! lies on disk. What it dropped before stays dropped, an [Evicted](eventfull_core::Call::Evicted) entry each, read as
//! evicted holes; a cut carries every live slot into the next piece, so the file opens without its first pieces.

use std::fs::File;
use std::path::{Path, PathBuf};
use std::sync::{Arc, MutexGuard};

use super::{Home, ProjectInner};
use crate::error::{Refused, StoreError, io};
use crate::sink::MemTapes;
use crate::spill_file::{SpillFile, SpillSink, write_err};

/// Rename `from` to `to`.
pub(crate) type Rename = fn(&Path, &Path) -> std::io::Result<()>;

/// The rename of the file system: [std::fs::rename].
pub(crate) fn rename(from: &Path, to: &Path) -> std::io::Result<()> {
    std::fs::rename(from, to)
}

impl ProjectInner {
    /// Move the project's pieces into the new file `to` and write its next pieces there; see the
    /// [module docs](self). A file spilled to before moves by `rename` where it can. A failure before the writer
    /// switched removes `to` and leaves the project as it was; one after it is the writer's.
    pub(crate) fn spill(&self, to: &Path, rename: Rename) -> Result<(), StoreError> {
        let Home::Memory { .. } = &self.home else {
            return Err(StoreError::Refused(Refused::Layout { what: "a spill" }));
        };
        let before = self.ring().map(|r| r.bound()).ok_or(StoreError::Refused(Refused::Layout { what: "a spill" }))?;
        if before.keeps() {
            return self.move_pieces(to, rename);
        }
        // what it dropped is written before it keeps every piece, so no drop goes unrecorded
        self.write_evicted()?;
        if let Some(mut ring) = self.ring() {
            ring.keep_all();
        }
        let moved = self.move_pieces(to, rename);
        if moved.is_err() {
            // a move that failed before the writer switched leaves the project in memory: it drops again
            if let Some(mut ring) = self.ring().filter(|r| r.tapes.file().is_none()) {
                ring.set_bound(before)?;
                drop(ring);
                self.write_evicted()?;
            }
        }
        moved
    }

    /// [ProjectInner::spill] whatever the project's bound: its ring is to keep every piece from now on.
    pub(crate) fn move_pieces(&self, to: &Path, rename: Rename) -> Result<(), StoreError> {
        let _moving = self.moving();
        let tapes = self
            .ring()
            .map(|r| r.tapes.clone())
            .ok_or(StoreError::Refused(Refused::Layout { what: "a spill" }))?;
        if let Some(old) = tapes.file() {
            // the name is held empty, so a rename over it takes no file of another's
            File::create_new(to).map_err(io("making the file a project spills to", to))?;
            if old.rename(to, rename).is_ok() {
                return sync_parent(to);
            }
            // another file system (the rename's EXDEV), or a system that won't rename a file open elsewhere: a copy
            std::fs::remove_file(to).map_err(io("removing the name held for a spill", to))?;
        }
        let file = SpillFile::create(to, self.options.marks).map_err(write_err("making the file a project spills to"))?;
        let mut switched = false;
        let first = copy_sealed(&tapes, &file).and_then(|()| {
            self.cut(|mux| {
                mux.flush().map_err(StoreError::Mux)?;
                copy_sealed(&tapes, &file)?;
                // the pieces from here on are those of a file
                mux.set_cut_policy(self.options.cut).map_err(StoreError::Mux)?;
                tapes.spill_to(Arc::clone(&file));
                switched = true;
                Ok(())
            })
        });
        if let Err(e) = first {
            if !switched {
                // the file is this spill's own and holds only copies
                drop(file);
                std::fs::remove_file(to).ok();
            }
            return Err(e);
        }
        // the cut's new piece began once every piece before it was copied ([MemTapes::catch_up])
        file.sync().map_err(write_err("syncing the file a project spilled to"))?;
        tapes.moved();
        for seq in file.seqs() {
            tapes.memory.remove(&seq).map_err(super::memory::mem_err("letting go of a spilled piece"))?;
        }
        self.ring().map_or(Ok(()), |mut r| r.recount())
    }
}

/// The one file a project lies in ([ProjectInner::whole_file]).
pub(super) struct WholeFile<'a> {
    pub path: PathBuf,
    /// Of a memory project the file it spilled to
    pub spilled: Option<Arc<SpillFile>>,
    /// No spill moves it meanwhile
    _moving: Option<MutexGuard<'a, ()>>,
}

impl ProjectInner {
    /// The guard of who moves the pieces of a memory project; None for one of a file.
    fn moving(&self) -> Option<MutexGuard<'_, ()>> {
        match &self.home {
            Home::File(_) | Home::Pieces(_) => None,
            Home::Memory { moving, .. } => Some(moving.held("a move of the pieces that panicked leaves them in no state to trust")),
        }
    }

    /// The one file the project lies in, for `what`: its own, or the one a memory project spilled to. Refused for a memory
    /// project with a piece in memory (not spilled, or by a spill that failed half way), and for one in piece files.
    pub(super) fn whole_file(&self, what: &'static str) -> Result<WholeFile<'_>, StoreError> {
        if let Home::File(path) = &self.home {
            return Ok(WholeFile { path: path.clone(), spilled: None, _moving: None });
        }
        let moving = self.moving();
        let file = self.ring().map_or(Ok(None), |r| r.tapes.whole_file())?;
        let file = file.ok_or(StoreError::Refused(Refused::InMemory { what }))?;
        Ok(WholeFile { path: file.path(), spilled: Some(file), _moving: moving })
    }
}

/// Copy to `file` the closed pieces no writer writes any more that are not there yet: those older than the newest
/// but one, whose cut ended before the newest began; from memory, or from the file spilled to before.
fn copy_sealed(tapes: &MemTapes, file: &SpillFile) -> Result<(), StoreError> {
    // before the switch the file spilled to last, if any, is the one copied from
    let source = tapes.file();
    let memory = tapes.memory.keys().map_err(super::memory::mem_err("listing the pieces"))?;
    let newest = memory.last().copied().into_iter().chain(source.as_ref().and_then(|f| f.last())).max();
    let Some(below) = newest.map(|n| n.saturating_sub(1)) else {
        return Ok(());
    };
    let from = match file.last() {
        Some(last) => last + 1,
        None => tapes.first()?.unwrap_or(0),
    };
    for seq in from..below {
        if let Some(piece) = tapes.memory.get(&seq).map_err(super::memory::mem_err("listing the pieces"))? {
            if !piece.is_closed() {
                break;
            }
            file.append(seq, &piece)?;
        } else if let Some(piece) = source.as_ref().and_then(|f| SpillSink::closed(f, seq)) {
            file.append(seq, &piece)?;
        } else {
            break;
        }
    }
    Ok(())
}

/// Sync the folder holding `path`, so a name made or renamed there survives a crash.
fn sync_parent(path: &Path) -> Result<(), StoreError> {
    match path.parent().filter(|p| !p.as_os_str().is_empty()) {
        Some(dir) => super::compact::sync_folder(dir),
        None => Ok(()),
    }
}
