//! What a feed brings stands in the run: items, times, types, and which item a number of the feed is.

use std::collections::VecDeque;
use std::convert::Infallible;
use std::ops::Range;
use std::task::{Context, Poll, Waker};

use eventfull_core::{FeedStretchOwned, ItemRef, LeftOut, LeftOutCause, RunId, TrackId};
use eventfull_feed::{
    EventBatch, EventItems, EventRef, FeedWriter, FormError, LinkOptions, MemoryLink, News, Pump, PumpError, ReadItems, Receiver,
    WriteError, WriteItems as _, Wrong,
};
use eventfull_feed_api::{DefinePartOwned, FrameOwned, Gap, GapCause, HowOwned, Input, Late, Limits};
use eventfull_feed_store::{
    ClockRefused, FEED_DIMENSION, FeedEnd, FeedNumbers, ItemRefused, MODULE_CLOCKS_MAX, Missing, ORIGIN_ROWS_MAX, SinkError, StoreSink,
    StoredItem, TrackRefused,
};
use eventfull_look::{CRATE, LookOwned, RUN_LOOK_PATH, RunLookOwned, SNAPSHOT_API_HASH, SNAPSHOT_BUNDLE, VERSION};
use eventfull_store::describe::{clock_to_tape, segment_to_tape, track_def_id};
use eventfull_store::{MEMORY_BYTES_MIN, MemoryBound, Placed, Refused, Store, StoreError, StoreOptions};
use eventfull_time::{Clock, ClockKey, ClockMap, ClockOrigin, MapSegment, Rate, Tick};
use exact_units::{Bytes, Fixed};
use shrink_wrap::prelude::*;
use ww_tape::samples::Scalar;
use ww_tape::{
    ClockMapOwned, ClockNum, DescribeOwned, DimensionOwned, ElementDesc, Ends, EventsDef, GridDefOwned, ItemNum, ItemsOwned, Magnitude,
    Ratio64, RelationDefOwned, RelationIndex, RelationValues, Segment, SeriesGrid, TrackDefOwned, TrackKindOwned, TrackNum, TrackRepeat,
    TypeRefOwned,
};

use crate::made::{begin, memory};

/// Numbers in the feed, which the run gives otherwise.
const HOST: ClockNum = ClockNum::new(5);
const EVENTS: TrackNum = TrackNum::new(9);
const SERIES: TrackNum = TrackNum::new(4);
/// Ticks between two samples.
const PERIOD: i64 = 8;

/// The run the feed comes from.
const SOURCE: RunId = RunId { record: [3; 16], nonce: 41 };

fn clock(key: u64, name: &str) -> Clock {
    Clock::with_tick_resolution(ClockKey(key), ClockOrigin::Boot, Rate::new(Magnitude::pow10(9)), name.into()).expect("a clock")
}

fn events_def(owner: RunId) -> TrackDefOwned {
    TrackDefOwned {
        number: EVENTS,
        key: ww_tape::track_key(0xfeed, &[Segment::Name("events")]),
        clock: HOST,
        dimensions: vec![],
        items: ItemsOwned::Numbers { element: ElementDesc::of_scalar(Scalar::U8, 1), unit: None },
        label: "events".into(),
        repeat: TrackRepeat::Stream,
        kind: TrackKindOwned::Events(EventsDef { ends: Ends::Instants, flags: false }),
        owner: owner.to_tape().0,
        relations: vec![],
        defined_twice: false,
    }
}

fn series_def(owner: RunId) -> TrackDefOwned {
    TrackDefOwned {
        number: SERIES,
        key: ww_tape::track_key(0xfeed, &[Segment::Name("series")]),
        items: ItemsOwned::Numbers { element: ElementDesc::of_scalar(Scalar::I16, 1), unit: None },
        label: "series".into(),
        kind: TrackKindOwned::Series(GridDefOwned {
            channels: UNib32(2),
            period: Ratio64::new(8, 1).expect("a period"),
            scale: Magnitude::ONE,
            summaries: None,
            media: None,
            axes: vec![],
        }),
        ..events_def(owner)
    }
}

/// The runs that the tracks here come from, under numbers that no track has.
fn sources() -> [Input; 2] {
    [(SOURCE, 999), (RunId { nonce: 42, ..SOURCE }, 998)].map(|(run, number)| input_of(run, number))
}

fn input_of(run: RunId, number: u32) -> Input {
    Input {
        track: TrackNum::new(number),
        run: eventfull_feed_api::RunId { record: run.record, nonce: run.nonce },
        first_item: ItemNum::ZERO,
        by_module: false,
    }
}

/// A sink into a new run, with the clock of the tracks defined.
fn sink(store: &Store, name: &str) -> (RunId, StoreSink) {
    let mut sink = StoreSink::for_app(begin(store, name), &sources()).expect("a sink");
    define_host(&mut sink);
    (sink.writer().id(), sink)
}

fn define_host(sink: &mut StoreSink) {
    sink.define(&DescribeOwned::Clock(clock_to_tape(HOST.get(), &clock(1, "host")))).expect("the clock");
}

fn define(sink: &mut StoreSink, def: &TrackDefOwned) {
    sink.define(&DescribeOwned::Track(def.clone())).expect("the track");
}

/// An item of the feed, which names itself and the item 7 before it, at 10 ticks a number.
fn push_named(sink: &mut StoreSink, items: Range<u64>) {
    for n in items {
        let payload = [n.to_le_bytes(), n.saturating_sub(7).to_le_bytes()].concat();
        push(sink, EVENTS, tick(n), &payload, &[]).expect("an item");
    }
}

fn tick(item: u64) -> i64 {
    i64::try_from(item).expect("small") * 10
}

fn push(sink: &mut StoreSink, track: TrackNum, at: i64, payload: &[u8], relations: &[u64]) -> Result<(), SinkError> {
    let item = EventRef { start: Tick(at), end: Tick(at), flags: 0, payload, relations };
    sink.push(track, item)
}

fn gap(track: TrackNum, left_out: Range<u64>) -> Gap {
    Gap {
        track,
        first_item: ItemNum::new(left_out.start),
        items: left_out.end - left_out.start,
        cause: GapCause::MemoryLimit,
    }
}

/// Every event of a track: its tick and its payload.
fn events(store: &Store, run: RunId, track: TrackId) -> Vec<(i64, Vec<u8>)> {
    let reader = store.read_run(run).expect("a run to read");
    let read = reader.chain_of(track).items(track, None).expect("events");
    assert!(read.stopped.is_none(), "every event reads");
    read.items.into_iter().map(|i| (i.start, i.payload)).collect()
}

/// The values of the first relation of each item.
fn values(store: &Store, run: RunId, track: TrackId) -> Vec<u64> {
    let held = store.read_relations(run).expect("a run to read");
    let relations = held.relations(track).expect("relations");
    (0..)
        .map_while(|n| relations.name(Placed::Run(n)))
        .map(|name| relations.value(&name, 0).expect("reads").expect("a value"))
        .collect()
}

fn numbers_of(payload: &[u8]) -> [u64; 2] {
    let number = |at: usize| u64::from_le_bytes(payload[at..at + 8].try_into().expect("8 bytes"));
    [number(0), number(8)]
}

/// The lists of numbers a run holds.
fn lists(store: &Store, run: RunId) -> Vec<TrackDefOwned> {
    let described = store.described(run).expect("described");
    let is_list = |d: &&TrackDefOwned| d.dimensions.iter().any(|d| d.name == FEED_DIMENSION);
    described.tracks.values().filter(is_list).cloned().collect()
}

fn find(numbers: &FeedNumbers, item: u64) -> StoredItem {
    numbers.stored_item(ItemNum::new(item))
}

fn find_now(sink: &StoreSink, track: TrackNum, item: u64) -> StoredItem {
    sink.stored_item(track, ItemNum::new(item)).expect("a track of the sink")
}

fn here(item: u64) -> StoredItem {
    StoredItem::Here(ItemNum::new(item))
}

/// Checks that each number in the payloads of the run leads to the item of that number, or to none if it was left out.
fn assert_names_lead_to_items(held: &[(i64, Vec<u8>)], find: impl Fn(u64) -> StoredItem, left_out: impl Fn(u64) -> bool) {
    for (_, payload) in held {
        for number in numbers_of(payload) {
            if left_out(number) {
                assert_eq!(find(number), StoredItem::LeftOut, "item {number} was left out");
                continue;
            }
            let at = find(number).item().unwrap_or_else(|| panic!("item {number} is held"));
            let (_, found) = &held[usize::try_from(at.get()).expect("small")];
            assert_eq!(numbers_of(found)[0], number, "the item that the number leads to");
        }
    }
}

/// Checks that the run holds one list of numbers with one shift after its first item: ten items left out before item 70,
/// held as item 60.
fn assert_one_shift(store: &Store, run: RunId, id: TrackId) {
    let [list] = lists(store, run).try_into().expect("one list of numbers");
    let kept = events(store, run, track_def_id(&list));
    let starts: Vec<i64> = kept.iter().map(|(at, _)| *at).collect();
    assert_eq!(starts, [0, 700], "the first item, and the one after the gap");
    let [first, shift] = [0, 1].map(|n: usize| FeedStretchOwned::from_ww_bytes_owned(&kept[n].1).expect("a stretch"));
    let item = |ordinal| ItemRef { run: SOURCE, track: id, ordinal };
    assert_eq!((first.item, first.left_out), (item(0), vec![]), "nothing lacks before the first");
    assert_eq!(shift.item, item(70), "the item in the run it came from");
    assert_eq!(shift.left_out, [LeftOut { cause: LeftOutCause::MemoryLimit, items: 10 }], "what lacks before it");
    assert_eq!(values(store, run, track_def_id(&list)), [0, 60], "and their numbers here");
}

#[test]
fn payloads_that_name_items_lead_to_them_after_a_gap() {
    let store = memory();
    let (run, mut sink) = sink(&store, "copy");
    let def = events_def(SOURCE);
    let id = track_def_id(&def);
    define(&mut sink, &def);
    push_named(&mut sink, 0..60);
    sink.gap(gap(EVENTS, 60..70)).expect("a gap");
    push_named(&mut sink, 70..130);
    let expected = [
        (59, here(59)),
        (60, StoredItem::LeftOut),
        (69, StoredItem::LeftOut),
        (70, here(60)),
        (129, here(119)),
    ];
    for (item, stored) in expected {
        assert_eq!(find_now(&sink, EVENTS, item), stored, "item {item}, from the sink");
    }
    assert_eq!(find_now(&sink, EVENTS, 130), StoredItem::Ahead, "it has not come");
    let meanwhile = FeedNumbers::read(&store, run, id).expect("the numbers read");
    let found = [59, 65, 70].map(|n| find(&meanwhile, n));
    assert_eq!(found, [here(59), StoredItem::LeftOut, here(60)], "from the run while it is written");
    sink.end(EVENTS, &HowOwned::Finished).expect("ends");
    sink.close(FeedEnd::Finished).expect("closes");
    let held = events(&store, run, id);
    assert_eq!(held.len(), 120, "what the feed brought");
    let numbers = FeedNumbers::read(&store, run, id).expect("the numbers read");
    assert_eq!(numbers.source(), Some(SOURCE), "whose numbers they are");
    for (item, stored) in expected {
        assert_eq!(find(&numbers, item), stored, "item {item}, from the run");
    }
    assert_eq!(find(&numbers, 130), StoredItem::Ahead, "past the last item");
    assert_names_lead_to_items(&held, |n| find(&numbers, n), |n| (60..70).contains(&n));
    let gaps = store.gaps(run, id);
    assert_eq!(gaps.len(), 1, "one hole in time: {gaps:?}");
    assert_eq!(gaps[0].end(), Tick(700), "up to the item after it");
    assert_one_shift(&store, run, id);
}

