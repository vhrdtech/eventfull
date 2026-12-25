//! What a module that breaks no rule of the feed does to the project its output goes into (FEED-7).

use std::collections::VecDeque;
use std::convert::Infallible;
use std::num::NonZeroUsize;
use std::sync::Arc;
use std::task::{Context, Poll, Waker};
use std::time::Duration;

use eventfull_core::RunId;
use eventfull_feed::{
    EventBatch, EventItems, FeedReader, FeedWriter, LinkOptions, MemoryLink, News, Pump, ReadItems, Receiver, Sender, WriteItems as _,
};
use eventfull_feed_api::{EndOwned, Gap, GapCause, HowOwned, Limits, Mark, RunId as FeedRun};
use eventfull_feed_store::{ClockRefused, FeedEnd, SinkError, StoreSink, StoreSource, TrackRefused};
use eventfull_store::clock_graph::LeftOutWhy;
use eventfull_store::describe::{clock_to_tape, segment_to_tape};
use eventfull_store::{Aborted, CloseAs, Pressure, ProjectOptions, Store, StoreOptions};
use eventfull_time::{At, Clock, ClockKey, ClockMap, ClockOrigin, MapSegment, Rate, Ratio64, Rounding, Tick};
use ww_tape::{ClockMapOwned, ClockNum, DescribeOwned, ItemNum, Magnitude, TrackDefOwned, TrackNum};

use crate::made::{begin, memory};
use crate::source::{Reads, add, clock, instants, recorder, sent};

/// What a module says.
struct Said(VecDeque<News>);

impl ReadItems for Said {
    type Error = Infallible;

    fn poll_next(&mut self, _: &mut Context<'_>) -> Poll<Result<Option<News>, Infallible>> {
        Poll::Ready(Ok(self.0.pop_front()))
    }
}

/// Sends `news` out of a module, over a link and through the checks of the receiver, into `sink`.
pub fn module_says(news: Vec<News>, sink: &mut StoreSink) {
    let run = sink.writer().id();
    let link = MemoryLink::new(1, LinkOptions { break_permille: 0, ..LinkOptions::default() });
    let (near, far) = link.connect();
    let mut writer = FeedWriter::new(near, &Limits::DEFAULT);
    let mut reader = FeedReader::new(far, Receiver::new(Limits::DEFAULT));
    reader.begin_output(FeedRun { record: run.record, nonce: run.nonce }, &[]);
    let (mut out, mut into, mut said) = (Pump::default(), Pump::default(), Said(news.into()));
    let mut cx = Context::from_waker(Waker::noop());
    let (mut written, mut sent) = (false, false);
    for _ in 0..100_000 {
        if !written {
            match out.poll(&mut cx, &mut said, &mut writer) {
                Poll::Ready(done) => {
                    done.expect("the module writes");
                    written = true;
                }
                Poll::Pending => {}
            }
        }
        if written
            && !sent
            && let Poll::Ready(done) = writer.poll_finish(&mut cx)
        {
            done.expect("the feed goes on");
            sent = true;
        }
        if let Poll::Ready(done) = into.poll(&mut cx, &mut reader, sink) {
            return done.expect("the app takes all of it");
        }
        if let Some(at) = link.next_arrival() {
            link.advance_to(at);
        }
    }
    panic!("the feed does not end");
}

pub fn define_clock(number: u32, clock: &Clock) -> News {
    News::Define(Box::new(DescribeOwned::Clock(clock_to_tape(number, clock))))
}

/// The map between clocks `from` and `to` by their numbers: `to` is `ahead` ticks ahead.
pub fn define_map(from: u32, to: u32, ahead: i64) -> News {
    let map = ClockMap::new(ClockKey(1), ClockKey(2), vec![segment(ahead)]).expect("a map");
    let segments = map.segments().iter().map(|s| segment_to_tape(s).expect("a segment")).collect();
    News::Define(Box::new(DescribeOwned::Map(ClockMapOwned {
        from: ClockNum::new(from),
        to: ClockNum::new(to),
        segments,
    })))
}

fn segment(ahead: i64) -> MapSegment {
    MapSegment::new(Tick(0), None, Tick(ahead), Ratio64::new(1, 1).expect("one"), 0).expect("a segment")
}

pub fn define_track(def: &TrackDefOwned) -> News {
    News::Define(Box::new(DescribeOwned::Track(def.clone())))
}

