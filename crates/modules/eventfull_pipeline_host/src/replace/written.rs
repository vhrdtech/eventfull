//! What a job has written: the runs it began, and how much is in the newest.

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::task::{Context, Poll};

use eventfull_feed::{EventItems, EventRef, FeedSample, LevelsBatch, RunTrack, Runs, RunsError, SampleBatch, WriteItems};
use eventfull_feed_api::{Gap, HowOwned, Input, Late, Position, RunId};
use eventfull_time::Tick;
use exact_units::Bytes;
use ww_tape::{DescribeOwned, ItemNum, SeriesGrid, TrackNum};

/// The start and the end of an item.
const SPAN: usize = 2 * size_of::<i64>();

/// The bytes of the items in the run that is written now, before they are packed.
#[derive(Debug, Clone, Default)]
pub(super) struct Written(Arc<AtomicU64>);

impl Written {
    pub(super) fn get(&self) -> Bytes<u64> {
        // a number that says when to wait: nothing else is read by it
        Bytes::new(self.0.load(Ordering::Relaxed))
    }

    fn begin(&self) {
        self.0.store(0, Ordering::Relaxed);
    }

    fn add(&self, bytes: usize) {
        self.0.fetch_add(u64::try_from(bytes).unwrap_or(u64::MAX), Ordering::Relaxed);
    }
}

/// The runs that a job began and did not take back, oldest first: one for each start of its program.
#[derive(Debug, Clone, Default)]
struct Made(Arc<Mutex<Vec<RunId>>>);

impl Made {
    /// A list of ids is whole after each change of it, also where a panic held it.
    fn change<T>(&self, change: impl FnOnce(&mut Vec<RunId>) -> T) -> T {
        change(&mut self.0.lock().unwrap_or_else(PoisonError::into_inner))
    }
}

/// Runs whose output is counted. All that are made of them count together.
pub(super) struct Counting<R> {
    pub runs: R,
    pub written: Written,
    made: Made,
}

impl<R> Counting<R> {
    pub(super) fn new(runs: R) -> Self {
        Self { runs, written: Written::default(), made: Made::default() }
    }

    /// The runs that the job began and did not take back, oldest first.
    pub(super) fn made(&self) -> Vec<RunId> {
        self.made.change(|made| made.clone())
    }
}

impl<R: Runs> Runs for Counting<R> {
    type Source = R::Source;
    type Reader = R::Reader;
    type Writer = Counted<R::Writer>;

    fn tracks(&self) -> Result<Vec<RunTrack>, RunsError> {
        self.runs.tracks()
    }

    fn inputs(&self) -> Result<Vec<Input>, RunsError> {
        self.runs.inputs()
    }

    fn source(&self) -> Result<R::Source, RunsError> {
        self.runs.source()
    }

    fn reader(&self) -> Result<R::Reader, RunsError> {
        self.runs.reader()
    }

    fn begin(&self) -> Result<(RunId, Self::Writer), RunsError> {
        let (run, writer) = self.runs.begin()?;
        self.written.begin();
        self.made.change(|made| made.push(run));
        Ok((run, Counted { writer, written: self.written.clone() }))
    }

    fn end(&self, writer: Self::Writer, how: &HowOwned) -> Result<(), RunsError> {
        self.runs.end(writer.writer, how)
    }

    fn after(&self, done: &[Position]) -> Result<Self, RunsError> {
        Ok(Self {
            runs: self.runs.after(done)?,
            written: self.written.clone(),
            made: self.made.clone(),
        })
    }

    fn for_job(&self) -> Result<Self, RunsError> {
        Ok(Self {
            runs: self.runs.for_job()?,
            written: self.written.clone(),
            made: self.made.clone(),
        })
    }

    fn worked(&self, done: &[Position]) -> Result<(), RunsError> {
        self.runs.worked(done)
    }

    fn over(&self, how: &HowOwned) -> Result<(), RunsError> {
        self.runs.over(how)
    }

    fn newest(&self) -> Result<Vec<(TrackNum, Tick)>, RunsError> {
        self.runs.newest()
    }

    fn replace(&self, old: &[RunId], new: &[RunId]) -> Result<(), RunsError> {
        self.runs.replace(old, new)
    }

    fn take_back(&self, run: RunId) -> Result<(), RunsError> {
        self.runs.take_back(run)?;
        self.made.change(|made| made.retain(|one| *one != run));
        Ok(())
    }

    fn left_over(&self) -> Result<Vec<RunId>, RunsError> {
        self.runs.left_over()
    }
}

/// A writer whose items are counted.
pub(super) struct Counted<W> {
    writer: W,
    written: Written,
}

impl<W: WriteItems> WriteItems for Counted<W> {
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
        self.written.add(SPAN.saturating_add(item.payload.len()));
        self.writer.push(track, item)
    }

    fn start_samples(&mut self, track: TrackNum, grid: SeriesGrid) -> Result<(), W::Error> {
        self.writer.start_samples(track, grid)
    }

    fn push_flagged<T: FeedSample>(&mut self, track: TrackNum, values: &[T], flags: u32) -> Result<(), W::Error> {
        self.written.add(size_of_val(values));
        self.writer.push_flagged(track, values, flags)
    }

    fn push_levels(&mut self, batch: &LevelsBatch) -> Result<(), W::Error> {
        self.written.add(batch.changes_size());
        self.writer.push_levels(batch)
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
        self.writer.end(track, how)
    }

    fn push_items(&mut self, track: TrackNum, items: &EventItems) -> Result<(), W::Error> {
        self.written.add(items.len().saturating_mul(SPAN).saturating_add(items.payload.len()));
        self.writer.push_items(track, items)
    }

    fn push_batch(&mut self, batch: &SampleBatch) -> Result<(), W::Error> {
        let bits = usize::try_from(batch.values.scalar().bits()).unwrap_or(usize::MAX);
        self.written.add(batch.values.len().saturating_mul(bits.div_ceil(8)));
        self.writer.push_batch(batch)
    }
}
