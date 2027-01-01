//! A block feed over a module's link to its host (FEED-8).
//!
//! An author implements [FeedModule] and mounts [Feeds] of it where the contract mounts `FeedApi`:
//!
//! ```ignore
//! type Feed<'a> = &'a Feeds<MyFeed>;
//!
//! fn feed(&self) -> &Feeds<MyFeed> {
//!     &self.feeds
//! }
//! ```
//!
//! Each attach gives the author a [ModuleCarrier], the module's end of the link for a sender and a receiver of
//! `eventfull_feed`. The author runs them in a task of their own and answers the attach at once: frames flow only after
//! the answer.
//!
//! What a program has taken is told apart from the frames, as a [Taken] of its own stream each way. The credit of the link
//! does not say it: a frame counts there once it has arrived in a queue.

use std::collections::VecDeque;
use std::error::Error as StdError;
use std::fmt;
use std::pin::Pin;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::task::{Context, Poll, Waker, ready};
use std::time::Duration;

use eventfull_feed::{Broken, Carrier};
use eventfull_feed_api::{AttachOwned, AttachedOwned, Feed, FeedErrorOwned, FrameOwned, REASON_MAX, Taken};
use futures_lite::Stream;
use tokio::time::{Instant, Sleep, sleep};
use wire_weaver::CallContext;
use wire_weaver::call::{CallError, Error, ItemSource, ItemStream, next_item};
use wire_weaver::stream::{Cursor, Positioned, Session};

/// The most frames that wait in a carrier, each way, beside those under the credit of the link.
///
/// A task wakes once for several frames, and at 64 KiB a frame they hold 512 KiB.
const WAITING_MAX: usize = 8;
/// How long [FrameOwned::Finish] is held back for the other side to have its count.
///
/// This side has every item by then. A second is far more than a count needs over a pipe.
const FINISH_HOLD_MAX: Duration = Duration::from_secs(1);

/// What the author of a module with a feed writes.
pub trait FeedModule: Send + Sync + 'static {
    /// Starts a feed, or goes on with one, over `carrier`. The request is checked by itself already; that it fits what the
    /// module holds is the author's to check.
    ///
    /// The carrier of the attach before is broken by now. Frames flow only after the answer, so an author who waits here
    /// for a frame waits for ever. When the link is over by the time of the answer, as the host attached anew, the host
    /// gets an error in place of it.
    fn attach(&self, request: AttachOwned, carrier: ModuleCarrier) -> impl Future<Output = Result<AttachedOwned, FeedErrorOwned>> + Send;

    /// The host stopped the feed. Its carrier is broken by now.
    fn detach(&self) -> impl Future<Output = ()> + Send {
        async {}
    }
}

/// The feed level of a module: `eventfull_feed_api`'s `Feed`, served by an author's [FeedModule].
///
/// One feed runs at a time. An attach ends the one before.
#[derive(Debug)]
pub struct Feeds<A> {
    author: A,
    newest: Mutex<Newest>,
}

/// The newest attach.
#[derive(Debug, Default)]
struct Newest {
    /// How many attaches there were: the session of the newest one's streams.
    attaches: u32,
    link: Option<Arc<Link>>,
}

impl<A> Feeds<A> {
    /// The feed level of `author`.
    pub fn new(author: A) -> Self {
        Self { author, newest: Mutex::default() }
    }

    /// The author's part.
    pub const fn author(&self) -> &A {
        &self.author
    }

    /// The link of the newest attach.
    fn newest(&self) -> Result<Arc<Link>, Error> {
        lock(&self.newest).link.clone().ok_or_else(|| Error::unavailable("no feed is attached"))
    }

    /// A link for the attach `number` in place of the one before, which ends. The number of that one if the new one
    /// is not above it: an app counts over all attaches to one module, also of another feed.
    fn renewed(&self, number: u32) -> Result<Arc<Link>, u32> {
        let (link, earlier) = {
            let mut newest = lock(&self.newest);
            if let Some(before) = newest.link.as_ref().map(|l| l.attach).filter(|before| number <= *before) {
                return Err(before);
            }
            newest.attaches = newest.attaches.wrapping_add(1);
            let link = Arc::new(Link {
                attach: number,
                session: newest.attaches,
                state: Mutex::default(),
            });
            let earlier = newest.link.replace(Arc::clone(&link));
            (link, earlier)
        };
        if let Some(earlier) = earlier {
            earlier.end(LinkEnd::Attached);
        }
        Ok(link)
    }

    /// Why `link` can carry no feed any more. None while it can, and when its author dropped the carrier: what was sent
    /// before still goes out.
    fn lost(&self, link: &Arc<Link>) -> Option<LinkEnd> {
        let is_newest = lock(&self.newest).link.as_ref().is_some_and(|newest| Arc::ptr_eq(newest, link));
        if !is_newest {
            return Some(LinkEnd::Attached);
        }
        lock(&link.state).end.filter(|end| *end != LinkEnd::Dropped)
    }
}

impl<A: FeedModule> Feed for Feeds<A> {
    async fn attach(&self, _cx: &CallContext, request: AttachOwned) -> Result<AttachedOwned, CallError<FeedErrorOwned>> {
        let bad = |how: &dyn fmt::Display| CallError::Api(FeedErrorOwned::Bad(shortened(how.to_string())));
        request.check().map_err(|e| bad(&e))?;
        let link = self
            .renewed(request.number)
            .map_err(|before| bad(&format_args!("the attach has the number {}, not above {before} of the one before", request.number)))?;
        let mut answering = Answering { link: &link, end: Some(LinkEnd::Abandoned) };
        let carrier = ModuleCarrier {
            link: Arc::clone(&link),
            seen: AtomicU64::new(0),
            // made here, on the runtime of the module: an author may poll the carrier from anywhere
            hold: Box::pin(sleep(FINISH_HOLD_MAX)),
        };
        match self.author.attach(request, carrier).await {
            Ok(answer) => {
                if let Err(e) = answer.check() {
                    answering.end = Some(LinkEnd::Refused);
                    return Err(Error::internal(format!("the module's answer to an attach breaks the contract: {e}")).into());
                }
                // the author may have taken long: a yes for a link that is over would open the streams of another attach
                if let Some(end) = self.lost(&link) {
                    return Err(Error::unavailable(format!("the attach was over before its answer: {end}")).into());
                }
                answering.end = None;
                Ok(answer)
            }
            Err(refused) => {
                answering.end = Some(LinkEnd::Refused);
                Err(CallError::Api(match refused {
                    FeedErrorOwned::Bad(how) => FeedErrorOwned::Bad(shortened(how)),
                    FeedErrorOwned::Refused(why) => FeedErrorOwned::Refused(shortened(why)),
                    other => other,
                }))
            }
        }
    }

    async fn input(&self, _cx: &CallContext, mut items: ItemSource<FrameOwned>) -> Result<(), Error> {
        let link = self.newest()?;
        let open = Open::new(&link, Way::Input)?;
        // no frame is taken from the link without a place for it, so a slow module stops the host
        while std::future::poll_fn(|cx| link.poll_room_for_input(cx)).await {
            let Some(frame) = next_item(&mut items).await else {
                return Ok(());
            };
            link.arrived(frame);
        }
        drop(open);
        // the rest belongs to a feed that is over: it runs out, so that a host that still sends does not wait for credit
        while next_item(&mut items).await.is_some() {}
        Ok(())
    }

