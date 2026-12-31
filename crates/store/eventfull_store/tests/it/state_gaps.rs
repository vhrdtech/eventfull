//! A gap on a state track: its value is unknown from the gap's start until its next write. A read at a tick in it says
//! so, and a timeline gives it as a hole: while the run is written, followed, finished, reopened after a crash, and in
//! every copy and rewrite of the project.

use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use eventfull_core::{CallOwned, GapFrom, RunId};
use eventfull_store::{
    CloseAs, EventsOptions, EventsWriter, Follow, HoleWhy, ItemRule, ProjectLayout, ProjectOptions, Refused, Store, StoreError,
    StoreOptions,
};
use eventfull_time::{Tick, TickSpan};

use crate::common::{self, W, on_both, state_id};

type Written = W<eventfull_store::StoreWriter>;

fn span(a: i64, b: i64) -> TickSpan {
    TickSpan::new(Tick(a), Tick(b)).expect("ordered")
}

/// A run of `seed` in `store` with the state track.
fn begin(store: &Store, seed: u64) -> Written {
    let mut w = W::new(store.begin_run(&common::run_record(seed), crate::live::options(4, 0)).expect("begin"));
    w.add_clock(&common::clock(common::HOST, "host")).expect("clock");
    w.add_events_track(&common::state_track()).expect("state track");
    w
}

fn mode(w: &mut Written) -> &mut EventsWriter {
    w.events.get_mut(&2).expect("the state track")
}

fn put(w: &mut Written, at: i64, value: &[u8]) {
    mode(w).push(Tick(at), Tick(at), 0, value).expect("put");
}

/// A value read: the state's first byte, unknown since a tick, or none yet.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Read {
    Is(u8),
    Unknown(i64),
    Before,
}

/// What run `run` reads at each tick of `at`.
fn reads(store: &Store, run: RunId, at: &[i64]) -> Vec<Read> {
    let r = store.read_run(run).expect("the run opens");
    let read = |t: &i64| {
        let s = r.events.state_at(state_id(), Tick(*t)).expect("the state reads").expect("a state track");
        assert!(s.whole, "nothing lost at {t}: {s:?}");
        match (s.item, s.unknown_since) {
            (Some(i), None) => Read::Is(i.payload[0]),
            (None, Some(since)) => Read::Unknown(since.0),
            (None, None) => Read::Before,
            both => panic!("a value of an unknown state at {t}: {both:?}"),
        }
    };
    at.iter().map(read).collect()
}

/// The gaps the timeline gives, of the run alone and of the track it is put on.
fn holes(store: &Store, run: RunId) -> Vec<TickSpan> {
    let t = store.timeline().expect("timeline");
    let gap = |h: &eventfull_store::Hole| {
        assert_eq!((h.run, h.why), (run, HoleWhy::Gap));
        h.span
    };
    let alone: Vec<TickSpan> = t.run_holes(run, state_id()).expect("the run's holes").iter().map(gap).collect();
    if let Ok(track) = t.track(state_id()) {
        let put: Vec<TickSpan> = track.items(None).expect("items").holes.iter().map(gap).collect();
        assert_eq!(put, alone, "the put track's holes and the run's own");
    }
    alone
}

/// A state, a gap and another state, in a run of `seed`.
fn state_gap_state(w: &mut Written) {
    put(w, 10, b"a");
    assert_eq!(mode(w).gap_from(Tick(50)).expect("gap"), Some(Tick(50)));
    put(w, 80, b"b");
}

const AT: [i64; 6] = [5, 10, 49, 50, 79, 80];
const WANT: [Read; 6] = [
    Read::Before,
    Read::Is(b'a'),
    Read::Is(b'a'),
    Read::Unknown(50),
    Read::Unknown(50),
    Read::Is(b'b'),
];

