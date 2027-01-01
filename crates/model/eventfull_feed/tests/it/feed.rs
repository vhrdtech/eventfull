//! A feed over a link that delays, cuts and breaks gives every item once, in order.

use crate::TakeOne as _;
use std::task::{Context, Poll, Waker};
use std::time::Duration;

use eventfull_feed::{
    Begin, EventItems, FeedReader, LinkOptions, MemoryLink, News, ReadError, ReadItems as _, Receiver, SendError, Sender,
};
use eventfull_feed_api::{Input, Limits, Next, RunId};
use exact_units::Fixed;
use ww_tape::ItemNum;

use crate::made::{EVENTS, IQ, LOST, MadeSource, grid_of, made, track};

/// What came, put one after the other.
#[derive(Default)]
struct Got {
    events: EventItems,
    /// The next event, and the next sample
    next: [u64; 2],
    samples: Vec<i16>,
    gaps: u32,
    ends: u32,
    late: u64,
}

impl Got {
    fn add(&mut self, news: News) {
        match news {
            News::Define(_) | News::Mark(_) => {}
            News::Restart(track) => panic!("track {track:?} has one run"),
            News::Late(l) => {
                assert!(l.items > self.late, "a late count is news only when it grew");
                self.late = l.items;
            }
            News::Events(b) => {
                assert_eq!(b.first_item.get(), self.next[0], "events follow on");
                self.next[0] += u64::try_from(b.items.len()).expect("small");
                self.events.starts.extend(b.items.starts);
                self.events.ends.extend(b.items.ends);
                self.events.flags.extend(b.items.flags);
                self.events.lengths.extend(b.items.lengths);
                self.events.payload.extend(b.items.payload);
            }
            News::Samples(b) => {
                assert_eq!(b.first_item.get(), self.next[1], "samples follow on");
                assert_eq!(b.grid, grid_of(self.next[1]), "the grid of the stretch");
                let values = b.values.get::<i16>().expect("the element of the track");
                self.next[1] += u64::try_from(values.len() / 2).expect("small");
                self.samples.extend(values);
            }
            News::Levels(b) => panic!("these tests have no bank: {b:?}"),
            News::Gap(g) => {
                assert_eq!((g.first_item.get(), g.items), (LOST.start, 40), "the gap of the source");
                self.next[0] += g.items;
                self.gaps += 1;
            }
            News::End(_) => self.ends += 1,
        }
    }
}