fn missing(before: u64, items: Range<u64>, why: &[(LeftOutCause, u64)]) -> Missing {
    Missing {
        before: ItemNum::new(before),
        first_item: ItemNum::new(items.start),
        items: items.end - items.start,
        left_out: why.iter().map(|(cause, items)| LeftOut { cause: *cause, items: *items }).collect(),
    }
}

fn gap_for(cause: GapCause, left_out: Range<u64>) -> Gap {
    Gap { cause, ..gap(EVENTS, left_out) }
}

#[test]
fn the_run_says_why_items_lack_between_two_others() {
    let store = memory();
    let (run, mut sink) = sink(&store, "copy");
    let def = events_def(SOURCE);
    define(&mut sink, &def);
    push_named(&mut sink, 0..10);
    // one hole of two causes, the first of them in two gaps
    sink.gap(gap_for(GapCause::FellBehind, 10..12)).expect("a gap");
    sink.gap(gap_for(GapCause::FellBehind, 12..15)).expect("a gap");
    sink.gap(gap_for(GapCause::Damaged, 15..16)).expect("a gap");
    push_named(&mut sink, 16..20);
    sink.gap(gap_for(GapCause::Removed, 20..27)).expect("a gap");
    push_named(&mut sink, 27..28);
    sink.gap(gap_for(GapCause::TooLarge, 28..30)).expect("a gap");
    sink.gap(gap_for(GapCause::SourceLost, 30..34)).expect("a gap");
    // two losses, each of a number of items that nobody knows
    sink.gap(gap_for(GapCause::SourceLostUncounted, 34..35)).expect("a gap");
    sink.gap(gap_for(GapCause::SourceLostUncounted, 35..36)).expect("a gap");
    sink.end(EVENTS, &HowOwned::Finished).expect("ends");
    sink.close(FeedEnd::Finished).expect("closes");
    let numbers = FeedNumbers::read(&store, run, track_def_id(&def)).expect("the numbers read");
    let expected = [
        missing(10, 10..16, &[(LeftOutCause::FellBehind, 5), (LeftOutCause::Damaged, 1)]),
        missing(14, 20..27, &[(LeftOutCause::Removed, 7)]),
        missing(
            15,
            28..36,
            &[
                (LeftOutCause::TooLarge, 2),
                (LeftOutCause::SourceLost, 4),
                (LeftOutCause::SourceLostUncounted, 2),
            ],
        ),
    ];
    assert_eq!(numbers.missing(), expected, "each hole with its causes in order, the one at the end too");
    assert_eq!(numbers.missing_before(ItemNum::new(10)), Some(&expected[0]), "between items 9 and 10");
    assert_eq!(numbers.missing_before(ItemNum::new(11)), None, "nothing lacks between 10 and 11");
}

/// Gaps of one item from `first` on, each of another cause than the one before.
fn changing_gaps(sink: &mut StoreSink, items: Range<u64>) -> Result<(), SinkError> {
    for n in items {
        let cause = if n % 2 == 0 { GapCause::Removed } else { GapCause::Damaged };
        sink.gap(gap_for(cause, n..n + 1))?;
    }
    Ok(())
}

#[test]
fn a_hole_of_very_many_causes_reads_as_one() {
    let store = memory();
    let (run, mut sink) = sink(&store, "copy");
    let def = events_def(SOURCE);
    let id = track_def_id(&def);
    define(&mut sink, &def);
    push_named(&mut sink, 0..3);
    changing_gaps(&mut sink, 3..703).expect("gaps");
    push_named(&mut sink, 703..705);
    assert_eq!(find_now(&sink, EVENTS, 400), StoredItem::LeftOut, "in the middle of the hole");
    sink.end(EVENTS, &HowOwned::Finished).expect("ends");
    sink.close(FeedEnd::Finished).expect("closes");
    let numbers = FeedNumbers::read(&store, run, id).expect("the numbers read");
    let [hole] = numbers.missing() else {
        panic!("one hole: {:?}", numbers.missing())
    };
    assert_eq!((hole.before.get(), hole.first_item.get(), hole.items), (3, 3, 700), "where it is");
    assert_eq!(hole.left_out.len(), 700, "no cause is lost");
    assert!(hole.left_out.windows(2).all(|w| w[0].cause != w[1].cause), "in their order");
    let found = [2, 3, 400, 702, 703, 704].map(|n| find(&numbers, n));
    let out = StoredItem::LeftOut;
    assert_eq!(found, [here(2), out, out, out, here(3), here(4)], "the numbers on both sides");
    let [list] = lists(&store, run).try_into().expect("one list of numbers");
    assert_eq!(
        events(&store, run, track_def_id(&list)).len(),
        4,
        "the first item, and no item of the list holds all causes"
    );
    let reader = store.read_run(run).expect("a run to read");
    let list = track_def_id(&list);
    let chunks = reader.chain_of(list).chunks(list).expect("chunks");
    assert_eq!(chunks.len(), 2, "what is told of one hole is written at once");
}

#[test]
fn a_track_interrupted_too_often_is_refused_and_what_came_reads() {
    // SHIFTS_MAX, which is no part of the interface
    const TOLD: u64 = 65_536;
    let store = memory();
    let (run, mut sink) = sink(&store, "copy");
    let def = events_def(SOURCE);
    define(&mut sink, &def);
    push_named(&mut sink, 0..1);
    changing_gaps(&mut sink, 1..1 + TOLD).expect("as many as a list holds");
    let refused = changing_gaps(&mut sink, 1 + TOLD..2 + TOLD);
    assert!(
        matches!(refused, Err(SinkError::Item { track: EVENTS, item, why: ItemRefused::Shifts }) if item.get() == 1 + TOLD),
        "one more: {refused:?}"
    );
    sink.close(FeedEnd::Stopped { why: "too many gaps" }).expect("closes");
    let numbers = FeedNumbers::read(&store, run, track_def_id(&def)).expect("a sink never writes a list that does not read");
    let [hole] = numbers.missing() else {
        panic!("one hole: {} of them", numbers.missing().len())
    };
    assert_eq!((hole.first_item.get(), hole.items), (1, TOLD), "all that was taken");
}

#[test]
fn very_many_causes_before_any_time_are_refused() {
    let store = memory();
    let (_, mut sink) = sink(&store, "copy");
    define(&mut sink, &events_def(SOURCE));
    let refused = changing_gaps(&mut sink, 0..300);
    assert!(
        matches!(refused, Err(SinkError::Item { track: EVENTS, item, why: ItemRefused::Shifts }) if item.get() == 256),
        "256 are held at most: {refused:?}"
    );
}

#[test]
fn without_a_shift_the_numbers_are_equal_and_the_source_is_known() {
    let store = memory();
    let (run, mut sink) = sink(&store, "copy");
    let def = events_def(SOURCE);
    define(&mut sink, &def);
    push_named(&mut sink, 0..5);
    sink.end(EVENTS, &HowOwned::Finished).expect("ends");
    sink.close(FeedEnd::Finished).expect("closes");
    let [list] = lists(&store, run).try_into().expect("one list of numbers");
    assert_eq!(values(&store, run, track_def_id(&list)), [0], "it says where the first item is, and nothing more");
    let numbers = FeedNumbers::read(&store, run, track_def_id(&def)).expect("the numbers read");
    assert_eq!((find(&numbers, 4), find(&numbers, 5)), (here(4), StoredItem::Ahead), "as in the feed");
    assert_eq!((numbers.source(), numbers.missing()), (Some(SOURCE), &[][..]), "the run it came from, whole");
}

#[test]
fn a_reader_with_an_older_view_keeps_the_numbers_of_that_view() {
    let store = memory();
    let (run, mut sink) = sink(&store, "copy");
    let def = events_def(SOURCE);
    let id = track_def_id(&def);
    define(&mut sink, &def);
    // a chunk holds 50 items at most: the first ones are sealed
    push_named(&mut sink, 0..60);
    let before = store.read_relations(run).expect("a run to read");
    sink.gap(gap(EVENTS, 60..70)).expect("the first shift");
    push_named(&mut sink, 70..130);
    let numbers = FeedNumbers::of_held(&before, id).expect("the older view reads");
    assert_eq!((find(&numbers, 9), find(&numbers, 70)), (here(9), StoredItem::Ahead), "no shift up to its end");
    let numbers = FeedNumbers::read(&store, run, id).expect("the numbers read");
    assert_eq!((find(&numbers, 65), find(&numbers, 70)), (StoredItem::LeftOut, here(60)), "a new view has it");
}

#[test]
fn stored_items_lead_back_to_their_numbers_in_the_feed() {
    let store = memory();
    let (run, mut sink) = sink(&store, "copy");
    let def = events_def(SOURCE);
    define(&mut sink, &def);
    push_named(&mut sink, 0..10);
    sink.gap(gap(EVENTS, 10..15)).expect("a gap");
    push_named(&mut sink, 15..20);
    sink.gap(gap(EVENTS, 20..24)).expect("a gap");
    sink.end(EVENTS, &HowOwned::Finished).expect("ends");
    sink.close(FeedEnd::Finished).expect("closes");
    let numbers = FeedNumbers::read(&store, run, track_def_id(&def)).expect("the numbers read");
    let back = [0, 9, 10, 14, 15, 16].map(|n| numbers.feed_item(ItemNum::new(n)).map(ItemNum::get));
    assert_eq!(back, [Some(0), Some(9), Some(15), Some(19), Some(24), None], "the number after the last one too");
}

/// 4 KiB that no codec makes smaller, others for each `seed` (splitmix64).
fn noise(seed: u64) -> Vec<u8> {
    let word = |i: u64| {
        let z = (seed * 512 + i).wrapping_add(1).wrapping_mul(0x9e37_79b9_7f4a_7c15);
        let z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        let z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        z ^ (z >> 31)
    };
    (0..512).flat_map(|i| word(i).to_le_bytes()).collect()
}

