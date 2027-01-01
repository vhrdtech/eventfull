//! Items of several tracks come in order of time, whatever the order a feed brings them in (FEED-7).

use std::collections::VecDeque;
use std::convert::Infallible;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::task::{Context, Poll, Wake, Waker};
use std::time::Duration;

use eventfull_feed::{
    Begin, ByTime, EventBatch, EventItems, FeedReader, LinkOptions, MemoryLink, News, ReadError, ReadItems, Receiver, SendError, Sender,
};
use eventfull_feed_api::{EndOwned, Gap, GapCause, HowOwned, Input, Limits, Mark, Next, RunId};
use eventfull_time::Tick;
use exact_units::{Bytes, Fixed};
use ww_tape::{ClockMapOwned, ClockNum, DescribeOwned, ItemNum, MapSegment, Ratio64, TrackDefOwned};

use crate::bank::{BANK, definition_of_bank, toggles};
use crate::made::{EVENTS, IQ, LOST, MadeSource, grid_of, made, track};

/// More than any test holds.
const PLENTY: Bytes<u64> = Bytes::new(1 << 30);

/// Gives news one after the other. It waits where there is no more, until it is closed.
#[derive(Default)]
pub struct Script {
    pub news: VecDeque<News>,
    pub closed: bool,
}

impl ReadItems for Script {
    type Error = Infallible;

    fn poll_next(&mut self, _: &mut Context<'_>) -> Poll<Result<Option<News>, Infallible>> {
        match self.news.pop_front() {
            None if !self.closed => Poll::Pending,
            next => Poll::Ready(Ok(next)),
        }
    }
}

/// One thing said, short enough to list: a track, and
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Said {
    Track(u32),
    /// an item at a tick,
    Item(u32, i64),
    /// a gap at an item,
    Gap(u32, u64),
    /// a time up to which it is complete,
    Mark(u32, i64),
    /// its end,
    End(u32),
    /// the end of its run.
    Over(u32),
}
use Said::{End as Ended, Gap as Lost, Item, Mark as Until, Over, Track as Defined};

/// What `news` says, each item on its own.
fn said(news: &News) -> Vec<Said> {
    match news {
        News::Define(d) => match d.as_ref() {
            DescribeOwned::Track(def) => vec![Defined(def.number.get())],
            _ => vec![],
        },
        News::Events(b) => b.items.starts.iter().map(|start| Item(b.track.get(), *start)).collect(),
        News::Samples(b) => {
            let first = b.first_item.get();
            let ticks: Vec<i64> = (first..).take(b.len()).map(tick_of).collect();
            assert_eq!(ticks.first(), Some(&b.first_tick), "the tick of the first sample of a part");
            ticks.into_iter().map(|tick| Item(b.track.get(), tick)).collect()
        }
        News::Levels(b) => {
            let ticks = b.runs.iter().flat_map(|run| run.changes.ticks());
            ticks.map(|tick| Item(b.track.get(), *tick)).chain([Until(b.track.get(), b.to.0)]).collect()
        }
        News::Gap(g) => vec![Lost(g.track.get(), g.first_item.get())],
        News::Mark(m) => vec![Until(m.track.get(), m.until.0)],
        News::Late(_) => vec![],
        News::Restart(track) => vec![Over(track.get())],
        News::End(e) => vec![Ended(e.track.get())],
    }
}

/// Where sample `item` of the made run lies.
fn tick_of(item: u64) -> i64 {
    let period = Ratio64::new(8, 1).expect("a period");
    grid_of(item).tick(period, ItemNum::new(item)).expect("a tick within the run")
}

/// The definition of an events track on `clock`.
fn define(number: u32, clock: u32) -> News {
    let events = made().definitions.swap_remove(1);
    let DescribeOwned::Track(def) = events else {
        panic!("the events track is defined second");
    };
    let def = TrackDefOwned { number: track(number), clock: ClockNum::new(clock), ..def };
    News::Define(Box::new(DescribeOwned::Track(def)))
}

