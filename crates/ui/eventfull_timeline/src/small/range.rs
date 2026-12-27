//! The values a small lane reaches from and to: with zero, a limit, and data without a span of its own.

use eventfull_view::Orientation;
use eventfull_view::series::{
    AutoRange, RangeRule, SeriesLane, VALUE_PAD_PX, ValueAxis, ValueAxisState, ValueBounds, ValueMap, ValueRange, Zero,
};

use super::Scale;

/// How far a fitted lane reaches past values that are all equal, as a share of the value.
const EQUAL_MARGIN: f64 = 0.1;

/// How the layout ranges a lane of `scale`: what its axis follows and the rule its samples keep.
pub(super) fn asked(scale: Scale, limit: Option<f64>) -> (ValueAxisState, RangeRule) {
    let follows = |with_zero| ValueAxisState { auto: AutoRange::MinMax, with_zero, ..ValueAxisState::default() };
    match scale {
        Scale::FromZero => (follows(true), RangeRule::default()),
        Scale::Fitted => (follows(false), RangeRule::default()),
        Scale::Fixed(b) => (ValueAxisState::default(), RangeRule::Bounds(with_limit(b, limit))),
    }
}

/// `b` widened to hold `limit`.
fn with_limit(b: ValueBounds, limit: Option<f64>) -> ValueBounds {
    limit.and_then(|l| ValueBounds::new(b.lo().min(l), b.hi().max(l))).unwrap_or(b)
}

/// The range of a lane that shows values from `lo` to `hi` and a dashed line at `limit`.
/// From zero it goes to `reach` at least.
pub(super) fn drawn((lo, hi): (f64, f64), scale: Scale, (limit, reach): (Option<f64>, Option<f64>)) -> ValueRange {
    let limit = limit.filter(|l| l.is_finite());
    let reach = reach.filter(|r| r.is_finite() && scale == Scale::FromZero);
    let (lo, hi) = limit.into_iter().chain(reach).fold((lo, hi), |(lo, hi), v| (lo.min(v), hi.max(v)));
    match scale {
        Scale::Fixed(b) => {
            let b = with_limit(b, limit);
            ValueRange::tight(b.lo(), b.hi())
        }
        _ if lo < hi => {
            let range = ValueRange::tight(lo, hi);
            if scale == Scale::FromZero { range.with_zero() } else { range }
        }
        Scale::FromZero if lo == 0.0 => ValueRange::tight(0.0, 1.0),
        Scale::FromZero => ValueRange::tight(lo.min(0.0), hi.max(0.0)),
        Scale::Fitted => {
            let margin = if lo == 0.0 { 1.0 } else { lo.abs() * EQUAL_MARGIN };
            ValueRange::tight(lo - margin, hi + margin)
        }
    }
}

/// Where the values of `lane` fall across it; none for a lane without a value axis.
pub(super) fn map(lane: &SeriesLane) -> Option<ValueMap> {
    let (axis, row) = (lane.axis?, lane.lanes.first()?);
    Some(ValueMap::new(axis, (row.across0, row.across1), VALUE_PAD_PX, Orientation::Horizontal))
}

/// Draws `lane`, laid out as one row, over `range`.
pub(super) fn rescale(lane: &mut SeriesLane, range: ValueRange) {
    let axis = ValueAxis::linear(range);
    if lane.digital || lane.lanes.len() != 1 || lane.axis == Some(axis) {
        return;
    }
    lane.axis = Some(axis);
    let Some(map) = map(lane) else { return };
    let (lo, hi) = map.bounds();
    for row in &mut lane.lanes {
        row.zero = Some(match (lo > 0.0, hi < 0.0) {
            (true, _) => Zero::Under,
            (_, true) => Zero::Over,
            _ => Zero::At(map.across(0.0)),
        });
    }
    let traces = lane.traces.iter_mut().map(|t| &mut t.map);
    for m in lane.envelopes.iter_mut().map(|e| &mut e.map).chain(traces) {
        *m = map;
    }
}

