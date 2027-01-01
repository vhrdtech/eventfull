//! What is read of an input, counted and ended at its last item.

use core::mem;
use core::pin::Pin;
use core::task::{Context, Poll, Waker};
use std::error::Error;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use eventfull_export_api::RecordedInput;
use eventfull_export_module::{Items, ReadFault};
use eventfull_feed::{Begin, News, ReadItems, Source, Supply};
use eventfull_feed_api::{EndOwned, HowOwned, Next};
use ww_tape::{ItemNum, TrackNum};

use super::Blocks;
use crate::SourceError;

/// How far the inputs of an export are.
#[derive(Debug, Clone, Default)]
pub(crate) struct Moved(Arc<Mutex<State>>);

#[derive(Debug, Default)]
struct State {
    /// The items the module took of the inputs before, and of the one that goes in now.
    before: u64,
    now: u64,
    /// How many inputs were read to their end.
    ended: usize,
    /// Whether the module has nothing to take: the recording is being read, or the feed waits for its turn.
    waits: bool,
}

impl Moved {
    /// The next input begins.
    pub(crate) fn begin(&self) {
        let mut state = self.lock();
        state.before = state.before.saturating_add(mem::take(&mut state.now));
        state.waits = true;
    }

    /// The items the module took so far.
    pub(crate) fn taken(&self) -> u64 {
        let state = self.lock();
        state.before.saturating_add(state.now)
    }

    /// How many inputs were read to their end.
    pub(crate) fn ended(&self) -> usize {
        self.lock().ended
    }

    /// Whether the module has nothing to take.
    pub(crate) fn waits(&self) -> bool {
        self.lock().waits
    }

    fn set_waits(&self, waits: bool) {
        self.lock().waits = waits;
    }

    /// The module took the items of `wanted` before `next`.
    fn take(&self, wanted: RecordedInput, next: ItemNum) {
        let now = next.get().min(wanted.end_item).saturating_sub(wanted.first_item);
        let mut state = self.lock();
        state.now = state.now.max(now);
    }

    fn end(&self) {
        let mut state = self.lock();
        state.ended += 1;
        state.waits = false;
    }

    fn lock(&self) -> MutexGuard<'_, State> {
        // numbers, whole after every change
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// A source whose error is boxed.
pub(super) struct Boxed<S>(pub(super) S);

impl<S: Source<Error: Error + Send + Sync + 'static>> Source for Boxed<S> {
    type Error = SourceError;

    fn begin(&mut self, begin: &Begin) -> Result<(), SourceError> {
        self.0.begin(begin).map_err(Into::into)
    }

    fn poll_next(&mut self, cx: &mut Context<'_>, now: Duration) -> Poll<Result<Option<Supply>, SourceError>> {
        self.0.poll_next(cx, now).map_err(Into::into)
    }

    fn wake_at(&self) -> Option<Duration> {
        self.0.wake_at()
    }

    fn taken(&mut self, next: Next) {
        self.0.taken(next);
    }
}

/// How far an input is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum At {
    Items,
    /// Its last item went, and this is the one after it.
    Last(ItemNum),
    /// Its end went.
    Over,
    /// Nothing follows, and that was counted.
    Counted,
}

/// The blocks of one input.
pub(super) struct CountedBlocks {
    source: Blocks,
    track: TrackNum,
    wanted: RecordedInput,
    moved: Moved,
    at: At,
}

impl CountedBlocks {
    pub(super) const fn new(source: Blocks, track: TrackNum, wanted: RecordedInput, moved: Moved) -> Self {
        Self { source, track, wanted, moved, at: At::Items }
    }
}

impl Source for CountedBlocks {
    type Error = SourceError;

    fn begin(&mut self, begin: &Begin) -> Result<(), SourceError> {
        self.at = At::Items;
        self.source.begin(begin)
    }

