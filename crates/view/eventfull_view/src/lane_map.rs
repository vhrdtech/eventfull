//! The map a lane on another clock than its axis' is drawn through (CORE-28).

use eventfull_time::{Affine, Clock, ClockMap, FloatSecs, MapSegment, Rounding, Tick, TickSpan};

use crate::axis::TimeAxis;

/// The map a lane is drawn through: from the track's clock to the axis' clock.
#[derive(Debug, Clone, Copy)]
pub struct LaneMap<'a> {
    /// The map from the track's clock to the axis' clock.
    pub map: &'a ClockMap,
    /// The axis' clock, the map's target.
    pub axis_clock: &'a Clock,
}

impl LaneMap<'_> {
    /// Seconds from `axis`' anchor of track tick `t`, by the segment holding it; NaN where none does.
    // spirit-level: allow(C0033) a drawing coordinate, f64 by design as `Affine::x` gives it; NaN marks an unmapped tick
    pub(crate) fn seconds(&self, axis: &TimeAxis, t: Tick) -> f64 {
        let held = self.map.segment_at(t);
        held.and_then(|s| axis.anchor().affine(self.axis_clock, s)).map_or(f64::NAN, |aff| aff.x(t))
    }

    /// The last tick of the track that lands at or before tick `t` of the axis' clock: what a lane holds there. None where no
    /// segment lands, and for a one-way map, whose ticks may land there twice.
    pub fn track_tick(&self, t: Tick) -> Option<Tick> {
        let s = self.segments_to(t)?.0.last()?;
        back(s, t, Rounding::Floor).filter(|a| s.contains(*a))
    }

    /// The first tick of the track that lands at or after tick `t` of the axis' clock; none where the map ends before, and
    /// for a one-way map.
    pub(crate) fn track_tick_from(&self, t: Tick) -> Option<Tick> {
        let (to, after) = self.segments_to(t)?;
        let inside = to.last().and_then(|s| back(s, t, Rounding::Ceil).filter(|a| s.contains(*a)));
        inside.or_else(|| after.first().map(MapSegment::a0))
    }

    /// The first stretch of the track's ticks from `from` up to `until` that no segment holds, its end not in it.
    pub(crate) fn hole(&self, from: Tick, until: Tick) -> Option<(Tick, Tick)> {
        let segments = self.map.segments();
        let (to, after) = segments.split_at_checked(segments.partition_point(|s| s.a0() <= from))?;
        let mut at = from;
        if let Some(s) = to.last().filter(|s| s.contains(from)) {
            at = s.a1()?;
        }
        for s in after {
            if at >= until || s.a0() > at {
                break;
            }
            at = s.a1()?;
        }
        let next = after.iter().map(MapSegment::a0).find(|a0| *a0 > at);
        (at < until).then(|| (at, next.map_or(until, |a0| a0.min(until))))
    }

    /// The segments of a two-way map that start at or before tick `t` of the axis' clock, and those after it.
    fn segments_to(&self, t: Tick) -> Option<(&[MapSegment], &[MapSegment])> {
        let segments = self.map.segments();
        // a two-way map rises from segment to segment
        segments
            .split_at_checked(segments.partition_point(|s| s.b0() <= t))
            .filter(|_| !self.map.is_one_way())
    }
}

/// The tick of `s`' source on its line at tick `t` of its target, inside the segment or not.
fn back(s: &MapSegment, t: Tick, r: Rounding) -> Option<Tick> {
    MapSegment::new(s.b0(), None, s.a0(), s.slope().recip(), 0)?.map_line(t, r)
}

/// Why a lane's ticks do not land on its axis.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Unplaced {
    /// Neither the track's clock nor the map's source is the axis' clock.
    OtherClock,
    /// The map is one-way: it may show one range of the axis twice, which a lane laid out in order of its ticks
    /// cannot draw.
    OneWay,
}

/// How a lane's track ticks land on its axis: by the axis' own line, or through a two-way map, each tick by the
/// segment holding it. A two-way map keeps the ticks' order, so a lane laid out in order of its ticks stays in order
/// along the axis.
#[derive(Debug, Clone, Copy)]
pub(crate) enum Place<'a> {
    /// The track counts the axis' clock.
    Same(Affine),
    /// The track counts another clock, drawn through a map to the axis' clock.
    Through(&'a TimeAxis, LaneMap<'a>),
}

/// The track ticks a window shows, and the seconds of one tick there.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Shown {
    /// The first track tick, rounded down.
    pub lo: Tick,
    /// The last track tick, rounded up.
    pub hi: Tick,
    /// Seconds per track tick: of the axis' line, or of the map's first segment the window shows.
    pub per_tick: f64,
}

impl<'a> Place<'a> {
    /// Where the ticks of a track on `clock` land on `axis`: by its line, or through `map`.
    pub(crate) fn new(axis: &'a TimeAxis, clock: &Clock, map: Option<LaneMap<'a>>) -> Result<Self, Unplaced> {
        let anchor = axis.anchor();
        let Some(m) = map else {
            return anchor.same_clock(clock).map(Self::Same).ok_or(Unplaced::OtherClock);
        };
        if m.map.from() != clock.key() || m.map.to() != m.axis_clock.key() || anchor.clock != m.axis_clock.key() {
            return Err(Unplaced::OtherClock);
        }
        if m.map.is_one_way() {
            return Err(Unplaced::OneWay);
        }
        Ok(Self::Through(axis, m))
    }

    /// Seconds from the axis' anchor of track tick `t`; NaN for a tick the map leaves unmapped.
    pub(crate) fn x(&self, t: Tick) -> f64 {
        match self {
            Self::Same(aff) => aff.x(t),
            Self::Through(axis, m) => m.seconds(axis, t),
        }
    }

    /// Where track tick `t` lies along `axis`, past its edges too at the true-time scale; NaN for a tick the map
    /// leaves unmapped, which no glyph shows.
    pub(crate) fn along(&self, axis: &TimeAxis, t: Tick) -> f64 {
        let s = self.x(t);
        let (start_s, end_s) = (axis.start().get(), axis.end().get());
        if s.is_nan() {
            f64::NAN
        } else if s < start_s {
            (s - start_s) / axis.s_per_px()
        } else if s > end_s {
            axis.len_px() + (s - end_s) / axis.s_per_px()
        } else {
            axis.along_clamped(FloatSecs::of(s))
        }
    }

    /// The track ticks `axis`' window shows; None where it shows none.
    pub(crate) fn shown(&self, axis: &TimeAxis, clock: &Clock) -> Option<Shown> {
        let anchor = axis.anchor();
        match self {
            Self::Same(aff) => Some(Shown {
                lo: anchor.tick_at(clock, axis.start(), Rounding::Floor)?,
                hi: anchor.tick_at(clock, axis.end(), Rounding::Ceil)?,
                per_tick: aff.per_tick,
            }),
            Self::Through(_, m) => {
                let lo = anchor.tick_at(m.axis_clock, axis.start(), Rounding::Floor)?;
                let hi = anchor.tick_at(m.axis_clock, axis.end(), Rounding::Ceil)?;
                let pieces = m.map.pieces(TickSpan::new(lo, hi)?);
                let (first, last) = (pieces.first()?, pieces.last()?);
                let aff = anchor.affine(m.axis_clock, &first.segment)?;
                Some(Shown {
                    lo: first.source.start(),
                    hi: last.source.end(),
                    per_tick: aff.per_tick,
                })
            }
        }
    }
}