/// Instants of `number` from item `first` on.
fn events(number: u32, first: u64, starts: &[i64]) -> News {
    let items = EventItems {
        starts: starts.to_vec(),
        ends: starts.to_vec(),
        flags: vec![0; starts.len()],
        lengths: vec![0; starts.len()],
        ..EventItems::default()
    };
    News::Events(EventBatch { track: track(number), first_item: ItemNum::new(first), items })
}

fn mark(number: u32, until: i64) -> News {
    News::Mark(Mark { track: track(number), until: Tick(until) })
}

fn end(number: u32, items: u64) -> News {
    News::End(EndOwned {
        track: track(number),
        items: ItemNum::new(items),
        how: HowOwned::Finished,
    })
}

/// `ByTime` over a script that holds `news`.
fn ordered(held_max: Bytes<u64>, news: Vec<News>) -> ByTime<Script> {
    ByTime::new(Script { news: news.into(), closed: false }, held_max)
}

/// All that comes now, after `more` was brought.
fn after(by: &mut ByTime<Script>, more: Vec<News>) -> Vec<Said> {
    by.reader_mut().news.extend(more);
    let mut cx = Context::from_waker(Waker::noop());
    let mut all = Vec::new();
    while let Poll::Ready(next) = by.poll_next(&mut cx) {
        let Some(news) = next.expect("a script does not fail") else {
            break;
        };
        all.extend(said(&news));
    }
    assert!(by.reader_mut().news.is_empty(), "a script this long takes more than one poll");
    all
}

#[test]
fn a_quiet_track_holds_the_others_back_only_to_its_mark() {
    let mut by = ordered(PLENTY, vec![define(1, 1), define(2, 1)]);
    let first = after(&mut by, vec![events(1, 0, &[10, 20, 30])]);
    assert_eq!(first, [Defined(1), Defined(2)], "track 2 may still bring earlier items");
    let marked = after(&mut by, vec![mark(2, 25)]);
    assert_eq!(marked, [Until(2, 25), Item(1, 10), Item(1, 20)], "none of track 2 comes before 25");
    assert_eq!(after(&mut by, vec![end(2, 0)]), [Ended(2), Item(1, 30)], "track 2 brings nothing more");
    assert_eq!(by.out_of_order(), 0, "all of it in order");
}

#[test]
fn a_track_without_marks_holds_the_others_back_to_its_last_item() {
    let mut by = ordered(PLENTY, vec![define(1, 1), define(2, 1)]);
    let first = after(&mut by, vec![events(1, 0, &[10, 20, 30]), events(2, 0, &[15])]);
    assert_eq!(first, [Defined(1), Defined(2), Item(1, 10), Item(2, 15)], "20 waits for what follows 15");
    assert_eq!(after(&mut by, vec![events(2, 1, &[40])]), [Item(1, 20), Item(1, 30)], "now 40 follows");
    assert_eq!(after(&mut by, vec![end(1, 3)]), [Ended(1), Item(2, 40)], "and nothing comes before it");
    assert_eq!(by.out_of_order(), 0, "all of it in order");
}

#[test]
fn a_gap_keeps_its_place_among_the_items_of_its_track() {
    let gap = News::Gap(Gap {
        track: track(1),
        first_item: ItemNum::new(2),
        items: 5,
        cause: GapCause::MemoryLimit,
    });
    let mut by = ordered(PLENTY, vec![define(1, 1), define(2, 1)]);
    after(&mut by, vec![events(1, 0, &[10, 20]), gap, events(1, 7, &[30]), end(1, 8)]);
    let all = after(&mut by, vec![events(2, 0, &[15, 25]), end(2, 2)]);
    let want = [
        Item(1, 10),
        Item(2, 15),
        Item(1, 20),
        Lost(1, 2),
        Item(2, 25),
        Ended(2),
        Item(1, 30),
        Ended(1),
    ];
    assert_eq!(all, want, "the gap follows the item before it, the end the last one");
}

