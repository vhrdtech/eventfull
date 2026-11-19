//! Change notification without an async runtime: a [Hub] raises a flag per subscriber, coalesced.
//!
//! A writer raises the hub on every change of a live run; each subscriber's [Signal] is one flag, so a burst of
//! changes costs one atomic swap per subscriber each and wakes a subscriber once. Only the edge from clear to raised
//! takes the subscriber's lock and runs its wakers. The hub counts the flags that are clear, so a raise while every
//! subscriber's flag is raised already costs one atomic load, however many subscribe. What changed is not queued: a
//! subscriber compares versions when it looks ([Subscription](crate::store::Subscription)), so nothing grows while it
//! doesn't.

use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering, fence};
use std::sync::{Arc, Condvar, Mutex, OnceLock, RwLock, Weak};
use std::time::Duration;

use eventfull_core::RunId;

use crate::error::StoreError;

/// A function a subscriber runs when its flag is raised, on the raising thread: it must be short and must not block
/// (an egui repaint request). It runs with no lock of the hub held, so it may subscribe or add wakers.
pub type Waker = Arc<dyn Fn() + Send + Sync>;

/// Subscribers of a store.
#[derive(Default)]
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
    fn read(&self) -> std::sync::RwLockReadGuard<'_, Vec<Weak<Signal>>> {
        self.subscribers.read().expect("no panic holds the subscriber list")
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
    pub fn subscribe(&self) -> Arc<Signal> {
        let s = Arc::new(Signal {
            raised: AtomicBool::new(true),
            clear: Arc::clone(&self.clear),
            lock: Mutex::default(),
            cv: Condvar::default(),
            wakers: Mutex::default(),
        });
        let mut subs = self.subscribers.write().expect("no panic holds the subscriber list");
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
}

impl Signal {
    fn raise(&self) {
        if self.raised.swap(true, Ordering::AcqRel) {
            return;
        }
        self.clear.fetch_sub(1, Ordering::AcqRel);
        // a waiter checks the flag holding the lock: taking it here means it is either before its check or waiting
        drop(self.lock.lock().expect("no panic holds a signal's lock"));
        self.cv.notify_all();
        let wakers = self.wakers.lock().expect("no panic holds the wakers").clone();
        for w in wakers {
            w();
        }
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
    pub fn wait(&self, timeout: Duration) -> bool {
        let guard = self.lock.lock().expect("no panic holds a signal's lock");
        let (guard, _) = self
            .cv
            .wait_timeout_while(guard, timeout, |()| !self.raised.load(Ordering::Acquire))
            .expect("no panic holds a signal's lock");
        drop(guard);
        self.take()
    }

    /// Run `waker` at every raise from now on.
    pub fn on_raise(&self, waker: Waker) {
        self.wakers.lock().expect("no panic holds the wakers").push(waker);
    }
}

impl Drop for Signal {
    fn drop(&mut self) {
        if !self.raised.load(Ordering::Acquire) {
            self.clear.fetch_sub(1, Ordering::AcqRel);
        }
    }
}

/// What a store is told about the runs it registered, beyond their changes.
pub(crate) trait Registry: Send + Sync {
    /// Backfill run `id` of run `of`, a registered run, was made: journal its start.
    fn backfill_started(&self, id: RunId, of: RunId) -> Result<(), StoreError>;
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
        let hub = Arc::new(Hub::default());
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
        let hub = Arc::new(Hub::default());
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
        let hub = Arc::new(Hub::default());
        let s = hub.subscribe();
        s.take();
        let (h, me) = (Arc::clone(&hub), Arc::downgrade(&s));
        let made = Arc::new(Mutex::new(Vec::new()));
        let m = Arc::clone(&made);
        s.on_raise(Arc::new(move || {
            m.lock().expect("not poisoned").push(h.subscribe());
            if let Some(me) = me.upgrade() {
                me.on_raise(Arc::new(|| {}));
            }
        }));
        hub.raise();
        assert_eq!(made.lock().expect("not poisoned").len(), 1);
        assert_eq!(s.wakers.lock().expect("not poisoned").len(), 2);
    }

    #[test]
    fn a_dropped_subscriber_is_not_raised() {
        let hub = Arc::new(Hub::default());
        drop(hub.subscribe());
        hub.raise();
        let s = hub.subscribe();
        assert_eq!(hub.read().len(), 1, "the dropped one is pruned");
        assert!(s.take());
    }

    #[test]
    fn a_raise_with_every_flag_raised_visits_no_subscriber() {
        let hub = Arc::new(Hub::default());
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
        let hub = Arc::new(Hub::default());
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
        let hub = Arc::new(Hub::default());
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
        let hub = Arc::new(Hub::default());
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
