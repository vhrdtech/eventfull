//! Where a lane's previous and next jumps go (TL-27, TL-297): the stops of each lane kind, and one rule to step
//! between them.
//!
//! A step counts from a tick of the view's clock, the cursor's where the window shows it
//! ([crate::ViewState::step_from]), and goes to the next or the previous stop, in the window or outside it. The stops
//! of a lane are what a person sees as its items at the zoom:
//!
//! - **events and states**: each item's start;
//! - **spans**: each item's start and end;
//! - **series and heat maps**: every sample or time step while they lie [DOTS_FROM_PX] apart or more; closer than that,
//!   the first one at or after each round time, [CELL_PX] apart or a little more. The first and the last one beside a
//!   gap are stops at any zoom.
//!
//! From a stop, the next one lies [STOP_GAP_PX] on or more: items drawn as one mark take one step. Every lookup is a
//! few binary searches, whatever the track's length.
//!
//! A lane on a finer clock than the view's has stops between two ticks of the view's clock. A [StepMoment] goes by their
//! exact places (TL-396), so each of three edges in one nanosecond is a stop of its own; a [Step] goes by whole ticks.

use std::ops::Range;
use std::sync::Arc;

use eventfull_store::{GridIndex, LayerPlace, LayerStretch, StoreError};
use eventfull_time::{Clock, ClockMap, ExactTicks, Moment, Rounding, Tick, TickSpan, Ticks};
use exact_units::Ratio64;

use crate::Window;
use crate::events::EventLayers;
use crate::moments::MomentSpan;
use crate::series::DOTS_FROM_PX;

/// The least distance on screen from a stop to the one a step goes to, in points: items nearer draw as one mark.
pub const STOP_GAP_PX: f64 = 3.0;
/// The least distance on screen between the round times a series steps by while its samples draw as an envelope, in points.
pub const CELL_PX: f64 = 48.0;
/// The items before a tick searched for the end of a span: more spans open at once than this hide the ends of the
/// earliest.
const OPEN_SPANS_MAX: u64 = 64;

/// The ticks a lane's jumps go to, on the view's clock.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Neighbours {
    /// Where the previous jump goes; None when the lane has no stop before.
    pub before: Option<Tick>,
    /// Where the next jump goes; None when the lane has no stop after.
    pub after: Option<Tick>,
    /// Samples lie too close to step one by one: the jumps go by round times.
    pub coarse: bool,
}

/// The exact places a lane's jumps go to, on the view's clock.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct NeighbourMoments {
    /// Where the previous jump goes; None when the lane has no stop before.
    pub before: Option<Moment>,
    /// Where the next jump goes; None when the lane has no stop after.
    pub after: Option<Moment>,
    /// Samples lie too close to step one by one: the jumps go by round times.
    pub coarse: bool,
}

impl From<Neighbours> for NeighbourMoments {
    fn from(n: Neighbours) -> Self {
        Self {
            before: n.before.map(Moment::at),
            after: n.after.map(Moment::at),
            coarse: n.coarse,
        }
    }
}

