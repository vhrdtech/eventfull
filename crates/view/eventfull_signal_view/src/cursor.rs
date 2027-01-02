//! What a signal is at a tick, and where jumps go from there: [at_tick], [neighbours].

use std::ops::Range;

use eventfull_signal::{At, Edge, GapCause, LevelsBuf, ReadError, SignalRead};
use eventfull_time::{ExactTicks, Moment, Tick, TickSpan, Ticks};
use eventfull_view::MomentSpan;
use eventfull_view::jump::{NeighbourMoments, Neighbours, gap_around};

use crate::SignalRoute;
use crate::tile::{begins, cause_at};

/// What a signal is at a tick.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Told {
    /// It is at the levels given beside: those settled at the tick.
    Level {
        /// Since which change; None where it has not changed since a gap or its start.
        since: Option<Tick>,
        /// How much earlier than told that change may have been.
        early: Ticks,
    },
    /// It is not known.
    Gap {
        /// Over which ticks.
        span: TickSpan,
        /// Why.
        cause: GapCause,
    },
    /// It is not told so far yet.
    NotYet,
    /// It ended before.
    Ended,
}

/// What `signal` is at `tick`; its levels go into `levels` where they are known.
///
/// # Errors
///
/// Those of the signal's reads.
pub fn at_tick(signal: &dyn SignalRead, tick: Tick, levels: &mut LevelsBuf) -> Result<Told, ReadError> {
    Ok(match signal.value_at(tick, levels)? {
        At::Level { since } => Told::Level { since, early: signal.info().early },
        At::Gap(span) => Told::Gap {
            span,
            cause: cause_at(signal, tick)?.unwrap_or(GapCause::NotRecorded),
        },
        At::NotYet => Told::NotYet,
        At::Ended => Told::Ended,
    })
}

/// Where the jumps of a signal go from `tick`: its changes and the ends of its gaps, `gap` ticks away or more.
///
/// # Errors
///
/// Those of the signal's reads.
pub fn neighbours(signal: &dyn SignalRead, tick: Tick, gap: Ticks) -> Result<Neighbours, ReadError> {
    let gap = gap.0.max(1);
    let (least, most) = (tick.0.saturating_add(gap), tick.0.saturating_sub(gap));
    Ok(Neighbours {
        before: stop_to(signal, most)?,
        after: stop_from(signal, least)?,
        coarse: false,
    })
}

/// The first change or end of a gap at tick `least` or later.
fn stop_from(signal: &dyn SignalRead, least: i64) -> Result<Option<Tick>, ReadError> {
    Ok(match signal.next_change(Tick(least.saturating_sub(1)))? {
        Edge::Change(t) => Some(t),
        Edge::Gap(span) if span.start().0 >= least => Some(span.start()),
        // the gap around the tick: its end
        Edge::Gap(span) => (span.end() < signal.known_to()).then_some(span.end()),
        Edge::None { .. } => None,
    })
}

/// The last change or end of a gap at tick `most` or before.
fn stop_to(signal: &dyn SignalRead, most: i64) -> Result<Option<Tick>, ReadError> {
    Ok(match signal.prev_change(Tick(most.saturating_add(1)))? {
        Edge::Change(t) => Some(t),
        Edge::Gap(span) if span.end().0 <= most => Some(span.end()),
        // what lies before the signal began has no start to go to
        Edge::Gap(span) if cause_at(signal, span.start())? == Some(GapCause::NotStarted) => None,
        Edge::Gap(span) => Some(span.start()),
        Edge::None { .. } => None,
    })
}

/// As [neighbours], from and to exact places of the view's clock, `gap` of its ticks away or more (TL-396).
///
/// A signal on another clock is stepped through by `route`, so three changes inside one tick of the view are three stops.
/// What the map leaves out is no stop; both ends of such a hole are. Without a `route` the signal counts the view's clock.
///
/// # Errors
///
/// Those of the signal's reads.
pub fn neighbour_moments(
    signal: &dyn SignalRead,
    route: Option<&SignalRoute>,
    from: Moment,
    gap: ExactTicks,
) -> Result<NeighbourMoments, ReadError> {
    let Some(route) = route else {
        let whole = gap.floor();
        let gap = Ticks(whole.0.saturating_add(i64::from(ExactTicks::from(whole) < gap)));
        let on = neighbours(signal, from.floor(), gap)?;
        // between two ticks, the one below is behind
        let before = match from.ceil().filter(|_| from.tick().is_none()) {
            Some(up) => neighbours(signal, up, gap)?.before,
            None => on.before,
        };
        return Ok(Neighbours { before, ..on }.into());
    };
    let told = begins(signal)?..signal.known_to().0;
    let (least, most) = gap_around(from, gap);
    Ok(NeighbourMoments {
        before: place_to(signal, route, (most, &told))?.filter(|m| *m < from),
        after: place_from(signal, route, (least, &told))?.filter(|m| *m > from),
        coarse: false,
    })
}

/// Where ticks `span` of `signal`, which hold the place `at`, lie on the view's clock through `route`.
///
/// A stretch that the map cuts ends where the hole around it does. None where no end of it has a place.
///
/// # Errors
///
/// Those of the signal's reads.
pub fn span_on_view(signal: &dyn SignalRead, route: &SignalRoute, (span, at): (TickSpan, Moment)) -> Result<Option<MomentSpan>, ReadError> {
    let told = begins(signal)?..signal.known_to().0;
    let start = route.moment_of(span.start()).or_else(|| route.hole_end_to(at, &told));
    let end = route.moment_of(span.end()).or_else(|| route.hole_end_from(at, &told));
    Ok(start.zip(end).and_then(|(start, end)| MomentSpan::new(start, end)))
}

/// The first stop of `signal` at the place `least` or later.
fn place_from(signal: &dyn SignalRead, route: &SignalRoute, (least, told): (Moment, &Range<i64>)) -> Result<Option<Moment>, ReadError> {
    let mut from = route.tick_from(least);
    let mut stop = None;
    while let Some(tick) = from {
        let Some(t) = stop_from(signal, tick)? else { break };
        if let Some(m) = route.moment_of(t) {
            stop = Some(m).filter(|m| *m >= least);
            break;
        }
        // in a hole of the map: on from the next tick it has
        from = route.next_mapped(t.0).filter(|next| *next > tick);
    }
    let hole = route.hole_end_from(least, told);
    Ok(stop.into_iter().chain(hole).min())
}

/// The last stop of `signal` at the place `most` or before.
fn place_to(signal: &dyn SignalRead, route: &SignalRoute, (most, told): (Moment, &Range<i64>)) -> Result<Option<Moment>, ReadError> {
    let mut from = route.tick_to(most);
    let mut stop = None;
    while let Some(tick) = from {
        let Some(t) = stop_to(signal, tick)? else { break };
        if let Some(m) = route.moment_of(t) {
            stop = Some(m).filter(|m| *m <= most);
            break;
        }
        from = route.last_mapped(t.0).filter(|last| *last < tick);
    }
    let hole = route.hole_end_to(most, told);
    Ok(stop.into_iter().chain(hole).max())
}
