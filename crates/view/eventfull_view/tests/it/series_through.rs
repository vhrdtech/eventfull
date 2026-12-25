//! A series lane on a video clock drawn on its source clock through a one-way edit map with a replay (CORE-28).

use std::sync::OnceLock;

use eventfull_datagen::series::Stretch;
use eventfull_samples::ns_clock;
use eventfull_samples::series::{SeriesRun, stretches_run};
use eventfull_time::{ClockKey, ClockMap, FloatSecs, MapSegment, Ratio64, Tick};
use eventfull_view::LaneMap;
use eventfull_view::series::{self, Channels, SeriesLane, SeriesLaneError, SeriesLaneInput, SeriesTrack};
use eventfull_view::{Orientation, TimeAxis};
use exact_units::Magnitude;

use crate::events::axis;

const VIDEO: ClockKey = ClockKey(0x1d0);
const LANE_PX: f64 = 1000.0;

/// A ramp at 100 Hz on a 1 kHz video clock, 2 s long: sample `i` is worth `i`.
fn ramp() -> &'static (SeriesRun, SeriesTrack) {
    static RUN: OnceLock<(SeriesRun, SeriesTrack)> = OnceLock::new();
    RUN.get_or_init(|| {
        let clock = eventfull_samples::clock(VIDEO, Magnitude::pow10(3), "video").expect("a clock");
        let counts = (0..200).collect();
        let run =
            stretches_run(clock, "ramp", 1, 100, &[Stretch { start: Some(FloatSecs::of(0.0)), per_count: (1, 1), counts }]).expect("a run");
        let track = SeriesTrack::open(run.chain(), run.track()).expect("a series track");
        (run, track)
    })
}

/// The edit: video [0, 1) s shows host [10, 11) s; video [1, 2) s replays host [10.4, 10.9) s at half speed.
fn edit() -> ClockMap {
    let seg = |a0: i64, b0: i64, slope: u64| {
        MapSegment::new(Tick(a0), Some(Tick(a0 + 1000)), Tick(b0), Ratio64::new(slope, 1).expect("positive"), 0).expect("a segment")
    };
    let host = ns_clock().expect("host").key();
    ClockMap::one_way(VIDEO, host, vec![seg(0, 10_000_000_000, 1_000_000), seg(1000, 10_400_000_000, 500_000)]).expect("an edit")
}

fn lane(axis: &TimeAxis, map: Option<LaneMap<'_>>) -> Result<SeriesLane, SeriesLaneError> {
    let (run, track) = ramp();
    let input = SeriesLaneInput {
        budget: Default::default(),
        digits: series::Digits::DEFAULT,
        digits_from: series::DigitsFrom::Span,
        width: series::NumberWidth::Natural,
        readout: series::CursorReadout::Held,
        end: None,
        axis,
        clock: run.clock(),
        map,
        orientation: Orientation::Horizontal,
        across_px: 72.0,
        channels: Channels::Overlay,
        unit: "".into(),
        names: &[],
        value: &Default::default(),
        cursor: Some(Tick(10_500_000_000)),
        hover: None,
        wrap: None,
    };
    series::layout(run.chain(), track, &input)
}

#[test]
fn a_replay_draws_twice_on_the_source_clock() {
    let host = ns_clock().expect("host");
    let a = axis(&host, 10.45, 0.1, LANE_PX);
    let map = edit();
    let r = lane(&a, Some(LaneMap { map: &map, axis_clock: &host })).expect("a lane");
    let [first, replay] = r.traces.as_slice() else {
        panic!("a trace per piece: {:?}", r.traces)
    };
    let near = |t: &series::Trace, index: u64| r.points_of(t).iter().find(|p| p.index == index).map(|p| p.along);
    // host 10.5 s shows video 0.5 s, sample 50, and in the replay video 1.2 s, sample 120
    let mid = near(first, 50).expect("sample 50");
    let again = near(replay, 120).expect("sample 120");
    assert!((mid - LANE_PX / 2.0).abs() < 1e-6, "sample 50 at {mid}");
    assert!((again - LANE_PX / 2.0).abs() < 1e-6, "sample 120 at {again}");
    // the replay runs at half speed: its samples lie half as far apart along the axis
    let step = near(first, 51).expect("sample 51") - mid;
    let replay_step = near(replay, 121).expect("sample 121") - again;
    assert!((step - 2.0 * replay_step).abs() < 1e-6, "steps {step} and {replay_step}");
    assert!(r.points_of(replay).iter().all(|p| (100..200).contains(&p.index)), "the replay reads only its piece");
    let cursor = r.cursor.as_ref().expect("the cursor's value");
    assert_eq!(cursor.tick, Tick(10_500_000_000), "on the axis' clock");
    assert_eq!(cursor.at, series::CursorSample::Exact(50), "the earliest sample shown there");
}

#[test]
fn a_lane_on_another_clock_needs_a_map_from_it() {
    let host = ns_clock().expect("host");
    let a = axis(&host, 10.45, 0.1, LANE_PX);
    assert!(matches!(lane(&a, None), Err(SeriesLaneError::OtherClock)), "no map");
    let back = ClockMap::offset(host.key(), VIDEO, Tick(0), Tick(0));
    let wrong = lane(&a, Some(LaneMap { map: &back, axis_clock: &host }));
    assert!(matches!(wrong, Err(SeriesLaneError::OtherClock)), "a map the other way");
}
