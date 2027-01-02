//! Layers of one track on two clocks: each placed on the track's clock through the route of the clock graph, put
//! accepted, read where the route maps it; no route stays refused or missing; a moved map moves its layer (CORE-196).

use eventfull_core::{CallOwned, ClockSpan, DropMapSegment, Ends, EventsDef, PutMapSegment, RunId, RunRecordOwned};
use eventfull_store::{
    Aborted, Apart, ClockRanges, CloseAs, Covered, HoleWhy, ItemsAsk, LaneAsk, LaneEnd, LaneItemsLimits, LaneRanges, LaneTrack, Missing,
    Owner, RunOptions, RunRefused, Stale, Store, StoreError, StoreOptions, TrackState,
};
use eventfull_time::{ClockKey, MapSegment, Tick, TickSpan};
use exact_units::{Magnitude, Ratio64};
use ww_tape::{Element, SampleShape, TrackDefOwned};

use crate::common::on_both;
use crate::common::{self, DEV, HOST};
use crate::grid_tracks::{PERIOD, frequency, grid};
use crate::live::{options, track_id};
use crate::series::{series_track, wave_i32};

const SPANS: EventsDef = EventsDef { ends: Ends::Spans, flags: false };

/// Where tick 0 of the device's clock lies on the host's, by the manual offset segment.
const SHIFT: i64 = 1000;

fn open(at: &common::At) -> common::Opened {
    at.store(StoreOptions::deterministic())
}

fn span(a: i64, b: i64) -> TickSpan {
    TickSpan::new(Tick(a), Tick(b)).expect("ordered")
}

/// A closed run of seed `seed` with track `rx` on `clock` holding each of `items` (start, end).
fn write(store: &Store, seed: u64, clock: ClockKey, items: &[(i64, i64)]) -> RunId {
    let record: RunRecordOwned = common::run_record(seed);
    let mut w = common::W::new(store.begin_run(&record, options(4, 0)).expect("begin"));
    w.add_clock(&common::clock(HOST, "host")).expect("clock");
    w.add_clock(&common::clock(DEV, "dev")).expect("clock");
    let number = if clock == HOST { 1 } else { 2 };
    w.add_events_track(&common::track(1, number, "rx", "a", SPANS)).expect("track");
    for (s, e) in items {
        w.push(1, Tick(*s), Tick(*e), 0, b"x").expect("no item is refused");
    }
    let id = w.id();
    w.close(CloseAs::Closed).expect("close");
    id
}

/// The manual segment from the device's clock to the host's: device tick 0 on, at host tick `b0`.
fn place_dev(store: &Store, b0: i64) {
    let segment = MapSegment::new(Tick(0), None, Tick(b0), Ratio64::ONE, 0).expect("not empty");
    store
        .call(CallOwned::PutMapSegment(PutMapSegment {
            from: DEV,
            to: HOST,
            segment,
            one_way: false,
            from_run: None,
            to_run: None,
        }))
        .expect("put the segment");
}

fn put(store: &Store, run: RunId, range: Option<ClockSpan>) {
    store.put(run, &[track_id()], range, Aborted::Refuse).expect("put");
}

/// (start, end, run) of every item of the track as the timeline reads it now, and its holes' spans.
fn read(store: &Store, range: Option<TickSpan>) -> (Vec<(i64, i64, RunId)>, Vec<TickSpan>) {
    let t = store.timeline().expect("timeline").track(track_id()).expect("track");
    let r = t.items(range).expect("items");
    (
        r.items.iter().map(|i| (i.start, i.end, i.run())).collect(),
        r.holes.iter().map(|h| h.span).collect(),
    )
}

fn refused(e: StoreError) -> RunRefused {
    match e {
        StoreError::Runs(r) => r,
        other => panic!("not a refusal of the runs: {other}"),
    }
}

