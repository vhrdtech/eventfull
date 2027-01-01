//! A module that takes a feed and gives it back, as an author writes one (FEED-10).
//!
//! Every item comes back as it went in: its time and its bytes, live and recorded. The output counts its own items from 0,
//! so a track attached from item 30 on comes back with that one as item 0, and its gaps lie between the same items. To a
//! caller that takes no track ([Limits::tracks](eventfull_feed_api::Limits::tracks) is 0) nothing comes back but the
//! end, once every block that went in was read and checked. A bench measures the way in alone so.
//!
//! What a module holds of a feed is in its memory. Attached again with the same output and the same inputs, it goes on
//! where each side is, though nothing came back yet; other inputs are refused. Started anew it holds nothing, and a caller
//! that asks it to go on hears so. A feed that cannot go on is let go: its link ends, and the module's log says why.
//!
//! With `MODULE_FEED_DIES` set to `taken:N` or `sent:N` the program aborts, with no clean-up, as soon as it took or sent N
//! frames of a feed. A test kills it at an exact place so.

use std::convert::Infallible;
use std::error::Error;
use std::future::poll_fn;
use std::mem;
use std::pin::Pin;
use std::process::ExitCode;
use std::str::FromStr;
use std::task::{Context, Poll, ready};
use std::time::Duration;

use eventfull_feed::{
    Begin, Broken, Carrier, CarrierHalf, EventRef, FeedReader, FeedSample, FeedWriter, LevelsBatch, Pump, PumpError, ReadError, Receiver,
    WriteError, WriteItems, halves,
};
use eventfull_feed_api::{AttachOwned, AttachedOwned, FeedErrorOwned, FrameOwned, Gap, HowOwned, Input, Late, Limits, Position, RunId};
use eventfull_module::Described;
use eventfull_module::feed::{FeedModule, Feeds, ModuleCarrier};
use eventfull_module_trial::feed_shape;
use eventfull_module_trial_api::FeedTrialled;
use eventfull_time::Tick;
use tokio::sync::{Mutex, oneshot};
use tokio::task::JoinHandle;
use wire_weaver::CallContext;
use wire_weaver::call::Error as CallError;
use ww_tape::{DescribeOwned, ItemNum, SeriesGrid, TrackNum};

/// The variable of the environment that says after which frame to die.
const DIES: &str = "MODULE_FEED_DIES";

/// The frame after which the program ends itself.
#[derive(Debug, Clone, Copy)]
enum Dies {
    /// After so many frames taken.
    Taken(u64),
    /// After so many frames sent.
    Sent(u64),
}

impl FromStr for Dies {
    type Err = String;

    fn from_str(text: &str) -> Result<Self, String> {
        let (way, frames) = text.split_once(':').ok_or_else(|| format!("{text:?} is not taken:N or sent:N"))?;
        let frames = frames.parse().map_err(|e| format!("{frames:?} is no number of frames: {e}"))?;
        match way {
            "taken" => Ok(Self::Taken(frames)),
            "sent" => Ok(Self::Sent(frames)),
            other => Err(format!("{other:?} is neither taken nor sent")),
        }
    }
}

/// A carrier that ends the program after the frame it is told.
struct Mortal<C> {
    /// None for one that only takes the place of another, and is broken
    carrier: Option<C>,
    dies: Option<Dies>,
    taken: u64,
    sent: u64,
}

impl<C> Mortal<C> {
    fn new(carrier: C, dies: Option<Dies>) -> Self {
        Self { carrier: Some(carrier), dies, taken: 0, sent: 0 }
    }

    /// One without a link, where a carrier is taken back.
    fn broken() -> Self {
        Self { carrier: None, dies: None, taken: 0, sent: 0 }
    }

    /// Ends the program if its frame has come.
    fn live_on(&self) {
        let over = match self.dies {
            None => false,
            Some(Dies::Taken(frames)) => self.taken >= frames,
            Some(Dies::Sent(frames)) => self.sent >= frames,
        };
        if over {
            die();
        }
    }
}

impl<C: Carrier> Carrier for Mortal<C> {
    fn poll_ready(&mut self, cx: &mut Context<'_>) -> Poll<Result<(), Broken>> {
        let Some(carrier) = &mut self.carrier else {
            return Poll::Ready(Err(Broken::default()));
        };
        carrier.poll_ready(cx)
    }

    fn send(&mut self, frame: FrameOwned) -> Result<(), Broken> {
        self.carrier.as_mut().ok_or_else(Broken::default)?.send(frame)?;
        self.sent += 1;
        self.live_on();
        Ok(())
    }

