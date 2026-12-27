//! The value of a small lane at a time, as the lane writes it, and why there is none.

use eventfull_time::{Clock, Tick};
use eventfull_view::holes::{hole_at, why_text};
use eventfull_view::series::{CursorSample, CursorValue, Digits, DigitsFrom, DisplayUnit, LaneDigits, SeriesLane, ValueRange};
use eventfull_view::time_text::duration_of;

use super::LanePoint;
use super::names::Names;

/// How near a hole's edge the pointer is in it, in points.
const HOLE_REACH_PX: f64 = 1.0;
/// Pixels a step of a shown age may span: "3.2 s ago" on a lane whose pixel is 40 ms.
const AGE_STEP_PX: f64 = 3.0;
/// The finest step of an age: a nanosecond.
const AGE_PER_S_MAX: i128 = 1_000_000_000;

/// The value `lane` has at `c`, by its name where `names` has one; none where it has none.
pub(super) fn value_at(lane: &SeriesLane, c: &CursorValue, names: Names<'_>) -> Option<LanePoint> {
    let index = match c.at {
        CursorSample::Exact(i) | CursorSample::Past(i) | CursorSample::Between(i, _) => i,
        CursorSample::NoData => return None,
    };
    let value = number(lane, index);
    let written = || lane.list(c.texts).next().unwrap_or_default().trim();
    let text = value.and_then(|v| names.of(v)).unwrap_or_else(written).to_owned();
    Some(LanePoint { tick: c.tick, value, text })
}

/// The last value `lane`, `len_px` points long and written over `range` in `unit`, shows, where its newest end has none: the
/// run ended before it, or a gap goes on since. `tick_at` gives the time at a place along the lane.
pub(super) fn last_shown(
    lane: &SeriesLane,
    len_px: f64,
    (range, unit, names): (ValueRange, DisplayUnit<'_>, Names<'_>),
    tick_at: impl Fn(f64) -> Option<Tick>,
) -> Option<LanePoint> {
    // a value held on has a point or a column at each end: it was measured at the first
    let point = lane.points.iter().rev().find(|p| p.along <= len_px && p.value.is_finite());
    let point = point.and_then(|last| lane.points.iter().find(|p| (p.index, p.tick) == (last.index, last.tick)));
    let point = point.map(|p| (p.along, p.value));
    let mut columns = lane.columns.iter().rev().filter(|c| c.along <= len_px && c.mean.is_finite());
    let column = columns.next().map(|last| {
        let first = columns.next().filter(|c| c.last == last.last).unwrap_or(last);
        (first.along, last.mean)
    });
    let (along, value) = point.into_iter().chain(column).max_by(|a, b| a.0.total_cmp(&b.0))?;
    let digits = LaneDigits::of_lane(range, (Digits::DEFAULT.readout(), DigitsFrom::Span), unit);
    let written = || digits.value_text(value, unit).trim().to_owned();
    let text = names.of(value).map_or_else(written, str::to_owned);
    Some(LanePoint { tick: tick_at(along)?, value: Some(value), text })
}

/// The number of sample `index`: its own where the lane draws it alone, else the mean of the pixel it is in.
fn number(lane: &SeriesLane, index: u64) -> Option<f64> {
    let alone = lane.points.iter().rev().find(|p| p.index == index).map(|p| p.value);
    let folded = || {
        let column = lane.columns.iter().rev().find(|c| c.first <= index && index <= c.last);
        column.map(|c| c.mean)
    };
    alone.or_else(folded).filter(|v| v.is_finite())
}

/// Why `lane` has no value at `along`.
pub(super) fn why_none(lane: &SeriesLane, along: f64) -> String {
    if let Some(mark) = hole_at(&lane.holes, along, HOLE_REACH_PX) {
        return why_text(&mark.hole.why);
    }
    let is_after_a_value = lane.points.iter().any(|p| p.along <= along) || lane.columns.iter().any(|c| c.along <= along);
    if is_after_a_value { "No value here." } else { "No value yet here." }.to_owned()
}

/// Whether a hole of `lane` goes on up to `along`, where its newest value is read.
pub(super) fn is_in_a_hole(lane: &SeriesLane, along: f64) -> bool {
    let before = along - HOLE_REACH_PX;
    lane.holes.iter().any(|h| h.along.0 <= before && before <= h.along.1)
}

/// How long before `now` the tick `at` was, `3.2 s ago`, in steps a pixel of `s_per_px` seconds can tell apart.
pub(super) fn age(clock: &Clock, (at, now): (Tick, Tick), s_per_px: f64) -> String {
    let Some((num, den)) = clock.ticks_per_second().map(|r| r.parts()) else {
        return String::new();
    };
    let ago_s = (i128::from(now.0) - i128::from(at.0)) as f64 * den as f64 / num as f64;
    let mut per_s: i128 = 1;
    while per_s < AGE_PER_S_MAX && 1.0 / per_s as f64 > s_per_px * AGE_STEP_PX {
        per_s *= 10;
    }
    let steps = (ago_s * per_s as f64).round() as i128;
    if steps <= 0 {
        "now".to_owned()
    } else {
        format!("{} ago", duration_of(steps, per_s))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_age_is_as_fine_as_a_pixel_tells_apart() {
        let clock = eventfull_samples::ns_clock().expect("the samples' clock");
        let age = |ago_ms: i64, s_per_px| age(&clock, (Tick(0), Tick(ago_ms * 1_000_000)), s_per_px);
        assert_eq!(age(3_214, 0.04), "3.2 s ago");
        assert_eq!(age(3_214, 0.6), "3 s ago");
        assert_eq!(age(10, 0.04), "now");
    }
}
