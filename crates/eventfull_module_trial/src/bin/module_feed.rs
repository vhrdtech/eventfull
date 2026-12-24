//! A module that takes a feed and gives it back, as an author writes one (FEED-10).
//!
//! Every item comes back as it went in: its number, its time and its bytes, live and recorded. To a caller that takes no
//! track ([Limits::tracks](eventfull_feed_api::Limits::tracks) is 0) nothing comes back but the end, once every block that
//! went in was read and checked. A bench measures the way in alone so.
//!
//! What a module holds of a feed is in its memory. Attached again, it goes on where each side is. Started anew it holds
//! nothing, and a caller that asks it to go on hears so.

use std::convert::Infallible;
use std::error::Error;
use std::future::poll_fn;
use std::pin::Pin;
use std::process::ExitCode;
use std::task::{Context, Poll, ready};
use std::time::Duration;

use eventfull_feed::{
    Begin, Carrier, CarrierHalf, EventRef, FeedReader, FeedSample, FeedWriter, Pump, PumpError, ReadError, Receiver, WriteError,
    WriteItems, halves,
};
use eventfull_feed_api::{AttachOwned, AttachedOwned, FeedErrorOwned, Gap, HowOwned, Late, Limits, RunId};
use eventfull_module::Described;
use eventfull_module::feed::{FeedModule, Feeds, ModuleCarrier};
use eventfull_module_trial::feed_shape;
use eventfull_module_trial_api::FeedTrialled;
use eventfull_time::Tick;
use tokio::sync::{Mutex, oneshot};
use tokio::task::JoinHandle;
use wire_weaver::CallContext;
use wire_weaver::call::Error as CallFailed;
use ww_tape::{DescribeOwned, Magnitude, TrackNum};

/// Why a feed stopped before its end.
enum Stop {
    /// The link broke: the app goes on over a new one, or never.
    Broken,
    /// The feed cannot go on.
    Failed(Box<dyn Error + Send + Sync>),
}

impl From<WriteError> for Stop {
    fn from(error: WriteError) -> Self {
        match error {
            WriteError::Broken(_) => Self::Broken,
            other => Self::Failed(other.into()),
        }
    }
}

impl From<ReadError> for Stop {
    fn from(error: ReadError) -> Self {
        match error {
            ReadError::Broken(_) => Self::Broken,
            other @ ReadError::Fault(_) => Self::Failed(other.into()),
        }
    }
}

impl From<Infallible> for Stop {
    fn from(never: Infallible) -> Self {
        match never {}
    }
}

/// A feed on its way through: what is read goes into a writer.
struct Through<C: Carrier> {
    output: RunId,
    reader: FeedReader<CarrierHalf<C>>,
    pump: Pump,
    writer: Writer<C>,
    /// Every track that goes in has ended
    read: bool,
}

/// Where the items go.
enum Writer<C: Carrier> {
    /// Back to the caller.
    Back(FeedWriter<CarrierHalf<C>>),
    /// Nowhere: only the end goes back.
    Nowhere(FeedWriter<CarrierHalf<C>>),
}

impl<C: Carrier> Writer<C> {
    fn feed(&mut self) -> &mut FeedWriter<CarrierHalf<C>> {
        match self {
            Self::Back(writer) | Self::Nowhere(writer) => writer,
        }
    }
}

impl<C: Carrier> Through<C> {
    /// Starts a feed that the module holds nothing of.
    fn begin(request: &AttachOwned, carrier: C) -> Self {
        let (near, far) = halves(carrier);
        let mut receiver = Receiver::new(Limits::DEFAULT);
        receiver.begin_inputs(&request.inputs);
        let writer = FeedWriter::new(far, &request.limits);
        Self {
            output: request.output,
            reader: FeedReader::new(near, receiver),
            pump: Pump::default(),
            writer: if request.limits.tracks.get() == 0 {
                Writer::Nowhere(writer)
            } else {
                Writer::Back(writer)
            },
            read: false,
        }
    }

    /// Goes on over a new carrier, from the positions each side has.
    fn go_on(&mut self, request: &AttachOwned, carrier: C) -> Result<AttachedOwned, FeedErrorOwned> {
        let (near, far) = halves(carrier);
        let begin = Begin {
            go_on: request.go_on.clone(),
            limits: request.limits,
            delay_max: Duration::from_millis(request.delay_max.get().into()),
        };
        self.writer.feed().resume(far, &begin).map_err(|e| match e {
            WriteError::Ahead { track, .. } => FeedErrorOwned::Ahead(track),
            other => FeedErrorOwned::Refused(other.to_string()),
        })?;
        self.read = false;
        Ok(AttachedOwned {
            go_on: self.reader.resume_inputs(near, &request.inputs),
            limits: Limits::DEFAULT,
        })
    }

    /// Moves what there is; ready once the end of the output is on its way.
    fn poll(&mut self, cx: &mut Context<'_>) -> Poll<Result<(), Stop>> {
        if !self.read {
            ready!(match &mut self.writer {
                Writer::Back(writer) => self.pump.poll(cx, &mut self.reader, writer).map_err(stop),
                Writer::Nowhere(_) => self.pump.poll(cx, &mut self.reader, &mut Nowhere).map_err(stop),
            })?;
            self.read = true;
        }
        self.writer.feed().poll_finish(cx).map_err(Stop::from)
    }
}

