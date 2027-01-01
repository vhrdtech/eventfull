//! A memory project kept whole moves to one file while it is written (CORE-180).
//!
//! A memory project's pieces are, byte for byte, the pieces of a project file
//! ([ProjectLayout::File](crate::ProjectLayout::File)) laid back to back. A spill copies them to a new file while the writer goes
//! on ([Copying]). It then cuts, so that what came before lies in ended pieces, and copies the rest, the begun piece too. Between
//! two writes the last bytes are copied and synced, and the writer's place moves into the file ([SpillFile],
//! [PiecePlace](crate::piece_place::PiecePlace)); then the copies in memory are let go. A piece keeps its seq and its bytes, so
//! every place a reader holds stays true, and the file opens as a project file once the store closes.
//!
//! Only the spill writes to the file until it holds everything, synced. So a disk without room fails the spill alone: the file is
//! removed, and the writer never knew of it (CORE-271).
//!
//! From the move on the writer cuts as that of a project file does ([ProjectOptions::cut](crate::ProjectOptions::cut)); until
//! then its pieces are small ([ProjectOptions::memory_cut_bytes](crate::ProjectOptions::memory_cut_bytes), CORE-198). It writes
//! each definition twice from then on, as there. Those of the piece begun in memory get their second copy with the writer's next
//! block, not with the move: a spill writes nothing of its own to the new file once the writer is in it.
//!
//! A spill of a project spilled before renames the file where both names are on one file system: its writer and its
//! readers go on with the file they hold open. Elsewhere it copies the pieces into a new file and moves the writer there as a
//! first spill does, but makes no cut: that would write to the old file, whose disk may be the full one. The old file is the
//! caller's to remove once the spill returns.
//!
//! A track in a chain of its own ([super::own_chains]) follows once the writer is in the file: its chunks are sent there through
//! the writer ([super::own_copy]). The disk's room for them is tried before the move, with their bytes written past the file's
//! end and taken back.
//!
//! A project that drops its oldest pieces moves the pieces it still holds and keeps every piece from then on: it
//! lies on disk. What it dropped before stays dropped, an [Evicted](eventfull_core::Call::Evicted) entry each, read as
//! evicted holes; a cut carries every live slot into the next piece, so the file opens without its first pieces.

use std::fs::File;
use std::path::{Path, PathBuf};
use std::sync::{Arc, MutexGuard};

use ww_tape::ByteSource;

use super::{Home, ProjectInner};
use crate::error::{Refused, StoreError, io};
use crate::piece_place::Place;
use crate::sink::{Found, MemTapes};
use crate::spill_file::{COPY_BYTES_MAX, SpillFile, SpillSink, write_err};

/// Most rounds of copying what was written meanwhile before the writer waits for the last one.
const COPY_ROUNDS_MAX: usize = 8;

/// Rename `from` to `to`.
pub(crate) type Rename = fn(&Path, &Path) -> std::io::Result<()>;

/// The rename of the file system: [std::fs::rename].
pub(crate) fn rename(from: &Path, to: &Path) -> std::io::Result<()> {
    std::fs::rename(from, to)
}

impl ProjectInner {
    /// Move the project's pieces into the new file `to` and write its next pieces there; see the
    /// [module docs](self). A file spilled to before moves by `rename` where it can. A failure removes `to`, and
    /// the project goes on where it was.
    pub(crate) fn spill(&self, to: &Path, rename: Rename) -> Result<(), StoreError> {
        let Home::Memory { .. } = &self.home else {
            return Err(StoreError::Refused(Refused::Layout { what: "a spill" }));
        };
        let before = self.ring().map(|r| r.bound()).ok_or(StoreError::Refused(Refused::Layout { what: "a spill" }))?;
        // a file lets go of nothing: no rule and no bound takes a piece from here on
        let pause = |paused: bool| {
            if let Some(mut ring) = self.ring() {
                if paused { ring.own_mut().pause() } else { ring.own_mut().resume() }
            }
        };
        let was_in_file = self.ring().is_some_and(|r| r.tapes.file().is_some());
        if !was_in_file {
            pause(true);
        }
        let moved = self.spill_paused(to, (before, rename));
        if moved.is_err() && !was_in_file && self.ring().is_some_and(|r| r.tapes.file().is_none()) {
            pause(false);
        }
        moved
    }

