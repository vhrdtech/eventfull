//! The series lane's layout (E4, frame 4): envelopes and lines, restarts, rescales, value ticks, lanes and the cost
//! bound, over runs written to the real store.

use std::collections::BTreeMap;
use std::sync::OnceLock;

use eventfull_datagen::series::AUTORANGE_RATE_HZ;
use eventfull_samples::ns_clock;
use eventfull_samples::series::{COARSE_BASE_SHIFT, COARSE_RATE_HZ, COARSE_SPAN, GROWING_HALF, LiveSeries, SeriesRun, growing_count};
use eventfull_time::Tick;
use eventfull_view::series::{
    self, AutoRange, Channels, CursorReadout, CursorSample, Digits, DigitsFrom, Extents, FIGURE_SPACE, LOG_DECADES_MAX, LaneDigits,
    NODES_PER_PX_DEFAULT, NumberWidth, Off, Padding, RangeRule, Round, SeriesBudget, SeriesLane, SeriesLaneInput, SeriesTrack, TracePoint,
    ValueAxisState, ValueBounds, ValueMap, ValueRange, ValueScale, decade_text, round_up,
};
use eventfull_view::{Orientation, TextList, TimeAxis};
use exact_units::Magnitude;

use crate::series_runs::{axis, clock_runs, coarse, mic, phase};

/// Frame 4's panels, points long.
const PANEL_PX: f64 = 1320.0;
/// Frame 4's lanes, points thick.
const LANE_PX: f64 = 72.0;

/// The most raw samples a lane of `track` reads per point by default.
fn raw_max(track: &SeriesTrack) -> f64 {
    SeriesBudget::default().raw_samples_per_px(track)
}

fn layout_lane(run: &(SeriesRun, SeriesTrack), axis: &TimeAxis, o: Orientation, channels: Channels, unit: &str) -> SeriesLane {
    layout_budget(run, axis, (o, channels, unit), SeriesBudget::default())
}

/// [layout_lane] reading as much as `budget` allows.
fn layout_budget(
    run: &(SeriesRun, SeriesTrack),
    axis: &TimeAxis,
    (o, channels, unit): (Orientation, Channels, &str),
    budget: SeriesBudget,
) -> SeriesLane {
    layout_valued(run, axis, (o, channels, unit), budget, &ValueAxisState::default())
}

/// [layout_budget] on the value axis `value`.
fn layout_valued(
    run: &(SeriesRun, SeriesTrack),
    axis: &TimeAxis,
    (o, channels, unit): (Orientation, Channels, &str),
    budget: SeriesBudget,
    value: &ValueAxisState,
) -> SeriesLane {
    let input = SeriesLaneInput {
        budget,
        digits: eventfull_view::series::Digits::DEFAULT,
        digits_from: eventfull_view::series::DigitsFrom::Span,
        width: eventfull_view::series::NumberWidth::Natural,
        readout: eventfull_view::series::CursorReadout::Held,
        end: None,
        axis,
        clock: run.0.clock(),
        map: None,
        orientation: o,
        across_px: LANE_PX,
        channels,
        unit: unit.into(),
        names: &[],
        value,
        cursor: None,
        hover: None,
        wrap: None,
    };
    series::layout(run.0.chain(), &run.1, &input).expect("a lane")
}

/// The texts of list `l` of lane `r`.
fn strings(r: &SeriesLane, l: TextList) -> Vec<String> {
    r.list(l).map(str::to_owned).collect()
}

fn tick_texts(r: &SeriesLane) -> Vec<Vec<&str>> {
    r.lanes.iter().map(|l| r.ticks_of(l).iter().map(|t| r.text(t.text)).collect()).collect()
}

/// Round bounds are written exactly, a true minus sign before a negative one.
#[test]
fn round_bounds() {
    let r = |x: f64| round_up(x).map(|r| r.text());
    assert_eq!(r(11.15).as_deref(), Some("12"));
    assert_eq!(r(1.0).as_deref(), Some("1"));
    assert_eq!(r(30_000.0 * 1e-5).as_deref(), Some("0.3"), "a few ulps past 0.3 stay 0.3");
    assert_eq!(r(0.000_012_1).as_deref(), Some("0.000015"));
    assert_eq!(r(2600.0).as_deref(), Some("3\u{2009}000"));
    assert_eq!(r(0.0), None);
    assert_eq!(Round { mantissa: -25, exp10: -1 }.text(), "\u{2212}2.5");
    let around = |a: f64, b: f64| {
        let v = ValueRange::around(a, b);
        (v.lo.text(), v.hi.text())
    };
    assert_eq!(around(-11.1, 11.2), ("\u{2212}12".into(), "12".into()));
    assert_eq!(around(1.0, 4.4), ("0".into(), "5".into()), "near zero: from zero");
    assert_eq!(around(-90.0, -40.0), ("\u{2212}100".into(), "0".into()), "nearer zero than its span: to zero");
    assert_eq!(
        around(-91.0, -80.5),
        ("\u{2212}100".into(), "\u{2212}80".into()),
        "far from zero: steps of half the span"
    );
    assert_eq!(around(1000.0, 1010.0), ("1\u{2009}000".into(), "1\u{2009}010".into()));
    assert_eq!(ValueRange::around(-0.29, 0.3).text("A"), "\u{b1}300 mA", "with a unit in its prefix");
    assert_eq!(ValueRange::around(1.0, 4.4).text(""), "0 to 5");
}

/// Frame 4, zoomed out: 20 s of three phase currents as envelopes from summaries, the restart from 10.7 to 11.9 s
/// cut, the value ticks of the ±12 A range, an envelope wide in a load step and narrow at rest.
#[test]
fn frame4_zoomed_out_h() {
    let p = phase();
    let a = axis(p.0.clock(), 0.0, 20.0, PANEL_PX);
    let r = layout_lane(p, &a, Orientation::Horizontal, Channels::Overlay, "A");
    assert!(r.level.is_some(), "zoomed out reads summaries");
    assert_eq!(r.traces, [] as [eventfull_view::series::Trace; 0]);
    assert_eq!(tick_texts(&r), [["12 A", "0", "\u{2212}12"]]);
    assert_eq!(r.cuts.len(), 1);
    let cut = r.cuts.first().expect("the restart");
    let px = |s: f64| s / 20.0 * PANEL_PX;
    assert!((cut.along0 - px(10.7)).abs() < 0.1 && (cut.along1 - px(11.9)).abs() < 1e-6, "{cut:?}");
    let at = |t: Tick| px(t.0 as f64 / 1e9);
    assert!(
        (at(cut.span.start()) - cut.along0).abs() < 1e-6 && (at(cut.span.end()) - cut.along1).abs() < 1e-6,
        "{cut:?}"
    );
    assert!(r.rescales.is_empty(), "one scale: no rescale");
    let columns = |c: usize| r.envelopes.iter().filter(move |e| e.channel == c).flat_map(|e| r.columns_of(e).iter());
    for c in 0..3 {
        assert!(columns(c).all(|k| k.along <= cut.along0 || k.along >= cut.along1), "nothing drawn in the restart");
        let at = |s: f64| {
            columns(c)
                .min_by(|a, b| (a.along - px(s)).abs().total_cmp(&(b.along - px(s)).abs()))
                .expect("a column")
        };
        assert!(at(3.0).max - at(3.0).min > 15.0, "a load step: {:?}", at(3.0));
        assert!(at(1.0).max < 5.0 && at(1.0).min > -5.0 && at(1.0).max - at(1.0).min > 5.0, "at rest: {:?}", at(1.0));
        assert!(columns(c).all(|k| k.min <= k.mean && k.mean <= k.max));
    }
    assert_eq!(r.envelopes.len(), 6, "a channel's envelope per stretch");
    assert!(r.nodes_read as f64 <= PANEL_PX * NODES_PER_PX_DEFAULT * 2.0);
}

/// Zoomed out, the lane says what the store answered and the grid it drew: summary nodes (raw samples zoomed in), and
/// columns of whole columns of `column_samples` samples each, from a multiple of it, about a point's samples each: not
/// a width guessed before the store picked its grid.
#[test]
fn a_series_lane_says_the_grid_the_store_drew() {
    let p = phase();
    for span_s in [20.0, 2.0, 0.2] {
        let a = axis(p.0.clock(), 0.0, span_s, PANEL_PX);
        let r = layout_lane(p, &a, Orientation::Horizontal, Channels::Overlay, "A");
        // under a node's samples a column, raw samples fold into the columns
        let nodes = matches!(r.answered, Some(eventfull_store::Answered::Nodes { .. }));
        assert!(
            nodes || (span_s < 1.0 && r.answered == Some(eventfull_store::Answered::Samples)),
            "{span_s} s: {:?}",
            r.answered
        );
        let w = r.column_samples;
        assert!(w.is_power_of_two(), "{span_s} s: {w}");
        let columns: Vec<_> = r.envelopes.iter().flat_map(|e| r.columns_of(e).iter()).collect();
        let on_grid = columns
            .iter()
            .filter(|k| k.first % w == 0 && (k.last + 1) % w == 0 && k.last - k.first < 2 * w)
            .count();
        // the stretches' ends and nodes started off the grid may not sit on it; the rest do
        assert!(on_grid * 10 >= columns.len() * 9, "{span_s} s: {on_grid} of {} on a grid of {w}", columns.len());
    }
}

/// Frame 4, zoomed in: 3 ms is 144 samples, a line through each with a dot, values as written.
#[test]
fn frame4_zoomed_in_h() {
    let p = phase();
    let a = axis(p.0.clock(), 14.4512, 0.003, PANEL_PX);
    let r = layout_lane(p, &a, Orientation::Horizontal, Channels::Overlay, "A");
    assert_eq!(r.level, None);
    assert!(r.dots, "{} points apart", 1.0 / r.samples_per_px);
    assert_eq!(r.traces.len(), 3);
    let t = r.traces.first().expect("channel 0");
    let points = r.points_of(t);
    assert_eq!(points.len(), 146, "144 samples and one past each end");
    let first = points.first().expect("a point");
    assert!(first.along <= 0.0 && points.get(1).is_some_and(|q| q.along > 0.0));
    let mut want = Vec::new();
    eventfull_datagen::series::phase_currents(4, first.index - 513_600 + 571_200, 1, &mut want);
    assert!((first.value - f64::from(*want.first().expect("a count")) / 1000.0).abs() < 1e-12);
    assert_eq!(r.samples_read, 146);
}

/// The microphone's restart rescales: both stretches drawn on the lane's one axis, the quieter one smaller, and the
/// change marked where the new scale starts.
#[test]
fn frame4_rescale_h() {
    let m = mic();
    let a = axis(m.0.clock(), 0.0, 0.09, PANEL_PX);
    let r = layout_lane(m, &a, Orientation::Horizontal, Channels::Auto, "");
    assert_eq!(tick_texts(&r), [["1", "0", "\u{2212}1"]]);
    let ranges: std::collections::BTreeSet<String> = r.envelopes.iter().map(|e| e.map.range().text("")).collect();
    assert_eq!(ranges.into_iter().collect::<Vec<_>>(), ["\u{b1}1"], "one axis for both stretches");
    let texts: Vec<_> = r.rescales.iter().map(|m| strings(&r, m.texts)).collect();
    assert_eq!(
        texts,
        [[
            "rescaled: ~0.00003333 \u{2192} 0.00001 a count",
            "~0.00003333 \u{2192} 0.00001",
            "\u{2192} 0.00001"
        ]]
    );
    assert!(r.rescales.first().is_some_and(|m| (m.along - 0.05 / 0.09 * PANEL_PX).abs() < 1e-6));
    let peak = |lo: f64, hi: f64| {
        r.envelopes
            .iter()
            .flat_map(|e| r.columns_of(e))
            .filter(|c| c.along >= lo && c.along < hi)
            .map(|c| c.max)
            .fold(0.0, f64::max)
    };
    let (loud, quiet) = (peak(0.0, PANEL_PX * 0.4), peak(PANEL_PX * 0.6, PANEL_PX));
    assert!(loud > 0.9 && (quiet - 0.3).abs() < 0.02, "the quieter stretch is drawn smaller: {loud} {quiet}");
}

