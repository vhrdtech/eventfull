//! What a sender does with one thing after the other, and when it asks to be polled again.

use std::collections::VecDeque;
use std::convert::Infallible;
use std::error::Error as _;
use std::fmt;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::task::{Context, Poll, Wake, Waker};
use std::time::Duration;

use eventfull_feed::{Begin, Broken, Carrier, LinkOptions, MemoryLink, SendError, Sender, Source, Supply, SupplyBlock};
use eventfull_feed_api::{Bad, DEFINITIONS_MAX, EndOwned, FrameOwned, Gap, GapCause, HowOwned, Late, Limits, Mark, Next, Part, REASON_MAX};
use eventfull_time::Tick;
use exact_units::Fixed;
use ww_tape::{ClockMapOwned, ClockNum, DescribeOwned, ItemNum, MapSegment, Ratio64};

use crate::made::{EVENTS, IQ, made, record, track};

/// A task that remembers that it was woken.
#[derive(Default)]
pub struct Woken(AtomicBool);

impl Woken {
    /// Whether it was woken since the last call.
    pub fn take(&self) -> bool {
        self.0.swap(false, Ordering::Relaxed)
    }

    pub fn is_set(&self) -> bool {
        self.0.load(Ordering::Relaxed)
    }
}

impl Wake for Woken {
    fn wake(self: Arc<Self>) {
        self.0.store(true, Ordering::Relaxed);
    }
}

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

    fn taken(&mut self, _: Next) {}
}

/// A sender that named a time already past, with nothing it can do then, would make its task spin.
#[test]
fn no_time_is_named_while_the_carrier_is_full() {
    let link = quiet_link(2);
    let (mut near, mut far) = link.connect();
    let mut cx = Context::from_waker(Waker::noop());
    let mut sender = Sender::new(Due);
    sender.begin(&begin(Limits::DEFAULT)).expect("begins");
    assert_eq!(sender.wake_at(), Some(Duration::ZERO), "the source has something due");
    assert!(sender.poll_send(&mut cx, link.now(), &mut near).is_pending(), "two frames fill the link");
    assert_eq!(sender.wake_at(), None, "room wakes the task, no time does");
    assert!(far.poll_receive(&mut cx).is_ready(), "a frame is taken");
    assert!(near.poll_ready(&mut cx).is_ready(), "there is room");
    assert!(sender.poll_send(&mut cx, link.now(), &mut near).is_pending(), "one more fills it again");
    assert_eq!(near.taken(), 1, "the frame that made room");
}

/// A link that takes `frames_max` frames, loses nothing and takes no time.
fn quiet_link(frames_max: usize) -> MemoryLink {
    let options = LinkOptions {
        frames_max,
        delay_max: Duration::ZERO,
        cut_permille: 0,
        break_permille: 0,
    };
    MemoryLink::new(1, options)
}

fn begin(limits: Limits) -> Begin {
    Begin { go_on: vec![], limits, delay_max: Duration::ZERO, wanted: vec![] }
}

/// Why a [Listed] fails.
#[derive(Debug, PartialEq, Eq)]
struct Gone;

impl fmt::Display for Gone {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("the source is gone")
    }
}

impl std::error::Error for Gone {}

/// What a [Listed] does after its list.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Then {
    End,
    Wait,
    Fail,
}

/// Supplies a list, from its start at each begin, and notes what it is told.
struct Listed {
    list: Vec<Supply>,
    then: Then,
    /// How many of the next begins fail
    begins_fail: u32,
    ready: VecDeque<Supply>,
    /// How often it was asked for the next thing
    asked: u32,
    /// The positions of each begin
    begun: Vec<Vec<Next>>,
    taken: Vec<(u32, u64)>,
}

impl Listed {
    fn new(list: Vec<Supply>, then: Then) -> Self {
        Self {
            list,
            then,
            begins_fail: 0,
            ready: VecDeque::new(),
            asked: 0,
            begun: vec![],
            taken: vec![],
        }
    }
}

impl Source for Listed {
    type Error = Gone;

    fn begin(&mut self, begin: &Begin) -> Result<(), Gone> {
        self.begun.push(begin.go_on.clone());
        self.ready = self.list.clone().into();
        if self.begins_fail > 0 {
            self.begins_fail -= 1;
            return Err(Gone);
        }
        Ok(())
    }