/// How ticks of a lane's clock and of the view's go into each other.
#[derive(Debug, Clone)]
pub enum StepClock<'a> {
    /// The lane counts the view's clock.
    Same,
    /// The lane's clock has a map to the view's.
    Mapped(LayerPlace),
    /// The lane's group counts a clock without a map: the two windows show the same seconds from their own origins.
    Own {
        /// The view's clock and window.
        view: (&'a Clock, Window),
        /// The group's clock and window.
        lane: (&'a Clock, Window),
    },
}

impl StepClock<'_> {
    /// A lane's clock joined to the view's by `map`, a route from it.
    pub fn mapped(map: Arc<ClockMap>) -> Self {
        Self::Mapped(LayerPlace::new(map))
    }

    /// The first tick of the lane's clock at or after `t` of the view's.
    fn lane_after(&self, t: i64) -> Option<i64> {
        match self {
            Self::Same => Some(t),
            Self::Mapped(p) => Some(p.from_track(t)),
            Self::Own { view, lane } => across(view, lane, t, Rounding::Ceil),
        }
    }

    /// The last tick of the lane's clock at or before `t` of the view's.
    fn lane_before(&self, t: i64) -> Option<i64> {
        match self {
            Self::Same => Some(t),
            Self::Mapped(p) => p.from_track(t.saturating_add(1)).checked_sub(1),
            Self::Own { view, lane } => across(view, lane, t, Rounding::Floor),
        }
    }

    /// Whether the two clocks are joined exactly: by being one, or by a map. Two windows side by side are not.
    pub(crate) fn is_exact(&self) -> bool {
        !matches!(self, Self::Own { .. })
    }

    /// The exact place of tick `t` of the lane's clock on the view's; None where the map does not reach. Without a map it
    /// is the nearest tick, as [Self::on_view].
    pub fn moment_on_view(&self, t: i64) -> Option<Moment> {
        match self {
            Self::Same => Some(Moment::at(Tick(t))),
            Self::Mapped(p) => image(p, t),
            Self::Own { .. } => self.on_view(t).map(|t| Moment::at(Tick(t))),
        }
    }

    /// The first tick of the lane's clock whose place is at or after `m`.
    pub fn lane_from(&self, m: Moment) -> Option<i64> {
        match self {
            Self::Mapped(p) => Some(first_where(p, m, |on| on >= m)),
            _ => self.lane_after(m.ceil()?.0),
        }
    }

    /// The last tick of the lane's clock whose place is at or before `m`.
    pub fn lane_to(&self, m: Moment) -> Option<i64> {
        match self {
            Self::Mapped(p) => first_where(p, m, |on| on > m).checked_sub(1),
            _ => self.lane_before(m.floor().0),
        }
    }

    /// The ticks of the lane's clock whose places lie in `span`, both its ends included; none where none do.
    pub fn lane_span(&self, span: MomentSpan) -> Option<TickSpan> {
        TickSpan::new(Tick(self.lane_from(span.start())?), Tick(self.lane_to(span.end())?))
    }

    /// The exact place nearest `m` of those `nearest` gives for a tick of the lane's clock: a lane's samples or items. None
    /// where it gives none, and where the lane's map does not reach.
    ///
    /// # Errors
    ///
    /// Those of `nearest`.
    pub fn nearest_moment<E>(&self, m: Moment, mut nearest: impl FnMut(i64) -> Result<Option<Tick>, E>) -> Result<Option<Moment>, E> {
        let (before, after) = (self.lane_to(m), self.lane_from(m));
        let mut near = |t: Option<i64>| -> Result<Option<Moment>, E> {
            let Some(t) = t else { return Ok(None) };
            Ok(nearest(t)?.and_then(|t| self.moment_on_view(t.0)))
        };
        let a = near(before)?;
        if before == after {
            return Ok(a);
        }
        // between two ticks of a lane on a coarser clock each side may have another place nearest
        let far = |x: &Moment| x.lossy_since(m).abs();
        Ok([a, near(after)?].into_iter().flatten().min_by(|x, y| far(x).total_cmp(&far(y))))
    }

    /// The tick of the lane's clock whose place is nearest `m`, the earlier on a tie.
    pub(crate) fn lane_nearest(&self, m: Moment) -> Option<i64> {
        let on = |t: Option<i64>| t.and_then(|t| Some((t, self.moment_on_view(t)?)));
        match (on(self.lane_to(m)), on(self.lane_from(m))) {
            (Some((a, before)), Some((b, after))) => Some(if after.lossy_since(m) < m.lossy_since(before) { b } else { a }),
            (a, b) => a.or(b).map(|(t, _)| t),
        }
    }

    /// Tick `t` of the lane's clock on the view's; None where the map does not reach.
    pub fn on_view(&self, t: i64) -> Option<i64> {
        match self {
            Self::Same => Some(t),
            Self::Mapped(p) => p.start(t),
            Self::Own { view, lane } => across(lane, view, t, Rounding::NearestEven),
        }
    }
}

/// The exact place of tick `t` of `place`'s run's clock.
fn image(place: &LayerPlace, t: i64) -> Option<Moment> {
    let map = place.map();
    map.convert_moment(map.from(), Moment::at(Tick(t))).ok().map(|m| m.moment)
}

/// The first tick of the lane's clock whose place `holds`, which once true stays so and is false before the tick at or
/// below `m`. A tick no segment holds counts as the next segment's first.
fn first_where(p: &LayerPlace, m: Moment, holds: impl Fn(Moment) -> bool) -> i64 {
    let at = |t: i64| {
        image(p, t).or_else(|| {
            let segments = p.map().segments();
            segments.get(segments.partition_point(|s| s.a0().0 <= t)).and_then(|s| image(p, s.a0().0))
        })
    };
    let floor = m.floor().0;
    // every tick placed in the tick of `m` lies between the two
    let (mut lo, mut hi) = (p.from_track(floor), p.from_track(floor.saturating_add(1)));
    while lo < hi {
        // rounded down, never towards zero: at `hi` itself the search would not shrink
        let mid = lo.saturating_add_unsigned(hi.abs_diff(lo) / 2);
        if at(mid).is_none_or(&holds) {
            hi = mid;
        } else {
            lo = mid.saturating_add(1);
        }
    }
    lo
}

