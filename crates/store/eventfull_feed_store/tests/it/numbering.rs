//! A track that came through a feed has one numbering for life, whoever reads it and when (FEED-5).

use std::ops::Range;
use std::sync::Arc;
use std::task::{Context, Poll, Waker};
use std::time::Duration;

use eventfull_core::RunId;
use eventfull_feed::{EventRef, News, ReadItems as _, Sender, WriteItems as _};
use eventfull_feed_api::{Gap, GapCause, HowOwned};
use eventfull_feed_store::{FeedEnd, StoreReader, StoreSink, StoreSource, StoreTrack};
use eventfull_store::describe::{clock_to_tape, track_def_id};
use eventfull_store::{MEMORY_BYTES_MIN, MemoryBound, Pressure, Store, StoreOptions};
use eventfull_time::Tick;
use ww_tape::{DescribeOwned, ItemNum, TrackNum};

use crate::feed::DELAY_MAX;
use crate::made::{begin, memory};
use crate::source::{Reads, clock, gaps, instants};

const TRACK: TrackNum = TrackNum::new(1);

/// A module's output into `store`, with track 1 defined and no item, and what a source sends of it.
fn output(store: &Store) -> (StoreSink, StoreTrack) {
    let mut sink = StoreSink::for_module(begin(store, "module"), &[]).expect("a sink");
    let def = instants(1, "events");
    sink.define(&DescribeOwned::Clock(clock_to_tape(1, &clock(1, "host")))).expect("the clock");
    sink.define(&DescribeOwned::Track(def.clone())).expect("the track");
    let track = StoreTrack {
        number: TRACK,
        run: sink.writer().id(),
        id: track_def_id(&def),
        first_item: ItemNum::ZERO,
        known_to: None,
    };
    (sink, track)
}

/// Writes items `items`, all at one tick, so that no order of times tells a repeat. The payload begins with the number,
/// and `more` follows.
fn write(sink: &mut StoreSink, items: Range<u64>, more: &[u8]) {
    for i in items {
        let payload = [&i.to_le_bytes(), more].concat();
        let item = EventRef {
            start: Tick(7),
            end: Tick(7),
            flags: 0,
            payload: &payload,
            relations: &[],
        };
        sink.push(TRACK, item).expect("an item");
    }
}

fn leave_out(sink: &mut StoreSink, items: Range<u64>) {
    let gap = Gap {
        track: TRACK,
        first_item: ItemNum::new(items.start),
        items: items.end - items.start,
        cause: GapCause::Damaged,
    };
    sink.gap(gap).expect("a gap");
}

fn end(mut sink: StoreSink) {
    sink.end(TRACK, &HowOwned::Finished).expect("ends");
    sink.close(FeedEnd::Finished).expect("closes");
}

/// The number that each event of `news` came under, checked against the one in its payload.
fn came(news: &[News]) -> Vec<u64> {
    let mut all = Vec::new();
    for n in news {
        if let News::Events(batch) = n {
            for (number, payload) in (batch.first_item.get()..).zip(batch.items.payloads()) {
                let written = payload.first_chunk().map(|b| u64::from_le_bytes(*b));
                assert_eq!(written, Some(number), "the number it was written under");
                all.push(number);
            }
        }
    }
    all
}

/// The run that the other side is told, and the first item.
fn told(reads: &Reads) -> (RunId, u64) {
    let input = reads.inputs[0];
    let run = RunId { record: input.run.record, nonce: input.run.nonce };
    (run, input.first_item.get())
}

/// Puts a new source of `track` in the place of the one that `reads` has, and goes on where its receiver is.
fn new_source(reads: &mut Reads, store: &Arc<Store>, track: StoreTrack) {
    let mut source = StoreSource::new(Arc::clone(store), vec![track], Pressure::Everything);
    reads.inputs = source.inputs().expect("the inputs");
    reads.sender = Sender::new(source);
    reads.resume();
}

#[test]
fn a_new_source_at_each_step_repeats_no_item_of_one_time() {
    let store = memory();
    let (mut sink, track) = output(&store);
    let mut reads = Reads::new(&store, vec![track]);
    let mut news = Vec::new();
    let mut now = Duration::ZERO;
    // the first shift comes after items were read, more after that
    for step in 0..5 {
        let from = step * 10;
        write(&mut sink, from..from + 7, &[]);
        news.extend(reads.all(now));
        now += DELAY_MAX;
        news.extend(reads.all(now));
        leave_out(&mut sink, from + 7..from + 10);
        new_source(&mut reads, &store, track);
        assert_eq!(told(&reads), (track.run, 0), "step {step}: one name, one numbering");
    }
    end(sink);
    news.extend(reads.all(now));
    assert_eq!(came(&news), (0..50).filter(|i| i % 10 < 7).collect::<Vec<_>>(), "each item once");
    let holes: Vec<_> = (0..5).map(|step| (step * 10 + 7, 3, GapCause::Damaged)).collect();
    assert_eq!(gaps(&news, 1), holes, "each hole once");
}

