//! [Store::spill] (CORE-180): a store kept in memory whole moves to one file while it is written.
//!
//! The project's side is [crate::project::spill]: the pieces copied, the writer switched at a cut. Here the store's
//! side: who may spill, and the readers told.

use std::path::{Path, PathBuf};

use eventfull_core::RunId;
use eventfull_time::Tick;

use crate::error::{Refused, StoreError};
use crate::store::Store;

impl Store {
    /// Move the store's pieces into the new file `to`, which must not exist, and write its next pieces there: a store
    /// made by [Store::memory]. Runs go on being written meanwhile; every reader reads on, the pieces moved read from
    /// the file. Once it returns, the memory the moved pieces held is freed, the store is no longer full, and `to`
    /// reads as a project file ([Store::open]) once the store closes: its pieces back to back.
    ///
    /// A store that drops its oldest pieces ([MemoryBound::dropping](crate::MemoryBound::dropping)) moves the pieces
    /// it still holds and keeps every piece from then on; what it dropped before reads as evicted holes, in the store
    /// and in `to`. [MemoryHeld::dropped_bytes](crate::MemoryHeld::dropped_bytes) goes on counting it.
    ///
    /// The pieces written from then on, after a compact and a later spill too, are cut as those of a project file
    /// ([ProjectOptions::cut](crate::ProjectOptions::cut)), no longer at the small size of a store in memory.
    ///
    /// The file is compacted while the store writes it ([Store::compact], [Store::compact_runs]).
    ///
    /// A store spilled before moves the file it spilled to last to `to`: renamed where both are on one file system,
    /// else copied, and then that file is the caller's to remove once this returns.
    ///
    /// # Errors
    ///
    /// [Refused::ReadOnly] in a store open to read; [Refused::Layout] for a store of a file or a folder; an I/O error
    /// making `to` (it exists) or moving a piece. A failure before the writer switched to `to` removes it and
    /// leaves the store as it was, one that dropped dropping again; a later one is the writer's and stops it.
    pub fn spill(&self, to: &Path) -> Result<(), StoreError> {
        self.spill_by(to, crate::project::spill::rename)
    }

    /// [Store::spill] with the file spilled to before moved by `rename` where it can.
    fn spill_by(&self, to: &Path, rename: crate::project::spill::Rename) -> Result<(), StoreError> {
        if self.is_read_only() {
            return Err(StoreError::Refused(Refused::ReadOnly));
        }
        self.inner.project.inner().spill(to, rename)?;
        self.inner.raise();
        Ok(())
    }

    /// The file a memory store spilled to last ([Store::spill]), where it is now; None for a store not spilled, or not
    /// in memory.
    pub fn spilled_to(&self) -> Option<PathBuf> {
        let project = self.inner.project.inner();
        let file = project.ring()?.tapes.file()?;
        Some(file.path())
    }

    /// Where the project lives on disk: its file or folder ([Store::path]), or the file a memory store spilled to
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

    /// Drop what the oldest pieces of a memory store hold of run `run` before `tick`, whatever room its bound leaves: a run
    /// that keeps the last minutes of a stream. Whole pieces go, so a little before `tick` may stay; a piece with an item
    /// of another run, or of this one from `tick` on, stops it. What went is told as what the bound drops
    /// ([Store::evicted]). Nothing goes from a store that keeps every piece, or of a file or a folder.
    pub fn drop_before(&self, run: RunId, tick: Tick) -> Result<(), StoreError> {
        let project = self.inner.project.inner();
        let Some(dropped) = project.ring().map(|mut ring| ring.drop_before(run, tick.0)) else {
            return Ok(());
        };
        dropped?;
        project.write_evicted()
    }

    /// Whether the store drops its oldest pieces at its bound now: until it is spilled. What a path keeps there takes the
    /// room of what is still to come, so an app may refuse to put more at paths.
    pub fn drops_oldest(&self) -> bool {
        self.inner.project.inner().drops_oldest()
    }

