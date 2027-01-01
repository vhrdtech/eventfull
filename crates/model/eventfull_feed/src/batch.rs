//! What a feed gives: items, and what is said of them.

use std::ops::Range;

use eventfull_feed_api::{EndOwned, Gap, Late, Limits, Mark};
use exact_units::Bytes;
use ww_tape::{DescribeOwned, ItemNum, SampleShape, SeriesGrid, TrackNum};

use crate::error::Wrong;
use crate::flags::SampleFlags;
use crate::form::{TrackForm, TrackShape};
use crate::levels::LevelsBatch;
use crate::receiver::check;
use crate::values::SampleValues;

/// One thing a feed says, in the order it was sent.
#[derive(Debug, Clone, PartialEq)]
pub enum News {
    /// A definition: a clock, a map, a type or a track. Those of an attach come again after a resume.
    Define(Box<DescribeOwned>),
    /// The run that the track came from is over for this feed: the attach names another run for the track, or none. What
    /// follows under its number is another track from its beginning, also where its definition is the same.
    Restart(TrackNum),
    /// Items of an events track.
    Events(EventBatch),
    /// Samples of a series track.
    Samples(SampleBatch),
    /// What a bank of digital signals does over a stretch of time.
    Levels(LevelsBatch),
    /// Items that do not come.
    Gap(Gap),
    /// A track is complete up to a time.
    Mark(Mark),
    /// More items came too late for a track than were said before. It says the total by now, not what was added.
    Late(Late),
    /// A track has ended.
    End(EndOwned),
}

impl News {
    /// How many items, samples or changes it brings.
    pub fn items_len(&self) -> u64 {
        let count = match self {
            Self::Events(batch) => batch.items.len(),
            Self::Samples(batch) => batch.len(),
            Self::Levels(batch) => batch.len(),
            _ => 0,
        };
        u64::try_from(count).unwrap_or(u64::MAX)
    }

    /// About the bytes that it takes in memory, for one who keeps a bounded number of them.
    pub fn size(&self) -> Bytes<u64> {
        let more = match self {
            Self::Events(batch) => batch.items.size(),
            Self::Samples(batch) => batch.values.size(),
            Self::Levels(batch) => batch.size(),
            Self::Define(definition) => match definition.as_ref() {
                DescribeOwned::Bundle { bytes, .. } => bytes.len(),
                _ => 0,
            },
            _ => 0,
        };
        Bytes::new(u64::try_from(size_of::<Self>().saturating_add(more)).unwrap_or(u64::MAX))
    }

    /// The items of `chunk` from `from` on: a sealed chunk of the track of `form`, as a store holds it. The chunk is not
    /// trusted.
    pub fn of_chunk(form: &TrackForm, from: ItemNum, chunk: &[u8]) -> Result<Self, Wrong> {
        let whole = check::whole(chunk)?;
        let read = whole.chunk().ok_or(Wrong::Mismatch("a chunk of items"))?;
        let head = read.head();
        if head.track_id != form.id {
            return Err(Wrong::Mismatch("the track asked for"));
        }
        let items = check::items(&read, form, &Limits::DEFAULT)?;
        if from < head.first_item || from >= items.next_item {
            return Err(Wrong::Mismatch("the items asked for"));
        }
        // below the count of the chunk, 32 bits
        let skip = usize::try_from(from.get() - head.first_item.get()).unwrap_or(usize::MAX);
        if skip == 0 {
            return Ok(items.news);
        }
        let short = Wrong::Mismatch("the count of its columns");
        match items.news {
            Self::Events(batch) => {
                let items = batch.items.part(skip..batch.items.len()).ok_or(short)?;
                Ok(Self::Events(EventBatch { first_item: from, items, ..batch }))
            }
            Self::Samples(batch) => {
                let TrackShape::Series { period, .. } = &form.shape else {
                    return Err(short);
                };
                let first_tick = batch.grid.tick(*period, from).ok_or(Wrong::Order)?;
                batch.part(skip..batch.len(), first_tick).map(Self::Samples).ok_or(short)
            }
            other => Ok(other),
        }
    }

    /// The track it is about; None for a definition.
    pub fn track(&self) -> Option<TrackNum> {
        match self {
            Self::Define(_) => None,
            Self::Restart(track) => Some(*track),
            Self::Events(batch) => Some(batch.track),
            Self::Samples(batch) => Some(batch.track),
            Self::Levels(batch) => Some(batch.track),
            Self::Gap(gap) => Some(gap.track),
            Self::Mark(mark) => Some(mark.track),
            Self::Late(late) => Some(late.track),
            Self::End(end) => Some(end.track),
        }
    }
}

/// Items of an events track, one after the other.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EventBatch {
    /// The track.
    pub track: TrackNum,
    /// The number of the first item.
    pub first_item: ItemNum,
    /// The items, never none.
    pub items: EventItems,
}

/// The bytes of an event without its payload and its relations: start and end of 8, flags and length of 4.
pub(crate) const EVENT_COLUMNS: usize = 24;

/// The sum of `lengths`; None past the last number.
fn bytes(lengths: &[u32]) -> Option<usize> {
    lengths.iter().try_fold(0_usize, |sum, len| sum.checked_add(usize::try_from(*len).ok()?))
}

