//! Which items wait for a silent track, since when, and what comes after them.

use std::convert::Infallible;
use std::task::Waker;

use eventfull_feed_api::Mark;
use eventfull_time::Tick;
use ww_tape::samples::Scalar;
use ww_tape::{ClockMapOwned, ElementDesc, Ends, EventsDef, ItemsOwned, MapSegment, Segment, TrackRepeat, track_key};

use super::*;
use crate::batch::EventItems;

/// Gives news one after the other, and waits where there is no more.
#[derive(Default)]
struct Script(VecDeque<News>);

impl ReadItems for Script {
    type Error = Infallible;

    fn poll_next(&mut self, _: &mut Context<'_>) -> Poll<Result<Option<News>, Infallible>> {
        self.0.pop_front().map_or(Poll::Pending, |news| Poll::Ready(Ok(Some(news))))
    }
}

fn define(number: u32, clock: u32) -> News {
    News::Define(Box::new(DescribeOwned::Track(TrackDefOwned {
        number: TrackNum::new(number),
        key: track_key(number.into(), &[Segment::Name("track")]),
        clock: ClockNum::new(clock),
        dimensions: vec![],
        items: ItemsOwned::Numbers { element: ElementDesc::of_scalar(Scalar::U8, 1), unit: None },
        label: String::new(),
        repeat: TrackRepeat::Stream,
        kind: TrackKindOwned::Events(EventsDef { ends: Ends::Instants, flags: false }),
        owner: [0; 32],
        relations: vec![],
        defined_twice: false,
    })))
}

fn events(number: u32, first: u64, starts: &[i64]) -> News {
    let items = EventItems {
        starts: starts.to_vec(),
        ends: starts.to_vec(),
        flags: vec![0; starts.len()],
        lengths: vec![0; starts.len()],
        ..EventItems::default()
    };
    News::Events(EventBatch {
        track: TrackNum::new(number),
        first_item: ItemNum::new(first),
        items,
    })
}

fn mark(number: u32, until: i64) -> News {
    News::Mark(Mark { track: TrackNum::new(number), until: Tick(until) })
}

fn ms(time: u64) -> Duration {
    Duration::from_millis(time)
}

/// The track and the start of each item that comes at `now`, once `more` was brought.
fn at(by: &mut ByTime<Script>, now: Duration, more: Vec<News>) -> Vec<(u32, i64)> {
    by.set_now(now);
    by.reader_mut().0.extend(more);
    let mut cx = Context::from_waker(Waker::noop());
    let mut all = Vec::new();
    // a pending poll with something left was only to give others their turn
    loop {
        match by.poll_next(&mut cx) {
            Poll::Ready(Ok(Some(News::Events(batch)))) => {
                all.extend(batch.items.starts.iter().map(|start| (batch.track.get(), *start)));
            }
            Poll::Ready(Ok(Some(_))) => {}
            Poll::Ready(Ok(None)) => break,
            Poll::Pending if by.reader.0.is_empty() && !by.has_more => break,
            Poll::Pending => {}
        }
    }
    all
}

fn ordered(tracks: &[(u32, u32)]) -> ByTime<Script> {
    let mut by = ByTime::new(Script::default(), Bytes::new(1 << 30));
    let defined = tracks.iter().map(|(number, clock)| define(*number, *clock)).collect();
    assert!(at(&mut by, ms(0), defined).is_empty(), "definitions only");
    by
}

#[test]
fn items_wait_since_they_came_and_go_on_their_own() {
    let mut by = ordered(&[(1, 1), (2, 1)]);
    assert_eq!(by.waits_since(), None, "nothing waits");
    assert!(!by.give_waited(), "and nothing is given");
    assert!(at(&mut by, ms(5), vec![events(1, 0, &[10, 20])]).is_empty(), "track 2 may bring earlier ones");
    assert!(at(&mut by, ms(9), vec![events(1, 2, &[30])]).is_empty(), "still");
    assert_eq!(by.waits_since(), Some(ms(5)), "since the first came");
    assert!(by.give_waited());
    assert_eq!(at(&mut by, ms(9), vec![]), [(1, 10), (1, 20)]);
    assert_eq!(by.waits_since(), Some(ms(9)), "the next came later");
    assert_eq!((by.out_of_order(), by.late()), (2, 0), "given early, and none came before them");
}

#[test]
fn a_track_that_says_something_is_not_silent() {
    let mut by = ordered(&[(1, 1), (2, 1), (3, 1)]);
    at(&mut by, ms(5), vec![events(1, 0, &[100])]);
    at(&mut by, ms(7), vec![mark(2, 50)]);
    assert_eq!(by.waits_since(), Some(ms(7)), "track 2 may still bring one before 100");
    at(&mut by, ms(8), vec![mark(2, 200)]);
    assert_eq!(by.waits_since(), Some(ms(5)), "now only track 3 may, which said nothing");
}

#[test]
fn each_group_of_clocks_waits_for_itself() {
    let mut by = ordered(&[(1, 1), (2, 1), (3, 2), (4, 2)]);
    at(&mut by, ms(5), vec![events(3, 0, &[10])]);
    at(&mut by, ms(6), vec![events(1, 0, &[1])]);
    assert_eq!(by.waits_since(), Some(ms(5)));
    assert!(by.give_waited());
    assert_eq!(at(&mut by, ms(6), vec![]), [(3, 10)], "the one that waited longest, not the lowest tick");
    assert_eq!(by.waits_since(), Some(ms(6)));
}

#[test]
fn what_comes_before_an_item_given_is_late() {
    let mut by = ordered(&[(1, 1), (2, 1)]);
    at(&mut by, ms(0), vec![events(1, 0, &[10, 20, 30])]);
    assert!(by.give_waited());
    at(&mut by, ms(0), vec![]);
    let came = at(&mut by, ms(1), vec![events(2, 0, &[5, 29, 30, 31])]);
    assert_eq!(came, [(2, 5), (2, 29)], "30 waits: track 1 comes first at equal times");
    assert_eq!(by.late(), 2, "5 and 29 are before 30");
    at(&mut by, ms(1), vec![mark(1, 100)]);
    assert_eq!(by.late(), 2, "30 and 31 are not");
}

#[test]
fn what_was_given_is_known_after_a_new_map() {
    let mut by = ordered(&[(1, 1), (2, 1), (3, 2)]);
    at(&mut by, ms(0), vec![events(1, 0, &[1500])]);
    assert!(by.give_waited());
    at(&mut by, ms(0), vec![]);
    let segment = MapSegment::new(0, None, 1000, Ratio64::ONE, 0).expect("a segment");
    let map = News::Define(Box::new(DescribeOwned::Map(ClockMapOwned {
        from: ClockNum::new(2),
        to: ClockNum::new(1),
        segments: vec![segment],
    })));
    at(&mut by, ms(0), vec![map, mark(1, 5000), mark(2, 5000), events(3, 0, &[499, 501])]);
    assert_eq!(by.late(), 1, "499 there is 1499 here, before 1500");
}
