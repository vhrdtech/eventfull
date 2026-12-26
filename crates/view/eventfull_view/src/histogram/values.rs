//! Which number of an events track's items a histogram counts, read from the track in bounded batches as it grows,
//! and the events a range of values holds.

use core::ops::ControlFlow;

use eventfull_core::{RunId, TrackId};
use eventfull_store::{EventReads, StoreError};
use eventfull_time::{Clock, FloatSecs};

use super::{Distribution, Range};
use crate::Highlight;
use crate::decode::{NumberField, TrackDecoder};
use crate::series::DisplayUnit;

/// What a histogram counts of each item of an events track.
#[derive(Clone, Debug, PartialEq)]
pub enum Quantity {
    /// A number the item carries, as its track's decoder lists it ([TrackDecoder::numbers]): a burst's energy, a
    /// decoded frame's length. An item without it is left out.
    Field(NumberField),
    /// The item's duration in seconds, its end minus its start: 0 for an instant.
    Duration,
    /// The seconds from the previous item's start to the item's: the time between arrivals. The first item has none.
    Gap,
}

impl Quantity {
    /// Its name for a person.
    pub fn name(&self) -> &str {
        match self {
            Self::Field(f) => f.name(),
            Self::Duration => "duration",
            Self::Gap => "gap",
        }
    }

    /// Its unit.
    pub fn unit(&self) -> DisplayUnit<'_> {
        match self {
            Self::Field(f) => f.unit(),
            Self::Duration | Self::Gap => DisplayUnit::new("s", None),
        }
    }
}

/// The values of one quantity of an events track's items, the ordinal of each kept with it.
///
/// [Self::catch_up] reads the items it has not read yet, at most a given number a call, so a host reads a long or
/// growing track a frame's share at a time.
#[derive(Debug, Clone)]
pub struct TrackValues {
    run: RunId,
    track: TrackId,
    quantity: Quantity,
    decoder: TrackDecoder,
    tick: Option<FloatSecs>,
    /// The next item to read.
    next: u64,
    /// The start of the item before `next`, for a gap.
    last_start: Option<i64>,
    distribution: Distribution,
}

impl TrackValues {
    /// The values of `quantity` of track `track` of run `run`, none read yet: its items decoded by `decoder`, their
    /// times counted by `clock`.
    pub fn new((run, track): (RunId, TrackId), quantity: Quantity, decoder: TrackDecoder, clock: &Clock) -> Self {
        Self {
            run,
            track,
            quantity,
            decoder,
            tick: clock.ticks_per_second().map(|rate| {
                let (per, seconds) = rate.parts();
                FloatSecs::of(seconds as f64 / per as f64)
            }),
            next: 0,
            last_start: None,
            distribution: Distribution::default(),
        }
    }

    /// What it counts.
    pub fn quantity(&self) -> &Quantity {
        &self.quantity
    }

    /// The values read so far, each tagged with its item's ordinal.
    pub fn distribution(&self) -> &Distribution {
        &self.distribution
    }

    /// The items read so far: the ordinal of the next one.
    pub fn read_to(&self) -> u64 {
        self.next
    }

    /// Reads at most `items_max` items it has not read from `reads`, its track's; true once it has read every item
    /// there is. Items the track no longer holds at its start are skipped.
    ///
    /// # Errors
    ///
    /// A read of the store failed; the items before it are kept and the next call reads on from there.
    pub fn catch_up(&mut self, reads: &EventReads, items_max: u64) -> Result<bool, StoreError> {
        let first = reads.first_ordinal().unwrap_or(0);
        if self.next < first {
            self.next = first;
            self.last_start = None;
        }
        let end = reads.end_ordinal().min(self.next.saturating_add(items_max));
        let ordinals = self.next..end;
        let mut batch = Vec::new();
        let read = self.read(reads, ordinals, &mut batch);
        self.distribution.extend(batch);
        read?;
        Ok(self.next >= reads.end_ordinal())
    }

    /// Reads the values of items `ordinals` into `batch`, moving on past each item read, up to an error.
    fn read(&mut self, reads: &EventReads, ordinals: core::ops::Range<u64>, batch: &mut Vec<(f64, u64)>) -> Result<(), StoreError> {
        match &self.quantity {
            Quantity::Field(field) => {
                for item in reads.iter_items(ordinals) {
                    let item = item?;
                    if let Some(v) = self.decoder.number(&item.payload, item.flags, &field.path) {
                        batch.push((v, item.ordinal));
                    }
                    self.next = item.ordinal + 1;
                }
            }
            Quantity::Duration | Quantity::Gap => {
                let gap = self.quantity == Quantity::Gap;
                let tick = self.tick.map(FloatSecs::get);
                let (mut next, mut last) = (self.next, self.last_start);
                reads.scan(ordinals, false, |b| {
                    for (k, (&start, &end)) in b.starts.iter().zip(b.ends).enumerate() {
                        let ticks = if gap { last.map(|l| start - l) } else { Some(end - start) };
                        batch.extend(ticks.zip(tick).map(|(t, tick)| (t as f64 * tick, b.first + k as u64)));
                        last = Some(start);
                    }
                    next = b.first + b.starts.len() as u64;
                    ControlFlow::Continue(())
                })?;
                (self.next, self.last_start) = (next, last);
            }
        }
        Ok(())
    }

    /// The items whose values lie in `range`, as a highlight for linked views.
    pub fn highlight(&self, range: Range) -> Highlight {
        Highlight::new((self.run, self.track), self.distribution.tags_in(range))
    }
}
