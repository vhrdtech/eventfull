//! A run of three event tracks on two clocks, written from seeded workloads.

use std::path::Path;

use eventfull_core::{Ends, EventsDef, ProducerOwned, RunRecordOwned};
use eventfull_store::{ChainReader, CloseAs, EventItem, ReadMode, RunClosed, RunOptions, RunWriter};
use eventfull_time::{Clock, ClockKey, ClockMap, ClockOrigin, MapSegment, Rate, Tick};
use exact_units::{Magnitude, Ratio64};
use shrink_wrap::prelude::UNib32;
use ww_tape::{DimensionOwned, TrackDefOwned};
use ww_version::{FullVersionOwned, VersionOwned};

pub const HOST: ClockKey = ClockKey(0x4057);
pub const DEV: ClockKey = ClockKey(0xde7);

pub fn run_record(seed: u64) -> RunRecordOwned {
    RunRecordOwned {
        producer: ProducerOwned {
            id: "test".into(),
            version: FullVersionOwned::new("eventfull_store".into(), VersionOwned::new(0, 4, 0)),
            git_sha: format!("{seed:x}"),
        },
        settings: None,
        inputs: vec![],
        covers: None,
        application: None,
        aliases: Vec::new(),
    }
}

/// A 1 GHz clock.
pub fn clock(key: ClockKey, label: &str) -> Clock {
    let rate = Rate::new(Magnitude::pow10(9));
    Clock::with_tick_resolution(key, ClockOrigin::Boot, rate, label.into()).expect("a clock")
}

pub fn track(number: u32, clock: u32, label: &str, input: &str, kind: EventsDef) -> TrackDefOwned {
    TrackDefOwned {
        number: ww_tape::TrackNum::new(number),
        key: ww_tape::track_key(0xabc, &[ww_tape::Segment::Name(label)]),
        clock: ww_tape::ClockNum::new(clock),
        dimensions: vec![DimensionOwned { name: "input".into(), value: input.into() }],
        items: ww_tape::ItemsOwned::WireWeaver {
            api: FullVersionOwned::new("test_api".into(), VersionOwned::new(1, 0, 0)),
            bundle: vec![],
            path: vec![UNib32(number)],
            keys: vec![],
            item: None,
        },
        label: label.into(),
        repeat: ww_tape::TrackRepeat::Stream,
        kind: ww_tape::TrackKindOwned::Events(kind),
        owner: [0; 32],
        relations: Vec::new(),
    }
}

/// One track's items as written.
pub struct Written {
    pub def: TrackDefOwned,
    pub items: Vec<EventItem>,
}

/// The tracks of [write]: bursty instants with flags, spans, periodic instants on the device clock.
pub fn workloads(n: usize, seed: u64) -> Vec<(TrackDefOwned, Vec<EventItem>)> {
    let bursty = eventfull_datagen::bursty(n, seed);
    let spans = eventfull_datagen::bursty_spans(n, seed + 1);
    let periodic = eventfull_datagen::periodic_jitter(n, seed + 2, 1000, 100);
    let items = |w: &eventfull_datagen::Workload, flags: bool| -> Vec<EventItem> {
        w.starts
            .iter()
            .enumerate()
            .map(|(i, s)| EventItem {
                ordinal: i as u64,
                start: *s,
                end: w.ends.as_ref().map_or(*s, |e| e[i]),
                flags: if flags && i % 7 == 0 { 1 << (i % 3) } else { 0 },
                payload: (0..(i % 11)).map(|b| (b * 31 + i) as u8).collect(),
                suspect: false,
            })
            .collect()
    };
    vec![
        (track(1, 1, "rx.frames", "a", EventsDef { ends: Ends::Instants, flags: true }), items(&bursty, true)),
        (
            track(2, 1, "rx.transfers", "a", EventsDef { ends: Ends::Spans, flags: false }),
            items(&spans, false),
        ),
        (track(3, 2, "dev.tick", "b", EventsDef::INSTANTS), items(&periodic, false)),
    ]
}

/// Write the [workloads] as one run under `root`, interleaving the tracks by item.
pub fn write(root: &Path, n: usize, seed: u64, options: RunOptions) -> (RunClosed, Vec<Written>) {
    let mut w = start(root, seed, options);
    let written = push_events(&mut w, n, seed);
    (w.close(CloseAs::Closed).expect("close"), written)
}

