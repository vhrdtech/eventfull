//! A store over one project file: its subscribers, backfill runs, verdicts.

use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use eventfull_core::EventsDef;
use eventfull_store::{Change, CloseAs, Store, StoreError, StoreOptions, StoreWriter};
use eventfull_time::Tick;

use crate::common::on_both;
use crate::common::{self, HOST};
use crate::live::{options, track_id};

fn begin(store: &Store, seed: u64, chunk: u32) -> common::W<StoreWriter> {
    let mut w = common::W::new(store.begin_run(&common::run_record(seed), options(chunk, 0)).expect("begin"));
    w.add_clock(&common::clock(HOST, "host")).expect("clock");
    let def = common::track(1, 1, "rx", "a", EventsDef { ends: eventfull_core::Ends::Instants, flags: true });
    w.add_events_track(&def).expect("track");
    w
}

fn open(at: &common::At) -> common::Opened {
    at.store(StoreOptions::deterministic())
}

crate::common::on_both_and_folder! {
/// A series of a run written in this process moves its version at each push and each chunk sealed into the files: a
/// subscriber is raised for it as for an events track's items (TL-92, CORE-130).
fn a_subscriber_sees_a_series_seal(b) {
    let root = common::At::new(b);
    let store = open(&root);
    let mut sub = store.subscribe();
    let mut w = begin(&store, 1, 4);
    let id = w.id();
    w.chain = crate::common::own_series();
    let def = crate::series::series_track(
        10,
        1,
        "adc.v",
        ww_tape::SampleShape::scalar(ww_tape::ElementDesc::of(ww_tape::Element::I32)),
        exact_units::Ratio64::new(1000, 1).expect("positive"),
        exact_units::Magnitude::ONE,
    );
    w.add_series_track(&def, Tick(0), eventfull_store::default_codec(ww_tape::ElementDesc::of(ww_tape::Element::I32)))
        .expect("track");
    sub.take();
    w.push_samples(10, &[1i32, 2, 3]).expect("samples");
    let series = eventfull_store::describe::track_def_id(&def);
    let changes = sub.take();
    assert!(
        matches!(changes[..], [Change::Track { run, track, version: 1 }] if run == id && track == series),
        "the open frames are read: {changes:?}"
    );
    w.seal_all().expect("seal");
    let changes = sub.take();
    assert!(
        matches!(changes[..], [Change::Track { run, track, version: 2 }] if run == id && track == series),
        "{changes:?}"
    );
    w.close(CloseAs::Closed).expect("close");
}
}

on_both! {
fn a_subscriber_sees_each_change_once(b) {
    let root = common::At::new(b);
    let store = open(&root);
    let mut sub = store.subscribe();
    assert_eq!(sub.take(), []);
    let woken = Arc::new(AtomicUsize::new(0));
    let n = Arc::clone(&woken);
    sub.on_change(move || {
        n.fetch_add(1, Ordering::Relaxed);
    });
    let mut w = begin(&store, 1, 4);
    let id = w.id();
    let first = sub.take();
    assert!(first.contains(&Change::Run { run: id, writer: true }), "{first:?}");
    assert_eq!(sub.take(), [], "nothing new");
    for i in 0..10i64 {
        w.push(1, Tick(i), Tick(i), 0, b"x").expect("push");
    }
    assert_eq!(woken.load(Ordering::Relaxed), 2, "one wake for the start, one for the ten pushes");
    let changes = sub.take();
    assert!(
        matches!(changes[..], [Change::Track { run, track, .. }] if run == id && track == track_id()),
        "{changes:?}"
    );
    w.close(CloseAs::Closed).expect("close");
    let closed = sub.wait(Duration::from_secs(3600));
    assert!(
        matches!(closed[..], [Change::Project { .. }, Change::Run { run, writer: false }] if run == id),
        "the close's entries, then the run: {closed:?}"
    );
    assert!(store.snapshot().expect("snapshot").closed.contains(&id));
}
}