    /// [Self::spill] of a project bounded by `before`, the chains of single tracks letting go of nothing.
    fn spill_paused(&self, to: &Path, (before, rename): (super::MemoryBound, Rename)) -> Result<(), StoreError> {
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
            // a move that failed leaves the project in memory: it drops again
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
        if let Err(e) = self.move_into(&tapes, &file) {
            if !tapes.file().is_some_and(|now| Arc::ptr_eq(&now, &file)) {
                // the file is this spill's own and holds only copies
                drop(file);
                std::fs::remove_file(to).ok();
            }
            return Err(e);
        }
        Ok(())
    }

    /// Copy every piece of `tapes` into the new file `file` and move the writer there. An error before the move leaves the
    /// writer where it was; after it, only a writer that stopped gives one.
    fn move_into(&self, tapes: &MemTapes, file: &Arc<SpillFile>) -> Result<(), StoreError> {
        let mut copying = Copying { tapes, file, piece: None };
        // the most of it with nothing held: a disk without room is mostly found here, before the cut
        copying.rounds()?;
        let mux = self.mux()?;
        mux.flush().map_err(StoreError::Mux)?;
        let cuts = tapes.file().is_none();
        if cuts {
            // in memory, so no disk refuses it; undo ends only once the pieces have moved
            self.cut_locked(&mux, &mut self.lock(), |_| Ok(()))?;
        }
        copying.rounds()?;
        file.sync().map_err(write_err("syncing the file a project spills to"))?;
        // what was written during the sync, so that the writer waits for little
        copying.rounds()?;
        // the tracks in chains of their own follow through the writer: a disk without room for them is to say so now
        let own = self.ring().map_or(Ok(Vec::new()), |r| r.own().pieces())?;
        file.check_room(&own)?;
        copying.finish()?;
        for seq in file.seqs() {
            tapes.memory.remove(&seq).map_err(super::memory::mem_err("letting go of a spilled piece"))?;
        }
        self.ring().map_or(Ok(()), |mut r| r.recount())?;
        if cuts {
            self.end_history_at_cut(&mut self.lock());
        }
        // the pieces from here on are those of a file, the one begun in memory too: the writer's next block brings the second
        // copy of each definition it holds once
        let of_file = super::spilled_chain_options(&self.options);
        mux.set_near_policy(of_file.writer.near).map_err(StoreError::Mux)?;
        mux.set_cut_policy(of_file.cut).map_err(StoreError::Mux)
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
    pub(super) fn moving(&self) -> Option<MutexGuard<'_, ()>> {
        match &self.home {
            Home::File(_) | Home::Pieces(_) => None,
            Home::Memory { moving, .. } => Some(moving.held("a move of the pieces that panicked leaves them in no state to trust")),
        }
    }

    /// Whether a track is in a chain of its own in memory.
    pub(crate) fn has_own_chains(&self) -> bool {
        self.ring().is_some_and(|r| !r.own().keys().is_empty())
    }

    /// The one file the project lies in, for `what`: its own, or the one a memory project spilled to. Refused for a memory
    /// project with a piece in memory, and for one in piece files.
    pub(super) fn whole_file(&self, what: &'static str) -> Result<WholeFile<'_>, StoreError> {
        if let Home::File(path) = &self.home {
            return Ok(WholeFile { path: path.clone(), spilled: None, _moving: None });
        }
        let moving = self.moving();
        // a track in a chain of its own that did not get into the file yet
        if self.has_own_chains() {
            return Err(StoreError::Refused(Refused::InMemory { what }));
        }
        let file = self.ring().map_or(Ok(None), |r| r.tapes.whole_file())?;
        let file = file.ok_or(StoreError::Refused(Refused::InMemory { what }))?;
        Ok(WholeFile { path: file.path(), spilled: Some(file), _moving: moving })
    }
}

/// The pieces of a project copied into a new file, in order, while its writer goes on.
struct Copying<'a> {
    tapes: &'a MemTapes,
    file: &'a Arc<SpillFile>,
    /// The piece copied last; None before the first
    piece: Option<Copied>,
}

/// A piece copied as far as it was written.
#[derive(Debug, Clone, Copy)]
struct Copied {
    seq: u64,
    /// Its first bytes that are in the file
    bytes: u64,
    /// [Written::truncates](crate::piece_place::Written::truncates) before the first of them was copied
    truncates: u64,
}