/// A run of `run_record(seed)` with the host and device clocks and the map between them.
pub fn start(root: &Path, seed: u64, options: RunOptions) -> W {
    let mut w = W::create(root, &run_record(seed), options).expect("create");
    assert_eq!(w.add_clock(&clock(HOST, "host")).expect("clock"), 1);
    assert_eq!(w.add_clock(&clock(DEV, "dev")).expect("clock"), 2);
    let map = ClockMap::new(DEV, HOST, vec![MapSegment::new(Tick(0), None, Tick(500), Ratio64::ONE, 3).expect("segment")]).expect("map");
    w.add_map(&map).expect("map");
    w
}

/// Add the [workloads] as events tracks and push their items, interleaved by item.
pub fn push_events<R: Closes>(w: &mut W<R>, n: usize, seed: u64) -> Vec<Written> {
    let tracks = workloads(n, seed);
    for (def, _) in &tracks {
        w.add_events_track(def).expect("track");
    }
    for i in 0..n {
        for (def, items) in &tracks {
            let it = &items[i];
            w.push(def.number.get(), Tick(it.start), Tick(it.end), it.flags, &it.payload).expect("push");
        }
    }
    tracks.into_iter().map(|(def, items)| Written { def, items }).collect()
}

/// Every item of every written track read back equals what was written.
pub fn assert_items<P: eventfull_store::PieceSources>(r: &ChainReader<P>, written: &[Written]) {
    for w in written {
        let id = eventfull_store::describe::track_def_id(&w.def);
        assert_eq!(r.items(id, None).expect("items").items, w.items, "track {}", w.def.label);
    }
}

pub fn read_dir(dir: &Path) -> ChainReader<eventfull_store::PieceFiles> {
    ChainReader::open_dir(dir, ReadMode::Prefix).expect("open")
}

/// A writer that closes as a [RunWriter] does: a [RunWriter] or a store's [StoreWriter](eventfull_store::StoreWriter).
pub trait Closes: Sized {
    fn get(&self) -> &RunWriter;
    fn get_mut(&mut self) -> &mut RunWriter;
    fn end(self, how: CloseAs<'_>) -> Result<RunClosed, eventfull_store::StoreError>;
}

impl Closes for RunWriter {
    fn get(&self) -> &RunWriter {
        self
    }
    fn get_mut(&mut self) -> &mut RunWriter {
        self
    }
    fn end(mut self, how: CloseAs<'_>) -> Result<RunClosed, eventfull_store::StoreError> {
        self.close(how)
    }
}

impl Closes for eventfull_store::StoreWriter {
    fn get(&self) -> &RunWriter {
        self
    }
    fn get_mut(&mut self) -> &mut RunWriter {
        self
    }
    fn end(mut self, how: CloseAs<'_>) -> Result<RunClosed, eventfull_store::StoreError> {
        self.close(how)
    }
}

/// A run writer with the handle of every track it added, called by track number as one thread would.
pub struct W<R: Closes = RunWriter> {
    pub w: R,
    pub events: std::collections::BTreeMap<u32, eventfull_store::EventsWriter>,
    pub series: std::collections::BTreeMap<u32, eventfull_store::SeriesWriter>,
    /// Where series go when added
    pub chain: eventfull_store::SeriesChain,
}

impl W<RunWriter> {
    pub fn create(root: &Path, run: &RunRecordOwned, options: RunOptions) -> Result<Self, eventfull_store::StoreError> {
        RunWriter::create(root, run, options).map(Self::new)
    }
}

impl<R: Closes> std::ops::Deref for W<R> {
    type Target = RunWriter;
    fn deref(&self) -> &RunWriter {
        self.w.get()
    }
}

impl<R: Closes> std::ops::DerefMut for W<R> {
    fn deref_mut(&mut self) -> &mut RunWriter {
        self.w.get_mut()
    }
}

impl<R: Closes> W<R> {
    /// Series added get chains of their own, as the tests of a series chain want.
    pub fn new(w: R) -> Self {
        Self {
            w,
            events: Default::default(),
            series: Default::default(),
            chain: eventfull_store::SeriesChain::Own,
        }
    }

    pub fn add_events_track(&mut self, def: &TrackDefOwned) -> Result<(), eventfull_store::StoreError> {
        let h = self.w.get_mut().add_events_track(def)?;
        self.events.insert(def.number.get(), h);
        Ok(())
    }

    pub fn add_series_track(&mut self, def: &TrackDefOwned, first: Tick, codec: ww_tape::Codec) -> Result<(), eventfull_store::StoreError> {
        let h = self.w.get_mut().add_series_track(def, first, Some(codec), self.chain)?;
        self.series.insert(def.number.get(), h);
        Ok(())
    }