#[test]
fn equal_ticks_go_by_track_number_whichever_came_first() {
    let (one, two) = (events(1, 0, &[10, 20]), events(2, 0, &[10, 20]));
    for news in [vec![one.clone(), two.clone()], vec![two, one]] {
        let mut by = ordered(PLENTY, vec![define(2, 1), define(1, 1)]);
        let mut all = after(&mut by, news);
        assert_eq!(
            all,
            [Defined(2), Defined(1), Item(1, 10), Item(2, 10), Item(1, 20)],
            "track 1 may bring another at 20"
        );
        all = after(&mut by, vec![end(1, 2), end(2, 2)]);
        assert_eq!(all, [Ended(1), Item(2, 20), Ended(2)], "none came");
    }
}

#[test]
fn at_the_limit_the_oldest_items_go_and_are_counted() {
    let mut by = ordered(Bytes::new(1), vec![define(1, 1), define(2, 1), define(3, 1)]);
    // track 3 says nothing, so nothing is known to be in order
    let all = after(&mut by, vec![events(2, 0, &[10, 30]), events(1, 0, &[20])]);
    let given: Vec<Said> = all.into_iter().filter(|s| matches!(s, Item(..))).collect();
    assert_eq!(given, [Item(2, 10), Item(2, 30), Item(1, 20)], "each batch goes as it is past the limit");
    assert_eq!(by.out_of_order(), 3, "each is counted");
    assert_eq!(after(&mut by, vec![events(3, 0, &[5])]), [Item(3, 5)], "one that comes later is not kept back");
    assert_eq!(by.out_of_order(), 3, "nothing older than it can come of the others");
}

#[test]
fn a_caller_who_waited_long_enough_gets_the_oldest() {
    let news = vec![
        define(1, 1),
        define(2, 1),
        events(1, 0, &[10, 20]),
        mark(1, 25),
        events(1, 2, &[30]),
    ];
    let mut by = ordered(PLENTY, news);
    assert_eq!(after(&mut by, vec![]), [Defined(1), Defined(2)], "track 2 says nothing");
    assert!(by.is_waiting());
    assert!(by.give_oldest());
    assert_eq!(
        after(&mut by, vec![]),
        [Item(1, 10), Item(1, 20), Until(1, 25)],
        "what follows the items stays after them"
    );
    assert_eq!(by.out_of_order(), 2);
    assert!(by.give_oldest());
    assert_eq!(after(&mut by, vec![]), [Item(1, 30)]);
    assert!(!by.is_waiting());
    assert!(!by.give_oldest(), "nothing is left");
}

#[test]
fn of_what_is_held_at_the_limit_the_oldest_goes_first() {
    let held: Vec<i64> = (0..100).map(|i| 1000 + i).collect();
    // one batch of 100 events is below the limit, two are above it
    let mut by = ordered(Bytes::new(4000), vec![define(1, 1), define(2, 1), define(3, 1), events(1, 0, &held)]);
    assert_eq!(after(&mut by, vec![]).len(), 3, "the definitions; the items wait for tracks 2 and 3");
    let older: Vec<i64> = (0..100).collect();
    let all = after(&mut by, vec![events(2, 0, &older)]);
    let want: Vec<Said> = older.iter().map(|tick| Item(2, *tick)).collect();
    assert_eq!(all, want, "the older ones go, and then there is room for the others");
    assert_eq!(by.out_of_order(), 100, "track 3 might have brought earlier ones");
}

#[test]
fn a_batch_of_a_bank_is_taken_apart_where_another_track_has_items() {
    let define_bank = News::Define(Box::new(definition_of_bank()));
    let news = vec![
        define(2, 1),
        define_bank,
        News::Levels(toggles(0, 40, 0, &[4, 12, 30])),
        events(2, 0, &[5, 15, 35]),
        end(2, 3),
        end(BANK, 3),
    ];
    let all = after(&mut ordered(PLENTY, news), vec![]);
    let items: Vec<Said> = all.iter().filter(|s| matches!(s, Item(..))).copied().collect();
    let want = [Item(BANK, 4), Item(2, 5), Item(BANK, 12), Item(2, 15), Item(BANK, 30), Item(2, 35)];
    assert_eq!(items, want);
    let known: Vec<i64> = all.iter().filter_map(|s| if let Until(BANK, to) = s { Some(*to) } else { None }).collect();
    assert!(known.is_sorted() && known.last() == Some(&40), "its time goes on with each part: {known:?}");
}