/// Channels: lanes from three by default, one lane each named and without ticks when thin; overlay on demand.
#[test]
fn frame4_lanes_and_overlay_both_orientations() {
    let p = phase();
    let a = axis(p.0.clock(), 0.0, 20.0, PANEL_PX);
    for o in [Orientation::Horizontal, Orientation::Vertical] {
        let lanes = layout_lane(p, &a, o, Channels::Auto, "A");
        let names: Vec<_> = lanes.lanes.iter().map(|l| lanes.name(l)).collect();
        assert_eq!(names, [Some("[0]"), Some("[1]"), Some("[2]")]);
        assert!(lanes.lanes.iter().all(|l| l.ticks.is_empty()), "lanes of 21 points carry no ticks");
        assert!(lanes.envelopes.iter().all(|e| e.lane == e.channel));
        let thin = layout_lane(p, &a, o, Channels::Overlay, "A");
        let ticks = thin.lanes.first().map_or(0, |l| l.ticks.len());
        assert_eq!(
            ticks,
            if o == Orientation::Horizontal { 3 } else { 0 },
            "72 points hold ticks across, not side by side"
        );
        let input = SeriesLaneInput {
            budget: Default::default(),
            digits: eventfull_view::series::Digits::DEFAULT,
            digits_from: eventfull_view::series::DigitsFrom::Span,
            width: eventfull_view::series::NumberWidth::Natural,
            readout: eventfull_view::series::CursorReadout::Held,
            end: None,
            axis: &a,
            clock: p.0.clock(),
            map: None,
            orientation: o,
            across_px: 150.0,
            channels: Channels::Overlay,
            unit: "A".into(),
            names: &[],
            value: &Default::default(),
            cursor: None,
            hover: None,
            wrap: None,
        };
        let overlay = series::layout(p.0.chain(), &p.1, &input).expect("a lane");
        assert_eq!(overlay.lanes.len(), 1);
        assert!(overlay.envelopes.iter().all(|e| e.lane == 0));
        let hi = overlay.lanes.first().and_then(|l| overlay.ticks_of(l).first()).expect("the upper tick").across;
        let lo = overlay.lanes.first().and_then(|l| overlay.ticks_of(l).last()).expect("the lower tick").across;
        match o {
            Orientation::Horizontal => assert!(hi < lo, "higher values up"),
            Orientation::Vertical => assert!(hi > lo, "higher values to the right"),
        }
    }
}

/// Over random windows on four clocks, both orientations and all channel settings: the reads within their bounds,
/// nothing drawn inside a restart, columns and points in order inside the lane, every value inside its range.
#[test]
fn lanes_hold_their_rules_over_random_windows() {
    let mut rng = eventfull_datagen::Rng::new(5);
    for (k, p) in clock_runs().iter().enumerate() {
        for i in 0..150 {
            let span = 120.0 * 10f64.powf(-4.0 * rng.unit());
            let start = rng.unit() * 130.0 - span / 2.0;
            let len = 150.0 + 1850.0 * rng.unit();
            let o = if i % 2 == 0 {
                Orientation::Horizontal
            } else {
                Orientation::Vertical
            };
            let ch = [Channels::Auto, Channels::Overlay, Channels::Lanes].get(i % 3).copied().unwrap_or_default();
            let a = axis(p.0.clock(), start, span, len);
            let input = SeriesLaneInput {
                budget: Default::default(),
                digits: eventfull_view::series::Digits::DEFAULT,
                digits_from: eventfull_view::series::DigitsFrom::Span,
                width: eventfull_view::series::NumberWidth::Natural,
                readout: eventfull_view::series::CursorReadout::Held,
                end: None,
                axis: &a,
                clock: p.0.clock(),
                map: None,
                orientation: o,
                across_px: 20.0 + 80.0 * rng.unit(),
                channels: ch,
                unit: "V".into(),
                names: &[],
                value: &Default::default(),
                cursor: None,
                hover: None,
                wrap: None,
            };
            let r = series::layout(p.0.chain(), &p.1, &input).expect("a lane");
            let at = format!("clock {k}, {start} s + {span} s over {len:.0} {o:?} {ch:?}");
            assert!(r.nodes_read as f64 <= (len * NODES_PER_PX_DEFAULT).ceil() * 3.0, "{at}: {}", r.nodes_read);
            assert!(r.samples_read as f64 <= (len * raw_max(&p.1)).ceil() + 6.0, "{at}: {}", r.samples_read);
            assert!(r.marks.is_empty(), "{at}: a finished run's range holds all its samples: {:?}", r.marks);
            drawn_in_order(&r, len, &at);
        }
    }
}

/// Asserts that lane `r` draws its columns and points in order inside the lane, none inside a restart, every value
/// inside its range.
fn drawn_in_order(r: &SeriesLane, len: f64, at: &str) {
    let inside_cut = |x: f64| r.cuts.iter().any(|c| x > c.along0 + 1e-6 && x < c.along1 - 1e-6);
    for e in &r.envelopes {
        let columns = r.columns_of(e);
        assert!(columns.windows(2).all(|w| matches!(w, [a, b] if a.along < b.along)), "{at}");
        for c in columns {
            assert!(c.along >= 0.0 && c.along < len + 1.0, "{at}: {c:?}");
            assert!(c.min <= c.mean + 1e-9 && c.mean <= c.max + 1e-9, "{at}: {c:?}");
            assert!(c.min >= e.map.bounds().0 && c.max <= e.map.bounds().1, "{at}: {c:?} in {:?}", e.map.range());
            if c.along > 1.0 && c.along < len - 1.0 {
                assert!(!inside_cut(c.along), "{at}: a column inside a restart: {c:?}");
            }
        }
    }
    for t in &r.traces {
        let points = r.points_of(t);
        assert!(
            points.windows(2).all(|w| matches!(w, [a, b] if a.along < b.along && b.index == a.index + 1)),
            "{at}"
        );
        assert!(points.iter().all(|q| !inside_cut(q.along)), "{at}");
    }
    assert!(r.rescales.iter().all(|m| m.along >= 0.0 && m.along <= len), "{at}");
    assert!(r.rescales.windows(2).all(|w| matches!(w, [a, b] if a.along < b.along)), "{at}");
}

/// Each channel's columns of `r` with their middles from `lo` to `hi` along: (channel, along, min, max, mean).
fn columns_between(r: &SeriesLane, lo: f64, hi: f64) -> Vec<(usize, f64, f64, f64, f64)> {
    r.envelopes
        .iter()
        .flat_map(|e| r.columns_of(e).iter().map(move |c| (e.channel, c)))
        .filter(|(_, c)| c.along >= lo && c.along <= hi)
        .map(|(ch, c)| (ch, c.along, c.min, c.max, c.mean))
        .collect()
}

/// Panning never changes what is shown: at a fixed scale, a window moved by whole points draws every column in view
/// of both with the same values, moved by the same amount. A column is a point's columns of the grid, so a pan by part
/// of a point may fold them otherwise. Over random windows and shifts on five runs and clocks.
#[test]
fn a_pan_never_changes_an_envelope_in_view() {
    let mut rng = eventfull_datagen::Rng::new(41);
    let runs: Vec<_> = std::iter::once((phase(), (0.03_f64, 20.0_f64)))
        .chain(clock_runs().iter().map(|r| (r, (15.0, 120.0))))
        .collect();
    for (k, (run, (span_lo, span_hi))) in runs.iter().enumerate() {
        for _ in 0..60 {
            let span = span_lo * (span_hi / span_lo).powf(rng.unit());
            let len = 300.0 + 1500.0 * rng.unit();
            let start = rng.unit() * (span_hi - span / 2.0);
            let shift_px = (0.4 * len * rng.unit()).round();
            let shift = shift_px / len * span;
            let a = layout_lane(run, &axis(run.0.clock(), start, span, len), Orientation::Horizontal, Channels::Overlay, "");
            let b = layout_lane(run, &axis(run.0.clock(), start + shift, span, len), Orientation::Horizontal, Channels::Overlay, "");
            assert_eq!(a.level, b.level);
            let end = |r: &SeriesLane| r.truncated_at.unwrap_or(len) - 3.0;
            let before = columns_between(&a, 3.0 + shift_px, end(&a).min(end(&b) + shift_px));
            let after = columns_between(&b, 3.0, end(&a).min(end(&b) + shift_px) - shift_px);
            let at = format!("run {k}: {start} s + {span} s over {len:.0}, moved {shift} s");
            assert_eq!(before.len(), after.len(), "{at}");
            for (x, y) in before.iter().zip(&after) {
                assert!((x.1 - shift_px - y.1).abs() < 1e-6, "{at}: {x:?} moved to {y:?}");
                assert_eq!((x.0, x.2, x.3, x.4), (y.0, y.2, y.3, y.4), "{at}: at {}", y.1);
            }
        }
    }
}

/// A track whose finest summary nodes hold more samples than a lane reads raw a point draws its whole length: in the
/// band of zoom where no level is fine enough for a column and the raw samples pass the bound, from the finest level.
#[test]
fn a_lane_finer_than_the_finest_nodes_draws_its_whole_length() {
    let run = coarse();
    let c = run.0.clock().clone();
    let rate = f64::from(COARSE_RATE_HZ);
    let node = f64::from(1_u32 << COARSE_BASE_SHIFT);
    // windows from 1 s, inside the minute of samples
    for per in [raw_max(&run.1) * 1.2, 100.0, 255.0, 300.0, node * 0.99, node * 1.1] {
        let span = per * PANEL_PX / rate;
        let r = layout_lane(run, &axis(&c, 1.0, span, PANEL_PX), Orientation::Horizontal, Channels::Overlay, "");
        let last = r.columns.iter().map(|col| col.along).fold(f64::NEG_INFINITY, f64::max);
        assert_eq!(r.truncated_at, None, "{per} samples a point");
        // a column at its middle: within a node of the end where nodes are drawn
        let edge = (node / per).max(1.0) + 1.0;
        assert!(last >= PANEL_PX - edge, "{per} samples a point: drawn to {last:.0} of {PANEL_PX}");
        assert!(r.samples_read as f64 <= raw_max(&run.1) * PANEL_PX, "{per}: within the raw bound");
        // samples without a gap are one band, also where its columns are nodes wider than a point (TL-220)
        assert_eq!(r.envelopes.len(), 1, "{per} samples a point: one unbroken envelope");
    }
}

/// The raw read bound counts bytes as the track stores them (TL-172): a smaller budget reads fewer samples, and a
/// sample's bytes are its channels' values together.
#[test]
fn the_raw_bound_counts_the_samples_bytes() {
    let run = coarse();
    let c = run.0.clock().clone();
    let bytes = run.1.sample_bytes();
    assert_eq!(bytes, 2, "one channel of i16");
    let rate = f64::from(COARSE_RATE_HZ);
    // 20 samples a point: under the default bound, read raw
    let a = axis(&c, 1.0, 20.0 * PANEL_PX / rate, PANEL_PX);
    let wide = layout_lane(run, &a, Orientation::Horizontal, Channels::Overlay, "");
    assert!(wide.samples_read as f64 > 10.0 * PANEL_PX, "raw: {} samples", wide.samples_read);
    #[expect(clippy::cast_precision_loss, reason = "a few bytes")]
    let narrow = SeriesBudget { raw_bytes_per_px: 5.0 * bytes as f64, ..SeriesBudget::default() };
    let r = layout_budget(run, &a, (Orientation::Horizontal, Channels::Overlay, ""), narrow);
    assert!(r.samples_read as f64 <= 5.0 * PANEL_PX + 6.0, "5 samples a point at most: {}", r.samples_read);
}

