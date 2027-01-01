//! What a store supplies to a feed: marks, late items, definitions, several runs (FEED-5).

use std::collections::{BTreeMap, BTreeSet};
use std::ops::Range;
use std::sync::Arc;
use std::task::{Context, Poll, Waker};
use std::time::Duration;

use eventfull_feed::{Begin, News, Receiver, Sender, Source as _};
use eventfull_feed_api::{GapCause, HowOwned, Input, Limits, Next};
use eventfull_feed_store::{SourceError, StoreSource, StoreTrack};
use eventfull_store::describe::track_def_id;
use eventfull_store::{
    Behind, CloseAs, EventsOptions, EventsWriter, MEMORY_BYTES_MIN, MemoryBound, Pressure, Store, StoreOptions, StoreWriter,
};
use eventfull_time::{Clock, ClockKey, ClockMap, ClockOrigin, MapSegment, Rate, Tick};
use exact_units::Fixed;
use shrink_wrap::prelude::UNib32;
use ww_tape::samples::Scalar;
use ww_tape::{
    ClockNum, DescribeOwned, ElementDesc, EventsDef, ItemNum, ItemsOwned, Magnitude, Ratio64, RelationDefOwned, RelationIndex,
    RelationTarget, RelationValues, Segment, StatePolicy, TrackDefOwned, TrackKindOwned, TrackNum, TrackRepeat,
};
use ww_version::{FullVersionOwned, VersionOwned};

use crate::feed::{DELAY_MAX, next_of, tracks};
use crate::made::{Writing, begin, held, memory};

/// What a receiver that checks everything takes from a store's source, without a link between.
pub struct Reads {
    pub sender: Sender<StoreSource>,
    pub receiver: Receiver,
    pub inputs: Vec<Input>,
    pub begin: Begin,
}

impl Reads {
    pub fn new(store: &Arc<Store>, tracks: Vec<StoreTrack>) -> Self {
        Self::with(store, tracks, Pressure::Everything, Limits::DEFAULT)
    }

    pub fn with(store: &Arc<Store>, tracks: Vec<StoreTrack>, pressure: Pressure, limits: Limits) -> Self {
        let mut source = StoreSource::new(Arc::clone(store), tracks, pressure);
        let inputs = source.inputs().expect("what the other side attaches");
        let begin = Begin { go_on: vec![], limits, delay_max: DELAY_MAX, wanted: vec![] };
        let mut receiver = Receiver::new(limits);
        receiver.begin_inputs(&inputs);
        let mut sender = Sender::new(source);
        sender.begin(&begin).expect("the source begins");
        Self { sender, receiver, inputs, begin }
    }

    /// What the next `frames` frames say, or as many as there are at `now`.
    pub fn frames(&mut self, frames: usize, now: Duration) -> Vec<News> {
        let mut cx = Context::from_waker(Waker::noop());
        let mut news = Vec::new();
        for _ in 0..frames {
            match self.sender.poll_frame(&mut cx, now) {
                Poll::Ready(Ok(Some(frame))) => {
                    news.extend(self.receiver.take(frame).expect("a frame a receiver takes"));
                    news.extend(self.receiver.waiting());
                }
                Poll::Ready(Ok(None)) | Poll::Pending => break,
                Poll::Ready(Err(e)) => panic!("the source failed: {e:?}"),
            }
        }
        news
    }

    /// All there is at `now`.
    pub fn all(&mut self, now: Duration) -> Vec<News> {
        self.frames(usize::MAX, now)
    }

    /// Begins again where the receiver is, as after a broken link.
    pub fn resume(&mut self) {
        let positions = self.receiver.begin_inputs(&self.inputs);
        self.begin.go_on = next_of(&self.inputs, positions);
        self.sender.begin(&self.begin).expect("the source begins again");
    }
}

pub fn clock(key: u64, label: &str) -> Clock {
    Clock::with_tick_resolution(ClockKey(key), ClockOrigin::Boot, Rate::new(Magnitude::pow10(9)), label.into()).expect("a clock")
}

/// A run with one clock, number 1.
pub fn recorder(store: &Store, name: &str) -> StoreWriter {
    let mut writer = begin(store, name);
    assert_eq!(writer.add_clock(&clock(1, "host")).expect("a clock"), 1, "the number the tracks name");
    writer
}

/// An events track of instants on clock 1.
pub fn instants(number: u32, name: &str) -> TrackDefOwned {
    TrackDefOwned {
        number: TrackNum::new(number),
        key: ww_tape::track_key(0xfeed, &[Segment::Name(name)]),
        clock: ClockNum::new(1),
        dimensions: vec![],
        items: ItemsOwned::Numbers { element: ElementDesc::of_scalar(Scalar::U8, 1), unit: None },
        label: name.into(),
        repeat: TrackRepeat::Stream,
        kind: TrackKindOwned::Events(EventsDef::INSTANTS),
        owner: [0; 32],
        relations: vec![],
        defined_twice: false,
    }
}

/// The track, whose items are final as they come: one before the newest is late.
pub fn add(writer: &mut StoreWriter, def: &TrackDefOwned) -> EventsWriter {
    let options = EventsOptions { window: Some(0), ..Default::default() };
    writer.add_events_track_with(def, options).expect("a track")
}

/// Track `def` of the run of `writer`, from its first item on, as track `number` of a feed.
pub fn sent(writer: &StoreWriter, number: u32, def: &TrackDefOwned) -> StoreTrack {
    StoreTrack {
        number: TrackNum::new(number),
        run: writer.id(),
        id: track_def_id(def),
        first_item: ItemNum::ZERO,
        known_to: None,
    }
}

/// Writes items `items`, each at ten times its number, which is its payload.
fn write(track: &mut EventsWriter, items: Range<i64>) {
    for i in items {
        track.push(Tick(i * 10), Tick(i * 10), 0, &i.to_le_bytes()).expect("an event");
    }
}

