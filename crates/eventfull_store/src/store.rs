//! A store: runs under a run root, user data under a user root, and the store journal.
//!
//! The **run root** holds run folders and can be deleted and rebuilt; the **user root** holds what people make
//! (the user log, in a later piece) and can live in a git repo ([StoreRoots]). One path serves as both.
//!
//! Each [Store::open] is a store session with its own journal file, `<runs>/journal/<session>.wwt`, made at its
//! first entry: a tape of record blocks, one [JournalEntry](crate::journal::JournalEntry) each, written as it happens. It records when a
//! run this session writes starts and finishes, the current pointers set and the runs deleted and collected,
//! and travels only with the run root. The store merges every session's journal ([journal](crate::journal)).
//!
//! A current pointer names, per track identity, the runs a reader of the track sees ([Store::set_pointer],
//! [Store::set_current]); the tracks so chosen across runs are the timeline a reader looks at ([Store::timeline], merged on read); it never names a run that doesn't read. A run is removed in two steps: [Store::delete]
//! marks it, [Store::gc] removes the files of deleted runs that no pointer, no hold and no input of a kept run
//! names ([gc](crate::gc)). Reads through the store hold their runs ([Store::read_run], [Store::snapshot]).
//!
//! Several openers of one run root, in one process or several, may each read, write their own runs, set
//! pointers and delete through their own journals. Collecting files needs the root to one opener: every open holds
//! the root's store lock shared, gc needs it exclusively and refuses while anyone else has the root open
//! ([holds](crate::holds)).
//!
//! Runs written in this process ([Store::begin_run]) are read live from their writers. The store registers such
//! a run, and each backfill run it may get, before anything of it is on disk; a backfill run is shown inside
//! the run it is the backfill of. With [StoreOptions::follow] a store also follows the runs another process
//! writes, from their files ([RunFollower](crate::RunFollower)), never one it registered. Changes raise the store's
//! [Hub]; a [Subscription] says which runs and tracks changed since it last looked.

use std::collections::{BTreeMap, BTreeSet};
use std::num::NonZeroUsize;
use std::path::PathBuf;
use std::sync::{Arc, Condvar, Mutex, MutexGuard, Weak};
use std::time::Duration;

use crate::journal::{JOURNAL_FORMAT, JournalEntryOwned, JournalKindOwned, JournalStamp, Layer};
use eventfull_core::{RunId, RunRecordOwned, StoreNote, TrackId};
use eventfull_time::{Clock, ClockKey, ClockOrigin, Rate, Tick};
use shrink_wrap::prelude::*;
use ww_tape::piece::ChainEnd;
use ww_tape::{BlockKind, BlockWriter, ClockTime, Definitions, DescribeOwned, SessionTag, SyncPolicy, TapeWriter};
use ww_tape_fs::FileSink;

use crate::checkpoints::{Absent, Gone, LineageCheck, SourceProofs, SpanCheck, check_lineage, check_span};
use crate::claims::{Claim, ReadBy, Reads};
use crate::describe::Described;
use crate::error::{Refused, StoreError, io, push_error};
use crate::follow::{Seen, Watcher};
use crate::holds::{Hold, Holds, StoreLock};
use crate::input::RunLineage;
use crate::journal::{JOURNAL_CLOCK, JOURNAL_DIR, JOURNAL_TRACK, JournalRead, JournalState, journal_name, read_journals};
use crate::layout::RunDir;
use crate::live::{CHUNK_CACHE_BYTES_DEFAULT, ChunkCache, Count, ItemCounts, LiveRun, LiveTrack, RunSnapshot};
use crate::notify::{Attached, FollowedWait, FollowedWaits, Hub, ItemWait, Registry, Signal, WaitSlot, WaitsEnded};
use crate::parts::Readers;
use crate::read::{ChunkChecks, ReadMode, RunReader};
use crate::sources::{OPEN_FILES_MAX, OpenFiles};
use crate::sync::Guarded;
use crate::timeline::Timeline;
use crate::verdicts::VerdictTable;
use crate::write::{CloseAs, RunClosed, RunOptions, RunWriter, unique_nonce};

/// A watcher thread's usual interval ([FollowOthers::Every]): the run root is polled every 50 ms.
pub const POLL_INTERVAL_DEFAULT: Duration = Duration::from_millis(50);
/// Bytes of a journal block besides its entry: block and record headers.
const JOURNAL_BLOCK_OVERHEAD_BYTES: usize = 256;

/// Where a store keeps what can be rebuilt and what cannot.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StoreRoots {
    /// Run folders, derived blobs and the store journal.
    pub runs: PathBuf,
    /// The user log.
    pub user: PathBuf,
}

impl StoreRoots {
    /// One folder for both.
    pub fn one(path: impl Into<PathBuf>) -> Self {
        let path = path.into();
        Self { runs: path.clone(), user: path }
    }
}

/// How a [Store] runs.
#[derive(Debug, Clone)]
pub struct StoreOptions {
    /// The session's number, its journal file's name; None for one no other session is likely to pick.
    pub session: Option<u64>,
    /// Nanoseconds since the Unix epoch, for journal entries.
    pub wall_ns: fn() -> i64,
    /// Whether and how runs other processes write in the run root are followed.
    pub follow: FollowOthers,
    /// Budget of the chunk cache readers share.
    pub chunk_cache_bytes: usize,
    /// Most piece files open at once for reads.
    pub open_files_max: NonZeroUsize,
    /// When the journal is synced to disk.
    pub journal_sync: SyncPolicy,
    /// Most clocks of a run whose extent the store journals at its finish, up to
    /// [EXTENT_CLOCKS_MAX](crate::journal::EXTENT_CLOCKS_MAX): a run with more journals none, and its hole, once its
    /// files are gone, is every tick. Readers take extents up to that fixed maximum, whatever this says.
    pub extent_clocks_max: usize,
    /// Most bytes a timeline read ([Cursor](crate::Cursor)) allocates at once, about: the chunks it holds decoded,
    /// those it let go, and the buffers of one chunk decode (the block read and an lz4 payloads column), counted as
    /// allocated. Past it, the chunk whose next item comes last is let go and decoded again, from that item on, when
    /// it is due; a chunk let go keeps about 100 bytes until then. A read whose chunks overlap deeper than this
    /// holds decodes chunks again and again;
    /// [straighten](crate::Store::straighten) ends it. Chunks of a live run's snapshot come from the chunk cache,
    /// which has its own limit.
    pub read_alloc_bytes_max: usize,
    /// Most bytes of origin tracks' chunks the store keeps decoded for [Store::item_origin] and
    /// [Store::item_straightened]: past it, the least recently used chunk is let go. One chunk larger than this is
    /// kept alone.
    pub origin_cache_bytes_max: usize,
    /// Most bytes of the sums of 128-item blocks kept apart from the chunk bodies (`read/group_sums.rs`), at
    /// most [GROUP_SUMS_BYTES_MAX](crate::GROUP_SUMS_BYTES_MAX). Stores and readers of one run root share them, under
    /// the least bound any of its stores set.
    pub group_sums_bytes_max: usize,
}

impl Default for StoreOptions {
    fn default() -> Self {
        Self {
            session: None,
            wall_ns: system_wall_ns,
            follow: FollowOthers::Off,
            chunk_cache_bytes: CHUNK_CACHE_BYTES_DEFAULT,
            open_files_max: OPEN_FILES_MAX,
            journal_sync: SyncPolicy::EveryBlocks(1),
            extent_clocks_max: crate::journal::EXTENT_CLOCKS_DEFAULT,
            read_alloc_bytes_max: crate::merge::READ_ALLOC_BYTES_MAX_DEFAULT,
            origin_cache_bytes_max: crate::origin::ORIGIN_CACHE_BYTES_DEFAULT,
            group_sums_bytes_max: crate::GROUP_SUMS_BYTES_MAX,
        }
    }
}

impl StoreOptions {
    /// Same calls, same bytes: session 0, wall time 0.
    pub fn deterministic() -> Self {
        Self { session: Some(0), wall_ns: || 0, ..Self::default() }
    }
}

/// Whether a store follows the runs other processes write in its run root.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum FollowOthers {
    /// Only runs written in this process are shown.
    #[default]
    Off,
    /// Followed at each [Store::poll].
    OnPoll,
    /// Followed by a watcher thread that polls the run root at this interval, and at each [Store::poll].
    Every(Duration),
}

/// Nanoseconds since the Unix epoch by the system clock; 0 before it, the most an i64 holds after 2262.
pub fn system_wall_ns() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| i64::try_from(d.as_nanos()).unwrap_or(i64::MAX))
}

/// The stamp of a closed run's files and its tracks' counts when it was stamped.
type ClosedCounts = (crate::parts::Stamp, BTreeMap<TrackId, ItemCounts>);

/// A run as the store holds it.
#[derive(Debug, Clone)]
enum Entry {
    /// Registered by this process and not shown on its own: being made, a backfill run (shown inside the run
    /// it is the backfill of) or one that may still come.
    Claimed,
    /// Written in this process.
    Live(Arc<LiveRun>),
    /// Written by another process, as last read, held while followed.
    Followed(Arc<RunSnapshot>, Arc<Described>, Hold),
    /// Seen with no writer: read it from its files. The number counts the times its files were seen changed while
    /// closed: another process reopened it and closed it again between two looks.
    Closed(u64),
}

/// This session's journal file and the number of entries in it.
pub(crate) struct JournalWriter {
    tape: TapeWriter<FileSink>,
    /// The journal's clock and track, given with every entry
    defs: Definitions,
    entries: u64,
}

impl JournalWriter {
    /// The writer of `tape`, which names the journal as its producer; `entries` written before. A file writer holds
    /// its file locked while it lives (ww_tape's one writer per file), so two opens of one session number never write
    /// the file at once.
    fn new(mut tape: TapeWriter<FileSink>, entries: u64) -> Result<Self, StoreError> {
        tape.set_producer(JOURNAL_PRODUCER);
        let clock = Clock::with_tick_resolution(
            ClockKey(ww_tape::UNIX_CLOCK_KEY.get()),
            ClockOrigin::UnixEpoch,
            Rate::new(ww_tape::Magnitude::pow10(9)),
            "wall".to_owned(),
        )
        .map_err(StoreError::Clock)?;
        let track = crate::describe::store_track(JOURNAL_TRACK, JOURNAL_CLOCK, "journal", crate::describe::JOURNAL_ENTRY_PATH);
        let defs = crate::describe::definitions_of(&[
            DescribeOwned::Clock(crate::describe::clock_to_tape(JOURNAL_CLOCK, &clock)),
            DescribeOwned::Track(track),
        ])?;
        Ok(Self { tape, defs, entries })
    }

    /// A writer of a new file that is not in place yet.
    pub(crate) fn detached(tape: TapeWriter<FileSink>) -> Result<Self, StoreError> {
        Self::new(tape, 0)
    }

    pub(crate) fn finish(self) -> Result<(), StoreError> {
        self.tape.close()?;
        Ok(())
    }
}

/// This session's journal: made at the first entry, so a store opened only to read writes none.
enum JournalSlot {
    NotYet,
    Open(Box<JournalWriter>),
    Closed,
}