on_both! {
/// The value is known up to the gap, unknown in it and known again from the next write, live and finished.
fn a_state_a_gap_and_a_state_read_back_live_and_finished(b) {
    let root = common::At::new(b);
    let store = root.store(StoreOptions::deterministic());
    let mut w = begin(&store, 1);
    let run = w.id();
    store.set_current(run).expect("current");
    put(&mut w, 10, b"a");
    assert_eq!(mode(&mut w).gap_from(Tick(50)).expect("gap"), Some(Tick(50)));
    assert_eq!(store.open_gap(run, state_id()), Some(Tick(50)));
    assert_eq!(reads(&store, run, &[49, 50, i64::MAX]), [Read::Is(b'a'), Read::Unknown(50), Read::Unknown(50)]);
    assert_eq!(holes(&store, run), [span(50, i64::MAX)], "to no end while the run goes on");

    put(&mut w, 80, b"b");
    assert_eq!((store.open_gap(run, state_id()), store.gaps(run, state_id())), (None, vec![span(50, 80)]));
    assert_eq!(reads(&store, run, &AT), WANT, "live");
    assert_eq!(holes(&store, run), [span(50, 80)], "live");
    w.close(CloseAs::Closed).expect("close");
    assert_eq!(reads(&store, run, &AT), WANT, "finished");
    assert_eq!(holes(&store, run), [span(50, 80)], "finished");
}
}

on_both! {
/// A subscriber is told of a gap as it is said and as it ends, also by a write of the same value: neither is an item.
fn a_gap_tells_the_store_s_subscribers(b) {
    let root = common::At::new(b);
    let store = root.store(StoreOptions::deterministic());
    let mut w = begin(&store, 1);
    put(&mut w, 10, b"a");
    let mut sub = store.subscribe();
    let woken = Arc::new(AtomicBool::new(false));
    let flag = Arc::clone(&woken);
    sub.on_change(move || flag.store(true, Ordering::Relaxed));
    let mut told = || {
        let changes = sub.take();
        let project = changes.iter().any(|c| matches!(c, eventfull_store::Change::Project { .. }));
        woken.swap(false, Ordering::Relaxed) && project
    };
    told();
    mode(&mut w).gap_from(Tick(50)).expect("gap");
    assert!(told(), "of the loss");
    assert!(!told(), "once");
    put(&mut w, 80, b"a");
    assert!(told(), "of its end");
}
}

on_both! {
/// The value of before the gap written again is no new item, and ends the gap all the same.
fn the_same_value_written_again_ends_a_gap(b) {
    let root = common::At::new(b);
    let store = root.store(StoreOptions::deterministic());
    let mut w = begin(&store, 2);
    let run = w.id();
    store.set_current(run).expect("current");
    put(&mut w, 10, b"a");
    mode(&mut w).gap_from(Tick(50)).expect("gap");
    put(&mut w, 80, b"a");
    let want = [Read::Is(b'a'), Read::Unknown(50), Read::Is(b'a')];
    assert_eq!(reads(&store, run, &[49, 79, 80]), want);
    // the value is known up to 80: a gap cannot start before
    assert_eq!(mode(&mut w).gap_from(Tick(60)).expect("gap"), Some(Tick(81)));
    put(&mut w, 90, b"c");
    w.close(CloseAs::Closed).expect("close");
    assert_eq!(reads(&store, run, &[49, 79, 80, 81, 90]), [want[0], want[1], want[2], Read::Unknown(81), Read::Is(b'c')]);
    assert_eq!(holes(&store, run), [span(50, 80), span(81, 90)]);
}
}