#[test]
fn numbers_go_on_in_each_piece_and_dropped_ones_are_not_guessed() {
    const ITEMS_MAX: u64 = 4_000;
    let store = Store::memory(StoreOptions::deterministic(), MemoryBound::dropping(MEMORY_BYTES_MIN)).expect("a memory store");
    let (run, mut sink) = sink(&store, "copy");
    let def = events_def(SOURCE);
    let id = track_def_id(&def);
    define(&mut sink, &def);
    push_named(&mut sink, 0..3);
    sink.gap(gap(EVENTS, 3..5)).expect("the only shift, in the oldest piece");
    let dropped = || store.memory_held().expect("in memory").expect("held").dropped_pieces;
    let mut next = 5;
    while dropped() < 3 {
        assert!(next < ITEMS_MAX, "the limit never dropped a piece");
        push(&mut sink, EVENTS, tick(next), &noise(next), &[]).expect("an item");
        next += 1;
    }
    let numbers = FeedNumbers::read(&store, run, id).expect("the numbers read");
    let last_sealed = next - 60;
    let found = [0, 4, 5].map(|n| find(&numbers, n));
    assert_eq!(found, [StoredItem::Forgotten; 3], "nothing says any more that item 5 is shifted by 2");
    assert_eq!(find(&numbers, last_sealed), here(last_sealed - 2), "a piece that is held says it again");
    let back = numbers.feed_item(ItemNum::new(last_sealed - 2));
    assert_eq!(back, Some(ItemNum::new(last_sealed)), "and the other way");
    assert_eq!((numbers.source(), numbers.missing()), (Some(SOURCE), &[][..]), "said again, nothing lacks twice");
    assert_eq!(find_now(&sink, EVENTS, last_sealed), here(last_sealed - 2), "the sink still knows");
}

#[test]
fn a_feed_that_starts_later_shifts_from_its_first_item() {
    let store = memory();
    let of = eventfull_feed_api::RunId { record: SOURCE.record, nonce: SOURCE.nonce };
    let input = Input {
        track: EVENTS,
        run: of,
        first_item: ItemNum::new(100),
        by_module: false,
    };
    let mut sink = StoreSink::for_app(begin(&store, "copy"), &[input]).expect("a sink");
    define_host(&mut sink);
    let run = sink.writer().id();
    // the input says the run, whatever the definition does
    let def = events_def(RunId { record: [0; 16], nonce: 0 });
    define(&mut sink, &def);
    push_named(&mut sink, 100..103);
    assert_eq!(find_now(&sink, EVENTS, 99), StoredItem::LeftOut, "never a neighbour");
    sink.end(EVENTS, &HowOwned::Finished).expect("ends");
    sink.close(FeedEnd::Finished).expect("closes");
    let numbers = FeedNumbers::read(&store, run, track_def_id(&def)).expect("the numbers read");
    let found: Vec<_> = [0, 99, 100, 102, 103].into_iter().map(|n| find(&numbers, n)).collect();
    assert_eq!(
        found,
        [StoredItem::LeftOut, StoredItem::LeftOut, here(0), here(2), StoredItem::Ahead],
        "it starts at 100"
    );
    assert_eq!(numbers.source(), Some(SOURCE), "the run of the input");
    assert_eq!(numbers.missing(), [missing(0, 0..100, &[])], "nobody left out those before the start");
}

#[test]
fn items_left_out_at_the_end_are_told_from_items_not_come() {
    let store = memory();
    let (run, mut sink) = sink(&store, "copy");
    let def = events_def(SOURCE);
    let id = track_def_id(&def);
    define(&mut sink, &def);
    push_named(&mut sink, 0..5);
    // two gaps in a row are one
    sink.gap(gap(EVENTS, 5..7)).expect("a gap");
    sink.gap(gap(EVENTS, 7..9)).expect("a gap");
    sink.mark(EVENTS, Tick(100)).expect("a mark");
    sink.end(EVENTS, &HowOwned::Finished).expect("ends");
    sink.close(FeedEnd::Finished).expect("closes");
    let numbers = FeedNumbers::read(&store, run, id).expect("the numbers read");
    let found: Vec<_> = [4, 5, 8, 9].into_iter().map(|n| find(&numbers, n)).collect();
    assert_eq!(found, [here(4), StoredItem::LeftOut, StoredItem::LeftOut, StoredItem::Ahead], "4 items lack");
    let expected = missing(5, 5..9, &[(LeftOutCause::MemoryLimit, 4)]);
    assert_eq!(numbers.missing_before(ItemNum::new(5)), Some(&expected), "after the last item, with the cause");
    let gaps = store.gaps(run, id);
    assert_eq!(gaps.last().map(|g| g.end()), Some(Tick(100)), "a hole up to the mark: {gaps:?}");
}

#[test]
fn a_feed_cut_after_a_gap_keeps_the_shift() {
    let store = memory();
    let (run, mut sink) = sink(&store, "copy");
    let def = events_def(SOURCE);
    define(&mut sink, &def);
    push_named(&mut sink, 0..5);
    sink.gap(gap(EVENTS, 5..9)).expect("a gap");
    sink.close(FeedEnd::Finished).expect("closes");
    let numbers = FeedNumbers::read(&store, run, track_def_id(&def)).expect("the numbers read");
    assert_eq!(
        (find(&numbers, 8), find(&numbers, 9)),
        (StoredItem::LeftOut, StoredItem::Ahead),
        "left out, not to come"
    );
}

#[test]
fn a_copy_of_a_copy_keeps_the_numbers_of_the_run_before_it() {
    let (near, far) = (memory(), memory());
    let def = events_def(SOURCE);
    let id = track_def_id(&def);
    let (first, mut one) = sink(&near, "first");
    define(&mut one, &def);
    push_named(&mut one, 0..10);
    one.gap(gap(EVENTS, 10..15)).expect("a gap");
    push_named(&mut one, 15..40);
    one.end(EVENTS, &HowOwned::Finished).expect("ends");
    one.close(FeedEnd::Finished).expect("closes");
    let mut two = StoreSink::for_app(begin(&far, "second"), &[input_of(first, 999)]).expect("a sink");
    define_host(&mut two);
    let second = two.writer().id();
    define(&mut two, &events_def(first));
    // items 20 to 25 of the first copy are 25 to 30 of the source
    for (n, (at, payload)) in (0..).zip(events(&near, first, id)) {
        match n {
            20 => two.gap(gap(EVENTS, 20..25)).expect("a gap"),
            21..25 => {}
            _ => push(&mut two, EVENTS, at, &payload, &[]).expect("an item"),
        }
    }
    two.end(EVENTS, &HowOwned::Finished).expect("ends");
    two.close(FeedEnd::Finished).expect("closes");
    let to_first = FeedNumbers::read(&near, first, id).expect("the numbers of the source");
    let to_second = FeedNumbers::read(&far, second, id).expect("the numbers of the first copy");
    assert_eq!((to_first.source(), to_second.source()), (Some(SOURCE), Some(first)), "whose numbers they are");
    let both = |n: u64| match to_first.stored_item(ItemNum::new(n)) {
        StoredItem::Here(item) => to_second.stored_item(item),
        other => other,
    };
    let held = events(&far, second, id);
    assert_eq!(held.len(), 30, "40 items without 10");
    assert_names_lead_to_items(&held, both, |n| (10..15).contains(&n) || (25..30).contains(&n));
    for n in (10..15).chain(25..30) {
        assert_eq!(both(n), StoredItem::LeftOut, "item {n} of the source was left out on the way");
    }
}

#[test]
fn a_crash_leaves_no_item_whose_number_is_unknown() {
    let folder = tempfile::tempdir().expect("a folder");
    let path = folder.path().join("p.wwt");
    let def = events_def(SOURCE);
    let id = track_def_id(&def);
    let store = Store::open(&path, StoreOptions::deterministic()).expect("a project file");
    let (run, mut sink) = sink(&store, "copy");
    define(&mut sink, &def);
    push_named(&mut sink, 0..60);
    sink.gap(gap(EVENTS, 60..70)).expect("a gap");
    push_named(&mut sink, 70..200);
    // the writer is gone without a close
    drop(sink);
    drop(store);
    let store = Store::open(&path, StoreOptions::deterministic()).expect("opens again");
    let state = store.project().state();
    assert!(state.runs.get(&run).is_some_and(|r| r.recovered), "the open recovered the run");
    let held = events(&store, run, id);
    assert!(held.len() > 60, "items after the gap are among the {} held", held.len());
    let numbers = FeedNumbers::read(&store, run, id).expect("the numbers read");
    assert_names_lead_to_items(&held, |n| find(&numbers, n), |n| (60..70).contains(&n));
    assert_eq!(find(&numbers, 65), StoredItem::LeftOut, "the gap is known");
}

#[test]
fn samples_keep_their_numbers_and_times_over_a_gap() {
    let store = memory();
    let (run, mut sink) = sink(&store, "copy");
    let def = series_def(SOURCE);
    let id = track_def_id(&def);
    define(&mut sink, &def);
    let before: Vec<i16> = (0..20).collect();
    let after: Vec<i16> = (100..112).collect();
    sink.start_samples(SERIES, SeriesGrid::start(0, 400, Magnitude::ONE)).expect("starts");
    sink.push_samples(SERIES, &before).expect("10 samples of 2 channels");
    sink.gap(gap(SERIES, 10..14)).expect("a gap");
    sink.start_samples(SERIES, SeriesGrid::start(14, 400 + 14 * PERIOD, Magnitude::ONE))
        .expect("starts again");
    sink.push_samples(SERIES, &after).expect("6 samples of 2 channels");
    assert_eq!(find_now(&sink, SERIES, 13), StoredItem::LeftOut, "samples count as the channels together");
    assert_eq!(find_now(&sink, SERIES, 14), here(10), "the first after the gap");
    assert_eq!(find_now(&sink, SERIES, 20), StoredItem::Ahead, "it has not come");
    sink.end(SERIES, &HowOwned::Finished).expect("ends");
    sink.close(FeedEnd::Finished).expect("closes");
    let numbers = FeedNumbers::read(&store, run, id).expect("the numbers read");
    let found: Vec<_> = [9, 10, 13, 14, 19, 20].into_iter().map(|n| find(&numbers, n)).collect();
    let expected = [
        here(9),
        StoredItem::LeftOut,
        StoredItem::LeftOut,
        here(10),
        here(15),
        StoredItem::Ahead,
    ];
    assert_eq!(found, expected, "from the run");
    let reader = store.read_run(run).expect("a run to read");
    let samples = reader.chain_of(id).samples::<i16>(id, None).expect("samples");
    let read: Vec<i16> = samples.runs.into_iter().flat_map(|r| r.values).collect();
    assert_eq!(read, [before, after].concat(), "every number, in order");
    let chunks = reader.chain_of(id).chunks(id).expect("chunks");
    let times: Vec<_> = chunks.iter().map(|c| (c.first_item, c.first_tick, c.last_tick)).collect();
    let expected = [(0, 400, 400 + 9 * PERIOD), (10, 400 + 14 * PERIOD, 400 + 19 * PERIOD)];
    assert_eq!(times, expected, "each stretch at its time");
}

#[test]
fn another_scale_without_a_break_in_time_goes_on() {
    let store = memory();
    let (run, mut sink) = sink(&store, "copy");
    let def = series_def(SOURCE);
    let id = track_def_id(&def);
    define(&mut sink, &def);
    sink.start_samples(SERIES, SeriesGrid::start(0, 0, Magnitude::ONE)).expect("starts");
    sink.push_samples(SERIES, &[1i16, 2, 3, 4]).expect("2 samples");
    sink.start_samples(SERIES, SeriesGrid::start(0, 0, Magnitude::pow10(-3)))
        .expect("the next tick, another scale");
    sink.push_samples(SERIES, &[5i16, 6]).expect("a sample");
    sink.end(SERIES, &HowOwned::Finished).expect("ends");
    sink.close(FeedEnd::Finished).expect("closes");
    let reader = store.read_run(run).expect("a run to read");
    let chunks = reader.chain_of(id).chunks(id).expect("chunks");
    let read: Vec<_> = chunks.iter().map(|c| (c.first_item, c.first_tick)).collect();
    assert_eq!(read, [(0, 0), (2, 2 * PERIOD)], "at the time that follows");
    assert!(chunks.last().is_some_and(|c| c.grid_start), "with a scale of its own");
    let numbers = FeedNumbers::read(&store, run, id).expect("the numbers read");
    assert_eq!(numbers.missing(), [], "no item was left out");
}

