//! The same futures on tokio's multi-threaded runtime, woken from the test's thread while a worker holds the task.
//! Each test pushes only once the task's first poll returned Pending, and checks the wake before it waits for the
//! task: a lost wake fails an assert, it never leaves the test waiting.

use std::future::Future;
use std::pin::Pin;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::mpsc::SyncSender;
use std::sync::{Arc, Mutex};
use std::task::{Context, Poll, Wake, Waker};

use eventfull_async::SubscriptionExt;
use eventfull_store::Count;
use eventfull_store::store::{ItemsWait, Look};

use crate::Live;

fn runtime() -> tokio::runtime::Runtime {
    tokio::runtime::Builder::new_multi_thread().worker_threads(2).build().expect("runtime")
}

/// The runtime's waker, its wakes counted.
#[derive(Default)]
struct Tee {
    to: Mutex<Option<Waker>>,
    wakes: AtomicUsize,
}

impl Wake for Tee {
    fn wake(self: Arc<Self>) {
        self.wake_by_ref();
    }

    fn wake_by_ref(self: &Arc<Self>) {
        self.wakes.fetch_add(1, Ordering::SeqCst);
        if let Some(w) = self.to.lock().expect("not poisoned").as_ref() {
            w.wake_by_ref();
        }
    }
}

/// A future polled through a [Tee], telling `pending` at its first Pending.
struct Watched<F> {
    f: Pin<Box<F>>,
    tee: Arc<Tee>,
    pending: Option<SyncSender<()>>,
}

impl<F: Future> Future for Watched<F> {
    type Output = F::Output;

    fn poll(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<F::Output> {
        *self.tee.to.lock().expect("not poisoned") = Some(cx.waker().clone());
        let waker = Waker::from(Arc::clone(&self.tee));
        let got = self.f.as_mut().poll(&mut Context::from_waker(&waker));
        if got.is_pending()
            && let Some(p) = self.pending.take()
        {
            p.send(()).expect("the test waits");
        }
        got
    }
}

#[test]
fn changed_on_tokio_is_woken_by_a_push_on_another_thread() {
    let mut live = Live::new();
    let mut sub = live.store.subscribe();
    sub.take();
    let rt = runtime();
    let tee = Arc::new(Tee::default());
    let (pending, at_pending) = std::sync::mpsc::sync_channel(1);
    let t = Arc::clone(&tee);
    let task = rt.spawn(async move { Watched { f: Box::pin(sub.changed()), tee: t, pending: Some(pending) }.await });
    at_pending.recv().expect("the task waits");
    live.push(1);
    assert_eq!(tee.wakes.load(Ordering::SeqCst), 1, "the push woke the waiting task");
    assert!(matches!(rt.block_on(task).expect("the task"), Look::Changed(c) if !c.is_empty()));
}

#[test]
fn items_on_tokio_are_woken_by_the_push_that_reaches_the_count() {
    let mut live = Live::new();
    let (run, track) = (live.writer.dir().id(), live.track.id());
    let mut sub = live.store.subscribe();
    let rt = runtime();
    let tee = Arc::new(Tee::default());
    let (pending, at_pending) = std::sync::mpsc::sync_channel(1);
    let t = Arc::clone(&tee);
    let task = rt.spawn(async move {
        let f = sub.items(run, track, 100, Count::Stable);
        Watched { f: Box::pin(f), tee: t, pending: Some(pending) }.await
    });
    at_pending.recv().expect("the task waits");
    for t in 0..99 {
        live.push(t);
    }
    assert_eq!(tee.wakes.load(Ordering::SeqCst), 0, "pushes below the count wake nobody");
    live.push(99);
    assert_eq!(tee.wakes.load(Ordering::SeqCst), 1, "the hundredth push woke the task");
    assert!(matches!(rt.block_on(task).expect("the task"), ItemsWait::Reached(100)));
}