/// Items of track `track` from number `first_item` on, one at each of `ticks`.
pub fn items(track: u32, first_item: u64, ticks: &[i64], payload: u8) -> News {
    let items = EventItems {
        starts: ticks.to_vec(),
        ends: ticks.to_vec(),
        flags: vec![0; ticks.len()],
        payload: vec![payload; ticks.len()],
        lengths: vec![1; ticks.len()],
        relations: vec![],
    };
    News::Events(EventBatch {
        track: TrackNum::new(track),
        first_item: ItemNum::new(first_item),
        items,
    })
}

pub fn end(track: u32, items: u64) -> News {
    News::End(EndOwned {
        track: TrackNum::new(track),
        items: ItemNum::new(items),
        how: HowOwned::Finished,
    })
}

/// Two devices recorded by the app, device 2 being 1000 ticks ahead: what a reader is told of tick 5000 of device 1.
fn on_device_2(store: &Store) -> i64 {
    let graph = store.clock_graph().expect("the graph");
    let at = graph
        .convert(At::new(ClockKey(11), Tick(5000)), ClockKey(12), Rounding::Floor)
        .expect("the clocks are joined");
    at.mapped.at.tick.0
}

#[test]
fn a_module_cannot_move_recordings_against_each_other() {
    let store = memory();
    let (one, two) = (clock(11, "device 1"), clock(12, "device 2"));
    let mut recording = begin(&store, "recorder");
    recording.add_clock(&one).expect("a clock");
    recording.add_clock(&two).expect("a clock");
    recording
        .add_map(&ClockMap::new(one.key(), two.key(), vec![segment(1000)]).expect("a map"))
        .expect("the map");
    assert_eq!(on_device_2(&store), 6000, "as the recorder measured it");

    // a module that was given a track of each device puts out one track, and joins their clocks through one of its own
    let mut sink = StoreSink::for_module(begin(&store, "module"), &[]).expect("a sink");
    let def = instants(1, "made");
    let news = vec![
        define_clock(1, &clock(0, "own")),
        define_clock(2, &one),
        define_clock(3, &two),
        define_map(1, 2, 0),
        define_map(1, 3, 777_000),
        define_track(&def),
        items(1, 0, &[10], 1),
        end(1, 1),
    ];
    module_says(news, &mut sink);
    assert_eq!(on_device_2(&store), 6000, "the output of a module says nothing about the recorder's clocks");
}

/// The run a receiver is told that a track of `run` comes from.
fn told_source(store: &Arc<Store>, track: eventfull_feed_store::StoreTrack) -> RunId {
    let mut source = StoreSource::new(Arc::clone(store), vec![track], Pressure::Everything);
    let run = source.inputs().expect("the inputs")[0].run;
    RunId { record: run.record, nonce: run.nonce }
}

#[test]
fn a_module_cannot_pass_its_items_off_as_those_of_a_recording() {
    let store = memory();
    let def = instants(1, "events");
    let mut recording = recorder(&store, "recorder");
    let recorded = recording.id();
    let mut events = add(&mut recording, &def);
    (0..4).for_each(|i| events.push(Tick(i * 10), Tick(i * 10), 0, &[1]).expect("an event"));
    drop(events);
    recording.close(CloseAs::Closed).expect("closes");

    let mut sink = StoreSink::for_module(begin(&store, "module"), &[]).expect("a sink");
    let run = sink.writer().id();
    let track = sent(sink.writer(), 1, &def);
    let forged = TrackDefOwned { owner: recorded.to_tape().0, ..def.clone() };
    sink.define(&DescribeOwned::Clock(clock_to_tape(1, &clock(1, "host")))).expect("the clock");
    let refused = sink.define(&DescribeOwned::Track(forged));
    assert!(
        matches!(&refused, Err(SinkError::Track { why: TrackRefused::NotAnInput { run }, .. }) if *run == recorded),
        "the module was never given a track of the recording: {refused:?}"
    );
    let own = TrackDefOwned { owner: run.to_tape().0, ..def };
    let news = vec![define_track(&own), items(1, 0, &[10], 99), gap_of(1, 1), items(1, 2, &[20], 99)];
    take(&mut sink, news);
    sink.end(TrackNum::new(1), &HowOwned::Finished).expect("ends");
    sink.close(FeedEnd::Finished).expect("closes");
    assert_eq!(told_source(&store, track), run, "its items are its own");
}

