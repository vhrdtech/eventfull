//! [Store::spill] (CORE-180): a store kept in memory whole moves to one file while it is written.
//!
//! The project's side is [crate::project::spill]: the pieces copied, the writer moved. Here the store's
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
    /// A track in pieces of its own ([EventsChain::Pieces](crate::EventsChain::Pieces)) follows into the project's pieces, chunk
    /// by chunk, its readers and its writer going on meanwhile. No keep rule lets go of anything from then on.
    ///
    /// The file is compacted while the store writes it ([Store::compact], [Store::compact_runs]).
    ///
    /// A store spilled before moves the file it spilled to last to `to`: renamed where both are on one file system,
    /// else copied, and then that file is the caller's to remove once this returns.
    ///
    /// # Errors
    ///
    /// [Refused::ReadOnly] in a store open to read; [Refused::Layout] for a store of a file or a folder; an I/O error
    /// making `to` (it exists) or copying into it, a disk without room among them. A spill that fails removes `to`, and the
    /// store goes on where it was, in memory or in the file it spilled to last, one that dropped dropping again: runs go on
    /// being written, and a later spill may succeed. Only a store whose writer had stopped before takes no more writes.
    ///
    /// The room for the tracks in pieces of their own is tried before anything moves. An error after the move, from a disk that
    /// filled up meanwhile, leaves those not in the file yet in memory, whole and readable for as long as the store is open. The
    /// store takes no more writes then, as one of a file on a full disk.
    ///
    /// Once this returned the store writes to `to`: a disk that fills up then fails the writes, as in a store of a file.
    pub fn spill(&self, to: &Path) -> Result<(), StoreError> {
        self.spill_by(to, crate::project::spill::rename)
    }

    /// [Store::spill] with the file spilled to before moved by `rename` where it can.
    fn spill_by(&self, to: &Path, rename: crate::project::spill::Rename) -> Result<(), StoreError> {
        if self.is_read_only() {
            return Err(StoreError::Refused(Refused::ReadOnly));
        }
        let project = self.inner.project.inner();
        // one whose last tracks did not get there yet goes on where that ended
        let goes_on = self.spilled_to().is_some_and(|now| now == to) && project.has_own_chains();
        if !goes_on {
            project.spill(to, rename)?;
        }
        let moved = crate::project::own_copy::move_all(project);
        self.inner.raise();
        moved?;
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

    /// A disk that fills up after the writer moved leaves a track in pieces of its own whole in memory, readable, and the store
    /// says that it writes no more.
    #[cfg(unix)]
    #[test]
    fn a_track_that_found_no_room_stays_whole_in_memory() {
        let root = tempfile::tempdir().expect("scratch");
        let path = root.path().join("p.wwt");
        let store = Store::memory(StoreOptions::deterministic(), MemoryBound::keeping(1 << 30, 1 << 29)).expect("memory");
        let (mut w, track) = crate::store::tests::live_writer_in(&store, RunOptions::deterministic(), crate::EventsChain::Pieces);
        for i in 0..5000i64 {
            track.borrow_mut().push(Tick(i), Tick(i), 0, &[7; 1000]).expect("push");
        }
        let (id, run) = (track.borrow().id(), w.id());
        store.set_current(run).expect("current");
        let starts = |store: &Store| -> Vec<i64> {
            let t = store.timeline().expect("timeline").track(id).expect("track");
            t.items(None).expect("items").items.iter().map(|i| i.start).collect()
        };
        let project = store.project().inner();
        project.spill(&path, crate::project::spill::rename).expect("the project moved");
        let len = std::fs::metadata(&path).expect("the file").len();
        let full = eventfull_testfork::FileSizeMax::set(len + (1 << 20));
        crate::project::own_copy::move_all(project).expect_err("no room for the track");
        drop(full);
        assert_eq!(starts(&store), (0..5000).collect::<Vec<_>>(), "whole in memory");
        assert!(project.has_own_chains());
        assert!(store.compact().is_err(), "not while its track is in memory");
        assert!(matches!(store.spill(&path), Err(StoreError::Mux(_))), "its writer stopped");
        let closed = w.close(CloseAs::Closed);
        assert!(closed.is_err(), "{closed:?}");
        assert_eq!(starts(&store), (0..5000).collect::<Vec<_>>(), "and stays so");
    }

    /// A piece left in memory, as by a spill that could not let go of it, is in no file: a compact is refused by name, and the
    /// file stays as it is.
    #[test]
    fn a_compact_is_refused_while_a_piece_is_in_memory() {
        use ww_tape::sink::TapeSink as _;
        let root = tempfile::tempdir().expect("scratch");
        let first = root.path().join("first.wwt");
        let store = Store::memory(StoreOptions::deterministic(), MemoryBound::keeping(1 << 30, 1 << 29)).expect("memory");
        let (mut w, track) = crate::store::tests::live_writer(&store, RunOptions::deterministic());
        track.borrow_mut().push(Tick(1), Tick(1), 0, &[7; 64]).expect("push");
        drop(track);
        let run = w.close(CloseAs::Closed).expect("close").id;
        drop(w);
        store.spill(&first).expect("spill");
        store.project().flush().expect("flush");
        let tapes = store.inner.project.inner().ring().expect("in memory").tapes.clone();
        tapes.memory.create(&1_000).expect("a piece").close().expect("closed");
        let before = std::fs::read(&first).expect("the file");
        let in_memory = |r: Result<(), StoreError>| assert!(matches!(r, Err(StoreError::Refused(Refused::InMemory { .. }))), "{r:?}");
        in_memory(store.compact().map(drop));
        in_memory(store.compact_runs(&[run]).map(drop));
        in_memory(store.bytes_of_compact_runs(&[run]).map(drop));
        assert_eq!(std::fs::read(&first).expect("the file"), before);
    }

    /// The starts of the items of track `id` that `r` reads.
    fn starts(r: &crate::RunReader, id: eventfull_core::TrackId) -> Vec<i64> {
        r.chain_of(id).items(id, None).expect("items").items.iter().map(|i| i.start).collect()
    }

    /// A spill on to another file system without room there: the store goes on in the file it had, its open run too, and one
    /// with room then holds everything. Neither file may grow meanwhile, so nothing is written to the old one either.
    #[cfg(unix)]
    #[test]
    fn a_second_spill_to_a_full_disk_goes_on_in_the_first_file() {
        let fail = |_: &Path, _: &Path| Err(std::io::ErrorKind::CrossesDevices.into());
        for cuts in [0, 1, 4] {
            let root = tempfile::tempdir().expect("scratch");
            let (first, second) = (root.path().join("first.wwt"), root.path().join("second.wwt"));
            let store = Store::memory(StoreOptions::deterministic(), MemoryBound::keeping(1 << 30, 1 << 29)).expect("memory");
            let (mut w, track) = crate::store::tests::live_writer(&store, RunOptions { chunk_items: 8, ..RunOptions::deterministic() });
            let id = track.borrow().id();
            let push = |range: std::ops::Range<i64>| {
                for i in range {
                    track.borrow_mut().push(Tick(i), Tick(i), 0, &[7; 64]).expect("push");
                }
                store.project().flush().expect("flush");
            };
            push(0..80);
            store.spill(&first).expect("spill");
            for i in 0..cuts {
                push(80 + i * 8..88 + i * 8);
                store.cut().expect("cut");
            }
            let mut end = 80 + cuts * 8;
            let mut held = store.read_run(w.id()).expect("a reader");
            let all = std::fs::metadata(&first).expect("the file").len();
            for room in [0, 1, 500, 5_000, all / 2, all - 1] {
                let before = std::fs::read(&first).expect("the file");
                let full = eventfull_testfork::FileSizeMax::set(room);
                let failed = store.spill_by(&second, fail);
                drop(full);
                assert!(matches!(failed, Err(StoreError::Write(_))), "{cuts} cuts, {room} bytes: {failed:?}");
                assert!(!second.exists(), "{cuts} cuts, {room} bytes: the new file is removed");
                assert_eq!(store.spilled_to().as_deref(), Some(first.as_path()));
                assert!(std::fs::read(&first).expect("the file") == before, "{cuts} cuts, {room} bytes: as it was");
                push(end..end + 8);
                end += 8;
                store.refresh_held(&mut held);
                assert_eq!(starts(&held, id), (0..end).collect::<Vec<_>>(), "{cuts} cuts, {room} bytes: a reader held");
            }
            store.spill_by(&second, fail).expect("a spill with room");
            // the reader's last piece grows on in the new file, though the old one is still there
            push(end..end + 8);
            store.cache().set_budget(0);
            store.refresh_held(&mut held);
            assert_eq!(starts(&held, id), (0..end + 8).collect::<Vec<_>>(), "{cuts} cuts: over the copy");
            std::fs::remove_file(&first).expect("the caller's to remove");
            assert_eq!(starts(&held, id), (0..end + 8).collect::<Vec<_>>(), "{cuts} cuts: the old file gone");
            drop(track);
            let run = w.close(CloseAs::Closed).expect("close").id;
            drop(w);
            store.compact().expect("all of it is in one file");
            store.close().expect("close the store");
            let opened = Store::open(&second, StoreOptions::deterministic()).expect("the file opens as the project");
            assert_eq!(starts(&opened.read_run(run).expect("read"), id), (0..end + 8).collect::<Vec<_>>(), "{cuts} cuts");
        }
    }

    /// Spills, some without room, while another thread writes, its pieces cut at every chunk: no item is lost or refused.
    #[cfg(unix)]
    #[test]
    fn a_run_is_written_while_the_store_spills() {
        let fail = |_: &Path, _: &Path| Err(std::io::ErrorKind::CrossesDevices.into());
        let root = tempfile::tempdir().expect("scratch");
        let mut options = StoreOptions::deterministic();
        options.project.memory_cut_bytes = Some(exact_units::Bytes::new(1));
        let store = Store::memory(options, MemoryBound::keeping(1 << 30, 1 << 29)).expect("memory");
        let (ready, begun) = std::sync::mpsc::sync_channel(0);
        let stop = std::sync::atomic::AtomicBool::new(false);
        let (run, id, n) = std::thread::scope(|s| {
            let writer = s.spawn(|| {
                let (mut w, track) = crate::store::tests::live_writer(&store, RunOptions { chunk_items: 8, ..RunOptions::deterministic() });
                let mut n = 0;
                while n < 2_000 || !stop.load(std::sync::atomic::Ordering::Acquire) {
                    track.borrow_mut().push(Tick(n), Tick(n), 0, &[7; 64]).expect("push");
                    n += 1;
                    if n == 100 {
                        ready.send(()).expect("begun");
                    }
                }
                let id = track.borrow().id();
                drop(track);
                (w.close(CloseAs::Closed).expect("close").id, id, n)
            });
            begun.recv().expect("begun");
            // the limit is for the process: the new file alone is refused, for the store is in memory
            for i in 0..5 {
                let full = eventfull_testfork::FileSizeMax::set(500);
                store.spill(&root.path().join(format!("full{i}.wwt"))).expect_err("no room");
                drop(full);
            }
            store.spill(&root.path().join("0.wwt")).expect("spill");
            for i in 1..5 {
                store.spill_by(&root.path().join(format!("{i}.wwt")), fail).expect("a copy");
            }
            stop.store(true, std::sync::atomic::Ordering::Release);
            writer.join().expect("the writer")
        });
        store.close().expect("close the store");
        let opened = Store::open(&root.path().join("4.wwt"), StoreOptions::deterministic()).expect("the file opens");
        assert_eq!(starts(&opened.read_run(run).expect("read"), id), (0..n).collect::<Vec<_>>());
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