/// The numbers [write] gave as payloads that arrived on track `number`.
pub fn arrived(news: &[News], number: u32) -> Vec<i64> {
    let mut all = Vec::new();
    for n in news {
        if let News::Events(batch) = n
            && batch.track.get() == number
        {
            all.extend(batch.items.payloads().map(|p| i64::from_le_bytes(p.try_into().expect("8 bytes"))));
        }
    }
    all
}

/// The marks of track `number`.
fn marks(news: &[News], number: u32) -> Vec<i64> {
    let of = |n: &News| match n {
        News::Mark(m) if m.track.get() == number => Some(m.until.0),
        _ => None,
    };
    news.iter().filter_map(of).collect()
}

/// The gaps of track `number`: first item, how many, why.
pub fn gaps(news: &[News], number: u32) -> Vec<(u64, u64, GapCause)> {
    let of = |n: &News| match n {
        News::Gap(g) if g.track.get() == number => Some((g.first_item.get(), g.items, g.cause)),
        _ => None,
    };
    news.iter().filter_map(of).collect()
}

/// How often it was said that items came too late, and how many there were.
fn late(news: &[News]) -> Vec<u64> {
    let of = |n: &News| if let News::Late(l) = n { Some(l.items) } else { None };
    news.iter().filter_map(of).collect()
}

/// The definitions in the order they came.
fn definitions(news: &[News]) -> Vec<&DescribeOwned> {
    let mut all = Vec::new();
    for n in news {
        if let News::Define(d) = n {
            all.push(&**d);
        }
    }
    all
}

fn blocks(news: &[News]) -> usize {
    news.iter().filter(|n| matches!(n, News::Events(_) | News::Samples(_))).count()
}

#[test]
fn nothing_comes_before_the_source_begins() {
    let store = memory();
    let mut writer = recorder(&store, "recorder");
    let def = instants(1, "events");
    write(&mut add(&mut writer, &def), 0..10);
    let mut source = StoreSource::new(Arc::clone(&store), vec![sent(&writer, 1, &def)], Pressure::Everything);
    let mut cx = Context::from_waker(Waker::noop());
    assert!(source.poll_next(&mut cx, Duration::ZERO).is_pending(), "not begun");
    assert_eq!(source.wake_at(), None, "and nothing to wait for");
}

#[test]
fn after_each_chunk_a_mark_says_where_the_next_item_starts() {
    let store = memory();
    let mut writer = recorder(&store, "recorder");
    let def = instants(1, "events");
    let mut track = add(&mut writer, &def);
    write(&mut track, 0..120);
    drop(track);
    writer.close(CloseAs::Closed).expect("closes");
    let news = Reads::new(&store, vec![sent(&writer, 1, &def)]).all(Duration::ZERO);
    assert_eq!(arrived(&news, 1), (0..120).collect::<Vec<_>>(), "every item");
    let mut after = Vec::new();
    for pair in news.windows(2) {
        if let [News::Events(_), News::Mark(mark)] = pair {
            after.push(mark.until.0);
        }
    }
    assert_eq!(after.get(..2), Some(&[500, 1000][..]), "chunks of 50 items, 10 ticks apart: {after:?}");
}

#[test]
fn a_track_without_items_is_marked_as_the_run_is_written_further() {
    let store = memory();
    let mut writer = recorder(&store, "recorder");
    let (busy, quiet) = (instants(1, "busy"), instants(2, "quiet"));
    let mut track = add(&mut writer, &busy);
    let _open = add(&mut writer, &quiet);
    let mut reads = Reads::new(&store, vec![sent(&writer, 1, &busy), sent(&writer, 2, &quiet)]);
    reads.all(Duration::ZERO);

    writer.cover_to(&clock(1, "host"), Tick(5000));
    let seen = Duration::from_millis(5);
    assert_eq!(marks(&reads.all(seen), 2), vec![], "a mark alone waits for others");
    assert_eq!(reads.sender.wake_at(), Some(seen + DELAY_MAX), "no longer than an item does");
    let news = reads.all(seen + DELAY_MAX);
    assert_eq!((marks(&news, 1), marks(&news, 2)), (vec![5000], vec![5000]), "both are complete up to there");
    assert_eq!(reads.sender.wake_at(), None, "nothing waits any more");

    write(&mut track, 500..550);
    writer.cover_to(&clock(1, "host"), Tick(6000));
    let news = reads.all(seen + DELAY_MAX);
    assert_eq!(arrived(&news, 1).len(), 50, "a chunk goes at once");
    assert_eq!(marks(&news, 2), vec![], "the track without items waits for others");
    assert_eq!(marks(&reads.all(seen + DELAY_MAX * 2), 2), vec![6000], "no longer than an item does");
}

#[test]
fn many_blocks_bring_one_mark_of_a_track_without_items() {
    let store = memory();
    let mut writer = recorder(&store, "recorder");
    let (busy, quiet) = (instants(1, "busy"), instants(2, "quiet"));
    let mut track = add(&mut writer, &busy);
    let _open = add(&mut writer, &quiet);
    let mut reads = Reads::new(&store, vec![sent(&writer, 1, &busy), sent(&writer, 2, &quiet)]);
    let mut news = Vec::new();
    for i in 0..10 {
        write(&mut track, i * 50..(i + 1) * 50);
        writer.cover_to(&clock(1, "host"), Tick((i + 1) * 500));
        news.extend(reads.all(Duration::from_millis(i.unsigned_abs())));
    }
    assert!(blocks(&news) >= 9, "a chunk goes as it is sealed");
    assert_eq!(marks(&news, 2), vec![], "none has waited long enough");
    assert_eq!(marks(&reads.all(DELAY_MAX), 2), vec![5000], "the newest for all of them");
}