/// A lane whose window reaches past the samples, zoomed out to the coarsest level, stops nowhere: the store answers
/// for the samples not written with nothing to read, which no bound cuts.
#[test]
fn a_lane_past_the_samples_stops_nowhere() {
    let run = coarse();
    let c = run.0.clock().clone();
    let span = f64::from(COARSE_SPAN.get());
    for len in [100.0, 300.0, 968.0] {
        // the samples end at four fifths of the lane
        let r = layout_lane(run, &axis(&c, 0.0, span * 1.25, len), Orientation::Horizontal, Channels::Overlay, "");
        let last = r.columns.iter().map(|col| col.along).fold(f64::NEG_INFINITY, f64::max);
        assert_eq!(r.truncated_at, None, "{len} points, level {:?}", r.level);
        assert!(last >= len * 0.8 - 2.0, "{len} points: drawn to {last:.0}");
        assert!(r.samples_read as f64 <= raw_max(&run.1) * len, "{len}: within the raw bound");
    }
}

/// A run being written, followed and zoomed out until a column holds more samples than the lane reads raw, draws to its
/// newest samples: from its coarsest level and from the finer ones where that level has no node yet.
#[test]
fn a_followed_lane_zoomed_out_draws_to_its_newest_samples() {
    const SECONDS: u32 = 1500;
    let mut live = LiveSeries::new(0).expect("a live run");
    for _ in 0..SECONDS {
        live.second_without_events().expect("a second");
    }
    let chain = live.reader().expect("a run in a file").expect("open");
    let t = *live.series().first().expect("a series");
    let track = SeriesTrack::open(&chain, t).expect("a track");
    let c = ns_clock().expect("the clock");
    for len in [20.0, 60.0, 100.0, 200.0, 400.0] {
        let input = SeriesLaneInput {
            budget: Default::default(),
            digits: eventfull_view::series::Digits::DEFAULT,
            digits_from: eventfull_view::series::DigitsFrom::Span,
            width: eventfull_view::series::NumberWidth::Natural,
            readout: eventfull_view::series::CursorReadout::Held,
            end: None,
            axis: &axis(&c, 0.0, f64::from(SECONDS), len),
            clock: &c,
            map: None,
            orientation: Orientation::Horizontal,
            across_px: LANE_PX,
            channels: Channels::Overlay,
            unit: "".into(),
            names: &[],
            value: &Default::default(),
            cursor: None,
            hover: None,
            wrap: None,
        };
        let r = series::layout(&chain, &track, &input).expect("a lane");
        let last = r.columns.iter().map(|col| col.along).fold(f64::NEG_INFINITY, f64::max);
        assert_eq!(r.truncated_at, None, "{len} points, level {:?}", r.level);
        assert!(last >= len - 1.0, "{len} points: drawn to {last:.1}");
        assert!(r.samples_read as f64 <= raw_max(&track) * len, "{len}: within the raw bound");
    }
}

/// A column's width: the largest power of two at or under the samples a point, a scale a last bit under a power of
/// two counted as it, never less than one sample.
#[test]
fn column_widths_are_powers_of_two() {
    let w = |x: f64| series::column_width(x).get();
    assert_eq!(w(400.0 / 11.0), 32, "36.36 samples a point");
    assert_eq!(w(2.5), 2, "2.5");
    assert_eq!(w(64.0), 64, "a power of two");
    assert_eq!(w(64.0 * (1.0 - 1e-15)), 64, "a last bit under a power of two");
    assert_eq!(w(63.9), 32, "under 64");
    assert_eq!(w(1.9), 1, "under 2");
    assert_eq!(w(0.5), 1, "under one sample");
    assert_eq!(w(f64::NAN), 1, "no scale");
}

/// Columns keyed by their first sample: (last sample, min, max, mean).
type Inner = BTreeMap<u64, (u64, f64, f64, f64)>;

/// Channel 0's columns of `r` keyed by their first sample, the first and last of each run and those within 3 points of
/// the lane's ends left out: (last sample, min, max, mean).
fn inner_columns(r: &SeriesLane, len: f64) -> Inner {
    r.envelopes
        .iter()
        .filter(|e| e.channel == 0)
        .flat_map(|e| r.columns_of(e).iter().skip(1).take(e.columns.len().saturating_sub(2)))
        .filter(|c| c.along > 3.0 && c.along < len - 3.0)
        .map(|c| (c.first, (c.last, c.min, c.max, c.mean)))
        .collect()
}

/// One-point slides at round scales, 2.5, 3.33, 36.36 and 100 samples a point of 48 kHz over 1320 points, where a
/// column width kept as an f64 moves in its last bit with the window's start: a column met in two slides holds the
/// same samples and values in both.
#[test]
fn a_one_point_slide_at_a_round_scale_moves_whole_columns() {
    let p = phase();
    let c = p.0.clock().clone();
    for per in [2.5, 10.0 / 3.0, 400.0 / 11.0, 100.0] {
        let span = per * PANEL_PX / 48_000.0;
        let mut prev: Option<Inner> = None;
        let mut met = 0;
        for k in 0..100 {
            let a = axis(&c, 0.3 + f64::from(k) * span / PANEL_PX, span, PANEL_PX);
            let cols = inner_columns(&layout_lane(p, &a, Orientation::Horizontal, Channels::Overlay, "A"), PANEL_PX);
            assert!(!cols.is_empty(), "per {per}: an envelope");
            if let Some(pc) = &prev {
                for (first, v) in &cols {
                    if let Some(w) = pc.get(first) {
                        met += 1;
                        assert_eq!(v, w, "per {per}, slide {k}: the column from sample {first}");
                    }
                }
            }
            prev = Some(cols);
        }
        assert!(met > 1000, "per {per}: {met} columns met twice");
    }
}

/// Zooming in step by step at one middle, through the switch from summaries to samples: every coarser column inside
/// the finer lane is covered by the finer columns over it, and where they hold exactly its samples its extremes are
/// theirs. A column folds whole columns of the grid, so the finer ones over a coarser one never hold less.
#[test]
fn columns_nest_across_the_switch_from_summaries_to_samples() {
    let p = phase();
    let c = p.0.clock().clone();
    let mut prev: Option<(Option<u8>, Inner)> = None;
    let (mut checked, mut exact, mut uncovered, mut switches) = (0, 0, 0, 0);
    for i in 0..120 {
        let per = 2000.0 * (2.0_f64 / 2000.0).powf(f64::from(i) / 119.0);
        let span = per * PANEL_PX / 48_000.0;
        let r = layout_lane(p, &axis(&c, 1.0 - span / 2.0, span, PANEL_PX), Orientation::Horizontal, Channels::Overlay, "A");
        let fine = inner_columns(&r, PANEL_PX);
        let level = r.level;
        if let Some((coarse_level, coarse)) = &prev {
            if coarse_level.is_some() && level.is_none() {
                switches += 1;
            }
            let (Some(lo), Some(hi)) = (fine.keys().next(), fine.values().map(|v| v.0).max()) else {
                continue;
            };
            for (first, (last, mn, mx, _)) in coarse.range(*lo..).filter(|(_, v)| v.0 <= hi) {
                // the finer columns reaching into it, the one starting before it too
                let before = fine.range(..*first).next_back().filter(|(_, v)| v.0 >= *first);
                let under: Vec<_> = before.into_iter().chain(fine.range(*first..=*last)).collect();
                // at a restart, where the finer lane's envelopes end and their end columns are left out
                if under.is_empty() {
                    continue;
                }
                let (lo_f, hi_f) = (under.first().map(|(f, _)| **f), under.last().map(|(_, v)| v.0));
                let at = format!("per {per:.2}: column {first}..={last} under {lo_f:?}..={hi_f:?}");
                // around a restart the finer lane's envelopes end early: their end columns are left out
                if !(lo_f.is_some_and(|f| f <= *first) && hi_f.is_some_and(|l| l >= *last)) {
                    uncovered += 1;
                    continue;
                }
                let fmn = under.iter().map(|(_, v)| v.1).fold(f64::INFINITY, f64::min);
                let fmx = under.iter().map(|(_, v)| v.2).fold(f64::NEG_INFINITY, f64::max);
                assert!(fmn <= *mn && fmx >= *mx, "{at}: its extremes among theirs");
                if (lo_f, hi_f) == (Some(*first), Some(*last)) {
                    assert_eq!((fmn, fmx), (*mn, *mx), "{at}: exactly theirs");
                    exact += 1;
                }
                checked += 1;
            }
        }
        prev = Some((level, fine));
    }
    assert!(checked > 10_000, "{checked} columns checked");
    assert!(exact * 4 > checked, "{exact} of {checked} columns held exactly");
    assert!(uncovered * 100 < checked, "{uncovered} of {checked} columns not covered");
    assert_eq!(switches, 1, "the steps cross from summaries to samples once");
}

/// The switch from an envelope to lines over one set of samples: the middle fifth of a window drawn at 1.9 samples
/// a point, then from the same middle at 0.8; the lines through those samples reach the envelope's extremes exactly.
#[test]
fn the_switch_to_lines_keeps_the_extremes_of_the_same_samples() {
    let p = phase();
    let c = p.0.clock().clone();
    let at = |per: f64| {
        let span = per * PANEL_PX / 48_000.0;
        layout_lane(p, &axis(&c, 3.1 - span / 2.0, span, PANEL_PX), Orientation::Horizontal, Channels::Overlay, "A")
    };
    let env = at(1.9);
    let lines = at(0.8);
    assert!(!env.envelopes.is_empty(), "an envelope at 1.9 samples a point");
    assert!(lines.envelopes.is_empty() && !lines.traces.is_empty(), "lines at 0.8");
    let middle: Vec<_> = inner_columns(&env, PANEL_PX)
        .into_iter()
        .filter(|(f, _)| {
            env.envelopes
                .iter()
                .flat_map(|e| env.columns_of(e))
                .any(|c| c.first == *f && (c.along - PANEL_PX / 2.0).abs() < PANEL_PX / 10.0)
        })
        .collect();
    let (Some(lo), Some(hi)) = (middle.first().map(|m| m.0), middle.last().map(|m| m.1.0)) else {
        panic!("columns in the middle fifth")
    };
    let emn = middle.iter().map(|m| m.1.1).fold(f64::INFINITY, f64::min);
    let emx = middle.iter().map(|m| m.1.2).fold(f64::NEG_INFINITY, f64::max);
    let points: Vec<&TracePoint> = lines
        .traces
        .iter()
        .filter(|t| t.channel == 0)
        .flat_map(|t| lines.points_of(t))
        .filter(|q| (lo..=hi).contains(&q.index))
        .collect();
    assert_eq!(points.len() as u64, hi - lo + 1, "every sample {lo}..={hi} on the lines");
    let lmn = points.iter().map(|q| q.value).fold(f64::INFINITY, f64::min);
    let lmx = points.iter().map(|q| q.value).fold(f64::NEG_INFINITY, f64::max);
    assert_eq!((lmn, lmx), (emn, emx), "samples {lo}..={hi}: the lines' extremes are the envelope's");
}

/// [eventfull_samples::series::non_finite_run]: a sine with NaN and infinities among its samples.
fn floats() -> &'static (SeriesRun, SeriesTrack) {
    static RUN: OnceLock<(SeriesRun, SeriesTrack)> = OnceLock::new();
    RUN.get_or_init(|| {
        let run = eventfull_samples::series::non_finite_run().expect("a run");
        let track = SeriesTrack::open(run.chain(), run.track()).expect("a track");
        (run, track)
    })
}

/// The samples of `r`'s marks of each kind, where they were read one by one.
fn marked(r: &SeriesLane, off: Off) -> Option<u64> {
    r.marks.iter().filter(|m| m.off == off).map(|m| m.count).sum()
}

/// The texts of `r`'s marks of kind `off`.
fn texts(r: &SeriesLane, off: Off) -> Vec<Vec<String>> {
    r.marks.iter().filter(|m| m.off == off).map(|m| strings(r, m.texts)).collect()
}