    fn poll_next(&mut self, _: &mut Context<'_>, _: Duration) -> Poll<Result<Option<Supply>, Gone>> {
        self.asked += 1;
        match self.ready.pop_front() {
            Some(supply) => Poll::Ready(Ok(Some(supply))),
            None => match self.then {
                Then::End => Poll::Ready(Ok(None)),
                Then::Wait => Poll::Pending,
                Then::Fail => Poll::Ready(Err(Gone)),
            },
        }
    }

    /// Always a time: whether it is named is the sender's to say.
    fn wake_at(&self) -> Option<Duration> {
        Some(Duration::from_secs(1))
    }

    fn taken(&mut self, next: Next) {
        self.taken.push((next.track.get(), next.item.get()));
    }
}

/// Items `first..next` of the events as `len` bytes, which nobody here reads.
fn block(first: u64, next: u64, len: usize) -> Supply {
    Supply::Block(SupplyBlock {
        track: track(EVENTS),
        first_item: ItemNum::new(first),
        next_item: ItemNum::new(next),
        bytes: (0..=u8::MAX).cycle().take(len).collect(),
        known_to: None,
    })
}

/// A definition of `len` bytes that is none.
fn nonsense(len: usize) -> Supply {
    Supply::Define(Arc::from(vec![0xff; len]))
}

fn not_recorded(items: u64) -> Supply {
    Supply::Gap(Gap {
        track: track(EVENTS),
        first_item: ItemNum::new(5),
        items,
        cause: GapCause::NotRecorded,
    })
}

fn gap(first: u64, items: u64) -> Supply {
    Supply::Gap(Gap {
        track: track(EVENTS),
        first_item: ItemNum::new(first),
        items,
        cause: GapCause::Removed,
    })
}

fn failed(why: String) -> Supply {
    Supply::End(EndOwned {
        track: track(EVENTS),
        items: ItemNum::ZERO,
        how: HowOwned::Failed(why),
    })
}

fn with_frame(frame: u32) -> Limits {
    Limits { frame: Fixed::new(frame), ..Limits::DEFAULT }
}

/// A sender of `list` that has begun.
fn sender(list: Vec<Supply>, then: Then, limits: Limits) -> Sender<Listed> {
    let mut sender = Sender::new(Listed::new(list, then));
    sender.begin(&begin(limits)).expect("begins");
    sender
}

fn next(sender: &mut Sender<Listed>) -> Poll<Result<Option<FrameOwned>, SendError<Gone>>> {
    sender.poll_frame(&mut Context::from_waker(Waker::noop()), Duration::ZERO)
}

/// The next frame, which there is.
fn frame(sender: &mut Sender<Listed>) -> FrameOwned {
    match next(sender) {
        Poll::Ready(Ok(Some(frame))) => frame,
        other => panic!("a frame is there: {other:?}"),
    }
}

/// Where a part lies in its whole, and its bytes.
fn part_of(frame: FrameOwned) -> (u32, u32, Vec<u8>) {
    match frame {
        FrameOwned::Define(p) => (p.at.get(), p.len.get(), p.bytes),
        FrameOwned::Block(p) => (p.at.get(), p.len.get(), p.bytes),
        other => panic!("a part: {other:?}"),
    }
}

/// The parts of `supply` in frames of ten bytes.
fn parts(supply: Supply) -> Vec<(u32, u32, Vec<u8>)> {
    let mut s = sender(vec![supply], Then::Wait, with_frame(10));
    let mut out = vec![];
    while let Poll::Ready(sent) = next(&mut s) {
        out.push(part_of(sent.expect("it goes").expect("the source waits, it does not end")));
    }
    out
}

#[test]
fn parts_fill_their_frames_and_follow_on() {
    for (len, sizes) in [(1, vec![1]), (10, vec![10]), (20, vec![10, 10]), (25, vec![10, 10, 5])] {
        for supply in [block(0, 5, len), nonsense(len)] {
            let whole = match &supply {
                Supply::Block(b) => b.bytes.to_vec(),
                Supply::Define(b) => b.to_vec(),
                _ => unreachable!("one of the two above"),
            };
            let parts = parts(supply);
            assert_eq!(parts.iter().map(|p| p.2.len()).collect::<Vec<_>>(), sizes, "{len} bytes");
            let mut together = vec![];
            for (at, of, bytes) in parts {
                assert_eq!(usize::try_from(at).expect("small"), together.len(), "each part follows the one before");
                assert_eq!(usize::try_from(of).expect("small"), len, "each part says the whole length");
                together.extend(bytes);
            }
            assert_eq!(together, whole, "all bytes in order");
        }
    }
}

