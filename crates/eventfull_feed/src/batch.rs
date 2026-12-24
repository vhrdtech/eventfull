//! What a feed gives: items, and what is said of them.

use std::ops::Range;

use eventfull_feed_api::{EndOwned, Gap, Late, Mark};
use ww_tape::{DescribeOwned, ItemNum, SampleShape, SeriesGrid, TrackNum};

use crate::values::SampleValues;

/// One thing a feed says, in the order it was sent.
#[derive(Debug, Clone, PartialEq)]
pub enum News {
    /// A definition: a clock, a map, a type or a track. Those of an attach come again after a resume.
    Define(Box<DescribeOwned>),
    /// Items of an events track.
    Events(EventBatch),
    /// Samples of a series track.
    Samples(SampleBatch),
    /// Items that do not come.
    Gap(Gap),
    /// A track is complete up to a time.
    Mark(Mark),
    /// More items came too late for a track than were said before.
    Late(Late),
    /// A track has ended.
    End(EndOwned),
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

    /// Items `range`; None when there are not as many, or a column is shorter than the others.
    pub fn part(&self, range: Range<usize>) -> Option<Self> {
        let bytes = |lengths: &[u32]| lengths.iter().try_fold(0_usize, |sum, len| sum.checked_add(usize::try_from(*len).ok()?));
        let lengths = self.lengths.get(range.clone())?;
        let from = bytes(self.lengths.get(..range.start)?)?;
        let payload = from..from.checked_add(bytes(lengths)?)?;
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
}
