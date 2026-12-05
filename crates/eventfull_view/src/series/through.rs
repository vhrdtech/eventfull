//! A series lane on another clock than its axis': drawn through a map, piece by piece (CORE-28).
//!
//! The map runs from the track's clock to the axis' clock, a route of the store's clock graph. Each tick of the track
//! lands at one point, so a mark at a tick (a cut, a widening, the held sample) is placed by the segment holding it.
//! What a window shows are the map's pieces over it ([ClockMap::pieces]): a one-way map may show one range of the
//! axis twice, a replay, and each piece is read and drawn by its own segment's line.

use eventfull_time::{Affine, Clock, ClockMap, Rounding, Tick, TickSpan};

use super::{SeriesLaneError, SeriesLaneInput};
use crate::axis::TimeAxis;

/// The map a lane is drawn through: from the track's clock to the axis' clock.
#[derive(Debug, Clone, Copy)]
pub struct LaneMap<'a> {
    /// The map from the track's clock to the axis' clock.
    pub map: &'a ClockMap,
    /// The axis' clock, the map's target.
    pub axis_clock: &'a Clock,
}

/// One range of the track's ticks the window shows, drawn by one line.
#[derive(Debug, Clone, Copy)]
pub(super) struct Drawn {
    /// Seconds from the axis' anchor of a track tick.
    pub aff: Affine,
    /// The first tick of the range.
    pub lo: i64,
    /// The last tick of the range.
    pub hi: i64,
}

/// The ranges of the track's ticks `input`'s window shows, into `out`: one for a track on the axis' clock, a piece
/// each for a track drawn through a map. Refused when neither the track's clock nor the map's source is the axis'.
pub(super) fn drawn(input: &SeriesLaneInput<'_>, out: &mut Vec<Drawn>) -> Result<(), SeriesLaneError> {
    out.clear();
    let axis = input.axis;
    let anchor = axis.anchor();
    let Some(m) = input.map else {
        let aff = anchor.same_clock(input.clock).ok_or(SeriesLaneError::OtherClock)?;
        let lo = anchor.tick_at(input.clock, axis.start_s(), Rounding::Floor);
        let hi = anchor.tick_at(input.clock, axis.end_s(), Rounding::Ceil);
        if let (Some(lo), Some(hi)) = (lo, hi) {
            out.push(Drawn { aff, lo: lo.0, hi: hi.0 });
        }
        return Ok(());
    };
    if m.map.from() != input.clock.key() || m.map.to() != m.axis_clock.key() || anchor.clock != m.axis_clock.key() {
        return Err(SeriesLaneError::OtherClock);
    }
    let lo = anchor.tick_at(m.axis_clock, axis.start_s(), Rounding::Floor);
    let hi = anchor.tick_at(m.axis_clock, axis.end_s(), Rounding::Ceil);
    let Some(span) = lo.zip(hi).and_then(|(lo, hi)| TickSpan::new(lo, hi)) else {
        return Ok(());
    };
    for p in m.map.pieces(span) {
        let aff = anchor.affine(m.axis_clock, &p.segment).ok_or(SeriesLaneError::OtherClock)?;
        out.push(Drawn { aff, lo: p.source.start().0, hi: p.source.end().0 });
    }
    Ok(())
}

/// Seconds from the axis' anchor of the track's ticks: by the line of a track on the axis' clock, or by the segment of
/// `input`'s map that holds the tick; NaN for a tick the map leaves unmapped.
pub(super) fn seconds_of<'a>(input: &'a SeriesLaneInput<'a>) -> impl Fn(i64) -> f64 + 'a {
    let same = input.map.is_none().then(|| input.axis.anchor().same_clock(input.clock)).flatten();
    move |t| match (same, input.map) {
        (Some(aff), _) => aff.x(Tick(t)),
        (None, Some(m)) => seconds_through(input.axis, m, Tick(t)),
        (None, None) => f64::NAN,
    }
}

/// Seconds from `axis`' anchor of track tick `t` through `m`; NaN where no segment holds it.
fn seconds_through(axis: &TimeAxis, m: LaneMap<'_>, t: Tick) -> f64 {
    let segments = m.map.segments();
    let i = segments.partition_point(|s| s.a0() <= t);
    let held = i.checked_sub(1).and_then(|i| segments.get(i)).filter(|s| s.contains(t));
    held.and_then(|s| axis.anchor().affine(m.axis_clock, s)).map_or(f64::NAN, |aff| aff.x(t))
}

/// The track tick a tick `t` of the axis' clock shows: `t` itself on the axis' clock; through a map the earliest
/// track tick that lands there, None where none does.
pub(super) fn track_tick(input: &SeriesLaneInput<'_>, t: Tick) -> Option<Tick> {
    let Some(m) = input.map else { return Some(t) };
    let span = TickSpan::new(t, t.checked_add(eventfull_time::Ticks(1))?)?;
    m.map.pieces(span).first().map(|p| p.source.start())
}
