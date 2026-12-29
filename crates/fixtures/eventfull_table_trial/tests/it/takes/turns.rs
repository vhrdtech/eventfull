//! A file read in short turns, on a thread that has other work. The clock moves with the work alone, so a turn is as long on
//! every PC.

use core::cell::Cell;
use core::ops::ControlFlow;
use core::pin::pin;
use core::sync::atomic::{AtomicU64, Ordering};
use core::task::{Context, Poll, Waker};
use core::time::Duration;
use std::sync::Arc;

use eventfull_feed::{EventRef, FeedSample, RunsError, WriteItems};
use eventfull_feed_api::{Gap, HowOwned, Late, RunId};
use eventfull_reader_module::Module;
use eventfull_reader_module::api::{FileHeadOwned, ReaderModule, RecognisedOwned, RecordingOwned, RequestOwned, StepOwned, WantedOwned};
use eventfull_reader_module::tables::{JobErrorOwned, JobId};
use eventfull_table_host::{BeginError, FeedLink, JobEnd, Progress, RecordingSink, RunError};
use eventfull_table_trial::{takes, takes_file};
use eventfull_time::Tick;
use futures_lite::future::block_on;
use wire_weaver::CallContext;
use wire_weaver::call::{CallError, Error};
use ww_tape::{DescribeOwned, ItemNum, SeriesGrid, TrackNum};

use super::host::{List, Lists, Way, through};
use super::{LEVELS, job, made};

/// What a call of the module takes, in milliseconds.
const CALL: u64 = 3;
/// What anything takes that the sink does.
const WRITE: u64 = 1;

/// Milliseconds that pass by work alone.
#[derive(Clone, Default)]
struct Clock(Arc<AtomicU64>);

impl Clock {
    fn pass(&self, time: u64) {
        self.0.fetch_add(time, Ordering::Relaxed);
    }

    fn now(&self) -> u64 {
        self.0.load(Ordering::Relaxed)
    }

    fn way(&self, time: u64) -> Way<'static> {
        let clock = self.clone();
        let now = Arc::new(move || Duration::from_millis(clock.now()));
        Way {
            here: true,
            turns: Some((now, Duration::from_millis(time))),
            ..Way::default()
        }
    }
}

/// A module whose calls take their time.
struct Slow {
    module: Module,
    clock: Clock,
    cancelled: AtomicU64,
}

