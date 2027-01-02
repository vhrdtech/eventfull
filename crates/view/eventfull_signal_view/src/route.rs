//! The clock of a signal that is not the view's, and where its ticks lie on the view's axis: [SignalRoute].
//!
//! Each segment of the map is a line. It is drawn from a tick near the window, whose exact place is worked out first:
//! counted from the start of a run, femtoseconds are more than an `f64` holds after some seconds.

use std::ops::Range;
use std::sync::Arc;

use eventfull_time::{Clock, ClockMap, FloatSecs, MapSegment, Moment, Tick};
use eventfull_view::jump::StepClock;
use eventfull_view::{Piece, TimeAxis};

/// The clock a signal counts where it is not the view's, with its map to the view's.
#[derive(Debug, Clone)]
pub struct SignalRoute {
    clock: Clock,
    map: Arc<ClockMap>,
    step: StepClock<'static>,
}

/// A part of the axis that a map fills or leaves out.
#[derive(Debug, Clone)]
pub(crate) enum Ground {
    Part(Part),
    Hole(Hole),
}

/// Ticks of a signal's clock that lie on one line over the axis.
#[derive(Debug, Clone)]
pub(crate) struct Part {
    /// The ticks it shows, at least one
    pub ticks: Range<i64>,
    /// Where it begins and ends, from the axis' anchor
    pub span: (FloatSecs, FloatSecs),
    /// The signal goes on from the part before it: no tick between them, and no hole
    pub goes_on: bool,
    /// A tick near the window, and the seconds from the anchor to it
    near: (i64, f64),
    /// How long a tick is
    pub per_tick: FloatSecs,
}

/// A stretch of the axis for which the map has no tick.
#[derive(Debug, Clone)]
pub(crate) struct Hole {
    /// Where it begins and ends, from the axis' anchor
    pub span: (FloatSecs, FloatSecs),
    /// The tick where the segment before it ends; None before the first segment
    ends: Option<i64>,
    /// The first tick of the segment behind it
    begins: i64,
}

impl Hole {
    /// Whether a signal told over `told` has something to say there: it began before the hole's end, and is told up to
    /// its start.
    pub fn is_within(&self, told: &Range<i64>) -> bool {
        told.start < told.end && told.start < self.begins && self.ends.is_none_or(|ends| told.end >= ends)
    }
}

impl Part {
    /// The seconds from the axis' anchor to tick `t`, held to the part.
    #[expect(clippy::cast_precision_loss, reason = "a distance from a tick near the window")]
    pub fn offset(&self, t: i64) -> FloatSecs {
        if t <= self.ticks.start {
            self.span.0
        } else if t >= self.ticks.end {
            self.span.1
        } else {
            let (near, offset) = self.near;
            let d = (i128::from(t) - i128::from(near)) as f64;
            FloatSecs::of((offset + d * self.per_tick.get()).clamp(self.span.0.get(), self.span.1.get()))
        }
    }
}

/// Whether segment `at` begins at the source tick where the one before it ends.
fn follows(segments: &[MapSegment], at: usize) -> bool {
    let before = at.checked_sub(1).and_then(|i| segments.get(i));
    before.is_some_and(|b| b.a1().is_some() && b.a1() == segments.get(at).map(MapSegment::a0))
}

/// Where the line of `segment` is at the tick where it ends, or at its clock's last one; None past the view's clock.
fn end_of(segment: &MapSegment) -> Option<Moment> {
    let line = MapSegment::new(segment.a0(), None, segment.b0(), segment.slope(), segment.error())?;
    line.map_moment(Moment::at(segment.a1().unwrap_or(Tick(i64::MAX)))).ok().map(|m| m.moment)
}

impl SignalRoute {
    /// Of a signal that counts `clock`, with `map`, a two-way map from it to the view's clock.
    pub fn new(clock: Clock, map: Arc<ClockMap>) -> Self {
        Self { clock, step: StepClock::mapped(Arc::clone(&map)), map }
    }

    /// The signal's clock.
    pub fn clock(&self) -> &Clock {
        &self.clock
    }