/// Which side it was is in the text of its error.
fn stop<R: Into<Stop>, W: Into<Stop>>(error: PumpError<R, W>) -> Stop {
    match error {
        PumpError::Read(e) => e.into(),
        PumpError::Write(e) => e.into(),
    }
}

/// Takes items and drops them.
struct Nowhere;

impl WriteItems for Nowhere {
    type Error = Infallible;

    fn poll_room(&mut self, _: &mut Context<'_>) -> Poll<Result<(), Infallible>> {
        Poll::Ready(Ok(()))
    }

    fn define(&mut self, _: &DescribeOwned) -> Result<(), Infallible> {
        Ok(())
    }

    fn push(&mut self, _: TrackNum, _: EventRef<'_>) -> Result<(), Infallible> {
        Ok(())
    }

    fn start_samples(&mut self, _: TrackNum, _: Tick, _: Magnitude) -> Result<(), Infallible> {
        Ok(())
    }

    fn push_samples<T: FeedSample>(&mut self, _: TrackNum, _: &[T]) -> Result<(), Infallible> {
        Ok(())
    }

    fn gap(&mut self, _: Gap) -> Result<(), Infallible> {
        Ok(())
    }

    fn mark(&mut self, _: TrackNum, _: Tick) -> Result<(), Infallible> {
        Ok(())
    }

    fn late(&mut self, _: Late) -> Result<(), Infallible> {
        Ok(())
    }

    fn end(&mut self, _: TrackNum, _: &HowOwned) -> Result<(), Infallible> {
        Ok(())
    }
}

/// A feed in a task of its own.
struct Running {
    output: RunId,
    /// Ends the task once it drops
    halt: oneshot::Sender<()>,
    /// Gives the feed back, over or not
    task: JoinHandle<Through<ModuleCarrier>>,
}

impl Running {
    fn start(through: Through<ModuleCarrier>) -> Self {
        let (halt, halted) = oneshot::channel();
        Self {
            output: through.output,
            halt,
            task: tokio::spawn(run(through, halted)),
        }
    }

    /// The feed, once its task no longer moves it. None where the task panicked.
    async fn stop(self) -> Option<Through<ModuleCarrier>> {
        drop(self.halt);
        self.task.await.ok()
    }
}

/// Moves `through` until it is over, its link breaks or it is `halted`.
async fn run(mut through: Through<ModuleCarrier>, mut halted: oneshot::Receiver<()>) -> Through<ModuleCarrier> {
    let stopped = poll_fn(|cx| {
        if Pin::new(&mut halted).poll(cx).is_ready() {
            return Poll::Ready(Ok(()));
        }
        through.poll(cx)
    });
    match stopped.await {
        Ok(()) | Err(Stop::Broken) => {}
        #[expect(clippy::print_stderr, reason = "a module's log is its error output")]
        Err(Stop::Failed(error)) => eprintln!("module_feed: the feed stopped: {error}"),
    }
    through
}

/// The module's work: one feed at a time, kept until another begins.
#[derive(Default)]
pub struct GiveBack(Mutex<Option<Running>>);

impl FeedModule for GiveBack {
    async fn attach(&self, request: AttachOwned, carrier: ModuleCarrier) -> Result<AttachedOwned, FeedErrorOwned> {
        let mut held = self.0.lock().await;
        if request.go_on.is_empty() {
            // the caller has nothing of the output, so it begins with its first item, whatever is held here
            if let Some(old) = held.take() {
                drop(old.stop().await);
            }
            *held = Some(Running::start(Through::begin(&request, carrier)));
            return Ok(AttachedOwned { go_on: vec![], limits: Limits::DEFAULT });
        }
        let Some(old) = held.take_if(|r| r.output == request.output) else {
            return Err(FeedErrorOwned::UnknownRun);
        };
        let mut through = old.stop().await.ok_or(FeedErrorOwned::UnknownRun)?;
        // a caller that is refused here can only begin anew, so the feed is let go
        let answer = through.go_on(&request, carrier)?;
        *held = Some(Running::start(through));
        Ok(answer)
    }

    async fn detach(&self) {
        let running = self.0.lock().await.take();
        if let Some(old) = running {
            drop(old.stop().await);
        }
    }
}

/// The module.
pub struct FeedTrialModule {
    module: Described,
    feed: Feeds<GiveBack>,
}

#[expect(
    clippy::unused_async_trait_impl,
    reason = "the contract's trait is async, and this answer is at hand"
)]
impl FeedTrialled for FeedTrialModule {
    type Module<'a> = &'a Described;
    type Feed<'a> = &'a Feeds<GiveBack>;

    fn module(&self) -> &Described {
        &self.module
    }

    fn feed(&self) -> &Feeds<GiveBack> {
        &self.feed
    }

    async fn ping(&self, _cx: &CallContext, value: u32) -> Result<u32, CallFailed> {
        Ok(value)
    }
}

eventfull_module::serve! {
    contract: eventfull_module_trial_api :: FeedTrial,
    terms: eventfull_module_trial_api::FEED_CONTRACT,
    local: "eventfull_module_trial_api::FeedTrialled",
    id: eventfull_module_trial_api::FEED_TRIAL_FULL_GID,
    wire: eventfull_module_trial_api::FEED_TRIAL_WIRE_VERSION,
    module: crate::FeedTrialModule,
}

fn main() -> ExitCode {
    let shape = feed_shape();
    served::run(
        FeedTrialModule {
            module: Described::new(shape.clone()),
            feed: Feeds::new(GiveBack::default()),
        },
        &shape,
    )
}