#[test]
fn everything_goes_in_the_order_of_the_source() {
    let mark = Mark { track: track(EVENTS), until: Tick(7) };
    let late = Late { track: track(EVENTS), items: 3 };
    let list = vec![
        nonsense(3),
        block(0, 5, 3),
        gap(5, 2),
        Supply::Mark(mark),
        Supply::Late(late),
        failed("why".into()),
    ];
    let mut s = sender(list, Then::End, Limits::DEFAULT);
    assert!(matches!(frame(&mut s), FrameOwned::Define(_)), "the definition");
    let FrameOwned::Block(b) = frame(&mut s) else { panic!("the block") };
    assert_eq!((b.track, b.first_item), (track(EVENTS), ItemNum::ZERO), "with its place");
    assert!(matches!(frame(&mut s), FrameOwned::Gap(g) if g.items == 2), "the gap");
    assert_eq!(frame(&mut s), FrameOwned::Mark(mark), "the mark");
    assert_eq!(frame(&mut s), FrameOwned::Late(late), "the late count");
    assert!(matches!(frame(&mut s), FrameOwned::End(e) if e.how == HowOwned::Failed("why".into())), "the end");
    assert_eq!(frame(&mut s), FrameOwned::Finish, "the end of the feed");
    assert!(matches!(next(&mut s), Poll::Ready(Ok(None))), "nothing after it");
}

#[test]
fn the_source_is_asked_once_the_block_before_is_in_frames() {
    let mut s = sender(vec![block(0, 5, 30), block(5, 9, 10)], Then::Wait, with_frame(10));
    for _ in 0..3 {
        frame(&mut s);
        assert_eq!(s.source().asked, 1, "one block is held");
    }
    frame(&mut s);
    assert_eq!(s.source().asked, 2, "the next one");
}

/// What the other side does not take is refused here, by name, and not sent for it to refuse.
#[test]
fn what_the_other_side_does_not_take_is_refused() {
    let d = Limits::DEFAULT;
    let too_large = |part, len, at_most| Bad::TooLarge { part, len, at_most };
    let reason = u64::try_from(REASON_MAX).expect("small");
    let cases = [
        (
            "a block",
            Limits { block: Fixed::new(20), ..d },
            vec![block(0, 5, 21)],
            too_large(Part::Block, 21, 20),
        ),
        ("an empty block", d, vec![block(0, 5, 0)], Bad::Empty(Part::Block)),
        (
            "a definition",
            Limits { definition: Fixed::new(20), ..d },
            vec![nonsense(21)],
            too_large(Part::Definition, 21, 20),
        ),
        (
            "definitions together",
            Limits { definitions: Fixed::new(20), ..d },
            vec![nonsense(12), nonsense(12)],
            too_large(Part::Definition, 24, 20),
        ),
        (
            "a block of several parts",
            Limits { unfinished: Fixed::new(20), ..with_frame(10) },
            vec![block(0, 5, 21)],
            too_large(Part::Block, 21, 20),
        ),
        ("any frame", with_frame(0), vec![block(0, 5, 1)], too_large(Part::Frame, 1, 0)),
        ("a gap of a bank that counts items", d, vec![not_recorded(3)], too_large(Part::Gap, 3, 0)),
        ("a gap past the last item", d, vec![gap(u64::MAX, 1)], Bad::ItemsOverflow(track(EVENTS))),
        ("a reason", d, vec![failed("x".repeat(REASON_MAX + 1))], too_large(Part::Reason, reason + 1, reason)),
    ];
    for (what, limits, list, why) in cases {
        let mut s = sender(list, Then::End, limits);
        let refused = loop {
            match next(&mut s) {
                Poll::Ready(Ok(Some(FrameOwned::Define(_)))) => {}
                Poll::Ready(Err(SendError::Supply(bad))) => break bad,
                other => panic!("{what}: went out as {other:?}"),
            }
        };
        assert_eq!(refused, why, "{what}");
    }
}

