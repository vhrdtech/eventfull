//! Runs as a store holds them: run records, run ids, current pointers, deletion and gc.

use eventfull_core::{ClockSpan, EventsDef, InputReadOwned, RunId, RunRecordOwned, TrackIdentityOwned, TrackReadOwned};
use eventfull_store::journal::{JournalKindOwned, Layer};
use eventfull_store::{Aborted, CloseAs, GcReport, Kept, RunOptions, RunRefused, Store, StoreError, StoreOptions, StoreRoots};
use eventfull_time::{Tick, TickSpan};

use crate::common::{self, HOST};
use crate::live::{options, track_id};

fn session(n: u64) -> StoreOptions {
    StoreOptions { session: Some(n), ..StoreOptions::deterministic() }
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

#[test]
fn a_rerun_adds_a_run_and_moves_the_pointer() {
    let root = tempfile::tempdir().expect("scratch");
    let store = Store::open(StoreRoots::one(root.path()), session(1)).expect("open");
    let run = common::run_record(1);
    let first = write(&store, &run, RunOptions { nonce: 1, ..options(4, 0) });
    assert_eq!(store.set_current(first).expect("current"), [track_id()]);
    assert_eq!(store.pointer(track_id()).expect("pointer"), [Layer { run: first, range: None }]);
    let rerun = write(&store, &run, RunOptions { nonce: 2, ..options(4, 0) });
    assert_ne!(rerun, first, "a rerun is a run of its own");
    assert_eq!(rerun.record, first.record, "of the same run record");
    store.set_current(rerun).expect("current");
    assert_eq!(store.pointer(track_id()).expect("pointer"), [Layer { run: rerun, range: None }]);
    assert!(store.read_run(first).is_ok(), "the first run is still there");
    let snap = store.snapshot().expect("snapshot");
    assert_eq!(snap.layers(track_id()), [Layer { run: rerun, range: None }]);
    // another session reads the same pointer from the journal
    let other = Store::open(StoreRoots::one(root.path()), session(2)).expect("open");
    assert_eq!(other.pointer(track_id()).expect("pointer"), [Layer { run: rerun, range: None }]);
    // the later setter wins, whichever session it is
    other.set_current(first).expect("current");
    assert_eq!(store.pointer(track_id()).expect("pointer"), [Layer { run: first, range: None }]);
}

#[test]
fn a_live_run_is_layered_over_an_older_one() {
    let root = tempfile::tempdir().expect("scratch");
    let store = Store::open(StoreRoots::one(root.path()), session(1)).expect("open");
    let old = write(&store, &common::run_record(1), options(4, 0));
    let mut w = common::W::new(store.begin_run(&common::run_record(2), options(4, 0)).expect("begin"));
    w.add_clock(&common::clock(HOST, "host")).expect("clock");
    w.add_events_track(&common::track(1, 1, "rx", "a", EventsDef { ends: eventfull_core::Ends::Instants, flags: true }))
        .expect("track");
    let live = w.id();
    let layers = [Layer { run: old, range: None }, Layer { run: live, range: None }];
    store.set_pointer(&[track_id()], &layers, Aborted::Refuse).expect("a live run reads");
    assert_eq!(store.pointer(track_id()).expect("pointer"), layers);
    assert_eq!(
        refused(store.delete(live).expect_err("written")),
        RunRefused::Kept { run: live, why: Kept::Writing }
    );
    w.close(CloseAs::Closed).expect("close");
}

/// A closed run a writer outside this store reopened is kept from delete while the writer holds it.
#[test]
fn a_run_another_writer_reopened_is_not_deleted() {
    let root = tempfile::tempdir().expect("scratch");
    let store = Store::open(StoreRoots::one(root.path()), session(1)).expect("open");
    let id = write(&store, &common::run_record(1), options(4, 0));
    let mut w = eventfull_store::RunWriter::reopen(root.path(), id, options(4, 0)).expect("reopen");
    assert_eq!(refused(store.delete(id).expect_err("held")), RunRefused::Kept { run: id, why: Kept::Writing });
    w.close(CloseAs::Closed).expect("close");
    store.delete(id).expect("no writer holds it");
}

#[test]
fn a_pointer_names_only_runs_that_read() {
    let root = tempfile::tempdir().expect("scratch");
    let store = Store::open(StoreRoots::one(root.path()), session(1)).expect("open");
    let nowhere = RunId { record: [9; 16], nonce: 9 };
    let layer = |run| [Layer { run, range: None }];
    assert_eq!(
        refused(store.set_pointer(&[track_id()], &layer(nowhere), Aborted::Refuse).expect_err("none")),
        RunRefused::NotFound { run: nowhere }
    );
    let a = write(&store, &common::run_record(1), options(4, 0));
    let other = eventfull_core::TrackId(77);
    assert_eq!(
        refused(store.set_pointer(&[other], &layer(a), Aborted::Refuse).expect_err("no such track")),
        RunRefused::NoTrack { run: a, track: other }
    );
    store.delete(a).expect("delete");
    assert_eq!(
        refused(store.set_pointer(&[track_id()], &layer(a), Aborted::Refuse).expect_err("deleted")),
        RunRefused::Deleted { run: a }
    );
    // a run whose run record is in no chain doesn't read
    let empty = RunId { record: [8; 16], nonce: 0 };
    std::fs::create_dir(root.path().join(eventfull_store::layout::run_dir_name(&empty))).expect("folder");
    assert_eq!(
        refused(store.set_pointer(&[track_id()], &layer(empty), Aborted::Refuse).expect_err("empty")),
        RunRefused::Unreadable { run: empty }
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
    let live: Vec<RunId> = stores.iter().map(|s| write(s, &run, RunOptions { chunk_items: 4, ..RunOptions::live() })).collect();
    assert_ne!(live[0], live[1], "two machines, two ids");
    assert_eq!(live[0].record, live[1].record);
    let det: Vec<RunId> = stores.iter().map(|s| write(s, &run, options(4, 0))).collect();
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

/// The collected and kept runs of a gc report.
fn outcome(r: &GcReport) -> (Vec<RunId>, Vec<(RunId, Kept)>) {
    (r.collected.clone(), r.kept.clone())
}

#[test]
fn gc_refuses_a_referenced_run() {
    let root = tempfile::tempdir().expect("scratch");
    let store = Store::open(StoreRoots::one(root.path()), session(1)).expect("open");
    let input = write(&store, &common::run_record(1), options(4, 0));
    store.set_current(input).expect("current");
    assert_eq!(
        refused(store.delete(input).expect_err("pointed")),
        RunRefused::Kept { run: input, why: Kept::Pointed { track: track_id() } }
    );
    let derived = write(&store, &reading(2, input), options(4, 0));
    store.set_current(derived).expect("the pointer moves on");
    assert_eq!(
        refused(store.delete(input).expect_err("an input")),
        RunRefused::Kept { run: input, why: Kept::Input { by: derived } }
    );
    store.set_pointer(&[track_id()], &[], Aborted::Refuse).expect("cleared");
    store.delete(derived).expect("not pointed any more");
    let Err(e) = store.begin_run(&reading(3, derived), options(4, 0)) else {
        panic!("a deleted input")
    };
    assert_eq!(refused(e), RunRefused::Deleted { run: derived });
    store.delete(input).expect("read only by a deleted run");
    let report = store.gc().expect("gc");
    let mut both = vec![input, derived];
    both.sort();
    assert_eq!(outcome(&report), (both, vec![]));
    assert!(!root.path().join(eventfull_store::layout::run_dir_name(&input)).exists(), "its files are gone");
    assert_eq!(refused(store.read_run(input).expect_err("gone")), RunRefused::NotFound { run: input });
    assert_eq!(outcome(&store.gc().expect("again")), (vec![], vec![]), "nothing left to do");
}

#[test]
fn gc_keeps_every_input_of_a_kept_run_at_any_depth() {
    let root = tempfile::tempdir().expect("scratch");
    let store = Store::open(StoreRoots::one(root.path()), session(1)).expect("open");
    let a = write(&store, &common::run_record(1), options(4, 0));
    let b = write(&store, &reading(2, a), options(4, 0));
    let c = write(&store, &reading(3, b), options(4, 0));
    assert_eq!(
        refused(store.delete(a).expect_err("read by b")),
        RunRefused::Kept { run: a, why: Kept::Input { by: b } }
    );
    for id in [c, b, a] {
        store.delete(id).expect("delete");
    }
    let reader = store.read_run(c).expect("read");
    let mut kept = vec![(a, Kept::Input { by: b }), (b, Kept::Input { by: c }), (c, Kept::Held)];
    kept.sort_by_key(|(id, _)| *id);
    assert_eq!(outcome(&store.gc().expect("gc")), (vec![], kept));
    drop(reader);
    assert_eq!(store.gc().expect("gc").collected.len(), 3);
}

#[test]
fn gc_refuses_while_another_opener_has_the_root() {
    let root = tempfile::tempdir().expect("scratch");
    let store = Store::open(StoreRoots::one(root.path()), session(1)).expect("open");
    let a = write(&store, &common::run_record(1), options(4, 0));
    store.delete(a).expect("delete");
    let other = Store::open(StoreRoots::one(root.path()), session(2)).expect("open");
    assert_eq!(refused(store.gc().expect_err("in use")), RunRefused::InUse);
    assert_eq!(refused(other.gc().expect_err("in use")), RunRefused::InUse);
    // the other opener reads, deletes and sets pointers all the same
    assert!(other.read_run(a).is_ok());
    drop(other);
    let snap = store.snapshot().expect("snapshot");
    let held = store.hold(a).expect("hold");
    assert_eq!(outcome(&store.gc().expect("gc")), (vec![], vec![(a, Kept::Held)]));
    drop((held, snap));
    assert_eq!(store.gc().expect("gc").collected, [a]);
    assert_eq!(refused(store.hold(a).expect_err("gone")), RunRefused::NotFound { run: a });
    assert!(Store::open(StoreRoots::one(root.path()), session(3)).is_ok(), "an open after gc");
}

#[test]
fn a_deterministic_rerun_after_collection_is_live_again() {
    let root = tempfile::tempdir().expect("scratch");
    let store = Store::open(StoreRoots::one(root.path()), session(1)).expect("open");
    let run = common::run_record(1);
    let a = write(&store, &run, options(4, 0));
    store.delete(a).expect("delete");
    assert_eq!(store.gc().expect("gc").collected, [a]);
    let again = write(&store, &run, options(4, 0));
    assert_eq!(again, a, "the same record, the same id");
    store.set_current(a).expect("live again");
    let b = write(&store, &reading(2, a), options(4, 0));
    store.set_current(b).expect("current");
    assert_eq!(
        refused(store.delete(a).expect_err("an input")),
        RunRefused::Kept { run: a, why: Kept::Input { by: b } }
    );
}

#[test]
fn a_pointer_names_no_aborted_or_partial_run_unless_allowed() {
    let root = tempfile::tempdir().expect("scratch");
    let store = Store::open(StoreRoots::one(root.path()), session(1)).expect("open");
    let mut w = common::W::new(store.begin_run(&common::run_record(1), options(4, 0)).expect("begin"));
    w.add_clock(&common::clock(HOST, "host")).expect("clock");
    w.add_events_track(&common::track(1, 1, "rx", "a", EventsDef::INSTANTS)).expect("track");
    w.push(1, Tick(0), Tick(0), 0, b"x").expect("push");
    let aborted = w.id();
    w.close(CloseAs::Aborted { why: "cable pulled" }).expect("close");
    assert_eq!(refused(store.set_current(aborted).expect_err("aborted")), RunRefused::Aborted { run: aborted });
    let layer = [Layer { run: aborted, range: None }];
    store.set_pointer(&[track_id()], &layer, Aborted::Allow).expect("allowed");
    // a run whose series chain is gone is not whole
    let mut w = common::W::new(store.begin_run(&common::run_record(2), options(4, 0)).expect("begin"));
    w.add_clock(&common::clock(HOST, "host")).expect("clock");
    let volts = crate::series::voltage();
    w.add_series_track(
        &volts,
        Tick(crate::series::V_START),
        eventfull_store::default_codec(ww_tape::ElementDesc::of(ww_tape::Element::I32)),
    )
    .expect("series");
    w.push_samples(10, &crate::series::wave_i32(100, 1)).expect("samples");
    let partial = w.id();
    let series_dir = w.dir().expect("a folder").series(crate::series::id(&volts));
    w.close(CloseAs::Closed).expect("close");
    std::fs::remove_dir_all(series_dir).expect("lose the chain");
    assert_eq!(refused(store.set_current(partial).expect_err("not whole")), RunRefused::Unreadable { run: partial });
}

#[test]
fn a_snapshot_reads_the_journal_and_leaves_out_what_is_gone() {
    let root = tempfile::tempdir().expect("scratch");
    let store = Store::open(StoreRoots::one(root.path()), session(1)).expect("open");
    let a = write(&store, &common::run_record(1), options(4, 0));
    let other = Store::open(StoreRoots::one(root.path()), session(2)).expect("open");
    other.set_current(a).expect("current");
    let snap = store.snapshot().expect("snapshot");
    assert_eq!(snap.layers(track_id()), [Layer { run: a, range: None }], "another session's pointer");
    drop(snap);
    // the folder removed behind the store's back
    std::fs::remove_dir_all(root.path().join(eventfull_store::layout::run_dir_name(&a))).expect("remove");
    let snap = store.snapshot().expect("snapshot");
    assert_eq!(snap.layers(track_id()), []);
    assert!(snap.missing.contains(&a));
}

#[test]
fn the_journal_is_written_only_when_there_is_something_to_say() {
    let root = tempfile::tempdir().expect("scratch");
    let journal = root.path().join("journal");
    Store::open(StoreRoots::one(root.path()), session(1)).expect("open").close().expect("close");
    assert_eq!(std::fs::read_dir(&journal).expect("list").count(), 0, "a store that only read writes no journal");
    // a fixed session number opens again, appending a run to its file
    let mut ids = Vec::new();
    for seed in 1..=2 {
        let store = Store::open(StoreRoots::one(root.path()), session(1)).expect("open again");
        let id = write(&store, &common::run_record(seed), options(4, 0));
        store.set_current(id).expect("current");
        ids.push(id);
        store.close().expect("close");
    }
    let store = Store::open(StoreRoots::one(root.path()), session(1)).expect("open");
    assert_eq!(store.pointer(track_id()).expect("pointer"), [Layer { run: ids[1], range: None }]);
    let read = store.journal().expect("journal");
    let formats = read.sessions[&1].iter().filter(|e| matches!(e.kind, JournalKindOwned::Format { .. })).count();
    assert_eq!(formats, 2, "one format entry per run");
    assert_eq!(read.damage, [] as [(u64, u64); 0]);
}

#[test]
fn gc_compacts_the_journal() {
    let root = tempfile::tempdir().expect("scratch");
    let journal = root.path().join("journal");
    for n in 1..=3u64 {
        let store = Store::open(StoreRoots::one(root.path()), session(n)).expect("open");
        let id = write(&store, &common::run_record(n), options(4, 0));
        store.set_current(id).expect("current");
        if n == 1 {
            store.delete(id).expect_err("pointed");
        }
        store.close().expect("close");
    }
    let before = Store::open(StoreRoots::one(root.path()), session(9)).expect("open").pointers().expect("pointers");
    let store = Store::open(StoreRoots::one(root.path()), session(4)).expect("open");
    assert_eq!(store.gc().expect("gc").journals_merged, 3);
    assert_eq!(std::fs::read_dir(&journal).expect("list").count(), 1, "one file left");
    assert_eq!(store.pointers().expect("pointers"), before);
    store.close().expect("close");
    let fresh = Store::open(StoreRoots::one(root.path()), session(5)).expect("open");
    assert_eq!(fresh.pointers().expect("pointers"), before, "a new opener reads the compacted state");
}

/// A root whose session 2 wrote a run and two pointer entries and stopped without closing; returns its journal.
fn root_with_a_stopped_session(root: &std::path::Path) -> std::path::PathBuf {
    let other = Store::open(StoreRoots::one(root), session(2)).expect("open");
    let id = write(&other, &common::run_record(2), options(4, 0));
    other.set_current(id).expect("current");
    other.set_current(id).expect("again");
    drop(other);
    root.join("journal").join("0000000000000002.wwt")
}

#[test]
fn gc_goes_on_past_a_journal_cut_at_its_end() {
    let root = tempfile::tempdir().expect("scratch");
    let journal = root_with_a_stopped_session(root.path());
    let len = std::fs::metadata(&journal).expect("journal").len();
    let file = std::fs::OpenOptions::new().write(true).open(&journal).expect("open");
    file.set_len(len - 3).expect("cut");
    drop(file);
    let store = Store::open(StoreRoots::one(root.path()), session(1)).expect("open");
    store.gc().expect("a block cut by a crash at the end is the end of what was written");
}

#[test]
fn gc_refuses_while_a_journal_is_damaged() {
    let root = tempfile::tempdir().expect("scratch");
    let journal = root_with_a_stopped_session(root.path());
    let mut bytes = std::fs::read(&journal).expect("read");
    // a byte inside the first block
    if let Some(b) = bytes.get_mut(40) {
        *b ^= 0xff;
    }
    std::fs::write(&journal, bytes).expect("write");
    let store = Store::open(StoreRoots::one(root.path()), session(1)).expect("open");
    assert!(matches!(refused(store.gc().expect_err("damage")), RunRefused::JournalUnsure { session: 2, .. }));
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

/// Write the journal of a stopped `session` holding `kinds`, as a store of another build or a crashed one left it.
pub(crate) fn write_journal(root: &std::path::Path, session: u64, kinds: Vec<(u64, JournalKindOwned)>) {
    use shrink_wrap::prelude::*;
    let path = root.join("journal").join(format!("{session:016x}.wwt"));
    let mut tape = ww_tape_fs::writer::create(&path, ww_tape::SyncPolicy::EveryBlocks(1)).expect("create");
    tape.set_producer("test");
    let clock =
        ww_tape::DescribeOwned::Clock(eventfull_store::describe::clock_to_tape(1, &crate::common::clock(crate::common::HOST, "wall")));
    let track = ww_tape::DescribeOwned::Track(crate::common::track(1, 1, "journal", "j", eventfull_core::EventsDef::INSTANTS));
    let bytes = [clock, track].map(|d| d.to_ww_bytes_owned().expect("encode"));
    let mut defs = ww_tape::Definitions::new();
    for b in &bytes {
        match ww_tape::Describe::from_ww_bytes(b).expect("decode") {
            ww_tape::Describe::Clock(c) => assert_eq!(defs.define_clock(c.spec()).expect("define").get(), 1),
            ww_tape::Describe::Track(t) => assert_eq!(defs.define_track(t.spec()).expect("define").get(), 1),
            _ => unreachable!("a clock and a track"),
        }
    }
    for (lamport, kind) in kinds {
        let item = eventfull_store::journal::JournalEntryOwned { wall: Tick(0), lamport, kind }
            .to_ww_bytes_owned()
            .expect("encode");
        let mut buf = vec![0u8; 4096];
        let mut b =
            ww_tape::BlockWriter::new(&mut buf, ww_tape::BlockKind::Records, tape.next_id(), &[ww_tape::ClockNum::new(1)]).expect("block");
        b.push(ww_tape::TrackNum::new(1), ww_tape::ClockTime::new(ww_tape::ClockNum::new(1), 0), &[&item])
            .expect("push");
        let len = b.finish();
        tape.write_block(&defs, &buf[..len]).expect("write");
    }
    tape.close().expect("close");
}

pub(crate) const FAR: u64 = 1 << 40;

#[test]
fn a_fresh_process_reads_inputs_from_disk() {
    let root = tempfile::tempdir().expect("scratch");
    let (a, b, c) = {
        let store = Store::open(StoreRoots::one(root.path()), session(1)).expect("open");
        let a = write(&store, &common::run_record(1), options(4, 0));
        let b = write(&store, &reading(2, a), options(4, 0));
        let c = write(&store, &reading(3, b), options(4, 0));
        store.close().expect("close");
        (a, b, c)
    };
    let store = Store::open(StoreRoots::one(root.path()), session(2)).expect("a fresh process");
    assert_eq!(
        refused(store.delete(a).expect_err("read by b")),
        RunRefused::Kept { run: a, why: Kept::Input { by: b } }
    );
    for id in [c, b, a] {
        store.delete(id).expect("delete");
    }
    store.close().expect("close");
    let store = Store::open(StoreRoots::one(root.path()), session(3)).expect("another fresh process");
    let reader = store.read_run(c).expect("read");
    let mut kept = vec![(a, Kept::Input { by: b }), (b, Kept::Input { by: c }), (c, Kept::Held)];
    kept.sort_by_key(|(id, _)| *id);
    assert_eq!(outcome(&store.gc().expect("gc")), (vec![], kept));
    drop(reader);
    assert_eq!(store.gc().expect("gc").collected.len(), 3);
}

#[test]
fn a_run_record_that_does_not_read_stops_delete_and_gc() {
    let root = tempfile::tempdir().expect("scratch");
    let (a, b) = {
        let store = Store::open(StoreRoots::one(root.path()), session(1)).expect("open");
        let a = write(&store, &common::run_record(1), options(4, 0));
        let b = write(&store, &reading(2, a), options(4, 0));
        store.set_current(b).expect("current");
        store.close().expect("close");
        (a, b)
    };
    let piece = root.path().join(eventfull_store::layout::run_dir_name(&b)).join("events").join("00000000.wwt");
    let mut bytes = std::fs::read(&piece).expect("read");
    // every byte: a piece whose head alone is lost still gives its run record (ww_tape keeps it in the chain and
    // reads its definitions by the index)
    for byte in &mut bytes {
        *byte ^= 0xff;
    }
    std::fs::write(&piece, bytes).expect("damage");
    let store = Store::open(StoreRoots::one(root.path()), session(2)).expect("open");
    assert_eq!(refused(store.delete(a).expect_err("b's inputs unknown")), RunRefused::Unreadable { run: b });
    assert_eq!(refused(store.gc().expect_err("b's inputs unknown")), RunRefused::Unreadable { run: b });
    assert!(root.path().join(eventfull_store::layout::run_dir_name(&a)).is_dir(), "a stays");
}

#[test]
fn gc_keeps_what_a_stopped_session_points_at_and_what_this_process_writes() {
    let root = tempfile::tempdir().expect("scratch");
    let store = Store::open(StoreRoots::one(root.path()), session(1)).expect("open");
    let a = write(&store, &common::run_record(1), options(4, 0));
    store.delete(a).expect("delete");
    let mut w = common::W::new(store.begin_run(&common::run_record(2), options(4, 0)).expect("begin"));
    let writing = w.id();
    let pointer = JournalKindOwned::SetPointer {
        tracks: vec![track_id()],
        layers: vec![Layer { run: a, range: None }],
    };
    write_journal(root.path(), 7, vec![(FAR, pointer), (FAR + 1, JournalKindOwned::Deleted { run: writing })]);
    let report = store.gc().expect("gc");
    let mut kept = vec![(a, Kept::Pointed { track: track_id() }), (writing, Kept::Writing)];
    kept.sort_by_key(|(id, _)| *id);
    assert_eq!(outcome(&report), (vec![], kept));
    w.add_clock(&common::clock(HOST, "host")).expect("clock");
    w.close(CloseAs::Closed).expect("close");
}

#[test]
fn a_snapshot_holds_a_run_written_in_this_process() {
    let root = tempfile::tempdir().expect("scratch");
    let store = Store::open(StoreRoots::one(root.path()), session(1)).expect("open");
    let mut w = common::W::new(store.begin_run(&common::run_record(1), options(4, 0)).expect("begin"));
    w.add_clock(&common::clock(HOST, "host")).expect("clock");
    w.add_events_track(&common::track(1, 1, "rx", "a", EventsDef::INSTANTS)).expect("track");
    w.push(1, Tick(0), Tick(0), 0, b"x").expect("push");
    let id = w.id();
    let snap = store.snapshot().expect("snapshot");
    assert!(snap.runs.contains_key(&id));
    w.close(CloseAs::Closed).expect("close");
    store.delete(id).expect("delete");
    assert_eq!(outcome(&store.gc().expect("gc")), (vec![], vec![(id, Kept::Held)]));
    drop(snap);
    assert_eq!(store.gc().expect("gc").collected, [id]);
}

#[test]
fn a_writer_holds_its_inputs_from_begin_on() {
    let root = tempfile::tempdir().expect("scratch");
    let store = Store::open(StoreRoots::one(root.path()), session(1)).expect("open");
    let a = write(&store, &common::run_record(1), options(4, 0));
    let w = store.begin_run(&reading(2, a), options(4, 0)).expect("begin");
    // another session marked a deleted after the check: the writer's hold keeps it
    write_journal(root.path(), 7, vec![(FAR, JournalKindOwned::Deleted { run: a })]);
    assert_eq!(outcome(&store.gc().expect("gc")), (vec![], vec![(a, Kept::Held)]));
    drop(w);
    // an input collected or deleted is refused, one this root never held is lineage only
    let Err(e) = store.begin_run(&reading(3, a), options(4, 0)) else {
        panic!("a deleted input")
    };
    assert_eq!(refused(e), RunRefused::Deleted { run: a });
    let elsewhere = RunId { record: [3; 16], nonce: 3 };
    write(&store, &reading(4, elsewhere), options(4, 0));
}

#[test]
fn unknown_entries_and_newer_formats_stop_gc() {
    for kind in [
        JournalKindOwned::Unknown(15),
        JournalKindOwned::Format { version: eventfull_store::journal::JOURNAL_FORMAT + 1 },
    ] {
        let root = tempfile::tempdir().expect("scratch");
        let store = Store::open(StoreRoots::one(root.path()), session(1)).expect("open");
        write_journal(root.path(), 7, vec![(1, kind)]);
        assert!(matches!(refused(store.gc().expect_err("unsure")), RunRefused::JournalUnsure { session: 7, .. }));
    }
}

/// A root over two sessions: a pointer set, moved and cleared, a delete refused; returns (b, a), b reading a.
fn root_for_compaction(root: &std::path::Path) -> (RunId, RunId) {
    let s1 = Store::open(StoreRoots::one(root), session(1)).expect("open");
    let a = write(&s1, &common::run_record(1), options(4, 0));
    let b = write(&s1, &reading(2, a), options(4, 0));
    s1.set_current(b).expect("current");
    s1.close().expect("close");
    let s2 = Store::open(StoreRoots::one(root), session(2)).expect("open");
    s2.delete(a).expect_err("read by b");
    let c = write(&s2, &common::run_record(3), options(4, 0));
    s2.set_current(c).expect("pointer");
    s2.set_pointer(&[track_id()], &[], Aborted::Refuse).expect("cleared");
    s2.close().expect("close");
    (b, a)
}

#[test]
fn compaction_keeps_marks_and_stamps_and_survives_its_crash_points() {
    let root = tempfile::tempdir().expect("scratch");
    let (b, _a) = root_for_compaction(root.path());
    let journal = root.path().join("journal");
    let before: Vec<(std::path::PathBuf, Vec<u8>)> = std::fs::read_dir(&journal)
        .expect("list")
        .map(|e| {
            let p = e.expect("entry").path();
            let bytes = std::fs::read(&p).expect("read");
            (p, bytes)
        })
        .collect();
    let pointers = Store::open(StoreRoots::one(root.path()), session(9)).expect("open").pointers().expect("pointers");
    // a compaction that stopped before its rename left its file aside
    std::fs::write(journal.join("0000000000000003.compact.wwt"), b"cut").expect("aside");
    let s3 = Store::open(StoreRoots::one(root.path()), session(3)).expect("open");
    assert_eq!(s3.pointers().expect("pointers"), pointers, "a stopped compaction's file is not read");
    assert_eq!(s3.gc().expect("gc").journals_merged, 2);
    assert_eq!(s3.pointers().expect("pointers"), pointers);
    s3.close().expect("close");
    // stopped after the rename, before the merged files went: they come back
    for (p, bytes) in &before {
        if !p.exists() {
            std::fs::write(p, bytes).expect("restore");
        }
    }
    let s4 = Store::open(StoreRoots::one(root.path()), session(4)).expect("open");
    assert_eq!(s4.pointers().expect("pointers"), pointers, "old files and the snapshot agree");
    assert!(s4.pointer(track_id()).expect("pointer").is_empty(), "a cleared pointer stays cleared");
    // a pointer set after compaction wins over every older entry
    s4.set_current(b).expect("current");
    s4.close().expect("close");
    let s5 = Store::open(StoreRoots::one(root.path()), session(5)).expect("open");
    assert_eq!(s5.pointer(track_id()).expect("pointer"), [Layer { run: b, range: None }], "the newest lamport wins");
    s5.gc().expect("gc");
    s5.close().expect("close");
    let s6 = Store::open(StoreRoots::one(root.path()), session(6)).expect("open");
    assert_eq!(s6.pointer(track_id()).expect("pointer"), [Layer { run: b, range: None }]);
}

#[test]
fn a_collected_run_revives_in_a_fresh_process_after_compaction() {
    let root = tempfile::tempdir().expect("scratch");
    let run = common::run_record(1);
    let a = {
        let store = Store::open(StoreRoots::one(root.path()), session(1)).expect("open");
        let a = write(&store, &run, options(4, 0));
        store.delete(a).expect("delete");
        assert_eq!(store.gc().expect("gc").collected, [a]);
        store.close().expect("close");
        a
    };
    let store = Store::open(StoreRoots::one(root.path()), session(2)).expect("fresh");
    assert_eq!(write(&store, &run, options(4, 0)), a, "rerun");
    let Err(e) = store.begin_run(&run, options(4, 0)) else {
        panic!("the folder is there")
    };
    assert!(matches!(e, StoreError::Refused(eventfull_store::Refused::Exists)), "{e}");
    store.set_current(a).expect("live again");
    store.set_pointer(&[track_id()], &[], Aborted::Refuse).expect("clear");
    store.delete(a).expect("delete again");
    assert_eq!(store.gc().expect("gc").collected, [a]);
}

#[test]
fn a_forced_collect_removes_an_input_and_its_readers_report_it_missing() {
    let root = tempfile::tempdir().expect("scratch");
    let store = Store::open(StoreRoots::one(root.path()), session(1)).expect("open");
    let capture = write(&store, &common::run_record(1), options(4, 0));
    let derived = write(&store, &reading(2, capture), options(4, 0));
    store.set_current(derived).expect("current");
    assert_eq!(refused(store.collect_forced(capture).expect_err("not deleted")), RunRefused::Live { run: capture });
    assert_eq!(store.missing_inputs(derived).expect("rebuildable"), []);
    store.delete(capture).expect_err("read by derived");
    write_journal(root.path(), 7, vec![(FAR, JournalKindOwned::Deleted { run: capture })]);
    assert_eq!(outcome(&store.gc().expect("gc")), (vec![], vec![(capture, Kept::Input { by: derived })]));
    assert_eq!(refused(store.collect_forced(derived).expect_err("not deleted")), RunRefused::Live { run: derived });
    store.collect_forced(capture).expect("forced");
    assert!(!root.path().join(eventfull_store::layout::run_dir_name(&capture)).exists());
    assert_eq!(store.missing_inputs(derived).expect("report"), [(derived, capture)]);
    let journal = store.journal().expect("journal");
    assert!(
        journal.sessions[&1]
            .iter()
            .any(|e| e.kind == JournalKindOwned::Forced { run: capture, by: vec![derived] }),
        "the journal records what was forced"
    );
    assert!(store.read_run(derived).is_ok(), "the derived run stays");
}

#[test]
fn a_journal_file_that_does_not_open_stops_gc() {
    let root = tempfile::tempdir().expect("scratch");
    let store = Store::open(StoreRoots::one(root.path()), session(1)).expect("open");
    std::os::unix::fs::symlink(root.path().join("gone"), root.path().join("journal").join("0000000000000006.wwt")).expect("link");
    assert_eq!(
        refused(store.gc().expect_err("unread")),
        RunRefused::JournalUnsure { session: 6, why: eventfull_store::journal::Unsure::Unopened }
    );
    assert!(
        root.path().join("journal").join("0000000000000006.wwt").symlink_metadata().is_ok(),
        "never removed unread"
    );
}

/// A run v0.12.1 wrote (ww_tape format 2), copied into `root`: one events track `rx`, eight instants.
fn old_format_run(root: &std::path::Path) -> eventfull_core::RunId {
    fixture_run(root, "v0_12_1")
}

/// The run of fixture folder `version` copied into `root`.
fn fixture_run(root: &std::path::Path, version: &str) -> eventfull_core::RunId {
    let fixtures = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures").join(version);
    let name = "84b97220239445fd364ac24cd69b0ca50000000000000000";
    let events = root.join(name).join("events");
    std::fs::create_dir_all(&events).expect("folder");
    std::fs::copy(fixtures.join(name).join("events/00000000.wwt"), events.join("00000000.wwt")).expect("copy");
    eventfull_store::layout::parse_run_dir_name(name).expect("a run folder name")
}

#[test]
fn a_run_of_another_format_is_refused_by_name_never_read_as_holes() {
    let root = tempfile::tempdir().expect("scratch");
    let old = old_format_run(root.path());
    let refused = |e: StoreError| matches!(e, StoreError::Runs(RunRefused::OtherFormat { run, version: 2 }) if run == old);
    let read =
        eventfull_store::RunReader::open(&eventfull_store::RunDir::new(root.path(), old), eventfull_store::ReadMode::Prefix).map(|_| ());
    assert!(read.is_err_and(refused), "a direct read");
    let store =
        Store::open(StoreRoots::one(root.path()), StoreOptions { session: Some(1), ..StoreOptions::deterministic() }).expect("open");
    assert!(store.set_current(old).is_err_and(refused), "a pointer");
    drop(store);
    // a journal of an older build names the run as current
    let pointer = JournalKindOwned::SetPointer {
        tracks: vec![track_id()],
        layers: vec![eventfull_store::journal::Layer { run: old, range: None }],
    };
    write_journal(root.path(), 7, vec![(FAR, pointer)]);
    let store =
        Store::open(StoreRoots::one(root.path()), StoreOptions { session: Some(8), ..StoreOptions::deterministic() }).expect("open");
    let items = store.timeline().and_then(|t| t.track(track_id()).and_then(|t| t.items(None)).map(|_| ()));
    assert!(items.is_err_and(refused), "a timeline");
    assert!(store.gc().map(|_| ()).is_err_and(refused), "gc");
}

/// A run v0.12.17 wrote (ww_tape format 1 in the layout before TAPE-7 and TAPE-8: head rows, finish rows and index
/// entries of other lengths), the three tracks of `common::write` with eight items each: its piece head is a good
/// block this build doesn't read. Refused by name like a run of another format, in either read mode, never read in
/// part: the old layout's tracks read as no tracks (prefix) or as data (salvage) before.
#[test]
fn a_run_of_the_layout_before_the_format_change_is_refused_by_name() {
    let root = tempfile::tempdir().expect("scratch");
    let old = fixture_run(root.path(), "v0_12_17");
    let refused = |e: StoreError| matches!(e, StoreError::Runs(RunRefused::OtherLayout { run, .. }) if run == old);
    for mode in [eventfull_store::ReadMode::Prefix, eventfull_store::ReadMode::Salvage] {
        let read = eventfull_store::RunReader::open(&eventfull_store::RunDir::new(root.path(), old), mode).map(|_| ());
        assert!(read.is_err_and(refused), "a direct read, {mode:?}");
    }
    let store =
        Store::open(StoreRoots::one(root.path()), StoreOptions { session: Some(1), ..StoreOptions::deterministic() }).expect("open");
    assert!(store.set_current(old).is_err_and(refused), "a pointer");
    drop(store);
    let pointer = JournalKindOwned::SetPointer {
        tracks: vec![first_track()],
        layers: vec![eventfull_store::journal::Layer { run: old, range: None }],
    };
    write_journal(root.path(), 7, vec![(FAR, pointer)]);
    let store =
        Store::open(StoreRoots::one(root.path()), StoreOptions { session: Some(8), ..StoreOptions::deterministic() }).expect("open");
    let items = store.timeline().and_then(|t| t.track(first_track()).and_then(|t| t.items(None)).map(|_| ()));
    assert!(items.is_err_and(refused), "a timeline");
    assert!(store.gc().map(|_| ()).is_err_and(refused), "gc");
}

/// The id of the first track of `common::write`.
fn first_track() -> eventfull_core::TrackId {
    eventfull_store::describe::track_def_id(&common::workloads(1, 1)[0].0)
}

/// A would-be writer that opened the writer lock file while a writer closed takes the run's one lock: a close that
/// removed the file let it lock a removed file while a reopen locked a new one, two writers at once. A `flock` belongs
/// to the open file, so a second open in this process stands for the other process.
#[test]
fn a_writer_lock_opened_before_a_close_excludes_a_reopen() {
    let root = tempfile::tempdir().expect("scratch");
    let store = Store::open(StoreRoots::one(root.path()), session(1)).expect("open");
    let id = write(&store, &common::run_record(1), options(4, 0));
    let lock = eventfull_store::RunDir::new(root.path(), id).path().join(eventfull_store::recover::WRITER_LOCK);
    let mut w = eventfull_store::RunWriter::reopen(root.path(), id, options(4, 0)).expect("reopen");
    let opened = std::fs::File::options().append(true).open(&lock).expect("opened while the writer holds it");
    w.close(CloseAs::Closed).expect("close");
    opened.try_lock().expect("the closed writer let go");
    let again = eventfull_store::RunWriter::reopen(root.path(), id, options(4, 0)).map(|_| ());
    assert!(matches!(again, Err(StoreError::Runs(RunRefused::Writing { run })) if run == id), "{again:?}");
}

/// A probe of the writer lock (a delete asking whether a writer holds the run) holds it a moment: a reopen in another
/// thread meanwhile tries again, and is never refused for it. The probe's moment is real time, so this test only
/// shows the retries at work under load; it cannot force a probe into a reopen's one try.
#[test]
fn a_probe_of_the_writer_lock_never_refuses_a_reopen() {
    let root = tempfile::tempdir().expect("scratch");
    let store = Store::open(StoreRoots::one(root.path()), session(1)).expect("open");
    let id = write(&store, &common::run_record(1), options(4, 0));
    store.set_current(id).expect("current");
    let done = std::sync::atomic::AtomicBool::new(false);
    std::thread::scope(|s| {
        s.spawn(|| {
            while !done.load(std::sync::atomic::Ordering::Acquire) {
                // pointed or written: refused either way, after its probe
                store.delete(id).expect_err("kept");
            }
        });
        for _ in 0..200 {
            let mut w = eventfull_store::RunWriter::reopen(root.path(), id, options(4, 0)).expect("a probe never refuses it");
            w.close(CloseAs::Closed).expect("close");
        }
        done.store(true, std::sync::atomic::Ordering::Release);
    });
    assert!(
        eventfull_store::RunDir::new(root.path(), id)
            .path()
            .join(eventfull_store::recover::WRITER_LOCK)
            .exists()
    );
}
