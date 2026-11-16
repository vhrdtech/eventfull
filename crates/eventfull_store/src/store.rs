//! A store: results under a result root, user data under a user root, and the store journal.
//!
//! The **result root** holds result folders and can be deleted and rebuilt; the **user root** holds what people make
//! (the user log, in a later piece) and can live in a git repo ([StoreRoots]). One path serves as both.
//!
//! Each [Store::open] is a store session with its own journal file, `<results>/journal/<session>.wwt`, made at its
//! first entry: a tape of record blocks, one [JournalEntry](eventfull_core::JournalEntry) each, written as it happens. It records when a
//! result this session writes starts and finishes, the current pointers set and the results deleted and collected,
//! and travels only with the result root. The store merges every session's journal ([journal](crate::journal)).
//!
//! A current pointer names, per track identity, the results a reader of the track sees ([Store::set_pointer],
//! [Store::set_current]); it never names a result that doesn't read. A result is removed in two steps: [Store::delete]
//! marks it, [Store::gc] removes the files of deleted results that no pointer, no hold and no input of a kept result
//! names ([gc](crate::gc)). Reads through the store hold their results ([Store::read_result], [Store::snapshot]).
//!
//! Several openers of one result root, in one process or several, may each read, write their own results, set
//! pointers and delete through their own journals. Collecting files needs the root to one opener: every open holds
//! the root's store lock shared, gc needs it exclusively and refuses while anyone else has the root open
//! ([holds](crate::holds)).
//!
//! Results written in this process ([Store::begin_result]) are read live from their writers. The store registers such
//! a result, and each backfill result it may get, before anything of it is on disk; a backfill result is shown inside
//! the result it is the backfill of. With [StoreOptions::follow] a store also follows the results another process
//! writes, from their files ([ResultFollower](crate::ResultFollower)), never one it registered. Changes raise the store's
//! [Hub]; a [Subscription] says which results and tracks changed since it last looked.

use std::collections::{BTreeMap, BTreeSet};
use std::num::NonZeroUsize;
use std::path::PathBuf;
use std::sync::{Arc, Condvar, Mutex, MutexGuard, Weak};
use std::time::Duration;

use eventfull_core::{JOURNAL_FORMAT, JournalEntryOwned, JournalKindOwned, JournalStamp, Layer, ResultId, RunRecordOwned, TrackId};
use eventfull_time::Tick;
use shrink_wrap::prelude::*;
use ww_tape::{BlockKind, BlockWriter, ClockTime, RunTag, SyncPolicy, TapeWriter};

use crate::error::{Refused, StoreError, io, push_error};
use crate::follow::{Seen, Watcher};
use crate::holds::{Hold, Holds, StoreLock};
use crate::journal::{JOURNAL_CLOCK, JOURNAL_DIR, JOURNAL_TRACK, JournalRead, JournalState, journal_name, read_journals};
use crate::layout::ResultDir;
use crate::live::{CHUNK_CACHE_BYTES_DEFAULT, ChunkCache, LiveResult, ResultSnapshot};
use crate::notify::{Attached, Hub, Registry, Signal};
use crate::read::{ReadMode, ResultReader};
use crate::sources::{OPEN_FILES_MAX, OpenFiles};
use crate::write::{ResultFinished, ResultOptions, ResultWriter, unique_nonce};

/// A watcher thread's usual interval ([FollowOthers::Every]): the result root is polled every 50 ms.
pub const POLL_INTERVAL_DEFAULT: Duration = Duration::from_millis(50);
/// Bytes of a journal block besides its entry: block and record headers.
const JOURNAL_BLOCK_OVERHEAD_BYTES: usize = 256;

/// Where a store keeps what can be rebuilt and what cannot.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StoreRoots {
    /// Result folders, derived blobs and the store journal.
    pub results: PathBuf,
    /// The user log.
    pub user: PathBuf,
}

impl StoreRoots {
    /// One folder for both.
    pub fn one(path: impl Into<PathBuf>) -> Self {
        let path = path.into();
        StoreRoots { results: path.clone(), user: path }
    }
}