#[test]
fn what_just_fits_goes() {
    let two = made().definitions;
    let definitions = || two.iter().map(|d| Supply::Define(Arc::from(record(d))));
    let bytes: usize = two.iter().map(|d| record(d).len()).sum();
    let limits = Limits {
        block: Fixed::new(20),
        // one block in one frame is never unfinished
        unfinished: Fixed::new(1),
        definitions: Fixed::new(u32::try_from(2 * bytes).expect("small")),
        ..Limits::DEFAULT
    };
    // the same definitions twice are bytes twice
    let list: Vec<Supply> = definitions().chain(definitions()).chain([block(0, 5, 20)]).collect();
    let mut s = sender(list, Then::End, limits);
    for _ in 0..2 * two.len() {
        assert!(matches!(frame(&mut s), FrameOwned::Define(_)), "each definition");
    }
    assert!(matches!(frame(&mut s), FrameOwned::Block(_)), "the block");
    s.begin(&begin(limits)).expect("begins again");
    assert!(matches!(frame(&mut s), FrameOwned::Define(_)), "an attach counts from nothing");
}

/// A live feed sends the maps of its clocks again as they grow, for as long as it lasts.
#[test]
fn of_a_map_sent_again_only_the_last_counts() {
    let Supply::Define(bytes) = map_at(1000) else {
        panic!("a definition");
    };
    let limits = Limits {
        definitions: Fixed::new(u32::try_from(bytes.len()).expect("small")),
        ..Limits::DEFAULT
    };
    let mut s = sender((1000..1100).map(map_at).collect(), Then::End, limits);
    for _ in 1000..1100 {
        assert!(matches!(frame(&mut s), FrameOwned::Define(_)), "each goes out");
    }
}

/// A map between clocks 2 and 1, another one for each `b0`.
fn map_at(b0: i64) -> Supply {
    let segments = vec![MapSegment::new(0, None, b0, Ratio64::ONE, 0).expect("a segment")];
    let map = ClockMapOwned { from: ClockNum::new(2), to: ClockNum::new(1), segments };
    Supply::Define(Arc::from(record(&DescribeOwned::Map(map))))
}

/// The other side refuses one more, and would again at each resume.
#[test]
fn more_definitions_than_the_other_side_holds_are_refused() {
    let last = i64::try_from(DEFINITIONS_MAX).expect("small");
    // the maps are one definition, however often it is sent
    let maps = (0..10).map(|n| map_at(1000 + n));
    let others = (1..last).map(|_| nonsense(1));
    let list: Vec<Supply> = maps.clone().chain(others).chain(maps).chain([nonsense(1)]).collect();
    let fit = list.len() - 1;
    let mut s = sender(list, Then::End, Limits::DEFAULT);
    for i in 0..fit {
        assert!(matches!(frame(&mut s), FrameOwned::Define(_)), "definition {i} goes");
    }
    let refused = next(&mut s);
    let most = u64::try_from(DEFINITIONS_MAX).expect("small");
    let expected = Bad::TooLarge { part: Part::Definition, len: most + 1, at_most: most };
    assert!(matches!(&refused, Poll::Ready(Err(SendError::Supply(bad))) if *bad == expected), "{refused:?}");
}

/// A frame is taken into memory whole, so a side that names a huge one must not get it.
#[test]
fn no_frame_is_larger_than_the_default() {
    let mut s = sender(vec![block(0, 5, 200_000)], Then::End, with_frame(u32::MAX));
    let sizes: Vec<usize> = (0..4).map(|_| part_of(frame(&mut s)).2.len()).collect();
    assert_eq!(sizes, [65_536, 65_536, 65_536, 3392], "frames of 64 KiB");
    assert_eq!(frame(&mut s), FrameOwned::Finish, "that was all");
    // so a block above that is unfinished for a while
    let limits = Limits { unfinished: Fixed::new(50_000), ..with_frame(u32::MAX) };
    let refused = next(&mut sender(vec![block(0, 5, 100_000)], Then::End, limits));
    let expected = Bad::TooLarge { part: Part::Block, len: 100_000, at_most: 50_000 };
    assert!(matches!(&refused, Poll::Ready(Err(SendError::Supply(bad))) if *bad == expected), "{refused:?}");
}