/// The lowest and highest value `lane` shows, one held into its window included; none where it shows none.
pub(super) fn extremes(lane: &SeriesLane) -> Option<(f64, f64)> {
    let held = lane.traces.iter().filter_map(|t| {
        let points = lane.points_of(t);
        let (p, q) = points.iter().zip(points.iter().skip(1)).find(|(_, q)| q.along > 0.0)?;
        // a value held has a corner at each end, the first also where it is known again after a gap; a line between two
        // samples shows no value of its own
        (p.value == q.value && p.value.is_finite()).then_some((p.value, p.value))
    });
    held.chain(lane.seen.whole()).reduce(|(a, b), (c, d)| (a.min(c), b.max(d)))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn bounds(values: (f64, f64), scale: Scale, limit: Option<f64>) -> (f64, f64) {
        let range = drawn(values, scale, (limit, None));
        (range.lo.value(), range.hi.value())
    }

    #[test]
    fn a_lane_from_zero_always_holds_zero() {
        assert_eq!(bounds((0.2, 0.5), Scale::FromZero, None), (0.0, 0.5));
        assert_eq!(bounds((-0.5, -0.2), Scale::FromZero, None), (-0.5, 0.0));
        assert_eq!(bounds((-0.5, 0.5), Scale::FromZero, None), (-0.5, 0.5));
    }

    #[test]
    fn equal_values_and_zeros_give_a_range_to_read() {
        assert_eq!(bounds((0.0, 0.0), Scale::FromZero, None), (0.0, 1.0));
        assert_eq!(bounds((5.0, 5.0), Scale::FromZero, None), (0.0, 5.0));
        assert_eq!(bounds((-5.0, -5.0), Scale::FromZero, None), (-5.0, 0.0));
        let (lo, hi) = bounds((5.0, 5.0), Scale::Fitted, None);
        assert!(lo < 5.0 && lo > 4.0 && hi > 5.0 && hi < 6.0, "{lo} to {hi}");
        let (lo, hi) = bounds((0.0, 0.0), Scale::Fitted, None);
        assert!(lo < 0.0 && hi > 0.0, "{lo} to {hi}");
    }

    #[test]
    fn the_limit_is_in_the_range() {
        assert_eq!(bounds((0.2, 0.5), Scale::FromZero, Some(2.0)), (0.0, 2.0));
        let given = ValueBounds::new(0.0, 1.0).expect("bounds in order");
        assert_eq!(bounds((0.2, 0.5), Scale::Fixed(given), Some(2.0)), (0.0, 2.0));
        assert_eq!(bounds((0.2, 0.5), Scale::Fixed(given), None), (0.0, 1.0));
        assert_eq!(bounds((0.2, 0.5), Scale::FromZero, Some(f64::NAN)), (0.0, 0.5));
    }

    #[test]
    fn a_lane_from_zero_goes_to_its_reach_at_least() {
        let bounds = |values, scale, reach| {
            let range = drawn(values, scale, (None, Some(reach)));
            (range.lo.value(), range.hi.value())
        };
        assert_eq!(bounds((1e-5, 2e-5), Scale::FromZero, 0.01), (0.0, 0.01));
        assert_eq!(bounds((0.0, 0.0), Scale::FromZero, 0.01), (0.0, 0.01));
        assert_eq!(bounds((0.2, 0.5), Scale::FromZero, 0.01), (0.0, 0.5), "values past it");
        assert_eq!(bounds((0.002, 0.005), Scale::FromZero, -0.01), (-0.01, 0.005), "a negative one");
        assert_eq!(bounds((0.2, 0.5), Scale::Fitted, 2.0), (0.2, 0.5), "a fitted lane has none");
        assert_eq!(bounds((0.2, 0.5), Scale::FromZero, f64::NAN), (0.0, 0.5));
    }
}
