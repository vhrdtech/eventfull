//! A memory store saved as the bytes of a project file and opened from them (CORE-224): the bytes are those a file
//! holds, each way gives the same project, both stores are written on, and bytes that are broken, too many or no
//! whole project are refused.

use std::path::Path;

use eventfull_core::{ProjectState, RunId};
use eventfull_store::{
    Aborted, CloseAs, MEMORY_BYTES_MIN, MemoryBound, ReferenceError, Refused, RunRefused, Store, StoreError, StoreOptions,
};
use eventfull_time::Tick;

use crate::common;
use crate::prune::{id, notes, packets, volts};
use crate::spill::{begin, begin_as, expected, kept, push, starts_of};

const BOUND_BYTES: u64 = 64 << 20;

fn save(store: &Store) -> Vec<u8> {
    let mut bytes = Vec::new();
    let written = store.write_file_bytes(&mut bytes).expect("save");
    assert_eq!(written, bytes.len() as u64, "the bytes said to be written");
    bytes
}

fn load(bytes: &[u8]) -> Result<Store, StoreError> {
    Store::from_file_bytes(bytes, StoreOptions::deterministic(), MemoryBound::keeping(BOUND_BYTES, BOUND_BYTES))
}

/// The store of a file at `path` holding `bytes`.
fn open_as_file(path: &Path, bytes: &[u8]) -> Result<Store, StoreError> {
    std::fs::write(path, bytes).expect("write the file");
    Store::open(path, StoreOptions::deterministic())
}

/// The starts of a run's notes items, or why they don't read: a file cut before the track's definition has none.
type Starts = Result<Vec<i64>, String>;

/// What a store holds: its project's state, and the starts of the notes items of each run.
fn content(store: &Store) -> (ProjectState, Vec<(RunId, Starts)>) {
    let starts = |run| {
        let read = store.read_run(run).map_err(|e| e.to_string())?;
        let items = read.chain_of(id(&notes())).items(id(&notes()), None).map_err(|e| e.to_string())?.items;
        Ok(items.iter().map(|i| i.start).collect())
    };
    let state = store.project().state();
    let runs = state.runs.keys().map(|run| (*run, starts(*run))).collect();
    (state, runs)
}

fn refused(r: Result<Store, StoreError>) -> Refused {
    match r {
        Err(StoreError::Refused(why)) => why,
        other => panic!("not a refusal: {other:?}"),
    }
}

/// A store in two pieces: a closed run of 40 notes items put on the timeline, a marker.
fn small() -> (Store, RunId) {
    let store = kept(BOUND_BYTES);
    let mut w = begin(&store);
    let run = w.id();
    push(&mut w, 0..20).expect("push");
    store.cut().expect("cut");
    push(&mut w, 20..40).expect("push");
    w.close(CloseAs::Closed).expect("close");
    store.put(run, &[id(&notes())], None, Aborted::Refuse).expect("put");
    crate::check::marker(&store, "kept");
    (store, run)
}

#[test]
fn bytes_give_the_same_project_in_memory_and_in_a_file() {
    let root = tempfile::tempdir().expect("scratch");
    let (store, run) = small();
    let bytes = save(&store);
    let held = content(&store);
    assert_eq!(held.1, [(run, Ok(expected(40)))]);

    let loaded = load(&bytes).expect("load");
    assert_eq!(loaded.project().id(), store.project().id());
    assert_eq!(content(&loaded), held, "in memory");
    assert!(loaded.project().holes().is_empty(), "{:?}", loaded.project().holes());
    let opened = open_as_file(&root.path().join("saved.wwt"), &bytes).expect("open the file");
    assert_eq!(content(&opened), held, "in a file");
}

#[test]
fn a_file_a_store_wrote_opens_from_its_bytes_and_saves_as_a_spill_writes_it() {
    let root = tempfile::tempdir().expect("scratch");
    let path = root.path().join("written.wwt");
    let store = Store::open(&path, StoreOptions::deterministic()).expect("create");
    crate::check::marker(&store, "in the file");
    let mut w = begin(&store);
    push(&mut w, 0..50).expect("push");
    w.close(CloseAs::Closed).expect("close");
    let held = content(&store);
    store.close().expect("close the store");

    let loaded = load(&std::fs::read(&path).expect("read")).expect("load");
    assert_eq!(content(&loaded), held);
    let saved = save(&loaded);
    let spilled = root.path().join("spilled.wwt");
    loaded.spill(&spilled).expect("spill");
    let spilled = std::fs::read(&spilled).expect("read");
    assert!(spilled.starts_with(&saved), "a spill copies the bytes saved, then closes the piece");
}