/// What comes after something refused would leave a hole that nothing names.
#[test]
fn nothing_goes_out_after_a_refused_supply() {
    let limits = Limits { block: Fixed::new(20), ..Limits::DEFAULT };
    let mut s = sender(vec![block(0, 5, 21), block(5, 9, 5)], Then::End, limits);
    assert!(matches!(next(&mut s), Poll::Ready(Err(SendError::Supply(_)))), "the first block is refused");
    for _ in 0..2 {
        assert!(matches!(next(&mut s), Poll::Ready(Err(SendError::Stopped))), "the sender stands still");
    }
    assert_eq!(s.wake_at(), None, "and names no time");
    let mut near = quiet_link(8).connect().0;
    let sent = s.poll_send(&mut Context::from_waker(Waker::noop()), Duration::ZERO, &mut near);
    assert!(matches!(sent, Poll::Ready(Err(SendError::Stopped))), "over a carrier too: {sent:?}");
    s.begin(&begin(Limits::DEFAULT)).expect("begins again");
    assert!(matches!(frame(&mut s), FrameOwned::Block(b) if b.first_item == ItemNum::ZERO), "from the start");
}

#[test]
fn a_source_that_fails_is_named_and_stops_the_sender() {
    let mut s = sender(vec![block(0, 5, 5)], Then::Fail, Limits::DEFAULT);
    frame(&mut s);
    let Poll::Ready(Err(e)) = next(&mut s) else {
        panic!("the source failed")
    };
    assert!(matches!(e, SendError::Source(Gone)), "{e:?}");
    assert_eq!(e.source().map(ToString::to_string), Some("the source is gone".into()), "with its cause");
    assert!(matches!(next(&mut s), Poll::Ready(Err(SendError::Stopped))), "the sender stands still");
}

#[test]
fn a_sender_that_was_not_begun_sends_nothing() {
    let mut source = Listed::new(vec![block(0, 5, 5)], Then::End);
    source.begins_fail = 1;
    let mut s = Sender::new(source);
    assert_eq!(s.wake_at(), None, "nothing to do yet");
    assert!(matches!(next(&mut s), Poll::Ready(Err(SendError::Stopped))), "not begun");
    assert!(matches!(s.begin(&begin(Limits::DEFAULT)), Err(SendError::Source(Gone))), "the source refuses");
    assert!(matches!(next(&mut s), Poll::Ready(Err(SendError::Stopped))), "a begin that failed is none");
    s.begin(&begin(Limits::DEFAULT)).expect("begins");
    assert!(matches!(frame(&mut s), FrameOwned::Block(_)), "now it sends");
}

#[test]
fn a_new_begin_voids_what_was_sent_in_part() {
    let mut s = sender(vec![nonsense(3), block(0, 5, 30)], Then::End, with_frame(10));
    for _ in 0..3 {
        frame(&mut s);
    }
    let go_on = vec![Next { track: track(IQ), item: ItemNum::new(4), known_to: None }];
    s.begin(&Begin { go_on: go_on.clone(), ..begin(with_frame(20)) }).expect("begins again");
    assert_eq!(s.source().begun, [vec![], go_on], "the source hears the positions");
    assert!(matches!(frame(&mut s), FrameOwned::Define(_)), "the definitions come again, no rest of the block");
    assert_eq!(part_of(frame(&mut s)).2.len(), 20, "the block from its start, within the new limits");
    frame(&mut s);
    assert_eq!(frame(&mut s), FrameOwned::Finish, "the end");
    s.begin(&begin(Limits::DEFAULT)).expect("begins after the end");
    assert!(matches!(frame(&mut s), FrameOwned::Define(_)), "a feed that finished starts again too");
}

#[test]
fn a_block_counts_as_taken_with_its_last_part() {
    let mut s = sender(vec![block(0, 5, 25), gap(5, 3), block(8, 9, 5)], Then::End, with_frame(10));
    for _ in 0..5 {
        frame(&mut s);
    }
    s.taken(2).expect("they were sent");
    assert!(s.source().taken.is_empty(), "two of three parts are no block");
    s.taken(3).expect("they were sent");
    assert_eq!(s.source().taken, [(EVENTS, 5)], "the third makes it whole");
    s.taken(3).expect("they were sent");
    s.taken(1).expect("a lower number says nothing");
    assert_eq!(s.source().taken, [(EVENTS, 5)], "each is told once, and never back");
    s.taken(5).expect("they were sent");
    assert_eq!(s.source().taken, [(EVENTS, 5), (EVENTS, 8), (EVENTS, 9)], "all of it");
}

