//! A view's link to a context on another clock (API-7): its times cross a two-way clock map both ways.
//!
//! The cursor, the skim and the range's ends cross exactly (TL-396); the whole ticks beside them are those a whole tick
//! always crossed to: the nearest for a point, outward for a range.

use eventfull_time::{At, AxisAnchor, Clock, ClockKey, ClockMap, FloatSecs, Moment, Rounding, Tick, TickSpan};

use crate::context::ViewId;
use crate::moments::{Exact, MomentSpan};
use crate::window::Window;

/// What the context holds that this view's map does not reach: shown as off the view, never moved to the map's edge.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct OffMap {
    /// The shared cursor lies where the map has no segment.
    pub cursor: bool,
    /// The shared time under the pointer lies where the map has no segment.
    pub skim: bool,
    /// An end of the shared selection's range lies where the map has no segment.
    pub range: bool,
    /// The middle of the shared window lies where the map has no segment: the view keeps its own window.
    pub window: bool,
}

/// The context's times this view last took in or pushed, on the context's clock: a time the context still holds
/// keeps the view's own value, so a round trip through the map never moves it by a rounding.
#[derive(Debug, Clone, Default)]
pub(crate) struct Seen {
    pub(crate) cursor: Option<Exact>,
    pub(crate) skim: Option<(Exact, Option<ViewId>)>,
    pub(crate) range: Option<MomentSpan>,
    pub(crate) window: Option<Window>,
}

/// The way between a view's clock and its context's: a two-way map each way and the context's clock.
#[derive(Debug, Clone)]
pub(crate) struct Through {
    context: Clock,
    to_context: ClockMap,
    from_context: ClockMap,
}

impl Through {
    /// The way through `to_context`, a map from the view's clock to `context`, and its inverse.
    pub(crate) fn new(context: Clock, to_context: ClockMap, from_context: ClockMap) -> Self {
        Self { context, to_context, from_context }
    }

    /// The context's clock.
    pub(crate) fn context(&self) -> &Clock {
        &self.context
    }

    /// The same way under the name `clock` of the context's clock. The maps keep the names they were made with, which
    /// only they read.
    pub(crate) fn rename_context(&mut self, clock: ClockKey) {
        self.context = self.context.clone().with_key(clock);
    }

    /// `t` of the view's clock on the context's, none where the map has no segment or the image leaves `i64`.
    pub(crate) fn place_out(&self, t: Exact) -> Option<Exact> {
        cross_place(&self.to_context, t)
    }

    /// `t` of the context's clock on the view's.
    pub(crate) fn place_in(&self, t: Exact) -> Option<Exact> {
        cross_place(&self.from_context, t)
    }

    /// A range of the view's clock on the context's: in whole ticks, rounded outward, and exactly.
    pub(crate) fn span_out(&self, s: MomentSpan) -> Option<(TickSpan, MomentSpan)> {
        cross_span(&self.to_context, s)
    }

    /// A range of the context's clock on the view's, as [Self::span_out].
    pub(crate) fn span_in(&self, s: MomentSpan) -> Option<(TickSpan, MomentSpan)> {
        cross_span(&self.from_context, s)
    }

    /// A window of the view's clock `view` on the context's.
    pub(crate) fn window_out(&self, view: &Clock, w: Window) -> Option<Window> {
        cross_window(&self.to_context, view, &self.context, w)
    }

    /// A window of the context's clock on the view's clock `view`.
    pub(crate) fn window_in(&self, view: &Clock, w: Window) -> Option<Window> {
        cross_window(&self.from_context, &self.context, view, w)
    }
}

fn cross_tick(map: &ClockMap, t: Tick) -> Option<Tick> {
    map.convert(At::new(map.from(), t), Rounding::NearestEven).ok().map(|m| m.at.tick)
}

/// `m` through `map`, as it comes where the map rounds it; none where no segment holds it or it leaves `i64`.
fn cross_moment(map: &ClockMap, m: Moment) -> Option<Moment> {
    map.convert_moment(map.from(), m).ok().map(|m| m.moment)
}

/// `t` through `map`: the nearest tick of a whole one, the tick at or below any other, and the exact place.
fn cross_place(map: &ClockMap, t: Exact) -> Option<Exact> {
    let moment = cross_moment(map, t.moment())?;
    if !t.is_whole() {
        return Some(moment.into());
    }
    Some(Exact::of_image(cross_tick(map, t.tick())?, moment))
}

/// Both ends of `s` through `map`, the start rounded down and the end up; an instant stays one. None where an end lies
/// in no segment: a range is never cut to the part the map holds.
fn cross_span(map: &ClockMap, s: MomentSpan) -> Option<(TickSpan, MomentSpan)> {
    let exact = MomentSpan::new(cross_moment(map, s.start())?, cross_moment(map, s.end())?)?;
    let ticks = match s.whole().filter(|s| s.is_instant()) {
        Some(at) => TickSpan::instant(cross_tick(map, at.start())?),
        None => exact.ticks(),
    };
    Some((ticks, exact))
}

/// `w`, a window of clock `from`, through `map` on clock `to`: its middle through the segment that holds it, its span
/// scaled by that segment's rate. None where the middle lies in no segment.
fn cross_window(map: &ClockMap, from: &Clock, to: &Clock, w: Window) -> Option<Window> {
    let centre = w.tick_at(from, w.center(), Rounding::NearestEven).ok()?;
    let seg = map.segment_at(centre)?;
    let anchor = AxisAnchor::new(to.key(), seg.map(centre, Rounding::NearestEven)?);
    let line = anchor.affine(to, seg)?;
    let own = AxisAnchor::new(from.key(), centre).same_clock(from)?;
    // seconds of `to` per second of `from`
    let rate = line.per_tick / own.per_tick;
    let past = (w.center() - w.offset_of(from, centre).ok()?).get();
    let middle = line.x(centre) + past * rate;
    let span = w.span().get() * rate;
    Window::new(anchor, FloatSecs::of(middle - span / 2.0), FloatSecs::of(span)).ok()
}
