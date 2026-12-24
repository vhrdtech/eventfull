//! One carrier for a reader and a writer.

use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::task::{Context, Poll, Wake, Waker};

use eventfull_feed_api::FrameOwned;

use crate::carrier::{Broken, Carrier};

/// One of two handles on a carrier: a reader takes frames out of one while a writer sends into the other, in the same
/// task or in two.
///
/// After a break both are broken, and a new carrier gives new halves.
#[derive(Debug)]
pub struct CarrierHalf<C> {
    carrier: Arc<Mutex<C>>,
    tasks: Arc<Tasks>,
    side: Side,
}

#[derive(Debug, Clone, Copy)]
enum Side {
    First,
    Second,
}

/// The tasks of the two halves. The carrier knows one waker, which wakes both.
#[derive(Debug, Default)]
struct Tasks {
    waiting: Mutex<[Option<Waker>; 2]>,
}

/// Two handles on `carrier`.
pub fn halves<C: Carrier>(carrier: C) -> (CarrierHalf<C>, CarrierHalf<C>) {
    let carrier = Arc::new(Mutex::new(carrier));
    let tasks = Arc::new(Tasks::default());
    let half = |side| CarrierHalf { carrier: Arc::clone(&carrier), tasks: Arc::clone(&tasks), side };
    (half(Side::First), half(Side::Second))
}

impl Wake for Tasks {
    fn wake(self: Arc<Self>) {
        self.wake_by_ref();
    }

    fn wake_by_ref(self: &Arc<Self>) {
        // the lock is free again when a task is woken: it may poll at once
        let waiting = std::mem::take(&mut *lock(&self.waiting));
        waiting.into_iter().flatten().for_each(Waker::wake);
    }
}

impl Tasks {
    /// The task of `side` is woken at the next change.
    fn wait(&self, side: Side, waker: &Waker) {
        let mut waiting = lock(&self.waiting);
        let [first, second] = &mut *waiting;
        let mine = match side {
            Side::First => first,
            Side::Second => second,
        };
        *mine = Some(waker.clone());
    }
}

impl<C> CarrierHalf<C> {
    /// Runs `poll` on the carrier, which wakes the tasks of both halves.
    fn poll<T>(&self, cx: &Context<'_>, poll: impl FnOnce(&mut C, &mut Context<'_>) -> T) -> T {
        // before the carrier is asked, so that no wake is missed
        self.tasks.wait(self.side, cx.waker());
        let waker = Waker::from(Arc::clone(&self.tasks));
        poll(&mut lock(&self.carrier), &mut Context::from_waker(&waker))
    }
}

impl<C: Carrier> Carrier for CarrierHalf<C> {
    fn poll_ready(&mut self, cx: &mut Context<'_>) -> Poll<Result<(), Broken>> {
        self.poll(cx, C::poll_ready)
    }

    fn send(&mut self, frame: FrameOwned) -> Result<(), Broken> {
        lock(&self.carrier).send(frame)
    }

    fn poll_receive(&mut self, cx: &mut Context<'_>) -> Poll<Result<FrameOwned, Broken>> {
        self.poll(cx, C::poll_receive)
    }

    fn taken(&self) -> u64 {
        lock(&self.carrier).taken()
    }
}

/// A half that panicked in the carrier left it as the carrier left itself: the other goes on with that.
fn lock<T>(shared: &Mutex<T>) -> MutexGuard<'_, T> {
    shared.lock().unwrap_or_else(PoisonError::into_inner)
}