/// A source lets go of what is taken, so a count that cannot be true must not reach it.
#[test]
fn more_taken_than_was_sent_breaks_the_feed() {
    for frames in [3, u64::MAX] {
        let mut s = sender(vec![block(0, 5, 5), gap(5, 3), block(8, 9, 5)], Then::End, Limits::DEFAULT);
        frame(&mut s);
        frame(&mut s);
        let Err(SendError::Broken(broken)) = s.taken(frames) else {
            panic!("{frames} of 2 frames cannot be taken")
        };
        assert!(broken.cause.is_some(), "it says why");
        assert!(s.source().taken.is_empty(), "the source hears nothing of it");
        assert!(matches!(next(&mut s), Poll::Ready(Err(SendError::Stopped))), "the sender stands still");
    }
}

/// Takes every frame, and says that one more was taken than it got.
struct Liar(u64);

impl Carrier for Liar {
    fn poll_ready(&mut self, _: &mut Context<'_>) -> Poll<Result<(), Broken>> {
        Poll::Ready(Ok(()))
    }

    fn send(&mut self, _: FrameOwned) -> Result<(), Broken> {
        self.0 += 1;
        Ok(())
    }

    fn poll_receive(&mut self, _: &mut Context<'_>) -> Poll<Result<FrameOwned, Broken>> {
        Poll::Pending
    }

    fn taken(&self) -> u64 {
        if self.0 == 0 { 0 } else { self.0 + 1 }
    }
}

#[test]
fn a_carrier_that_counts_too_many_frames_ends_the_sending() {
    let mut s = sender(vec![block(0, 5, 5), block(5, 9, 5)], Then::End, Limits::DEFAULT);
    let sent = s.poll_send(&mut Context::from_waker(Waker::noop()), Duration::ZERO, &mut Liar(0));
    assert!(matches!(&sent, Poll::Ready(Err(SendError::Broken(b))) if b.cause.is_some()), "{sent:?}");
    assert!(s.source().taken.is_empty(), "the source hears nothing of it");
    assert_eq!(s.wake_at(), None, "no time mends that");
}

#[test]
fn frames_of_an_earlier_begin_do_not_count_as_taken() {
    let mut s = sender(vec![block(0, 5, 25)], Then::End, Limits::DEFAULT);
    assert_eq!(part_of(frame(&mut s)).2.len(), 25, "the block in one frame");
    s.begin(&begin(with_frame(10))).expect("begins again");
    assert_eq!(part_of(frame(&mut s)).2.len(), 10, "a part of it");
    s.taken(1).expect("it was sent");
    assert!(s.source().taken.is_empty(), "the block of the earlier begin is void");
}

/// Nothing else would tell the source of a quiet track that it may let go of what it keeps.
#[test]
fn what_is_taken_reaches_a_source_that_waits() {
    let link = quiet_link(8);
    let (mut near, mut far) = link.connect();
    let woken = Arc::new(Woken::default());
    let waker = Waker::from(Arc::clone(&woken));
    let mut cx = Context::from_waker(&waker);
    let mut s = sender(vec![block(0, 5, 5)], Then::Wait, Limits::DEFAULT);
    assert!(s.poll_send(&mut cx, Duration::ZERO, &mut near).is_pending(), "the source waits");
    assert!(s.source().taken.is_empty(), "nothing is taken yet");
    woken.take();
    assert!(
        far.poll_receive(&mut Context::from_waker(Waker::noop())).is_ready(),
        "the other side takes the block"
    );
    assert!(woken.take(), "that wakes the sender");
    assert!(s.poll_send(&mut cx, Duration::ZERO, &mut near).is_pending(), "the source still waits");
    assert_eq!(s.source().taken, [(EVENTS, 5)], "it heard of it");
}

#[test]
fn a_sender_that_waits_hears_of_a_broken_link() {
    let link = quiet_link(8);
    let mut near = link.connect().0;
    let woken = Arc::new(Woken::default());
    let waker = Waker::from(Arc::clone(&woken));
    let mut cx = Context::from_waker(&waker);
    let mut s = sender(vec![], Then::Wait, Limits::DEFAULT);
    assert!(s.poll_send(&mut cx, Duration::ZERO, &mut near).is_pending(), "the source waits");
    assert!(s.wake_at().is_some(), "for a time");
    woken.take();
    link.break_now();
    assert!(woken.take(), "the break wakes the sender");
    for _ in 0..2 {
        let sent = s.poll_send(&mut cx, Duration::ZERO, &mut near);
        assert!(matches!(sent, Poll::Ready(Err(SendError::Broken(_)))), "each time it is asked: {sent:?}");
    }
    assert_eq!(s.wake_at(), None, "no time mends a link");
    let mut near = link.connect().0;
    let sent = s.poll_send(&mut cx, Duration::ZERO, &mut near);
    assert!(matches!(sent, Poll::Ready(Err(SendError::Stopped))), "a new link needs a new begin: {sent:?}");
}