    fn ev(&mut self, track: u32) -> Result<&mut eventfull_store::EventsWriter, eventfull_store::StoreError> {
        self.events
            .get_mut(&track)
            .ok_or(eventfull_store::StoreError::Refused(eventfull_store::Refused::UnknownTrack { number: track }))
    }

    fn se(&mut self, track: u32) -> Result<&mut eventfull_store::SeriesWriter, eventfull_store::StoreError> {
        self.series
            .get_mut(&track)
            .ok_or(eventfull_store::StoreError::Refused(eventfull_store::Refused::UnknownTrack { number: track }))
    }

    pub fn push(&mut self, track: u32, start: Tick, end: Tick, flags: u32, payload: &[u8]) -> Result<(), eventfull_store::StoreError> {
        self.ev(track)?.push(start, end, flags, payload)
    }

    pub fn push_samples<T: ww_tape::Sample + Send + 'static>(
        &mut self,
        track: u32,
        values: &[T],
    ) -> Result<(), eventfull_store::StoreError> {
        self.se(track)?.push_samples(values)
    }

    pub fn series_gap(&mut self, track: u32, tick: Tick) -> Result<(), eventfull_store::StoreError> {
        self.se(track)?.gap(tick)
    }

    pub fn series_restart(&mut self, track: u32, tick: Tick, scale: Magnitude) -> Result<(), eventfull_store::StoreError> {
        self.se(track)?.restart(tick, scale)
    }

    pub fn series_rescale(&mut self, track: u32, scale: Magnitude) -> Result<(), eventfull_store::StoreError> {
        self.se(track)?.rescale(scale)
    }

    /// Every track's open chunk sealed, as a live writer's flush.
    pub fn seal_all(&mut self) -> Result<(), eventfull_store::StoreError> {
        for h in self.events.values_mut() {
            h.seal()?;
        }
        for h in self.series.values_mut() {
            h.seal()?;
        }
        self.w.get().seal_all()
    }

    pub fn close(self, how: CloseAs<'_>) -> Result<RunClosed, eventfull_store::StoreError> {
        let Self { w, events, series, .. } = self;
        drop(events);
        drop(series);
        w.end(how)
    }
}

/// The item of a state read that no lost record can hide.
pub fn whole(s: eventfull_store::StateAt) -> Option<eventfull_store::EventItem> {
    assert!(s.whole, "a state read with nothing lost: {s:?}");
    s.item
}

/// A state events track, number 2 on clock 1: instants, each the track's state from its start on.
pub fn state_track() -> TrackDefOwned {
    TrackDefOwned {
        repeat: ww_tape::TrackRepeat::STATE,
        ..track(2, 1, "mode", "m", EventsDef::INSTANTS)
    }
}

/// The id of [state_track].
pub fn state_id() -> eventfull_core::TrackId {
    eventfull_store::describe::track_def_id(&state_track())
}

/// (start, payload) of each item.
pub fn starts_payloads<'a>(items: impl IntoIterator<Item = &'a eventfull_store::EventItem>) -> Vec<(i64, Vec<u8>)> {
    items.into_iter().map(|i| (i.start, i.payload.clone())).collect()
}

/// CRC-32C, bitwise: what ww_tape checks a block and a chunk head with.
pub fn crc32c(bytes: &[u8]) -> u32 {
    let mut crc = !0u32;
    for b in bytes {
        crc ^= u32::from(*b);
        for _ in 0..8 {
            crc = if crc & 1 != 0 { (crc >> 1) ^ 0x82f6_3b78 } else { crc >> 1 };
        }
    }
    !crc
}

/// Block `block` with its CRC (the last 4 bytes) made again after an edit.
pub fn reseal(block: &mut [u8]) {
    let n = block.len();
    let crc = crc32c(&block[..n - 4]);
    block[n - 4..].copy_from_slice(&crc.to_le_bytes());
}

/// The name a piece is written under until it is finished: `NAME.partial`.
pub fn partial_name(path: &std::path::Path) -> std::path::PathBuf {
    let mut name = path.as_os_str().to_owned();
    name.push(".partial");
    std::path::PathBuf::from(name)
}

/// The name of the lock file a piece's writer holds beside it: `NAME.lock`.
pub fn lock_name(path: &std::path::Path) -> std::path::PathBuf {
    let mut name = path.as_os_str().to_owned();
    name.push(".lock");
    std::path::PathBuf::from(name)
}