/// NaN and infinite samples stay out of envelopes and the value range, and are counted and marked at the lane's
/// edge.
#[test]
fn non_finite_samples_are_counted_and_marked() {
    let f = floats();
    let r = layout_lane(f, &axis(f.0.clock(), 0.0, 20.0, 200.0), Orientation::Horizontal, Channels::Auto, "V");
    assert_eq!(tick_texts(&r), [["2 V", "0", "\u{2212}2"]], "the range of the finite samples");
    assert!(r.level.is_some(), "zoomed out reads summaries");
    assert!(
        r.envelopes
            .iter()
            .flat_map(|e| r.columns_of(e))
            .all(|c| c.min.is_finite() && c.max.is_finite() && c.mean.is_finite()),
        "{:?}",
        r.envelopes
    );
    assert_eq!(marked(&r, Off::NotANumber), Some(1003));
    assert_eq!(marked(&r, Off::Above), Some(1));
    assert_eq!(marked(&r, Off::Below), Some(2));
    let nan = r.marks.iter().filter(|m| m.off == Off::NotANumber).collect::<Vec<_>>();
    assert_eq!(nan.len(), 2, "one mark per run of columns: {nan:?}");
    let px = |s: f64| s / 20.0 * 200.0;
    assert!(
        nan.iter()
            .any(|m| m.along0 >= px(15.0) - 1.0 && m.along1 <= px(16.0) + 1.0 && m.along1 - m.along0 > 8.0),
        "{nan:?}"
    );
    let around = |s: f64| {
        r.envelopes
            .iter()
            .filter(|e| r.columns_of(e).first().is_some_and(|c| c.along < px(s)) && r.columns_of(e).last().is_some_and(|c| c.along > px(s)))
            .count()
    };
    assert_eq!(around(15.5), 0, "no envelope runs through a second of NaN");
    assert_eq!(texts(&r, Off::Above), [["1 over", "1"]]);
    assert_eq!(texts(&r, Off::Below), [["2 under", "2"]]);
    assert!(texts(&r, Off::NotANumber).contains(&vec!["1\u{2009}000 NaN".to_owned(), "1\u{2009}000".to_owned()]));
    marks_at_lane_edges(&r);
}

/// Asserts that `r`'s marks sit at its first lane's edges: over at the top, under and NaN at the bottom.
fn marks_at_lane_edges(r: &SeriesLane) {
    let lane = r.lanes.first().expect("a lane");
    for m in &r.marks {
        let edge = if m.off == Off::Above { lane.across0 } else { lane.across1 };
        assert_eq!(m.across, edge, "over at the top edge, under and NaN at the bottom: {m:?}");
    }
}

/// A float lane without a unit writes its value at the cursor to its readout's digits, not every digit of the float
/// (TL-45): on ±2, four digits by default are three decimals.
#[test]
fn a_float_without_a_unit_is_written_to_the_lanes_digits() {
    let f = floats();
    let a = axis(f.0.clock(), 4.9, 0.02, 1000.0);
    let zoomed = layout_lane(f, &a, Orientation::Horizontal, Channels::Auto, "");
    let q = *zoomed.traces.first().and_then(|t| zoomed.points_of(t).get(3)).expect("a point");
    let at = |digits: Digits| {
        let r = lane_with(f, &a, (q.tick, digits, ""));
        let c = r.cursor.clone().expect("on the axis");
        strings(&r, c.texts).concat()
    };
    let decimals = |t: &str| t.split_once('.').map_or(0, |(_, d)| d.len());
    let three = at(Digits::DEFAULT);
    assert_eq!(decimals(&three), 3, "{three}: four digits at the bound 2");
    let seven = at(Digits::new(7).expect("in range"));
    assert_eq!(decimals(&seven), 7, "{seven}");
    let read = |t: &str| t.replace('\u{2212}', "-").parse::<f64>().expect("a number");
    assert!(
        (read(&three) - q.value).abs() <= 5e-4 && (read(&seven) - q.value).abs() <= 5e-8,
        "{three} {seven} {}",
        q.value
    );
}

/// 1 s of floats from 1000.1 to 1000.3 at 1 kHz: a narrow range far from zero.
fn offset() -> &'static (SeriesRun, SeriesTrack) {
    static RUN: OnceLock<(SeriesRun, SeriesTrack)> = OnceLock::new();
    RUN.get_or_init(|| {
        #[expect(clippy::cast_precision_loss, reason = "a sample index under 1000")]
        let v: Vec<f32> = (0..1000).map(|i| 1000.1 + 0.2 * (i as f32 / 999.0)).collect();
        let run = eventfull_samples::series::floats_run(ns_clock().expect("a clock"), "offset", 1, 1000, &v).expect("a run");
        let track = SeriesTrack::open(run.chain(), run.track()).expect("a track");
        (run, track)
    })
}

/// A lane over a narrow range far from zero counts its digits over the span by default, so the cursor tells
/// samples apart; counted at the larger bound, every sample reads "1000" (TL-45).
#[test]
fn a_narrow_range_counts_its_digits_over_its_span() {
    let f = offset();
    let a = axis(f.0.clock(), 0.4, 0.02, 1000.0);
    let zoomed = layout_lane(f, &a, Orientation::Horizontal, Channels::Auto, "");
    let q = *zoomed.traces.first().and_then(|t| zoomed.points_of(t).get(3)).expect("a point");
    let at = |from| {
        let r = lane_counted(f, &a, (q.tick, (Digits::DEFAULT, from), ""));
        let c = r.cursor.clone().expect("on the axis");
        strings(&r, c.texts).concat()
    };
    assert_eq!(at(DigitsFrom::Bound), "\u{2007}1\u{2009}000", "four digits at the bound 1000: no decimals");
    let span = at(DigitsFrom::Span).replace(['\u{2007}', '\u{2009}'], "");
    assert_eq!(span.split_once('.').map(|(_, d)| d.len()), Some(4), "{span}: four digits over a span of tenths");
    assert!((span.parse::<f64>().expect("a number") - q.value).abs() <= 5e-5, "{span} {}", q.value);
    assert_eq!(at(DigitsFrom::Span), at(DigitsFrom::default()), "the span by default");
}

/// Zoomed in, the line breaks at a NaN sample, which is counted and marked.
#[test]
fn a_line_breaks_at_a_non_finite_sample() {
    let f = floats();
    let zoomed = layout_lane(f, &axis(f.0.clock(), 4.99, 0.02, 1000.0), Orientation::Horizontal, Channels::Auto, "V");
    assert_eq!(zoomed.level, None);
    assert_eq!(zoomed.traces.len(), 2, "the line breaks at the NaN");
    assert!(zoomed.traces.iter().flat_map(|t| zoomed.points_of(t)).all(|p| p.value.is_finite()));
    assert_eq!(marked(&zoomed, Off::NotANumber), Some(3));
    assert_eq!(zoomed.marks.len(), 1);
    assert_eq!(texts(&zoomed, Off::NotANumber), [["3 NaN", "3"]]);
}

/// A track of open frames only, nothing sealed, takes its range from its samples, not from its value type's.
#[test]
fn a_track_of_open_frames_takes_its_range_from_its_samples() {
    let sample = eventfull_samples::store::SampleStore::new(3).expect("a store");
    let mut live = sample.live_series("motor.open", eventfull_store::SeriesChain::Shared).expect("a live run");
    live.push_open(500).expect("a push");
    let held = sample.store.read_run(live.run()).expect("the run");
    let track = SeriesTrack::open(held.chain_of(live.track), live.track).expect("a track");
    // the triangle from -1000 to 1000 counts of 1e-3, not the i16's +-32.767
    assert_eq!(track.extents().whole(), Some((-1.0, 1.0)), "the triangle's range");
    drop(held);
    live.close().expect("a close");
}

/// The growing track opened on its first half by `rule`, its whole run, and the track refreshed on it.
fn grown(rule: RangeRule) -> (SeriesRun, SeriesTrack, bool) {
    let [first, whole] = eventfull_samples::series::growing_runs().expect("the runs");
    let mut track = SeriesTrack::open_with(first.chain(), first.track(), rule).expect("a track");
    assert_eq!(track.axis(ValueScale::Linear).text("V"), "\u{b1}1 V", "the first half's range");
    let widened = track.refresh(whole.chain()).expect("a refresh");
    (whole, track, widened)
}

/// Runs of track `v` at 1 kHz from 0 s: of no sample, and of 400 samples of floor noise within 20 mV.
fn empty_then_noise() -> [SeriesRun; 2] {
    let run = |counts: Vec<i16>| {
        let stretch = eventfull_datagen::series::Stretch {
            start: Some(eventfull_time::FloatSecs::of(0.0)),
            per_count: (1, 1000),
            counts,
        };
        eventfull_samples::series::stretches_run(ns_clock().expect("a clock"), "v", 1, 1000, &[stretch]).expect("a run")
    };
    let noise = (0..400).map(|i: i16| (i * 37) % 41 - 20).collect();
    [run(Vec::new()), run(noise)]
}

/// A track opened before its first sample, by either rule, takes the range its first samples give, as a track
/// opened on them finds it: not the stand-in range of no sample, which a signal within it never widened.
#[test]
fn a_track_opened_before_its_samples_fits_them_as_one_opened_on_them() {
    let [empty, noise] = empty_then_noise();
    let opened = SeriesTrack::open(noise.chain(), noise.track()).expect("a track");
    let want = opened.axis(ValueScale::Linear).text("V");
    assert_eq!(want, "\u{b1}20 mV", "the noise's range");
    for rule in [RangeRule::Widen, RangeRule::Fixed] {
        let mut track = SeriesTrack::open_with(empty.chain(), empty.track(), rule).expect("a track");
        assert!(!track.refresh(noise.chain()).expect("a refresh"), "{rule:?}: a first fit, not a widening");
        assert_eq!(track.axis(ValueScale::Linear).text("V"), want, "{rule:?}");
        assert_eq!(track.axis(ValueScale::Log), opened.axis(ValueScale::Log), "{rule:?}");
    }
}

/// Widen: the range takes the samples past it at the first of them, a mark there names both ranges, and nothing is
/// marked past the range; a refresh without new samples changes nothing.
#[test]
#[expect(clippy::maybe_infinite_iter, reason = "the growing track passes 1 V within its samples")]
fn a_growing_track_widens_its_range_where_it_grew() {
    let (run, mut track, widened) = grown(RangeRule::Widen);
    assert!(widened);
    let first_past = (GROWING_HALF..).find(|&i| growing_count(i).abs() > 1000).expect("a sample past 1 V") as u64;
    let w = track.widened().iter().find(|w| w.to.scale() == ValueScale::Linear).expect("a widening");
    assert_eq!((w.index, w.from.text("V"), w.to.text("V")), (first_past, "\u{b1}1 V".into(), "\u{b1}3 V".into()));
    let p = (run, track.clone());
    let r = layout_lane(&p, &axis(p.0.clock(), 0.0, 20.0, 1000.0), Orientation::Horizontal, Channels::Auto, "V");
    assert_eq!(tick_texts(&r), [["3 V", "0", "\u{2212}3"]]);
    let texts: Vec<_> = r.widenings.iter().map(|m| strings(&r, m.texts)).collect();
    assert_eq!(texts, [["range \u{b1}1 V \u{2192} \u{b1}3 V", "\u{2192} \u{b1}3 V"]]);
    let at = r.widenings.first().expect("a mark").along;
    assert!((at - first_past as f64 / 20_000.0 * 1000.0).abs() < 1e-6, "{at}");
    assert!(r.marks.is_empty(), "{:?}", r.marks);
    assert!(!track.refresh(p.0.chain()).expect("a refresh"), "nothing new");
    assert_eq!(track.widened().len(), 2, "the linear axis and the log one");
}

