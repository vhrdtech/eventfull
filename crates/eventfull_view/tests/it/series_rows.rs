//! Rows of channels at different levels on a range that follows the window, and where zero lies in each (TL-308).

use std::sync::OnceLock;

use eventfull_datagen::series::Stretch;
use eventfull_samples::ns_clock;
use eventfull_samples::series::{SeriesRun, stretches_run};
use eventfull_time::Tick;
use eventfull_view::Orientation;
use eventfull_view::series::{
    self, AutoRange, Channels, CursorReadout, Digits, DigitsFrom, Lane, NumberWidth, Padding, RangeRule, SeriesLane, SeriesLaneInput,
    SeriesTrack, ValueAxisState, ValueBounds, ValueScale, Zero,
};

use crate::series_runs::axis;

/// Samples a second, and in the run.
const RATE_HZ: u32 = 10_000;
const SAMPLES: usize = 10_000;
/// What a count is worth: sound as i16.
const COUNTS: f64 = 32_768.0;
/// Each channel's middle and its swing about it, in counts.
const CHANNELS: [(i16, i16); 3] = [(0, 44), (223, 52), (0, 40)];
/// Rows thick enough for their ticks.
const ACROSS_PX: f64 = 160.0;

/// A triangle of 200 samples from -100 to 100.
fn triangle() -> impl Iterator<Item = i16> + Clone {
    (0..100_i16).map(|p| 2 * p - 100).chain((0..100).map(|p| 100 - 2 * p)).cycle()
}

/// Three channels of quiet sound, the second at an offset: the person's recording of TL-308.
fn offset() -> &'static (SeriesRun, SeriesTrack) {
    static RUN: OnceLock<(SeriesRun, SeriesTrack)> = OnceLock::new();
    RUN.get_or_init(|| {
        let phases = triangle().zip(triangle().skip(50)).zip(triangle().skip(100)).take(SAMPLES);
        let counts = phases
            .flat_map(|((a, b), c)| CHANNELS.into_iter().zip([a, b, c]))
            .map(|((middle, swing), t)| middle + t * swing / 100)
            .collect();
        let stretch = Stretch { start: None, per_count: (1, 32_768), counts };
        let run = stretches_run(ns_clock().expect("the clock"), "mic", 3, RATE_HZ, &[stretch]).expect("the run");
        let track = SeriesTrack::open(run.chain(), run.track()).expect("a series track");
        (run, track)
    })
}

/// How a lane is laid out.
#[derive(Clone)]
struct How {
    value: ValueAxisState,
    channels: Channels,
    across_px: f64,
    width: NumberWidth,
    unit: &'static str,
    o: Orientation,
    span_s: f64,
}

impl How {
    fn auto(auto: AutoRange) -> Self {
        Self {
            value: ValueAxisState { auto, ..ValueAxisState::default() },
            channels: Channels::Lanes,
            across_px: ACROSS_PX,
            width: NumberWidth::Natural,
            unit: "",
            o: Orientation::Horizontal,
            span_s: 0.05,
        }
    }
}

fn lane_of(track: &SeriesTrack, how: &How) -> SeriesLane {
    let run = &offset().0;
    let a = axis(run.clock(), 0.0, how.span_s, 1000.0);
    let input = SeriesLaneInput {
        budget: Default::default(),
        digits: Digits::DEFAULT,
        digits_from: DigitsFrom::Span,
        width: how.width,
        readout: CursorReadout::Held,
        end: None,
        axis: &a,
        clock: run.clock(),
        map: None,
        orientation: how.o,
        across_px: how.across_px,
        channels: how.channels,
        unit: how.unit.into(),
        names: &[],
        value: &how.value,
        cursor: Some(Tick(5_000_000)),
        hover: None,
        wrap: None,
    };
    series::layout(run.chain(), track, &input).expect("a lane")
}

fn lane(how: &How) -> SeriesLane {
    lane_of(&offset().1, how)
}

/// Row `k`.
fn row(r: &SeriesLane, k: usize) -> &Lane {
    r.lanes.get(k).expect("the row")
}

/// The bounds of row `k`'s axis.
fn bounds(r: &SeriesLane, k: usize) -> (f64, f64) {
    let a = r.axis_of(k).expect("the row's axis");
    (a.range.lo.value(), a.range.hi.value())
}

/// The lowest and highest value of channel `c`.
fn values(c: usize) -> (f64, f64) {
    let (middle, swing) = *CHANNELS.get(c).expect("a channel");
    let at = |v: i16| f64::from(v) / COUNTS;
    (at(middle - swing), at(middle + swing))
}