on_both! {
fn two_runs_on_two_clocks_show_at_their_mapped_places(b) {
    let root = common::At::new(b);
    let store = open(&root);
    place_dev(&store, SHIFT);
    let dev = write(&store, 1, DEV, &[(5, 5), (6, 8)]);
    let host = write(&store, 2, HOST, &[(0, 0), (1, 1), (2, 2)]);
    put(&store, dev, None);
    // a put without a range would hide every layer below it
    put(&store, host, Some(ClockSpan { clock: HOST, span: span(0, 3) }));
    let t = store.timeline().expect("timeline").track(track_id()).expect("track");
    assert_eq!(t.clock, Some(HOST), "the newest giving run's clock");
    assert!(t.layers.iter().all(|l| l.state == TrackState::Present), "both present: {:?}", t.layers);
    assert_eq!(t.layers[0].reach, Some(span(1005, 1008)), "the device run's extent, placed");
    let (items, holes) = read(&store, None);
    assert_eq!(items, [(0, 0, host), (1, 1, host), (2, 2, host), (1005, 1005, dev), (1006, 1008, dev)], "each at its place");
    assert_eq!(holes, [], "nothing missing");
    let (inside, _) = read(&store, Some(span(1006, 1007)));
    assert_eq!(inside, [(1006, 1008, dev)], "a range of the track's clock reads the placed items");
    let owner = |run| Some(Owner { run, state: TrackState::Present });
    assert_eq!(
        t.coverage(span(0, 1010)),
        [
            Covered { span: span(0, 3), owner: owner(host) },
            Covered { span: span(3, 1005), owner: None },
            Covered { span: span(1005, 1008), owner: owner(dev) },
            Covered { span: span(1008, 1010), owner: None },
        ],
        "each run owns its placed ticks"
    );
}
}

on_both! {
fn a_layer_with_a_range_on_its_own_clock_covers_its_image(b) {
    let root = common::At::new(b);
    let store = open(&root);
    place_dev(&store, SHIFT);
    let host_items: Vec<(i64, i64)> = (1000..1010).map(|t| (t, t)).collect();
    let host = write(&store, 1, HOST, &host_items);
    let dev = write(&store, 2, DEV, &(0..10).map(|t| (t, t)).collect::<Vec<_>>());
    put(&store, host, None);
    put(&store, dev, Some(ClockSpan { clock: DEV, span: span(2, 5) }));
    let t = store.timeline().expect("timeline").track(track_id()).expect("track");
    assert_eq!(t.clock, Some(DEV), "the newest giving run's clock");
    let starts = |store: &Store| -> Vec<(i64, RunId)> { read(store, None).0.into_iter().map(|(s, _, r)| (s, r)).collect() };
    let mut want: Vec<(i64, RunId)> = (0..2).map(|s| (s, host)).collect();
    want.extend((2..5).map(|s| (s, dev)));
    want.extend((5..10).map(|s| (s, host)));
    assert_eq!(starts(&store), want, "the host run placed on the device's clock below the range");

    // a host put on top: the track counts the host's clock, the device run's range is placed on it
    put(&store, host, Some(ClockSpan { clock: HOST, span: span(1009, 1010) }));
    let t = store.timeline().expect("timeline").track(track_id()).expect("track");
    assert_eq!(t.clock, Some(HOST), "the newest giving run's clock");
    assert_eq!(t.layers[1].reach, Some(span(1002, 1005)), "the range's image");
    let want: Vec<(i64, RunId)> = want.into_iter().map(|(s, r)| (s + SHIFT, r)).collect();
    assert_eq!(starts(&store), want, "the device run replaces the host's over its range's image");
}
}

on_both! {
fn a_clock_with_no_route_stays_refused_and_missing(b) {
    let root = common::At::new(b);
    let store = open(&root);
    let host = write(&store, 1, HOST, &[(0, 0), (1, 1)]);
    let dev = write(&store, 2, DEV, &[(5, 5)]);
    put(&store, host, None);
    let e = store.put(dev, &[track_id()], None, Aborted::Refuse).expect_err("no route");
    assert!(matches!(refused(e), RunRefused::OtherClock { clock: HOST, .. }), "refused without a route");
    let e = store.put(host, &[track_id()], Some(ClockSpan { clock: DEV, span: span(0, 5) }), Aborted::Refuse);
    assert!(matches!(refused(e.expect_err("no route")), RunRefused::OtherClock { .. }), "a range on an unrouted clock too");

    place_dev(&store, SHIFT);
    put(&store, dev, Some(ClockSpan { clock: DEV, span: span(5, 6) }));
    store
        .call(CallOwned::DropMapSegment(DropMapSegment { from: DEV, to: HOST, a0: Tick(0), from_run: None, to_run: None }))
        .expect("drop the segment");
    let t = store.timeline().expect("timeline").track(track_id()).expect("track");
    assert_eq!(t.clock, Some(DEV), "the newest giving run's clock");
    assert_eq!(t.layers[0].state, TrackState::Missing(Missing::OtherClock { clock: HOST }), "the host run lost its route");
}
}

