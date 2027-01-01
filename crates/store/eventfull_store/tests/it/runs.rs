//! Runs as a store holds them: run records, run ids, the puts that show them, deletion.

use eventfull_core::{ClockSpan, EventsDef, InputReadOwned, RunId, RunRecordOwned, TrackIdentityOwned, TrackReadOwned};
use eventfull_store::{Aborted, CloseAs, RunOptions, RunRefused, Store, StoreError, StoreOptions};
use eventfull_time::{Tick, TickSpan};

use crate::common::on_both;
use crate::common::{self, HOST};
use crate::live::{options, track_id};

fn open(at: &common::At) -> common::Opened {
    at.store(StoreOptions::deterministic())
}

/// The runs the layers of `track` show, oldest first.
fn shown(store: &Store, track: eventfull_core::TrackId) -> Vec<RunId> {
    store.layers(track).iter().map(|l| l.run).collect()
}

/// Write a finished run of `run` with one events track of a few items.
fn write(store: &Store, run: &RunRecordOwned, opts: RunOptions) -> RunId {
    let mut w = common::W::new(store.begin_run(run, opts).expect("begin"));
    w.add_clock(&common::clock(HOST, "host")).expect("clock");
    let def = common::track(1, 1, "rx", "a", EventsDef { ends: eventfull_core::Ends::Instants, flags: true });
    w.add_events_track(&def).expect("track");
    for i in 0..4i64 {
        w.push(1, Tick(i), Tick(i), 0, b"x").expect("push");
    }
    let id = w.id();
    w.close(CloseAs::Closed).expect("close");
    id
}

fn refused(e: StoreError) -> RunRefused {
    match e {
        StoreError::Runs(r) => r,
        other => panic!("not a refusal of the runs: {other}"),
    }
}

/// A run that read track 1 of `input` over ticks 0 to 10.
fn reading(seed: u64, input: RunId) -> RunRecordOwned {
    let mut run = common::run_record(seed);
    run.inputs.push(InputReadOwned {
        run: input,
        tracks: vec![TrackReadOwned {
            identity: TrackIdentityOwned::new(7, [("input".into(), "a".into())]).expect("unique names"),
            range: Some(ClockSpan {
                clock: HOST,
                span: TickSpan::new(Tick(0), Tick(10)).expect("ordered"),
            }),
        }],
        last_close: None,
    });
    run
}

on_both! {
fn a_rerun_adds_a_run_and_puts_it_over(b) {
    let root = common::At::new(b);
    let store = open(&root);
    let run = common::run_record(1);
    let first = write(&store, &run, RunOptions { nonce: 1, ..options(4, 0) });
    assert_eq!(store.set_current(first).expect("current"), [track_id()]);
    assert_eq!(shown(&store, track_id()), [first]);
    let rerun = write(&store, &run, RunOptions { nonce: 2, ..options(4, 0) });
    assert_ne!(rerun, first, "a rerun is a run of its own");
    assert_eq!(rerun.record, first.record, "of the same run record");
    store.set_current(rerun).expect("current");
    assert_eq!(shown(&store, track_id()).last(), Some(&rerun));
    assert!(store.read_run(first).is_ok(), "the first run is still there");
    // the next open reads the same puts from the project file
    store.close().expect("close");
    let store = open(&root);
    assert_eq!(shown(&store, track_id()).last(), Some(&rerun));
    store.set_current(first).expect("current");
    assert_eq!(shown(&store, track_id()).last(), Some(&first), "the newest put on top");
}
}

on_both! {
fn a_live_run_is_put_over_an_older_one(b) {
    let root = common::At::new(b);
    let store = open(&root);
    let old = write(&store, &common::run_record(1), options(4, 0));
    let mut w = common::W::new(store.begin_run(&common::run_record(2), options(4, 0)).expect("begin"));
    w.add_clock(&common::clock(HOST, "host")).expect("clock");
    w.add_events_track(&common::track(1, 1, "rx", "a", EventsDef { ends: eventfull_core::Ends::Instants, flags: true }))
        .expect("track");
    let live = w.id();
    store.put(old, &[track_id()], None, Aborted::Refuse).expect("put");
    store.put(live, &[track_id()], None, Aborted::Refuse).expect("a live run is shown");
    assert_eq!(shown(&store, track_id()).last(), Some(&live));
    assert!(store.delete_run(live).is_err(), "a put shows it");
    w.close(CloseAs::Closed).expect("close");
}
}

on_both! {
fn a_put_shows_only_runs_that_read(b) {
    let root = common::At::new(b);
    let store = open(&root);
    let nowhere = RunId { record: [9; 16], nonce: 9 };
    assert_eq!(
        refused(store.put(nowhere, &[track_id()], None, Aborted::Refuse).expect_err("none")),
        RunRefused::NotFound { run: nowhere }
    );
    let a = write(&store, &common::run_record(1), options(4, 0));
    let other = eventfull_core::TrackId(77);
    assert_eq!(
        refused(store.put(a, &[other], None, Aborted::Refuse).expect_err("no such track")),
        RunRefused::NoTrack { run: a, track: other }
    );
    store.delete_run(a).expect("delete");
    assert_eq!(
        refused(store.put(a, &[track_id()], None, Aborted::Refuse).expect_err("deleted")),
        RunRefused::Deleted { run: a }
    );
    store.restore_run(a).expect("restore");
    store.put(a, &[track_id()], None, Aborted::Refuse).expect("shown again");
    assert_eq!(shown(&store, track_id()), [a], "no refused call put anything");
}
}

