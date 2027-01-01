//! What an author writes with.

use std::task::{Context, Poll};

use eventfull_feed_api::{Gap, HowOwned, Late};
use eventfull_time::Tick;
use ww_tape::{DescribeOwned, ItemNum, SeriesGrid, TrackNum};

use crate::batch::{EventItems, SampleBatch};
use crate::levels::LevelsBatch;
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

    /// Defines a clock, a map, a type or a track. The same definition again changes nothing. A map between the same two
    /// clocks as one before replaces it. A track may come at any time, also after a mark of another track of its clock.
    fn define(&mut self, definition: &DescribeOwned) -> Result<(), Self::Error>;

    /// Says that the run which the track came from is over ([News::Restart](crate::News::Restart)). What follows under its
    /// number is another track from its beginning, which is defined and begun anew, also where its definition is the same.
    fn restart(&mut self, track: TrackNum) -> Result<(), Self::Error>;

    /// Says that the first item of the track has number `first_item` where it comes from. Called at most once, before the
    /// first item, gap or end of the track; without it the first item has number 0.
    ///
    /// Answers the number the item gets here. A writer that keeps the numbers of its source answers the same one, a writer
    /// that counts its own items the number of its next item. The numbers of gaps and grids are those of the writer.
    fn begin_track(&mut self, track: TrackNum, first_item: ItemNum) -> Result<ItemNum, Self::Error>;

    /// Writes one item of an events track, which starts at or after the one before.
    fn push(&mut self, track: TrackNum, item: EventRef<'_>) -> Result<(), Self::Error>;

    /// Starts a stretch of samples on `grid`: a sample is at the tick the grid gives its number, a stored number is worth
    /// the scale of the grid. Called before the first sample of a track, after each gap, and at a break in time or a change
    /// of the scale. The grid begins at or before the next item; the same grid with another scale is no break.
    ///
    /// A grid begins at a whole tick. Where a copy starts inside a period that is no whole number of ticks, its times may
    /// be less than one tick off those of the source.
    fn start_samples(&mut self, track: TrackNum, grid: SeriesGrid) -> Result<(), Self::Error>;

    /// Writes whole samples of a series track, the channels interleaved, each with the flags `flags`, 0 for none.
    fn push_flagged<T: FeedSample>(&mut self, track: TrackNum, values: &[T], flags: u32) -> Result<(), Self::Error>;

    /// Writes what a bank of digital signals does over a stretch of time. It starts where the bank is known up to, by the last
    /// batch or mark, and later only behind a gap or at the beginning. Nothing in it happens at its end or after it.
    fn push_levels(&mut self, batch: &LevelsBatch) -> Result<(), Self::Error>;

    /// Says that items are left out here. Of a bank it counts none, and its levels are unknown until the next batch.
    fn gap(&mut self, gap: Gap) -> Result<(), Self::Error>;

    /// Says that every item of the track that starts before `until` has been written. The levels of a bank hold up to there.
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

    /// [push_flagged](Self::push_flagged) of samples without flags.
    fn push_samples<T: FeedSample>(&mut self, track: TrackNum, values: &[T]) -> Result<(), Self::Error> {
        self.push_flagged(track, values, 0)
    }

    /// Writes the samples of `batch`, each with its flags: those that follow each other with the same flags at once.
    fn push_batch(&mut self, batch: &SampleBatch) -> Result<(), Self::Error> {
        if batch.flags.is_empty() || batch.is_empty() {
            return self.push_values(batch.track, &batch.values);
        }
        with_values!(&batch.values, v => self.push_spans(batch, v))
    }

    /// Writes `values`, those of `batch`, a call for each span of one value of the flags.
    fn push_spans<T: FeedSample>(&mut self, batch: &SampleBatch, values: &[T]) -> Result<(), Self::Error> {
        let (count, lanes) = (batch.len(), batch.lanes());
        for (samples, flags) in batch.flags.spans(count) {
            // a part of a sample goes with the last ones, for the writer to refuse
            let end = if samples.end == count {
                values.len()
            } else {
                samples.end.saturating_mul(lanes)
            };
            let part = values.get(samples.start.saturating_mul(lanes)..end).unwrap_or_default();
            self.push_flagged(batch.track, part, flags)?;
        }
        Ok(())
    }

    /// [push_samples](Self::push_samples) of values of any type.
    fn push_values(&mut self, track: TrackNum, values: &SampleValues) -> Result<(), Self::Error> {
        with_values!(values, v => self.push_samples(track, v))
    }
}