/// Tick `t` of the first clock and window as the tick as many seconds into the second's.
fn across(from: &(&Clock, Window), to: &(&Clock, Window), t: i64, r: Rounding) -> Option<i64> {
    let into = from.1.offset_of(from.0, Tick(t)).ok()? - from.1.start();
    to.1.tick_at(to.0, to.1.start() + into, r).ok().map(|t| t.0)
}

/// What a step counts from.
#[derive(Debug, Clone)]
pub struct Step<'a> {
    /// The tick of the view's clock it counts from.
    pub from: Tick,
    /// Ticks of the view's clock in one point.
    pub view_ticks_per_px: f64,
    /// Ticks of the lane's clock in one point.
    pub lane_ticks_per_px: f64,
    /// The lane's clock beside the view's.
    pub clock: StepClock<'a>,
}

impl Step<'_> {
    /// The first tick of the view's clock a step on may go to.
    pub(crate) fn after(&self) -> Tick {
        Tick(self.from.0.saturating_add(1))
    }

    /// The last tick of the view's clock a step back may go to.
    pub(crate) fn before(&self) -> Tick {
        Tick(self.from.0.saturating_sub(1))
    }

    /// The first tick of the lane's clock after [Self::from].
    pub(crate) fn lane_after(&self) -> Option<i64> {
        self.clock.lane_after(self.after().0)
    }

    /// The last tick of the lane's clock before [Self::from].
    pub(crate) fn lane_before(&self) -> Option<i64> {
        self.clock.lane_before(self.before().0)
    }

    /// The stops of `stops`, on the lane's clock, before and after [Self::from].
    fn neighbours(&self, stops: &impl Stops) -> Result<Neighbours, StoreError> {
        let from = self.from.0;
        // a stop placed by rounding stays on its side of the tick asked for, so a step always moves on
        let after = |t: i64| -> Result<Option<i64>, StoreError> {
            let Some(at) = self.clock.lane_after(t) else { return Ok(None) };
            Ok(stops.at_or_after(at)?.and_then(|s| self.clock.on_view(s)).map(|v| v.max(t)))
        };
        let before = |t: i64| -> Result<Option<i64>, StoreError> {
            let Some(at) = self.clock.lane_before(t) else { return Ok(None) };
            Ok(stops.at_or_before(at)?.and_then(|s| self.clock.on_view(s)).map(|v| v.min(t)))
        };
        let gap = ticks(STOP_GAP_PX * self.view_ticks_per_px);
        let on = after(from)? == Some(from);
        let (next, prev) = if on {
            (from.saturating_add(gap), from.saturating_sub(gap))
        } else {
            (from.saturating_add(1), from.saturating_sub(1))
        };
        // where only stops nearer than the gap are left, the farthest of them
        let to = match after(next)? {
            Some(t) => Some(t),
            None => before(next)?.filter(|t| *t > from),
        };
        let back = match before(prev)? {
            Some(t) => Some(t),
            None => after(prev)?.filter(|t| *t < from),
        };
        Ok(Neighbours { before: back.map(Tick), after: to.map(Tick), coarse: false })
    }
}

/// The least way on from a stop, [STOP_GAP_PX], in ticks of the view's clock, `view_ticks_per_px` in a point.
///
/// Whole ones, at least one, but a part of one where `is_mapped` says that a map joins the lane's clock.
pub fn stop_gap(view_ticks_per_px: f64, is_mapped: bool) -> ExactTicks {
    /// Parts of a tick the gap is rounded up to.
    const PARTS: f64 = 4_294_967_296.0;
    let t = STOP_GAP_PX * view_ticks_per_px;
    let whole = ExactTicks::from(Ticks(ticks(t)));
    if !is_mapped || t.is_nan() || t >= 1.0 {
        return whole;
    }
    #[expect(clippy::cast_possible_truncation, clippy::cast_sign_loss, reason = "a part below 1 in 2^32")]
    let parts = (t * PARTS).ceil().max(1.0) as u128;
    ExactTicks::new(Ticks(0), parts, PARTS as u128).unwrap_or(whole)
}