/// The series track with a period of `num` / `den` ticks.
fn series_of(num: u64, den: u64) -> TrackDefOwned {
    let mut def = series_def(SOURCE);
    if let TrackKindOwned::Series(grid) = &mut def.kind {
        grid.period = Ratio64::new(num, den).expect("a period");
    }
    def
}

/// Each chunk of a series track: its first item, its first tick, its last tick.
fn chunk_times(store: &Store, run: RunId, id: TrackId) -> Vec<(u64, i64, i64)> {
    let reader = store.read_run(run).expect("a run to read");
    let chunks = reader.chain_of(id).chunks(id).expect("chunks");
    chunks.iter().map(|c| (c.first_item, c.first_tick, c.last_tick)).collect()
}

#[test]
fn a_copy_that_starts_within_a_period_is_less_than_a_tick_early() {
    let store = memory();
    let (run, mut sink) = sink(&store, "copy");
    let def = series_of(3, 2);
    define(&mut sink, &def);
    sink.begin_track(SERIES, ItemNum::new(1)).expect("begins");
    sink.start_samples(SERIES, SeriesGrid::start(0, 0, Magnitude::ONE)).expect("starts");
    sink.push_samples(SERIES, &[0i16; 8]).expect("4 samples");
    sink.mark(SERIES, Tick(100)).expect("a mark");
    assert_eq!(
        store.covered(run, ClockKey(1)),
        Some(Tick(99)),
        "a sample at the mark in the feed can lie a tick before it here"
    );
    sink.end(SERIES, &HowOwned::Finished).expect("ends");
    sink.close(FeedEnd::Finished).expect("closes");
    // 1, 3, 4, 6 in the feed
    assert_eq!(chunk_times(&store, run, track_def_id(&def)), [(0, 1, 5)], "1, 2, 4, 5 here");
}

#[test]
fn times_of_a_broken_period_never_drift_over_scales_and_gaps() {
    // the second is 44.1 kHz on nanoseconds
    for (num, den) in [(3, 2), (10_000_000, 441)] {
        let store = memory();
        let (run, mut sink) = sink(&store, "copy");
        let def = series_of(num, den);
        let period = Ratio64::new(num, den).expect("a period");
        define(&mut sink, &def);
        let grid = |exponent| SeriesGrid::start(0, 0, Magnitude::pow10(exponent));
        // the first item in the feed of each stretch of 11 samples, and what is left out before it
        let stretches = [(0, 0), (11, 0), (22, 0), (38, 5), (49, 0), (65, 5), (76, 0)];
        for (n, (first, left_out)) in (0..).zip(stretches) {
            if left_out > 0 {
                sink.gap(gap(SERIES, first - left_out..first)).expect("a gap");
            }
            sink.start_samples(SERIES, grid(-(n % 2))).expect("another scale each time");
            sink.push_samples(SERIES, &[1i16; 22]).expect("11 samples");
        }
        sink.end(SERIES, &HowOwned::Finished).expect("ends");
        sink.close(FeedEnd::Finished).expect("closes");
        let times = chunk_times(&store, run, track_def_id(&def));
        assert_eq!(times.len(), stretches.len(), "a chunk for each scale, period {num}/{den}");
        for ((first, _), (_, from, to)) in stretches.into_iter().zip(times) {
            for (item, here) in [(first, from), (first + 10, to)] {
                let there = grid(0).tick(period, ItemNum::new(item)).expect("a tick");
                assert!(
                    here == there || here + 1 == there,
                    "item {item}, period {num}/{den}: {here} here, {there} in the feed"
                );
            }
        }
    }
}

#[test]
fn samples_without_a_grid_are_refused() {
    let store = memory();
    let (_, mut sink) = sink(&store, "copy");
    define(&mut sink, &series_def(SOURCE));
    let refused_at = |refused: Result<(), SinkError>, at: u64| {
        assert!(
            matches!(refused, Err(SinkError::Item { track: SERIES, item, why: ItemRefused::NoGrid }) if item.get() == at),
            "nobody said the time of item {at}: {refused:?}"
        );
    };
    refused_at(sink.push_samples(SERIES, &[1i16, 2]), 0);
    sink.start_samples(SERIES, SeriesGrid::start(0, 0, Magnitude::ONE)).expect("starts");
    sink.push_samples(SERIES, &[1i16, 2]).expect("a sample");
    sink.push_samples(SERIES, &[1i16, 2]).expect("the grid goes on");
    sink.gap(gap(SERIES, 2..5)).expect("a gap");
    refused_at(sink.push_samples(SERIES, &[1i16, 2]), 5);
    // said before the gap, so not about what is after it
    sink.start_samples(SERIES, SeriesGrid::start(5, 40, Magnitude::ONE)).expect("starts");
    sink.gap(gap(SERIES, 5..6)).expect("a gap");
    refused_at(sink.push_samples(SERIES, &[1i16, 2]), 6);
    sink.start_samples(SERIES, SeriesGrid::start(6, 48, Magnitude::ONE)).expect("starts");
    sink.push_samples(SERIES, &[1i16, 2]).expect("a sample");
    assert_eq!(find_now(&sink, SERIES, 6), here(2), "a refused sample took no number");
}

#[test]
fn a_sample_before_the_mark_is_refused() {
    let store = memory();
    let (_, mut sink) = sink(&store, "copy");
    define(&mut sink, &series_def(SOURCE));
    sink.mark(SERIES, Tick(100)).expect("a mark");
    sink.start_samples(SERIES, SeriesGrid::start(0, 99, Magnitude::ONE)).expect("starts");
    let early = sink.push_samples(SERIES, &[1i16, 2]);
    assert!(
        matches!(early, Err(SinkError::Item { track: SERIES, item, why: ItemRefused::Order }) if item.get() == 0),
        "the feed said that nothing comes there: {early:?}"
    );
    sink.start_samples(SERIES, SeriesGrid::start(0, 100, Magnitude::ONE)).expect("starts");
    sink.push_samples(SERIES, &[1i16, 2]).expect("at the mark");
}

#[test]
fn a_typed_track_brings_its_type_its_relations_and_its_label() {
    let store = memory();
    let (run, mut sink) = sink(&store, "copy");
    let hash = eventfull_core::SNAPSHOT_API_HASH.to_vec();
    let bytes = eventfull_core::SNAPSHOT_BUNDLE.to_vec();
    sink.define(&DescribeOwned::Bundle { hash: hash.clone(), bytes: bytes.clone() })
        .expect("the type's bundle");
    let mut def = events_def(SOURCE);
    def.items = ItemsOwned::ShrinkWrap(TypeRefOwned {
        bundle: hash.clone(),
        ..eventfull_core::type_ref_owned("ItemRef")
    });
    def.relations = vec![RelationDefOwned {
        name: "of".into(),
        target: None,
        values: RelationValues::Stored,
        monotone: false,
        index: RelationIndex::None,
    }];
    let id = track_def_id(&def);
    define(&mut sink, &def);
    let given = [(5, 30), (5, 10), (9, 20)];
    for (at, value) in given {
        let item = ItemRef { run: SOURCE, track: id, ordinal: value }.to_ww_bytes_owned().expect("encodes");
        push(&mut sink, EVENTS, at, &item, &[value]).expect("an item");
    }
    sink.end(EVENTS, &HowOwned::Finished).expect("ends");
    sink.close(FeedEnd::Finished).expect("closes");
    let described = store.described(run).expect("described");
    let copied = described.track_by_id(id).expect("the track");
    assert_eq!(
        (&copied.items, &copied.relations, &copied.label, &copied.kind),
        (&def.items, &def.relations, &def.label, &def.kind),
        "the definition of the feed"
    );
    assert_eq!(described.bundles.get(&hash).map(|b| b.to_vec()), Some(bytes), "the bundle its type is in");
    assert_eq!(values(&store, run, id), [30, 10, 20], "the values of the relation");
    let read: Vec<_> = events(&store, run, id)
        .into_iter()
        .map(|(at, payload)| (at, ItemRef::from_ww_bytes(&payload).expect("reads").ordinal))
        .collect();
    assert_eq!(read, given, "the items");
}

#[test]
fn clocks_and_their_maps_arrive() {
    let store = memory();
    let (run, mut sink) = sink(&store, "copy");
    let device = clock(2, "device");
    let segments = vec![
        MapSegment::new(Tick(0), Some(Tick(100)), Tick(50), Ratio64::new(1, 1).expect("a slope"), 3).expect("a segment"),
        MapSegment::new(Tick(100), None, Tick(400), Ratio64::new(3, 2).expect("a slope"), 0).expect("a segment"),
    ];
    sink.define(&DescribeOwned::Clock(clock_to_tape(2, &device))).expect("another clock");
    sink.define(&DescribeOwned::Map(ClockMapOwned {
        from: ClockNum::new(2),
        to: HOST,
        segments: segments.iter().map(|s| segment_to_tape(s).expect("a segment")).collect(),
    }))
    .expect("the map");
    let mut def = events_def(SOURCE);
    def.clock = ClockNum::new(2);
    define(&mut sink, &def);
    push_named(&mut sink, 0..3);
    sink.end(EVENTS, &HowOwned::Finished).expect("ends");
    sink.close(FeedEnd::Finished).expect("closes");
    let described = store.described(run).expect("described");
    let clocks: Vec<_> = described.clocks.values().filter(|c| [ClockKey(1), ClockKey(2)].contains(&c.key())).collect();
    assert_eq!(clocks, [&clock(1, "host"), &device], "both clocks");
    let map = ClockMap::new(ClockKey(2), ClockKey(1), segments).expect("a map");
    assert!(described.maps.values().any(|m| *m == map), "the map: {:?}", described.maps);
    let own = described.track_by_id(track_def_id(&def)).expect("the track").clock.get();
    assert_eq!(described.clocks.get(&own), Some(&device), "the track is on its own clock");
}

#[test]
fn a_map_that_comes_again_replaces_the_one_before() {
    let store = memory();
    let (run, mut sink) = sink(&store, "copy");
    sink.define(&DescribeOwned::Clock(clock_to_tape(2, &clock(2, "device")))).expect("another clock");
    let to = |b0| MapSegment::new(Tick(0), None, Tick(b0), Ratio64::new(1, 1).expect("a slope"), 0).expect("a segment");
    // the third is as the first was, and it holds
    for b0 in [50, 70, 50] {
        let segments = vec![segment_to_tape(&to(b0)).expect("a segment")];
        let map = DescribeOwned::Map(ClockMapOwned { from: ClockNum::new(2), to: HOST, segments });
        sink.define(&map).expect("the map");
        let map = ClockMap::new(ClockKey(2), ClockKey(1), vec![to(b0)]).expect("a map");
        let described = store.described(run).expect("described");
        assert_eq!(described.maps.values().collect::<Vec<_>>(), [&map], "only the last one");
    }
}

