//! A block feed over the link to a module (FEED-8).
//!
//! [attach] asks the module for a feed over a client's feed level and gives a [HostCarrier], the app's end of the link for
//! a sender and a receiver of `eventfull_feed`:
//!
//! ```ignore
//! let level = client.feed();
//! let links = Links {
//!     input: level.input().await?,
//!     output: level.output(),
//!     output_taken: level.output_taken().await?,
//!     input_taken: level.input_taken(),
//! };
//! let attached = running.call("attach", limit, feed::attach(&level, &cx, request, links)).await?;
//! ```
//!
//! What a program has taken is told apart from the frames, as a [Taken] of its own stream each way. The credit of the link
//! does not say it: a frame counts there once it has arrived in a queue.
//!
//! The module is not trusted. A frame out of order or a count that cannot be breaks the carrier.

use std::error::Error as StdError;
use std::fmt;
use std::mem;
use std::pin::Pin;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::task::{Context, Poll, Wake, Waker, ready};
use std::time::Duration;

use eventfull_feed::{Broken, Carrier};
use eventfull_feed_api::{AttachOwned, AttachedOwned, Bad, Feed, FeedErrorOwned, FrameOwned, OUTPUT_WINDOW, Taken};
use shrink_wrap::{DeserializeShrinkWrapOwned, SerializeShrinkWrapOwned};
use tokio::time::{Instant, Sleep, sleep};
use wire_weaver::CallContext;
use wire_weaver_client::{CreditConfig, PositionedStream, PreparedStreamOpen, Run, Sink, StreamError, StreamEvent};

use crate::link::lock;
use crate::start::LinkError;

/// The window of the counts from the module, in bytes.
///
/// The smallest there is: an honest module sends a count only when the one before was read here, so at most one is on the
/// way and the next is the newest. A test over the pipes of a module holds wire_weaver to it.
///
/// The client does not hold a module to it. It ends the link only past the largest first grant a module may choose, which
/// is 4 MiB, so what bounds a module that floods is how its counts are read: each has to rise.
const COUNTS_WINDOW: u32 = 1;
/// The most counts read in one poll. An honest module has one on the way.
const COUNTS_AT_ONCE: usize = 16;
/// The most counts of other attaches in one attach. An honest module sends none, as each attach has streams of its own.
const OTHER_COUNTS_MAX: usize = 16;
/// How long [FrameOwned::Finish] is held back for the other side to have its count.
///
/// This side has every item by then. A second is far more than a count needs over a pipe.
const FINISH_HOLD_MAX: Duration = Duration::from_secs(1);

/// The four streams of a feed level, from the module's generated client. Not open yet.
pub struct Links {
    /// Frames into the module.
    pub input: Sink<FrameOwned>,
    /// Frames out of the module.
    pub output: PreparedStreamOpen<(), PositionedStream<FrameOwned>>,
    /// How many frames of the output this program has taken.
    pub output_taken: Sink<Taken>,
    /// How many frames of the input the module's program has taken.
    pub input_taken: PreparedStreamOpen<(), PositionedStream<Taken>>,
}

/// Starts a feed over `links`, or goes on with one: the module's answer, checked by itself, and this end of the link.
///
/// The number of `request` counts over all attaches to one module: a new feed in a living module goes on with the next one.
///
/// Attaches to one module never overlap: wait for the end of this one, or drop it, before the next. The streams of all
/// attaches have the same places on the link and carry no number, so those of one would open in the feed of the other.
/// Drop the carrier of an earlier attach first for the same reason.
///
/// After an error other than [AttachError::Refused] the module may have a feed that nobody reads: attach again or detach.
///
/// It waits for the module without a limit of its own: call it through `Running::call`.
///
/// # Errors
///
/// The module refuses, its answer breaks the contract, or the link fails.
pub async fn attach<F: Feed>(
    feed: &F,
    cx: &CallContext,
    request: AttachOwned,
    links: Links,
) -> Result<(AttachedOwned, HostCarrier), AttachError> {
    let number = request.number;
    let answer = ask(feed, cx, request).await?;
    let Links { mut input, output, mut output_taken, input_taken } = links;
    // a module may compute for minutes before it takes a frame
    let patient = CreditConfig { stall_timeout: None, ..CreditConfig::default() };
    input.set_credit_config(patient);
    output_taken.set_credit_config(patient);
    output_taken.open().await.map_err(|e| AttachError::Open(LinkError::of(&e)))?;
    let input_taken = input_taken.window(COUNTS_WINDOW).with_call_context(cx).call().await;
    let input_taken = input_taken.map_err(|e| AttachError::Open(LinkError::of(&e)))?;
    let output = output.window(OUTPUT_WINDOW.get()).with_call_context(cx).call().await;
    let output = output.map_err(|e| AttachError::Open(LinkError::of(&e)))?;
    input.open().await.map_err(|e| AttachError::Open(LinkError::of(&e)))?;
    let ends = Ends {
        input: Box::new(input),
        output: Arrivals::over(Box::new(output)),
        output_taken: Box::new(output_taken),
        input_taken: Arrivals::over(Box::new(input_taken)),
    };
    let carrier = HostCarrier::start(number, ends).await.map_err(AttachError::Link)?;
    Ok((answer, carrier))
}

/// The module's answer to `request`, checked.
async fn ask<F: Feed>(feed: &F, cx: &CallContext, request: AttachOwned) -> Result<AttachedOwned, AttachError> {
    match feed.attach(cx, request).await {
        Ok(answer) => answer.check().map(|()| answer).map_err(AttachError::Answer),
        Err(e) => Err(match e.into_api() {
            Ok(refused) => AttachError::Refused(refused.shown()),
            Err(failed) => AttachError::Call(LinkError::of(&failed)),
        }),
    }
}

/// Why a feed did not start. Words of the module are cleaned and cut in each of them.
#[derive(Debug)]
pub enum AttachError {
    /// The module refuses, and why.
    Refused(FeedErrorOwned),
    /// The module's answer breaks the contract.
    Answer(Bad),
    /// The call failed.
    Call(LinkError),
    /// A stream did not open.
    Open(LinkError),
    /// The streams opened and did not start as they must.
    Link(LinkFault),
}

impl fmt::Display for AttachError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Refused(FeedErrorOwned::UnknownRun) => "the module holds nothing of this output: it was started anew",
            Self::Refused(FeedErrorOwned::Ahead(track)) => {
                return write!(f, "the module refuses to go on past what it has sent of track {}", track.get());
            }
            Self::Refused(FeedErrorOwned::TooManyTracks { at_most }) => {
                return write!(f, "the module takes at most {at_most} tracks");
            }
            Self::Refused(FeedErrorOwned::Bad(how)) => return write!(f, "the module says that the attach is wrong: {how}"),
            Self::Refused(FeedErrorOwned::Refused(why)) => return write!(f, "the module refuses the feed: {why}"),
            Self::Refused(_) => "the module refuses the feed for a reason that this app does not know",
            Self::Answer(_) => "the module's answer to an attach breaks the contract",
            Self::Call(_) => "the module did not answer the attach",
            Self::Open(_) => "a stream of the feed did not open",
            Self::Link(_) => "the feed's link broke at its start",
        })
    }
}

/// A stream that did not open, or a call that the program's end left without an answer.
impl From<wire_weaver::call::Error> for AttachError {
    fn from(error: wire_weaver::call::Error) -> Self {
        Self::Call(LinkError::of(&error))
    }
}

