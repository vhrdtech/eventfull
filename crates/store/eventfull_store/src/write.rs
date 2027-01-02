//! [RunWriter]: one producer run written into a project file, by a write handle per track.
//!
//! The run writer adds clocks, maps and tracks and hands out a handle per track: an [EventsWriter] for an events
//! track, a [SeriesWriter] for a series. Each handle owns its track's open chunk and is used from its own thread, so
//! worker threads write their tracks at the same time. A handle dropped goes back to the run
//! ([RunWriter::events], [RunWriter::series] take it again); the run finishes once every handle is back.
//!
//! A run is an owner in its project file ([ProjectFile](crate::ProjectFile)): its clocks and tracks are defined
//! through the project's one [TapeMux](ww_tape_mux::TapeMux) with the run as owner, its describe items carried into
//! every piece that holds its tracks, its facts written as entries on its own facts track. Each track sends its sealed
//! chunks with their summary leaves through its own sender; the mux orders them, cuts the pieces and keeps the
//! summary trees. A series that asks for it ([SeriesChain::Own]), and an events track that asks for it
//! ([EventsChain::Own]), go to a stream file of their own,
//! `<name>.files/<run>-<track>.wwt`, whose chunk payloads are aligned to 4 KiB, written by the handle's thread.
//!
//! Locks. The run's describe state, inputs and lineage are behind one lock, taken to add a track or a clock and for a
//! seal of a slow track (whose live log goes first). A track's open chunk is behind its own short lock
//! ([LiveTrack](crate::LiveTrack)), the one lock a reader waits for. The live log's waiting records are behind a leaf
//! lock, taken inside a track's lock (a logged item goes in with the item) and inside the run's lock (written before
//! a chunk); nothing else is taken while it is held. The backfill run is made under its slot's lock, which takes the
//! run's lock to copy the clocks.
//!
//! An events track's items may come out of order by start: each goes into the track's open chunk where its start
//! puts it, after every item with the same start. An open item is final once the track holds W later items, its
//! reorder window ([EventsOptions::window], [RunOptions::window] by default), and at once when W is 0. The oldest
//! [RunOptions::chunk_items] final items are sealed into a chunk, or fewer once their payload reaches
//! [RunOptions::chunk_bytes] bytes (time-storage Q27). An item that starts before the newest final item is late: it
//! goes to the backfill run of this one (A9), made when the first late item comes, whose run record names this run as
//! its input. So a final item never moves, and its ordinal is final before its chunk is sealed. A run has at most one backfill run, and it takes
//! every item, however late: its tracks keep the reorder window, but their chunks may overlap in time and come in
//! any order of start, each sorted inside. Readers merge them on read; nothing is refused as too
//! late, and the run's own tracks stay strictly ordered. A backfill run's tracks write no item tree: ww_tape's
//! tree takes items in order of start only. A series track's samples are sealed at
//! [RunOptions::chunk_bytes] bytes of values, and at every new [SeriesGrid](ww_tape::SeriesGrid): a gap, a restart
//! or a change of scale. Each chunk's head carries its grid, so a chunk reads alone.
//!
//! A memory project ([ProjectFile::memory](crate::ProjectFile::memory)) keeps its pieces in memory, its oldest dropped
//! past its [MemoryBound](crate::MemoryBound). Late items go to a backfill run in the same project, as in a file; no
//! series gets a stream file.
//!
//! In deterministic mode ([RunOptions::deterministic]) the same calls in the same order give the same bytes: the
//! nonce is 0, chunks and pieces are cut by counts and bytes only, tracks are sealed in order of number at the finish.
//! The calls may come from several threads, in turns: the order of the calls fixes the bytes, not the thread making
//! them. Handles written from several threads at once interleave their chunks as the threads run, so their bytes
//! differ from run to run.

use logweaver_marks::span;
use std::collections::BTreeMap;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, MutexGuard};

use eventfull_core::{
    Actor, ActorId, CallOwned, EntryOwned, InputReadOwned, OpenId, RunId, RunOnly, RunRecordOwned, StoreNote, TrackHints, TrackId,
};
use eventfull_time::{Clock, ClockMap, Tick, TickSpan};
use shrink_wrap::prelude::*;
use ww_tape::{CloseReason, Codec, CutPolicy, IndexPolicy, SyncPolicy, TrackDefOwned, TypedItemOwned};

use crate::bank::{BankOptions, BankTrack, BankWriter};
use crate::chain::{Chain, ClosedPiece};
use crate::describe::TrackOwner;
use crate::describe::{DescribeState, Scope, Seen};
use crate::error::{FirstError, Refused, StoreError};
use crate::events::{EventTrack, EventsWriter};
use crate::grid_tiles::GridTiles;
use crate::grid_writer::{AnyGrid, GridValue, GridWriter};
use crate::input::{InputOptions, InputReader, InputRefused, InputSource, LINEAGE_CLOCK, LINEAGE_TRACK, LineageOptions};
use crate::live::{LiveRun, LogAt, PieceHome};
use crate::livelog::{LIVE_LOG_TRACK, LiveLog, LogWriter};
use crate::marks::Marks;
use crate::pieces_writer::PiecesWriter;
use crate::project::own_chains::OwnAsk;
use crate::project::own_copy::SentAs;
use crate::project::run::{Sends, TrackOut};
use crate::project::{MemoryHeld, Outlasts, ProjectInner, ProjectOptions};
use crate::series_writer::{SeriesTrack, SeriesWriter};
use crate::sources::MemoryChain;
use crate::sync::Mutex;
use crate::verdicts::VerdictTable;

/// Most items in an events chunk (time-storage Q26).
pub const CHUNK_ITEMS_MAX: u32 = 4096;
/// Default bytes of payload (events) or of sample values (series) after which a chunk is sealed.
pub const CHUNK_BYTES_DEFAULT: usize = 1 << 20;
/// Default size after which a piece is cut: 256 MiB.
pub const PIECE_BYTES_DEFAULT: u64 = 256 << 20;
/// Chain number of the shared chain in its piece ids; a series chain's is its track id.
pub(crate) const EVENTS_CHAIN: u64 = 0;
/// Default of [RunOptions::window]: an events track's reorder window W, for items that come out of order
/// (time-storage Q27).
pub const REORDER_WINDOW_DEFAULT: u32 = 64;
/// Largest reorder window W of an events track.
///
/// Its open chunk holds up to [RunOptions::chunk_items] + W items in memory, and an item that comes out of order is
/// inserted among them, so W is bounded like a chunk.
pub const REORDER_WINDOW_MAX: u32 = CHUNK_ITEMS_MAX;
/// Default of [RunOptions::own_chains_max].
pub const OWN_CHAINS_MAX_DEFAULT: u32 = 128;
/// Default of [RunOptions::replaced_maps_bytes_max]: 16 MiB.
pub const REPLACED_MAPS_BYTES_MAX_DEFAULT: u64 = 16 << 20;
/// Default of [RunOptions::summary_block_bytes]: 64 KiB.
///
/// The size of level 0 in a stream file: 1,024 nodes of one `i32` channel with every statistic, 512 of three. The levels above
/// keep ww_tape's 2 KiB, as in the project file ([PROJECT_SUMMARY_BLOCK_BYTES_MAX]). A reader folds the newest samples that no
/// block of level 0 holds yet, so larger blocks make that stretch longer.
///
/// The index of a stream file lists each block. 10 hours of one `i32` channel at 48 kHz, closed, 1,600 columns:
///
/// | A stream file                  | 64 KiB at every level | 64 KiB at level 0, 2 KiB above |
/// |--------------------------------|-----------------------|--------------------------------|
/// | summary blocks in its index    | 28 282                | 82 731                         |
/// | first look at all of it        | 4.5 MB                | 11.2 MB                        |
/// | the same, page cache dropped   | 50 ms                 | 122 ms                         |
pub const SUMMARY_BLOCK_BYTES_DEFAULT: u32 = 64 << 10;
/// Most bytes of a summary block of level 0 of a series in the project file or in memory, not of a grid, whatever
/// [RunOptions::summary_block_bytes] says: 16 KiB. The levels above keep ww_tape's 2 KiB.
///
/// A project file is one piece as a rule, and its writer holds an index entry per block until the piece ends: 2 KiB blocks
/// made 280 000 entries for 1 GiB of samples, nearly all of level 0. A level above is there for a reader only once its first
/// block is full, so large blocks there take a run being written from its coarse levels for long.
///
/// Read for the first time, a closed run of 6 000 000 samples and a run being written at ten lengths, 300 columns each:
///
/// | First read                     | 2 KiB at every level | 16 KiB at level 0  |
/// |--------------------------------|----------------------|--------------------|
/// | an eighth of it                | 32 KB, 23 blocks     | 32 KB, 23 blocks   |
/// | a 64th of it                   | 62 KB, 47 blocks     | 59 KB, 6 blocks    |
/// | all of it, while live, at most | 161 KB, 512 nodes    | 161 KB, 512 nodes  |
pub const PROJECT_SUMMARY_BLOCK_BYTES_MAX: u32 = 16 << 10;
/// Most bytes of [RunOptions::summary_block_bytes]: a summary block is decoded whole by every read of a node in it.
pub const SUMMARY_BLOCK_BYTES_MAX: u32 = 16 << 20;

/// How a [RunWriter] writes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RunOptions {
    /// The run id's nonce: 0 in deterministic mode, else unique to the writer ([RunOptions::live]).
    pub nonce: u64,
    pub sync: SyncPolicy,
    pub index: IndexPolicy,
    /// When a piece of any chain is cut, checked before each chunk. An interval makes the bytes depend on time.
    pub cut: CutPolicy,
    /// Items after which an events chunk is sealed, 1 to [CHUNK_ITEMS_MAX].
    pub chunk_items: u32,
    /// Bytes of payload (events) or of sample values as stored in memory (series) after which a chunk is sealed.
    pub chunk_bytes: usize,
    /// The reorder window W of the run's events tracks, unless a track sets its own ([EventsOptions::window]); at most
    /// [REORDER_WINDOW_MAX].
    pub window: u32,
    /// API bundles of the item types and of the run record's settings, as (hash, bytes), written with `eventfull_core`'s
    /// own. The hash is wire_weaver's ApiHash of the bytes, else [Refused::BundleHash].
    pub bundles: Vec<(Vec<u8>, Vec<u8>)>,
    /// Write the bundles into every piece's describe set; without them a reader looks the types up by hash.
    pub embed_bundles: bool,
    /// Log slow tracks' open items (time-storage Q44); None writes items only as chunks are sealed.
    pub live_log: Option<LiveLog>,
    /// Most tracks with a chain of their own: each keeps a file and its buffers open while written.
    pub own_chains_max: u32,
    /// Most encoded bytes of the maps that take the place of another between the same two clocks, over the writer's
    /// life ([RunWriter::add_map]); past it a map is refused ([Refused::MapsReplacedMax]). Memory holds one map per
    /// pair, but the files get each change.
    pub replaced_maps_bytes_max: u64,
    /// Bytes a summary block holds at most, at most [SUMMARY_BLOCK_BYTES_MAX]. Each block is an entry of its piece's
    /// index, which its writer holds and every open of the chain reads: larger blocks, fewer entries.
    ///
    /// - A series takes it at level 0. The levels above hold 2 KiB at most: a reader has a level only once its first block is
    ///   full.
    /// - In the project file or in memory level 0 holds [PROJECT_SUMMARY_BLOCK_BYTES_MAX] at most, in memory also at most a
    ///   sixteenth of a piece. A stream file has no such bound.
    /// - Grids and events tracks keep ww_tape's sizes, 2 and 4 KiB. A tree's last block is written when its piece ends.
    ///   Until then a reader folds the newest samples of a series into nodes itself, but reads the newest steps of a
    ///   grid and items of an events track whole: larger blocks make that stretch longer.
    ///
    /// A piece a crash left goes on with the sizes of the blocks it holds until its next cut.
    pub summary_block_bytes: u32,
    /// Keep the run's lineage: a checkpoint of each input in the store-owned track
    /// [LINEAGE_TRACK], see [input](crate::input). None writes no lineage track: what the
    /// run read is then not known.
    pub lineage: Option<LineageOptions>,
    /// Who writes the run's facts ([Entry](eventfull_core::Entry) records): the producer's actor and its session.
    pub actor: Actor,
    /// The open of the project the run is written in, which its facts name.
    pub open: OpenId,
    /// Where the wall time of the run's facts comes from.
    pub wall: WallClock,
    /// Show the run over these tracks from its start, over the range or whole: a put the store writes as the run
    /// begins, over the tracks' tops then ([Store::put](crate::Store::put)). What a rerun asks for.
    pub put: Option<(Vec<eventfull_core::TrackId>, Option<eventfull_core::ClockSpan>)>,
    /// Keep the run off the timeline while it is written and no put shows it: a [Catalogue](crate::Catalogue) lists
    /// none of its tracks. Otherwise a run being written shows itself. For a result made ahead of its use.
    pub kept_back: bool,
    /// What the run's stream files outlast, and the project a [RunFile](crate::RunFile) holds the run in.
    pub outlasts: Outlasts,
    /// Whether the run goes into the project file from its start, or stays in memory until saved (CORE-188).
    pub storage: Storage,
}

/// Where a run of a [Store](crate::Store) is kept while it is written (CORE-188).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Storage {
    /// In the project file from its start.
    #[default]
    Saved,
    /// In memory only, nothing of it in the project file: its pieces bounded by `bytes_max`, the oldest dropped past
    /// it and counted, until [Store::save_run](crate::Store::save_run) keeps it or
    /// [Store::discard_run](crate::Store::discard_run) drops it. A close of the store drops it too.
    Unsaved {
        /// Bytes the run's pieces may hold, at least [MEMORY_BYTES_MIN](crate::MEMORY_BYTES_MIN).
        bytes_max: u64,
    },
}

impl Storage {
    /// An unsaved run bounded by [UNSAVED_BYTES_DEFAULT].
    pub const fn unsaved() -> Self {
        Self::Unsaved { bytes_max: UNSAVED_BYTES_DEFAULT }
    }
}

/// Default bound of an unsaved run's pieces ([Storage::Unsaved]): 32 MiB.
pub const UNSAVED_BYTES_DEFAULT: u64 = 32 << 20;

/// Where a writer takes the wall time of what it records: nanoseconds since the Unix epoch.
#[derive(Debug, Clone)]
pub enum WallClock {
    /// The system clock ([system_wall](crate::store::system_wall)).
    System,
    /// Always this value: 0 in deterministic mode, so the same calls write the same bytes.
    Fixed(i64),
    /// The caller's clock, asked at each stamp: a host's own, or a test's that it moves itself.
    Source(Arc<dyn WallSource>),
}