    /// What a memory store that drops its oldest pieces keeps for a path instead, and how much more than its bound that
    /// is; None while no path needs a piece it holds, for a store kept whole, or one of a file or a folder.
    /// [MemoryHeld::warned](crate::MemoryHeld::warned) says when to ask: data is refused once it is over the bound
    /// ([RunRefused::KeptByPath](crate::RunRefused::KeptByPath)).
    pub fn memory_kept(&self) -> Result<Option<crate::MemoryKept>, StoreError> {
        self.inner.project.inner().ring().map_or(Ok(None), |ring| ring.kept())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{CloseAs, MemoryBound, RunOptions, StoreOptions};
    use eventfull_time::Tick;

    /// The file spilled to before, moved where its rename fails as across file systems: copied into the new file at a
    /// cut, left whole for its caller to remove, and the new file opens as the project with every item.
    #[test]
    fn a_spill_whose_rename_fails_copies_the_project() {
        let root = tempfile::tempdir().expect("scratch");
        let (first, second) = (root.path().join("first.wwt"), root.path().join("second.wwt"));
        let mut options = StoreOptions::deterministic();
        // the least size: every chunk in memory ends its piece
        options.project.memory_cut_bytes = Some(exact_units::Bytes::new(1));
        let store = Store::memory(options, MemoryBound::keeping(1 << 30, 1 << 29)).expect("memory");
        let (mut w, track) = crate::store::tests::live_writer(&store, RunOptions { chunk_items: 8, ..RunOptions::deterministic() });
        let pieces = |path: &Path| {
            store.project().flush().expect("flush");
            let file = ww_tape_fs::FileSource::open(path).expect("open");
            ww_tape::TapeReader::open(&file).expect("a tape").pieces().len()
        };
        let push = |range: std::ops::Range<i64>| {
            for i in range {
                track.borrow_mut().push(Tick(i), Tick(i), 0, &[7; 64]).expect("push");
            }
        };
        push(0..100);
        store.cut().expect("cut");
        push(100..200);
        store.spill(&first).expect("spill");
        let at_spill = pieces(&first);
        assert!(at_spill > 20, "a piece a chunk in memory: {at_spill}");
        push(200..300);
        assert_eq!(pieces(&first), at_spill, "one piece in the file");
        store.cut().expect("cut");
        let fail = |_: &Path, _: &Path| Err(std::io::ErrorKind::CrossesDevices.into());
        store.spill_by(&second, fail).expect("a copy");
        assert_eq!(store.spilled_to().as_deref(), Some(second.as_path()));
        assert!(first.is_file(), "the old file is the caller's to remove");
        std::fs::remove_file(&first).expect("removed");
        let at_copy = pieces(&second);
        push(300..400);
        assert_eq!(pieces(&second), at_copy, "one piece in the copy too");
        let id = track.borrow().id();
        drop(track);
        let run = w.close(CloseAs::Closed).expect("close").id;
        drop(w);
        store.close().expect("close the store");

        let opened = Store::open(&second, StoreOptions::deterministic()).expect("the file opens as the project");
        let r = opened.read_run(run).expect("read");
        let starts: Vec<i64> = r.chain_of(id).items(id, None).expect("items").items.iter().map(|i| i.start).collect();
        assert_eq!(starts, (0..400).collect::<Vec<_>>(), "every item, from the copy");
    }

    /// A spill that failed after its writer switched leaves pieces in the file before: a compact is refused by name, and
    /// both files stay as they are.
    #[test]
    fn a_compact_is_refused_while_a_spill_is_half_done() {
        let root = tempfile::tempdir().expect("scratch");
        let (first, second) = (root.path().join("first.wwt"), root.path().join("second.wwt"));
        let store = Store::memory(StoreOptions::deterministic(), MemoryBound::keeping(1 << 30, 1 << 29)).expect("memory");
        let (mut w, track) = crate::store::tests::live_writer(&store, RunOptions::deterministic());
        track.borrow_mut().push(Tick(1), Tick(1), 0, &[7; 64]).expect("push");
        drop(track);
        let run = w.close(CloseAs::Closed).expect("close").id;
        drop(w);
        store.spill(&first).expect("spill");
        store.project().flush().expect("flush");
        let tapes = store.inner.project.inner().ring().expect("in memory").tapes.clone();
        tapes.spill_to(crate::spill_file::SpillFile::create(&second, store.inner.marks()).expect("a new file"));
        let before = std::fs::read(&first).expect("the file");
        let in_memory = |r: Result<(), StoreError>| assert!(matches!(r, Err(StoreError::Refused(Refused::InMemory { .. }))), "{r:?}");
        in_memory(store.compact().map(drop));
        in_memory(store.compact_runs(&[run]).map(drop));
        in_memory(store.bytes_of_compact_runs(&[run]).map(drop));
        assert_eq!(std::fs::read(&first).expect("the file"), before);
        assert_eq!(std::fs::metadata(&second).expect("the new file").len(), 0);
    }

    /// A compacted file spilled on to another file system is copied piece by piece, as one never compacted.
    #[test]
    fn a_compacted_file_is_copied_by_a_spill_whose_rename_fails() {
        let root = tempfile::tempdir().expect("scratch");
        let (first, second) = (root.path().join("first.wwt"), root.path().join("second.wwt"));
        let store = Store::memory(StoreOptions::deterministic(), MemoryBound::keeping(1 << 30, 1 << 29)).expect("memory");
        let written = |nonce| {
            let (mut w, track) = crate::store::tests::live_writer(&store, RunOptions { nonce, ..RunOptions::deterministic() });
            for i in 0..100 {
                track.borrow_mut().push(Tick(i), Tick(i), 0, &[7; 64]).expect("push");
            }
            let id = track.borrow().id();
            drop(track);
            (w.close(CloseAs::Closed).expect("close").id, id)
        };
        let ((gone, _), (stays, id)) = (written(1), written(2));
        store.spill(&first).expect("spill");
        store.compact_runs(&[gone]).expect("compacted");
        let (later, _) = written(3);
        let fail = |_: &Path, _: &Path| Err(std::io::ErrorKind::CrossesDevices.into());
        store.spill_by(&second, fail).expect("a copy");
        std::fs::remove_file(&first).expect("the old file is the caller's to remove");
        let starts = |store: &Store, run| {
            let r = store.read_run(run).expect("read");
            let read = r.chain_of(id).items(id, None).expect("items");
            read.items.iter().map(|i| i.start).collect::<Vec<_>>()
        };
        let all: Vec<i64> = (0..100).collect();
        assert_eq!([starts(&store, stays), starts(&store, later)], [all.clone(), all.clone()]);
        store.close().expect("close the store");
        let opened = Store::open(&second, StoreOptions::deterministic()).expect("the file opens as the project");
        assert_eq!([starts(&opened, stays), starts(&opened, later)], [all.clone(), all]);
    }
}
