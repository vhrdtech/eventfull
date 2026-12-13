//! A series of angles that wraps (TL-20): a robot's heading from −π to π. No line or band crosses the lane at a wrap,
//! and a column is the arc its samples sweep, whether summaries or samples answered.

use std::f64::consts::{PI, TAU};
use std::sync::OnceLock;

use eventfull_datagen::series::{HEADING_PARTS, HEADING_RATE_HZ, HEADING_WOBBLE_RAD, heading};
use eventfull_samples::series::{SeriesRun, heading_run};
use eventfull_time::FloatSecs;
use eventfull_view::series::{self, Channels, Column, SeriesLane, SeriesLaneInput, SeriesTrack, Wrap};
use eventfull_view::{Orientation, TimeAxis};

use crate::events::axis;

fn yaw() -> &'static (SeriesRun, SeriesTrack) {
    static RUN: OnceLock<(SeriesRun, SeriesTrack)> = OnceLock::new();
    RUN.get_or_init(|| {
        let run = heading_run().expect("the heading's run");
        let track = SeriesTrack::open(run.chain(), run.track()).expect("a series track");
        (run, track)
    })
}

fn values() -> &'static [f32] {
    static V: OnceLock<Vec<f32>> = OnceLock::new();
    V.get_or_init(heading)
}

/// The heading's lane over `start_s` for `span_s` seconds, `len_px` long, wrapping as `wrap` says.
fn lane(start_s: f64, span_s: f64, len_px: f64, wrap: Option<Wrap>) -> (SeriesLane, TimeAxis) {
    let (run, track) = yaw();
    let a = axis(run.clock(), start_s, span_s, len_px);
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
        orientation: Orientation::Horizontal,
        across_px: 72.0,
        channels: Channels::Auto,
        unit: "rad".into(),
        names: &[],
        value: &Default::default(),
        cursor: None,
        hover: None,
        wrap,
    };
    (series::layout(run.chain(), track, &input).expect("a lane"), a)
}

/// The width of the arc samples `first` to `last` of the heading sweep, unwrapped one by one: a whole turn at most.
fn swept(first: u64, last: u64) -> f64 {
    let w = Wrap::PlusMinusPi;
    let v = |i: u64| w.wrap(f64::from(*values().get(usize::try_from(i).expect("an index")).expect("a sample")));
    let (mut u, mut lo, mut hi) = (v(first), v(first), v(first));
    for i in first + 1..=last {
        let d = (v(i) - v(i - 1) + PI).rem_euclid(TAU) - PI;
        u += d;
        (lo, hi) = (lo.min(u), hi.max(u));
    }
    (hi - lo).min(TAU)
}

/// Each column of `lane` once, by its samples, with the width of all its pieces together.
fn column_widths(lane: &SeriesLane) -> Vec<(u64, u64, f64)> {
    let mut out: Vec<(u64, u64, f64)> = Vec::new();
    let mut all: Vec<&Column> = lane.envelopes.iter().flat_map(|e| lane.columns_of(e)).collect();
    all.sort_by_key(|c| (c.first, c.last));
    for c in all {
        match out.last_mut() {
            Some(last) if (last.0, last.1) == (c.first, c.last) => last.2 += c.max - c.min,
            _ => out.push((c.first, c.last, c.max - c.min)),
        }
    }
    out
}

fn second_of(i: u64) -> f64 {
    i as f64 / f64::from(HEADING_RATE_HZ)
}

#[test]
fn a_column_is_the_arc_its_samples_sweep_at_any_level() {
    let [hold, spin, corners] = HEADING_PARTS.map(FloatSecs::get);
    let windows = [
        (0.0, 40.0, 1000.0),
        (0.0, 40.0, 300.0),
        (0.0, 40.0, 40.0),
        (0.0, 40.0, 13.0),
        (6.0, 4.0, 1000.0),
        (hold, spin - hold, 500.0),
        (20.0, 12.0, 700.0),
    ];
    let mut whole_turns = 0;
    for (start, span, len) in windows {
        let (r, _) = lane(start, span, len, Some(Wrap::PlusMinusPi));
        let at = format!("{start} s + {span} s over {len} pt, level {:?}", r.level);
        assert!(!r.envelopes.is_empty(), "{at}: envelopes");
        for e in &r.envelopes {
            for c in r.columns_of(e) {
                assert!(c.min >= -PI && c.max <= PI && c.min <= c.max, "{at}: {c:?} within the range");
                assert!(c.mean >= c.min && c.mean <= c.max, "{at}: {c:?} its mean inside");
            }
        }
        for (first, last, width) in column_widths(&r) {
            let want = swept(first, last);
            assert!((width - want).abs() < 1e-4, "{at}: samples {first}..={last} sweep {want}, drawn {width}");
            // a column across the whole lane only where the heading spins
            if width > TAU - 1e-4 {
                whole_turns += 1;
                let s = second_of(first);
                assert!((spin..corners).contains(&s), "{at}: a whole turn at {s} s");
            }
        }
    }
    assert!(whole_turns > 0, "the spin draws whole turns zoomed out");
    for len in [300.0, 13.0] {
        let (r, _) = lane(0.0, 40.0, len, Some(Wrap::PlusMinusPi));
        assert!(r.level.is_some(), "zoomed out, summaries answer: {:?}", r.answered);
    }
}

