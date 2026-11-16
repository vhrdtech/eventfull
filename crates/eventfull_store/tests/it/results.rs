//! Results as a store holds them: run records, result ids, current pointers, deletion and gc.

use eventfull_core::{ClockSpan, EventsDef, InputReadOwned, Layer, ResultId, RunRecordOwned, TrackIdentityOwned, TrackReadOwned};
use eventfull_store::{GcReport, Kept, ResultOptions, ResultRefused, Store, StoreError, StoreOptions, StoreRoots};
use eventfull_time::{Tick, TickSpan};

use crate::common::{self, HOST};
use crate::live::{options, track_id};

fn session(n: u64) -> StoreOptions {
    StoreOptions { session: Some(n), ..StoreOptions::deterministic() }
}

/// Write a finished result of `run` with one events track of a few items.
fn write(store: &Store, run: &RunRecordOwned, opts: ResultOptions) -> ResultId {
    let mut w = common::W::new(store.begin_result(run, opts).expect("begin"));
    w.add_clock(&common::clock(HOST, "host")).expect("clock");
    let def = common::track(1, 1, "rx", "a", EventsDef { ends: eventfull_core::Ends::Instants, flags: true });
    w.add_events_track(&def).expect("track");
    for i in 0..4i64 {
        w.push(1, Tick(i), Tick(i), 0, b"x").expect("push");
    }
    let id = w.dir().id();
    w.finish().expect("finish");
    id
}

fn refused(e: StoreError) -> ResultRefused {
    match e {
        StoreError::Results(r) => r,
        other => panic!("not a refusal of the results: {other}"),
    }
}

/// A run that read track 1 of `input` over ticks 0 to 10.
fn reading(seed: u64, input: ResultId) -> RunRecordOwned {
    let mut run = common::run_record(seed);
    run.inputs.push(InputReadOwned {
        result: input,
        tracks: vec![TrackReadOwned {
            identity: TrackIdentityOwned::new(7, [("input".into(), "a".into())]).expect("unique names"),
            range: Some(ClockSpan {
                clock: HOST,
                span: TickSpan::new(Tick(0), Tick(10)).expect("ordered"),
            }),
        }],
    });
    run
}

#[test]
fn a_rerun_adds_a_result_and_moves_the_pointer() {
    let root = tempfile::tempdir().expect("scratch");
    let store = Store::open(StoreRoots::one(root.path()), session(1)).expect("open");
    let run = common::run_record(1);
    let first = write(&store, &run, ResultOptions { nonce: 1, ..options(4, 0) });
    assert_eq!(store.set_current(first).expect("current"), [track_id()]);
    assert_eq!(store.pointer(track_id()).expect("pointer"), [Layer { result: first, range: None }]);
    let rerun = write(&store, &run, ResultOptions { nonce: 2, ..options(4, 0) });
    assert_ne!(rerun, first, "a rerun is a result of its own");
    assert_eq!(rerun.record, first.record, "of the same run record");
    store.set_current(rerun).expect("current");
    assert_eq!(store.pointer(track_id()).expect("pointer"), [Layer { result: rerun, range: None }]);
    assert!(store.read_result(first).is_ok(), "the first result is still there");
    let snap = store.snapshot().expect("snapshot");
    assert_eq!(snap.layers(track_id()), [Layer { result: rerun, range: None }]);
    // another session reads the same pointer from the journal
    let other = Store::open(StoreRoots::one(root.path()), session(2)).expect("open");
    assert_eq!(other.pointer(track_id()).expect("pointer"), [Layer { result: rerun, range: None }]);
    // the later setter wins, whichever session it is
    other.set_current(first).expect("current");
    assert_eq!(store.pointer(track_id()).expect("pointer"), [Layer { result: first, range: None }]);
}

#[test]
fn a_live_result_is_layered_over_an_older_one() {
    let root = tempfile::tempdir().expect("scratch");
    let store = Store::open(StoreRoots::one(root.path()), session(1)).expect("open");
    let old = write(&store, &common::run_record(1), options(4, 0));
    let mut w = common::W::new(store.begin_result(&common::run_record(2), options(4, 0)).expect("begin"));
    w.add_clock(&common::clock(HOST, "host")).expect("clock");
    w.add_events_track(&common::track(1, 1, "rx", "a", EventsDef { ends: eventfull_core::Ends::Instants, flags: true }))
        .expect("track");
    let live = w.dir().id();
    let layers = [Layer { result: old, range: None }, Layer { result: live, range: None }];
    store.set_pointer(&[track_id()], &layers).expect("a live result reads");
    assert_eq!(store.pointer(track_id()).expect("pointer"), layers);
    assert_eq!(refused(store.delete(live).expect_err("written")), ResultRefused::Writing { result: live });
    w.finish().expect("finish");
}