/// Blank bytes at a file's end held records that never reached the disk: the value before them is told as one a newer may
/// hide. The next writer cuts them off, and a reader that follows the file is sure again.
#[test]
fn a_blank_end_leaves_the_value_unsure_until_a_writer_cuts_it_off() {
    let root = common::At::file();
    let store = root.store(StoreOptions::deterministic());
    let mut w = begin(&store, 5);
    let run = w.id();
    put(&mut w, 10, b"a");
    w.close(CloseAs::Closed).expect("close");
    store.close().expect("close the store");
    let path = common::project_path(root.path());
    let open = || Store::open_read(&path, StoreOptions::deterministic(), Follow::OnRefresh).expect("open to read");
    let read = |store: &Store| {
        let r = store.read_run(run).expect("the run opens");
        let s = r.events.state_at(state_id(), Tick(20)).expect("the state reads").expect("a state track");
        assert_eq!(s.item.expect("a value").payload, b"a");
        s.whole
    };
    let follower = open();
    assert!(read(&follower), "a whole file");

    let file = std::fs::OpenOptions::new().write(true).open(&path).expect("open");
    let len = file.metadata().expect("its length").len();
    file.set_len(len + 8192).expect("longer");
    assert!(!read(&open()), "a blank end");
    follower.refresh().expect("followed");
    assert!(!read(&follower), "a blank end, followed");

    let store = root.store(StoreOptions::deterministic());
    assert!(store.project().lost().is_empty(), "{:?}", store.project().lost());
    assert!(read(&store), "cut off by the writer");
    let w = begin(&store, 6);
    follower.refresh().expect("followed");
    assert!(read(&follower), "a file still written");
    w.close(CloseAs::Closed).expect("close");
    store.close().expect("close the store");
    follower.refresh().expect("followed");
    assert!(read(&follower) && read(&open()), "whole again");
}

/// A gap no write ended stays unknown past the run's end; the timeline shows it to the run's last tick.
#[test]
fn a_gap_open_at_the_close_stays_unknown_and_a_reopen_ends_it() {
    let root = common::At::file();
    let store = root.store(StoreOptions::deterministic());
    let mut w = begin(&store, 3);
    let run = w.id();
    let rx = common::track(1, 1, "rx", "a", eventfull_core::EventsDef::INSTANTS);
    w.add_events_track(&rx).expect("rx");
    put(&mut w, 10, b"a");
    mode(&mut w).gap_from(Tick(50)).expect("gap");
    w.push(1, Tick(200), Tick(200), 0, b"x").expect("push");
    w.close(CloseAs::Closed).expect("close");
    store.set_current(run).expect("current");
    assert_eq!(reads(&store, run, &[49, 50, i64::MAX]), [Read::Is(b'a'), Read::Unknown(50), Read::Unknown(50)]);
    assert_eq!(holes(&store, run), [span(50, 201)], "to the run's last tick");
    store.close().expect("close the store");

    let store = root.store(StoreOptions::deterministic());
    let mut w = store.reopen(run, crate::live::options(4, 0)).expect("reopen");
    let mut h = w.events(w.track_number(state_id()).expect("the state track")).expect("its handle");
    assert_eq!(h.gap_from(Tick(300)).expect("gap"), Some(Tick(50)), "in the gap already");
    h.push(Tick(400), Tick(400), 0, b"b").expect("put");
    assert_eq!(h.gap_from(Tick(0)).expect("gap"), Some(Tick(401)), "after the last write");
    drop(h);
    w.close(CloseAs::Closed).expect("close");
    assert_eq!(
        reads(&store, run, &[50, 399, 400, 401]),
        [Read::Unknown(50), Read::Unknown(50), Read::Is(b'b'), Read::Unknown(401)]
    );
}

/// [EventsWriter::gap] keeps no more than the last write's own tick known; [EventsWriter::gap_over] starts where told.
/// Both last until the next write, which may not come before the end they said.
#[test]
fn gap_and_gap_over_make_a_state_unknown_until_its_next_write() {
    let root = common::At::file();
    let store = root.store(StoreOptions::deterministic());
    let mut w = begin(&store, 4);
    let run = w.id();
    assert_eq!(mode(&mut w).gap(Tick(5)).expect("gap"), None, "no value yet");
    assert_eq!(mode(&mut w).gap_from(Tick(5)).expect("gap"), None, "no value yet");
    put(&mut w, 10, b"a");
    assert_eq!(mode(&mut w).gap(Tick(50)).expect("gap"), Some(span(11, 50)));
    let early = mode(&mut w).push(Tick(30), Tick(30), 0, b"b").expect_err("in the gap");
    assert!(
        matches!(early, StoreError::Refused(Refused::BadItem { why: ItemRule::InGap { from: 11, to: 50 }, .. })),
        "{early:?}"
    );
    put(&mut w, 60, b"b");
    let over = mode(&mut w).gap_over(span(60, 70)).expect_err("over the last write");
    assert!(matches!(over, StoreError::Refused(Refused::GapOverItems { end: 61, .. })), "{over:?}");
    mode(&mut w).gap_over(span(70, 90)).expect("gap");
    put(&mut w, 90, b"c");
    w.close(CloseAs::Closed).expect("close");
    let want = [
        Read::Is(b'a'),
        Read::Unknown(11),
        Read::Unknown(11),
        Read::Is(b'b'),
        Read::Is(b'b'),
        Read::Unknown(70),
        Read::Is(b'c'),
    ];
    assert_eq!(reads(&store, run, &[10, 11, 59, 60, 69, 70, 90]), want);
}