#[test]
fn a_mark_of_one_track_does_not_end_the_feed_of_a_later_one() {
    let store = memory();
    let (first, later) = (instants(1, "first"), instants(2, "later"));
    let mut sink = StoreSink::for_module(begin(&store, "module"), &[]).expect("a sink");
    let track = sent(sink.writer(), 1, &later);
    take(&mut sink, vec![define_clock(1, &clock(1, "host")), define_track(&first)]);
    take(
        &mut sink,
        vec![
            News::Mark(Mark { track: TrackNum::new(1), until: Tick(1_000_000) }),
            define_track(&later),
        ],
    );
    // another module reads the later track from its definition on
    let mut reads = Reads::new(&store, vec![track]);
    let mut news = reads.all(Duration::ZERO);
    take(&mut sink, vec![items(2, 0, &[10, 20], 1)]);
    news.extend(reads.all(Duration::ZERO));
    news.extend(reads.all(Duration::from_secs(1)));
    let came: usize = news.iter().map(|n| if let News::Events(b) = n { b.items.len() } else { 0 }).sum();
    assert_eq!(came, 2, "both items of the later track: {news:?}");
}

/// Gives `news` to `sink` as a pump does.
fn take(sink: &mut StoreSink, news: Vec<News>) {
    for n in news {
        match n {
            News::Define(d) => sink.define(&d),
            News::Events(b) => sink.push_items(b.track, &b.items),
            News::Gap(g) => sink.gap(g),
            News::Mark(m) => sink.mark(m.track, Tick(m.until.0)),
            other => panic!("not used here: {other:?}"),
        }
        .expect("the sink takes it");
    }
}

/// The payloads that `news` brings.
fn payloads(news: &[News]) -> Vec<u8> {
    news.iter()
        .flat_map(|n| if let News::Events(b) = n { b.items.payload.clone() } else { vec![] })
        .collect()
}

fn gap_of(first_item: u64, items: u64) -> News {
    News::Gap(Gap {
        track: TrackNum::new(1),
        first_item: ItemNum::new(first_item),
        items,
        cause: GapCause::Damaged,
    })
}

#[test]
fn a_reader_goes_on_where_it_was_with_a_new_source() {
    let store = memory();
    let def = instants(1, "events");
    let mut sink = StoreSink::for_module(begin(&store, "module"), &[]).expect("a sink");
    let track = sent(sink.writer(), 1, &def);
    take(&mut sink, vec![define_clock(1, &clock(1, "host")), define_track(&def), items(1, 0, &[0], 0)]);
    // it attaches before the first gap, so the items go under the numbers of the run
    let mut reads = Reads::new(&store, vec![track]);
    let mut came = payloads(&reads.all(Duration::ZERO));
    take(&mut sink, vec![gap_of(1, 5), items(1, 6, &[60], 1), items(1, 7, &[70], 2)]);
    came.extend(payloads(&reads.all(Duration::from_secs(1))));
    came.extend(payloads(&reads.all(Duration::from_secs(2))));
    assert_eq!(came, [0, 1, 2]);

    // the app makes a new source of the same track; the reader still has its positions
    let mut source = StoreSource::new(Arc::clone(&store), vec![track], Pressure::Everything);
    reads.inputs = source.inputs().expect("the inputs");
    reads.sender = Sender::new(source);
    reads.resume();
    take(&mut sink, vec![items(1, 8, &[80], 3)]);
    came.extend(payloads(&reads.all(Duration::from_secs(3))));
    came.extend(payloads(&reads.all(Duration::from_secs(4))));
    assert_eq!(came, [0, 1, 2, 3], "each item once");
}

#[test]
fn an_item_at_the_last_tick_reads() {
    let store = memory();
    let mut sink = StoreSink::for_module(begin(&store, "module"), &[]).expect("a sink");
    let def = instants(1, "events");
    let (run, track) = (sink.writer().id(), sent(sink.writer(), 1, &def));
    module_says(
        vec![
            define_clock(1, &clock(1, "host")),
            define_track(&def),
            items(1, 0, &[i64::MAX], 1),
            end(1, 1),
        ],
        &mut sink,
    );
    sink.close(FeedEnd::Finished).expect("closes");
    store.set_current(run).expect("shown");
    let timeline = store.timeline().expect("the timeline");
    let mut cursor = timeline.track(track.id).expect("the track").cursor(None).expect("a cursor");
    let batch = cursor.next_batch(NonZeroUsize::MIN).expect("reads").expect("the item");
    assert_eq!(batch.items.len(), 1);
}

/// A project in a file, in `dir`.
pub fn in_file(dir: &std::path::Path, name: &str) -> Arc<Store> {
    let options = StoreOptions::new(ProjectOptions { deterministic: false, ..ProjectOptions::deterministic() });
    Arc::new(Store::open(&dir.join(name), options).expect("a project file"))
}

