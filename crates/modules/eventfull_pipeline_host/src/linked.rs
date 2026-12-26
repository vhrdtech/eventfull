//! A pipeline that is built into the app.

use std::error::Error;
use std::sync::Arc;
use std::task::{Context, Poll, Wake, Waker, ready};
use std::thread::{self, Thread};
use std::time::Duration;

use eventfull_feed::{Runs, RunsError};
use eventfull_feed_api::{HowOwned, RunId};
use eventfull_pipeline::{Control, Engine, EngineError, Module, Now, Step};
use eventfull_pipeline_api::{PlanOwned, RequestOwned};

use crate::{HostError, keep_looks, same_tracks};

/// Wakes the thread that runs a job.
struct Unpark(Thread);

impl Wake for Unpark {
    fn wake(self: Arc<Self>) {
        self.0.unpark();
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
        let (run, mut writer) = runs.begin()?;
        if let Err(error) = keep_looks(run, (job.info(), &plan), &mut writer) {
            // nothing is in it; the first error is the one to tell
            drop(runs.end(writer, &HowOwned::Cancelled));
            drop(runs.take_back(run));
            return Err(error);
        }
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
