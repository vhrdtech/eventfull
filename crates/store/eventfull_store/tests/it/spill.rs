//! A spill (CORE-180): a memory store kept whole moves to one project file while a run is written, reads on across
//! it, and the file opens as the project once the store closes; kept whole, it refuses data at its bound
//! and drops nothing. A store that drops its oldest pieces spills too, its dropped stretch an evicted hole (CORE-191).

use std::path::Path;

use eventfull_core::RunId;
use eventfull_store::{MEMORY_BYTES_MIN, MemoryBound, Refused, RunOptions, Store, StoreError, StoreOptions};
use eventfull_time::{Tick, TickSpan};

use crate::common;
use crate::prune::{id, notes};

/// Most items a test pushes before its store is full.
const PUSHES_MAX: i64 = 1_000_000;

/// A memory store kept whole, bounded by `bytes_max`, warned past half of it.
pub(crate) fn kept(bytes_max: u64) -> Store {
    Store::memory(StoreOptions::deterministic(), MemoryBound::keeping(bytes_max, bytes_max / 2)).expect("memory")
}

/// A run of `store` being written, of the notes track, its chunks of 8 items.
pub(crate) fn begin(store: &Store) -> common::W<eventfull_store::StoreWriter> {
    begin_as(store, 0)
}

/// As [begin], of nonce `nonce`: a second run in the same project needs its own.
pub(crate) fn begin_as(store: &Store, nonce: u64) -> common::W<eventfull_store::StoreWriter> {
    let mut o = RunOptions::deterministic();
    o.nonce = nonce;
    o.chunk_items = 8;
    let mut w = common::W::new(store.begin_run(&common::run_record(1), o).expect("begin"));
    w.add_clock(&common::clock(common::HOST, "host")).expect("clock");
    w.add_events_track(&notes()).expect("notes");
    w
}

/// Push items `range` onto the notes track, a payload of 64 bytes each.
pub(crate) fn push(w: &mut common::W<eventfull_store::StoreWriter>, range: std::ops::Range<i64>) -> Result<(), StoreError> {
    for i in range {
        w.push(2, Tick(i * 10), Tick(i * 10), 0, &[i.to_le_bytes()[0]; 64])?;
    }
    Ok(())
}

/// The starts of the notes items of run `run`.
pub(crate) fn starts_of(store: &Store, run: RunId) -> Vec<i64> {
    let r = store.read_run(run).expect("read");
    let items = r.chain_of(id(&notes())).items(id(&notes()), None).expect("items").items;
    items.iter().map(|i| i.start).collect()
}

pub(crate) fn expected(n: i64) -> Vec<i64> {
    (0..n).map(|i| i * 10).collect()
}

/// The pieces in the project file at `path`.
fn pieces(path: &Path) -> usize {
    common::piece_spans(path).len()
}

/// A run written across two spills, the second a move, reads every item at each step, and the last file opens as
/// the project with the run closed and whole.
#[test]
fn a_run_written_across_spills_reads_whole_and_its_file_opens_as_the_project() {
    let root = tempfile::tempdir().expect("scratch");
    let (first, second) = (root.path().join("first.wwt"), root.path().join("second.wwt"));
    let store = kept(1 << 30);
    let mut w = begin(&store);
    let run = w.id();
    push(&mut w, 0..100).expect("push");
    store.cut().expect("cut");
    push(&mut w, 100..200).expect("push");
    w.seal_all().expect("seal");
    assert_eq!(starts_of(&store, run), expected(200), "in memory");

    store.spill(&first).expect("spill");
    assert_eq!(store.spilled_to().as_deref(), Some(first.as_path()));
    let held = store.memory_held().expect("in memory").expect("held");
    assert_eq!(held.pieces, 0, "every piece moved: {held:?}");
    assert!(pieces(&first) >= 3, "the pieces before, the one the spill closed and the one written now");
    assert_eq!(starts_of(&store, run), expected(200), "read on after the spill");
    push(&mut w, 200..300).expect("push after the spill");
    w.seal_all().expect("seal");
    assert_eq!(starts_of(&store, run), expected(300), "items pushed after the spill");

    store.spill(&second).expect("move");
    assert!(!first.exists(), "renamed");
    assert!(!root.path().join("first.files").exists() && !root.path().join("second.files").exists(), "no folder");
    push(&mut w, 300..400).expect("push after the move");
    w.close(eventfull_store::CloseAs::Closed).expect("close");
    assert_eq!(starts_of(&store, run), expected(400), "after the move");
    store.close().expect("close the store");

    let opened = Store::open(&second, StoreOptions::deterministic()).expect("the file opens as the project");
    assert_eq!(starts_of(&opened, run), expected(400), "reopened from the file");
}

