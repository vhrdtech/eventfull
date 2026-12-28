//! Change notification without an async runtime: a [Hub] raises a flag per subscriber, coalesced.
//!
//! A writer raises the hub on every change of a live run; each subscriber's [Signal] is one flag, so a burst of
//! changes costs one atomic swap per subscriber each and wakes a subscriber once. Only the edge from clear to raised
//! takes the subscriber's lock and runs its wakers. The hub counts the flags that are clear, so a raise while every
//! subscriber's flag is raised already costs one atomic load, however many subscribe. What changed is not queued: a
//! subscriber compares versions when it looks ([Subscription](crate::store::Subscription)), so nothing grows while it
//! doesn't. A task polled by an executor waits on the same flag through one waker slot per subscriber
//! ([Signal::set_task]), so the store needs no runtime.

use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering, fence};
use std::sync::{Arc, Condvar, OnceLock, Weak};
use std::time::Duration;

use eventfull_core::RunId;

use crate::error::StoreError;
use crate::live::{Count, ItemCounts};
use crate::marks::Marks;
use crate::store::ItemsWait;
use crate::sync::{Mutex, RwLock};

/// A function a subscriber runs when its flag is raised, on the raising thread: it must be short and must not block (an
/// egui repaint request).
///
/// It runs with no lock of the hub held, so it may subscribe or add wakers.
pub type Waker = Arc<dyn Fn() + Send + Sync>;

/// Subscribers of a store.
pub struct Hub {
    subscribers: RwLock<Vec<Weak<Signal>>>,
    /// Subscribers whose flag is clear: a raise with none has nothing to do
    clear: Arc<AtomicUsize>,
    /// Subscribers raises visited, for tests
    #[cfg(test)]
    visits: AtomicUsize,
}

impl core::fmt::Debug for Hub {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("Hub").field("subscribers", &self.read().len()).finish()
    }
}

impl Hub {
    /// The hub of a store with `marks`: no subscriber yet.
    pub(crate) fn new(marks: Marks) -> Self {
        Self {
            subscribers: RwLock::new(marks.lock("subscribers"), Vec::new()),
            clear: Arc::default(),
            #[cfg(test)]
            visits: AtomicUsize::new(0),
        }
    }

    fn read(&self) -> std::sync::RwLockReadGuard<'_, Vec<Weak<Signal>>> {
        self.subscribers.reading("no panic holds the subscriber list")
    }

    /// Raise every subscriber's flag, after letting go of the list; nothing to do while every flag is raised.
    pub fn raise(&self) {
        // pairs with the fence in Signal::take: either this load sees the subscriber's flag cleared, or the
        // subscriber's look after its take sees the change this raise is for
        fence(Ordering::SeqCst);
        if self.clear.load(Ordering::Relaxed) == 0 {
            return;
        }
        let subs: Vec<Arc<Signal>> = self.read().iter().filter_map(Weak::upgrade).collect();
        #[cfg(test)]
        self.visits.fetch_add(subs.len(), Ordering::Relaxed);
        for s in subs {
            s.raise();
        }
    }

    /// A new subscriber, its flag raised so its first look sees everything.
    ///
    /// # Panics
    ///
    /// When another thread panicked while holding the subscriber list (a poisoned lock).
    pub fn subscribe(&self) -> Arc<Signal> {
        let marks = self.subscribers.marks();
        let s = Arc::new(Signal {
            raised: AtomicBool::new(true),
            clear: Arc::clone(&self.clear),
            lock: Mutex::new(marks.lock("signal"), ()),
            cv: Condvar::default(),
            wakers: Mutex::new(marks.lock("signal.wakers"), Default::default()),
            task: Mutex::new(marks.lock("signal.task"), Default::default()),
        });
        let mut subs = self.subscribers.writing("no panic holds the subscriber list");
        subs.retain(|w| w.strong_count() > 0);
        subs.push(Arc::downgrade(&s));
        s
    }
}

/// One subscriber's flag.
pub struct Signal {
    raised: AtomicBool,
    /// Its hub's count of clear flags, kept at each edge of this one
    clear: Arc<AtomicUsize>,
    lock: Mutex<()>,
    cv: Condvar,
    wakers: Mutex<Vec<Waker>>,
    /// The task waiting on this flag in a poll, woken and let go at the next raise
    task: Mutex<Option<std::task::Waker>>,
}