#[test]
fn an_item_waits_from_its_own_time_and_not_from_that_of_one_already_given() {
    let store = memory();
    let mut writer = recorder(&store, "recorder");
    let def = instants(1, "events");
    let mut track = add(&mut writer, &def);
    let mut reads = Reads::new(&store, vec![sent(&writer, 1, &def)]);
    write(&mut track, 0..30);
    assert_eq!(arrived(&reads.all(Duration::ZERO), 1), vec![], "they wait for others");
    write(&mut track, 30..60);
    let later = DELAY_MAX / 2;
    assert_eq!(arrived(&reads.all(later), 1).len(), 50, "a chunk goes at once");
    assert_eq!(arrived(&reads.all(DELAY_MAX), 1), vec![], "the 10 after it came later");
    assert_eq!(reads.sender.wake_at(), Some(later + DELAY_MAX), "and wait from then on");
    let last = arrived(&reads.all(later + DELAY_MAX), 1);
    assert_eq!(last, (50..60).collect::<Vec<_>>(), "no longer than that");
}

#[test]
fn an_item_waits_no_longer_though_another_track_brings_earlier_ones() {
    let store = memory();
    let mut writer = recorder(&store, "recorder");
    let (lagging, ahead) = (instants(1, "lagging"), instants(2, "ahead"));
    let (mut first, mut second) = (add(&mut writer, &lagging), add(&mut writer, &ahead));
    // in real time the source looks at the run before each item it gives
    let pressure = Pressure::RealTime { behind_max: Behind::Items(100_000) };
    let sent = vec![sent(&writer, 1, &lagging), sent(&writer, 2, &ahead)];
    let mut reads = Reads::with(&store, sent, pressure, Limits::DEFAULT);
    write(&mut first, 0..1);
    write(&mut second, 1_000_000..1_000_001);
    let mut news = reads.all(Duration::ZERO);
    assert_eq!(blocks(&news), 0, "both wait");
    for i in 1..20 {
        write(&mut first, i..i + 1);
        news.extend(reads.frames(1, DELAY_MAX));
    }
    news.extend(reads.all(DELAY_MAX));
    assert_eq!(arrived(&news, 1), (0..20).collect::<Vec<_>>(), "the earlier ones");
    assert_eq!(arrived(&news, 2), vec![1_000_000], "and the one that waited as long");
}

#[test]
fn no_item_starts_before_a_mark_given_whatever_the_moment_a_feed_breaks() {
    for frames in 1..30 {
        let store = memory();
        let mut writer = recorder(&store, "recorder");
        let def = instants(1, "events");
        let mut track = add(&mut writer, &def);
        write(&mut track, 0..130);
        let mut reads = Reads::new(&store, vec![sent(&writer, 1, &def)]);
        let mut news = reads.frames(frames, Duration::ZERO);
        news.extend(reads.frames(frames, DELAY_MAX));
        reads.resume();
        write(&mut track, 130..200);
        news.extend(reads.all(DELAY_MAX));
        drop(track);
        writer.close(CloseAs::Closed).expect("closes");
        news.extend(reads.all(DELAY_MAX * 2));

        let mut mark = i64::MIN;
        for n in &news {
            match n {
                News::Mark(m) => {
                    assert!(m.until.0 > mark, "broken after {frames} frames: mark {} after {mark}", m.until.0);
                    mark = m.until.0;
                }
                News::Events(batch) => {
                    let first = batch.items.starts.first().copied();
                    assert!(first >= Some(mark), "broken after {frames} frames: an item at {first:?}, complete to {mark}");
                }
                _ => {}
            }
        }
        assert_eq!(arrived(&news, 1), (0..200).collect::<Vec<_>>(), "broken after {frames} frames: each item once");
        assert!(reads.receiver.is_finished(), "broken after {frames} frames: the feed ends with the run");
    }
}

#[test]
fn late_items_are_counted_and_neither_sent_nor_a_gap() {
    let store = memory();
    let mut writer = recorder(&store, "recorder");
    let def = instants(1, "events");
    let mut track = add(&mut writer, &def);
    write(&mut track, 10..12);
    write(&mut track, 5..7);
    let mut reads = Reads::new(&store, vec![sent(&writer, 1, &def)]);
    let mut news = reads.all(Duration::ZERO);
    news.extend(reads.all(DELAY_MAX));
    assert_eq!(late(&news), vec![2], "items 5 and 6 came after 11");
    assert_eq!(arrived(&news, 1), vec![10, 11], "the items of the run");

    write(&mut track, 7..8);
    let seen = DELAY_MAX * 2;
    assert_eq!(late(&reads.all(seen)), vec![], "a count alone waits for others");
    let more = reads.all(seen + DELAY_MAX);
    assert_eq!(late(&more), vec![3], "said again once it has grown");
    news.extend(more);

    drop(track);
    writer.close(CloseAs::Closed).expect("closes");
    news.extend(reads.all(seen + DELAY_MAX));
    assert_eq!(gaps(&news, 1), vec![], "no number of the run is missing");
    let Some(News::End(end)) = news.last() else {
        panic!("the track ends last: {:?}", news.last());
    };
    assert_eq!((end.items.get(), &end.how), (2, &HowOwned::Finished), "with the items it has had");
}