#[cfg(unix)]
fn identity(path: &Path) -> u64 {
    std::os::unix::fs::MetadataExt::ino(&std::fs::metadata(path).expect("metadata"))
}

#[cfg(not(unix))]
fn identity(_: &Path) -> u64 {
    0
}

/// A spill of a store spilled before, to a file on the same file system, renames its file there and leaves no copy
/// behind; a reader made before the move, its files closed as it reads, reads every item on after the move.
#[test]
fn a_spill_on_one_file_system_renames_the_file_and_readers_read_on() {
    let root = tempfile::tempdir().expect("scratch");
    let (first, second) = (root.path().join("first.wwt"), root.path().join("second.wwt"));
    let mut options = StoreOptions::deterministic();
    options.open_files_max = std::num::NonZeroUsize::MIN;
    options.chunk_cache_bytes = 0;
    let store = Store::memory(options, MemoryBound::keeping(1 << 30, 1 << 29)).expect("memory");
    let mut w = begin(&store);
    let run = w.id();
    for at in (0..400).step_by(100) {
        push(&mut w, at..at + 100).expect("push");
        store.cut().expect("cut");
    }
    w.seal_all().expect("seal");
    store.spill(&first).expect("spill");
    let reader = store.read_run(run).expect("read before the move");
    let read = |r: &eventfull_store::RunReader| -> Vec<i64> {
        let items = r.chain_of(id(&notes())).items(id(&notes()), None).expect("items").items;
        items.iter().map(|i| i.start).collect()
    };
    assert_eq!(read(&reader), expected(400), "before the move");
    assert!(pieces(&first) >= 5, "a piece per cut, in one file");
    let before = identity(&first);

    store.spill(&second).expect("move");
    assert!(!first.exists(), "no file left behind");
    assert_eq!(identity(&second), before, "the same file, renamed");
    assert_eq!(read(&reader), expected(400), "a reader made before the move");
    push(&mut w, 400..500).expect("push after the move");
    w.close(eventfull_store::CloseAs::Closed).expect("close");
    assert_eq!(starts_of(&store, run), expected(500), "after the move");
    assert_eq!(read(&reader), expected(400), "the reader made before, its file looked up again");
    store.close().expect("close the store");
    let opened = Store::open(&second, StoreOptions::deterministic()).expect("the file opens as the project");
    assert_eq!(starts_of(&opened, run), expected(500), "reopened from the file");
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

    store.spill(&root.path().join("spilled.wwt")).expect("spill");
    let held = store.memory_held().expect("in memory").expect("held");
    assert!(!held.warned && !held.full, "{held:?}");
    push(&mut w, pushed..pushed + 10).expect("writes on after the spill");
    w.seal_all().expect("seal");
    assert_eq!(starts_of(&store, run), expected(pushed + 10), "every item, the first too");
}

/// The stretches of the notes of run `run` that `store` names evicted, and the starts of the notes it reads.
fn evicted_and_starts(store: &Store, run: RunId) -> (Vec<TickSpan>, Vec<i64>) {
    let evicted = store.evicted(run, id(&notes())).iter().map(|e| e.span).collect();
    (evicted, starts_of(store, run))
}

/// A store that drops its oldest pieces spills: what it dropped stays an evicted hole, it drops nothing after, and
/// the file opens as the project with the same hole (CORE-191).
#[test]
fn a_store_that_drops_spills_and_keeps_its_evicted_hole() {
    let root = tempfile::tempdir().expect("scratch");
    let dir = root.path().join("spilled.wwt");
    let store = Store::memory(StoreOptions::deterministic(), MemoryBound::dropping(MEMORY_BYTES_MIN)).expect("memory");
    let mut w = begin(&store);
    let run = w.id();
    let mut pushed = 0;
    while store.memory_held().expect("in memory").expect("held").dropped_pieces == 0 {
        assert!(pushed < PUSHES_MAX, "never dropped");
        push(&mut w, pushed..pushed + 1).expect("push");
        pushed += 1;
    }
    w.seal_all().expect("seal");
    let (evicted, held) = evicted_and_starts(&store, run);
    assert!(!evicted.is_empty(), "the dropped stretch is named evicted");
    let first = held.first().copied().expect("items held") / 10;
    assert_eq!(held, (first..pushed).map(|i| i * 10).collect::<Vec<_>>(), "the newest items, from {first}");
    let dropped = store.memory_held().expect("in memory").expect("held").dropped_bytes;

    store.spill(&dir).expect("a dropping store spills");
    let after = store.memory_held().expect("in memory").expect("held");
    assert_eq!(
        (after.pieces, after.dropped_bytes),
        (0, dropped),
        "every piece moved, the drops still counted: {after:?}"
    );
    push(&mut w, pushed..pushed * 3).expect("writes on past the old bound");
    w.seal_all().expect("seal");
    let after = store.memory_held().expect("in memory").expect("held");
    assert_eq!(after.dropped_bytes, dropped, "nothing drops after the spill: {after:?}");
    let (after_spill, starts) = evicted_and_starts(&store, run);
    assert_eq!(after_spill, evicted, "the hole stays after the spill, no other");
    assert_eq!(starts, (first..pushed * 3).map(|i| i * 10).collect::<Vec<_>>(), "every item since the spill");
    w.close(eventfull_store::CloseAs::Closed).expect("close");
    store.close().expect("close the store");

    let opened = Store::open(&dir, StoreOptions::deterministic()).expect("the file opens as the project");
    assert_eq!(evicted_and_starts(&opened, run), (evicted, starts), "reopened: the same hole and items");
}