on_both! {
fn ids_differ_between_machines_unless_deterministic(b) {
    let roots = [common::At::new(b), common::At::new(b)];
    let stores: Vec<common::Opened> = roots.iter().map(open).collect();
    let run = common::run_record(5);
    let live: Vec<RunId> = stores.iter().map(|s| write(s, &run, RunOptions { chunk_items: 4, ..RunOptions::live() })).collect();
    assert_ne!(live[0], live[1], "two machines, two ids");
    assert_eq!(live[0].record, live[1].record);
    let det: Vec<RunId> = stores.iter().map(|s| write(s, &run, options(4, 0))).collect();
    assert_eq!(det[0], det[1], "seeded runs share their id");
    assert_eq!(det[0].nonce, 0);
}
}

on_both! {
fn the_run_record_lists_each_track_read_with_its_range(b) {
    let root = common::At::new(b);
    let store = open(&root);
    let input = write(&store, &common::run_record(1), options(4, 0));
    let run = reading(2, input);
    let id = write(&store, &run, options(4, 0));
    let back = store.run_record(id).expect("run record");
    assert_eq!(back, run);
    let read = &back.inputs[0].tracks[0];
    assert_eq!(read.identity.dimensions[0].value, "a");
    assert_eq!(read.range.map(|r| r.span), TickSpan::new(Tick(0), Tick(10)));
}
}

crate::common::on_both_layouts! {
fn a_put_shows_no_aborted_or_partial_run_unless_allowed() {
    let root = common::At::file();
    let store = open(&root);
    let mut w = common::W::new(store.begin_run(&common::run_record(1), options(4, 0)).expect("begin"));
    w.add_clock(&common::clock(HOST, "host")).expect("clock");
    w.add_events_track(&common::track(1, 1, "rx", "a", EventsDef::INSTANTS)).expect("track");
    w.push(1, Tick(0), Tick(0), 0, b"x").expect("push");
    let aborted = w.id();
    w.close(CloseAs::Aborted { why: "cable pulled" }).expect("close");
    assert_eq!(refused(store.set_current(aborted).expect_err("aborted")), RunRefused::Aborted { run: aborted });
    store.put(aborted, &[track_id()], None, Aborted::Allow).expect("allowed");
    // a run whose stream file is gone is not whole
    let mut w = common::W::new(store.begin_run(&common::run_record(2), options(4, 0)).expect("begin"));
    w.add_clock(&common::clock(HOST, "host")).expect("clock");
    let volts = crate::series::voltage();
    w.chain = crate::common::own_series();
    w.add_series_track(
        &volts,
        Tick(crate::series::V_START),
        eventfull_store::default_codec(ww_tape::ElementDesc::of(ww_tape::Element::I32)),
    )
    .expect("series");
    w.push_samples(10, &crate::series::wave_i32(100, 1)).expect("samples");
    let partial = w.id();
    let stream = common::stream_path(root.path(), partial, crate::series::id(&volts));
    w.close(CloseAs::Closed).expect("close");
    std::fs::remove_file(stream).expect("lose the stream file");
    assert_eq!(refused(store.set_current(partial).expect_err("not whole")), RunRefused::Unreadable { run: partial });
}
}

on_both! {
fn a_snapshot_holds_a_run_written_in_this_process(b) {
    let root = common::At::new(b);
    let store = open(&root);
    let mut w = common::W::new(store.begin_run(&common::run_record(1), options(4, 0)).expect("begin"));
    w.add_clock(&common::clock(HOST, "host")).expect("clock");
    w.add_events_track(&common::track(1, 1, "rx", "a", EventsDef::INSTANTS)).expect("track");
    w.push(1, Tick(0), Tick(0), 0, b"x").expect("push");
    let id = w.id();
    let snap = store.snapshot().expect("snapshot");
    assert!(snap.runs.contains_key(&id));
    w.close(CloseAs::Closed).expect("close");
    assert!(snap.runs.contains_key(&id), "a snapshot keeps what it holds");
}
}

on_both! {
fn a_deleted_input_is_refused_at_begin(b) {
    let root = common::At::new(b);
    let store = open(&root);
    let a = write(&store, &common::run_record(1), options(4, 0));
    store.delete_run(a).expect("delete");
    let Err(e) = store.begin_run(&reading(3, a), options(4, 0)) else {
        panic!("a deleted input")
    };
    assert_eq!(refused(e), RunRefused::Deleted { run: a });
    // one this project never held is lineage only
    let elsewhere = RunId { record: [3; 16], nonce: 3 };
    write(&store, &reading(4, elsewhere), options(4, 0));
}
}

/// Runs written one after another in one open store: more than the mux holds items for later pieces.
const RUNS: u32 = 1100;

on_both! {
/// A store kept open writes any number of runs one after another (CORE-205): an ended run leaves nothing held for
/// later pieces, and each reads with its own run record.
fn a_store_kept_open_writes_more_runs_than_the_mux_holds_items(b) {
    const { assert!(RUNS as usize > ww_tape_mux::HELD_ITEMS_MAX, "past the mux's cap") };
    let root = common::At::new(b);
    let store = open(&root);
    let record = |i: u32| common::run_record(u64::from(i));
    let ids: Vec<RunId> = (0..RUNS).map(|i| write(&store, &record(i), options(4, 0))).collect();
    for i in [0, RUNS / 2, RUNS - 1] {
        let r = store.read_run(ids[i as usize]).expect("read");
        assert_eq!(r.chain_of(track_id()).described().run, Some(record(i)), "run {i}");
    }
}
}
