//! The items of a span of an events track up to a limit, and their ticks as seconds.

use eventfull_core::{RunId, TrackId};
use eventfull_follow::{EventsInput, InputError, LateInput};
use eventfull_store::{EventItem, JoinedReads, JoinedRun, LateRead};
use eventfull_time::{Clock, Tick, TickSpan};

use crate::Error;

/// An item of a track: what a mark of a chart stands for.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct ItemAt {
    /// The run that holds it: the run read, or the backfill run of a late item.
    pub run: RunId,
    /// The item's track.
    pub track: TrackId,
    /// The item's number in the track of its run.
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

    /// The same clock counted from tick `origin`.
    pub(crate) fn since(self, origin: i64) -> Self {
        Self { origin, ..self }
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
    /// Items the next step finds; 0: the read has all there is now, and a run still written may bring more.
    pub ahead: u64,
}

impl Step {
    /// Whether a next step at once finds more: not where what is ahead is still on its way from another PC.
    pub(crate) fn goes_on(self) -> bool {
        self.ahead > 0 && self.read > 0
    }
}

/// How far a read of one track has come: the run's own items in order, then the late ones as they came.
#[derive(Debug)]
pub(crate) struct Place {
    late: LateInput,
    /// The first item read; None before the first step that found one
    first: Option<u64>,
    /// The item the next step starts at
    next: u64,
    /// Items of the span past the limit, at the last step
    left: u64,
    /// The start of the first of them
    past: Option<i64>,
    /// Late items of the span left out for the limit
    late_left: u64,
    /// Whether a late item was handed out
    has_late: bool,
    /// Late items on their way from another PC, at the last step
    away: u64,
}

impl Place {
    pub(crate) fn new(run: &JoinedRun, track: TrackId) -> Self {
        Self {
            late: LateInput::after((run.id(), track)),
            first: None,
            next: 0,
            left: 0,
            past: None,
            late_left: 0,
            has_late: false,
            away: 0,
        }
    }

    /// Items of the span past the limit.
    pub(crate) fn left(&self) -> u64 {
        self.left + self.late_left
    }

    /// Late items that do not read, did not arrive yet, or are too many to sort.
    pub(crate) fn unread(&self) -> u64 {
        self.late.left() + self.away
    }

    /// Whether late item `item`, which starts at `start`, lies past the limit. The run's own are read up to it.
    pub(crate) fn is_past(&self, start: i64, item: ItemAt) -> bool {
        item.run != self.late.run() && self.past.is_some_and(|past| start >= past)
    }

    /// Where a row of `item` belongs: by start, the run's own items before the late ones that start with them.
    pub(crate) fn order(&self, start: i64, item: ItemAt) -> (i64, bool, ItemAt) {
        (start, item.run != self.late.run(), item)
    }

    /// Puts `rows`, which `sort` sorts and of which `at` gives the start and the item, in order again once late items came
    /// among them, and leaves out those past the limit.
    pub(crate) fn settle<R>(
        &mut self,
        rows: &mut Vec<R>,
        max: usize,
        sort: impl FnOnce(&Self, &mut Vec<R>),
        at: impl Fn(&R) -> (i64, ItemAt),
    ) {
        if !self.has_late {
            return;
        }
        sort(self, rows);
        let before = rows.len();
        rows.retain(|row| {
            let (start, item) = at(row);
            !self.is_past(start, item)
        });
        rows.truncate(max);
        self.late_left += (before - rows.len()) as u64;
    }

    /// Hands the next `items` items of `input` that start in `span`, or in all of it, to `f` with the run and the number
    /// each has: the run's own up to the first `max` of them, then the late ones, which come in no order. A late item past
    /// the last of the run's own within the limit is left out as well.
    pub(crate) fn step(
        &mut self,
        (run, input): (&JoinedRun, &EventsInput),
        (span, max): (Option<TickSpan>, usize),
        items: usize,
        mut f: impl FnMut(ItemAt, EventItem) -> Result<(), Error>,
    ) -> Result<Step, Error> {
        let (track, id) = (input.track, run.id());
        let chain = run.run().chain_of(track);
        let sealed = chain.sealed_end(track)?.items;
        let reads = JoinedReads::new(id, chain.event_reads(track)?, None);
        let first = reads.first().unwrap_or(sealed);
        let (from, to) = match span {
            Some(span) => (reads.lower_bound(span.start().0)?, reads.lower_bound(span.end().0)?),
            None => (first, sealed),
        };
        let from = self.first.unwrap_or(from.max(first));
        let to = to.min(sealed).max(from);
        let end = to.min(from.saturating_add(max as u64));
        let start = if self.first.is_some() { self.next.min(end) } else { from };
        let stop = end.min(start.saturating_add(items as u64));
        if to > from {
            self.first = Some(from);
            self.next = stop;
        }
        self.left = to - end;
        self.past = if self.left > 0 { reads.start(end)? } else { None };
        for item in reads.iter_items(start..stop)? {
            let item = item?;
            f(ItemAt { run: id, track, ordinal: item.ordinal }, item)?;
        }
        let own = Step { read: stop - start, ahead: end - stop };
        let room = (items as u64).saturating_sub(own.read);
        let late = run.late(track, LateRead::Whole)?;
        self.away = late.as_ref().map_or(0, |l| l.unread());
        if own.ahead > 0 || room == 0 {
            let waiting = late.map_or(0, |l| self.late.waiting(&l));
            return Ok(Step { ahead: own.ahead + waiting, ..own });
        }
        let past = self.past;
        let (mut read, mut left_out, mut has_late) = (0, 0, false);
        let ahead = self.late.take(late, reads, room, |(run, ordinal), item| {
            read += 1;
            if span.is_some_and(|s| !s.contains(Tick(item.start))) {
                return Ok(());
            }
            if past.is_some_and(|past| item.start >= past) {
                left_out += 1;
                return Ok(());
            }
            has_late = true;
            f(ItemAt { run, track, ordinal }, item)
        })?;
        self.late_left += left_out;
        self.has_late |= has_late;
        Ok(Step { read: own.read + read, ahead })
    }
}
