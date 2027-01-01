//! Seeded sample runs written to an eventfull store in a scratch folder and read back as a finished run.
//!
//! - [events_run]: one events track of any items on a clock of choice.
//! - [can]: frame 2's CAN run of the UI design and a decoder that names its frames.
//! - [series]: frame 4's phase currents and microphone level, and a long run of the currents for the bench.
//! - [grid]: a microphone's spectrogram as a grid track, for the heat-map lane.
//! - [logic]: a small design as a bank of digital signals (TL-394).
//! - [matched]: what a search of the lanes of every kind found so far (TL-387).
//! - [sound]: a long sound file's spectrogram being computed a batch at a time.
//! - [store]: a store holding a closed run and runs being written, for the timeline over a store.
//! - [pieces]: overlapping spans, a piece of a screen each, for lanes in rows (TL-199).
//! - [references]: a project that shows runs of other projects, one of them missing (CORE-160, TL-204).
//!   A lane written in pieces, one run each (TL-327).
//! - [callsites]: two runs whose marks name callsites by ids each run defines, for decoders per run (TL-90).
//! - [xy]: runs of a robot's pose driving figure-eights, for the XY view (TL-150).
//! - [streams]: tracks of an API's streams that name no item type (TL-93).
//! - [frames]: an events track of such items, CAN-like frames, for the producers over decoded frames.
//!
//! The gallery draws them; view tests and benches read them through the real store, so what they test is what the
//! widget will read. Each run is written once into a [cache] every process shares and opened read-only.

use eventfull_core::RunId;
use eventfull_core::{Ends, EventsDef, ProducerOwned, RunRecordOwned, TrackId};
use eventfull_store::{
    ChainReader, ChunkCache, CloseAs, JoinedReads, OPEN_FILES_MAX, OpenFiles, ProjectOptions, ProjectPieces, ReadMode, RunFile, RunOptions,
    RunReader, StoreError, VerdictTable,
};
use eventfull_time::{Clock, ClockError, ClockKey, ClockOrigin, FloatSecs, Rate, Tick};
use exact_units::Magnitude;
use shrink_wrap::prelude::UNib32;
use ww_tape::{DimensionOwned, TrackDefOwned, TrackKindOwned};
use ww_version::{FullVersionOwned, VersionOwned};

pub mod attitude;
pub mod bursts;
pub mod cache;
pub mod callsites;
pub mod can;
pub mod frames;
pub mod grid;
pub mod hosts;
mod imported;
pub mod keep;
pub mod kinds;
pub mod live_sound;
pub mod logic;
pub mod matched;
pub mod media;
pub mod pieces;
pub mod references;
pub mod series;
pub mod singles;
pub mod sound;
pub mod status;
pub mod store;
pub mod streams;
pub mod unsaved;
pub mod xy;

/// The key of the clock [ns_clock] makes.
pub const HOST: ClockKey = ClockKey(0x4057);

/// The key of the clock [file_clock] makes: a file's own, from its start, placed on the host's by a manual map.
pub const FILE_CLOCK: ClockKey = ClockKey(0xF11E);

/// Why a sample run could not be made.
#[derive(Debug)]
pub enum SampleError {
    /// The scratch folder.
    Io(std::io::Error),
    /// The clock asked for.
    Clock(ClockError),
    /// The store refused a write or a read.
    Store(StoreError),
    /// A series of more channels than a track holds.
    Shape {
        /// The channels asked for.
        channels: usize,
    },
    /// A series run without a stretch to start it.
    Empty,
    /// A long run's length outside 0 to [series::LONG_RUN_MAX].
    Span {
        /// The length asked for.
        span: FloatSecs,
    },
    /// An item's bytes could not be written.
    Bytes(shrink_wrap::Error),
    /// A chunk to damage that the track does not hold.
    NoChunk {
        /// The chunk asked for, counted from 0.
        k: usize,
    },
    /// The spectrogram producer refused or stopped.
    Spectrogram(eventfull_spectrogram::Error),
}

