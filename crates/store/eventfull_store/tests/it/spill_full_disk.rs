//! A spill to a disk without room (CORE-271): it fails with the disk's error and leaves no file, and the store goes on in memory
//! as its twin does, which was never asked to spill. A run being written is written on, and a spill with room holds everything.

use std::path::Path;

use eventfull_core::RunId;
use eventfull_store::{CloseAs, MEMORY_BYTES_MIN, MemoryBound, MemoryHeld, ProjectOptions, Store, StoreError, StoreOptions};
use eventfull_testfork::FileSizeMax;
use exact_units::Bytes;

use crate::common::{self, project_path};
use crate::common_paths::open;
use crate::compact_summaries::{SAMPLES, assert_covered, assert_full, assert_state_whole, begun, more, summaries, written};
use crate::prune::{id, notes, volts};
use crate::spill::{begin, push, starts_of};

type Writer = common::W<eventfull_store::StoreWriter>;

/// How many pieces a store holds in memory when it is asked to spill.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Pieces {
    One,
    Two,
    Many,
}

/// A store of a closed run, and with `is_open` a run being written with one part in it.
fn laid(pieces: Pieces, is_open: bool, bound: MemoryBound) -> (Store, RunId, Option<Writer>) {
    let mut project = ProjectOptions::deterministic();
    if pieces == Pieces::Many {
        project.memory_cut_bytes = Some(Bytes::new(8 << 10));
    }
    let store = Store::memory(StoreOptions { project, ..StoreOptions::deterministic() }, bound).expect("memory");
    let closed = written(&store, 1);
    match pieces {
        Pieces::One => {}
        Pieces::Two => store.cut().expect("cut"),
        Pieces::Many => (5..8).for_each(|seed| _ = written(&store, seed)),
    }
    let open = is_open.then(|| {
        let mut w = begun(&store, 2);
        more(&mut w, 2, 0);
        w.seal_all().expect("sealed");
        w
    });
    store.project().flush().expect("flush");
    (store, closed, open)
}

fn held(store: &Store) -> MemoryHeld {
    store.memory_held().expect("in memory").expect("held")
}

fn bytes_of(store: &Store) -> Vec<u8> {
    let mut bytes = Vec::new();
    store.write_file_bytes(&mut bytes).expect("its bytes");
    bytes
}

/// Spill `store` to `path` while no file may grow past `room` bytes.
fn spill_in(store: &Store, path: &Path, room: u64) -> Result<(), StoreError> {
    let full = FileSizeMax::set(room);
    let spilled = store.spill(path);
    drop(full);
    spilled
}

/// Write the second part of the open run, close it and write a run after it: every run of the store with its parts.
fn go_on(store: &Store, closed: RunId, open: Option<Writer>) -> Vec<(RunId, usize)> {
    let mut runs = vec![(closed, 1)];
    if let Some(mut w) = open {
        more(&mut w, 2, 1);
        runs.push((w.id(), 2));
        w.close(CloseAs::Closed).expect("close");
    }
    runs.push((written(store, 3), 1));
    runs
}

/// Every sample and note of run `run`.
fn read(store: &Store, run: RunId) -> (Vec<i32>, Vec<eventfull_store::EventItem>) {
    let r = store.read_run(run).expect("read");
    let samples = r.chain_of(id(&volts())).samples::<i32>(id(&volts()), None).expect("samples");
    assert_eq!(samples.stopped, None);
    let items = r.chain_of(id(&notes())).items(id(&notes()), None).expect("items").items;
    (samples.runs.into_iter().flat_map(|r| r.values).collect(), items)
}

/// Every spill of `store`, of `pieces` pieces, to `path` fails at each room from none to all but a byte, and changes nothing:
/// neither what it holds nor what a reader of run `closed` reads.
fn assert_fails_without_room(store: &Store, pieces: Pieces, closed: RunId, path: &Path, when: &str) {
    let (before, bytes) = (held(store), bytes_of(store));
    match pieces {
        Pieces::One => assert_eq!(before.pieces, 1, "{when}"),
        Pieces::Two => assert_eq!(before.pieces, 2, "{when}"),
        Pieces::Many => assert!(before.pieces > 5, "{when}: {before:?}"),
    }
    let mut reader = store.read_run(closed).expect("a reader");
    let of_reader = |r: &eventfull_store::RunReader| r.chain_of(id(&notes())).items(id(&notes()), None).expect("items").items;
    let was = of_reader(&reader);

    let copy = path.with_file_name("copy.wwt");
    std::fs::write(&copy, &bytes).expect("written");
    let last = common::piece_spans(&copy).pop().expect("a piece").len() as u64;
    let all = bytes.len() as u64;
    for room in [0, 1, 500, 5_000, all - last, all - 1] {
        let when = format!("{when}, {room} bytes of room");
        assert_full(&spill_in(store, path, room).expect_err("no room"), &when);
        assert!(!path.exists(), "{when}: the new file is removed");
        assert_eq!(store.spilled_to(), None, "{when}");
        assert_eq!(held(store), before, "{when}");
        assert!(bytes_of(store) == bytes, "{when}: not a byte is changed");
        assert!(of_reader(&reader) == was, "{when}: a reader held over it");
        store.refresh_held(&mut reader);
        assert!(of_reader(&reader) == was, "{when}: refreshed");
    }
}