/// A wall clock a caller gives a writer ([WallClock::Source]).
pub trait WallSource: Send + Sync + std::fmt::Debug {
    /// The wall time now: nanoseconds since the Unix epoch.
    fn now(&self) -> Tick;
}

impl PartialEq for WallClock {
    /// Clocks of the same kind and value; two sources only when they are the same one.
    fn eq(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::System, Self::System) => true,
            (Self::Fixed(a), Self::Fixed(b)) => a == b,
            (Self::Source(a), Self::Source(b)) => Arc::ptr_eq(a, b),
            _ => false,
        }
    }
}

impl Eq for WallClock {}

impl WallClock {
    /// The wall time now.
    pub fn now(&self) -> Tick {
        match self {
            Self::System => crate::store::system_wall(),
            Self::Fixed(ns) => Tick(*ns),
            Self::Source(s) => s.now(),
        }
    }
}

impl RunOptions {
    /// Same calls, same bytes: nonce 0, wall time 0, actor 0, checkpoints and cuts by bytes only.
    pub fn deterministic() -> Self {
        Self {
            nonce: 0,
            sync: SyncPolicy::default(),
            index: IndexPolicy::default(),
            cut: CutPolicy {
                bytes: exact_units::Bytes::new(PIECE_BYTES_DEFAULT),
                chunks: exact_units::Count::new(0),
                interval: None,
            },
            chunk_items: CHUNK_ITEMS_MAX,
            chunk_bytes: CHUNK_BYTES_DEFAULT,
            window: REORDER_WINDOW_DEFAULT,
            bundles: Vec::new(),
            embed_bundles: true,
            live_log: None,
            own_chains_max: OWN_CHAINS_MAX_DEFAULT,
            replaced_maps_bytes_max: REPLACED_MAPS_BYTES_MAX_DEFAULT,
            summary_block_bytes: SUMMARY_BLOCK_BYTES_DEFAULT,
            lineage: Some(LineageOptions::deterministic()),
            actor: Actor { id: ActorId(0), session: 0 },
            open: OpenId(0),
            wall: WallClock::Fixed(0),
            put: None,
            kept_back: false,
            outlasts: Outlasts::PowerFailure,
            storage: Storage::Saved,
        }
    }

    /// `project` with this run's say on how the pieces are written: [Self::cut], [Self::index] and [Self::outlasts].
    pub fn project(&self, project: ProjectOptions) -> ProjectOptions {
        ProjectOptions {
            cut: self.cut,
            index: self.index,
            outlasts: self.outlasts,
            ..project
        }
    }

    /// As [Self::deterministic] with a nonce unique to this writer, so two machines running the same record make two
    /// ids (R4), and slow tracks logged within [LIVE_LATENCY_DEFAULT](crate::livelog::LIVE_LATENCY_DEFAULT).
    pub fn live() -> Self {
        Self {
            nonce: unique_nonce(),
            live_log: Some(LiveLog::default()),
            lineage: Some(LineageOptions::live()),
            wall: WallClock::System,
            ..Self::deterministic()
        }
    }
}

/// How an events track is written ([RunWriter::add_events_track_with]).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct EventsOptions {
    /// The track's reorder window W, at most [REORDER_WINDOW_MAX]; None takes the run's ([RunOptions::window]). An open item is final once W later
    /// items exist, at once when W is 0, and an item that starts before the newest final one goes to the backfill
    /// run. 0 is a producer's promise of order, as a capture stamped by one clock in one task makes: every item is
    /// final at once, so a reader of [TrackSnapshot::stable_items](crate::TrackSnapshot::stable_items) lags it by
    /// none.
    ///
    /// An item out of order is inserted among the open items, up to chunk + W of them. At W = 4096 with items up to
    /// 2048 places out of order a push takes about 2 µs more than at W = 64 (store-live bench): a large window suits
    /// tracks below a few hundred thousand items a second.
    pub window: Option<u32>,
    /// Which chain the track's chunks go to.
    pub chain: EventsChain,
}

/// Which chain an events track's chunks go to.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum EventsChain {
    /// The shared chain, the project file, with the other events tracks and the slow series.
    #[default]
    Shared,
    /// A chain of pieces of its own, as [SeriesChain::Pieces]: what a keep rule asks for. A state track is refused it.
    Pieces,
    /// A stream file of its own, `<name>.files/<run>-<track>.wwt`: its chunk payloads aligned to 4 KiB, written by
    /// its handle's thread, read in place; one more open file while written, counted in
    /// [RunOptions::own_chains_max]. What bulk items take (a media packet track): the project file stays small, and
    /// the track's file goes alone. Its open items never go to the live log, so a crash keeps its sealed chunks only.
    /// A memory project keeps no stream file: the track goes to its pieces. A state track is refused it.
    Own,
}

/// Which chain a series track's chunks go to.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum SeriesChain {
    /// The shared chain, with the events tracks and the other slow series.
    #[default]
    Shared,
    /// A chain of its own: aligned chunks read in place, one more open file while written. A producer that needs one
    /// (SDR, video) asks for it.
    Own,
    /// A chain of its own kept in memory only, beside the project file (CORE-157): never written to the file, no
    /// entry or manifest of it naming the track. Readers in this process read it as any track of the run, while the run
    /// is written and after; the pieces of every such track are bounded together by
    /// [ProjectFile::set_memory_tracks_bound](crate::ProjectFile::set_memory_tracks_bound), the oldest dropped past it.
    /// What a run's files hold makes it again, if anything: a process that opens the file later finds no trace of it.
    /// A memory project keeps every track in memory: the track goes to its pieces.
    Memory,
    /// A chain of pieces of its own (CORE-277): one that holds nothing of another track, so a keep rule
    /// ([SetKeepRule](eventfull_core::SetKeepRule)) can let go of the track's oldest pieces and leave every other track whole.
    /// A rule is refused for a track of a memory project without one.
    ///
    /// In a project file each piece is a file in a folder of the track's own, `<name>.files/<run>-<track>/`, read and written as
    /// [Self::Own], one more open file while written. Deleting the oldest files is how the track's data goes.
    ///
    /// The project's entries, bound and readers take the track as any other. Each of its pieces carries the definitions the
    /// track needs, about 125 KB for one of a small bundle. The track costs that per piece, so ask for it only where a rule
    /// may be set. A memory project spilled or saved to a file keeps it with the others from then on: a new track goes to the
    /// shared chain there.
    Pieces,
}

/// 64 bits no other writer is likely to pick: std's per-process random hash keys over the time and process id; in a
/// browser page, which has neither, the page's random source over the time.
pub(crate) fn unique_nonce() -> u64 {
    use std::hash::{BuildHasher, Hasher};
    let mut h = std::collections::hash_map::RandomState::new().build_hasher();
    h.write_u128(web_time::SystemTime::now().duration_since(web_time::UNIX_EPOCH).map_or(0, |d| d.as_nanos()));
    #[cfg(all(target_arch = "wasm32", target_os = "unknown"))]
    h.write_u64(js_sys::Math::random().to_bits());
    #[cfg(not(all(target_arch = "wasm32", target_os = "unknown")))]
    h.write_u32(std::process::id());
    h.finish()
}

/// Refused above [REORDER_WINDOW_MAX].
fn check_window(window: u32) -> Result<(), StoreError> {
    if window > REORDER_WINDOW_MAX {
        return Err(StoreError::Refused(Refused::WindowAboveMax { window, max: REORDER_WINDOW_MAX }));
    }
    Ok(())
}

/// Remove the stream file at `path` of a track its run does not have, where one is left: see
/// [Shared::add_stream_track].
fn remove_unread(path: &std::path::Path) -> Result<(), StoreError> {
    match std::fs::remove_file(path) {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(crate::error::io("removing a stream file holding no track", path)(e)),
        _ => Ok(()),
    }
}

/// [remove_unread] for the folder of piece files at `path`. A file in it that is no piece of the track keeps the folder.
fn remove_unread_folder(path: &std::path::Path) -> Result<(), StoreError> {
    let failed = "removing a folder holding no track";
    let absent = |e: &std::io::Error| e.kind() == std::io::ErrorKind::NotFound;
    let pieces = match ww_tape_fs::chain::piece_files(path) {
        Ok(pieces) => pieces,
        Err(e) if crate::layout::Missing::missing(&e) => return Ok(()),
        Err(e) => return Err(crate::error::fs_err(e)),
    };
    crate::held_pieces::remove_parts(path)?;
    for piece in pieces {
        std::fs::remove_file(&piece.path).map_err(crate::error::io(failed, &piece.path))?;
    }
    match std::fs::remove_dir(path) {
        Err(e) if !absent(&e) => Err(crate::error::io(failed, path)(e)),
        _ => Ok(()),
    }
}

/// Refused when `hash` is not the ApiHash of `bytes`.
///
/// One mux holds the bundles of all runs of a project by their hash: another run's types would be read by these bytes.
pub(crate) fn check_bundle(hash: &[u8], bytes: &[u8]) -> Result<(), StoreError> {
    if ww_self::signature::api_hash(bytes) == hash {
        Ok(())
    } else {
        Err(StoreError::Refused(Refused::BundleHash))
    }
}

/// The most bytes of a summary block of level 0 of a series in a project file, or in memory under `bound`, of a run that asks for `asked`.
pub(crate) fn summary_blocks(asked: u32, bound: Option<crate::project::MemoryBound>) -> exact_units::Bytes<u32> {
    let most = bound.map_or(PROJECT_SUMMARY_BLOCK_BYTES_MAX, |b| {
        b.summary_block_bytes_max().min(PROJECT_SUMMARY_BLOCK_BYTES_MAX)
    });
    exact_units::Bytes::new(asked.min(most))
}

/// The sizes of a series' summary blocks whose lowest level's are within `lowest`: the levels above keep ww_tape's own.
pub(crate) fn by_level(lowest: exact_units::Bytes<u32>) -> ww_tape_mux::SummaryBlockBytes {
    let above = lowest.min(ww_tape_summary::SERIES_BLOCK_BYTES);
    ww_tape_mux::SummaryBlockBytes { lowest, above }
}

/// Refused for a reorder window above [REORDER_WINDOW_MAX], summary blocks above [SUMMARY_BLOCK_BYTES_MAX] or a bundle
/// to write that is not of its hash.
fn check_options(options: &RunOptions) -> Result<(), StoreError> {
    check_window(options.window)?;
    let bytes = options.summary_block_bytes;
    if bytes > SUMMARY_BLOCK_BYTES_MAX {
        return Err(StoreError::Refused(Refused::SummaryBlockAboveMax { bytes, max: SUMMARY_BLOCK_BYTES_MAX }));
    }
    if let Some(l) = options.lineage.as_ref() {
        l.check()?;
    }
    if options.embed_bundles {
        for (hash, bytes) in &options.bundles {
            check_bundle(hash, bytes)?;
        }
    }
    Ok(())
}

/// The run record of the backfill run of run `parent`, whose run record is `run`.
pub(crate) fn backfill_run(run: &RunRecordOwned, parent: RunId) -> RunRecordOwned {
    let mut run = run.clone();
    run.inputs.push(InputReadOwned { run: parent, tracks: Vec::new(), last_close: None });
    run
}

/// The id of a run of `record` with `nonce` (0 in deterministic mode).
///
/// It is the first 16 bytes of SHA-256 over the record's [id bytes](RunRecordOwned::id_bytes). `None` when the
/// record doesn't encode.
pub fn run_id(record: &RunRecordOwned, nonce: u64) -> Option<RunId> {
    use sha2::Digest;
    let bytes = record.id_bytes().ok()?;
    let digest = sha2::Sha256::digest(&bytes);
    let record = digest.get(..16)?.try_into().ok()?;
    Some(RunId { record, nonce })
}

/// The id of a run the store writes from `record` with its `note` and `nonce`.
///
/// It is the first 16 bytes of SHA-256 over the record's [id bytes](RunRecordOwned::id_bytes), then the note's
/// shrink_wrap bytes. A producer's run of any
/// record hashes the record alone, so the two never meet. `None` when the record or the note doesn't encode.
pub fn run_id_noted(record: &RunRecordOwned, nonce: u64, note: &StoreNote) -> Option<RunId> {
    use sha2::Digest;
    let mut h = sha2::Sha256::new();
    h.update(record.id_bytes().ok()?);
    h.update(note.to_ww_bytes_owned().ok()?);
    let record = h.finalize().get(..16)?.try_into().ok()?;
    Some(RunId { record, nonce })
}

/// The id of the run of `run` with `nonce` and the store's `note` about it: a straightened run's id hashes its note
/// too, so it never meets a producer's run; a backfill run's record already names its run.
pub(crate) fn run_id_of(run: &RunRecordOwned, nonce: u64, note: Option<&StoreNote>) -> Result<RunId, StoreError> {
    if run.aliases.len() > crate::claims::ALIASES_MAX {
        let refused = crate::RunRefused::AliasesAboveMax { aliases: run.aliases.len(), max: crate::claims::ALIASES_MAX };
        return Err(StoreError::Runs(refused));
    }
    run.covers_gaps().map_err(|why| StoreError::Runs(crate::RunRefused::CoversParts(why)))?;
    run.to_ww_bytes_owned().map_err(StoreError::Encode)?;
    let id = match note {
        Some(n @ StoreNote::Straightened { .. }) => {
            n.to_ww_bytes_owned().map_err(StoreError::Encode)?;
            run_id_noted(run, nonce, n)
        }
        _ => run_id(run, nonce),
    };
    Ok(id.expect("the record and the note encode, checked above"))
}

/// How a writer closes its run ([RunWriter::close]); a close is no seal: the run may be reopened and written on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CloseAs<'a> {
    /// The writer is done; a later writer may reopen the run.
    Closed,
    /// The writer stopped on purpose without completing what it wrote, for `why`; everything written is good.
    Aborted { why: &'a str },
}

/// How [Shared::end] ends a session: the facts written before the close records, and the close reason.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Ending<'a> {
    /// The writer closed it.
    Closed,
    /// The writer aborted it, for the reason given.
    Aborted(&'a str),
    /// A recovery closed it: its writer had stopped without closing.
    Recovered,
}

impl Ending<'_> {
    /// The close reason ww_tape writes.
    pub(crate) fn close(self) -> CloseReason {
        match self {
            Self::Aborted(_) => CloseReason::Aborted,
            Self::Closed | Self::Recovered => CloseReason::Closed,
        }
    }

    /// The facts of run `run` written before the close records, in order, by the writer `options` name, at its wall
    /// time now: the last is always [CallOwned::Closed]. Nothing undoes them.
    pub(crate) fn facts_of(self, run: RunId, options: &RunOptions) -> Vec<EntryOwned> {
        let closed = CallOwned::Closed(RunOnly { run });
        let calls = match self {
            Self::Closed => vec![closed],
            Self::Aborted(reason) => vec![
                CallOwned::Abort(eventfull_core::AbortOwned { run, reason: reason.to_owned() }),
                closed,
            ],
            Self::Recovered => vec![CallOwned::Recovered(RunOnly { run }), closed],
        };
        let wall = options.wall.now();
        calls
            .into_iter()
            .map(|call| EntryOwned {
                wall,
                actor: options.actor,
                open: options.open,
                call,
                inverse: Vec::new(),
                place: None,
                clocks: Vec::new(),
            })
            .collect()
    }
}