#[test]
fn a_run_is_written_on_after_a_save_and_recovered_in_the_bytes() {
    let root = tempfile::tempdir().expect("scratch");
    let store = kept(BOUND_BYTES);
    let mut w = begin(&store);
    let run = w.id();
    push(&mut w, 0..40).expect("push");
    w.seal_all().expect("seal");
    let bytes = save(&store);
    push(&mut w, 40..80).expect("push after the save");
    w.close(CloseAs::Closed).expect("close");
    assert_eq!(starts_of(&store, run), expected(80), "the store goes on");

    let loaded = load(&bytes).expect("load");
    assert_eq!(starts_of(&loaded, run), expected(40), "sealed before the save");
    let opened = open_as_file(&root.path().join("saved.wwt"), &bytes).expect("open the file");
    assert_eq!(content(&loaded), content(&opened), "recovered as in a file");
    assert_eq!(loaded.project().holes().len(), opened.project().holes().len());

    // the loaded store is written on, saved and loaded again
    let mut w = common::W::new(loaded.reopen(run, eventfull_store::RunOptions::deterministic()).expect("reopen"));
    let h = w.track_number(id(&notes())).and_then(|n| w.events(n)).expect("the notes track's handle again");
    w.events.insert(2, h);
    push(&mut w, 40..60).expect("push after the load");
    w.close(CloseAs::Closed).expect("close");
    let mut other = begin_as(&loaded, 1);
    push(&mut other, 0..10).expect("push a new run");
    let second = other.id();
    other.close(CloseAs::Closed).expect("close");
    let again = load(&save(&loaded)).expect("load again");
    assert_eq!(starts_of(&again, run), expected(60));
    assert_eq!(starts_of(&again, second), expected(10));
    assert_eq!(content(&again), content(&loaded));
}

#[test]
fn calls_before_a_save_are_undone_in_both_stores() {
    let store = kept(BOUND_BYTES);
    let mut w = begin(&store);
    let run = w.id();
    push(&mut w, 0..10).expect("push");
    w.close(CloseAs::Closed).expect("close");
    let before = store.project().state().puts;
    store.put(run, &[id(&notes())], None, Aborted::Refuse).expect("put");
    let shown = store.project().state().puts;
    assert_ne!(shown, before, "the put shows");

    let loaded = load(&save(&store)).expect("load");
    assert_eq!(loaded.project().state().puts, shown);
    for s in [&store, &loaded] {
        s.project().undo().expect("undo the put");
        assert_eq!(s.project().state().puts, before);
    }
    let again = load(&save(&loaded)).expect("load again");
    again.project().redo().expect("redo the put");
    assert_eq!(again.project().state().puts, shown);
}

/// A store that drops its oldest pieces is saved with what it holds, and a store of the bytes drops on.
#[test]
fn a_dropping_store_goes_on_dropping_from_its_bytes() {
    let bound = MemoryBound::dropping(MEMORY_BYTES_MIN);
    let store = Store::memory(StoreOptions::deterministic(), bound).expect("memory");
    let mut w = begin(&store);
    let run = w.id();
    let mut n = 0;
    while store.evicted(run, id(&notes())).is_empty() {
        assert!(n < 1_000_000, "nothing dropped after {n} items");
        push(&mut w, n..n + 256).expect("push");
        w.seal_all().expect("seal");
        n += 256;
    }
    w.close(CloseAs::Closed).expect("close");
    let bytes = save(&store);
    let loaded = Store::from_file_bytes(&bytes, StoreOptions::deterministic(), bound).expect("load");
    assert_eq!(content(&loaded), content(&store));

    let dropped = loaded.evicted(run, id(&notes()));
    let mut other = begin_as(&loaded, 1);
    let mut m = 0;
    while loaded.evicted(run, id(&notes())) == dropped {
        assert!(m < 1_000_000, "nothing of the loaded pieces dropped after {m} items");
        push(&mut other, m..m + 256).expect("push");
        other.seal_all().expect("seal");
        m += 256;
    }
    let left = starts_of(&loaded, run);
    let last = loaded.evicted(run, id(&notes())).last().map(|e| e.span.end()).expect("an eviction");
    assert!(left.iter().all(|s| Tick(*s) >= last), "what is left starts after what was dropped");
    other.close(CloseAs::Closed).expect("close");
}

/// A file cut anywhere opens to what an open of the cut file gives, or is refused where that is.
#[test]
fn a_cut_file_opens_as_the_cut_file_does_or_is_refused() {
    let root = tempfile::tempdir().expect("scratch");
    let (store, _) = small();
    let bytes = save(&store);
    let (mut opened, mut refused) = (0, 0);
    // every length near the start, where the heads lie, then a stride of no alignment
    for len in (0..600).chain((600..bytes.len()).step_by(97)) {
        let cut = &bytes[..len];
        match load(cut) {
            Ok(loaded) => {
                let path = root.path().join(format!("{len}.wwt"));
                let file = open_as_file(&path, cut).unwrap_or_else(|e| panic!("cut at {len}, only the bytes open: {e}"));
                assert_eq!(content(&loaded), content(&file), "cut at {len}");
                opened += 1;
            }
            Err(e) => {
                assert!(!e.to_string().is_empty(), "cut at {len}");
                refused += 1;
            }
        }
    }
    assert!(opened > 0 && refused > 0, "{opened} opened, {refused} refused");
    assert_eq!(crate::file_bytes::refused(load(&[])), Refused::NotAProject);
}