pub(crate) struct Inner {
    pub(crate) roots: StoreRoots,
    pub(crate) options: StoreOptions,
    pub(crate) session: u64,
    files: Arc<OpenFiles>,
    pub(crate) cache: Arc<ChunkCache>,
    /// What checks found of every chunk read, for every reader, snapshot and opened run
    pub(crate) verdicts: Arc<VerdictTable>,
    hub: Arc<Hub>,
    /// Tasks waiting for item counts of runs not written here: followed, or not made yet
    others: FollowedWaits,
    /// Each run closed in this process: the stamp of its files and its tracks' counts at the close, so a wait answers
    /// without reading them while the stamp holds. One entry per run closed here, as the run map holds one
    closed: Mutex<BTreeMap<RunId, ClosedCounts>>,
    /// The merged journal; taken before `journal` when both are
    pub(crate) state: Mutex<JournalState>,
    journal: Mutex<JournalSlot>,
    pub(crate) holds: Arc<Holds>,
    /// The journal state's version as last changed, read without its lock
    journal_version: std::sync::atomic::AtomicU64,
    /// Held shared while the store is open
    pub(crate) store_lock: StoreLock,
    /// Holds of the runs this session writes, until they finish
    writing: Mutex<BTreeMap<RunId, Hold>>,
    /// The runs each run's run record names as inputs, by run, as read
    pub(crate) inputs: Mutex<BTreeMap<RunId, Vec<RunId>>>,
    /// The inputs of backfill runs this process may start, put in `inputs` when one starts
    pending: Mutex<BTreeMap<RunId, Vec<RunId>>>,
    runs: Mutex<BTreeMap<RunId, Entry>>,
    /// Closed runs' files opened for timelines, at most [RUN_READERS_MAX](crate::timeline::RUN_READERS_MAX)
    readers: Mutex<Readers>,
    /// Decoded chunks of origin tracks, at most [StoreOptions::origin_cache_bytes_max] bytes
    origin_cache: Mutex<crate::origin::OriginCache>,
    /// Run records as read or begun: a run id is its record's hash, so one id never names two records
    records: Mutex<BTreeMap<RunId, RunRecordOwned>>,
    /// Backfill runs and the run each is the backfill run of, as read or begun
    backfills: Mutex<BTreeMap<RunId, RunId>>,
    /// What the run records learned say of each other: readers of each input, claims of each id; taken last
    index: Mutex<crate::claims::RecordIndex>,
    watch: Mutex<Watcher>,
    stop: Mutex<bool>,
    stop_cv: Condvar,
}

/// A store of runs, see the [module docs](self).
pub struct Store {
    pub(crate) inner: Arc<Inner>,
    watcher: Option<std::thread::JoinHandle<()>>,
}

impl core::fmt::Debug for Store {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("Store")
            .field("roots", &self.inner.roots)
            .field("session", &self.inner.session)
            .finish_non_exhaustive()
    }
}

impl Store {
    /// Open the store at `roots`, made where missing, holding the run root's store lock shared ([holds](crate::holds))
    /// and reading every session's journal. Waits while a gc of another opener runs.
    pub fn open(roots: StoreRoots, options: StoreOptions) -> Result<Self, StoreError> {
        for dir in [&roots.runs, &roots.user, &roots.runs.join(JOURNAL_DIR)] {
            std::fs::create_dir_all(dir).map_err(io("creating a store folder", dir))?;
        }
        let session = options.session.unwrap_or_else(unique_nonce);
        let store_lock = StoreLock::open(&roots.runs)?;
        let holds = Holds::new(&roots.runs, &store_lock);
        let mut state = JournalState::default();
        state.refresh(&roots.runs.join(JOURNAL_DIR))?;
        let files = OpenFiles::new(options.open_files_max);
        let inner = Arc::new(Inner {
            cache: ChunkCache::new(options.chunk_cache_bytes, Arc::clone(&files)),
            verdicts: {
                let v = VerdictTable::of_root(&roots.runs);
                v.limit_group_sums(options.group_sums_bytes_max);
                v
            },
            files,
            roots,
            session,
            hub: Arc::default(),
            others: FollowedWaits::default(),
            closed: Mutex::default(),
            state: Mutex::new(state),
            journal: Mutex::new(JournalSlot::NotYet),
            holds,
            journal_version: std::sync::atomic::AtomicU64::new(0),
            store_lock,
            writing: Mutex::default(),
            inputs: Mutex::default(),
            pending: Mutex::default(),
            runs: Mutex::default(),
            readers: Mutex::default(),
            origin_cache: Mutex::default(),
            records: Mutex::default(),
            backfills: Mutex::default(),
            index: Mutex::default(),
            watch: Mutex::default(),
            stop: Mutex::new(false),
            stop_cv: Condvar::new(),
            options,
        });
        let watcher = match inner.options.follow {
            FollowOthers::Every(every) => {
                let weak = Arc::downgrade(&inner);
                Some(std::thread::spawn(move || watch_loop(&weak, every)))
            }
            FollowOthers::Off | FollowOthers::OnPoll => None,
        };
        Ok(Self { inner, watcher })
    }

    pub fn roots(&self) -> &StoreRoots {
        &self.inner.roots
    }

    /// This session's number: its journal is `<runs>/journal/<session in 16 hex digits>.wwt`.
    pub fn session(&self) -> u64 {
        self.inner.session
    }

    /// The chunk cache readers of this store share.
    pub fn cache(&self) -> &Arc<ChunkCache> {
        &self.inner.cache
    }

    /// What the store of block sums its readers share holds, beside the chunk cache's [ChunkCache::bytes].
    pub fn group_sums(&self) -> crate::GroupSumsStats {
        self.inner.verdicts.group_sums()
    }

    /// What checks found of the chunks this store's readers read ([VerdictTable::run]).
    pub fn verdicts(&self) -> &Arc<VerdictTable> {
        &self.inner.verdicts
    }

    /// The bounded set of files reads open.
    pub fn files(&self) -> &Arc<OpenFiles> {
        &self.inner.files
    }

    /// Start writing the run of `run` in the run root: registered before its folder is made, journalled as
    /// started, raising the store's subscribers at every change. Refused when the run is registered or on disk
    /// already, and when its run record names a deleted run as an input (no run reads a deleted run; a run
    /// read later is kept by gc). The inputs the run root holds are held until the run is done.
    pub fn begin_run(&self, run: &RunRecordOwned, options: RunOptions) -> Result<StoreWriter, StoreError> {
        self.begin_noted(run, options, None)
    }

    /// [Self::begin_run] with the store's `note` about the run in its files.
    pub(crate) fn begin_noted(
        &self,
        run: &RunRecordOwned,
        options: RunOptions,
        note: Option<StoreNote>,
    ) -> Result<StoreWriter, StoreError> {
        let claims = RunWriter::ids_of(run, &options, note.as_ref())?;
        if let Some(id) = claims.first() {
            self.inner.lock_records().insert(*id, run.clone());
            let mut index = self.inner.lock_index();
            index.learn(*id, run);
            index.own(*id);
        }
        // inputs are held before they are checked: gc claims only runs nobody holds
        let mut inputs = Vec::new();
        for i in &run.inputs {
            match self.inner.holds.take(i.run) {
                Ok(h) => inputs.push(h),
                // checked against the journal below: collected, or never here
                Err(StoreError::Runs(crate::RunRefused::NotFound { .. })) => {}
                Err(e) => return Err(e),
            }
        }
        {
            // checked and registered in one step under the state lock, which delete and gc decide under
            let mut state = self.inner.lock_state();
            self.inner.refresh_journal(&mut state)?;
            for i in &run.inputs {
                match state.status(i.run) {
                    crate::journal::RunStatus::Deleted => {
                        return Err(StoreError::Runs(crate::RunRefused::Deleted { run: i.run }));
                    }
                    crate::journal::RunStatus::Collected => {
                        return Err(StoreError::Runs(crate::RunRefused::NotFound { run: i.run }));
                    }
                    // a run this root doesn't hold and never held: an input from elsewhere, lineage only
                    crate::journal::RunStatus::Live | crate::journal::RunStatus::Unknown(_) => {}
                }
            }
            let mut runs = self.inner.lock_runs();
            if claims.iter().any(|id| runs.contains_key(id)) {
                return Err(StoreError::Refused(Refused::Exists));
            }
            runs.extend(claims.iter().map(|id| (*id, Entry::Claimed)));
            drop(runs);
            let mut read: Vec<RunId> = run.inputs.iter().map(|i| i.run).collect();
            let mut each = Vec::with_capacity(claims.len());
            for id in &claims {
                each.push((*id, read.clone()));
                // the backfill run of this one reads it
                read.push(*id);
            }
            let mut each = each.into_iter();
            if let Some((id, read)) = each.next() {
                self.inner.lock_inputs().insert(id, read);
            }
            self.inner.lock_pending().extend(each);
        }
        let unclaim = |e| {
            for id in &claims {
                self.inner.lock_runs().remove(id);
                self.inner.lock_inputs().remove(id);
                self.inner.lock_pending().remove(id);
                self.inner.lock_index().forget(*id);
            }
            e
        };
        let writer = RunWriter::create_in(&self.inner.roots.runs, run, options, note, Arc::clone(&self.inner.verdicts)).map_err(unclaim)?;
        let id = writer.id();
        let started = self.inner.holds.take(id).and_then(|h| {
            self.inner.lock_writing().insert(id, h);
            self.inner.journal(JournalKindOwned::Started { run: id })
        });
        if let Err(e) = started {
            self.inner.lock_writing().remove(&id);
            writer.discard();
            return Err(unclaim(e));
        }
        let live = writer.live();
        live.attach(Attached {
            hub: Arc::clone(&self.inner.hub),
            registry: Arc::new(StoreRegistry(Arc::downgrade(&self.inner))),
        });
        self.inner.lock_runs().insert(id, Entry::Live(live));
        self.inner.hub.raise();
        self.inner.others.wake_if(|w| w.run == id, |_| None);
        Ok(StoreWriter {
            writer,
            inner: Arc::clone(&self.inner),
            claims,
            inputs,
            closed: false,
        })
    }