/// A late write before the gap changes the value there and leaves the gap open.
#[test]
fn a_late_write_before_a_gap_does_not_end_it() {
    let root = common::At::file();
    let store = root.store(StoreOptions::deterministic());
    let mut w = begin(&store, 5);
    let run = w.id();
    put(&mut w, 10, b"a");
    put(&mut w, 30, b"b");
    mode(&mut w).gap_from(Tick(50)).expect("gap");
    put(&mut w, 20, b"c");
    // the read is of the file: the put is placed there first
    store.project().flush().expect("flush");
    assert_eq!(reads(&store, run, &[20, 30, 50]), [Read::Is(b'c'), Read::Is(b'b'), Read::Unknown(50)]);
    w.close(CloseAs::Closed).expect("close");
}

/// Only a state track whose value is one has a gap from a tick on, and only its writer says it.
#[test]
fn a_gap_from_a_tick_is_refused_elsewhere() {
    let root = common::At::file();
    let store = root.store(StoreOptions::deterministic());
    let mut w = begin(&store, 6);
    let run = w.id();
    let rx = common::track(1, 1, "rx", "a", eventfull_core::EventsDef::INSTANTS);
    w.add_events_track(&rx).expect("rx");
    w.add_events_track(&common::keyed_track()).expect("keyed track");
    let wrong = |e: StoreError| matches!(e, StoreError::Refused(Refused::WrongKind { .. }));
    for number in [1, 3] {
        let h = w.events.get_mut(&number).expect("a track");
        assert!(wrong(h.gap_from(Tick(5)).expect_err("no state")), "track {number}");
    }
    let keyed = w.events.get_mut(&3).expect("keyed");
    assert!(wrong(keyed.gap(Tick(5)).expect_err("keyed")));
    assert!(wrong(keyed.gap_over(span(5, 6)).expect_err("keyed")));
    let call = CallOwned::GapFrom(GapFrom { run, track: state_id(), from: Tick(5) });
    let by_hand = store.project().call(call).expect_err("the writer's own");
    assert!(matches!(by_hand, StoreError::Refused(Refused::OwnApi { .. })), "{by_hand:?}");
}

/// A follower reads the gap as far as the file says: open, then ended.
#[test]
fn a_follower_reads_a_gap_open_and_ended() {
    let root = common::At::file();
    let store = root.store(StoreOptions::deterministic());
    let mut w = begin(&store, 7);
    let run = w.id();
    store.set_current(run).expect("current");
    put(&mut w, 10, b"a");
    mode(&mut w).gap_from(Tick(50)).expect("gap");
    w.seal_all().expect("on disk");
    let r = Store::open_read(&common::project_path(root.path()), StoreOptions::deterministic(), Follow::OnRefresh).expect("open to read");
    r.refresh().expect("refresh");
    assert_eq!(reads(&r, run, &[49, 50, 90]), [Read::Is(b'a'), Read::Unknown(50), Read::Unknown(50)]);
    assert_eq!(holes(&r, run), [span(50, i64::MAX)]);
    put(&mut w, 80, b"b");
    w.seal_all().expect("on disk");
    r.refresh().expect("refresh");
    assert_eq!(reads(&r, run, &AT), WANT);
    assert_eq!(holes(&r, run), [span(50, 80)]);
    drop(w);
}

