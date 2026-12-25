//! The clock graph: map tracks as results, manual segments over them, the forest rule and conversions (CORE-28).

use std::num::NonZeroUsize;

use eventfull_core::{CallOwned, DropMapSegment, EventsDef, PutMapSegment, RunId};
use eventfull_store::describe::track_def_id;
use eventfull_store::{
    Catalogue, ClockGraph, CloseAs, MapSource, Refused, RouteRefused, Store, StoreError, StoreOptions, StoreWriter, map_track_def,
};
use eventfull_time::{At, Clock, ClockKey, ClockMap, MapSegment, Ratio64, Rounding, Tick, TimeOrder};

use crate::common::{self, HOST};
use crate::live::options;

/// The device's first boot and the boot after its restart: a restart is a new clock.
const BOOT1: ClockKey = ClockKey(0xb001);
const BOOT2: ClockKey = ClockKey(0xb002);
const VIDEO: ClockKey = ClockKey(0x1d0);

/// A 1 MHz crystal 50 ppm fast, counted on a 1 ns host clock: 1000.05 host ticks per device tick.
fn drift() -> Ratio64 {
    Ratio64::new(20_001, 20).expect("positive")
}

const BOOT1_TICKS: i64 = 30_000_000;
const BOOT1_AT: i64 = 1_000_000_000;
const BOOT2_AT: i64 = 31_700_000_000;

fn segment(a0: i64, a1: Option<i64>, b0: i64, slope: Ratio64, error: u64) -> MapSegment {
    MapSegment::new(Tick(a0), a1.map(Tick), Tick(b0), slope, error).expect("not empty")
}

fn open(root: &std::path::Path) -> Store {
    Store::open(&common::project_path(root), StoreOptions::deterministic()).expect("open")
}

/// A run on the host and both boots' clocks, with a device track on each boot and the maps of both boots to the host
/// as map tracks; closed and made current.
fn drive(store: &Store) -> RunId {
    let mut w: StoreWriter = store.begin_run(&common::run_record(1), options(4, 0)).expect("begin");
    w.add_clock(&common::clock(HOST, "host")).expect("clock");
    let boot1 = common::clock(BOOT1, "boot1");
    let boot2 = common::clock(BOOT2, "boot2");
    w.add_clock(&boot1).expect("clock");
    w.add_clock(&boot2).expect("clock");
    let mut one = w.add_map_track(&boot1, HOST, false).expect("map track");
    one.push(&segment(0, Some(BOOT1_TICKS), BOOT1_AT, drift(), 0)).expect("push");
    drop(one);
    let mut two = w.add_map_track(&boot2, HOST, false).expect("map track");
    two.push(&segment(0, None, BOOT2_AT, drift(), 0)).expect("push");
    drop(two);
    for (number, clock) in [(10, 2), (11, 3)] {
        let def = common::track(number, clock, "dev.rx", &number.to_string(), EventsDef::INSTANTS);
        let mut h = w.add_events_track(&def).expect("track");
        for t in [0, 1_234_567, BOOT1_TICKS - 1] {
            h.push(Tick(t), Tick(t), 0, b"x").expect("push");
        }
    }
    let id = w.id();
    w.close(CloseAs::Closed).expect("close");
    store.set_current(id).expect("current");
    id
}

/// Every item of each boot's track lands on the host within one tick of its true time, through one map.
fn assert_items_line_up(store: &Store, graph: &ClockGraph) {
    let timeline = store.timeline().expect("timeline");
    for (number, boot, at) in [(10, BOOT1, BOOT1_AT), (11, BOOT2, BOOT2_AT)] {
        let id = track_def_id(&common::track(number, 2, "dev.rx", &number.to_string(), EventsDef::INSTANTS));
        let t = timeline.track(id).expect("track");
        assert_eq!(t.clock, Some(boot));
        let mut cursor = t.cursor(None).expect("cursor");
        let batch = cursor.next_batch(NonZeroUsize::new(16).expect("not zero")).expect("read").expect("items");
        assert_eq!(batch.items.len(), 3);
        for i in batch.items {
            let c = graph.convert(At::new(boot, Tick(i.start)), HOST, Rounding::NearestEven).expect("converts");
            let truth_x20 = i128::from(at) * 20 + i128::from(i.start) * 20_001;
            let off = (i128::from(c.mapped.at.tick.0) * 20 - truth_x20).abs();
            assert!(off <= 20, "boot {boot:?} tick {}: {off}/20 ns off", i.start);
            assert_eq!(c.used.len(), 1);
            assert!(!c.used.iter().any(|u| u.backward || u.manual));
        }
    }
}