    /// Reopen run `id` of the run root to write on after its close, as [RunWriter::reopen] does with `options`, the
    /// new session's: the run is written in this store again, and its backfill run when a late item comes.
    ///
    /// # Errors
    ///
    /// [RunRefused::Writing](crate::RunRefused::Writing) while this store or a writer in another process holds the
    /// run; [RunRefused::Deleted](crate::RunRefused::Deleted) for a run deleted.
    pub fn reopen(&self, id: RunId, options: RunOptions) -> Result<StoreWriter, StoreError> {
        let hold = self.inner.holds.take(id)?;
        let record = {
            let mut state = self.inner.lock_state();
            self.inner.refresh_journal(&mut state)?;
            if state.status(id) == crate::journal::RunStatus::Deleted {
                return Err(StoreError::Runs(crate::RunRefused::Deleted { run: id }));
            }
            let mut runs = self.inner.lock_runs();
            if matches!(runs.get(&id), Some(Entry::Claimed | Entry::Live(_))) {
                return Err(StoreError::Runs(crate::RunRefused::Writing { run: id }));
            }
            runs.insert(id, Entry::Claimed);
            drop(runs);
            let index = self.inner.run_index(id);
            index.map(|i| i.reader.events.described().run.clone())
        };
        let unclaim = |e| {
            self.inner.lock_runs().remove(&id);
            e
        };
        let run = record
            .map_err(unclaim)?
            .ok_or(StoreError::Runs(crate::RunRefused::Unreadable { run: id }))
            .map_err(unclaim)?;
        let backfill = crate::write::run_id(&crate::write::backfill_run(&run, id), id.nonce)
            .ok_or(StoreError::Runs(crate::RunRefused::Unreadable { run: id }))
            .map_err(unclaim)?;
        let claims = vec![id, backfill];
        {
            let _state = self.inner.lock_state();
            let mut runs = self.inner.lock_runs();
            if matches!(runs.get(&backfill), Some(Entry::Claimed | Entry::Live(_))) {
                drop(runs);
                return Err(unclaim(StoreError::Runs(crate::RunRefused::Writing { run: backfill })));
            }
            runs.insert(backfill, Entry::Claimed);
            drop(runs);
            let read: Vec<RunId> = run.inputs.iter().map(|i| i.run).chain([id]).collect();
            self.inner.lock_pending().insert(backfill, read);
        }
        let unclaim = |e| {
            for c in &claims {
                self.inner.lock_runs().remove(c);
                self.inner.lock_pending().remove(c);
            }
            e
        };
        self.inner.lock_records().insert(id, run.clone());
        self.inner.lock_index().own(id);
        let inputs = run.inputs.iter().filter_map(|i| self.inner.holds.take(i.run).ok()).collect();
        let writer = RunWriter::reopen_in(&self.inner.roots.runs, id, options, Arc::clone(&self.inner.verdicts)).map_err(unclaim)?;
        self.inner.lock_writing().insert(id, hold);
        let live = writer.live();
        live.attach(Attached {
            hub: Arc::clone(&self.inner.hub),
            registry: Arc::new(StoreRegistry(Arc::downgrade(&self.inner))),
        });
        self.inner.lock_runs().insert(id, Entry::Live(live));
        self.inner.hub.raise();
        self.inner.others.wake_if(|w| w.run == id, |_| None);
        Ok(StoreWriter {
            writer,
            inner: Arc::clone(&self.inner),
            claims,
            inputs,
            closed: false,
        })
    }

    /// A new subscriber: its first look sees every run and track as changed.
    pub fn subscribe(&self) -> Subscription {
        Subscription {
            signal: self.inner.hub.subscribe(),
            slot: Arc::default(),
            waiting: None,
            inner: Arc::downgrade(&self.inner),
            tracks: BTreeMap::new(),
            runs: BTreeMap::new(),
            journal: None,
        }
    }

    /// Every run being written as it is now, in this process or another (as last polled), the runs seen
    /// closed and the current pointers, with every session's journal read now. The snapshot holds every run it
    /// names: gc leaves their files in place while it lives. A run gone since it was seen is left out, and a
    /// pointer layer naming one is dropped and its run listed in [StoreSnapshot::missing].
    pub fn snapshot(&self) -> Result<StoreSnapshot, StoreError> {
        self.snapshot_now()
    }

    /// The timeline at this moment: a [snapshot](Self::snapshot) with every track's current layers merged on read
    /// ([timeline](crate::timeline)). A layer naming a run whose folder is gone stays, its run
    /// [missing](crate::timeline::Missing::Gone).
    pub fn timeline(&self) -> Result<Timeline, StoreError> {
        let pointers = {
            let mut state = self.inner.lock_state();
            self.inner.refresh_journal(&mut state)?;
            state.pointers_shared()
        };
        Ok(Timeline::new(Arc::clone(&self.inner), pointers))
    }

    fn snapshot_now(&self) -> Result<StoreSnapshot, StoreError> {
        let entries = self.inner.entries();
        let pointers = {
            let mut state = self.inner.lock_state();
            self.inner.refresh_journal(&mut state)?;
            state.pointers()
        };
        let mut snap = StoreSnapshot::default();
        let mut holds = BTreeMap::new();
        let mut hold = |id: RunId| -> Result<bool, StoreError> {
            if holds.contains_key(&id) {
                return Ok(true);
            }
            match self.inner.holds.take(id) {
                Ok(h) => {
                    holds.insert(id, h);
                    Ok(true)
                }
                Err(StoreError::Runs(crate::RunRefused::NotFound { .. })) => Ok(false),
                Err(e) => Err(e),
            }
        };
        for (id, e) in entries {
            match e {
                Entry::Live(l) => {
                    let live = l.snapshot();
                    let mut ids = vec![live.run];
                    let mut backfill = live.backfill.as_deref();
                    while let Some(b) = backfill {
                        ids.push(b.run);
                        backfill = b.backfill.as_deref();
                    }
                    // a live run's files are read by path too: held like any other
                    let mut all = true;
                    for r in ids {
                        all &= hold(r)?;
                    }
                    if all {
                        snap.runs.insert(id, live);
                    }
                }
                Entry::Followed(s, _, _) => {
                    if hold(id)? {
                        snap.runs.insert(id, RunSnapshot::clone(&s));
                    }
                }
                Entry::Closed(_) => {
                    if hold(id)? {
                        snap.closed.insert(id);
                    }
                }
                Entry::Claimed => {}
            }
        }
        for (track, mut layers) in pointers {
            let mut kept = Vec::with_capacity(layers.len());
            for l in layers.drain(..) {
                if hold(l.run)? {
                    kept.push(l);
                } else {
                    snap.missing.insert(l.run);
                }
            }
            if !kept.is_empty() {
                snap.pointers.insert(track, kept);
            }
        }
        snap.holds = Arc::new(holds.into_values().collect());
        Ok(snap)
    }

    /// What run `id`'s definitions and typed items say: from its writer in this process, as last read while another
    /// process writes it, else read from its files, series in chains of their own included (a run of 1,000 tracks takes
    /// about 12 ms).
    pub fn described(&self, id: RunId) -> Result<Arc<Described>, StoreError> {
        if let Some(d) = self.inner.described_held(id) {
            return d;
        }
        let run = self.read_run(id)?;
        let mut d = run.events.described().clone();
        // a series in a chain of its own is defined there alone, and so may its clock be: a run of series only has no
        // events chain to define it
        for (track, chain) in &run.series {
            if d.track_by_id(*track).is_none()
                && let Some(def) = chain.described().track_by_id(*track)
            {
                let number = def.clock.get();
                if let Some(c) = chain.described().clocks.get(&number).filter(|_| !d.clocks.contains_key(&number)) {
                    let clock = DescribeOwned::Clock(crate::describe::clock_to_tape(number, c));
                    d.take(&clock.to_ww_bytes_owned().map_err(StoreError::Encode)?)?;
                }
                d.take(&DescribeOwned::Track(def.clone()).to_ww_bytes_owned().map_err(StoreError::Encode)?)?;
            }
        }
        Ok(Arc::new(d))
    }

    /// Read the run `id` from its files, held while the reader lives.
    pub fn read_run(&self, id: RunId) -> Result<HeldRun, StoreError> {
        let hold = self.inner.holds.take(id)?;
        let reader = RunReader::open_in(
            &RunDir::new(&self.inner.roots.runs, id),
            ReadMode::Prefix,
            (&self.inner.files, &self.inner.cache),
            &self.inner.verdicts,
        )?;
        Ok(HeldRun { reader, _hold: hold })
    }

    /// The runs of the store claiming id `id`, their own or an alias ([claims](crate::claims)).
    pub fn claim(&self, id: RunId) -> Result<Claim, StoreError> {
        self.inner.learn_known(Some(id))?;
        Ok(self.inner.lock_index().claim(id))
    }

    /// The runs of the store claiming an id of run record `record`, the 16 bytes a relation target names
    /// ([target_run](crate::read::target_run)), their own or an alias.
    pub fn claim_record(&self, record: [u8; 16]) -> Result<Claim, StoreError> {
        self.inner.learn_known(None)?;
        Ok(self.inner.lock_index().claim_record(record))
    }

    /// The runs whose run records name track `track` of run `run` as an input, by its id or one of its aliases: the
    /// reverse lineage map ([claims](crate::claims)).
    pub fn read_by(&self, run: RunId, track: TrackId) -> Result<ReadBy, StoreError> {
        self.inner.learn_known(Some(run))?;
        Ok(self.inner.lock_index().read_by(run, track))
    }

    /// Check the lineage of run `id` against its sources ([checkpoints](crate::checkpoints)): each checkpoint's source
    /// run is the one claiming its id ([Self::claim]), read with `checks`.
    ///
    /// [ChunkChecks::Strict] verifies whole source pieces, so it reports [SpanCheck::Damaged] per piece: a range whose
    /// own chunks are sound reads Damaged when it shares a piece with a damaged chunk.
    pub fn verify_lineage(&self, id: RunId, checks: ChunkChecks) -> Result<LineageCheck, StoreError> {
        let run = self.read_run(id)?;
        let mut sources: BTreeMap<RunId, (HeldRun, SourceProofs<crate::sources::PieceFile>)> = BTreeMap::new();
        let mut claims: BTreeMap<RunId, Claim> = BTreeMap::new();
        check_lineage(&run.events, checks, |c, hash, checks| {
            let claim = if let Some(claim) = claims.get(&c.run) {
                claim.clone()
            } else {
                let claim = self.claim(c.run)?;
                claims.insert(c.run, claim.clone());
                claim
            };
            let source = match claim {
                Claim::Run(source) => source,
                Claim::None => return Ok(SpanCheck::Absent(self.inner.not_here(c.run))),
                Claim::Ambiguous { claimants, count } => return Ok(SpanCheck::Absent(Absent::Ambiguous { claimants, count })),
            };
            let (reader, proofs) = match sources.entry(source) {
                std::collections::btree_map::Entry::Occupied(o) => o.into_mut(),
                std::collections::btree_map::Entry::Vacant(v) => match self.read_run(source) {
                    Ok(r) => v.insert((r, SourceProofs::default())),
                    Err(StoreError::Runs(crate::RunRefused::NotFound { .. })) => {
                        return Ok(SpanCheck::Absent(self.inner.not_here(source)));
                    }
                    Err(e) => return Err(e),
                },
            };
            check_span(reader.chain_of(c.track), c.track, c.first..c.end, hash, checks, proofs)
        })
    }

