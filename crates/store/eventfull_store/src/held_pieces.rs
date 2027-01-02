//! The pieces of a track's folder that are in memory (CORE-277): its keep rule's window, while only what is kept goes to the disk.
//!
//! A track's folder holds a file per piece. With [KeepOnDisk::KeptWhileRecording](eventfull_core::KeepOnDisk::KeptWhileRecording) in
//! force its writer makes the pieces here instead, and those that a kept stretch names move to the folder, one by one
//! ([HeldPieces::write]). A move ends with the file under its name and the folder synced, and only then lets go of the bytes here. So
//! who looks here first and in the folder then finds a piece at every moment, and never misses one.
//!
//! A file being written has a name that no reader takes for a piece ([part_path]): a stop leaves no piece cut short.

use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, OnceLock};

use ww_tape::ByteSource;
use ww_tape::sink::{MemError, MemPiece, MemPieces, MemSink};
use ww_tape_fs::FsError;

use crate::error::{StoreError, fs_err, io};
use crate::project::compact::sync_folder;
use crate::sink::{Doing, noted_file};
use crate::syncs::SyncLane;

/// Bytes of a piece appended to its file at once.
const WRITE_BYTES: u64 = 1 << 20;

/// What a file being written has behind the name of its piece.
const PART: &str = ".part";

/// The pieces of one track's folder that are in memory, shared by its writer, its readers in the process and who moves them.
#[derive(Debug, Clone, Default)]
pub(crate) struct HeldPieces(Arc<Inner>);

#[derive(Debug, Default)]
struct Inner {
    memory: MemPieces,
    /// The next pieces are made here
    takes_new: AtomicBool,
    /// Bytes moved to files so far
    written: AtomicU64,
    /// One past the piece that is no longer counted here, though a writer that went on holding it keeps it; 0 for none
    aside: AtomicU64,
    /// No chunk comes any more ([HeldPieces::end])
    has_ended: AtomicBool,
    /// One past the newest piece that was made a file, or moved to one; 0 for none
    newest_file: AtomicU64,
    /// Where the syncs of the folder's files go; none where who writes does them
    syncs: OnceLock<SyncLane>,
}

impl HeldPieces {
    /// Whether the next pieces are made here, from now on.
    pub(crate) fn take_new(&self, takes: bool) {
        self.0.takes_new.store(takes, Ordering::Release);
    }

    pub(crate) fn takes_new(&self) -> bool {
        self.0.takes_new.load(Ordering::Acquire)
    }

    /// The files of the folder are synced through `lane` from now on.
    pub(crate) fn sync_through(&self, lane: SyncLane) {
        // a chain has one writer, which says it once
        _ = self.0.syncs.set(lane);
    }

    pub(crate) fn syncs(&self) -> Option<&SyncLane> {
        self.0.syncs.get()
    }

    /// Wait until the files of the folder are synced as far as their writer asked for it.
    pub(crate) fn wait_synced(&self) -> Result<(), FsError> {
        self.syncs().map_or(Ok(()), SyncLane::wait)
    }

    /// Piece `seq`, written still or closed; None where it is not here.
    pub(crate) fn get(&self, seq: u64) -> Result<Option<MemPiece>, StoreError> {
        self.0.memory.get(&seq).map_err(mem_err)
    }

    /// The numbers of the pieces here, in order.
    pub(crate) fn seqs(&self) -> Result<Vec<u64>, StoreError> {
        self.0.memory.keys().map_err(mem_err)
    }

    /// The numbers of the pieces that are here only, in order: one whose file was written while its writer held it is left out.
    pub(crate) fn only_here(&self) -> Result<Vec<u64>, StoreError> {
        let mut seqs = self.seqs()?;
        seqs.retain(|seq| !self.is_aside(*seq));
        Ok(seqs)
    }

    /// Bytes of the pieces that are here only.
    pub(crate) fn bytes(&self) -> Result<u64, StoreError> {
        self.bytes_of(&self.only_here()?)
    }

    /// Bytes of those of the pieces `seqs` that are here.
    pub(crate) fn bytes_of(&self, seqs: &[u64]) -> Result<u64, StoreError> {
        let mut bytes = 0;
        for seq in seqs {
            if let Some(piece) = self.get(*seq)? {
                bytes += ByteSource::size(&piece).map_err(mem_err)?;
            }
        }
        Ok(bytes)
    }

    /// No writer writes a chunk any more: a piece left without an end is written as it is from here on ([Self::write]), and reads as
    /// one that a stop cut short.
    pub(crate) fn end(&self) {
        self.0.has_ended.store(true, Ordering::Release);
    }

    /// Piece `seq` is a file of the folder.
    pub(crate) fn is_file(&self, seq: u64) {
        self.0.newest_file.fetch_max(seq + 1, Ordering::AcqRel);
    }

    /// The newest piece that was made a file, or moved to one. It is there still while pieces are here: its writer deletes it only
    /// once it writes a newer one.
    pub(crate) fn newest_file(&self) -> Option<u64> {
        self.0.newest_file.load(Ordering::Acquire).checked_sub(1)
    }

    fn is_aside(&self, seq: u64) -> bool {
        self.0.aside.load(Ordering::Acquire) == seq + 1
    }

    fn set_aside(&self, seq: u64) {
        self.0.aside.store(seq + 1, Ordering::Release);
    }

    /// Bytes moved to files so far.
    pub(crate) fn written(&self) -> u64 {
        self.0.written.load(Ordering::Acquire)
    }

    pub(crate) fn create(&self, seq: u64) -> Result<MemSink, MemError> {
        // a chain taken up again
        self.0.has_ended.store(false, Ordering::Release);
        self.0.memory.create(&seq)
    }

