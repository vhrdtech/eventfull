//! A memory project kept whole moves to a folder of piece files while it is written (CORE-180).
//!
//! A memory project's pieces are, byte for byte, the piece files of a project kept in a folder
//! ([ProjectLayout::Pieces](crate::ProjectLayout::Pieces)): a tape each, numbered from 0. A spill copies each closed
//! piece into a file of the folder while the writer goes on, switches the writer to make its next pieces there at a
//! cut, copies the pieces that cut closed, then lets go of the copies in memory. A piece keeps its seq and its bytes,
//! so every place a reader holds stays true.
//!
//! A spill of a project spilled before switches the writer to the new folder at a cut first, then moves the piece
//! files of the old one there: each by a rename where both are on one file system (a save next to the session
//! spilled), else by a copy. A rename keeps a file a reader holds open readable, and a reader that looks a moved
//! piece up by its old name finds it in the new folder ([MemTapes::find](crate::sink::MemTapes::find)). The old
//! folder is the caller's to remove once the spill returns.
//!
//! A project that drops its oldest pieces moves the pieces it still holds and keeps every piece from then on: it
//! lies on disk. What it dropped before stays dropped, an [Evicted](eventfull_core::Call::Evicted) entry each, read as
//! evicted holes; a cut carries every live slot into the next piece, so the folder opens without its first pieces.

use std::collections::BTreeSet;
use std::fs::File;
use std::io::Write as _;
use std::path::{Path, PathBuf};

use ww_tape::ByteSource;

use super::compact::sync_folder;
use super::{Home, ProjectInner};
use crate::error::{Refused, StoreError, io};
use crate::live::FolderPieces;
use crate::sink::{Found, MemTapes};

/// Bytes a spill copies from a piece in memory at a time.
const COPY_BYTES_MAX: usize = 1 << 20;

/// The pieces copied so far, by seq.
type Copied = BTreeSet<u64>;

impl ProjectInner {
    /// Move the project's pieces into folder `dir`, which must not exist, and write its next pieces there; see the
    /// [module docs](self). A failure before the writer switched removes the folder and leaves the project as it was;
    /// one after it is the writer's.
    pub(crate) fn spill(&self, dir: &Path) -> Result<(), StoreError> {
        let Home::Memory { .. } = &self.home else {
            return Err(StoreError::Refused(Refused::Layout { what: "a spill" }));
        };
        let before = self.ring().map(|r| r.bound()).ok_or(StoreError::Refused(Refused::Layout { what: "a spill" }))?;
        if before.keeps() {
            return self.move_pieces(dir);
        }
        // what it dropped is written before it keeps every piece, so no drop goes unrecorded
        self.write_evicted()?;
        if let Some(mut ring) = self.ring() {
            ring.keep_all();
        }
        let moved = self.move_pieces(dir);
        if moved.is_err() {
            // a move that failed before the writer switched leaves the project in memory: it drops again
            if let Some(mut ring) = self.ring().filter(|r| r.tapes.folder().is_none()) {
                ring.set_bound(before)?;
                drop(ring);
                self.write_evicted()?;
            }
        }
        moved
    }

    /// [ProjectInner::spill] whatever the project's bound: its ring is to keep every piece from now on.
    pub(crate) fn move_pieces(&self, dir: &Path) -> Result<(), StoreError> {
        let tapes = self
            .ring()
            .map(|r| r.tapes.clone())
            .ok_or(StoreError::Refused(Refused::Layout { what: "a spill" }))?;
        std::fs::create_dir(dir).map_err(io("making the folder a project spills to", dir))?;
        let from = From { tapes: &tapes, folder: tapes.folder() };
        let mut copied = Copied::new();
        let mut switched = false;
        let first = copy_sealed(&from, dir, &mut copied).and_then(|()| {
            self.cut(|mux| {
                mux.flush().map_err(StoreError::Mux)?;
                copy_sealed(&from, dir, &mut copied)?;
                tapes.spill_to(FolderPieces::new(dir.to_path_buf()));
                switched = true;
                Ok(())
            })
        });
        if let Err(e) = first {
            if !switched {
                // the folder is this spill's own and holds only copies: one a removal leaves is not the project's
                std::fs::remove_dir_all(dir).ok();
            }
            return Err(e);
        }
        // every piece made before the switch is closed now: the cut closed the last
        copy_from(&from, dir, &mut copied, None)?;
        sync_folder(dir)?;
        if let Some(folder) = &from.folder {
            // the renames took the moved pieces' names out of it
            sync_folder(folder.dir())?;
        }
        // the files copied from the folder spilled to before are not in memory: their removal finds nothing
        for seq in &copied {
            tapes.memory.remove(seq).map_err(super::memory::mem_err("letting go of a spilled piece"))?;
        }
        self.ring().map_or(Ok(()), |mut r| r.recount())
    }
}

