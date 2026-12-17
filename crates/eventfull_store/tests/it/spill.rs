//! A spill (CORE-180): a memory store kept whole moves to a folder of piece files while a run is written, reads on
//! across it, and the folder opens as the project once the store closes; kept whole, it refuses data at its bound
//! and drops nothing.

use std::path::Path;

use eventfull_core::RunId;
use eventfull_store::{MEMORY_BYTES_MIN, MemoryBound, Refused, RunOptions, Store, StoreError, StoreOptions};
use eventfull_time::Tick;

use crate::common;
use crate::prune::{id, notes};

/// Most items a test pushes before its store is full.
const PUSHES_MAX: i64 = 1_000_000;

/// A memory store kept whole, bounded by `bytes_max`, warned past half of it.
fn kept(bytes_max: u64) -> Store {
    Store::memory(StoreOptions::deterministic(), MemoryBound::keeping(bytes_max, bytes_max / 2)).expect("memory")
}

/// A run of `store` being written, of the notes track, its chunks of 8 items.
fn begin(store: &Store) -> common::W<eventfull_store::StoreWriter> {
    let mut o = RunOptions::deterministic();
    o.chunk_items = 8;
    let mut w = common::W::new(store.begin_run(&common::run_record(1), o).expect("begin"));
    w.add_clock(&common::clock(common::HOST, "host")).expect("clock");
    w.add_events_track(&notes()).expect("notes");
    w
}

/// Push items `range` onto the notes track, a payload of 64 bytes each.
fn push(w: &mut common::W<eventfull_store::StoreWriter>, range: std::ops::Range<i64>) -> Result<(), StoreError> {
    for i in range {
        w.push(2, Tick(i * 10), Tick(i * 10), 0, &[i.to_le_bytes()[0]; 64])?;
    }
    Ok(())
}

/// The starts of the notes items of run `run`.
fn starts(store: &Store, run: RunId) -> Vec<i64> {
    let r = store.read_run(run).expect("read");
    let items = r.chain_of(id(&notes())).items(id(&notes()), None).expect("items").items;
    items.iter().map(|i| i.start).collect()
}

fn expected(n: i64) -> Vec<i64> {
    (0..n).map(|i| i * 10).collect()
}

/// The piece files in `dir`.
fn pieces(dir: &Path) -> usize {
    ww_tape_fs::chain::piece_files(dir).expect("listed").len()
}

/// A run written across two spills, the second a move, reads every item at each step, and the last folder opens as
/// the project with the run closed and whole.
#[test]
fn a_run_written_across_spills_reads_whole_and_its_folder_opens_as_the_project() {
    let root = tempfile::tempdir().expect("scratch");
    let (first, second) = (root.path().join("first"), root.path().join("second"));
    let store = kept(1 << 30);
    let mut w = begin(&store);
    let run = w.id();
    push(&mut w, 0..100).expect("push");
    store.cut().expect("cut");
    push(&mut w, 100..200).expect("push");
    w.seal_all().expect("seal");
    assert_eq!(starts(&store, run), expected(200), "in memory");

    store.spill(&first).expect("spill");
    assert_eq!(store.spilled_to().as_deref(), Some(first.as_path()));
    let held = store.memory_held().expect("in memory").expect("held");
    assert_eq!(held.pieces, 0, "every piece moved: {held:?}");
    assert!(pieces(&first) >= 3, "the pieces before, the one the spill closed and the one written now");
    assert_eq!(starts(&store, run), expected(200), "read on after the spill");
    push(&mut w, 200..300).expect("push after the spill");
    w.seal_all().expect("seal");
    assert_eq!(starts(&store, run), expected(300), "items pushed after the spill");

    store.spill(&second).expect("move");
    std::fs::remove_dir_all(&first).expect("the old folder is the caller's");
    push(&mut w, 300..400).expect("push after the move");
    w.close(eventfull_store::CloseAs::Closed).expect("close");
    assert_eq!(starts(&store, run), expected(400), "after the move");
    store.close().expect("close the store");

    let opened = Store::open(&second, StoreOptions::deterministic()).expect("the folder opens as the project");
    assert_eq!(starts(&opened, run), expected(400), "reopened from the folder");
}

/// Kept whole, a store refuses data once its pieces hold its bound, warned before, and drops nothing; a spill frees
/// the memory and the run writes on.
#[test]
fn a_store_kept_whole_refuses_data_at_its_bound_until_it_spills() {
    let root = tempfile::tempdir().expect("scratch");
    let store = kept(MEMORY_BYTES_MIN);
    let mut w = begin(&store);
    let run = w.id();
    let mut pushed = 0;
    let refused = loop {
        assert!(pushed < PUSHES_MAX, "never full");
        match push(&mut w, pushed..pushed + 1) {
            Ok(()) => pushed += 1,
            Err(e) => break e,
        }
    };
    assert!(
        matches!(refused, StoreError::Refused(Refused::MemoryFull { bytes_max }) if bytes_max == MEMORY_BYTES_MIN),
        "{refused:?}"
    );
    let held = store.memory_held().expect("in memory").expect("held");
    assert!(held.warned && held.full, "{held:?}");
    assert_eq!((held.dropped_pieces, held.first_piece), (0, 0), "nothing dropped: {held:?}");
    assert!(held.bytes >= MEMORY_BYTES_MIN, "{held:?}");

    store.spill(&root.path().join("spilled")).expect("spill");
    let held = store.memory_held().expect("in memory").expect("held");
    assert!(!held.warned && !held.full, "{held:?}");
    push(&mut w, pushed..pushed + 10).expect("writes on after the spill");
    w.seal_all().expect("seal");
    assert_eq!(starts(&store, run), expected(pushed + 10), "every item, the first too");
}

/// A spill is refused for a store that drops its oldest pieces, for a store of a file, and into a folder there
/// already, which leaves the store in memory.
#[test]
fn a_spill_is_refused_where_it_cannot_move_the_project() {
    let root = tempfile::tempdir().expect("scratch");
    let dropping = Store::memory(StoreOptions::deterministic(), MemoryBound::dropping(MEMORY_BYTES_MIN)).expect("memory");
    match dropping.spill(&root.path().join("a")) {
        Err(StoreError::Refused(Refused::InMemory { .. })) => {}
        other => panic!("dropping: {other:?}"),
    }
    let file = Store::open(&common::project_path(root.path()), StoreOptions::deterministic()).expect("open");
    match file.spill(&root.path().join("b")) {
        Err(StoreError::Refused(Refused::Layout { .. })) => {}
        other => panic!("file: {other:?}"),
    }
    let store = kept(1 << 30);
    let mut w = begin(&store);
    push(&mut w, 0..10).expect("push");
    let there = root.path().join("there");
    std::fs::create_dir(&there).expect("a folder there");
    match store.spill(&there) {
        Err(StoreError::Io { .. }) => {}
        other => panic!("a folder there: {other:?}"),
    }
    assert_eq!(store.spilled_to(), None, "still in memory");
    push(&mut w, 10..20).expect("writes on");
}