#[test]
fn a_pointer_names_only_results_that_read() {
    let root = tempfile::tempdir().expect("scratch");
    let store = Store::open(StoreRoots::one(root.path()), session(1)).expect("open");
    let nowhere = ResultId { record: [9; 16], nonce: 9 };
    let layer = |result| [Layer { result, range: None }];
    assert_eq!(
        refused(store.set_pointer(&[track_id()], &layer(nowhere)).expect_err("none")),
        ResultRefused::NotFound { result: nowhere }
    );
    let a = write(&store, &common::run_record(1), options(4, 0));
    let other = eventfull_core::TrackId(77);
    assert_eq!(
        refused(store.set_pointer(&[other], &layer(a)).expect_err("no such track")),
        ResultRefused::NoTrack { result: a, track: other }
    );
    store.delete(a).expect("delete");
    assert_eq!(
        refused(store.set_pointer(&[track_id()], &layer(a)).expect_err("deleted")),
        ResultRefused::Deleted { result: a }
    );
    // a result whose run record is in no chain doesn't read
    let empty = ResultId { record: [8; 16], nonce: 0 };
    std::fs::create_dir(root.path().join(eventfull_store::layout::result_dir_name(&empty))).expect("folder");
    assert_eq!(
        refused(store.set_pointer(&[track_id()], &layer(empty)).expect_err("empty")),
        ResultRefused::Unreadable { result: empty }
    );
    assert!(store.pointers().expect("pointers").is_empty(), "no refused call set anything");
}

#[test]
fn ids_differ_between_machines_unless_deterministic() {
    let roots = [tempfile::tempdir().expect("scratch"), tempfile::tempdir().expect("scratch")];
    let stores: Vec<Store> = roots
        .iter()
        .map(|r| Store::open(StoreRoots::one(r.path()), StoreOptions::default()).expect("open"))
        .collect();
    let run = common::run_record(5);
    let live: Vec<ResultId> = stores
        .iter()
        .map(|s| write(s, &run, ResultOptions { chunk_items: 4, ..ResultOptions::live() }))
        .collect();
    assert_ne!(live[0], live[1], "two machines, two ids");
    assert_eq!(live[0].record, live[1].record);
    let det: Vec<ResultId> = stores.iter().map(|s| write(s, &run, options(4, 0))).collect();
    assert_eq!(det[0], det[1], "seeded runs share their id");
    assert_eq!(det[0].nonce, 0);
}

#[test]
fn the_run_record_lists_each_track_read_with_its_range() {
    let root = tempfile::tempdir().expect("scratch");
    let store = Store::open(StoreRoots::one(root.path()), session(1)).expect("open");
    let input = write(&store, &common::run_record(1), options(4, 0));
    let run = reading(2, input);
    let id = write(&store, &run, options(4, 0));
    let back = store.run_record(id).expect("run record");
    assert_eq!(back, run);
    let read = &back.inputs[0].tracks[0];
    assert_eq!(read.identity.dimensions[0].value, "a");
    assert_eq!(read.range.map(|r| r.span), TickSpan::new(Tick(0), Tick(10)));
}

#[test]
fn gc_refuses_a_referenced_result() {
    let root = tempfile::tempdir().expect("scratch");
    let store = Store::open(StoreRoots::one(root.path()), session(1)).expect("open");
    let input = write(&store, &common::run_record(1), options(4, 0));
    store.set_current(input).expect("current");
    assert_eq!(
        refused(store.delete(input).expect_err("pointed")),
        ResultRefused::Pointed { result: input, track: track_id() }
    );
    let derived = write(&store, &reading(2, input), options(4, 0));
    store.set_current(derived).expect("the pointer moves on");
    assert_eq!(
        refused(store.delete(input).expect_err("an input")),
        ResultRefused::Input { result: input, by: derived }
    );
    // a result naming it, written after it was deleted, keeps it too
    let lone = write(&store, &common::run_record(3), options(4, 0));
    store.delete(lone).expect("delete");
    let late = write(&store, &reading(4, lone), options(4, 0));
    assert_eq!(
        store.gc().expect("gc"),
        GcReport { collected: vec![], kept: vec![(lone, Kept::Input { by: late })] }
    );
    store.delete(late).expect("delete");
    let report = store.gc().expect("gc");
    let mut both = vec![lone, late];
    both.sort();
    assert_eq!(report, GcReport { collected: both, kept: vec![] });
    assert!(!root.path().join(eventfull_store::layout::result_dir_name(&lone)).exists(), "its files are gone");
    assert_eq!(refused(store.read_result(lone).expect_err("gone")), ResultRefused::NotFound { result: lone });
    assert_eq!(store.gc().expect("again"), GcReport::default(), "nothing left to do");
    let journal = store.journal().expect("journal");
    assert!(
        journal.sessions[&1]
            .iter()
            .any(|e| e.kind == eventfull_core::JournalKindOwned::Collected { results: report.collected.clone() })
    );
}