#[test]
fn a_typed_track_brings_its_types_and_an_untyped_one_brings_none() {
    let store = memory();
    let mut writer = recorder(&store, "recorder");
    let hash = eventfull_core::SNAPSHOT_API_HASH.to_vec();
    writer.add_bundle(&hash, eventfull_core::SNAPSHOT_BUNDLE).expect("a bundle");
    let plain = instants(1, "plain");
    let typed = |number, name| TrackDefOwned {
        items: ItemsOwned::WireWeaver {
            api: FullVersionOwned::new("test_api".into(), VersionOwned::new(1, 0, 0)),
            bundle: hash.clone(),
            path: vec![UNib32(number)],
            keys: vec![],
            item: None,
            wire: Some(ww_tape::WireVersion::new(1, 0)),
        },
        ..instants(number, name)
    };
    let (one, two) = (typed(2, "one"), typed(3, "two"));
    for def in [&plain, &one, &two] {
        write(&mut add(&mut writer, def), 0..60);
    }
    writer.close(CloseAs::Closed).expect("closes");

    let news = Reads::new(&store, vec![sent(&writer, 1, &plain)]).all(Duration::ZERO);
    let bundle = |d: &&DescribeOwned| matches!(d, DescribeOwned::Bundle { .. });
    assert_eq!(definitions(&news).into_iter().filter(bundle).count(), 0, "no type to know");

    let news = Reads::new(&store, vec![sent(&writer, 8, &one), sent(&writer, 9, &two)]).all(Duration::ZERO);
    let all = definitions(&news);
    let bundles: Vec<_> = all.iter().copied().filter(bundle).collect();
    let want = DescribeOwned::Bundle { hash, bytes: eventfull_core::SNAPSHOT_BUNDLE.to_vec() };
    assert_eq!(bundles, vec![&want], "once for both tracks");
    let place = |what: &dyn Fn(&DescribeOwned) -> bool| all.iter().position(|d| what(d));
    let first_track = place(&|d| matches!(d, DescribeOwned::Track(_)));
    assert!(place(&|d| *d == want) < first_track, "before the tracks that need it");
    for (number, def) in [(8, &one), (9, &two)] {
        let items = all.iter().find_map(|d| match d {
            DescribeOwned::Track(t) if t.number.get() == number => Some(&t.items),
            _ => None,
        });
        assert_eq!(items, Some(&def.items), "the type of its items");
        assert_eq!(arrived(&news, number), (0..60).collect::<Vec<_>>(), "its items");
    }
}

#[test]
fn relations_keep_their_definitions_and_values_however_a_chunk_is_cut() {
    let store = memory();
    let mut writer = recorder(&store, "recorder");
    let relation = |name: &str, target, values, monotone, index| RelationDefOwned { name: name.into(), target, values, monotone, index };
    let target = Some(RelationTarget { run: [7; 16], track: ww_tape::TrackId::new(99) });
    let def = TrackDefOwned {
        relations: vec![
            relation("parent", target, RelationValues::Stored, true, RelationIndex::Range),
            relation("context", target, RelationValues::None, false, RelationIndex::None),
            relation("key", None, RelationValues::Stored, false, RelationIndex::None),
        ],
        ..instants(1, "events")
    };
    let mut track = add(&mut writer, &def);
    let values = |i: u64| [i / 3, i * 7 % 13];
    for i in 0..120_u64 {
        let at = Tick(i64::try_from(i).expect("small") * 10);
        track.push_related(at, at, 0, &i.to_le_bytes(), &values(i)).expect("an event");
    }
    drop(track);
    writer.close(CloseAs::Closed).expect("closes");

    // 50 items of a chunk take 50 * (24 + 2 * 8 + 8) = 2400 bytes unpacked
    let small = Limits { unpacked: Fixed::new(1500), ..Limits::DEFAULT };
    let mut counts = Vec::new();
    for limits in [Limits::DEFAULT, small] {
        let news = Reads::with(&store, vec![sent(&writer, 1, &def)], Pressure::Everything, limits).all(Duration::ZERO);
        let track = definitions(&news)
            .into_iter()
            .find_map(|d| if let DescribeOwned::Track(t) = d { Some(t) } else { None });
        assert_eq!(
            track.map(|t| &t.relations),
            Some(&def.relations),
            "every relation is defined, one without values too"
        );
        let mut relations = vec![Vec::<u64>::new(); 2];
        for n in &news {
            if let News::Events(batch) = n {
                assert_eq!(batch.items.relations.len(), 2, "a column for each relation that keeps values");
                relations.iter_mut().zip(&batch.items.relations).for_each(|(all, part)| all.extend(part));
            }
        }
        let want: Vec<Vec<u64>> = (0..2).map(|r| (0..120).map(|i| values(i)[r]).collect()).collect();
        assert_eq!(relations, want, "the value of each item");
        counts.push(blocks(&news));
    }
    assert!(counts[0] < counts[1], "the small blocks are more: {counts:?}");
}

#[test]
fn a_track_brings_the_clocks_its_clock_maps_to_and_no_others() {
    let store = memory();
    let mut writer = begin(&store, "recorder");
    for (key, label) in [(2, "device"), (3, "alone"), (1, "host")] {
        writer.add_clock(&clock(key, label)).expect("a clock");
    }
    let segment = MapSegment::new(Tick(0), None, Tick(500), Ratio64::ONE, 3).expect("a segment");
    writer
        .add_map(&ClockMap::new(ClockKey(2), ClockKey(1), vec![segment]).expect("a map"))
        .expect("a map of two clocks of the run");
    let def = instants(1, "events");
    write(&mut add(&mut writer, &def), 0..5);
    writer.close(CloseAs::Closed).expect("closes");

    let news = Reads::new(&store, vec![sent(&writer, 4, &def)]).all(Duration::ZERO);
    let mut clocks = BTreeMap::new();
    let mut order = Vec::new();
    for d in definitions(&news) {
        // a name not found is one used before its definition
        let name = |n: &ClockNum| -> String { clocks.get(n).cloned().expect("a clock defined before") };
        match d {
            DescribeOwned::Clock(c) => {
                clocks.insert(c.number, c.label.clone());
                order.push(c.label.clone());
            }
            DescribeOwned::Map(m) => {
                order.push(format!("{} to {}", name(&m.from), name(&m.to)));
                let [s] = m.segments.as_slice() else {
                    panic!("one segment: {:?}", m.segments);
                };
                assert_eq!((s.a0, s.a1, s.b0, s.slope, s.error), (0, None, 500, Ratio64::ONE, 3), "the map of the run");
            }
            DescribeOwned::Track(t) => order.push(format!("track {} on {}", t.number.get(), name(&t.clock))),
            other => panic!("not needed: {other:?}"),
        }
    }
    assert_eq!(order, ["device", "host", "device to host", "track 4 on device"], "each after those it names");
}