impl<'a> From<CloseAs<'a>> for Ending<'a> {
    fn from(how: CloseAs<'a>) -> Self {
        match how {
            CloseAs::Closed => Self::Closed,
            CloseAs::Aborted { why } => Self::Aborted(why),
        }
    }
}

/// What a closed run is.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RunClosed {
    pub id: RunId,
    /// Why its stream files closed, as [CloseAs] said.
    pub close: CloseReason,
    /// The pieces of each stream file, in order, by the id of its track: a series' or an events track's.
    pub streams: BTreeMap<TrackId, Vec<ClosedPiece>>,
    /// The run late items went to, when there were any.
    pub backfill: Option<Box<Self>>,
    /// Items that came late, by track id: tracks with any, over the writer's life (kept in memory only, so a recovered
    /// run has none).
    pub late_items: BTreeMap<TrackId, u64>,
}

/// The shared lock held. Let go, it wakes the item waits a write of the live log under it reached: no task is woken
/// while the lock is held.
pub(crate) struct CoreGuard<'a> {
    guard: Option<MutexGuard<'a, Core>>,
    live: &'a LiveRun,
}

impl core::ops::Deref for CoreGuard<'_> {
    type Target = Core;

    fn deref(&self) -> &Core {
        self.guard.as_ref().expect("held until the guard is dropped")
    }
}

impl core::ops::DerefMut for CoreGuard<'_> {
    fn deref_mut(&mut self) -> &mut Core {
        self.guard.as_mut().expect("held until the guard is dropped")
    }
}

impl Drop for CoreGuard<'_> {
    fn drop(&mut self) {
        drop(self.guard.take());
        self.live.wake_durable_if_due();
    }
}

/// What the run's lock guards: its describe state and what a seal of a slow track, a track's add or a checkpoint
/// touches.
pub(crate) struct Core {
    pub describe: DescribeState,
    /// Clocks and maps in the order added, for a backfill run
    pub clocks: Vec<Clock>,
    pub maps: Vec<ClockMap>,
    /// The number of every track, by identity id
    pub ids: BTreeMap<u64, u32>,
    /// Tracks with a stream file of their own
    pub own_chains: u32,
    /// The inputs opened, in order
    pub inputs: Vec<Arc<Mutex<crate::input::InputState>>>,
    /// The lineage track, from the first input opened with the lineage kept
    pub lineage: Option<crate::input::LineageCore>,
    /// The run's own lineage track is being added: its number and its clock's key are the store's
    pub adding_lineage: bool,
    /// The run record each track's relation values point into, by track number
    pub targets: Vec<(u32, [u8; crate::read::TARGET_RUN_LEN])>,
    /// The run's place in its project file: its definitions, items, live log and facts go there
    pub project: crate::project::run::ProjectRun,
}

impl Core {
    /// Put the run's describe items again whole: its definitions went to the mux as they were added.
    pub fn flush_describe(&mut self) -> Result<(), StoreError> {
        self.project.put_items(&self.describe.whole_items(Scope::Shared)?)
    }

    /// Track `def` with the key of its clock, unless the store wrote it about others: those have no live edge.
    fn covered_on(&self, def: &TrackDefOwned) -> Option<(TrackId, eventfull_core::ClockKey)> {
        let id = crate::describe::track_def_id(def);
        let clock = (def.clock.get() as usize).checked_sub(1).and_then(|i| self.clocks.get(i))?;
        (def.number.get() != LINEAGE_TRACK && !self.describe.is_own(id)).then(|| (id, clock.key()))
    }

    /// Write the live log's waiting records.
    pub fn write_log(&mut self, log: &LogAt<'_>) -> Result<(), StoreError> {
        let mut taken = log.lock().take(log.now);
        let (records, bytes) = taken.waiting();
        let marks = if records == 0 { Marks::Off } else { self.project.project().marks() };
        let _marked = marks.span(|| span!(Level::Debug, "store.log.write", records: u64, bytes: u64));
        self.project.write_log(&mut taken, log.now)?;
        // under the run's lock: logs are written in the order taken
        log.live.log_written_to(taken.pushed());
        Ok(())
    }

    /// Write a checkpoint of every input with something new, into the lineage track.
    pub(crate) fn write_checkpoints(&mut self, at_finish: bool) -> Result<(), StoreError> {
        let Some(mut lineage) = self.lineage.take() else { return Ok(()) };
        let inputs = std::mem::take(&mut self.inputs);
        let written = lineage.write(self, &inputs, at_finish);
        self.inputs = inputs;
        self.lineage = Some(lineage);
        written
    }

    /// Define tracks `defs`, each with its identity id, just added to the describe state, in the project file, put the
    /// run's describe items again once, and give where the items of each go as its [Sends] says.
    pub(crate) fn add_all_to_project(&mut self, defs: &[(&TrackDefOwned, u64, Sends)]) -> Result<Vec<TrackOut>, StoreError> {
        let items = self.describe.whole_items(Scope::Shared)?;
        let outs = self.project.add_tracks(defs)?;
        self.project.put_items(&items)?;
        Ok(outs)
    }

    /// [Self::add_all_to_project] of track `def`, identity `id`, alone.
    pub(crate) fn add_to_project(&mut self, def: &TrackDefOwned, id: u64, sends: Sends) -> Result<TrackOut, StoreError> {
        let mut outs = self.add_all_to_project(&[(def, id, sends)])?;
        Ok(outs.pop().expect("one track defined has one place its items go"))
    }

    /// Define grid track `def`, identity `id`, as [Self::add_to_project] does, and give the mux's handle of its whole
    /// grid.
    pub(crate) fn add_grid_to_project<S: ww_tape_summary::Scalar + ww_tape::Sample + Send + 'static>(
        &mut self,
        def: &TrackDefOwned,
        id: u64,
        options: ww_tape_mux::GridOptions,
    ) -> Result<ww_tape_mux::GridHandle<crate::sink::RunTapes, S>, StoreError> {
        let items = self.describe.whole_items(Scope::Shared)?;
        let handle = self.project.add_grid(def, id, options)?;
        self.project.put_items(&items)?;
        Ok(handle)
    }
}

/// A track's writer while no handle holds it.
pub(crate) enum Parked {
    Events(Box<EventTrack>),
    Series(Box<SeriesTrack>),
    Grid(Box<dyn AnyGrid>),
    Bank(Box<BankTrack>),
    /// A track whose start failed after it was added: it has no data and nothing to seal, and is not held
    Dead,
}

/// Where a track's writer is kept while no handle holds it: taken out by a handle, locked while the run seals it.
type Slot = Arc<Mutex<Option<Parked>>>;

fn lock_slot(slot: &Slot) -> MutexGuard<'_, Option<Parked>> {
    slot.held("a writer that panicked sealing a parked track leaves it in no state to trust")
}

/// What a run's handles share, see the [module docs](self).
pub(crate) struct Shared {
    pub id: RunId,
    pub options: RunOptions,
    run: RunRecordOwned,
    /// A backfill run: its tracks take items in any order, their chunks may overlap
    pub unordered: bool,
    /// What readers in this process see
    pub live: Arc<LiveRun>,
    core: Mutex<Core>,
    /// Live log records not written yet: a leaf lock
    log: Mutex<LogWriter>,
    /// [DescribeState::len], read by stream files without the run's lock
    pub describe_len: AtomicUsize,
    /// A test said where the run's tracks end ([RunWriter::state_ends]): its close says nothing of its own
    ends_said: AtomicBool,
    /// Changes of its maps ([Seen::replaced]), read as [Self::describe_len] is
    maps_replaced: AtomicU64,
    /// Where late items go, made with the first one
    backfill: Mutex<Option<Arc<Self>>>,
    /// Each track's slot, by number: its writer while no handle holds it
    parked: Mutex<BTreeMap<u32, Slot>>,
    /// The run's writer closed it: a handle still out refuses every call
    pub closed: AtomicBool,
    /// Held by an end from its check to its last entry: the writer's own and the project's close end it once
    ending: Mutex<()>,
    /// The project the run is in, asked for room by each call that takes data
    project: Arc<crate::project::ProjectInner>,
}

impl Shared {
    /// Run `id` written with `core` from here on, seen by readers in this process through `live`.
    pub(crate) fn new(id: RunId, options: RunOptions, run: RunRecordOwned, unordered: bool, core: Core, live: Arc<LiveRun>) -> Self {
        let project = Arc::clone(core.project.project());
        let marks = project.marks();
        // a run taken again has tracks already
        for (track, clock) in core.describe.track_defs().iter().filter_map(|def| core.covered_on(def)) {
            live.writes_track(track, clock);
        }
        Self {
            live,
            id,
            options,
            run,
            unordered,
            describe_len: AtomicUsize::new(core.describe.len()),
            ends_said: AtomicBool::new(false),
            maps_replaced: AtomicU64::new(core.describe.seen().replaced),
            core: Mutex::new(marks.lock("writer.track"), core),
            log: Mutex::new(marks.lock("writer.log"), Default::default()),
            backfill: Mutex::new(marks.lock("writer.backfill"), Default::default()),
            parked: Mutex::new(marks.lock("writer.parked"), Default::default()),
            closed: AtomicBool::new(false),
            ending: Mutex::new(marks.lock("writer.ending"), ()),
            project,
        }
    }

    /// Whether the store marks its operations.
    pub(crate) fn marks(&self) -> Marks {
        self.project.marks()
    }

    /// The producer the run's pieces name.
    pub fn producer(&self) -> &str {
        &self.run.producer.id
    }