/// Where a spill copies pieces from: the project's pieces in memory, and the folder it spilled to before.
struct From<'a> {
    tapes: &'a MemTapes,
    folder: Option<FolderPieces>,
}

/// Copy into `dir` the pieces of `from` in memory not in `copied` that no writer writes any more: closed, and older
/// than the newest but one, whose cut ended before the newest began.
fn copy_sealed(from: &From<'_>, dir: &Path, copied: &mut Copied) -> Result<(), StoreError> {
    let newest = old_pieces(from)?.last().map(|(seq, _)| *seq);
    copy_from(from, dir, copied, Some(newest.map_or(0, |n| n.saturating_sub(1))))
}

/// Copy into `dir` the pieces of `from` not in `copied`, those of seqs below `below` alone when given, and then
/// only those in memory and closed. Piece files move once `below` is not given, after the writer switched: a failure
/// before it removes `dir`, which then holds copies alone.
fn copy_from(from: &From<'_>, dir: &Path, copied: &mut Copied, below: Option<u64>) -> Result<(), StoreError> {
    for (seq, piece) in old_pieces(from)? {
        if copied.contains(&seq) || below.is_some_and(|b| seq >= b) {
            continue;
        }
        match piece {
            Found::Memory(m) if m.is_closed() || below.is_none() => {
                copy_memory(&m, &dir.join(ww_tape_fs::piece_name(seq)))?;
            }
            Found::File(path) if below.is_none() => move_file(&path, dir, rename)?,
            Found::Memory(_) | Found::File(_) => continue,
        }
        copied.insert(seq);
    }
    Ok(())
}

/// The pieces of `from`, by seq: in memory, or files of the folder it spilled to before.
fn old_pieces(from: &From<'_>) -> Result<Vec<(u64, Found)>, StoreError> {
    let mut pieces = Vec::new();
    let memory = &from.tapes.memory;
    for seq in memory.keys().map_err(super::memory::mem_err("listing the pieces"))? {
        if let Some(piece) = memory.get(&seq).map_err(super::memory::mem_err("listing the pieces"))? {
            pieces.push((seq, Found::Memory(piece)));
        }
    }
    if let Some(folder) = &from.folder {
        let files = ww_tape_fs::chain::piece_files(folder.dir()).map_err(crate::error::fs_err)?;
        pieces.extend(files.into_iter().map(|f| (f.seq, Found::File(f.path))));
    }
    pieces.sort_by_key(|(seq, _)| *seq);
    Ok(pieces)
}

/// Write the bytes of `piece` as the file `to`, whole or not at all.
fn copy_memory(piece: &ww_tape::sink::MemPiece, to: &Path) -> Result<(), StoreError> {
    let read = |e| StoreError::Read(Box::new(e));
    let part = part_of(to);
    let mut file = File::create(&part).map_err(io("making a spilled piece's file", &part))?;
    let (mut at, end) = (piece.start().map_err(read)?, piece.size().map_err(read)?);
    assert_eq!(at, 0, "a memory project's pieces keep their front: a spilled piece is whole");
    let mut buf = vec![0; COPY_BYTES_MAX];
    while at < end {
        let len = usize::try_from(end - at).unwrap_or(usize::MAX).min(COPY_BYTES_MAX);
        let chunk = buf.get_mut(..len).expect("a chunk is at most the buffer");
        piece.read_at(at, chunk).map_err(read)?;
        file.write_all(chunk).map_err(io("writing a spilled piece", &part))?;
        at += len as u64;
    }
    settle(&file, &part, to)
}