/// Items of an events track by columns, in order of start.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct EventItems {
    /// The start of each, in ticks of the track's clock.
    pub starts: Vec<i64>,
    /// The end of each: its start for an instant.
    pub ends: Vec<i64>,
    /// The flags of each, 0 in a track without flags.
    pub flags: Vec<u32>,
    /// The payloads, one after the other.
    pub payload: Vec<u8>,
    /// The bytes of each payload.
    pub lengths: Vec<u32>,
    /// For each relation of the track that keeps values, in the order of the definition: the value of each item.
    pub relations: Vec<Vec<u64>>,
}

impl EventItems {
    /// How many items.
    pub fn len(&self) -> usize {
        self.starts.len()
    }

    /// Whether there are none.
    pub fn is_empty(&self) -> bool {
        self.starts.is_empty()
    }

    /// Drops the items and keeps the columns.
    pub(crate) fn clear(&mut self) {
        let Self { starts, ends, flags, payload, lengths, relations } = self;
        starts.clear();
        ends.clear();
        flags.clear();
        payload.clear();
        lengths.clear();
        relations.iter_mut().for_each(Vec::clear);
    }

    /// Items `range`; None when there are not as many, or a column is shorter than the others.
    pub fn part(&self, range: Range<usize>) -> Option<Self> {
        let payload_from = bytes(self.lengths.get(..range.start)?)?;
        self.part_from(range, payload_from)
    }

    /// Items `range`, whose payloads start at byte `payload_from`: [part](Self::part) for one who goes through the
    /// items and knows where the last part ended.
    pub(crate) fn part_from(&self, range: Range<usize>, payload_from: usize) -> Option<Self> {
        let lengths = self.lengths.get(range.clone())?;
        let payload = payload_from..payload_from.checked_add(bytes(lengths)?)?;
        let relations: Option<Vec<Vec<u64>>> = self.relations.iter().map(|r| r.get(range.clone()).map(<[u64]>::to_vec)).collect();
        Some(Self {
            starts: self.starts.get(range.clone())?.to_vec(),
            ends: self.ends.get(range.clone())?.to_vec(),
            flags: self.flags.get(range)?.to_vec(),
            payload: self.payload.get(payload)?.to_vec(),
            lengths: lengths.to_vec(),
            relations: relations?,
        })
    }

    /// Whether every column holds as many items as the others, and the payloads are as long as they say.
    pub fn is_even(&self) -> bool {
        let count = self.len();
        [self.ends.len(), self.flags.len(), self.lengths.len()].iter().all(|n| *n == count)
            && self.relations.iter().all(|r| r.len() == count)
            && bytes(&self.lengths) == Some(self.payload.len())
    }

    /// The bytes that its columns take.
    pub(crate) fn size(&self) -> usize {
        let columns = EVENT_COLUMNS.saturating_add(self.relations.len().saturating_mul(size_of::<u64>()));
        self.len().saturating_mul(columns).saturating_add(self.payload.len())
    }

    /// The payloads in order.
    pub fn payloads(&self) -> impl Iterator<Item = &[u8]> {
        let mut rest = self.payload.as_slice();
        self.lengths.iter().map_while(move |len| {
            let (now, later) = rest.split_at_checked(usize::try_from(*len).ok()?)?;
            rest = later;
            Some(now)
        })
    }
}

/// Samples of a series track, one after the other on one time grid.
#[derive(Debug, Clone, PartialEq)]
pub struct SampleBatch {
    /// The track.
    pub track: TrackNum,
    /// The number of the first sample.
    pub first_item: ItemNum,
    /// The tick of the first sample.
    pub first_tick: i64,
    /// The time grid and the scale they are on. Another grid than the batch before starts a new stretch.
    pub grid: SeriesGrid,
    /// The element and the channels.
    pub shape: SampleShape,
    /// The numbers, whole samples, never none.
    pub values: SampleValues,
    /// The flags of the samples, counted from the first of the batch.
    pub flags: SampleFlags,
}

impl SampleBatch {
    /// How many samples, each of all channels.
    pub fn len(&self) -> usize {
        self.values.len().checked_div(self.lanes()).unwrap_or(0)
    }

    /// Whether there are none.
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// Whether the numbers are whole samples, and no flags are past the last one.
    pub fn is_even(&self) -> bool {
        self.lanes() > 0 && self.values.len().is_multiple_of(self.lanes()) && self.flags.end() <= self.len()
    }

    /// Samples `range`, the first of them at `first_tick`; None when there are not as many.
    pub fn part(&self, range: Range<usize>, first_tick: i64) -> Option<Self> {
        let lanes = self.lanes();
        let numbers = range.start.checked_mul(lanes)?..range.end.checked_mul(lanes)?;
        Some(Self {
            first_item: self.first_item.checked_add(u64::try_from(range.start).ok()?)?,
            first_tick,
            values: self.values.part(numbers)?,
            flags: self.flags.part(range),
            ..*self
        })
    }

    /// The numbers of one sample; 0 for a shape without a size.
    pub(crate) fn lanes(&self) -> usize {
        self.shape.lanes().and_then(|n| usize::try_from(n).ok()).unwrap_or(0)
    }
}
