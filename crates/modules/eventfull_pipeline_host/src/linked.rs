//! A pipeline that is built into the app.

use std::error::Error;
use std::sync::Arc;
use std::task::{Context, Poll, Wake, Waker, ready};
use std::thread::{self, Thread};
use std::time::Duration;

use eventfull_feed::{Runs, RunsError};
use eventfull_feed_api::{HowOwned, RunId};
use eventfull_pipeline::{Control, Engine, EngineError, Module, Now, Step};
use eventfull_pipeline_api::{PipelineInfoOwned, PlanOwned, RequestOwned};

use crate::{HostError, keep_looks, same_tracks};

/// Wakes the thread that runs a job.
struct Unpark(Thread);

impl Wake for Unpark {
    fn wake(self: Arc<Self>) {
        self.0.unpark();
    }
}

/// A run that began before its job did. Dropped before the job has it, also as the person stops the start, it is closed and
/// taken back: nothing is in it.
pub(crate) struct Begun<R: Runs> {
    pub run: RunId,
    open: Option<(R, R::Writer)>,
}

impl<R: Runs> Begun<R> {
    /// Begins the run, and keeps in it how its outputs are shown.
    pub fn new(runs: R, outputs: (&PipelineInfoOwned, &PlanOwned)) -> Result<Self, HostError> {
        let (run, writer) = runs.begin()?;
        let mut begun = Self { run, open: Some((runs, writer)) };
        if let Some((_, writer)) = &mut begun.open {
            keep_looks(run, outputs, writer)?;
        }
        Ok(begun)
    }

    /// The job has it from now on.
    pub fn keep(mut self) -> (R, R::Writer) {
        self.open.take().expect("only this and the drop take it, and each is the last")
    }
}

impl<R: Runs> Drop for Begun<R> {
    fn drop(&mut self) {
        if let Some((runs, writer)) = self.open.take() {
            // why the job did not start is the error to tell
            drop(runs.end(writer, &HowOwned::Cancelled));
            drop(runs.take_back(self.run));
        }
    }
}

/// A job of a pipeline that is built into the app. It has no thread and no process of its own.
///
/// Dropped before its end, its run stays open in the writer's hands, which closes it as cut short.
pub struct Linked<R: Runs> {
    /// None once it is over
    engine: Option<Engine<R::Reader, R::Writer>>,
    runs: R,
    now: Arc<dyn Now>,
    control: Control,
    plan: PlanOwned,
    run: RunId,
    over: Option<HowOwned>,
}

impl<R: Runs> Linked<R> {
    /// Begins the job `request` of `module` over `runs`. `now` is the time since any moment, `Instant::elapsed` for example.
    ///
    /// # Errors
    ///
    /// The pipeline refuses the tracks or the settings, or the runs cannot be used. No run is left then.
    pub fn begin(module: &Module, request: &RequestOwned, runs: R, now: impl Now) -> Result<Self, HostError> {
        same_tracks(request, &runs)?;
        let job = module.start(request)?;
        let plan = job.plan().clone();
        let (inputs, reader) = (runs.inputs()?, runs.reader()?);
        let begun = Begun::new(runs, (job.info(), &plan))?;
        let run = begun.run;
        let (runs, writer) = begun.keep();
        let now: Arc<dyn Now> = Arc::new(now);
        let time = Arc::clone(&now);
        let engine = Engine::new(job, &inputs, reader, writer, move || time.now());
        let control = engine.control().clone();
        Ok(Self { engine: Some(engine), runs, now, control, plan, run, over: None })
    }

    /// The same with batches of at most `events` items or `samples` samples, for [poll_for](Self::poll_for) on a thread that
    /// draws. The result is the same.
    #[must_use]
    pub fn with_batch_max(self, events: usize, samples: usize) -> Self {
        Self {
            engine: self.engine.map(|engine| engine.with_batch_max(events, samples)),
            ..self
        }
    }

    /// The tracks that come out.
    pub fn plan(&self) -> &PlanOwned {
        &self.plan
    }

    /// The run that comes out.
    pub fn run_id(&self) -> RunId {
        self.run
    }

    /// Stops and switches the job, and says how it goes. It is of use on other threads too.
    pub fn control(&self) -> &Control {
        &self.control
    }

    /// Runs the job to its end on this thread, which it blocks: one that the app gives for it.
    ///
    /// # Errors
    ///
    /// The runs failed. A pipeline that fails ends the job as [HowOwned::Failed].
    pub fn run(mut self) -> Result<HowOwned, HostError> {
        let waker = Waker::from(Arc::new(Unpark(thread::current())));
        let mut cx = Context::from_waker(&waker);
        loop {
            if let Poll::Ready(ended) = self.poll_for(&mut cx, Duration::MAX) {
                return ended;
            }
            // a wake that came since the poll ends the wait at once
            match self.wake_at() {
                Some(at) => thread::park_timeout(at.saturating_sub(self.now.now())),
                None => thread::park(),
            }
        }
    }

