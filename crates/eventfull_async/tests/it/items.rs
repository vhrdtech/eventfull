use std::sync::Arc;
use std::task::Poll;

use eventfull_async::SubscriptionExt;
use eventfull_core::RunId;
use eventfull_store::Count;
use eventfull_store::store::{ItemsWait, Look};

use crate::{Live, Poller};

#[test]
fn items_are_woken_only_when_the_count_is_reached() {
    let mut live = Live::new();
    let (run, track) = (live.writer.dir().id(), live.track.id());
    let mut sub = live.store.subscribe();
    let p = Poller::new();
    let mut f = sub.items(run, track, 1000, Count::Stable);
    assert!(p.poll(&mut f).is_pending(), "no item yet");
    for t in 0..999 {
        live.push(t);
    }
    assert_eq!(p.wakes(), 0, "a push below the count wakes nobody");
    live.push(999);
    assert_eq!(p.wakes(), 1, "the push that reaches it wakes the task once");
    assert!(matches!(p.poll(&mut f), Poll::Ready(ItemsWait::Reached(1000))));
}

#[test]
fn items_already_there_are_ready_at_once() {
    let mut live = Live::new();
    live.push(1);
    let (run, track) = (live.writer.dir().id(), live.track.id());
    let mut sub = live.store.subscribe();
    let p = Poller::new();
    assert!(matches!(p.poll(&mut sub.items(run, track, 1, Count::Stable)), Poll::Ready(ItemsWait::Reached(1))));
    assert!(matches!(p.poll(&mut sub.items(run, track, 0, Count::Sealed)), Poll::Ready(ItemsWait::Reached(0))));
}

#[test]
fn items_of_an_unknown_run_or_track_say_which() {
    let live = Live::new();
    let track = live.track.id();
    let mut sub = live.store.subscribe();
    let p = Poller::new();
    let nowhere = RunId { record: [9; 16], nonce: 9 };
    let got = p.poll(&mut sub.items(nowhere, track, 1, Count::Stable));
    assert!(matches!(got, Poll::Ready(ItemsWait::ReadFiles)), "a run the store holds no count of: {got:?}");
    let run = live.writer.dir().id();
    let other = eventfull_core::TrackId(track.0 ^ 1);
    let got = p.poll(&mut sub.items(run, other, 1, Count::Stable));
    assert!(matches!(got, Poll::Ready(ItemsWait::NoSuchTrack)), "{got:?}");
}

#[test]
fn a_dropped_items_future_misses_nothing_and_lets_go_of_its_task() {
    let mut live = Live::new();
    let (run, track) = (live.writer.dir().id(), live.track.id());
    let mut sub = live.store.subscribe();
    let p = Poller::new();
    let held = Arc::strong_count(&p.count);
    {
        let mut f = sub.items(run, track, 1, Count::Stable);
        assert!(p.poll(&mut f).is_pending());
    }
    assert_eq!(Arc::strong_count(&p.count), held, "the dropped future let go of its task");
    live.push(1);
    assert_eq!(p.wakes(), 0, "nothing wakes a dropped future");
    assert!(matches!(p.poll(&mut sub.items(run, track, 1, Count::Stable)), Poll::Ready(ItemsWait::Reached(1))));
}

#[test]
fn an_items_future_leaves_the_changes_to_changed() {
    let mut live = Live::new();
    let (run, track) = (live.writer.dir().id(), live.track.id());
    let mut sub = live.store.subscribe();
    sub.take();
    live.push(1);
    let p = Poller::new();
    {
        let mut f = sub.items(run, track, 5, Count::Stable);
        assert!(p.poll(&mut f).is_pending(), "one of five");
    }
    assert!(
        matches!(p.poll(&mut sub.changed()), Poll::Ready(Look::Changed(c)) if !c.is_empty()),
        "the push is reported"
    );
}

#[test]
fn the_task_of_the_latest_items_poll_is_woken() {
    let mut live = Live::new();
    let (run, track) = (live.writer.dir().id(), live.track.id());
    let mut sub = live.store.subscribe();
    let (old, new) = (Poller::new(), Poller::new());
    let mut f = sub.items(run, track, 1, Count::Stable);
    assert!(old.poll(&mut f).is_pending());
    assert!(new.poll(&mut f).is_pending());
    live.push(1);
    assert_eq!((old.wakes(), new.wakes()), (0, 1), "only the task of the last poll is woken");
}