on_both! {
fn a_moved_segment_moves_only_its_layer(b) {
    let root = common::At::new(b);
    let store = open(&root);
    place_dev(&store, SHIFT);
    let dev = write(&store, 1, DEV, &[(5, 5)]);
    let host = write(&store, 2, HOST, &[(0, 0), (3000, 3000)]);
    put(&store, dev, None);
    put(&store, host, Some(ClockSpan { clock: HOST, span: span(0, 1) }));
    put(&store, host, Some(ClockSpan { clock: HOST, span: span(3000, 3001) }));
    let before = read(&store, None).0;
    assert_eq!(before, [(0, 0, host), (1005, 1005, dev), (3000, 3000, host)]);
    place_dev(&store, 2 * SHIFT);
    let after = read(&store, None).0;
    assert_eq!(after, [(0, 0, host), (2005, 2005, dev), (3000, 3000, host)], "the device run moved, the host's stayed");
}
}

crate::common::on_both_and_folder! {
fn a_series_on_another_clock_reads_at_its_mapped_ticks(b) {
    let root = common::At::new(b);
    let store = open(&root);
    place_dev(&store, SHIFT);
    let def = |clock| {
        let shape = SampleShape::scalar(ww_tape::ElementDesc::of(Element::I32));
        series_track(10, clock, "adc.v", shape, Ratio64::new(10, 1).expect("positive"), Magnitude::pow10(-3))
    };
    let id = eventfull_store::describe::track_def_id(&def(1));
    let series = |seed: u64, clock: u32, first: i64, values: &[i32]| {
        let mut w = common::W::new(store.begin_run(&common::run_record(seed), RunOptions::deterministic()).expect("begin"));
        w.add_clock(&common::clock(HOST, "host")).expect("clock");
        w.add_clock(&common::clock(DEV, "dev")).expect("clock");
        let codec = eventfull_store::default_codec(ww_tape::ElementDesc::of(Element::I32));
        w.add_series_track(&def(clock), Tick(first), codec).expect("track");
        w.push_samples(10, values).expect("samples");
        let run = w.id();
        w.close(CloseAs::Closed).expect("close");
        run
    };
    let (a, d) = (wave_i32(10, 1), wave_i32(5, 2));
    let dev = series(1, 2, 0, &d);
    let host = series(2, 1, 0, &a);
    store.put(dev, &[id], None, Aborted::Refuse).expect("put");
    store.put(host, &[id], Some(ClockSpan { clock: HOST, span: span(0, 100) }), Aborted::Refuse).expect("put");
    let t = store.timeline().expect("timeline").track(id).expect("track");
    let m = t.series_merge().expect("a series");
    let ticks: Vec<(RunId, Option<i64>, Option<i64>)> =
        m.stretches.iter().map(|s| (m.sources[s.source].run, s.first_tick(), s.last_tick())).collect();
    assert_eq!(ticks, [(host, Some(0), Some(90)), (dev, Some(1000), Some(1040))], "the device's samples on the host's ticks");
    let reads = t.series().expect("reads");
    let parts = reads.samples::<i32>(span(1000, 1050)).expect("samples");
    let values: Vec<i32> = parts.iter().flat_map(|p| p.read.runs.iter().flat_map(|r| r.values.clone())).collect();
    assert_eq!(values, d, "read at the placed ticks");
}
}