    /// When to call [poll_for](Self::poll_for) again although nothing woke the task, on the clock given to
    /// [begin](Self::begin): items then waited long enough for an input that says nothing. For an app that has a timer; one
    /// that polls each frame anyway needs no more. Asked after a poll that was pending.
    pub fn wake_at(&self) -> Option<Duration> {
        self.engine.as_ref().and_then(Engine::wake_at)
    }

    /// Works for about `time`, then gives control back: pending, and the task is woken at once where there is more to do.
    /// One batch is the shortest turn. Where [wake_at](Self::wake_at) says a time, the task is not woken then.
    ///
    /// # Errors
    ///
    /// As [run](Self::run).
    pub fn poll_for(&mut self, cx: &mut Context<'_>, time: Duration) -> Poll<Result<HowOwned, HostError>> {
        if let Some(how) = &self.over {
            return Poll::Ready(Ok(how.clone()));
        }
        let begun = self.now.now();
        while let Some(engine) = &mut self.engine {
            match ready!(engine.poll_step(cx)) {
                Ok(Step::Over(how)) => return Poll::Ready(self.end(how)),
                Ok(Step::Worked) => {}
                Err(error) => {
                    let error = items(error);
                    let why = HowOwned::Failed(format!("{error}: {}", error.source().map(ToString::to_string).unwrap_or_default()));
                    // the first error is the one to tell
                    drop(self.end(why));
                    return Poll::Ready(Err(error));
                }
            }
            if self.now.now().saturating_sub(begun) >= time {
                cx.waker().wake_by_ref();
                return Poll::Pending;
            }
        }
        Poll::Ready(Err(HostError::Runs(RunsError("the job is over".into()))))
    }

    fn end(&mut self, how: HowOwned) -> Result<HowOwned, HostError> {
        self.over = Some(how.clone());
        if let Some(engine) = self.engine.take() {
            self.runs.end(engine.into_writer(), &how)?;
        }
        Ok(how)
    }
}

/// The reader or the writer of an engine failed.
fn items<R, W>(error: EngineError<R, W>) -> HostError
where
    R: Error + Send + Sync + 'static,
    W: Error + Send + Sync + 'static,
{
    HostError::Items(match error {
        EngineError::Read(e) => Box::new(e),
        EngineError::Write(e) => Box::new(e),
    })
}

#[cfg(test)]
pub(crate) mod tests {
    use std::convert::Infallible;
    use std::fmt;
    use std::sync::{Mutex, PoisonError};

    use eventfull_feed::{Begin, EventRef, FeedSample, News, ReadItems, RunTrack, Source, Supply, WriteItems};
    use eventfull_feed_api::{Gap, Input, Late, Position};
    use eventfull_pipeline::{Info, Look, NoSettings, Pipeline, Planning, Port, Tracks};
    use eventfull_time::Tick;
    use shrink_wrap::prelude::*;
    use ww_tape::{DescribeOwned, ItemNum, SeriesGrid, TrackNum, TypeRefOwned};

    use super::*;

    /// Two outputs of items with looks, out of nothing. The tracks of the first appear while it runs.
    pub(crate) struct Opening;

    impl Pipeline for Opening {
        type Settings = NoSettings;

        fn info() -> Info {
            let ty = || TypeRefOwned {
                bundle: vec![1; 8],
                krate: eventfull_look::CRATE.make_owned(),
                path: "Byte".into(),
                wire: Some(eventfull_look::VERSION),
            };
            Info::new("opening", "Opening", "Reads bytes.")
                .gives_type("opened", "Opened", ty(), Vec::new(), Some(Look::line("{value}")))
                .gives_type("planned", "Planned", ty(), Vec::new(), Some(Look::line("{value}")))
        }

        fn plan(_settings: &NoSettings, _tracks: &Tracks, plan: &mut Planning) -> eventfull_pipeline::Result<()> {
            plan.opens(Port(0));
            Ok(())
        }

        fn start(_settings: NoSettings, _tracks: &Tracks) -> eventfull_pipeline::Result<Self> {
            Ok(Self)
        }
    }

    /// The module of [Opening], and a request for it.
    pub(crate) fn opening() -> (Module, RequestOwned) {
        let request = RequestOwned {
            pipeline: "opening".into(),
            settings: Vec::new(),
            tracks: Vec::new(),
            on: vec![true; 2],
            wait_max: None,
        };
        (Module::new("org.example.opening", "Opening", "1.0.0", "MIT").pipeline::<Opening>(), request)
    }