impl StdError for AttachError {
    fn source(&self) -> Option<&(dyn StdError + 'static)> {
        match self {
            Self::Refused(_) => None,
            Self::Answer(e) => Some(e),
            Self::Call(e) | Self::Open(e) => Some(e),
            Self::Link(e) => Some(e),
        }
    }
}

/// Why a feed's link to a module broke: the cause in a carrier's [Broken].
#[derive(Debug, Clone)]
pub enum LinkFault {
    /// The module closed its side of the feed.
    Closed,
    /// The link to the module is gone.
    Disconnected,
    /// A stream failed. Words of the module in it are cleaned and cut.
    Stream(LinkError),
    /// Something of a stream is missing or comes again, which this kind of stream never does by itself.
    OutOfOrder {
        /// The position that comes next.
        expected: u64,
        /// The position that came.
        came: u64,
    },
    /// A stream was resumed. A feed goes on by a new attach only.
    Resumed,
    /// The module said that it took a number of frames that cannot be.
    WrongCount {
        /// What it said.
        said: u64,
        /// What it had said before: each count is higher than the one before.
        before: u64,
        /// How many frames were sent: a count is never above it.
        sent: u64,
    },
    /// The module went on with counts of other attaches.
    OtherCounts,
    /// The module's first count is not of this attach, or not 0.
    WrongStart,
    /// This program sent a frame while the carrier was not ready.
    NotReady,
}

impl fmt::Display for LinkFault {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Closed => f.write_str("the module closed the feed"),
            Self::Disconnected => f.write_str("the link to the module is gone"),
            Self::Stream(_) => f.write_str("a stream of the feed failed"),
            Self::OutOfOrder { expected, came } => write!(f, "the module's stream is at {came}, expected {expected}"),
            Self::Resumed => f.write_str("a stream of the feed was resumed by itself"),
            Self::WrongCount { said, before, sent } => {
                write!(f, "the module says it took {said} frames, after {before} and of {sent} sent")
            }
            Self::OtherCounts => f.write_str("the module goes on with counts of other attaches"),
            Self::WrongStart => f.write_str("the module's counts do not start with this attach"),
            Self::NotReady => f.write_str("a frame was sent before the carrier was ready for it"),
        }
    }
}

impl StdError for LinkFault {
    fn source(&self) -> Option<&(dyn StdError + 'static)> {
        match self {
            Self::Stream(e) => Some(e),
            _ => None,
        }
    }
}

impl From<StreamError> for LinkFault {
    fn from(e: StreamError) -> Self {
        Self::Stream(LinkError::of(&e))
    }
}

type BoxFuture<T> = Pin<Box<dyn Future<Output = T> + Send>>;
/// A place that is busy with an item, and comes back with how it went.
type Busy<T> = BoxFuture<(Box<dyn Put<T>>, Result<(), StreamError>)>;
/// A stream that waits for its next item, and comes back with it.
type Waiting<T> = BoxFuture<(Box<dyn Get<T>>, Result<Came<T>, LinkFault>)>;

/// Where items of a kind go.
trait Put<T>: Send {
    /// Sends `item` if it can go now.
    fn try_put(&mut self, item: &T) -> Result<bool, StreamError>;
    /// Sends `item` once there is room.
    fn put(self: Box<Self>, item: T) -> Busy<T>;
    /// Sends `item` and waits until it has arrived on the other side.
    fn put_answered(self: Box<Self>, item: T) -> Busy<T>;
}

impl<T: SerializeShrinkWrapOwned + Send + Sync + 'static> Put<T> for Sink<T> {
    fn try_put(&mut self, item: &T) -> Result<bool, StreamError> {
        self.try_send_owned(item)
    }

    fn put(mut self: Box<Self>, item: T) -> Busy<T> {
        Box::pin(async move {
            let sent = self.send_owned(item).await;
            (self as Box<dyn Put<T>>, sent)
        })
    }

    fn put_answered(mut self: Box<Self>, item: T) -> Busy<T> {
        Box::pin(async move {
            let mut sent = self.send_owned(item).await;
            if sent.is_ok() {
                sent = self.flush().await;
            }
            (self as Box<dyn Put<T>>, sent)
        })
    }
}

/// An item of a stream at its position.
struct Came<T> {
    position: u64,
    units: u64,
    item: T,
}

/// Where items of a kind come from.
trait Get<T>: Send {
    fn get(self: Box<Self>) -> Waiting<T>;
}

impl<T: DeserializeShrinkWrapOwned + Send + 'static> Get<T> for PositionedStream<T> {
    fn get(mut self: Box<Self>) -> Waiting<T> {
        Box::pin(async move {
            let came = match self.recv_event().await {
                Ok(event) => plain(event),
                Err(e) => Err(e.into()),
            };
            (self as Box<dyn Get<T>>, came)
        })
    }
}

/// The item of `event`, where it is one of a stream that runs from its open to its end without a break.
fn plain<T>(event: StreamEvent<T>) -> Result<Came<T>, LinkFault> {
    match event {
        StreamEvent::Item { pos, units, run: Run::Live, value, .. } => Ok(Came { position: pos, units, item: value }),
        StreamEvent::Gap { at, units, .. } => Err(LinkFault::OutOfOrder { expected: at, came: at.saturating_add(units) }),
        StreamEvent::Closed => Err(LinkFault::Closed),
        StreamEvent::Disconnected => Err(LinkFault::Disconnected),
        // a feed goes on by a new attach, never by itself over another link
        StreamEvent::Item { .. } | StreamEvent::Resumed { .. } | StreamEvent::BackfillDone => Err(LinkFault::Resumed),
    }
}

/// A stream read item by item, each position once and in order.
struct Arrivals<T> {
    next: u64,
    /// None once it failed or was let go.
    waiting: Option<Waiting<T>>,
}

impl<T> Arrivals<T> {
    /// The items of `stream` from position 0 on, wherever the module says that it starts: an attach has streams of its own.
    fn over(stream: Box<dyn Get<T>>) -> Self {
        Self { next: 0, waiting: Some(stream.get()) }
    }

    /// Lets go of the stream. Nothing comes any more.
    fn stop(&mut self) {
        self.waiting = None;
    }

    /// The next item. Pending for ever after an error, which is given once.
    fn poll_next(&mut self, cx: &mut Context<'_>) -> Poll<Result<T, LinkFault>> {
        let Some(waiting) = &mut self.waiting else {
            return Poll::Pending;
        };
        let (stream, came) = ready!(waiting.as_mut().poll(cx));
        self.waiting = None;
        let came = came?;
        if came.position != self.next || came.units != 1 {
            return Poll::Ready(Err(LinkFault::OutOfOrder { expected: self.next, came: came.position }));
        }
        self.next = self.next.saturating_add(1);
        self.waiting = Some(stream.get());
        Poll::Ready(Ok(came.item))
    }
}

/// A sink that takes one item at a time.
enum Way<T> {
    Free(Box<dyn Put<T>>),
    Busy(Busy<T>),
    /// It failed.
    Gone,
}

impl<T> Way<T> {
    /// Ready once it is free, or with why it is gone. That is given once; then it is ready and [Way::Gone].
    fn poll_free(&mut self, cx: &mut Context<'_>) -> Poll<Result<(), StreamError>> {
        if let Self::Busy(busy) = self {
            let (place, done) = ready!(busy.as_mut().poll(cx));
            *self = if done.is_ok() { Self::Free(place) } else { Self::Gone };
            return Poll::Ready(done);
        }
        Poll::Ready(Ok(()))
    }

