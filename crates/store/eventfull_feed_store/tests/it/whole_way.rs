//! A recording with everything a feed has to carry, from one store through a pump to another side and to another store
//! (FEED-7).

use std::fmt::Debug;
use std::sync::Arc;
use std::task::{Context, Poll, Waker};

use eventfull_core::{LeftOut, LeftOutCause, TrackId};
use eventfull_feed::{FeedReader, FeedWriter, LinkOptions, MemoryEnd, MemoryLink, News, Pump, ReadItems, Receiver, WriteItems};
use eventfull_feed_api::{GapCause, HowOwned, Limits, RunId};
use eventfull_feed_store::{FeedEnd, FeedNumbers, StoreReader, StoreSink, StoreTrack, StoredItem};
use eventfull_store::describe::track_def_id;
use eventfull_store::{Behind, CloseAs, EventsOptions, EventsWriter, Pressure, SeriesChain, SeriesWriter, Store, StoreWriter};
use eventfull_time::{Clock, ClockKey, ClockOrigin, Rate, Tick};
use shrink_wrap::prelude::UNib32;
use ww_tape::samples::Scalar;
use ww_tape::{
    ClockNum, ElementDesc, EventsDef, GridDefOwned, ItemNum, ItemsOwned, Magnitude, Ratio64, RelationDefOwned, RelationIndex,
    RelationValues, Segment, TrackDefOwned, TrackKindOwned, TrackNum, TrackRepeat,
};

use crate::feed::inputs;
use crate::made::{begin, memory};

/// The events in the feed.
pub const TRACK_EVENTS: TrackNum = TrackNum::new(7);
/// The samples in the feed.
const TRACK_SAMPLES: TrackNum = TrackNum::new(3);

/// The first item asked for.
const FIRST: u64 = 100;
/// The first item left out: those before it were read when they came.
const LOST: u64 = 140;
/// The item the reader goes on at, the newest when it looked again.
const ON: u64 = 539;
/// The first sample at another scale, within a stretch.
const RESCALED: u64 = 561;
/// The first sample after a break in time.
const BROKEN: u64 = 600;
const BROKEN_TICK: i64 = 300_001;
/// How many items each track has.
const ITEMS: u64 = 740;
/// The relation starts again after so many items.
const AGAIN: u64 = 50;
/// Items the reader may be behind.
const BEHIND: u64 = 100;

fn signed(n: u64) -> i64 {
    i64::try_from(n).expect("small")
}

/// The tick of sample `n`: 1000 ticks for 3 samples.
fn sample_tick(n: u64) -> i64 {
    match n.checked_sub(BROKEN) {
        Some(after) => BROKEN_TICK + signed(after * 1000 / 3),
        None => signed(n * 1000 / 3),
    }
}

fn scale(n: u64) -> Magnitude {
    if n < RESCALED { Magnitude::ONE } else { Magnitude::pow10(3) }
}

fn definition(number: u32, name: &str, scalar: Scalar, kind: TrackKindOwned) -> TrackDefOwned {
    TrackDefOwned {
        number: TrackNum::new(number),
        key: ww_tape::track_key(0xfeed, &[Segment::Name(name)]),
        clock: ClockNum::new(1),
        dimensions: vec![],
        items: ItemsOwned::Numbers { element: ElementDesc::of_scalar(scalar, 1), unit: None },
        label: name.into(),
        repeat: TrackRepeat::Stream,
        kind,
        owner: [0; 32],
        relations: vec![],
        defined_twice: false,
    }
}

/// A run in the writing: events that name a value that starts again, and samples with a period of 1000/3 ticks.
pub struct Recording {
    pub store: Arc<Store>,
    writer: StoreWriter,
    ids: [TrackId; 2],
    handles: Option<(EventsWriter, SeriesWriter)>,
    /// The next item of both tracks
    next: u64,
}