/// The project cut at every block boundary, as a kill leaves it, opened again: what is read is what was said up to
/// there, never the old value past a gap that was kept.
#[test]
fn a_run_killed_at_any_block_never_reads_the_old_value_in_a_gap() {
    let root = common::At::file();
    let store = root.store(StoreOptions::deterministic());
    let mut w = begin(&store, 8);
    let run = w.id();
    state_gap_state(&mut w);
    w.seal_all().expect("on disk");
    let bytes = std::fs::read(common::project_path(root.path())).expect("the file");
    drop(w);
    let mut seen = std::collections::BTreeSet::new();
    let mut end = 0;
    while let Some(len) = bytes.get(end..).and_then(|b| ww_tape::block_len(b).ok()) {
        end += len;
        let Some(kept) = bytes.get(..end) else { break };
        let cut = common::At::file();
        std::fs::write(common::project_path(cut.path()), kept).expect("cut");
        let Ok(store) = Store::open(&common::project_path(cut.path()), StoreOptions::deterministic()) else {
            continue;
        };
        let Some(state) = store.project().state().runs.remove(&run) else {
            continue;
        };
        if !state.tracks.contains(&state_id()) {
            continue;
        }
        let said = !state.gaps.is_empty() || !state.open_gaps.is_empty();
        let got = reads(&store, run, &[10, 60, 80]);
        let written = store.read_run(run).expect("the run").events.items(state_id(), None).expect("items").items.len();
        let want = match (written, said) {
            (0, false) => [Read::Before; 3],
            (1, false) => [Read::Is(b'a'); 3],
            (1, true) => [Read::Is(b'a'), Read::Unknown(50), Read::Unknown(50)],
            (2, true) => [Read::Is(b'a'), Read::Unknown(50), Read::Is(b'b')],
            other => panic!("items without the gap before them: {other:?} at {end}"),
        };
        assert_eq!(got, want, "cut at {end}");
        seen.insert((written, said));
    }
    assert!(seen.contains(&(1, true)) && seen.contains(&(2, true)), "cut in the gap and after it: {seen:?}");
}

/// A compact, a cut into pieces, a copy of the run and a straighten keep the gap.
#[test]
fn a_gap_is_kept_by_every_rewrite_of_the_project() {
    let check = |path: &Path, options: StoreOptions, run, how: &str| {
        let store = Store::open(path, options).unwrap_or_else(|e| panic!("{how}: {e}"));
        assert_eq!(reads(&store, run, &AT), WANT, "{how}");
        assert_eq!(holes(&store, run), [span(50, 80)], "{how}");
        store.close().expect("closed");
    };
    let dir = tempfile::tempdir().expect("scratch");
    let options = StoreOptions::deterministic;
    let path = dir.path().join("p.wwt");
    let store = Store::open(&path, options()).expect("open");
    let mut hidden = begin(&store, 9);
    put(&mut hidden, 1, b"z");
    let gone = hidden.id();
    hidden.close(CloseAs::Closed).expect("close");
    let mut w = begin(&store, 10);
    let run = w.id();
    state_gap_state(&mut w);
    w.close(CloseAs::Closed).expect("close");
    store.set_current(run).expect("current");
    let copy = dir.path().join("copy.wwt");
    store.copy_runs(store.project().id(), &[run].into(), &copy).expect("copied");
    store.delete_run(gone).expect("deleted");
    store.compact().expect("compacted");
    assert_eq!(reads(&store, run, &AT), WANT, "compacted under the store");
    store.close().expect("closed");
    check(&path, options(), run, "compacted");
    let read = Store::open_read(&copy, options(), Follow::OnRefresh).expect("the copy opens");
    assert_eq!(reads(&read, run, &AT), WANT, "copied");

    let folder = dir.path().join("folder.wwt");
    let pieces = || StoreOptions::new(ProjectOptions { layout: ProjectLayout::Pieces, ..ProjectOptions::deterministic() });
    let store = Store::open(&folder, pieces()).expect("open");
    let mut w = begin(&store, 11);
    let run = w.id();
    put(&mut w, 10, b"a");
    store.project().cut().expect("cut");
    mode(&mut w).gap_from(Tick(50)).expect("gap");
    store.project().cut().expect("cut");
    put(&mut w, 80, b"b");
    store.project().cut().expect("cut");
    w.close(CloseAs::Closed).expect("close");
    store.set_current(run).expect("current");
    store.close().expect("closed");
    check(&folder, pieces(), run, "in pieces");
}