#[test]
fn a_clock_and_a_map_that_come_while_the_run_is_written_are_sent() {
    let store = memory();
    let mut writer = begin(&store, "recorder");
    writer.add_clock(&clock(2, "device")).expect("a clock");
    let def = instants(1, "events");
    let mut track = add(&mut writer, &def);
    let mut reads = Reads::new(&store, vec![sent(&writer, 4, &def)]);
    write(&mut track, 0..60);
    let first = reads.all(Duration::ZERO);
    let of = |news: &[News]| -> Vec<String> {
        let name = |d: &DescribeOwned| match d {
            DescribeOwned::Clock(c) => c.label.clone(),
            DescribeOwned::Map(m) => format!("map to {}", m.segments.first().expect("a segment").b0),
            DescribeOwned::Track(t) => t.label.clone(),
            other => panic!("not needed: {other:?}"),
        };
        definitions(news).into_iter().map(name).collect()
    };
    assert_eq!(of(&first), ["device", "events"], "what the run had");

    // as a recorder that knows its host clock at the end
    let map = |to| {
        let segment = MapSegment::new(Tick(0), None, Tick(to), Ratio64::ONE, 3).expect("a segment");
        ClockMap::new(ClockKey(2), ClockKey(1), vec![segment]).expect("a map")
    };
    writer.add_clock(&clock(1, "host")).expect("a clock");
    writer.add_map(&map(500)).expect("a map of two clocks of the run");
    assert_eq!(of(&reads.all(Duration::ZERO)), ["host", "map to 500"], "without an item more");
    writer.add_map(&map(700)).expect("a better one");
    drop(track);
    writer.close(CloseAs::Closed).expect("closes");
    let last = reads.all(Duration::ZERO);
    assert_eq!(of(&last), ["map to 700"], "it replaces the first");
    let place = |what: &dyn Fn(&News) -> bool| last.iter().position(what);
    let map = place(&|n| matches!(n, News::Define(_)));
    assert!(map.is_some() && map < place(&|n| matches!(n, News::End(_))), "before the track ends: {last:?}");
}

#[test]
fn runs_with_equal_tracks_and_clocks_stay_apart() {
    let store = memory();
    let def = instants(1, "events");
    let mut first = recorder(&store, "first");
    write(&mut add(&mut first, &def), 0..70);
    first.close(CloseAs::Closed).expect("closes");
    let mut second = recorder(&store, "second");
    let mut track = add(&mut second, &def);
    write(&mut track, 1000..1010);

    let mut reads = Reads::new(&store, vec![sent(&first, 1, &def), sent(&second, 2, &def)]);
    let mut news = reads.all(Duration::ZERO);
    news.extend(reads.all(DELAY_MAX));
    let ended = |news: &[News]| -> Vec<u32> {
        let of = |n: &News| if let News::End(e) = n { Some(e.track.get()) } else { None };
        news.iter().filter_map(of).collect()
    };
    assert_eq!(ended(&news), vec![1], "the closed run ends, the other goes on");
    write(&mut track, 1010..1020);
    drop(track);
    second.close(CloseAs::Closed).expect("closes");
    news.extend(reads.all(DELAY_MAX));
    assert_eq!(ended(&news), vec![1, 2], "now both");
    assert_eq!(arrived(&news, 1), (0..70).collect::<Vec<_>>(), "the items of the first run");
    assert_eq!(arrived(&news, 2), (1000..1020).collect::<Vec<_>>(), "the items of the second");

    let (mut clocks, mut owners) = (BTreeSet::new(), BTreeSet::new());
    for d in definitions(&news) {
        if let DescribeOwned::Track(t) = d {
            clocks.insert(t.clock);
            owners.insert(t.owner);
        }
    }
    assert_eq!((clocks.len(), owners.len()), (2, 2), "a clock and an owner of each run");
}

#[test]
fn clocks_keep_their_numbers_though_a_closed_run_has_others() {
    let store = memory();
    let mut writers = Vec::new();
    let mut sending = Vec::new();
    for (number, name) in [(1, "one"), (2, "two")] {
        let mut writer = begin(&store, name);
        // not in the order of their keys
        assert_eq!(writer.add_clock(&clock(9, "device")).expect("a clock"), 1, "the first");
        assert_eq!(writer.add_clock(&clock(1, "host")).expect("a clock"), 2, "the second");
        let def = TrackDefOwned { clock: ClockNum::new(number), ..instants(1, name) };
        write(&mut add(&mut writer, &def), 0..60);
        sending.push(sent(&writer, number, &def));
        writers.push(writer);
    }
    let clocks_of = |t: &StoreTrack| store.described(t.run).expect("the definitions").clocks.clone();
    let written: Vec<_> = sending.iter().map(clocks_of).collect();
    let mut reads = Reads::new(&store, sending.clone());
    let numbers = |news: &[News]| -> BTreeMap<u32, (u32, String)> {
        let mut labels = BTreeMap::new();
        let mut tracks = BTreeMap::new();
        for d in definitions(news) {
            match d {
                DescribeOwned::Clock(c) => {
                    labels.insert(c.number, c.label.clone());
                }
                DescribeOwned::Track(t) => {
                    let label = labels.get(&t.clock).expect("the clock comes before the track");
                    tracks.insert(t.number.get(), (t.clock.get(), label.clone()));
                }
                other => panic!("not needed: {other:?}"),
            }
        }
        tracks
    };
    let before = numbers(&reads.all(Duration::ZERO));
    let labels: Vec<_> = before.values().map(|(_, label)| label.as_str()).collect();
    assert_eq!(labels, ["device", "host"], "each track on its clock");
    for mut writer in writers {
        writer.close(CloseAs::Closed).expect("closes");
    }
    let closed: Vec<_> = sending.iter().map(clocks_of).collect();
    assert_ne!(closed, written, "the store numbers clocks anew, else this shows nothing");
    reads.resume();
    assert_eq!(numbers(&reads.all(DELAY_MAX)), before, "the feed does not");
    let mut anew = Reads::new(&store, sending);
    assert_eq!(numbers(&anew.all(Duration::ZERO)), before, "nor does a source made after a restart");
}