/// How a [Store] runs.
#[derive(Debug, Clone)]
pub struct StoreOptions {
    /// The session's number, its journal file's name; None for one no other session is likely to pick.
    pub session: Option<u64>,
    /// Nanoseconds since the Unix epoch, for journal entries.
    pub wall_ns: fn() -> i64,
    /// Whether and how results other processes write in the result root are followed.
    pub follow: FollowOthers,
    /// Budget of the chunk cache readers share.
    pub chunk_cache_bytes: usize,
    /// Most piece files open at once for reads.
    pub open_files_max: NonZeroUsize,
    /// When the journal is synced to disk.
    pub journal_sync: SyncPolicy,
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
        }
    }
}

impl StoreOptions {
    /// Same calls, same bytes: session 0, wall time 0.
    pub fn deterministic() -> Self {
        StoreOptions { session: Some(0), wall_ns: || 0, ..Self::default() }
    }
}

/// Whether a store follows the results other processes write in its result root.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum FollowOthers {
    /// Only results written in this process are shown.
    #[default]
    Off,
    /// Followed at each [Store::poll].
    OnPoll,
    /// Followed by a watcher thread that polls the result root at this interval, and at each [Store::poll].
    Every(Duration),
}

/// Nanoseconds since the Unix epoch by the system clock; 0 before it, the most an i64 holds after 2262.
pub fn system_wall_ns() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| i64::try_from(d.as_nanos()).unwrap_or(i64::MAX))
}

/// A result as the store holds it.
#[derive(Debug, Clone)]
enum Entry {
    /// Registered by this process and not shown on its own: being made, a backfill result (shown inside the result
    /// it is the backfill of) or one that may still come.
    Claimed,
    /// Written in this process.
    Live(Arc<LiveResult>),
    /// Written by another process, as last read.
    /// Written by another process, as last read, held while followed.
    Followed(Arc<ResultSnapshot>, Hold),
    /// Seen finished: read it from its files.
    Finished,
}

/// This session's journal file and the number of entries in it.
pub(crate) struct JournalWriter {
    tape: TapeWriter,
    /// Locked while this session appends, so two opens of one session number never write the file at once; none for
    /// a file not yet in place
    _lock: Option<std::fs::File>,
    entries: u64,
}