/// A straightened run keeps the gaps of its tracks, one left open too.
#[test]
fn a_straightened_run_keeps_the_gaps() {
    let root = common::At::file();
    let store = root.store(StoreOptions::deterministic());
    let mut w = begin(&store, 12);
    let rx = common::track(1, 1, "rx", "a", eventfull_core::EventsDef::INSTANTS);
    let h =
        w.w.add_events_track_with(&rx, EventsOptions { window: Some(1), ..EventsOptions::default() })
            .expect("rx");
    w.events.insert(1, h);
    // a late item makes a backfill run
    for t in [100, 200, 300, 400, 500, 5] {
        w.push(1, Tick(t), Tick(t), 0, b"x").expect("push");
    }
    state_gap_state(&mut w);
    mode(&mut w).gap_from(Tick(90)).expect("gap");
    w.events.get_mut(&1).expect("rx").gap(Tick(600)).expect("gap");
    w.push(1, Tick(600), Tick(600), 0, b"y").expect("push");
    let run = w.id();
    assert!(w.close(CloseAs::Closed).expect("close").backfill.is_some(), "a backfill run");
    let s = store.straighten(run).expect("straighten").expect("there was a backfill run");
    assert_eq!(reads(&store, s.run, &AT), WANT);
    assert_eq!(reads(&store, s.run, &[89, 90]), [Read::Is(b'b'), Read::Unknown(90)]);
    let id = eventfull_store::describe::track_def_id(&rx);
    assert_eq!(store.gaps(s.run, id), store.gaps(run, id));
    assert_eq!(store.gaps(s.run, id).len(), 1);
}

/// A run read while its writer loses the value and writes it again: a gap read has its end's write with it, and a write
/// read has the gap before it, wherever between two of them the reader opened or refreshed.
#[test]
fn a_reader_racing_the_writer_never_reads_the_old_value_past_a_gap() {
    const WRITES: u8 = 200;
    let root = common::At::file();
    let store = root.store(StoreOptions::deterministic());
    let mut w = begin(&store, 9);
    let run = w.id();
    put(&mut w, 0, &[0]);
    let check = |r: &eventfull_store::HeldRun, how: &str| {
        let read = |t: i64| {
            let s = r.events.state_at(state_id(), Tick(t)).expect("the state reads").expect("a state track");
            s.item.map(|i| i.payload[0])
        };
        for k in 0..WRITES - 1 {
            let (lost, next) = (read(i64::from(k) * 100 + 50), read(i64::from(k) * 100 + 100));
            if lost.is_none() {
                assert_ne!(next, Some(k), "{how}: the value of before the gap at {k} read past it");
            }
            if next == Some(k + 1) {
                assert_eq!(lost, None, "{how}: the gap before write {} is known", k + 1);
            }
        }
    };
    std::thread::scope(|s| {
        let writer = s.spawn(|| {
            for k in 1..WRITES {
                let at = i64::from(k) * 100;
                mode(&mut w).gap_from(Tick(at - 50)).expect("gap");
                put(&mut w, at, &[k]);
            }
        });
        let mut held = store.read_run(run).expect("the run opens");
        while !writer.is_finished() {
            check(&store.read_run(run).expect("the run opens"), "opened");
            assert!(store.refresh_held(&mut held).failed.is_none(), "refreshed");
            check(&held, "refreshed");
        }
    });
}