#[test]
fn a_drifting_device_with_a_restart_lines_up_with_the_host_within_one_tick() {
    let root = tempfile::tempdir().expect("scratch");
    let store = open(root.path());
    let run = drive(&store);
    let graph = store.clock_graph().expect("graph");
    assert!(graph.loops().is_empty() && graph.failed().is_empty(), "{graph:?}");
    let one = graph.current(BOOT1, HOST).expect("boot 1's map");
    let track = track_def_id(&map_track_def(1, 2, BOOT1, HOST));
    assert_eq!(one.source, MapSource::Track { track, runs: vec![run] });
    assert_items_line_up(&store, &graph);
    // the last item of boot 1 is before the first of boot 2 on the host, error bounds counted
    let last = graph.convert(At::new(BOOT1, Tick(BOOT1_TICKS - 1)), HOST, Rounding::Ceil).expect("converts");
    let first = graph.convert(At::new(BOOT2, Tick(0)), HOST, Rounding::Floor).expect("converts");
    assert_eq!(last.mapped.order(&first.mapped), Some(TimeOrder::Before));
    // boot 1 reaches boot 2 through the host, but the boots never ran at once
    let route = graph.route(BOOT1, BOOT2).expect("a path through the host");
    assert_eq!(graph.path(BOOT1, BOOT2), Some(vec![BOOT1, HOST, BOOT2]));
    assert_eq!(route.used.iter().map(|u| u.backward).collect::<Vec<_>>(), [false, true]);
    assert_eq!(route.map.segments(), &[], "the boots never ran at once");
    assert!(route.convert(At::new(BOOT1, Tick(5)), Rounding::Floor).is_err(), "unmapped, not guessed");
}

#[test]
fn a_manual_shift_moves_conversions_and_rewrites_no_item() {
    let root = tempfile::tempdir().expect("scratch");
    let store = open(root.path());
    drive(&store);
    let before = store.clock_graph().expect("graph");
    let at = |t: i64| At::new(BOOT1, Tick(t));
    let host = |g: &ClockGraph, t: i64| g.convert(at(t), HOST, Rounding::Floor).expect("converts").mapped.at.tick.0;
    let items = |s: &Store| {
        let id = track_def_id(&common::track(10, 2, "dev.rx", "10", EventsDef::INSTANTS));
        let t = s.timeline().expect("timeline").track(id).expect("track");
        let mut c = t.cursor(None).expect("cursor");
        c.next_batch(NonZeroUsize::new(16).expect("not zero")).expect("read").expect("items").items
    };
    let read_before = items(&store);
    // the device's time base jumped at tick 1_000_000: from there on its ticks are 2 ms later on the host
    let from = 1_000_000;
    let shifted = segment(from, Some(BOOT1_TICKS), host(&before, from) + 2_000_000, drift(), 0);
    let put = CallOwned::PutMapSegment(PutMapSegment {
        from: BOOT1,
        to: HOST,
        segment: shifted,
        one_way: false,
        from_run: None,
        to_run: None,
    });
    store.call(put).expect("put");
    let after = store.clock_graph().expect("graph");
    assert!(after.current(BOOT1, HOST).expect("map").manual);
    assert_eq!(host(&after, 10), host(&before, 10), "before the jump nothing moves");
    assert_eq!(host(&after, 1_234_567) - host(&before, 1_234_567), 2_000_000);
    assert_eq!(items(&store), read_before, "the items read as they were written");
    let used = after.convert(at(1_234_567), HOST, Rounding::Floor).expect("converts").used;
    assert!(used.first().is_some_and(|u| u.manual));
    // dropped, the estimate is in force again
    store
        .call(CallOwned::DropMapSegment(DropMapSegment {
            from: BOOT1,
            to: HOST,
            a0: Tick(from),
            from_run: None,
            to_run: None,
        }))
        .expect("drop");
    assert_eq!(host(&store.clock_graph().expect("graph"), 1_234_567), host(&before, 1_234_567));
}