/// Two runs of one PC and one device: equal clocks, measured against each other anew in each run.
#[test]
fn another_map_between_equal_clocks_of_another_run_is_refused() {
    const FIRST: [ClockNum; 2] = [ClockNum::new(2), HOST];
    const SECOND: [ClockNum; 2] = [ClockNum::new(3), ClockNum::new(6)];
    let store = memory();
    let (run, mut sink) = sink(&store, "copy");
    for (number, clock) in [
        (FIRST[0], clock(2, "device")),
        (SECOND[0], clock(2, "device")),
        (SECOND[1], clock(1, "host")),
    ] {
        sink.define(&DescribeOwned::Clock(clock_to_tape(number.get(), &clock))).expect("a clock");
    }
    let segment = |b0| MapSegment::new(Tick(0), None, Tick(b0), Ratio64::new(1, 1).expect("a slope"), 0).expect("a segment");
    let mut map = |[from, to]: [ClockNum; 2], b0| {
        let segments = vec![segment_to_tape(&segment(b0)).expect("a segment")];
        sink.define(&DescribeOwned::Map(ClockMapOwned { from, to, segments }))
    };
    let holds = |b0| {
        let want = ClockMap::new(ClockKey(2), ClockKey(1), vec![segment(b0)]).expect("a map");
        let described = store.described(run).expect("described");
        assert_eq!(described.maps.values().collect::<Vec<_>>(), [&want], "the map of the run");
    };
    map(FIRST, 50).expect("the map of the first run");
    let other = map(SECOND, 70);
    assert!(
        matches!(other, Err(SinkError::Clock { clock, why: ClockRefused::OtherMap }) if clock == SECOND[0]),
        "items of the first run would move: {other:?}"
    );
    holds(50);
    map(FIRST, 60).expect("a run replaces its own");
    holds(60);
    map(SECOND, 60).expect("both runs have the same");
    let shared = map(FIRST, 80);
    assert!(
        matches!(shared, Err(SinkError::Clock { clock, why: ClockRefused::OtherMap }) if clock == FIRST[0]),
        "now items of the second would move: {shared:?}"
    );
    holds(60);
}

#[test]
fn equal_clocks_are_one_clock_of_the_run() {
    const AGAIN: ClockNum = ClockNum::new(6);
    const DEVICE: ClockNum = ClockNum::new(2);
    let store = memory();
    let mut writer = begin(&store, "copy");
    // the app has the clock of its PC in the run already
    writer.add_clock(&clock(1, "host")).expect("a clock");
    let run = writer.id();
    let mut sink = StoreSink::for_app(writer, &sources()).expect("a sink");
    define_host(&mut sink);
    sink.define(&DescribeOwned::Clock(clock_to_tape(AGAIN.get(), &clock(1, "host"))))
        .expect("the same clock, another number");
    sink.define(&DescribeOwned::Clock(clock_to_tape(DEVICE.get(), &clock(2, "device"))))
        .expect("another clock");
    let segment = MapSegment::new(Tick(0), None, Tick(50), Ratio64::new(1, 1).expect("a slope"), 0).expect("a segment");
    let map = |from, to| {
        let segments = vec![segment_to_tape(&segment).expect("a segment")];
        DescribeOwned::Map(ClockMapOwned { from, to, segments })
    };
    for to in [HOST, AGAIN] {
        sink.define(&map(DEVICE, to)).expect("one map, said twice");
    }
    let own = sink.define(&map(HOST, AGAIN));
    assert!(
        matches!(own, Err(SinkError::Clock { clock: HOST, why: ClockRefused::ToItself })),
        "from a clock to itself: {own:?}"
    );
    define(&mut sink, &events_def(SOURCE));
    define(&mut sink, &TrackDefOwned { clock: AGAIN, ..series_def(SOURCE) });
    sink.mark(EVENTS, Tick(90)).expect("a mark");
    assert_eq!(store.covered(run, ClockKey(1)), None, "the series is on the same clock and said nothing");
    sink.mark(SERIES, Tick(40)).expect("a mark");
    assert_eq!(store.covered(run, ClockKey(1)), Some(Tick(40)), "up to the slower of both");
    let described = store.described(run).expect("described");
    let hosts = described.clocks.values().filter(|c| c.key() == ClockKey(1)).count();
    assert_eq!((hosts, described.maps.len()), (1, 1), "one clock, one map");
}

#[test]
fn another_clock_under_a_number_or_a_key_is_refused() {
    let store = memory();
    let (_, mut sink) = sink(&store, "copy");
    let mut refused = |number: ClockNum, other: Clock| {
        let refused = sink.define(&DescribeOwned::Clock(clock_to_tape(number.get(), &other)));
        assert!(
            matches!(refused, Err(SinkError::Clock { clock, why: ClockRefused::Other }) if clock == number),
            "times of two clocks would mix: {refused:?}"
        );
    };
    refused(HOST, clock(2, "device"));
    refused(ClockNum::new(6), clock(1, "device"));
}

#[test]
fn the_same_track_from_another_run_is_refused() {
    const SAME: TrackNum = TrackNum::new(12);
    let store = memory();
    let (run, mut sink) = sink(&store, "copy");
    let def = events_def(SOURCE);
    define(&mut sink, &def);
    push_named(&mut sink, 0..3);
    let tracks = store.described(run).expect("described").tracks.len();
    let other = RunId { nonce: 42, ..SOURCE };
    let same = |owner| DescribeOwned::Track(TrackDefOwned { number: SAME, ..events_def(owner) });
    let refused = sink.define(&same(other)).expect_err("refused");
    let SinkError::Track { track: SAME, why } = &refused else {
        panic!("it names the track: {refused:?}")
    };
    assert_eq!(*why, TrackRefused::OtherRun { run: other, first: EVENTS, of: SOURCE }, "it names both runs");
    let text = refused.to_string();
    let runs = ["-2a,", "-29,"].map(|nonce| text.contains(nonce));
    assert_eq!(runs, [true, true], "both runs are in the text: {text}");
    let twice = sink.define(&same(SOURCE));
    assert!(
        matches!(twice, Err(SinkError::Track { track: SAME, why: TrackRefused::Twice })),
        "the same run brings it once: {twice:?}"
    );
    let item = push(&mut sink, SAME, 0, &[], &[]);
    assert!(matches!(item, Err(SinkError::NoTrack(SAME))), "it is not defined: {item:?}");
    assert_eq!(store.described(run).expect("described").tracks.len(), tracks, "no track more");
    push_named(&mut sink, 3..5);
    sink.end(EVENTS, &HowOwned::Finished).expect("ends");
    let ended = sink.define(&same(other));
    assert!(
        matches!(ended, Err(SinkError::Track { why: TrackRefused::OtherRun { .. }, .. })),
        "the run still holds the items of the first: {ended:?}"
    );
    sink.close(FeedEnd::Finished).expect("closes");
    assert_eq!(events(&store, run, track_def_id(&def)).len(), 5, "the first track went on");
}

/// Gives what it was made with, then the end.
struct Script(VecDeque<News>);

impl ReadItems for Script {
    type Error = Infallible;

    fn poll_next(&mut self, _: &mut Context<'_>) -> Poll<Result<Option<News>, Infallible>> {
        Poll::Ready(Ok(self.0.pop_front()))
    }
}

/// The items of the second run start later and are numbered from 0 again, so nothing else tells them from the first's.
#[test]
fn another_run_under_the_number_of_a_track_is_refused() {
    let def = events_def(SOURCE);
    let run_of = |starts: [i64; 2]| {
        let items = EventItems {
            starts: starts.to_vec(),
            ends: starts.to_vec(),
            flags: vec![0; 2],
            payload: vec![1, 2],
            lengths: vec![1; 2],
            relations: vec![],
        };
        [
            News::Define(Box::new(DescribeOwned::Clock(clock_to_tape(HOST.get(), &clock(1, "host"))))),
            News::Define(Box::new(DescribeOwned::Track(def.clone()))),
            News::Events(EventBatch { track: EVENTS, first_item: ItemNum::ZERO, items }),
        ]
    };
    let store = memory();
    let (run, mut sink) = sink(&store, "copy");
    sink.restart(EVENTS).expect("the sink has nothing of it yet");
    let news = run_of([0, 10]).into_iter().chain([News::Restart(EVENTS)]).chain(run_of([20, 30]));
    let mut cx = Context::from_waker(Waker::noop());
    let pumped = Pump::default().poll(&mut cx, &mut Script(news.collect()), &mut sink);
    let Poll::Ready(Err(PumpError::Write(refused))) = pumped else {
        panic!("the other run is refused: {pumped:?}")
    };
    assert!(
        matches!(refused, SinkError::Track { track: EVENTS, why: TrackRefused::Restarted { of: SOURCE } }),
        "it names the track and its run: {refused:?}"
    );
    sink.end(EVENTS, &HowOwned::Finished).expect("ends");
    let ended = sink.restart(EVENTS);
    assert!(
        matches!(ended, Err(SinkError::Track { why: TrackRefused::Restarted { .. }, .. })),
        "the run still holds the items of the first: {ended:?}"
    );
    sink.close(FeedEnd::Finished).expect("closes");
    assert_eq!(
        events(&store, run, track_def_id(&def)),
        [(0, vec![1]), (10, vec![2])],
        "only those of the first run"
    );
}

#[test]
fn tracks_of_two_runs_each_name_their_own() {
    let store = memory();
    let (run, mut sink) = sink(&store, "copy");
    let other = RunId { nonce: 42, ..SOURCE };
    let defs = [events_def(SOURCE), series_def(other)];
    for def in &defs {
        define(&mut sink, def);
    }
    push_named(&mut sink, 0..3);
    sink.gap(gap(EVENTS, 3..5)).expect("a gap");
    push_named(&mut sink, 5..6);
    sink.gap(gap(SERIES, 0..4)).expect("a gap");
    sink.start_samples(SERIES, SeriesGrid::start(4, 40, Magnitude::ONE)).expect("starts");
    sink.push_samples(SERIES, &[1i16, 2]).expect("a sample");
    sink.end(EVENTS, &HowOwned::Finished).expect("ends");
    sink.end(SERIES, &HowOwned::Finished).expect("ends");
    sink.close(FeedEnd::Finished).expect("closes");
    let read = defs.map(|def| FeedNumbers::read(&store, run, track_def_id(&def)).expect("the numbers read"));
    let sources = read.each_ref().map(FeedNumbers::source);
    assert_eq!(sources, [Some(SOURCE), Some(other)], "each list names the run of its track");
    assert_eq!((find(&read[0], 5), find(&read[1], 4)), (here(3), here(0)), "each has its own numbers");
}

