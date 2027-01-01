//! The projects the tests read: a run with a series and an events track in files of their own and an events track in the
//! project file, whose bytes no codec makes small.

use std::path::Path;

use eventfull_core::{Element, ElementDesc, Ends, EventsDef, ProducerOwned, RunId, RunRecordOwned, TrackId};
use eventfull_store::{
    Aborted, CloseAs, EventsChain, EventsOptions, EventsWriter, GatherOptions, ProjectOptions, RunOptions, SeriesChain, SeriesWriter,
    Store, StoreOptions, StoreWriter, default_codec,
};
use eventfull_time::{Clock, ClockKey, ClockOrigin, Rate, Tick};
use exact_units::{Bytes, Magnitude, Ratio64};
use shrink_wrap::prelude::UNib32;
use ww_tape::{TrackDefOwned, TrackKindOwned};
use ww_tape_summary::{SeriesStats, SeriesSummarySpec};
use ww_version::{FullVersionOwned, VersionOwned};

use crate::PROJECT;

/// Ticks from a sample to the next, and from an item to the next.
const PERIOD: u64 = 1_000;
/// Items of each events track of a closed run.
const ITEMS: u64 = 3_000;
/// Samples written with each item.
const SAMPLES: u64 = 100;
/// Bytes of each item. An opening reads the first and the last block of a stream file, for the clocks only that file
/// defines. With these every file of a closed run is over 3 blocks long, so that some of its data is in neither.
const PAYLOAD_BYTES: usize = 400;

fn record(seed: u64) -> RunRecordOwned {
    RunRecordOwned {
        producer: ProducerOwned {
            id: "test".into(),
            version: FullVersionOwned::new("eventfull_remote_store".into(), VersionOwned::new(0, 1, 0)),
            git_sha: format!("{seed:x}"),
        },
        settings: None,
        inputs: Vec::new(),
        covers: None,
        application: None,
        aliases: Vec::new(),
        covers_parts: Vec::new(),
    }
}

fn track(number: u32, label: &str, items: ww_tape::ItemsOwned, kind: TrackKindOwned) -> TrackDefOwned {
    TrackDefOwned {
        number: ww_tape::TrackNum::new(number),
        key: ww_tape::track_key(0xabc, &[ww_tape::Segment::Name(label)]),
        clock: ww_tape::ClockNum::new(1),
        dimensions: Vec::new(),
        items,
        label: label.into(),
        repeat: ww_tape::TrackRepeat::Stream,
        kind,
        owner: [0; 32],
        relations: Vec::new(),
        defined_twice: false,
    }
}

fn events(number: u32, label: &str, kind: EventsDef) -> TrackDefOwned {
    let items = ww_tape::ItemsOwned::WireWeaver {
        api: FullVersionOwned::new("test_api".into(), VersionOwned::new(1, 0, 0)),
        bundle: vec![],
        path: vec![UNib32(number)],
        keys: vec![],
        item: None,
        wire: Some(ww_tape::WireVersion::new(1, 0)),
    };
    track(number, label, items, TrackKindOwned::Events(kind))
}

/// Spans, in a stream file of their own.
fn packets() -> TrackDefOwned {
    events(1, "packets", EventsDef { ends: Ends::Spans, flags: true })
}

/// Instants, in the project file.
fn notes() -> TrackDefOwned {
    events(2, "notes", EventsDef::INSTANTS)
}

/// A series with summaries, in a stream file of its own.
fn volts() -> TrackDefOwned {
    let element = ElementDesc::of(Element::I32);
    let series = ww_tape::GridDefOwned {
        channels: UNib32(1),
        period: Ratio64::int(PERIOD).expect("positive"),
        scale: Magnitude::pow10(-3),
        summaries: Some(SeriesSummarySpec { base_shift: 6, stats: SeriesStats::all(element), clip: None }),
        media: None,
        axes: Vec::new(),
    };
    track(3, "volts", ww_tape::ItemsOwned::Numbers { element, unit: None }, TrackKindOwned::Series(series))
}

pub fn packets_id() -> TrackId {
    eventfull_store::describe::track_def_id(&packets())
}

pub fn notes_id() -> TrackId {
    eventfull_store::describe::track_def_id(&notes())
}

pub fn volts_id() -> TrackId {
    eventfull_store::describe::track_def_id(&volts())
}

/// `len` bytes no codec makes small, others for each `seed`.
pub fn noise(seed: u64, len: usize) -> Vec<u8> {
    let mut state = seed.wrapping_mul(0x9e37_79b9_7f4a_7c15) | 1;
    let next = |_| {
        state ^= state << 13;
        state ^= state >> 7;
        state ^= state << 17;
        state.to_le_bytes()
    };
    (0..len.div_ceil(8)).flat_map(next).take(len).collect()
}

/// Begin a run in `store` that holds the packets alone.
pub fn begin_packets(store: &Store, options: RunOptions) -> (StoreWriter, EventsWriter) {
    let mut writer = store.begin_run(&record(1), options).expect("begin");
    writer.add_clock(&clock()).expect("clock");
    let own = EventsOptions { window: None, chain: EventsChain::Own };
    let packets = writer.add_events_track_with(&packets(), own).expect("packets");
    (writer, packets)
}