/// The part of row `k`'s range its channel takes.
fn filled(r: &SeriesLane, k: usize) -> f64 {
    let ((lo, hi), (min, max)) = (bounds(r, k), values(k));
    assert!(lo <= min && hi >= max, "row {k}: {lo} to {hi} holds {min} to {max}");
    (max - min) / (hi - lo)
}

/// Every row is filled, in both modes, zoomed in and out, either way up: its range is around its own channel, all of
/// one span, its ticks the channel's true values.
#[test]
fn rows_at_different_levels_each_fill_their_height() {
    for (auto, least) in [(AutoRange::MinMax, 0.74), (AutoRange::Round, 0.6)] {
        for o in [Orientation::Horizontal, Orientation::Vertical] {
            for span_s in [0.05, 1.0] {
                let r = lane(&How { o, span_s, across_px: 400.0, ..How::auto(auto) });
                assert_eq!(r.lanes.len(), 3);
                let span = |k| bounds(&r, k).1 - bounds(&r, k).0;
                for k in 0..3 {
                    let part = filled(&r, k);
                    assert!(part >= least, "{auto:?}, {o:?}, {span_s} s: row {k} filled to {part}");
                    assert!((span(k) - span(0)).abs() < 1e-9, "row {k}: one span: {} and {}", span(k), span(0));
                    let l = row(&r, k);
                    let own = r.axis_of(k).expect("the row's axis").range;
                    let texts: Vec<&str> = r.ticks_of(l).iter().map(|t| r.text(t.text)).collect();
                    assert_eq!(texts.first(), Some(&own.hi.text().as_str()), "the true upper bound");
                    assert_eq!(texts.last(), Some(&own.lo.text().as_str()), "the true lower bound");
                }
            }
        }
    }
}

/// One range over every channel where rows of their own ranges have no place: overlaid, symmetric about zero, fixed,
/// or on a log scale.
#[test]
fn channels_share_a_range_where_rows_have_none_of_their_own() {
    let round = How::auto(AutoRange::Round);
    let of = |value: ValueAxisState| How { value, ..round.clone() };
    let cases = [
        ("symmetric", of(ValueAxisState { symmetric: true, ..round.value.clone() })),
        ("fixed", How::auto(AutoRange::Off)),
        ("log", of(ValueAxisState { scale: ValueScale::Log, ..round.value.clone() })),
    ];
    for (what, how) in cases {
        let r = lane(&how);
        for k in 0..3 {
            assert_eq!(r.axis_of(k), r.axis, "{what}, row {k}");
        }
    }
    let symmetric = lane(&of(ValueAxisState { symmetric: true, ..round.value.clone() }));
    let (lo, hi) = bounds(&symmetric, 0);
    assert_eq!(-lo, hi, "zero in the middle");
    let overlaid = lane(&How { channels: Channels::Overlay, ..round });
    assert_eq!(overlaid.lanes.len(), 1);
    let (lo, hi) = bounds(&overlaid, 0);
    assert!(lo <= values(0).0 && hi >= values(1).1, "one range over all: {lo} to {hi}");
}

/// Every row whose range holds zero says where, however thin it is and however its ticks are written; the offset row
/// says zero lies under it.
#[test]
fn each_row_says_where_zero_lies() {
    let fixed = NumberWidth::Fixed { padding: Padding::Zeros };
    for across_px in [40.0, ACROSS_PX] {
        for width in [NumberWidth::Natural, fixed] {
            let r = lane(&How { across_px, width, ..How::auto(AutoRange::Round) });
            for k in [0, 2] {
                let l = row(&r, k);
                let Some(Zero::At(at)) = l.zero else {
                    panic!("{across_px} px, {width:?}: row {k} holds zero: {:?}", l.zero)
                };
                assert!(at > l.across0 && at < l.across1, "in row {k}: {at}");
            }
            assert_eq!(row(&r, 1).zero, Some(Zero::Under), "{across_px} px, {width:?}");
        }
    }
}

/// Zero at a bound is in the range, with a unit too; a range on one side of zero names the side.
#[test]
fn a_bound_at_zero_has_its_line() {
    let zero = |lo: f64, hi: f64| {
        let given = RangeRule::Bounds(ValueBounds::new(lo, hi).expect("bounds in order"));
        let track = SeriesTrack::open_with(offset().0.chain(), offset().0.track(), given).expect("a series track");
        let r = lane_of(&track, &How { unit: "V", ..How::auto(AutoRange::Off) });
        r.lanes.iter().map(|l| l.zero.expect("a series row")).collect::<Vec<_>>()
    };
    for (lo, hi) in [(0.0, 1.0), (-1.0, 0.0), (-1.0, 1.0)] {
        assert!(zero(lo, hi).iter().all(|z| matches!(z, Zero::At(_))), "{lo} to {hi}: {:?}", zero(lo, hi));
    }
    assert_eq!(zero(1.0, 2.0), [Zero::Under; 3]);
    assert_eq!(zero(-2.0, -1.0), [Zero::Over; 3]);
}