#[test]
fn a_run_closed_below_the_count_ends_the_wait_with_its_count() {
    let Live { _dir, store, mut writer, mut track } = Live::new();
    let (run, id) = (writer.dir().id(), track.id());
    let mut sub = store.subscribe();
    let p = Poller::new();
    let mut f = sub.items(run, id, 5, Count::Stable);
    assert!(p.poll(&mut f).is_pending());
    track.push(eventfull_time::Tick(1), eventfull_time::Tick(1), 0, &[1]).expect("pushed");
    assert_eq!(p.wakes(), 0, "one of five");
    drop(track);
    writer.finish().expect("closed");
    assert_eq!(p.wakes(), 1, "the close wakes the waiter");
    let got = p.poll(&mut f);
    assert!(matches!(got, Poll::Ready(ItemsWait::Closed(1))), "{got:?}");
}

#[test]
fn items_reached_before_the_close_read_as_reached_after_it() {
    let Live { _dir, store, mut writer, mut track } = Live::new();
    let (run, id) = (writer.dir().id(), track.id());
    let mut sub = store.subscribe();
    for t in 0..3 {
        track.push(eventfull_time::Tick(t), eventfull_time::Tick(t), 0, &[1]).expect("pushed");
    }
    drop(track);
    writer.finish().expect("closed");
    let p = Poller::new();
    let got = p.poll(&mut sub.items(run, id, 3, Count::Stable));
    assert!(matches!(got, Poll::Ready(ItemsWait::Reached(3))), "{got:?}");
    let got = p.poll(&mut sub.items(run, id, 4, Count::Durable));
    assert!(matches!(got, Poll::Ready(ItemsWait::Closed(3))), "{got:?}");
}

#[test]
fn an_items_future_ends_when_the_store_is_gone() {
    let Live { _dir, store, writer, track } = Live::new();
    let (run, id) = (writer.dir().id(), track.id());
    let mut sub = store.subscribe();
    let p = Poller::new();
    let mut f = sub.items(run, id, 5, Count::Stable);
    assert!(p.poll(&mut f).is_pending());
    drop((track, writer, store));
    assert_eq!(p.wakes(), 1, "the store's end wakes the waiter");
    assert!(matches!(p.poll(&mut f), Poll::Ready(ItemsWait::StoreGone)));
}

#[test]
fn two_waits_at_different_counts_are_each_woken_once_at_their_own() {
    let mut live = Live::new();
    let (run, track) = (live.writer.dir().id(), live.track.id());
    let (mut a, mut b) = (live.store.subscribe(), live.store.subscribe());
    let (pa, pb) = (Poller::new(), Poller::new());
    let mut fa = a.items(run, track, 3, Count::Stable);
    let mut fb = b.items(run, track, 5, Count::Stable);
    assert!(pa.poll(&mut fa).is_pending());
    assert!(pb.poll(&mut fb).is_pending());
    for t in 0..3 {
        live.push(t);
    }
    assert_eq!((pa.wakes(), pb.wakes()), (1, 0), "the third push wakes the wait for three");
    for t in 3..8 {
        live.push(t);
    }
    assert_eq!((pa.wakes(), pb.wakes()), (1, 1), "a woken wait leaves the list: later pushes wake it no more");
    assert!(matches!(pa.poll(&mut fa), Poll::Ready(ItemsWait::Reached(n)) if n >= 3));
    assert!(matches!(pb.poll(&mut fb), Poll::Ready(ItemsWait::Reached(n)) if n >= 5));
}

#[test]
fn a_wait_for_sealed_items_is_woken_by_the_seal() {
    let mut live = Live::new();
    let (run, track) = (live.writer.dir().id(), live.track.id());
    let mut sub = live.store.subscribe();
    let p = Poller::new();
    let mut f = sub.items(run, track, 3, Count::Sealed);
    assert!(p.poll(&mut f).is_pending());
    for t in 0..3 {
        live.push(t);
    }
    assert_eq!(p.wakes(), 0, "three stable items, none sealed");
    live.track.seal().expect("sealed");
    assert_eq!(p.wakes(), 1, "the seal wakes it");
    assert!(matches!(p.poll(&mut f), Poll::Ready(ItemsWait::Reached(3))));
}

#[test]
fn a_writer_dropped_without_a_close_ends_the_wait() {
    let Live { _dir, store, writer, track } = Live::new();
    let (run, id) = (writer.dir().id(), track.id());
    let mut sub = store.subscribe();
    let p = Poller::new();
    let mut f = sub.items(run, id, 5, Count::Stable);
    assert!(p.poll(&mut f).is_pending());
    drop((track, writer));
    assert_eq!(p.wakes(), 1, "the drop wakes the waiter");
    assert!(matches!(p.poll(&mut f), Poll::Ready(ItemsWait::WriterGone)));
    drop(f);
    assert!(
        matches!(p.poll(&mut sub.items(run, id, 5, Count::Stable)), Poll::Ready(ItemsWait::WriterGone)),
        "and every wait after"
    );
}