/// A track held to an edge shows the samples up to it alone, as if the rest were not yet written: its stretches end
/// there, its range is the one before the first sample past the edge widened it, and no mark of that widening is
/// drawn. Let go, it shows every sample again (TRK-2).
#[test]
#[expect(clippy::maybe_infinite_iter, reason = "the growing track passes 1 V within its samples")]
fn a_track_held_to_an_edge_shows_nothing_past_it() {
    let (run, mut track, widened) = grown(RangeRule::Widen);
    assert!(widened);
    let first_past = (GROWING_HALF..).find(|&i| growing_count(i).abs() > 1000).expect("a sample past 1 V") as u64;
    let all = track.stretches().last().map(|s| s.samples().end);
    let edge = track.tick_of(0, first_past - 1).expect("the tick before the widening");
    assert!(track.hold_to(Some(edge)), "held");
    assert!(!track.hold_to(Some(edge)), "held there already");
    assert_eq!(track.stretches().last().map(|s| s.samples().end), Some(first_past), "the samples up to the edge");
    assert_eq!(track.axis(ValueScale::Linear).text("V"), "\u{b1}1 V", "the range before the widening");
    let p = (run, track.clone());
    let r = layout_lane(&p, &axis(p.0.clock(), 0.0, 20.0, 1000.0), Orientation::Horizontal, Channels::Auto, "V");
    assert_eq!(tick_texts(&r), [["1 V", "0", "\u{2212}1"]]);
    assert!(r.widenings.is_empty(), "no widening past the edge: {:?}", r.widenings);
    let reach = r.traces.iter().flat_map(|t| r.points_of(t)).map(|q| q.tick).max();
    assert!(reach.is_none_or(|t| t <= edge), "{reach:?} past {edge}");
    assert!(track.hold_to(None), "let go");
    assert_eq!(track.stretches().last().map(|s| s.samples().end), all, "every sample again");
    assert_eq!(track.axis(ValueScale::Linear).text("V"), "\u{b1}3 V", "the range widened");
}

/// Fixed: the range stays; samples past it are drawn clipped and marked at the lane's edge, counted where read one
/// by one, not counted from summaries.
#[test]
fn a_fixed_range_marks_samples_past_it() {
    let (run, track, widened) = grown(RangeRule::Fixed);
    assert!(!widened);
    assert_eq!(track.widened(), []);
    let p = (run, track);
    let out = layout_lane(&p, &axis(p.0.clock(), 0.0, 20.0, 200.0), Orientation::Horizontal, Channels::Auto, "V");
    assert!(out.level.is_some());
    assert_eq!(tick_texts(&out), [["1 V", "0", "\u{2212}1"]]);
    let above: Vec<_> = out.marks.iter().filter(|m| m.off == Off::Above).collect();
    assert!(!above.is_empty() && above.iter().all(|m| m.along0 >= 100.0 - 1.0), "{above:?}");
    assert!(
        above.iter().any(|m| m.count.is_none() && strings(&out, m.texts) == ["over"]),
        "from summaries: {above:?}"
    );
    let lane = out.lanes.first().expect("a lane");
    assert!(out.marks.iter().all(|m| m.across == if m.off == Off::Above { lane.across0 } else { lane.across1 }));
    let zoomed = layout_lane(&p, &axis(p.0.clock(), 11.0, 0.4, 1000.0), Orientation::Horizontal, Channels::Auto, "V");
    assert_eq!(zoomed.level, None);
    let window = 11_000..=11_400;
    let want = |f: fn(i16) -> bool| window.clone().filter(|&i| f(growing_count(i))).count() as u64;
    let count = |off: Off| zoomed.marks.iter().filter(|m| m.off == off).map(|m| m.count).sum::<Option<u64>>();
    assert!(want(|c| c > 1000) > 0 && want(|c| c < -1000) > 0, "the window holds samples past both bounds");
    assert_eq!(count(Off::Above), Some(want(|c| c > 1000)));
    assert_eq!(count(Off::Below), Some(want(|c| c < -1000)));
    assert!(
        zoomed.traces.iter().flat_map(|t| zoomed.points_of(t)).any(|q| q.value > 1.0),
        "drawn, clipped by the painter"
    );
}

/// Bounds: the range is the one given, before any sample and as samples far inside it and past it arrive; those past
/// it are marked at the lane's edge (TL-45).
#[test]
fn a_range_at_given_bounds_holds_them_whatever_the_samples() {
    let rule = RangeRule::bounds(-1.0, 1.0).expect("bounds in order");
    let [empty, noise] = empty_then_noise();
    let mut quiet = SeriesTrack::open_with(empty.chain(), empty.track(), rule).expect("a track");
    let given = [ValueScale::Linear, ValueScale::Log].map(|s| quiet.axis(s));
    assert_eq!(given.map(|a| a.text("V")), ["\u{b1}1 V", "log \u{2212}1 V to 1 V"], "before any sample");
    assert!(!quiet.refresh(noise.chain()).expect("a refresh"), "20 mV of noise");
    assert_eq!([ValueScale::Linear, ValueScale::Log].map(|s| quiet.axis(s)), given, "samples far inside");
    let (run, past, widened) = grown(rule);
    assert!(!widened, "samples to 3 V widen nothing");
    assert_eq!(past.widened(), []);
    assert_eq!([ValueScale::Linear, ValueScale::Log].map(|s| past.axis(s)), given, "samples past them");
    let opened = SeriesTrack::open_with(run.chain(), run.track(), rule).expect("a track");
    assert_eq!(opened.axis(ValueScale::Linear), given[0], "opened on them");
    let p = (run, past);
    let out = layout_lane(&p, &axis(p.0.clock(), 0.0, 20.0, 200.0), Orientation::Horizontal, Channels::Auto, "V");
    assert_eq!(tick_texts(&out), [["1 V", "0", "\u{2212}1"]]);
    assert!(out.marks.iter().any(|m| m.off == Off::Above) && out.marks.iter().any(|m| m.off == Off::Below));
}

/// Given bounds are the axis' own, never rounded outward, linear and log; bounds that make no axis are refused.
#[test]
fn given_bounds_are_drawn_exactly() {
    let text = |lo: f64, hi: f64, s: ValueScale| ValueBounds::new(lo, hi).expect("in order").axis(s).text("");
    assert_eq!(text(-0.9, 0.37, ValueScale::Linear), "\u{2212}0.9 to 0.37");
    assert_eq!(text(-0.0, 1013.25, ValueScale::Linear), "0 to 1\u{2009}013.25");
    let floor = |lo: f64, hi: f64| ValueBounds::new(lo, hi).expect("in order").axis(ValueScale::Log).log_floor;
    assert_eq!(text(20.0, 15_000.0, ValueScale::Log), "log 20 to 15\u{2009}000");
    assert_eq!(floor(20.0, 15_000.0), Some(1), "the decade of the bound nearer zero");
    assert_eq!(floor(-15_000.0, -20.0), Some(1));
    assert_eq!(floor(-1.0, 1.0), Some(-1), "a tenth of the nearer bound across zero");
    assert_eq!(floor(0.0, 100.0), Some(-4), "six decades from zero");
    let refused = [(1.0, 1.0), (1.0, -1.0), (f64::NAN, 1.0), (0.0, f64::INFINITY), (f64::MIN, f64::MAX)];
    for (lo, hi) in refused {
        assert_eq!(ValueBounds::new(lo, hi), None, "{lo} to {hi}");
    }
}

/// A log axis at given bounds ticks every decade inside them, its top one too where a bound is no power of ten.
#[test]
fn a_log_axis_at_given_bounds_ticks_its_decades() {
    let [_, noise] = empty_then_noise();
    let rule = RangeRule::bounds(0.02, 15.0).expect("bounds in order");
    let track = SeriesTrack::open_with(noise.chain(), noise.track(), rule).expect("a track");
    let value = ValueAxisState { scale: ValueScale::Log, ..ValueAxisState::default() };
    let a = axis(noise.clock(), 0.0, 0.4, 200.0);
    let p = (noise, track);
    let how = (Orientation::Horizontal, Channels::Auto, "V");
    let out = layout_valued(&p, &a, how, SeriesBudget::default(), &value);
    let labelled: Vec<_> = tick_texts(&out).concat().into_iter().filter(|t| !t.is_empty()).collect();
    assert_eq!(labelled, ["100 mV", "1 V", "10 V"]);
}

/// `run`'s lane over `a` with the cursor at `t`.
fn lane_at(run: &(SeriesRun, SeriesTrack), a: &TimeAxis, t: i64) -> SeriesLane {
    lane_with(run, a, (t, Digits::DEFAULT, "A"))
}

/// `run`'s lane over `a` with the cursor at `t`, writing `digits` with `unit`.
fn lane_with(run: &(SeriesRun, SeriesTrack), a: &TimeAxis, (t, digits, unit): (i64, Digits, &str)) -> SeriesLane {
    lane_counted(run, a, (t, (digits, DigitsFrom::Span), unit))
}

/// `run`'s lane over `a` with the cursor at `t`, writing `digits` counted as `from` says, with `unit`; both samples
/// between two.
fn lane_counted(run: &(SeriesRun, SeriesTrack), a: &TimeAxis, (t, (digits, from), unit): (i64, (Digits, DigitsFrom), &str)) -> SeriesLane {
    lane_reading(run, a, (t, CursorReadout::Neighbours), ((digits, from), unit))
}

/// `run`'s lane over `a` with the cursor at `t` written as `readout` says, its `digits` counted as `from` says, with
/// `unit`.
fn lane_reading(
    run: &(SeriesRun, SeriesTrack),
    a: &TimeAxis,
    (t, readout): (i64, CursorReadout),
    ((digits, from), unit): ((Digits, DigitsFrom), &str),
) -> SeriesLane {
    lane_ending(run, a, (t, readout, None), ((digits, from), unit))
}

/// `run`'s lane over `a` with the cursor at `t` written as `readout` says, the run ending at `end`, its `digits`
/// counted as `from` says, with `unit`.
fn lane_ending(
    run: &(SeriesRun, SeriesTrack),
    a: &TimeAxis,
    (t, readout, end): (i64, CursorReadout, Option<i64>),
    ((digits, from), unit): ((Digits, DigitsFrom), &str),
) -> SeriesLane {
    lane_wide(run, a, (t, readout, end), ((digits, from, NumberWidth::Natural), unit))
}

/// [lane_ending] with its numbers as wide as `width` says.
fn lane_wide(
    run: &(SeriesRun, SeriesTrack),
    a: &TimeAxis,
    (t, readout, end): (i64, CursorReadout, Option<i64>),
    ((digits, from, width), unit): ((Digits, DigitsFrom, NumberWidth), &str),
) -> SeriesLane {
    lane_full(run, a, (t, readout, end), ((digits, from, width), unit))
}

/// `run`'s lane over `a` with the cursor at `t`, held, the run written up to `covered`, its end and live edge.
fn lane_covered(run: &(SeriesRun, SeriesTrack), a: &TimeAxis, (t, covered): (i64, Option<i64>)) -> SeriesLane {
    let format = (Digits::DEFAULT, DigitsFrom::Span, NumberWidth::Natural);
    lane_full(run, a, (t, CursorReadout::Held, covered), (format, "A"))
}

/// [lane_wide] with the run ending at `end`, its live edge.
fn lane_full(
    run: &(SeriesRun, SeriesTrack),
    a: &TimeAxis,
    (t, readout, end): (i64, CursorReadout, Option<i64>),
    ((digits, from, width), unit): ((Digits, DigitsFrom, NumberWidth), &str),
) -> SeriesLane {
    let input = SeriesLaneInput {
        budget: Default::default(),
        digits,
        digits_from: from,
        width,
        readout,
        end: end.map(Tick),
        axis: a,
        clock: run.0.clock(),
        map: None,
        orientation: Orientation::Horizontal,
        across_px: LANE_PX,
        channels: Channels::Overlay,
        unit: unit.into(),
        names: &[],
        value: &Default::default(),
        cursor: Some(Tick(t)),
        hover: None,
        wrap: None,
    };
    series::layout(run.0.chain(), &run.1, &input).expect("a lane")
}