    /// Its map to the view's clock.
    pub fn map(&self) -> &Arc<ClockMap> {
        &self.map
    }

    /// The exact place of tick `t` of the signal's clock on the view's; None where the map has none.
    pub fn moment_of(&self, t: Tick) -> Option<Moment> {
        self.step.moment_on_view(t.0)
    }

    /// The first tick whose place is at or after `m` of the view's clock.
    pub(crate) fn tick_from(&self, m: Moment) -> Option<i64> {
        self.step.lane_from(m)
    }

    /// The last tick whose place is at or before `m` of the view's clock.
    pub(crate) fn tick_to(&self, m: Moment) -> Option<i64> {
        self.step.lane_to(m)
    }

    /// The tick of the signal's clock in force at `m` of the view's; None where the map has none.
    pub fn tick_at(&self, m: Moment) -> Option<Tick> {
        let t = Tick(self.tick_to(m)?);
        let segments = self.map.segments();
        let at = segments.partition_point(|s| s.a0() <= t).checked_sub(1)?;
        let segment = segments.get(at).filter(|s| s.contains(t))?;
        let is_last = t.0.saturating_add(1) >= segment.a1().map_or(i64::MAX, |a1| a1.0);
        let is_past = is_last && !follows(segments, at + 1) && end_of(segment).is_some_and(|end| m >= end);
        (!is_past).then_some(t)
    }

    /// The first tick behind `t` that the map has where it has none for `t`.
    pub(crate) fn next_mapped(&self, t: i64) -> Option<i64> {
        let segments = self.map.segments();
        segments.get(segments.partition_point(|s| s.a0().0 <= t)).map(|s| s.a0().0)
    }

    /// The last tick before `t` that the map has where it has none for `t`.
    pub(crate) fn last_mapped(&self, t: i64) -> Option<i64> {
        let segments = self.map.segments();
        let before = segments.partition_point(|s| s.a0().0 <= t).checked_sub(1)?;
        segments.get(before)?.a1()?.0.checked_sub(1)
    }

    /// The first end of a hole of the map at or after `m`, where a signal told over `told` has it.
    pub(crate) fn hole_end_from(&self, m: Moment, told: &Range<i64>) -> Option<Moment> {
        let segments = self.map.segments();
        let first = segments.partition_point(|s| Moment::at(s.b0()) <= m).saturating_sub(1);
        (first..segments.len()).find_map(|at| self.ends_before(at, told).into_iter().flatten().find(|e| *e >= m))
    }

    /// The last end of a hole of the map at or before `m`, where a signal told over `told` has it.
    pub(crate) fn hole_end_to(&self, m: Moment, told: &Range<i64>) -> Option<Moment> {
        let segments = self.map.segments();
        let past = (segments.partition_point(|s| Moment::at(s.b0()) <= m) + 1).min(segments.len());
        let ends = |at| self.ends_before(at, told).into_iter().flatten().rev().find(|e| *e <= m);
        (0..past).rev().find_map(ends)
    }

    /// Both ends of the hole before segment `at`; none where it has none, and no start before the first.
    fn ends_before(&self, at: usize, told: &Range<i64>) -> [Option<Moment>; 2] {
        let segments = self.map.segments();
        let Some(segment) = segments.get(at).filter(|_| !follows(segments, at)) else {
            return [None; 2];
        };
        let before = at.checked_sub(1).and_then(|i| segments.get(i));
        let hole = Hole {
            span: (FloatSecs::of(0.0), FloatSecs::of(0.0)),
            ends: before.and_then(MapSegment::a1).map(|t| t.0),
            begins: segment.a0().0,
        };
        let end = Moment::at(segment.b0());
        let start = before.and_then(end_of).filter(|s| *s < end);
        // segments that touch on the view leave no hole there
        if hole.is_within(told) && (before.is_none() || start.is_some()) {
            [start, Some(end)]
        } else {
            [None; 2]
        }
    }

