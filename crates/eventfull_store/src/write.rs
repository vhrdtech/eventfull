//! [RunWriter]: one producer run written as a run folder, by a write handle per track.
//!
//! The run writer adds clocks, maps and tracks and hands out a handle per track: an [EventsWriter] for an events
//! track, a [SeriesWriter] for a series. Each handle owns its track's open chunk and is used from its own thread, so
//! worker threads write their tracks at the same time. A handle dropped goes back to the run
//! ([RunWriter::events], [RunWriter::series] take it again); the run finishes once every handle is back.
//!
//! The event and span tracks and every series without a chain of its own go into one chain of tape pieces, the
//! shared chain `events/<seq>.wwt`. A series whose declared rate reaches [RunOptions::own_chain_bytes_per_s] (or
//! that asks for it, [SeriesChain]) gets a chain of its own, `<track id>/<seq>.wwt`, whose chunk payloads are aligned
//! to 4 KiB. Each piece starts with a piece head and its chain's whole describe set (producer, bundles, clocks, maps,
//! the chain's tracks, run record, manifest), holds sealed chunks with their summaries, and ends with ww_tape's final
//! index, finish block and tail. Between piece heads a chain writes only what was added to the describe records since
//! it last wrote: a track added to a run of 10 000 costs its own definition, not the set again.
//!
//! Locks. The shared chain, the describe records, the item trees and the summaries of shared series are behind one
//! lock, taken for a seal: the chunk is encoded before it, and in it written with its summaries. A track's open chunk
//! is behind its own short lock ([LiveTrack](crate::LiveTrack)), the one lock a reader waits for. A series with its
//! own chain takes the shared lock only when the describe records changed. The live log's waiting records are behind a
//! leaf lock, taken inside a track's lock (a logged item goes in with the item) and inside the shared one (written
//! before a chunk); nothing else is taken while it is held. The backfill run is made under its slot's lock, which
//! takes the shared lock to copy the clocks. With the live log on, a push that finds the log due writes it under the
//! shared lock, so it may wait behind another track's seal or cut; without it, a push takes the shared lock only to
//! seal its own chunk.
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
//! or a change of scale. Each chunk's head carries its grid, so a chunk reads alone. A piece is cut before a chunk by [RunOptions::cut]. Each piece
//! carries the summaries of its own items, so a piece reads alone and a chain whose first pieces were deleted keeps its
//! summaries.
//!
//! A run kept in memory ([RunWriter::create_in_memory]) has no folder, writer lock or verdict files: its one chain,
//! every series in it, is pieces in memory, cut by bytes, and once they hold more than its [MemoryBound] its oldest
//! pieces are dropped, counted in [RunWriter::memory_held]. A reader in the process reads it through
//! [RunWriter::memory_chain]. Late items are refused there: such a run has no backfill run.
//!
//! In deterministic mode ([RunOptions::deterministic]) the same calls in the same order give the same bytes: the
//! nonce is 0, chunks and pieces are cut by counts and bytes only, tracks are sealed in order of number at the finish.
//! The calls may come from several threads, in turns: the order of the calls fixes the bytes, not the thread making
//! them. Handles written from several threads at once interleave their chunks as the threads run, so their bytes
//! differ from run to run.

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};

use eventfull_core::{
    Actor, ActorId, CallOwned, EntryOwned, InputReadOwned, OpenId, RunId, RunOnly, RunRecordOwned, StoreNote, TrackHints, TrackId,
};
use eventfull_time::{Clock, ClockMap, Tick};
use shrink_wrap::prelude::*;
use ww_tape::{CloseReason, Codec, CutPolicy, IndexPolicy, SyncPolicy, TrackDefOwned};
use ww_tape_summary::{EventTree, SeriesStart};

use crate::chain::{Chain, ClosedPiece, MemoryBound, MemoryHeld};
use crate::describe::{DescribeState, Scope};
use crate::error::{Refused, StoreError, io};
use crate::events::{EventTrack, EventsWriter};
use crate::input::{InputOptions, InputReader, InputRefused, InputSource, LINEAGE_CLOCK, LINEAGE_TRACK, LineageOptions};
use crate::layout::RunDir;
use crate::live::{LiveRun, LogAt, MemoryHome, PieceHome, PieceLoc};
use crate::livelog::{LIVE_LOG_TRACK, LiveLog, LogWriter};
use crate::project::run::{Sends, TrackOut};
use crate::recover::writer_lock;
use crate::series::AnySummaries;
use crate::series_writer::{SeriesTrack, SeriesWriter};
use crate::sink::Sinks;
use crate::sources::MemoryChain;
use crate::sync::Guarded;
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
/// Default of [RunOptions::own_chain_bytes_per_s]: a series that fills a default chunk within a second.
pub const OWN_CHAIN_BYTES_PER_S_DEFAULT: u64 = 1 << 20;
/// Default of [RunOptions::own_chains_max].
pub const OWN_CHAINS_MAX_DEFAULT: u32 = 128;
/// Default of [RunOptions::summary_block_bytes]: 64 KiB.
///
/// That is about 260 nodes of a three-channel series with every statistic. A run being written has up to a block's
/// nodes of each level not in a block yet, read from the level below: larger blocks make that tail longer.
pub const SUMMARY_BLOCK_BYTES_DEFAULT: u32 = 64 << 10;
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
    /// API bundles of the item types, as (hash, bytes), written with `eventfull_core`'s own.
    pub bundles: Vec<(Vec<u8>, Vec<u8>)>,
    /// Write the bundles into every piece's describe set; without them a reader looks the types up by hash.
    pub embed_bundles: bool,
    /// Log slow tracks' open items (time-storage Q44); None writes items only as chunks are sealed.
    pub live_log: Option<LiveLog>,
    /// Bytes per second of sample values from which a series gets a chain of its own ([SeriesChain::Auto]): its
    /// declared rate (clock rate over period) times its frame's bytes.
    pub own_chain_bytes_per_s: u64,
    /// Most series with a chain of their own: each keeps a file and its buffers open while written.
    pub own_chains_max: u32,
    /// Bytes a series' summary block holds at most, at most [SUMMARY_BLOCK_BYTES_MAX]. Each block is an entry of
    /// its piece's index, which every open of the chain reads: larger blocks, fewer entries. A run in memory takes at
    /// most a sixteenth of its pieces.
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
}

/// Where a writer takes the wall time of what it records: nanoseconds since the Unix epoch.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WallClock {
    /// The system clock ([system_wall_ns](crate::store::system_wall_ns)).
    System,
    /// Always this value: 0 in deterministic mode, so the same calls write the same bytes.
    Fixed(i64),
}

