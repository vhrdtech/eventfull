//! What an author writes with.

use std::task::{Context, Poll};

use eventfull_feed_api::{Gap, HowOwned, Late};
use eventfull_time::Tick;
use ww_tape::{DescribeOwned, Magnitude, TrackNum};

use crate::batch::EventItems;
use crate::values::{FeedSample, SampleValues, with_values};

/// One item of an events track.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct EventRef<'a> {
    /// Where it starts.
    pub start: Tick,
    /// Where it ends: its start for an instant.
    pub end: Tick,
    /// Its flags, 0 in a track without flags.
    pub flags: u32,
    /// Its payload.
    pub payload: &'a [u8],
    /// Its value of each relation of the track that keeps values, in the order of the definition.
    pub relations: &'a [u64],
}

/// Takes the items of some tracks: into a feed, or into a store in the same program.
///
/// Items are numbered by their order. A track is defined before its first item, and its clock and types before it.
pub trait WriteItems {
    /// Why it cannot go on.
    type Error;

    /// Ready when more can be written. A writer without room takes no items until then, so no memory grows.
    fn poll_room(&mut self, cx: &mut Context<'_>) -> Poll<Result<(), Self::Error>>;

    /// Defines a clock, a map, a type or a track. The same definition again changes nothing.
    fn define(&mut self, definition: &DescribeOwned) -> Result<(), Self::Error>;

    /// Writes one item of an events track, which starts at or after the one before.
    fn push(&mut self, track: TrackNum, item: EventRef<'_>) -> Result<(), Self::Error>;

    /// Starts a stretch of samples: the next one is at `tick`, a stored number is worth `scale`. Called before the first
    /// sample of a track, and again after a break in time or a change of the scale.
    fn start_samples(&mut self, track: TrackNum, tick: Tick, scale: Magnitude) -> Result<(), Self::Error>;

    /// Writes whole samples of a series track, the channels interleaved.
    fn push_samples<T: FeedSample>(&mut self, track: TrackNum, values: &[T]) -> Result<(), Self::Error>;

    /// Says that items are left out here.
    fn gap(&mut self, gap: Gap) -> Result<(), Self::Error>;

    /// Says that every item of the track that starts before `until` has been written.
    fn mark(&mut self, track: TrackNum, until: Tick) -> Result<(), Self::Error>;

    /// Says how many items came too late for the track by now. They are not written.
    fn late(&mut self, late: Late) -> Result<(), Self::Error>;

    /// Ends the track.
    fn end(&mut self, track: TrackNum, how: &HowOwned) -> Result<(), Self::Error>;

    /// Writes `items` of an events track. Columns of different lengths end at the shortest.
    fn push_items(&mut self, track: TrackNum, items: &EventItems) -> Result<(), Self::Error> {
        let mut relations = Vec::with_capacity(items.relations.len());
        let times = items.starts.iter().zip(&items.ends).zip(&items.flags);
        for (i, (((start, end), flags), payload)) in times.zip(items.payloads()).enumerate() {
            relations.clear();
            relations.extend(items.relations.iter().filter_map(|r| r.get(i)));
            let item = EventRef {
                start: Tick(*start),
                end: Tick(*end),
                flags: *flags,
                payload,
                relations: &relations,
            };
            self.push(track, item)?;
        }
        Ok(())
    }

    /// [push_samples](Self::push_samples) of values of any type.
    fn push_values(&mut self, track: TrackNum, values: &SampleValues) -> Result<(), Self::Error> {
        with_values!(values, v => self.push_samples(track, v))
    }
}