/// Runs a whole feed by `seed`, resuming at each break; how many breaks there were.
fn run(seed: u64) -> u32 {
    let link = MemoryLink::new(seed, LinkOptions { frames_max: 8, ..LinkOptions::default() });
    let run = RunId { record: [7; 16], nonce: 1 };
    let input = |n| Input {
        track: track(n),
        run,
        first_item: ItemNum::ZERO,
        by_module: false,
    };
    let inputs = [input(EVENTS), input(IQ)];
    let limits = Limits { frame: Fixed::new(900), ..Limits::DEFAULT };
    let mut begin = Begin {
        go_on: vec![],
        limits,
        delay_max: Duration::from_millis(20),
        wanted: vec![],
    };
    let mut sender = Sender::new(MadeSource::new(1 + seed % 90));
    let mut got = Got::default();
    let (mut near, far) = link.connect();
    let mut receiver = Receiver::new(limits);
    assert!(receiver.begin_inputs(&inputs).is_empty(), "nothing is held at first");
    let mut reader = FeedReader::new(far, receiver);
    sender.begin(&begin).expect("the source begins");
    let mut cx = Context::from_waker(Waker::noop());
    let mut breaks = 0;
    let mut finished = false;
    loop {
        let sent = sender.poll_send(&mut cx, link.now(), &mut near);
        let broken = match sent {
            Poll::Ready(Err(SendError::Broken(_))) => true,
            Poll::Ready(Err(e)) => panic!("the sender failed: {e:?}"),
            Poll::Ready(Ok(())) | Poll::Pending => false,
        };
        let broken = broken
            || loop {
                match reader.poll_next(&mut cx) {
                    Poll::Ready(Ok(Some(news))) => got.add(news),
                    Poll::Ready(Ok(None)) => {
                        finished = true;
                        break false;
                    }
                    Poll::Ready(Err(ReadError::Broken(_))) => break true,
                    Poll::Ready(Err(e)) => panic!("the receiver refused: {e:?}"),
                    Poll::Pending => break false,
                }
            };
        if finished {
            assert_eq!(got.ends, 2, "seed {seed}: both tracks ended");
            break;
        }
        if broken {
            breaks += 1;
            let (a, b) = link.connect();
            near = a;
            let positions = reader.resume_inputs(b, &inputs);
            begin.go_on = positions.iter().map(|p| Next { track: p.track, item: p.next_item, known_to: None }).collect();
            sender.begin(&begin).expect("the source begins again");
        } else if let Some(at) = link.next_arrival() {
            link.advance_to(at);
        }
    }
    let made = made();
    let mut events = made.events.part(0..300).expect("the first");
    let rest = made.events.part(340..1000).expect("the rest");
    events.starts.extend(rest.starts);
    events.ends.extend(rest.ends);
    events.flags.extend(rest.flags);
    events.lengths.extend(rest.lengths);
    events.payload.extend(rest.payload);
    assert_eq!(got.events, events, "seed {seed}: every event once");
    assert_eq!(got.samples, made.samples, "seed {seed}: every sample once");
    assert_eq!(got.late, 10, "seed {seed}: the last late count");
    assert_eq!(got.gaps, 1, "seed {seed}: the gap once");
    assert!(sender.source().taken[0] <= 1000, "never more than there is");
    breaks
}

#[test]
fn every_item_once_over_a_link_that_breaks() {
    let breaks: u32 = (0..200).map(run).sum();
    assert!(breaks > 100, "the links broke {breaks} times: too few to show anything");
}

#[test]
fn another_run_starts_from_its_beginning() {
    let mut receiver = Receiver::new(Limits::DEFAULT);
    let first = RunId { record: [1; 16], nonce: 1 };
    let input = Input {
        track: track(EVENTS),
        run: first,
        first_item: ItemNum::new(5),
        by_module: false,
    };
    receiver.begin_inputs(&[input]);
    let again = receiver.begin_inputs(&[input]);
    assert_eq!(again.iter().map(|p| p.next_item.get()).collect::<Vec<_>>(), [5], "the same run goes on");
    let other = Input { run: RunId { nonce: 2, ..first }, ..input };
    assert!(receiver.begin_inputs(&[other]).is_empty(), "another run has no position");
}

/// Blocks above what the other side holds unfinished would be refused, and again at each resume.
#[test]
fn every_item_arrives_where_little_may_be_unfinished() {
    let limits = Limits {
        frame: Fixed::new(500),
        unfinished: Fixed::new(1500),
        ..Limits::DEFAULT
    };
    let mut sender = Sender::new(MadeSource::new(1000));
    sender
        .begin(&Begin { go_on: vec![], limits, delay_max: Duration::ZERO, wanted: vec![] })
        .expect("the source begins");
    let mut receiver = Receiver::new(limits);
    let run = RunId { record: [7; 16], nonce: 1 };
    receiver.begin_inputs(&[EVENTS, IQ].map(|n| Input {
        track: track(n),
        run,
        first_item: ItemNum::ZERO,
        by_module: false,
    }));
    let mut got = Got::default();
    let mut cx = Context::from_waker(Waker::noop());
    loop {
        let Poll::Ready(frame) = sender.poll_frame(&mut cx, Duration::ZERO) else {
            panic!("the source never waits")
        };
        let Some(frame) = frame.expect("the other side takes each block") else {
            break;
        };
        if let Some(news) = receiver.take_one(frame).expect("a frame within the limits") {
            got.add(news);
        }
    }
    assert!(receiver.is_finished(), "to the end");
    assert_eq!((got.next, got.gaps, got.ends), ([1000, 2000], 1, 2), "every event and every sample");
}
