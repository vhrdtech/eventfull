//! Finished unsaved runs taken off a store and held by another open of the project ([Store::take_unsaved],
//! [Store::adopt_unsaved]), and a store closed while others hold it.

use std::path::Path;

use eventfull_core::RunId;
use eventfull_store::{
    CloseAs, MEMORY_BYTES_MIN, Refused, RunRefused, Storage, Store, StoreError, StoreOptions, UNSAVED_TOTAL_BYTES_DEFAULT,
};

use crate::common;
use crate::common::W;
use crate::unsaved::{begin, file_store, options, push, run_refused, shown};

/// Unsaved run `seed` of `store`, holding `count` items and closed.
fn finished(store: &Store, seed: u64, count: i64) -> RunId {
    let mut w = begin(store, seed, Storage::unsaved());
    push(&mut w, 0..count, 8);
    w.close(CloseAs::Closed).expect("close").id
}

/// The store of the file at `path`.
fn opened(path: &Path) -> Store {
    Store::open(path, StoreOptions::deterministic()).expect("open")
}

#[test]
fn a_copy_of_the_project_holds_its_unsaved_runs_as_they_were() {
    let root = tempfile::tempdir().expect("scratch");
    let store = file_store(root.path());
    let (first, second) = (finished(&store, 1, 20), finished(&store, 2, 30));
    let (state, held) = (store.run_state(first), store.unsaved_held(first).expect("held"));
    let to = root.path().join("copy.wwt");
    store.transfer(&to).expect("copy");
    let copy = opened(&to);
    let (mut left, mut came) = (store.subscribe(), copy.subscribe());
    left.take();
    came.take();

    let taken = store.take_unsaved();
    assert_eq!(taken.ids(), [first, second].into());
    assert!(!store.has_unsaved(), "the store holds them no more");
    assert_eq!(shown(&store), (vec![], vec![]));
    assert_eq!(store.unsaved_total().expect("total").0, 0, "nor their memory");
    assert!(!left.take().is_empty(), "its subscriber hears it");
    assert_eq!(copy.adopt_unsaved(taken).expect("adopt"), [first, second].into());
    assert!(!came.take().is_empty(), "as does the copy's");
    store.close().expect("close the first");

    assert_eq!(shown(&copy).0, (0..30).collect::<Vec<_>>(), "read through the copy");
    assert_eq!(
        copy.layers(crate::live::track_id()).iter().map(|l| l.run).collect::<Vec<_>>(),
        [first, second],
        "in their order"
    );
    assert_eq!(copy.run_state(first), state);
    assert_eq!(copy.run_record(first).expect("record"), common::run_record(1));
    assert_eq!(copy.unsaved_held(first).expect("held"), held);
    assert!(copy.project().state().runs.is_empty(), "nothing of them in its file");
    copy.save_run(first).expect("saved from the copy");
    copy.close().expect("close");
    let again = opened(&to);
    assert_eq!(shown(&again).0, (0..20).collect::<Vec<_>>(), "read back from its file");
    again.close().expect("close");
}

#[test]
fn a_run_written_and_one_that_reads_it_stay() {
    let root = tempfile::tempdir().expect("scratch");
    let store = file_store(root.path());
    let done = finished(&store, 1, 4);
    let written = begin(&store, 2, Storage::unsaved());
    let mut record = common::run_record(3);
    record
        .inputs
        .push(eventfull_core::InputReadOwned { run: written.id(), tracks: vec![], last_close: None });
    let reader = store.begin_run(&record, options(Storage::unsaved())).expect("begin");
    let reader = W::new(reader).close(CloseAs::Closed).expect("close").id;
    assert_eq!(store.take_unsaved().ids(), [done].into());
    assert_eq!(store.unsaved_runs(), [written.id(), reader].into());
    drop(written);
    store.close().expect("close");
}

#[test]
fn a_store_refuses_runs_it_holds_and_runs_that_read_what_it_does_not() {
    let root = tempfile::tempdir().expect("scratch");
    let store = file_store(root.path());
    let input = begin(&store, 1, Storage::Saved).close(CloseAs::Closed).expect("close").id;
    let mut record = common::run_record(2);
    record.inputs.push(eventfull_core::InputReadOwned { run: input, tracks: vec![], last_close: None });
    let read = |store: &Store| {
        let w = store.begin_run(&record, options(Storage::unsaved())).expect("begin");
        W::new(w).close(CloseAs::Closed).expect("close").id
    };
    let run = read(&store);
    let other = opened(&root.path().join("other.wwt"));
    let refused = other.adopt_unsaved(store.take_unsaved());
    assert_eq!(run_refused(refused), Some(RunRefused::NotFound { run: input }), "another project lacks the input");
    assert!(!other.has_unsaved());
    assert_eq!(read(&store), run, "taken, so it is begun again");
    let taken = store.take_unsaved();
    assert_eq!(read(&store), run);
    let refused = store.adopt_unsaved(taken);
    assert!(matches!(refused, Err(StoreError::Refused(Refused::Exists))), "{refused:?}");
    assert_eq!(store.unsaved_runs(), [run].into(), "the run held stays");
    other.close().expect("close");
    store.close().expect("close");
}

#[test]
fn a_run_adopted_counts_into_the_stores_own_bound() {
    let root = tempfile::tempdir().expect("scratch");
    let store = file_store(root.path());
    let mut w = begin(&store, 1, Storage::Unsaved { bytes_max: UNSAVED_TOTAL_BYTES_DEFAULT });
    let mut t = 0;
    while store.unsaved_held(w.id()).expect("held").bytes < 3 * MEMORY_BYTES_MIN {
        push(&mut w, t..t + 256, 512);
        t += 256;
    }
    let run = w.close(CloseAs::Closed).expect("close").id;
    let before = store.unsaved_held(run).expect("held");
    assert_eq!(before.dropped_pieces, 0, "{before:?}");
    let other = opened(&root.path().join("other.wwt"));
    other.set_unsaved_total_bytes_max(2 * MEMORY_BYTES_MIN).expect("bound");
    other.adopt_unsaved(store.take_unsaved()).expect("adopt");
    let after = other.unsaved_held(run).expect("held");
    assert!(after.dropped_pieces > 0, "its oldest pieces went: {after:?}");
    assert_eq!(other.unsaved_total().expect("total").0, after.bytes);
    other.close().expect("close");
    store.close().expect("close");
}

#[test]
fn a_closed_store_lets_go_of_its_file_though_others_hold_it() {
    let root = tempfile::tempdir().expect("scratch");
    let store = std::sync::Arc::new(file_store(root.path()));
    let run = begin(&store, 1, Storage::Saved).close(CloseAs::Closed).expect("close").id;
    let holder = std::sync::Arc::clone(&store);
    store.close().expect("close");
    let again = file_store(root.path());
    assert!(!again.is_read_only(), "opened to write");
    let refused = holder.begin_run(&common::run_record(2), options(Storage::Saved)).map(|w| w.id());
    assert!(matches!(refused, Err(StoreError::Refused(Refused::ProjectClosed))), "{refused:?}");
    assert!(holder.run_state(run).is_some(), "what it held is still told");
    again.close().expect("close");
}
