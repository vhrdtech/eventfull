//! What lies at a tick and next to it, found by reading changes: the bodies [SignalRead]'s methods start with.

use eventfull_time::{Tick, TickSpan};

use crate::{At, Edge, FIRST, LAST, LevelsBuf, ReadError, Repeats, SignalRead, Step};

/// How much further back each try looks than the one before.
const WIDEN: i64 = 8;

/// The ticks from `start` up to `end`; empty where `end` lies before.
pub(crate) fn span(start: Tick, end: Tick) -> TickSpan {
    TickSpan::new(start, end).unwrap_or(TickSpan::instant(start))
}

/// The tick `width` before `at`; the first there is for the greatest width.
fn back(at: Tick, width: i64) -> Tick {
    if width == i64::MAX {
        FIRST
    } else {
        Tick(at.0.saturating_sub(width))
    }
}

/// [SignalRead::value_at], by reading the one tick.
pub(crate) fn value_at(signal: &(impl SignalRead + ?Sized), at: Tick, out: &mut LevelsBuf) -> Result<At, ReadError> {
    if at >= signal.known_to() {
        return Ok(if signal.is_ended() { At::Ended } else { At::NotYet });
    }
    let mut steps = signal.changes(span(at, Tick(at.0.saturating_add(1))), Repeats::Last)?;
    loop {
        match steps.next()? {
            Step::Start { level: Some(level), .. } | Step::Gap { then: Some(level), .. } => out.set(level),
            Step::Start { level: None, .. } => {}
            Step::Gap { span, .. } if span.is_instant() => {}
            Step::Gap { .. } => return whole_gap(signal, at).map(At::Gap),
            Step::Changes(changes) => {
                if let Some(level) = changes.levels(changes.len().saturating_sub(1)) {
                    out.set(level);
                }
            }
            Step::Held(_) | Step::End(_) => break,
        }
    }
    let since = match signal.prev_change(Tick(at.0.saturating_add(1)))? {
        Edge::Change(t) => Some(t),
        Edge::Gap(_) | Edge::None { .. } => None,
    };
    Ok(At::Level { since })
}

/// The gap that holds tick `at`, whole; None where the signal is known there, or not yet.
pub(crate) fn gap_at(signal: &(impl SignalRead + ?Sized), at: Tick) -> Result<Option<TickSpan>, ReadError> {
    if at >= signal.known_to() {
        return Ok(None);
    }
    match last_of(signal, span(at, Tick(at.0.saturating_add(1))))? {
        Some(Edge::Gap(found)) if !found.is_instant() => whole_gap(signal, at).map(Some),
        _ => Ok(None),
    }
}

/// The gap that holds tick `at`, whole.
pub(crate) fn whole_gap(signal: &(impl SignalRead + ?Sized), at: Tick) -> Result<TickSpan, ReadError> {
    let start = gap_start(signal, at)?;
    let mut steps = signal.changes(span(at, LAST), Repeats::Last)?;
    loop {
        match steps.next()? {
            Step::Start { .. } => {}
            Step::Gap { span: found, .. } => return Ok(span(start, found.end())),
            Step::Changes(_) | Step::Held(_) | Step::End(_) => return Ok(span(start, at)),
        }
    }
}

/// Where the gap begins that `at` lies in or just behind; `at` where none does.
fn gap_start(signal: &(impl SignalRead + ?Sized), at: Tick) -> Result<Tick, ReadError> {
    let mut start = at;
    let mut width = 1;
    while start > FIRST {
        let from = back(at, width);
        // the last gap of the stretch, where it reaches `at`
        let found = match last_of(signal, span(from, at))? {
            Some(Edge::Gap(found)) if found.end() == at => found.start(),
            _ => return Ok(start),
        };
        if found > from {
            return Ok(found);
        }
        start = found;
        width = width.saturating_mul(WIDEN);
    }
    Ok(start)
}

/// The last change or gap over `range`, a gap cut to it.
fn last_of(signal: &(impl SignalRead + ?Sized), range: TickSpan) -> Result<Option<Edge>, ReadError> {
    let mut steps = signal.changes(range, Repeats::Last)?;
    let mut last = None;
    loop {
        match steps.next()? {
            Step::Start { .. } => {}
            Step::Changes(changes) => last = changes.ticks.last().map(|t| Edge::Change(Tick(*t))).or(last),
            Step::Gap { span, .. } => last = Some(Edge::Gap(span)),
            Step::Held(_) | Step::End(_) => return Ok(last),
        }
    }
}

/// [SignalRead::next_change], by reading on.
pub(crate) fn next_change(signal: &(impl SignalRead + ?Sized), after: Tick) -> Result<Edge, ReadError> {
    // from the tick itself: it may lie in a gap
    let mut steps = signal.changes(span(after, LAST), Repeats::Last)?;
    loop {
        match steps.next()? {
            Step::Start { .. } => {}
            Step::Changes(changes) => {
                if let Some(first) = changes.ticks.iter().find(|t| **t > after.0) {
                    return Ok(Edge::Change(Tick(*first)));
                }
            }
            Step::Gap { span: found, .. } if found.is_instant() => {}
            Step::Gap { span: found, .. } => {
                let start = if found.start() == after {
                    gap_start(signal, after)?
                } else {
                    found.start()
                };
                return Ok(Edge::Gap(span(start, found.end())));
            }
            Step::Held(_) | Step::End(_) => return Ok(Edge::None { looked_to: signal.known_to() }),
        }
    }
}

/// [SignalRead::prev_change], by reading ever longer stretches before the tick.
pub(crate) fn prev_change(signal: &(impl SignalRead + ?Sized), before: Tick) -> Result<Edge, ReadError> {
    let before = before.min(signal.known_to());
    let mut width: i64 = 1;
    loop {
        let from = back(before, width);
        match last_of(signal, span(from, before))? {
            // nothing lies before the first tick
            Some(Edge::Gap(found)) if found.end() == FIRST => return Ok(Edge::None { looked_to: FIRST }),
            Some(Edge::Gap(found)) => {
                let start = if found.start() == from {
                    gap_start(signal, from)?
                } else {
                    found.start()
                };
                if found.end() < before {
                    return Ok(Edge::Gap(span(start, found.end())));
                }
                return whole_gap(signal, Tick(before.0.saturating_sub(1))).map(Edge::Gap);
            }
            Some(edge) => return Ok(edge),
            None if from == FIRST => return Ok(Edge::None { looked_to: FIRST }),
            None => width = width.saturating_mul(WIDEN),
        }
    }
}