impl Signal {
    fn raise(&self) {
        if self.raised.swap(true, Ordering::AcqRel) {
            return;
        }
        self.clear.fetch_sub(1, Ordering::AcqRel);
        // a waiter checks the flag holding the lock: taking it here means it is either before its check or waiting
        drop(self.lock.held("no panic holds a signal's lock"));
        self.cv.notify_all();
        let wakers = self.wakers.held("no panic holds the wakers").clone();
        for w in wakers {
            w();
        }
        let task = self.task.held("no panic holds the task").take();
        if let Some(t) = task {
            t.wake();
        }
    }

    /// Whether the flag is raised, without clearing it.
    pub fn is_raised(&self) -> bool {
        self.raised.load(Ordering::Acquire)
    }

    /// Wake `task` at the next raise, in place of the task stored before unless that one wakes the same task. A poll
    /// stores its task, then checks [Self::is_raised] again, so a raise between its look and the store is not lost.
    ///
    /// # Panics
    ///
    /// When another thread panicked while holding the task (a poisoned lock).
    pub fn set_task(&self, task: &std::task::Waker) {
        let mut slot = self.task.held("no panic holds the task");
        if !slot.as_ref().is_some_and(|t| t.will_wake(task)) {
            *slot = Some(task.clone());
        }
    }

    /// Let go of the stored task: its future is gone, so no raise wakes it.
    ///
    /// # Panics
    ///
    /// When another thread panicked while holding the task (a poisoned lock).
    pub fn clear_task(&self) {
        let task = self.task.held("no panic holds the task").take();
        drop(task);
    }

    /// Clear the flag; true when it was raised.
    pub fn take(&self) -> bool {
        // counted before it is cleared: the count may be one too high for a moment, which costs a raise one visit
        // of the list, never one too low, which would let a raise skip a clear flag
        self.clear.fetch_add(1, Ordering::AcqRel);
        let was = self.raised.swap(false, Ordering::AcqRel);
        #[cfg(test)]
        tests::in_take();
        if !was {
            self.clear.fetch_sub(1, Ordering::AcqRel);
        }
        // pairs with the fence in Hub::raise, before the caller looks at what changed
        fence(Ordering::SeqCst);
        was
    }

    /// Wait until the flag is raised or `timeout` is over, then clear it; true when it was raised.
    ///
    /// # Panics
    ///
    /// When another thread panicked while holding the signal's lock (a poisoned lock).
    pub fn wait(&self, timeout: Duration) -> bool {
        let guard = self.lock.held("no panic holds a signal's lock");
        let (guard, _) = self
            .cv
            .wait_timeout_while(guard, timeout, |()| !self.raised.load(Ordering::Acquire))
            .expect("no panic holds a signal's lock");
        drop(guard);
        self.take()
    }

    /// Run `waker` at every raise from now on.
    ///
    /// # Panics
    ///
    /// When another thread panicked while holding the wakers (a poisoned lock).
    pub fn on_raise(&self, waker: Waker) {
        self.wakers.held("no panic holds the wakers").push(waker);
    }
}

impl Drop for Signal {
    fn drop(&mut self) {
        if !self.raised.load(Ordering::Acquire) {
            self.clear.fetch_sub(1, Ordering::AcqRel);
        }
    }
}

/// One subscription's item wait as its poll sees it: the task to wake, and the answer when something other than the
/// count ended the wait (a close, a dropped writer, the store going).
pub(crate) struct WaitSlot {
    task: Mutex<Option<std::task::Waker>>,
    end: Mutex<Option<ItemsWait>>,
}

impl WaitSlot {
    /// The slot of a subscription to a store with `marks`: no task, no answer.
    pub(crate) fn new(marks: Marks) -> Self {
        Self {
            task: Mutex::new(marks.lock("wait.task"), None),
            end: Mutex::new(marks.lock("wait.end"), None),
        }
    }

    /// Wake `task` from now on, in place of the task before unless that one wakes the same task.
    pub(crate) fn set_task(&self, task: &std::task::Waker) {
        let mut slot = self.task.held("no panic holds a wait's task");
        if !slot.as_ref().is_some_and(|t| t.will_wake(task)) {
            *slot = Some(task.clone());
        }
    }