    #[expect(
        clippy::unused_async_trait_impl,
        reason = "the contract's trait is async, and the stream is at hand"
    )]
    async fn output(&self, _cx: &CallContext) -> Result<ItemStream<Positioned<FrameOwned>>, Error> {
        let link = self.newest()?;
        let open = Open::new(&link, Way::Output)?;
        Ok(Box::pin(FramesOut { open, next: None }))
    }

    #[expect(
        clippy::unused_async_trait_impl,
        reason = "the contract's trait is async, and the answer is at hand"
    )]
    async fn output_resume(&self, _cx: &CallContext, _cursor: Cursor) -> Result<ItemStream<Positioned<FrameOwned>>, Error> {
        Err(goes_on_by_attach())
    }

    async fn output_taken(&self, _cx: &CallContext, items: ItemSource<Taken>) -> Result<(), Error> {
        let link = self.newest()?;
        let open = Open::new(&link, Way::OutputTaken)?;
        let mut counts = CountsIn { open, items: Some(items) };
        std::future::poll_fn(|cx| counts.poll_run(cx)).await;
        Ok(())
    }

    #[expect(
        clippy::unused_async_trait_impl,
        reason = "the contract's trait is async, and the stream is at hand"
    )]
    async fn input_taken(&self, _cx: &CallContext) -> Result<ItemStream<Positioned<Taken>>, Error> {
        let link = self.newest()?;
        let open = Open::new(&link, Way::InputTaken)?;
        Ok(Box::pin(CountsOut { open, next: None }))
    }

    #[expect(
        clippy::unused_async_trait_impl,
        reason = "the contract's trait is async, and the answer is at hand"
    )]
    async fn input_taken_resume(&self, _cx: &CallContext, _cursor: Cursor) -> Result<ItemStream<Positioned<Taken>>, Error> {
        Err(goes_on_by_attach())
    }

    async fn detach(&self, _cx: &CallContext) -> Result<(), Error> {
        let link = lock(&self.newest).link.clone();
        if let Some(link) = link {
            link.end(LinkEnd::Detached);
        }
        self.author.detach().await;
        Ok(())
    }
}

fn goes_on_by_attach() -> Error {
    Error::unavailable("a feed goes on by a new attach, not by resuming its stream")
}

/// `text`, cut to [REASON_MAX] bytes.
fn shortened(mut text: String) -> String {
    text.truncate(text.floor_char_boundary(REASON_MAX));
    text
}

/// The value of `mutex`. No code here panics between two changes that belong together, so a poisoned value is whole.
fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Why the link of an attach is over: the cause in a carrier's [Broken].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LinkEnd {
    /// The host closed one of its streams, or the link to it is gone.
    Closed,
    /// The host opened a stream of one attach twice.
    Reopened,
    /// The host attached anew.
    Attached,
    /// The host detached.
    Detached,
    /// The module did not take the attach.
    Refused,
    /// The host gave up the call before the module had answered it.
    Abandoned,
    /// The author dropped the carrier.
    Dropped,
    /// The author sent a frame while the carrier was not ready.
    NotReady,
    /// The host said that it took a number of frames that cannot be.
    WrongCount {
        /// What it said.
        said: u64,
        /// What it had said before: a count never goes down.
        before: u64,
        /// How many frames had left: a count is never above it.
        sent: u64,
    },
}

impl fmt::Display for LinkEnd {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Closed => "the host closed the feed's link",
            Self::Reopened => "the host opened a stream of the feed twice in one attach",
            Self::Attached => "the host attached anew",
            Self::Detached => "the host stopped the feed",
            Self::Refused => "the module did not take the attach",
            Self::Abandoned => "the host gave up the attach before its answer",
            Self::Dropped => "the module dropped its end of the feed",
            Self::NotReady => "a frame was sent before the carrier was ready for it",
            Self::WrongCount { said, before, sent } => {
                return write!(f, "the host says it took {said} frames, after {before} and of {sent} sent");
            }
        })
    }
}

impl StdError for LinkEnd {}

/// The streams of an attach.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Way {
    Input,
    Output,
    OutputTaken,
    InputTaken,
}

/// What the calls of one attach and its carrier share.
#[derive(Debug)]
struct Link {
    /// The caller's number of the attach.
    attach: u32,
    /// The session of its streams.
    session: u32,
    state: Mutex<State>,
}

#[derive(Debug, Default)]
struct State {
    end: Option<LinkEnd>,
    /// The host closed something: the link ends once every count that has arrived is read.
    closing: bool,
    opened: Vec<Way>,
    /// Frames that arrived.
    came: VecDeque<FrameOwned>,
    /// How many frames the module's program has taken.
    received: u64,
    /// The last count given to the link.
    told: Option<u64>,
    /// The last count that the host's program has: the link asked for the one after it.
    heard: Option<u64>,
    /// [FrameOwned::Finish] is taken and counted, and waits until the host has the count.
    finish: bool,
    /// Frames sent and not on the link yet.
    going: VecDeque<FrameOwned>,
    /// How many frames are on the link.
    left: u64,
    /// How many of them the host's program has taken.
    taken: u64,
    wakers: Wakers,
}

/// Who waits. A waker stays after it is woken: the last one of each is woken for every change.
///
/// A waker may run anything when it is cloned, woken or dropped, so none of that happens under the lock of the state. That
/// is why each is shared: a clone of the [Arc] runs nothing.
#[derive(Debug, Default, Clone)]
struct Wakers {
    ready: Option<Arc<Waker>>,
    receive: Option<Arc<Waker>>,
    input: Option<Arc<Waker>>,
    output: Option<Arc<Waker>>,
    output_taken: Option<Arc<Waker>>,
    input_taken: Option<Arc<Waker>>,
}

impl Wakers {
    /// Wakes each.
    fn wake(&self) {
        for waker in [
            &self.ready,
            &self.receive,
            &self.input,
            &self.output,
            &self.output_taken,
            &self.input_taken,
        ]
        .into_iter()
        .flatten()
        {
            waker.wake_by_ref();
        }
    }
}

impl State {
    /// Ends the link, unless it is over already. Frames that arrived before the host closed it can still be taken, and what
    /// an author sent before dropping the carrier still goes out. Who is to be woken goes into `woken`.
    fn end(&mut self, end: LinkEnd, woken: &mut Wakers) {
        if self.end.is_some() {
            if !matches!(end, LinkEnd::Closed | LinkEnd::Dropped) {
                // nobody reads what a dropped carrier left
                self.going.clear();
            }
            return;
        }
        self.end = Some(end);
        if end != LinkEnd::Closed {
            self.came.clear();
        }
        if end != LinkEnd::Dropped {
            self.going.clear();
        }
        *woken = self.wakers.clone();
    }

    /// The host closed something.
    fn close(&mut self, woken: &mut Wakers) {
        if self.opened.contains(&Way::OutputTaken) {
            self.closing = true;
            woken.output_taken.clone_from(&self.wakers.output_taken);
        } else {
            self.end(LinkEnd::Closed, woken);
        }
    }
}

