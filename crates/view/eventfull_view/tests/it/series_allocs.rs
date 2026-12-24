//! A series lane laid out again into the same lane allocates nothing (TL-87): its columns, points, marks and texts
//! are refilled in place, and the store's reads of a window read before keep what they parsed.

use eventfull_samples::series::SeriesRun;
use eventfull_time::Tick;
use eventfull_view::Orientation;
use eventfull_view::series::{self, AutoRange, Channels, SeriesLane, SeriesLaneInput, SeriesTrack, ValueAxisState, ValueScale};

use crate::series_runs::{axis, clock_runs, mic, phase};

/// A lane over `span_s` seconds from `start_s`, 1320 points long and 72 thick.
struct Case<'a> {
    run: &'a (SeriesRun, SeriesTrack),
    start_s: f64,
    span_s: f64,
    orientation: Orientation,
    channels: Channels,
    scale: ValueScale,
    auto: AutoRange,
    cursor_s: Option<f64>,
}

/// Allocations of laying `case` out a second time into the lane of the first.
fn warm_allocations(case: &Case<'_>) -> (u64, SeriesLane) {
    let (run, track) = case.run;
    let a = axis(run.clock(), case.start_s, case.span_s, 1320.0);
    let value = ValueAxisState { scale: case.scale, auto: case.auto, ..ValueAxisState::default() };
    #[expect(clippy::cast_possible_truncation, reason = "a cursor tick of a 1 ns clock")]
    let cursor = case.cursor_s.map(|s| Tick((s * 1e9) as i64));
    let input = SeriesLaneInput {
        budget: Default::default(),
        digits: eventfull_view::series::Digits::DEFAULT,
        digits_from: eventfull_view::series::DigitsFrom::Span,
        width: eventfull_view::series::NumberWidth::Natural,
        readout: eventfull_view::series::CursorReadout::Held,
        end: None,
        axis: &a,
        clock: run.clock(),
        map: None,
        orientation: case.orientation,
        across_px: 72.0,
        channels: case.channels,
        unit: "A".into(),
        names: &[],
        value: &value,
        cursor,
        hover: None,
        wrap: None,
    };
    let mut lane = SeriesLane::default();
    let cold = crate::alloc::count();
    series::layout_into(run.chain(), track, &input, &mut lane).expect("a lane");
    assert!(crate::alloc::count() > cold, "the first layout grows the lane's lists: the counter counts");
    let first = lane.clone();
    let before = crate::alloc::count();
    series::layout_into(run.chain(), track, &input, &mut lane).expect("a lane");
    let n = crate::alloc::count() - before;
    assert_eq!(lane, first, "the same lane again");
    (n, lane)
}

fn case(run: &(SeriesRun, SeriesTrack), start_s: f64, span_s: f64) -> Case<'_> {
    Case {
        run,
        start_s,
        span_s,
        orientation: Orientation::Horizontal,
        channels: Channels::Overlay,
        scale: ValueScale::Linear,
        auto: AutoRange::Off,
        cursor_s: None,
    }
}

/// Envelopes from summaries and from samples, lines with and without dots, across a restart: none allocates warm,
/// in either orientation, overlaid or in lanes.
#[test]
fn a_warm_series_layout_allocates_nothing() {
    for (start_s, span_s, what) in [
        (0.0, 20.0, "the whole run, summaries"),
        (10.0, 3.0, "across the restart"),
        (5.0, 0.05, "envelope of samples"),
        (5.0, 0.005, "a line"),
        (5.0, 0.002, "a line with dots"),
    ] {
        for orientation in [Orientation::Horizontal, Orientation::Vertical] {
            for channels in [Channels::Overlay, Channels::Lanes] {
                let c = Case { orientation, channels, ..case(phase(), start_s, span_s) };
                let (n, lane) = warm_allocations(&c);
                assert!(!lane.envelopes.is_empty() || !lane.traces.is_empty(), "{what}: something drawn");
                assert_eq!(n, 0, "{what}, {orientation:?}, {channels:?}");
            }
        }
    }
}

/// The value at the cursor, a log axis, edge marks, rescales and cuts: their texts are kept too.
#[test]
fn warm_marks_cursor_and_texts_allocate_nothing() {
    let clocks = clock_runs().first().expect("the 1 GHz clock's run");
    let cases = [
        ("cursor on samples", Case { cursor_s: Some(5.001), ..case(phase(), 5.0, 0.005) }),
        ("cursor zoomed out", Case { cursor_s: Some(5.0), ..case(phase(), 0.0, 20.0) }),
        ("log axis", Case { scale: ValueScale::Log, ..case(phase(), 0.0, 20.0) }),
        ("range of the window", Case { auto: AutoRange::MinMax, ..case(phase(), 5.0, 0.005) }),
        ("range of the window, zoomed out", Case { auto: AutoRange::Round, ..case(phase(), 0.0, 20.0) }),
        (
            "rows of their own ranges",
            Case {
                auto: AutoRange::Round,
                channels: Channels::Lanes,
                ..case(phase(), 5.0, 0.05)
            },
        ),
        ("a rescaled run", case(mic(), 0.0, 20.0)),
        ("restarts and rescales", case(clocks, 0.0, 130.0)),
        ("restarts zoomed in", case(clocks, 44.0, 3.0)),
    ];
    for (what, c) in cases {
        assert_eq!(warm_allocations(&c).0, 0, "{what}");
    }
}
