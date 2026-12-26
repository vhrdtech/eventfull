//! The one job of the program: ready, attached, over.

use std::future::{poll_fn, ready as now};
use std::sync::{Mutex, MutexGuard, PoisonError};
use std::task::{Context, Poll, ready};
use std::thread;
use std::time::Instant;

use eventfull_feed::{CarrierHalf, FeedReader, FeedWriter, Receiver, halves};
use eventfull_feed_api::{AttachOwned, AttachedOwned, FeedErrorOwned, Limits};
use eventfull_module::feed::{FeedModule, ModuleCarrier};
use eventfull_pipeline::{Control, Engine, Error, Job, Step};
use futures_lite::future::block_on;
use tokio::sync::watch;

use crate::log;

/// The job of a program, from its start to its end.
#[derive(Default)]
pub struct Work {
    state: Mutex<State>,
    /// Counts the changes of the state, so who waits for a job hears of it
    changed: watch::Sender<u64>,
}

#[derive(Default)]
enum State {
    /// No job was started.
    #[default]
    Idle,
    /// Started, and no feed is attached.
    Ready(Box<Job>),
    /// It ran or runs: a program runs one job in its life.
    Begun(Control),
}

type Half = CarrierHalf<ModuleCarrier>;
type Running = Engine<FeedReader<Half>, FeedWriter<Half>>;

impl Work {
    /// Takes the job in.
    pub fn start(&self, job: impl FnOnce() -> Result<Job, Error>) -> Result<(), Error> {
        let mut state = self.lock();
        if !matches!(*state, State::Idle) {
            return Err(Error::Busy);
        }
        *state = State::Ready(Box::new(job()?));
        Ok(())
    }

    /// The handle on the job that runs or ran.
    pub fn control(&self) -> Option<Control> {
        match &*self.lock() {
            State::Begun(control) => Some(control.clone()),
            _ => None,
        }
    }

    /// Tells when a job began.
    pub fn changes(&self) -> watch::Receiver<u64> {
        self.changed.subscribe()
    }

    fn lock(&self) -> MutexGuard<'_, State> {
        // the state is replaced as a whole, so it is one or the other also after a panic
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn begin(&self, request: &AttachOwned, carrier: ModuleCarrier) -> Result<Running, FeedErrorOwned> {
        let mut state = self.lock();
        let job = match std::mem::take(&mut *state) {
            State::Ready(job) => *job,
            other => {
                *state = other;
                return Err(FeedErrorOwned::UnknownRun);
            }
        };
        let (near, far) = halves(carrier);
        let mut receiver = Receiver::new(Limits::DEFAULT);
        receiver.begin_inputs(&request.inputs);
        let started = Instant::now();
        let engine = Engine::new(
            job,
            &request.inputs,
            FeedReader::new(near, receiver),
            FeedWriter::new(far, &request.limits),
            move || started.elapsed(),
        );
        *state = State::Begun(engine.control().clone());
        drop(state);
        self.changed.send_modify(|changes| *changes = changes.wrapping_add(1));
        Ok(engine)
    }
}

/// The feed of the job.
pub struct JobFeed(pub std::sync::Arc<Work>);

impl FeedModule for JobFeed {
    /// The feed begins with the job. One that lost its link is over: the app starts a new program, which does it again.
    fn attach(&self, request: AttachOwned, carrier: ModuleCarrier) -> impl Future<Output = Result<AttachedOwned, FeedErrorOwned>> + Send {
        now(self.start(&request, carrier))
    }

    fn detach(&self) -> impl Future<Output = ()> + Send {
        if let Some(control) = self.0.control() {
            control.stop();
        }
        now(())
    }
}

impl JobFeed {
    /// Starts the thread of the job.
    fn start(&self, request: &AttachOwned, carrier: ModuleCarrier) -> Result<AttachedOwned, FeedErrorOwned> {
        let mut engine = self.0.begin(request, carrier)?;
        let thread = thread::Builder::new().name("pipeline".to_owned());
        let spawned = thread.spawn(move || {
            if let Err(error) = block_on(poll_fn(|cx| poll(&mut engine, cx))) {
                log(&format!("the feed of the job stopped: {error}"));
            }
        });
        spawned.map_err(|e| FeedErrorOwned::Refused(format!("no thread for the job: {e}")))?;
        Ok(AttachedOwned { go_on: Vec::new(), limits: Limits::DEFAULT })
    }
}

/// Runs the job to its end; ready once the app took all of the output.
fn poll(engine: &mut Running, cx: &mut Context<'_>) -> Poll<Result<(), String>> {
    while ready!(engine.poll_step(cx)).map_err(|e| e.to_string())? == Step::Worked {}
    engine.writer_mut().poll_finish(cx).map_err(|e| e.to_string())
}