/// The value at the cursor: the sample on its tick exactly, in the lane's prefix and its readout's digits (TL-45);
/// between two samples both, marked as between; in a restart's gap a dash in its place; off the axis none.
#[test]
fn the_value_at_the_cursor_is_a_sample_or_between_two() {
    let p = phase();
    let a = axis(p.0.clock(), 14.4512, 0.003, PANEL_PX);
    let zoomed = layout_lane(p, &a, Orientation::Horizontal, Channels::Overlay, "A");
    let digits = LaneDigits::of_range(zoomed.axis.expect("an axis").range, Digits::DEFAULT.readout(), "A");
    let text = |q: &TracePoint| digits.value_text(q.value, "A");
    let on = |k: usize| zoomed.traces.iter().map(|t| *zoomed.points_of(t).get(k).expect("a point")).collect::<Vec<_>>();
    let (q, next) = (on(10), on(11));
    let first = *q.first().expect("channel 0");
    let r = lane_at(p, &a, first.tick);
    let c = r.cursor.clone().expect("on the axis");
    assert_eq!(c.at, CursorSample::Exact(first.index));
    let texts = strings(&r, c.texts);
    assert_eq!(texts, q.iter().map(text).collect::<Vec<_>>());
    assert!((c.along - first.along).abs() < 1e-9);
    assert_eq!(
        texts,
        ["\u{2007}\u{2212}1.85 A", "\u{2007}\u{2007}4.40 A", "\u{2007}\u{2212}2.67 A"],
        "−1.851 A, 4.396 A and −2.665 A to the readout's digits"
    );
    let r = lane_at(p, &a, first.tick + 1);
    let c = r.cursor.clone().expect("on the axis");
    assert_eq!(c.at, CursorSample::Between(first.index, first.index + 1));
    let between: Vec<String> = q.iter().zip(&next).map(|(x, y)| format!("{} \u{2026} {}", text(x), text(y))).collect();
    assert_eq!(strings(&r, c.texts), between);
    let wide = axis(p.0.clock(), 0.0, 20.0, PANEL_PX);
    let gap = lane_at(p, &wide, 11_000_000_000);
    let c = gap.cursor.clone().expect("on the axis");
    let wide_digits = LaneDigits::of_range(gap.axis.expect("an axis").range, Digits::DEFAULT.readout(), "A");
    let dash = wide_digits.value_text(f64::NAN, "A");
    assert_eq!(dash.trim_start_matches(['\u{2007}', '\u{2008}']), "\u{2013} A");
    assert_eq!((c.at, strings(&gap, c.texts)), (CursorSample::NoData, vec![dash; 3]));
    assert_eq!(lane_at(p, &a, 1_000_000_000).cursor, None, "off the axis");
}

/// Between two samples the cursor writes one value under the held readout, the default: the last sample, its dot
/// ringed, no age within the track's period; the line between them interpolated; or both, as neighbours. On a sample's tick each
/// writes that sample, held with no age (TRK-2).
#[test]
fn the_cursor_between_samples_reads_as_the_lane_says() {
    let p = phase();
    let a = axis(p.0.clock(), 14.4512, 0.003, PANEL_PX);
    let zoomed = layout_lane(p, &a, Orientation::Horizontal, Channels::Overlay, "A");
    let digits = LaneDigits::of_range(zoomed.axis.expect("an axis").range, Digits::DEFAULT.readout(), "A");
    let on = |k: usize| zoomed.traces.iter().map(|t| *zoomed.points_of(t).get(k).expect("a point")).collect::<Vec<_>>();
    let (q, next) = (on(10), on(11));
    let (first, second) = (*q.first().expect("channel 0"), *next.first().expect("channel 0"));
    let mid = first.tick + (second.tick - first.tick) / 2;
    let read = |t: i64, readout| {
        let r = lane_reading(p, &a, (t, readout), ((Digits::DEFAULT, DigitsFrom::Span), "A"));
        let c = r.cursor.clone().expect("on the axis");
        let age = c.held.and_then(|h| h.age).map(|t| r.text(t).to_owned());
        (strings(&r, c.texts), c.held.map(|h| (h.index, h.tick, h.along)), age)
    };
    let (held, h, age) = read(mid, CursorReadout::Held);
    assert_eq!(held, q.iter().map(|x| digits.value_text(x.value, "A")).collect::<Vec<_>>(), "the last sample");
    assert_eq!(h, Some((first.index, Tick(first.tick), first.along)), "its dot ringed");
    assert_eq!(age, None, "within the track's period: no age");
    assert_eq!(read(mid, CursorReadout::default()).0, held, "held by default");
    let (lerp, h, _) = read(mid, CursorReadout::Interpolated);
    #[expect(clippy::cast_precision_loss, reason = "ticks between two samples")]
    let part = (mid - first.tick) as f64 / (second.tick - first.tick) as f64;
    let want: Vec<String> = q
        .iter()
        .zip(&next)
        .map(|(x, y)| digits.value_text(x.value + (y.value - x.value) * part, "A"))
        .collect();
    assert_eq!((lerp, h), (want, None), "on the line between, no sample held");
    let (both, _, _) = read(mid, CursorReadout::Neighbours);
    let want: Vec<String> = q
        .iter()
        .zip(&next)
        .map(|(x, y)| format!("{} \u{2026} {}", digits.value_text(x.value, "A"), digits.value_text(y.value, "A")))
        .collect();
    assert_eq!(both, want, "today's both samples");
    let (exact, h, age) = read(first.tick, CursorReadout::Held);
    assert_eq!((exact, h.map(|h| h.0), age), (held, Some(first.index), None), "on its tick: no age");
}

/// A lane writes the value at the cursor as wide as its range's bound with a place for the sign, in figure spaces or
/// zeros; its value ticks as they are (TL-157).
#[test]
fn a_lane_writes_its_values_at_one_width() {
    const F: char = FIGURE_SPACE;
    let p = phase();
    let a = axis(p.0.clock(), 14.4512, 0.003, PANEL_PX);
    let zoomed = layout_lane(p, &a, Orientation::Horizontal, Channels::Overlay, "A");
    let first = *zoomed.traces.first().and_then(|t| zoomed.points_of(t).get(10)).expect("a point");
    let read = |width| {
        let r = lane_wide(p, &a, (first.tick, CursorReadout::Held, None), ((Digits::DEFAULT, DigitsFrom::Span, width), "A"));
        let c = r.cursor.clone().expect("on the axis");
        let ticks: Vec<String> = r.ticks.iter().map(|k| r.text(k.text).to_owned()).collect();
        (strings(&r, c.texts), ticks)
    };
    let ticks = strs(&["12 A", "0", "\u{2212}12"]);
    let spaces = vec![format!("{F}\u{2212}1.85 A"), format!("{F}{F}4.40 A"), format!("{F}\u{2212}2.67 A")];
    assert_eq!(read(NumberWidth::Natural), (spaces.clone(), ticks.clone()), "±12 A: two digits");
    assert_eq!(read(NumberWidth::Fixed { padding: Padding::FigureSpace }), (spaces, ticks.clone()));
    let zeros = vec!["\u{2212}01.85 A".to_owned(), format!("{F}04.40 A"), "\u{2212}02.67 A".to_owned()];
    assert_eq!(read(NumberWidth::Fixed { padding: Padding::Zeros }), (zeros, ticks));
}

fn strs(s: &[&str]) -> Vec<String> {
    s.iter().map(|&s| s.to_owned()).collect()
}

/// Past a track's last sample the cursor holds it, whatever the readout, up to the run's end or live edge, inclusive;
/// with neither known, for one period. Past that, before the first sample and in a restart's gap there is no data
/// (TRK-2).
#[test]
fn the_cursor_past_the_last_sample_holds_it_up_to_the_run_s_end() {
    let p = phase();
    let last = p.1.stretches().last().expect("a stretch");
    let (tick, index) = (last.last_tick().expect("a sample"), last.samples().end - 1);
    #[expect(clippy::cast_precision_loss, reason = "a window around the last sample")]
    let near = axis(p.0.clock(), tick as f64 * 1e-9 - 1.0, 3.0, PANEL_PX);
    let wide = axis(p.0.clock(), 0.0, 20.0, PANEL_PX);
    let end = tick + 500_000_000;
    let read = |t: i64, readout, end| {
        let a = if t < tick - 500_000_000 { &wide } else { &near };
        let r = lane_ending(p, a, (t, readout, end), ((Digits::DEFAULT, DigitsFrom::Span), "A"));
        let c = r.cursor.clone().expect("on the axis");
        let age = c.held.and_then(|h| h.age).map(|t| r.text(t).to_owned());
        (c.at, strings(&r, c.texts), c.held.map(|h| h.index), age)
    };
    let (at, on_it, ..) = read(tick, CursorReadout::Held, Some(end));
    assert_eq!(at, CursorSample::Exact(index), "on the last sample");
    for readout in [CursorReadout::Held, CursorReadout::Interpolated, CursorReadout::Neighbours] {
        let (at, texts, held, age) = read(tick + 250_000_000, readout, Some(end));
        assert_eq!((at, &texts, held), (CursorSample::Past(index), &on_it, Some(index)), "{readout:?}: held");
        assert_eq!(age.as_deref().map(said).as_deref(), Some("250.0 ms ago"), "{readout:?}");
    }
    assert_eq!(read(end, CursorReadout::Held, Some(end)).0, CursorSample::Past(index), "up to the run's end");
    let none = vec![format!("{0}{0}{0}\u{2008}{0}\u{2013} A", "\u{2007}"); 3];
    let past = read(end + 1, CursorReadout::Held, Some(end));
    assert_eq!((past.0, past.1), (CursorSample::NoData, none.clone()), "past the run's end");
    let period = last.tick(index + 1).expect("one period past") - tick;
    let unknown = read(tick + period - 1, CursorReadout::Held, None);
    assert_eq!((unknown.0, unknown.1), (CursorSample::Past(index), on_it), "no end known: held for one period");
    let unknown = read(tick + period, CursorReadout::Held, None);
    assert_eq!((unknown.0, unknown.1), (CursorSample::NoData, none.clone()), "then no data");
    let gap = read(11_000_000_000, CursorReadout::Held, Some(end));
    assert_eq!((gap.0, gap.1), (CursorSample::NoData, none), "a restart's gap");
}

/// `text` without the spaces that keep its width.
fn said(text: &str) -> String {
    text.replace(['\u{2007}', '\u{2009}'], "")
}

/// The value at the cursor gives its sample's age only once the next sample is due: a live edge less than a period
/// past the last sample writes none, a late sample its age (TRK-2).
#[test]
fn the_age_shows_only_once_the_next_sample_is_due() {
    let p = phase();
    let last = p.1.stretches().last().expect("a stretch");
    let (tick, index) = (last.last_tick().expect("a sample"), last.samples().end - 1);
    let period = last.tick(index + 1).expect("one period past") - tick;
    #[expect(clippy::cast_precision_loss, reason = "a window around the last sample")]
    let near = axis(p.0.clock(), tick as f64 * 1e-9 - 0.002, 0.003, PANEL_PX);
    let age = |edge: i64| {
        let r = lane_covered(p, &near, (edge, Some(edge)));
        let c = r.cursor.clone().expect("on the axis");
        assert_eq!(c.at, CursorSample::Past(index), "the last sample held");
        c.held.and_then(|h| h.age).map(|t| r.text(t).to_owned())
    };
    for k in [1, period / 2, period - 1] {
        assert_eq!(age(tick + k), None, "{k} ticks past a sample of period {period}");
    }
    assert_eq!(
        age(tick + period).as_deref().map(said).as_deref(),
        Some("20.8 \u{b5}s ago"),
        "the next sample due: late"
    );
    assert_eq!(age(tick + 10 * period).as_deref().map(said).as_deref(), Some("208.3 \u{b5}s ago"), "ten periods");
}