#[test]
fn a_band_goes_on_from_the_other_edge_never_across() {
    let [hold, spin, corners] = HEADING_PARTS.map(FloatSecs::get);
    let (r, _) = lane(0.0, 40.0, 1000.0, Some(Wrap::PlusMinusPi));
    let mut at_edge = 0;
    for pair in r.envelopes.windows(2) {
        let [a, b] = pair else { continue };
        let (Some(x), Some(y)) = (r.columns_of(a).last(), r.columns_of(b).first()) else {
            continue;
        };
        // a piece up to one edge, the next on from the other, at the same column
        if x.along == y.along && (x.max == PI && y.min == -PI || x.min == -PI && y.max == PI) {
            at_edge += 1;
        }
    }
    assert!(at_edge > 3, "bands go on from the other edge: {at_edge}");
    for e in &r.envelopes {
        for pair in r.columns_of(e).windows(2) {
            let [a, b] = pair else { continue };
            let gap = a.min.max(b.min) - a.max.min(b.max);
            let s = second_of(a.first);
            if !(spin..corners).contains(&s) {
                assert!(gap < 0.2, "{a:?} {b:?}: no jump across the lane at {s} s");
            }
        }
    }
    // without the wrap, the hold at π draws the whole range in a column
    let (plain, _) = lane(hold, spin - hold, 500.0, None);
    let widest = plain.columns.iter().map(|c| c.max - c.min).fold(0.0, f64::max);
    assert!(widest > 6.0, "a wrap read as a value spans the lane: {widest}");
    let (wrapped, _) = lane(hold, spin - hold, 500.0, Some(Wrap::PlusMinusPi));
    let widest = column_widths(&wrapped).iter().map(|c| c.2).fold(0.0, f64::max);
    assert!(widest <= 2.0 * HEADING_WOBBLE_RAD + 0.01, "the wobble's arc only: {widest}");
}

#[test]
fn a_line_goes_to_the_edge_and_on_from_the_other() {
    let [hold, ..] = HEADING_PARTS.map(FloatSecs::get);
    let (r, _) = lane(hold, 0.4, 1000.0, Some(Wrap::PlusMinusPi));
    assert!(r.envelopes.is_empty() && r.traces.len() > 2, "lines through samples, split: {}", r.traces.len());
    for pair in r.traces.windows(2) {
        let [a, b] = pair else { continue };
        let (out, back) = (a.to_edge.expect("leaves at an edge"), b.from_edge.expect("comes back at the other"));
        assert_eq!(out.along, back.along);
        assert!(out.value.abs() == PI && back.value == -out.value, "{out:?} {back:?}");
    }
    for t in &r.traces {
        let values: Vec<f64> = t
            .from_edge
            .iter()
            .map(|e| e.value)
            .chain(r.points_of(t).iter().map(|p| p.value))
            .chain(t.to_edge.iter().map(|e| e.value))
            .collect();
        assert!(
            values.windows(2).all(|p| matches!(p, [a, b] if (b - a).abs() < 0.02)),
            "no line across the lane: {values:?}"
        );
    }
    assert!(r.marks.is_empty(), "a wrapped value is on the axis: {:?}", r.marks);
}

#[test]
fn the_axis_is_the_range_with_its_bounds_written_as_angles() {
    let (r, _) = lane(0.0, 40.0, 1000.0, Some(Wrap::PlusMinusPi));
    let axis = r.axis.expect("an axis");
    assert_eq!((axis.range.lo.value(), axis.range.hi.value()), (-PI, PI));
    let texts: Vec<&str> = r.lanes.iter().flat_map(|l| r.ticks_of(l)).map(|t| r.text(t.text)).collect();
    assert_eq!(texts, ["\u{3c0} rad", "0", "\u{2212}\u{3c0}"]);
    assert_eq!(r.widenings, [], "no widening on a wrap's fixed range");
}