#[test]
fn gc_leaves_a_result_held_by_a_reader_in_any_session() {
    let root = tempfile::tempdir().expect("scratch");
    let store = Store::open(StoreRoots::one(root.path()), session(1)).expect("open");
    let other = Store::open(StoreRoots::one(root.path()), session(2)).expect("open");
    let a = write(&store, &common::run_record(1), options(4, 0));
    let reader = store.read_result(a).expect("read");
    store.delete(a).expect("delete");
    assert_eq!(other.gc().expect("gc").kept, [(a, Kept::Held)], "a reader in another session");
    drop(reader);
    let snap = other.snapshot().expect("snapshot");
    let held = other.hold(a).expect("hold");
    assert_eq!(store.gc().expect("gc").kept, [(a, Kept::Held)], "a hold of another session");
    drop((held, snap));
    assert_eq!(store.gc().expect("gc").collected, [a]);
    assert_eq!(refused(other.hold(a).expect_err("gone")), ResultRefused::NotFound { result: a });
}

#[test]
fn gc_takes_up_what_a_stopped_gc_and_a_gone_session_left() {
    let root = tempfile::tempdir().expect("scratch");
    let store = Store::open(StoreRoots::one(root.path()), session(1)).expect("open");
    let a = write(&store, &common::run_record(1), options(4, 0));
    let b = write(&store, &common::run_record(2), options(4, 0));
    store.delete(a).expect("delete");
    // a gc stopped with a's folder aside; b is aside too but not deleted
    for id in [a, b] {
        let name = eventfull_store::layout::result_dir_name(&id);
        std::fs::rename(root.path().join(&name), root.path().join(format!("{name}.gc"))).expect("aside");
    }
    // a session that is gone left a hold of b
    let holds = root.path().join("holds");
    std::fs::write(holds.join("00000000000000ff.lock"), b"").expect("lock file");
    let mut file = b"efholds1".to_vec();
    file.extend_from_slice(&b.record);
    file.extend_from_slice(&b.nonce.to_le_bytes());
    std::fs::write(holds.join("00000000000000ff.holds"), file).expect("hold file");
    assert_eq!(store.gc().expect("gc"), GcReport { collected: vec![a], kept: vec![] });
    assert!(store.read_result(b).is_ok(), "a result not deleted is moved back");
    assert!(!holds.join("00000000000000ff.holds").exists(), "a gone session's holds are removed");
}

#[test]
fn a_bad_hold_file_of_a_live_session_stops_gc() {
    let root = tempfile::tempdir().expect("scratch");
    let store = Store::open(StoreRoots::one(root.path()), session(1)).expect("open");
    let other = Store::open(StoreRoots::one(root.path()), session(2)).expect("open");
    std::fs::write(root.path().join("holds").join("0000000000000002.holds"), b"efholds1 cut").expect("cut");
    assert!(matches!(refused(store.gc().expect_err("bad")), ResultRefused::BadHoldFile { .. }));
    drop(other);
}

#[test]
fn a_subscriber_hears_of_pointer_changes() {
    let root = tempfile::tempdir().expect("scratch");
    let store = Store::open(StoreRoots::one(root.path()), session(1)).expect("open");
    let a = write(&store, &common::run_record(1), options(4, 0));
    let mut sub = store.subscribe();
    sub.take();
    store.set_current(a).expect("current");
    assert!(sub.take().iter().any(|c| matches!(c, eventfull_store::Change::Journal { .. })));
    assert!(!sub.take().iter().any(|c| matches!(c, eventfull_store::Change::Journal { .. })), "once");
}

#[test]
fn deterministic_stores_journal_the_same_bytes() {
    let mut bytes = Vec::new();
    for _ in 0..2 {
        let root = tempfile::tempdir().expect("scratch");
        let store = Store::open(StoreRoots::one(root.path()), session(1)).expect("open");
        let a = write(&store, &common::run_record(1), options(4, 0));
        let b = write(&store, &reading(2, a), options(4, 0));
        store.set_current(b).expect("current");
        store.set_current(a).expect("current");
        store.set_current(b).expect("current");
        store.close().expect("close");
        bytes.push(std::fs::read(root.path().join("journal").join("0000000000000001.wwt")).expect("journal"));
    }
    assert_eq!(bytes[0], bytes[1]);
}