/// Rename `from` to `to`.
type Rename = fn(&Path, &Path) -> std::io::Result<()>;

/// The rename of the file system: [std::fs::rename].
fn rename(from: &Path, to: &Path) -> std::io::Result<()> {
    std::fs::rename(from, to)
}

/// Move the piece file `from` into folder `dir` under its name, whole or not at all: by `rename` where it can (the
/// same file system), else by a copy, which leaves `from` where it is.
fn move_file(from: &Path, dir: &Path, rename: Rename) -> Result<(), StoreError> {
    let name = from
        .file_name()
        .ok_or_else(|| io("naming a spilled piece", from)(std::io::ErrorKind::InvalidInput.into()))?;
    let to = dir.join(name);
    // the writer that closed the piece may not have synced it: synced, a rename leaves no part of it unwritten
    File::open(from).and_then(|f| f.sync_all()).map_err(io("syncing a spilled piece", from))?;
    if rename(from, &to).is_ok() {
        return Ok(());
    }
    // another file system (the rename's EXDEV), or a system that won't rename a file open elsewhere: a copy, cloned
    // where the file system can (std::fs::copy: copy_file_range on Linux, clonefile on macOS)
    copy_file(from, &to)
}

/// Copy the piece file `from` to `to`, whole or not at all.
fn copy_file(from: &Path, to: &Path) -> Result<(), StoreError> {
    let part = part_of(to);
    std::fs::copy(from, &part).map_err(io("copying a spilled piece", from))?;
    let file = File::open(&part).map_err(io("opening a spilled piece", &part))?;
    settle(&file, &part, to)
}

/// Sync `file`, written at `part`, and rename it to `to`.
fn settle(file: &File, part: &Path, to: &Path) -> Result<(), StoreError> {
    file.sync_all().map_err(io("syncing a spilled piece", part))?;
    std::fs::rename(part, to).map_err(io("naming a spilled piece", to))
}

/// The name a piece file is written under before it is whole: no piece file's name.
fn part_of(to: &Path) -> PathBuf {
    let mut name = to.as_os_str().to_owned();
    name.push(".part");
    PathBuf::from(name)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A rename refused as one across file systems is.
    fn cross_device(_: &Path, _: &Path) -> std::io::Result<()> {
        Err(std::io::ErrorKind::CrossesDevices.into())
    }

    /// A piece file moves by its rename, and where the rename is refused (another file system) it is copied whole,
    /// left where it was, no part file left behind.
    #[test]
    fn a_piece_file_moves_by_a_rename_else_is_copied() {
        let root = tempfile::tempdir().expect("scratch");
        let [old, copied, moved] = ["old", "copied", "moved"].map(|d| root.path().join(d));
        for dir in [&old, &copied, &moved] {
            std::fs::create_dir(dir).expect("folder");
        }
        let name = ww_tape_fs::piece_name(3);
        let bytes: Vec<u8> = (0..=255).cycle().take(3 * COPY_BYTES_MAX / 2).collect();
        std::fs::write(old.join(&name), &bytes).expect("a piece");

        move_file(&old.join(&name), &copied, cross_device).expect("copied");
        assert_eq!(std::fs::read(copied.join(&name)).expect("the copy"), bytes);
        assert_eq!(std::fs::read(old.join(&name)).expect("left"), bytes, "a copy leaves the piece where it was");
        let listed: Vec<_> = std::fs::read_dir(&copied).expect("listed").map(|e| e.expect("entry").file_name()).collect();
        assert_eq!(listed, [std::ffi::OsString::from(&name)], "no part file left");

        move_file(&old.join(&name), &moved, rename).expect("moved");
        assert_eq!(std::fs::read(moved.join(&name)).expect("moved"), bytes);
        assert!(!old.join(&name).exists(), "a rename leaves nothing behind");
    }
}