/// The spills of the store that [laid] makes fail without room; it then goes on as its twin, which met no full disk.
fn assert_goes_on(pieces: Pieces, is_open: bool, bound: MemoryBound) {
    let when = format!("{pieces:?} in memory, a run open: {is_open}, {bound:?}");
    let root = tempfile::tempdir().expect("scratch");
    let (path, of_twin) = (project_path(root.path()), root.path().join("twin.wwt"));
    let (store, closed, open_run) = laid(pieces, is_open, bound);
    let (twin, twin_closed, twin_open) = laid(pieces, is_open, bound);
    let reader = store.read_run(closed).expect("a reader");
    let of_reader = || reader.chain_of(id(&notes())).items(id(&notes()), None).expect("items").items;
    let was = of_reader();
    assert_fails_without_room(&store, pieces, closed, &path, &when);

    store.spill(&path).expect("a spill with room");
    twin.spill(&of_twin).expect("the twin's");
    assert_eq!((held(&store).pieces, held(&store).bytes), (0, 0), "{when}: all of it is in the file");
    assert!(of_reader() == was, "{when}: over the spill");
    let runs = go_on(&store, closed, open_run);
    assert_eq!(runs, go_on(&twin, twin_closed, twin_open));
    store.close().expect("close");
    twin.close().expect("close");
    assert_state_whole(&path);
    let (store, twin) = (open(&path), open(&of_twin));
    for (run, parts) in runs {
        assert!(read(&store, run) == read(&twin, run), "{when}: every item");
        assert_eq!(summaries(&store, run, parts), summaries(&twin, run, parts), "{when}");
        assert_covered(&store, run, &when);
    }
}

#[test]
fn a_spill_to_a_full_disk_leaves_a_store_that_keeps_as_it_was() {
    for pieces in [Pieces::One, Pieces::Two, Pieces::Many] {
        for is_open in [false, true] {
            assert_goes_on(pieces, is_open, MemoryBound::keeping(1 << 30, 1 << 29));
        }
    }
}

#[test]
fn a_spill_to_a_full_disk_leaves_a_store_that_drops_as_it_was() {
    for pieces in [Pieces::One, Pieces::Two, Pieces::Many] {
        for is_open in [false, true] {
            assert_goes_on(pieces, is_open, MemoryBound::dropping(64 << 20));
        }
    }
}

/// Room for all that is in memory, and for a part of what a spill adds to it: the end of the piece written, the head and the
/// definitions of the next. Wherever it ends, the run is written on.
#[test]
fn a_spill_that_runs_out_of_room_at_its_very_end_leaves_the_run_writing() {
    let root = tempfile::tempdir().expect("scratch");
    let path = project_path(root.path());
    let (store, closed, open_run) = laid(Pieces::One, true, MemoryBound::keeping(1 << 30, 1 << 29));
    let mut w = open_run.expect("a run");
    let run = w.id();
    let (mut failed, mut parts) = (0, 1);
    // each failure leaves at most one piece more, so what is in memory now fits the room of the next
    for more_room in [1, 100, 1_000, 3_000, 10_000, 30_000, 100_000, 1 << 30] {
        store.project().flush().expect("flush");
        let before = held(&store);
        let Err(e) = spill_in(&store, &path, before.bytes + more_room) else {
            break;
        };
        assert_full(&e, &format!("{more_room} bytes past what is in memory"));
        assert!(!path.exists() && store.spilled_to().is_none(), "{more_room}: still in memory");
        let after = held(&store);
        assert!(
            after.pieces <= before.pieces + 1 && after.bytes >= before.bytes && !after.full,
            "{before:?}, {after:?}"
        );
        failed += 1;
        more(&mut w, 2, parts as u64);
        parts += 1;
        w.seal_all().expect("it writes on");
        assert_eq!(read(&store, run).0.len(), parts * SAMPLES, "in memory");
    }
    assert!(failed > 2, "{failed} spills found no room at the end");
    assert_eq!(store.spilled_to().as_deref(), Some(path.as_path()));
    more(&mut w, 2, parts as u64);
    w.close(CloseAs::Closed).expect("close");
    store.close().expect("close");
    assert_state_whole(&path);
    let store = open(&path);
    assert_covered(&store, closed, "the closed run");
    assert_covered(&store, run, "the run written over the spills");
    let twin = Store::memory(StoreOptions::deterministic(), MemoryBound::keeping(1 << 30, 1 << 29)).expect("memory");
    let mut w = begun(&twin, 2);
    for part in 0..=parts {
        more(&mut w, 2, part as u64);
    }
    let of_twin = w.id();
    w.close(CloseAs::Closed).expect("close");
    assert!(read(&store, run) == read(&twin, of_twin), "every item");
}