    /// Let go of the task.
    pub(crate) fn clear_task(&self) {
        let task = self.task.held("no panic holds a wait's task").take();
        drop(task);
    }

    /// The answer an end left, taken.
    pub(crate) fn take_end(&self) -> Option<ItemsWait> {
        self.end.held("no panic holds a wait's end").take()
    }

    /// Wake the task, if any, after leaving `end` for its poll.
    fn wake(&self, end: Option<ItemsWait>) {
        if let Some(e) = end {
            *self.end.held("no panic holds a wait's end") = Some(e);
        }
        let task = self.task.held("no panic holds a wait's task").take();
        if let Some(t) = task {
            t.wake();
        }
    }
}

/// One subscription waiting for a track's count by `count` to reach `at_least`.
pub(crate) struct ItemWait {
    /// The subscription: it waits for one count at a time
    pub key: usize,
    pub at_least: u64,
    pub count: Count,
    pub slot: Arc<WaitSlot>,
}

/// How a live track's waits ended: none is set after.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum WaitsEnded {
    /// The run is closed with these counts.
    Closed(ItemCounts),
    /// The run's writer was dropped without closing it, at these counts.
    WriterGone(ItemCounts),
    /// The store is gone.
    StoreGone,
}

impl WaitsEnded {
    /// What a wait for `at_least` by `count` comes to.
    pub(crate) fn answer(self, at_least: u64, count: Count) -> ItemsWait {
        match self {
            Self::Closed(c) | Self::WriterGone(c) if c.get(count) >= at_least => ItemsWait::Reached(c.get(count)),
            Self::Closed(c) => ItemsWait::Closed(c.get(count)),
            Self::WriterGone(_) => ItemsWait::WriterGone,
            Self::StoreGone => ItemsWait::StoreGone,
        }
    }
}

/// A live track's item waits. A change of the track looks at the lowest count waited for by each [Count], read
/// without a lock: a push below every one of them costs three atomic loads, however many wait. The list holds one
/// wait per subscription at most, dropped with it, so the live subscriptions bound it.
pub(crate) struct TrackWaits {
    /// The lowest count waited for by each [Count]; `u64::MAX` with none
    lowest: [AtomicU64; 3],
    list: Mutex<(Vec<ItemWait>, Option<WaitsEnded>)>,
}

impl core::fmt::Debug for TrackWaits {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("TrackWaits").field("waits", &self.lock().0.len()).finish()
    }
}

