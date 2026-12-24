//! What the link in memory promises to the tests that use it.

use std::sync::Arc;
use std::task::{Context, Poll, Waker};
use std::time::Duration;

use eventfull_feed::{Carrier as _, LinkOptions, MemoryEnd, MemoryLink};
use eventfull_feed_api::{BlockPartOwned, FrameOwned, Mark};
use eventfull_time::Tick;
use exact_units::Fixed;
use ww_tape::ItemNum;

use crate::made::{EVENTS, track};
use crate::sender::Woken;

/// A link that takes no time, cuts nothing and does not break.
const QUIET: LinkOptions = LinkOptions {
    frames_max: 8,
    delay_max: Duration::ZERO,
    cut_permille: 0,
    break_permille: 0,
};

fn mark(until: i64) -> FrameOwned {
    FrameOwned::Mark(Mark { track: track(EVENTS), until: Tick(until) })
}

/// A whole block of 100 bytes in one frame.
fn block() -> BlockPartOwned {
    BlockPartOwned {
        track: track(EVENTS),
        first_item: ItemNum::new(7),
        at: Fixed::new(0),
        len: Fixed::new(100),
        bytes: (0..100).collect(),
    }
}

/// What is there for `end` now.
fn received(end: &mut MemoryEnd) -> Vec<FrameOwned> {
    let mut out = vec![];
    while let Poll::Ready(frame) = end.poll_receive(&mut Context::from_waker(Waker::noop())) {
        out.push(frame.expect("the link holds"));
    }
    out
}

/// What was seen of a link: when, and what came or that it broke.
type Seen = Vec<(Duration, Option<FrameOwned>)>;

/// The same calls on a link of `seed`.
fn seen(seed: u64) -> Seen {
    let options = LinkOptions {
        delay_max: Duration::from_millis(5),
        cut_permille: 500,
        break_permille: 50,
        ..QUIET
    };
    let link = MemoryLink::new(seed, options);
    let mut seen = vec![];
    for _ in 0..20 {
        let (mut near, mut far) = link.connect();
        for until in 0..4 {
            if near.send(mark(until)).and_then(|()| near.send(FrameOwned::Block(block()))).is_err() {
                seen.push((link.now(), None));
                break;
            }
            while let Some(at) = link.next_arrival() {
                link.advance_to(at);
                seen.extend(received(&mut far).into_iter().map(|frame| (at, Some(frame))));
            }
        }
    }
    seen
}

#[test]
fn a_seed_gives_the_same_link_again() {
    let first = seen(1);
    assert_eq!(first, seen(1), "the same delays, cuts and breaks");
    assert_ne!(first, seen(2), "another seed, another link");
    let broke = first.iter().filter(|s| s.1.is_none()).count();
    let cut = first.iter().filter(|s| matches!(&s.1, Some(FrameOwned::Block(p)) if p.bytes.len() < 100)).count();
    assert!(broke > 0 && cut > 0, "it broke {broke} times and gave {cut} parts: too few to show anything");
}

#[test]
fn frames_of_a_block_arrive_as_two_parts_as_often_as_asked() {
    for (cut_permille, parts) in [(0, 1), (1000, 2)] {
        let (mut near, mut far) = MemoryLink::new(3, LinkOptions { cut_permille, ..QUIET }).connect();
        near.send(mark(1)).expect("the link holds");
        near.send(FrameOwned::Block(block())).expect("the link holds");
        let mut came = received(&mut far).into_iter();
        assert_eq!(came.next(), Some(mark(1)), "only blocks are cut");
        assert_eq!(came.len(), parts, "{cut_permille} of 1000");
        let mut together = vec![];
        for frame in came {
            let FrameOwned::Block(part) = frame else {
                panic!("a part: {frame:?}")
            };
            assert!(!part.bytes.is_empty(), "no part is empty");
            assert_eq!(usize::try_from(part.at.get()).expect("small"), together.len(), "each follows the one before");
            assert_eq!(
                (part.track, part.first_item, part.len),
                (block().track, block().first_item, block().len),
                "of the block"
            );
            together.extend(part.bytes);
        }
        assert_eq!(together, block().bytes, "all bytes in order");
        assert_eq!(near.taken(), 2, "the parts count as the frame that was sent");
    }
}

#[test]
fn frames_arrive_within_the_delay_and_in_order() {
    let delay_max = Duration::from_millis(5);
    let link = MemoryLink::new(4, LinkOptions { delay_max, frames_max: 100, ..QUIET });
    let (mut near, mut far) = link.connect();
    for until in 0..50 {
        near.send(mark(until)).expect("the link holds");
    }
    let mut came = received(&mut far);
    assert!(came.len() < 50, "some take time");
    while let Some(at) = link.next_arrival() {
        assert!(at > link.now(), "an arrival is still to come");
        assert!(at <= delay_max, "no frame takes longer: {at:?}");
        link.advance_to(at);
        let new = received(&mut far);
        assert!(!new.is_empty(), "something arrives at the time that was named");
        came.extend(new);
    }
    assert_eq!(came, (0..50).map(mark).collect::<Vec<_>>(), "none overtakes another");
    link.advance_to(Duration::ZERO);
    assert!(link.now() > Duration::ZERO, "the time never goes back");
}