    /// Starts to send `item` and to wait for its arrival. Only a free way does.
    fn put_answered(&mut self, item: T) {
        *self = match mem::replace(self, Self::Gone) {
            Self::Free(place) => Self::Busy(place.put_answered(item)),
            other => other,
        };
    }
}

/// The open streams of an attach.
struct Ends {
    input: Box<dyn Put<FrameOwned>>,
    output: Arrivals<FrameOwned>,
    output_taken: Box<dyn Put<Taken>>,
    input_taken: Arrivals<Taken>,
}

/// The tasks that use the carrier. Either call moves everything the link has to do, so each change wakes both.
#[derive(Default)]
struct Tasks(Mutex<Both>);

/// The wakers of the last [Carrier::poll_ready] and the last [Carrier::poll_receive]. They stay after they are woken.
///
/// A waker may run anything when it is cloned, woken or dropped, so none of that happens under the lock. That is why each
/// is shared: a clone of the [Arc] runs nothing.
#[derive(Default)]
struct Both {
    ready: Option<Arc<Waker>>,
    receive: Option<Arc<Waker>>,
}

impl Tasks {
    /// Keeps the waker of `cx` in the place that `of` names.
    fn keep(&self, of: fn(&mut Both) -> &mut Option<Arc<Waker>>, cx: &Context<'_>) {
        let is_kept = of(&mut lock(&self.0)).as_ref().is_some_and(|kept| kept.will_wake(cx.waker()));
        if !is_kept {
            let waker = Arc::new(cx.waker().clone());
            let earlier = of(&mut lock(&self.0)).replace(waker);
            // the lock is free again by now
            drop(earlier);
        }
    }

    fn wake_ready(&self) {
        let waker = lock(&self.0).ready.clone();
        if let Some(waker) = waker {
            waker.wake_by_ref();
        }
    }

    fn wake_receive(&self) {
        let waker = lock(&self.0).receive.clone();
        if let Some(waker) = waker {
            waker.wake_by_ref();
        }
    }
}

impl Wake for Tasks {
    fn wake(self: Arc<Self>) {
        self.wake_by_ref();
    }

    fn wake_by_ref(self: &Arc<Self>) {
        self.wake_ready();
        self.wake_receive();
    }
}

/// The app's end of a feed's link to a module, for one attach.
///
/// Dropping it asks the module to close its end, which it may never hear: the request is left out when the link's queue is
/// full, and nothing waits for it. Only a detach or a new attach surely ends the module's side, so call one of them after.
///
/// A link that is torn exactly while the last count is on its way shows a complete feed as broken to the side that sent
/// it. No protocol can rule that out: attach again, and the other side answers that it has everything.
pub struct HostCarrier {
    /// The number of the attach.
    attach: u32,
    tasks: Arc<Tasks>,
    /// The tasks as the waker of everything the link does.
    waker: Waker,

    input: Way<FrameOwned>,
    sent: u64,
    /// How many of them the module's program has taken.
    taken: u64,
    /// The count that [Carrier::taken] gave last. A break waits until the newest was seen.
    seen: AtomicU64,
    input_taken: Arrivals<Taken>,
    /// How many counts of other attaches came.
    other_counts: usize,
    send_fault: Option<LinkFault>,

    output: Arrivals<FrameOwned>,
    /// The next frame for this program.
    came: Option<FrameOwned>,
    /// How many frames this program has taken.
    received: u64,
    /// The last count that went to the module.
    told: u64,
    output_taken: Way<Taken>,
    /// [FrameOwned::Finish] is taken and counted, and waits until the module has the count.
    finish: bool,
    /// Until when it waits.
    hold: Pin<Box<Sleep>>,
    receive_fault: Option<LinkFault>,
}

impl fmt::Debug for HostCarrier {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("HostCarrier")
            .field("attach", &self.attach)
            .field("sent", &self.sent)
            .field("taken", &self.taken)
            .field("received", &self.received)
            .field("send_fault", &self.send_fault)
            .field("receive_fault", &self.receive_fault)
            .finish_non_exhaustive()
    }
}

impl HostCarrier {
    /// The carrier over `ends`, once the module's first count is here.
    ///
    /// Reading it gives the module the window of its counts, so that from the first frame on it knows when a count of its
    /// own is read.
    async fn start(attach: u32, mut ends: Ends) -> Result<Self, LinkFault> {
        let first = std::future::poll_fn(|cx| ends.input_taken.poll_next(cx)).await?;
        if first != (Taken { attach, frames: 0 }) {
            return Err(LinkFault::WrongStart);
        }
        let tasks = Arc::new(Tasks::default());
        Ok(Self {
            attach,
            waker: Waker::from(Arc::clone(&tasks)),
            tasks,
            input: Way::Free(ends.input),
            sent: 0,
            taken: 0,
            seen: AtomicU64::new(0),
            input_taken: ends.input_taken,
            other_counts: 0,
            send_fault: None,
            output: ends.output,
            came: None,
            received: 0,
            told: 0,
            output_taken: Way::Free(ends.output_taken),
            finish: false,
            // made here, on the runtime of the link: a carrier may be polled from anywhere
            hold: Box::pin(sleep(FINISH_HOLD_MAX)),
            receive_fault: None,
        })
    }

    /// Breaks both ways, unless they are broken already.
    fn fail(&mut self, fault: &LinkFault) {
        self.fail_send(fault);
        if self.receive_fault.is_none() {
            self.receive_fault = Some(fault.clone());
            self.tasks.wake_by_ref();
        }
    }

    /// Breaks the way into the module. The frames that come out may go on.
    fn fail_send(&mut self, fault: &LinkFault) {
        if self.send_fault.is_none() {
            self.send_fault = Some(fault.clone());
            self.tasks.wake_by_ref();
        }
    }

    /// Does all that the link can do now.
    fn drive(&mut self) {
        let waker = self.waker.clone();
        let cx = &mut Context::from_waker(&waker);
        self.read_counts(cx);
        // read ahead by one frame, so that a break is seen by who only sends
        if self.came.is_none()
            && self.receive_fault.is_none()
            && let Poll::Ready(came) = self.output.poll_next(cx)
        {
            match came {
                Ok(frame) => {
                    self.came = Some(frame);
                    self.tasks.wake_receive();
                }
                Err(fault) => self.fail(&fault),
            }
        }
        if let Poll::Ready(Err(e)) = self.input.poll_free(cx) {
            self.fail_send(&e.into());
        }
        self.tell(cx);
    }

    /// Reads how many frames the module's program has taken.
    fn read_counts(&mut self, cx: &mut Context<'_>) {
        for _ in 0..COUNTS_AT_ONCE {
            let taken = match self.input_taken.poll_next(cx) {
                Poll::Pending => return,
                Poll::Ready(Err(fault)) => return self.fail_send(&fault),
                Poll::Ready(Ok(taken)) => taken,
            };
            if let Err(fault) = self.count(taken) {
                // after a lie no count is believed. After any other fault the last one may still be on its way
                self.input_taken.stop();
                return self.fail(&fault);
            }
        }
        cx.waker().wake_by_ref();
    }

    /// Takes a count of the module. Each has to say something new, so there are no more of them than frames sent.
    fn count(&mut self, taken: Taken) -> Result<(), LinkFault> {
        if taken.attach != self.attach {
            // it says nothing about this attach
            self.other_counts += 1;
            return if self.other_counts > OTHER_COUNTS_MAX {
                Err(LinkFault::OtherCounts)
            } else {
                Ok(())
            };
        }
        if taken.frames <= self.taken || taken.frames > self.sent {
            return Err(LinkFault::WrongCount { said: taken.frames, before: self.taken, sent: self.sent });
        }
        self.taken = taken.frames;
        self.tasks.wake_ready();
        Ok(())
    }