/// A clock that counts the rows of a table has no time: no map leads to or from it, whoever puts it.
#[test]
fn a_clock_of_places_takes_no_map() {
    const ROWS: ClockKey = ClockKey(0x0de5);
    let root = tempfile::tempdir().expect("scratch");
    let store = open(root.path());
    let mut w = store.begin_run(&common::run_record(1), options(4, 0)).expect("begin");
    let (rows, host) = (Clock::order(ROWS, "rows".into()), common::clock(HOST, "host"));
    let number = w.add_clock(&rows).expect("clock");
    w.add_clock(&host).expect("clock");
    let refused = |e: StoreError| assert!(matches!(e, StoreError::Refused(Refused::MapOfPlaces { clock: ROWS })), "{e}");
    let map = ClockMap::new(HOST, ROWS, vec![segment(0, None, 0, Ratio64::ONE, 0)]).expect("a map");
    refused(w.add_map(&map).expect_err("a map of the run"));
    refused(w.add_map_track(&rows, HOST, false).map(|_| ()).expect_err("a map track from it"));
    refused(w.add_map_track(&host, ROWS, false).map(|_| ()).expect_err("a map track to it"));
    let mut h = w
        .add_events_track(&common::track(10, number, "table.row", "10", EventsDef::INSTANTS))
        .expect("track");
    h.push(Tick(0), Tick(0), 0, b"x").expect("push");
    drop(h);
    let id = w.id();
    w.close(CloseAs::Closed).expect("close");
    drop((w, store));
    let store = open(root.path());
    let by_hand = CallOwned::PutMapSegment(PutMapSegment {
        from: HOST,
        to: ROWS,
        segment: segment(0, None, 0, Ratio64::ONE, 0),
        one_way: false,
        from_run: Some(id),
        to_run: Some(id),
    });
    refused(store.call(by_hand).map(|_| ()).expect_err("a segment by hand"));
    let kept = store.clock_graph().expect("graph");
    assert_eq!(
        kept.names().said(eventfull_core::ClockRef { key: ROWS, run: Some(id) }).map(|s| s.1),
        Some(eventfull_time::ClockOrigin::Order)
    );
}

#[test]
fn a_map_that_would_close_a_loop_is_refused_or_left_out_and_named() {
    let root = tempfile::tempdir().expect("scratch");
    let store = open(root.path());
    drive(&store);
    // host to boot 1 again, by hand: boot 1 to the host is a map already
    let back = CallOwned::PutMapSegment(PutMapSegment {
        from: HOST,
        to: BOOT1,
        segment: segment(0, None, 0, Ratio64::ONE, 0),
        one_way: false,
        from_run: None,
        to_run: None,
    });
    assert!(matches!(store.call(back), Err(StoreError::Refused(Refused::MapLoop { from: HOST, to: BOOT1 }))));
    let selfish = CallOwned::PutMapSegment(PutMapSegment {
        from: BOOT1,
        to: BOOT1,
        segment: segment(0, None, 0, Ratio64::ONE, 0),
        one_way: false,
        from_run: None,
        to_run: None,
    });
    assert!(matches!(store.call(selfish), Err(StoreError::Refused(Refused::MapLoop { .. }))));
    // a later run's definitions map boot 1 to boot 2: the map tracks came first, so this one closes the loop
    let mut w: StoreWriter = store.begin_run(&common::run_record(2), options(4, 0)).expect("begin");
    w.add_clock(&common::clock(BOOT1, "boot1")).expect("clock");
    w.add_clock(&common::clock(BOOT2, "boot2")).expect("clock");
    w.add_map(&ClockMap::offset(BOOT1, BOOT2, Tick(0), Tick(0))).expect("map");
    let run = w.id();
    let graph = store.clock_graph().expect("graph");
    let [l] = graph.loops() else {
        panic!("one loop: {:?}", graph.loops())
    };
    assert_eq!((l.from, l.to, &l.source), (BOOT1, BOOT2, &MapSource::Described { run }));
    assert_eq!(l.path, [BOOT1, HOST, BOOT2]);
    assert!(graph.current(BOOT1, BOOT2).is_none());
    drop(w);
}