/// The places `gap` after `from` and `gap` before it. A sum no moment holds goes by whole ticks, never past the clock's
/// ends.
pub fn gap_around(from: Moment, gap: ExactTicks) -> (Moment, Moment) {
    let whole = Ticks(gap.floor().0.saturating_add(1));
    (
        from.checked_add(gap)
            .unwrap_or_else(|_| Moment::at(from.floor().checked_add(whole).unwrap_or(Tick(i64::MAX)))),
        from.checked_sub(gap)
            .unwrap_or_else(|_| Moment::at(from.floor().checked_sub(whole).unwrap_or(Tick(i64::MIN)))),
    )
}

/// A step that counts from an exact place and goes to exact places (TL-396).
#[derive(Debug, Clone)]
pub struct StepMoment<'a> {
    /// The place on the view's clock it counts from.
    pub from: Moment,
    /// The scale and the clocks; its [Step::from] is not read.
    pub step: Step<'a>,
}

impl<'a> StepMoment<'a> {
    /// The step `step` from `from`.
    pub fn new(step: Step<'a>, from: Moment) -> Self {
        Self { from, step: Step { from: from.floor(), ..step } }
    }

    /// The least way on from a stop, as [stop_gap] says.
    fn gap(&self) -> ExactTicks {
        stop_gap(self.step.view_ticks_per_px, matches!(self.step.clock, StepClock::Mapped(_)))
    }

    /// The stops of `stops`, on the lane's clock, before and after [Self::from], by [Step]'s rule.
    fn neighbours(&self, stops: &impl Stops) -> Result<NeighbourMoments, StoreError> {
        let (from, clock) = (self.from, &self.step.clock);
        if !clock.is_exact() {
            let on = self.step.neighbours(stops)?;
            let Some(up) = from.ceil().filter(|_| from.tick().is_none()) else {
                return Ok(on.into());
            };
            // between two ticks, the one below is behind
            let back = Step { from: up, ..self.step.clone() }.neighbours(stops)?;
            return Ok(Neighbours { before: back.before, ..on }.into());
        }
        let after = |m: Moment| -> Result<Option<Moment>, StoreError> {
            let Some(at) = clock.lane_from(m) else { return Ok(None) };
            Ok(stops.at_or_after(at)?.and_then(|s| clock.moment_on_view(s)))
        };
        let before = |m: Moment| -> Result<Option<Moment>, StoreError> {
            let Some(at) = clock.lane_to(m) else { return Ok(None) };
            Ok(stops.at_or_before(at)?.and_then(|s| clock.moment_on_view(s)))
        };
        let (next, prev) = if after(from)? == Some(from) {
            gap_around(from, self.gap())
        } else {
            (from, from)
        };
        // where only stops nearer than the gap are left, the farthest of them
        let to = match after(next)? {
            Some(t) => Some(t),
            None => before(next)?,
        };
        let back = match before(prev)? {
            Some(t) => Some(t),
            None => after(prev)?,
        };
        Ok(NeighbourMoments {
            before: back.filter(|t| *t < from),
            after: to.filter(|t| *t > from),
            coarse: false,
        })
    }
}

/// `t` as whole ticks, at least one.
#[expect(clippy::cast_possible_truncation, reason = "a distance on screen in ticks: the cast saturates")]
fn ticks(t: f64) -> i64 {
    (t.ceil() as i64).max(1)
}

/// `r` as a float.
#[expect(clippy::cast_precision_loss, reason = "a distance on screen")]
fn ratio(r: Ratio64) -> f64 {
    r.num as f64 / r.den as f64
}

/// The stops of a lane, on its clock.
trait Stops {
    /// The first stop at or after `t`.
    fn at_or_after(&self, t: i64) -> Result<Option<i64>, StoreError>;
    /// The last stop at or before `t`.
    fn at_or_before(&self, t: i64) -> Result<Option<i64>, StoreError>;
}

/// The starts of an events track's items, and their ends.
struct EventStops<'l, 'r> {
    layers: EventLayers<'l, 'r>,
    /// The items have ends of their own.
    spans: bool,
}

