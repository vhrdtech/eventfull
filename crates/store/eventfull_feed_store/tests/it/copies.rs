//! A run that came through a feed is sent on under the numbers of the run it came from (FEED-5).

use std::collections::VecDeque;
use std::convert::Infallible;
use std::ops::Range;
use std::sync::Arc;
use std::task::{Context, Poll, Waker};
use std::time::Duration;

use eventfull_core::{RunId, TrackId};
use eventfull_feed::{EventRef, News, Pump, ReadItems, Receiver, SendError, Source as _, WriteItems as _};
use eventfull_feed_api::{Gap, GapCause, HowOwned, Input, Limits, Next};
use eventfull_feed_store::{FeedEnd, FeedNumbers, SourceError, StoreSink, StoreSource, StoreTrack};
use eventfull_store::describe::{clock_to_tape, track_def_id};
use eventfull_store::{Behind, CloseAs, Pressure, Store};
use eventfull_time::Tick;
use ww_tape::{DescribeOwned, ItemNum, TrackDefOwned, TrackNum};

use crate::feed::{DELAY_MAX, tracks};
use crate::made::{Writing, begin, held, memory};
use crate::source::{Reads, arrived, clock, gaps, instants};

/// The run that numbered the items first.
const FIRST: RunId = RunId { record: [3; 16], nonce: 41 };

/// What a feed that has ended said.
struct Given(VecDeque<News>);

impl ReadItems for Given {
    type Error = Infallible;

    fn poll_next(&mut self, _: &mut Context<'_>) -> Poll<Result<Option<News>, Infallible>> {
        Poll::Ready(Ok(self.0.pop_front()))
    }
}

fn input_of(track: u32, run: RunId, first_item: u64) -> Input {
    Input {
        track: TrackNum::new(track),
        run: eventfull_feed_api::RunId { record: run.record, nonce: run.nonce },
        first_item: ItemNum::new(first_item),
        by_module: false,
    }
}

/// Writes `news`, all of a feed, into a new run of `into`.
fn write_copy(news: Vec<News>, inputs: &[Input], into: &Store) -> RunId {
    let mut sink = StoreSink::for_app(begin(into, "copy"), inputs).expect("a sink");
    let run = sink.writer().id();
    let mut cx = Context::from_waker(Waker::noop());
    let polled = Pump::default().poll(&mut cx, &mut Given(news.into()), &mut sink);
    assert!(matches!(polled, Poll::Ready(Ok(()))), "all of it is written");
    sink.close(FeedEnd::Finished).expect("closes");
    run
}

/// A sink into a new run, with tracks `defs` of [FIRST], each under its own number.
fn sink(store: &Store, defs: &[&TrackDefOwned]) -> StoreSink {
    let inputs: Vec<Input> = defs.iter().map(|d| input_of(d.number.get(), FIRST, 0)).collect();
    let mut sink = StoreSink::for_app(begin(store, "copy"), &inputs).expect("a sink");
    sink.define(&DescribeOwned::Clock(clock_to_tape(1, &clock(1, "host")))).expect("the clock");
    for def in defs {
        let owner = FIRST.to_tape().0;
        sink.define(&DescribeOwned::Track(TrackDefOwned { owner, ..(*def).clone() })).expect("the track");
    }
    sink
}

/// Items `items` of the first run, each at ten times its number, which is its payload.
fn write(sink: &mut StoreSink, track: u32, items: Range<i64>) {
    for i in items {
        let payload = i.to_le_bytes();
        let item = EventRef {
            start: Tick(i * 10),
            end: Tick(i * 10),
            flags: 0,
            payload: &payload,
            relations: &[],
        };
        sink.push(TrackNum::new(track), item).expect("an item");
    }
}

fn leave_out(sink: &mut StoreSink, items: Range<u64>, cause: GapCause) {
    let gap = Gap {
        track: TrackNum::new(1),
        first_item: ItemNum::new(items.start),
        items: items.end - items.start,
        cause,
    };
    sink.gap(gap).expect("a gap");
}