#[test]
fn runs_that_give_differing_maps_are_a_conflict() {
    let root = tempfile::tempdir().expect("scratch");
    let store = open(root.path());
    let mut writers = Vec::new();
    let mut ids = Vec::new();
    for (seed, b0) in [(1, 500), (2, 700)] {
        let mut w: StoreWriter = store.begin_run(&common::run_record(seed), options(4, 0)).expect("begin");
        w.add_clock(&common::clock(HOST, "host")).expect("clock");
        w.add_clock(&common::clock(BOOT1, "boot1")).expect("clock");
        w.add_map(&ClockMap::offset(BOOT1, HOST, Tick(0), Tick(b0))).expect("map");
        ids.push(w.id());
        writers.push(w);
    }
    ids.sort();
    let graph = store.clock_graph().expect("graph");
    let [c] = graph.conflicts() else {
        panic!("one conflict: {:?}", graph.conflicts())
    };
    assert_eq!(c.runs, ids);
    let current = graph.current(BOOT1, HOST).expect("the first run's map");
    assert_eq!(current.source, MapSource::Described { run: ids[0] });
    assert!(graph.loops().is_empty(), "one pair is one edge");
}

#[test]
fn a_one_way_edit_map_converts_forward_only() {
    let root = tempfile::tempdir().expect("scratch");
    let store = open(root.path());
    // an edit: video [0, 100) shows host [1000, 1100), video [100, 200) replays host [1040, 1090) at half speed
    let half = Ratio64::new(1, 2).expect("positive");
    for (s, one_way) in [
        (segment(0, Some(100), 1_000, Ratio64::ONE, 0), true),
        (segment(100, Some(200), 1_040, half, 0), true),
    ] {
        store
            .call(CallOwned::PutMapSegment(PutMapSegment {
                from: VIDEO,
                to: HOST,
                segment: s,
                one_way,
                from_run: None,
                to_run: None,
            }))
            .expect("put");
    }
    let graph = store.clock_graph().expect("graph");
    let edit = graph.current(VIDEO, HOST).expect("the edit");
    assert!(edit.map.is_one_way());
    assert_eq!(edit.source, MapSource::Manual);
    let on_host = |t: i64| graph.convert(At::new(VIDEO, Tick(t)), HOST, Rounding::Floor).expect("forward").mapped.at.tick;
    assert_eq!(on_host(50), on_host(120), "the replay shows host tick 1050 again");
    assert_eq!(graph.route(HOST, VIDEO), Err(RouteRefused::OneWay { from: VIDEO, to: HOST }));
    let pieces = edit.map.pieces(eventfull_time::TickSpan::new(Tick(1_045), Tick(1_055)).expect("ordered"));
    assert_eq!(pieces.len(), 2, "host ticks [1045, 1055) show twice: {pieces:?}");
}

#[test]
fn a_map_track_joins_clocks_in_the_catalogue_and_its_items_are_structural() {
    let root = tempfile::tempdir().expect("scratch");
    let store = open(root.path());
    let mut sub = store.subscribe();
    let mut cat = Catalogue::new();
    drive(&store);
    assert!(cat.refresh(&store, &sub.take()).expect("refresh"));
    let tracks = cat.tracks();
    assert!(tracks.has_path(BOOT1, BOOT2), "both boots reach the host");
    assert!(tracks.clock_graph().current(BOOT2, HOST).is_some());
    let map_track = track_def_id(&map_track_def(2, 3, BOOT2, HOST));
    assert!(
        cat.structural(&[eventfull_store::Change::Track {
            run: tracks.get(map_track).expect("map track").run,
            track: map_track,
            version: 9
        }]),
        "a map track's items change the clock graph"
    );
}