    /// Runs without inputs whose writer takes nothing. They note what is done with a run.
    struct Full(Arc<Mutex<Vec<String>>>);

    impl Full {
        fn note(&self, what: String) {
            self.0.lock().unwrap_or_else(PoisonError::into_inner).push(what);
        }
    }

    struct NoItems;
    struct NoRoom;

    const RUN: RunId = RunId { record: [7; 16], nonce: 3 };

    impl Source for NoItems {
        type Error = Infallible;

        fn begin(&mut self, _: &Begin) -> Result<(), Infallible> {
            Ok(())
        }
        fn poll_next(&mut self, _: &mut Context<'_>, _: Duration) -> Poll<Result<Option<Supply>, Infallible>> {
            Poll::Ready(Ok(None))
        }
        fn wake_at(&self) -> Option<Duration> {
            None
        }
        fn taken(&mut self, _: TrackNum, _: ItemNum) {}
    }

    impl ReadItems for NoItems {
        type Error = Infallible;

        fn poll_next(&mut self, _: &mut Context<'_>) -> Poll<Result<Option<News>, Infallible>> {
            Poll::Ready(Ok(None))
        }
    }

    impl WriteItems for NoRoom {
        type Error = fmt::Error;

        fn poll_room(&mut self, _: &mut Context<'_>) -> Poll<Result<(), fmt::Error>> {
            Poll::Ready(Err(fmt::Error))
        }
        fn define(&mut self, _: &DescribeOwned) -> Result<(), fmt::Error> {
            Err(fmt::Error)
        }
        fn restart(&mut self, _: TrackNum) -> Result<(), fmt::Error> {
            Err(fmt::Error)
        }
        fn begin_track(&mut self, _: TrackNum, _: ItemNum) -> Result<ItemNum, fmt::Error> {
            Err(fmt::Error)
        }
        fn push(&mut self, _: TrackNum, _: EventRef<'_>) -> Result<(), fmt::Error> {
            Err(fmt::Error)
        }
        fn start_samples(&mut self, _: TrackNum, _: SeriesGrid) -> Result<(), fmt::Error> {
            Err(fmt::Error)
        }
        fn push_flagged<T: FeedSample>(&mut self, _: TrackNum, _: &[T], _: u32) -> Result<(), fmt::Error> {
            Err(fmt::Error)
        }
        fn gap(&mut self, _: Gap) -> Result<(), fmt::Error> {
            Err(fmt::Error)
        }
        fn mark(&mut self, _: TrackNum, _: Tick) -> Result<(), fmt::Error> {
            Err(fmt::Error)
        }
        fn late(&mut self, _: Late) -> Result<(), fmt::Error> {
            Err(fmt::Error)
        }
        fn end(&mut self, _: TrackNum, _: &HowOwned) -> Result<(), fmt::Error> {
            Err(fmt::Error)
        }
    }

    impl Runs for Full {
        type Source = NoItems;
        type Reader = NoItems;
        type Writer = NoRoom;

        fn tracks(&self) -> Result<Vec<RunTrack>, RunsError> {
            Ok(Vec::new())
        }
        fn inputs(&self) -> Result<Vec<Input>, RunsError> {
            Ok(Vec::new())
        }
        fn source(&self) -> Result<NoItems, RunsError> {
            Ok(NoItems)
        }
        fn reader(&self) -> Result<NoItems, RunsError> {
            Ok(NoItems)
        }
        fn begin(&self) -> Result<(RunId, NoRoom), RunsError> {
            self.note("begun".to_owned());
            Ok((RUN, NoRoom))
        }
        fn end(&self, _: NoRoom, how: &HowOwned) -> Result<(), RunsError> {
            self.note(format!("ended {how:?}"));
            Ok(())
        }
        fn after(&self, _: &[Position]) -> Result<Self, RunsError> {
            Ok(Self(Arc::clone(&self.0)))
        }
        fn take_back(&self, run: RunId) -> Result<(), RunsError> {
            assert_eq!(run, RUN);
            self.note("taken back".to_owned());
            Ok(())
        }
    }

    #[test]
    fn looks_that_cannot_be_kept_leave_no_run() {
        let (module, request) = opening();
        let noted = Arc::new(Mutex::new(Vec::new()));
        let begun = Linked::begin(&module, &request, Full(Arc::clone(&noted)), || Duration::ZERO);
        assert!(matches!(begun, Err(HostError::Items(_))), "the writer takes no look");
        let noted = noted.lock().unwrap_or_else(PoisonError::into_inner).clone();
        assert_eq!(noted, ["begun", "ended Cancelled", "taken back"]);
    }
}