on_both! {
fn a_backfill_run_is_shown_inside_its_run_and_closed_with_it(b) {
    let root = common::At::new(b);
    let store = open(&root);
    let mut w = begin(&store, 1, 4);
    let id = w.id();
    for i in 0..8i64 {
        w.push(1, Tick(i * 10), Tick(i * 10), 0, b"x").expect("push");
    }
    // before the sealed items: late, to the backfill run
    w.push(1, Tick(5), Tick(5), 0, b"late").expect("push");
    let snap = store.snapshot().expect("snapshot");
    assert_eq!(snap.runs.keys().copied().collect::<Vec<_>>(), [id], "the backfill run only inside its run");
    let backfill = snap.runs[&id].backfill.as_ref().expect("a backfill run");
    assert_eq!(backfill.tracks[&track_id()].len(), 1);
    let b = backfill.run;
    w.close(CloseAs::Closed).expect("close");
    let state = store.project().state();
    for run in [id, b] {
        assert_eq!(state.runs.get(&run).map(|r| r.closes), Some(1), "{run:?} closed");
    }
    assert_eq!(
        store.snapshot().expect("snapshot").closed,
        [id, b].into_iter().collect(),
        "the backfill runs that never came are let go"
    );
}
}

/// The store's verdicts outlive each reader: damage a snapshot's read found while the run was written shows in the
/// reads of its files after it is done, in each reader opened again and in one opened on the file alone, and
/// stays when the bytes read again; a salvaging reader, with a table of its own, sees none of it (CORE-79).
/// A late item after the project closed is refused the same way each time and begins no backfill run.
#[test]
fn a_backfill_run_that_fails_to_start_leaves_nothing_behind() {
    let root = common::At::file();
    let store = open(&root);
    let mut w = begin(&store, 1, 4);
    for i in 0..8i64 {
        w.push(1, Tick(i * 10), Tick(i * 10), 0, b"x").expect("push");
    }
    let id = w.id();
    store.close().expect("close");
    for _ in 0..2 {
        let e = w.push(1, Tick(5), Tick(5), 0, b"late").expect_err("the run was ended by the close");
        assert!(
            matches!(e, StoreError::Refused(eventfull_store::Refused::Closed)),
            "the same refusal each time: {e}"
        );
    }
    drop(w);
    let state = eventfull_store::ProjectFile::read_state(&common::project_path(root.path())).expect("state");
    assert_eq!(state.runs.keys().copied().collect::<Vec<_>>(), [id], "no backfill run began");
    assert!(state.runs[&id].is_closed());
}

#[test]
fn damage_found_while_written_stays_after_the_run_is_done() {
    let root = common::At::file();
    let store = open(&root);
    let mut w = begin(&store, 11, 50);
    for i in 0..200i64 {
        w.push(1, Tick(i), Tick(i), 0, &[i as u8; 32]).expect("push");
    }
    let snap = store.snapshot().expect("snapshot");
    let (run, live) = snap.runs.iter().next().expect("the run written");
    let t = live.tracks.get(&track_id()).expect("the track");
    let c = t.sealed.iter().next().expect("chunk 0").clone();
    let path = c.piece.path().expect("a file").clone();
    let whole = std::fs::read(&path).expect("the piece");
    let mut bad = whole.clone();
    bad[(c.offset + u64::from(c.len) - 8) as usize] ^= 0x20;
    std::fs::write(&path, &bad).expect("write");
    assert!(t.items(None, store.cache()).expect("items").stopped.is_some());
    std::fs::write(&path, &whole).expect("write");
    let run = *run;
    drop(snap);
    let done = w.close(CloseAs::Closed).expect("close");
    let damaged =
        |r: &eventfull_store::RunReader| matches!(r.events.event_reads(track_id()).expect("reads").get(5), Err(StoreError::Damaged(_)));
    for _ in 0..2 {
        let r = store.read_run(run).expect("open");
        assert!(damaged(&r), "the store's verdict, found before the hand-over");
        assert!(r.events.items(track_id(), None).expect("items").stopped.is_some());
    }
    let verdicts = store.verdicts().run(run);
    assert!(
        verdicts
            .iter()
            .any(|v| v.track == track_id() && v.first_item == 0 && v.verdict == eventfull_store::Verdict::Failed),
        "a read that doesn't salvage finds the chunk failed: {verdicts:?}"
    );
    let alone =
        eventfull_store::RunReader::open(&common::project_path(root.path()), done.id, eventfull_store::ReadMode::Prefix).expect("open");
    assert!(damaged(&alone), "a reader opened on the file alone uses the project's table");
    let salvage =
        eventfull_store::RunReader::open(&common::project_path(root.path()), done.id, eventfull_store::ReadMode::Salvage).expect("open");
    assert!(!damaged(&salvage), "a salvaging reader, with a table of its own, reads the bytes as they are");
}