#[test]
fn one_track_sent_twice_goes_from_each_of_its_first_items() {
    let store = memory();
    let mut writer = recorder(&store, "recorder");
    let def = instants(1, "events");
    write(&mut add(&mut writer, &def), 0..120);
    writer.close(CloseAs::Closed).expect("closes");
    let whole = sent(&writer, 1, &def);
    let later = StoreTrack { number: TrackNum::new(2), first_item: ItemNum::new(30), ..whole };
    let news = Reads::new(&store, vec![whole, later]).all(Duration::ZERO);
    assert_eq!(arrived(&news, 1), (0..120).collect::<Vec<_>>(), "from the first");
    // item 30 lies within the first chunk
    assert_eq!(arrived(&news, 2), (30..120).collect::<Vec<_>>(), "from the item asked for");
}

#[test]
fn a_track_the_store_made_for_itself_is_refused() {
    let store = memory();
    let mut writer = recorder(&store, "recorder");
    let def = instants(1, "events");
    let mut track = add(&mut writer, &def);
    write(&mut track, 10..12);
    write(&mut track, 5..7);
    drop(track);
    writer.close(CloseAs::Closed).expect("closes");
    let straight = store.straighten(writer.id()).expect("straightens").expect("a run for the late items");
    let track = |id| StoreTrack {
        number: TrackNum::new(1),
        run: straight.run,
        id,
        first_item: ItemNum::ZERO,
        known_to: None,
    };

    let news = Reads::new(&store, vec![track(track_def_id(&def))]).all(Duration::ZERO);
    assert_eq!(arrived(&news, 1), vec![5, 6, 10, 11], "the track of the producer goes");
    let maps: Vec<_> = straight.origins.iter().chain(&straight.origins_by_source).collect();
    assert_eq!(maps.len(), 2, "the two origin tracks of one track");
    for map in maps {
        let asked = StoreTrack { number: TrackNum::new(2), ..track(*map) };
        let mut source = StoreSource::new(Arc::clone(&store), vec![track(track_def_id(&def)), asked], Pressure::Everything);
        let refused = source.begin(&Begin {
            go_on: vec![],
            limits: Limits::DEFAULT,
            delay_max: DELAY_MAX,
            wanted: vec![],
        });
        assert!(
            matches!(refused, Err(SourceError::NoTrack(t)) if t.id == *map),
            "as a track the run lacks: {refused:?}"
        );
    }
}

#[test]
fn a_state_track_is_refused_by_its_number() {
    let store = memory();
    let mut writer = recorder(&store, "recorder");
    for (number, repeat) in [
        (1, TrackRepeat::State(StatePolicy::DEFAULT)),
        (2, TrackRepeat::Keyed(StatePolicy::DEFAULT)),
    ] {
        let def = TrackDefOwned { repeat, ..instants(number, &format!("state {number}")) };
        let _track = writer.add_events_track(&def).expect("a track");
        let mut source = StoreSource::new(Arc::clone(&store), vec![sent(&writer, 10 + number, &def)], Pressure::Everything);
        let begin = Begin {
            go_on: vec![],
            limits: Limits::DEFAULT,
            delay_max: DELAY_MAX,
            wanted: vec![],
        };
        let refused = source.begin(&begin).expect_err("a state track");
        assert!(matches!(refused, SourceError::StateTrack(t) if t.id == track_def_id(&def)), "by name: {refused:?}");
        let said = format!("track {}: a feed does not carry state tracks yet", 10 + number);
        assert_eq!(refused.to_string(), said, "with its number in the feed");
        assert_eq!(store.readers(), vec![], "no cursor is left behind");
    }
}

#[test]
fn a_backfill_run_is_refused_by_the_way_out() {
    let store = memory();
    let mut writer = recorder(&store, "recorder");
    let def = instants(1, "events");
    let mut track = add(&mut writer, &def);
    write(&mut track, 100..102);
    write(&mut track, 50..52);
    write(&mut track, 10..12);
    drop(track);
    let closed = writer.close(CloseAs::Closed).expect("closes");
    let run = closed.backfill.as_ref().expect("a run for the late items").id;
    let late = StoreTrack { run, ..sent(&writer, 6, &def) };
    let mut source = StoreSource::new(Arc::clone(&store), vec![late], Pressure::Everything);
    let begin = Begin {
        go_on: vec![],
        limits: Limits::DEFAULT,
        delay_max: DELAY_MAX,
        wanted: vec![],
    };
    let refused = source.begin(&begin).expect_err("a backfill run");
    assert!(matches!(refused, SourceError::Backfill(t) if t == late), "by name: {refused:?}");
    let said = refused.to_string();
    assert!(said.contains("track 6") && said.contains("Store::straighten"), "and what to send instead: {said}");
    assert_eq!(store.readers(), vec![], "no cursor is left behind");
}

#[test]
fn a_position_before_the_items_attached_is_refused() {
    let store = memory();
    let mut writer = recorder(&store, "recorder");
    let def = instants(1, "events");
    write(&mut add(&mut writer, &def), 0..120);
    writer.close(CloseAs::Closed).expect("closes");
    let track = StoreTrack { first_item: ItemNum::new(30), ..sent(&writer, 4, &def) };
    let at = |item| Begin {
        go_on: vec![Next { track: track.number, item: ItemNum::new(item), known_to: None }],
        limits: Limits::DEFAULT,
        delay_max: DELAY_MAX,
        wanted: vec![],
    };
    let mut source = StoreSource::new(Arc::clone(&store), vec![track], Pressure::Everything);
    for asked in [0, 29] {
        let refused = source.begin(&at(asked)).expect_err("an item nobody attached");
        let there = ItemNum::new(30)..ItemNum::new(120);
        assert!(
            matches!(&refused, SourceError::Position { asked: a, there: t, .. } if a.get() == asked && *t == there),
            "item {asked}: {refused:?}"
        );
        assert_eq!(refused.to_string(), format!("track 4: it goes on between items 30 and 120, not at {asked}"));
    }
    source.begin(&at(30)).expect("the first one goes");
}