impl EventStops<'_, '_> {
    /// The ends of the last [OPEN_SPANS_MAX] items before ordinal `o` that `keep` takes, the best of them by `best`.
    fn end_among(&self, o: u64, keep: impl Fn(i64) -> bool, best: impl Fn(i64, i64) -> i64) -> Result<Option<i64>, StoreError> {
        let mut out: Option<i64> = None;
        if !self.spans {
            return Ok(out);
        }
        let first = self.layers.first_ordinal().unwrap_or(o);
        for i in first.max(o.saturating_sub(OPEN_SPANS_MAX))..o {
            let Some(t) = self.layers.times(i)? else { continue };
            let end = self.layers.held_to(i).map_or(t.end, |to| t.end.min(to));
            if keep(end) {
                out = Some(out.map_or(end, |b| best(b, end)));
            }
        }
        Ok(out)
    }
}

impl Stops for EventStops<'_, '_> {
    fn at_or_after(&self, t: i64) -> Result<Option<i64>, StoreError> {
        let o = self.layers.lower_bound(t)?;
        let start = if o < self.layers.end_ordinal() {
            self.layers.start(o)?
        } else {
            None
        };
        let end = self.end_among(o, |e| e >= t, i64::min)?;
        Ok(match (start, end) {
            (Some(s), Some(e)) => Some(s.min(e)),
            (s, e) => s.or(e),
        })
    }

    fn at_or_before(&self, t: i64) -> Result<Option<i64>, StoreError> {
        let Some(first) = self.layers.first_ordinal() else {
            return Ok(None);
        };
        let o = self.layers.lower_bound(t.saturating_add(1))?;
        let start = match o.checked_sub(1).filter(|o| *o >= first) {
            Some(o) => self.layers.start(o)?,
            None => None,
        };
        Ok(start.max(self.end_among(o, |e| e <= t, i64::max)?))
    }
}

/// Where the jumps of an events lane go: to the starts of the items of `layers`, and to their ends where they are
/// `spans`.
///
/// # Errors
///
/// The store failed a read.
pub fn event_neighbours(layers: EventLayers<'_, '_>, spans: bool, step: &Step<'_>) -> Result<Neighbours, StoreError> {
    step.neighbours(&EventStops { layers, spans })
}

/// As [event_neighbours], by exact places.
///
/// # Errors
///
/// The store failed a read.
pub fn event_neighbour_moments(layers: EventLayers<'_, '_>, spans: bool, step: &StepMoment<'_>) -> Result<NeighbourMoments, StoreError> {
    step.neighbours(&EventStops { layers, spans })
}

/// A distance in ticks of a clock, a part of a tick too.
#[derive(Debug, Clone, Copy, PartialEq, PartialOrd)]
struct FloatTicks(f64);

/// A lane's samples or time steps, as ticks of its clock in order.
trait Samples {
    /// The first sample at or after `t`.
    fn first_at(&self, t: i64) -> Option<i64>;
    /// The last sample at or before `t`.
    fn last_at(&self, t: i64) -> Option<i64>;
    /// The last sample reached from the one at `s` with none missing; it may stop short at a seam between runs.
    fn run_end(&self, s: i64) -> i64;
    /// The first sample reached back from the one at `s` with none missing; it may stop short at a seam between runs.
    fn run_start(&self, s: i64) -> i64;
    /// Ticks from the sample at `s` to the next.
    fn period(&self, s: i64) -> FloatTicks;
}

/// The stops of a lane of samples at a zoom.
struct SampleStops<'a, S> {
    samples: &'a S,
    /// Ticks between the round times stepped by; None where every sample is a stop.
    cell: Option<i64>,
}

impl<'a, S: Samples> SampleStops<'a, S> {
    /// The stops at `ticks_per_px`, by how far apart the samples near `at` lie.
    fn new(samples: &'a S, at: i64, ticks_per_px: f64) -> Self {
        let near = samples.first_at(at).or_else(|| samples.last_at(at));
        let every = near.is_none_or(|s| samples.period(s).0 >= DOTS_FROM_PX * ticks_per_px);
        Self {
            samples,
            cell: (!every).then(|| round_ticks(CELL_PX * ticks_per_px)),
        }
    }

    /// Whether samples are missing between `a` and the next one, `b`.
    #[expect(clippy::cast_precision_loss, reason = "compared with half a period")]
    fn gap(&self, a: i64, b: i64) -> bool {
        b.saturating_sub(a) as f64 > self.samples.period(a).0 * 1.5
    }

    /// The first sample beside a gap from sample `s` on, none past `until`.
    fn edge_after(&self, mut s: i64, until: i64) -> Option<i64> {
        if self.samples.run_start(s) == s && s.checked_sub(1).and_then(|b| self.samples.last_at(b)).is_none_or(|b| self.gap(b, s)) {
            return Some(s);
        }
        while s <= until {
            let end = self.samples.run_end(s).max(s);
            match end.checked_add(1).and_then(|n| self.samples.first_at(n)) {
                Some(next) if !self.gap(end, next) => s = next,
                _ => return Some(end),
            }
        }
        None
    }