/// On a sample's tick the cursor takes that sample, its value and its ring: a sample holds from its own tick on. One
/// tick before, it still holds the sample before (TRK-2).
#[test]
fn the_cursor_on_a_sample_s_tick_takes_that_sample() {
    let p = phase();
    let a = axis(p.0.clock(), 14.4512, 0.003, PANEL_PX);
    let zoomed = layout_lane(p, &a, Orientation::Horizontal, Channels::Overlay, "A");
    let points = zoomed.traces.first().map(|t| zoomed.points_of(t)).expect("a trace");
    let (before, on) = (points.get(9).expect("a point"), points.get(10).expect("a point"));
    let read = |t: i64| {
        let r = lane_reading(p, &a, (t, CursorReadout::Held), ((Digits::DEFAULT, DigitsFrom::Span), "A"));
        let c = r.cursor.clone().expect("on the axis");
        (c.at, c.held.map(|h| h.index))
    };
    assert_eq!(read(on.tick), (CursorSample::Exact(on.index), Some(on.index)), "on its tick");
    assert_eq!(
        read(on.tick - 1),
        (CursorSample::Between(before.index, on.index), Some(before.index)),
        "one tick before: the sample before"
    );
}

/// A lane's digits (TL-45) change what its cursor writes: one digit makes nearby samples alike, five tell them apart
/// to a milliampere and beyond; the ticks stay the round bounds.
#[test]
fn a_lanes_digits_set_what_its_cursor_writes() {
    let p = phase();
    let a = axis(p.0.clock(), 14.4512, 0.003, PANEL_PX);
    let zoomed = layout_lane(p, &a, Orientation::Horizontal, Channels::Overlay, "A");
    let tick = zoomed.traces.first().and_then(|t| zoomed.points_of(t).get(10)).expect("a point").tick;
    let at = |n: u8| {
        let r = lane_with(p, &a, (tick, Digits::new(n).expect("in range"), "A"));
        let c = r.cursor.clone().expect("on the axis");
        let texts = strings(&r, c.texts);
        let ticks: Vec<Vec<String>> = tick_texts(&r).into_iter().map(|l| l.into_iter().map(str::to_owned).collect()).collect();
        (texts, ticks)
    };
    let (one, ticks_one) = at(1);
    let (five, ticks_five) = at(5);
    assert_eq!(
        one,
        ["\u{2007}\u{2212}2 A", "\u{2007}\u{2007}4 A", "\u{2007}\u{2212}3 A"],
        "two digits at ±12 A: whole amperes"
    );
    assert_eq!(
        five,
        ["\u{2007}\u{2212}1.8510 A", "\u{2007}\u{2007}4.3960 A", "\u{2007}\u{2212}2.6650 A"],
        "six digits: 0.1 mA"
    );
    assert_eq!(ticks_one, ticks_five, "the ticks are the round bounds whatever the digits");
}

/// A host's channel names (TL-128) name the lanes and start each channel's value at the cursor; a channel past the
/// names keeps its index.
#[test]
fn channel_names_name_lanes_and_cursor_values() {
    let p = phase();
    let a = axis(p.0.clock(), 14.4512, 0.003, PANEL_PX);
    let names = ["a".to_owned(), "b".to_owned()];
    let value = ValueAxisState::default();
    let input = |channels, cursor| SeriesLaneInput {
        budget: Default::default(),
        digits: eventfull_view::series::Digits::DEFAULT,
        digits_from: eventfull_view::series::DigitsFrom::Span,
        width: eventfull_view::series::NumberWidth::Natural,
        readout: eventfull_view::series::CursorReadout::Held,
        end: None,
        axis: &a,
        clock: p.0.clock(),
        map: None,
        orientation: Orientation::Horizontal,
        across_px: LANE_PX,
        channels,
        unit: "A".into(),
        names: &names,
        value: &value,
        cursor,
        hover: None,
        wrap: None,
    };
    let lanes = series::layout(p.0.chain(), &p.1, &input(Channels::Lanes, None)).expect("a lane");
    let got: Vec<_> = lanes.lanes.iter().map(|l| lanes.name(l)).collect();
    assert_eq!(got, [Some("a"), Some("b"), Some("[2]")]);
    let plain = lane_at(p, &a, 14_452_000_000);
    let named = series::layout(p.0.chain(), &p.1, &input(Channels::Overlay, Some(Tick(14_452_000_000)))).expect("a lane");
    let (Some(c), Some(n)) = (plain.cursor.clone(), named.cursor.clone()) else {
        panic!("the cursor is on the axis")
    };
    let want: Vec<String> = strings(&plain, c.texts)
        .into_iter()
        .enumerate()
        .map(|(i, t)| names.get(i).map_or(t.clone(), |n| format!("{n} {t}")))
        .collect();
    assert_eq!(strings(&named, n.texts), want);
}

/// The value at the pointer's tick (TL-131) is the cursor's at the same tick, beside a cursor elsewhere; off the axis
/// none.
#[test]
fn the_value_at_the_pointer_is_the_cursor_s_there() {
    let p = phase();
    let a = axis(p.0.clock(), 14.4512, 0.003, PANEL_PX);
    let value = ValueAxisState::default();
    let input = |cursor, hover| SeriesLaneInput {
        budget: Default::default(),
        digits: eventfull_view::series::Digits::DEFAULT,
        digits_from: eventfull_view::series::DigitsFrom::Span,
        width: eventfull_view::series::NumberWidth::Natural,
        end: None,
        // as `lane_at` writes it
        readout: CursorReadout::Neighbours,
        axis: &a,
        clock: p.0.clock(),
        map: None,
        orientation: Orientation::Horizontal,
        across_px: LANE_PX,
        channels: Channels::Overlay,
        unit: "A".into(),
        names: &[],
        value: &value,
        cursor,
        hover,
        wrap: None,
    };
    let (at, elsewhere) = (Tick(14_452_000_001), Tick(14_452_500_000));
    let alone = lane_at(p, &a, at.0);
    let both = series::layout(p.0.chain(), &p.1, &input(Some(elsewhere), Some(at))).expect("a lane");
    let (Some(c), Some(h)) = (alone.cursor.clone(), both.hover.clone()) else {
        panic!("both ticks lie on the axis")
    };
    assert_eq!((h.tick, h.at, h.along), (at, c.at, c.along));
    assert_eq!(strings(&both, h.texts), strings(&alone, c.texts));
    let cursor = both.cursor.clone().expect("the cursor on the axis");
    assert_eq!(cursor.tick, elsewhere, "the cursor keeps its own value");
    let off = series::layout(p.0.chain(), &p.1, &input(None, Some(Tick(1_000_000_000)))).expect("a lane");
    assert_eq!(off.hover, None, "off the axis");
}

/// Over random windows and cursors on four clocks: a cursor on the axis always gets a value per channel, between two
/// consecutive samples or on one, and the same value wherever the window sits.
#[test]
fn the_cursor_value_holds_over_random_windows() {
    let mut rng = eventfull_datagen::Rng::new(77);
    for (k, p) in clock_runs().iter().enumerate() {
        for _ in 0..60 {
            let span = 120.0 * 10f64.powf(-4.0 * rng.unit());
            let start = rng.unit() * 130.0 - span / 2.0;
            let (n, d) = p.0.clock().ticks_per_second().expect("a clock of time").parts();
            let ticks = |s: f64| (s * n as f64 / d as f64).round() as i64;
            let t = ticks(start + span * rng.unit());
            let a = axis(p.0.clock(), start, span, 800.0);
            let r = lane_at(p, &a, t);
            let Some(c) = r.cursor.clone() else { continue };
            let at = format!("clock {k}: {start} s + {span} s, cursor {t}");
            assert_eq!(c.texts.len(), 2, "{at}");
            if let CursorSample::Between(x, y) = c.at {
                assert_eq!(y, x + 1, "{at}");
            }
            let moved = axis(p.0.clock(), start - span / 3.0, span, 800.0);
            let r_moved = lane_at(p, &moved, t);
            if let Some(m) = &r_moved.cursor {
                let texts = (strings(&r_moved, m.texts), strings(&r, c.texts));
                assert_eq!((m.at, texts.0), (c.at, texts.1), "{at}: a pan changes no value");
            }
        }
    }
}

fn autorange() -> &'static (SeriesRun, SeriesTrack) {
    static RUN: OnceLock<(SeriesRun, SeriesTrack)> = OnceLock::new();
    RUN.get_or_init(|| {
        let run = eventfull_samples::series::autorange_run(4).expect("the autoranging meter's run");
        let track = SeriesTrack::open(run.chain(), run.track()).expect("a series track");
        (run, track)
    })
}

/// The autoranging meter's lane over `window_s` with its value axis `value`.
fn autorange_lane(value: &ValueAxisState, window_s: (f64, f64)) -> SeriesLane {
    let (run, track) = autorange();
    meter_lane((run, track), value, window_s)
}

/// The lane of `track` over `run` over `window_s` with its value axis `value`.
fn meter_lane(p: (&SeriesRun, &SeriesTrack), value: &ValueAxisState, (start_s, span_s): (f64, f64)) -> SeriesLane {
    let a = axis(p.0.clock(), start_s, span_s, PANEL_PX);
    let input = SeriesLaneInput {
        budget: Default::default(),
        digits: eventfull_view::series::Digits::DEFAULT,
        digits_from: eventfull_view::series::DigitsFrom::Span,
        width: eventfull_view::series::NumberWidth::Natural,
        readout: eventfull_view::series::CursorReadout::Held,
        end: None,
        axis: &a,
        clock: p.0.clock(),
        map: None,
        orientation: Orientation::Horizontal,
        across_px: LANE_PX,
        channels: Channels::Overlay,
        unit: "A".into(),
        names: &[],
        value,
        cursor: None,
        hover: None,
        wrap: None,
    };
    series::layout(p.0.chain(), p.1, &input).expect("a lane")
}

/// How far across the envelopes' columns between `lo` and `hi` along spread, in points.
fn thickest(r: &SeriesLane, lo: f64, hi: f64) -> f64 {
    let at: Vec<f64> = r
        .envelopes
        .iter()
        .flat_map(|e| r.columns_of(e).iter().map(move |c| (e.map, c)))
        .filter(|(_, c)| c.along >= lo && c.along < hi)
        .flat_map(|(m, c)| [m.across(c.min), m.across(c.max)])
        .collect();
    at.iter().copied().fold(f64::NEG_INFINITY, f64::max) - at.iter().copied().fold(f64::INFINITY, f64::min)
}

/// TL-45: a range switch of an autoranging meter keeps one axis. Linear, the microampere stretch is the flat line near
/// zero it is; log, its swing shows a decade down; both mark the switches with what a count is worth.
#[test]
fn an_autoranging_meter_keeps_one_axis_linear_or_log() {
    let asleep = |r: &SeriesLane| thickest(r, PANEL_PX * 0.45, PANEL_PX * 0.65);
    let linear = autorange_lane(&ValueAxisState::default(), (0.0, 20.0));
    assert_eq!(linear.axis.map(|a| a.text("A")).as_deref(), Some("0 to 20 mA"));
    assert_eq!(tick_texts(&linear), [["20 mA", "0"]]);
    assert!(asleep(&linear) < 1.0, "linear, asleep is flat: {}", asleep(&linear));
    let log = autorange_lane(&ValueAxisState { scale: ValueScale::Log, ..ValueAxisState::default() }, (0.0, 20.0));
    let axis = log.axis.expect("an axis");
    assert_eq!((axis.text("A"), axis.log_floor), ("log 10 \u{b5}A to 100 mA".into(), Some(-5)));
    assert_eq!(tick_texts(&log), [["10 \u{b5}A", "", "1 mA", "", "100 mA"]], "every second decade labelled");
    assert!(asleep(&log) > 3.0, "log, asleep swings: {}", asleep(&log));
    for r in [&linear, &log] {
        let texts: Vec<_> = r.rescales.iter().map(|m| r.list(m.texts).next().unwrap_or_default().to_owned()).collect();
        assert_eq!(
            texts,
            [
                "rescaled: 1 \u{b5}A \u{2192} 10 nA a count",
                "rescaled: 10 nA \u{2192} 1 \u{b5}A a count"
            ]
        );
        let at: Vec<f64> = r.rescales.iter().map(|m| m.along / PANEL_PX * 20.0).collect();
        assert!(matches!(at.as_slice(), &[a, b] if (a - 8.0).abs() < 1e-3 && (b - 14.0).abs() < 1e-3), "{at:?}");
        assert!(r.marks.is_empty(), "every sample on the axis: {:?}", r.marks);
    }
}