    pub fn core(&self) -> CoreGuard<'_> {
        let guard = self.core.held("a writer that panicked holding the shared chain leaves it in no state to trust");
        CoreGuard { guard: Some(guard), live: &self.live }
    }

    /// The describe records added or changed from `from` on, into `out`, and how much there is now.
    pub(crate) fn describe_since(&self, from: Seen, out: &mut Vec<Vec<u8>>) -> Result<Seen, StoreError> {
        let core = self.core();
        core.describe.records_since(from, out)?;
        Ok(core.describe.seen())
    }

    /// [Self::describe_since] for a drop, which must not panic: None where a panic left the shared chain in no state to trust.
    pub(crate) fn describe_since_at_drop(&self, from: Seen, out: &mut Vec<Vec<u8>>) -> Option<Result<Seen, StoreError>> {
        let core = self.core.held_unless_poisoned()?;
        Some(core.describe.records_since(from, out).map(|()| core.describe.seen()))
    }

    /// The tracks that the project file defines, not a stream file of their own.
    pub(crate) fn shared_tracks(&self) -> Vec<TrackId> {
        self.core().describe.shared_tracks().to_vec()
    }

    /// The clocks that the project file gives the run, once it is closed.
    pub(crate) fn clocks_in_file(&self) -> Vec<Clock> {
        self.core().project.clocks_in_file().to_vec()
    }

    /// `shared` behind its [Arc], its live run reading the definitions from it.
    pub(crate) fn into_arc(shared: Self) -> Arc<Self> {
        let shared = Arc::new(shared);
        shared.live.describe_from(Arc::downgrade(&shared));
        let project = Arc::clone(shared.core().project.project());
        project.register(Arc::downgrade(&shared));
        shared
    }

    /// Track `number`'s slot; the map's lock is released before the slot is locked.
    fn slot(&self, number: u32) -> Slot {
        let mut map = self.parked.held("no panic holds the slot map");
        Arc::clone(
            map.entry(number)
                .or_insert_with(|| Arc::new(Mutex::new(self.marks().lock("writer.parked_track"), None))),
        )
    }

    fn slots(&self) -> Vec<(u32, Slot)> {
        let map = self.parked.held("no panic holds the slot map");
        map.iter().map(|(n, s)| (*n, Arc::clone(s))).collect()
    }

    /// Refused once the writer closed the run.
    pub fn check_open(&self) -> Result<(), StoreError> {
        if self.closed.load(Ordering::Acquire) {
            return Err(StoreError::Refused(Refused::Closed));
        }
        Ok(())
    }

    /// [Self::check_open] for a call that takes data, refused too once the run's writer went ([Self::check_left]) and
    /// while a memory project kept whole is full ([Refused::MemoryFull]): the refused data is in no open chunk.
    pub fn check_data(&self) -> Result<(), StoreError> {
        self.check_open()?;
        self.check_left()?;
        if let Some(s) = self.live.stopped() {
            return Err(StoreError::Refused(Refused::StoppedForJudge {
                track: s.track,
                wait_max: exact_units::Bytes::new(s.wait_max),
            }));
        }
        self.project.check_room()
    }

    /// Refused once the run's writer went without closing it: what readers were told is its end. A call that takes
    /// data asks again after it put it in ([LiveRun::is_left] says why).
    pub fn check_left(&self) -> Result<(), StoreError> {
        if self.live.is_left() {
            return Err(StoreError::Refused(Refused::Closed));
        }
        Ok(())
    }

    /// The live log as a writer reaches it now; None without one.
    pub fn log_at(&self) -> Option<LogAt<'_>> {
        self.options.live_log.as_ref().map(|l| LogAt {
            log: &self.log,
            now: l.clock.now(),
            latency: l.latency,
            live: &self.live,
        })
    }

    /// Write the live log when the latency allows no more waiting or a block's worth waits: under the shared lock,
    /// so a push that finds it due may wait behind another track's seal.
    pub fn flush_log_if_due(&self) -> Result<(), StoreError> {
        let Some(log) = self.log_at() else {
            return Ok(());
        };
        if log.lock().due(log.now, log.latency) {
            self.core().write_log(&log)?;
        }
        Ok(())
    }

    /// Write a checkpoint of every input with something new, the live log first.
    pub fn checkpoint(&self) -> Result<(), StoreError> {
        let mut core = self.core();
        if core.lineage.is_none() {
            return Ok(());
        }
        if let Some(log) = self.log_at() {
            core.write_log(&log)?;
        }
        core.write_checkpoints(false)
    }

    /// Track `number`'s writer goes back to the run.
    pub fn park(&self, number: u32, t: Parked) {
        *lock_slot(&self.slot(number)) = Some(t);
    }

    /// The number of track `id` in the run; None for no such track.
    pub(crate) fn track_number(&self, id: TrackId) -> Option<u32> {
        self.core().ids.get(&id.0).copied()
    }

    /// Track `def` of this run as its backfill run `b` adds it: under `b`'s next free number and `b`'s number of
    /// the track's clock. A reopened backfill run numbers its tracks and clocks its own way; relations name their
    /// targets by run and identity, never by number.
    pub(crate) fn backfill_track(&self, b: &Self, def: &TrackDefOwned) -> Result<TrackDefOwned, StoreError> {
        let clock = def.clock.get();
        let key = (clock as usize).checked_sub(1).and_then(|i| self.core().clocks.get(i).cloned());
        let key = key.ok_or(StoreError::Refused(Refused::UnknownClockNumber { number: clock }))?;
        let core = b.core();
        // take_backfill gave the backfill run every clock of this run
        let at = core
            .clocks
            .iter()
            .position(|c| *c == key)
            .ok_or(StoreError::Refused(Refused::UnknownClockNumber { number: clock }))?;
        let highest = core.describe.track_numbers().filter(|n| *n < LINEAGE_TRACK).max().unwrap_or(0);
        let number = highest.checked_add(1).filter(|n| *n < LINEAGE_TRACK).ok_or(StoreError::Refused(Refused::TooMany))?;
        let mut def = crate::relations::backfill_def(def);
        def.number = ww_tape::TrackNum::new(number);
        def.clock = ww_tape::ClockNum::new(u32::try_from(at + 1).expect("clock numbers fit u32"));
        Ok(def)
    }

    /// The backfill run, made now when there is none. A backfill run has none: its tracks take every item.
    pub fn backfill(&self) -> Result<Arc<Self>, StoreError> {
        assert!(!self.unordered, "a backfill run takes late items itself, it gets no backfill run");
        let mut slot = self.backfill.held("no panic holds the backfill slot");
        if let Some(b) = slot.as_ref() {
            return Ok(Arc::clone(b));
        }
        let project = Arc::clone(self.core().project.project());
        let run = backfill_run(&self.run, self.id);
        let note = Some(StoreNote::Backfill { of: self.id });
        // the nonce of the run, also when reopened by a session with options of its own
        let options = RunOptions { nonce: self.id.nonce, ..self.options.clone() };
        let verdicts = Arc::clone(self.live.verdicts());
        let b_id = run_id_of(&run, options.nonce, note.as_ref())?;
        // a reopened run takes the backfill run it had again
        let b = if project.run(b_id).is_some() {
            RunWriter {
                shared: crate::project::resume::reopen(&project, b_id, options, verdicts)?,
            }
        } else {
            RunWriter::begin_project(&project, &run, options, note, verdicts)?
        };
        self.take_backfill(&mut slot, b)
    }

    /// Give backfill run `b` this run's clocks, maps and later bundles it lacks, and keep it in `slot`.
    fn take_backfill(&self, slot: &mut Option<Arc<Self>>, b: RunWriter) -> Result<Arc<Self>, StoreError> {
        let (clocks, maps, bundles, by_module, looks) = {
            let core = self.core();
            let bundles: Vec<Vec<u8>> = core.describe.bundle_defs().map(<[u8]>::to_vec).collect();
            (core.clocks.clone(), core.maps.clone(), bundles, core.describe.by_module(), core.describe.looks())
        };
        let ready = (|| {
            // before its maps, so no reader takes one for a recording's
            if by_module {
                b.shared.store_notes(&[StoreNote::ByModule])?;
            }
            let (held_clocks, held_maps) = {
                let core = b.shared.core();
                (core.clocks.clone(), core.maps.clone())
            };
            for c in clocks.iter().filter(|c| !held_clocks.contains(c)) {
                b.shared.define_clock(c)?;
            }
            for m in maps.iter().filter(|m| !held_maps.contains(m)) {
                b.shared.define_map(m)?;
            }
            for def in &bundles {
                if let ww_tape::Describe::Bundle { hash, bytes } = ww_tape::Describe::from_ww_bytes(def).map_err(StoreError::Encode)? {
                    b.shared.define_bundle(&hash, &bytes)?;
                }
            }
            for look in &looks {
                b.shared.store_look(look)?;
            }
            self.live.set_backfill(b.live())
        })();
        if let Err(e) = ready {
            b.discard();
            return Err(e);
        }
        *slot = Some(Arc::clone(&b.shared));
        Ok(Arc::clone(&b.shared))
    }

    /// Add a clock to this run and to its backfill runs; returns its number.
    pub(crate) fn add_clock(&self, clock: &Clock) -> Result<u32, StoreError> {
        let n = self.define_clock(clock)?;
        self.defined();
        Ok(n)
    }

    /// Tell the readers of this run and of its backfill runs that it has another definition; called with no lock of
    /// the run held.
    fn defined(&self) {
        self.live.defined();
        if let Some(b) = self.backfill_now() {
            b.defined();
        }
    }

    /// [Self::add_clock] without telling the readers. The backfill slot is held throughout, so a backfill run made
    /// meanwhile gets the clock once.
    fn define_clock(&self, clock: &Clock) -> Result<u32, StoreError> {
        let slot = self.backfill.held("no panic holds the backfill slot");
        let n = {
            let mut core = self.core();
            let n = core.describe.add_clock(clock)?;
            core.project.add_clock(&crate::describe::clock_to_tape(n, clock))?;
            core.clocks.push(clock.clone());
            self.describe_len.store(core.describe.len(), Ordering::Release);
            n
        };
        if let Some(b) = slot.as_ref() {
            b.define_clock(clock)?;
        }
        Ok(n)
    }

    /// Add an API bundle to this run and to its backfill runs, as [Self::add_clock]; one of a hash held changes nothing.
    fn add_bundle(&self, hash: &[u8], bytes: &[u8]) -> Result<(), StoreError> {
        if self.define_bundle(hash, bytes)? {
            self.defined();
        }
        Ok(())
    }

    /// [Self::add_bundle] without telling the readers, as [Self::define_clock]; whether the run had none of that hash.
    fn define_bundle(&self, hash: &[u8], bytes: &[u8]) -> Result<bool, StoreError> {
        let slot = self.backfill.held("no panic holds the backfill slot");
        let added = {
            let mut core = self.core();
            let core = &mut *core;
            let def = core.describe.add_bundle(hash, bytes)?;
            let added = def.is_some();
            if let Some(def) = def {
                core.project.add_bundle(def)?;
                self.describe_len.store(core.describe.len(), Ordering::Release);
            }
            added
        };
        if let Some(b) = slot.as_ref() {
            b.define_bundle(hash, bytes)?;
        }
        Ok(added)
    }

    /// Add a map to this run and to its backfill runs, as [Self::add_clock].
    fn add_map(&self, map: &ClockMap) -> Result<(), StoreError> {
        if self.define_map(map)? {
            self.defined();
        }
        Ok(())
    }

    /// [Self::add_map] without telling the readers, as [Self::define_clock]; whether the run did not hold the same map,
    /// which costs nothing.
    fn define_map(&self, map: &ClockMap) -> Result<bool, StoreError> {
        let slot = self.backfill.held("no panic holds the backfill slot");
        let changed = {
            let mut core = self.core();
            let held = core.describe.add_map(map, self.options.replaced_maps_bytes_max)?;
            if let Some(held) = &held {
                core.project.add_map(held)?;
                // another map between two clocks replaces the one before
                let same_clocks = core.maps.iter_mut().find(|m| (m.from(), m.to()) == (map.from(), map.to()));
                if let Some(before) = same_clocks {
                    *before = map.clone();
                } else {
                    core.maps.push(map.clone());
                }
                self.maps_replaced.store(core.describe.seen().replaced, Ordering::Release);
                self.describe_len.store(core.describe.len(), Ordering::Release);
            }
            held.is_some()
        };
        if let Some(b) = slot.as_ref() {
            b.define_map(map)?;
        }
        Ok(changed)
    }

    /// Note this run and its backfill runs as a module's ([StoreNote::ByModule]).
    fn mark_by_module(&self) -> Result<(), StoreError> {
        let slot = self.backfill.held("no panic holds the backfill slot");
        self.store_notes(&[StoreNote::ByModule])?;
        match slot.as_ref() {
            Some(b) => b.store_notes(&[StoreNote::ByModule]),
            None => Ok(()),
        }
    }

    /// Keep typed item `item` with this run and its backfill runs, as [RunWriter::typed_item].
    fn typed_item(&self, item: &TypedItemOwned) -> Result<(), StoreError> {
        let slot = self.backfill.held("no panic holds the backfill slot");
        self.store_look(item)?;
        match slot.as_ref() {
            Some(b) => b.store_look(item),
            None => Ok(()),
        }
    }

    /// Keep the look `item` with this run alone, unless it has it.
    fn store_look(&self, item: &TypedItemOwned) -> Result<(), StoreError> {
        self.check_open()?;
        let mut core = self.core();
        if core.describe.add_look(item)? {
            core.flush_describe()?;
            self.describe_len.store(core.describe.len(), Ordering::Release);
        }
        Ok(())
    }

    /// The backfill run, when there is one.
    pub(crate) fn backfill_now(&self) -> Option<Arc<Self>> {
        self.backfill.held("no panic holds the backfill slot").clone()
    }

    /// The key of the clock numbered `number` in the run.
    pub(crate) fn clock_key(&self, number: u32) -> Option<eventfull_core::ClockKey> {
        // clock numbers count the clocks in the order added, from 1
        let core = self.core();
        (number as usize).checked_sub(1).and_then(|i| core.clocks.get(i)).map(Clock::key)
    }

    /// Count one more track with a stream file of its own: false in a memory project, which keeps none; refused
    /// past [RunOptions::own_chains_max].
    pub(crate) fn reserve_stream(&self) -> Result<bool, StoreError> {
        let mut core = self.core();
        if core.project.project().memory_bound().is_some() {
            return Ok(false);
        }
        if core.own_chains >= self.options.own_chains_max {
            return Err(StoreError::Refused(Refused::OwnChainsMax { max: self.options.own_chains_max }));
        }
        core.own_chains += 1;
        Ok(true)
    }

    /// Take what the run added to its describe state into stream file `chain`, under the run's lock when there is
    /// anything to take.
    pub(crate) fn sync_stream(&self, chain: &mut Chain) -> Result<(), StoreError> {
        let now = Seen {
            added: self.describe_len.load(Ordering::Acquire),
            replaced: self.maps_replaced.load(Ordering::Acquire),
        };
        if chain.describe_due(now) {
            let core = self.core();
            chain.sync(&core.describe)?;
        }
        Ok(())
    }

    /// Add track `def`, with the store's `note`, to the run in a stream file of its own, counted by
    /// [Self::reserve_stream] before: the file made, the track added, its definition put in the file at once (a
    /// reader knows the track before its first chunk), the run's manifest naming the file put in the project file, a
    /// [TracksAdded](eventfull_core::Call::TracksAdded) entry. The chain and its file. Refused before the track is
    /// added, the count goes back and the file made is removed; refused after, the run keeps the track as dead, the
    /// file as written so far. A track the run has is refused before its file is touched.
    ///
    /// A file already at the track's path, in a run taken again without the track, is one its recovery found cut
    /// before the track's definition: no item of it reads, and it is made anew.
    pub(crate) fn add_stream_track(&self, def: &TrackDefOwned, note: Option<StoreNote>) -> Result<(Chain, std::path::PathBuf), StoreError> {
        self.add_beside(def, note, None)
    }

    /// [Self::add_stream_track], in a folder of piece files cut at `piece_bytes` when given, else in a stream file. What an
    /// earlier try left at either place goes.
    fn add_beside(
        &self,
        def: &TrackDefOwned,
        note: Option<StoreNote>,
        piece_bytes: Option<u64>,
    ) -> Result<(Chain, std::path::PathBuf), StoreError> {
        let number = def.number.get();
        let id = crate::describe::track_def_id(def);
        if let Err(e) = self.check_track(def) {
            self.core().own_chains -= 1;
            return Err(e);
        }
        // a memory project reserves no stream file
        let project = Arc::clone(self.core().project.project());
        let files = project.files_dir().expect("a stream file is reserved in a project file only");
        let (file, folder) = (crate::layout::stream_file(&files, self.id, id), crate::layout::stream_folder(&files, self.id, id));
        let cleared = remove_unread(&file).and_then(|()| remove_unread_folder(&folder));
        // an older build would look for a stream file: it refuses the project before the folder is there
        if let Err(e) = cleared.and_then(|()| piece_bytes.map_or(Ok(()), |_| project.state_folders())) {
            self.core().own_chains -= 1;
            return Err(e);
        }
        let of = (Scope::Stream(number), def.number, self.producer());
        let (path, made) = match piece_bytes {
            None => {
                let made = Chain::create_stream((&file, self.marks()), of, self.id, id.0, &self.options);
                (file, made)
            }
            Some(bytes) => {
                let made = Chain::create_folder((&folder, self.marks()), of, (self.id, id.0), &self.options, bytes);
                (folder, made)
            }
        };
        let added = made.and_then(|chain| {
            let mut core = self.core();
            self.add_track(&mut core, def, Scope::Stream(number), note).map(|_| (chain, core))
        });
        let (mut chain, mut core) = match added {
            Ok(a) => a,
            Err(e) => {
                self.core().own_chains -= 1;
                // nothing names it: a later try makes it again
                if piece_bytes.is_some() {
                    remove_unread_folder(&path).ok();
                } else {
                    std::fs::remove_file(&path).ok();
                }
                return Err(e);
            }
        };
        let synced = chain
            .sync(&core.describe)
            .and_then(|()| chain.put_definitions(&[ww_tape::TrackNum::new(number)]))
            // the project names no chain that a power failure leaves empty: its run could not be written on
            .and_then(|()| chain.sync_bytes())
            .and_then(|()| core.flush_describe())
            .and_then(|()| core.describe.tracks_of(std::iter::once(&id)))
            .and_then(|defs| core.project.add_stream(id.0, &defs));
        drop(core);
        if let Err(e) = synced {
            self.park(number, Parked::Dead);
            return Err(e);
        }
        Ok((chain, path))
    }

    /// Add series track `def`, with the store's `note`, to the run in a memory chain of its own (CORE-157): the
    /// chain's pieces held by the project beside its file, under its bound for memory-only tracks; the track added,
    /// its definition put in the chain at once (a reader knows the track before its first chunk). Nothing of it goes to
    /// the project file. Refused before the track is added, the chain is let go; refused after, the run keeps the track
    /// as dead.
    pub(crate) fn add_memory_track(&self, def: &TrackDefOwned, note: Option<StoreNote>) -> Result<Chain, StoreError> {
        let number = def.number.get();
        let id = self.check_track(def)?;
        let project = Arc::clone(self.core().project.project());
        let (tapes, piece_bytes) = {
            let mut tracks = project.memory_tracks();
            let piece_bytes = tracks.bound().piece_bytes_max();
            (tracks.add((self.id, TrackId(id)))?, piece_bytes)
        };
        let scope = Scope::Memory(number);
        let made = Chain::create_memory(
            crate::sink::MemTapes::new(tapes, self.marks()),
            (scope, def.number, self.producer()),
            (self.id, id),
            &self.options,
            piece_bytes,
        );
        let added = made.and_then(|chain| {
            let mut core = self.core();
            self.add_track(&mut core, def, scope, note).map(|_| (chain, core))
        });
        let (mut chain, core) = match added {
            Ok(a) => a,
            Err(e) => {
                project.memory_tracks().closed((self.id, TrackId(id))).ok();
                return Err(e);
            }
        };
        let synced = chain.sync(&core.describe).and_then(|()| chain.put_definitions(&[ww_tape::TrackNum::new(number)]));
        drop(core);
        let written = synced.and_then(|()| project.memory_tracks().wrote((self.id, TrackId(id)), None));
        if let Err(e) = written {
            self.park(number, Parked::Dead);
            return Err(e);
        }
        Ok(chain)
    }

    /// Whether the project is a memory project, spilled to a file or not.
    pub(crate) fn is_in_memory(&self) -> bool {
        self.core().project.project().memory_bound().is_some()
    }

    /// Whether a track asked to be in pieces of its own goes there: false once a memory project lies in a file. In a project of
    /// a file it counts as one more track with a stream file ([Self::reserve_stream]).
    pub(crate) fn takes_pieces(&self) -> Result<bool, StoreError> {
        let project = Arc::clone(self.core().project.project());
        let in_memory = project.ring().map(|ring| ring.tapes.file().is_none());
        in_memory.map_or_else(|| self.reserve_stream(), Ok)
    }

    /// Add track `def`, with the store's `note`, to the run of a project of a file in a folder of piece files, counted by
    /// [Self::takes_pieces] before: as [Self::add_stream_track] adds one in a stream file, its pieces counted for its keep rules
    /// from the start.
    fn add_folder_track(&self, def: &TrackDefOwned, note: Option<StoreNote>) -> Result<(Chain, PiecesWriter, PieceHome), StoreError> {
        let key = (self.id, crate::describe::track_def_id(def).0);
        let piece_bytes = crate::project::own_files::piece_bytes(&self.options);
        let (chain, path) = self.add_beside(def, note, Some(piece_bytes))?;
        let (project, clock, late_of) = self.of_own_chain(def);
        let folder = crate::live::FolderPieces::new(Arc::clone(project.through()), path.clone(), self.marks());
        let home = PieceHome::Folder(folder.with_held(chain.held_pieces()));
        let ask = OwnAsk {
            key,
            home: home.clone(),
            piece_bytes: Some(piece_bytes),
            live: &self.live,
            late_of,
            clock,
            marks: self.marks(),
        };
        // its lock is let go before the chain is written to
        let added = project.own_chains().add(ask);
        let added = added.and_then(|told| {
            project.own_wrote(key, chain.seq(), None)?;
            project.take_rules(key);
            Ok(told)
        });
        match added {
            Ok(told) => {
                let pieces = PiecesWriter::new(project, key, told, piece_bytes).in_folder(path);
                Ok((chain, pieces, home))
            }
            Err(e) => {
                self.park(def.number.get(), Parked::Dead);
                Err(e)
            }
        }
    }

    /// The project, the clock of track `def` and the run whose late items this one takes: what a chain of its own is made with.
    pub(crate) fn of_own_chain(&self, def: &TrackDefOwned) -> (Arc<ProjectInner>, Option<Clock>, Option<RunId>) {
        let core = self.core();
        let clock = (def.clock.get() as usize).checked_sub(1).and_then(|i| core.clocks.get(i).cloned());
        (Arc::clone(core.project.project()), clock, core.describe.backfill_of())
    }

    /// Add track `def`, with the store's `note`, to the run in a chain of pieces of its own (CORE-277): in a project of a file a
    /// folder of piece files ([Self::add_folder_track]), in a memory project pieces in memory, its items sent as `sends`
    /// says once the project lies in a file: defined in the project as any track, its definition put in its own chain at once
    /// too. The chain, what its writer keeps of it and where its pieces are. Refused before the track is added, the chain is let
    /// go; refused after, the run keeps the track as dead.
    pub(crate) fn add_pieces_track(
        &self,
        def: &TrackDefOwned,
        note: Option<StoreNote>,
        sends: Sends,
    ) -> Result<(Chain, PiecesWriter, PieceHome), StoreError> {
        if !self.is_in_memory() {
            return self.add_folder_track(def, note);
        }
        let number = def.number.get();
        let id = self.check_track(def)?;
        let key = (self.id, id);
        let (project, clock, late_of) = self.of_own_chain(def);
        let home = crate::live::MemoryHome {
            tapes: crate::sink::MemTapes::new(ww_tape::sink::MemPieces::new(), self.marks()),
            gone: Arc::default(),
        };
        let ask = OwnAsk {
            key,
            home: PieceHome::Memory(home.clone()),
            piece_bytes: None,
            live: &self.live,
            late_of,
            clock,
            marks: self.marks(),
        };
        let told = project.own_chains().add(ask)?;
        let scope = Scope::Pieces(number);
        let piece_bytes = told.piece_bytes();
        let made =
            Chain::create_memory(home.tapes.clone(), (scope, def.number, self.producer()), (self.id, id), &self.options, piece_bytes);
        let added = made.and_then(|mut chain| {
            // the size its rules ask for, whatever the run's
            chain.set_piece_bytes(piece_bytes);
            let mut core = self.core();
            self.add_track(&mut core, def, scope, note).map(|_| (chain, core))
        });
        let (mut chain, mut core) = match added {
            Ok(a) => a,
            Err(e) => {
                if let Some(mut ring) = project.ring() {
                    ring.remove_own(key);
                }
                return Err(e);
            }
        };
        let synced = core
            .add_to_project(def, id, sends)
            .map(|out| SentAs {
                number: out.number(),
                sends,
                shape: crate::series::series_shape(def),
            })
            .map(|sent_as| project.ring().into_iter().for_each(|mut r| r.own_sent_as(key, sent_as)))
            .and_then(|()| chain.sync(&core.describe))
            .and_then(|()| chain.put_definitions(&[ww_tape::TrackNum::new(number)]));
        drop(core);
        if let Err(e) = synced.and_then(|()| project.own_wrote(key, chain.seq(), None)) {
            self.park(number, Parked::Dead);
            return Err(e);
        }
        project.take_rules(key);
        // a spill meanwhile passed over the track
        if !self.takes_pieces()?
            && let Err(e) = crate::project::own_copy::move_all(&project)
        {
            self.park(number, Parked::Dead);
            return Err(e);
        }
        Ok((chain, PiecesWriter::new(project, key, told, piece_bytes), PieceHome::Memory(home)))
    }

    /// A chunk whose items start from `first` to `last` tick was written to the memory chain of track `id`: the oldest
    /// pieces of the project's memory-only tracks past their bound are dropped.
    pub(crate) fn memory_wrote(&self, id: u64, (first, last): (i64, i64)) -> Result<(), StoreError> {
        let project = Arc::clone(self.core().project.project());
        project.memory_tracks().wrote((self.id, TrackId(id)), Some((first, last)))
    }

    /// Refused when track `def` can't be added: its number or identity taken, its definition refused.
    pub fn check_track(&self, def: &TrackDefOwned) -> Result<u64, StoreError> {
        let id = crate::describe::track_def_id(def).0;
        let core = self.core();
        if core.ids.contains_key(&id) || [LIVE_LOG_TRACK, LINEAGE_TRACK].contains(&def.number.get()) {
            return Err(StoreError::Refused(Refused::TrackNumberTaken { number: def.number.get() }));
        }
        core.describe.check_track(def)?;
        Ok(id)
    }

    /// The identity id of track `def` and the runs its relation values point into; refused when the run can't take it.
    fn check_add(core: &Core, def: &TrackDefOwned) -> Result<(u64, Vec<[u8; crate::read::TARGET_RUN_LEN]>), StoreError> {
        let id = crate::describe::track_def_id(def).0;
        let reserved = def.number.get() == LIVE_LOG_TRACK || (def.number.get() == LINEAGE_TRACK && !core.adding_lineage);
        if core.ids.contains_key(&id) || reserved {
            return Err(StoreError::Refused(Refused::TrackNumberTaken { number: def.number.get() }));
        }
        // values stored or for an index only both name items of the target by ordinal; a relation without values
        // (a context) names no item
        let targets: Vec<_> = def
            .relations
            .iter()
            .filter(|r| r.values != ww_tape::RelationValues::None)
            .filter_map(|r| r.target.as_ref().map(|t| t.run))
            .collect();
        if let Some((run, track)) = crate::input::past_stable_into(&core.inputs, &targets) {
            return Err(StoreError::Refused(Refused::Input(InputRefused::PastStable {
                run,
                track,
                number: def.number.get(),
            })));
        }
        core.describe.check_track(def)?;
        Ok((id, targets))
    }

    /// Add events tracks `defs` to the run in one step and make their handles, in order: [EventsWriter::add] of each,
    /// with reorder window `window` in the shared chain, their definitions in one put and one entry. Refused with none
    /// added when any is.
    pub(crate) fn add_events(self: &Arc<Self>, defs: &[TrackDefOwned], window: u32) -> Result<Vec<EventsWriter>, StoreError> {
        let kinds = defs
            .iter()
            .map(|def| crate::events::EventsKind::of(def, self.unordered))
            .collect::<Result<Vec<_>, _>>()?;
        let mut core = self.core();
        let mut ids = Vec::with_capacity(defs.len());
        let mut numbers = std::collections::BTreeSet::new();
        for def in defs {
            let (id, _) = Self::check_add(&core, def)?;
            if !numbers.insert(def.number.get()) || ids.contains(&id) {
                return Err(StoreError::Refused(Refused::TrackNumberTaken { number: def.number.get() }));
            }
            ids.push(id);
        }
        for def in defs {
            self.add_track(&mut core, def, Scope::Shared, None)?;
        }
        let sent: Vec<_> = defs.iter().zip(&ids).zip(&kinds).map(|((def, id), kind)| (def, *id, kind.sends())).collect();
        let outs = core.add_all_to_project(&sent)?;
        drop(core);
        let made = defs.iter().zip(kinds).zip(outs);
        made.map(|((def, kind), out)| kind.start(self, def, window, crate::events::EventsOut::Shared(Box::new(out))))
            .collect()
    }

    /// Add track `def` to the describe records, held by the chain `scope` names, with `note`; nothing is added when
    /// it is refused. Under the shared lock `core`, so the caller writes its first records in the same step.
    pub fn add_track(&self, core: &mut Core, def: &TrackDefOwned, scope: Scope, note: Option<StoreNote>) -> Result<u64, StoreError> {
        let (id, targets) = Self::check_add(core, def)?;
        core.describe.add_track(def, scope, note)?;
        if let Some((track, clock)) = core.covered_on(def) {
            self.live.writes_track(track, clock);
        }
        core.targets.extend(targets.into_iter().map(|t| (def.number.get(), t)));
        core.ids.insert(id, def.number.get());
        self.describe_len.store(core.describe.len(), Ordering::Release);
        Ok(id)
    }

    /// Keep the producer's `hints` for track `track`, written with its definition when it is added; refused for a
    /// track added or given hints before. Its backfill run's copy of the track takes them too.
    pub fn hint(&self, track: TrackId, hints: TrackHints) -> Result<(), StoreError> {
        self.check_open()?;
        let mut core = self.core();
        if core.ids.contains_key(&track.0) {
            return Err(StoreError::Refused(Refused::HintAfterAdd { id: track }));
        }
        core.describe.add_hints(track, hints)
    }

    /// [RunWriter::state_ends].
    #[cfg(feature = "fakes")]
    fn state_ends(&self, ends: Vec<eventfull_core::TrackEndOwned>) -> Result<(), StoreError> {
        self.check_open()?;
        let mut core = self.core();
        if let Some(record) = core.describe.ends_record(ends)? {
            core.project.put_ends(record)?;
        }
        self.ends_said.store(true, Ordering::Release);
        Ok(())
    }

    /// The producer's hints for track `track`, when it gave any.
    pub fn hints(&self, track: TrackId) -> Option<TrackHints> {
        self.core().describe.hints(track)
    }

    /// Add the producer's note `text` on track `track`, as [RunWriter::note].
    pub fn note(&self, track: TrackId, span: TickSpan, text: &str) -> Result<(), StoreError> {
        self.check_open()?;
        let mut core = self.core();
        core.describe.add_track_note(track, span, text)?;
        core.flush_describe()?;
        self.describe_len.store(core.describe.len(), Ordering::Release);
        Ok(())
    }

    /// Add the store's `notes` on the run, those it has not yet.
    fn store_notes(&self, notes: &[StoreNote]) -> Result<(), StoreError> {
        self.check_open()?;
        let mut core = self.core();
        if core.describe.add_notes(notes) {
            core.flush_describe()?;
            self.describe_len.store(core.describe.len(), Ordering::Release);
        }
        Ok(())
    }

    /// Add where the items of track `track` come from, as [RunWriter::origin].
    pub fn origin(&self, track: TrackId, rows: &[(String, String)]) -> Result<(), StoreError> {
        self.check_open()?;
        let mut core = self.core();
        core.describe.add_track_origin(track, rows)?;
        core.flush_describe()?;
        self.describe_len.store(core.describe.len(), Ordering::Release);
        Ok(())
    }

    /// The writer of track `number` taken from its slot, waiting while the run seals it; None when a handle holds
    /// it, it is dead, or `want` refuses it (it is put back then).
    fn take<H>(&self, number: u32, want: impl FnOnce(Parked) -> Result<H, Parked>) -> Option<H> {
        self.check_open().ok()?;
        let slot = self.slot(number);
        let mut s = lock_slot(&slot);
        match want(s.take()?) {
            Ok(h) => Some(h),
            Err(back) => {
                *s = Some(back);
                None
            }
        }
    }

    /// The handle of events track `number`, taken from its slot; None when it is held or not an events track.
    pub fn take_events(self: &Arc<Self>, number: u32) -> Option<EventsWriter> {
        self.take(number, |p| match p {
            Parked::Events(t) => Ok(EventsWriter::new(Arc::clone(self), t)),
            other => Err(other),
        })
    }

    /// The handle of series track `number`, taken from its slot.
    fn take_series(self: &Arc<Self>, number: u32) -> Option<SeriesWriter> {
        self.take(number, |p| match p {
            Parked::Series(t) => Ok(SeriesWriter::new(Arc::clone(self), t)),
            other => Err(other),
        })
    }

    /// The handle of grid track `number`, of values `S`, taken from its slot.
    fn take_grid<S: GridValue>(self: &Arc<Self>, number: u32) -> Option<GridWriter<S>> {
        self.take(number, |p| match p {
            Parked::Grid(t) => GridWriter::retake(Arc::clone(self), t).map_err(Parked::Grid),
            other => Err(other),
        })
    }

    /// The handle of bank `number`, taken from its slot.
    fn take_bank(self: &Arc<Self>, number: u32) -> Option<BankWriter> {
        self.take(number, |p| match p {
            Parked::Bank(t) => Ok(BankWriter::new(Arc::clone(self), t)),
            other => Err(other),
        })
    }

    /// Let time pass for the live log: tracks whose open chunk got old are logged, and the log is written when due.
    fn tick(&self) -> Result<(), StoreError> {
        if let Some(b) = self.backfill_now() {
            b.tick()?;
        }
        let project = Arc::clone(self.core().project.project());
        project.drop_due_of(self.id)?;
        let Some(log) = self.log_at() else {
            return Ok(());
        };
        for t in self.live.tracks() {
            t.check_slow(&log)?;
        }
        self.flush_log_if_due()
    }

    /// Seal every parked track's open chunk, one slot at a time: a handle asked for meanwhile waits for its own
    /// track only. A held track seals through its handle.
    fn seal_parked(&self) -> Result<(), StoreError> {
        self.check_open()?;
        if let Some(b) = self.backfill_now() {
            b.seal_parked()?;
        }
        for (_, slot) in self.slots() {
            match lock_slot(&slot).as_mut() {
                Some(Parked::Events(t)) => t.seal_all(self)?,
                Some(Parked::Series(t)) => t.seal(self)?,
                Some(Parked::Grid(t)) => t.complete()?,
                Some(Parked::Bank(t)) => t.seal(self)?,
                Some(Parked::Dead) | None => {}
            }
        }
        Ok(())
    }

    /// Seal everything, write the facts of `how` and close every chain with its reason. [Ending::Closed] is refused
    /// while a handle is out, and nothing changes; else a handle still out is left with what it sealed and refuses
    /// every later call.
    ///
    /// A track that fails to seal or to close keeps no other, nor the run, from closing: the first failure is told
    /// once the run is closed.
    pub(crate) fn end(&self, how: Ending<'_>) -> Result<RunClosed, StoreError> {
        let (done, failed) = self.end_whole(how)?;
        failed.map_or(Ok(done), Err)
    }

    /// [Self::end], with the first failure of a track beside what the closed run is. An error alone says that the run
    /// is not closed: refused with nothing changed, or its end not written.
    fn end_whole(&self, how: Ending<'_>) -> Result<(RunClosed, Option<StoreError>), StoreError> {
        let mut is_whole = true;
        let done = self.end_tracks(how, &mut is_whole);
        if !self.closed.load(Ordering::Acquire) {
            return done;
        }
        let project = Arc::clone(self.core().project.project());
        if is_whole && matches!(done, Ok((_, None))) {
            self.live.end_whole();
        }
        // marks of judges that wait for this run: what of it is in files is known while it is here
        project.settle_waiting_for(self.id);
        if !self.live.is_whole() {
            project.was_left(self.id);
        }
        done
    }

    /// [Self::end_whole]; `is_whole` turns false for a track whose handle is out or dead, whose last items go with it.
    fn end_tracks(&self, how: Ending<'_>, is_whole: &mut bool) -> Result<(RunClosed, Option<StoreError>), StoreError> {
        let _ending = self.ending.held("no panic holds a run's end");
        self.check_open()?;
        if self.options.lineage.is_some() {
            // the last fold reads the sources' files: outside the shared lock
            let inputs = self.core().inputs.clone();
            crate::input::fold_all(&inputs)?;
        }
        let numbers: Vec<u32> = self.core().describe.track_numbers().collect();
        let slots: BTreeMap<u32, Slot> = self.slots().into_iter().collect();
        if how == Ending::Closed {
            // the lineage track is the run's own, held by no handle
            let held = numbers
                .iter()
                .filter(|n| **n != LINEAGE_TRACK)
                .find(|n| slots.get(n).is_none_or(|s| lock_slot(s).is_none()));
            if let Some(held) = held {
                return Err(StoreError::Refused(Refused::TrackHeld { number: *held }));
            }
        }
        // what a keep rule stopped is no run that ended whole
        let stopped = self.live.stopped().filter(|_| how == Ending::Closed).map(crate::live::Stopped::reason);
        let how = stopped.as_deref().map_or(how, Ending::Aborted);
        let close = how.close();
        // a handle out from here on refuses its next call
        self.closed.store(true, Ordering::Release);
        let mut failed = FirstError::default();
        let backfill = self.backfill.held("no panic holds the backfill slot").take();
        let backfill = backfill.and_then(|b| failed.of(b.end_whole(how))).map(|(done, late)| {
            failed.of(late.map_or(Ok(()), Err));
            Box::new(done)
        });
        let mut own = Vec::new();
        for slot in slots.values() {
            let taken = lock_slot(slot).take();
            match taken {
                Some(Parked::Events(mut t)) => {
                    failed.of(t.seal_all(self));
                    own.push(Parked::Events(t));
                }
                Some(Parked::Series(mut t)) => {
                    failed.of(t.seal(self));
                    own.push(Parked::Series(t));
                }
                Some(Parked::Bank(mut t)) => {
                    failed.of(t.seal_all(self));
                    own.push(Parked::Bank(t));
                }
                // in the project file only: placed once flushed, nothing of its own to finish
                Some(Parked::Grid(mut t)) => {
                    failed.of(t.complete());
                }
                Some(Parked::Dead) | None => *is_whole = false,
            }
        }
        let mut streams = BTreeMap::new();
        let mut ends = Vec::new();
        {
            let core = self.core();
            for t in own {
                let (id, finished, memory, end) = match t {
                    Parked::Events(t) => {
                        let end = t.noted_end();
                        (TrackId(t.id), failed.of(t.finish_own(&core.describe, close)), false, end)
                    }
                    Parked::Series(t) => {
                        let (memory, end) = (t.is_memory(), t.noted_end());
                        (TrackId(t.id), failed.of(t.finish_own(&core.describe, close)), memory, end)
                    }
                    Parked::Bank(t) => (TrackId(t.id), failed.of(t.finish_own(&core.describe, close)), false, None),
                    Parked::Grid(_) | Parked::Dead => continue,
                };
                // a memory chain is no stream file: its pieces stay with the project's memory-only tracks
                if memory {
                    failed.of(core.project.project().memory_tracks().closed((self.id, id)));
                    continue;
                }
                match (finished, end) {
                    // a track of the project file
                    (Some(None), Some(end)) => ends.push(end),
                    (Some(Some(pieces)), end) => {
                        ends.extend(end.map(|e| crate::run_ends::in_stream(e, &pieces)));
                        streams.insert(id, pieces);
                    }
                    _ => {}
                }
            }
        }
        let project = Arc::clone(self.core().project.project());
        // minutes of a fast track may be in memory: the run reads on while they are written
        let in_folders: Vec<TrackId> = project.own_chains().of_run(self.id).map(|(t, _)| t).collect();
        for track in in_folders {
            failed.of(project.write_window((self.id, track.0)));
        }
        failed.of(project.save_marks_of(self.id));
        let mut core = self.core();
        if let Some(log) = self.log_at() {
            failed.of(core.write_log(&log));
        }
        failed.of(core.write_checkpoints(true));
        // those the project's writer refused as they were added, tried again: a definition that can't be made fails no close
        if let Ok(defs) = core.describe.tracks_of(streams.keys()) {
            failed.of(core.project.define_streams(&defs));
        }
        // for an opening's sake alone too, and of a run closed whole: ends that can't be put fail no close
        if how == Ending::Closed && failed.is_none() && !self.ends_said.load(Ordering::Acquire) {
            let ends = crate::run_ends::within_bytes(ends);
            if !ends.is_empty()
                && let Ok(Some(record)) = core.describe.ends_record(ends)
            {
                _ = core.project.put_ends(record);
            }
        }
        let facts = how.facts_of(self.id, &self.options).into_iter().map(|e| e.call).collect();
        if let Err(e) = core.project.end(facts) {
            return Err(failed.take().unwrap_or(e));
        }
        drop(core);
        let tracks = self.live.tracks();
        let late_items = tracks.iter().map(|t| (t.id, t.late_items())).filter(|(_, n)| *n > 0).collect();
        Ok((RunClosed { id: self.id, close, streams, backfill, late_items }, failed.take()))
    }
}