#[test]
fn broken_bytes_never_panic() {
    let (store, run) = small();
    let bytes = save(&store);
    let garbage: Vec<u8> = (0..4096u32).map(|i| i.wrapping_mul(2_654_435_761).to_le_bytes()[3]).collect();
    assert!(load(&garbage).is_err(), "garbage");
    assert!(load(&[&garbage, &bytes[..]].concat()).is_err(), "a project after garbage");
    for at in (0..bytes.len()).step_by(61) {
        let mut broken = bytes.clone();
        broken[at] ^= 0x55;
        // refused, or opened with what the damage left; a read of it is damage or an error, never a panic
        if let Ok(loaded) = load(&broken)
            && let Ok(r) = loaded.read_run(run)
        {
            drop(r.chain_of(id(&notes())).items(id(&notes()), None));
        }
    }
}

#[test]
fn bytes_above_the_bound_are_refused() {
    let store = kept(BOUND_BYTES);
    let mut w = begin(&store);
    push(&mut w, 0..50_000).expect("push");
    w.close(CloseAs::Closed).expect("close");
    let bytes = save(&store);
    let len = bytes.len() as u64;
    assert!(len > MEMORY_BYTES_MIN, "{len}");
    let bound = |max| Store::from_file_bytes(&bytes, StoreOptions::deterministic(), MemoryBound::keeping(max, max));
    assert_eq!(refused(bound(len - 1)), Refused::AboveMemoryBound { bytes: len, bytes_max: len - 1 });
    assert_eq!(refused(bound(1)), Refused::MemoryBoundTooSmall { bytes_max: 1 });
    bound(len).expect("at the bound");
}

crate::common::on_both_layouts! {
fn a_project_with_stream_files_is_refused_until_they_are_pruned() {
    let root = tempfile::tempdir().expect("scratch");
    let path = root.path().join("streams.wwt");
    let bytes_of = |change: &dyn Fn(&Store)| {
        let store = Store::open(&path, StoreOptions::deterministic()).expect("open");
        change(&store);
        store.close().expect("close the store");
        std::fs::read(&path).expect("read")
    };
    let run = std::cell::Cell::new(None);
    let bytes = bytes_of(&|s| run.set(Some(crate::prune::write(s, 1))));
    let run = run.get().expect("a run");
    match load(&bytes) {
        Err(StoreError::Runs(RunRefused::StreamFile { run: of, track })) => {
            assert_eq!(of, run);
            assert!([id(&volts()), id(&packets())].contains(&track), "{track:?}");
        }
        other => panic!("not refused by its stream file: {other:?}"),
    }
    let bytes = bytes_of(&|s| {
        for track in [volts(), packets()] {
            s.prune_track(run, id(&track)).expect("prune");
        }
    });
    let loaded = load(&bytes).expect("no samples beside the file");
    let r = loaded.read_run(run).expect("read");
    assert!(r.chain_of(id(&volts())).is_pruned(), "its head is kept in the bytes");
    assert_eq!(starts_of(&loaded, run).len(), 100);
}
}

#[test]
fn a_project_on_a_base_not_found_is_refused() {
    let (base, over) = (tempfile::tempdir().expect("scratch"), tempfile::tempdir().expect("scratch"));
    let base_path = common::project_path(base.path());
    let store = Store::open(&base_path, StoreOptions::deterministic()).expect("create the base");
    let id = store.project().id();
    store.close().expect("close the base");
    let path = common::project_path(over.path());
    let base = crate::overlay::base_read(base.path());
    Store::open_on(&path, StoreOptions::deterministic(), base).expect("create").close().expect("close");
    match load(&std::fs::read(&path).expect("read")) {
        Err(StoreError::Reference(ReferenceError::Missing { project, .. })) => assert_eq!(project, id),
        other => panic!("not a missing base: {other:?}"),
    }
}

#[test]
fn a_store_of_a_file_and_a_writer_that_fails_are_errors() {
    let root = tempfile::tempdir().expect("scratch");
    let file = Store::open(&common::project_path(root.path()), StoreOptions::deterministic()).expect("create");
    let of_file = file.write_file_bytes(&mut Vec::new());
    assert!(matches!(of_file, Err(StoreError::Refused(Refused::Layout { .. }))), "{of_file:?}");
    let (store, run) = small();
    let mut room = [0u8; 100];
    let mut short = &mut room[..];
    let full = store.write_file_bytes(&mut short);
    assert!(matches!(full, Err(StoreError::Output(_))), "{full:?}");
    assert_eq!(starts_of(&store, run), expected(40), "the store is as before");
}