fn end(mut sink: StoreSink, tracks: u32) {
    for track in 1..=tracks {
        sink.end(TrackNum::new(track), &HowOwned::Finished).expect("ends");
    }
    sink.close(FeedEnd::Finished).expect("closes");
}

/// A closed copy of [FIRST]: track 1 lacks items 60 to 69 and 130 to 134, the last ones; the track in `whole` lacks none.
fn copy_with_holes(store: &Store, whole: Option<&TrackDefOwned>) -> RunId {
    let def = instants(1, "events");
    let mut sink = sink(store, &[Some(&def), whole].into_iter().flatten().collect::<Vec<_>>());
    let run = sink.writer().id();
    write(&mut sink, 1, 0..60);
    leave_out(&mut sink, 60..63, GapCause::FellBehind);
    leave_out(&mut sink, 63..70, GapCause::Damaged);
    write(&mut sink, 1, 70..130);
    leave_out(&mut sink, 130..135, GapCause::Removed);
    if whole.is_some() {
        write(&mut sink, 2, 0..40);
    }
    end(sink, if whole.is_some() { 2 } else { 1 });
    run
}

/// Its gaps.
const HOLES: [(u64, u64, GapCause); 3] = [
    (60, 3, GapCause::FellBehind),
    (63, 7, GapCause::Damaged),
    (130, 5, GapCause::Removed),
];

fn track(run: RunId, number: u32, def: &TrackDefOwned) -> StoreTrack {
    StoreTrack {
        number: TrackNum::new(number),
        run,
        id: track_def_id(def),
        first_item: ItemNum::ZERO,
        known_to: None,
    }
}

/// Checks that each event of track 1 came under the number that [write] gave as its payload.
fn assert_numbered(news: &[News]) {
    for n in news {
        if let News::Events(batch) = n
            && batch.track == TrackNum::new(1)
        {
            let first = i64::try_from(batch.first_item.get()).expect("small");
            let count = i64::try_from(batch.items.len()).expect("small");
            assert_eq!(
                arrived(std::slice::from_ref(n), 1),
                (first..first + count).collect::<Vec<_>>(),
                "a batch from {first}"
            );
        }
    }
}

fn numbers(store: &Store, run: RunId, track: TrackId) -> FeedNumbers {
    FeedNumbers::read(store, run, track).expect("the numbers read")
}

#[test]
fn a_copy_of_a_copy_names_the_items_of_the_first_run() {
    let (near, far) = (memory(), memory());
    let (def, whole) = (instants(1, "events"), instants(2, "whole"));
    let first = copy_with_holes(&near, Some(&whole));
    let mut reads = Reads::new(&near, vec![track(first, 1, &def), track(first, 2, &whole)]);
    assert_eq!(
        reads.inputs,
        vec![input_of(1, FIRST, 0), input_of(2, FIRST, 0)],
        "the first run, also of the track that lacks nothing"
    );
    let news = reads.all(Duration::ZERO);
    assert_eq!(arrived(&news, 1), (0..60).chain(70..130).collect::<Vec<_>>(), "what the copy holds");
    assert_numbered(&news);
    assert_eq!(gaps(&news, 1), HOLES, "what it lacks, each with its cause");
    assert_eq!((arrived(&news, 2).len(), gaps(&news, 2)), (40, vec![]), "the other track lacks nothing");
    let ends: Vec<u64> = news.iter().filter_map(|n| if let News::End(e) = n { Some(e.items.get()) } else { None }).collect();
    assert_eq!(ends.iter().max(), Some(&135), "the end counts the last hole: {ends:?}");

    let second = write_copy(news, &reads.inputs, &far);
    let id = track_def_id(&def);
    let (one, two) = (numbers(&near, first, id), numbers(&far, second, id));
    assert_eq!(two.source(), Some(FIRST), "the second copy names the first run");
    assert_eq!(two, one, "and holds the same numbers and causes");
}