impl Recording {
    pub fn new() -> Self {
        let store = memory();
        let mut writer = begin(&store, "recorder");
        let clock = Clock::with_tick_resolution(ClockKey(1), ClockOrigin::Boot, Rate::new(Magnitude::pow10(9)), "host".into());
        writer.add_clock(&clock.expect("a clock")).expect("the first clock");
        // a store refuses a relation said to never decrease that does
        let relation = RelationDefOwned {
            name: "part".into(),
            target: None,
            values: RelationValues::Stored,
            monotone: false,
            index: RelationIndex::None,
        };
        let events = TrackDefOwned {
            relations: vec![relation],
            ..definition(1, "events", Scalar::U8, TrackKindOwned::Events(EventsDef::INSTANTS))
        };
        let grid = GridDefOwned {
            channels: UNib32(1),
            period: Ratio64::new(1000, 3).expect("a period"),
            scale: Magnitude::ONE,
            summaries: None,
            media: None,
            axes: vec![],
        };
        let samples = definition(2, "samples", Scalar::I16, TrackKindOwned::Series(grid));
        // the events come in order, so each is final at once
        let in_order = EventsOptions { window: Some(0), ..EventsOptions::default() };
        let handles = (
            writer.add_events_track_with(&events, in_order).expect("a track"),
            writer.add_series_track(&samples, Tick(0), None, SeriesChain::Shared).expect("a track"),
        );
        Self {
            store,
            writer,
            ids: [&events, &samples].map(track_def_id),
            handles: Some(handles),
            next: 0,
        }
    }

    /// Writes the items of both tracks up to `end`.
    pub fn write(&mut self, end: u64) {
        let (events, samples) = self.handles.as_mut().expect("the run is open");
        for n in self.next..end {
            let at = Tick(signed(n * 10));
            events.push_related(at, at, 0, &n.to_le_bytes(), &[n % AGAIN]).expect("an event");
            if n == RESCALED {
                samples.rescale(scale(n)).expect("another scale");
            }
            if n == BROKEN {
                samples.gap(Tick(BROKEN_TICK)).expect("a break in time");
            }
            samples.push_samples(&[i16::try_from(n).expect("small")]).expect("a sample");
        }
        self.next = end;
    }

    /// Writes an event of `len` equal bytes in a chunk of its own, at the time of the one before.
    pub fn large_event(&mut self, len: usize) {
        let (events, _) = self.handles.as_mut().expect("the run is open");
        let at = Tick(signed(self.next.saturating_sub(1) * 10));
        events.seal().expect("those before it");
        events.push_related(at, at, 0, &vec![0; len], &[0]).expect("a large event");
        events.seal().expect("it alone");
    }

    pub fn close(&mut self) {
        self.handles = None;
        self.writer.close(CloseAs::Closed).expect("the run closes");
    }

    /// Both tracks from item `first` on, the events before the samples.
    pub fn tracks(&self, first: u64) -> Vec<StoreTrack> {
        self.tracks_of(self.writer.id(), first)
    }

    /// The same of `run`, a copy of this one.
    fn tracks_of(&self, run: eventfull_core::RunId, first: u64) -> Vec<StoreTrack> {
        let track = |(number, id)| StoreTrack { number, run, id, first_item: ItemNum::new(first), known_to: None };
        [TRACK_EVENTS, TRACK_SAMPLES].into_iter().zip(self.ids).map(track).collect()
    }
}

/// What came at an end of the way, item by item.
#[derive(Debug, Default)]
struct Came {
    /// Number, tick, payload, relation
    events: Vec<(u64, i64, Vec<u8>, u64)>,
    /// Number, tick, value, scale
    samples: Vec<(u64, i64, i16, Magnitude)>,
    /// Track, first item, how many, why
    gaps: Vec<(TrackNum, u64, u64, GapCause)>,
    ends: Vec<(TrackNum, u64, HowOwned)>,
}

impl Came {
    fn add(&mut self, news: News) {
        match news {
            News::Events(b) => {
                for (i, payload) in b.items.payloads().enumerate() {
                    let number = b.first_item.get() + u64::try_from(i).expect("small");
                    self.events.push((number, b.items.starts[i], payload.to_vec(), b.items.relations[0][i]));
                }
            }
            News::Samples(b) => {
                let period = Ratio64::new(1000, 3).expect("a period");
                let values = b.values.get::<i16>().expect("the element of the track");
                for (number, value) in (b.first_item.get()..).zip(values) {
                    let tick = b.grid.tick(period, ItemNum::new(number)).expect("a tick within the run");
                    self.samples.push((number, tick, *value, b.grid.scale));
                }
            }
            News::Gap(g) => self.gaps.push((g.track, g.first_item.get(), g.items, g.cause)),
            News::End(e) => self.ends.push((e.track, e.items.get(), e.how)),
            News::Define(_) | News::Mark(_) | News::Late(_) => {}
            News::Levels(batch) => panic!("no bank is sent: {batch:?}"),
            News::Restart(track) => panic!("track {track:?} has one run"),
        }
    }

