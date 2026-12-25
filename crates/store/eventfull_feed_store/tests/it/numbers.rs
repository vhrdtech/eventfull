//! The numbers of a feed as a reader follows them, over gaps, drops, a crash and lists that no sink wrote.

use eventfull_core::{FeedStretchOwned, ItemRef, LeftOut, LeftOutCause, RunId, TrackId};
use eventfull_feed::{EventRef, WriteItems as _};
use eventfull_feed_api::{Gap, GapCause, HowOwned, Input};
use eventfull_feed_store::{FEED_DIMENSION, FeedEnd, FeedNumbers, ListLimit, SinkError, StoreSink, StoredItem};
use eventfull_store::describe::{clock_to_tape, track_def_id};
use eventfull_store::{EventsWriter, MEMORY_BYTES_MIN, MemoryBound, Store, StoreOptions, StoreWriter};
use eventfull_time::{Clock, ClockKey, ClockOrigin, Rate, Tick};
use shrink_wrap::prelude::*;
use ww_tape::samples::Scalar;
use ww_tape::{
    ClockNum, DescribeOwned, ElementDesc, Ends, EventsDef, ItemNum, ItemsOwned, Magnitude, RelationTarget, Segment, TrackDefOwned,
    TrackKindOwned, TrackNum, TrackRepeat,
};

use crate::made::{begin, memory};

const TRACK: TrackNum = TrackNum::new(9);
const HOST: ClockNum = ClockNum::new(5);
/// The run the feed comes from.
const SOURCE: RunId = RunId { record: [3; 16], nonce: 0xfe00_0000_0000_0029 };

fn clock() -> Clock {
    Clock::with_tick_resolution(ClockKey(1), ClockOrigin::Boot, Rate::new(Magnitude::pow10(9)), "host".into()).expect("a clock")
}

fn def() -> TrackDefOwned {
    TrackDefOwned {
        number: TRACK,
        key: ww_tape::track_key(0xfeed, &[Segment::Name("events")]),
        clock: HOST,
        dimensions: vec![],
        items: ItemsOwned::Numbers { element: ElementDesc::of_scalar(Scalar::U8, 1), unit: None },
        label: "events".into(),
        repeat: TrackRepeat::Stream,
        kind: TrackKindOwned::Events(EventsDef { ends: Ends::Instants, flags: false }),
        owner: SOURCE.to_tape().0,
        relations: vec![],
        defined_twice: false,
    }
}

fn id() -> TrackId {
    track_def_id(&def())
}

/// A sink into a new run, with the track defined.
fn sink(store: &Store) -> (RunId, StoreSink) {
    let input = Input {
        track: TrackNum::new(999),
        run: eventfull_feed_api::RunId { record: SOURCE.record, nonce: SOURCE.nonce },
        first_item: ItemNum::ZERO,
        by_module: false,
    };
    let mut sink = StoreSink::for_app(begin(store, "copy"), &[input]).expect("a sink");
    sink.define(&DescribeOwned::Clock(clock_to_tape(HOST.get(), &clock()))).expect("the clock");
    sink.define(&DescribeOwned::Track(def())).expect("the track");
    (sink.writer().id(), sink)
}

/// Item `n` of the feed; three of them start at each tick.
fn push(sink: &mut StoreSink, n: u64, payload: &[u8]) {
    let at = Tick(i64::try_from(n / 3).expect("small"));
    sink.push(TRACK, EventRef { start: at, end: at, flags: 0, payload, relations: &[] })
        .expect("an item");
}

fn skip(sink: &mut StoreSink, first: u64, items: u64, cause: GapCause) {
    sink.gap(Gap { track: TRACK, first_item: ItemNum::new(first), items, cause }).expect("a gap");
}

fn find(numbers: &FeedNumbers, item: u64) -> StoredItem {
    numbers.stored_item(ItemNum::new(item))
}

fn here(item: u64) -> StoredItem {
    StoredItem::Here(ItemNum::new(item))
}

fn read(store: &Store, run: RunId) -> FeedNumbers {
    FeedNumbers::read(store, run, id()).expect("the numbers read")
}