fn slow() -> Slow {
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

/// Lists that take their time.
#[derive(Default)]
struct SlowLists {
    lists: Lists,
    clock: Clock,
}

struct SlowList {
    list: List,
    clock: Clock,
}

impl RecordingSink for SlowLists {
    type Writer = SlowList;

    fn begin(&mut self, recording: &RecordingOwned, tracks: &[TrackNum]) -> Result<(RunId, SlowList), BeginError> {
        self.clock.pass(WRITE);
        let (run, list) = self.lists.begin(recording, tracks)?;
        Ok((run, SlowList { list, clock: self.clock.clone() }))
    }

    fn end(&mut self, writer: SlowList, how: &HowOwned) -> Result<(), RunsError> {
        self.clock.pass(WRITE);
        self.lists.end(writer.list, how)
    }

    fn close(&mut self, over: JobEnd<'_>) -> Result<(), RunsError> {
        self.clock.pass(WRITE);
        self.lists.close(over)
    }
}

impl WriteItems for SlowList {
    type Error = <List as WriteItems>::Error;

    fn poll_room(&mut self, cx: &mut Context<'_>) -> Poll<Result<(), Self::Error>> {
        self.list.poll_room(cx)
    }

    fn define(&mut self, definition: &DescribeOwned) -> Result<(), Self::Error> {
        self.clock.pass(WRITE);
        self.list.define(definition)
    }

    fn restart(&mut self, track: TrackNum) -> Result<(), Self::Error> {
        self.list.restart(track)
    }

    fn begin_track(&mut self, track: TrackNum, first_item: ItemNum) -> Result<ItemNum, Self::Error> {
        self.list.begin_track(track, first_item)
    }

    fn push(&mut self, track: TrackNum, item: EventRef<'_>) -> Result<(), Self::Error> {
        self.clock.pass(WRITE);
        self.list.push(track, item)
    }

    fn start_samples(&mut self, track: TrackNum, grid: SeriesGrid) -> Result<(), Self::Error> {
        self.list.start_samples(track, grid)
    }

    fn push_flagged<T: FeedSample>(&mut self, track: TrackNum, values: &[T], flags: u32) -> Result<(), Self::Error> {
        self.clock.pass(WRITE);
        self.list.push_flagged(track, values, flags)
    }

    fn gap(&mut self, gap: Gap) -> Result<(), Self::Error> {
        self.clock.pass(WRITE);
        self.list.gap(gap)
    }

    fn mark(&mut self, track: TrackNum, until: Tick) -> Result<(), Self::Error> {
        self.list.mark(track, until)
    }

    fn late(&mut self, late: Late) -> Result<(), Self::Error> {
        self.list.late(late)
    }

    fn end(&mut self, track: TrackNum, how: &HowOwned) -> Result<(), Self::Error> {
        self.clock.pass(WRITE);
        self.list.end(track, how)
    }
}

/// Polls `job` as a page does, once for each turn. What came, and how long each turn took by `clock`.
fn turns<T>(job: impl Future<Output = T>, clock: &Clock) -> (T, Vec<u64>) {
    let mut job = pin!(job);
    // nobody is woken: a job in turns goes on whenever it is polled
    let mut cx = Context::from_waker(Waker::noop());
    let mut turns = vec![];
    loop {
        let begun = clock.now();
        let polled = job.as_mut().poll(&mut cx);
        turns.push(clock.now() - begun);
        if let Poll::Ready(ended) = polled {
            return (ended, turns);
        }
        assert!(turns.len() < 100_000, "the job stands still");
    }
}

/// The file read in turns of `time`: the lists, and how long each turn took.
fn in_turns(module: &Slow, link: &FeedLink<'_>, file: &[u8], time: u64) -> (Lists, Vec<u64>) {
    let clock = &module.clock;
    let mut sink = SlowLists { clock: clock.clone(), ..SlowLists::default() };
    let (ended, turns) = turns(through(module, link, &job(file, 4096, 64 << 10), &mut sink, &clock.way(time)), clock);
    ended.map_err(|(error, _)| error).unwrap();
    (sink.lists, turns)
}

/// The brief of a turn: it is over once its time is, and the step that it is in then is the last one.
#[test]
fn no_turn_is_longer_than_its_time_by_more_than_one_call() {
    let file = takes_file(&LEVELS, &made());
    let module = slow();
    let link = FeedLink::in_app(|request, carrier| module.module.attach(request, carrier));
    let mut whole = Lists::default();
    let at_once = Way { here: true, ..Way::default() };
    block_on(through(&module, &link, &job(&file, 4096, 64 << 10), &mut whole, &at_once))
        .map_err(|(error, _)| error)
        .unwrap();
    let mut before = usize::MAX;
    for time in [0, 1, 4, 16, 100_000] {
        let (lists, turns) = in_turns(&module, &link, &file, time);
        assert!(lists.ended == whole.ended, "turns of {time} ms: another result");
        assert_eq!(lists.closed, [true]);
        // a turn that is not over at `time` - 1 may begin one more call
        let longest = turns.iter().max().copied().unwrap();
        assert!(longest <= (time + CALL - 1).max(CALL), "turns of {time} ms: one took {longest} ms");
        assert!(turns.len() < before || time == 1, "turns of {time} ms: {} of them", turns.len());
        before = turns.len();
    }
    assert_eq!(before, 2, "a job begins with a rest, and goes to its end where a turn is long enough");
}

/// A stop between two turns is heard in the next one, and the module and the sink hear of it.
#[test]
fn a_job_in_turns_is_stopped_between_two_of_them() {
    let file = takes_file(&LEVELS, &made());
    let module = slow();
    let link = FeedLink::in_app(|request, carrier| module.module.attach(request, carrier));
    for (cancelled, stop_at) in (1..).zip([3, 20, 60]) {
        let mut sink = SlowLists { clock: module.clock.clone(), ..SlowLists::default() };
        let stops = Cell::new(false);
        let pace = |_: Progress| {
            if stops.get() {
                ControlFlow::Break(())
            } else {
                ControlFlow::Continue(())
            }
        };
        let way = Way { pace: &pace, ..module.clock.way(4) };
        let job = job(&file, 4096, 64 << 10);
        let mut polls = 0;
        let ended = {
            let mut reading = pin!(through(&module, &link, &job, &mut sink, &way));
            let mut cx = Context::from_waker(Waker::noop());
            loop {
                if let Poll::Ready(ended) = reading.as_mut().poll(&mut cx) {
                    break ended;
                }
                polls += 1;
                stops.set(polls >= stop_at);
            }
        };
        let (error, _) = ended.map(drop).expect_err("it was stopped");
        assert!(matches!(error, RunError::Stopped), "{error:?}");
        assert!(polls <= stop_at + 2, "stopped at turn {stop_at}, over at turn {polls}");
        assert_eq!(module.cancelled.load(Ordering::Relaxed), cancelled);
        assert!(sink.lists.ended.iter().all(|(how, _)| *how != HowOwned::Finished), "{stop_at}");
    }
}