impl std::fmt::Display for SampleError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Io(e) => write!(f, "scratch folder: {e}"),
            Self::Clock(e) => write!(f, "clock: {e}"),
            Self::Store(e) => write!(f, "store: {e}"),
            Self::Shape { channels } => write!(f, "{channels} channels: a series track holds at most 65 535"),
            Self::Span { span } => {
                let (hours, max) = (span.get() / 3600.0, series::LONG_RUN_MAX.get() / 3600.0);
                write!(f, "{hours} hours: a long run is above 0 and at most {max} hours")
            }
            Self::Empty => write!(f, "a series run needs a stretch to start"),
            Self::Bytes(e) => write!(f, "an item's bytes: {e}"),
            Self::NoChunk { k } => write!(f, "the track holds no chunk {k}"),
            Self::Spectrogram(e) => write!(f, "spectrogram: {e}"),
        }
    }
}

impl std::error::Error for SampleError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Io(e) => Some(e),
            Self::Clock(e) => Some(e),
            Self::Store(e) => Some(e),
            Self::Bytes(e) => Some(e),
            Self::Spectrogram(e) => Some(e),
            Self::Shape { .. } | Self::Empty | Self::Span { .. } | Self::NoChunk { .. } => None,
        }
    }
}

impl From<StoreError> for SampleError {
    fn from(e: StoreError) -> Self {
        Self::Store(e)
    }
}

impl From<ClockError> for SampleError {
    fn from(e: ClockError) -> Self {
        Self::Clock(e)
    }
}

impl From<shrink_wrap::Error> for SampleError {
    fn from(e: shrink_wrap::Error) -> Self {
        Self::Bytes(e)
    }
}

impl From<eventfull_spectrogram::Error> for SampleError {
    fn from(e: eventfull_spectrogram::Error) -> Self {
        Self::Spectrogram(e)
    }
}

impl From<std::io::Error> for SampleError {
    fn from(e: std::io::Error) -> Self {
        Self::Io(e)
    }
}

/// One item to write: start and end ticks, flags and payload.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Item {
    /// Start tick.
    pub start: Tick,
    /// End tick, the start for an instant.
    pub end: Tick,
    /// Flags, ORed up into groups.
    pub flags: u32,
    /// Payload bytes.
    pub payload: Vec<u8>,
}

/// A finished run of one events track, opened read-only from the [cache], or from a scratch folder deleted with it.
pub struct EventsRun {
    reader: ChainReader<ProjectPieces>,
    track: TrackId,
    clock: Clock,
    items: u64,
    /// The project file holding the run
    project: std::path::PathBuf,
    run: RunId,
    _dir: Option<tempfile::TempDir>,
}

impl EventsRun {
    /// The run.
    pub fn run(&self) -> RunId {
        self.run
    }

    /// The track's reads; it has no late items.
    pub fn reads(&self) -> Result<JoinedReads<'_>, StoreError> {
        Ok(JoinedReads::new(self.run, self.reader.event_reads(self.track)?, None))
    }

    /// The run copied into a folder of the [cache] beside the run's, made once and atomically and shared by every
    /// process, and opened there. Nothing this process keeps of the cache's run, such as the verdicts its writer
    /// recorded when this process wrote it, is the copy's: it reads the same whether the cache held the run or this
    /// process wrote it. Only a run of the cache has a copy: a scratch run's is an error.
    pub fn copied(&self) -> Result<Self, SampleError> {
        if self._dir.is_some() {
            return Err(SampleError::Io(std::io::Error::other("only a run of the samples cache has a cached copy")));
        }
        let run_dir = self.project.parent().ok_or(SampleError::Empty)?;
        let path = cache::copy_folder(run_dir, |dir| {
            std::fs::copy(&self.project, dir.join(cache::PROJECT_FILE))?;
            Ok(())
        })?;
        open_events(&path, self.clock.clone(), None)
    }

    /// A new reader of the run, nothing read yet: what a frame after opening the run reads through, cold.
    /// It keeps its chunks in a cache of its own: what another reader read is not in it.
    pub fn reopen(&self) -> Result<ChainReader<ProjectPieces>, StoreError> {
        let files = OpenFiles::new(OPEN_FILES_MAX);
        let cache = ChunkCache::new(REOPEN_CACHE_BYTES, std::sync::Arc::clone(&files));
        let verdicts = VerdictTable::of_project(&self.project);
        Ok(RunReader::open_project(&self.project, self.run, ReadMode::Prefix, (&files, &cache), &verdicts, false)?.events)
    }

    /// The track's clock.
    pub fn clock(&self) -> &Clock {
        &self.clock
    }

    /// The track's id.
    pub fn track(&self) -> TrackId {
        self.track
    }

    /// How many items were written.
    pub fn len(&self) -> u64 {
        self.items
    }

    /// Whether no item was written.
    pub fn is_empty(&self) -> bool {
        self.items == 0
    }
}