impl Copying<'_> {
    /// Copy what there is, and what was written meanwhile, until little is left or [COPY_ROUNDS_MAX] rounds are done.
    fn rounds(&mut self) -> Result<(), StoreError> {
        for _ in 0..COPY_ROUNDS_MAX {
            if self.copy(|| self.tapes.written().held().truncates)? <= COPY_BYTES_MAX as u64 {
                break;
            }
        }
        Ok(())
    }

    /// Copy the rest and move the writer into the file, between two of its writes. The file is synced before the writer has
    /// anything to do with it, for a disk may say only then that it has no room.
    fn finish(mut self) -> Result<(), StoreError> {
        let mut written = self.tapes.written().held();
        let truncates = written.truncates;
        self.copy(|| truncates)?;
        self.file.sync().map_err(write_err("syncing the file a project spills to"))?;
        let Some((seq, place)) = written.piece.as_mut() else {
            // its writer is gone
            return Err(StoreError::Refused(Refused::ProjectClosed));
        };
        let last = SpillSink::last(self.file, *seq).expect("the piece written is the last one copied");
        if let Place::Memory(sink) = place {
            // so that it may go out of memory
            ww_tape::sink::TapeSink::close(sink).map_err(super::memory::mem_err("ending a spilled piece in memory"))?;
        }
        self.tapes.spill_to(Arc::clone(self.file));
        let seq = *seq;
        *place = Place::Spilled(last);
        // at once, for a reader looks in memory first, and it grows in the file from now on
        self.tapes.memory.remove(&seq).map_err(super::memory::mem_err("letting go of a spilled piece"))?;
        Ok(())
    }

    /// Copy every piece from where the last call ended to where it ends now; how many bytes that were. `truncates` says how
    /// often a piece was cut shorter so far.
    fn copy(&mut self, truncates: impl Fn() -> u64) -> Result<u64, StoreError> {
        let mut bytes = 0;
        loop {
            // in this order: a piece that is not the newest any more has all its bytes, and one cut shorter was counted
            let Some(newest) = self.tapes.last()? else { return Ok(bytes) };
            let truncates = truncates();
            let from = match self.piece {
                Some(p) if p.truncates == truncates => p,
                // bytes copied of it may be others now
                Some(p) => {
                    self.file.restart_last().map_err(write_err("copying a piece to a spill file again"))?;
                    Copied { bytes: 0, truncates, ..p }
                }
                None => self.begin(self.tapes.first()?.unwrap_or(newest), truncates)?,
            };
            // one cut shorter just now ends before what was copied: it is copied anew in the next round
            let end = self.copy_piece(from.seq, from.bytes)?.max(from.bytes);
            bytes += end - from.bytes;
            self.piece = Some(Copied { bytes: end, ..from });
            if from.seq >= newest {
                return Ok(bytes);
            }
            self.piece = Some(self.begin(from.seq + 1, truncates)?);
        }
    }

    /// Begin piece `seq` in the file, no byte of it copied yet.
    fn begin(&self, seq: u64, truncates: u64) -> Result<Copied, StoreError> {
        self.file.begin_piece(seq).map_err(write_err("copying a piece to a spill file"))?;
        Ok(Copied { seq, bytes: 0, truncates })
    }

    /// Copy piece `seq` from byte `from` on; where it ends now.
    fn copy_piece(&self, seq: u64, from: u64) -> Result<u64, StoreError> {
        match self.tapes.find(seq)? {
            Some(Found::Memory(piece)) => {
                let end = piece.size().map_err(StoreError::read)?;
                self.file.copy(&piece, from..end)?;
                Ok(end)
            }
            Some(Found::Spilled(old)) => {
                let piece = SpillSink::closed(&old, seq).expect("a piece found in a spill file stays there");
                let end = ByteSource::size(&piece).map_err(StoreError::read)?;
                self.file.copy(&piece, from..end)?;
                Ok(end)
            }
            // dropped to keep a bound over several projects
            None => Err(StoreError::NoLongerHeld { piece: seq }),
        }
    }
}

/// Sync the folder holding `path`, so a name made or renamed there survives a crash.
fn sync_parent(path: &Path) -> Result<(), StoreError> {
    match path.parent().filter(|p| !p.as_os_str().is_empty()) {
        Some(dir) => super::compact::sync_folder(dir),
        None => Ok(()),
    }
}