    /// What events track `track` of run `id` is read with at tick `at`: each context relation of its definition
    /// ([CONTEXT](crate::read::CONTEXT), no values), in its order, with the target state track's item in force there.
    /// A target names a run by its record ([target_run](crate::read::target_run)): the one run of the store claiming
    /// it ([Self::claim_record]) is read, this one or another; with none the state is None. Refused
    /// ([crate::Refused::AmbiguousTarget]) where several runs claim the record, and for a
    /// target that is not a state events track of its run.
    pub fn context_at(&self, id: RunId, track: TrackId, at: Tick) -> Result<Vec<crate::read::ContextAt>, StoreError> {
        let reader = self.read_run(id)?;
        let relations = reader.context_relations(track)?;
        if !relations.is_empty() {
            self.inner.learn_known(None)?;
        }
        let mut out = Vec::with_capacity(relations.len());
        for (relation, target) in relations {
            let claim = self.inner.lock_index().claim_record(target.run);
            let state = match claim {
                Claim::None => None,
                Claim::Run(one) if one == id => Some(reader.target_state(TrackId(target.track.get()), at)?),
                Claim::Run(one) => Some(self.read_run(one)?.target_state(TrackId(target.track.get()), at)?),
                Claim::Ambiguous { count, .. } => {
                    let why = crate::Refused::AmbiguousTarget { run: target.run, claimants: count };
                    return Err(StoreError::Refused(why));
                }
            };
            out.push(crate::read::ContextAt { relation, target, state });
        }
        Ok(out)
    }

    /// Read the run `id` and its backfill run, if it has one, from their files, held while the readers live: the
    /// lookups by relation value of a closed run ([HeldRelations::relations]) cover its late items.
    pub fn read_relations(&self, id: RunId) -> Result<HeldRelations, StoreError> {
        let run = self.read_run(id)?;
        let backfill = self.inner.lock_backfills().iter().find(|(_, of)| **of == id).map(|(b, _)| *b);
        let backfill = backfill.map(|b| self.read_run(b)).transpose()?;
        Ok(HeldRelations { run, backfill })
    }

    /// Recover run `id` of the run root, whose writer stopped before the finish, as [RunWriter::recover] does with
    /// `options` (the ones it was written with), and journal it closed, not complete: it may have lost open chunks. A
    /// user's command: it appends to the run's files. Refused for a run this store writes, and while a writer in another process holds it.
    pub fn recover(&self, id: RunId, options: &RunOptions) -> Result<RunClosed, StoreError> {
        self.recover_with(id, options, crate::recover::Breaks::Refuse)
    }

    /// [Self::recover], with `breaks` saying what to do where a track's newest value of a relation that never
    /// decreases is in a chunk that doesn't read ([RunWriter::recover_with]).
    pub fn recover_with(&self, id: RunId, options: &RunOptions, breaks: crate::recover::Breaks) -> Result<RunClosed, StoreError> {
        if self.inner.writes(id) {
            return Err(StoreError::Runs(crate::RunRefused::Writing { run: id }));
        }
        // gc leaves the files in place while they are written
        let hold = self.inner.holds.take(id)?;
        let done = RunWriter::recover_with(&self.inner.roots.runs, id, options, breaks)?;
        let extent = self.inner.extent_of(id);
        self.inner.lock_runs().insert(id, Entry::Closed(0));
        drop(hold);
        self.inner.hub.raise();
        self.inner.others.wake_if(|w| w.run == id, |_| None);
        self.inner.journal(JournalKindOwned::Finished { run: id, complete: false })?;
        if let Some(e) = extent {
            self.inner.journal(e)?;
        }
        Ok(done)
    }

    /// Hold run `id`: this store's gc leaves its files in place while the hold lives.
    pub fn hold(&self, id: RunId) -> Result<Hold, StoreError> {
        self.inner.holds.take(id)
    }

    /// Look for runs other processes write and read what they added, and what other sessions' journals gained,
    /// now: what the watcher thread does at each interval. True when anything changed; always false when
    /// [StoreOptions::follow] is [FollowOthers::Off].
    pub fn poll(&self) -> Result<bool, StoreError> {
        self.inner.poll()
    }

    /// The newest failure of each followed run's refresh since the last call; the watcher goes on after them.
    pub fn take_watch_failures(&self) -> BTreeMap<RunId, StoreError> {
        std::mem::take(&mut self.inner.lock_watch().failed)
    }

    /// Every session's journal entries in the run root, by session, each in the order written.
    pub fn journal(&self) -> Result<JournalRead, StoreError> {
        read_journals(&self.inner.roots.runs.join(JOURNAL_DIR))
    }

    /// Stop the watcher and finish this session's journal.
    ///
    /// # Panics
    ///
    /// When another thread panicked while holding the journal (a poisoned lock).
    pub fn close(mut self) -> Result<(), StoreError> {
        self.stop_watcher();
        let journal = std::mem::replace(&mut *self.inner.journal.held("no panic holds the journal"), JournalSlot::Closed);
        if let JournalSlot::Open(j) = journal {
            j.tape.close()?;
        }
        Ok(())
    }

    fn stop_watcher(&mut self) {
        *self.inner.stop.held("no panic holds the stop flag") = true;
        self.inner.stop_cv.notify_all();
        if let Some(t) = self.watcher.take() {
            // a watcher that panicked has nothing left to stop
            t.join().ok();
        }
    }
}

impl Drop for Store {
    /// Stops the watcher; the journal stays a partial file, read like a finished one.
    fn drop(&mut self) {
        self.stop_watcher();
    }
}

impl Drop for Inner {
    /// Wakes the subscribers and item waits waiting in a poll: the store is gone, so their next poll ends.
    fn drop(&mut self) {
        self.hub.raise();
        let lives: Vec<Arc<LiveRun>> = self
            .lock_runs()
            .values()
            .filter_map(|e| match e {
                Entry::Live(l) => Some(Arc::clone(l)),
                _ => None,
            })
            .collect();
        // woken with the run map let go, as every wake is
        for l in lives {
            l.end_waits(|_| WaitsEnded::StoreGone);
        }
        self.others.wake_if(|_| true, |_| Some(ItemsWait::StoreGone));
    }
}

