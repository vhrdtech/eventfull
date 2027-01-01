//! Which number of an events track's items a histogram counts, read from the track in bounded batches as it grows,
//! and the events a range of values holds.

use core::ops::ControlFlow;

use eventfull_core::{RunId, TrackId};
use eventfull_store::{JoinedReads, LateSeen, StoreError};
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

/// The first tag of a late item: no run holds as many items of its own.
const LATE_TAG: u64 = 1 << 63;

/// The values of one quantity of an events track's items, each item named with it.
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
    /// The late items seen among them: one that comes before `next` has them read anew.
    seen: LateSeen,
    /// The late items read, by their run and ordinal: one's tag is [LATE_TAG] and its place here.
    late: Vec<(RunId, u64)>,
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
            seen: LateSeen::default(),
            late: Vec::new(),
            last_start: None,
            distribution: Distribution::default(),
        }
    }

    /// What it counts.
    pub fn quantity(&self) -> &Quantity {
        &self.quantity
    }

    /// The values read so far, each with a tag of its item: [Self::item] names it.
    pub fn distribution(&self) -> &Distribution {
        &self.distribution
    }

    /// The run and the ordinal there of the item of tag `tag`; None for a tag it gave no value.
    pub fn item(&self, tag: u64) -> Option<(RunId, u64)> {
        match tag.checked_sub(LATE_TAG) {
            None => Some((self.run, tag)),
            Some(at) => self.late.get(usize::try_from(at).ok()?).copied(),
        }
    }

    /// The items read so far: the place of the next one among all of its track, late ones in place.
    pub fn read_to(&self) -> u64 {
        self.next
    }

    /// Reads at most `items_max` items it has not read from `reads`, its track's; true once it has read every item
    /// there is. Items the track no longer holds at its start are skipped. Late items are read in their place in time;
    /// where one came before what was read, all is read anew.
    ///
    /// # Errors
    ///
    /// A read of the store failed; the items before it are kept and the next call reads on from there.
    pub fn catch_up(&mut self, reads: &JoinedReads<'_>, items_max: u64) -> Result<bool, StoreError> {
        if self.seen.changed_place(reads)?.is_some_and(|at| at < self.next) {
            (self.next, self.last_start) = (0, None);
            (self.distribution, self.late) = (Distribution::default(), Vec::new());
        }
        let first = reads.first().unwrap_or(0);
        if self.next < first {
            self.next = first;
            self.last_start = None;
        }
        let end = reads.end().min(self.next.saturating_add(items_max));
        let ordinals = self.next..end;
        let mut batch = Vec::new();
        let read = self.read(reads, ordinals, &mut batch);
        let named = if reads.has_late() { self.name(reads, &mut batch) } else { Ok(()) };
        self.distribution.extend(batch);
        read?;
        named?;
        Ok(self.next >= reads.end())
    }

    /// Puts the tags of the items in place of their places among all of the track.
    fn name(&mut self, reads: &JoinedReads<'_>, batch: &mut Vec<(f64, u64)>) -> Result<(), StoreError> {
        let mut done = 0;
        let mut named = Ok(());
        for (_, tag) in batch.iter_mut() {
            match reads.item(*tag) {
                Ok(Some((run, ordinal))) if run == self.run => *tag = ordinal,
                Ok(Some(item)) => {
                    *tag = LATE_TAG + self.late.len() as u64;
                    self.late.push(item);
                }
                Ok(None) => {}
                Err(e) => {
                    // the values before it stay, the next call reads on from it
                    (self.next, self.last_start, named) = (*tag, None, Err(e));
                    break;
                }
            }
            done += 1;
        }
        batch.truncate(done);
        named
    }

    /// Reads the values of items `ordinals` into `batch`, moving on past each item read, up to an error.
    fn read(&mut self, reads: &JoinedReads<'_>, ordinals: core::ops::Range<u64>, batch: &mut Vec<(f64, u64)>) -> Result<(), StoreError> {
        match &self.quantity {
            Quantity::Field(field) => {
                for item in reads.iter_items(ordinals)? {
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
        Highlight::of_items((self.run, self.track), self.distribution.tags_in(range).into_iter().filter_map(|t| self.item(t)))
    }
}