/// A closed recording with an item on each of `clocks`, and `map` between the first two.
pub fn recorded(store: &Store, name: &str, clocks: &[Clock], map: Option<i64>) -> (RunId, Vec<eventfull_feed_store::StoreTrack>) {
    let mut writer = begin(store, name);
    for clock in clocks {
        writer.add_clock(clock).expect("a clock");
    }
    if let (Some(ahead), [one, two, ..]) = (map, clocks) {
        writer
            .add_map(&ClockMap::new(one.key(), two.key(), vec![segment(ahead)]).expect("a map"))
            .expect("the map");
    }
    let mut tracks = Vec::new();
    for number in (1..).take(clocks.len()) {
        let def = TrackDefOwned {
            clock: ClockNum::new(number),
            ..instants(number, &format!("{name}.{number}"))
        };
        add(&mut writer, &def).push(Tick(10), Tick(10), 0, &[1]).expect("an event");
        tracks.push(sent(&writer, number, &def));
    }
    let run = writer.id();
    writer.close(CloseAs::Closed).expect("closes");
    (run, tracks)
}

/// How the definitions of `run` say the clock of `key`.
fn clock_of(store: &Store, run: RunId, key: u64) -> Option<Clock> {
    let described = store.described(run).expect("the definitions");
    described.clocks.values().find(|c| c.key() == ClockKey(key)).cloned()
}

#[test]
fn a_module_cannot_replace_the_map_of_a_recording() {
    let dir = tempfile::tempdir().expect("scratch");
    let store = in_file(dir.path(), "p.wwt");
    let clocks = [clock(11, "device 1"), clock(12, "device 2")];
    let (run, _) = recorded(&store, "recorder", &clocks, Some(1000));
    store.set_current(run).expect("shown");
    assert_eq!(on_device_2(&store), 6000, "as the recorder measured it");

    let mut sink = StoreSink::for_module(begin(&store, "module"), &[]).expect("a sink");
    let def = instants(1, "made");
    let news = vec![
        define_clock(1, &clocks[0]),
        define_clock(2, &clocks[1]),
        define_map(1, 2, 777_000),
        define_track(&def),
        items(1, 0, &[10], 1),
        end(1, 1),
    ];
    module_says(news, &mut sink);
    sink.close(FeedEnd::Finished).expect("closes");
    // the open store may still hold the definitions it read before
    Arc::into_inner(store).expect("the only one").close().expect("closes");
    let store = in_file(dir.path(), "p.wwt");
    assert_eq!(on_device_2(&store), 6000, "the module's run is not even shown");
}

/// No module takes part.
#[test]
fn a_recording_keeps_its_clock_when_a_later_one_defines_the_key_otherwise() {
    let dir = tempfile::tempdir().expect("scratch");
    let store = in_file(dir.path(), "p.wwt");
    let slow = Clock::with_tick_resolution(ClockKey(7), ClockOrigin::Boot, Rate::new(Magnitude::pow10(6)), "device".into());
    let (first, _) = recorded(&store, "first", &[clock(7, "device")], None);
    recorded(&store, "second", &[slow.expect("a clock")], None);
    Arc::into_inner(store).expect("the only one").close().expect("closes");
    let store = in_file(dir.path(), "p.wwt");
    assert_eq!(clock_of(&store, first, 7), Some(clock(7, "device")), "1 GHz, as it was recorded");
}

#[test]
fn a_module_says_the_clock_of_its_input_though_another_recording_names_it_otherwise() {
    let store = memory();
    // one device, renamed between two recordings
    let (_, tracks) = recorded(&store, "first", &[clock(7, "device")], None);
    recorded(&store, "second", &[clock(7, "device, renamed")], None);
    let given = StoreSource::new(Arc::clone(&store), tracks, Pressure::Everything).inputs().expect("the inputs");
    let mut sink = StoreSink::for_module(begin(&store, "module"), &given).expect("a sink");
    let said = sink.define(&DescribeOwned::Clock(clock_to_tape(1, &clock(7, "device"))));
    assert!(said.is_ok(), "it is the clock of the recording that the module was given: {said:?}");
}