#[test]
fn an_output_attached_before_its_first_item_goes_on_where_it_begins() {
    let store = memory();
    let (mut sink, track) = output(&store);
    let mut reads = Reads::new(&store, vec![track]);
    assert_eq!(told(&reads), (track.run, 0), "nobody knows yet where it begins");
    let mut news = reads.all(Duration::ZERO);
    sink.begin_track(TRACK, ItemNum::new(30)).expect("begins");
    write(&mut sink, 30..40, &[]);
    news.extend(reads.all(DELAY_MAX));
    news.extend(reads.all(DELAY_MAX * 2));
    reads.resume();
    write(&mut sink, 40..200, &[]);
    end(sink);
    news.extend(reads.all(DELAY_MAX * 2));
    assert_eq!(came(&news), (30..200).collect::<Vec<_>>(), "each item under its number");
    assert_eq!(gaps(&news, 1), vec![(0, 30, GapCause::Removed)], "those that never come are named");
    let later = Reads::new(&store, vec![track]);
    assert_eq!(told(&later), (track.run, 30), "a source of today knows it");
}

#[test]
fn an_output_that_ends_without_an_item_ends_at_its_beginning() {
    let store = memory();
    let (sink, track) = output(&store);
    let mut reads = Reads::new(&store, vec![track]);
    let mut news = reads.all(Duration::ZERO);
    end(sink);
    news.extend(reads.all(Duration::ZERO));
    let ends: Vec<u64> = news.iter().filter_map(|n| if let News::End(e) = n { Some(e.items.get()) } else { None }).collect();
    assert_eq!((ends, gaps(&news, 1)), (vec![0], vec![]), "no item, and none missed");
}

#[test]
fn a_reader_in_the_same_program_gives_the_same_numbers() {
    let store = memory();
    let (mut sink, track) = output(&store);
    let mut reader = StoreReader::new(&store, &[track], Pressure::Everything).expect("begins");
    let mut news = Vec::new();
    let mut take = || {
        let mut cx = Context::from_waker(Waker::noop());
        while let Poll::Ready(Some(n)) = reader.poll_next(&mut cx).map(|n| n.expect("the store reads")) {
            news.push(n);
        }
    };
    take();
    sink.begin_track(TRACK, ItemNum::new(5)).expect("begins");
    write(&mut sink, 5..9, &[]);
    take();
    leave_out(&mut sink, 9..12);
    write(&mut sink, 12..100, &[]);
    take();
    end(sink);
    take();
    assert_eq!(came(&news), (5..9).chain(12..100).collect::<Vec<_>>(), "each item once");
    let holes = vec![(0, 5, GapCause::Removed), (9, 3, GapCause::Damaged)];
    assert_eq!(gaps(&news, 1), holes, "as over a feed");
}

/// Bytes that do not compress, others for each `seed`.
fn noise(seed: u64) -> Vec<u8> {
    let mut word = seed.wrapping_mul(0x9e37_79b9_7f4a_7c15) | 1;
    let words = (0..128).flat_map(|_| {
        word ^= word << 13;
        word ^= word >> 7;
        word ^= word << 17;
        word.to_le_bytes()
    });
    words.collect()
}

#[test]
fn a_long_output_that_lost_its_beginning_to_the_memory_limit_is_still_sent() {
    let bound = MemoryBound::dropping(MEMORY_BYTES_MIN);
    let store = Arc::new(Store::memory(StoreOptions::deterministic(), bound).expect("a memory store"));
    let (mut sink, track) = output(&store);
    write(&mut sink, 0..3, &[]);
    leave_out(&mut sink, 3..5);
    let count = 4000;
    for i in 5..count {
        // 1 KiB each, 4 MB in all
        write(&mut sink, i..i + 1, &noise(i));
    }
    end(sink);
    let mut reads = Reads::new(&store, vec![track]);
    assert_eq!(told(&reads), (track.run, 0), "as any track of such a store");
    let news = reads.all(Duration::ZERO);
    let came = came(&news);
    let first = *came.first().expect("some items are held");
    assert!(first > 5, "4 MB do not fit");
    assert_eq!(came, (first..count).collect::<Vec<_>>(), "the last ones came, each under its number");
    let mut next = 0;
    for (from, items, cause) in gaps(&news, 1) {
        assert_eq!((from, cause), (next, GapCause::MemoryLimit), "one gap after the other");
        next += items;
    }
    assert_eq!(next, first, "all before them are named");
}