on_both! {
fn a_grid_on_another_clock_is_placed_by_its_route(b) {
    let root = common::At::new(b);
    let store = open(&root);
    place_dev(&store, SHIFT);
    let def = |clock| TrackDefOwned { clock: common::track(1, clock, "spectrum", "s", SPANS).clock, ..grid(1, frequency()) };
    let id = eventfull_store::describe::track_def_id(&def(1));
    let grid = |seed: u64, clock: u32, steps: u64| {
        let mut w = store.begin_run(&common::run_record(seed), RunOptions::deterministic()).expect("begin");
        w.add_clock(&common::clock(HOST, "host")).expect("clock");
        w.add_clock(&common::clock(DEV, "dev")).expect("clock");
        let mut g = w.add_grid_track::<f32>(&def(clock), Tick(0), None).expect("grid");
        g.push(&vec![0.0; usize::try_from(steps).expect("small") * 10]).expect("steps");
        drop(g);
        let run = w.id();
        w.close(CloseAs::Closed).expect("close");
        run
    };
    let dev = grid(1, 2, 5);
    let host = grid(2, 1, 3);
    store.put(dev, &[id], None, Aborted::Refuse).expect("put");
    store.put(host, &[id], Some(ClockSpan { clock: HOST, span: span(0, 3 * PERIOD) }), Aborted::Refuse).expect("put");
    let t = store.timeline().expect("timeline").track(id).expect("track");
    assert_eq!(t.clock, Some(HOST), "the newest giving run's clock");
    assert!(t.layers.iter().all(|l| l.state == TrackState::Present), "both present: {:?}", t.layers);
    let last = SHIFT + 4 * PERIOD;
    assert_eq!(t.layers[0].reach, Some(span(SHIFT, last + 1)), "the device grid's steps, placed");
    assert!(t.place(dev).is_some(), "the device run is routed");
    assert!(t.place(host).is_none(), "the host run is on the track's clock");
}
}

on_both! {
fn a_result_stays_current_when_a_later_take_brings_its_own_clock(b) {
    let root = common::At::new(b);
    let store = open(&root);
    place_dev(&store, SHIFT);
    let first = write(&store, 1, DEV, &(0..10).map(|t| (t, t)).collect::<Vec<_>>());
    put(&store, first, None);
    let mut record = crate::timeline::derived_record(2, first, &[Some((0, 10))], "rx");
    for read in record.inputs.iter_mut().flat_map(|input| &mut input.tracks) {
        read.range = Some(ClockSpan { clock: DEV, span: span(0, 10) });
    }
    let w = crate::timeline::begin_derived(&store, (&record, eventfull_store::Storage::default()), "result");
    let result = w.id();
    w.close(CloseAs::Closed).expect("close");
    store.put(result, &[crate::timeline::id_of("result")], None, Aborted::Refuse).expect("put");
    assert_eq!(crate::timeline::whys(&store, "result"), [], "just computed");

    // the next take counts the host's clock: the track does too now
    let next = write(&store, 3, HOST, &[(3000, 3000), (3001, 3001)]);
    put(&store, next, Some(ClockSpan { clock: HOST, span: span(3000, 3002) }));
    let t = store.timeline().expect("timeline").track(track_id()).expect("track");
    assert_eq!(t.clock, Some(HOST), "the newest giving run's clock");
    assert_eq!(crate::timeline::whys(&store, "result"), [], "nothing it read was replaced");

    // a take over a part of what it read does replace it, told in the ticks of the range read
    let over = write(&store, 4, HOST, &[(1004, 1004), (1005, 1005), (1006, 1006)]);
    put(&store, over, Some(ClockSpan { clock: HOST, span: span(1004, 1007) }));
    let owner = Some(Owner { run: over, state: TrackState::Present });
    assert_eq!(
        crate::timeline::whys(&store, "result"),
        [Stale::Replaced(vec![Covered { span: span(4, 7), owner }])],
        "only what the later take covers"
    );

    store
        .call(CallOwned::DropMapSegment(DropMapSegment { from: DEV, to: HOST, a0: Tick(0), from_run: None, to_run: None }))
        .expect("drop the segment");
    assert_eq!(crate::timeline::whys(&store, "result"), [Stale::OtherClock { clock: HOST }], "not comparable without a route");
}
}