impl Inner {
    fn lock_runs(&self) -> MutexGuard<'_, BTreeMap<RunId, Entry>> {
        self.runs.held("no panic holds the run map")
    }

    fn lock_watch(&self) -> MutexGuard<'_, Watcher> {
        self.watch.held("a watcher that panicked leaves its followers in no state to trust")
    }

    pub(crate) fn lock_state(&self) -> MutexGuard<'_, JournalState> {
        self.state.held("no panic holds the journal state")
    }

    fn lock_writing(&self) -> MutexGuard<'_, BTreeMap<RunId, Hold>> {
        self.writing.held("no panic holds the writing holds")
    }

    /// The entry of `id` in this process, if any: Some(true) when this process writes it.
    pub(crate) fn writes(&self, id: RunId) -> bool {
        matches!(self.lock_runs().get(&id), Some(Entry::Claimed | Entry::Live(_)))
    }

    /// Whether a writer holds run `id` now: this store writes it, or a writer in any process holds its writer lock.
    pub(crate) fn writer_on(&self, id: RunId) -> Result<bool, StoreError> {
        Ok(self.writes(id) || crate::recover::writer_holds(&RunDir::new(&self.roots.runs, id))?)
    }

    /// The writer's view of run `id` when this process writes it.
    pub(crate) fn live_of(&self, id: RunId) -> Option<Arc<LiveRun>> {
        match self.lock_runs().get(&id) {
            Some(Entry::Live(l)) => Some(Arc::clone(l)),
            _ => None,
        }
    }

    /// Run `id`'s definitions as this process holds them: from its writer here, or as last read while it is
    /// followed; None for a run read from its files.
    pub(crate) fn described_held(&self, id: RunId) -> Option<Result<Arc<Described>, StoreError>> {
        let live = match self.lock_runs().get(&id) {
            Some(Entry::Live(l)) => Arc::clone(l),
            Some(Entry::Followed(_, d, _)) => return Some(Ok(Arc::clone(d))),
            _ => return None,
        };
        Some(live.described())
    }

    /// Run `id` as last read while it is followed from another process.
    pub(crate) fn followed_of(&self, id: RunId) -> Option<Arc<RunSnapshot>> {
        match self.lock_runs().get(&id) {
            Some(Entry::Followed(s, _, _)) => Some(Arc::clone(s)),
            _ => None,
        }
    }

    /// Run `id` as its writer in this process has it now; None when no writer here has it.
    pub(crate) fn live_snapshot(&self, id: RunId) -> Option<RunSnapshot> {
        match self.lock_runs().get(&id) {
            Some(Entry::Live(l)) => Some(l.snapshot()),
            _ => None,
        }
    }

    /// The tracks of run `id` written in this process, as its writer has them now.
    pub(crate) fn live_tracks(&self, id: RunId) -> Option<BTreeSet<TrackId>> {
        match self.lock_runs().get(&id) {
            Some(Entry::Live(l)) => Some(l.snapshot().tracks.keys().copied().collect()),
            _ => None,
        }
    }

    pub(crate) fn lock_origin_cache(&self) -> MutexGuard<'_, crate::origin::OriginCache> {
        self.origin_cache.held("no panic holds the origin cache")
    }

    pub(crate) fn lock_readers(&self) -> MutexGuard<'_, Readers> {
        self.readers.held("no panic holds the run readers")
    }

    pub(crate) fn lock_backfills(&self) -> MutexGuard<'_, BTreeMap<RunId, RunId>> {
        self.backfills.held("no panic holds the backfill map")
    }

    pub(crate) fn lock_records(&self) -> MutexGuard<'_, BTreeMap<RunId, RunRecordOwned>> {
        self.records.held("no panic holds the run records")
    }

    pub(crate) fn lock_index(&self) -> MutexGuard<'_, crate::claims::RecordIndex> {
        self.index.held("no panic holds the record index")
    }

    /// Why run `id` is not here: gone, as the journal says, when it ever named it; else unresolved.
    pub(crate) fn not_here(&self, id: RunId) -> Absent {
        match self.lock_state().status_of(id) {
            Some((crate::journal::RunStatus::Live, _)) => Absent::Gone(Gone::Run { removed: None }),
            Some(removed) => Absent::Gone(Gone::Run { removed: Some(removed) }),
            None => Absent::Unresolved,
        }
    }

    /// Learn the records of the runs the store knows (the journal's, this process's) and hasn't learned yet
    /// ([claims](crate::claims)), and of run `named` from its folder when given; a run whose record doesn't read claims
    /// its own id only.
    pub(crate) fn learn_known(&self, named: Option<RunId>) -> Result<(), StoreError> {
        let (version, mut ids): (u64, Vec<RunId>) = {
            let mut state = self.lock_state();
            self.refresh_journal(&mut state)?;
            let version = state.version();
            // the runs of this process are learned as they begin; others come with a change of the journal
            let known = self.lock_index().learned_version == Some(version);
            (version, if known { Vec::new() } else { state.started().collect() })
        };
        let all = !ids.is_empty();
        if all {
            ids.extend(self.lock_runs().keys().copied());
        }
        // runs learned by their records elsewhere (a timeline, gc) since
        ids.extend(self.lock_index().unlearned());
        if let Some(id) = named
            && RunDir::new(&self.roots.runs, id).path().is_dir()
        {
            ids.push(id);
        }
        let unknown: Vec<RunId> = {
            let index = self.lock_index();
            ids.into_iter().filter(|id| index.needs(*id)).collect()
        };
        for id in unknown {
            if let Some(r) = self.record_of(id) {
                self.learn_record(id, &r);
            } else {
                self.lock_index().learn_id(id);
                continue;
            }
            // what it read, from its lineage track; a run that doesn't read now is learned again later
            let Ok(index) = self.run_index(id) else { continue };
            let events = &index.reader.events;
            let reads = if events.end() == ChainEnd::Unclosed {
                Reads::Open
            } else {
                Reads::Final
            };
            let read = match crate::input::run_lineage(events) {
                Ok(RunLineage::Kept { readers, .. }) => {
                    readers.iter().filter(|r| !r.checkpoints.is_empty()).map(|r| (r.run, r.track)).collect()
                }
                Ok(RunLineage::NotKept(off)) => vec![(off.run, off.track)],
                Ok(RunLineage::NoInputs) => Vec::new(),
                Err(_) => continue,
            };
            self.lock_index().learn_reads(id, read, reads);
        }
        if all {
            self.lock_index().learned_version = Some(version);
        }
        Ok(())
    }

    /// Keep run `id`'s record `record`, as read, and learn what it says of other runs.
    pub(crate) fn learn_record(&self, id: RunId, record: &RunRecordOwned) {
        self.lock_records().entry(id).or_insert_with(|| record.clone());
        self.lock_index().learn(id, record);
    }

    fn lock_pending(&self) -> MutexGuard<'_, BTreeMap<RunId, Vec<RunId>>> {
        self.pending.held("no panic holds the pending inputs")
    }

    pub(crate) fn lock_inputs(&self) -> MutexGuard<'_, BTreeMap<RunId, Vec<RunId>>> {
        self.inputs.held("no panic holds the input index")
    }

    /// Drop runs gc collected from the runs this process knows, and close their piece files, so a deterministic rerun
    /// may write them again and is read from its own files.
    pub(crate) fn forget_runs(&self, ids: &[RunId]) {
        for id in ids {
            self.files.forget(RunDir::new(&self.roots.runs, *id).path());
        }
        {
            let mut readers = self.lock_readers();
            for id in ids {
                readers.remove(*id);
            }
        }
        {
            let mut records = self.lock_records();
            for id in ids {
                records.remove(id);
            }
        }
        {
            let mut index = self.lock_index();
            for id in ids {
                index.forget(*id);
            }
        }
        {
            let mut backfills = self.lock_backfills();
            for id in ids {
                backfills.remove(id);
            }
        }
        let mut runs = self.lock_runs();
        for id in ids {
            if matches!(runs.get(id), Some(Entry::Closed(_) | Entry::Followed(..))) {
                runs.remove(id);
            }
        }
    }

    /// Tell subscribers something changed.
    pub(crate) fn raise(&self) {
        self.hub.raise();
    }

    pub(crate) fn files(&self) -> &Arc<OpenFiles> {
        &self.files
    }

    /// Where track `track` of run `run` is counted now, from memory: no file is read, but for the stamp of a run
    /// closed here, whose counts go once its files changed (another process reopened it).
    fn locate(&self, run: RunId, track: TrackId) -> Located {
        let live = {
            let runs = self.lock_runs();
            match runs.get(&run) {
                Some(Entry::Live(l)) => Arc::clone(l),
                Some(Entry::Followed(s, _, _)) => {
                    return s.tracks.get(&track).map_or(Located::NoSuchTrack, |t| {
                        Located::Followed(ItemCounts {
                            sealed: t.sealed_items(),
                            stable: t.stable_items(),
                            durable: t.durable_items(),
                        })
                    });
                }
                Some(Entry::Closed(_)) => {
                    let mut closed = self.lock_closed();
                    let Some((stamp, tracks)) = closed.get(&run) else {
                        return Located::ReadFiles;
                    };
                    // a stamp that doesn't read is no proof the files are as counted: read them
                    if crate::parts::Stamp::of(&RunDir::new(&self.roots.runs, run)).ok().as_ref() != Some(stamp) {
                        closed.remove(&run);
                        return Located::ReadFiles;
                    }
                    return tracks.get(&track).map_or(Located::NoSuchTrack, |c| Located::Closed(*c));
                }
                Some(Entry::Claimed) => {
                    // a backfill run is shown inside the run it is the backfill of
                    let backfill = runs.values().find_map(|e| match e {
                        Entry::Live(l) => l.backfill().filter(|b| b.run == run),
                        _ => None,
                    });
                    match backfill {
                        Some(b) => b,
                        None => return Located::NotYet,
                    }
                }
                None => return Located::ReadFiles,
            }
        };
        live.track(track).map_or(Located::NoSuchTrack, Located::Live)
    }

    fn lock_closed(&self) -> MutexGuard<'_, BTreeMap<RunId, ClosedCounts>> {
        self.closed.held("no panic holds the closed runs' counts")
    }

    fn entries(&self) -> Vec<(RunId, Entry)> {
        self.lock_runs().iter().map(|(id, e)| (*id, e.clone())).collect()
    }

    /// Append `kind` to this session's journal and take it into the merged state.
    pub(crate) fn journal(&self, kind: JournalKindOwned) -> Result<(), StoreError> {
        let mut state = self.lock_state();
        self.journal_locked(&mut state, kind)
    }

    /// As [Self::journal] with the state locked: a check on the state and the entry it allows are one critical
    /// section.
    pub(crate) fn journal_locked(&self, state: &mut JournalState, kind: JournalKindOwned) -> Result<(), StoreError> {
        let wall = (self.options.wall_ns)();
        let mut guard = self.journal.held("no panic holds the journal");
        if matches!(*guard, JournalSlot::NotYet) {
            let mut writer = self.start_journal(state)?;
            let format = JournalKindOwned::Format { version: JOURNAL_FORMAT };
            let lamport = state.next_lamport();
            let seq = write_entry(&mut writer, wall, lamport, &format)?;
            *guard = JournalSlot::Open(Box::new(writer));
            state.apply(self.session, JournalStamp { lamport, session: self.session, seq }, format);
        }
        let JournalSlot::Open(writer) = &mut *guard else {
            return Err(StoreError::Write(ww_tape::WriteError::Failed));
        };
        let lamport = state.next_lamport();
        let seq = write_entry(writer, (self.options.wall_ns)(), lamport, &kind)?;
        drop(guard);
        state.apply(self.session, JournalStamp { lamport, session: self.session, seq }, kind);
        self.journal_version.store(state.version(), std::sync::atomic::Ordering::Release);
        Ok(())
    }

    /// Open this session's journal file for appending, made where missing: locked first, then read to its end, so
    /// the entries written next follow those of earlier opens of the same session number.
    fn start_journal(&self, state: &mut JournalState) -> Result<JournalWriter, StoreError> {
        let dir = self.roots.runs.join(JOURNAL_DIR);
        let path = dir.join(journal_name(self.session));
        // the writer locks the file as it opens it, before anything is read
        let mut tape = match ww_tape_fs::writer::append(&path, self.options.journal_sync) {
            Ok(tape) => tape,
            Err(ww_tape::WriteError::Sink { error: ww_tape_fs::FsError::Locked(_), .. }) => {
                return Err(StoreError::Refused(Refused::Exists));
            }
            Err(e) => return Err(e.into()),
        };
        state.refresh(&dir)?;
        let start = std::fs::metadata(&path).map_err(io("reading the journal's length", &path))?.len();
        // named by the session and where the run starts, so a deterministic store journals the same bytes
        let mut seed = self.session.to_le_bytes().to_vec();
        seed.extend_from_slice(&start.to_le_bytes());
        tape.set_session(SessionTag::from_seed(&seed))?;
        JournalWriter::new(tape, state.entries_of(self.session))
    }

    /// Finish this session's journal file; the next entry opens it again.
    pub(crate) fn close_journal(&self) -> Result<(), StoreError> {
        let mut guard = self.journal.held("no panic holds the journal");
        if let JournalSlot::Open(j) = std::mem::replace(&mut *guard, JournalSlot::NotYet) {
            j.finish()?;
        }
        Ok(())
    }

    pub(crate) fn journal_sync(&self) -> SyncPolicy {
        self.options.journal_sync
    }

    pub(crate) fn wall_ns(&self) -> i64 {
        (self.options.wall_ns)()
    }

    /// Take in what other sessions' journals gained; true when pointers, deletions or collections changed.
    pub(crate) fn refresh_journal(&self, state: &mut JournalState) -> Result<bool, StoreError> {
        let before = state.version();
        state.refresh(&self.roots.runs.join(JOURNAL_DIR))?;
        self.journal_version.store(state.version(), std::sync::atomic::Ordering::Release);
        Ok(state.version() != before)
    }

    /// See [Store::poll]. Pollers take turns on the watcher; the run map is updated after, never with both held.
    fn poll(&self) -> Result<bool, StoreError> {
        if self.options.follow == FollowOthers::Off {
            return Ok(false);
        }
        let (mut skip, mut shown) = (BTreeSet::new(), BTreeSet::new());
        // a closed run is followed again once another process reopens it
        for (id, e) in self.lock_runs().iter() {
            match e {
                Entry::Followed(..) => _ = shown.insert(*id),
                Entry::Claimed | Entry::Live(_) => _ = skip.insert(*id),
                Entry::Closed(_) => {}
            }
        }
        let seen = self.lock_watch().poll(&self.roots.runs, &self.files, &self.verdicts, &skip, &shown)?;
        {
            // counts kept at this process's close are stale once a writer writes on
            let mut closed = self.lock_closed();
            for (id, _) in seen.iter().filter(|(_, s)| matches!(s, Seen::Followed(..) | Seen::Grown)) {
                closed.remove(id);
            }
        }
        let mut changed = apply(&mut self.lock_runs(), seen, |id| self.holds.take(id).ok());
        changed |= self.refresh_journal(&mut self.lock_state())?;
        if changed {
            self.hub.raise();
            self.others
                .wake_if(|w| !matches!(self.locate(w.run, w.track), Located::Followed(_) | Located::NotYet), |_| None);
        }
        Ok(changed)
    }
}

/// The producer a journal file names.
const JOURNAL_PRODUCER: &str = "eventfull store journal";

/// Append one entry to `writer`; returns its place in the file.
pub(crate) fn write_entry(writer: &mut JournalWriter, wall: i64, lamport: u64, kind: &JournalKindOwned) -> Result<u64, StoreError> {
    let item = JournalEntryOwned { wall: Tick(wall), lamport, kind: kind.clone() }
        .to_ww_bytes_owned()
        .map_err(StoreError::Encode)?;
    let mut buf = vec![0u8; item.len() + JOURNAL_BLOCK_OVERHEAD_BYTES];
    let mut b = BlockWriter::new(&mut buf, BlockKind::Records, writer.tape.next_id(), &[ww_tape::ClockNum::new(JOURNAL_CLOCK)])?;
    b.push(
        ww_tape::TrackNum::new(JOURNAL_TRACK),
        ClockTime::new(ww_tape::ClockNum::new(JOURNAL_CLOCK), wall),
        &[&item],
    )
    .map_err(push_error)?;
    let len = b.finish();
    writer
        .tape
        .write_block(&writer.defs, buf.get(..len).expect("a block writer reports a length within its buffer"))?;
    let seq = writer.entries;
    writer.entries += 1;
    Ok(seq)
}