/// The bound goes on dropping what it drops in a twin, and refusing what it refuses there.
#[test]
fn the_bound_holds_after_a_spill_to_a_full_disk() {
    for bound in [
        MemoryBound::dropping(MEMORY_BYTES_MIN),
        MemoryBound::keeping(MEMORY_BYTES_MIN, MEMORY_BYTES_MIN / 2),
    ] {
        let root = tempfile::tempdir().expect("scratch");
        let path = project_path(root.path());
        let [(store, mut w), (twin, mut of_twin)] = [(); 2].map(|()| {
            let store = Store::memory(StoreOptions::deterministic(), bound).expect("memory");
            let w = begin(&store);
            (store, w)
        });
        let mut pushed = 0;
        let mut refused = false;
        for step in 0..40 {
            let to = pushed + 1_000;
            let (a, b) = (push(&mut w, pushed..to), push(&mut of_twin, pushed..to));
            assert_eq!(a.is_err(), b.is_err(), "{bound:?}, step {step}");
            refused = a.is_err();
            for s in [&store, &twin] {
                s.project().flush().expect("flush");
            }
            assert_eq!(held(&store), held(&twin), "{bound:?}, step {step}");
            if refused {
                break;
            }
            pushed = to;
            if step % 4 == 1 {
                assert_full(&spill_in(&store, &path, 5_000).expect_err("no room"), "a spill");
                assert_eq!(held(&store), held(&twin), "{bound:?}, step {step}: after the spill");
            }
        }
        assert_eq!(refused, bound.keeps(), "{bound:?}");
        assert_eq!(held(&store).dropped_pieces > 0, !bound.keeps(), "{bound:?}");
        let starts = starts_of(&store, w.id());
        assert_eq!(starts, starts_of(&twin, of_twin.id()), "{bound:?}");
        store.spill(&path).expect("a spill with room");
        push(&mut w, 100_000..100_100).expect("it writes on");
        let run = w.id();
        w.close(CloseAs::Closed).expect("close");
        store.close().expect("close");
        let now = starts_of(&open(&path), run);
        assert_eq!(now[..starts.len()], *starts, "{bound:?}: what was held at the spill");
        assert_eq!(now.last(), Some(&1_000_990), "{bound:?}");
    }
}

/// Undo reaches over a spill that failed, in a store that dropped pieces too.
#[test]
fn undo_stays_over_a_spill_to_a_full_disk() {
    let root = tempfile::tempdir().expect("scratch");
    let path = project_path(root.path());
    let store = Store::memory(StoreOptions::deterministic(), MemoryBound::dropping(MEMORY_BYTES_MIN)).expect("memory");
    let mut w = begin(&store);
    let mut pushed = 0;
    while held(&store).dropped_pieces == 0 {
        push(&mut w, pushed..pushed + 100).expect("push");
        pushed += 100;
    }
    store.set_current(w.id()).expect("shown");
    store.project().flush().expect("flush");
    let shown = store.project().state();
    for more_room in [0, 200] {
        let room = if more_room == 0 { 500 } else { held(&store).bytes + more_room };
        assert_full(&spill_in(&store, &path, room).expect_err("no room"), "a spill");
        store.undo().expect("undone");
        assert_ne!(store.project().state(), shown);
        store.redo().expect("redone");
        assert_eq!(store.project().state(), shown);
    }
}

/// The disk fills up right after the spill: a write fails as any write to a full disk does, and the file keeps what was in
/// memory at the spill and all that was written before the disk was full.
#[test]
fn a_disk_full_after_the_spill_keeps_what_was_spilled() {
    let root = tempfile::tempdir().expect("scratch");
    let path = project_path(root.path());
    let (store, closed, open_run) = laid(Pieces::Two, true, MemoryBound::keeping(1 << 30, 1 << 29));
    let mut w = open_run.expect("a run");
    let run = w.id();
    let was = read(&store, run);
    store.spill(&path).expect("spill");
    let full = FileSizeMax::set(std::fs::metadata(&path).expect("the file").len() + 500);
    let failed = (0..1_000).find_map(|i| push(&mut w, 100_000 + i * 100..100_100 + i * 100).err());
    let flushed = store.project().flush();
    drop(full);
    assert_full(&failed.or(flushed.err()).expect("no room"), "a push or the flush after it");
    // the writer stays stopped, and what was written reads on
    assert_full(&store.set_current(closed).expect_err("it takes no more writes"), "a later call");
    assert!(read(&store, run).0 == was.0, "every sample");
    drop(w);
    drop(store);
    let store = open(&path);
    let now = read(&store, run);
    assert!(now.0 == was.0 && now.1.starts_with(&was.1), "every item of before the spill");
    assert_covered(&store, closed, "the closed run");
    written(&store, 4);
    store.close().expect("close");
    assert_state_whole(&path);
}