impl Link {
    /// Changes the state, and then wakes whom `change` names in its second argument, without the lock.
    fn change<T>(&self, change: impl FnOnce(&mut State, &mut Wakers) -> T) -> T {
        let mut woken = Wakers::default();
        let mut state = lock(&self.state);
        let result = change(&mut state, &mut woken);
        drop(state);
        woken.wake();
        result
    }

    /// Keeps the waker of `cx` in the place that `of` names. It comes before the look at the state, so no change is missed.
    fn keep(&self, of: fn(&mut Wakers) -> &mut Option<Arc<Waker>>, cx: &Context<'_>) {
        let is_kept = of(&mut lock(&self.state).wakers).as_ref().is_some_and(|kept| kept.will_wake(cx.waker()));
        if !is_kept {
            let waker = Arc::new(cx.waker().clone());
            let earlier = of(&mut lock(&self.state).wakers).replace(waker);
            // the lock is free again by now
            drop(earlier);
        }
    }

    fn end(&self, end: LinkEnd) {
        self.change(|s, woken| s.end(end, woken));
    }

    /// Whether the next frame may be read from the link: true once there is a place for it, false once the link is over.
    fn poll_room_for_input(&self, cx: &Context<'_>) -> Poll<bool> {
        self.keep(|w| &mut w.input, cx);
        let s = lock(&self.state);
        if s.end.is_some() {
            Poll::Ready(false)
        } else if s.came.len() < WAITING_MAX {
            Poll::Ready(true)
        } else {
            Poll::Pending
        }
    }

    /// A frame arrived.
    fn arrived(&self, frame: FrameOwned) {
        self.change(|s, woken| {
            if s.end.is_none() {
                s.came.push_back(frame);
                woken.receive.clone_from(&s.wakers.receive);
            }
        });
    }

    /// The host says what its program has taken.
    fn counted(&self, taken: Taken) {
        self.change(|s, woken| {
            // a late count of an earlier attach says nothing about this one
            if taken.attach != self.attach || s.end.is_some() {
                return;
            }
            if taken.frames < s.taken || taken.frames > s.left {
                let (before, sent) = (s.taken, s.left);
                s.end(LinkEnd::WrongCount { said: taken.frames, before, sent }, woken);
            } else if taken.frames > s.taken {
                s.taken = taken.frames;
                woken.ready.clone_from(&s.wakers.ready);
                woken.receive.clone_from(&s.wakers.receive);
            }
        });
    }
}

/// Ends the link of an attach that is not answered with a yes.
struct Answering<'a> {
    link: &'a Link,
    end: Option<LinkEnd>,
}

impl Drop for Answering<'_> {
    fn drop(&mut self) {
        if let Some(end) = self.end {
            self.link.end(end);
        }
    }
}

/// A stream of an attach while it is open. The link closes with it.
struct Open {
    link: Arc<Link>,
    way: Way,
}

impl Open {
    /// Opens `way`, which an attach does once.
    fn new(link: &Arc<Link>, way: Way) -> Result<Self, Error> {
        let is_new = link.change(|s, woken| {
            let is_new = !s.opened.contains(&way);
            if is_new {
                s.opened.push(way);
            } else {
                s.end(LinkEnd::Reopened, woken);
            }
            is_new
        });
        if !is_new {
            return Err(Error::unavailable("a stream of a feed opens once in an attach"));
        }
        Ok(Self { link: Arc::clone(link), way })
    }
}

impl Drop for Open {
    fn drop(&mut self) {
        self.link.change(|s, woken| {
            if self.way == Way::Output {
                // it opens once, so these go nowhere any more
                s.going.clear();
            }
            if self.way == Way::OutputTaken {
                // it has read every count that arrived
                s.end(LinkEnd::Closed, woken);
            } else {
                s.close(woken);
            }
        });
    }
}

/// The stream of frames to the host.
struct FramesOut {
    open: Open,
    /// The position of the next frame. None before the session is told.
    next: Option<u64>,
}

impl Stream for FramesOut {
    type Item = Result<Positioned<FrameOwned>, Error>;

    fn poll_next(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Option<Self::Item>> {
        let link = Arc::clone(&self.open.link);
        let Some(position) = self.next else {
            self.next = Some(0);
            return Poll::Ready(Some(Ok(Positioned::Session(Session::new(link.session, 0)))));
        };
        link.keep(|w| &mut w.output, cx);
        let polled = link.change(|s, woken| match s.going.pop_front() {
            Some(frame) => {
                s.left += 1;
                woken.ready.clone_from(&s.wakers.ready);
                Poll::Ready(Some(frame))
            }
            None if s.end.is_some() => Poll::Ready(None),
            None => Poll::Pending,
        });
        let Some(frame) = ready!(polled) else {
            return Poll::Ready(None);
        };
        self.next = Some(position + 1);
        Poll::Ready(Some(Ok(Positioned::item(position, frame))))
    }
}

/// The stream of counts to the host: how many frames the module's program has taken.
///
/// The host opens it with the smallest window, so the link asks for a count only when the host's program has the one
/// before. Counts made meanwhile are left out for the newest.
struct CountsOut {
    open: Open,
    /// The position of the next count. None before the session is told.
    next: Option<u64>,
}

impl Stream for CountsOut {
    type Item = Result<Positioned<Taken>, Error>;

    fn poll_next(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Option<Self::Item>> {
        let link = Arc::clone(&self.open.link);
        let Some(position) = self.next else {
            self.next = Some(0);
            return Poll::Ready(Some(Ok(Positioned::Session(Session::new(link.session, 0)))));
        };
        link.keep(|w| &mut w.input_taken, cx);
        let polled = link.change(|s, woken| {
            if s.heard != s.told {
                s.heard = s.told;
                woken.receive.clone_from(&s.wakers.receive);
            }
            // an author who dropped the carrier may have taken frames before
            let tells = matches!(s.end, None | Some(LinkEnd::Dropped));
            if tells && s.told != Some(s.received) {
                s.told = Some(s.received);
                return Poll::Ready(s.told);
            }
            if s.end.is_some() { Poll::Ready(None) } else { Poll::Pending }
        });
        let Some(frames) = ready!(polled) else {
            return Poll::Ready(None);
        };
        self.next = Some(position + 1);
        Poll::Ready(Some(Ok(Positioned::item(position, Taken { attach: link.attach, frames }))))
    }
}

/// The counts from the host: how many frames its program has taken.
struct CountsIn {
    open: Open,
    /// None once they ended.
    items: Option<ItemSource<Taken>>,
}

impl CountsIn {
    /// Reads what has arrived. Ready once the host closed the counts.
    fn poll_arrived(&mut self, cx: &mut Context<'_>) -> Poll<()> {
        while let Some(items) = &mut self.items {
            match items.as_mut().poll_next(cx) {
                Poll::Ready(Some(taken)) => self.open.link.counted(taken),
                Poll::Ready(None) => self.items = None,
                Poll::Pending => return Poll::Pending,
            }
        }
        Poll::Ready(())
    }