/// A map of clock 2 onto clock 1, whose ticks are 1000 more.
fn map() -> News {
    let segment = MapSegment::new(0, None, 1000, Ratio64::ONE, 0).expect("a segment");
    News::Define(Box::new(DescribeOwned::Map(ClockMapOwned {
        from: ClockNum::new(2),
        to: ClockNum::new(1),
        segments: vec![segment],
    })))
}

#[test]
fn tracks_on_two_clocks_are_ordered_through_their_map() {
    let items = || vec![events(1, 0, &[1000, 1010]), events(2, 0, &[5, 20]), end(1, 2), end(2, 2)];
    let want = [Item(1, 1000), Item(2, 5), Item(1, 1010), Ended(1), Item(2, 20), Ended(2)];
    let mut by = ordered(PLENTY, vec![map(), define(1, 1), define(2, 2)]);
    after(&mut by, vec![]);
    assert_eq!(after(&mut by, items()), want, "5 there is 1005 here");
    // the map after the items it orders
    let mut by = ordered(PLENTY, vec![define(1, 1), define(2, 2), mark(1, 0), mark(2, 0), map()]);
    after(&mut by, vec![]);
    assert_eq!(after(&mut by, items()), want, "a map that comes later orders what comes after it");
}

#[test]
fn tracks_on_clocks_without_a_map_do_not_wait_for_each_other() {
    let mut by = ordered(PLENTY, vec![define(1, 1), define(2, 2)]);
    after(&mut by, vec![]);
    assert_eq!(
        after(&mut by, vec![events(1, 0, &[10, 20])]),
        [Item(1, 10), Item(1, 20)],
        "track 2 has no common time"
    );
    assert_eq!(by.out_of_order(), 0, "there is no order to break");
}

#[test]
fn what_is_held_goes_in_order_once_the_reader_is_done() {
    let mut by = ordered(PLENTY, vec![define(1, 1), define(2, 1), define(3, 1)]);
    let held = after(&mut by, vec![events(1, 0, &[10, 30]), events(2, 0, &[20])]);
    assert_eq!(held.len(), 3, "the definitions only: track 3 is quiet");
    by.reader_mut().closed = true;
    assert_eq!(after(&mut by, vec![]), [Item(1, 10), Item(2, 20), Item(1, 30)], "the rest, though no track ended");
    assert_eq!(by.out_of_order(), 0, "nothing can come before them");
    let mut cx = Context::from_waker(Waker::noop());
    assert!(matches!(by.poll_next(&mut cx), Poll::Ready(Ok(None))), "and then it is over");
}

#[test]
fn a_track_defined_anew_starts_without_the_old_items() {
    let mut by = ordered(PLENTY, vec![define(1, 1), define(2, 1), events(1, 0, &[10]), end(1, 1)]);
    after(&mut by, vec![]);
    assert_eq!(after(&mut by, vec![define(1, 1)]), [Defined(1)], "the same again changes nothing");
    // on another clock it is another track
    let all = after(&mut by, vec![define(1, 7), events(1, 0, &[3])]);
    assert_eq!(all, [Item(1, 10), Ended(1), Defined(1), Item(1, 3)], "the old items go before the new definition");
    assert_eq!(by.out_of_order(), 1, "track 2 might have brought an earlier one");
}