/// Put what a watcher saw into the run map, only where the run is not this process's: one registered after
/// the watcher looked keeps its entry. A run followed is held (`hold`); one that can't be is left out. True when
/// anything changed.
fn apply(runs: &mut BTreeMap<RunId, Entry>, seen: Vec<(RunId, Seen)>, mut hold: impl FnMut(RunId) -> Option<Hold>) -> bool {
    let mut changed = false;
    for (id, s) in seen {
        let entry = match (runs.get(&id), s) {
            (Some(Entry::Followed(_, _, h)), Seen::Followed(snap, d)) => Entry::Followed(snap, d, h.clone()),
            (None | Some(Entry::Closed(_)), Seen::Followed(snap, d)) => match hold(id) {
                Some(h) => Entry::Followed(snap, d, h),
                None => continue,
            },
            (None | Some(Entry::Followed(..)), Seen::Closed) => Entry::Closed(0),
            (Some(Entry::Closed(seen)), Seen::Grown) => Entry::Closed(seen + 1),
            // first seen closed, with no entry: grown since
            (None, Seen::Grown) => Entry::Closed(1),
            _ => continue,
        };
        runs.insert(id, entry);
        changed = true;
    }
    changed
}

/// What a run written in a store tells it.
struct StoreRegistry(Weak<Inner>);

impl Registry for StoreRegistry {
    fn backfill_started(&self, id: RunId, of: RunId) -> Result<(), StoreError> {
        match self.0.upgrade() {
            Some(inner) => {
                let hold = inner.holds.take(id)?;
                inner.lock_writing().insert(id, hold);
                // the lock order is state, then pending, then inputs and backfills: pending is let go first here
                let read = inner.lock_pending().remove(&id);
                if let Some(read) = read {
                    // registered under the state lock, which delete and gc decide under
                    let _state = inner.lock_state();
                    inner.lock_inputs().insert(id, read);
                    inner.lock_backfills().insert(id, of);
                    inner.lock_index().learn_id(id);
                }
                let started = inner.journal(JournalKindOwned::Started { run: id });
                if started.is_err() {
                    inner.lock_writing().remove(&id);
                }
                started
            }
            // the store is gone: no journal to write
            None => Ok(()),
        }
    }

    fn run_ready(&self, id: RunId) {
        if let Some(inner) = self.0.upgrade() {
            inner.others.wake_if(|w| w.run == id, |_| None);
        }
    }
}

/// Poll until the store is dropped or stopped.
fn watch_loop(inner: &Weak<Inner>, every: Duration) {
    loop {
        let Some(i) = inner.upgrade() else { return };
        // a failed poll (the root unlisted for a moment) is tried again at the next interval
        i.poll().ok();
        let stop = i.stop.held("no panic holds the stop flag");
        let (stop, _) = i.stop_cv.wait_timeout_while(stop, every, |s| !*s).expect("no panic holds the stop flag");
        if *stop {
            return;
        }
    }
}

/// A run being written in a [Store]: a [RunWriter] (through `Deref`) whose start and finish are journalled.
pub struct StoreWriter {
    writer: RunWriter,
    inner: Arc<Inner>,
    /// The run's id and its backfill runs' that may come
    claims: Vec<RunId>,
    /// Holds of the inputs the run record names that the run root holds, until the run is done
    inputs: Vec<Hold>,
    /// Closed, as asked or aborted: a drop before ends the item waits on the run
    closed: bool,
}

impl Drop for StoreWriter {
    /// A writer dropped without a close ends the item waits on its run: no item comes any more.
    fn drop(&mut self) {
        if !self.closed {
            self.writer.live().end_waits(WaitsEnded::WriterGone);
        }
    }
}

/// A [RunReader] (through `Deref`) of a run the store holds while it lives.
pub struct HeldRun {
    reader: RunReader,
    _hold: Hold,
}

/// A run and its backfill run held for reading, see [Store::read_relations].
#[derive(Debug)]
pub struct HeldRelations {
    run: HeldRun,
    backfill: Option<HeldRun>,
}

impl HeldRelations {
    /// The run.
    pub fn run(&self) -> &RunReader {
        &self.run
    }

    /// Its backfill run, where its late items went; None when it has none.
    pub fn backfill(&self) -> Option<&RunReader> {
        self.backfill.as_deref()
    }

    /// The lookups by relation value of events track `track` ([Relations](crate::read::Relations)), over the run and
    /// its backfill run.
    pub fn relations(&self, track: TrackId) -> Result<crate::read::Relations<'_>, StoreError> {
        crate::read::Relations::of_chain(&self.run.events, self.backfill.as_ref().map(|b| &b.events), track)
    }
}

impl core::fmt::Debug for HeldRun {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("HeldRun").field("run", &self._hold.run()).finish_non_exhaustive()
    }
}

impl core::ops::Deref for HeldRun {
    type Target = RunReader;

    fn deref(&self) -> &RunReader {
        &self.reader
    }
}

impl core::ops::DerefMut for HeldRun {
    /// The reader, to follow a run still being written in place ([crate::read::ChainReader::refresh]).
    fn deref_mut(&mut self) -> &mut RunReader {
        &mut self.reader
    }
}

impl core::ops::Deref for StoreWriter {
    type Target = RunWriter;

    fn deref(&self) -> &RunWriter {
        &self.writer
    }
}

impl core::ops::DerefMut for StoreWriter {
    fn deref_mut(&mut self) -> &mut RunWriter {
        &mut self.writer
    }
}

impl StoreWriter {
    /// [RunWriter::open_input], the input learned at once as one this run reads ([Store::read_by]).
    pub fn open_input(
        &mut self,
        source: &crate::InputSource,
        track: TrackId,
        options: crate::InputOptions,
        cache: &Arc<ChunkCache>,
    ) -> Result<crate::InputReader, StoreError> {
        let reader = self.writer.open_input(source, track, options, cache)?;
        self.inner.lock_index().add_read(self.writer.id(), (source.run(), track));
        Ok(reader)
    }

    /// [RunWriter::close], journalled; refused as it is, the run still registered as being written.
    pub fn close(&mut self, how: CloseAs<'_>) -> Result<RunClosed, StoreError> {
        self.end_as(how.into())
    }

    /// [Self::close] as `how` says, a recovery's ending too: journalled complete only when closed.
    pub(crate) fn end_as(&mut self, how: crate::write::Ending<'_>) -> Result<RunClosed, StoreError> {
        let done = self.writer.end_as(how)?;
        self.closed = true;
        self.inner.closed(&self.claims, &done, how == crate::write::Ending::Closed)?;
        self.inputs.clear();
        Ok(done)
    }
}

impl Inner {
    /// The run of `claims` is `done`: it and the backfill runs it got are closed, the others never come. The journal
    /// takes a [Finished](JournalKindOwned::Finished) entry per closed run, `complete` unless aborted.
    fn closed(&self, claims: &[RunId], done: &RunClosed, complete: bool) -> Result<(), StoreError> {
        let mut backfill = done.backfill.as_deref();
        let mut ids = vec![done.id];
        while let Some(b) = backfill {
            ids.push(b.id);
            backfill = b.backfill.as_deref();
        }
        // read while the writer's holds keep the files: what a reader bounds a missing run by once they are gone
        let extents: Vec<Option<JournalKindOwned>> = ids.iter().map(|id| self.extent_of(*id)).collect();
        let lives: Vec<Arc<LiveRun>> = {
            let runs = self.lock_runs();
            let top = ids.first().and_then(|id| match runs.get(id) {
                Some(Entry::Live(l)) => Some(Arc::clone(l)),
                _ => None,
            });
            let mut lives = Vec::new();
            let mut at = top;
            while let Some(l) = at {
                at = l.backfill();
                lives.push(l);
            }
            lives
        };
        // without a stamp the counts can't be checked: waits read the files
        let stamps: Vec<(RunId, crate::parts::Stamp)> = lives
            .iter()
            .filter_map(|l| crate::parts::Stamp::of(&RunDir::new(&self.roots.runs, l.run)).ok().map(|s| (l.run, s)))
            .collect();
        {
            let mut closed = self.lock_closed();
            for l in &lives {
                if let Some((_, stamp)) = stamps.iter().find(|(run, _)| *run == l.run) {
                    closed.insert(l.run, (stamp.clone(), l.tracks().iter().map(|t| (t.id, t.counts())).collect()));
                }
            }
        }
        {
            // the watcher sees a change from these stamps on, even before its first look
            let mut watch = self.lock_watch();
            for (run, stamp) in stamps {
                watch.settle(run, stamp);
            }
        }
        {
            let mut runs = self.lock_runs();
            for id in claims {
                if ids.contains(id) {
                    runs.insert(*id, Entry::Closed(0));
                } else {
                    runs.remove(id);
                }
            }
        }
        let mut pending = self.lock_pending();
        for id in claims {
            pending.remove(id);
        }
        drop(pending);
        let released: Vec<Hold> = {
            let mut writing = self.lock_writing();
            claims.iter().filter_map(|id| writing.remove(id)).collect()
        };
        drop(released);
        self.hub.raise();
        for l in &lives {
            l.end_waits(WaitsEnded::Closed);
        }
        self.others.wake_if(|w| claims.contains(&w.run), |_| None);
        for (id, extent) in ids.into_iter().zip(extents) {
            self.journal(JournalKindOwned::Finished { run: id, complete })?;
            if let Some(e) = extent {
                self.journal(e)?;
            }
        }
        Ok(())
    }

    /// The [JournalKindOwned::Extent] of run `id` from its files: what its record covers and, per clock, the hull of
    /// every track's chunks. None, so readers take every tick, when the extent may be too small: the files don't
    /// read whole (damage, a chain failed or missing or not finished) or the run has more clocks than an extent holds.
    fn extent_of(&self, id: RunId) -> Option<JournalKindOwned> {
        let r =
            RunReader::open_in(&RunDir::new(&self.roots.runs, id), ReadMode::Prefix, (self.files(), &self.cache), &self.verdicts).ok()?;
        let chains = || std::iter::once(&r.events).chain(r.series.values());
        let whole = r.failed.is_empty() && r.missing.is_empty() && chains().all(|c| c.damage().is_empty() && c.end() != ChainEnd::Unclosed);
        if !whole {
            return None;
        }
        let mut hulls: BTreeMap<eventfull_time::ClockKey, (i64, i64)> = BTreeMap::new();
        for c in chains() {
            let d = c.described();
            for def in d.tracks.values() {
                let clock = d.clocks.get(&def.clock.get()).map(eventfull_time::Clock::key)?;
                for ch in c.chunks(crate::describe::track_def_id(def)) {
                    let (lo, hi) = (ch.first_tick, ch.latest_end.max(ch.last_tick.saturating_add(1)));
                    let h = hulls.entry(clock).or_insert((lo, hi));
                    *h = (h.0.min(lo), h.1.max(hi));
                }
            }
        }
        if hulls.len() > self.options.extent_clocks_max.min(crate::journal::EXTENT_CLOCKS_MAX) {
            return None;
        }
        let spans = hulls
            .into_iter()
            .map(|(clock, (a, b))| Some(eventfull_core::ClockSpan { clock, span: eventfull_time::TickSpan::new(Tick(a), Tick(b))? }))
            .collect::<Option<Vec<_>>>()?;
        let covers = crate::pointers::run_of(&r).and_then(|rec| rec.covers);
        Some(JournalKindOwned::Extent { run: id, covers, spans })
    }
}