#[test]
fn a_cause_that_no_feed_names_is_refused() {
    let store = memory();
    let def = instants(1, "events");
    let mut sink = sink(&store, &[&def]);
    let run = sink.writer().id();
    write(&mut sink, 1, 0..5);
    leave_out(&mut sink, 5..8, GapCause::Unknown(77));
    write(&mut sink, 1, 8..10);
    end(sink, 1);
    let mut reads = Reads::new(&store, vec![track(run, 1, &def)]);
    let mut cx = Context::from_waker(Waker::noop());
    let refused = loop {
        match reads.sender.poll_frame(&mut cx, Duration::ZERO) {
            Poll::Ready(Ok(Some(_))) => {}
            Poll::Ready(Err(e)) => break e,
            other => panic!("the feed goes on past it: {other:?}"),
        }
    };
    assert!(
        matches!(refused, SendError::Source(SourceError::UnknownCause(id)) if id == track_def_id(&def)),
        "by the track"
    );
}

#[test]
fn a_feed_goes_on_at_any_number_of_the_first_run() {
    let store = memory();
    let def = instants(1, "events");
    let run = copy_with_holes(&store, None);
    for asked in 0..=135 {
        let mut reads = Reads::new(&store, vec![track(run, 1, &def)]);
        // a side that holds the items before
        reads.inputs = vec![input_of(1, FIRST, asked)];
        reads.receiver = Receiver::new(Limits::DEFAULT);
        reads.receiver.begin_inputs(&reads.inputs);
        reads.begin.go_on = vec![Next {
            track: TrackNum::new(1),
            item: ItemNum::new(asked),
            known_to: None,
        }];
        reads.sender.begin(&reads.begin).expect("begins there");
        let news = reads.all(Duration::ZERO);
        let from = i64::try_from(asked).expect("small");
        let rest: Vec<i64> = (0..60).chain(70..130).filter(|i| *i >= from).collect();
        assert_eq!(arrived(&news, 1), rest, "the items from {asked} on");
        assert_numbered(&news);
        let left = HOLES.iter().filter(|(first, items, _)| first + items > asked);
        let left: Vec<_> = left
            .map(|(first, items, cause)| (asked.max(*first), first + items - asked.max(*first), *cause))
            .collect();
        assert_eq!(gaps(&news, 1), left, "and the rest of the holes from {asked} on");
    }
    let mut source = StoreSource::new(Arc::clone(&store), vec![track(run, 1, &def)], Pressure::Everything);
    let mut begin = Reads::new(&store, vec![track(run, 1, &def)]).begin;
    begin.go_on = vec![Next { track: TrackNum::new(1), item: ItemNum::new(136), known_to: None }];
    let refused = source.begin(&begin).expect_err("an item that no feed gave");
    let there = ItemNum::ZERO..ItemNum::new(135);
    assert!(
        matches!(&refused, SourceError::Position { there: t, .. } if *t == there),
        "by its numbers: {refused:?}"
    );
}

#[test]
fn a_copy_is_followed_under_the_first_numbers_while_it_is_written() {
    let store = memory();
    let def = instants(1, "events");
    let mut sink = sink(&store, &[&def]);
    write(&mut sink, 1, 0..20);
    leave_out(&mut sink, 20..25, GapCause::Removed);
    write(&mut sink, 1, 25..30);
    let mut reads = Reads::new(&store, vec![track(sink.writer().id(), 1, &def)]);
    assert_eq!(reads.inputs, vec![input_of(1, FIRST, 0)], "the list is there");
    let mut now = Duration::ZERO;
    let mut news = Vec::new();
    let mut take = |reads: &mut Reads| {
        news.extend(reads.all(now));
        now += DELAY_MAX;
        news.extend(reads.all(now));
    };
    take(&mut reads);
    // a second shift, and items that no chunk holds yet on both sides of it
    write(&mut sink, 1, 30..37);
    take(&mut reads);
    leave_out(&mut sink, 37..39, GapCause::SourceLost);
    leave_out(&mut sink, 39..40, GapCause::SourceLostUncounted);
    write(&mut sink, 1, 40..43);
    take(&mut reads);
    reads.resume();
    write(&mut sink, 1, 43..200);
    take(&mut reads);
    end(sink, 1);
    take(&mut reads);
    assert_numbered(&news);
    assert_eq!(arrived(&news, 1), (0..20).chain(25..37).chain(40..200).collect::<Vec<_>>(), "each item once");
    let expected = vec![
        (20, 5, GapCause::Removed),
        (37, 2, GapCause::SourceLost),
        (39, 1, GapCause::SourceLostUncounted),
    ];
    assert_eq!(gaps(&news, 1), expected, "each hole once");
}

