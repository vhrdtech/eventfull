//! Runs of raw IQ and CAN frames, made by a seed, and what a store holds of one.

use std::sync::Arc;

use eventfull_core::{ProducerOwned, RunId, RunRecordOwned, TrackId};
use eventfull_feed_store::StoreTrack;
use eventfull_store::describe::track_def_id;
use eventfull_store::{
    CloseAs, EventsOptions, EventsWriter, MemoryBound, Refused, RunOptions, SeriesChain, SeriesWriter, Store, StoreError, StoreOptions,
    StoreWriter,
};
use eventfull_time::{Clock, ClockKey, ClockOrigin, Rate, Tick};
use shrink_wrap::prelude::UNib32;
use ww_tape::samples::Scalar;
use ww_tape::{
    ClockNum, ElementDesc, Ends, EventsDef, GridDefOwned, ItemNum, ItemsOwned, Magnitude, Ratio64, Segment, TrackDefOwned, TrackKindOwned,
    TrackNum, TrackRepeat,
};
use ww_version::{FullVersionOwned, VersionOwned};

/// Items of a chunk and bytes of a chunk, small so that a short run has many.
const CHUNK_ITEMS: u32 = 64;
const CHUNK_BYTES: usize = 4096;
/// CAN frames of a step.
pub const FRAMES: usize = 40;
/// Complex samples of a step: 8 us of a receiver at 125 MS/s.
pub const SAMPLES: usize = 1000;
/// The time from one sample to the next, in ticks of 1 ns.
const PERIOD: i64 = 8;
/// The time a step takes, in ticks: a little longer than its samples, so no frame of the next step is early.
const STEP: i64 = 10_000;
/// The step whose samples start late: the receiver lost some.
const LOST_AT: u32 = 5;

/// Numbers that look random, the same for a seed (splitmix64).
#[derive(Debug, Clone)]
pub struct Random(u64);

impl Random {
    pub fn new(seed: u64) -> Self {
        Self(seed)
    }

    pub fn number(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        z ^ (z >> 31)
    }

    /// One of the numbers below `end`, 0 when there is none.
    pub fn below(&mut self, end: u64) -> u64 {
        self.number().checked_rem(end).unwrap_or(0)
    }
}

/// A store in memory.
pub fn memory() -> Arc<Store> {
    Arc::new(Store::memory(StoreOptions::deterministic(), MemoryBound::default()).expect("a memory store"))
}