#[test]
fn a_track_begins_at_the_number_that_is_said() {
    let store = memory();
    let (run, mut sink) = sink(&store, "copy");
    let def = events_def(SOURCE);
    define(&mut sink, &def);
    let first = ItemNum::new(40);
    assert_eq!(sink.begin_track(EVENTS, first).expect("begins"), first, "the numbers of the feed go on");
    push_named(&mut sink, 40..43);
    assert_eq!(find_now(&sink, EVENTS, 39), StoredItem::LeftOut, "it is not in the run");
    assert_eq!(find_now(&sink, EVENTS, 40), here(0), "the first");
    let next = sink.begin_track(EVENTS, ItemNum::new(7)).expect("it has begun");
    assert_eq!(next.get(), 43, "a track with items goes on where it is");
    sink.end(EVENTS, &HowOwned::Finished).expect("ends");
    sink.close(FeedEnd::Finished).expect("closes");
    let numbers = FeedNumbers::read(&store, run, track_def_id(&def)).expect("the numbers read");
    assert_eq!([find(&numbers, 39), find(&numbers, 42)], [StoredItem::LeftOut, here(2)], "from the run");
}

#[test]
fn a_run_whose_feed_stopped_is_closed_as_aborted() {
    let closed = |fails: Option<&str>, end| {
        let store = memory();
        let (run, mut sink) = sink(&store, "copy");
        define(&mut sink, &events_def(SOURCE));
        let how = fails.map_or(HowOwned::Finished, |why| HowOwned::Failed(why.into()));
        sink.end(EVENTS, &how).expect("ends");
        sink.close(end).expect("closes");
        aborted(&store, run)
    };
    let stopped = FeedEnd::Stopped { why: "the module ended" };
    assert_eq!(closed(None, FeedEnd::Finished), None, "every track and the feed finished");
    assert_eq!(
        closed(None, stopped).as_deref(),
        Some("the module ended"),
        "each track of it ended, and more could follow"
    );
    assert_eq!(
        closed(Some("no disk left"), stopped).as_deref(),
        Some("events: no disk left"),
        "what went wrong first"
    );
}

#[test]
fn a_feed_that_ends_before_its_first_track_says_how() {
    let closed = |end| {
        let store = memory();
        let (run, sink) = sink(&store, "copy");
        sink.close(end).expect("closes");
        aborted(&store, run)
    };
    assert_eq!(closed(FeedEnd::Finished), None, "a feed may have nothing to say");
    let stopped = closed(FeedEnd::Stopped { why: "the module ended" });
    assert_eq!(stopped.as_deref(), Some("the module ended"), "nobody knows which tracks would have come");
}

#[test]
fn the_first_track_that_failed_is_why_the_run_was_aborted() {
    let store = memory();
    let (run, mut sink) = sink(&store, "copy");
    define(&mut sink, &events_def(SOURCE));
    define(&mut sink, &series_def(SOURCE));
    sink.end(EVENTS, &HowOwned::Failed("the cable is out".into())).expect("ends");
    sink.end(SERIES, &HowOwned::Cancelled).expect("ends");
    sink.close(FeedEnd::Stopped { why: "the module ended" }).expect("closes");
    assert_eq!(
        aborted(&store, run).as_deref(),
        Some("events: the cable is out"),
        "the others stopped because of it"
    );
}

#[test]
fn a_clock_is_covered_up_to_its_slowest_track() {
    let store = memory();
    let (run, mut sink) = sink(&store, "copy");
    define(&mut sink, &events_def(SOURCE));
    define(&mut sink, &series_def(SOURCE));
    let covered = || store.covered(run, ClockKey(1));
    sink.mark(EVENTS, Tick(90)).expect("a mark");
    assert_eq!(covered(), None, "the series said nothing");
    sink.mark(SERIES, Tick(40)).expect("a mark");
    assert_eq!(covered(), Some(Tick(40)), "the series is behind");
    sink.mark(SERIES, Tick(200)).expect("a mark");
    assert_eq!(covered(), Some(Tick(90)), "now the events are");
    sink.end(EVENTS, &HowOwned::Finished).expect("ends");
    assert_eq!(covered(), Some(Tick(200)), "a track that ended holds nothing back");
}

#[test]
fn a_definition_again_changes_nothing_and_another_is_refused() {
    let store = memory();
    let (run, mut sink) = sink(&store, "copy");
    let mut def = events_def(SOURCE);
    define(&mut sink, &def);
    push_named(&mut sink, 0..2);
    let tracks = store.described(run).expect("described").tracks.len();
    define(&mut sink, &def);
    define_host(&mut sink);
    assert_eq!(store.described(run).expect("described").tracks.len(), tracks, "no track more");
    push_named(&mut sink, 2..3);
    assert_eq!(find_now(&sink, EVENTS, 2), here(2), "it goes on");
    def.label = "other".into();
    let twice = sink.define(&DescribeOwned::Track(def));
    assert!(
        matches!(twice, Err(SinkError::Track { track: EVENTS, why: TrackRefused::Twice })),
        "one number for two tracks: {twice:?}"
    );
}

#[test]
fn late_items_are_counted_for_their_track() {
    let store = memory();
    let (_, mut sink) = sink(&store, "copy");
    assert_eq!(sink.late_items(EVENTS), None, "not defined");
    define(&mut sink, &events_def(SOURCE));
    define(&mut sink, &series_def(SOURCE));
    assert_eq!(sink.late_items(EVENTS), Some(0), "none yet");
    sink.late(Late { track: EVENTS, items: 3 }).expect("counted");
    // after a link broke the count starts again
    sink.late(Late { track: EVENTS, items: 2 }).expect("counted");
    assert_eq!((sink.late_items(EVENTS), sink.late_items(SERIES)), (Some(3), Some(0)), "of that track");
}

fn row(name: &str, value: &str) -> (String, String) {
    (name.to_owned(), value.to_owned())
}

#[test]
fn every_track_states_its_origin() {
    let store = memory();
    let rows = vec![
        row("module", "eventfull.spectrum"),
        row("version", "1.4.0"),
        row("hash", "9f2c"),
        row("settings", "window=1024"),
        row("inputs", "adc"),
    ];
    let mut sink = StoreSink::for_app(begin(&store, "module"), &sources()).expect("a sink").with_origin(rows.clone());
    define_host(&mut sink);
    let run = sink.writer().id();
    let defs = [events_def(SOURCE), series_def(SOURCE)];
    for def in &defs {
        define(&mut sink, def);
    }
    sink.gap(gap(EVENTS, 0..4)).expect("a gap");
    push_named(&mut sink, 4..6);
    sink.end(EVENTS, &HowOwned::Finished).expect("ends");
    sink.end(SERIES, &HowOwned::Finished).expect("ends");
    sink.close(FeedEnd::Finished).expect("closes");
    let described = store.described(run).expect("described");
    let with = |more: &[(String, String)]| [rows.as_slice(), more].concat();
    let origin = |def| described.track_origins.get(&track_def_id(def)).cloned();
    assert_eq!(origin(&defs[0]), Some(with(&[row("left_out", "4")])), "the events, which lack items");
    assert_eq!(origin(&defs[1]), Some(rows.clone()), "the series, which lacks none");
    let lists = lists(&store, run);
    assert_eq!(lists.len(), 2, "a list for each track");
    let source = format!("{}{:016x}", "03".repeat(16), SOURCE.nonce);
    for list in &lists {
        assert_eq!(origin(list), Some(with(&[row("source_run", &source)])), "{}", list.label);
    }
}

#[test]
fn a_track_that_lacks_items_says_how_many_in_its_origin() {
    // the second has room for just the rows of the sink
    for rows in [0, 1, ORIGIN_ROWS_MAX] {
        let given: Vec<_> = (0..rows).map(|n| row(&format!("row {n}"), "x")).collect();
        let store = memory();
        let mut sink = StoreSink::for_app(begin(&store, "module"), &sources()).expect("a sink").with_origin(given.clone());
        define_host(&mut sink);
        let run = sink.writer().id();
        let defs = [events_def(SOURCE), series_def(SOURCE)];
        for def in &defs {
            define(&mut sink, def);
        }
        push_named(&mut sink, 0..1);
        sink.gap(gap(EVENTS, 1..3)).expect("a gap");
        push_named(&mut sink, 3..4);
        sink.gap(gap(EVENTS, 4..8)).expect("a gap at the end");
        sink.late(Late { track: EVENTS, items: 3 }).expect("counted");
        sink.end(SERIES, &HowOwned::Finished).expect("ends");
        // the events did not end: the close says it for them
        sink.close(FeedEnd::Finished).expect("closes");
        let expected = [given.clone(), vec![row("left_out", "6"), row("late", "3")]].concat();
        let described = store.described(run).expect("described");
        let [events, series] = defs.map(|def| described.track_origins.get(&track_def_id(&def)).cloned());
        assert_eq!(events, Some(expected), "6 left out and 3 too late, {rows} rows given");
        assert_eq!(series.unwrap_or_default(), given, "none of this track, {rows} rows given");
    }
}

#[test]
fn an_origin_that_takes_a_place_of_the_sink_is_refused() {
    let full: Vec<_> = (0..=ORIGIN_ROWS_MAX).map(|n| row(&format!("row {n}"), "x")).collect();
    let named = ["late", "left_out", "source_run"].map(|name| vec![row(name, "0")]);
    for rows in named.into_iter().chain([full]) {
        let store = memory();
        let mut sink = StoreSink::for_app(begin(&store, "module"), &sources()).expect("a sink").with_origin(rows.clone());
        define_host(&mut sink);
        let refused = sink.define(&DescribeOwned::Track(events_def(SOURCE)));
        assert!(
            matches!(refused, Err(SinkError::Store(StoreError::Refused(Refused::BadOrigin { .. })))),
            "nothing is dropped in silence: {} rows from {:?}, {refused:?}",
            rows.len(),
            rows[0]
        );
        assert_eq!(lists(&store, sink.writer().id()), [], "and nothing of the track is written");
    }
}

#[test]
fn an_origin_past_the_limits_is_refused() {
    let store = memory();
    let mut sink = StoreSink::for_app(begin(&store, "module"), &sources())
        .expect("a sink")
        .with_origin(vec![row("settings", &"x".repeat(257))]);
    define_host(&mut sink);
    let refused = sink.define(&DescribeOwned::Track(events_def(SOURCE)));
    assert!(
        matches!(refused, Err(SinkError::Store(StoreError::Refused(Refused::BadOrigin { .. })))),
        "a value holds 256 bytes at most: {refused:?}"
    );
}

/// Why the run was aborted; None when it closed as whole.
fn aborted(store: &Store, run: RunId) -> Option<String> {
    let state = store.project().state();
    let run = state.runs.get(&run).expect("a run of the project");
    assert_eq!(run.closes, 1, "it is closed");
    if run.aborted { run.abort.clone() } else { None }
}

#[test]
fn the_run_says_how_its_feed_ended() {
    let cases = [
        (Some(HowOwned::Finished), None),
        (Some(HowOwned::Failed("the cable is out".into())), Some("events: the cable is out")),
        (Some(HowOwned::Cancelled), Some("events: stopped before its end")),
        (None, Some("the feed ended before its tracks did")),
    ];
    for (how, why) in cases {
        let store = memory();
        let (run, mut sink) = sink(&store, "copy");
        let def = events_def(SOURCE);
        define(&mut sink, &def);
        push_named(&mut sink, 0..3);
        if let Some(how) = &how {
            sink.end(EVENTS, how).expect("ends");
        }
        sink.close(FeedEnd::Finished).expect("closes");
        assert_eq!(aborted(&store, run).as_deref(), why, "ended as {how:?}");
        assert_eq!(events(&store, run, track_def_id(&def)).len(), 3, "what came is kept, ended as {how:?}");
    }
}