impl JournalWriter {
    /// A writer of a new file that is not in place yet.
    pub(crate) fn detached(tape: TapeWriter) -> Self {
        JournalWriter { tape, _lock: None, entries: 0 }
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
    options: StoreOptions,
    pub(crate) session: u64,
    files: Arc<OpenFiles>,
    cache: Arc<ChunkCache>,
    hub: Arc<Hub>,
    /// The merged journal; taken before `journal` when both are
    pub(crate) state: Mutex<JournalState>,
    journal: Mutex<JournalSlot>,
    pub(crate) holds: Arc<Holds>,
    /// The journal state's version as last changed, read without its lock
    journal_version: std::sync::atomic::AtomicU64,
    /// Held shared while the store is open
    pub(crate) store_lock: StoreLock,
    /// Holds of the results this session writes, until they finish
    writing: Mutex<BTreeMap<ResultId, Hold>>,
    /// The results each result's run record names as inputs, by result, as read
    pub(crate) inputs: Mutex<BTreeMap<ResultId, Vec<ResultId>>>,
    /// The inputs of backfill results this process may start, put in `inputs` when one starts
    pending: Mutex<BTreeMap<ResultId, Vec<ResultId>>>,
    results: Mutex<BTreeMap<ResultId, Entry>>,
    watch: Mutex<Watcher>,
    stop: Mutex<bool>,
    stop_cv: Condvar,
}

/// A store of results, see the [module docs](self).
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
    /// Open the store at `roots`, made where missing, holding the result root's store lock shared ([holds](crate::holds))
    /// and reading every session's journal. Waits while a gc of another opener runs.
    pub fn open(roots: StoreRoots, options: StoreOptions) -> Result<Self, StoreError> {
        for dir in [&roots.results, &roots.user, &roots.results.join(JOURNAL_DIR)] {
            std::fs::create_dir_all(dir).map_err(io("creating a store folder", dir))?;
        }
        let session = options.session.unwrap_or_else(unique_nonce);
        let store_lock = StoreLock::open(&roots.results)?;
        let holds = Holds::new(&roots.results, &store_lock);
        let mut state = JournalState::default();
        state.refresh(&roots.results.join(JOURNAL_DIR))?;
        let files = OpenFiles::new(options.open_files_max);
        let inner = Arc::new(Inner {
            cache: ChunkCache::new(options.chunk_cache_bytes, Arc::clone(&files)),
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
            results: Mutex::default(),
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

    /// This session's number: its journal is `<results>/journal/<session in 16 hex digits>.wwt`.
    pub fn session(&self) -> u64 {
        self.inner.session
    }

    /// The chunk cache readers of this store share.
    pub fn cache(&self) -> &Arc<ChunkCache> {
        &self.inner.cache
    }

    /// The bounded set of files reads open.
    pub fn files(&self) -> &Arc<OpenFiles> {
        &self.inner.files
    }

    /// Start writing the result of `run` in the result root: registered before its folder is made, journalled as
    /// started, raising the store's subscribers at every change. Refused when the result is registered or on disk
    /// already, and when its run record names a deleted result as an input (no run reads a deleted result; a result
    /// read later is kept by gc). The inputs the result root holds are held until the result is done.
    pub fn begin_result(&self, run: &RunRecordOwned, options: ResultOptions) -> Result<StoreWriter, StoreError> {
        let claims = ResultWriter::ids_of(run, &options)?;
        // inputs are held before they are checked: gc claims only results nobody holds
        let mut inputs = Vec::new();
        for i in &run.inputs {
            match self.inner.holds.take(i.result) {
                Ok(h) => inputs.push(h),
                // checked against the journal below: collected, or never here
                Err(StoreError::Results(crate::ResultRefused::NotFound { .. })) => {}
                Err(e) => return Err(e),
            }
        }
        {
            // checked and registered in one step under the state lock, which delete and gc decide under
            let mut state = self.inner.lock_state();
            self.inner.refresh_journal(&mut state)?;
            for i in &run.inputs {
                match state.status(i.result) {
                    eventfull_core::ResultStatus::Deleted => {
                        return Err(StoreError::Results(crate::ResultRefused::Deleted { result: i.result }));
                    }
                    eventfull_core::ResultStatus::Collected => {
                        return Err(StoreError::Results(crate::ResultRefused::NotFound { result: i.result }));
                    }
                    // a result this root doesn't hold and never held: an input from elsewhere, lineage only
                    eventfull_core::ResultStatus::Live | eventfull_core::ResultStatus::Unknown(_) => {}
                }
            }
            let mut results = self.inner.lock_results();
            if claims.iter().any(|id| results.contains_key(id)) {
                return Err(StoreError::Refused(Refused::Exists));
            }
            results.extend(claims.iter().map(|id| (*id, Entry::Claimed)));
            drop(results);
            let mut read: Vec<ResultId> = run.inputs.iter().map(|i| i.result).collect();
            let mut pending = self.inner.lock_pending();
            for (n, id) in claims.iter().enumerate() {
                if n == 0 {
                    self.inner.lock_inputs().insert(*id, read.clone());
                } else {
                    pending.insert(*id, read.clone());
                }
                // the backfill result of this one reads it
                read.push(*id);
            }
        }
        let unclaim = |e| {
            let mut results = self.inner.lock_results();
            for id in &claims {
                results.remove(id);
                self.inner.lock_inputs().remove(id);
                self.inner.lock_pending().remove(id);
            }
            e
        };
        let writer = ResultWriter::create(&self.inner.roots.results, run, options).map_err(unclaim)?;
        let id = writer.dir().id();
        let started = self.inner.holds.take(id).and_then(|h| {
            self.inner.lock_writing().insert(id, h);
            self.inner.journal(JournalKindOwned::Started { result: id })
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
        self.inner.lock_results().insert(id, Entry::Live(live));
        self.inner.hub.raise();
        Ok(StoreWriter { writer, inner: Arc::clone(&self.inner), claims, inputs })
    }

    /// A new subscriber: its first look sees every result and track as changed.
    pub fn subscribe(&self) -> Subscription {
        Subscription {
            signal: self.inner.hub.subscribe(),
            inner: Arc::downgrade(&self.inner),
            tracks: BTreeMap::new(),
            results: BTreeMap::new(),
            journal: None,
        }
    }

    /// Every result being written as it is now, in this process or another (as last polled), the results seen
    /// finished and the current pointers, with every session's journal read now. The snapshot holds every result it
    /// names: gc leaves their files in place while it lives. A result gone since it was seen is left out, and a
    /// pointer layer naming one is dropped and its result listed in [StoreSnapshot::missing].
    pub fn snapshot(&self) -> Result<StoreSnapshot, StoreError> {
        let entries = self.inner.entries();
        let pointers = {
            let mut state = self.inner.lock_state();
            self.inner.refresh_journal(&mut state)?;
            state.pointers()
        };
        let mut snap = StoreSnapshot::default();
        let mut holds = BTreeMap::new();
        let mut hold = |id: ResultId| -> Result<bool, StoreError> {
            if holds.contains_key(&id) {
                return Ok(true);
            }
            match self.inner.holds.take(id) {
                Ok(h) => {
                    holds.insert(id, h);
                    Ok(true)
                }
                Err(StoreError::Results(crate::ResultRefused::NotFound { .. })) => Ok(false),
                Err(e) => Err(e),
            }
        };
        for (id, e) in entries {
            match e {
                Entry::Live(l) => {
                    let live = l.snapshot();
                    let mut ids = vec![live.result];
                    let mut backfill = live.backfill.as_deref();
                    while let Some(b) = backfill {
                        ids.push(b.result);
                        backfill = b.backfill.as_deref();
                    }
                    // a live result's files are read by path too: held like any other
                    let mut all = true;
                    for r in ids {
                        all &= hold(r)?;
                    }
                    if all {
                        snap.results.insert(id, live);
                    }
                }
                Entry::Followed(s, _) => {
                    if hold(id)? {
                        snap.results.insert(id, ResultSnapshot::clone(&s));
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
                if hold(l.result)? {
                    kept.push(l);
                } else {
                    snap.missing.insert(l.result);
                }
            }
            if !kept.is_empty() {
                snap.pointers.insert(track, kept);
            }
        }
        snap.holds = Arc::new(holds.into_values().collect());
        Ok(snap)
    }

    /// Read the result `id` from its files, held while the reader lives.
    pub fn read_result(&self, id: ResultId) -> Result<HeldResult, StoreError> {
        let hold = self.inner.holds.take(id)?;
        let reader =
            ResultReader::open_with(&ResultDir::new(&self.inner.roots.results, id), ReadMode::Prefix, Arc::clone(&self.inner.files))?;
        Ok(HeldResult { reader, _hold: hold })
    }

    /// Hold result `id`: this store's gc leaves its files in place while the hold lives.
    pub fn hold(&self, id: ResultId) -> Result<Hold, StoreError> {
        self.inner.holds.take(id)
    }

    /// Look for results other processes write and read what they added, and what other sessions' journals gained,
    /// now: what the watcher thread does at each interval. True when anything changed; always false when
    /// [StoreOptions::follow] is [FollowOthers::Off].
    pub fn poll(&self) -> Result<bool, StoreError> {
        self.inner.poll()
    }

    /// The newest failure of each followed result's refresh since the last call; the watcher goes on after them.
    pub fn take_watch_failures(&self) -> BTreeMap<ResultId, StoreError> {
        std::mem::take(&mut self.inner.lock_watch().failed)
    }

    /// Every session's journal entries in the result root, by session, each in the order written.
    pub fn journal(&self) -> Result<JournalRead, StoreError> {
        read_journals(&self.inner.roots.results.join(JOURNAL_DIR))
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
    fn lock_results(&self) -> MutexGuard<'_, BTreeMap<ResultId, Entry>> {
        self.results.lock().expect("no panic holds the result map")
    }

    fn lock_watch(&self) -> MutexGuard<'_, Watcher> {
        self.watch.lock().expect("a watcher that panicked leaves its followers in no state to trust")
    }

    pub(crate) fn lock_state(&self) -> MutexGuard<'_, JournalState> {
        self.state.lock().expect("no panic holds the journal state")
    }

    fn lock_writing(&self) -> MutexGuard<'_, BTreeMap<ResultId, Hold>> {
        self.writing.lock().expect("no panic holds the writing holds")
    }

    /// The entry of `id` in this process, if any: Some(true) when this process writes it.
    pub(crate) fn writes(&self, id: ResultId) -> bool {
        matches!(self.lock_results().get(&id), Some(Entry::Claimed | Entry::Live(_)))
    }

    /// The tracks of result `id` written in this process, as its writer has them now.
    pub(crate) fn live_tracks(&self, id: ResultId) -> Option<BTreeSet<TrackId>> {
        match self.lock_results().get(&id) {
            Some(Entry::Live(l)) => Some(l.snapshot().tracks.keys().copied().collect()),
            _ => None,
        }
    }

    fn lock_pending(&self) -> MutexGuard<'_, BTreeMap<ResultId, Vec<ResultId>>> {
        self.pending.lock().expect("no panic holds the pending inputs")
    }

    pub(crate) fn lock_inputs(&self) -> MutexGuard<'_, BTreeMap<ResultId, Vec<ResultId>>> {
        self.inputs.lock().expect("no panic holds the input index")
    }

    /// Drop results gc collected from the results this process knows, so a deterministic rerun may write them again.
    pub(crate) fn forget_results(&self, ids: &[ResultId]) {
        let mut results = self.lock_results();
        for id in ids {
            if matches!(results.get(id), Some(Entry::Finished | Entry::Followed(..))) {
                results.remove(id);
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

    fn entries(&self) -> Vec<(ResultId, Entry)> {
        self.lock_results().iter().map(|(id, e)| (*id, e.clone())).collect()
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
        let dir = self.roots.results.join(JOURNAL_DIR);
        let path = dir.join(journal_name(self.session));
        let lock = std::fs::File::options()
            .create(true)
            .append(true)
            .open(&path)
            .map_err(io("opening the journal", &path))?;
        match lock.try_lock() {
            Ok(()) => {}
            Err(std::fs::TryLockError::WouldBlock) => return Err(StoreError::Refused(Refused::Exists)),
            Err(std::fs::TryLockError::Error(e)) => return Err(io("locking the journal", &path)(e)),
        }
        state.refresh(&dir)?;
        let start = lock.metadata().map_err(io("reading the journal's length", &path))?.len();
        let mut tape = TapeWriter::append(&path, self.options.journal_sync)?;
        // named by the session and where the run starts, so a deterministic store journals the same bytes
        let mut seed = self.session.to_le_bytes().to_vec();
        seed.extend_from_slice(&start.to_le_bytes());
        tape.set_run(RunTag::from_seed(&seed))?;
        write_head(&mut tape)?;
        Ok(JournalWriter { tape, _lock: Some(lock), entries: state.entries_of(self.session) })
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
        state.refresh(&self.roots.results.join(JOURNAL_DIR))?;
        self.journal_version.store(state.version(), std::sync::atomic::Ordering::Release);
        Ok(state.version() != before)
    }

    /// See [Store::poll]. Pollers take turns on the watcher; the result map is updated after, never with both held.
    fn poll(&self) -> Result<bool, StoreError> {
        if self.options.follow == FollowOthers::Off {
            return Ok(false);
        }
        let (mut skip, mut shown) = (BTreeSet::new(), BTreeSet::new());
        for (id, e) in self.lock_results().iter() {
            if matches!(e, Entry::Followed(..)) {
                shown.insert(*id)
            } else {
                skip.insert(*id)
            };
        }
        let seen = self.lock_watch().poll(&self.roots.results, &self.files, &skip, &shown)?;
        let mut changed = apply(&mut self.lock_results(), seen, |id| self.holds.take(id).ok());
        changed |= self.refresh_journal(&mut self.lock_state())?;
        if changed {
            self.hub.raise();
        }
        Ok(changed)
    }
}

/// Name of the producer a journal's describe block names.
const JOURNAL_PRODUCER: &str = "eventfull store journal";
/// A journal's describe block: one record.
const JOURNAL_HEAD_BYTES: usize = 256;

/// Start a run of a journal file with a describe block: on a file, a run appended after another starts with one.
pub(crate) fn write_head(tape: &mut TapeWriter) -> Result<(), StoreError> {
    let record = ww_tape::DescribeOwned::Producer(ww_tape::ProducerOwned { name: JOURNAL_PRODUCER.to_owned() })
        .to_ww_bytes_owned()
        .map_err(StoreError::Encode)?;
    let mut buf = vec![0u8; JOURNAL_HEAD_BYTES + record.len()];
    let mut b = BlockWriter::new(&mut buf, BlockKind::Describe, tape.next_id(), &[])?;
    b.push_describe(&[&record]).map_err(|ww_tape::Full| StoreError::Refused(Refused::TooMany))?;
    let len = b.finish();
    tape.write_block(buf.get(..len).expect("a block writer reports a length within its buffer"))?;
    Ok(())
}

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
        .write_block(buf.get(..len).expect("a block writer reports a length within its buffer"))?;
    let seq = writer.entries;
    writer.entries += 1;
    Ok(seq)
}

/// Put what a watcher saw into the result map, only where the result is not this process's: one registered after
/// the watcher looked keeps its entry. A result followed is held (`hold`); one that can't be is left out. True when
/// anything changed.
fn apply(results: &mut BTreeMap<ResultId, Entry>, seen: Vec<(ResultId, Seen)>, mut hold: impl FnMut(ResultId) -> Option<Hold>) -> bool {
    let mut changed = false;
    for (id, s) in seen {
        let entry = match (results.get(&id), s) {
            (Some(Entry::Followed(_, h)), Seen::Followed(snap)) => Entry::Followed(snap, h.clone()),
            (None, Seen::Followed(snap)) => match hold(id) {
                Some(h) => Entry::Followed(snap, h),
                None => continue,
            },
            (None | Some(Entry::Followed(..)), Seen::Finished) => Entry::Finished,
            _ => continue,
        };
        results.insert(id, entry);
        changed = true;
    }
    changed
}

/// What a result written in a store tells it.
struct StoreRegistry(Weak<Inner>);

impl Registry for StoreRegistry {
    fn backfill_started(&self, id: ResultId) -> Result<(), StoreError> {
        match self.0.upgrade() {
            Some(inner) => {
                let hold = inner.holds.take(id)?;
                inner.lock_writing().insert(id, hold);
                if let Some(read) = inner.lock_pending().remove(&id) {
                    let _state = inner.lock_state();
                    inner.lock_inputs().insert(id, read);
                }
                let started = inner.journal(JournalKindOwned::Started { result: id });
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

/// A result being written in a [Store]: a [ResultWriter] (through `Deref`) whose start and finish are journalled.
pub struct StoreWriter {
    writer: ResultWriter,
    inner: Arc<Inner>,
    /// The result's id and its backfill results' that may come
    claims: Vec<ResultId>,
    /// Holds of the inputs the run record names that the result root holds, until the result is done
    inputs: Vec<Hold>,
}

/// A [ResultReader] (through `Deref`) of a result the store holds while it lives.
pub struct HeldResult {
    reader: ResultReader,
    _hold: Hold,
}

impl core::fmt::Debug for HeldResult {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("HeldResult").field("result", &self._hold.result()).finish_non_exhaustive()
    }
}

impl core::ops::Deref for HeldResult {
    type Target = ResultReader;

    fn deref(&self) -> &ResultReader {
        &self.reader
    }
}

impl core::ops::Deref for StoreWriter {
    type Target = ResultWriter;

    fn deref(&self) -> &ResultWriter {
        &self.writer
    }
}

impl core::ops::DerefMut for StoreWriter {
    fn deref_mut(&mut self) -> &mut ResultWriter {
        &mut self.writer
    }
}

impl StoreWriter {
    /// [ResultWriter::finish], journalled; refused as it is while a handle is out, the result still registered as
    /// being written.
    pub fn finish(&mut self) -> Result<ResultFinished, StoreError> {
        let done = self.writer.finish()?;
        self.inner.finished(&self.claims, &done, true)?;
        self.inputs.clear();
        Ok(done)
    }

    /// [ResultWriter::abort], journalled.
    pub fn abort(&mut self, reason: &str) -> Result<ResultFinished, StoreError> {
        let done = self.writer.abort(reason)?;
        self.inner.finished(&self.claims, &done, false)?;
        self.inputs.clear();
        Ok(done)
    }
}

impl Inner {
    /// The result of `claims` is `done`: it and the backfill results it got are finished, the others never come.
    fn finished(&self, claims: &[ResultId], done: &ResultFinished, complete: bool) -> Result<(), StoreError> {
        let mut backfill = done.backfill.as_deref();
        let mut ids = vec![done.dir.id()];
        while let Some(b) = backfill {
            ids.push(b.dir.id());
            backfill = b.backfill.as_deref();
        }
        {
            let mut results = self.lock_results();
            for id in claims {
                if ids.contains(id) {
                    results.insert(*id, Entry::Finished);
                } else {
                    results.remove(id);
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
        for id in ids {
            self.journal(JournalKindOwned::Finished { result: id, complete })?;
        }
        Ok(())
    }
}

/// Every result being written and the current pointers, at one moment, holding the results it names.
#[derive(Debug, Clone, Default)]
pub struct StoreSnapshot {
    /// Results being written, by id.
    pub results: BTreeMap<ResultId, ResultSnapshot>,
    /// Results seen finished while the store was open: read them from their files.
    pub finished: BTreeSet<ResultId>,
    /// The layers of each track's current pointer, oldest first; every result they name is held.
    pub pointers: BTreeMap<TrackId, Vec<Layer>>,
    /// Results a pointer names whose folder is gone: their layers are left out of [Self::pointers].
    pub missing: BTreeSet<ResultId>,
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
    /// A result seen for the first time, or seen finished.
    Result { result: ResultId, finished: bool },
    /// A track got items or chunks; `version` counts its changes.
    Track { result: ResultId, track: TrackId, version: u64 },
    /// Current pointers were set, or results deleted or collected; `version` counts these changes.
    Journal { version: u64 },
}

/// One subscriber of a store's changes, see the [module docs](self).
pub struct Subscription {
    signal: Arc<Signal>,
    inner: Weak<Inner>,
    tracks: BTreeMap<(ResultId, TrackId), u64>,
    results: BTreeMap<ResultId, bool>,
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
        // a backfill result is reached through the result it is the backfill of
        entries.retain(|(_, e)| !matches!(e, Entry::Claimed));
        let mut i = 0;
        while let Some((result, entry)) = entries.get(i).cloned() {
            i += 1;
            let finished = matches!(entry, Entry::Finished);
            if self.results.insert(result, finished) != Some(finished) {
                out.push(Change::Result { result, finished });
            }
            versions.clear();
            match &entry {
                Entry::Live(l) => {
                    l.versions(&mut versions);
                    if let Some(b) = l.backfill()
                        && !entries.iter().any(|(id, _)| *id == b.result)
                    {
                        entries.push((b.result, Entry::Live(b)));
                    }
                }
                Entry::Followed(s, _) => versions.extend(s.tracks.values().map(|t| (t.id, t.version))),
                Entry::Finished | Entry::Claimed => {}
            }
            for (track, version) in &versions {
                if self.tracks.insert((result, *track), *version) != Some(*version) {
                    out.push(Change::Track { result, track: *track, version: *version });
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
    fn what_a_watcher_saw_never_replaces_a_result_of_this_process() {
        let root = tempfile::tempdir().expect("scratch");
        let id = |n| ResultId { record: [n; 16], nonce: 0 };
        let lock = StoreLock::open(root.path()).expect("lock");
        let holds = Holds::new(root.path(), &lock);
        std::fs::create_dir(ResultDir::new(root.path(), id(4)).path()).expect("folder");
        let mut results = BTreeMap::new();
        results.insert(id(1), Entry::Live(LiveResult::new(id(1))));
        results.insert(id(2), Entry::Claimed);
        results.insert(id(3), Entry::Finished);
        let empty = |n| Arc::new(ResultSnapshot { result: id(n), tracks: BTreeMap::new(), backfill: None });
        let seen = (1..=5).map(|n| (id(n), Seen::Followed(empty(n)))).collect();
        assert!(apply(&mut results, seen, |r| holds.take(r).ok()));
        assert!(matches!(results.get(&id(1)), Some(Entry::Live(_))));
        assert!(matches!(results.get(&id(2)), Some(Entry::Claimed)));
        assert!(matches!(results.get(&id(3)), Some(Entry::Finished)));
        assert!(
            matches!(results.get(&id(4)), Some(Entry::Followed(..))),
            "a result of another process is shown, held"
        );
        assert!(!holds.claim(id(4)), "a followed result is held");
        assert!(!results.contains_key(&id(5)), "one that can't be held is left out");
        assert!(!apply(&mut results, vec![(id(1), Seen::Finished)], |r| holds.take(r).ok()));
    }
}