    /// Reads counts until the host closes them. A link that closes ends once every count that has arrived is read, so a
    /// feed that is complete is never told broken.
    fn poll_run(&mut self, cx: &mut Context<'_>) -> Poll<()> {
        // looked at first: every count from before the close has arrived by now
        self.open.link.keep(|w| &mut w.output_taken, cx);
        let closing = lock(&self.open.link.state).closing;
        let counts = self.poll_arrived(cx);
        if closing {
            self.open.link.end(LinkEnd::Closed);
        }
        counts
    }
}

impl Drop for CountsIn {
    fn drop(&mut self) {
        // the server drops the call with the link, maybe before it polled it for the last counts
        let _closed_or_not = self.poll_arrived(&mut Context::from_waker(Waker::noop()));
    }
}

/// The module's end of a feed's link, for one attach.
///
/// Dropping it ends the feed for the host too. What was sent before still goes out.
///
/// A link that is torn exactly while the last count is on its way shows a complete feed as broken to the side that sent
/// it. No protocol can rule that out: the host attaches again, and the two sides tell each other that they have everything.
#[derive(Debug)]
pub struct ModuleCarrier {
    link: Arc<Link>,
    /// The count that [Carrier::taken] gave last. A break waits until the newest was seen.
    seen: AtomicU64,
    /// Until when [FrameOwned::Finish] waits for the host to have its count.
    hold: Pin<Box<Sleep>>,
}

impl Carrier for ModuleCarrier {
    fn poll_ready(&mut self, cx: &mut Context<'_>) -> Poll<Result<(), Broken>> {
        self.link.keep(|w| &mut w.ready, cx);
        let s = lock(&self.link.state);
        let (end, taken, has_room) = (s.end, s.taken, s.going.len() < WAITING_MAX);
        drop(s);
        if let Some(end) = end {
            // the sender looks at the count first: with it, the feed may be complete
            if taken > *self.seen.get_mut() {
                *self.seen.get_mut() = taken;
                cx.waker().wake_by_ref();
                return Poll::Pending;
            }
            return Poll::Ready(Err(broken(end)));
        }
        if has_room { Poll::Ready(Ok(())) } else { Poll::Pending }
    }

    fn send(&mut self, frame: FrameOwned) -> Result<(), Broken> {
        self.link.change(|s, woken| {
            if s.end.is_none() && s.going.len() >= WAITING_MAX {
                s.end(LinkEnd::NotReady, woken);
            }
            if let Some(end) = s.end {
                return Err(broken(end));
            }
            s.going.push_back(frame);
            woken.output.clone_from(&s.wakers.output);
            Ok(())
        })
    }

    /// The next frame from the host. [FrameOwned::Finish] comes once the host's program has its count or is gone, and at
    /// the latest after a second.
    fn poll_receive(&mut self, cx: &mut Context<'_>) -> Poll<Result<FrameOwned, Broken>> {
        self.link.keep(|w| &mut w.receive, cx);
        let is_held = lock(&self.link.state).finish;
        if !is_held {
            let came = self.link.change(|s, woken| {
                let Some(frame) = s.came.pop_front() else { return Err(s.end) };
                s.received += 1;
                s.finish = frame == FrameOwned::Finish;
                woken.input.clone_from(&s.wakers.input);
                woken.input_taken.clone_from(&s.wakers.input_taken);
                Ok(frame)
            });
            match came {
                Err(None) => return Poll::Pending,
                Err(Some(end)) => return Poll::Ready(Err(broken(end))),
                Ok(FrameOwned::Finish) => self.hold.as_mut().reset(Instant::now() + FINISH_HOLD_MAX),
                Ok(frame) => return Poll::Ready(Ok(frame)),
            }
        }
        let s = lock(&self.link.state);
        let is_told = s.heard == Some(s.received) || s.end.is_some();
        drop(s);
        if !is_told {
            // a host that never takes the count does not keep the end of a complete feed from the author
            ready!(self.hold.as_mut().poll(cx));
        }
        lock(&self.link.state).finish = false;
        Poll::Ready(Ok(FrameOwned::Finish))
    }

    fn taken(&self) -> u64 {
        let taken = lock(&self.link.state).taken;
        self.seen.store(taken, Ordering::Relaxed);
        taken
    }
}

impl Drop for ModuleCarrier {
    fn drop(&mut self) {
        self.link.change(|s, woken| {
            // nobody takes these any more, also when the link was over before
            s.came.clear();
            s.end(LinkEnd::Dropped, woken);
        });
    }
}

fn broken(end: LinkEnd) -> Broken {
    Broken { cause: Some(Box::new(end)) }
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicBool, AtomicUsize};
    use std::task::Wake;

    use eventfull_feed_api::{DELAY_MAX, Input, Late, Limits, RunId};
    use futures_lite::future::block_on;
    use tokio::runtime::{Builder, EnterGuard, Handle, Runtime};
    use ww_tape::{ItemNum, TrackNum};

    use super::*;

    const RUN: RunId = RunId { record: [7; 16], nonce: 1 };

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

        fn cx(&self) -> Context<'_> {
            Context::from_waker(&self.waker)
        }

