//! A run written step by step: one track of events and one of complex samples.

use std::ops::Range;
use std::sync::Arc;

use eventfull_core::{InputReadOwned, ProducerOwned, RunId, RunRecordOwned, TrackId};
use eventfull_store::describe::track_def_id;
use eventfull_store::{
    CloseAs, EventsChain, EventsOptions, EventsWriter, MemoryBound, RunOptions, SeriesChain, SeriesWriter, Store, StoreOptions, StoreWriter,
};
use eventfull_time::{Clock, ClockKey, ClockOrigin, Rate, Tick};
use shrink_wrap::prelude::UNib32;
use ww_tape::samples::Scalar;
use ww_tape::{
    ClockNum, ElementDesc, Ends, EventsDef, GridDefOwned, ItemsOwned, Magnitude, Ratio64, Segment, TrackDefOwned, TrackKindOwned, TrackNum,
    TrackRepeat,
};
use ww_version::{FullVersionOwned, VersionOwned};

/// Items of a chunk and bytes of a chunk, small so that a short run has many.
const CHUNK_ITEMS: u32 = 50;
const CHUNK_BYTES: usize = 1000;

pub fn memory() -> Arc<Store> {
    Arc::new(Store::memory(StoreOptions::deterministic(), MemoryBound::default()).expect("a memory store"))
}

pub fn begin(store: &Store, name: &str) -> StoreWriter {
    begin_of(store, name, vec![])
}

/// [begin] of a run that reads `inputs`.
pub fn begin_of(store: &Store, name: &str, inputs: Vec<InputReadOwned>) -> StoreWriter {
    let record = RunRecordOwned {
        producer: ProducerOwned {
            id: name.into(),
            version: FullVersionOwned::new("eventfull_feed_store".into(), VersionOwned::new(0, 1, 0)),
            git_sha: String::new(),
        },
        settings: None,
        inputs,
        covers: None,
        application: None,
        aliases: vec![],
        covers_parts: vec![],
    };
    let options = RunOptions {
        chunk_items: CHUNK_ITEMS,
        chunk_bytes: CHUNK_BYTES,
        ..RunOptions::deterministic()
    };
    store.begin_run(&record, options).expect("a run begins")
}

fn def(number: u32, name: &str, scalar: Scalar, kind: TrackKindOwned) -> TrackDefOwned {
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

pub struct Writing {
    pub run: RunId,
    pub events: TrackId,
    pub iq: TrackId,
    writer: StoreWriter,
    handles: Option<(EventsWriter, SeriesWriter)>,
    step: i64,
}

impl Writing {
    pub fn begin(store: &Store) -> Self {
        Self::begin_with(store, "recorder", EventsChain::Shared, SeriesChain::Shared)
    }

    /// [Self::begin] of a run called `name` with a stream file for each track.
    pub fn begin_apart(store: &Store, name: &str) -> Self {
        Self::begin_with(store, name, EventsChain::Own, SeriesChain::Own)
    }

    fn begin_with(store: &Store, name: &str, events_chain: EventsChain, series_chain: SeriesChain) -> Self {
        let mut writer = begin(store, name);
        let clock = Clock::with_tick_resolution(ClockKey(1), ClockOrigin::Boot, Rate::new(Magnitude::pow10(9)), "host".into());
        let number = writer.add_clock(&clock.expect("a clock")).expect("the first clock");
        assert_eq!(number, 1, "the number the tracks name");
        let events = def(1, "events", Scalar::U8, TrackKindOwned::Events(EventsDef { ends: Ends::Spans, flags: true }));
        let grid = GridDefOwned {
            channels: UNib32(2),
            period: Ratio64::new(8, 1).expect("a period"),
            scale: Magnitude::ONE,
            summaries: None,
            media: None,
            axes: vec![],
        };
        let iq = def(2, "iq", Scalar::I16, TrackKindOwned::Series(grid));
        // the events come in order, so each is final at once
        let in_order = EventsOptions { window: Some(0), chain: events_chain };
        Self {
            run: writer.id(),
            events: track_def_id(&events),
            iq: track_def_id(&iq),
            handles: Some((
                writer.add_events_track_with(&events, in_order).expect("a track"),
                writer.add_series_track(&iq, Tick(0), None, series_chain).expect("a track"),
            )),
            writer,
            step: 0,
        }
    }

    /// Writes 17 events and 40 samples more, 15 of them flagged; a new stretch of samples starts at step 9.
    pub fn step(&mut self) {
        let (events, iq) = self.handles.as_mut().expect("the run is open");
        for i in self.step * 17..(self.step + 1) * 17 {
            let payload = i.to_le_bytes().repeat(usize::try_from(i % 7).expect("small"));
            let flags = u32::try_from(i % 3).expect("small");
            events.push(Tick(i * 10), Tick(i * 10 + i % 5), flags, &payload).expect("an event");
        }
        if self.step == 9 {
            iq.gap(Tick(self.step * 320 + 5000)).expect("a new stretch");
        }
        let from = i16::try_from(self.step * 80).expect("small");
        let values: Vec<i16> = (from..from + 80).collect();
        // the last 10 samples of a step have the flags of the first 5 of the next
        let word = |step: i64| 1_u32 << step.rem_euclid(3);
        for (part, flags) in [(0..5, word(self.step - 1)), (5..30, 0), (30..40, word(self.step))] {
            iq.push_flagged(&values[part.start * 2..part.end * 2], flags).expect("samples");
        }
        self.step += 1;
    }

    pub fn close(&mut self, how: CloseAs<'_>) {
        self.handles = None;
        self.writer.close(how).expect("the run closes");
    }
}

/// Everything a run holds of the two tracks: each event, each sample with the timeline of the samples.
#[derive(Debug, PartialEq)]
pub struct Held {
    pub events: Vec<(i64, i64, u32, Vec<u8>)>,
    pub samples: Vec<(u64, Vec<i16>)>,
    /// The runs of flagged samples
    pub flagged: Vec<(Range<u64>, u32)>,
    /// The first and the last tick of each stretch of samples
    pub stretches: Vec<(i64, i64)>,
}

pub fn held(store: &Store, run: RunId, (events, iq): (TrackId, TrackId)) -> Held {
    let reader = store.read_run(run).expect("a run to read");
    let read = reader.chain_of(events).items(events, None).expect("events");
    assert!(read.stopped.is_none(), "every event reads");
    let samples = reader.chain_of(iq).samples::<i16>(iq, None).expect("samples");
    assert!(samples.stopped.is_none(), "every sample reads");
    let mut flagged = Vec::new();
    let read_flags = reader.chain_of(iq).visit_flags(iq, 0..u64::MAX, &mut |run, flags| flagged.push((run, flags)));
    read_flags.expect("every flag reads");
    let mut stretches: Vec<(i64, i64)> = Vec::new();
    for chunk in reader.chain_of(iq).chunks(iq).expect("chunks") {
        match stretches.last_mut() {
            Some((_, last)) if chunk.first_tick - *last == 8 => *last = chunk.last_tick,
            _ => stretches.push((chunk.first_tick, chunk.last_tick)),
        }
    }
    Held {
        events: read.items.into_iter().map(|i| (i.start, i.end, i.flags, i.payload)).collect(),
        samples: samples.runs.into_iter().map(|r| (r.first_index, r.values)).collect(),
        flagged,
        stretches,
    }
}