/// A run of the producer `name`.
pub fn begin(store: &Store, name: &str) -> StoreWriter {
    let record = RunRecordOwned {
        producer: ProducerOwned {
            id: name.into(),
            version: FullVersionOwned::new("eventfull_module_trial".into(), VersionOwned::new(0, 1, 0)),
            git_sha: String::new(),
        },
        settings: None,
        inputs: vec![],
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

/// The clock of a recording, which its tracks name by the number 1.
pub fn add_host_clock(writer: &mut StoreWriter) {
    let clock = Clock::with_tick_resolution(ClockKey(1), ClockOrigin::Boot, Rate::new(Magnitude::pow10(9)), "host".into());
    let number = writer.add_clock(&clock.expect("a clock")).expect("the first clock");
    assert_eq!(number, 1, "the number the tracks name");
}

/// Track `number`, of numbers of type `scalar`, on that clock.
pub fn def(number: u32, name: &str, scalar: Scalar, kind: TrackKindOwned) -> TrackDefOwned {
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

/// A run while it is recorded: a track of CAN frames and one of raw IQ, on one clock.
pub struct Recording {
    pub run: RunId,
    pub can: TrackId,
    pub iq: TrackId,
    writer: StoreWriter,
    handles: Option<(EventsWriter, SeriesWriter)>,
    random: Random,
    /// The steps recorded so far
    step: u32,
}

impl Recording {
    pub fn begin(store: &Store, seed: u64) -> Self {
        let mut writer = begin(store, "recorder");
        add_host_clock(&mut writer);
        let can = def(1, "can", Scalar::U8, TrackKindOwned::Events(EventsDef { ends: Ends::Spans, flags: true }));
        // the frames come in order: each is final, and so in the feed, at once
        let in_order = EventsOptions { window: Some(0), ..EventsOptions::default() };
        let grid = GridDefOwned {
            channels: UNib32(2),
            period: Ratio64::new(PERIOD.unsigned_abs(), 1).expect("a period"),
            scale: Magnitude::ONE,
            summaries: None,
            media: None,
            axes: vec![],
        };
        let iq = def(2, "iq", Scalar::I16, TrackKindOwned::Series(grid));
        Self {
            run: writer.id(),
            can: track_def_id(&can),
            iq: track_def_id(&iq),
            handles: Some((
                writer.add_events_track_with(&can, in_order).expect("a track"),
                writer.add_series_track(&iq, Tick(0), None, SeriesChain::Shared).expect("a track"),
            )),
            writer,
            random: Random::new(seed),
            step: 0,
        }
    }

    /// A run of `steps` steps, closed.
    pub fn whole(store: &Store, seed: u64, steps: u32) -> Self {
        let mut recording = Self::begin(store, seed);
        (0..steps).for_each(|_| recording.step());
        recording.close();
        recording
    }

    /// Records [FRAMES] CAN frames and [SAMPLES] complex samples more.
    pub fn step(&mut self) {
        let (can, iq) = self.handles.as_mut().expect("the run is open");
        let from = i64::from(self.step) * STEP;
        for i in 0..FRAMES {
            let start = from + i64::try_from(i).expect("small") * 200;
            let len = usize::try_from(self.random.below(9)).expect("at most 8");
            let end = start + 50 + i64::try_from(len).expect("small") * 8;
            // a frame's identifier of 29 bits, then its 0 to 8 bytes
            let mut payload = u32::try_from(self.random.below(1 << 29)).expect("29 bits").to_le_bytes().to_vec();
            payload.extend(self.random.number().to_le_bytes().into_iter().take(len));
            let flags = u32::try_from(self.random.below(4)).expect("small");
            can.push(Tick(start), Tick(end), flags, &payload).expect("a frame");
        }
        if self.step == LOST_AT {
            iq.gap(Tick(from)).expect("a new stretch");
        }
        let samples = (0..SAMPLES * 2).map(|_| {
            let [low, high, ..] = self.random.number().to_le_bytes();
            i16::from_le_bytes([low, high])
        });
        iq.push_samples(&samples.collect::<Vec<i16>>()).expect("samples");
        self.step += 1;
    }

    /// The steps recorded so far.
    pub fn steps(&self) -> u32 {
        self.step
    }

    /// Whether it is still recorded.
    pub fn is_open(&self) -> bool {
        self.handles.is_some()
    }

    pub fn close(&mut self) {
        self.handles = None;
        self.writer.close(CloseAs::Closed).expect("the run closes");
    }

    /// The two tracks as a feed takes them, numbered otherwise than in the run.
    pub fn tracks(&self) -> Vec<StoreTrack> {
        let track = |number, id| StoreTrack {
            number: TrackNum::new(number),
            run: self.run,
            id,
            first_item: ItemNum::ZERO,
            known_to: None,
        };
        vec![track(7, self.can), track(3, self.iq)]
    }
}

/// How many sealed chunks run `recording` has in `store`, of both tracks.
pub fn chunks(store: &Store, recording: &Recording) -> usize {
    let reader = store.read_run(recording.run).expect("a run to read");
    let of = |track| reader.chain_of(track).chunks(track).expect("chunks").len();
    of(recording.can) + of(recording.iq)
}

/// How run `run` of `store` defines `track`, and its clock. The numbers and the owner, which every run gives anew, are left
/// out.
pub fn defined(store: &Store, run: RunId, track: TrackId) -> (Clock, TrackDefOwned) {
    let described = store.described(run).expect("the definitions of the run");
    let def = described.track_by_id(track).expect("the track is defined").clone();
    let clock = described.clocks.get(&def.clock.get()).expect("its clock is defined").clone();
    let def = TrackDefOwned {
        number: TrackNum::new(1),
        clock: ClockNum::new(1),
        owner: [0; 32],
        ..def
    };
    (clock, def)
}

/// Everything a run holds of the two tracks: each frame, each sample, the timeline of the samples.
#[derive(Debug, Default, PartialEq)]
pub struct Held {
    pub frames: Vec<(i64, i64, u32, Vec<u8>)>,
    /// The channels interleaved
    pub samples: Vec<i16>,
    /// The first and the last tick of each stretch of samples
    pub stretches: Vec<(i64, i64)>,
}

/// What `read` gives; None of a track that a copy cut short got nothing of.
fn there<T>(read: Result<T, StoreError>) -> Option<T> {
    match read {
        Err(StoreError::Refused(Refused::UnknownTrackId { .. })) => None,
        read => Some(read.expect("the track reads")),
    }
}

/// What run `run` of `store` holds of the tracks of `recording`.
pub fn held(store: &Store, run: RunId, recording: &Recording) -> Held {
    let (can, iq) = (recording.can, recording.iq);
    let reader = store.read_run(run).expect("a run to read");
    let read = there(reader.chain_of(can).items(can, None));
    assert!(read.iter().all(|r| r.stopped.is_none()), "every frame reads");
    let numbers = read.iter().flat_map(|r| &r.items).map(|i| i.ordinal);
    assert!(numbers.zip(0..).all(|(ordinal, at)| ordinal == at), "the frames are numbered from 0");
    let samples = there(reader.chain_of(iq).samples::<i16>(iq, None));
    assert!(samples.iter().all(|s| s.stopped.is_none()), "every sample reads");
    let mut next = 0;
    for run in samples.iter().flat_map(|s| &s.runs) {
        assert_eq!(run.first_index, next, "the samples are numbered from 0");
        next += u64::try_from(run.values.len() / 2).expect("small");
    }
    let mut stretches: Vec<(i64, i64)> = Vec::new();
    for chunk in there(reader.chain_of(iq).chunks(iq)).into_iter().flatten() {
        match stretches.last_mut() {
            Some((_, last)) if chunk.first_tick - *last == PERIOD => *last = chunk.last_tick,
            _ => stretches.push((chunk.first_tick, chunk.last_tick)),
        }
    }
    Held {
        frames: read.into_iter().flat_map(|r| r.items).map(|i| (i.start, i.end, i.flags, i.payload)).collect(),
        samples: samples.into_iter().flat_map(|s| s.runs).flat_map(|r| r.values).collect(),
        stretches,
    }
}