    /// The last sample beside a gap back from sample `s`, none before `until`.
    fn edge_before(&self, mut s: i64, until: i64) -> Option<i64> {
        if self.samples.run_end(s) == s && s.checked_add(1).and_then(|n| self.samples.first_at(n)).is_none_or(|n| self.gap(s, n)) {
            return Some(s);
        }
        while s >= until {
            let start = self.samples.run_start(s).min(s);
            match start.checked_sub(1).and_then(|b| self.samples.last_at(b)) {
                Some(prev) if !self.gap(prev, start) => s = prev,
                _ => return Some(start),
            }
        }
        None
    }
}

impl<S: Samples> Stops for SampleStops<'_, S> {
    fn at_or_after(&self, t: i64) -> Result<Option<i64>, StoreError> {
        let (Some(s), Some(cell)) = (self.samples.first_at(t), self.cell) else {
            return Ok(self.samples.first_at(t));
        };
        let into = s.rem_euclid(cell);
        let round = if s.checked_sub(into).and_then(|c| self.samples.first_at(c)) == Some(s) {
            Some(s)
        } else {
            s.checked_add(cell - into).and_then(|c| self.samples.first_at(c))
        };
        let edge = self.edge_after(s, round.unwrap_or(i64::MAX));
        Ok(match (round, edge) {
            (Some(r), Some(e)) => Some(r.min(e)),
            (r, e) => r.or(e),
        })
    }

    fn at_or_before(&self, t: i64) -> Result<Option<i64>, StoreError> {
        let (Some(s), Some(cell)) = (self.samples.last_at(t), self.cell) else {
            return Ok(self.samples.last_at(t));
        };
        let round = s.checked_sub(s.rem_euclid(cell)).and_then(|c| self.samples.first_at(c));
        Ok(round.max(self.edge_before(s, round.unwrap_or(i64::MIN))))
    }
}

/// The least of 1, 2 or 5 times a power of ten that is at least `t` ticks.
fn round_ticks(t: f64) -> i64 {
    let least = ticks(t);
    let mut decade: i64 = 1;
    loop {
        for m in [1, 2, 5] {
            match decade.checked_mul(m) {
                Some(c) if c >= least => return c,
                Some(_) => {}
                None => return i64::MAX,
            }
        }
        let Some(next) = decade.checked_mul(10) else { return i64::MAX };
        decade = next;
    }
}

/// Where the jumps of a lane of samples go.
fn sample_neighbours(samples: &impl Samples, step: &Step<'_>) -> Result<Neighbours, StoreError> {
    let at = step.clock.lane_after(step.from.0).unwrap_or(step.from.0);
    let stops = SampleStops::new(samples, at, step.lane_ticks_per_px);
    Ok(Neighbours { coarse: stops.cell.is_some(), ..step.neighbours(&stops)? })
}

/// As [sample_neighbours], by exact places.
fn sample_neighbour_moments(samples: &impl Samples, step: &StepMoment<'_>) -> Result<NeighbourMoments, StoreError> {
    let at = step.step.clock.lane_from(step.from).unwrap_or(step.from.floor().0);
    let stops = SampleStops::new(samples, at, step.step.lane_ticks_per_px);
    Ok(NeighbourMoments { coarse: stops.cell.is_some(), ..step.neighbours(&stops)? })
}

/// The places in `stretches` of the stretches that start a block, in order: the first, and each one after a gap.
///
/// A gap lies between two stretches when the second neither joins the first ([LayerStretch::joins]) nor starts within
/// half a period of where the first's next sample would be. A stretch whose ticks do not form starts a block.
pub fn series_blocks(stretches: &[LayerStretch], out: &mut Vec<usize>) {
    out.clear();
    out.extend((0..stretches.len()).filter(|&k| match k.checked_sub(1).and_then(|p| stretches.get(p)) {
        None => true,
        Some(b) => stretches.get(k).is_none_or(|a| gap(b, a)),
    }));
}

/// Whether samples are missing between stretch `b` and stretch `a`, the one after it.
pub(crate) fn gap(b: &LayerStretch, a: &LayerStretch) -> bool {
    if a.joins {
        return false;
    }
    let (Some(last), Some(next), Some(first)) = (b.last_tick(), b.tick(b.samples().end), a.first_tick()) else {
        return true;
    };
    let slack = next.saturating_sub(last) / 2;
    first > next.saturating_add(slack)
}

