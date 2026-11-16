//! Change notification without an async runtime: a [Hub] raises a flag per subscriber, coalesced.
//!
//! A writer raises the hub on every change of a live result; each subscriber's [Signal] is one flag, so a burst of
//! changes costs one atomic swap per subscriber each and wakes a subscriber once. Only the edge from clear to raised
//! takes the subscriber's lock and runs its wakers. What changed is not queued: a subscriber compares versions when it
//! looks ([Subscription](crate::store::Subscription)), so nothing grows while it doesn't.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex, OnceLock, RwLock, Weak};
use std::time::Duration;

use eventfull_core::ResultId;

use crate::error::StoreError;

/// A function a subscriber runs when its flag is raised, on the raising thread: it must be short and must not block
/// (an egui repaint request). It runs with no lock of the hub held, so it may subscribe or add wakers.
pub type Waker = Arc<dyn Fn() + Send + Sync>;

/// Subscribers of a store.
#[derive(Default)]
pub struct Hub {
    subscribers: RwLock<Vec<Weak<Signal>>>,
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

    /// Raise every subscriber's flag, after letting go of the list.
    pub fn raise(&self) {
        let subs: Vec<Arc<Signal>> = self.read().iter().filter_map(Weak::upgrade).collect();
        for s in subs {
            s.raise();
        }
    }

    /// A new subscriber, its flag raised so its first look sees everything.
    pub fn subscribe(&self) -> Arc<Signal> {
        let s = Arc::new(Signal::default());
        s.raised.store(true, Ordering::Release);
        let mut subs = self.subscribers.write().expect("no panic holds the subscriber list");
        subs.retain(|w| w.strong_count() > 0);
        subs.push(Arc::downgrade(&s));
        s
    }
}

/// One subscriber's flag.
#[derive(Default)]
pub struct Signal {
    raised: AtomicBool,
    lock: Mutex<()>,
    cv: Condvar,
    wakers: Mutex<Vec<Waker>>,
}

impl Signal {
    fn raise(&self) {
        if self.raised.swap(true, Ordering::AcqRel) {
            return;
        }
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
        self.raised.swap(false, Ordering::AcqRel)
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

/// What a store is told about the results it registered, beyond their changes.
pub(crate) trait Registry: Send + Sync {
    /// A backfill result of a registered result was made: journal its start.
    fn backfill_started(&self, id: ResultId) -> Result<(), StoreError>;
}

/// The store a live result is written in: its hub and its registry.
#[derive(Clone)]
pub(crate) struct Attached {
    pub(crate) hub: Arc<Hub>,
    pub(crate) registry: Arc<dyn Registry>,
}

/// The store a live result tells of its changes: set once, by the store the result is written in.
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
        let h = Arc::clone(&hub);
        let t = std::thread::spawn(move || h.raise());
        // an hour: only the raise ends it
        assert!(s.wait(Duration::from_secs(3600)));
        t.join().expect("the raiser");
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
}