    /// Checks every item: `number` gives the number here of an item of the recording, the ticks of samples may be
    /// `early` ticks before those of the recording.
    fn check(&mut self, number: impl Fn(u64) -> u64, early: i64) {
        let there: Vec<u64> = (FIRST..LOST).chain(ON..ITEMS).collect();
        let events: Vec<_> = there.iter().map(|n| (number(*n), signed(n * 10), n.to_le_bytes().to_vec(), n % AGAIN)).collect();
        assert_eq!(self.events, events, "number, tick, payload and relation of each event");
        assert_eq!(self.samples.len(), there.len(), "every sample once");
        for (n, (here, tick, value, worth)) in there.iter().zip(&self.samples) {
            assert_eq!((*here, i64::from(*value), *worth), (number(*n), signed(*n), scale(*n)), "sample {n}");
            let off = sample_tick(*n) - tick;
            assert!((0..=early).contains(&off), "sample {n} is at {tick}, {off} ticks before its time");
        }
        self.ends.sort_by_key(|end| end.0);
        let end = |track| (track, number(ITEMS - 1) + 1, HowOwned::Finished);
        assert_eq!(self.ends, [end(TRACK_SAMPLES), end(TRACK_EVENTS)], "each track ends once, after its last item");
    }

    /// The gap of each track, whose first item has number `first` here.
    fn check_gaps(&mut self, first: u64) {
        self.gaps.sort_by_key(|gap| gap.0);
        let gap = |track| (track, first, ON - LOST, GapCause::FellBehind);
        assert_eq!(self.gaps, [gap(TRACK_SAMPLES), gap(TRACK_EVENTS)], "what the reader was too slow for");
    }
}

/// A recording that was written up to where the reader stops for a while.
fn recording() -> Recording {
    let mut recording = Recording::new();
    recording.write(LOST);
    recording
}

/// Pumps `recording` from item [FIRST] into `writer` while it is written. It calls `after` after each poll.
fn pump_into<W: WriteItems<Error: Debug>>(recording: &mut Recording, writer: &mut W, mut after: impl FnMut(&mut W)) {
    let pressure = Pressure::RealTime { behind_max: Behind::Items(BEHIND) };
    let mut reader = StoreReader::new(&recording.store, &recording.tracks(FIRST), pressure).expect("the reader begins");
    let mut pump = Pump::default();
    let mut cx = Context::from_waker(Waker::noop());
    // more polls than what is there now takes; whether the feed is over
    let mut turn = |writer: &mut W| {
        for _ in 0..50 {
            let polled = pump.poll(&mut cx, &mut reader, writer);
            after(writer);
            if let Poll::Ready(done) = polled {
                done.expect("the pump goes on");
                return true;
            }
        }
        false
    };
    assert!(!turn(writer), "the run is still written");
    recording.write(ON + 1);
    assert!(!turn(writer), "the run is still written");
    // never too far behind again
    for end in (ON + 1..ITEMS).step_by(40).skip(1).chain([ITEMS]) {
        recording.write(end);
        assert!(!turn(writer), "the run is still written");
    }
    recording.close();
    assert!(turn(writer), "every track has ended");
}