/// Writes one producer run into a project file, see the [module docs](self).
pub struct RunWriter {
    shared: Arc<Shared>,
}

impl RunWriter {
    /// What the run's handles share, for tests that write chunks of their own.
    #[cfg(test)]
    pub(crate) fn shared(&self) -> &Arc<Shared> {
        &self.shared
    }

    /// Say the gaps of `source`, a copied run's track, of this run's track `id`.
    pub(crate) fn copy_gaps(&self, id: TrackId, source: &crate::timeline::RunAt) -> Result<(), StoreError> {
        let core = self.shared.core();
        let (gaps, open) = source.said_gaps();
        for g in gaps {
            core.project.gap(id.0, *g)?;
        }
        open.map_or(Ok(()), |from| core.project.gap_from(id.0, from))
    }

    /// The ids of the run of `run` with the store's `note` and of the backfill run it may get: what a store claims
    /// before anything of them is on disk.
    pub(crate) fn ids_of(run: &RunRecordOwned, options: &RunOptions, note: Option<&StoreNote>) -> Result<Vec<RunId>, StoreError> {
        let id = run_id_of(run, options.nonce, note)?;
        let backfill = backfill_run(run, id);
        backfill.to_ww_bytes_owned().map_err(StoreError::Encode)?;
        Ok(vec![id, run_id(&backfill, options.nonce).expect("the record encodes, checked above")])
    }