#[test]
fn a_link_breaks_as_often_as_asked() {
    let breaks = |break_permille| {
        let link = MemoryLink::new(5, LinkOptions { break_permille, ..QUIET });
        (0..1000).filter(|_| link.connect().0.send(mark(0)).is_err()).count()
    };
    assert_eq!((breaks(0), breaks(1000)), (0, 1000), "never and always");
    let some = breaks(100);
    assert!((50..200).contains(&some), "about 100 of 1000: {some}");
}

/// The two tasks of an end: one polls for room, the other for frames.
struct Tasks {
    room: Arc<Woken>,
    frames: Arc<Woken>,
}

impl Tasks {
    /// Polls `end` for both; what is there now is taken.
    fn of(end: &mut MemoryEnd) -> Self {
        let (room, frames) = (Arc::<Woken>::default(), Arc::<Woken>::default());
        let (one, two) = (Waker::from(Arc::clone(&room)), Waker::from(Arc::clone(&frames)));
        assert!(end.poll_ready(&mut Context::from_waker(&one)).is_ready(), "there is room");
        assert!(end.poll_receive(&mut Context::from_waker(&two)).is_pending(), "nothing is there");
        Self { room, frames }
    }

    /// Whether the task for room and the one for frames were woken since the last call.
    fn woken(&self) -> (bool, bool) {
        (self.room.take(), self.frames.take())
    }
}

/// A wake that no real carrier gives would hide a task that polls too little.
#[test]
fn only_the_task_that_waits_for_it_is_woken() {
    let delay_max = Duration::from_millis(5);
    let link = MemoryLink::new(6, LinkOptions { delay_max, ..QUIET });
    let (mut near, mut far) = link.connect();
    let (sends, receives) = (Tasks::of(&mut near), Tasks::of(&mut far));
    near.send(mark(1)).expect("the link holds");
    assert_eq!((sends.woken(), receives.woken()), ((false, false), (false, false)), "it is on the way");
    let at = link.next_arrival().expect("the seed gives it a delay");
    link.advance_to(at.checked_sub(Duration::from_nanos(1)).expect("the seed gives it a delay"));
    assert_eq!((sends.woken(), receives.woken()), ((false, false), (false, false)), "not there yet");
    link.advance_to(at);
    assert_eq!((sends.woken(), receives.woken()), ((false, false), (false, true)), "it arrives");
    link.advance_to(at + delay_max);
    assert_eq!((sends.woken(), receives.woken()), ((false, false), (false, false)), "nothing else arrives");
    assert_eq!(received(&mut far), [mark(1)], "it is taken");
    assert_eq!(
        (sends.woken(), receives.woken()),
        ((true, false), (false, false)),
        "there is room, and the count grew"
    );
}

#[test]
fn a_frame_that_takes_no_time_wakes_at_once() {
    let (mut near, mut far) = MemoryLink::new(7, QUIET).connect();
    let (sends, receives) = (Tasks::of(&mut near), Tasks::of(&mut far));
    near.send(mark(1)).expect("the link holds");
    assert_eq!((sends.woken(), receives.woken()), ((false, false), (false, true)), "the receiver alone");
}

#[test]
fn a_break_wakes_every_task() {
    let link = MemoryLink::new(8, QUIET);
    let (mut near, mut far) = link.connect();
    let (one, two) = (Tasks::of(&mut near), Tasks::of(&mut far));
    link.break_now();
    assert_eq!((one.woken(), two.woken()), ((true, true), (true, true)), "each has to hear of it");
    let mut cx = Context::from_waker(Waker::noop());
    assert!(matches!(near.poll_ready(&mut cx), Poll::Ready(Err(_))), "no room any more");
    assert!(matches!(far.poll_receive(&mut cx), Poll::Ready(Err(_))), "and no frame");
}

/// A sender whose last frame was taken learns it from the count, also when the other side goes at once.
#[test]
fn the_count_of_taken_frames_outlives_the_connection() {
    let link = MemoryLink::new(9, QUIET);
    let (mut near, mut far) = link.connect();
    for until in 0..3 {
        near.send(mark(until)).expect("the link holds");
    }
    assert_eq!(near.taken(), 0, "nothing is taken yet");
    let mut cx = Context::from_waker(Waker::noop());
    for _ in 0..2 {
        assert!(far.poll_receive(&mut cx).is_ready(), "a frame is there");
    }
    link.break_now();
    assert_eq!((near.taken(), far.taken()), (2, 0), "the last count of each end");
    let (mut new_near, mut new_far) = link.connect();
    assert_eq!((near.taken(), new_near.taken()), (2, 0), "a new connection counts from nothing");
    new_near.send(mark(3)).expect("the link holds");
    assert_eq!(received(&mut new_far), [mark(3)], "what was on the way is lost");
    assert_eq!((near.taken(), new_near.taken()), (2, 1), "each its own");
}
