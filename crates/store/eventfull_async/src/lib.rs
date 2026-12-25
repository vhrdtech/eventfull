//! Futures and streams over an eventfull store, on any executor.
//!
//! The store's own types offer `poll_*` methods over `core::task` only ([Subscription::poll_changed],
//! [Subscription::poll_items]); this crate wraps them as futures and a [Stream], so async readers wait for changes
//! and items without a thread of their own. It takes no runtime.
//!
//! Every future is cancel-safe. A [Changed] dropped before it is Ready loses no change: changes are found by comparing
//! versions, so the next look sees them. An [Items] future takes nothing from the subscription: it waits on the
//! track's count alone. A dropped future lets go of its task, so nothing wakes it later.
//!
//! An [Items] future is woken only when the count reaches what it waits for, the run closes, its writer is dropped or
//! the store goes; a push below the count wakes nobody. A poll reads no file: a run closed in this process answers from
//! its counts at the close, and one the store holds no count of answers [ItemsWait::ReadFiles], for the caller to read
//! on a blocking thread.
//!
//! Reads stay synchronous: a snapshot or a read is CPU work, microseconds to milliseconds, and belongs on a blocking
//! thread or the thread that draws, not on an async worker.

use core::future::Future;
use core::pin::Pin;
use core::task::{Context, Poll};

use eventfull_core::{RunId, TrackId};
use eventfull_store::Count;
use eventfull_store::store::{Change, ItemsWait, Look, Subscription};
use futures_core::Stream;

/// Async waits on a [Subscription].
pub trait SubscriptionExt {
    /// Ready with what changed since the last look, or [Look::StoreGone].
    fn changed(&mut self) -> Changed<'_>;
    /// Ready once `track` of `run` holds `at_least` items by `count`, or when the wait ends otherwise: the run closed
    /// below it, no such track, no count in memory, the writer dropped, the store gone ([ItemsWait]).
    fn items(&mut self, run: RunId, track: TrackId, at_least: u64, count: Count) -> Items<'_>;
    /// The changes as a stream, one item per look; it ends once the store is gone.
    fn changes(self) -> Changes;
}

impl SubscriptionExt for Subscription {
    fn changed(&mut self) -> Changed<'_> {
        Changed(self)
    }

    fn items(&mut self, run: RunId, track: TrackId, at_least: u64, count: Count) -> Items<'_> {
        Items { sub: self, run, track, at_least, count }
    }

    fn changes(self) -> Changes {
        Changes(self)
    }
}

/// The future of [SubscriptionExt::changed].
#[must_use = "a future does nothing unless polled"]
pub struct Changed<'a>(&'a mut Subscription);

impl Future for Changed<'_> {
    type Output = Look;

    fn poll(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Self::Output> {
        self.get_mut().0.poll_changed(cx)
    }
}

impl Drop for Changed<'_> {
    fn drop(&mut self) {
        self.0.cancel_wait();
    }
}

/// The future of [SubscriptionExt::items].
#[must_use = "a future does nothing unless polled"]
pub struct Items<'a> {
    sub: &'a mut Subscription,
    run: RunId,
    track: TrackId,
    at_least: u64,
    count: Count,
}

impl Future for Items<'_> {
    type Output = ItemsWait;

    fn poll(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Self::Output> {
        let me = self.get_mut();
        me.sub.poll_items(me.run, me.track, me.at_least, me.count, cx)
    }
}

impl Drop for Items<'_> {
    fn drop(&mut self) {
        self.sub.cancel_wait();
    }
}

/// The stream of [SubscriptionExt::changes].
#[must_use = "a stream does nothing unless polled"]
pub struct Changes(Subscription);

impl Changes {
    /// The subscription back.
    pub fn into_inner(self) -> Subscription {
        self.0
    }
}

impl Stream for Changes {
    type Item = Vec<Change>;

    fn poll_next(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Option<Self::Item>> {
        self.get_mut().0.poll_changed(cx).map(|look| match look {
            Look::Changed(changes) => Some(changes),
            Look::StoreGone => None,
        })
    }
}