    /// Start the run of `run` in project `project`: its tracks owned by the run in the project file, written through
    /// the project's writing thread, its facts on its own facts track. Late items go to a backfill run in the same
    /// project, the live log and lineage to tracks of its own. A series chain of its own is refused there
    /// ([Refused::NotInProject]).
    pub fn begin_in(project: &crate::ProjectFile, run: &RunRecordOwned, options: RunOptions) -> Result<Self, StoreError> {
        // the verdicts every reader of the project file shares, the sums its chunks' first reads keep with them
        let verdicts = project.inner().path().map_or_else(VerdictTable::new, VerdictTable::of_project);
        Self::begin_project(project.inner(), run, options, None, verdicts)
    }

    /// [Self::begin_in] for a store: with the store's `note` about the run, its chunks' verdicts kept in `verdicts`.
    pub(crate) fn begin_noted_in(
        project: &crate::ProjectFile,
        run: &RunRecordOwned,
        options: RunOptions,
        note: Option<StoreNote>,
        verdicts: Arc<VerdictTable>,
    ) -> Result<Self, StoreError> {
        Self::begin_project(project.inner(), run, options, note, verdicts)
    }

    /// [Self::begin_in] with the store's `note` about the run (the run it is the backfill run of).
    fn begin_project(
        project: &Arc<crate::project::ProjectInner>,
        run: &RunRecordOwned,
        options: RunOptions,
        note: Option<StoreNote>,
        verdicts: Arc<VerdictTable>,
    ) -> Result<Self, StoreError> {
        check_options(&options)?;
        let mut options = options;
        if let Some(bound) = project.memory_bound() {
            // what a live log and checkpoint index blocks recover after a crash goes with the process
            options.live_log = None;
            options.index = IndexPolicy::NONE;
            options.summary_block_bytes = summary_blocks(options.summary_block_bytes, Some(bound)).get();
        }
        let id = run_id_of(run, options.nonce, note.as_ref())?;
        let unordered = matches!(note, Some(StoreNote::Backfill { .. }));
        let mut describe = DescribeState::new(run, id, options.embed_bundles.then_some(options.bundles.as_slice()), note)?;
        let log = options.live_log.is_some().then(|| describe.add_live_log()).transpose()?;
        let items = describe.whole_items(Scope::Shared)?;
        let live = LiveRun::new(id, verdicts, project.memory_bound().is_some(), crate::live::Shows::of(options.kept_back));
        let mut p = crate::project::run::ProjectRun::begin(
            Arc::clone(project),
            (id, summary_blocks(options.summary_block_bytes, project.memory_bound())),
            (describe.bundle_defs(), &items),
            &live,
        )?;
        if let Some((clock, track)) = &log {
            p.add_live_log((clock, track))?;
        }
        let core = Core {
            describe,
            clocks: Vec::new(),
            maps: Vec::new(),
            ids: BTreeMap::new(),
            own_chains: 0,
            inputs: Vec::new(),
            lineage: None,
            adding_lineage: false,
            targets: Vec::new(),
            project: p,
        };
        let shared = Shared::new(id, options, run.clone(), unordered, core, live);
        Ok(Self { shared: Shared::into_arc(shared) })
    }

    /// Drop a run just made: its tracks, definitions and facts stay in the project, written as far as they got.
    pub(crate) fn discard(self) {
        drop(self);
    }

    /// The run's id.
    pub fn id(&self) -> RunId {
        self.shared.id
    }

    /// The pieces of a memory project, as a reader in this process reads the run in them
    /// ([ChainReader::open_as](crate::ChainReader::open_as) over [MemoryChain], owner [TrackOwner::Of] the run's);
    /// None for a run in a file. A spilled project's pieces moved to its file are read from there.
    pub fn memory_chain(&self) -> Result<Option<MemoryChain>, StoreError> {
        let project = Arc::clone(self.shared.core().project.project());
        let Some(tapes) = project.ring().map(|r| r.tapes.clone()) else {
            return Ok(None);
        };
        let place = crate::sources::ChainPlace {
            run: self.id(),
            chain: EVENTS_CHAIN,
            files: (self.shared.live.verdicts().id() << 20) ^ tapes.generation(),
        };
        MemoryChain::new(tapes, place, self.shared.project.open_files()).map(Some)
    }

    /// The owner a reader reads the run by ([TrackOwner::Of] its id).
    pub fn owner(&self) -> TrackOwner {
        TrackOwner::Of(self.id().to_tape())
    }

    /// What the memory project the run is in holds and what its bound dropped; None for a run in a file.
    pub fn memory_held(&self) -> Option<Result<MemoryHeld, StoreError>> {
        let project = Arc::clone(self.shared.core().project.project());
        let ring = project.ring()?;
        Some(ring.held())
    }