/// A run ended before the pieces it was written in were dropped keeps its run record and its state in force: in the
/// store, and in the file it spills to.
#[test]
fn a_run_ended_before_its_pieces_dropped_keeps_its_record_and_state() {
    let root = tempfile::tempdir().expect("scratch");
    let file = root.path().join("spilled.wwt");
    let store = Store::memory(StoreOptions::deterministic(), MemoryBound::dropping(MEMORY_BYTES_MIN)).expect("memory");
    let record = common::run_record(2);
    let mut ended = common::W::new(store.begin_run(&record, RunOptions::deterministic()).expect("begin"));
    common::add_clocks(&mut ended);
    ended.add_events_track(&common::state_track()).expect("state track");
    ended.push(common::state_track().number.get(), Tick(1), Tick(1), 0, b"on").expect("put");
    let run = ended.id();
    ended.close(eventfull_store::CloseAs::Closed).expect("close");

    let mut w = begin(&store);
    let mut pushed = 0;
    // the ended run's own piece goes, then pieces its state was carried into
    while store.memory_held().expect("in memory").expect("held").dropped_pieces < 8 {
        assert!(pushed < PUSHES_MAX, "never dropped");
        push(&mut w, pushed..pushed + 1).expect("push");
        pushed += 1;
    }
    let kept = |store: &Store| {
        let r = store.read_run(run).expect("read");
        let chain = r.chain_of(common::state_id());
        let state = chain.state_at(common::state_id(), Tick(i64::MAX)).expect("the state reads").and_then(common::whole);
        (chain.described().run.clone(), state.is_some())
    };
    assert_eq!(kept(&store), (Some(record.clone()), true), "in memory");
    w.close(eventfull_store::CloseAs::Closed).expect("close");
    store.spill(&file).expect("spill");
    store.close().expect("close the store");
    let opened = Store::open(&file, StoreOptions::deterministic()).expect("the file opens as the project");
    assert_eq!(kept(&opened), (Some(record), true), "reopened from the file");
}

/// A spill is refused for a store of a file, and to a file there already, which leaves the store in memory and the
/// file as it was.
#[test]
fn a_spill_is_refused_where_it_cannot_move_the_project() {
    let root = tempfile::tempdir().expect("scratch");
    let file = Store::open(&common::project_path(root.path()), StoreOptions::deterministic()).expect("open");
    match file.spill(&root.path().join("b")) {
        Err(StoreError::Refused(Refused::Layout { .. })) => {}
        other => panic!("file: {other:?}"),
    }
    let store = kept(1 << 30);
    let mut w = begin(&store);
    push(&mut w, 0..10).expect("push");
    let there = root.path().join("there.wwt");
    std::fs::write(&there, b"someone's").expect("a file there");
    match store.spill(&there) {
        Err(StoreError::Write(_)) => {}
        other => panic!("a file there: {other:?}"),
    }
    assert_eq!(std::fs::read(&there).expect("read"), b"someone's", "untouched");
    assert_eq!(store.spilled_to(), None, "still in memory");
    push(&mut w, 10..20).expect("writes on");
}

/// A store that drops its oldest pieces and fails to spill drops on as before (CORE-191).
#[test]
fn a_dropping_store_whose_spill_failed_drops_on() {
    let root = tempfile::tempdir().expect("scratch");
    let there = root.path().join("there.wwt");
    std::fs::write(&there, b"someone's").expect("a file there");
    let store = Store::memory(StoreOptions::deterministic(), MemoryBound::dropping(MEMORY_BYTES_MIN)).expect("memory");
    let mut w = begin(&store);
    match store.spill(&there) {
        Err(StoreError::Write(_)) => {}
        other => panic!("a file there: {other:?}"),
    }
    assert_eq!(store.spilled_to(), None, "still in memory");
    let mut pushed = 0;
    while store.memory_held().expect("in memory").expect("held").dropped_pieces == 0 {
        assert!(pushed < PUSHES_MAX, "never dropped after the failed spill");
        push(&mut w, pushed..pushed + 1).expect("push");
        pushed += 1;
    }
}