/// Every run being written and the current pointers, at one moment, holding the runs it names.
#[derive(Debug, Clone, Default)]
pub struct StoreSnapshot {
    /// Runs being written, by id.
    pub runs: BTreeMap<RunId, RunSnapshot>,
    /// Runs seen with no writer while the store was open: read them from their files.
    pub closed: BTreeSet<RunId>,
    /// The layers of each track's current pointer, oldest first; every run they name is held.
    pub pointers: BTreeMap<TrackId, Vec<Layer>>,
    /// Runs a pointer names whose folder is gone: their layers are left out of [Self::pointers].
    pub missing: BTreeSet<RunId>,
    holds: Arc<Vec<Hold>>,
}

impl StoreSnapshot {
    /// The layers of `track`'s current pointer, oldest first; empty when it has none.
    pub fn layers(&self, track: TrackId) -> &[Layer] {
        self.pointers.get(&track).map_or(&[], Vec::as_slice)
    }
}

/// What changed since a [Subscription] last looked.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Change {
    /// A run seen for the first time, a writer took it or let it go, or its files changed while no writer was seen:
    /// `writer` says whether one holds it now.
    Run { run: RunId, writer: bool },
    /// A track was seen for the first time, or got items or chunks; `version` counts its changes. A track first seen
    /// may hold no item yet: a reader following another process's run can be raised for the track before its items
    /// reach the files, and is raised again when they do. A wait for items waits for them, not for the first change.
    Track { run: RunId, track: TrackId, version: u64 },
    /// Current pointers were set, or runs deleted or collected; `version` counts these changes.
    Journal { version: u64 },
}

impl Drop for Subscription {
    /// Its item wait goes with it.
    fn drop(&mut self) {
        self.forget_wait();
    }
}

/// What [Subscription::poll_changed] found.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Look {
    /// What changed since the last look, never empty.
    Changed(Vec<Change>),
    /// The store is gone: nothing changes any more.
    StoreGone,
}

/// What a wait for a track's item count ([Subscription::poll_items]) came to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ItemsWait {
    /// The count reached what was waited for: the count then, at least that.
    Reached(u64),
    /// The run is closed below the count waited for: its count at the close.
    Closed(u64),
    /// The run has no events track with this id.
    NoSuchTrack,
    /// The store holds no count of the run in memory: a run closed by another process or session, one written on since
    /// this store closed it, or none. Read its files ([Store::read_run]), which say which; a poll reads no file but
    /// the stamp of a run closed here.
    ReadFiles,
    /// The run's writer was dropped without closing it: no item comes any more.
    WriterGone,
    /// The store is gone.
    StoreGone,
}

/// Where a track is counted, as [Inner::locate] finds it.
enum Located {
    /// Written in this process: wait on the track.
    Live(Arc<LiveTrack>),
    /// Written by another process: its counts as last read.
    Followed(ItemCounts),
    /// Closed in this process: its counts at the close.
    Closed(ItemCounts),
    /// Registered and not made yet: a backfill run that may come.
    NotYet,
    NoSuchTrack,
    ReadFiles,
}

/// Where a subscription's item wait is kept.
enum Waiting {
    Track(Weak<LiveTrack>),
    Others,
}

/// One subscriber of a store's changes, see the [module docs](self).
pub struct Subscription {
    signal: Arc<Signal>,
    /// Its item wait's task and the answer an end left
    slot: Arc<WaitSlot>,
    /// Where its item wait is kept, and what it waits for
    waiting: Option<(Waiting, (RunId, TrackId, u64, Count))>,
    inner: Weak<Inner>,
    tracks: BTreeMap<(RunId, TrackId), u64>,
    runs: BTreeMap<RunId, (bool, u64)>,
    journal: Option<u64>,
}

impl Subscription {
    /// What changed since the last look; empty when nothing did. Never blocks on a writer.
    pub fn take(&mut self) -> Vec<Change> {
        self.signal.take();
        self.changes()
    }

    /// Wait until something changes or `timeout` is over, then as [Self::take].
    pub fn wait(&mut self, timeout: Duration) -> Vec<Change> {
        self.signal.wait(timeout);
        self.changes()
    }

    /// Run `f` on the writing thread at every change after a look (an egui repaint request); it must not block.
    pub fn on_change(&self, f: impl Fn() + Send + Sync + 'static) {
        self.signal.on_raise(Arc::new(f));
    }

    /// Ready with what changed since the last look, as [Self::take]; Pending until something changes, `cx`'s task
    /// woken then; [Look::StoreGone] once the store is gone. Cancel-safe: changes are found by comparing versions, so
    /// a future dropped before it is Ready leaves every change to the next look. One task waits at a time: a poll's
    /// task takes the place of the one before. A poll may hold the store for its length: if the last [Store] goes
    /// meanwhile, the store's teardown runs on the polling thread.
    pub fn poll_changed(&mut self, cx: &mut std::task::Context<'_>) -> std::task::Poll<Look> {
        use std::task::Poll;
        loop {
            if self.inner.strong_count() == 0 {
                return Poll::Ready(Look::StoreGone);
            }
            if self.signal.take() {
                let changes = self.changes();
                if !changes.is_empty() {
                    return Poll::Ready(Look::Changed(changes));
                }
            }
            #[cfg(test)]
            tests::pause();
            self.signal.set_task(cx.waker());
            // a raise between the look and the store of the task is seen here
            if !self.signal.is_raised() && self.inner.strong_count() > 0 {
                return Poll::Pending;
            }
        }
    }

    /// Ready once track `track` of run `run` holds `at_least` items by `count` ([ItemsWait::Reached]), or when the
    /// wait can no longer be met; Pending until then, `cx`'s task woken only when the count reaches `at_least`, the run
    /// closes, its writer is dropped or the store goes, never at a change below it. A push below every count waited
    /// for on its track costs three atomic loads. Answers from memory: a run closed in this process by its counts at
    /// the close, one the store holds no count of by [ItemsWait::ReadFiles]; no file is read. Leaves the
    /// subscription's flag alone: [Self::poll_changed] on the same subscription misses nothing. One count is waited
    /// for at a time: a poll takes the place of the one before.
    pub fn poll_items(
        &mut self,
        run: RunId,
        track: TrackId,
        at_least: u64,
        count: Count,
        cx: &mut std::task::Context<'_>,
    ) -> std::task::Poll<ItemsWait> {
        use std::task::Poll;
        let Some(inner) = self.inner.upgrade() else {
            self.forget_wait();
            return Poll::Ready(ItemsWait::StoreGone);
        };
        let want = (run, track, at_least, count);
        if self.waiting.as_ref().is_some_and(|(_, w)| *w != want) {
            // another wait than the one an end may have answered
            self.forget_wait();
        }
        if let Some(end) = self.slot.take_end() {
            self.forget_wait();
            return Poll::Ready(end);
        }
        self.slot.set_task(cx.waker());
        let (key, slot) = (Arc::as_ptr(&self.slot) as usize, Arc::clone(&self.slot));
        let wait = || ItemWait { key, at_least, count, slot: Arc::clone(&slot) };
        let done = loop {
            match inner.locate(run, track) {
                Located::Live(t) => {
                    self.move_wait(&inner, Waiting::Track(Arc::downgrade(&t)), want);
                    // set before the count is read: a change after the read finds the wait
                    if let Err(ended) = t.waits.set(wait()) {
                        break ended.answer(at_least, count);
                    }
                    #[cfg(test)]
                    tests::pause();
                    let n = t.counts().get(count);
                    if n >= at_least {
                        break ItemsWait::Reached(n);
                    }
                    return Poll::Pending;
                }
                Located::Followed(_) | Located::NotYet => {
                    self.move_wait(&inner, Waiting::Others, want);
                    inner.others.set(FollowedWait { run, track, wait: wait() });
                    #[cfg(test)]
                    tests::pause();
                    // read after the wait is set: a refresh after the read finds it
                    match inner.locate(run, track) {
                        Located::Followed(c) if c.get(count) >= at_least => break ItemsWait::Reached(c.get(count)),
                        Located::Followed(_) | Located::NotYet => return Poll::Pending,
                        // made meanwhile: wait on its track
                        Located::Live(_) => {}
                        Located::Closed(c) => break WaitsEnded::Closed(c).answer(at_least, count),
                        Located::NoSuchTrack => break ItemsWait::NoSuchTrack,
                        Located::ReadFiles => break ItemsWait::ReadFiles,
                    }
                }
                Located::Closed(c) => break WaitsEnded::Closed(c).answer(at_least, count),
                Located::NoSuchTrack => break ItemsWait::NoSuchTrack,
                Located::ReadFiles => break ItemsWait::ReadFiles,
            }
        };
        self.forget_wait();
        Poll::Ready(done)
    }

    /// Let go of the task a poll stored: its future is dropped before it was Ready, so nothing wakes it.
    pub fn cancel_wait(&mut self) {
        self.signal.clear_task();
        self.forget_wait();
    }

    /// Keep the item wait at `to` from now on, out of where it was.
    fn move_wait(&mut self, inner: &Inner, to: Waiting, want: (RunId, TrackId, u64, Count)) {
        let same = match (&self.waiting, &to) {
            (Some((Waiting::Track(a), _)), Waiting::Track(b)) => a.ptr_eq(b),
            (Some((Waiting::Others, _)), Waiting::Others) => true,
            _ => false,
        };
        if !same {
            self.remove_wait(inner);
        }
        self.waiting = Some((to, want));
    }

    /// Drop the item wait from where it is kept, its task and any answer an end left.
    fn forget_wait(&mut self) {
        if let Some(inner) = self.inner.upgrade() {
            self.remove_wait(&inner);
        }
        self.waiting = None;
        self.slot.clear_task();
        self.slot.take_end();
    }

    fn remove_wait(&mut self, inner: &Inner) {
        let key = Arc::as_ptr(&self.slot) as usize;
        match self.waiting.take() {
            Some((Waiting::Track(t), _)) => {
                if let Some(t) = t.upgrade() {
                    t.waits.remove(key);
                }
            }
            Some((Waiting::Others, _)) => inner.others.remove(key),
            None => {}
        }
    }