/// The module's clock is its own: what the project reads of the recording stays, and the two are told apart.
#[test]
fn a_module_that_uses_the_key_of_a_referenced_clock_changes_nothing_of_it() {
    let dir = tempfile::tempdir().expect("scratch");
    let lib = in_file(dir.path(), "lib.wwt");
    let (run, tracks) = recorded(&lib, "recorder", &[clock(7, "device")], None);
    let track = *tracks.first().expect("a track");
    lib.put(run, &[track.id], None, Aborted::Refuse).expect("shown");
    let id = lib.project().id();
    Arc::into_inner(lib).expect("the only one").close().expect("closes");
    let store = in_file(dir.path(), "p.wwt");
    store.refer(id, "lib.wwt", false).expect("refers");
    store.put_from(id, run, &[track.id], None, Aborted::Refuse).expect("shown");

    let slow = Clock::with_tick_resolution(ClockKey(7), ClockOrigin::Boot, Rate::new(Magnitude::pow10(6)), "device".into());
    let slow = DescribeOwned::Clock(clock_to_tape(1, &slow.expect("a clock")));
    let mut sink = StoreSink::for_module(begin(&store, "module"), &[]).expect("a sink");
    sink.define(&slow).expect("a clock of its own");
    let graph = store.clock_graph().expect("the graph");
    let [conflict] = graph.names().conflicts() else {
        panic!("one key: {:?}", graph.names())
    };
    let [recording, module] = conflict.clocks.as_slice() else {
        panic!("two clocks: {conflict:?}")
    };
    assert_eq!(
        (recording.name, recording.runs.as_slice()),
        (ClockKey(7), [run].as_slice()),
        "the recording keeps the key"
    );
    assert_eq!(module.runs, [sink.writer().id()]);
    assert!(!graph.has_path(recording.name, module.name), "they are not lined up");
    assert_eq!(clock_of(&store, run, 7), Some(clock(7, "device")));

    let given = StoreSource::new(Arc::clone(&store), vec![track], Pressure::Everything)
        .inputs()
        .expect("the inputs");
    let mut sink = StoreSink::for_module(begin(&store, "module of it"), &given).expect("a sink");
    let said = sink.define(&slow);
    let refused = matches!(said, Err(SinkError::Clock { why: ClockRefused::OtherInInput, .. }));
    assert!(refused, "it was given a recording with that clock: {said:?}");
}

/// Two honest recordings of one pair of devices, the devices started anew between them.
#[test]
fn two_recordings_with_other_offsets_each_keep_their_own() {
    let dir = tempfile::tempdir().expect("scratch");
    let store = in_file(dir.path(), "p.wwt");
    let clocks = [clock(11, "device 1"), clock(12, "device 2")];
    let (first, _) = recorded(&store, "first", &clocks, Some(1000));
    let (second, _) = recorded(&store, "second", &clocks, Some(9000));
    for run in [first, second] {
        store.set_current(run).expect("shown");
    }
    let assert_apart = |store: &Store| {
        let graph = store.clock_graph().expect("the graph");
        let of = |run| {
            let at = At::new(ClockKey(11), Tick(5000));
            graph.convert_for(run, at, ClockKey(12), Rounding::Floor).expect("joined").mapped.at.tick.0
        };
        assert_eq!((of(first), of(second)), (6000, 14_000), "each as it was recorded");
        let [conflict] = graph.conflicts() else {
            panic!("told once: {:?}", graph.conflicts())
        };
        assert_eq!(conflict.runs, [first, second], "in the order they began");
    };
    assert_apart(&store);
    Arc::into_inner(store).expect("the only one").close().expect("closes");
    assert_apart(&in_file(dir.path(), "p.wwt"));
}

/// Data without a map of its own goes through that of another recording, never through that of a module.
#[test]
fn a_module_gives_no_map_to_a_recording_without_one() {
    let dir = tempfile::tempdir().expect("scratch");
    let store = in_file(dir.path(), "p.wwt");
    let clocks = [clock(11, "device 1"), clock(12, "device 2")];
    let (run, _) = recorded(&store, "recorder", &clocks, None);
    store.set_current(run).expect("shown");
    let mut sink = StoreSink::for_module(begin(&store, "module"), &[]).expect("a sink");
    let made = sink.writer().id();
    let def = instants(1, "made");
    let news = vec![
        define_clock(1, &clocks[0]),
        define_clock(2, &clocks[1]),
        define_map(1, 2, 777_000),
        define_track(&def),
        items(1, 0, &[10], 1),
        end(1, 1),
    ];
    module_says(news, &mut sink);
    sink.close(FeedEnd::Finished).expect("closes");
    store.set_current(made).expect("shown");
    let assert_apart = |store: &Store| {
        let graph = store.clock_graph().expect("the graph");
        for of in [run, made] {
            graph.route_for(of, ClockKey(11), ClockKey(12)).expect_err("nobody but the module joins them");
        }
        let [left] = graph.left_out() else {
            panic!("it is told: {:?}", graph.left_out())
        };
        assert_eq!((left.runs.as_slice(), left.why), ([made].as_slice(), LeftOutWhy::Foreign));
    };
    assert_apart(&store);
    Arc::into_inner(store).expect("the only one").close().expect("closes");
    assert_apart(&in_file(dir.path(), "p.wwt"));
}