on_both! {
/// One ask with ranges on two clocks: each lane is read over those of its own clock, a lane whose layers are on both over those
/// of the track's, its other layers mapped (CORE-288).
fn lanes_on_two_clocks_are_answered_by_one_ask(b) {
    let root = common::At::new(b);
    let store = open(&root);
    place_dev(&store, SHIFT);
    let on_dev = write(&store, 1, DEV, &[(0, 1), (10, 11), (20, 21)]);
    let on_host = write(&store, 2, HOST, &[(10, 11), (500, 501)]);
    put(&store, on_dev, None);
    put(&store, on_host, Some(ClockSpan { clock: HOST, span: span(10, 600) }));
    let lanes = store.lane_items(LaneItemsLimits::default());
    let merged = LaneTrack::of(track_id());
    let pinned = LaneTrack { run: Some(on_dev), ..merged };
    let unknown = LaneTrack::of(eventfull_core::TrackId(77));
    let now = exact_units::Nanos::new(0);
    let ask = |stamps: [Option<_>; 3], of: &[(ClockKey, TickSpan)]| {
        let asked = [merged, pinned, unknown].into_iter().zip(stamps).map(|(lane, stamp)| LaneAsk { lane, stamp }).collect();
        let ranges = of.iter().map(|(clock, span)| ClockRanges { clock: *clock, ranges: vec![*span] }).collect();
        let page = lanes.ask(&ItemsAsk { lanes: asked, apart: Apart::new(), ranges: LaneRanges::Of(ranges) }, now).expect("answered");
        assert_eq!(page.next, None);
        <[_; 3]>::try_from(page.parts).expect("three lanes")
    };
    let starts = |p: &eventfull_store::LanePart| p.items.iter().map(|i| (i.start, i.run())).collect::<Vec<_>>();
    let whole = |p: &eventfull_store::LanePart| match p.end {
        Some(LaneEnd::Whole(stamp)) => Some(stamp),
        ref end => panic!("not whole: {end:?}"),
    };

    let (host, dev) = ((HOST, span(400, SHIFT + 15)), (DEV, span(5, 15)));
    let first = ask([None; 3], &[host, dev]);
    assert_eq!(starts(&first[0]), [(500, on_host), (SHIFT, on_dev), (SHIFT + 10, on_dev)]);
    let (items, _) = read(&store, Some(host.1));
    assert_eq!(first[0].items.iter().map(|i| (i.start, i.end, i.run())).collect::<Vec<_>>(), items, "as the timeline reads");
    assert_eq!(starts(&first[1]), [(10, on_dev)], "the device's ticks");
    assert_eq!([&first[0], &first[1], &first[2]].map(|p| p.clock), [Some(HOST), Some(DEV), None]);

    // ranges on a clock that is not the lane's do not move its stamp, and those on its own do
    let stamps = [0, 1, 2].map(|n| whole(&first[n]));
    let same = |n: usize| Some(LaneEnd::Same(stamps[n].expect("whole")));
    let other = ask(stamps, &[host, (DEV, span(15, 25)), (ClockKey(9), span(0, 9))]);
    assert_eq!((&other[0].end, &other[2].end), (&same(0), &same(2)));
    assert_ne!(whole(&other[1]), stamps[1]);
    assert_eq!(starts(&other[1]), [(20, on_dev)]);

    // a clock left out is named by the lanes on it; one named twice has both its ranges
    let alone = ask(stamps, &[dev]);
    assert_eq!((&alone[0].end, &alone[1].end), (&Some(LaneEnd::OtherClock { clock: HOST }), &same(1)));
    let twice = ask([None; 3], &[(DEV, span(15, 25)), (DEV, span(0, 2))]);
    assert_eq!(starts(&twice[1]), [(0, on_dev), (20, on_dev)]);

    // without the map the layer on the other clock is a hole that names its clock
    store.call(CallOwned::DropMapSegment(DropMapSegment { from: DEV, to: HOST, a0: Tick(0), from_run: None, to_run: None })).expect("dropped");
    let apart = ask(stamps, &[host, dev]);
    whole(&apart[0]);
    let why = HoleWhy::Missing(Missing::OtherClock { clock: DEV });
    assert!(apart[0].holes.iter().any(|h| h.layer == on_dev && h.why == why), "{:?}", apart[0]);
}
}