fn clock() -> Clock {
    let clock = Clock::with_tick_resolution(ClockKey(0x5ec), ClockOrigin::Boot, Rate::new(Magnitude::pow10(9)), "host".into());
    clock.expect("a clock")
}

/// A run being written.
pub struct Writing {
    writer: StoreWriter,
    packets: EventsWriter,
    notes: EventsWriter,
    volts: SeriesWriter,
    /// Items written to each events track
    written: u64,
}

impl Writing {
    /// Begin the run of `seed` in `store`, its tracks defined.
    pub fn begin(store: &Store, seed: u64) -> Self {
        let options = RunOptions { chunk_items: 64, window: 0, ..RunOptions::deterministic() };
        let mut writer = store.begin_run(&record(seed), options).expect("begin");
        writer.add_clock(&clock()).expect("clock");
        let own = EventsOptions { window: None, chain: EventsChain::Own };
        let packets = writer.add_events_track_with(&packets(), own).expect("packets");
        let notes = writer.add_events_track(&notes()).expect("notes");
        let codec = default_codec(ElementDesc::of(Element::I32));
        let volts = writer.add_series_track(&volts(), Tick(0), Some(codec), SeriesChain::Own).expect("volts");
        Self { writer, packets, notes, volts, written: 0 }
    }

    pub fn run(&self) -> RunId {
        self.writer.id()
    }

    /// Write `items` more items to each events track, and [SAMPLES] samples with each.
    pub fn push(&mut self, items: u64) {
        for i in self.written..self.written + items {
            let at = i64::try_from(i * PERIOD).expect("small");
            let payload = noise(i + 1, PAYLOAD_BYTES);
            self.packets
                .push(Tick(at), Tick(at + 700), u32::from(i.is_multiple_of(3)), &payload)
                .expect("a packet");
            self.notes.push(Tick(at), Tick(at), 0, &payload).expect("a note");
        }
        let bytes = noise(self.written + 7, usize::try_from(items * SAMPLES * 4).expect("small"));
        let samples: Vec<i32> = bytes.as_chunks::<4>().0.iter().map(|b| i32::from_le_bytes(*b) >> 8).collect();
        self.volts.push_samples(&samples).expect("samples");
        self.written += items;
    }

    /// Seal what was written, so that a flush of the project shows it.
    pub fn seal(&mut self) {
        self.packets.seal().expect("seal the packets");
        self.notes.seal().expect("seal the notes");
        self.volts.seal().expect("seal the samples");
    }

    pub fn close(self) -> RunId {
        self.end(CloseAs::Closed)
    }

    /// Close the run as `how` says.
    pub fn end(self, how: CloseAs<'_>) -> RunId {
        let Self { mut writer, packets, notes, volts, .. } = self;
        drop((packets, notes, volts));
        let run = writer.id();
        writer.close(how).expect("close");
        run
    }
}

/// The tracks of every run.
pub fn tracks() -> [TrackId; 3] {
    [packets_id(), notes_id(), volts_id()]
}

/// Put the tracks of `run` on the timeline of `store`.
pub fn put(store: &Store, run: RunId) {
    store.put(run, &tracks(), None, Aborted::Refuse).expect("put");
}

/// The project in `folder` open to write.
pub fn writer_in(folder: &Path) -> Store {
    Store::open(&folder.join(PROJECT), StoreOptions::deterministic()).expect("open to write")
}

/// A closed run of seed `seed` in `store`, on no timeline.
pub fn hidden(store: &Store, seed: u64) -> RunId {
    let mut w = Writing::begin(store, seed);
    w.push(ITEMS);
    w.close()
}

/// A closed run of seed `seed` in `store`, on the timeline.
pub fn closed(store: &Store, seed: u64) -> RunId {
    let run = hidden(store, seed);
    put(store, run);
    run
}

/// Options whose close gathers what an opening needs, whatever that gains.
pub fn gathering() -> ProjectOptions {
    ProjectOptions {
        gather: GatherOptions {
            bytes_min: Bytes::new(0),
            times_min: 0,
            ..GatherOptions::default()
        },
        ..ProjectOptions::deterministic()
    }
}

/// A closed run of seed `seed` in `store` whose notes lie in `chunks` chunks of one item in the project file.
pub fn many_chunks(store: &Store, seed: u64, chunks: u64) {
    let options = RunOptions { chunk_items: 1, window: 0, ..RunOptions::deterministic() };
    let mut writer = store.begin_run(&record(seed), options).expect("begin");
    writer.add_clock(&clock()).expect("clock");
    let mut items = writer.add_events_track(&notes()).expect("notes");
    for i in 0..chunks {
        let at = Tick(i64::try_from(i * PERIOD).expect("small"));
        items.push(at, at, 0, &[1]).expect("a note");
    }
    drop(items);
    writer.close(CloseAs::Closed).expect("close");
}

/// A project in `folder` with one closed run, itself closed.
pub fn one_run(folder: &Path) -> RunId {
    let store = writer_in(folder);
    let run = closed(&store, 1);
    store.close().expect("close the project");
    run
}