    /// The number of the newest piece of the memory project the run is in, 0 before the first; None for a run in a file.
    ///
    /// It costs the same however many pieces are held, so a writer may ask at each item.
    pub fn memory_newest_piece(&self) -> Option<u64> {
        let project = Arc::clone(self.shared.core().project.project());
        let ring = project.ring()?;
        Some(ring.newest())
    }

    /// The first tick of track `id`'s chunks in the pieces a memory project holds, or of any of the run's tracks for
    /// None: what its bound left of the track. None for a run in a file, and while no piece holds a chunk of it.
    pub fn memory_first_tick(&self, id: Option<TrackId>) -> Option<i64> {
        let project = Arc::clone(self.shared.core().project.project());
        let ring = project.ring()?;
        ring.first_tick(self.id(), id.map(|t| t.0))
    }

    /// The run as readers in this process see it while it is written ([LiveRun::snapshot]).
    /// Whether the run's shared lock is free at each call, for the tests: no task may be woken while it is held.
    #[cfg(test)]
    pub(crate) fn lock_probe(&self) -> impl Fn() -> bool + Send + Sync + 'static {
        let shared = Arc::clone(&self.shared);
        move || shared.core.try_lock().is_ok()
    }

    pub fn live(&self) -> Arc<LiveRun> {
        Arc::clone(&self.shared.live)
    }

    /// Says that every track of the run is written up to tick `t` of `clock`, its samples and items handed to their
    /// writers: the run's live edge. Readers hold each track's newest sample up to it ([LiveRun::covered],
    /// [crate::Store::covered]); a tick before the last one said changes nothing.
    pub fn cover_to(&self, clock: &Clock, t: Tick) {
        self.shared.live.cover_to(clock.key(), t.0);
    }

    /// Says that track `track` is written up to tick `t` of its clock, and nothing of any other: what a cursor gives
    /// as [crate::RunCursor::complete_to]. A tick before the last one said, or a track not of this run, changes nothing.
    pub fn cover_track_to(&self, track: TrackId, t: Tick) {
        self.shared.live.cover_track_to(track, t.0);
    }

    /// Says that track `track` gets nothing more: it holds the run's live edge back no longer ([LiveRun::covered]). It
    /// is written up to where it was said to be, no further.
    pub fn end_track(&self, track: TrackId) {
        self.shared.live.end_track(track);
    }

    /// Add a clock; returns its number in the run's files, which [TrackDefOwned::clock] names. Refused when a
    /// clock with its key was added before. A backfill run made before gets it too.
    pub fn add_clock(&mut self, clock: &Clock) -> Result<u32, StoreError> {
        if clock.key() == LINEAGE_CLOCK {
            return Err(StoreError::Refused(Refused::ClockTaken { key: LINEAGE_CLOCK }));
        }
        self.shared.add_clock(clock)
    }

    /// [Refused::MapOfPlaces] where one of `clocks`, added to this run, counts places and no time.
    pub(crate) fn check_mapped(&self, clocks: [eventfull_time::ClockKey; 2]) -> Result<(), StoreError> {
        self.shared.core().describe.check_mapped(clocks)
    }

    /// The number of a clock equal to `clock` added before; None when there is none. A producer joining a run it did
    /// not start takes the clock from here instead of adding it again ([Self::add_clock] refuses a key taken).
    ///
    /// # Panics
    ///
    /// Never: [Self::add_clock] numbers clocks in a `u32`.
    pub fn clock_number(&self, clock: &Clock) -> Option<u32> {
        let core = self.shared.core();
        let i = core.clocks.iter().position(|c| c == clock)?;
        Some(u32::try_from(i + 1).expect("clock numbers fit u32"))
    }

    /// How many clocks the run has.
    pub fn clocks_len(&self) -> usize {
        self.shared.core().clocks.len()
    }

    /// A track number no track of the run has: one above the highest added, 1 for a run without tracks. A producer
    /// joining a run it did not start numbers its tracks from here; none past the store's own numbers.
    pub fn next_track_number(&self) -> Result<u32, StoreError> {
        let core = self.shared.core();
        let highest = core.describe.track_numbers().filter(|n| *n < LINEAGE_TRACK).max().unwrap_or(0);
        highest.checked_add(1).filter(|n| *n < LINEAGE_TRACK).ok_or(StoreError::Refused(Refused::TooMany))
    }

    /// Write a checkpoint of every input with something new now, as a cut and the finish do
    /// ([RunOptions::lineage]); nothing without the lineage kept.
    pub fn checkpoint(&self) -> Result<(), StoreError> {
        self.shared.checkpoint()
    }

    /// The source a producer opens to read this run's tracks ([Self::open_input] of its own writer).
    pub fn input_source(&self) -> InputSource {
        InputSource::new(self.live())
    }

    /// Open events track `track` of `source` as an input of this run, read through `cache`, as `options` say; with
    /// the lineage kept ([RunOptions::lineage]), the run's lineage track is added with the first input.
    ///
    /// # Errors
    ///
    /// [InputRefused::InputsAboveMax] past [INPUTS_MAX](crate::input::INPUTS_MAX) inputs,
    /// [InputRefused::PastStable] for a read past the final items of a run this run's relation values point into,
    /// [InputRefused::NoTrack] and [InputRefused::ForeignOwner] for a track the source lacks or holds with an owner.
    pub fn open_input(
        &mut self,
        source: &InputSource,
        track: TrackId,
        options: InputOptions,
        cache: &Arc<crate::ChunkCache>,
    ) -> Result<InputReader, StoreError> {
        crate::input::open(&self.shared, source, track, options, cache)
    }

    /// Add the API bundle `bytes` of hash `hash`, wire_weaver's ApiHash of them, as those of [RunOptions::bundles]: for a track whose types the run
    /// did not know at its start, before the track is added. One of a hash held changes nothing, and none is written
    /// without [RunOptions::embed_bundles]. A backfill run gets it too.
    ///
    /// # Errors
    ///
    /// [Refused::BundleHash] for bytes of another hash, [StoreError::Describe] for a definition a file refuses,
    /// [StoreError::Mux] when it cannot be written.
    pub fn add_bundle(&mut self, hash: &[u8], bytes: &[u8]) -> Result<(), StoreError> {
        check_bundle(hash, bytes)?;
        if !self.shared.options.embed_bundles {
            return Ok(());
        }
        self.shared.add_bundle(hash, bytes)
    }

    /// Add a map between two clocks added before. It takes the place of the one from the same clock to the same one:
    /// the run's files get each, memory holds the newest. A map equal to the one held changes nothing.
    ///
    /// # Errors
    ///
    /// [Refused::MapsReplacedMax] past [RunOptions::replaced_maps_bytes_max], [Refused::UnknownClock] for a clock not
    /// added, [StoreError::Describe] for a map a file refuses, [StoreError::Mux] when it cannot be written.
    pub fn add_map(&mut self, map: &ClockMap) -> Result<(), StoreError> {
        self.shared.add_map(map)
    }

    /// Add an events track, ww_tape's definition of kind events with a new number and a clock added before, and get
    /// its handle. Its reorder window is the run's ([RunOptions::window]).
    pub fn add_events_track(&mut self, def: &TrackDefOwned) -> Result<EventsWriter, StoreError> {
        self.add_events_track_with(def, EventsOptions::default())
    }

    /// [Self::add_events_track] of each of `defs`, their handles in order: the file says them once together, so a run
    /// that starts with several tracks writes one entry and one put of its describe items, not one per track. Refused
    /// with none added when any is refused.
    pub fn add_events_tracks(&mut self, defs: &[TrackDefOwned]) -> Result<Vec<EventsWriter>, StoreError> {
        let window = self.shared.options.window;
        check_window(window)?;
        self.shared.add_events(defs, window)
    }

    /// [Self::add_events_track] with the track's own `options`: its reorder window, and the chain its chunks go to
    /// ([EventsChain]). [Refused::OwnChainsMax] past [RunOptions::own_chains_max] tracks with a chain of their own.
    pub fn add_events_track_with(&mut self, def: &TrackDefOwned, options: EventsOptions) -> Result<EventsWriter, StoreError> {
        let window = options.window.unwrap_or(self.shared.options.window);
        check_window(window)?;
        EventsWriter::add(&self.shared, def, None, (window, options.chain))
    }

    /// [Self::add_events_track] of the track that holds the numbers that track `of` had in a feed: one
    /// [FeedStretch](eventfull_core::FeedStretch) at each item where they shift against its own
    /// ([StoreNote::FeedNumbers]). It takes no put and is no lane ([Store::own_tracks](crate::Store::own_tracks)).
    pub fn add_feed_numbers_track(&mut self, def: &TrackDefOwned, of: TrackId) -> Result<EventsWriter, StoreError> {
        let map = crate::describe::track_def_id(def);
        self.add_events_track_noted(def, StoreNote::FeedNumbers { map, of })
    }

    /// [Self::add_events_track] with the store's `note` about the track in the run's files.
    pub(crate) fn add_events_track_noted(&mut self, def: &TrackDefOwned, note: StoreNote) -> Result<EventsWriter, StoreError> {
        EventsWriter::add(&self.shared, def, Some(note), (self.shared.options.window, EventsChain::Shared))
    }

    /// Add a series track and get its handle: ww_tape's definition of kind series (state, its sample type in the
    /// definition), its first sample's tick, the codec of its sample columns and the chain it goes to. Without a codec,
    /// a series with a chain of its own stores its samples raw, in the device's format, so its chunks are read in place;
    /// one in the shared chain takes [default_codec](crate::default_codec). A track of floats gets a [StoreNote::FloatSeries]: fixed point
    /// is the default for data a producer controls.
    pub fn add_series_track(
        &mut self,
        def: &TrackDefOwned,
        first_tick: Tick,
        codec: Option<Codec>,
        chain: SeriesChain,
    ) -> Result<SeriesWriter, StoreError> {
        SeriesWriter::add(&self.shared, def, first_tick, codec, chain)
    }

    /// Add a grid track, a series with fixed axes beside time (ww_tape's grids), and get its handle of values `S`, the
    /// scalar of its element: ww_tape's definition of kind series with at least one fixed axis, the tick of its first
    /// time step and the codec of its value columns ([default_codec](crate::default_codec) without one). Its chunks go
    /// to the project file, its tiles' summaries and space overviews with them. Refused for a definition without fixed
    /// axes ([Self::add_series_track] takes those) and for values of another scalar.
    pub fn add_grid_track<S: GridValue>(
        &mut self,
        def: &TrackDefOwned,
        first_tick: Tick,
        codec: Option<Codec>,
    ) -> Result<GridWriter<S>, StoreError> {
        GridWriter::add(&self.shared, def, first_tick, codec)
    }

    /// Add a grid track of one time step, at `tick`, whose cells come a tile at a time, and get its handle: memory holds one
    /// tile. The tiles are those of the definition's axes. Refused as [Self::add_grid_track] refuses, and for tiles larger
    /// than a chunk. The run closes as [CloseAs::Closed] once every tile is written and [GridTiles::finish] said so.
    pub fn add_grid_tiles<S: GridValue>(
        &mut self,
        def: &TrackDefOwned,
        tick: Tick,
        codec: Option<Codec>,
    ) -> Result<GridTiles<S>, StoreError> {
        GridTiles::add(&self.shared, def, tick, codec)
    }

    /// The handle of grid track `number` again, after the one before was dropped; None while one is held, for no such
    /// track, or for values of another scalar.
    pub fn grid<S: GridValue>(&self, number: u32) -> Option<GridWriter<S>> {
        self.shared.take_grid(number)
    }

    /// The handle of events track `number` again, after the one before was dropped; None while one is held, or for
    /// no such track.
    pub fn events(&self, number: u32) -> Option<EventsWriter> {
        self.shared.take_events(number)
    }

    /// The number of track `id` in the run: the producer's, or the project file's in a reopened run; None for no
    /// such track.
    pub fn track_number(&self, id: TrackId) -> Option<u32> {
        self.shared.track_number(id)
    }

    /// The handle of series track `number` again, after the one before was dropped; None while one is held, or for
    /// no such track.
    pub fn series(&self, number: u32) -> Option<SeriesWriter> {
        self.shared.take_series(number)
    }

    /// Add a bank of digital signals and get its handle: ww_tape's definition of kind levels, which says each signal's
    /// width and levels, and the tick the bank begins at. No signal is known before its first level.
    ///
    /// Refused for a definition that makes no bank ([BankRefused::Definition](crate::BankRefused::Definition)).
    pub fn add_bank_track(&mut self, def: &TrackDefOwned, first_tick: Tick, options: BankOptions) -> Result<BankWriter, StoreError> {
        BankWriter::add(&self.shared, def, first_tick, options)
    }

    /// The handle of bank `number` again, after the one before was dropped; None while one is held, or for no such
    /// track. In a run taken again it needs its options ([BankWriter::set_options]) and then [BankWriter::restart].
    pub fn bank(&self, number: u32) -> Option<BankWriter> {
        self.shared.take_bank(number)
    }

    /// Give track `track` the producer's `hints`: where its lane goes, whether it starts shown, its size class, its
    /// colour family and channel key (TL-161). Given before the track is added ([track_def_id](crate::describe::track_def_id) of its definition), written
    /// with its definition, so every reader places the lane right at once. Once per track; refused for a track added
    /// before.
    pub fn hint(&self, track: TrackId, hints: TrackHints) -> Result<(), StoreError> {
        self.shared.hint(track, hints)
    }

    /// For tests of a reader: put a describe item saying the run's tracks end as `ends` say, whatever they hold. The
    /// run's close then says nothing of its own.
    #[cfg(feature = "fakes")]
    pub fn state_ends(&self, ends: Vec<eventfull_core::TrackEndOwned>) -> Result<(), StoreError> {
        self.shared.state_ends(ends)
    }

    /// For tests of a reader: say nothing in the project file of the tracks added from here on that get stream files of
    /// their own, as an older build did.
    #[cfg(feature = "fakes")]
    pub fn leave_streams_undefined(&self) {
        self.shared.core().project.leave_streams_undefined();
    }

    /// Say why track `track` holds nothing over `span` of its clock, in `text` of at most
    /// [TRACK_NOTE_MAX](eventfull_core::TRACK_NOTE_MAX) bytes: a spectrogram of a sound shorter than one frame. Given
    /// before or after the track is added; a later note on the track replaces it. A reader finds it in
    /// [Described::track_notes](crate::describe::Described::track_notes).
    pub fn note(&self, track: TrackId, span: TickSpan, text: &str) -> Result<(), StoreError> {
        self.shared.note(track, span, text)
    }

    pub(crate) fn store_notes(&self, notes: &[StoreNote]) -> Result<(), StoreError> {
        self.shared.store_notes(notes)
    }

    /// Say that the run holds what a module puts out, or a copy of that ([StoreNote::ByModule]). Its clock maps then
    /// count for clocks that only it knows. Said before the first map; it stays with the run, its backfill runs and what
    /// a [straighten](crate::Store::straighten) makes of them. A reader finds it in
    /// [Described::by_module](crate::describe::Described::by_module).
    pub fn mark_by_module(&self) -> Result<(), StoreError> {
        self.shared.mark_by_module()
    }

    /// Keep with the run how the items of one of its outputs are shown: `item` is a [RunLook](eventfull_look::RunLook). It is
    /// kept as this run's, whatever run it names. It stays with the run, its backfill runs and what a
    /// [straighten](crate::Store::straighten) makes of them. The one held already changes nothing. A reader finds it in
    /// [Described::items](crate::describe::Described::items) of this run alone.
    ///
    /// Give the bundle of its type first ([Self::add_bundle]), so that a reader without the type can show it.
    ///
    /// # Errors
    ///
    /// [Refused::NotInProject] for any other typed item, [StoreError::Encode] for one that does not read,
    /// [Refused::HintedBefore] for another look of the same tracks, [Refused::TooMany] past
    /// [RUN_LOOKS_MAX](crate::describe::RUN_LOOKS_MAX) looks or
    /// [RUN_LOOKS_BYTES_MAX](crate::describe::RUN_LOOKS_BYTES_MAX) bytes, [StoreError::Mux] when it cannot be written.
    pub fn typed_item(&self, item: &TypedItemOwned) -> Result<(), StoreError> {
        self.shared.typed_item(item)
    }

    /// Say where the items of track `track` come from, as name and value `rows` beside its identity: the device a
    /// stream is recorded from, its serial number and firmware ([TrackOrigin](eventfull_core::TrackOrigin)). Given
    /// before or after the track is added; a later origin of the track replaces it. A reader finds it in
    /// [Described::track_origins](crate::describe::Described::track_origins) and the catalogue in
    /// [TrackFacts::origin](crate::TrackFacts::origin).
    pub fn origin(&self, track: TrackId, rows: &[(String, String)]) -> Result<(), StoreError> {
        self.shared.origin(track, rows)
    }

    /// Let time pass for the live log: tracks whose open chunk got old are logged, and the log is written when due.
    /// A live writer calls it at least every half latency while items may be open, also when none come; any thread
    /// may, beside the handles.
    pub fn tick(&self) -> Result<(), StoreError> {
        self.shared.tick()
    }

    /// Seal the open chunk of every track no handle holds (and the backfill run's), so their items and samples go to
    /// the files: a live writer's flush. A handle seals its own track ([EventsWriter::seal], [SeriesWriter::seal]).
    /// The project's mux places chunks of the project file on its own thread: a reader of the pieces reads them once
    /// [ProjectFile::flush](crate::ProjectFile::flush) returns.
    pub fn seal_all(&self) -> Result<(), StoreError> {
        self.shared.seal_parked()
    }

    /// Reopen run `id` of `project` to write on after its close: a [Reopened](eventfull_core::Call::Reopened) entry,
    /// then every track of the run parked under the number it has in the project file ([Self::track_number] finds it
    /// by id). An events track goes on at its next ordinal. A series takes no sample until told when the next one is
    /// ([SeriesWriter::gap], [SeriesWriter::continue_grid]). A late item goes to the backfill run the run had, taken
    /// again. Refused while a writer writes the run ([RunRefused::Writing](crate::RunRefused::Writing)). In a
    /// memory project the run goes on after what its bound still holds of it.
    pub fn reopen_in(project: &crate::ProjectFile, id: RunId, options: RunOptions) -> Result<Self, StoreError> {
        let verdicts = project.inner().path().map_or_else(VerdictTable::new, VerdictTable::of_project);
        Self::reopen_noted_in(project, id, options, verdicts)
    }

    /// [Self::reopen_in] for a store, its chunks' verdicts kept in the store's `verdicts`.
    pub(crate) fn reopen_noted_in(
        project: &crate::ProjectFile,
        id: RunId,
        options: RunOptions,
        verdicts: Arc<VerdictTable>,
    ) -> Result<Self, StoreError> {
        check_options(&options)?;
        let shared = crate::project::resume::reopen(project.inner(), id, options, verdicts)?;
        Ok(Self { shared })
    }

    /// Seal everything and close every chain as `how` says. The writer refuses every call after.
    ///
    /// [CloseAs::Closed] is refused with [Refused::TrackHeld] while a handle is out, and nothing changes: drop the
    /// handles and call again, or close [CloseAs::Aborted]. A run that a keep rule stopped ([Refused::StoppedForJudge]) is
    /// aborted either way, with that as the reason. Aborted, handles still out keep only what they sealed (a
    /// series with a chain of its own leaves it unclosed) and refuse every later call with [Refused::Closed].
    ///
    /// A track that fails to seal keeps no other, nor the run, from closing: the run is closed without what that
    /// track had not sealed, and its error is given.
    pub fn close(&mut self, how: CloseAs<'_>) -> Result<RunClosed, StoreError> {
        self.shared.end(how.into())
    }

    /// [Self::close] as `how` says, a recovery's ending too: what the closed run is, with the first failure of a
    /// track. An error alone says that the run is not closed.
    pub(crate) fn end_whole(&mut self, how: Ending<'_>) -> Result<(RunClosed, Option<StoreError>), StoreError> {
        self.shared.end_whole(how)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::describe::track_def_id;
    use crate::livelog::{LiveClock, LiveLog};
    use crate::{ReadMode, RunRefused};
    use eventfull_core::{EventsDef, ProducerOwned};
    use eventfull_time::{ClockKey, ClockOrigin, Rate};
    use exact_units::Magnitude;
    use shrink_wrap::prelude::UNib32;
    use ww_tape::DimensionOwned;
    use ww_version::{FullVersionOwned, VersionOwned};

    /// A track that was to be in pieces of its own when a spill came between goes into the file as it is added.
    #[test]
    fn a_track_added_after_a_spill_passed_over_it_moves_too() {
        let root = tempfile::tempdir().expect("scratch");
        let bound = crate::MemoryBound::keeping(1 << 30, 1 << 29);
        let store = crate::Store::memory(crate::StoreOptions::deterministic(), bound).expect("memory");
        let options = crate::RunOptions::deterministic();
        let (w, _track) = crate::store::tests::live_writer_in(&store, options, crate::EventsChain::Shared);
        store.spill(&root.path().join("p.wwt")).expect("moved");
        let def = crate::store::tests::instants_track(2, "late");
        let shared = &w.writer.shared;
        assert!(!shared.takes_pieces().expect("a memory project"), "asked now, it goes to the shared chain");
        drop(shared.add_pieces_track(&def, None, Sends::Unordered).expect("added"));
        assert!(!store.project().inner().has_own_chains(), "none is left in memory");
    }

    fn record() -> RunRecordOwned {
        RunRecordOwned {
            producer: ProducerOwned {
                id: "test".into(),
                version: FullVersionOwned::new("eventfull_store".into(), VersionOwned::new(0, 10, 1)),
                git_sha: String::new(),
            },
            settings: None,
            inputs: vec![],
            covers: None,
            application: None,
            aliases: Vec::new(),
            covers_parts: Vec::new(),
        }
    }

    fn track() -> TrackDefOwned {
        TrackDefOwned {
            number: ww_tape::TrackNum::new(1),
            key: ww_tape::track_key(0xabc, &[ww_tape::Segment::Name("rx")]),
            clock: ww_tape::ClockNum::new(1),
            dimensions: vec![DimensionOwned { name: "input".into(), value: "a".into() }],
            items: ww_tape::ItemsOwned::WireWeaver {
                api: FullVersionOwned::new("test_api".into(), VersionOwned::new(1, 0, 0)),
                bundle: vec![],
                path: vec![UNib32(1)],
                keys: vec![],
                item: None,
                wire: Some(ww_tape::WireVersion::new(1, 0)),
            },
            label: "rx".into(),
            repeat: ww_tape::TrackRepeat::Stream,
            kind: ww_tape::TrackKindOwned::Events(EventsDef::INSTANTS),
            owner: [0; 32],
            relations: Vec::new(),
            defined_twice: false,
        }
    }

    /// A run of `run` begun in `project`, the backfill run of `of` when given.
    fn begin(project: &crate::ProjectFile, run: &RunRecordOwned, o: RunOptions, of: Option<RunId>) -> RunWriter {
        let note = of.map(|of| StoreNote::Backfill { of });
        let mut w = RunWriter::begin_project(project.inner(), run, o, note, VerdictTable::new()).expect("begin");
        let clock =
            Clock::with_tick_resolution(ClockKey(1), ClockOrigin::Boot, Rate::new(Magnitude::pow10(9)), "host".into()).expect("a clock");
        w.add_clock(&clock).expect("clock");
        w
    }

    /// Logged items in no chunk, more than a reader keeps: no writer leaves as many open. An opening names them and their
    /// track, and no writer gives their numbers to others.
    #[test]
    fn too_many_logged_items_in_no_chunk_are_told_and_keep_their_numbers() {
        let dir = tempfile::tempdir().expect("scratch");
        let path = dir.path().join("p.wwt");
        let options = crate::ProjectOptions::deterministic();
        let project = crate::ProjectFile::create(&path, options.clone()).expect("created");
        let live_log = LiveLog { clock: LiveClock::Manual(Arc::default()), ..LiveLog::default() };
        let logged = RunOptions { live_log: Some(live_log), ..RunOptions::deterministic() };
        let mut w = begin(&project, &record(), logged, None);
        w.add_events_track(&track()).expect("a track");
        let items = i64::try_from(crate::livelog::LOG_ITEMS_MAX).expect("few") + 5;
        let log = w.shared.log_at().expect("logged");
        for start in 0..items {
            log.lock().item(EventsDef::INSTANTS, 1, 1, (start, start, 0, &[]), &[]).expect("an item");
        }
        w.shared.core().write_log(&log).expect("written");
        project.flush().expect("flushed");
        let stopped = dir.path().join("stopped.wwt");
        std::fs::copy(&path, &stopped).expect("copied");

        let run = w.id();
        let number = {
            let r = crate::RunReader::open(&stopped, run, ReadMode::Prefix).expect("the run opens");
            r.events.described().track_by_id(track_def_id(&track())).expect("the track").number.get()
        };
        let lost = crate::LostLog {
            track: number,
            items: items.unsigned_abs(),
            first: 0,
            last: items - 1,
        };
        let is_told = |why: &StoreError| matches!(why, StoreError::Runs(RunRefused::LoggedItemsLost { lost: l, .. }) if *l == lost);
        let recovered = crate::ProjectFile::open(&stopped, options).expect("opened");
        let holes = recovered.holes();
        assert!(holes.iter().any(|h| h.run == run && is_told(&h.why)), "{holes:?}");
        match RunWriter::reopen_in(&recovered, run, RunOptions::deterministic()) {
            Err(why) => assert!(is_told(&why), "{why:?}"),
            Ok(_) => panic!("opened again over them"),
        }
        assert!(
            recovered.state().runs.get(&run).is_some_and(eventfull_core::RunState::is_closed),
            "refused before its entry"
        );
    }

    /// The definition of a stream file's track that the project's writer refuses is left out: an opening needs it for speed
    /// alone. A writer that is gone is an error.
    #[test]
    fn a_refused_definition_of_a_stream_track_fails_no_close() {
        let dir = tempfile::tempdir().expect("scratch");
        let project = crate::ProjectFile::create(&dir.path().join("p.wwt"), crate::ProjectOptions::deterministic()).expect("created");
        let w = begin(&project, &record(), RunOptions::deterministic(), None);
        assert!(project.inner().states_owned_clocks(), "else nothing is defined");
        let rate = Rate::new(Magnitude::pow10(9));
        let clock = Clock::with_tick_resolution(ClockKey(1), ClockOrigin::Boot, rate, "host".into()).expect("a clock");
        let clock = crate::describe::clock_to_tape(1, &clock);
        let mut refused = track();
        // out of the order of their names
        refused.dimensions.insert(0, DimensionOwned { name: "z".into(), value: "a".into() });
        let defs = [(refused, clock)];
        w.shared.core().project.define_streams(&defs).expect("passed over");
        project.close().expect("closed");
        w.shared.core().project.define_streams(&defs).expect_err("the writer is gone");
    }

    /// A closed run of `run` in `project` holding `starts`; its id.
    fn write(project: &crate::ProjectFile, run: &RunRecordOwned, starts: &[i64]) -> RunId {
        let mut o = RunOptions::deterministic();
        o.embed_bundles = false;
        let mut w = begin(project, run, o, None);
        let mut h = w.add_events_track(&track()).expect("track");
        for s in starts {
            h.push(Tick(*s), Tick(*s), 0, b"x").expect("push");
        }
        drop(h);
        let id = w.id();
        w.close(CloseAs::Closed).expect("close");
        id
    }

    /// A backfill run's track whose chunks overlap fails its chunk directory once: the failure is kept for the
    /// reader's later reads, not found again, and each chunk still has its verdict cell (CORE-79).
    #[test]
    fn a_failed_directory_is_kept() {
        let root = tempfile::tempdir().expect("scratch");
        let path = root.path().join("p.wwt");
        let project = crate::ProjectFile::create(&path, crate::ProjectOptions::deterministic()).expect("project");
        let main = write(&project, &record(), &[0]);
        let mut o = RunOptions::deterministic();
        o.chunk_items = 1;
        o.window = 0;
        let rec = backfill_run(&record(), main);
        let mut w = begin(&project, &rec, o, Some(main));
        let mut h = w.add_events_track(&track()).expect("track");
        for s in [100, 0, 50, 10] {
            h.push(Tick(s), Tick(s), 0, b"x").expect("push");
        }
        drop(h);
        let backfill = w.id();
        w.close(CloseAs::Closed).expect("close");
        drop(w);
        project.close().expect("close the project");
        let r = crate::RunReader::open(&path, backfill, crate::ReadMode::Prefix).expect("open");
        let id = crate::describe::track_def_id(&track());
        for _ in 0..2 {
            let e = r.events.event_reads(id).expect_err("chunks overlap");
            assert!(matches!(e, StoreError::Refused(Refused::UnorderedTrack { .. })), "{e:?}");
        }
        assert!(
            Arc::ptr_eq(&r.events.directory_kept(id).unwrap(), &r.events.directory_kept(id).unwrap()),
            "made once"
        );
        assert_eq!(r.events.items(id, None).expect("items").items.len(), 4);
        let cells = r
            .events
            .directory_kept(id)
            .unwrap()
            .verdicts()
            .cells_of(r.events.chunks(id).unwrap().iter().map(|c| c.first_item));
        assert_eq!(cells, (0..4).collect::<Vec<u32>>(), "every chunk has its cell, in order of first item");
    }
}