fn follow(numbers: &mut FeedNumbers, store: &Store, run: RunId) -> Result<(), SinkError> {
    numbers.follow(&store.read_relations(run).expect("a run to read"))
}

/// The definition of the list of numbers in `run`.
fn list_of(store: &Store, run: RunId) -> TrackDefOwned {
    let described = store.described(run).expect("described");
    let is_list = |d: &&TrackDefOwned| d.dimensions.iter().any(|d| d.name == FEED_DIMENSION);
    described.tracks.values().find(is_list).cloned().expect("a list of numbers")
}

/// Numbers that depend on `seed` alone (splitmix64).
struct Random(u64);

impl Random {
    fn below(&mut self, end: u64) -> u64 {
        self.0 = self.0.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let z = (self.0 ^ (self.0 >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        let z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        (z ^ (z >> 31)) % end
    }

    fn noise(&mut self, bytes: u64) -> Vec<u8> {
        (0..bytes).map(|_| u8::try_from(self.below(256)).expect("a byte")).collect()
    }
}

/// Feeds 10 to 60 items or a gap, now and then two gaps in a row, from item `next` on. Returns the item after them.
fn feed_some(sink: &mut StoreSink, random: &mut Random, mut next: u64, bytes: u64) -> u64 {
    for _ in 0..random.below(3) {
        let items = 1 + random.below(9);
        let cause = if random.below(2) == 0 {
            GapCause::Removed
        } else {
            GapCause::MemoryLimit
        };
        skip(sink, next, items, cause);
        next += items;
    }
    for _ in 0..10 + random.below(50) {
        push(sink, next, &random.noise(bytes));
        next += 1;
    }
    next
}

#[test]
fn numbers_followed_in_steps_are_those_read_at_once() {
    for seed in 0..20 {
        let mut random = Random(seed);
        let store = memory();
        let (run, mut sink) = sink(&store);
        let mut followed = read(&store, run);
        assert_eq!(followed.source(), Some(SOURCE), "known before the first item, seed {seed}");
        let mut next = 0;
        for step in 0..12 {
            next = feed_some(&mut sink, &mut random, next, 8);
            if random.below(3) > 0 {
                follow(&mut followed, &store, run).expect("follows");
                assert_eq!(followed, read(&store, run), "seed {seed}, step {step}");
            }
        }
        skip(&mut sink, next, 4, GapCause::Damaged);
        sink.end(TRACK, &HowOwned::Finished).expect("ends");
        sink.close(FeedEnd::Finished).expect("closes");
        follow(&mut followed, &store, run).expect("follows");
        assert_eq!(followed, read(&store, run), "seed {seed}, closed");
        assert_eq!(find(&followed, next + 3), StoredItem::LeftOut, "the last gap, seed {seed}");
        let before = followed.clone();
        follow(&mut followed, &store, run).expect("follows");
        assert_eq!(followed, before, "nothing new, seed {seed}");
    }
}

#[test]
fn a_follower_keeps_what_the_memory_limit_dropped_and_invents_nothing() {
    for seed in 0..3 {
        let mut random = Random(seed);
        let store = Store::memory(StoreOptions::deterministic(), MemoryBound::dropping(MEMORY_BYTES_MIN)).expect("a memory store");
        let (run, mut sink) = sink(&store);
        let mut followed = read(&store, run);
        // it looks once at the start, and again when all that it saw is gone
        let mut seldom = followed.clone();
        let dropped = || store.memory_held().expect("in memory").expect("held").dropped_pieces;
        let mut next = 0;
        for step in 0.. {
            assert!(step < 400, "the limit never dropped enough");
            next = feed_some(&mut sink, &mut random, next, 900);
            follow(&mut followed, &store, run).expect("follows");
            if step == 0 {
                follow(&mut seldom, &store, run).expect("follows");
            }
            if dropped() > 20 {
                break;
            }
        }
        follow(&mut seldom, &store, run).expect("follows");
        let fresh = read(&store, run);
        assert_eq!(find(&fresh, 0), StoredItem::Forgotten, "its list is dropped, seed {seed}");
        assert_eq!(seldom, fresh, "it missed a part, so it knows what a new reader does, seed {seed}");
        let mut known = 0;
        for item in 0..next {
            let truth = sink.stored_item(TRACK, ItemNum::new(item)).expect("a track of the sink");
            // the last items are not sealed yet
            assert!([truth, StoredItem::Ahead].contains(&find(&followed, item)), "item {item}, followed, seed {seed}");
            let found = find(&fresh, item);
            assert!(
                [truth, StoredItem::Ahead, StoredItem::Forgotten].contains(&found),
                "item {item}: {found:?} is not {truth:?}, seed {seed}"
            );
            known += u64::from(found.item().is_some());
        }
        assert!(known > 0, "each piece says the numbers again, seed {seed}");
    }
}

#[test]
fn a_store_opened_again_says_the_same_numbers() {
    let folder = tempfile::tempdir().expect("a folder");
    let path = folder.path().join("p.wwt");
    let store = Store::open(&path, StoreOptions::deterministic()).expect("a project file");
    let (run, mut sink) = sink(&store);
    let mut random = Random(7);
    let next = (0..5).fold(0, |next, _| feed_some(&mut sink, &mut random, next, 8));
    let mut followed = read(&store, run);
    feed_some(&mut sink, &mut random, next, 8);
    sink.end(TRACK, &HowOwned::Finished).expect("ends");
    sink.close(FeedEnd::Finished).expect("closes");
    let written = read(&store, run);
    drop(store);
    let store = Store::open(&path, StoreOptions::deterministic()).expect("opens again");
    assert_eq!(read(&store, run), written, "read anew");
    follow(&mut followed, &store, run).expect("follows");
    assert_eq!(followed, written, "a reader goes on in the store opened again");
    assert_eq!(followed.source(), Some(SOURCE), "the run it came from");
}

#[test]
fn a_crash_behind_the_definition_leaves_the_source() {
    let folder = tempfile::tempdir().expect("a folder");
    let [path, copy] = ["p.wwt", "crashed.wwt"].map(|name| folder.path().join(name));
    let store = Store::open(&path, StoreOptions::deterministic()).expect("a project file");
    let (run, sink) = sink(&store);
    store.project().flush().expect("what is written so far");
    // the file as a crash leaves it: the track and its list are defined, and neither has an item
    std::fs::copy(&path, &copy).expect("a copy");
    drop(sink);
    let crashed = Store::open(&copy, StoreOptions::deterministic()).expect("opens again");
    let numbers = read(&crashed, run);
    assert_eq!(numbers.source(), Some(SOURCE), "the origin of the list says it");
    assert_eq!((find(&numbers, 0), numbers.missing()), (StoredItem::Ahead, &[][..]), "nothing came, nothing lacks");
    assert_eq!(numbers.feed_item(ItemNum::ZERO), Some(ItemNum::ZERO), "equal from the start on");
}

#[test]
fn a_list_that_does_not_name_its_source_is_refused() {
    let named = |name: &str, value: &str| vec![(name.to_owned(), value.to_owned())];
    let good = format!("{}{:016x}", "03".repeat(16), SOURCE.nonce);
    let wrong = [
        named("other", &good),
        named("source_run", ""),
        named("source_run", &good[1..]),
        named("source_run", &"x".repeat(48)),
    ];
    for rows in wrong {
        let store = memory();
        let (run, mut sink) = sink(&store);
        push(&mut sink, 0, &[1]);
        let list = track_def_id(&list_of(&store, run));
        sink.writer().origin(list, &rows).expect("another origin");
        let refused = FeedNumbers::read(&store, run, id());
        assert!(
            matches!(refused, Err(SinkError::Shifts(track)) if track == id()),
            "never read as numbers of its own, {rows:?}: {refused:?}"
        );
    }
}

/// A run with a track of one item and a list that this test writes, whose first stretch is right.
fn forged(store: &Store) -> (StoreWriter, EventsWriter) {
    let made = memory();
    let (from, _sink) = sink(&made);
    let list = list_of(&made, from);
    let mut writer = begin(store, "forged");
    let run = writer.id();
    let clock = ClockNum::new(writer.add_clock(&clock()).expect("a clock"));
    let own = |def: TrackDefOwned, number| TrackDefOwned { number: TrackNum::new(number), clock, owner: [0; 32], ..def };
    let mut list = own(list, 1);
    list.relations[0].target = Some(RelationTarget { run: run.record, track: ww_tape::TrackId::new(id().0) });
    let good = format!("{}{:016x}", "03".repeat(16), SOURCE.nonce);
    writer.origin(track_def_id(&list), &[("source_run".to_owned(), good)]).expect("the source");
    let mut list = writer.add_feed_numbers_track(&list, id()).expect("a list");
    stretch(&mut list, (0, 0), vec![]);
    let mut items = writer.add_events_track(&own(def(), 2)).expect("a track");
    items.push(Tick(0), Tick(0), 0, &[1]).expect("an item");
    items.seal().expect("sealed");
    (writer, list)
}

fn stretch(list: &mut EventsWriter, (feed, stored): (u64, u64), left_out: Vec<LeftOut>) {
    let item = ItemRef { run: SOURCE, track: id(), ordinal: feed };
    let payload = FeedStretchOwned { item, left_out }.to_ww_bytes_owned().expect("encodes");
    list.push_related(Tick(0), Tick(0), 0, &payload, &[stored]).expect("an item of the list");
    list.seal().expect("sealed");
}

/// `count` causes of one item each, each another than the one before.
fn causes(count: usize) -> Vec<LeftOut> {
    let two = [LeftOutCause::Removed, LeftOutCause::Damaged];
    two.into_iter().cycle().take(count).map(|cause| LeftOut { cause, items: 1 }).collect()
}

#[test]
fn a_list_past_a_limit_is_refused_and_nothing_of_it_is_kept() {
    type Forge = fn(&mut EventsWriter);
    let cases: [(ListLimit, Forge); 3] = [
        (ListLimit::StretchBytes, |list| {
            stretch(list, (4, 1), causes(3));
            list.push_related(Tick(0), Tick(0), 0, &[0; 5_000], &[1]).expect("an item of the list");
            list.seal().expect("sealed");
        }),
        (ListLimit::Causes, |list| stretch(list, (258, 1), causes(257))),
        (ListLimit::Shifts, |list| (1..=257).for_each(|n| stretch(list, (1 + n * 256, 1), causes(256)))),
    ];
    for (past, forge) in cases {
        let store = memory();
        let (writer, mut list) = forged(&store);
        let run = writer.id();
        let mut followed = read(&store, run);
        assert_eq!((find(&followed, 0), followed.source()), (here(0), Some(SOURCE)), "a good list up to here");
        let before = followed.clone();
        forge(&mut list);
        for refused in [follow(&mut followed, &store, run), FeedNumbers::read(&store, run, id()).map(drop)] {
            assert!(
                matches!(refused, Err(SinkError::ListTooLarge { track, limit }) if track == id() && limit == past),
                "{past:?}: {refused:?}"
            );
        }
        assert_eq!(followed, before, "as before the read, {past:?}");
    }
}

#[test]
fn a_list_that_contradicts_itself_is_refused_and_nothing_of_it_is_kept() {
    type Forge = fn(&mut EventsWriter);
    let cases: [(&str, Forge); 3] = [
        ("a cause that is not told", |list| stretch(list, (4, 1), causes(2))),
        ("an item that the run does not hold", |list| stretch(list, (8, 5), causes(3))),
        ("a number of the feed before the last one", |list| {
            stretch(list, (4, 1), causes(3));
            stretch(list, (3, 1), vec![]);
        }),
    ];
    for (what, forge) in cases {
        let store = memory();
        let (writer, mut list) = forged(&store);
        let run = writer.id();
        let mut followed = read(&store, run);
        let before = followed.clone();
        forge(&mut list);
        let refused = follow(&mut followed, &store, run);
        assert!(matches!(refused, Err(SinkError::Shifts(track)) if track == id()), "{what}: {refused:?}");
        assert_eq!(followed, before, "as before the read: {what}");
    }
}
