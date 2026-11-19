//! A store: runs under a run root, user data under a user root, and the store journal.
//!
//! The **run root** holds run folders and can be deleted and rebuilt; the **user root** holds what people make
//! (the user log, in a later piece) and can live in a git repo ([StoreRoots]). One path serves as both.
//!
//! Each [Store::open] is a store session with its own journal file, `<runs>/journal/<session>.wwt`, made at its
//! first entry: a tape of record blocks, one [JournalEntry](eventfull_core::JournalEntry) each, written as it happens. It records when a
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

use eventfull_core::{JOURNAL_FORMAT, JournalEntryOwned, JournalKindOwned, JournalStamp, Layer, RunId, RunRecordOwned, StoreNote, TrackId};
use eventfull_time::{Clock, ClockKey, ClockOrigin, Rate, Tick};
use shrink_wrap::prelude::*;
use ww_tape::{BlockKind, BlockWriter, ClockTime, Definitions, DescribeOwned, SessionTag, SyncPolicy, TapeWriter};
use ww_tape_fs::FileSink;

use crate::checkpoints::{Absent, Gone, LineageCheck, SourceProofs, SpanCheck, check_lineage, check_span};
use crate::claims::{Claim, ReadBy, Reads};
use crate::error::{Refused, StoreError, io, push_error};
use crate::follow::{Seen, Watcher};
use crate::holds::{Hold, Holds, StoreLock};
use crate::input::RunLineage;
use crate::journal::{JOURNAL_CLOCK, JOURNAL_DIR, JOURNAL_TRACK, JournalRead, JournalState, journal_name, read_journals};
use crate::layout::RunDir;
use crate::live::{CHUNK_CACHE_BYTES_DEFAULT, ChunkCache, LiveRun, RunSnapshot};
use crate::notify::{Attached, Hub, Registry, Signal};
use crate::parts::Readers;
use crate::read::{ChunkChecks, ReadMode, RunReader};
use crate::sources::{OPEN_FILES_MAX, OpenFiles};
use crate::timeline::Timeline;
use crate::verdicts::VerdictTable;
use crate::write::{RunFinished, RunOptions, RunWriter, unique_nonce};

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
        StoreRoots { runs: path.clone(), user: path }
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
    /// Most bytes of the sums of 128-item blocks kept apart from the chunk bodies ([crate::read::group_sums]), at
    /// most [GROUP_SUMS_BYTES_MAX](crate::GROUP_SUMS_BYTES_MAX). Stores and readers of one run root share them, under
    /// the least bound any of its stores set.
    pub group_sums_bytes_max: usize,
}