    fn poll_next(&mut self, cx: &mut Context<'_>, now: Duration) -> Poll<Result<Option<Supply>, SourceError>> {
        match self.at {
            At::Items => {}
            At::Last(items) => {
                self.at = At::Over;
                let end = EndOwned { track: self.track, items, how: HowOwned::Finished };
                return Poll::Ready(Ok(Some(Supply::End(end))));
            }
            At::Over => {
                self.at = At::Counted;
                self.moved.end();
                return Poll::Ready(Ok(None));
            }
            At::Counted => return Poll::Ready(Ok(None)),
        }
        let next = self.source.poll_next(cx, now);
        self.moved.set_waits(next.is_pending());
        if let Poll::Ready(Ok(Some(supply))) = &next {
            let until = match supply {
                Supply::Block(block) => Some(block.next_item),
                Supply::Gap(gap) => gap.first_item.checked_add(gap.items),
                Supply::End(_) => {
                    self.at = At::Over;
                    None
                }
                _ => None,
            };
            if let Some(until) = until.filter(|until| until.get() >= self.wanted.end_item) {
                self.at = At::Last(until);
            }
        }
        next
    }

    fn wake_at(&self) -> Option<Duration> {
        if self.at == At::Items { self.source.wake_at() } else { None }
    }

    fn taken(&mut self, next: Next) {
        self.moved.take(self.wanted, next.item);
        self.source.taken(next);
    }
}

/// The items of one input, for a module in the same program.
pub(super) struct CountedItems {
    items: Items,
    wanted: RecordedInput,
    moved: Moved,
    is_over: bool,
    end: Arc<Mutex<Ending>>,
}

/// How the reading of an input ended.
#[derive(Default)]
struct Ending {
    ended: Option<Result<(), SourceError>>,
    waker: Option<Waker>,
}

/// Waits until a module has read an input, or has let go of it.
pub struct FeedingItems(Arc<Mutex<Ending>>);

fn lock(ending: &Mutex<Ending>) -> MutexGuard<'_, Ending> {
    // only whole values are moved in and out under it
    ending.lock().unwrap_or_else(PoisonError::into_inner)
}

impl Future for FeedingItems {
    type Output = Result<(), SourceError>;

    fn poll(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Self::Output> {
        let mut ending = lock(&self.0);
        if let Some(ended) = ending.ended.take() {
            return Poll::Ready(ended);
        }
        ending.waker = Some(cx.waker().clone());
        Poll::Pending
    }
}

impl CountedItems {
    pub(super) fn new(items: Items, wanted: RecordedInput, moved: Moved) -> (Self, FeedingItems) {
        let end = Arc::new(Mutex::new(Ending::default()));
        let feeding = FeedingItems(Arc::clone(&end));
        (Self { items, wanted, moved, is_over: false, end }, feeding)
    }

    fn finish(&self, ended: Result<(), SourceError>) {
        let mut ending = lock(&self.end);
        // the first end is the one that counts
        ending.ended.get_or_insert(ended);
        let waker = ending.waker.take();
        drop(ending);
        if let Some(waker) = waker {
            waker.wake();
        }
    }
}

impl ReadItems for CountedItems {
    type Error = ReadFault;

    fn poll_next(&mut self, cx: &mut Context<'_>) -> Poll<Result<Option<News>, ReadFault>> {
        if self.is_over {
            return Poll::Ready(Ok(None));
        }
        let next = self.items.poll_next(cx);
        self.moved.set_waits(next.is_pending());
        let until = match &next {
            Poll::Ready(Ok(Some(News::Samples(batch)))) => batch.first_item.checked_add(batch.len() as u64),
            Poll::Ready(Ok(Some(News::Gap(gap)))) => gap.first_item.checked_add(gap.items),
            Poll::Ready(Ok(Some(News::Levels(batch)))) => batch.first_item.checked_add(batch.len() as u64),
            _ => None,
        };
        if let Some(until) = until {
            self.moved.take(self.wanted, until);
        }
        let is_last = until.is_some_and(|until| until.get() >= self.wanted.end_item);
        if is_last || matches!(next, Poll::Ready(Ok(None))) {
            self.is_over = true;
            self.moved.end();
        }
        match next {
            Poll::Ready(Err(e)) => {
                self.is_over = true;
                // the app tells its own error with its causes, the module only that there was one
                let told = e.to_string();
                self.finish(Err(e));
                Poll::Ready(Err(told.into()))
            }
            next => next,
        }
    }
}

impl Drop for CountedItems {
    fn drop(&mut self) {
        self.finish(Ok(()));
    }
}