/// A clock of `key` ticking `per_second` times a second from boot, one tick its resolution.
pub fn clock(key: ClockKey, per_second: Magnitude, label: &str) -> Result<Clock, SampleError> {
    Ok(Clock::with_tick_resolution(key, ClockOrigin::Boot, Rate::new(per_second), label.into())?)
}

/// The 1 GHz host clock [HOST].
pub fn ns_clock() -> Result<Clock, SampleError> {
    clock(HOST, Magnitude::pow10(9), "host")
}

/// The 1 GHz clock [FILE_CLOCK] of a file.
pub fn file_clock() -> Result<Clock, SampleError> {
    clock(FILE_CLOCK, Magnitude::pow10(9), "file")
}

/// Places [FILE_CLOCK] on [HOST] in `store` by a manual map: file tick 0 at host tick `at`, `slope` host ticks a file
/// tick.
pub(crate) fn place_file(store: &eventfull_store::Store, at: Tick, slope: exact_units::Ratio64) -> Result<(), SampleError> {
    let segment = eventfull_time::MapSegment::new(Tick(0), None, at, slope, 0).ok_or(SampleError::Empty)?;
    let put = eventfull_core::PutMapSegment {
        from: FILE_CLOCK,
        to: HOST,
        segment,
        one_way: false,
        from_run: None,
        to_run: None,
    };
    store.call(eventfull_core::CallOwned::PutMapSegment(put))?;
    Ok(())
}

/// The record of a run that says nothing but a name.
pub fn record() -> RunRecordOwned {
    RunRecordOwned {
        producer: ProducerOwned {
            id: "samples".into(),
            version: FullVersionOwned::new("eventfull_samples".into(), VersionOwned::new(0, 1, 0)),
            git_sha: "0".into(),
        },
        settings: None,
        inputs: vec![],
        covers: None,
        application: None,
        aliases: Vec::new(),
        covers_parts: Vec::new(),
    }
}

/// A run of the sample record written with `options` alone into a new deterministic project file in folder `dir`
/// ([cache::PROJECT_FILE]).
pub(crate) fn run_file(dir: &std::path::Path, options: RunOptions) -> Result<RunFile, SampleError> {
    Ok(RunFile::create(
        &dir.join(cache::PROJECT_FILE),
        ProjectOptions::deterministic(),
        &record(),
        options,
    )?)
}

/// The definition of an events track named `label` on clock number `clock`, with flags and spans.
pub(crate) fn def(label: &str, clock: u32) -> TrackDefOwned {
    TrackDefOwned {
        number: ww_tape::TrackNum::MIN,
        key: ww_tape::track_key(0x5a3e, &[ww_tape::Segment::Name(label)]),
        clock: ww_tape::ClockNum::new(clock),
        dimensions: vec![DimensionOwned { name: "input".into(), value: label.into() }],
        items: ww_tape::ItemsOwned::WireWeaver {
            api: FullVersionOwned::new("samples".into(), VersionOwned::new(1, 0, 0)),
            bundle: vec![],
            path: vec![UNib32(1)],
            keys: vec![],
            item: None,
            wire: Some(ww_tape::WireVersion::new(1, 0)),
        },
        label: label.into(),
        repeat: ww_tape::TrackRepeat::Stream,
        kind: TrackKindOwned::Events(EventsDef { ends: Ends::Spans, flags: true }),
        owner: [0; 32],
        relations: Vec::new(),
        defined_twice: false,
    }
}

