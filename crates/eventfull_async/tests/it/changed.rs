use std::sync::Arc;
use std::task::Poll;

use eventfull_async::SubscriptionExt;
use eventfull_store::store::{Change, Look};

use crate::{Live, Poller};

#[test]
fn changed_waits_for_a_push_and_is_woken_once() {
    let mut live = Live::new();
    let mut sub = live.store.subscribe();
    sub.take();
    let p = Poller::new();
    let mut f = sub.changed();
    assert!(p.poll(&mut f).is_pending(), "nothing changed since the look");
    live.push(1);
    live.push(2);
    assert_eq!(p.wakes(), 1, "two pushes, one wake: the flag coalesces");
    let Poll::Ready(Look::Changed(changes)) = p.poll(&mut f) else {
        panic!("ready after the push")
    };
    assert!(changes.iter().any(|c| matches!(c, Change::Track { .. })), "{changes:?}");
}

#[test]
fn a_dropped_changed_loses_no_change_and_lets_go_of_its_task() {
    let mut live = Live::new();
    let mut sub = live.store.subscribe();
    sub.take();
    let p = Poller::new();
    let held = Arc::strong_count(&p.count);
    {
        let mut f = sub.changed();
        assert!(p.poll(&mut f).is_pending());
        assert_eq!(Arc::strong_count(&p.count), held + 1, "the poll stored the task");
    }
    assert_eq!(Arc::strong_count(&p.count), held, "the dropped future let go of it");
    live.push(1);
    assert_eq!(p.wakes(), 0, "nothing wakes a dropped future");
    let mut again = sub.changed();
    assert!(
        matches!(p.poll(&mut again), Poll::Ready(Look::Changed(c)) if !c.is_empty()),
        "the change waits for the next future"
    );
}

#[test]
fn the_task_of_the_latest_poll_is_woken() {
    let mut live = Live::new();
    let mut sub = live.store.subscribe();
    sub.take();
    let (old, new) = (Poller::new(), Poller::new());
    let mut f = sub.changed();
    assert!(old.poll(&mut f).is_pending());
    assert!(new.poll(&mut f).is_pending());
    live.push(1);
    assert_eq!((old.wakes(), new.wakes()), (0, 1), "only the task of the last poll is woken");
}

#[test]
fn a_spurious_wake_polls_pending_again() {
    let live = Live::new();
    let mut sub = live.store.subscribe();
    sub.take();
    let p = Poller::new();
    let mut f = sub.changed();
    assert!(p.poll(&mut f).is_pending());
    p.waker.wake_by_ref();
    assert!(p.poll(&mut f).is_pending(), "a wake with no change is not Ready");
}

#[test]
fn a_new_subscriber_sees_everything_at_its_first_poll() {
    let mut live = Live::new();
    live.push(1);
    let mut sub = live.store.subscribe();
    let p = Poller::new();
    assert!(matches!(p.poll(&mut sub.changed()), Poll::Ready(Look::Changed(c)) if !c.is_empty()));
}

#[test]
fn every_waiting_subscription_is_woken_once_and_sees_the_change() {
    let mut live = Live::new();
    let mut subs: Vec<_> = (0..100).map(|_| live.store.subscribe()).collect();
    let pollers: Vec<_> = (0..100).map(|_| Poller::new()).collect();
    let mut futures: Vec<_> = subs
        .iter_mut()
        .map(|s| {
            s.take();
            s.changed()
        })
        .collect();
    for (f, p) in futures.iter_mut().zip(&pollers) {
        assert!(p.poll(f).is_pending());
    }
    live.push(1);
    live.push(2);
    assert!(pollers.iter().all(|p| p.wakes() == 1), "each of 100 waiters is woken exactly once");
    for (f, p) in futures.iter_mut().zip(&pollers) {
        assert!(matches!(p.poll(f), Poll::Ready(Look::Changed(_))));
    }
}

#[test]
fn the_stream_ends_when_the_store_is_gone() {
    use futures_core::Stream;
    let Live { _dir, store, writer, track } = Live::new();
    let sub = store.subscribe();
    let mut s = sub.changes();
    let p = Poller::new();
    let cx = &mut std::task::Context::from_waker(&p.waker);
    assert!(
        matches!(std::pin::Pin::new(&mut s).poll_next(cx), Poll::Ready(Some(_))),
        "the first look sees the run"
    );
    assert!(std::pin::Pin::new(&mut s).poll_next(cx).is_pending());
    drop((track, writer, store));
    assert!(p.wakes() >= 1, "the store's end wakes its waiters");
    assert!(matches!(std::pin::Pin::new(&mut s).poll_next(cx), Poll::Ready(None)));
}
