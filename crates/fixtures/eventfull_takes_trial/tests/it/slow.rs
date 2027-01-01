//! A module and a sink by a clock that moves with the work alone, so a turn is as long on every PC.

use core::sync::atomic::{AtomicU64, Ordering};
use core::task::{Context, Poll};
use std::sync::Arc;

use eventfull_feed::{EventRef, FeedSample, LevelsBatch, RunsError, WriteItems};
use eventfull_feed_api::{Gap, HowOwned, Late, RunId};
use eventfull_reader_module::Module;
use eventfull_reader_module::api::{FileHeadOwned, ReaderModule, RecognisedOwned, RecordingOwned, RequestOwned, StepOwned, WantedOwned};
use eventfull_reader_module::tables::{JobErrorOwned, JobId};
use eventfull_table_host::{BeginError, JobEnd, RecordingSink};
use eventfull_takes_trial::takes;
use eventfull_time::Tick;
use wire_weaver::CallContext;
use wire_weaver::call::{CallError, Error};
use ww_tape::{DescribeOwned, ItemNum, SeriesGrid, TrackNum};

/// What a call of the module takes, in milliseconds.
pub const CALL: u64 = 3;
/// What anything takes that the sink does.
const WRITE: u64 = 1;

/// Milliseconds that pass by work alone.
#[derive(Clone, Default)]
pub struct Clock(Arc<AtomicU64>);

impl Clock {
    fn pass(&self, time: u64) {
        self.0.fetch_add(time, Ordering::Relaxed);
    }

    pub fn now(&self) -> u64 {
        self.0.load(Ordering::Relaxed)
    }
}

/// A module whose calls take their time.
pub struct Slow {
    pub module: Module,
    pub clock: Clock,
    /// How often a job was cancelled.
    pub cancelled: AtomicU64,
}

pub fn slow() -> Slow {
    Slow {
        module: takes(),
        clock: Clock::default(),
        cancelled: AtomicU64::new(0),
    }
}

type Answer<T> = Result<T, CallError<JobErrorOwned>>;

impl ReaderModule for Slow {
    type Module<'a> = <Module as ReaderModule>::Module<'a>;
    type Feed<'a> = <Module as ReaderModule>::Feed<'a>;

    fn module(&self) -> Self::Module<'_> {
        self.module.module()
    }

    fn feed(&self) -> Self::Feed<'_> {
        self.module.feed()
    }

    async fn recognise(&self, cx: &CallContext, head: FileHeadOwned) -> Answer<RecognisedOwned> {
        ReaderModule::recognise(&self.module, cx, head).await
    }

    async fn begin(&self, cx: &CallContext, request: RequestOwned) -> Answer<JobId> {
        self.clock.pass(CALL);
        ReaderModule::begin(&self.module, cx, request).await
    }

    async fn take(&self, cx: &CallContext, job: JobId) -> Answer<StepOwned> {
        self.clock.pass(CALL);
        ReaderModule::take(&self.module, cx, job).await
    }

    async fn give(&self, cx: &CallContext, job: JobId, bytes: Vec<u8>) -> Answer<StepOwned> {
        self.clock.pass(CALL);
        ReaderModule::give(&self.module, cx, job, bytes).await
    }

    async fn read(&self, cx: &CallContext, job: JobId, wanted: WantedOwned) -> Answer<StepOwned> {
        self.clock.pass(CALL);
        ReaderModule::read(&self.module, cx, job, wanted).await
    }

    async fn cancel(&self, cx: &CallContext, job: JobId) -> Result<(), Error> {
        self.clock.pass(CALL);
        self.cancelled.fetch_add(1, Ordering::Relaxed);
        ReaderModule::cancel(&self.module, cx, job).await
    }
}

/// A sink that takes its time.
pub struct SlowSink<S> {
    pub sink: S,
    pub clock: Clock,
}

pub struct SlowWriter<W> {
    writer: W,
    clock: Clock,
}

impl<S: RecordingSink> RecordingSink for SlowSink<S> {
    type Writer = SlowWriter<S::Writer>;

    fn begin(&mut self, recording: &RecordingOwned, tracks: &[TrackNum]) -> Result<(RunId, Self::Writer), BeginError> {
        self.clock.pass(WRITE);
        let (run, writer) = self.sink.begin(recording, tracks)?;
        Ok((run, SlowWriter { writer, clock: self.clock.clone() }))
    }

    fn end(&mut self, writer: Self::Writer, how: &HowOwned) -> Result<(), RunsError> {
        self.clock.pass(WRITE);
        self.sink.end(writer.writer, how)
    }

    fn close(&mut self, over: JobEnd<'_>) -> Result<(), RunsError> {
        self.clock.pass(WRITE);
        self.sink.close(over)
    }
}

impl<W: WriteItems> WriteItems for SlowWriter<W> {
    type Error = W::Error;

    fn poll_room(&mut self, cx: &mut Context<'_>) -> Poll<Result<(), Self::Error>> {
        self.writer.poll_room(cx)
    }

    fn define(&mut self, definition: &DescribeOwned) -> Result<(), Self::Error> {
        self.clock.pass(WRITE);
        self.writer.define(definition)
    }

    fn restart(&mut self, track: TrackNum) -> Result<(), Self::Error> {
        self.writer.restart(track)
    }

    fn begin_track(&mut self, track: TrackNum, first_item: ItemNum) -> Result<ItemNum, Self::Error> {
        self.writer.begin_track(track, first_item)
    }

    fn push(&mut self, track: TrackNum, item: EventRef<'_>) -> Result<(), Self::Error> {
        self.clock.pass(WRITE);
        self.writer.push(track, item)
    }

    fn start_samples(&mut self, track: TrackNum, grid: SeriesGrid) -> Result<(), Self::Error> {
        self.writer.start_samples(track, grid)
    }

    fn push_flagged<T: FeedSample>(&mut self, track: TrackNum, values: &[T], flags: u32) -> Result<(), Self::Error> {
        self.clock.pass(WRITE);
        self.writer.push_flagged(track, values, flags)
    }

    fn push_levels(&mut self, batch: &LevelsBatch) -> Result<(), Self::Error> {
        self.clock.pass(WRITE);
        self.writer.push_levels(batch)
    }

    fn gap(&mut self, gap: Gap) -> Result<(), Self::Error> {
        self.clock.pass(WRITE);
        self.writer.gap(gap)
    }

    fn mark(&mut self, track: TrackNum, until: Tick) -> Result<(), Self::Error> {
        self.writer.mark(track, until)
    }

    fn late(&mut self, late: Late) -> Result<(), Self::Error> {
        self.writer.late(late)
    }

    fn end(&mut self, track: TrackNum, how: &HowOwned) -> Result<(), Self::Error> {
        self.clock.pass(WRITE);
        self.writer.end(track, how)
    }
}