#[test]
fn a_reader_far_behind_a_copy_is_told_of_items_and_holes() {
    let store = memory();
    let def = instants(1, "events");
    let mut sink = sink(&store, &[&def]);
    write(&mut sink, 1, 0..5);
    leave_out(&mut sink, 5..10, GapCause::Removed);
    write(&mut sink, 1, 10..12);
    let pressure = Pressure::RealTime { behind_max: Behind::Items(20) };
    let mut reads = Reads::with(&store, vec![track(sink.writer().id(), 1, &def)], pressure, Limits::DEFAULT);
    let mut news = reads.all(Duration::ZERO);
    news.extend(reads.all(DELAY_MAX));
    write(&mut sink, 1, 12..260);
    leave_out(&mut sink, 260..270, GapCause::Damaged);
    write(&mut sink, 1, 270..600);
    news.extend(reads.all(DELAY_MAX * 2));
    end(sink, 1);
    news.extend(reads.all(DELAY_MAX * 3));

    assert_numbered(&news);
    let gaps = gaps(&news, 1);
    assert!(gaps.contains(&(260, 10, GapCause::Damaged)), "the hole keeps its cause: {gaps:?}");
    assert!(gaps.iter().any(|(.., cause)| *cause == GapCause::FellBehind), "500 items behind, 20 allowed");
    let missed = gaps.iter().flat_map(|(first, items, _)| *first..first + items);
    let came = arrived(&news, 1).into_iter().map(|i| u64::try_from(i).expect("not negative"));
    let mut all: Vec<u64> = missed.chain(came).collect();
    all.sort_unstable();
    assert_eq!(all, (0..600).collect::<Vec<_>>(), "each number of the first run once");
}

#[test]
fn a_shift_that_comes_later_changes_no_number_already_given() {
    let store = memory();
    let def = instants(1, "events");
    let mut sink = sink(&store, &[&def]);
    let run = sink.writer().id();
    write(&mut sink, 1, 0..10);
    let mut reads = Reads::new(&store, vec![track(run, 1, &def)]);
    assert_eq!(reads.inputs, vec![input_of(1, FIRST, 0)], "the first run, before anything was left out");
    let mut news = reads.all(Duration::ZERO);
    news.extend(reads.all(DELAY_MAX));
    leave_out(&mut sink, 10..15, GapCause::Removed);
    write(&mut sink, 1, 15..30);
    end(sink, 1);
    reads.resume();
    news.extend(reads.all(DELAY_MAX));
    assert_numbered(&news);
    assert_eq!(arrived(&news, 1), (0..10).chain(15..30).collect::<Vec<_>>(), "each item once");
    assert_eq!(gaps(&news, 1), vec![(10, 5, GapCause::Removed)], "and the hole");
    let again = Reads::new(&store, vec![track(run, 1, &def)]);
    assert_eq!(again.inputs, reads.inputs, "a new source says the same");
}

#[test]
fn a_copy_that_began_later_begins_at_its_first_number() {
    let store = memory();
    let def = instants(1, "events");
    let mut sink = sink(&store, &[&def]);
    let run = sink.writer().id();
    let first = sink.begin_track(TrackNum::new(1), ItemNum::new(30)).expect("begins");
    assert_eq!(first, ItemNum::new(30), "it keeps the numbers");
    leave_out(&mut sink, 30..33, GapCause::Removed);
    write(&mut sink, 1, 33..50);
    end(sink, 1);
    let mut reads = Reads::new(&store, vec![track(run, 1, &def)]);
    assert_eq!(reads.inputs, vec![input_of(1, FIRST, 30)], "nothing says why those before lack");
    let news = reads.all(Duration::ZERO);
    assert_numbered(&news);
    assert_eq!(arrived(&news, 1), (33..50).collect::<Vec<_>>(), "what it holds");
    assert_eq!(gaps(&news, 1), vec![(30, 3, GapCause::Removed)], "and what has a cause");
}