#[test]
fn a_reader_too_far_behind_is_told_which_items_it_missed() {
    let store = memory();
    let mut writer = recorder(&store, "recorder");
    let def = instants(1, "events");
    let mut track = add(&mut writer, &def);
    let pressure = Pressure::RealTime { behind_max: Behind::Items(20) };
    let mut reads = Reads::with(&store, vec![sent(&writer, 1, &def)], pressure, Limits::DEFAULT);
    write(&mut track, 0..500);
    let mut news = reads.all(Duration::ZERO);
    news.extend(reads.all(DELAY_MAX));
    drop(track);
    writer.close(CloseAs::Closed).expect("closes");
    news.extend(reads.all(DELAY_MAX));

    let (came, missed) = (arrived(&news, 1), gaps(&news, 1));
    assert!(!missed.is_empty(), "500 items behind, 20 allowed");
    assert!(missed.iter().all(|(.., cause)| *cause == GapCause::FellBehind), "because it was slow: {missed:?}");
    let missed: u64 = missed.iter().map(|(_, items, _)| items).sum();
    assert_eq!(came.len() as u64 + missed, 500, "each item came or is named");
    assert_eq!(came.last(), Some(&499), "it goes on at the newest");
}

#[test]
fn a_reader_that_resumes_far_behind_goes_on_at_the_newest() {
    let store = memory();
    let mut writer = recorder(&store, "recorder");
    let def = instants(1, "events");
    let mut track = add(&mut writer, &def);
    let pressure = Pressure::RealTime { behind_max: Behind::Items(20) };
    let mut reads = Reads::with(&store, vec![sent(&writer, 1, &def)], pressure, Limits::DEFAULT);
    write(&mut track, 0..10);
    let first = [reads.all(Duration::ZERO), reads.all(DELAY_MAX)].concat();
    assert_eq!((arrived(&first, 1), gaps(&first, 1)), ((0..10).collect(), vec![]), "it keeps up");

    // the link is down meanwhile
    write(&mut track, 10..500);
    reads.resume();
    let mut news = reads.all(DELAY_MAX);
    drop(track);
    writer.close(CloseAs::Closed).expect("closes");
    news.extend(reads.all(DELAY_MAX));
    let missed = gaps(&news, 1);
    let [(10, items, GapCause::FellBehind)] = missed.as_slice() else {
        panic!("one gap from where it was: {missed:?}");
    };
    let from = 10 + i64::try_from(*items).expect("500 items at most");
    assert!(from >= 480, "20 items behind at most, not {}", 500 - from);
    assert_eq!(arrived(&news, 1), (from..500).collect::<Vec<_>>(), "the newest, each once");
}

#[test]
fn a_reader_that_keeps_up_misses_nothing_though_items_may_wait_longer_than_it_may_be_behind() {
    let store = memory();
    let mut writer = recorder(&store, "recorder");
    let def = instants(1, "events");
    let mut track = add(&mut writer, &def);
    let pressure = Pressure::RealTime { behind_max: Behind::Items(20) };
    let mut reads = Reads::with(&store, vec![sent(&writer, 1, &def)], pressure, Limits::DEFAULT);
    let mut news = reads.all(Duration::ZERO);
    // all of it long before an item has waited for DELAY_MAX
    let step = Duration::from_micros(10);
    let mut now = Duration::ZERO;
    for i in 0..200 {
        now += step;
        write(&mut track, i..i + 1);
        news.extend(reads.all(now));
        let came = i64::try_from(arrived(&news, 1).len()).expect("200 items at most");
        assert!(i + 1 - came < 10, "{} items written, {came} came: at most half of 20 wait", i + 1);
        if i == 8 {
            assert_eq!(came, 0, "fewer wait for others");
        }
    }
    assert!(now < DELAY_MAX, "no item came because of its age");
    drop(track);
    writer.close(CloseAs::Closed).expect("closes");
    news.extend(reads.all(now));
    assert_eq!(gaps(&news, 1), vec![], "nothing is skipped");
    assert_eq!(arrived(&news, 1), (0..200).collect::<Vec<_>>(), "each item once");
}

#[test]
fn a_writer_that_goes_without_closing_its_run_fails_the_track_after_its_last_item() {
    let store = memory();
    let mut writer = recorder(&store, "recorder");
    let def = instants(1, "events");
    let mut track = add(&mut writer, &def);
    let mut reads = Reads::new(&store, vec![sent(&writer, 1, &def)]);
    write(&mut track, 0..60);
    let mut news = reads.all(Duration::ZERO);
    drop(track);
    drop(writer);
    news.extend(reads.all(Duration::ZERO));
    assert_eq!(arrived(&news, 1), (0..60).collect::<Vec<_>>(), "the items it wrote");
    let Some(News::End(end)) = news.last() else {
        panic!("the track ends last: {:?}", news.last());
    };
    assert_eq!(end.items.get(), 60, "after its last item");
    assert!(matches!(&end.how, HowOwned::Failed(why) if why.contains("without closing")), "{:?}", end.how);
}

#[test]
fn items_the_memory_limit_dropped_are_a_gap() {
    let bound = MemoryBound::dropping(MEMORY_BYTES_MIN);
    let store = Arc::new(Store::memory(StoreOptions::deterministic(), bound).expect("a memory store"));
    let mut writer = recorder(&store, "recorder");
    let def = instants(1, "events");
    let mut track = add(&mut writer, &def);
    let mut random = Random(1);
    let count = 3000;
    for i in 0..count {
        // bytes that do not compress, 3 MB in all
        let payload: Vec<u8> = (0..125).flat_map(|_| random.next().to_le_bytes()).collect();
        track.push(Tick(i * 10), Tick(i * 10), 0, &payload).expect("an event");
    }
    drop(track);
    writer.close(CloseAs::Closed).expect("closes");
    let news = Reads::new(&store, vec![sent(&writer, 1, &def)]).all(Duration::ZERO);
    let missed = gaps(&news, 1);
    let mut dropped = 0;
    for (first, items, cause) in &missed {
        assert_eq!(
            (*first, *cause),
            (dropped, GapCause::MemoryLimit),
            "the first items are gone, one gap after the other"
        );
        dropped += items;
    }
    assert!(dropped > 0, "3 MB do not fit");
    let of = |n: &News| if let News::Events(b) = n { b.items.starts.clone() } else { vec![] };
    let starts: Vec<i64> = news.iter().flat_map(of).collect();
    let first = i64::try_from(dropped).expect("small");
    assert_eq!(starts, (first..count).map(|i| i * 10).collect::<Vec<_>>(), "the others came");
}