        /// Whether it was woken since the last look.
        fn was_woken(&self) -> bool {
            self.woken.0.swap(0, Ordering::Relaxed) > 0
        }
    }

    /// The items a host sends into a sink, as the server gives them to a call.
    struct Sent<T>(Arc<Mutex<(VecDeque<T>, bool)>>);

    impl<T: Send + 'static> Sent<T> {
        fn new() -> Self {
            Self(Arc::new(Mutex::new((VecDeque::new(), false))))
        }

        fn put(&self, item: T) {
            lock(&self.0).0.push_back(item);
        }

        /// The host closes the sink.
        fn close(&self) {
            lock(&self.0).1 = true;
        }

        /// How many wait in the link.
        fn waiting(&self) -> usize {
            lock(&self.0).0.len()
        }

        fn source(&self) -> ItemSource<T> {
            let shared = Arc::clone(&self.0);
            Box::pin(futures_lite::stream::poll_fn(move |_cx| {
                let mut s = lock(&shared);
                match s.0.pop_front() {
                    Some(item) => Poll::Ready(Some(item)),
                    None if s.1 => Poll::Ready(None),
                    None => Poll::Pending,
                }
            }))
        }
    }

    /// An author that keeps its carriers and answers what the test says.
    #[derive(Default)]
    struct Author {
        carriers: Mutex<Vec<ModuleCarrier>>,
        refuses: Mutex<Option<FeedErrorOwned>>,
        never_answers: bool,
        /// Holds the next answer until it is true.
        held: Mutex<Option<Arc<AtomicBool>>>,
        /// Whether the carrier before was broken when it was asked.
        broken_before: Mutex<Vec<bool>>,
        detached: AtomicUsize,
    }

    impl FeedModule for Author {
        async fn attach(&self, _request: AttachOwned, carrier: ModuleCarrier) -> Result<AttachedOwned, FeedErrorOwned> {
            let before = lock(&self.carriers).last().map(|c| lock(&c.link.state).end.is_some());
            lock(&self.broken_before).extend(before);
            lock(&self.carriers).push(carrier);
            if self.never_answers {
                std::future::pending::<()>().await;
            }
            let held = lock(&self.held).take();
            if let Some(free) = held {
                // the tests poll by hand, so nobody is woken
                std::future::poll_fn(|_cx| {
                    if free.load(Ordering::Relaxed) {
                        Poll::Ready(())
                    } else {
                        Poll::Pending
                    }
                })
                .await;
            }
            let refuses = lock(&self.refuses).take();
            refuses.map_or_else(|| Ok(AttachedOwned { go_on: Vec::new(), limits: Limits::DEFAULT, wanted: vec![] }), Err)
        }

        async fn detach(&self) {
            self.detached.fetch_add(1, Ordering::Relaxed);
        }
    }

    type Call<'a> = Pin<Box<dyn Future<Output = Result<(), Error>> + Send + 'a>>;

    /// An attached feed with every stream open: the host's side of it by hand.
    struct Host<'a> {
        input: Sent<FrameOwned>,
        input_call: Call<'a>,
        output: ItemStream<Positioned<FrameOwned>>,
        counts: Sent<Taken>,
        counts_call: Option<Call<'a>>,
        input_taken: ItemStream<Positioned<Taken>>,
        task: Task,
    }

    fn cx() -> &'static CallContext {
        static CX: std::sync::OnceLock<CallContext> = std::sync::OnceLock::new();
        CX.get_or_init(CallContext::local)
    }

    fn request(number: u32) -> AttachOwned {
        AttachOwned {
            number,
            inputs: Vec::new(),
            output: RUN,
            go_on: Vec::new(),
            limits: Limits::DEFAULT,
            delay_max: DELAY_MAX,
        }
    }

    fn feeds() -> Feeds<Author> {
        Feeds::new(Author::default())
    }

    fn attach(feeds: &Feeds<Author>, number: u32) -> ModuleCarrier {
        let _timers = timers();
        block_on(Feed::attach(feeds, cx(), request(number))).expect("the author takes it");
        lock(&feeds.author().carriers).pop().expect("the author has its carrier")
    }

    impl<'a> Host<'a> {
        fn open(feeds: &'a Feeds<Author>) -> Self {
            let (input, counts) = (Sent::new(), Sent::new());
            let mut host = Self {
                input_call: Box::pin(Feed::input(feeds, cx(), input.source())),
                input,
                output: block_on(Feed::output(feeds, cx())).expect("the output opens"),
                counts_call: Some(Box::pin(Feed::output_taken(feeds, cx(), counts.source()))),
                counts,
                input_taken: block_on(Feed::input_taken(feeds, cx())).expect("the counts open"),
                task: Task::new(),
            };
            host.run();
            assert!(matches!(host.poll_output(), Some(Positioned::Session(s)) if s.live_from == 0), "the session first");
            assert!(matches!(host.poll_count(), Some(Positioned::Session(s)) if s.live_from == 0), "the session first");
            host
        }

        /// Runs the two calls that read what the host sends. True when the one of the frames has returned.
        fn run(&mut self) -> bool {
            let mut cx = self.task.cx();
            if let Some(call) = &mut self.counts_call
                && call.as_mut().poll(&mut cx).is_ready()
            {
                self.counts_call = None;
            }
            self.input_call.as_mut().poll(&mut cx).is_ready()
        }

        fn poll_output(&mut self) -> Option<Positioned<FrameOwned>> {
            match self.output.as_mut().poll_next(&mut self.task.cx()) {
                Poll::Ready(item) => item.map(|i| i.expect("no error")),
                Poll::Pending => None,
            }
        }

        fn output_is_over(&mut self) -> bool {
            matches!(self.output.as_mut().poll_next(&mut self.task.cx()), Poll::Ready(None))
        }

        /// The next frame with its position.
        fn frame(&mut self) -> Option<(u64, FrameOwned)> {
            match self.poll_output()? {
                Positioned::Item { pos, units: 1, value, .. } => Some((pos, value)),
                other => panic!("no frame: {other:?}"),
            }
        }

        fn poll_count(&mut self) -> Option<Positioned<Taken>> {
            match self.input_taken.as_mut().poll_next(&mut self.task.cx()) {
                Poll::Ready(item) => item.map(|i| i.expect("no error")),
                Poll::Pending => None,
            }
        }

        /// The next count of frames that the module's program took.
        fn count(&mut self) -> Option<u64> {
            match self.poll_count()? {
                Positioned::Item { units: 1, value, .. } => Some(value.frames),
                other => panic!("no count: {other:?}"),
            }
        }

        /// Says that the host's program took `frames` in all.
        fn took(&mut self, attach: u32, frames: u64) {
            self.counts.put(Taken { attach, frames });
            self.run();
        }
    }

    /// A frame that differs from others by `n`.
    fn frame(n: u32) -> FrameOwned {
        FrameOwned::Late(Late { track: TrackNum::new(n + 1), items: 1 })
    }

    fn ready(carrier: &mut ModuleCarrier, task: &Task) -> Poll<Result<(), Broken>> {
        carrier.poll_ready(&mut task.cx())
    }

    fn receive(carrier: &mut ModuleCarrier, task: &Task) -> Poll<Result<FrameOwned, Broken>> {
        carrier.poll_receive(&mut task.cx())
    }

    fn cause(broken: &Broken) -> LinkEnd {
        let cause = broken.cause.as_ref().expect("a break has its cause");
        *cause.downcast_ref().expect("the end of the link")
    }

    /// Why both sides of `carrier` are broken.
    fn end_of(carrier: &mut ModuleCarrier) -> LinkEnd {
        let task = Task::new();
        let (Poll::Ready(Err(send)), Poll::Ready(Err(take))) = (ready(carrier, &task), receive(carrier, &task)) else {
            panic!("the carrier is not broken");
        };
        assert_eq!(cause(&send), cause(&take), "both ways break for one cause");
        cause(&send)
    }

    #[test]
    fn frames_go_both_ways_in_order() {
        let feeds = feeds();
        let (mut carrier, task) = (attach(&feeds, 1), Task::new());
        let mut host = Host::open(&feeds);
        for n in 0..3 {
            assert!(matches!(ready(&mut carrier, &task), Poll::Ready(Ok(()))), "there is room");
            carrier.send(frame(n)).expect("the link is there");
            host.input.put(frame(100 + n));
        }
        host.run();
        for n in 0..3 {
            assert_eq!(host.frame(), Some((u64::from(n), frame(n))), "positions count frames from 0");
            assert!(matches!(receive(&mut carrier, &task), Poll::Ready(Ok(f)) if f == frame(100 + n)), "frame {n}");
        }
        assert_eq!(host.frame(), None, "nothing more was sent");
        assert!(receive(&mut carrier, &task).is_pending(), "nothing more came");
    }

    #[test]
    fn frames_a_slow_module_does_not_take_stay_in_the_link() {
        let feeds = feeds();
        let (mut carrier, task) = (attach(&feeds, 1), Task::new());
        let mut host = Host::open(&feeds);
        for n in 0..20 {
            host.input.put(frame(n));
        }
        host.run();
        assert_eq!(host.input.waiting(), 20 - WAITING_MAX, "the rest holds the host's credit");
        host.task.was_woken();
        assert!(receive(&mut carrier, &task).is_ready(), "the first one");
        assert!(host.task.was_woken(), "the call is woken for the free place");
        host.run();
        assert_eq!(host.input.waiting(), 19 - WAITING_MAX, "one more is read");
    }

    #[test]
    fn a_slow_host_stops_the_sender_and_a_free_place_wakes_it() {
        let feeds = feeds();
        let (mut carrier, task) = (attach(&feeds, 1), Task::new());
        let mut host = Host::open(&feeds);
        for n in 0..WAITING_MAX {
            assert!(ready(&mut carrier, &task).is_ready(), "room for frame {n}");
            carrier.send(frame(0)).expect("the link is there");
        }
        assert!(ready(&mut carrier, &task).is_pending(), "no room");
        task.was_woken();
        assert!(host.frame().is_some(), "the link takes one");
        assert!(task.was_woken(), "the sender is woken");
        assert!(ready(&mut carrier, &task).is_ready(), "room again");
    }

    #[test]
    fn a_frame_sent_without_room_breaks_the_carrier() {
        let feeds = feeds();
        let mut carrier = attach(&feeds, 1);
        for _ in 0..WAITING_MAX {
            carrier.send(frame(0)).expect("there is room");
        }
        assert_eq!(cause(&carrier.send(frame(0)).expect_err("no room")), LinkEnd::NotReady);
        assert_eq!(end_of(&mut carrier), LinkEnd::NotReady);
    }

    #[test]
    fn taken_counts_what_the_hosts_program_took_and_wakes_the_sender() {
        let feeds = feeds();
        let (mut carrier, task) = (attach(&feeds, 1), Task::new());
        let mut host = Host::open(&feeds);
        for n in 0..3 {
            carrier.send(frame(n)).expect("there is room");
        }
        assert!(ready(&mut carrier, &task).is_ready(), "and still room");
        while host.frame().is_some() {}
        assert_eq!(carrier.taken(), 0, "frames on the link are not taken");
        task.was_woken();
        host.took(1, 2);
        assert!(task.was_woken(), "woken by the count though the last answer was ready");
        assert_eq!(carrier.taken(), 2);
    }

    #[test]
    fn a_count_of_an_earlier_attach_is_not_counted() {
        let feeds = feeds();
        let mut carrier = attach(&feeds, 5);
        let mut host = Host::open(&feeds);
        carrier.send(frame(0)).expect("there is room");
        assert!(host.frame().is_some());
        host.took(4, 1);
        assert_eq!(carrier.taken(), 0, "it speaks of another attach");
        host.took(5, 1);
        assert_eq!(carrier.taken(), 1);
    }

    #[test]
    fn a_count_above_what_was_sent_or_going_down_breaks_the_link() {
        for (counts, said, before) in [(&[3][..], 3, 0), (&[2, 1][..], 1, 2)] {
            let feeds = feeds();
            let (mut carrier, task) = (attach(&feeds, 1), Task::new());
            let mut host = Host::open(&feeds);
            // the third one is sent, but not on the link: no host has taken it
            for n in 0..3 {
                carrier.send(frame(n)).expect("there is room");
            }
            assert!(host.frame().is_some() && host.frame().is_some(), "two are on the link");
            for count in counts {
                host.took(1, *count);
            }
            carrier.taken();
            assert_eq!(end_of(&mut carrier), LinkEnd::WrongCount { said, before, sent: 2 });
            assert!(ready(&mut carrier, &task).is_ready(), "it stays broken");
            assert!(host.output_is_over(), "the host sees the end");
        }
    }

    #[test]
    fn the_host_hears_the_newest_count_only() {
        let feeds = feeds();
        let (mut carrier, task) = (attach(&feeds, 1), Task::new());
        let mut host = Host::open(&feeds);
        assert_eq!(host.count(), Some(0), "the first count says that the stream runs");
        assert_eq!(host.count(), None, "nothing changed");
        for n in 0..5 {
            host.input.put(frame(n));
        }
        host.run();
        assert_eq!(host.count(), None, "frames that only arrived are not taken");
        for _ in 0..5 {
            assert!(receive(&mut carrier, &task).is_ready());
        }
        assert!(host.task.was_woken(), "the link is told that there is a count");
        assert_eq!(host.count(), Some(5), "one count for five frames");
        assert_eq!(host.count(), None);
    }

    #[test]
    fn finish_is_given_once_the_host_has_its_count() {
        let feeds = feeds();
        let (mut carrier, task) = (attach(&feeds, 1), Task::new());
        let mut host = Host::open(&feeds);
        assert_eq!(host.count(), Some(0));
        host.input.put(FrameOwned::Finish);
        host.run();
        assert!(receive(&mut carrier, &task).is_pending(), "the host does not know yet");
        assert_eq!(host.count(), Some(1), "the count has Finish in it");
        assert!(receive(&mut carrier, &task).is_pending(), "the count is on its way");
        task.was_woken();
        assert_eq!(host.count(), None, "the link asks for the next: this one is there");
        assert!(task.was_woken(), "the receiver is woken");
        assert!(matches!(receive(&mut carrier, &task), Poll::Ready(Ok(FrameOwned::Finish))));
        assert!(receive(&mut carrier, &task).is_pending(), "once");
    }

    #[test]
    fn finish_is_held_for_a_limited_time_when_the_host_never_takes_its_count() {
        let runtime = paused();
        let _timers = runtime.enter();
        let feeds = feeds();
        let mut carrier = attach(&feeds, 1);
        let mut host = Host::open(&feeds);
        assert_eq!(host.count(), Some(0));
        host.input.put(FrameOwned::Finish);
        host.run();
        runtime.block_on(async {
            // the time counts from the end of the feed, not from its start
            sleep(FINISH_HOLD_MAX * 3).await;
            let begin = Instant::now();
            let last = std::future::poll_fn(|cx| carrier.poll_receive(cx)).await.expect("the link is there");
            assert_eq!(last, FrameOwned::Finish);
            // a timer fires at the next whole millisecond
            let held = begin.elapsed();
            assert!(held >= FINISH_HOLD_MAX, "held for {held:?}");
            assert!(held <= FINISH_HOLD_MAX + Duration::from_millis(1), "held for {held:?}");
        });
    }

    #[test]
    fn finish_is_given_also_when_the_host_is_gone() {
        let feeds = feeds();
        let (mut carrier, task) = (attach(&feeds, 1), Task::new());
        let mut host = Host::open(&feeds);
        host.input.put(frame(1));
        host.input.put(FrameOwned::Finish);
        host.run();
        drop(host);
        assert!(
            matches!(receive(&mut carrier, &task), Poll::Ready(Ok(f)) if f == frame(1)),
            "what arrived is not lost"
        );
        assert!(
            matches!(receive(&mut carrier, &task), Poll::Ready(Ok(FrameOwned::Finish))),
            "the module has everything"
        );
        assert!(matches!(receive(&mut carrier, &task), Poll::Ready(Err(b)) if cause(&b) == LinkEnd::Closed));
    }

    #[test]
    fn the_last_count_is_seen_before_the_break_however_the_host_goes() {
        // the host closes the output while its last count waits to be read; or the whole link goes with every call
        for all_at_once in [false, true] {
            let feeds = feeds();
            let (mut carrier, task) = (attach(&feeds, 1), Task::new());
            let mut host = Host::open(&feeds);
            carrier.send(FrameOwned::Finish).expect("there is room");
            assert_eq!(host.frame(), Some((0, FrameOwned::Finish)));
            assert_eq!(carrier.taken(), 0);
            assert!(ready(&mut carrier, &task).is_ready(), "the sender waits for the last count");
            task.was_woken();

            host.counts.put(Taken { attach: 1, frames: 1 });
            if all_at_once {
                drop(host);
            } else {
                host.output = Box::pin(futures_lite::stream::pending());
                assert!(lock(&carrier.link.state).end.is_none(), "a count may still be on its way");
                host.run();
            }

            assert!(task.was_woken(), "woken, all at once: {all_at_once}");
            assert!(ready(&mut carrier, &task).is_pending(), "the sender is sent back to the count");
            assert!(task.was_woken(), "and polled again at once");
            assert_eq!(carrier.taken(), 1, "the feed is complete");
            assert!(matches!(ready(&mut carrier, &task), Poll::Ready(Err(b)) if cause(&b) == LinkEnd::Closed));
        }
    }

    #[test]
    fn both_ways_full_do_not_hold_up_the_counts() {
        let feeds = feeds();
        let (mut carrier, task) = (attach(&feeds, 1), Task::new());
        let mut host = Host::open(&feeds);
        assert_eq!(host.count(), Some(0));
        for n in 0..50 {
            host.input.put(frame(n));
        }
        assert!(host.frame().is_none());
        carrier.send(frame(0)).expect("there is room");
        assert!(host.frame().is_some(), "one frame is with the host");
        while ready(&mut carrier, &task).is_ready() {
            carrier.send(frame(1)).expect("there is room");
        }
        host.run();
        assert!(host.input.waiting() > 0, "the input is full, and the output waits for the host");
        host.took(1, 1);
        assert_eq!(carrier.taken(), 1, "the host's count passes the full input");
        assert!(receive(&mut carrier, &task).is_ready());
        assert_eq!(host.count(), Some(1), "the module's count passes the full output");
    }

    #[test]
    fn a_new_attach_breaks_the_one_before_it_asks_the_author() {
        let feeds = feeds();
        let first = attach(&feeds, 1);
        let mut host = Host::open(&feeds);
        host.input.put(frame(1));
        host.run();
        lock(&feeds.author().carriers).push(first);
        let _second = attach(&feeds, 2);
        assert_eq!(*lock(&feeds.author().broken_before), [true]);
        let mut first = lock(&feeds.author().carriers).pop().expect("the first carrier");
        assert_eq!(end_of(&mut first), LinkEnd::Attached, "frames of the earlier attach are void");
        assert!(host.output_is_over());
    }

    #[test]
    fn frames_of_a_feed_that_is_over_run_out() {
        let feeds = feeds();
        let first = attach(&feeds, 1);
        let mut host = Host::open(&feeds);
        for n in 0..50 {
            host.input.put(frame(n));
        }
        let mut second = attach(&feeds, 2);
        assert!(!host.run(), "the old sink is still open");
        assert_eq!(host.input.waiting(), 0, "nothing holds the host's credit");
        host.input.close();
        assert!(host.run(), "the call returns with its sink");
        let task = Task::new();
        assert!(receive(&mut second, &task).is_pending(), "the new feed gets none of them, and stays whole");
        drop(first);
        assert!(ready(&mut second, &task).is_ready(), "the old carrier's end is its own");
    }

    #[test]
    fn an_attach_with_a_number_not_above_the_one_before_is_refused() {
        let feeds = feeds();
        let mut carrier = attach(&feeds, 3);
        for number in [3, 2, 0] {
            let refused = block_on(Feed::attach(&feeds, cx(), request(number))).expect_err("its counts could not be told apart");
            assert!(matches!(refused, CallError::Api(FeedErrorOwned::Bad(_))), "number {number}: {refused:?}");
        }
        assert!(ready(&mut carrier, &Task::new()).is_ready(), "the running feed goes on");
    }

    #[test]
    fn a_bad_request_is_refused_and_the_running_feed_goes_on() {
        let feeds = feeds();
        let mut carrier = attach(&feeds, 1);
        let track = Input {
            track: TrackNum::new(1),
            run: RUN,
            first_item: ItemNum::ZERO,
            by_module: false,
        };
        let bad = AttachOwned { inputs: vec![track, track], ..request(2) };
        let refused = block_on(Feed::attach(&feeds, cx(), bad)).expect_err("a track named twice");
        assert!(matches!(refused, CallError::Api(FeedErrorOwned::Bad(_))));
        assert_eq!(lock(&feeds.author().carriers).len(), 0, "the author is not asked");
        assert!(ready(&mut carrier, &Task::new()).is_ready(), "the running feed goes on");
    }

    #[test]
    fn an_author_who_refuses_has_a_broken_carrier_and_a_short_reason() {
        let feeds = feeds();
        *lock(&feeds.author().refuses) = Some(FeedErrorOwned::Refused("ø".repeat(REASON_MAX)));
        let _timers = timers();
        let refused = block_on(Feed::attach(&feeds, cx(), request(1))).expect_err("the author refuses");
        let CallError::Api(FeedErrorOwned::Refused(why)) = refused else {
            panic!("another error")
        };
        assert_eq!(why, "ø".repeat(REASON_MAX / 2), "cut between two characters");
        let mut carrier = lock(&feeds.author().carriers).pop().expect("the author has it");
        assert_eq!(end_of(&mut carrier), LinkEnd::Refused);
    }

    #[test]
    fn an_attach_given_up_before_its_answer_breaks_the_carrier() {
        let feeds = Feeds::new(Author { never_answers: true, ..Author::default() });
        let _timers = timers();
        let mut call = Box::pin(Feed::attach(&feeds, cx(), request(1)));
        assert!(call.as_mut().poll(&mut Task::new().cx()).is_pending());
        drop(call);
        let mut carrier = lock(&feeds.author().carriers).pop().expect("the author has it");
        assert_eq!(end_of(&mut carrier), LinkEnd::Abandoned);
    }

    /// Has the author answer attach 1 only after `meanwhile`. Gives that answer.
    fn answered_after(feeds: &Feeds<Author>, meanwhile: impl FnOnce()) -> Result<AttachedOwned, CallError<FeedErrorOwned>> {
        let _timers = timers();
        let free = Arc::new(AtomicBool::new(false));
        *lock(&feeds.author().held) = Some(Arc::clone(&free));
        let mut call = Box::pin(Feed::attach(feeds, cx(), request(1)));
        assert!(call.as_mut().poll(&mut Task::new().cx()).is_pending(), "the author takes its time");
        meanwhile();
        free.store(true, Ordering::Relaxed);
        block_on(call)
    }

    #[test]
    fn an_attach_that_is_over_before_its_answer_is_an_error() {
        let feeds = feeds();
        let mut second = None;
        let late = answered_after(&feeds, || second = Some(attach(&feeds, 2)));
        assert!(matches!(late, Err(CallError::Unavailable(_))), "attached anew: {late:?}");
        let mut second = second.expect("it was made");
        let mut host = Host::open(&feeds);
        second.send(frame(0)).expect("the newer feed is whole");
        assert_eq!(host.frame(), Some((0, frame(0))));

        let feeds = self::feeds();
        let late = answered_after(&feeds, || block_on(Feed::detach(&feeds, cx())).expect("it detaches"));
        assert!(matches!(late, Err(CallError::Unavailable(_))), "detached: {late:?}");
    }

    #[test]
    fn an_author_may_be_done_before_the_answer() {
        let feeds = feeds();
        let answer = answered_after(&feeds, || {
            let mut carrier = lock(&feeds.author().carriers).pop().expect("the author has it");
            carrier.send(FrameOwned::Finish).expect("there is room");
        });
        assert!(answer.is_ok(), "{answer:?}");
        assert_eq!(Host::open(&feeds).frame(), Some((0, FrameOwned::Finish)));
    }

    #[test]
    fn a_feed_that_is_over_keeps_no_frames() {
        let feeds = feeds();
        let kept = |link: &Link| {
            let s = lock(&link.state);
            (s.came.len(), s.going.len())
        };

        let mut carrier = attach(&feeds, 1);
        let link = Arc::clone(&carrier.link);
        let mut host = Host::open(&feeds);
        host.input.put(frame(0));
        host.run();
        carrier.send(frame(1)).expect("there is room");
        drop(host);
        assert_eq!(kept(&link), (1, 0), "the author may still take what came");
        drop(carrier);
        assert_eq!(kept(&link), (0, 0), "the host went first");

        let mut carrier = attach(&feeds, 2);
        let link = Arc::clone(&carrier.link);
        let host = Host::open(&feeds);
        carrier.send(frame(1)).expect("there is room");
        drop(carrier);
        assert_eq!(kept(&link), (0, 1), "it still goes out");
        drop(host);
        assert_eq!(kept(&link), (0, 0), "the carrier went first");

        let mut carrier = attach(&feeds, 3);
        let link = Arc::clone(&carrier.link);
        carrier.send(frame(1)).expect("there is room");
        drop(carrier);
        block_on(Feed::detach(&feeds, cx())).expect("it detaches");
        assert_eq!(kept(&link), (0, 0), "no stream was ever opened");
    }

    /// Counts how often it is woken or dropped while the lock of the link is held.
    struct Looks {
        link: std::sync::Weak<Link>,
        held: Arc<AtomicUsize>,
    }

    impl Looks {
        fn task(link: &Arc<Link>, held: &Arc<AtomicUsize>) -> Task {
            let looks = Self { link: Arc::downgrade(link), held: Arc::clone(held) };
            Task { woken: Arc::default(), waker: Waker::from(Arc::new(looks)) }
        }

        fn look(&self) {
            if self.link.upgrade().is_some_and(|link| link.state.try_lock().is_err()) {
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
        let feeds = feeds();
        let mut carrier = attach(&feeds, 1);
        let link = Arc::clone(&carrier.link);
        let mut host = Host::open(&feeds);
        let held = Arc::new(AtomicUsize::new(0));
        assert_eq!(host.count(), Some(0));
        for n in 0..3 {
            // each round takes the places of the wakers of the one before
            host.task = Looks::task(&link, &held);
            host.run();
            assert_eq!(host.frame(), None);
            assert_eq!(host.count(), None);
            assert!(ready(&mut carrier, &Looks::task(&link, &held)).is_ready());
            assert!(receive(&mut carrier, &Looks::task(&link, &held)).is_pending());
            carrier.send(frame(n)).expect("there is room");
            assert!(host.frame().is_some());
            host.took(1, u64::from(n) + 1);
            host.input.put(frame(n));
            host.run();
            assert!(receive(&mut carrier, &Looks::task(&link, &held)).is_ready());
            assert_eq!(host.count(), Some(u64::from(n) + 1));
        }
        block_on(Feed::detach(&feeds, cx())).expect("it detaches");
        assert_eq!(held.load(Ordering::Relaxed), 0);
    }

    #[test]
    fn detach_breaks_the_carrier_and_tells_the_author() {
        let feeds = feeds();
        block_on(Feed::detach(&feeds, cx())).expect("no feed is no error");
        let mut carrier = attach(&feeds, 1);
        let mut host = Host::open(&feeds);
        let task = Task::new();
        assert!(ready(&mut carrier, &task).is_ready() && receive(&mut carrier, &task).is_pending());
        block_on(Feed::detach(&feeds, cx())).expect("it detaches");
        assert!(task.was_woken());
        assert_eq!(end_of(&mut carrier), LinkEnd::Detached);
        assert!(host.output_is_over());
        assert_eq!(feeds.author().detached.load(Ordering::Relaxed), 2);
    }

    #[test]
    fn what_was_sent_before_the_carrier_is_dropped_still_goes_out() {
        let feeds = feeds();
        let (mut carrier, task) = (attach(&feeds, 1), Task::new());
        let mut host = Host::open(&feeds);
        assert_eq!(host.count(), Some(0));
        host.input.put(frame(9));
        host.run();
        assert!(receive(&mut carrier, &task).is_ready());
        carrier.send(frame(0)).expect("there is room");
        carrier.send(FrameOwned::Finish).expect("there is room");
        drop(carrier);
        assert_eq!(host.frame(), Some((0, frame(0))));
        assert_eq!(host.frame(), Some((1, FrameOwned::Finish)));
        assert!(host.output_is_over());
        assert_eq!(host.count(), Some(1), "the last count goes out too");
        assert!(matches!(host.input_taken.as_mut().poll_next(&mut host.task.cx()), Poll::Ready(None)));
    }

    #[test]
    fn a_stream_opened_twice_breaks_the_link() {
        for way in [Way::Input, Way::Output, Way::OutputTaken, Way::InputTaken] {
            let feeds = feeds();
            let mut carrier = attach(&feeds, 1);
            let _host = Host::open(&feeds);
            let again = match way {
                Way::Input => block_on(Feed::input(&feeds, cx(), Sent::new().source())).err(),
                Way::Output => block_on(Feed::output(&feeds, cx())).err(),
                Way::OutputTaken => block_on(Feed::output_taken(&feeds, cx(), Sent::new().source())).err(),
                Way::InputTaken => block_on(Feed::input_taken(&feeds, cx())).err(),
            };
            assert!(again.is_some(), "{way:?}");
            assert_eq!(end_of(&mut carrier), LinkEnd::Reopened, "{way:?}");
        }
    }

    #[test]
    fn no_stream_opens_without_an_attach_and_none_resumes() {
        let feeds = feeds();
        assert!(block_on(Feed::input(&feeds, cx(), Sent::new().source())).is_err());
        assert!(block_on(Feed::output(&feeds, cx())).is_err());
        assert!(block_on(Feed::output_taken(&feeds, cx(), Sent::new().source())).is_err());
        assert!(block_on(Feed::input_taken(&feeds, cx())).is_err());
        let _carrier = attach(&feeds, 1);
        assert!(block_on(Feed::output_resume(&feeds, cx(), Cursor { session: 1, pos: 0 })).is_err());
        assert!(block_on(Feed::input_taken_resume(&feeds, cx(), Cursor { session: 1, pos: 0 })).is_err());
    }

    #[test]
    fn a_break_wakes_who_was_answered_ready() {
        let feeds = feeds();
        let mut carrier = attach(&feeds, 1);
        let mut host = Host::open(&feeds);
        let (sender, receiver) = (Task::new(), Task::new());
        host.input.put(frame(0));
        host.run();
        assert!(ready(&mut carrier, &sender).is_ready());
        assert!(receive(&mut carrier, &receiver).is_ready());
        sender.was_woken();
        receiver.was_woken();
        drop(host);
        assert!(sender.was_woken(), "the sender");
        assert!(receiver.was_woken(), "the receiver");
    }
}
