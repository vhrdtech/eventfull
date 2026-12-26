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

/// The items a read takes.
pub(crate) struct Taken {
    pub ordinals: Range<u64>,
    /// Items of the span past the limit
    pub left: u64,
}

/// The sealed items of events track `input` that start in `span`, or all, the first `max` of them.
pub(crate) fn within<P: PieceSources + Sync>(
    reader: &ChainReader<P>,
    input: &EventsInput,
    span: Option<TickSpan>,
    max: usize,
) -> Result<Taken, Error> {
    let sealed = reader.sealed_end(input.track)?.items;
    let reads = reader.event_reads(input.track)?;
    let first = reads.first_ordinal().unwrap_or(sealed);
    let (from, to) = match span {
        Some(span) => (reads.lower_bound(span.start().0)?, reads.lower_bound(span.end().0)?),
        None => (first, sealed),
    };
    let from = from.max(first);
    let to = to.min(sealed).max(from);
    let end = to.min(from.saturating_add(max as u64));
    Ok(Taken { ordinals: from..end, left: to - end })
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