/// A finished run of one events track `label` on `clock` holding `items`, in start order, cached by its content.
pub fn events_run(clock: Clock, label: &str, items: impl IntoIterator<Item = Item>) -> Result<EventsRun, SampleError> {
    let items: Vec<Item> = items.into_iter().collect();
    let mut key = cache::Key::new("events").str(&format!("{clock:?}")).str(label).u64(items.len() as u64);
    for it in &items {
        key = key
            .bytes(&it.start.0.to_le_bytes())
            .bytes(&it.end.0.to_le_bytes())
            .bytes(&it.flags.to_le_bytes())
            .str_bytes(&it.payload);
    }
    events_cached(&key, clock, label, || Ok(items))
}

/// The events run of `key` from the [cache], written from what `items` gives when it is not there yet.
pub(crate) fn events_cached<I: IntoIterator<Item = Item>>(
    key: &cache::Key,
    clock: Clock,
    label: &str,
    items: impl FnOnce() -> Result<I, SampleError>,
) -> Result<EventsRun, SampleError> {
    let dir = cache::folder(key, |dir| write_events(dir, &clock, label, items()?))?;
    open_events(&dir, clock, None)
}

/// Writes the events run of `items` into `dir`.
pub(crate) fn write_events(
    dir: &std::path::Path,
    clock: &Clock,
    label: &str,
    items: impl IntoIterator<Item = Item>,
) -> Result<(), SampleError> {
    write_events_with(dir, clock, label, RunOptions::deterministic(), items)
}

/// Writes the events run of `items` into `dir`, written as `options` say.
fn write_events_with(
    dir: &std::path::Path,
    clock: &Clock,
    label: &str,
    options: RunOptions,
    items: impl IntoIterator<Item = Item>,
) -> Result<(), SampleError> {
    let mut w = run_file(dir, options)?;
    let number = w.add_clock(clock)?;
    let mut h = w.add_events_track(&def(label, number))?;
    for it in items {
        h.push(it.start, it.end, it.flags, &it.payload)?;
    }
    drop(h);
    w.close(CloseAs::Closed)?;
    Ok(())
}

/// A finished run of one events track `label` on `clock` holding `items`, a chunk sealed after every `chunk_items`.
///
/// A track of many small chunks, as a slow track of a long recording is; the items in start order. In a scratch
/// folder deleted with the run.
///
/// # Errors
///
/// The store refused, or the scratch folder was not made.
pub fn events_run_in_chunks(
    clock: Clock,
    label: &str,
    chunk_items: u32,
    items: impl IntoIterator<Item = Item>,
) -> Result<EventsRun, SampleError> {
    let dir = tempfile::tempdir()?;
    let mut options = RunOptions::deterministic();
    options.chunk_items = chunk_items;
    options.window = 0;
    write_events_with(dir.path(), &clock, label, options, items)?;
    let path = dir.path().to_path_buf();
    open_events(&path, clock, Some(dir))
}

/// A run of one events track read while it is written: what a lane shows of a capture still going on.
///
/// Written in a scratch folder deleted with it; each [LiveEvents::reads] is a snapshot of what was pushed so far.
pub struct LiveEvents {
    events: eventfull_store::EventsWriter,
    /// The run being written, kept open while the track grows.
    run: RunFile,
    live: std::sync::Arc<eventfull_store::LiveRun>,
    cache: std::sync::Arc<eventfull_store::ChunkCache>,
    clock: Clock,
    _dir: tempfile::TempDir,
}

/// Open piece files a [LiveEvents] reads through.
const LIVE_OPEN_FILES: usize = 4;
/// Chunk bytes a [LiveEvents] keeps parsed.
const LIVE_CACHE_BYTES: usize = 1 << 24;
/// Chunk bytes a reader of [EventsRun::reopen] keeps parsed.
const REOPEN_CACHE_BYTES: usize = 1 << 24;

impl LiveEvents {
    /// A live run of one events track `label` on `clock`, nothing pushed yet.
    pub fn new(clock: Clock, label: &str) -> Result<Self, SampleError> {
        let dir = tempfile::tempdir()?;
        let mut run = run_file(dir.path(), RunOptions::deterministic())?;
        let number = run.add_clock(&clock)?;
        let events = run.add_events_track(&def(label, number))?;
        let live = run.live();
        let open = std::num::NonZeroUsize::new(LIVE_OPEN_FILES).ok_or(SampleError::Empty)?;
        let cache = eventfull_store::ChunkCache::new(LIVE_CACHE_BYTES, eventfull_store::OpenFiles::new(open));
        Ok(Self { events, run, live, cache, clock, _dir: dir })
    }