/// Pumps `recording` over a link into `reader`, and gives what comes there.
fn over_a_link(
    recording: &mut Recording,
    writer: impl FnOnce(MemoryEnd) -> FeedWriter<MemoryEnd>,
    reader: impl FnOnce(MemoryEnd) -> FeedReader<MemoryEnd>,
) -> Came {
    let link = MemoryLink::new(5, LinkOptions { break_permille: 0, ..LinkOptions::default() });
    let (near, far) = link.connect();
    let (mut writer, mut reader) = (writer(near), reader(far));
    let mut came = Came::default();
    let mut cx = Context::from_waker(Waker::noop());
    // takes all that is on the way; whether the feed is over
    let mut take = || {
        loop {
            while let Poll::Ready(news) = reader.poll_next(&mut cx) {
                match news.expect("the other side takes what the writer took") {
                    Some(news) => came.add(news),
                    None => return true,
                }
            }
            let Some(at) = link.next_arrival() else {
                return false;
            };
            link.advance_to(at);
        }
    };
    pump_into(recording, &mut writer, |_| {
        take();
    });
    let mut cx = Context::from_waker(Waker::noop());
    let over = (0..1000).any(|_| {
        if let Poll::Ready(done) = writer.poll_finish(&mut cx) {
            done.expect("the feed goes on");
        }
        take()
    });
    assert!(over, "the other side has the end of the feed");
    came
}

#[test]
fn a_recording_goes_whole_into_a_module() {
    let mut recording = recording();
    let inputs = inputs(&recording.tracks(FIRST));
    let mut came = over_a_link(
        &mut recording,
        |near| FeedWriter::inputs(near, &Limits::DEFAULT),
        |far| {
            let mut reader = FeedReader::new(far, Receiver::new(Limits::DEFAULT));
            reader.begin_inputs(&inputs);
            reader
        },
    );
    came.check(|n| n, 0);
    came.check_gaps(LOST);
}

#[test]
fn an_output_counts_the_items_and_gaps_of_a_recording_itself() {
    let mut recording = recording();
    let input = inputs(&recording.tracks(FIRST))[0].run;
    let mut came = over_a_link(
        &mut recording,
        |near| FeedWriter::new(near, &Limits::DEFAULT),
        |far| {
            let mut reader = FeedReader::new(far, Receiver::new(Limits::DEFAULT));
            reader.begin_output(RunId { record: [6; 16], nonce: 2 }, &[input]);
            reader
        },
    );
    // the first item is its item 0; its grid begins there, at a whole tick
    came.check(|n| n - FIRST, 1);
    came.check_gaps(LOST - FIRST);
}

#[test]
fn a_recording_goes_whole_into_another_store() {
    let mut recording = recording();
    let into = memory();
    let mut sink = StoreSink::for_app(begin(&into, "copy"), &inputs(&recording.tracks(FIRST))).expect("a sink");
    let run = sink.writer().id();
    pump_into(&mut recording, &mut sink, |_| {});
    sink.close(FeedEnd::Finished).expect("the copy closes");

    // the run has no holes in its numbers
    let stored = |n: u64| if n < LOST { n - FIRST } else { n - FIRST - (ON - LOST) };
    let mut reader = StoreReader::new(&into, &recording.tracks_of(run, 0), Pressure::Everything).expect("the reader begins");
    let mut came = Came::default();
    let mut cx = Context::from_waker(Waker::noop());
    while let Poll::Ready(Some(news)) = reader.poll_next(&mut cx).map(|news| news.expect("the copy reads")) {
        came.add(news);
    }
    // the numbers and the gap are those of the recording; a stretch of the copy begins at a whole tick
    came.check(|n| n, 1);
    came.check_gaps(LOST);

    for id in recording.ids {
        let numbers = FeedNumbers::read(&into, run, id).expect("the numbers read");
        assert_eq!(numbers.source(), Some(recording.writer.id()), "whose numbers they are");
        for n in [FIRST, LOST - 1, ON, ITEMS - 1] {
            assert_eq!(numbers.stored_item(ItemNum::new(n)), StoredItem::Here(ItemNum::new(stored(n))), "item {n}");
        }
        for n in [LOST, ON - 1] {
            assert_eq!(numbers.stored_item(ItemNum::new(n)), StoredItem::LeftOut, "item {n}");
        }
        let hole = numbers.missing_before(ItemNum::new(stored(ON))).expect("the items left out");
        let why = [LeftOut { cause: LeftOutCause::FellBehind, items: ON - LOST }];
        assert_eq!((hole.first_item.get(), hole.items, &hole.left_out[..]), (LOST, ON - LOST, &why[..]), "and why");
    }
}