/// A series track's samples.
struct SeriesSamples<'a> {
    stretches: &'a [LayerStretch],
    /// [series_blocks] of the stretches
    blocks: &'a [usize],
}

impl SeriesSamples<'_> {
    /// The number of the block holding the sample at `s`.
    fn block(&self, s: i64) -> Option<usize> {
        let first = |b: &usize| self.stretches.get(*b).and_then(LayerStretch::first_tick);
        self.blocks.partition_point(|b| first(b).is_none_or(|f| f <= s)).checked_sub(1)
    }

    /// The last stretch starting at or before `t`.
    fn stretch(&self, t: i64) -> Option<&LayerStretch> {
        let k = self.stretches.partition_point(|s| s.first_tick().is_none_or(|f| f <= t));
        self.stretches.get(k.checked_sub(1)?)
    }
}

impl Samples for SeriesSamples<'_> {
    fn first_at(&self, t: i64) -> Option<i64> {
        let k = self.stretches.partition_point(|s| s.last_tick().is_none_or(|l| l < t));
        let s = self.stretches.get(k)?;
        s.tick(s.samples_in(TickSpan::new(Tick(t), Tick(i64::MAX))?).start)
    }

    fn last_at(&self, t: i64) -> Option<i64> {
        let s = self.stretch(t)?;
        let end = s.samples_in(TickSpan::new(Tick(i64::MIN), Tick(t.saturating_add(1)))?).end;
        s.tick(end.checked_sub(1)?)
    }

    fn run_end(&self, s: i64) -> i64 {
        let next = self.block(s).and_then(|b| self.blocks.get(b + 1)).copied().unwrap_or(self.stretches.len());
        next.checked_sub(1)
            .and_then(|e| self.stretches.get(e))
            .and_then(LayerStretch::last_tick)
            .unwrap_or(s)
    }

    fn run_start(&self, s: i64) -> i64 {
        let first = self.block(s).and_then(|b| self.blocks.get(b)).and_then(|k| self.stretches.get(*k));
        first.and_then(LayerStretch::first_tick).unwrap_or(s)
    }

    fn period(&self, s: i64) -> FloatTicks {
        FloatTicks(self.stretch(s).map_or(1.0, |s| ratio(s.period)))
    }
}

/// Where the jumps of a series lane go, `blocks` being [series_blocks] of `stretches`.
///
/// # Errors
///
/// None of its own: as the other kinds.
pub fn series_neighbours(stretches: &[LayerStretch], blocks: &[usize], step: &Step<'_>) -> Result<Neighbours, StoreError> {
    sample_neighbours(&SeriesSamples { stretches, blocks }, step)
}

/// As [series_neighbours], by exact places: those of the samples' ticks.
///
/// # Errors
///
/// None of its own: as the other kinds.
pub fn series_neighbour_moments(
    stretches: &[LayerStretch],
    blocks: &[usize],
    step: &StepMoment<'_>,
) -> Result<NeighbourMoments, StoreError> {
    sample_neighbour_moments(&SeriesSamples { stretches, blocks }, step)
}

/// One run's time steps of a grid track over a stretch of ticks it owns.
#[derive(Debug, Clone)]
pub struct GridPart {
    /// The run's grid.
    pub index: Arc<GridIndex>,
    /// Where the run lies on the track's clock when it counts another.
    pub place: Option<LayerPlace>,
    /// The ticks of the track's clock it owns.
    pub owns: TickSpan,
}

impl GridPart {
    /// The time steps it owns and the ticks of the first and the last on the track's clock; None for no step.
    pub fn shown(&self) -> Option<(Range<u64>, (i64, i64))> {
        let (first, last) = (self.first_at(i64::MIN)?, self.last_at(i64::MAX)?);
        (first.0 <= last.0).then_some((first.0..last.0 + 1, (first.1, last.1)))
    }

    /// The tick of time step `item` on the track's clock.
    fn tick(&self, item: u64) -> Option<i64> {
        let t = self.index.tick_of(item)?;
        self.place.as_ref().map_or(Some(t), |p| p.start(t))
    }