    /// Pushes `item`, after every item pushed before it.
    pub fn push(&mut self, item: &Item) -> Result<(), SampleError> {
        Ok(self.events.push(item.start, item.end, item.flags, &item.payload)?)
    }

    /// The track's reads as of now: its sealed chunks and its open items.
    pub fn reads(&self) -> Result<JoinedReads<'static>, SampleError> {
        let snap = self.live.snapshot();
        let track = snap.tracks.values().next().ok_or(SampleError::Empty)?;
        Ok(JoinedReads::new(self.run.id(), track.reads(std::sync::Arc::clone(&self.cache))?, None))
    }

    /// The track's clock.
    pub fn clock(&self) -> &Clock {
        &self.clock
    }

    /// Bytes its reads hold in memory.
    pub fn held_bytes(&self) -> HeldBytes {
        HeldBytes {
            cache: self.cache.bytes(),
            group_sums: self.live.group_sums().bytes,
        }
    }
}

/// Bytes a stream's reads hold in memory.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct HeldBytes {
    /// The chunk cache's.
    pub cache: usize,
    /// The kept group sums'.
    pub group_sums: usize,
}

/// A finished run of one events track written through a [Store](eventfull_store::Store) and read by the same store: no
/// read has checked its chunks yet, so an overview counts them unread until one does.
///
/// Written in a scratch folder deleted with it.
pub struct StoredEvents {
    run: eventfull_store::HeldRun,
    track: TrackId,
    clock: Clock,
    _store: eventfull_store::Store,
    _dir: tempfile::TempDir,
}

impl StoredEvents {
    /// The run of one events track `label` on `clock` holding `items`, in start order.
    pub fn new(clock: Clock, label: &str, items: impl IntoIterator<Item = Item>) -> Result<Self, SampleError> {
        use eventfull_store::{Store, StoreOptions};
        let dir = tempfile::tempdir()?;
        let store = Store::open(&dir.path().join(cache::PROJECT_FILE), StoreOptions::deterministic())?;
        let mut w = store.begin_run(&record(), RunOptions::deterministic())?;
        let number = w.add_clock(&clock)?;
        let mut h = w.add_events_track(&def(label, number))?;
        for it in items {
            h.push(it.start, it.end, it.flags, &it.payload)?;
        }
        drop(h);
        let id = w.close(CloseAs::Closed)?.id;
        let run = store.read_run(id)?;
        let track = run.events.tracks().map(|(t, _)| t).next().ok_or(SampleError::Empty)?;
        Ok(Self { run, track, clock, _store: store, _dir: dir })
    }

    /// The track's reads; chunks a read checks stay checked for the store's other reads.
    pub fn reads(&self) -> Result<JoinedReads<'_>, StoreError> {
        JoinedReads::alone(&self.run, self.track)
    }

    /// The track's clock.
    pub fn clock(&self) -> &Clock {
        &self.clock
    }
}

/// The events run in folder `dir`, opened read-only; `keep` is deleted with it.
fn open_events(dir: &std::path::Path, clock: Clock, keep: Option<tempfile::TempDir>) -> Result<EventsRun, SampleError> {
    let (project, run) = cache::project_run(dir)?;
    let reader = RunReader::open(&project, run, ReadMode::Prefix)?.events;
    let track = reader.tracks().map(|(t, _)| t).next().ok_or(SampleError::Empty)?;
    let items = reader.event_reads(track)?.len();
    Ok(EventsRun { reader, track, clock, items, project, run, _dir: keep })
}

/// An events run of `items` streamed into a scratch folder in the system's temporary folder, deleted with the run:
/// for runs too big to hash or cache, never one kept to a process's end.
pub(crate) fn events_scratch(clock: Clock, label: &str, items: impl IntoIterator<Item = Item>) -> Result<EventsRun, SampleError> {
    let dir = tempfile::tempdir()?;
    write_events(dir.path(), &clock, label, items)?;
    let path = dir.path().to_path_buf();
    open_events(&path, clock, Some(dir))
}
