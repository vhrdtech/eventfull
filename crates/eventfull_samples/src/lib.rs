//! Seeded sample runs written to an eventfull store in a scratch folder and read back as a finished run.
//!
//! - [events_run]: one events track of any items on a clock of choice.
//! - [can]: frame 2's CAN run of the UI design and a decoder that names its frames.
//! - [series]: frame 4's phase currents and microphone level, and a long run of the currents for the bench.
//!
//! The gallery draws them; view tests and benches read them through the real store, so what they test is what the
//! widget will read. Runs are written to [scratch] folders, named by the process that writes them.

use eventfull_core::{Ends, EventsDef, ProducerOwned, RunRecordOwned, TrackId};
use eventfull_store::{ChainReader, EventReads, PieceFiles, ReadMode, RunOptions, RunWriter, StoreError};
use eventfull_time::{Clock, ClockError, ClockKey, ClockOrigin, Rate, Tick};
use exact_units::Magnitude;
use shrink_wrap::prelude::UNib32;
use ww_tape::{DimensionOwned, TrackDefOwned, TrackKindOwned};
use ww_version::{FullVersionOwned, VersionOwned};

pub mod can;
pub mod series;

/// The start of a [scratch] folder's name, followed by the writing process's id and a dash.
pub const SCRATCH_PREFIX: &str = "eventfull-samples-";

/// A new folder for a run in the system's temporary folder, named by this process. A run kept to the end of its
/// process, as a static's is, is never dropped and its folder outlives the process; so the first call [sweep]s the
/// folders of processes that have ended.
pub fn scratch() -> std::io::Result<tempfile::TempDir> {
    static SWEPT: std::sync::Once = std::sync::Once::new();
    let tmp = std::env::temp_dir();
    SWEPT.call_once(|| sweep(&tmp));
    tempfile::Builder::new()
        .prefix(&format!("{SCRATCH_PREFIX}{}-", std::process::id()))
        .tempdir_in(&tmp)
}

/// Removes the [scratch] folders in `dir` whose process has ended, as `/proc` tells (Linux); elsewhere nothing. A
/// folder whose process id is in use, by its writer or another process, stays.
pub fn sweep(dir: &std::path::Path) {
    let proc = std::path::Path::new("/proc");
    if !proc.join("self").exists() {
        return;
    }
    let Ok(entries) = std::fs::read_dir(dir) else { return };
    for entry in entries.flatten() {
        let name = entry.file_name();
        let Some(pid) = name.to_str().and_then(|n| n.strip_prefix(SCRATCH_PREFIX)).and_then(|r| r.split('-').next()) else {
            continue;
        };
        if pid.is_empty() || !pid.bytes().all(|b| b.is_ascii_digit()) || proc.join(pid).exists() {
            continue;
        }
        // another sweeper may remove it first; what stays is swept next time
        let _ = std::fs::remove_dir_all(entry.path());
    }
}

/// The key of the clock [ns_clock] makes.
pub const HOST: ClockKey = ClockKey(0x4057);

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
    /// A long run's length outside 0 to [series::LONG_RUN_HOURS_MAX] hours.
    Hours {
        /// The hours asked for.
        hours: f64,
    },
}

impl std::fmt::Display for SampleError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            SampleError::Io(e) => write!(f, "scratch folder: {e}"),
            SampleError::Clock(e) => write!(f, "clock: {e}"),
            SampleError::Store(e) => write!(f, "store: {e}"),
            SampleError::Shape { channels } => write!(f, "{channels} channels: a series track holds at most 65 535"),
            SampleError::Hours { hours } => {
                write!(f, "{hours} hours: a long run is above 0 and at most {} hours", series::LONG_RUN_HOURS_MAX)
            }
            SampleError::Empty => write!(f, "a series run needs a stretch to start"),
        }
    }
}

impl std::error::Error for SampleError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            SampleError::Io(e) => Some(e),
            SampleError::Clock(e) => Some(e),
            SampleError::Store(e) => Some(e),
            SampleError::Shape { .. } | SampleError::Empty | SampleError::Hours { .. } => None,
        }
    }
}

impl From<StoreError> for SampleError {
    fn from(e: StoreError) -> SampleError {
        SampleError::Store(e)
    }
}

impl From<ClockError> for SampleError {
    fn from(e: ClockError) -> SampleError {
        SampleError::Clock(e)
    }
}

impl From<std::io::Error> for SampleError {
    fn from(e: std::io::Error) -> SampleError {
        SampleError::Io(e)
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

/// A finished run of one events track in a scratch folder, deleted when dropped.
pub struct EventsRun {
    reader: ChainReader<PieceFiles>,
    track: TrackId,
    clock: Clock,
    items: u64,
    _dir: tempfile::TempDir,
}

impl EventsRun {
    /// The track's reads.
    pub fn reads(&self) -> Result<EventReads<'_>, StoreError> {
        self.reader.event_reads(self.track)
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

pub(crate) fn record() -> RunRecordOwned {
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
    }
}

/// The definition of an events track named `label` on clock number `clock`, with flags and spans.
fn def(label: &str, clock: u32) -> TrackDefOwned {
    TrackDefOwned {
        number: UNib32(1),
        key: ww_tape::track_key(0x5a3e, &[ww_tape::Segment::Name(label)]),
        clock: UNib32(clock),
        dimensions: vec![DimensionOwned { name: "input".into(), value: label.into() }],
        api: FullVersionOwned::new("samples".into(), VersionOwned::new(1, 0, 0)),
        bundle: vec![],
        path: vec![UNib32(1)],
        keys: vec![],
        item: None,
        label: label.into(),
        repeat: ww_tape::TrackRepeat::Stream,
        kind: TrackKindOwned::Events(EventsDef { ends: Ends::Spans, flags: true }),
        owner: [0; 32],
        relations: Vec::new(),
    }
}

/// A finished run of one events track `label` on `clock` holding `items`, in start order.
pub fn events_run(clock: Clock, label: &str, items: impl IntoIterator<Item = Item>) -> Result<EventsRun, SampleError> {
    let dir = scratch()?;
    let mut w = RunWriter::create(dir.path(), &record(), RunOptions::deterministic())?;
    let number = w.add_clock(&clock)?;
    let def = def(label, number);
    let mut h = w.add_events_track(&def)?;
    let mut n = 0u64;
    for it in items {
        h.push(it.start, it.end, it.flags, &it.payload)?;
        n += 1;
    }
    drop(h);
    let done = w.finish()?;
    let reader = ChainReader::open_dir(&done.dir.events(), ReadMode::Prefix)?;
    Ok(EventsRun {
        reader,
        track: eventfull_store::describe::track_def_id(&def),
        clock,
        items: n,
        _dir: dir,
    })
}