on_both! {
/// An undone put leaves the track's layers and a redo brings it back; a subscriber hears of each (CORE-124).
fn an_undone_put_goes_and_a_redo_brings_it_back(b) {
    let root = common::At::new(b);
    let store = open(&root);
    let mut w = begin(&store, 1, 4);
    let id = w.id();
    w.push(1, Tick(0), Tick(0), 0, b"x").expect("push");
    w.close(CloseAs::Closed).expect("close");
    let put = store.put(id, &[track_id()], None, eventfull_store::Aborted::Refuse).expect("put");
    assert_eq!(store.layers(track_id()).len(), 1);
    let mut sub = store.subscribe();
    sub.take();

    let undo = store.undo_entry(eventfull_core::EntryRef::Fact(put)).expect("undo");
    assert_eq!(store.layers(track_id()), [], "the put is undone");
    assert!(sub.take().iter().any(|c| matches!(c, Change::Project { .. })), "the undo is heard");
    assert!(store.undo_entry(eventfull_core::EntryRef::Fact(put)).is_err(), "undone already");

    store.redo_entry(undo).expect("redo");
    let layers = store.layers(track_id());
    assert_eq!(layers.iter().filter_map(|l| l.put()).collect::<Vec<_>>(), [put], "the put holds again");
    assert!(sub.take().iter().any(|c| matches!(c, Change::Project { .. })), "the redo is heard");
}
}

on_both! {
/// The writer says how far it has written every track: the run's live edge on a clock, which only moves on, raises
/// subscribers when it moves and goes with the writer at the close.
fn a_run_s_live_edge_is_what_its_writer_said(b) {
    let root = common::At::new(b);
    let store = open(&root);
    let mut sub = store.subscribe();
    let woken = Arc::new(AtomicUsize::new(0));
    let n = Arc::clone(&woken);
    sub.on_change(move || {
        n.fetch_add(1, Ordering::Relaxed);
    });
    let mut w = begin(&store, 1, 4);
    let id = w.id();
    let host = common::clock(HOST, "host");
    assert_eq!(store.covered(id, host.key()), None, "none said yet");
    sub.take();
    let before = woken.load(Ordering::Relaxed);
    w.push(1, Tick(5), Tick(5), 0, b"x").expect("push");
    sub.take();
    w.cover_to(&host, Tick(12));
    assert_eq!(store.covered(id, host.key()), Some(Tick(12)), "past the newest item: nothing newer comes up to it");
    assert_eq!(w.live().covered(host.key()), Some(12));
    assert!(woken.load(Ordering::Relaxed) > before + 1, "a move raises subscribers");
    assert_eq!(sub.take(), [Change::Covered { run: id }], "and they find what moved");
    let moved = woken.load(Ordering::Relaxed);
    w.cover_to(&host, Tick(9));
    assert_eq!(store.covered(id, host.key()), Some(Tick(12)), "it never goes back");
    assert_eq!(woken.load(Ordering::Relaxed), moved, "no move, no wake");
    w.close(CloseAs::Closed).expect("close");
    assert_eq!(store.covered(id, host.key()), None, "a closed run has no live edge");
}
}