    /// Tells the module how many frames this program has taken: the newest count, once the one before has arrived.
    fn tell(&mut self, cx: &mut Context<'_>) {
        // twice at most: a count starts here, and a place that is free at once has nothing newer to send
        while let Poll::Ready(arrived) = self.output_taken.poll_free(cx) {
            if let Err(e) = arrived {
                return self.fail_send(&e.into());
            }
            if self.told == self.received || matches!(self.output_taken, Way::Gone) {
                return;
            }
            self.told = self.received;
            self.output_taken.put_answered(Taken { attach: self.attach, frames: self.received });
        }
    }

    /// Whether the module has the newest count, or will never have it.
    fn is_told(&self) -> bool {
        match self.output_taken {
            Way::Free(_) => self.told == self.received,
            Way::Busy(_) => false,
            Way::Gone => true,
        }
    }
}

fn broken(fault: &LinkFault) -> Broken {
    Broken { cause: Some(Box::new(fault.clone())) }
}

impl Carrier for HostCarrier {
    fn poll_ready(&mut self, cx: &mut Context<'_>) -> Poll<Result<(), Broken>> {
        self.tasks.keep(|both| &mut both.ready, cx);
        self.drive();
        if let Some(fault) = &self.send_fault {
            // the sender looks at the count first: with it, the feed may be complete
            if self.taken > *self.seen.get_mut() {
                *self.seen.get_mut() = self.taken;
                cx.waker().wake_by_ref();
                return Poll::Pending;
            }
            return Poll::Ready(Err(broken(fault)));
        }
        if matches!(self.input, Way::Free(_)) {
            Poll::Ready(Ok(()))
        } else {
            Poll::Pending
        }
    }

    fn send(&mut self, frame: FrameOwned) -> Result<(), Broken> {
        if self.send_fault.is_none() {
            match mem::replace(&mut self.input, Way::Gone) {
                Way::Free(mut place) => match place.try_put(&frame) {
                    Ok(true) => self.input = Way::Free(place),
                    // waits in the carrier for the link's credit
                    Ok(false) => {
                        self.input = Way::Busy(place.put(frame));
                        // the next poll of either call moves it
                        self.tasks.wake_by_ref();
                    }
                    Err(e) => self.fail_send(&e.into()),
                },
                Way::Busy(_) | Way::Gone => self.fail(&LinkFault::NotReady),
            }
        }
        if let Some(fault) = &self.send_fault {
            return Err(broken(fault));
        }
        self.sent += 1;
        Ok(())
    }

    /// The next frame from the module. [FrameOwned::Finish] comes once the module has its count or is gone, and at the
    /// latest after a second.
    fn poll_receive(&mut self, cx: &mut Context<'_>) -> Poll<Result<FrameOwned, Broken>> {
        self.tasks.keep(|both| &mut both.receive, cx);
        self.drive();
        if !self.finish {
            let Some(frame) = self.came.take() else {
                return self.receive_fault.as_ref().map_or(Poll::Pending, |fault| Poll::Ready(Err(broken(fault))));
            };
            self.received += 1;
            self.finish = frame == FrameOwned::Finish;
            // its count goes out, and the next frame or a break is waited for
            self.drive();
            if !self.finish {
                return Poll::Ready(Ok(frame));
            }
            self.hold.as_mut().reset(Instant::now() + FINISH_HOLD_MAX);
        }
        if !self.is_told() && self.receive_fault.is_none() {
            // a module that never takes the count does not keep the end of a complete feed from the app
            ready!(self.hold.as_mut().poll(cx));
        }
        self.finish = false;
        Poll::Ready(Ok(FrameOwned::Finish))
    }

    fn taken(&self) -> u64 {
        self.seen.store(self.taken, Ordering::Relaxed);
        self.taken
    }
}

#[cfg(test)]
mod tests {
    use std::collections::VecDeque;
    use std::sync::atomic::AtomicUsize;

    use eventfull_feed_api::{DELAY_MAX, Late, Limits, Position, RunId};
    use futures_lite::future::block_on;
    use tokio::runtime::{Builder, EnterGuard, Handle, Runtime};
    use wire_weaver::call::{CallError, Error as CallFailed, ItemSource, ItemStream};
    use wire_weaver::stream::{Cursor, Positioned};
    use ww_tape::{ItemNum, TrackNum};

    use super::*;

    /// The number of the attach that the tests run.
    const ATTACH: u32 = 5;
    const OUTPUT: RunId = RunId { record: [7; 16], nonce: 1 };