impl TrackWaits {
    /// The waits on a track of a store with `marks`: none yet.
    pub(crate) fn new(marks: Marks) -> Self {
        Self {
            lowest: [const { AtomicU64::new(u64::MAX) }; 3],
            list: Mutex::new(marks.lock("track.waits"), Default::default()),
        }
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, (Vec<ItemWait>, Option<WaitsEnded>)> {
        self.list.held("no panic holds a track's waits")
    }

    fn lowest(&self, count: Count) -> &AtomicU64 {
        let [sealed, stable, durable] = &self.lowest;
        match count {
            Count::Sealed => sealed,
            Count::Stable => stable,
            Count::Durable => durable,
        }
    }

    fn store_lowest(&self, list: &[ItemWait]) {
        for c in [Count::Sealed, Count::Stable, Count::Durable] {
            let low = list.iter().filter(|w| w.count == c).map(|w| w.at_least).min().unwrap_or(u64::MAX);
            self.lowest(c).store(low, Ordering::SeqCst);
        }
    }

    /// Wait `w`, in place of the wait of its subscription; how the waits ended when they did. The caller reads the
    /// count after this: a change after the read finds the wait.
    pub(crate) fn set(&self, w: ItemWait) -> Result<(), WaitsEnded> {
        let mut g = self.lock();
        let (list, ended) = &mut *g;
        if let Some(e) = ended {
            return Err(*e);
        }
        match list.iter_mut().find(|o| o.key == w.key) {
            Some(o) => *o = w,
            None => list.push(w),
        }
        self.store_lowest(list);
        drop(g);
        // pairs with the fence in Self::log_written: a durable count the live log publishes without the track's
        // lock is either read by the caller or finds this wait
        fence(Ordering::SeqCst);
        Ok(())
    }

    /// The waits listed, for the tests.
    #[cfg(test)]
    pub(crate) fn len(&self) -> usize {
        self.lock().0.len()
    }

    /// The lowest count waited for by `count`, for the tests; `u64::MAX` with none.
    #[cfg(test)]
    pub(crate) fn lowest_waited(&self, count: Count) -> u64 {
        self.lowest(count).load(Ordering::SeqCst)
    }

    /// Drop the wait of subscription `key`, if any.
    pub(crate) fn remove(&self, key: usize) {
        let mut g = self.lock();
        let len = g.0.len();
        g.0.retain(|w| w.key != key);
        if g.0.len() != len {
            self.store_lowest(&g.0);
        }
    }

    /// The track changed with each count at most `bound`'s: wake the waits `exact`, read once, reaches. Called after
    /// the track's lock is let go; the counts are published under it, so a wait set before the change is seen here
    /// and a wait set after reads the new count, with no fence.
    pub(crate) fn changed(&self, bound: ItemCounts, exact: impl FnOnce() -> ItemCounts) {
        let below = |c: Count, n: u64| n < self.lowest(c).load(Ordering::Relaxed);
        if below(Count::Sealed, bound.sealed) && below(Count::Stable, bound.stable) && below(Count::Durable, bound.durable) {
            return;
        }
        self.wake_reached(exact);
    }

    /// The run's live log was written: durable counts may have grown without the track's lock.
    pub(crate) fn log_written(&self, exact: impl FnOnce() -> ItemCounts) {
        fence(Ordering::SeqCst);
        if self.lowest(Count::Durable).load(Ordering::Relaxed) == u64::MAX {
            return;
        }
        self.wake_reached(exact);
    }

    fn wake_reached(&self, exact: impl FnOnce() -> ItemCounts) {
        let mut woken = Vec::new();
        let mut g = self.lock();
        let counts = exact();
        g.0.retain(|w| {
            let reached = counts.get(w.count) >= w.at_least;
            if reached {
                woken.push(Arc::clone(&w.slot));
            }
            !reached
        });
        self.store_lowest(&g.0);
        drop(g);
        for s in woken {
            s.wake(None);
        }
    }

    /// End every wait, now and to come, with `how`.
    pub(crate) fn end(&self, how: WaitsEnded) {
        let mut g = self.lock();
        let (list, ended) = &mut *g;
        if ended.is_none() {
            *ended = Some(how);
        }
        let how = ended.unwrap_or(how);
        let waits = std::mem::take(list);
        self.store_lowest(&[]);
        drop(g);
        for w in waits {
            w.slot.wake(Some(how.answer(w.at_least, w.count)));
        }
    }
}

/// One subscription waiting for a count of a run not made yet: a backfill run that may come.
pub(crate) struct FollowedWait {
    pub run: RunId,
    pub track: eventfull_core::TrackId,
    pub wait: ItemWait,
}

/// The waits on runs another process writes, looked at after each refresh of them: never on a push.
pub(crate) struct FollowedWaits(Mutex<Vec<FollowedWait>>);

impl FollowedWaits {
    /// Those of a store with `marks`: none yet.
    pub(crate) fn new(marks: Marks) -> Self {
        Self(Mutex::new(marks.lock("followed_waits"), Vec::new()))
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, Vec<FollowedWait>> {
        self.0.held("no panic holds the followed waits")
    }

    /// Wait `w`, in place of the wait of its subscription.
    pub(crate) fn set(&self, w: FollowedWait) {
        let mut l = self.lock();
        match l.iter_mut().find(|o| o.wait.key == w.wait.key) {
            Some(o) => *o = w,
            None => l.push(w),
        }
    }

    /// Drop the wait of subscription `key`, if any.
    pub(crate) fn remove(&self, key: usize) {
        self.lock().retain(|w| w.wait.key != key);
    }

    /// Wake and drop the waits `done` says are over, `end` left for their polls.
    pub(crate) fn wake_if(&self, mut done: impl FnMut(&FollowedWait) -> bool, end: impl Fn(&FollowedWait) -> Option<ItemsWait>) {
        let mut woken = Vec::new();
        self.lock().retain(|w| {
            let over = done(w);
            if over {
                woken.push((Arc::clone(&w.wait.slot), end(w)));
            }
            !over
        });
        for (s, e) in woken {
            s.wake(e);
        }
    }
}

/// What a store is told about the runs it registered, beyond their changes.
pub(crate) trait Registry: Send + Sync {
    /// Backfill run `id` of run `of`, a registered run, was made: journal its start.
    fn backfill_started(&self, id: RunId, of: RunId) -> Result<(), StoreError>;

