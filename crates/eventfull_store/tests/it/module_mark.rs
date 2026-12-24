//! The mark of a run that a module made: it stays with the run and what is made of it (FEED-7).

use eventfull_core::{EventsDef, RunId, StoreNote};
use eventfull_store::{CloseAs, MemoryBound, Store, StoreOptions, StoreWriter};
use eventfull_time::Tick;

use crate::common;
use crate::live::options;

fn begin(store: &Store) -> StoreWriter {
    let mut w = store.begin_run(&common::run_record(1), options(1, 0)).expect("begin");
    w.add_clock(&common::clock(common::HOST, "host")).expect("clock");
    w
}

fn marked(store: &Store, run: RunId) -> bool {
    store.described(run).expect("reads").by_module()
}

#[test]
fn a_run_is_a_modules_only_when_it_says_so() {
    let store = Store::memory(StoreOptions::deterministic(), MemoryBound::default()).expect("a store");
    let w = begin(&store);
    assert!(!marked(&store, w.id()));
    w.mark_by_module().expect("marks");
    w.mark_by_module().expect("again");
    let notes = store.described(w.id()).expect("reads").notes.clone();
    assert_eq!(notes, [StoreNote::ByModule], "once");
}

#[test]
fn the_mark_of_a_module_survives_a_crash_and_a_reopening() {
    let dir = tempfile::tempdir().expect("scratch");
    let path = common::project_path(dir.path());
    let store = Store::open(&path, StoreOptions::deterministic()).expect("open");
    let w = begin(&store);
    let run = w.id();
    w.mark_by_module().expect("marks");
    // no close
    drop(w);
    drop(store);
    let store = Store::open(&path, StoreOptions::deterministic()).expect("recovers");
    assert!(marked(&store, run));
}

/// Late items go to a backfill run, and a straighten makes a third run of the two: both take the maps of the first.
#[test]
fn the_mark_of_a_module_goes_to_every_run_made_of_its_run() {
    for mark_first in [true, false] {
        let dir = tempfile::tempdir().expect("scratch");
        let store = Store::open(&common::project_path(dir.path()), StoreOptions::deterministic()).expect("open");
        let mut w = begin(&store);
        let run = w.id();
        if mark_first {
            w.mark_by_module().expect("marks");
        }
        let mut items = w.add_events_track(&common::track(1, 1, "link.rx", "a", EventsDef::INSTANTS)).expect("track");
        for at in [100, 10] {
            items.push(Tick(at), Tick(at), 0, &[1]).expect("push");
        }
        if !mark_first {
            w.mark_by_module().expect("marks");
        }
        drop(items);
        let backfill = w.close(CloseAs::Closed).expect("closes").backfill.expect("the late item is there").id;
        assert!(marked(&store, backfill), "the backfill run");
        let straight = store.straighten(run).expect("straightens").expect("there was a late item").run;
        assert!(marked(&store, straight), "the straightened run");
    }
}