    /// A runtime whose timers never fire, as nobody drives it: these tests poll by hand.
    fn undriven() -> &'static Runtime {
        static RUNTIME: std::sync::OnceLock<Runtime> = std::sync::OnceLock::new();
        RUNTIME.get_or_init(|| Builder::new_current_thread().enable_time().build().expect("a runtime"))
    }

    /// Enters a runtime for the timer of a new carrier, unless the test runs in one.
    fn timers() -> Option<EnterGuard<'static>> {
        Handle::try_current().is_err().then(|| undriven().enter())
    }

    /// A runtime whose time stands until every task waits for a timer.
    fn paused() -> Runtime {
        Builder::new_current_thread().enable_time().start_paused(true).build().expect("a runtime")
    }

    /// Counts how often it is woken.
    #[derive(Default)]
    struct Woken(AtomicUsize);

    impl Wake for Woken {
        fn wake(self: Arc<Self>) {
            self.0.fetch_add(1, Ordering::Relaxed);
        }
    }

    /// A task that a test polls by hand.
    struct Task {
        woken: Arc<Woken>,
        waker: Waker,
    }

    impl Task {
        fn new() -> Self {
            let woken = Arc::new(Woken::default());
            Self { waker: Waker::from(Arc::clone(&woken)), woken }
        }

        /// Whether it was woken since the last look.
        fn was_woken(&self) -> bool {
            self.woken.0.swap(0, Ordering::Relaxed) > 0
        }
    }

    /// A sink of the link, by hand: how much it takes, and whether the other side says that items arrived.
    struct Pipe<T>(Arc<Mutex<PipeState<T>>>);

    struct PipeState<T> {
        items: Vec<T>,
        room: usize,
        answers: bool,
        gone: bool,
        waker: Option<Waker>,
    }

    impl<T> Clone for Pipe<T> {
        fn clone(&self) -> Self {
            Self(Arc::clone(&self.0))
        }
    }

    impl<T> Pipe<T> {
        fn new(room: usize) -> Self {
            Self(Arc::new(Mutex::new(PipeState { items: Vec::new(), room, answers: true, gone: false, waker: None })))
        }

        /// Changes the pipe and wakes who waits for it.
        fn set(&self, change: impl FnOnce(&mut PipeState<T>)) {
            let mut s = lock(&self.0);
            change(&mut s);
            let waker = s.waker.take();
            drop(s);
            if let Some(waker) = waker {
                waker.wake();
            }
        }

        fn items(&self) -> Vec<T>
        where
            T: Clone,
        {
            lock(&self.0).items.clone()
        }
    }

    impl<T: Clone + Send + 'static> Pipe<T> {
        fn busy(self: Box<Self>, item: T, answered: bool) -> Busy<T> {
            let mut item = Some(item);
            let mut place = Some(self);
            Box::pin(std::future::poll_fn(move |cx| {
                let Some(pipe) = &place else { return Poll::Pending };
                let mut s = lock(&pipe.0);
                if !s.gone {
                    if s.room > 0
                        && let Some(item) = item.take()
                    {
                        s.room -= 1;
                        s.items.push(item);
                    }
                    if item.is_some() || (answered && !s.answers) {
                        s.waker = Some(cx.waker().clone());
                        return Poll::Pending;
                    }
                }
                let done = if s.gone { Err(StreamError::Closed) } else { Ok(()) };
                drop(s);
                place.take().map_or(Poll::Pending, |p| Poll::Ready((p as Box<dyn Put<T>>, done)))
            }))
        }
    }

    impl<T: Clone + Send + 'static> Put<T> for Pipe<T> {
        fn try_put(&mut self, item: &T) -> Result<bool, StreamError> {
            let mut s = lock(&self.0);
            if s.gone {
                return Err(StreamError::Closed);
            }
            if s.room == 0 {
                return Ok(false);
            }
            s.room -= 1;
            s.items.push(item.clone());
            Ok(true)
        }

        fn put(self: Box<Self>, item: T) -> Busy<T> {
            self.busy(item, false)
        }

        fn put_answered(self: Box<Self>, item: T) -> Busy<T> {
            self.busy(item, true)
        }
    }

    /// A stream of the link, by hand.
    struct Source<T>(Arc<Mutex<SourceState<T>>>);

    struct SourceState<T> {
        next: u64,
        events: VecDeque<Result<Came<T>, LinkFault>>,
        waker: Option<Waker>,
    }

    impl<T> Clone for Source<T> {
        fn clone(&self) -> Self {
            Self(Arc::clone(&self.0))
        }
    }

    impl<T> Source<T> {
        fn new() -> Self {
            Self(Arc::new(Mutex::new(SourceState { next: 0, events: VecDeque::new(), waker: None })))
        }

        fn event(&self, event: Result<Came<T>, LinkFault>) {
            let mut s = lock(&self.0);
            s.events.push_back(event);
            let waker = s.waker.take();
            drop(s);
            if let Some(waker) = waker {
                waker.wake();
            }
        }

        fn put(&self, item: T) {
            let position = {
                let mut s = lock(&self.0);
                s.next += 1;
                s.next - 1
            };
            self.event(Ok(Came { position, units: 1, item }));
        }

        fn waiting(&self) -> usize {
            lock(&self.0).events.len()
        }
    }

    impl<T: Send + 'static> Get<T> for Source<T> {
        fn get(self: Box<Self>) -> Waiting<T> {
            let mut stream = Some(self);
            Box::pin(std::future::poll_fn(move |cx| {
                let Some(source) = &stream else { return Poll::Pending };
                let mut s = lock(&source.0);
                let Some(event) = s.events.pop_front() else {
                    s.waker = Some(cx.waker().clone());
                    return Poll::Pending;
                };
                drop(s);
                stream.take().map_or(Poll::Pending, |r| Poll::Ready((r as Box<dyn Get<T>>, event)))
            }))
        }
    }

    /// The module's side of the link, by hand.
    struct Module {
        input: Pipe<FrameOwned>,
        output: Source<FrameOwned>,
        output_taken: Pipe<Taken>,
        input_taken: Source<Taken>,
    }

    impl Module {
        /// A link whose input has room for `room` frames.
        fn new(room: usize) -> Self {
            Self {
                input: Pipe::new(room),
                output: Source::new(),
                output_taken: Pipe::new(usize::MAX),
                input_taken: Source::new(),
            }
        }

        fn ends(&self) -> Ends {
            Ends {
                input: Box::new(self.input.clone()),
                output: Arrivals::over(Box::new(self.output.clone())),
                output_taken: Box::new(self.output_taken.clone()),
                input_taken: Arrivals::over(Box::new(self.input_taken.clone())),
            }
        }

        fn start(room: usize) -> (Self, HostCarrier) {
            let module = Self::new(room);
            module.took(ATTACH, 0);
            let _timers = timers();
            let carrier = block_on(HostCarrier::start(ATTACH, module.ends())).expect("it starts");
            (module, carrier)
        }

        fn took(&self, attach: u32, frames: u64) {
            self.input_taken.put(Taken { attach, frames });
        }

        /// The counts that the host has told.
        fn told(&self) -> Vec<u64> {
            let counts = self.output_taken.items();
            assert!(counts.iter().all(|t| t.attach == ATTACH), "each names the attach");
            counts.iter().map(|t| t.frames).collect()
        }
    }

    /// A frame that differs from others by `n`.
    fn frame(n: u32) -> FrameOwned {
        FrameOwned::Late(Late { track: TrackNum::new(n + 1), items: 1 })
    }

    fn ready(carrier: &mut HostCarrier, task: &Task) -> Poll<Result<(), Broken>> {
        carrier.poll_ready(&mut Context::from_waker(&task.waker))
    }

    fn receive(carrier: &mut HostCarrier, task: &Task) -> Poll<Result<FrameOwned, Broken>> {
        carrier.poll_receive(&mut Context::from_waker(&task.waker))
    }

    fn cause(broken: Broken) -> LinkFault {
        *broken.cause.expect("a break has its cause").downcast::<LinkFault>().expect("a fault of the link")
    }

    fn send_fault(carrier: &mut HostCarrier) -> LinkFault {
        match ready(carrier, &Task::new()) {
            Poll::Ready(Err(b)) => cause(b),
            other => panic!("not broken: {other:?}"),
        }
    }

    fn receive_fault(carrier: &mut HostCarrier) -> LinkFault {
        match receive(carrier, &Task::new()) {
            Poll::Ready(Err(b)) => cause(b),
            other => panic!("not broken: {other:?}"),
        }
    }

    #[test]
    fn frames_go_both_ways_in_order() {
        let (module, mut carrier) = Module::start(10);
        let task = Task::new();
        for n in 0..3 {
            assert!(matches!(ready(&mut carrier, &task), Poll::Ready(Ok(()))), "there is room");
            carrier.send(frame(n)).expect("the link is there");
            module.output.put(frame(100 + n));
        }
        assert_eq!(module.input.items(), [frame(0), frame(1), frame(2)]);
        for n in 100..103 {
            assert!(matches!(receive(&mut carrier, &task), Poll::Ready(Ok(f)) if f == frame(n)), "frame {n}");
        }
        assert!(receive(&mut carrier, &task).is_pending(), "nothing more came");
    }

    #[test]
    fn a_full_link_stops_the_sender_until_it_takes_the_frame() {
        let (module, mut carrier) = Module::start(1);
        let (sender, receiver) = (Task::new(), Task::new());
        carrier.send(frame(0)).expect("there is room");
        assert!(ready(&mut carrier, &sender).is_ready(), "one frame may wait in the carrier");
        carrier.send(frame(1)).expect("it waits in the carrier");
        assert!(ready(&mut carrier, &sender).is_pending());
        assert!(receive(&mut carrier, &receiver).is_pending());
        sender.was_woken();
        module.input.set(|p| p.room = 5);
        assert!(sender.was_woken(), "the sender is woken for the room");
        assert!(ready(&mut carrier, &sender).is_ready());
        assert_eq!(module.input.items(), [frame(0), frame(1)], "each once, in order");
    }

    #[test]
    fn a_frame_sent_without_room_breaks_the_carrier() {
        let (_module, mut carrier) = Module::start(0);
        carrier.send(frame(0)).expect("it waits in the carrier");
        let refused = carrier.send(frame(1)).expect_err("one waits already");
        assert!(matches!(cause(refused), LinkFault::NotReady));
        assert!(matches!(receive_fault(&mut carrier), LinkFault::NotReady));
    }

    #[test]
    fn taken_counts_what_the_modules_program_took_and_wakes_the_sender() {
        let (module, mut carrier) = Module::start(10);
        let task = Task::new();
        for n in 0..3 {
            carrier.send(frame(n)).expect("there is room");
        }
        assert!(ready(&mut carrier, &task).is_ready());
        assert_eq!(carrier.taken(), 0, "frames in the module's queue are not taken");
        task.was_woken();
        module.took(ATTACH, 2);
        assert!(task.was_woken(), "woken by the count though the last answer was ready");
        assert!(ready(&mut carrier, &task).is_ready());
        assert_eq!(carrier.taken(), 2);
    }

    #[test]
    fn a_count_that_the_receiver_reads_wakes_the_sender() {
        let (module, mut carrier) = Module::start(10);
        let (sender, receiver) = (Task::new(), Task::new());
        carrier.send(frame(0)).expect("there is room");
        assert!(ready(&mut carrier, &sender).is_ready());
        module.took(ATTACH, 1);
        sender.was_woken();
        assert!(receive(&mut carrier, &receiver).is_pending());
        assert!(sender.was_woken(), "the other call found the count");
        assert_eq!(carrier.taken(), 1);
    }

    #[test]
    fn a_count_of_an_earlier_attach_is_not_counted() {
        let (module, mut carrier) = Module::start(10);
        let task = Task::new();
        carrier.send(frame(0)).expect("there is room");
        module.took(ATTACH - 1, 1);
        module.took(ATTACH - 1, 900);
        assert!(ready(&mut carrier, &task).is_ready(), "it speaks of another attach");
        assert_eq!(carrier.taken(), 0);
        module.took(ATTACH, 1);
        assert!(ready(&mut carrier, &task).is_ready());
        assert_eq!(carrier.taken(), 1);
    }

    #[test]
    fn a_count_above_what_was_sent_or_going_down_breaks_the_link() {
        for (counts, lie) in [(&[3_u64][..], (3, 0, 2)), (&[2, 1][..], (1, 2, 2))] {
            let (module, mut carrier) = Module::start(10);
            carrier.send(frame(0)).expect("there is room");
            carrier.send(frame(1)).expect("there is room");
            for count in counts {
                module.took(ATTACH, *count);
            }
            assert!(receive(&mut carrier, &Task::new()).is_ready(), "both ways break");
            carrier.taken();
            let LinkFault::WrongCount { said, before, sent } = send_fault(&mut carrier) else {
                panic!("another fault");
            };
            assert_eq!((said, before, sent), lie);
            assert!(matches!(receive_fault(&mut carrier), LinkFault::WrongCount { .. }));
        }
    }

    #[test]
    fn a_flood_of_counts_does_not_hold_the_task() {
        let (module, mut carrier) = Module::start(usize::MAX);
        let task = Task::new();
        for n in 0..=COUNTS_AT_ONCE {
            carrier.send(frame(0)).expect("there is room");
            module.took(ATTACH, u64::try_from(n).expect("a small number") + 1);
        }
        assert!(ready(&mut carrier, &task).is_ready());
        assert_eq!(module.input_taken.waiting(), 1, "the rest waits for the next poll");
        assert!(task.was_woken(), "which comes at once");
    }

    #[test]
    fn a_count_that_says_nothing_new_breaks_the_link() {
        for (counts, before) in [(&[0_u64][..], 0), (&[1, 1][..], 1)] {
            let (module, mut carrier) = Module::start(10);
            for n in 0..2 {
                carrier.send(frame(n)).expect("there is room");
            }
            for count in counts {
                module.took(ATTACH, *count);
            }
            assert!(receive(&mut carrier, &Task::new()).is_ready(), "both ways break");
            assert_eq!(carrier.taken(), before);
            let fault = send_fault(&mut carrier);
            assert!(
                matches!(fault, LinkFault::WrongCount { said, before: b, sent: 2 } if said == before && b == before),
                "{fault}"
            );
        }
    }

    #[test]
    fn counts_of_other_attaches_without_end_break_the_link() {
        let (module, mut carrier) = Module::start(10);
        let task = Task::new();
        for _ in 0..OTHER_COUNTS_MAX {
            module.took(ATTACH + 1, 0);
        }
        while task.was_woken() || module.input_taken.waiting() > 0 {
            assert!(ready(&mut carrier, &task).is_ready(), "a few are left out");
        }
        module.took(ATTACH + 1, 0);
        assert!(matches!(send_fault(&mut carrier), LinkFault::OtherCounts));
        assert!(matches!(receive_fault(&mut carrier), LinkFault::OtherCounts), "both ways break");
    }

    #[test]
    fn no_count_is_believed_after_a_wrong_one() {
        let (module, mut carrier) = Module::start(10);
        for n in 0..3 {
            carrier.send(frame(n)).expect("there is room");
        }
        module.took(ATTACH, 1);
        module.took(ATTACH, 9);
        module.took(ATTACH, 3);
        for _ in 0..3 {
            assert!(receive(&mut carrier, &Task::new()).is_ready(), "both ways break");
        }
        assert_eq!(carrier.taken(), 1, "what it said before the lie");
        assert_eq!(module.input_taken.waiting(), 1, "the rest is not read");
        assert!(matches!(send_fault(&mut carrier), LinkFault::WrongCount { said: 9, .. }));
    }

    #[test]
    fn a_stream_that_does_not_start_at_0_breaks_the_link() {
        let (module, mut carrier) = Module::start(10);
        module.output.event(Ok(Came { position: 3, units: 1, item: frame(0) }));
        assert!(matches!(receive_fault(&mut carrier), LinkFault::OutOfOrder { expected: 0, came: 3 }));

        let module = Module::new(1);
        let item = Taken { attach: ATTACH, frames: 0 };
        module.input_taken.event(Ok(Came { position: 3, units: 1, item }));
        let refused = block_on(HostCarrier::start(ATTACH, module.ends())).expect_err("counts are missing");
        assert!(matches!(refused, LinkFault::OutOfOrder { expected: 0, came: 3 }));
    }

    /// Counts how often it is woken or dropped while the lock of the tasks is held.
    struct Looks {
        tasks: std::sync::Weak<Tasks>,
        held: Arc<AtomicUsize>,
    }

    impl Looks {
        fn waker(carrier: &HostCarrier, held: &Arc<AtomicUsize>) -> Waker {
            Waker::from(Arc::new(Self { tasks: Arc::downgrade(&carrier.tasks), held: Arc::clone(held) }))
        }

        fn look(&self) {
            if self.tasks.upgrade().is_some_and(|tasks| tasks.0.try_lock().is_err()) {
                self.held.fetch_add(1, Ordering::Relaxed);
            }
        }
    }

    impl Wake for Looks {
        fn wake(self: Arc<Self>) {
            self.look();
        }
    }

    impl Drop for Looks {
        fn drop(&mut self) {
            self.look();
        }
    }

    #[test]
    fn a_waker_runs_without_the_lock() {
        let (module, mut carrier) = Module::start(10);
        let held = Arc::new(AtomicUsize::new(0));
        for _ in 0..2 {
            // the second round drops the wakers of the first
            let waker = Looks::waker(&carrier, &held);
            assert!(carrier.poll_ready(&mut Context::from_waker(&waker)).is_ready());
            let waker = Looks::waker(&carrier, &held);
            assert!(carrier.poll_receive(&mut Context::from_waker(&waker)).is_pending());
        }
        module.output.event(Err(LinkFault::Disconnected));
        assert!(carrier.poll_ready(&mut Context::from_waker(Waker::noop())).is_ready(), "it breaks");
        assert_eq!(held.load(Ordering::Relaxed), 0);
    }

    #[test]
    fn one_count_is_on_the_way_and_the_next_is_the_newest() {
        let (module, mut carrier) = Module::start(10);
        let (sender, receiver) = (Task::new(), Task::new());
        module.output_taken.set(|p| p.answers = false);
        for n in 0..5 {
            module.output.put(frame(n));
        }
        assert!(ready(&mut carrier, &sender).is_ready());
        assert_eq!(module.told(), [0_u64; 0], "a frame that only arrived is not taken");
        for _ in 0..5 {
            assert!(receive(&mut carrier, &receiver).is_ready());
        }
        assert_eq!(module.told(), [1], "the next waits for the answer to the first");
        sender.was_woken();
        module.output_taken.set(|p| p.answers = true);
        assert!(sender.was_woken(), "either task moves the counts");
        assert!(ready(&mut carrier, &sender).is_ready());
        assert_eq!(module.told(), [1, 5], "one count for the four that came since");
    }

    #[test]
    fn finish_is_given_once_the_module_has_its_count() {
        let (module, mut carrier) = Module::start(10);
        let task = Task::new();
        module.output_taken.set(|p| p.answers = false);
        module.output.put(FrameOwned::Finish);
        assert!(receive(&mut carrier, &task).is_pending(), "the module does not know yet");
        assert_eq!(module.told(), [1], "the count has Finish in it");
        task.was_woken();
        module.output_taken.set(|p| p.answers = true);
        assert!(task.was_woken(), "the receiver is woken");
        assert!(matches!(receive(&mut carrier, &task), Poll::Ready(Ok(FrameOwned::Finish))));
        assert!(receive(&mut carrier, &task).is_pending(), "once");
    }

    #[test]
    fn finish_is_held_for_a_limited_time_when_the_module_never_takes_its_count() {
        let runtime = paused();
        let _timers = runtime.enter();
        let (module, mut carrier) = Module::start(10);
        module.output_taken.set(|p| p.answers = false);
        module.output.put(frame(1));
        module.output.put(FrameOwned::Finish);
        runtime.block_on(async {
            // the time counts from the end of the feed, not from its start
            sleep(FINISH_HOLD_MAX * 3).await;
            let begin = Instant::now();
            let mut next = async || std::future::poll_fn(|cx| carrier.poll_receive(cx)).await.expect("the link is there");
            assert_eq!(next().await, frame(1));
            assert_eq!(begin.elapsed(), Duration::ZERO, "only the end is held");
            assert_eq!(next().await, FrameOwned::Finish);
            // a timer fires at the next whole millisecond
            let held = begin.elapsed();
            assert!(held >= FINISH_HOLD_MAX, "held for {held:?}");
            assert!(held <= FINISH_HOLD_MAX + Duration::from_millis(1), "held for {held:?}");
        });
    }

    #[test]
    fn finish_is_given_also_when_the_module_is_gone() {
        for counts_close_first in [false, true] {
            let (module, mut carrier) = Module::start(10);
            let task = Task::new();
            module.output_taken.set(|p| p.answers = false);
            module.output.put(frame(1));
            module.output.put(FrameOwned::Finish);
            if counts_close_first {
                module.output_taken.set(|p| p.gone = true);
            } else {
                module.output.event(Err(LinkFault::Closed));
            }
            assert!(
                matches!(receive(&mut carrier, &task), Poll::Ready(Ok(f)) if f == frame(1)),
                "what arrived is not lost"
            );
            assert!(
                matches!(receive(&mut carrier, &task), Poll::Ready(Ok(FrameOwned::Finish))),
                "the app has everything"
            );
        }
    }

    #[test]
    fn frames_that_arrived_are_given_before_the_break() {
        let (module, mut carrier) = Module::start(10);
        let task = Task::new();
        module.output.put(frame(1));
        module.output.put(frame(2));
        module.output.event(Err(LinkFault::Disconnected));
        module.input.set(|p| p.gone = true);
        carrier.send(frame(0)).expect_err("the way in is gone");
        assert!(matches!(send_fault(&mut carrier), LinkFault::Stream(_)));
        for n in 1..3 {
            assert!(matches!(receive(&mut carrier, &task), Poll::Ready(Ok(f)) if f == frame(n)), "frame {n}");
        }
        assert!(matches!(receive_fault(&mut carrier), LinkFault::Disconnected));
        assert!(matches!(receive_fault(&mut carrier), LinkFault::Disconnected), "it stays broken");
    }

    #[test]
    fn the_last_count_is_seen_before_the_break() {
        let (module, mut carrier) = Module::start(10);
        let task = Task::new();
        carrier.send(FrameOwned::Finish).expect("there is room");
        assert!(ready(&mut carrier, &task).is_ready());
        assert_eq!(carrier.taken(), 0);
        task.was_woken();
        module.output.event(Err(LinkFault::Closed));
        module.took(ATTACH, 1);
        module.input_taken.event(Err(LinkFault::Closed));
        assert!(task.was_woken());
        assert!(ready(&mut carrier, &task).is_pending(), "the sender is sent back to the count");
        assert!(task.was_woken(), "and polled again at once");
        assert_eq!(carrier.taken(), 1, "the feed is complete");
        assert!(matches!(send_fault(&mut carrier), LinkFault::Closed));
    }

    #[test]
    fn a_break_wakes_who_was_answered_ready() {
        let (module, mut carrier) = Module::start(10);
        let (sender, receiver) = (Task::new(), Task::new());
        module.output.put(frame(0));
        assert!(ready(&mut carrier, &sender).is_ready());
        assert!(receive(&mut carrier, &receiver).is_ready());
        sender.was_woken();
        receiver.was_woken();
        module.output.event(Err(LinkFault::Disconnected));
        assert!(sender.was_woken(), "the sender");
        assert!(receiver.was_woken(), "the receiver");
    }

    #[test]
    fn both_ways_full_do_not_hold_up_the_counts() {
        let (module, mut carrier) = Module::start(0);
        let (sender, receiver) = (Task::new(), Task::new());
        for n in 0..50 {
            module.output.put(frame(n));
        }
        carrier.send(frame(0)).expect("it waits in the carrier");
        assert!(ready(&mut carrier, &sender).is_pending(), "the input is full");
        assert!(receive(&mut carrier, &receiver).is_ready());
        assert_eq!(module.told(), [1], "the app's count passes the full input");
        module.input.set(|p| p.room = 1);
        assert!(ready(&mut carrier, &sender).is_ready(), "the module read it after the count");
        module.took(ATTACH, 1);
        assert!(ready(&mut carrier, &sender).is_ready());
        assert_eq!(carrier.taken(), 1, "the module's count passes the waiting output");
    }

    #[test]
    fn a_frame_missing_or_twice_breaks_the_link() {
        for (position, units) in [(2, 1), (0, 1), (1, 2)] {
            let (module, mut carrier) = Module::start(10);
            module.output.put(frame(0));
            module.output.event(Ok(Came { position, units, item: frame(1) }));
            assert!(receive(&mut carrier, &Task::new()).is_ready(), "the first is whole");
            let LinkFault::OutOfOrder { expected: 1, came } = receive_fault(&mut carrier) else {
                panic!("another fault");
            };
            assert_eq!(came, position);
            assert!(matches!(send_fault(&mut carrier), LinkFault::OutOfOrder { .. }), "both ways break");
        }
    }

    #[test]
    fn a_stream_that_ends_or_resumes_is_no_feed_any_more() {
        assert!(matches!(plain::<Taken>(StreamEvent::Closed), Err(LinkFault::Closed)));
        assert!(matches!(plain::<Taken>(StreamEvent::Disconnected), Err(LinkFault::Disconnected)));
        assert!(matches!(plain::<Taken>(StreamEvent::BackfillDone), Err(LinkFault::Resumed)));
    }

    #[test]
    fn a_start_with_another_count_is_refused() {
        for first in [Taken { attach: ATTACH - 1, frames: 0 }, Taken { attach: ATTACH, frames: 1 }] {
            let module = Module::new(1);
            module.input_taken.put(first);
            let refused = block_on(HostCarrier::start(ATTACH, module.ends())).expect_err("not the start of this attach");
            assert!(matches!(refused, LinkFault::WrongStart));
        }
        let module = Module::new(1);
        module.input_taken.event(Err(LinkFault::Closed));
        let refused = block_on(HostCarrier::start(ATTACH, module.ends())).expect_err("closed before the first count");
        assert!(matches!(refused, LinkFault::Closed));
    }

    #[test]
    fn a_whole_feed_goes_through_and_counts_as_taken() {
        // a module that takes every frame at once, and an app that takes one frame a round
        let (module, mut carrier) = Module::start(3);
        let (sender, receiver) = (Task::new(), Task::new());
        for n in 0..100 {
            module.output.put(frame(n));
        }
        let (mut sent, mut got, mut said) = (0_u32, 0_u32, 0);
        while sent < 100 || got < 100 {
            if sent < 100 && ready(&mut carrier, &sender).is_ready() {
                carrier.send(frame(sent)).expect("the link is there");
                sent += 1;
            }
            if let Poll::Ready(frame_in) = receive(&mut carrier, &receiver) {
                assert_eq!(frame_in.expect("the link is there"), frame(got));
                got += 1;
            }
            let read = module.input.items().len();
            if read > said {
                said = read;
                module.took(ATTACH, u64::try_from(read).expect("a small number"));
            }
            module.input.set(|p| p.room = 3);
        }
        while ready(&mut carrier, &sender).is_pending() {}
        assert_eq!(module.input.items().len(), 100);
        assert_eq!(module.told().last(), Some(&100));
        if said < 100 {
            module.took(ATTACH, 100);
        }
        assert!(ready(&mut carrier, &sender).is_ready());
        assert_eq!(carrier.taken(), 100);
    }

    /// What a module answers to an attach.
    type Answer = Result<AttachedOwned, CallError<FeedErrorOwned>>;

    /// A module that only answers an attach.
    struct Answers<A>(A);

    fn no_stream() -> CallFailed {
        CallFailed::unimplemented("only an attach is answered")
    }

    #[expect(
        clippy::unused_async_trait_impl,
        reason = "the contract's trait is async, and these answers are at hand"
    )]
    impl<A: Fn() -> Answer + Send + Sync + 'static> Feed for Answers<A> {
        async fn attach(&self, _cx: &CallContext, _request: AttachOwned) -> Answer {
            (self.0)()
        }

        async fn input(&self, _cx: &CallContext, _items: ItemSource<FrameOwned>) -> Result<(), CallFailed> {
            Err(no_stream())
        }

        async fn output(&self, _cx: &CallContext) -> Result<ItemStream<Positioned<FrameOwned>>, CallFailed> {
            Err(no_stream())
        }

        async fn output_resume(&self, _cx: &CallContext, _from: Cursor) -> Result<ItemStream<Positioned<FrameOwned>>, CallFailed> {
            Err(no_stream())
        }

        async fn output_taken(&self, _cx: &CallContext, _items: ItemSource<Taken>) -> Result<(), CallFailed> {
            Err(no_stream())
        }

        async fn input_taken(&self, _cx: &CallContext) -> Result<ItemStream<Positioned<Taken>>, CallFailed> {
            Err(no_stream())
        }

        async fn input_taken_resume(&self, _cx: &CallContext, _from: Cursor) -> Result<ItemStream<Positioned<Taken>>, CallFailed> {
            Err(no_stream())
        }

        async fn detach(&self, _cx: &CallContext) -> Result<(), CallFailed> {
            Ok(())
        }
    }

    fn asked(answer: impl Fn() -> Answer + Send + Sync + 'static) -> Result<AttachedOwned, AttachError> {
        let (inputs, go_on, limits) = (Vec::new(), Vec::new(), Limits::DEFAULT);
        let request = AttachOwned {
            number: ATTACH,
            inputs,
            output: OUTPUT,
            go_on,
            limits,
            delay_max: DELAY_MAX,
        };
        block_on(ask(&Answers(answer), &CallContext::local(), request))
    }

    #[test]
    fn an_answer_that_breaks_the_contract_is_refused() {
        let go_on = Position {
            track: TrackNum::new(3),
            run: OUTPUT,
            next_item: ItemNum::ZERO,
            known_to: None,
        };
        let twice = AttachedOwned {
            go_on: vec![go_on, go_on],
            limits: Limits::DEFAULT,
            wanted: vec![],
        };
        assert!(matches!(asked(move || Ok(twice.clone())), Err(AttachError::Answer(_))));
        let once = AttachedOwned { go_on: vec![go_on], limits: Limits::DEFAULT, wanted: vec![] };
        let answer = once.clone();
        assert_eq!(asked(move || Ok(answer.clone())).expect("a plain answer"), once);
    }

    #[test]
    fn a_refusal_keeps_what_the_module_says() {
        assert!(matches!(
            asked(|| Err(CallError::Api(FeedErrorOwned::UnknownRun))),
            Err(AttachError::Refused(FeedErrorOwned::UnknownRun))
        ));
    }

    /// Words of a module that turn a text around, go to another line and do not end.
    fn misleading() -> String {
        format!("\u{202e}no\nyes{}", "x".repeat(100_000))
    }

    /// Checks the texts of `error` and all its causes: a person may read each.
    fn assert_plain(error: &(dyn StdError + 'static)) {
        let texts: Vec<String> = std::iter::successors(Some(error), |e| (**e).source()).map(ToString::to_string).collect();
        assert!(texts.iter().any(|t| t.contains("yesx")), "the words themselves stay: {texts:?}");
        for text in texts {
            assert!(!text.contains(['\u{202e}', '\n']), "{text:?}");
            assert!(text.len() < 1000, "{} bytes", text.len());
        }
    }

    #[test]
    fn the_words_of_a_failed_call_are_cleaned_and_cut() {
        let failed = asked(|| Err(CallFailed::internal(misleading()).into())).expect_err("the call failed");
        assert!(matches!(failed, AttachError::Call(_)));
        assert_plain(&failed);
    }

    #[test]
    fn the_words_of_a_failed_stream_are_cleaned_and_cut() {
        let words = || StreamError::Other(wire_weaver_client::Error::Other(misleading()));
        assert_plain(&LinkFault::from(words()));
        let (module, mut carrier) = Module::start(10);
        module.output.event(Err(words().into()));
        assert_plain(&receive_fault(&mut carrier));
    }
}