/// The values at the cursor keep to the lane's digits: a count over 32768 is no number to write exactly.
#[test]
fn the_cursor_reads_fractional_counts_in_the_lanes_digits() {
    for auto in [AutoRange::Off, AutoRange::MinMax, AutoRange::Round] {
        let r = lane(&How::auto(auto));
        let c = r.cursor.as_ref().expect("the cursor's values");
        let texts: Vec<&str> = r.list(c.texts).collect();
        assert_eq!(texts.len(), 3, "{texts:?}");
        for t in texts {
            assert!(t.chars().filter(char::is_ascii_digit).count() <= 7, "{auto:?}: {t}");
        }
    }
}

/// The ends of a scale are the lower and the upper bound of the row pointed at, whichever way it is drawn; on a log
/// scale the outermost decades with a text (TL-55).
#[test]
fn a_scale_s_ends_are_those_of_the_row_pointed_at() {
    for o in [Orientation::Horizontal, Orientation::Vertical] {
        let r = lane(&How { o, across_px: 400.0, unit: "V", ..How::auto(AutoRange::MinMax) });
        let ends = |k: usize| {
            let l = row(&r, k);
            r.scale_ends(f64::midpoint(l.across0, l.across1)).expect("ticks")
        };
        assert_ne!(ends(0), ends(1), "{o:?}: a range each");
        let names = [0, 1, 2].map(|k| r.row_name(row(&r, k).across0 + 1.0));
        assert!(names.iter().all(Option::is_some) && names[0] != names[1], "{o:?}: each row named: {names:?}");
        for k in 0..3 {
            let texts: Vec<&str> = r.ticks_of(row(&r, k)).iter().map(|t| r.text(t.text)).collect();
            let bounds = texts.last().copied().zip(texts.first().copied());
            assert_eq!(Some(ends(k)), bounds, "{o:?}, row {k}: lower, then upper");
        }
        let round = How::auto(AutoRange::Round);
        let value = ValueAxisState { scale: ValueScale::Log, ..round.value.clone() };
        let log = lane(&How { value, o, across_px: 400.0, ..round });
        let (lo, hi) = log.scale_ends(0.0).expect("ticks");
        assert!(lo.starts_with('\u{2212}') && !hi.is_empty() && !hi.starts_with('\u{2212}'), "{o:?}: {lo} to {hi}");
    }
}

/// A value whose distance from the cursor's shows no digit but zeros has no sign; another has its own (TL-350).
#[test]
fn a_distance_that_shows_zero_has_no_sign() {
    let stretch = Stretch {
        start: None,
        per_count: (1, 32_768),
        counts: triangle().take(SAMPLES).collect(),
    };
    let run = stretches_run(ns_clock().expect("the clock"), "one", 1, RATE_HZ, &[stretch]).expect("the run");
    let a = axis(run.clock(), 0.0, 0.05, 1000.0);
    let value = ValueAxisState::default();
    let far = |bound: f64, hover: i64| {
        let given = RangeRule::Bounds(ValueBounds::new(-bound, bound).expect("in order"));
        let track = SeriesTrack::open_with(run.chain(), run.track(), given).expect("a series track");
        let input = SeriesLaneInput {
            budget: Default::default(),
            digits: Digits::DEFAULT,
            digits_from: DigitsFrom::Span,
            width: NumberWidth::Natural,
            readout: CursorReadout::Held,
            end: None,
            axis: &a,
            clock: run.clock(),
            map: None,
            orientation: Orientation::Horizontal,
            across_px: ACROSS_PX,
            channels: Channels::Overlay,
            unit: "V".into(),
            names: &[],
            value: &value,
            cursor: Some(Tick(22_500_000)),
            hover: Some(Tick(hover)),
            wrap: None,
        };
        let lane = series::layout(run.chain(), &track, &input).expect("a lane");
        lane.card(30.0).and_then(|c| c.since_cursor).expect("the distance")
    };
    // 225 samples in the triangle rises until 300
    let (after, before) = (24_500_000, 20_500_000);
    assert!(far(0.01, after).starts_with('+'), "{}", far(0.01, after));
    assert!(far(0.01, before).starts_with('\u{2212}'), "{}", far(0.01, before));
    for hover in [after, before] {
        let none = far(1000.0, hover);
        assert!(none.starts_with('0') && none.ends_with('V'), "{none}");
    }
}