#[test]
fn numbers_that_do_not_follow_are_refused() {
    let store = memory();
    let (_, mut sink) = sink(&store, "copy");
    define(&mut sink, &events_def(SOURCE));
    define(&mut sink, &series_def(SOURCE));
    push_named(&mut sink, 0..3);
    for wrong in [2..5, 4..5, 3..3] {
        let first = wrong.start;
        let refused = sink.gap(gap(EVENTS, wrong));
        assert!(
            matches!(refused, Err(SinkError::Item { track: EVENTS, item, why: ItemRefused::Number }) if item.get() == first),
            "item 3 is next, and a gap has items: {refused:?}"
        );
    }
    let past = sink.gap(Gap { items: u64::MAX, ..gap(EVENTS, 3..4) });
    assert!(
        matches!(past, Err(SinkError::Item { why: ItemRefused::Number, .. })),
        "past the last number: {past:?}"
    );
    assert_eq!(find_now(&sink, EVENTS, 3), StoredItem::Ahead, "a refused gap changes nothing");
    sink.gap(gap(EVENTS, 3..u64::MAX)).expect("up to the last number");
    let past = push(&mut sink, EVENTS, 500, &[], &[]);
    assert!(matches!(past, Err(SinkError::Item { why: ItemRefused::Number, .. })), "no number is left: {past:?}");
    sink.gap(gap(SERIES, 0..u64::MAX)).expect("up to the last number");
    sink.start_samples(SERIES, SeriesGrid::start(u64::MAX, 0, Magnitude::ONE)).expect("starts");
    let past = sink.push_samples(SERIES, &[1i16, 2]);
    assert!(
        matches!(past, Err(SinkError::Item { track: SERIES, why: ItemRefused::Number, .. })),
        "no number is left: {past:?}"
    );
}

#[test]
fn an_item_that_starts_too_early_is_refused() {
    let store = memory();
    let (run, mut sink) = sink(&store, "copy");
    let def = events_def(SOURCE);
    define(&mut sink, &def);
    push(&mut sink, EVENTS, 50, &[1], &[]).expect("an item");
    push(&mut sink, EVENTS, 50, &[2], &[]).expect("at the same time");
    let early = push(&mut sink, EVENTS, 49, &[3], &[]);
    assert!(
        matches!(early, Err(SinkError::Item { track: EVENTS, item, why: ItemRefused::Order }) if item.get() == 2),
        "before the last: {early:?}"
    );
    sink.mark(EVENTS, Tick(80)).expect("a mark");
    let early = push(&mut sink, EVENTS, 79, &[3], &[]);
    assert!(matches!(early, Err(SinkError::Item { why: ItemRefused::Order, .. })), "before the mark: {early:?}");
    push(&mut sink, EVENTS, 80, &[3], &[]).expect("at the mark");
    sink.end(EVENTS, &HowOwned::Finished).expect("ends");
    let closed = sink.close(FeedEnd::Finished).expect("closes");
    assert!(closed.backfill.is_none(), "no item went to another run");
    assert_eq!(events(&store, run, track_def_id(&def)).len(), 3, "those in order");
}

#[test]
fn definitions_that_no_feed_carries_are_refused() {
    let store = memory();
    let mut sink = StoreSink::for_app(begin(&store, "copy"), &sources()).expect("a sink");
    let mut refused = |d: DescribeOwned| sink.define(&d).expect_err("refused");
    let early = refused(DescribeOwned::Track(events_def(SOURCE)));
    assert!(
        matches!(early, SinkError::Clock { clock: HOST, why: ClockRefused::Unknown }),
        "its clock is not defined: {early:?}"
    );
    let layout = refused(DescribeOwned::Item(ww_tape::TypedItemOwned {
        ty: eventfull_core::type_ref_owned("ItemRef"),
        value: vec![],
    }));
    assert!(matches!(layout, SinkError::Definition), "not a definition of a feed: {layout:?}");
    let raw = refused(DescribeOwned::Track(TrackDefOwned { items: ItemsOwned::RawBytes, ..series_def(SOURCE) }));
    assert!(matches!(raw, SinkError::Form(_)), "samples without an element: {raw:?}");
    let mut list = events_def(SOURCE);
    list.dimensions = vec![DimensionOwned { name: FEED_DIMENSION.into(), value: "numbers".into() }];
    let list = refused(DescribeOwned::Track(list));
    assert!(matches!(list, SinkError::Definition), "the list of another run: {list:?}");
    define_host(&mut sink);
    let owner = sink.define(&DescribeOwned::Track(TrackDefOwned { owner: [1; 32], ..events_def(SOURCE) }));
    assert!(
        matches!(owner, Err(SinkError::Track { track: EVENTS, why: TrackRefused::Owner })),
        "no run has this id: {owner:?}"
    );
    sink.define(&DescribeOwned::Clock(clock_to_tape(2, &clock(2, "device")))).expect("another clock");
    let segment = |a0, a1| ww_tape::MapSegment {
        a0,
        a1,
        b0: a0,
        slope: Ratio64::new(1, 1).expect("a slope"),
        error: 0,
    };
    let mut map = |segments| sink.define(&DescribeOwned::Map(ClockMapOwned { from: HOST, to: ClockNum::new(2), segments }));
    let empty = map(vec![segment(5, Some(5))]);
    assert!(
        matches!(empty, Err(SinkError::Clock { clock: HOST, why: ClockRefused::Segment })),
        "a segment of no time: {empty:?}"
    );
    let over = map(vec![segment(0, Some(10)), segment(5, None)]);
    assert!(matches!(over, Err(SinkError::Map(_))), "segments that overlap: {over:?}");
}

/// How the items of the track of [events_def] are shown in the run `run`, by the line `line`.
fn look(run: RunId, line: &str) -> ww_tape::TypedItemOwned {
    let look = RunLookOwned {
        run_record: run.record,
        run_nonce: run.nonce,
        output: "events".into(),
        place: 0,
        track_key: events_def(run).key.get(),
        bundle: vec![1; 8],
        krate: CRATE.make_owned(),
        path: "Byte".into(),
        look: LookOwned::line(line),
    };
    let ty = TypeRefOwned {
        bundle: SNAPSHOT_API_HASH.to_vec(),
        krate: CRATE.make_owned(),
        path: RUN_LOOK_PATH.into(),
        wire: Some(VERSION),
    };
    ww_tape::TypedItemOwned { ty, value: look.to_ww_bytes_owned().expect("writes") }
}

#[test]
fn a_run_takes_the_looks_of_its_own_items_alone() {
    let store = memory();
    let (run, mut sink) = sink(&store, "copy");
    let bundle = DescribeOwned::Bundle {
        hash: SNAPSHOT_API_HASH.to_vec(),
        bytes: SNAPSHOT_BUNDLE.to_vec(),
    };
    sink.define(&bundle).expect("what defines a look");
    let mut keep = |item| sink.define(&DescribeOwned::Item(item));
    let other = keep(look(SOURCE, "x"));
    assert!(matches!(other, Err(SinkError::Definition)), "of the run that the items come from: {other:?}");
    let broken = keep(look(run, "{value"));
    assert!(matches!(broken, Err(SinkError::Look(_))), "nobody could show it: {broken:?}");
    keep(look(run, "{value:x}")).expect("its own");
    keep(look(run, "{value:x}")).expect("again");
    let second = keep(look(run, "another"));
    assert!(
        matches!(second, Err(SinkError::Store(StoreError::Refused(Refused::HintedBefore { .. })))),
        "{second:?}"
    );
    sink.close(FeedEnd::Finished).expect("closes");
    let described = store.described(run).expect("reads");
    let kept: Vec<_> = described.items.iter().filter(|item| item.ty.path == RUN_LOOK_PATH).collect();
    assert_eq!(kept, [&look(run, "{value:x}")], "that one, once");
}

/// A module sends its output over a feed: what a run says of its items is for the app alone to write.
#[test]
fn a_feed_carries_no_look() {
    let item = DescribeOwned::Item(look(SOURCE, "x"));
    let link = MemoryLink::new(1, LinkOptions::default());
    let (near, _far) = link.connect();
    let sent = FeedWriter::new(near, &Limits::DEFAULT).define(&item);
    assert!(matches!(sent, Err(WriteError::Form(FormError::NotATrack))), "it does not leave: {sent:?}");

    let bytes = item.to_ww_bytes_owned().expect("writes");
    let mut receiver = Receiver::new(Limits::DEFAULT);
    receiver.begin_output(eventfull_feed_api::RunId { record: SOURCE.record, nonce: SOURCE.nonce }, &[]);
    let frame = FrameOwned::Define(DefinePartOwned {
        at: Fixed::new(0),
        len: Fixed::new(u32::try_from(bytes.len()).expect("small")),
        bytes,
    });
    let fault = receiver.take(frame).expect_err("nor does it come in from one that sends it all the same");
    assert!(matches!(fault.why, Wrong::Mismatch(_)), "{fault}");
}

#[test]
fn a_track_takes_only_what_is_of_its_kind_and_nothing_after_its_end() {
    let store = memory();
    let (_, mut sink) = sink(&store, "copy");
    let unknown = push(&mut sink, EVENTS, 0, &[], &[]);
    assert!(matches!(unknown, Err(SinkError::NoTrack(EVENTS))), "not defined: {unknown:?}");
    define(&mut sink, &events_def(SOURCE));
    define(&mut sink, &series_def(SOURCE));
    let other = push(&mut sink, SERIES, 0, &[], &[]);
    assert!(matches!(other, Err(SinkError::NoTrack(SERIES))), "a series takes no event: {other:?}");
    let other = sink.push_samples(EVENTS, &[1i16, 2]);
    assert!(matches!(other, Err(SinkError::NoTrack(EVENTS))), "events take no sample: {other:?}");
    sink.end(EVENTS, &HowOwned::Finished).expect("ends");
    let after = push(&mut sink, EVENTS, 0, &[], &[]);
    assert!(matches!(after, Err(SinkError::NoTrack(EVENTS))), "it ended: {after:?}");
    let after = sink.gap(gap(EVENTS, 0..1));
    assert!(matches!(after, Err(SinkError::NoTrack(EVENTS))), "it ended: {after:?}");
}

/// A sink for the output of a module, with the clock of the tracks defined.
fn module_sink(store: &Store, name: &str, max: Bytes<u64>) -> (RunId, StoreSink) {
    let mut sink = StoreSink::for_module(begin(store, name), &sources()).expect("a sink").with_bytes_max(max);
    define_host(&mut sink);
    (sink.writer().id(), sink)
}