#[test]
fn another_run_starts_without_the_run_before() {
    let mut by = ordered(PLENTY, vec![define(1, 1), define(2, 1), events(1, 0, &[10, 600]), events(2, 0, &[500])]);
    after(&mut by, vec![]);
    let again = |number: u32| News::Restart(track(number));
    let all = after(&mut by, vec![again(1), again(2)]);
    assert_eq!(all, [Item(1, 600), Over(1), Over(2)], "what was held goes first");
    let all = after(&mut by, vec![define(1, 1), define(2, 1), events(1, 0, &[3]), events(2, 0, &[4])]);
    assert_eq!(
        all,
        [Defined(1), Defined(2), Item(1, 3)],
        "the same definition is another track, from its beginning"
    );
}

#[test]
fn news_of_a_track_nobody_defined_passes() {
    let mut by = ordered(PLENTY, vec![define(1, 1)]);
    after(&mut by, vec![]);
    assert_eq!(after(&mut by, vec![events(9, 0, &[10])]), [Item(9, 10)], "for the writer to refuse");
}

/// A map of clock `from` onto clock `to`, which has `up` ticks for `down` of it.
fn rate(from: u32, to: u32, up: u64, down: u64) -> News {
    let slope = Ratio64::new(up, down).expect("a rate");
    News::Define(Box::new(DescribeOwned::Map(ClockMapOwned {
        from: ClockNum::new(from),
        to: ClockNum::new(to),
        segments: vec![MapSegment::new(0, None, 0, slope, 0).expect("a segment")],
    })))
}

#[test]
fn times_between_the_ticks_of_a_slower_clock_keep_their_order() {
    // the group compares on the clock with the lower number, so the slow and the fast one each get it once
    for (slow, fast) in [(1, 2), (2, 1)] {
        let definitions = vec![rate(fast, slow, 1, 1000), define(4, slow), define(5, fast), define(6, fast)];
        let mut by = ordered(PLENTY, definitions);
        after(&mut by, vec![]);
        let news = vec![events(4, 0, &[1, 2]), events(5, 0, &[1500, 2000]), events(6, 0, &[1200, 1999])];
        let got = after(&mut by, [news, vec![end(4, 2), end(5, 2), end(6, 2)]].concat());
        let items: Vec<Said> = got.into_iter().filter(|s| matches!(s, Item(..))).collect();
        let want = [Item(4, 1), Item(6, 1200), Item(5, 1500), Item(6, 1999), Item(4, 2), Item(5, 2000)];
        assert_eq!(items, want, "the slow clock is {slow}: 1200 ns come before 1500 ns, both within microsecond 1");
        assert_eq!(by.out_of_order(), 0, "the slow clock is {slow}: none given too early");
    }
}

#[test]
fn clocks_far_apart_over_many_maps_are_ordered_together() {
    let far = 40;
    let mut news: Vec<News> = (1..far).map(|n| rate(n + 1, n, 1, 1)).collect();
    news.extend([define(1, 1), define(2, far)]);
    let mut by = ordered(PLENTY, news);
    after(&mut by, vec![]);
    assert_eq!(after(&mut by, vec![events(1, 0, &[10])]), [], "track 2 may bring an earlier one");
    assert_eq!(after(&mut by, vec![events(2, 0, &[5, 20])]), [Item(2, 5), Item(1, 10)], "in order of time");
}

/// Whether a task was woken.
struct Woken(AtomicBool);

impl Wake for Woken {
    fn wake(self: Arc<Self>) {
        self.0.store(true, Ordering::Relaxed);
    }
}

#[test]
fn a_long_wait_for_one_track_lets_others_run() {
    let mut news = vec![define(1, 1), define(2, 1)];
    news.extend((0..200).map(|n| events(1, n, &[i64::try_from(n).expect("small")])));
    let mut by = ordered(PLENTY, news);
    let woken = Arc::new(Woken(AtomicBool::new(false)));
    let waker = Waker::from(Arc::clone(&woken));
    let mut cx = Context::from_waker(&waker);
    for _ in 0..2 {
        assert!(
            matches!(by.poll_next(&mut cx), Poll::Ready(Ok(Some(News::Define(_))))),
            "a definition comes at once"
        );
    }
    let mut turns = 0;
    // pending without a wake: the script has no more
    while by.poll_next(&mut cx).is_pending() && woken.0.swap(false, Ordering::Relaxed) {
        turns += 1;
    }
    assert!(turns >= 2, "200 news in one poll hold the thread: {turns} turns");
    assert_eq!(after(&mut by, vec![end(2, 0)]).len(), 201, "all of them, once track 2 has ended");
}

