//! Event lanes on two hosts' clocks drawn on one UTC axis through each clock's map to UTC (CORE-28).

use eventfull_samples::{EventsRun, Item, events_run};
use eventfull_time::{Clock, ClockKey, ClockMap, MapSegment, Ratio64, Tick};
use eventfull_view::LaneMap;
use eventfull_view::events::{self, CountScale, EventLane, EventLaneError, EventLaneInput, FlagTable, GroupGlyph, Mark};
use eventfull_view::{Orientation, Texts, TimeAxis};
use exact_units::Magnitude;

use crate::events::{LINE_PX, axis, width};

const UTC: ClockKey = ClockKey(0x07c0);
const PC_A: ClockKey = ClockKey(0x0a0a);
const PC_B: ClockKey = ClockKey(0x0b0b);
const LANE_PX: f64 = 1000.0;

/// Host A's 1 GHz clock lags UTC by 5 s.
const A_OFFSET_NS: i64 = 5_000_000_000;
/// Host B's 1 MHz clock, 50 ppm fast, starts at UTC 2 s; its clock is stepped at tick `B_STEP`, with no map over
/// the ticks just before it.
const B_START_NS: i64 = 2_000_000_000;
const B_GAP: i64 = 8_390_000;
const B_STEP: i64 = 8_400_000;
const B_STEPPED_NS: i64 = 10_450_000_000;

pub(crate) fn ns(key: ClockKey, label: &str) -> Clock {
    eventfull_samples::clock(key, Magnitude::pow10(9), label).expect("a clock")
}

fn instant(t: i64) -> Item {
    Item { start: Tick(t), end: Tick(t), flags: 0, payload: Vec::new() }
}

/// 1000.05 ns of UTC per tick of host B.
fn b_rate() -> Ratio64 {
    Ratio64::new(20_001, 20).expect("positive")
}

fn a_map() -> ClockMap {
    ClockMap::offset(PC_A, UTC, Tick(0), Tick(A_OFFSET_NS))
}

fn b_map() -> ClockMap {
    let seg = |a0, a1: Option<i64>, b0| MapSegment::new(Tick(a0), a1.map(Tick), Tick(b0), b_rate(), 1_000).expect("a segment");
    ClockMap::new(PC_B, UTC, vec![seg(0, Some(B_GAP), B_START_NS), seg(B_STEP, None, B_STEPPED_NS)]).expect("a map")
}

/// Host B's tick `t` on UTC, ns, as f64.
fn b_utc_ns(t: i64) -> f64 {
    if t < B_GAP {
        B_START_NS as f64 + t as f64 * 1000.05
    } else {
        B_STEPPED_NS as f64 + (t - B_STEP) as f64 * 1000.05
    }
}

fn lane(run: &EventsRun, axis: &TimeAxis, map: Option<LaneMap<'_>>) -> Result<EventLane, EventLaneError> {
    let reads = run.reads().expect("reads");
    let look = |_: u64, _: u32, _: &mut Texts| {};
    let flags = FlagTable::default();
    let input = EventLaneInput {
        axis,
        clock: run.clock(),
        map,
        orientation: Orientation::Horizontal,
        across_px: 40.0,
        flags: &flags,
        glyph: GroupGlyph::default(),
        scale: CountScale::default(),
        labels: false,
        width: &width,
        line_px: LINE_PX,
        look: &look,
        shown_at: None,
        explain: false,
        rows: None,
    };
    events::layout(&reads, &input)
}

/// Where each mark's glyph is centred along the axis, by its first item's tick.
fn centres(lane: &EventLane) -> Vec<(i64, f64)> {
    lane.marks.iter().map(|m: &Mark| (m.start.0, f64::midpoint(m.reach.0, m.reach.1))).collect()
}

#[test]
fn two_hosts_clocks_share_one_utc_axis() {
    let utc = ns(UTC, "utc");
    // UTC 10.1 s and 10.5 s on host A
    let a = events_run(ns(PC_A, "a"), "a.log", [instant(5_100_000_000), instant(5_500_000_000)]).expect("host A's run");
    // UTC about 10.3 s before the step, one tick in the gap, UTC about 10.5 s after the step
    let b_ticks = [8_299_585, B_GAP + 5_000, B_STEP + 50_000];
    let b_clock = eventfull_samples::clock(PC_B, Magnitude::pow10(6), "b").expect("a clock");
    let b = events_run(b_clock, "b.log", b_ticks.map(instant)).expect("host B's run");
    // UTC [10, 11) s over 1000 points
    let on = axis(&utc, 10.0, 1.0, LANE_PX);
    let (am, bm) = (a_map(), b_map());
    let a_lane = lane(&a, &on, Some(LaneMap { map: &am, axis_clock: &utc })).expect("host A's lane");
    let b_lane = lane(&b, &on, Some(LaneMap { map: &bm, axis_clock: &utc })).expect("host B's lane");
    let px = |utc_ns: f64| (utc_ns / 1e9 - 10.0) * LANE_PX;
    let a_at = centres(&a_lane);
    assert_eq!(a_at.len(), 2, "{a_at:?}");
    for ((t, along), want) in a_at.iter().zip([100.0, 500.0]) {
        assert!((along - want).abs() < 1e-6, "host A's tick {t} at {along}, not {want}");
    }
    let b_at = centres(&b_lane);
    assert_eq!(
        b_at.iter().map(|(t, _)| *t).collect::<Vec<_>>(),
        [b_ticks[0], b_ticks[2]],
        "the tick in the gap is not drawn"
    );
    for (t, along) in &b_at {
        let want = px(b_utc_ns(*t));
        assert!((along - want).abs() < 1e-6, "host B's tick {t} at {along}, not {want}");
    }
    // A's item at UTC 10.5 s and B's 2.5 µs later lie a fraction of a point apart
    let (Some((_, a_last)), Some((_, b_last))) = (a_at.last(), b_at.last()) else {
        panic!("marks on both lanes")
    };
    assert!((b_last - a_last - 0.0025).abs() < 1e-6, "{a_last} and {b_last}");
}

#[test]
fn an_event_lane_on_another_clock_needs_a_two_way_map_from_it() {
    let utc = ns(UTC, "utc");
    let a = events_run(ns(PC_A, "a"), "a.log", [instant(5_100_000_000)]).expect("host A's run");
    let on = axis(&utc, 10.0, 1.0, LANE_PX);
    assert!(matches!(lane(&a, &on, None), Err(EventLaneError::OtherClock)), "no map");
    let back = a_map().inverse().expect("an inverse");
    let wrong = lane(&a, &on, Some(LaneMap { map: &back, axis_clock: &utc }));
    assert!(matches!(wrong, Err(EventLaneError::OtherClock)), "a map the other way");
    let one_way = a_map().into_one_way();
    let refused = lane(&a, &on, Some(LaneMap { map: &one_way, axis_clock: &utc }));
    assert!(matches!(refused, Err(EventLaneError::OneWay)), "a one-way map");
}