#[test]
fn an_item_larger_than_a_block_may_be_is_a_gap_and_the_others_come() {
    let store = memory();
    let mut writer = recorder(&store, "recorder");
    let def = instants(1, "events");
    let mut track = add(&mut writer, &def);
    let mut random = Random(2);
    // bytes that do not compress, 100 KB
    let large: Vec<u8> = (0..12_500).flat_map(|_| random.next().to_le_bytes()).collect();
    write(&mut track, 0..60);
    track.push(Tick(600), Tick(600), 0, &large).expect("an event");
    write(&mut track, 61..70);

    let limits = Limits {
        block: Fixed::new(8 << 10),
        unpacked: Fixed::new(64 << 10),
        ..Limits::DEFAULT
    };
    let want: Vec<i64> = (0..70).filter(|i| *i != 60).collect();
    let sent = vec![sent(&writer, 1, &def)];
    let check = |closed: bool| {
        let mut reads = Reads::with(&store, sent.clone(), Pressure::Everything, limits);
        let mut news = reads.all(Duration::ZERO);
        news.extend(reads.all(DELAY_MAX));
        assert_eq!(gaps(&news, 1), vec![(60, 1, GapCause::TooLarge)], "it is named, closed: {closed}");
        assert_eq!(arrived(&news, 1), want, "the others came, closed: {closed}");
        assert_eq!(reads.receiver.is_finished(), closed, "and the feed goes on");
    };
    check(false);
    drop(track);
    writer.close(CloseAs::Closed).expect("closes");
    check(true);
}

#[test]
fn a_writer_that_never_pauses_gets_no_block_for_each_item() {
    let store = memory();
    let mut writer = recorder(&store, "recorder");
    let def = instants(1, "events");
    let mut track = add(&mut writer, &def);
    let mut reads = Reads::new(&store, vec![sent(&writer, 1, &def)]);
    write(&mut track, 0..1);
    reads.all(Duration::ZERO);
    let mut counts = Vec::new();
    // an item and a poll every millisecond: the first wait ends at 20, the next begins at 21 and ends at 41
    for i in 1..=45 {
        write(&mut track, i..i + 1);
        counts.push(blocks(&reads.all(Duration::from_millis(i.unsigned_abs()))));
    }
    assert_eq!(counts.iter().sum::<usize>(), 2, "one block for each wait of 20 ms: {counts:?}");
}

/// Numbers from a seed.
struct Random(u64);

impl Random {
    fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        z ^ (z >> 31)
    }

    fn below(&mut self, n: u64) -> u32 {
        u32::try_from(self.next() % n).expect("small")
    }
}

/// Each event of track 7 and each sample of track 3 with its tick, however they came.
type Items = (Vec<(i64, i64, u32, Vec<u8>)>, Vec<(i64, Vec<i16>)>);

fn items(news: &[News]) -> Items {
    let (mut events, mut samples) = (Vec::new(), Vec::new());
    for n in news {
        match n {
            News::Events(b) => {
                let times = b.items.starts.iter().zip(&b.items.ends).zip(&b.items.flags);
                events.extend(times.zip(b.items.payloads()).map(|(((s, e), f), p)| (*s, *e, *f, p.to_vec())));
            }
            News::Samples(b) => {
                let values = b.values.get::<i16>().expect("samples of 16 bits");
                samples.extend((0..).zip(values.chunks(2)).map(|(i, v)| (b.first_tick + i * 8, v.to_vec())));
            }
            News::Gap(gap) => panic!("nothing is missing: {gap:?}"),
            _ => {}
        }
    }
    (events, samples)
}

#[test]
fn any_cut_of_blocks_gives_the_same_items() {
    let mut cuts = BTreeSet::new();
    for seed in 0..60 {
        let mut random = Random(seed);
        // a block takes at least the 1 KiB kept for its head
        let limits = Limits {
            frame: Fixed::new(100 + random.below(3000)),
            block: Fixed::new(1100 + random.below(4000)),
            unpacked: Fixed::new(200 + random.below(4000)),
            ..Limits::DEFAULT
        };
        let store = memory();
        let mut writing = Writing::begin(&store);
        let mut reads = Reads::with(&store, tracks(&writing), Pressure::Everything, limits);
        let (mut news, mut now) = (Vec::new(), Duration::ZERO);
        for _ in 0..30 {
            writing.step();
            now += Duration::from_millis(random.below(15).into());
            if random.below(3) > 0 {
                news.extend(reads.all(now));
            }
        }
        writing.close(CloseAs::Closed);
        news.extend(reads.all(now));
        assert!(reads.receiver.is_finished(), "seed {seed}: the feed ends with the run");
        cuts.insert(blocks(&news));

        let (events, samples) = items(&news);
        let whole = Reads::new(&store, tracks(&writing)).all(Duration::ZERO);
        assert_eq!(
            (&events, &samples),
            (&items(&whole).0, &items(&whole).1),
            "seed {seed}: as the closed run gives them"
        );
        let written = held(&store, writing.run, (writing.events, writing.iq));
        assert_eq!(events, written.events, "seed {seed}: the events written");
        let values: Vec<i16> = samples.into_iter().flat_map(|(_, v)| v).collect();
        let want: Vec<i16> = written.samples.into_iter().flat_map(|(_, v)| v).collect();
        assert_eq!(values, want, "seed {seed}: the samples written");
    }
    assert!(cuts.len() > 10, "the cuts differ: {cuts:?} blocks");
}
