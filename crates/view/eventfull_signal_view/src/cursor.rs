//! What a signal is at a tick, and where jumps go from there: [at_tick], [neighbours].

use eventfull_signal::{At, Edge, GapCause, LevelsBuf, ReadError, SignalRead};
use eventfull_time::{Tick, TickSpan, Ticks};
use eventfull_view::jump::Neighbours;

use crate::tile::cause_at;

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
    let after = match signal.next_change(Tick(least.saturating_sub(1)))? {
        Edge::Change(t) => Some(t),
        Edge::Gap(span) if span.start().0 >= least => Some(span.start()),
        // the gap around the tick: its end
        Edge::Gap(span) => (span.end() < signal.known_to()).then_some(span.end()),
        Edge::None { .. } => None,
    };
    let before = match signal.prev_change(Tick(most.saturating_add(1)))? {
        Edge::Change(t) => Some(t),
        Edge::Gap(span) if span.end().0 <= most => Some(span.end()),
        // what lies before the signal began has no start to go to
        Edge::Gap(span) if cause_at(signal, span.start())? == Some(GapCause::NotStarted) => None,
        Edge::Gap(span) => Some(span.start()),
        Edge::None { .. } => None,
    };
    Ok(Neighbours { before, after, coarse: false })
}
