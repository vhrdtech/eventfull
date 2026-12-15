//! Two hosts' runs read by one range of the reference clock, each through its route there (CORE-28).

use eventfull_core::{Ends, EventsDef, TrackId};
use eventfull_store::describe::track_def_id;
use eventfull_store::{CloseAs, MappedItems, Refused, Store, StoreError, StoreOptions, StoreWriter};
use eventfull_time::{ClockKey, ClockMap, MapSegment, Ratio64, Tick, TickSpan};

use crate::common::{self, HOST};
use crate::live::options;

/// Host A's clock: an exact offset to the reference, its tick `t` the reference's `t + A_AT`.
const PC_A: ClockKey = ClockKey(0x0a0a);
/// Host B's clock: 50 ppm slow, resynced after a gap.
const PC_B: ClockKey = ClockKey(0x0b0b);
const A_AT: i64 = 5_000_000_000;
/// Where host B's first segment ends and its second starts, on its clock: no map between.
const B_GAP: i64 = 4_000_000_000;
const B_STEP: i64 = 4_001_000_000;
const SPANS: EventsDef = EventsDef { ends: Ends::Spans, flags: false };

/// The reference ticks the read covers: 10 s to 11 s.
fn range() -> TickSpan {
    TickSpan::new(Tick(10_000_000_000), Tick(11_000_000_000)).expect("a span")
}

fn map_b() -> ClockMap {
    let slope = Ratio64::new(20_001, 20_000).expect("positive");
    let one = MapSegment::new(Tick(0), Some(Tick(B_GAP)), Tick(6_000_000_000), slope, 1_000).expect("a segment");
    let two = MapSegment::new(Tick(B_STEP), None, Tick(10_200_000_000), slope, 3_000).expect("a segment");
    ClockMap::new(PC_B, HOST, vec![one, two]).expect("a map")
}

/// A closed, current run on `clock` and the reference clock, with `map` and one track of `items`.
fn host_run(store: &Store, (seed, clock): (u64, ClockKey), map: &ClockMap, items: &[(i64, i64)]) -> TrackId {
    let mut w: StoreWriter = store.begin_run(&common::run_record(seed), options(4, 0)).expect("begin");
    let number = w.add_clock(&common::clock(clock, "pc")).expect("clock");
    w.add_clock(&common::clock(HOST, "utc")).expect("clock");
    w.add_map(map).expect("map");
    let def = common::track(1, number, "job", &seed.to_string(), SPANS);
    let mut h = w.add_events_track(&def).expect("track");
    for &(start, end) in items {
        h.push(Tick(start), Tick(end), 0, b"step").expect("push");
    }
    drop(h);
    let id = w.id();
    w.close(CloseAs::Closed).expect("close");
    store.set_current(id).expect("current");
    track_def_id(&def)
}

/// Each read item's mapped start and end, and its error bound.
fn times(read: &MappedItems) -> Vec<(i64, i64, u64)> {
    read.items.iter().map(|m| (m.start.0, m.end.0, m.error)).collect()
}

/// Runs on two hosts' clocks read by one range of the reference clock: each item at its time there, with its map's
/// error bound; one from a gap of the map counted, not guessed; one across the gap read once.
#[test]
fn two_hosts_runs_read_by_one_reference_range() {
    let root = tempfile::tempdir().expect("scratch");
    let store = Store::open(&common::project_path(root.path()), StoreOptions::deterministic()).expect("open");
    let a = [
        (4_900_000_000, 5_050_000_000),
        (5_100_000_000, 5_300_000_000),
        (6_500_000_000, 6_600_000_000),
    ];
    let ta = host_run(&store, (1, PC_A), &ClockMap::offset(PC_A, HOST, Tick(0), Tick(A_AT)), &a);
    let b = [
        (3_000_000_000, 3_000_000_000),
        (3_999_900_000, 3_999_900_000),
        (3_999_950_000, 4_001_100_000),
        (4_000_500_000, 4_000_500_000),
        (4_000_600_000, 4_001_200_000),
        (4_101_000_000, 4_101_000_000),
    ];
    let tb = host_run(&store, (2, PC_B), &map_b(), &b);
    let graph = store.clock_graph().expect("graph");
    let timeline = store.timeline().expect("timeline");
    let (track_a, track_b) = (timeline.track(ta).expect("A"), timeline.track(tb).expect("B"));
    let route_a = graph.route(PC_A, HOST).expect("A reaches the reference");
    let route_b = graph.route(PC_B, HOST).expect("B reaches the reference");
    let read_a = track_a.items_through(&route_a.map, range()).expect("read");
    assert_eq!(
        times(&read_a),
        [(9_900_000_000, 10_050_000_000, 0), (10_100_000_000, 10_300_000_000, 0)],
        "shifted by the offset, exact; the one past the range left out"
    );
    let read_b = track_b.items_through(&route_b.map, range()).expect("read");
    assert_eq!(
        times(&read_b),
        [
            // 3 999 900 000 × 1.00005 = 4 000 099 995
            (10_000_099_995, 10_000_099_995, 1_000),
            // the start by the first segment, rounded down; the end by the second, rounded up: the larger bound
            (10_000_149_997, 10_200_100_005, 3_000),
            (10_300_005_000, 10_300_005_000, 3_000),
        ],
        "each at its time through its segment, the one before the range left out"
    );
    assert_eq!(read_b.unmapped, 1, "the span from the map's gap is counted, not placed; the instant there not read");
    // both runs on one clock: B's last item 5 µs after A's step ends, within B's error bound of 3 µs
    let a_end = read_a.items[1].end.0;
    assert_eq!(read_b.items[2].start.0 - a_end, 5_000);
    let refused = track_a.items_through(&route_b.map, range());
    assert!(
        matches!(refused, Err(StoreError::Refused(Refused::MapFrom { track: PC_A, map: PC_B }))),
        "a map from another clock: {refused:?}"
    );
}
