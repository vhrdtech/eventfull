//! What a pipeline gets.

use std::cell::RefCell;
use std::ops::Range;

use eventfull_feed::{EventBatch, FeedSample, SampleBatch};
use eventfull_feed_api::GapCause;
use eventfull_time::Tick;
use ww_tape::{ItemNum, Magnitude, Ratio64, SampleShape, TrackNum};

use crate::{Item, Port, Result, failed};

/// The most items of one batch.
pub const EVENTS_MAX: usize = 256;
/// The most samples of one batch, each of all channels.
pub const SAMPLES_MAX: usize = 1 << 16;

/// The items that did not read as their type.
#[derive(Debug, Default)]
pub(crate) struct Refusals {
    pub count: u64,
    pub last: Option<String>,
}

/// Items of a track, one after the other in order of their start.
#[derive(Debug, Clone, Copy)]
pub struct Events<'a> {
    track: TrackNum,
    first_item: ItemNum,
    starts: &'a [i64],
    ends: &'a [i64],
    flags: &'a [u32],
    lengths: &'a [u32],
    payload: &'a [u8],
    refusals: &'a RefCell<Refusals>,
}

/// One item of a track.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Event<T> {
    /// Where it starts, in ticks of the track's clock.
    pub start: Tick,
    /// Where it ends: its start for an instant.
    pub end: Tick,
    /// Its flags, 0 in a track without flags.
    pub flags: u32,
    /// Its number in the track.
    pub number: ItemNum,
    /// What it says.
    pub value: T,
}

impl<'a> Events<'a> {
    /// Items `range` of `batch`, whose payloads begin at byte `payload_from`, and where those of the next item begin. None
    /// for a batch that contradicts itself.
    pub(crate) fn of(
        batch: &'a EventBatch,
        range: Range<usize>,
        payload_from: usize,
        refusals: &'a RefCell<Refusals>,
    ) -> Option<(Self, usize)> {
        let items = &batch.items;
        let lengths = items.lengths.get(range.clone())?;
        let bytes = lengths.iter().try_fold(0_usize, |sum, len| sum.checked_add(usize::try_from(*len).ok()?))?;
        let payload_to = payload_from.checked_add(bytes)?;
        let events = Self {
            track: batch.track,
            first_item: batch.first_item.checked_add(u64::try_from(range.start).ok()?)?,
            starts: items.starts.get(range.clone())?,
            ends: items.ends.get(range.clone())?,
            flags: items.flags.get(range)?,
            lengths,
            payload: items.payload.get(payload_from..payload_to)?,
            refusals,
        };
        Some((events, payload_to))
    }

    /// The track, where an input takes several.
    pub fn track(&self) -> TrackNum {
        self.track
    }

    /// How many items.
    pub fn len(&self) -> usize {
        self.starts.len()
    }

    /// Whether there are none, which is never so in a batch.
    pub fn is_empty(&self) -> bool {
        self.starts.is_empty()
    }

    /// The items as `T`. One that does not read as `T` is counted in the job's status and left out.
    pub fn read<T: Item>(self) -> impl Iterator<Item = Event<T>> + use<'a, T> {
        self.bytes().filter_map(move |event| match T::from_ww_bytes_owned(event.value) {
            Ok(value) => {
                let Event { start, end, flags, number, .. } = event;
                Some(Event { start, end, flags, number, value })
            }
            Err(error) => {
                self.refuse(format!("Item {} is no {}: {error:?}.", event.number.get(), T::ty().name));
                None
            }
        })
    }

    /// Counts an item as refused for `reason`, a sentence.
    pub fn refuse(&self, reason: String) {
        let mut refusals = self.refusals.borrow_mut();
        refusals.count = refusals.count.saturating_add(1);
        refusals.last = Some(reason);
    }

    /// The items as bytes.
    pub fn bytes(self) -> impl Iterator<Item = Event<&'a [u8]>> + use<'a> {
        let mut rest = self.payload;
        let rows = self.starts.iter().zip(self.ends).zip(self.flags).zip(self.lengths);
        (self.first_item.get()..).zip(rows).map_while(move |(number, (((start, end), flags), len))| {
            let (value, later) = rest.split_at_checked(usize::try_from(*len).ok()?)?;
            rest = later;
            Some(Event {
                start: Tick(*start),
                end: Tick(*end),
                flags: *flags,
                number: ItemNum::new(number),
                value,
            })
        })
    }
}

/// Samples of a track, one after the other without a break in time.
#[derive(Debug, Clone, Copy)]
pub struct Samples<'a> {
    batch: &'a SampleBatch,
    period: Ratio64,
    from: usize,
    len: usize,
}

impl<'a> Samples<'a> {
    pub(crate) fn of(batch: &'a SampleBatch, period: Ratio64, range: &Range<usize>) -> Self {
        Self { batch, period, from: range.start, len: range.len() }
    }

    /// The track, where an input takes several.
    pub fn track(&self) -> TrackNum {
        self.batch.track
    }

    /// How many samples, each of all channels.
    pub fn len(&self) -> usize {
        self.len
    }

    /// Whether there are none, which is never so in a batch.
    pub fn is_empty(&self) -> bool {
        self.len == 0
    }

    /// The element and the channels.
    pub fn shape(&self) -> SampleShape {
        self.batch.shape
    }

    /// What a stored number is worth in the unit of the track.
    pub fn scale(&self) -> Magnitude {
        self.batch.grid.scale
    }

    /// The number of sample `at` in its track. Several inputs of one rate are told apart from batch to batch by it.
    pub fn number(&self, at: usize) -> Option<ItemNum> {
        let at = u64::try_from(self.from.checked_add(at)?).ok()?;
        self.batch.first_item.checked_add(at)
    }

    /// The tick of sample `at`, rounded down; also of samples after the last, on the same grid.
    ///
    /// # Errors
    ///
    /// The time is past the last tick there is.
    pub fn tick(&self, at: usize) -> Result<Tick> {
        let tick = self.number(at).and_then(|number| self.batch.grid.tick(self.period, number));
        tick.map(Tick).ok_or_else(|| failed("The samples are past the last tick of their clock."))
    }

    /// The numbers as they are stored, the channels interleaved, a complex number as its two parts.
    ///
    /// # Errors
    ///
    /// They are not of type `T`.
    pub fn values<T: FeedSample>(&self) -> Result<&'a [T]> {
        let lanes = self.batch.shape.lanes().and_then(|lanes| usize::try_from(lanes).ok()).unwrap_or(0);
        let range = self.from.saturating_mul(lanes)..self.from.saturating_add(self.len).saturating_mul(lanes);
        let all = self.batch.values.get::<T>();
        all.and_then(|values| values.get(range))
            .ok_or_else(|| failed(format!("The samples are {:?}, not {:?}.", self.batch.values.scalar(), T::SCALAR)))
    }
}

/// Something of an input that is missing.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Gap {
    /// The input.
    pub from: Port,
    /// The track.
    pub track: TrackNum,
    /// How many items are missing; none where nobody knows.
    pub items: Option<u64>,
    /// Why.
    pub cause: Cause,
}

/// Why something is missing.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum Cause {
    /// Items did not come.
    Lost(GapCause),
    /// The time of the samples makes a step: the recording paused.
    Break,
    /// Another recording of the same track begins, or the work goes on after a crash.
    Restarted,
}
