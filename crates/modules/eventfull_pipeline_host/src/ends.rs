//! How the tracks of a job ended.

use std::task::{Context, Poll};

use eventfull_feed::{EventItems, EventRef, FeedSample, SampleBatch, WriteItems};
use eventfull_feed_api::{Gap, HowOwned, Late};
use eventfull_time::Tick;
use ww_tape::{DescribeOwned, ItemNum, SeriesGrid, TrackNum};

/// A writer that remembers how the tracks ended: all end the same way, as the job did.
pub struct Ends<W> {
    writer: W,
    how: Option<HowOwned>,
}

impl<W> Ends<W> {
    pub fn new(writer: W) -> Self {
        Self { writer, how: None }
    }

    /// The writer and how the job ended: finished when no track says otherwise.
    pub fn into_parts(self) -> (W, HowOwned) {
        (self.writer, self.how.unwrap_or(HowOwned::Finished))
    }
}

impl<W: WriteItems> WriteItems for Ends<W> {
    type Error = W::Error;

    fn poll_room(&mut self, cx: &mut Context<'_>) -> Poll<Result<(), W::Error>> {
        self.writer.poll_room(cx)
    }

    fn define(&mut self, definition: &DescribeOwned) -> Result<(), W::Error> {
        self.writer.define(definition)
    }

    fn restart(&mut self, track: TrackNum) -> Result<(), W::Error> {
        self.writer.restart(track)
    }

    fn begin_track(&mut self, track: TrackNum, first_item: ItemNum) -> Result<ItemNum, W::Error> {
        self.writer.begin_track(track, first_item)
    }

    fn push(&mut self, track: TrackNum, item: EventRef<'_>) -> Result<(), W::Error> {
        self.writer.push(track, item)
    }

    fn start_samples(&mut self, track: TrackNum, grid: SeriesGrid) -> Result<(), W::Error> {
        self.writer.start_samples(track, grid)
    }

    fn push_flagged<T: FeedSample>(&mut self, track: TrackNum, values: &[T], flags: u32) -> Result<(), W::Error> {
        self.writer.push_flagged(track, values, flags)
    }

    fn gap(&mut self, gap: Gap) -> Result<(), W::Error> {
        self.writer.gap(gap)
    }

    fn mark(&mut self, track: TrackNum, until: Tick) -> Result<(), W::Error> {
        self.writer.mark(track, until)
    }

    fn late(&mut self, late: Late) -> Result<(), W::Error> {
        self.writer.late(late)
    }

    fn end(&mut self, track: TrackNum, how: &HowOwned) -> Result<(), W::Error> {
        self.how = Some(how.clone());
        self.writer.end(track, how)
    }

    fn push_items(&mut self, track: TrackNum, items: &EventItems) -> Result<(), W::Error> {
        self.writer.push_items(track, items)
    }

    fn push_batch(&mut self, batch: &SampleBatch) -> Result<(), W::Error> {
        self.writer.push_batch(batch)
    }
}