    pub(crate) fn closed(&self, seq: u64) -> Result<Option<MemPiece>, MemError> {
        self.0.memory.closed(&seq)
    }

    /// The first piece here from `from` on.
    pub(crate) fn first_from(&self, from: u64) -> Result<Option<u64>, MemError> {
        Ok(self.0.memory.keys()?.into_iter().find(|seq| *seq >= from))
    }

    /// Let go of piece `seq`; whether it was here. A reader that has it reads on. One that a writer holds still goes with that
    /// writer, and is not counted from now on.
    pub(crate) fn remove(&self, seq: u64) -> Result<bool, StoreError> {
        if self.get(seq)?.is_some_and(|piece| !piece.is_closed()) {
            self.set_aside(seq);
            return Ok(true);
        }
        self.0.memory.remove(&seq).map_err(mem_err)
    }

    /// Move the closed piece `seq` into a file of its name in folder `dir`, or one left without an end once no chunk comes
    /// ([Self::end]). False, and nothing done, where it is not here.
    ///
    /// # Errors
    ///
    /// The disk refused: the piece stays here, and its file is taken away as far as the disk lets it be.
    pub(crate) fn write(&self, dir: &Path, seq: u64) -> Result<bool, StoreError> {
        let left = || {
            let is_left = self.0.has_ended.load(Ordering::Acquire) && !self.is_aside(seq);
            if is_left { self.get(seq) } else { Ok(None) }
        };
        let Some(piece) = self.closed(seq).map_err(mem_err)?.map_or_else(left, |piece| Ok(Some(piece)))? else {
            return Ok(false);
        };
        let bytes = put_file(&piece, dir, seq)?;
        self.is_file(seq);
        self.remove(seq)?;
        self.0.written.fetch_add(bytes, Ordering::AcqRel);
        Ok(true)
    }
}

/// Put the bytes of `piece` into the file of piece `seq` in folder `dir`, synced with its name; how many. Of one that the disk refuses
/// no part stays, as far as the disk lets it be.
fn put_file(piece: &MemPiece, dir: &Path, seq: u64) -> Result<u64, StoreError> {
    let path = dir.join(ww_tape_fs::piece_name(seq));
    let part = part_path(&path);
    let bytes = write_part(piece, &part).and_then(|bytes| {
        noted_file(&part, Doing::Rename(&path)).map_err(fs_err)?;
        std::fs::rename(&part, &path).map_err(io("naming a piece's file", &path))?;
        Ok(bytes)
    });
    let bytes = match bytes {
        Ok(bytes) => bytes,
        Err(e) => {
            // a disk that is full has the room again; the error told is the first one
            _ = remove_part(&part);
            return Err(e);
        }
    };
    noted_file(dir, Doing::SyncFolder).map_err(fs_err)?;
    sync_folder(dir)?;
    Ok(bytes)
}

/// The name that the file at `path` has until all of it is on the disk.
fn part_path(path: &Path) -> PathBuf {
    let mut name = path.as_os_str().to_owned();
    name.push(PART);
    PathBuf::from(name)
}

/// Write the bytes of `piece` to a new file at `part`, and sync it; how many.
fn write_part(piece: &MemPiece, part: &Path) -> Result<u64, StoreError> {
    noted_file(part, Doing::Create).map_err(fs_err)?;
    let mut file = std::fs::File::create(part).map_err(io("making a piece's file", part))?;
    let size = ByteSource::size(piece).map_err(mem_err)?;
    let mut buf = Vec::new();
    let mut at = 0;
    while at < size {
        let len = (size - at).min(WRITE_BYTES);
        buf.resize(usize::try_from(len).expect("a MiB at most"), 0);
        piece.read_at(at, &mut buf).map_err(mem_err)?;
        noted_file(part, Doing::Append(&buf)).map_err(fs_err)?;
        file.write_all(&buf).map_err(io("writing a piece's file", part))?;
        at += len;
    }
    noted_file(part, Doing::Sync).map_err(fs_err)?;
    file.sync_all().map_err(io("syncing a piece's file", part))?;
    Ok(size)
}

fn remove_part(part: &Path) -> Result<(), StoreError> {
    if part.exists() {
        noted_file(part, Doing::Remove).map_err(fs_err)?;
        std::fs::remove_file(part).map_err(io("removing a piece's file that was not finished", part))?;
    }
    Ok(())
}

/// The files in folder `dir` of pieces whose move a stop cut short.
pub(crate) fn parts(dir: &Path) -> Result<Vec<PathBuf>, StoreError> {
    let entries = match std::fs::read_dir(dir) {
        Ok(entries) => entries,
        // a track that has no folder yet, or no more
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(e) => return Err(io("listing a track's folder", dir)(e)),
    };
    let mut found = Vec::new();
    for entry in entries {
        let path = entry.map_err(io("listing a track's folder", dir))?.path();
        let name = path.file_name().and_then(std::ffi::OsStr::to_str);
        let of_piece = name.and_then(|n| n.strip_suffix(PART)).and_then(ww_tape_fs::chain::parse_piece_name);
        if of_piece.is_some_and(|(seq, _)| path == part_path(&dir.join(ww_tape_fs::piece_name(seq)))) {
            found.push(path);
        }
    }
    found.sort();
    Ok(found)
}

/// Take away what moves that a stop cut short left in folder `dir`; no writer of it is at work.
pub(crate) fn remove_parts(dir: &Path) -> Result<(), StoreError> {
    parts(dir)?.iter().try_for_each(|part| remove_part(part))
}

/// A [StoreError] of a piece in memory.
fn mem_err(e: MemError) -> StoreError {
    StoreError::read(e)
}