    fn poll_receive(&mut self, cx: &mut Context<'_>) -> Poll<Result<FrameOwned, Broken>> {
        let Some(carrier) = &mut self.carrier else {
            return Poll::Ready(Err(Broken::default()));
        };
        let frame = ready!(carrier.poll_receive(cx))?;
        self.taken += 1;
        self.live_on();
        Poll::Ready(Ok(frame))
    }

    fn taken(&self) -> u64 {
        self.carrier.as_ref().map_or(0, Carrier::taken)
    }
}

/// Says `line` on the error output, a module's log.
#[expect(clippy::print_stderr, reason = "the error output is a module's log")]
fn log(line: &str) {
    eprintln!("{line}");
}

/// Aborts, and leaves no core file.
fn die() -> ! {
    #[cfg(unix)]
    {
        use rustix::process::{Resource, Rlimit, setrlimit};
        let none = Rlimit { current: Some(0), maximum: Some(0) };
        if let Err(error) = setrlimit(Resource::Core, none) {
            log(&format!("module_feed: a core file may be written: {error}"));
        }
    }
    std::process::abort()
}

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

/// One of the two handles on the link of a feed.
type Half = CarrierHalf<Mortal<ModuleCarrier>>;

/// A feed on its way through: what is read goes into a writer.
struct Through {
    reader: FeedReader<Half>,
    pump: Pump,
    writer: Writer,
    /// Every track that goes in has ended
    read: bool,
}

/// Where the items go.
enum Writer {
    /// Back to the caller.
    Back(FeedWriter<Half>),
    /// Nowhere: only the end goes back.
    Nowhere(FeedWriter<Half>),
}

impl Writer {
    fn feed(&mut self) -> &mut FeedWriter<Half> {
        match self {
            Self::Back(writer) | Self::Nowhere(writer) => writer,
        }
    }
}

impl Through {
    /// Starts a feed that the module holds nothing of, over the two halves of its link.
    fn begin(request: &AttachOwned, (near, far): (Half, Half)) -> Self {
        let mut receiver = Receiver::new(Limits::DEFAULT);
        receiver.begin_inputs(&request.inputs);
        let writer = FeedWriter::new(far, &request.limits);
        Self {
            reader: FeedReader::new(near, receiver),
            pump: Pump::default(),
            writer: if gives_back(request) {
                Writer::Back(writer)
            } else {
                Writer::Nowhere(writer)
            },
            read: false,
        }
    }

    /// Goes on over a new link from the positions each side has: the feed, and what it holds of the inputs. It begins anew
    /// for a caller that has nothing of an output whose first items are let go here.
    fn go_on(mut self, request: &AttachOwned, (near, far): (Half, Half)) -> Result<(Self, Vec<Position>), FeedErrorOwned> {
        let begin = Begin {
            go_on: request.go_on.clone(),
            limits: request.limits,
            delay_max: Duration::from_millis(request.delay_max.get().into()),
            wanted: vec![],
        };
        match self.writer.feed().resume(far, &begin) {
            Ok(()) => {
                self.read = false;
                let positions = self.reader.resume_inputs(near, &request.inputs);
                Ok((self, positions))
            }
            Err(WriteError::Gone { .. }) if request.go_on.is_empty() => {
                // the writer took the link's half before it refused
                let (_, none) = halves(Mortal::broken());
                let far = mem::replace(self.writer.feed().carrier_mut(), none);
                Ok((Self::begin(request, (near, far)), vec![]))
            }
            Err(WriteError::Ahead { track, .. }) => Err(FeedErrorOwned::Ahead(track)),
            Err(other) => Err(FeedErrorOwned::Refused(other.to_string())),
        }
    }