/// TL-45: autoscale fits the axis to the window's data, linear and log alike, and the toggle keeps the fit; the whole
/// track comes back on request. A window without data leaves the axis on the whole track.
#[test]
fn autoscale_fits_the_window_on_both_scales() {
    let mut value = ValueAxisState::default();
    let asleep = autorange_lane(&value, (9.0, 4.0));
    value.autoscale(&asleep);
    let fitted = autorange_lane(&value, (9.0, 4.0));
    assert_eq!(fitted.axis.map(|a| a.text("A")).as_deref(), Some("0 to 50 \u{b5}A"));
    assert!(thickest(&fitted, 0.0, PANEL_PX) > LANE_PX / 3.0, "the asleep swing fills the lane");
    value.toggle();
    let log = autorange_lane(&value, (9.0, 4.0));
    assert_eq!(log.axis.map(|a| a.text("A")).as_deref(), Some("log 10 \u{b5}A to 100 \u{b5}A"));
    assert_eq!(value.text(), "log \u{b7} fitted");
    let elsewhere = autorange_lane(&value, (0.0, 20.0));
    assert!(
        elsewhere.widenings.is_empty() && !elsewhere.marks.is_empty(),
        "a fitted axis marks what lies past it"
    );
    value.whole_track();
    assert_eq!(
        autorange_lane(&value, (0.0, 20.0)).axis.map(|a| a.text("A")).as_deref(),
        Some("log 10 \u{b5}A to 100 mA")
    );
    let empty = autorange_lane(&value, (30.0, 1.0));
    value.autoscale(&empty);
    assert_eq!(value.fitted, None, "nothing in the window to fit");
}

/// A log axis keeps zero and negative values on it, on the side of their sign, linear within its floor, each decade
/// past it the same room; its floor lies at most [LOG_DECADES_MAX] decades under the top.
#[test]
#[expect(clippy::indexing_slicing, reason = "the test indexes the values it listed")]
fn a_log_axis_is_symmetric_about_zero() {
    let mut e = Extents::default();
    e.add(Magnitude::ratio(1, 1000), -0.002, 3.0);
    let axis = e.axis(ValueScale::Log);
    assert_eq!((axis.text("V"), axis.log_floor), ("log \u{2212}10 mV to 10 V".into(), Some(-4)));
    let map = ValueMap::new(axis, (0.0, 100.0), 0.0, Orientation::Vertical);
    let xs = [-0.01, -0.002, -1e-4, -1e-5, 0.0, 1e-5, 1e-4, 1e-3, 0.01, 0.1, 1.0, 10.0];
    let at: Vec<f64> = xs.iter().map(|&v| map.across(v)).collect();
    assert!(at.windows(2).all(|w| matches!(w, [a, b] if a < b)), "monotone: {at:?}");
    assert!((at[0] - 0.0).abs() < 1e-9 && (at[11] - 100.0).abs() < 1e-9, "{at:?}");
    let decade = at[8] - at[7];
    assert!(
        ((at[9] - at[8]) - decade).abs() < 1e-9 && ((at[10] - at[9]) - decade).abs() < 1e-9,
        "equal decades: {at:?}"
    );
    assert!(((at[6] - at[4]) - decade).abs() < 1e-9, "zero to the floor is a decade's room, linear");
    let mut wide = Extents::default();
    wide.add(Magnitude::ONE, 0.0, 1e6);
    assert_eq!(wide.axis(ValueScale::Log).log_floor, Some(6 - LOG_DECADES_MAX));
    assert_eq!(wide.axis(ValueScale::Log).text(""), "log 0 to 1e6");
    assert_eq!(decade_text(-6, "A"), "1 \u{b5}A");
    assert_eq!(decade_text(-1, "A"), "100 mA");
    assert_eq!(decade_text(4, "Hz"), "10 kHz");
    assert_eq!(decade_text(-2, ""), "0.01");
}

/// A sound card being recorded, 96 kHz stereo, drawn whole on a 712-point lane each frame: the wave reaches the
/// newest frame every frame, though the newest second has no stored summary yet and the raw bound reads only half a
/// second of it (TL-290).
#[test]
fn a_recording_lane_reaches_its_newest_frame() {
    use eventfull_samples::live_sound::SOUND_RATE_HZ;
    const LEN: f64 = 712.0;
    /// Frames a frame of the window adds: 60 frames a second.
    const STEP: u64 = SOUND_RATE_HZ as u64 / 60;
    let sample = eventfull_samples::store::SampleStore::new(3).expect("a store");
    let mut live = sample.live_sound("card.in").expect("a live run");
    live.push(STEP).expect("a push");
    let mut held = sample.store.read_run(live.run()).expect("the run");
    let mut track = SeriesTrack::open(held.chain_of(live.track), live.track).expect("a track");
    let c = ns_clock().expect("the clock");
    // 1.5 s: a chunk sealed at 1.37 s, its summaries still in the writer's tree
    while live.frames() < SOUND_RATE_HZ as u64 * 3 / 2 {
        live.push(STEP).expect("a push");
        assert!(sample.store.refresh_held(&mut held).failed.is_none(), "refreshed");
        let chain = held.chain_of(live.track);
        track.refresh(chain).expect("a refresh");
        let seconds = live.frames() as f64 / f64::from(SOUND_RATE_HZ);
        let input = SeriesLaneInput {
            budget: Default::default(),
            digits: Digits::DEFAULT,
            digits_from: DigitsFrom::Span,
            width: NumberWidth::Natural,
            readout: CursorReadout::Held,
            end: None,
            axis: &axis(&c, 0.0, seconds, LEN),
            clock: &c,
            map: None,
            orientation: Orientation::Horizontal,
            across_px: LANE_PX,
            channels: Channels::Overlay,
            unit: "".into(),
            names: &[],
            value: &Default::default(),
            cursor: None,
            hover: None,
            wrap: None,
        };
        let r = series::layout(chain, &track, &input).expect("a lane");
        let newest = r.columns.iter().map(|col| col.last).max().unwrap_or(0);
        assert_eq!(r.truncated_at, None, "{seconds:.3} s: level {:?}", r.level);
        assert_eq!(newest + 1, live.frames(), "{seconds:.3} s: drawn to the newest frame");
        assert!(r.samples_read as f64 <= raw_max(&track) * LEN, "{seconds:.3} s: {} frames read", r.samples_read);
    }
    drop(held);
    live.close().expect("a close");
}

/// The bounds of `r`'s value axis.
fn bounds(r: &SeriesLane) -> (f64, f64) {
    let a = r.axis.expect("an axis");
    (a.range.lo.value(), a.range.hi.value())
}

/// TL-308: a range that follows the window is the window's, to its min and max or to round values, and the samples are
/// drawn on it; off, it is the whole track's in any window.
#[test]
fn a_range_follows_the_window_to_its_min_and_max_or_round_values() {
    let of = |auto| ValueAxisState { auto, ..ValueAxisState::default() };
    let (asleep, whole) = ((9.0, 4.0), (0.0, 20.0));
    let off = autorange_lane(&of(AutoRange::Off), asleep);
    assert_eq!(off.axis, autorange_lane(&of(AutoRange::Off), whole).axis, "off: the whole track's");
    for window in [asleep, whole] {
        let tight = autorange_lane(&of(AutoRange::MinMax), window);
        let (min, max) = tight.seen.whole().expect("samples shown");
        let ((lo, hi), slack) = (bounds(&tight), (max - min) / 100.0);
        assert!(
            lo <= min && min - lo <= slack && hi >= max && hi - max <= slack,
            "{lo} to {hi} around {min} to {max}"
        );
        assert!(tight.marks.is_empty(), "every sample on the axis: {:?}", tight.marks);
        let round = autorange_lane(&of(AutoRange::Round), window);
        assert_eq!(round.axis, Some(round.seen.axis(ValueScale::Linear)), "the round range around what is shown");
        let mut fitted = ValueAxisState::default();
        fitted.autoscale(&round);
        assert_eq!(round.axis, autorange_lane(&fitted, window).axis, "as autoscale fits the same window");
    }
    let tight = autorange_lane(&of(AutoRange::MinMax), asleep);
    let (flat, drawn) = (thickest(&off, 0.0, PANEL_PX), thickest(&tight, 0.0, PANEL_PX));
    assert!(
        flat < 1.0 && drawn > 50.0,
        "flat on the track's range, {flat} px, the lane's height on its own, {drawn} px"
    );
}

/// TL-308: symmetric, zero is in the middle of every range the view picks; bounds a person gave stay as given.
#[test]
fn a_symmetric_range_has_zero_in_its_middle() {
    for auto in [AutoRange::Off, AutoRange::MinMax, AutoRange::Round] {
        let apart = autorange_lane(&ValueAxisState { auto, ..ValueAxisState::default() }, (9.0, 4.0));
        let r = autorange_lane(&ValueAxisState { auto, symmetric: true, ..ValueAxisState::default() }, (9.0, 4.0));
        let ((lo, hi), (lo0, hi0)) = (bounds(&r), bounds(&apart));
        assert_eq!((-lo, hi), (hi, lo0.abs().max(hi0.abs())), "{auto:?}: both sides at the larger");
    }
    let (run, _) = autorange();
    let given = ValueBounds::new(-0.5, 2.0).expect("bounds in order");
    let track = SeriesTrack::open_with(run.chain(), run.track(), RangeRule::Bounds(given)).expect("a series track");
    let symmetric = ValueAxisState { symmetric: true, ..ValueAxisState::default() };
    assert_eq!(
        meter_lane((run, &track), &symmetric, (9.0, 4.0)).axis,
        Some(given.axis(ValueScale::Linear)),
        "bounds given"
    );
}

/// TL-308: between two samples the line crosses the whole window: the range is of what it shows there, no sample needed.
#[test]
fn a_window_between_two_samples_ranges_by_the_line() {
    let value = ValueAxisState { auto: AutoRange::MinMax, ..ValueAxisState::default() };
    let period_s = 1.0 / f64::from(AUTORANGE_RATE_HZ);
    let r = autorange_lane(&value, (2.0 + period_s * 0.25, period_s * 0.5));
    assert_eq!(r.seen.whole(), None, "no sample in the window");
    let ends: Vec<f64> = r.traces.iter().flat_map(|t| r.points_of(t)).map(|p| p.value).collect();
    let (min, max) = ends.iter().fold((f64::MAX, f64::MIN), |(lo, hi), v| (lo.min(*v), hi.max(*v)));
    let (lo, hi) = bounds(&r);
    assert!(min < lo && hi < max, "{lo} to {hi} within the samples on either side, {min} to {max}");
}

/// TL-308: the tight range's bounds are short numbers just outside the data, on either side of zero and far from it.
#[test]
fn tight_ranges_have_short_bounds_around_the_data() {
    for (min, max, want) in [
        (0.131_37, 0.263_61, (0.131, 0.264)),
        (-1.234_5, 7.0, (-1.24, 7.0)),
        (-0.026, -0.011, (-0.026, -0.011)),
        (1000.0, 1000.5, (1000.0, 1000.5)),
        (0.0, 3.0e-12, (0.0, 3.0e-12)),
    ] {
        let r = ValueRange::tight(min, max);
        let near = |a: f64, b: f64| (a - b).abs() <= (max - min) * 1.1e-2;
        assert!(near(r.lo.value(), want.0) && near(r.hi.value(), want.1), "{min} to {max}: {r:?}");
        assert!(
            r.lo.value() <= min + 1e-9 * (max - min) && r.hi.value() >= max - 1e-9 * (max - min),
            "{r:?} holds it"
        );
    }
    assert_eq!(ValueRange::tight(5.0, 5.0), ValueRange::around(5.0, 5.0), "one value");
    assert_eq!(ValueRange::tight(f64::NAN, 1.0), ValueRange::UNIT, "no data");
    let far = ValueRange::tight(1e18, 1e18 + 1024.0);
    assert!(far.lo.value() <= 1e18 && far.hi.value() > far.lo.value(), "past what steps count: {far:?}");
}
