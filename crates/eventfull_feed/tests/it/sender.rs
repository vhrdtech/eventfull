//! When a sender asks to be polled again.

use std::convert::Infallible;
use std::task::{Context, Poll, Waker};
use std::time::Duration;

use eventfull_feed::{Begin, Carrier as _, LinkOptions, MemoryLink, Sender, Source, Supply};
use eventfull_feed_api::{Limits, Mark};
use eventfull_time::Tick;
use ww_tape::{ItemNum, TrackNum};

use crate::made::{EVENTS, track};

/// Always has a mark that is due at once.
struct Due;

impl Source for Due {
    type Error = Infallible;

    fn begin(&mut self, _: &Begin) -> Result<(), Infallible> {
        Ok(())
    }

    fn poll_next(&mut self, _: &mut Context<'_>, _: Duration) -> Poll<Result<Option<Supply>, Infallible>> {
        Poll::Ready(Ok(Some(Supply::Mark(Mark { track: track(EVENTS), until: Tick(0) }))))
    }

    fn wake_at(&self) -> Option<Duration> {
        Some(Duration::ZERO)
    }

    fn taken(&mut self, _: TrackNum, _: ItemNum) {}
}

/// A sender that named a time already past, with nothing it can do then, would make its task spin.
#[test]
fn no_time_is_named_while_the_carrier_is_full() {
    let options = LinkOptions {
        frames_max: 2,
        delay_max: Duration::ZERO,
        cut_permille: 0,
        break_permille: 0,
    };
    let link = MemoryLink::new(1, options);
    let (mut near, mut far) = link.connect();
    let mut cx = Context::from_waker(Waker::noop());
    let mut sender = Sender::new(Due);
    sender
        .begin(&Begin {
            go_on: vec![],
            limits: Limits::DEFAULT,
            delay_max: Duration::ZERO,
        })
        .expect("begins");
    assert_eq!(sender.wake_at(), Some(Duration::ZERO), "the source has something due");
    assert!(sender.poll_send(&mut cx, link.now(), &mut near).is_pending(), "two frames fill the link");
    assert_eq!(sender.wake_at(), None, "room wakes the task, no time does");
    assert!(far.poll_receive(&mut cx).is_ready(), "a frame is taken");
    assert!(near.poll_ready(&mut cx).is_ready(), "there is room");
    assert!(sender.poll_send(&mut cx, link.now(), &mut near).is_pending(), "one more fills it again");
    assert_eq!(near.taken(), 1, "the frame that made room");
}