    /// Moves what there is; ready once the caller took the end of the output.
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

/// Whether the caller takes any track.
fn gives_back(request: &AttachOwned) -> bool {
    request.limits.tracks.get() > 0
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

    fn restart(&mut self, _: TrackNum) -> Result<(), Infallible> {
        Ok(())
    }

    fn begin_track(&mut self, _: TrackNum, first_item: ItemNum) -> Result<ItemNum, Infallible> {
        Ok(first_item)
    }

    fn push(&mut self, _: TrackNum, _: EventRef<'_>) -> Result<(), Infallible> {
        Ok(())
    }

    fn start_samples(&mut self, _: TrackNum, _: SeriesGrid) -> Result<(), Infallible> {
        Ok(())
    }

    fn push_flagged<T: FeedSample>(&mut self, _: TrackNum, _: &[T], _: u32) -> Result<(), Infallible> {
        Ok(())
    }

    fn push_levels(&mut self, _: &LevelsBatch) -> Result<(), Infallible> {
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
    /// Those of its first attach
    inputs: Vec<Input>,
    /// Ends the task once it drops; None once it did
    halt: Option<oneshot::Sender<()>>,
    /// Gives the feed back, over or not; None of one that failed
    task: JoinHandle<Option<Through>>,
}

impl Running {
    fn start(request: AttachOwned, through: Through) -> Self {
        let (halt, halted) = oneshot::channel();
        Self {
            output: request.output,
            inputs: request.inputs,
            halt: Some(halt),
            task: tokio::spawn(run(through, halted)),
        }
    }

    /// The feed, once its task no longer moves it. None where it failed or the task panicked.
    ///
    /// Given up before it is ready, it can be called again. Once it is ready nothing is left here.
    async fn stop(&mut self) -> Option<Through> {
        self.halt = None;
        (&mut self.task).await.ok().flatten()
    }
}

/// Moves `through` until it is over, its link breaks or it is `halted`. One that fails is dropped, and its link with it, so
/// the caller hears of it.
async fn run(mut through: Through, mut halted: oneshot::Receiver<()>) -> Option<Through> {
    let stopped = poll_fn(|cx| {
        if Pin::new(&mut halted).poll(cx).is_ready() {
            return Poll::Ready(Ok(()));
        }
        through.poll(cx)
    })
    .await;
    match stopped {
        Ok(()) | Err(Stop::Broken) => Some(through),
        Err(Stop::Failed(error)) => {
            log(&format!("module_feed: the feed stopped: {error}"));
            None
        }
    }
}

/// The module's work: one feed at a time, kept until another begins or it fails.
pub struct GiveBack {
    running: Mutex<Option<Running>>,
    dies: Option<Dies>,
}

impl FeedModule for GiveBack {
    async fn attach(&self, request: AttachOwned, carrier: ModuleCarrier) -> Result<AttachedOwned, FeedErrorOwned> {
        let link = halves(Mortal::new(carrier, self.dies));
        let mut held = self.running.lock().await;
        let same = held.as_ref().is_some_and(|r| r.output == request.output);
        if same && held.as_ref().is_some_and(|r| r.inputs != request.inputs) {
            let why = "the inputs are not those that this output was begun with";
            return Err(FeedErrorOwned::Refused(why.into()));
        }
        if !same && !request.go_on.is_empty() {
            return Err(FeedErrorOwned::UnknownRun);
        }
        // it stays here until its task gave it back, so an attach that is given up meanwhile loses nothing
        let old = match held.as_mut() {
            // spirit-level: allow(T0001) one feed at a time: another attach waits until the one before has stopped
            Some(running) => running.stop().await,
            None => None,
        };
        *held = None;
        // one that gave nothing back has nothing for a caller that now takes tracks
        let old = old.filter(|t| same && matches!(t.writer, Writer::Back(_)) == gives_back(&request));
        // a caller that is refused from here on can only begin anew, so the feed is let go
        let (through, go_on) = match old {
            Some(through) => through.go_on(&request, link)?,
            None if request.go_on.is_empty() => (Through::begin(&request, link), vec![]),
            None => return Err(FeedErrorOwned::UnknownRun),
        };
        *held = Some(Running::start(request, through));
        Ok(AttachedOwned { go_on, limits: Limits::DEFAULT, wanted: vec![] })
    }

    async fn detach(&self) {
        let mut held = self.running.lock().await;
        if let Some(running) = held.as_mut() {
            // spirit-level: allow(T0001) one feed at a time: an attach waits until the one before has stopped
            drop(running.stop().await);
        }
        *held = None;
    }
}

/// The module.
pub struct FeedTrialModule {
    module: Described,
    feed: Feeds<GiveBack>,
}

#[expect(
    clippy::unused_async_trait_impl,
    reason = "the contract's trait is async, and the answer is at hand"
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

    async fn ping(&self, _cx: &CallContext, value: u32) -> Result<u32, CallError> {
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
    let dies = match std::env::var(DIES).ok().map(|text| text.parse()).transpose() {
        Ok(dies) => dies,
        Err(error) => {
            log(&format!("module_feed: {DIES}: {error}"));
            return ExitCode::FAILURE;
        }
    };
    let shape = feed_shape();
    served::run(
        FeedTrialModule {
            module: Described::new(shape.clone()),
            feed: Feeds::new(GiveBack { running: Mutex::new(None), dies }),
        },
        &shape,
    )
}