impl WallClock {
    /// The wall time now.
    pub fn now(self) -> Tick {
        match self {
            Self::System => Tick(crate::store::system_wall_ns()),
            Self::Fixed(ns) => Tick(ns),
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
            own_chain_bytes_per_s: OWN_CHAIN_BYTES_PER_S_DEFAULT,
            own_chains_max: OWN_CHAINS_MAX_DEFAULT,
            summary_block_bytes: SUMMARY_BLOCK_BYTES_DEFAULT,
            lineage: Some(LineageOptions::deterministic()),
            actor: Actor { id: ActorId(0), session: 0 },
            open: OpenId(0),
            wall: WallClock::Fixed(0),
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
}

/// Which chain a series track's chunks go to.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum SeriesChain {
    /// Its own chain when its declared rate reaches [RunOptions::own_chain_bytes_per_s], else the shared one.
    #[default]
    Auto,
    /// A chain of its own: aligned chunks read in place, one more open file while written.
    Own,
    /// The shared chain, with the events tracks and the other slow series.
    Shared,
}

/// 64 bits no other writer is likely to pick: std's per-process random hash keys over the time and process id.
pub(crate) fn unique_nonce() -> u64 {
    use std::hash::{BuildHasher, Hasher};
    let mut h = std::collections::hash_map::RandomState::new().build_hasher();
    h.write_u128(std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_nanos()));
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

/// Refused for a reorder window above [REORDER_WINDOW_MAX] or summary blocks above [SUMMARY_BLOCK_BYTES_MAX].
fn check_options(options: &RunOptions) -> Result<(), StoreError> {
    check_window(options.window)?;
    let bytes = options.summary_block_bytes;
    if bytes > SUMMARY_BLOCK_BYTES_MAX {
        return Err(StoreError::Refused(Refused::SummaryBlockAboveMax { bytes, max: SUMMARY_BLOCK_BYTES_MAX }));
    }
    if let Some(l) = options.lineage.as_ref() {
        l.check()?;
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
/// It is the first 16 bytes of SHA-256 over the record's shrink_wrap bytes. `None` when the record doesn't encode.
pub fn run_id(record: &RunRecordOwned, nonce: u64) -> Option<RunId> {
    use sha2::Digest;
    let bytes = record.to_ww_bytes_owned().ok()?;
    let digest = sha2::Sha256::digest(&bytes);
    let record = digest.get(..16)?.try_into().ok()?;
    Some(RunId { record, nonce })
}

/// The id of a run the store writes from `record` with its `note` and `nonce`.
///
/// It is the first 16 bytes of SHA-256 over the record's shrink_wrap bytes, then the note's. A producer's run of any
/// record hashes the record alone, so the two never meet. `None` when the record or the note doesn't encode.
pub fn run_id_noted(record: &RunRecordOwned, nonce: u64, note: &StoreNote) -> Option<RunId> {
    use sha2::Digest;
    let mut h = sha2::Sha256::new();
    h.update(record.to_ww_bytes_owned().ok()?);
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
    /// The run's folder; None for a run kept in memory.
    pub dir: Option<RunDir>,
    /// Why its chains closed, as [CloseAs] said.
    pub close: CloseReason,
    /// The pieces of the shared chain (events tracks and series without a chain of their own), in order.
    pub events: Vec<ClosedPiece>,
    /// The pieces of each series chain of its own, in order, by track id.
    pub series: BTreeMap<TrackId, Vec<ClosedPiece>>,
    /// The run late items went to, when there were any.
    pub backfill: Option<Box<Self>>,
    /// Items that came late, by track id: tracks with any, over the writer's life (kept in memory only, so a recovered
    /// run has none).
    pub late_items: BTreeMap<TrackId, u64>,
    /// Items that came late to a run kept in memory and were refused ([Refused::LateInMemory]), by track id: tracks
    /// with any.
    pub refused_late_items: BTreeMap<TrackId, u64>,
}

/// The summaries of a series in the shared chain, kept under its lock so a cut ends them in their piece.
pub(crate) struct SharedSeries {
    pub summaries: Box<dyn AnySummaries>,
    /// Where the summaries start again after a cut: the track's next chunk, on its current grid
    pub next: SeriesStart,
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

/// What the shared lock guards: the shared chain and everything a seal or a cut of it touches.
pub(crate) struct Core {
    pub describe: DescribeState,
    /// Clocks and maps in the order added, for a backfill run
    pub clocks: Vec<Clock>,
    pub maps: Vec<ClockMap>,
    pub chain: Chain,
    /// The shared chain's current piece, as sealed chunks name it
    pub piece: Arc<PieceLoc>,
    /// Item trees of the current piece, made at a track's first chunk in it
    pub trees: BTreeMap<u32, EventTree>,
    /// Series in the shared chain, by number
    pub series: BTreeMap<u32, SharedSeries>,
    /// Identity ids of every track
    pub ids: BTreeSet<u64>,
    /// Series with a chain of their own
    pub own_chains: u32,
    /// The item in force of each state events track, by number, as (tick, payload): put again in each new piece
    pub states: BTreeMap<u32, (i64, Vec<u8>)>,
    /// The inputs opened, in order
    pub inputs: Vec<Arc<Mutex<crate::input::InputState>>>,
    /// The lineage track, from the first input opened with the lineage kept
    pub lineage: Option<crate::input::LineageCore>,
    /// The run's own lineage track is being added: its number and its clock's key are the store's
    pub adding_lineage: bool,
    /// The run record each track's relation values point into, by track number
    pub targets: Vec<(u32, [u8; crate::read::TARGET_RUN_LEN])>,
    /// The run's place in a project file, for a run written into one: its chunks go there, not to `chain`
    pub project: Option<crate::project::run::ProjectRun>,
}

impl Core {
    /// Take what the run added to the describe state into the shared chain's definitions, and put the run's typed
    /// items it has not put in its current piece.
    pub fn flush_describe(&mut self) -> Result<(), StoreError> {
        if let Some(p) = self.project.as_mut() {
            // a project run's definitions went to the mux as added; its items go again whole
            return p.put_items(&self.describe.whole_items(Scope::Events)?);
        }
        if !self.chain.describe_due(self.describe.len()) {
            return Ok(());
        }
        self.make_room(None)?;
        self.chain.sync(&self.describe)
    }

    /// Cut when the piece is full or may have no room for the puts of a write of track `track` (or of none): every
    /// cut of the shared chain is [Self::cut].
    pub fn make_room(&mut self, track: Option<u32>) -> Result<(), StoreError> {
        if self.chain.cut_due(track, self.describe.len()) {
            self.cut()?;
        }
        Ok(())
    }

    /// Write the live log's waiting records, the definitions taken first: a reader knows a track before its items.
    pub fn write_log(&mut self, log: &LogAt<'_>) -> Result<(), StoreError> {
        let mut taken = log.lock().take(log.now);
        if let Some(p) = self.project.as_mut() {
            p.write_log(&mut taken, log.now)?;
        } else {
            if taken.bytes() > 0 {
                self.make_room(None)?;
                self.flush_describe()?;
            }
            taken.flush(&mut self.chain.out()?, log.now)?;
        }
        // under the shared lock: logs are written in the order taken
        log.live.log_written_to(taken.pushed());
        Ok(())
    }

    /// Everything before a chunk of track `track` in the shared chain: the live log, a cut when due, the definitions.
    pub fn before_chunk(&mut self, shared: &Shared, track: u32) -> Result<(), StoreError> {
        if self.chain.is_closed() {
            return Err(StoreError::Refused(Refused::Closed));
        }
        self.make_room(Some(track))?;
        if let Some(log) = shared.log_at() {
            self.write_log(&log)?;
        }
        self.flush_describe()
    }

    /// Write a checkpoint of every input with something new, into the lineage track: room for them made by the caller.
    pub(crate) fn write_checkpoints(&mut self, at_finish: bool) -> Result<(), StoreError> {
        let Some(mut lineage) = self.lineage.take() else { return Ok(()) };
        let inputs = std::mem::take(&mut self.inputs);
        let written = lineage.write(self, &inputs, at_finish);
        self.inputs = inputs;
        self.lineage = Some(lineage);
        written
    }

    /// End every item tree and the summaries of every shared series in the current piece.
    fn end_summaries(&mut self) -> Result<(), StoreError> {
        let mut out = self.chain.out()?;
        for (_, mut tree) in std::mem::take(&mut self.trees) {
            tree.finish().map_err(|e| StoreError::Codec(crate::CodecError::Summary(e)))?;
            for b in tree.take_blocks() {
                out.defer_block(b)?;
            }
        }
        for s in self.series.values_mut() {
            s.summaries.restart(&mut out, None)?;
        }
        Ok(())
    }

    /// End the shared chain's current piece and start the next with the run's typed items, its summaries started
    /// again.
    pub(crate) fn cut(&mut self) -> Result<(), StoreError> {
        // the piece ends with the lineage of what it holds
        self.write_checkpoints(false)?;
        self.end_summaries()?;
        self.chain.cut()?;
        self.chain.sync(&self.describe)?;
        self.piece = Arc::new(PieceLoc { seq: self.chain.seq(), ..PieceLoc::clone(&self.piece) });
        let mut out = self.chain.out()?;
        for s in self.series.values_mut() {
            s.summaries.restart(&mut out, Some(s.next))?;
        }
        for (track, (ticks, item)) in &self.states {
            out.put(*track, *ticks, item)?;
        }
        Ok(())
    }

    /// For a run in a project: define track `def`, identity `id`, just added to the describe state, in the project
    /// file, put the run's describe items again, and give where the track's items go as `sends` says. None for a run
    /// in a folder or in memory.
    pub(crate) fn add_to_project(&mut self, def: &TrackDefOwned, id: u64, sends: Sends) -> Result<Option<TrackOut>, StoreError> {
        let Some(p) = self.project.as_mut() else { return Ok(None) };
        let items = self.describe.whole_items(Scope::Events)?;
        let out = p.add_track(def, id, sends)?;
        p.put_items(&items)?;
        Ok(Some(out))
    }

    /// Put `item` at `ticks` as the item in force of state events track `track` from then on. The item in force
    /// pushed again changes nothing: the state keeps the tick it has in the files. Whether it put the item.
    pub fn put_state(&mut self, shared: &Shared, track: u32, ticks: i64, item: &[u8]) -> Result<bool, StoreError> {
        if self.states.get(&track).is_some_and(|(_, current)| current.as_slice() == item) {
            return Ok(false);
        }
        self.before_chunk(shared, track)?;
        self.chain.out()?.put(track, ticks, item)?;
        self.states.insert(track, (ticks, item.to_vec()));
        Ok(true)
    }
}

/// A track's writer while no handle holds it.
pub(crate) enum Parked {
    Events(Box<EventTrack>),
    Series(Box<SeriesTrack>),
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
    /// The run's folder; None for a run kept in memory
    pub dir: Option<RunDir>,
    /// Where the run's pieces go
    pub sinks: Sinks,
    pub options: RunOptions,
    run: RunRecordOwned,
    /// A backfill run: its tracks take items in any order, their chunks may overlap
    pub unordered: bool,
    /// What readers in this process see
    pub live: Arc<LiveRun>,
    core: Mutex<Core>,
    /// Live log records not written yet: a leaf lock
    log: Mutex<LogWriter>,
    /// [DescribeState::len], read by series chains of their own without the shared lock
    pub describe_len: AtomicUsize,
    /// Where late items go, made with the first one
    backfill: Mutex<Option<Arc<Self>>>,
    /// Each track's slot, by number: its writer while no handle holds it
    parked: Mutex<BTreeMap<u32, Slot>>,
    /// The run's writer closed it: a handle still out refuses every call
    pub closed: AtomicBool,
    /// The run's writer lock ([writer_lock]), held until the close; None in memory
    lock: Mutex<Option<crate::recover::WriterLock>>,
}

impl Shared {
    /// The run in `dir` written with `core` from here on, holding its writer lock `lock`, seen by readers in this
    /// process through `live`.
    #[expect(
        clippy::too_many_arguments,
        reason = "each is a part of the writer made before it, by its two makers"
    )]
    pub(crate) fn new(
        (id, dir): (RunId, Option<RunDir>),
        sinks: Sinks,
        options: RunOptions,
        run: RunRecordOwned,
        unordered: bool,
        core: Core,
        lock: Option<crate::recover::WriterLock>,
        live: Arc<LiveRun>,
    ) -> Self {
        Self {
            live,
            id,
            dir,
            sinks,
            options,
            run,
            unordered,
            describe_len: AtomicUsize::new(core.describe.len()),
            core: Mutex::new(core),
            log: Mutex::default(),
            backfill: Mutex::default(),
            parked: Mutex::default(),
            closed: AtomicBool::new(false),
            lock: Mutex::new(lock),
        }
    }

    /// The producer the run's pieces name.
    pub fn producer(&self) -> &str {
        &self.run.producer.id
    }

    pub fn core(&self) -> CoreGuard<'_> {
        let guard = self.core.held("a writer that panicked holding the shared chain leaves it in no state to trust");
        CoreGuard { guard: Some(guard), live: &self.live }
    }

    /// The describe records added from `from` on, into `out`, and how many additions there are now.
    pub(crate) fn describe_since(&self, from: usize, out: &mut Vec<Vec<u8>>) -> Result<usize, StoreError> {
        let core = self.core();
        core.describe.records_since(from, out)?;
        Ok(core.describe.len())
    }

    /// `shared` behind its [Arc], its live run reading the definitions from it.
    pub(crate) fn into_arc(shared: Self) -> Arc<Self> {
        let shared = Arc::new(shared);
        shared.live.describe_from(Arc::downgrade(&shared));
        shared
    }

    /// Track `number`'s slot; the map's lock is released before the slot is locked.
    fn slot(&self, number: u32) -> Slot {
        let mut map = self.parked.held("no panic holds the slot map");
        Arc::clone(map.entry(number).or_default())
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

    /// Write a checkpoint of every input with something new, the piece cut first when due.
    pub fn checkpoint(&self) -> Result<(), StoreError> {
        let mut core = self.core();
        if core.lineage.is_none() {
            return Ok(());
        }
        if core.project.is_some() {
            if let Some(log) = self.log_at() {
                core.write_log(&log)?;
            }
        } else {
            core.before_chunk(self, LINEAGE_TRACK)?;
        }
        core.write_checkpoints(false)
    }

    /// Track `number`'s writer goes back to the run.
    pub fn park(&self, number: u32, t: Parked) {
        *lock_slot(&self.slot(number)) = Some(t);
    }

    /// The backfill run, made now when there is none. A backfill run has none: its tracks take every item.
    pub fn backfill(&self) -> Result<Arc<Self>, StoreError> {
        assert!(!self.unordered, "a backfill run takes late items itself, it gets no backfill run");
        let mut slot = self.backfill.held("no panic holds the backfill slot");
        if let Some(b) = slot.as_ref() {
            return Ok(Arc::clone(b));
        }
        let project = self.core().project.as_ref().map(|p| Arc::clone(p.project()));
        if let Some(project) = project {
            let run = backfill_run(&self.run, self.id);
            let note = Some(StoreNote::Backfill { of: self.id });
            // the nonce of the run, also when reopened by a session with options of its own
            let options = RunOptions { nonce: self.id.nonce, ..self.options.clone() };
            let b = RunWriter::begin_project(&project, &run, options, note)?;
            return self.take_backfill(&mut slot, b);
        }
        let Some(dir) = self.dir.as_ref() else {
            return Err(StoreError::Refused(Refused::LateInMemory));
        };
        let run = backfill_run(&self.run, self.id);
        let root = dir.path().parent().expect("a run folder is under its root").to_path_buf();
        let note = Some(StoreNote::Backfill { of: self.id });
        let verdicts = Arc::clone(self.live.verdicts());
        // the nonce of the run, also when reopened by a session with options of its own
        let options = RunOptions { nonce: self.id.nonce, ..self.options.clone() };
        let b = match RunWriter::create_at(&self.sinks, &root, &run, options.clone(), note, Arc::clone(&verdicts)) {
            // a reopened run's backfill run from before: taken again, with the clocks and maps it holds
            Err(StoreError::Refused(Refused::Exists)) => {
                let id = run_id(&run, self.id.nonce).expect("encoded by the create");
                let dir = RunDir::new(&root, id);
                RunWriter {
                    shared: crate::recover::reopen(&self.sinks, &dir, options, verdicts)?,
                }
            }
            made => made?,
        };
        self.take_backfill(&mut slot, b)
    }

    /// Give backfill run `b` this run's clocks and maps it lacks, and keep it in `slot`.
    fn take_backfill(&self, slot: &mut Option<Arc<Self>>, b: RunWriter) -> Result<Arc<Self>, StoreError> {
        let (clocks, maps) = {
            let core = self.core();
            (core.clocks.clone(), core.maps.clone())
        };
        let ready = (|| {
            let (held_clocks, held_maps) = {
                let core = b.shared.core();
                (core.clocks.clone(), core.maps.clone())
            };
            for c in clocks.iter().filter(|c| !held_clocks.contains(c)) {
                b.shared.add_clock(c)?;
            }
            for m in maps.iter().filter(|m| !held_maps.contains(m)) {
                b.shared.add_map(m)?;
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

    /// Add a clock to this run and to its backfill runs; returns its number. The backfill slot is held
    /// throughout, so a backfill run made meanwhile gets the clock once.
    pub(crate) fn add_clock(&self, clock: &Clock) -> Result<u32, StoreError> {
        let slot = self.backfill.held("no panic holds the backfill slot");
        let n = {
            let mut core = self.core();
            let n = core.describe.add_clock(clock)?;
            if let Some(p) = core.project.as_mut() {
                p.add_clock(&crate::describe::clock_to_tape(n, clock))?;
            }
            core.clocks.push(clock.clone());
            self.describe_len.store(core.describe.len(), Ordering::Release);
            n
        };
        if let Some(b) = slot.as_ref() {
            b.add_clock(clock)?;
        }
        Ok(n)
    }

    /// Add a map to this run and to its backfill runs, as [Self::add_clock].
    fn add_map(&self, map: &ClockMap) -> Result<(), StoreError> {
        let slot = self.backfill.held("no panic holds the backfill slot");
        {
            let mut core = self.core();
            let held = core.describe.add_map(map)?;
            if let Some(p) = core.project.as_ref() {
                p.add_map(&held)?;
            }
            core.maps.push(map.clone());
            self.describe_len.store(core.describe.len(), Ordering::Release);
        }
        if let Some(b) = slot.as_ref() {
            b.add_map(map)?;
        }
        Ok(())
    }

    /// The backfill run, when there is one.
    fn backfill_now(&self) -> Option<Arc<Self>> {
        self.backfill.held("no panic holds the backfill slot").clone()
    }

    /// Refused when track `def` can't be added: its number or identity taken, its definition refused.
    pub fn check_track(&self, def: &TrackDefOwned) -> Result<u64, StoreError> {
        let id = crate::describe::track_def_id(def).0;
        let core = self.core();
        if core.ids.contains(&id) || [LIVE_LOG_TRACK, LINEAGE_TRACK, crate::facts::FACT_TRACK].contains(&def.number.get()) {
            return Err(StoreError::Refused(Refused::TrackNumberTaken { number: def.number.get() }));
        }
        core.describe.check_track(def)?;
        Ok(id)
    }

    /// Add track `def` to the describe records, held by the chain `scope` names, with `note`; nothing is added when
    /// it is refused. Under the shared lock `core`, so the caller writes its first records in the same step.
    pub fn add_track(&self, core: &mut Core, def: &TrackDefOwned, scope: Scope, note: Option<StoreNote>) -> Result<u64, StoreError> {
        let id = crate::describe::track_def_id(def).0;
        let reserved = [LIVE_LOG_TRACK, crate::facts::FACT_TRACK].contains(&def.number.get())
            || (def.number.get() == LINEAGE_TRACK && !core.adding_lineage);
        if core.ids.contains(&id) || reserved {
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
        core.describe.add_track(def, scope, note)?;
        core.targets.extend(targets.into_iter().map(|t| (def.number.get(), t)));
        core.ids.insert(id);
        self.describe_len.store(core.describe.len(), Ordering::Release);
        Ok(id)
    }

    /// Keep the producer's `hints` for track `track`, written with its definition when it is added; refused for a
    /// track added or given hints before. Its backfill run's copy of the track takes them too.
    pub fn hint(&self, track: TrackId, hints: TrackHints) -> Result<(), StoreError> {
        self.check_open()?;
        let mut core = self.core();
        if core.ids.contains(&track.0) {
            return Err(StoreError::Refused(Refused::HintAfterAdd { id: track }));
        }
        core.describe.add_hints(track, hints)
    }

    /// The producer's hints for track `track`, when it gave any.
    pub fn hints(&self, track: TrackId) -> Option<TrackHints> {
        self.core().describe.hints(track)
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

    /// Whether the run has a track numbered `number`.
    pub fn has_track(&self, number: u32) -> bool {
        self.core().describe.has_track(number)
    }

    /// Let time pass for the live log: tracks whose open chunk got old are logged, and the log is written when due.
    fn tick(&self) -> Result<(), StoreError> {
        if let Some(b) = self.backfill_now() {
            b.tick()?;
        }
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
                Some(Parked::Dead) | None => {}
            }
        }
        Ok(())
    }

    /// Park recovered events track `t`: [Self::end] seals it.
    pub(crate) fn park_events(&self, t: EventTrack) {
        self.park(t.number, Parked::Events(Box::new(t)));
    }

    /// Seal everything, write the facts of `how` and close every chain with its reason. [Ending::Closed] is refused
    /// while a handle is out, and nothing changes; else a handle still out is left with what it sealed and refuses
    /// every later call.
    pub(crate) fn end(&self, how: Ending<'_>) -> Result<RunClosed, StoreError> {
        let close = how.close();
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
        // a handle out from here on refuses its next call
        self.closed.store(true, Ordering::Release);
        let backfill = match self.backfill.held("no panic holds the backfill slot").take() {
            Some(b) => Some(Box::new(b.end(how)?)),
            None => None,
        };
        let mut own = Vec::new();
        for slot in slots.values() {
            let taken = lock_slot(slot).take();
            match taken {
                Some(Parked::Events(mut t)) => t.seal_all(self)?,
                Some(Parked::Series(mut t)) => {
                    t.seal(self)?;
                    own.push(t);
                }
                Some(Parked::Dead) | None => {}
            }
        }
        let mut core = self.core();
        if core.project.is_some() {
            if let Some(log) = self.log_at() {
                core.write_log(&log)?;
            }
            core.write_checkpoints(true)?;
        }
        if let Some(p) = core.project.as_ref() {
            let facts = how.facts_of(self.id, &self.options).into_iter().map(|e| e.call).collect();
            p.end(facts)?;
            drop(core);
            let tracks = self.live.tracks();
            let late_items = tracks.iter().map(|t| (t.id, t.late_items())).filter(|(_, n)| *n > 0).collect();
            return Ok(RunClosed {
                id: self.id,
                dir: None,
                close,
                events: Vec::new(),
                series: BTreeMap::new(),
                backfill,
                late_items,
                refused_late_items: BTreeMap::new(),
            });
        }
        // the facts' definitions held before the last cut, so every chain takes them
        core.describe.add_facts()?;
        // the last cut, before the summaries end: what follows fits the piece
        core.chain.close_in_place();
        core.make_room(None)?;
        if core.chain.close_cut_due() {
            core.cut()?;
        }
        core.flush_describe()?;
        if let Some(log) = self.log_at() {
            core.write_log(&log)?;
        }
        if core.lineage.is_some() {
            core.make_room(Some(LINEAGE_TRACK))?;
            core.flush_describe()?;
            core.write_checkpoints(true)?;
        }
        core.end_summaries()?;
        let facts = how.facts_of(self.id, &self.options);
        let c = &mut *core;
        c.chain.sync(&c.describe)?;
        c.chain.declare()?;
        crate::facts::write(&mut c.chain.out()?, &facts)?;
        let mut series = BTreeMap::new();
        for t in own {
            let id = TrackId(t.id);
            if let Some(finished) = t.finish_own(&core.describe, close, &facts)? {
                series.insert(id, finished);
            }
        }
        let chain = std::mem::replace(&mut core.chain, Chain::closed(Scope::Events));
        let events = chain.close(close)?;
        // closed: a writer may take the run again
        drop(self.lock.held("no panic holds the writer lock's slot").take());
        let tracks = self.live.tracks();
        let late_items = tracks.iter().map(|t| (t.id, t.late_items())).filter(|(_, n)| *n > 0).collect();
        let refused_late_items = tracks.iter().map(|t| (t.id, t.refused_late_items())).filter(|(_, n)| *n > 0).collect();
        Ok(RunClosed {
            id: self.id,
            dir: self.dir.clone(),
            close,
            events,
            series,
            backfill,
            late_items,
            refused_late_items,
        })
    }
}

/// Writes one producer run as a run folder, see the [module docs](self).
pub struct RunWriter {
    shared: Arc<Shared>,
}

impl RunWriter {
    /// Start the run of `run` under `root` (which must exist): its folder, the first piece of its shared chain and
    /// the describe set. Refused when the run's folder is there already.
    /// Its chunks' verdicts are kept in the table of the run root `root`, which the root's stores and readers share.
    pub fn create(root: &Path, run: &RunRecordOwned, options: RunOptions) -> Result<Self, StoreError> {
        Self::create_at(&Sinks, root, run, options, None, VerdictTable::of_root(root))
    }

    /// [Self::create] with the store's `note` about the run in its files, its chunks' verdicts in the store's
    /// `verdicts`.
    pub(crate) fn create_in(
        root: &Path,
        run: &RunRecordOwned,
        options: RunOptions,
        note: Option<StoreNote>,
        verdicts: Arc<VerdictTable>,
    ) -> Result<Self, StoreError> {
        Self::create_at(&Sinks, root, run, options, note, verdicts)
    }

    /// The ids of the run of `run` with the store's `note` and of the backfill run it may get: what a store claims
    /// before anything of them is on disk.
    pub(crate) fn ids_of(run: &RunRecordOwned, options: &RunOptions, note: Option<&StoreNote>) -> Result<Vec<RunId>, StoreError> {
        let id = run_id_of(run, options.nonce, note)?;
        let backfill = backfill_run(run, id);
        backfill.to_ww_bytes_owned().map_err(StoreError::Encode)?;
        Ok(vec![id, run_id(&backfill, options.nonce).expect("the record encodes, checked above")])
    }

    /// Make the run of `run` under `root`, with the store's `note` about it (the run it is the backfill run of).
    fn create_at(
        sinks: &Sinks,
        root: &Path,
        run: &RunRecordOwned,
        options: RunOptions,
        note: Option<StoreNote>,
        verdicts: Arc<VerdictTable>,
    ) -> Result<Self, StoreError> {
        check_options(&options)?;
        let id = run_id_of(run, options.nonce, note.as_ref())?;
        let dir = RunDir::new(root, id);
        match std::fs::create_dir(dir.path()) {
            Ok(()) => {}
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => return Err(StoreError::Refused(Refused::Exists)),
            Err(e) => return Err(io("creating the run folder", dir.path())(e)),
        }
        // verdicts of a run of this id that was here before, deleted from outside the store, are not of these bytes
        verdicts.forget(id);
        let made = writer_lock(&dir).and_then(|lock| Self::start_in(sinks, dir.clone(), run, options, note, lock, verdicts));
        if made.is_err() {
            // the folder is this call's own: a later try makes it again
            std::fs::remove_dir_all(dir.path()).ok();
        }
        made
    }

    /// Start the run in its folder `dir`, just made.
    fn start_in(
        sinks: &Sinks,
        dir: RunDir,
        run: &RunRecordOwned,
        options: RunOptions,
        note: Option<StoreNote>,
        lock: crate::recover::WriterLock,
        verdicts: Arc<VerdictTable>,
    ) -> Result<Self, StoreError> {
        let id = dir.id();
        let bundles = options.embed_bundles.then_some(options.bundles.as_slice());
        let unordered = matches!(note, Some(StoreNote::Backfill { .. }));
        let mut describe = DescribeState::new(run, id, bundles, note)?;
        if options.live_log.is_some() {
            describe.add_live_log()?;
        }
        let chain = Chain::create(sinks, &dir.events(), (Scope::Events, &run.producer.id), id, EVENTS_CHAIN, &options)?;
        let piece = Arc::new(PieceLoc {
            run: id,
            chain: EVENTS_CHAIN,
            home: PieceHome::Dir(dir.events()),
            seq: 0,
        });
        let core = Self::core_of(describe, chain, piece)?;
        let live = LiveRun::new(id, verdicts);
        let shared = Shared::new((id, Some(dir)), *sinks, options, run.clone(), unordered, core, Some(lock), live);
        Ok(Self { shared: Shared::into_arc(shared) })
    }

    /// Start the run of `run` in project `project`: its tracks owned by the run in the project file, written through
    /// the project's writing thread, its facts on its own facts track. Late items go to a backfill run in the same
    /// project, the live log and lineage to tracks of its own. A series chain of its own is refused there
    /// ([Refused::NotInProject]).
    pub fn begin_in(project: &crate::ProjectFile, run: &RunRecordOwned, options: RunOptions) -> Result<Self, StoreError> {
        Self::begin_project(project.inner(), run, options, None)
    }

    /// [Self::begin_in] with the store's `note` about the run (the run it is the backfill run of).
    fn begin_project(
        project: &Arc<crate::project::ProjectInner>,
        run: &RunRecordOwned,
        options: RunOptions,
        note: Option<StoreNote>,
    ) -> Result<Self, StoreError> {
        check_options(&options)?;
        let id = run_id_of(run, options.nonce, note.as_ref())?;
        let unordered = matches!(note, Some(StoreNote::Backfill { .. }));
        let mut describe = DescribeState::new(run, id, options.embed_bundles.then_some(options.bundles.as_slice()), note)?;
        let log = options.live_log.is_some().then(|| describe.add_live_log()).transpose()?;
        let items = describe.whole_items(Scope::Events)?;
        let mut p = crate::project::run::ProjectRun::begin(Arc::clone(project), id, &items)?;
        if let Some((clock, track)) = &log {
            p.add_live_log((clock, track))?;
        }
        let live = LiveRun::new(id, VerdictTable::new());
        let piece = Arc::new(PieceLoc {
            run: id,
            chain: EVENTS_CHAIN,
            home: PieceHome::File(project.path.clone()),
            seq: 0,
        });
        let core = Core {
            describe,
            clocks: Vec::new(),
            maps: Vec::new(),
            chain: Chain::closed(Scope::Events),
            piece,
            trees: BTreeMap::new(),
            series: BTreeMap::new(),
            states: BTreeMap::new(),
            ids: BTreeSet::new(),
            own_chains: 0,
            inputs: Vec::new(),
            lineage: None,
            adding_lineage: false,
            targets: Vec::new(),
            project: Some(p),
        };
        let shared = Shared::new((id, None), Sinks, options, run.clone(), unordered, core, None, live);
        Ok(Self { shared: Shared::into_arc(shared) })
    }

    /// Start a run of `run` kept in memory, as `options` say but bounded by `bound`: no folder, no writer lock, no
    /// verdict files. Its one chain holds every track, a series asking for a chain of its own ([SeriesChain::Own]) is
    /// refused; its pieces are cut at [RunOptions::cut] bytes or an eighth of the bound, whichever is less, and its
    /// oldest pieces are dropped once they hold more than the bound ([Self::memory_held]). A late item is refused
    /// ([Refused::LateInMemory]). It keeps no live log ([RunOptions::live_log]) and places no checkpoint index blocks
    /// ([RunOptions::index]): what they recover after a crash goes with the process, and a reader following it reads
    /// on past each block anyway. [Self::close] ends it as for files; nothing is renamed.
    pub fn create_in_memory(run: &RunRecordOwned, mut options: RunOptions, bound: MemoryBound) -> Result<Self, StoreError> {
        check_options(&options)?;
        options.own_chains_max = 0;
        options.live_log = None;
        options.index = IndexPolicy::NONE;
        options.summary_block_bytes = options.summary_block_bytes.min(bound.summary_block_bytes_max());
        let id = run_id_of(run, options.nonce, None)?;
        let describe = DescribeState::new(run, id, options.embed_bundles.then_some(options.bundles.as_slice()), None)?;
        let tapes = ww_tape::sink::MemPieces::new();
        let live = LiveRun::new(id, VerdictTable::new());
        let ring = (tapes.clone(), bound, Arc::clone(&live));
        let chain = Chain::create_in_memory(ring, (Scope::Events, &run.producer.id), id, EVENTS_CHAIN, &options)?;
        let piece = Arc::new(PieceLoc {
            run: id,
            chain: EVENTS_CHAIN,
            home: PieceHome::Memory(MemoryHome { tapes, first_piece: live.first_piece() }),
            seq: 0,
        });
        let core = Self::core_of(describe, chain, piece)?;
        let shared = Shared::new((id, None), Sinks, options, run.clone(), false, core, None, live);
        Ok(Self { shared: Shared::into_arc(shared) })
    }

    /// The shared lock's state of a run just started, its describe set in its first piece.
    fn core_of(describe: DescribeState, chain: Chain, piece: Arc<PieceLoc>) -> Result<Core, StoreError> {
        let mut core = Core {
            describe,
            clocks: Vec::new(),
            maps: Vec::new(),
            chain,
            piece,
            trees: BTreeMap::new(),
            series: BTreeMap::new(),
            states: BTreeMap::new(),
            ids: BTreeSet::new(),
            own_chains: 0,
            inputs: Vec::new(),
            lineage: None,
            adding_lineage: false,
            targets: Vec::new(),
            project: None,
        };
        core.flush_describe()?;
        Ok(core)
    }

    /// Drop a run just made and remove its folder: a later try makes it again.
    pub(crate) fn discard(self) {
        let path = self.shared.dir.as_ref().map(|d| d.path().to_path_buf());
        drop(self);
        if let Some(path) = path {
            std::fs::remove_dir_all(&path).ok();
        }
    }

    /// The run's folder; None for a run kept in memory.
    pub fn dir(&self) -> Option<&RunDir> {
        self.shared.dir.as_ref()
    }

    /// The run's id.
    pub fn id(&self) -> RunId {
        self.shared.id
    }

    /// The pieces of a run kept in memory, as a reader in this process reads them ([ChainReader](crate::ChainReader)
    /// over [MemoryChain]); None for a run in a folder.
    pub fn memory_chain(&self) -> Option<MemoryChain> {
        let place = crate::sources::ChainPlace {
            run: self.id(),
            chain: EVENTS_CHAIN,
            files: self.shared.live.verdicts().id(),
        };
        self.shared.core().chain.memory_tapes().map(|t| MemoryChain::new(t.clone(), place))
    }

    /// What a run kept in memory holds and what its bound dropped; None for a run in a folder, and once it ended.
    pub fn memory_held(&self) -> Option<Result<MemoryHeld, StoreError>> {
        self.shared.core().chain.memory_held()
    }

    /// The first tick of track `id`'s chunks in the pieces a run kept in memory holds, or of any track's for None: what
    /// its bound left of the track. None for a run in a folder, once it ended, and while no piece holds a chunk of it.
    pub fn memory_first_tick(&self, id: Option<TrackId>) -> Option<i64> {
        self.shared.core().chain.memory_first_tick(id.map(|t| t.0))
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

    /// Add a clock; returns its number in the run's files, which [TrackDefOwned::clock] names. Refused when a
    /// clock with its key was added before. A backfill run made before gets it too.
    pub fn add_clock(&mut self, clock: &Clock) -> Result<u32, StoreError> {
        if clock.key() == LINEAGE_CLOCK {
            return Err(StoreError::Refused(Refused::ClockTaken { key: LINEAGE_CLOCK }));
        }
        self.shared.add_clock(clock)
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

    /// Add a map between two clocks added before.
    pub fn add_map(&mut self, map: &ClockMap) -> Result<(), StoreError> {
        self.shared.add_map(map)
    }

    /// Add an events track, ww_tape's definition of kind events with a new number and a clock added before, and get
    /// its handle. Its reorder window is the run's ([RunOptions::window]).
    pub fn add_events_track(&mut self, def: &TrackDefOwned) -> Result<EventsWriter, StoreError> {
        self.add_events_track_with(def, EventsOptions::default())
    }

    /// [Self::add_events_track] with the track's own `options`.
    pub fn add_events_track_with(&mut self, def: &TrackDefOwned, options: EventsOptions) -> Result<EventsWriter, StoreError> {
        let window = options.window.unwrap_or(self.shared.options.window);
        check_window(window)?;
        EventsWriter::add(&self.shared, def, None, window)
    }

    /// [Self::add_events_track] with the store's `note` about the track in the run's files.
    pub(crate) fn add_events_track_noted(&mut self, def: &TrackDefOwned, note: StoreNote) -> Result<EventsWriter, StoreError> {
        EventsWriter::add(&self.shared, def, Some(note), self.shared.options.window)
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

    /// The handle of events track `number` again, after the one before was dropped; None while one is held, or for
    /// no such track.
    pub fn events(&self, number: u32) -> Option<EventsWriter> {
        self.shared.take_events(number)
    }

    /// The handle of series track `number` again, after the one before was dropped; None while one is held, or for
    /// no such track.
    pub fn series(&self, number: u32) -> Option<SeriesWriter> {
        self.shared.take_series(number)
    }

    /// Give track `track` the producer's `hints`: where its lane goes, whether it starts shown, its size class.
    /// Given before the track is added ([track_def_id](crate::describe::track_def_id) of its definition), written
    /// with its definition, so every reader places the lane right at once. Once per track; refused for a track added
    /// before.
    pub fn hint(&self, track: TrackId, hints: TrackHints) -> Result<(), StoreError> {
        self.shared.hint(track, hints)
    }

    /// Let time pass for the live log: tracks whose open chunk got old are logged, and the log is written when due.
    /// A live writer calls it at least every half latency while items may be open, also when none come; any thread
    /// may, beside the handles.
    pub fn tick(&self) -> Result<(), StoreError> {
        self.shared.tick()
    }

    /// Seal the open chunk of every track no handle holds (and the backfill run's), so their items and samples are
    /// in the files: a live writer's flush. A handle seals its own track ([EventsWriter::seal], [SeriesWriter::seal]).
    pub fn seal_all(&self) -> Result<(), StoreError> {
        self.shared.seal_parked()
    }

    /// Recover the run `id` under `root` whose writer stopped before the finish (a crash, a kill): each chain's
    /// unfinished piece reopened, the items the live log holds past each events track's last chunk sealed into chunks,
    /// the run closed with a [Recovered](eventfull_core::Call::Recovered) fact. `options` are the ones the run
    /// was written with. A user's command: it appends to the run's files, see [recover](crate::recover).
    ///
    /// # Errors
    ///
    /// [RunRefused::Writing](crate::RunRefused::Writing) while a writer holds the run,
    /// [RunRefused::WouldDrop](crate::RunRefused::WouldDrop) where recovering would drop data a reader may take, and
    /// [Refused::Closed] for a run whose chains all ended.
    pub fn recover(root: &Path, id: RunId, options: &RunOptions) -> Result<RunClosed, StoreError> {
        Self::recover_with(root, id, options, crate::recover::Breaks::Refuse)
    }

    /// [Self::recover], with `breaks` saying what to do where a track's newest value of a relation that never
    /// decreases is in a chunk that doesn't read ([Refused::RelationUnread] unless accepted).
    pub fn recover_with(root: &Path, id: RunId, options: &RunOptions, breaks: crate::recover::Breaks) -> Result<RunClosed, StoreError> {
        crate::recover::recover(&Sinks, root, id, options, breaks)
    }

    /// Reopen run `id` under `root` to write on after its close: every chain written on after its last close, each
    /// track's handle taken again with [Self::events] and [Self::series], at its next ordinal or sample. A reopened
    /// series is told when its next sample is before it takes samples ([SeriesWriter::continue_grid]). A run whose
    /// writer stopped before its close is recovered first ([Self::recover]). `options` are the new session's.
    ///
    /// # Errors
    ///
    /// [RunRefused::Writing](crate::RunRefused::Writing) while a writer holds the run, in this process or another;
    /// a recovery's refusals for a run whose writer stopped.
    pub fn reopen(root: &Path, id: RunId, options: RunOptions) -> Result<Self, StoreError> {
        Self::reopen_in(root, id, options, VerdictTable::of_root(root))
    }

    /// [Self::reopen], its chunks' verdicts kept in the store's `verdicts`.
    pub(crate) fn reopen_in(root: &Path, id: RunId, options: RunOptions, verdicts: Arc<VerdictTable>) -> Result<Self, StoreError> {
        check_options(&options)?;
        let options = RunOptions { nonce: id.nonce, ..options };
        let dir = RunDir::new(root, id);
        match crate::recover::reopen(&Sinks, &dir, options.clone(), Arc::clone(&verdicts)) {
            Err(StoreError::Runs(crate::RunRefused::Unclosed { .. })) => {
                Self::recover(root, id, &options)?;
                crate::recover::reopen(&Sinks, &dir, options, verdicts).map(|shared| Self { shared })
            }
            reopened => reopened.map(|shared| Self { shared }),
        }
    }

    /// Seal everything and close every chain as `how` says. The writer refuses every call after.
    ///
    /// [CloseAs::Closed] is refused with [Refused::TrackHeld] while a handle is out, and nothing changes: drop the
    /// handles and call again, or close [CloseAs::Aborted]. Aborted, handles still out keep only what they sealed (a
    /// series with a chain of its own leaves it unclosed) and refuse every later call with [Refused::Closed].
    pub fn close(&mut self, how: CloseAs<'_>) -> Result<RunClosed, StoreError> {
        self.end_as(how.into())
    }

    /// [Self::close] as `how` says, a recovery's ending too.
    pub(crate) fn end_as(&mut self, how: Ending<'_>) -> Result<RunClosed, StoreError> {
        self.shared.end(how)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use eventfull_core::{EventsDef, ProducerOwned};
    use eventfull_time::{ClockKey, ClockOrigin, Rate};
    use exact_units::Magnitude;
    use shrink_wrap::prelude::UNib32;
    use ww_tape::DimensionOwned;
    use ww_version::{FullVersionOwned, VersionOwned};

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
            },
            label: "rx".into(),
            repeat: ww_tape::TrackRepeat::Stream,
            kind: ww_tape::TrackKindOwned::Events(EventsDef::INSTANTS),
            owner: [0; 32],
            relations: Vec::new(),
        }
    }

    /// A closed run of `run` holding `starts`, the backfill run of `of` when given; its id.
    fn write(root: &Path, run: &RunRecordOwned, of: Option<RunId>, starts: &[i64]) -> RunId {
        let mut o = RunOptions::deterministic();
        o.embed_bundles = false;
        let mut w =
            RunWriter::create_at(&Sinks, root, run, o, of.map(|of| StoreNote::Backfill { of }), VerdictTable::new()).expect("create");
        let clock =
            Clock::with_tick_resolution(ClockKey(1), ClockOrigin::Boot, Rate::new(Magnitude::pow10(9)), "host".into()).expect("a clock");
        w.add_clock(&clock).expect("clock");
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
        let main = write(root.path(), &record(), None, &[0]);
        let mut o = RunOptions::deterministic();
        o.chunk_items = 1;
        o.window = 0;
        let rec = backfill_run(&record(), main);
        let mut w = RunWriter::create_at(&Sinks, root.path(), &rec, o, Some(StoreNote::Backfill { of: main }), VerdictTable::new())
            .expect("create");
        let clock =
            Clock::with_tick_resolution(ClockKey(1), ClockOrigin::Boot, Rate::new(Magnitude::pow10(9)), "host".into()).expect("a clock");
        w.add_clock(&clock).expect("clock");
        let mut h = w.add_events_track(&track()).expect("track");
        for s in [100, 0, 50, 10] {
            h.push(Tick(s), Tick(s), 0, b"x").expect("push");
        }
        drop(h);
        let dir = w.dir().expect("a folder").clone();
        w.close(CloseAs::Closed).expect("close");
        let r = crate::RunReader::open(&dir, crate::ReadMode::Prefix).expect("open");
        let id = crate::describe::track_def_id(&track());
        for _ in 0..2 {
            let e = r.events.event_reads(id).expect_err("chunks overlap");
            assert!(matches!(e, StoreError::Refused(Refused::UnorderedTrack { .. })), "{e:?}");
        }
        assert!(Arc::ptr_eq(&r.events.directory_kept(id), &r.events.directory_kept(id)), "made once");
        assert_eq!(r.events.items(id, None).expect("items").items.len(), 4);
        let cells = r.events.directory_kept(id).verdicts().cells_of(r.events.chunks(id).iter().map(|c| c.first_item));
        assert_eq!(cells, (0..4).collect::<Vec<u32>>(), "every chunk has its cell, in order of first item");
    }

    /// v0.10.x sent a backfill run's late items to a backfill run of its own, up to 4 deep: such runs still read, in
    /// order, as their run's layer.
    #[test]
    fn nested_backfill_runs_of_v0_10_still_read() {
        let root = tempfile::tempdir().expect("scratch");
        let main_record = record();
        let main = write(root.path(), &main_record, None, &[0, 100, 200]);
        let (mut parent, mut rec) = (main, main_record);
        let mut runs = vec![main];
        for depth in 1..=4i64 {
            rec = backfill_run(&rec, parent);
            parent = write(root.path(), &rec, Some(parent), &[50 - depth, 150 - depth]);
            runs.push(parent);
        }
        let store = crate::Store::open(crate::StoreRoots::one(root.path()), crate::StoreOptions::deterministic()).expect("open");
        store.set_current(main).expect("current");
        let t = store.timeline().expect("timeline");
        let items = t.track(crate::describe::track_def_id(&track())).expect("track").items(None).expect("items");
        assert_eq!(items.holes, []);
        let got: Vec<(i64, usize)> = items
            .items
            .iter()
            .map(|i| (i.start, runs.iter().position(|r| *r == i.run()).expect("one of the runs")))
            .collect();
        let want = [
            (0, 0),
            (46, 4),
            (47, 3),
            (48, 2),
            (49, 1),
            (100, 0),
            (146, 4),
            (147, 3),
            (148, 2),
            (149, 1),
            (200, 0),
        ];
        assert_eq!(got, want);
        assert!(items.items.iter().all(|i| i.layer == main), "every one in the run's layer");
    }
}