    /// What of the map lies over `piece` of `axis`, which counts `clock`, in order: at most two for each point of it and
    /// two for each segment longer than that.
    ///
    /// Segments shorter than a point are drawn as one line between the places of the first and the last.
    pub(crate) fn grounds(&self, (axis, clock): (&TimeAxis, &Clock), piece: &Piece, mut out: impl FnMut(Ground)) -> Option<()> {
        let segments = self.map.segments();
        let view = axis.anchor().same_clock(clock)?;
        let px = axis.s_per_px();
        let (t0, t1) = (piece.t0.get(), piece.t1.get());
        let secs = |(from, to): (f64, f64)| (FloatSecs::of(from), FloatSecs::of(to));
        let begin = |s: &MapSegment| view.x(s.b0());
        let mut at = segments.partition_point(|s| begin(s) <= t0).saturating_sub(1);
        if let Some(first) = segments.first().filter(|s| begin(s) > t0) {
            let span = (t0, begin(first).min(t1));
            out(Ground::Hole(Hole { span: secs(span), ends: None, begins: first.a0().0 }));
        }
        while let Some(segment) = segments.get(at).filter(|s| begin(s) < t1) {
            let start = begin(segment);
            let goes_on = follows(segments, at) && start > t0;
            let last = segments.partition_point(|s| begin(s) <= start + px).saturating_sub(1);
            if start >= t0
                && last >= at + 2
                && let Some(next) = segments.get(last)
                && let Some(end) = segments.get(last - 1).and_then(MapSegment::a1)
            {
                let (ticks, to) = (segment.a0().0..end.0, begin(next));
                if to > start {
                    let per_tick = (to - start) / ticks.start.abs_diff(ticks.end) as f64;
                    let near = (ticks.start, start);
                    out(Ground::Part(Part {
                        ticks,
                        span: secs((start, to.min(t1))),
                        goes_on,
                        near,
                        per_tick: FloatSecs::of(per_tick),
                    }));
                }
                at = last;
                continue;
            }
            let next = segments.get(at + 1);
            let is_followed = follows(segments, at + 1);
            let per_tick = view.per_tick * segment.slope().parts().0 as f64 / segment.slope().parts().1 as f64;
            let end = segment.a1().map_or(i64::MAX, |a1| a1.0);
            let near = if start >= t0 {
                Some((segment.a0().0, start))
            } else {
                near_tick((axis, clock), segment, t0)
            };
            // the level goes on over a jump of the clock that loses no tick
            let near = near.or_else(|| is_followed.then(|| (end.saturating_sub(1), t0 - per_tick)));
            let stop = near.map_or(t0, |(tick, offset)| offset + tick.abs_diff(end) as f64 * per_tick);
            let to = match next {
                Some(next) if is_followed => begin(next),
                Some(next) => stop.min(begin(next)),
                None => stop,
            };
            let span = (start.max(t0), to.min(t1));
            if let Some(near) = near.filter(|(tick, _)| *tick < end && span.1 > span.0) {
                let shown = ((span.1 - near.1) / per_tick).ceil() as i64;
                let past = near.0.saturating_add(shown.max(1)).min(end);
                let ticks = near.0..if stop <= span.1 { end } else { past };
                out(Ground::Part(Part {
                    ticks,
                    span: secs(span),
                    goes_on,
                    near,
                    per_tick: FloatSecs::of(per_tick),
                }));
            }
            if let Some(next) = next.filter(|_| !is_followed) {
                let span = (stop.max(t0), begin(next).min(t1));
                if span.1 > span.0 {
                    out(Ground::Hole(Hole { span: secs(span), ends: Some(end), begins: next.a0().0 }));
                }
            }
            at += 1;
        }
        Some(())
    }
}

/// The tick of `segment` that `offset` of the axis lies in, and the seconds from the anchor to its exact place; None where
/// the segment ended before.
fn near_tick((axis, clock): (&TimeAxis, &Clock), segment: &MapSegment, offset: f64) -> Option<(i64, f64)> {
    let m = axis.moment_at(clock, FloatSecs::of(offset))?;
    let tick = segment.unmap_moment(m).ok()?.moment.floor();
    let place = segment.map_moment(Moment::at(tick)).ok()?.moment;
    Some((tick.0, axis.offset_of_moment(clock, place)?.get()))
}