/// `news` where the second batch of each track was lost on the way.
fn lose(news: Vec<News>) -> Vec<News> {
    let mut batches = std::collections::BTreeMap::new();
    let mut lost = |track: TrackNum, first_item: ItemNum, items: usize| {
        let count = batches.entry(track).or_insert(0);
        *count += 1;
        let items = u64::try_from(items).expect("small");
        (*count == 2).then_some(News::Gap(Gap { track, first_item, items, cause: GapCause::Damaged }))
    };
    news.into_iter()
        .map(|n| {
            let gap = match &n {
                News::Events(b) => lost(b.track, b.first_item, b.items.len()),
                News::Samples(b) => lost(b.track, b.first_item, b.len()),
                _ => None,
            };
            gap.unwrap_or(n)
        })
        .collect()
}

#[test]
fn samples_keep_their_times_and_numbers_through_two_copies() {
    let stores = [memory(), memory(), memory()];
    let mut writing = Writing::begin(&stores[0]);
    (0..12).for_each(|_| writing.step());
    writing.close(CloseAs::Closed);
    let ids = (writing.events, writing.iq);

    let mut reads = Reads::new(&stores[0], tracks(&writing));
    let first = write_copy(lose(reads.all(Duration::ZERO)), &reads.inputs, &stores[1]);
    let of_copy = tracks(&writing).into_iter().map(|t| StoreTrack { run: first, ..t }).collect();
    let mut reads = Reads::new(&stores[1], of_copy);
    assert_eq!(reads.inputs, vec![input_of(7, writing.run, 0), input_of(3, writing.run, 0)], "both lack a batch");
    let second = write_copy(reads.all(Duration::ZERO), &reads.inputs, &stores[2]);

    assert_ne!(held(&stores[1], first, ids), held(&stores[0], writing.run, ids), "the first copy lacks items");
    assert_eq!(
        held(&stores[2], second, ids),
        held(&stores[1], first, ids),
        "the second one no more, at the same times"
    );
    for id in [ids.0, ids.1] {
        let (one, two) = (numbers(&stores[1], first, id), numbers(&stores[2], second, id));
        assert_eq!(two.source(), Some(writing.run), "named by the first run");
        assert_eq!(two, one, "with the same numbers");
    }
}

#[test]
fn a_copy_of_a_modules_run_is_a_modules_run() {
    let store = memory();
    let def = instants(1, "events");
    let made = |sink: StoreSink| {
        let mut sink = sink;
        sink.define(&DescribeOwned::Clock(clock_to_tape(1, &clock(1, "host")))).expect("the clock");
        sink.define(&DescribeOwned::Track(def.clone())).expect("the track");
        write(&mut sink, 1, 0..3);
        let run = sink.writer().id();
        sink.close(FeedEnd::Finished).expect("closes");
        run
    };
    let module = made(StoreSink::for_module(begin(&store, "module"), &[]).expect("a sink"));
    let app = made(StoreSink::for_app(begin(&store, "app"), &[]).expect("a sink"));
    for (first, by_module) in [(module, true), (app, false)] {
        let (mut store, mut run) = (Arc::clone(&store), first);
        for _ in 0..2 {
            let track = StoreTrack {
                number: TrackNum::new(1),
                run,
                id: track_def_id(&def),
                first_item: ItemNum::ZERO,
                known_to: None,
            };
            let inputs = StoreSource::new(Arc::clone(&store), vec![track], Pressure::Everything)
                .inputs()
                .expect("the inputs");
            assert_eq!(inputs[0].by_module, by_module);
            let into = memory();
            run = write_copy(Reads::new(&store, vec![track]).all(Duration::ZERO), &inputs, &into);
            store = into;
            assert_eq!(store.described(run).expect("reads").by_module(), by_module);
        }
    }
}