#[test]
fn a_module_that_brings_too_much_ends_its_run() {
    const MAX: Bytes<u64> = Bytes::new(10_000);
    // items of 100 bytes, and empty ones: what each costs beside its payload counts too
    for (payload, most) in [(vec![7u8; 100], 100), (vec![], 10_000)] {
        let store = memory();
        let (run, mut sink) = module_sink(&store, "module", MAX);
        let def = events_def(SOURCE);
        define(&mut sink, &def);
        let mut came = 0;
        let refused = loop {
            assert!(came <= most, "the limit never came");
            match push(&mut sink, EVENTS, tick(came), &payload, &[]) {
                Ok(()) => came += 1,
                Err(e) => break e,
            }
        };
        assert!(matches!(refused, SinkError::Full { max } if max == MAX), "it names the limit: {refused:?}");
        assert!(came > 10, "some came: {came}");
        assert_eq!(find_now(&sink, EVENTS, came), StoredItem::Ahead, "the refused one has no number");
        let smaller = push(&mut sink, EVENTS, tick(came), &[], &[]);
        assert!(matches!(smaller, Err(SinkError::Full { .. })), "nothing after it is taken: {smaller:?}");
        sink.end(EVENTS, &HowOwned::Finished).expect("ends");
        sink.close(FeedEnd::Finished).expect("closes");
        let why = aborted(&store, run).expect("a run that lacks output is not whole");
        assert!(why.contains("10000 bytes"), "it says the limit: {why}");
        let held = u64::try_from(events(&store, run, track_def_id(&def)).len()).expect("small");
        assert_eq!(held, came, "what came before is kept");
    }
}

/// Step `n` of what a feed brings.
type Step = Box<dyn Fn(&mut StoreSink, u64) -> Result<(), SinkError>>;

#[test]
fn everything_a_module_brings_counts() {
    const MAX: Bytes<u64> = Bytes::new(20_000);
    let segment = MapSegment::new(Tick(0), None, Tick(5), Ratio64::new(1, 1).expect("a slope"), 0).expect("a segment");
    let map = DescribeOwned::Map(ClockMapOwned {
        from: ClockNum::new(2),
        to: HOST,
        segments: vec![segment_to_tape(&segment).expect("a segment")],
    });
    let bundle = DescribeOwned::Bundle {
        hash: eventfull_core::SNAPSHOT_API_HASH.to_vec(),
        bytes: eventfull_core::SNAPSHOT_BUNDLE.to_vec(),
    };
    let kinds: [(&str, Step); 5] = [
        ("the same map again", Box::new(move |sink, _| sink.define(&map))),
        ("a bundle larger than all it may bring", Box::new(move |sink, _| sink.define(&bundle))),
        ("gaps", Box::new(|sink, n| sink.gap(gap(EVENTS, n..n + 1)))),
        ("grids", Box::new(|sink, _| sink.start_samples(SERIES, SeriesGrid::start(0, 0, Magnitude::ONE)))),
        (
            "samples",
            Box::new(|sink, n| {
                if n == 0 {
                    sink.start_samples(SERIES, SeriesGrid::start(0, 0, Magnitude::ONE))?;
                }
                sink.push_samples(SERIES, &[1i16; 200])
            }),
        ),
    ];
    for (kind, step) in kinds {
        let store = memory();
        let (_, mut sink) = module_sink(&store, "module", MAX);
        sink.define(&DescribeOwned::Clock(clock_to_tape(2, &clock(2, "device")))).expect("another clock");
        define(&mut sink, &events_def(SOURCE));
        define(&mut sink, &series_def(SOURCE));
        let end = (0..2_000).find_map(|n| step(&mut sink, n).err());
        assert!(matches!(end, Some(SinkError::Full { .. })), "{kind}: {end:?}");
    }
}

#[test]
fn the_app_can_limit_its_own_copy_too() {
    let store = memory();
    let (_, sink) = sink(&store, "copy");
    let mut sink = sink.with_bytes_max(Bytes::new(0));
    let none = push(&mut sink, EVENTS, 0, &[], &[]);
    assert!(
        matches!(none, Err(SinkError::NoTrack(EVENTS))),
        "an item of no track is not a matter of size: {none:?}"
    );
    let refused = sink.define(&DescribeOwned::Track(events_def(SOURCE)));
    assert!(matches!(refused, Err(SinkError::Full { .. })), "the app can set one: {refused:?}");
}

#[test]
fn a_module_defines_a_bounded_number_of_clocks() {
    let store = memory();
    let define = |sink: &mut StoreSink, n: u32| sink.define(&DescribeOwned::Clock(clock_to_tape(n, &clock(n.into(), "device"))));
    let most = u32::try_from(MODULE_CLOCKS_MAX).expect("few");
    let mut module = StoreSink::for_module(begin(&store, "module"), &[]).expect("a sink");
    let mut app = StoreSink::for_app(begin(&store, "app"), &[]).expect("a sink");
    for n in 1..=most {
        define(&mut module, n).expect("up to the limit");
        define(&mut app, n).expect("up to the limit");
    }
    let refused = define(&mut module, most + 1);
    assert!(
        matches!(refused, Err(SinkError::Clock { clock, why: ClockRefused::TooMany }) if clock.get() == most + 1),
        "one more: {refused:?}"
    );
    define(&mut module, most).expect("one it has already");
    define(&mut app, most + 1).expect("the app's own copy has no such limit");
}

#[test]
fn a_module_cannot_define_a_clock_of_its_input_otherwise() {
    let store = memory();
    let (recording, mut own) = sink(&store, "recording");
    own.define(&DescribeOwned::Clock(clock_to_tape(2, &clock(2, "device"))))
        .expect("the clock of the recording");
    let other = DescribeOwned::Clock(clock_to_tape(2, &clock(2, "another device")));
    let mut module = StoreSink::for_module(begin(&store, "module"), &[input_of(recording, 1)]).expect("a sink");
    let refused = module.define(&other);
    assert!(
        matches!(refused, Err(SinkError::Clock { clock, why: ClockRefused::OtherInInput }) if clock.get() == 2),
        "its input has another clock by that key: {refused:?}"
    );
    module
        .define(&DescribeOwned::Clock(clock_to_tape(2, &clock(2, "device"))))
        .expect("the one that its input has");
    let marked = Input { by_module: true, ..input_of(recording, 1) };
    let mut copy = StoreSink::for_app(begin(&store, "copy of a module"), &[marked]).expect("a sink");
    let refused = copy.define(&other);
    assert!(
        matches!(refused, Err(SinkError::Clock { why: ClockRefused::OtherInInput, .. })),
        "a copy of a module's run is marked too: {refused:?}"
    );
    let (_, mut apart) = module_sink(&store, "module without the recording", Bytes::new(10_000));
    apart.define(&other).expect("its clocks are its own, whatever runs it was not given define");
    let (_, mut copy) = sink(&store, "copy");
    copy.define(&other).expect("a copy of a recording is what it was");
}

#[test]
fn a_clock_of_a_run_that_is_no_input_is_refused() {
    let store = memory();
    let (recording, _own) = sink(&store, "recording");
    let owned = |run: RunId| {
        let def = clock_to_tape(2, &clock(2, "device"));
        DescribeOwned::Clock(ww_tape::ClockDefOwned { owner: run.to_tape().0, ..def })
    };
    let mut module = StoreSink::for_module(begin(&store, "module"), &[]).expect("a sink");
    let refused = module.define(&owned(recording));
    assert!(
        matches!(refused, Err(SinkError::Clock { why: ClockRefused::NotAnInput, .. })),
        "it was never given that recording: {refused:?}"
    );
    let nobody = DescribeOwned::Clock(ww_tape::ClockDefOwned { owner: [7; 32], ..clock_to_tape(2, &clock(2, "device")) });
    let refused = module.define(&nobody);
    assert!(
        matches!(refused, Err(SinkError::Clock { why: ClockRefused::NotAnInput, .. })),
        "that is no run: {refused:?}"
    );
    let own = module.writer().id();
    module.define(&owned(own)).expect("its own clock, named as its own");
}

#[test]
fn a_module_repeats_the_clock_of_its_input_though_another_run_has_another() {
    let store = memory();
    let defined = |name: &str, label: &str| {
        let mut writer = begin(&store, name);
        writer.add_clock(&clock(2, label)).expect("a clock");
        writer
    };
    let given = defined("first", "device");
    let _renamed = defined("second", "device, renamed");
    let mut module = StoreSink::for_module(begin(&store, "module"), &[input_of(given.id(), 1)]).expect("a sink");
    let mut say = |label: &str| module.define(&DescribeOwned::Clock(clock_to_tape(2, &clock(2, label))));
    let refused = say("device, renamed");
    assert!(
        matches!(refused, Err(SinkError::Clock { why: ClockRefused::OtherInInput, .. })),
        "it was not given that recording: {refused:?}"
    );
    say("device").expect("as the recording that it was given defines it");
}

#[test]
fn samples_past_the_last_tick_are_refused_and_change_nothing() {
    let store = memory();
    let (run, mut sink) = sink(&store, "copy");
    let defs = [events_def(SOURCE), series_def(SOURCE)];
    for def in &defs {
        define(&mut sink, def);
    }
    let id = track_def_id(&defs[1]);
    // three samples fit, the fourth starts past the last tick
    sink.start_samples(SERIES, SeriesGrid::start(0, i64::MAX - 2 * PERIOD - 1, Magnitude::ONE))
        .expect("starts");
    let refused = sink.push_samples(SERIES, &[1i16; 8]);
    assert!(
        matches!(refused, Err(SinkError::Item { track: SERIES, item, why: ItemRefused::Number }) if item.get() == 0),
        "all four are refused: {refused:?}"
    );
    assert_eq!(find_now(&sink, SERIES, 0), StoredItem::Ahead, "none has a number");
    push_named(&mut sink, 0..3);
    sink.gap(gap(EVENTS, 3..5)).expect("a gap");
    sink.push_samples(SERIES, &[1i16; 4]).expect("two of them");
    assert_eq!(find_now(&sink, SERIES, 1), here(1), "they take the first numbers");
    sink.close(FeedEnd::Stopped { why: "refused" }).expect("closes over all tracks");
    let numbers = FeedNumbers::read(&store, run, id).expect("the numbers read");
    assert_eq!([find(&numbers, 1), find(&numbers, 2)], [here(1), StoredItem::Ahead], "from the run");
    let events = FeedNumbers::read(&store, run, track_def_id(&defs[0])).expect("the numbers read");
    assert_eq!(find(&events, 4), StoredItem::LeftOut, "the other track is finished too");
}

#[test]
fn a_track_that_the_app_has_in_the_run_is_refused_whole() {
    let store = memory();
    let mut writer = begin(&store, "copy");
    let number = writer.add_clock(&clock(1, "host")).expect("a clock");
    let own = TrackDefOwned {
        number: TrackNum::new(1),
        clock: ClockNum::new(number),
        ..events_def(RunId { record: [0; 16], nonce: 0 })
    };
    let own = TrackDefOwned { owner: [0; 32], ..own };
    drop(writer.add_events_track(&own).expect("a track of the app"));
    let run = writer.id();
    let mut sink = StoreSink::for_app(writer, &sources()).expect("a sink");
    define_host(&mut sink);
    let refused = sink.define(&DescribeOwned::Track(events_def(SOURCE)));
    assert!(matches!(refused, Err(SinkError::Track { why: TrackRefused::Twice, .. })), "{refused:?}");
    assert_eq!(lists(&store, run), [], "no list says anything about the track of the app");
}