    fn changes(&mut self) -> Vec<Change> {
        let Some(inner) = self.inner.upgrade() else { return Vec::new() };
        let mut out = Vec::new();
        let version = inner.journal_version.load(std::sync::atomic::Ordering::Acquire);
        // a store whose journal has nothing yet has nothing to show at the first look
        if self.journal.replace(version).unwrap_or(0) != version {
            out.push(Change::Journal { version });
        }
        let mut versions = Vec::new();
        let mut entries = inner.entries();
        // a backfill run is reached through the run it is the backfill of
        entries.retain(|(_, e)| !matches!(e, Entry::Claimed));
        let mut i = 0;
        while let Some((run, entry)) = entries.get(i).cloned() {
            i += 1;
            let (writer, seen) = match entry {
                Entry::Closed(seen) => (false, seen),
                _ => (true, 0),
            };
            if self.runs.insert(run, (writer, seen)) != Some((writer, seen)) {
                out.push(Change::Run { run, writer });
            }
            versions.clear();
            match &entry {
                Entry::Live(l) => {
                    l.versions(&mut versions);
                    if let Some(b) = l.backfill()
                        && !entries.iter().any(|(id, _)| *id == b.run)
                    {
                        entries.push((b.run, Entry::Live(b)));
                    }
                }
                Entry::Followed(s, _, _) => versions.extend(s.tracks.values().map(|t| (t.id, t.version))),
                Entry::Closed(_) | Entry::Claimed => {}
            }
            for (track, version) in &versions {
                if self.tracks.insert((run, *track), *version) != Some(*version) {
                    out.push(Change::Track { run, track: *track, version: *version });
                }
            }
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    thread_local! {
        /// What this thread runs inside a poll of a [Subscription](super::Subscription), between its look and the
        /// store of its task: a pause point for the tests.
        pub(super) static PAUSE: std::cell::RefCell<Option<Box<dyn Fn()>>> = const { std::cell::RefCell::new(None) };
    }

    pub(super) fn pause() {
        PAUSE.with(|f| {
            if let Some(f) = f.borrow().as_ref() {
                f();
            }
        });
    }

    /// A waker that counts its wakes.
    #[derive(Default)]
    struct Wakes(std::sync::atomic::AtomicUsize);

    impl std::task::Wake for Wakes {
        fn wake(self: Arc<Self>) {
            self.0.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        }
    }

    /// A store with one live run and one events track of reorder window 0, its writer shared with a pause point.
    fn live_store(
        root: &std::path::Path,
        options: RunOptions,
    ) -> (Store, StoreWriter, std::rc::Rc<std::cell::RefCell<crate::EventsWriter>>) {
        use eventfull_core::{EventsDef, ProducerOwned};
        use shrink_wrap::prelude::UNib32;
        use ww_version::{FullVersionOwned, VersionOwned};
        let store = Store::open(StoreRoots::one(root), StoreOptions::deterministic()).expect("store");
        let record = RunRecordOwned {
            producer: ProducerOwned {
                id: "poll-test".into(),
                version: FullVersionOwned::new("eventfull_store".into(), VersionOwned::new(0, 1, 0)),
                git_sha: String::new(),
            },
            settings: None,
            inputs: vec![],
            covers: None,
            application: None,
            aliases: Vec::new(),
        };
        let mut writer = store.begin_run(&record, options).expect("run");
        let clock = Clock::with_tick_resolution(ClockKey(1), ClockOrigin::Boot, Rate::new(exact_units::Magnitude::pow10(9)), "host".into());
        writer.add_clock(&clock.expect("clock")).expect("clock added");
        let def = ww_tape::TrackDefOwned {
            number: ww_tape::TrackNum::new(1),
            key: ww_tape::track_key(0xabc, &[ww_tape::Segment::Name("rx")]),
            clock: ww_tape::ClockNum::new(1),
            dimensions: vec![],
            items: ww_tape::ItemsOwned::WireWeaver {
                api: FullVersionOwned::new("poll-test".into(), VersionOwned::new(1, 0, 0)),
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
        };
        let track = writer.add_events_track_with(&def, crate::EventsOptions { window: Some(0) }).expect("track");
        (store, writer, std::rc::Rc::new(std::cell::RefCell::new(track)))
    }

    /// Push one item at the poll's pause point, the first time it is reached.
    fn push_at_pause(track: &std::rc::Rc<std::cell::RefCell<crate::EventsWriter>>) {
        let (track, done) = (std::rc::Rc::clone(track), std::cell::Cell::new(false));
        PAUSE.with(|f| {
            *f.borrow_mut() = Some(Box::new(move || {
                if !done.replace(true) {
                    track.borrow_mut().push(Tick(1), Tick(1), 0, &[1]).expect("pushed");
                }
            }));
        });
    }

    /// A push between a poll's look and the store of its task is seen by the same poll: the raise found no task.
    #[test]
    fn a_change_between_the_look_and_the_task_is_seen_by_the_same_poll() {
        let root = tempfile::tempdir().expect("scratch");
        let (store, _writer, track) = live_store(root.path(), RunOptions::deterministic());
        let mut sub = store.subscribe();
        sub.take();
        push_at_pause(&track);
        let wakes = Arc::new(Wakes::default());
        let waker = std::task::Waker::from(Arc::clone(&wakes));
        let got = sub.poll_changed(&mut std::task::Context::from_waker(&waker));
        PAUSE.with(|f| f.borrow_mut().take());
        assert!(matches!(got, std::task::Poll::Ready(Look::Changed(ref c)) if !c.is_empty()), "{got:?}");
    }

    /// A wait the count reached leaves its track's list at the wake: later pushes look at no wait.
    #[test]
    fn a_reached_wait_leaves_the_list_at_its_wake() {
        let root = tempfile::tempdir().expect("scratch");
        let (store, writer, track) = live_store(root.path(), RunOptions::deterministic());
        let (run, id) = (writer.id(), track.borrow().id());
        let live = writer.writer.live().track(id).expect("the track");
        let mut sub = store.subscribe();
        let wakes = Arc::new(Wakes::default());
        let waker = std::task::Waker::from(Arc::clone(&wakes));
        assert!(sub.poll_items(run, id, 2, Count::Stable, &mut std::task::Context::from_waker(&waker)).is_pending());
        assert_eq!(live.waits.len(), 1);
        assert_eq!(live.waits.lowest_waited(Count::Stable), 2);
        track.borrow_mut().push(Tick(1), Tick(1), 0, &[1]).expect("pushed");
        assert_eq!(live.waits.len(), 1, "one of two");
        track.borrow_mut().push(Tick(2), Tick(2), 0, &[1]).expect("pushed");
        assert_eq!(wakes.0.load(std::sync::atomic::Ordering::SeqCst), 1);
        assert_eq!(live.waits.len(), 0, "woken and gone before its poll");
        assert_eq!(live.waits.lowest_waited(Count::Stable), u64::MAX, "no wait left: a push looks at none");
    }

    /// A waker that records, at each wake, whether the run's shared lock was free.
    struct LockProbe {
        free: Box<dyn Fn() -> bool + Send + Sync>,
        seen: Mutex<Vec<bool>>,
    }

    impl std::task::Wake for LockProbe {
        fn wake(self: Arc<Self>) {
            let free = (self.free)();
            self.seen.held("not poisoned").push(free);
        }
    }

    /// A wait for durable items is woken by a write of the live log, with the run's shared lock let go.
    #[test]
    fn a_durable_wait_is_woken_by_the_live_log_with_the_shared_lock_free() {
        let root = tempfile::tempdir().expect("scratch");
        let ns = Arc::new(std::sync::atomic::AtomicU64::new(0));
        let mut options = RunOptions::deterministic();
        options.live_log = Some(crate::LiveLog {
            latency: Duration::from_millis(50),
            clock: crate::LiveClock::Manual(Arc::clone(&ns)),
        });
        let (store, writer, track) = live_store(root.path(), options);
        let (run, id) = (writer.id(), track.borrow().id());
        let mut sub = store.subscribe();
        let probe = Arc::new(LockProbe {
            free: Box::new(writer.writer.lock_probe()),
            seen: Mutex::default(),
        });
        let waker = std::task::Waker::from(Arc::clone(&probe));
        let got = sub.poll_items(run, id, 1, Count::Durable, &mut std::task::Context::from_waker(&waker));
        assert!(got.is_pending(), "nothing pushed: {got:?}");
        // one push, then time passes with none: a chunk seals at thousands of items, so the wake can only come from
        // a write of the log at a tick
        track.borrow_mut().push(Tick(0), Tick(0), 0, &[1]).expect("pushed");
        assert!(probe.seen.held("not poisoned").is_empty(), "pushed, not in the files yet");
        for t in 1..20u64 {
            ns.store(t * 30_000_000, std::sync::atomic::Ordering::Release);
            writer.tick().expect("ticked");
            if !probe.seen.held("not poisoned").is_empty() {
                break;
            }
        }
        assert_eq!(*probe.seen.held("not poisoned"), vec![true], "one wake, the shared lock free");
        assert!(matches!(
            sub.poll_items(run, id, 1, Count::Durable, &mut std::task::Context::from_waker(&waker)),
            std::task::Poll::Ready(ItemsWait::Reached(_))
        ));
    }

    /// A push between an item wait's store and its read of the count is either read or wakes the task.
    #[test]
    fn a_push_between_the_wait_and_the_count_is_not_lost() {
        let root = tempfile::tempdir().expect("scratch");
        let (store, writer, track) = live_store(root.path(), RunOptions::deterministic());
        let (run, id) = (writer.id(), track.borrow().id());
        let mut sub = store.subscribe();
        push_at_pause(&track);
        let wakes = Arc::new(Wakes::default());
        let waker = std::task::Waker::from(Arc::clone(&wakes));
        let got = sub.poll_items(run, id, 1, Count::Stable, &mut std::task::Context::from_waker(&waker));
        PAUSE.with(|f| f.borrow_mut().take());
        let woken = wakes.0.load(std::sync::atomic::Ordering::SeqCst);
        assert!(matches!(got, std::task::Poll::Ready(ItemsWait::Reached(1))) || woken == 1, "{got:?}, {woken} wakes");
    }

    #[test]
    fn what_a_watcher_saw_never_replaces_a_run_of_this_process() {
        let root = tempfile::tempdir().expect("scratch");
        let id = |n| RunId { record: [n; 16], nonce: 0 };
        let lock = StoreLock::open(root.path()).expect("lock");
        let holds = Holds::new(root.path(), &lock);
        std::fs::create_dir(RunDir::new(root.path(), id(4)).path()).expect("folder");
        let mut runs = BTreeMap::new();
        runs.insert(id(1), Entry::Live(LiveRun::new(id(1), VerdictTable::new())));
        runs.insert(id(2), Entry::Claimed);
        runs.insert(id(3), Entry::Closed(0));
        let empty = |n| Arc::new(RunSnapshot { run: id(n), tracks: BTreeMap::new(), backfill: None });
        let seen = (1..=5).map(|n| (id(n), Seen::Followed(empty(n), Arc::default()))).collect();
        assert!(apply(&mut runs, seen, |r| holds.take(r).ok()));
        assert!(matches!(runs.get(&id(1)), Some(Entry::Live(_))));
        assert!(matches!(runs.get(&id(2)), Some(Entry::Claimed)));
        assert!(matches!(runs.get(&id(3)), Some(Entry::Closed(_))));
        assert!(matches!(runs.get(&id(4)), Some(Entry::Followed(..))), "a run of another process is shown, held");
        assert!(!holds.claim(id(4)), "a followed run is held");
        assert!(!runs.contains_key(&id(5)), "one that can't be held is left out");
        assert!(!apply(&mut runs, vec![(id(1), Seen::Closed)], |r| holds.take(r).ok()));
    }
}
