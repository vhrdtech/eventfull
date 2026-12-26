//! The items of a span of an events track up to a limit, and their ticks as seconds.

use std::ops::Range;

use eventfull_core::TrackId;
use eventfull_follow::{EventsInput, InputError};
use eventfull_store::{ChainReader, EventItem, PieceSources};
use eventfull_time::{Clock, TickSpan};

use crate::Error;

/// An item of a track: what a mark of a chart stands for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ItemAt {
    /// The item's track.
    pub track: TrackId,
    /// The item's number in it.
    pub ordinal: u64,
}

/// Seconds on a clock from an origin.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Seconds {
    origin: i64,
    /// Ticks a second, as a fraction
    // spirit-level: allow(C0033) the clock's rate as the two numbers of its fraction
    rate: (f64, f64),
}

impl Seconds {
    /// Seconds on `clock`, whose rate track `track` needs, from tick `origin`.
    pub(crate) fn from(clock: &Clock, track: TrackId, origin: i64) -> Result<Self, Error> {
        let (num, den) = clock.ticks_per_second().ok_or(Error::Input(track, InputError::Places))?.parts();
        // rounded once each: a part in 2^53 of a time
        Ok(Self { origin, rate: (num as f64, den as f64) })
    }

    /// The time of `tick` and `rest` of a tick after it. Whole ticks are subtracted first, so nothing is lost far from
    /// the clock's zero.
    pub(crate) fn at(self, tick: i64, rest: f64) -> f64 {
        let ticks = (i128::from(tick) - i128::from(self.origin)) as f64 + rest;
        ticks * self.rate.1 / self.rate.0
    }
}

/// What one step of a read did.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Step {
    /// Items it read.
    pub read: u64,
    /// Sealed items the next step finds; 0: the read has all there is now, and a run still written may bring more.
    pub ahead: u64,
}

/// How far a read of one track has come.
#[derive(Debug, Clone, Copy, Default)]
pub(crate) struct Place {
    /// The first item read; None before the first step that found one
    first: Option<u64>,
    /// The item the next step starts at
    next: u64,
    /// Items of the span past the limit, at the last step
    pub left: u64,
}

/// The items a step takes.
pub(crate) struct Taken {
    pub ordinals: Range<u64>,
    /// Items within the limit that later steps read
    ahead: u64,
}

impl Taken {
    /// What a step that read these did.
    pub(crate) fn step(&self) -> Step {
        Step { read: self.ordinals.end - self.ordinals.start, ahead: self.ahead }
    }
}

/// The next `items` sealed items of events track `input` from `place` on that start in `span`, or in all of it, within
/// the first `max` of them. `place` moves past them.
pub(crate) fn next<P: PieceSources + Sync>(
    reader: &ChainReader<P>,
    input: &EventsInput,
    (span, max): (Option<TickSpan>, usize),
    (place, items): (&mut Place, usize),
) -> Result<Taken, Error> {
    let sealed = reader.sealed_end(input.track)?.items;
    let reads = reader.event_reads(input.track)?;
    let first = reads.first_ordinal().unwrap_or(sealed);
    let (from, to) = match span {
        Some(span) => (reads.lower_bound(span.start().0)?, reads.lower_bound(span.end().0)?),
        None => (first, sealed),
    };
    let from = place.first.unwrap_or(from.max(first));
    let to = to.min(sealed).max(from);
    let end = to.min(from.saturating_add(max as u64));
    let start = if place.first.is_some() { place.next.min(end) } else { from };
    let stop = end.min(start.saturating_add(items as u64));
    if to > from {
        place.first = Some(from);
        place.next = stop;
    }
    place.left = to - end;
    Ok(Taken { ordinals: start..stop, ahead: end - stop })
}

/// Hands the items `taken` of `input` to `f` in order.
pub(crate) fn each<P: PieceSources + Sync>(
    reader: &ChainReader<P>,
    input: &EventsInput,
    taken: &Taken,
    mut f: impl FnMut(EventItem) -> Result<(), Error>,
) -> Result<(), Error> {
    for item in reader.event_reads(input.track)?.iter_items(taken.ordinals.clone()) {
        f(item?)?;
    }
    Ok(())
}