/// Reads the made run in order of time over a link that breaks by `seed`; how often it broke.
fn over_a_link(seed: u64, want: &[Said]) -> u32 {
    let link = MemoryLink::new(seed, LinkOptions { frames_max: 8, ..LinkOptions::default() });
    let run = RunId { record: [7; 16], nonce: 1 };
    let inputs = [EVENTS, IQ].map(|n| Input {
        track: track(n),
        run,
        first_item: ItemNum::ZERO,
        by_module: false,
    });
    let limits = Limits { frame: Fixed::new(900), ..Limits::DEFAULT };
    let mut begin = Begin { go_on: vec![], limits, delay_max: Duration::ZERO, wanted: vec![] };
    let mut sender = Sender::new(MadeSource::new(1 + seed % 90));
    sender.begin(&begin).expect("the source begins");
    let (mut near, far) = link.connect();
    let mut reader = FeedReader::new(far, Receiver::new(limits));
    reader.begin_inputs(&inputs);
    let mut by = ByTime::new(reader, PLENTY);
    let mut cx = Context::from_waker(Waker::noop());
    let (mut got, mut lost, mut breaks) = (Vec::new(), Vec::new(), 0);
    // far more rounds than frames: a feed that stands still fails here
    for _ in 0..100_000 {
        let mut broken = match sender.poll_send(&mut cx, link.now(), &mut near) {
            Poll::Ready(Err(SendError::Broken(_))) => true,
            Poll::Ready(Err(e)) => panic!("seed {seed}: the sender failed: {e:?}"),
            _ => false,
        };
        while let Poll::Ready(next) = by.poll_next(&mut cx) {
            match next {
                Ok(Some(News::Gap(gap))) => lost.push(gap.first_item.get()),
                Ok(Some(news)) => got.extend(said(&news).into_iter().filter(|s| matches!(s, Item(..)))),
                Ok(None) => {
                    assert_eq!(got, want, "seed {seed}: every item once, in order of time");
                    assert_eq!(lost, [LOST.start], "seed {seed}: the gap once");
                    assert_eq!(by.out_of_order(), 0, "seed {seed}: none given too early");
                    return breaks;
                }
                Err(ReadError::Broken(_)) => {
                    broken = true;
                    break;
                }
                Err(e) => panic!("seed {seed}: the receiver refused: {e:?}"),
            }
        }
        if broken {
            breaks += 1;
            let (a, b) = link.connect();
            near = a;
            let positions = by.reader_mut().resume_inputs(b, &inputs);
            begin.go_on = positions.iter().map(|p| Next { track: p.track, item: p.next_item, known_to: None }).collect();
            sender.begin(&begin).expect("the source begins again");
        } else if let Some(at) = link.next_arrival() {
            link.advance_to(at);
        }
    }
    panic!("seed {seed}: the feed stands still");
}

#[test]
fn a_feed_that_breaks_and_resumes_still_comes_in_order_of_time() {
    let there = (0..1000).filter(|i| !LOST.contains(i));
    let mut items: Vec<(i64, u32)> = there.map(|i| (i64::try_from(i * 10).expect("small"), EVENTS)).collect();
    items.extend((0..2000).map(|i| (tick_of(i), IQ)));
    items.sort_unstable();
    let want: Vec<Said> = items.into_iter().map(|(tick, number)| Item(number, tick)).collect();
    let breaks: u32 = (0..100).map(|seed| over_a_link(seed, &want)).sum();
    assert!(breaks > 50, "the links broke {breaks} times: too few to show anything");
}