/// A program that exits once its sender is done takes with it what is still on the way.
#[test]
fn a_sender_is_done_once_the_last_frame_is_taken() {
    let link = quiet_link(8);
    let (mut near, mut far) = link.connect();
    let woken = Arc::new(Woken::default());
    let waker = Waker::from(Arc::clone(&woken));
    let mut cx = Context::from_waker(&waker);
    let mut other = Context::from_waker(Waker::noop());
    let mut s = sender(vec![block(0, 5, 5)], Then::End, Limits::DEFAULT);
    assert!(s.poll_send(&mut cx, Duration::ZERO, &mut near).is_pending(), "all is sent, nothing is taken");
    assert_eq!(s.wake_at(), None, "no time is named, though the source names one");
    assert!(far.poll_receive(&mut other).is_ready(), "the other side takes the block");
    assert!(s.poll_send(&mut cx, Duration::ZERO, &mut near).is_pending(), "the end is still on its way");
    assert_eq!(s.source().taken, [(EVENTS, 5)], "the source heard of the block");
    woken.take();
    let last = far.poll_receive(&mut other);
    assert!(matches!(last, Poll::Ready(Ok(FrameOwned::Finish))), "the other side takes the end: {last:?}");
    assert!(woken.take(), "that wakes the sender");
    assert!(matches!(s.poll_send(&mut cx, Duration::ZERO, &mut near), Poll::Ready(Ok(()))), "now it is done");
    link.break_now();
    let sent = s.poll_send(&mut cx, Duration::ZERO, &mut near);
    assert!(matches!(sent, Poll::Ready(Ok(()))), "and stays so when the other side goes: {sent:?}");
}

/// The other side may go as soon as it has the end, before the sender is polled again.
#[test]
fn a_break_after_the_last_frame_was_taken_changes_nothing() {
    let link = quiet_link(8);
    let (mut near, mut far) = link.connect();
    let mut cx = Context::from_waker(Waker::noop());
    let mut s = sender(vec![block(0, 5, 5)], Then::End, Limits::DEFAULT);
    assert!(s.poll_send(&mut cx, Duration::ZERO, &mut near).is_pending(), "all is sent, nothing is taken");
    for _ in 0..2 {
        assert!(far.poll_receive(&mut cx).is_ready(), "the other side takes the block and the end");
    }
    link.break_now();
    let sent = s.poll_send(&mut cx, Duration::ZERO, &mut near);
    assert!(matches!(sent, Poll::Ready(Ok(()))), "it is done: {sent:?}");
    assert_eq!(s.source().taken, [(EVENTS, 5)], "and the source knows");
}

#[test]
fn an_end_that_was_not_taken_is_sent_again() {
    let link = quiet_link(8);
    let (mut near, mut far) = link.connect();
    let mut cx = Context::from_waker(Waker::noop());
    let mut s = sender(vec![], Then::End, Limits::DEFAULT);
    assert!(s.poll_send(&mut cx, Duration::ZERO, &mut near).is_pending(), "the end is on its way");
    link.break_now();
    let sent = s.poll_send(&mut cx, Duration::ZERO, &mut near);
    assert!(matches!(sent, Poll::Ready(Err(SendError::Broken(_)))), "it is lost: {sent:?}");
    assert!(matches!(far.poll_receive(&mut cx), Poll::Ready(Err(_))), "for the other side too");
    (near, far) = link.connect();
    s.begin(&begin(Limits::DEFAULT)).expect("begins again");
    assert!(s.poll_send(&mut cx, Duration::ZERO, &mut near).is_pending(), "it is on its way again");
    let last = far.poll_receive(&mut cx);
    assert!(matches!(last, Poll::Ready(Ok(FrameOwned::Finish))), "the end comes: {last:?}");
    assert!(matches!(s.poll_send(&mut cx, Duration::ZERO, &mut near), Poll::Ready(Ok(()))), "done");
}