    /// The first time step at or after `t` it owns, and its tick.
    fn first_at(&self, t: i64) -> Option<(u64, i64)> {
        let t = t.max(self.owns.start().0);
        let at = self.place.as_ref().map_or(t, |p| p.from_track(t));
        let item = match self.index.item_at(at) {
            Some(i) if self.index.tick_of(i).is_some_and(|x| x >= at) => i,
            Some(i) => i.checked_add(1)?,
            None => self.index.items().start,
        };
        Some((item, self.tick(item).filter(|x| *x < self.owns.end().0)?))
    }

    /// The last time step at or before `t` it owns, and its tick.
    fn last_at(&self, t: i64) -> Option<(u64, i64)> {
        let t = t.min(self.owns.end().0.saturating_sub(1));
        let at = match &self.place {
            Some(p) => p.from_track(t.saturating_add(1)).checked_sub(1)?,
            None => t,
        };
        let item = self.index.item_at(at)?;
        Some((item, self.tick(item).filter(|x| *x >= self.owns.start().0)?))
    }

    /// Ticks of the track's clock from one time step to the next.
    fn period(&self) -> FloatTicks {
        let slope = self.place.as_ref().and_then(|p| p.map().segments().first()).map_or(1.0, |s| ratio(s.slope()));
        FloatTicks(ratio(self.index.shape().period) * slope)
    }

    /// Whether no time step is missing between two items and their ticks.
    #[expect(clippy::cast_precision_loss, reason = "compared with half a period")]
    fn whole(&self, a: (u64, i64), b: (u64, i64)) -> bool {
        b.1.saturating_sub(a.1) as f64 <= (b.0.saturating_sub(a.0) as f64 + 0.5) * self.period().0
    }
}

/// A grid track's time steps: its parts in order of time, apart.
struct GridSteps<'a>(&'a [GridPart]);

impl GridSteps<'_> {
    /// The part owning tick `s`.
    fn part(&self, s: i64) -> Option<&GridPart> {
        self.0.get(self.0.partition_point(|p| p.owns.end().0 <= s))
    }
}

impl Samples for GridSteps<'_> {
    fn first_at(&self, t: i64) -> Option<i64> {
        let k = self.0.partition_point(|p| p.owns.end().0 <= t);
        self.0.get(k..)?.iter().find_map(|p| p.first_at(t)).map(|(_, t)| t)
    }

    fn last_at(&self, t: i64) -> Option<i64> {
        let k = self.0.partition_point(|p| p.owns.start().0 <= t);
        self.0.get(..k)?.iter().rev().find_map(|p| p.last_at(t)).map(|(_, t)| t)
    }

    fn run_end(&self, s: i64) -> i64 {
        let Some(p) = self.part(s) else { return s };
        let (Some(from), Some(last)) = (p.last_at(s), p.last_at(i64::MAX)) else {
            return s;
        };
        // a gap only adds to the ticks between two steps: the steps without one before them are a prefix
        let (mut lo, mut hi) = (from.0, last.0);
        while lo < hi {
            let mid = hi - (hi - lo) / 2;
            if p.tick(mid).is_some_and(|t| p.whole(from, (mid, t))) {
                lo = mid;
            } else {
                hi = mid - 1;
            }
        }
        p.tick(lo).unwrap_or(s)
    }

    fn run_start(&self, s: i64) -> i64 {
        let Some(p) = self.part(s) else { return s };
        let (Some(from), Some(first)) = (p.last_at(s), p.first_at(i64::MIN)) else {
            return s;
        };
        let (mut lo, mut hi) = (first.0.min(from.0), from.0);
        while lo < hi {
            let mid = lo + (hi - lo) / 2;
            if p.tick(mid).is_some_and(|t| p.whole((mid, t), from)) {
                hi = mid;
            } else {
                lo = mid + 1;
            }
        }
        p.tick(lo).unwrap_or(s)
    }

    fn period(&self, s: i64) -> FloatTicks {
        self.part(s).or(self.0.last()).map_or(FloatTicks(1.0), GridPart::period)
    }
}

/// Where the jumps of a heat map go over its time steps, `parts` in order of time and apart.
///
/// # Errors
///
/// None of its own: as the other kinds.
pub fn grid_neighbours(parts: &[GridPart], step: &Step<'_>) -> Result<Neighbours, StoreError> {
    sample_neighbours(&GridSteps(parts), step)
}

/// As [grid_neighbours], by exact places.
///
/// # Errors
///
/// None of its own: as the other kinds.
pub fn grid_neighbour_moments(parts: &[GridPart], step: &StepMoment<'_>) -> Result<NeighbourMoments, StoreError> {
    sample_neighbour_moments(&GridSteps(parts), step)
}