    /// Run `id`, a backfill run, is shown inside the run it is the backfill of from now on: the waits on it go to
    /// its tracks.
    fn run_ready(&self, id: RunId);
}

/// The store a live run is written in: its hub and its registry.
#[derive(Clone)]
pub(crate) struct Attached {
    pub(crate) hub: Arc<Hub>,
    pub(crate) registry: Arc<dyn Registry>,
}

/// The store a live run tells of its changes: set once, by the store the run is written in.
#[derive(Default)]
pub(crate) struct Notify(OnceLock<Attached>);

impl core::fmt::Debug for Notify {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("Notify").field("attached", &self.0.get().is_some()).finish()
    }
}

impl Notify {
    pub(crate) fn raise(&self) {
        if let Some(a) = self.0.get() {
            a.hub.raise();
        }
    }

    /// Tell `to` from now on; false when another store was set before.
    pub(crate) fn set(&self, to: Attached) -> bool {
        self.0.set(to).is_ok()
    }

    pub(crate) fn attached(&self) -> Option<&Attached> {
        self.0.get()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn many_raises_wake_once_and_a_late_waiter_sees_them() {
        let hub = Arc::new(Hub::new(Marks::On));
        let s = hub.subscribe();
        assert!(s.take(), "a new subscriber starts raised");
        let woken = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let w = Arc::clone(&woken);
        s.on_raise(Arc::new(move || {
            w.fetch_add(1, Ordering::Relaxed);
        }));
        for _ in 0..1000 {
            hub.raise();
        }
        assert_eq!(woken.load(Ordering::Relaxed), 1);
        // raised before the wait: it returns at once, whatever the timeout
        assert!(s.wait(Duration::from_secs(3600)));
        assert!(!s.take());
    }

    #[test]
    fn a_raise_from_another_thread_ends_a_wait() {
        let hub = Arc::new(Hub::new(Marks::On));
        let s = hub.subscribe();
        s.take();
        let raised = Arc::new(AtomicUsize::new(0));
        let r = Arc::clone(&raised);
        s.on_raise(Arc::new(move || {
            r.fetch_add(1, Ordering::SeqCst);
        }));
        let waiter = {
            let s = Arc::clone(&s);
            // an hour: only the raise ends it
            std::thread::spawn(move || s.wait(Duration::from_secs(3600)))
        };
        hub.raise();
        // the raise has reached the flag before the test waits for the waiter: a lost raise fails here
        assert_eq!(raised.load(Ordering::SeqCst), 1, "the raise reached the flag");
        assert!(waiter.join().expect("the waiter"), "the raise ended the wait");
    }

    #[test]
    fn a_waker_may_subscribe_and_add_wakers() {
        let hub = Arc::new(Hub::new(Marks::On));
        let s = hub.subscribe();
        s.take();
        let (h, me) = (Arc::clone(&hub), Arc::downgrade(&s));
        let made = Arc::new(Mutex::new(Marks::On.lock("made"), Vec::new()));
        let m = Arc::clone(&made);
        s.on_raise(Arc::new(move || {
            m.held("not poisoned").push(h.subscribe());
            if let Some(me) = me.upgrade() {
                me.on_raise(Arc::new(|| {}));
            }
        }));
        hub.raise();
        assert_eq!(made.held("not poisoned").len(), 1);
        assert_eq!(s.wakers.held("not poisoned").len(), 2);
    }

    /// A waker that counts its wakes.
    struct Count(std::sync::atomic::AtomicUsize);

    impl std::task::Wake for Count {
        fn wake(self: Arc<Self>) {
            self.0.fetch_add(1, Ordering::SeqCst);
        }
    }

    #[test]
    fn a_stored_task_is_woken_once_at_the_next_raise_and_let_go() {
        let hub = Arc::new(Hub::new(Marks::On));
        let s = hub.subscribe();
        s.take();
        let count = Arc::new(Count(std::sync::atomic::AtomicUsize::new(0)));
        let task = std::task::Waker::from(Arc::clone(&count));
        s.set_task(&task);
        s.set_task(&task);
        hub.raise();
        hub.raise();
        assert_eq!(count.0.load(Ordering::SeqCst), 1, "one wake for one edge, the task stored once");
        s.take();
        hub.raise();
        assert_eq!(count.0.load(Ordering::SeqCst), 1, "woken tasks are let go: a poll stores its task again");
        assert!(s.is_raised());
    }

    #[test]
    fn a_task_stored_while_raised_sees_the_flag() {
        let hub = Arc::new(Hub::new(Marks::On));
        let s = hub.subscribe();
        let count = Arc::new(Count(std::sync::atomic::AtomicUsize::new(0)));
        s.set_task(&std::task::Waker::from(Arc::clone(&count)));
        assert!(s.is_raised(), "a poll that stored its task then checks the flag, and finds the raise");
    }

    #[test]
    fn a_dropped_subscriber_is_not_raised() {
        let hub = Arc::new(Hub::new(Marks::On));
        drop(hub.subscribe());
        hub.raise();
        let s = hub.subscribe();
        assert_eq!(hub.read().len(), 1, "the dropped one is pruned");
        assert!(s.take());
    }

    #[test]
    fn a_raise_with_every_flag_raised_visits_no_subscriber() {
        let hub = Arc::new(Hub::new(Marks::On));
        let probe = hub.subscribe();
        let _others: Vec<_> = (0..255).map(|_| hub.subscribe()).collect();
        for _ in 0..1000 {
            hub.raise();
        }
        assert_eq!(hub.visits.load(Ordering::Relaxed), 0, "every new subscriber starts raised");
        // one look clears one flag: the next raise visits the list once, raises it, and later ones visit none
        assert!(probe.take());
        hub.raise();
        hub.raise();
        assert_eq!(hub.visits.load(Ordering::Relaxed), 256);
        assert!(probe.take(), "the raise after the look reached it");
    }

    #[test]
    fn a_dropped_subscriber_whose_flag_was_clear_leaves_no_count() {
        let hub = Arc::new(Hub::new(Marks::On));
        let live = hub.subscribe();
        let s = hub.subscribe();
        s.take();
        assert_eq!(hub.clear.load(Ordering::SeqCst), 1);
        drop(s);
        assert_eq!(hub.clear.load(Ordering::SeqCst), 0, "the dropped flag is no longer counted");
        hub.raise();
        assert_eq!(hub.visits.load(Ordering::Relaxed), 0, "a raise with every live flag raised visits none");
        assert!(live.take());
        hub.raise();
        assert!(live.take(), "a raise after the live one's look reaches it");
    }

    thread_local! {
        /// What this thread runs inside `Signal::take`, after the flag's swap: a pause point for the tests.
        static IN_TAKE: std::cell::RefCell<Option<Box<dyn Fn()>>> = const { std::cell::RefCell::new(None) };
    }

    pub(super) fn in_take() {
        IN_TAKE.with(|f| {
            if let Some(f) = f.borrow().as_ref() {
                f();
            }
        });
    }

    /// Subscriber B is held inside its take, after its flag's swap. A raise then visits A and B, A takes and looks
    /// again; the next raise must still reach A's clear flag, whatever B's take has counted so far.
    #[test]
    fn a_take_held_after_its_swap_loses_no_other_subscribers_raise() {
        let hub = Arc::new(Hub::new(Marks::On));
        let a = hub.subscribe();
        let b = hub.subscribe();
        let (in_take, at_take) = std::sync::mpsc::channel::<()>();
        let (go, wait_go) = std::sync::mpsc::channel::<()>();
        let tb = {
            let b = Arc::clone(&b);
            std::thread::spawn(move || {
                IN_TAKE.with(|f| {
                    *f.borrow_mut() = Some(Box::new(move || {
                        in_take.send(()).expect("the test waits");
                        wait_go.recv().expect("the test lets go");
                    }));
                });
                assert!(b.take());
            })
        };
        at_take.recv().expect("B is inside its take");
        assert!(a.take(), "A's first look");
        hub.raise(); // push 1
        assert!(a.take(), "push 1 raised A, which looks");
        let woken = Arc::new(AtomicUsize::new(0));
        let w = Arc::clone(&woken);
        a.on_raise(Arc::new(move || {
            w.fetch_add(1, Ordering::SeqCst);
        }));
        let counted = hub.clear.load(Ordering::SeqCst);
        hub.raise(); // push 2
        let raised = a.take();
        go.send(()).expect("B waits");
        tb.join().expect("B");
        assert!(
            raised && woken.load(Ordering::SeqCst) == 1,
            "push 2 must raise A and run its waker; raised={raised}, clear count before push 2 = {counted}"
        );
    }

    /// Subscribers look while pushers raise, in rounds. After a round's last raise each subscriber takes its flag
    /// once more: one whose flag is clear then must have seen every push of the round, or it would sleep with an
    /// unseen change. Returns the pushes and the subscribers found so.
    fn looks_beside_raises(subscribers: usize, pushers: usize, rounds: u64, per_round: u64) -> (u64, u64) {
        use std::sync::atomic::AtomicU64;
        let hub = Arc::new(Hub::new(Marks::On));
        let pushed = Arc::new(AtomicU64::new(0));
        // 2r: round r pushes; 2r+1: round r is checked
        let state = Arc::new(AtomicU64::new(u64::MAX));
        let done = Arc::new(AtomicU64::new(0));
        let checked = Arc::new(AtomicU64::new(0));
        let lost = Arc::new(AtomicU64::new(0));
        let stop = Arc::new(AtomicBool::new(false));
        let mut threads = Vec::new();
        for _ in 0..pushers {
            let (hub, pushed, state, done) = (Arc::clone(&hub), Arc::clone(&pushed), Arc::clone(&state), Arc::clone(&done));
            threads.push(std::thread::spawn(move || {
                for r in 0..rounds {
                    while state.load(Ordering::SeqCst) != 2 * r {
                        std::thread::yield_now();
                    }
                    for _ in 0..per_round {
                        pushed.fetch_add(1, Ordering::SeqCst);
                        hub.raise();
                    }
                    done.fetch_add(1, Ordering::SeqCst);
                }
            }));
        }
        for _ in 0..subscribers {
            let s = hub.subscribe();
            let (pushed, state, checked, lost, stop) =
                (Arc::clone(&pushed), Arc::clone(&state), Arc::clone(&checked), Arc::clone(&lost), Arc::clone(&stop));
            threads.push(std::thread::spawn(move || {
                // a yield inside each take widens the window a raise may land in
                IN_TAKE.with(|f| *f.borrow_mut() = Some(Box::new(std::thread::yield_now)));
                let (mut seen, mut r) = (0u64, 0u64);
                while !stop.load(Ordering::SeqCst) {
                    if s.take() {
                        seen = pushed.load(Ordering::SeqCst);
                    }
                    if state.load(Ordering::SeqCst) == 2 * r + 1 {
                        if s.take() {
                            seen = pushed.load(Ordering::SeqCst);
                        }
                        if seen != (r + 1) * per_round * pushers as u64 {
                            lost.fetch_add(1, Ordering::SeqCst);
                            seen = pushed.load(Ordering::SeqCst);
                        }
                        checked.fetch_add(1, Ordering::SeqCst);
                        r += 1;
                    } else {
                        std::thread::yield_now();
                    }
                }
            }));
        }
        for r in 0..rounds {
            state.store(2 * r, Ordering::SeqCst);
            while done.load(Ordering::SeqCst) != (r + 1) * pushers as u64 {
                std::thread::yield_now();
            }
            state.store(2 * r + 1, Ordering::SeqCst);
            while checked.load(Ordering::SeqCst) != (r + 1) * subscribers as u64 {
                std::thread::yield_now();
            }
        }
        stop.store(true, Ordering::SeqCst);
        for t in threads {
            t.join().expect("a looking or raising thread");
        }
        (pushed.load(Ordering::SeqCst), lost.load(Ordering::SeqCst))
    }

    #[test]
    fn no_subscriber_sleeps_with_an_unseen_raise_while_others_look() {
        let (pushes, lost) = looks_beside_raises(8, 2, 2000, 4);
        assert_eq!(lost, 0, "subscribers left with a clear flag and unseen pushes, of {pushes} pushes");
    }
}