impl Default for StoreOptions {
    fn default() -> Self {
        StoreOptions {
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
        StoreOptions { session: Some(0), wall_ns: || 0, ..Self::default() }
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

/// A run as the store holds it.
#[derive(Debug, Clone)]
enum Entry {
    /// Registered by this process and not shown on its own: being made, a backfill run (shown inside the run
    /// it is the backfill of) or one that may still come.
    Claimed,
    /// Written in this process.
    Live(Arc<LiveRun>),
    /// Written by another process, as last read, held while followed.
    Followed(Arc<RunSnapshot>, Hold),
    /// Seen finished: read it from its files.
    Finished,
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
            ClockKey(ww_tape::UNIX_CLOCK_KEY),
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
        Ok(JournalWriter { tape, defs, entries })
    }

    /// A writer of a new file that is not in place yet.
    pub(crate) fn detached(tape: TapeWriter<FileSink>) -> Result<Self, StoreError> {
        Self::new(tape, 0)
    }

    pub(crate) fn finish(self) -> Result<(), StoreError> {
        self.tape.finish()?;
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
    /// Finished runs' files opened for timelines, at most [RUN_READERS_MAX](crate::timeline::RUN_READERS_MAX)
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
            .finish()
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
        Ok(Store { inner, watcher })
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
                    eventfull_core::RunStatus::Deleted => {
                        return Err(StoreError::Runs(crate::RunRefused::Deleted { run: i.run }));
                    }
                    eventfull_core::RunStatus::Collected => {
                        return Err(StoreError::Runs(crate::RunRefused::NotFound { run: i.run }));
                    }
                    // a run this root doesn't hold and never held: an input from elsewhere, lineage only
                    eventfull_core::RunStatus::Live | eventfull_core::RunStatus::Unknown(_) => {}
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
        let id = writer.dir().id();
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
        Ok(StoreWriter { writer, inner: Arc::clone(&self.inner), claims, inputs })
    }

    /// A new subscriber: its first look sees every run and track as changed.
    pub fn subscribe(&self) -> Subscription {
        Subscription {
            signal: self.inner.hub.subscribe(),
            inner: Arc::downgrade(&self.inner),
            tracks: BTreeMap::new(),
            runs: BTreeMap::new(),
            journal: None,
        }
    }

    /// Every run being written as it is now, in this process or another (as last polled), the runs seen
    /// finished and the current pointers, with every session's journal read now. The snapshot holds every run it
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
                Entry::Followed(s, _) => {
                    if hold(id)? {
                        snap.runs.insert(id, RunSnapshot::clone(&s));
                    }
                }
                Entry::Finished => {
                    if hold(id)? {
                        snap.finished.insert(id);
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

    /// Read the run `id` from its files, held while the reader lives.
    pub fn read_run(&self, id: RunId) -> Result<HeldRun, StoreError> {
        let hold = self.inner.holds.take(id)?;
        let reader = RunReader::open_in(
            &RunDir::new(&self.inner.roots.runs, id),
            ReadMode::Prefix,
            Arc::clone(&self.inner.files),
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
            let claim = match claims.get(&c.run) {
                Some(claim) => claim.clone(),
                None => {
                    let claim = self.claim(c.run)?;
                    claims.insert(c.run, claim.clone());
                    claim
                }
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
    /// ([Refused::AmbiguousTarget](crate::Refused::AmbiguousTarget)) where several runs claim the record, and for a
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
                Claim::Run(one) if one == id => Some(reader.target_state(TrackId(target.track), at)?),
                Claim::Run(one) => Some(self.read_run(one)?.target_state(TrackId(target.track), at)?),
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
    /// lookups by relation value of a finished run ([HeldRelations::relations]) cover its late items.
    pub fn read_relations(&self, id: RunId) -> Result<HeldRelations, StoreError> {
        let run = self.read_run(id)?;
        let backfill = self.inner.lock_backfills().iter().find(|(_, of)| **of == id).map(|(b, _)| *b);
        let backfill = backfill.map(|b| self.read_run(b)).transpose()?;
        Ok(HeldRelations { run, backfill })
    }

    /// Recover run `id` of the run root, whose writer stopped before the finish, as [RunWriter::recover] does with
    /// `options` (the ones it was written with), and journal it finished, not complete. A user's command: it appends
    /// to the run's files. Refused for a run this store writes, and while a writer in another process holds it.
    pub fn recover(&self, id: RunId, options: &RunOptions) -> Result<RunFinished, StoreError> {
        self.recover_with(id, options, crate::recover::Breaks::Refuse)
    }

    /// [Self::recover], with `breaks` saying what to do where a track's newest value of a relation that never
    /// decreases is in a chunk that doesn't read ([RunWriter::recover_with]).
    pub fn recover_with(&self, id: RunId, options: &RunOptions, breaks: crate::recover::Breaks) -> Result<RunFinished, StoreError> {
        if self.inner.writes(id) {
            return Err(StoreError::Runs(crate::RunRefused::Writing { run: id }));
        }
        // gc leaves the files in place while they are written
        let hold = self.inner.holds.take(id)?;
        let done = RunWriter::recover_with(&self.inner.roots.runs, id, options, breaks)?;
        let extent = self.inner.extent_of(id);
        self.inner.lock_runs().insert(id, Entry::Finished);
        drop(hold);
        self.inner.hub.raise();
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
    pub fn close(mut self) -> Result<(), StoreError> {
        self.stop_watcher();
        let journal = std::mem::replace(&mut *self.inner.journal.lock().expect("no panic holds the journal"), JournalSlot::Closed);
        if let JournalSlot::Open(j) = journal {
            j.tape.finish()?;
        }
        Ok(())
    }

    fn stop_watcher(&mut self) {
        *self.inner.stop.lock().expect("no panic holds the stop flag") = true;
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

impl Inner {
    fn lock_runs(&self) -> MutexGuard<'_, BTreeMap<RunId, Entry>> {
        self.runs.lock().expect("no panic holds the run map")
    }

    fn lock_watch(&self) -> MutexGuard<'_, Watcher> {
        self.watch.lock().expect("a watcher that panicked leaves its followers in no state to trust")
    }

    pub(crate) fn lock_state(&self) -> MutexGuard<'_, JournalState> {
        self.state.lock().expect("no panic holds the journal state")
    }

    fn lock_writing(&self) -> MutexGuard<'_, BTreeMap<RunId, Hold>> {
        self.writing.lock().expect("no panic holds the writing holds")
    }

    /// The entry of `id` in this process, if any: Some(true) when this process writes it.
    pub(crate) fn writes(&self, id: RunId) -> bool {
        matches!(self.lock_runs().get(&id), Some(Entry::Claimed | Entry::Live(_)))
    }

    /// The writer's view of run `id` when this process writes it.
    pub(crate) fn live_of(&self, id: RunId) -> Option<Arc<LiveRun>> {
        match self.lock_runs().get(&id) {
            Some(Entry::Live(l)) => Some(Arc::clone(l)),
            _ => None,
        }
    }

    /// Run `id` as last read while it is followed from another process.
    pub(crate) fn followed_of(&self, id: RunId) -> Option<Arc<RunSnapshot>> {
        match self.lock_runs().get(&id) {
            Some(Entry::Followed(s, _)) => Some(Arc::clone(s)),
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
        self.origin_cache.lock().expect("no panic holds the origin cache")
    }

    pub(crate) fn lock_readers(&self) -> MutexGuard<'_, Readers> {
        self.readers.lock().expect("no panic holds the run readers")
    }

    pub(crate) fn lock_backfills(&self) -> MutexGuard<'_, BTreeMap<RunId, RunId>> {
        self.backfills.lock().expect("no panic holds the backfill map")
    }

    pub(crate) fn lock_records(&self) -> MutexGuard<'_, BTreeMap<RunId, RunRecordOwned>> {
        self.records.lock().expect("no panic holds the run records")
    }

    pub(crate) fn lock_index(&self) -> MutexGuard<'_, crate::claims::RecordIndex> {
        self.index.lock().expect("no panic holds the record index")
    }

    /// Why run `id` is not here: gone, as the journal says, when it ever named it; else unresolved.
    pub(crate) fn not_here(&self, id: RunId) -> Absent {
        match self.lock_state().status_of(id) {
            Some((eventfull_core::RunStatus::Live, _)) => Absent::Gone(Gone::Run { removed: None }),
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
            match self.record_of(id) {
                Some(r) => self.learn_record(id, &r),
                None => {
                    self.lock_index().learn_id(id);
                    continue;
                }
            }
            // what it read, from its lineage track; a run that doesn't read now is learned again later
            let Ok(index) = self.run_index(id) else { continue };
            let events = &index.reader.events;
            let reads = if events.finish_state().is_some() {
                Reads::Final
            } else {
                Reads::Open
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
        self.pending.lock().expect("no panic holds the pending inputs")
    }

    pub(crate) fn lock_inputs(&self) -> MutexGuard<'_, BTreeMap<RunId, Vec<RunId>>> {
        self.inputs.lock().expect("no panic holds the input index")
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
            if matches!(runs.get(id), Some(Entry::Finished | Entry::Followed(..))) {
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
        let mut guard = self.journal.lock().expect("no panic holds the journal");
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
        let mut guard = self.journal.lock().expect("no panic holds the journal");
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
        for (id, e) in self.lock_runs().iter() {
            if matches!(e, Entry::Followed(..)) {
                shown.insert(*id)
            } else {
                skip.insert(*id)
            };
        }
        let seen = self.lock_watch().poll(&self.roots.runs, &self.files, &self.verdicts, &skip, &shown)?;
        let mut changed = apply(&mut self.lock_runs(), seen, |id| self.holds.take(id).ok());
        changed |= self.refresh_journal(&mut self.lock_state())?;
        if changed {
            self.hub.raise();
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
    let mut b = BlockWriter::new(&mut buf, BlockKind::Records, writer.tape.next_id(), &[JOURNAL_CLOCK])?;
    b.push(JOURNAL_TRACK, ClockTime::new(JOURNAL_CLOCK, wall), &[&item]).map_err(push_error)?;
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
            (Some(Entry::Followed(_, h)), Seen::Followed(snap)) => Entry::Followed(snap, h.clone()),
            (None, Seen::Followed(snap)) => match hold(id) {
                Some(h) => Entry::Followed(snap, h),
                None => continue,
            },
            (None | Some(Entry::Followed(..)), Seen::Finished) => Entry::Finished,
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
}

/// Poll until the store is dropped or stopped.
fn watch_loop(inner: &Weak<Inner>, every: Duration) {
    loop {
        let Some(i) = inner.upgrade() else { return };
        // a failed poll (the root unlisted for a moment) is tried again at the next interval
        i.poll().ok();
        let stop = i.stop.lock().expect("no panic holds the stop flag");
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
        self.inner.lock_index().add_read(self.writer.dir().id(), (source.run(), track));
        Ok(reader)
    }

    /// [RunWriter::finish], journalled; refused as it is while a handle is out, the run still registered as
    /// being written.
    pub fn finish(&mut self) -> Result<RunFinished, StoreError> {
        let done = self.writer.finish()?;
        self.inner.finished(&self.claims, &done, true)?;
        self.inputs.clear();
        Ok(done)
    }

    /// [RunWriter::abort], journalled.
    pub fn abort(&mut self, reason: &str) -> Result<RunFinished, StoreError> {
        let done = self.writer.abort(reason)?;
        self.inner.finished(&self.claims, &done, false)?;
        self.inputs.clear();
        Ok(done)
    }
}

impl Inner {
    /// The run of `claims` is `done`: it and the backfill runs it got are finished, the others never come.
    fn finished(&self, claims: &[RunId], done: &RunFinished, complete: bool) -> Result<(), StoreError> {
        let mut backfill = done.backfill.as_deref();
        let mut ids = vec![done.dir.id()];
        while let Some(b) = backfill {
            ids.push(b.dir.id());
            backfill = b.backfill.as_deref();
        }
        // read while the writer's holds keep the files: what a reader bounds a missing run by once they are gone
        let extents: Vec<Option<JournalKindOwned>> = ids.iter().map(|id| self.extent_of(*id)).collect();
        {
            let mut runs = self.lock_runs();
            for id in claims {
                if ids.contains(id) {
                    runs.insert(*id, Entry::Finished);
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
        let r = RunReader::open_in(&RunDir::new(&self.roots.runs, id), ReadMode::Prefix, Arc::clone(self.files()), &self.verdicts).ok()?;
        let chains = || std::iter::once(&r.events).chain(r.series.values());
        let whole = r.failed.is_empty() && r.missing.is_empty() && chains().all(|c| c.damage().is_empty() && c.finish_state().is_some());
        if !whole {
            return None;
        }
        let mut hulls: BTreeMap<eventfull_time::ClockKey, (i64, i64)> = BTreeMap::new();
        for c in chains() {
            let d = c.described();
            for def in d.tracks.values() {
                let clock = d.clocks.get(&def.clock.0).map(eventfull_time::Clock::key)?;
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
    /// Runs seen finished while the store was open: read them from their files.
    pub finished: BTreeSet<RunId>,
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
    /// A run seen for the first time, or seen finished.
    Run { run: RunId, finished: bool },
    /// A track was seen for the first time, or got items or chunks; `version` counts its changes. A track first seen
    /// may hold no item yet: a reader following another process's run can be raised for the track before its items
    /// reach the files, and is raised again when they do. A wait for items waits for them, not for the first change.
    Track { run: RunId, track: TrackId, version: u64 },
    /// Current pointers were set, or runs deleted or collected; `version` counts these changes.
    Journal { version: u64 },
}

/// One subscriber of a store's changes, see the [module docs](self).
pub struct Subscription {
    signal: Arc<Signal>,
    inner: Weak<Inner>,
    tracks: BTreeMap<(RunId, TrackId), u64>,
    runs: BTreeMap<RunId, bool>,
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
            let finished = matches!(entry, Entry::Finished);
            if self.runs.insert(run, finished) != Some(finished) {
                out.push(Change::Run { run, finished });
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
                Entry::Followed(s, _) => versions.extend(s.tracks.values().map(|t| (t.id, t.version))),
                Entry::Finished | Entry::Claimed => {}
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
        runs.insert(id(3), Entry::Finished);
        let empty = |n| Arc::new(RunSnapshot { run: id(n), tracks: BTreeMap::new(), backfill: None });
        let seen = (1..=5).map(|n| (id(n), Seen::Followed(empty(n)))).collect();
        assert!(apply(&mut runs, seen, |r| holds.take(r).ok()));
        assert!(matches!(runs.get(&id(1)), Some(Entry::Live(_))));
        assert!(matches!(runs.get(&id(2)), Some(Entry::Claimed)));
        assert!(matches!(runs.get(&id(3)), Some(Entry::Finished)));
        assert!(matches!(runs.get(&id(4)), Some(Entry::Followed(..))), "a run of another process is shown, held");
        assert!(!holds.claim(id(4)), "a followed run is held");
        assert!(!runs.contains_key(&id(5)), "one that can't be held is left out");
        assert!(!apply(&mut runs, vec![(id(1), Seen::Finished)], |r| holds.take(r).ok()));
    }
}
