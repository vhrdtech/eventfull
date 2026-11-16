//! A store: results under a result root, user data under a user root, and the store journal.
//!
//! The **result root** holds result folders and can be deleted and rebuilt; the **user root** holds what people make
//! (the user log, in a later piece) and can live in a git repo ([StoreRoots]). One path serves as both.
//!
//! Each [Store::open] is a store session with its own journal file, `<results>/journal/<session>.wwt`: a tape of
//! record blocks, one [JournalEntry](eventfull_core::JournalEntry) each, written as it happens. It records when a
//! result this session writes starts and finishes, and travels only with the result root.
//!
//! Results written in this process ([Store::begin_result]) are read live from their writers. The store registers such
//! a result, and each backfill result it may get, before anything of it is on disk; a backfill result is shown inside
//! the result it is the backfill of. With [StoreOptions::follow] a store also follows the results another process
//! writes, from their files ([ResultFollower](crate::ResultFollower)), never one it registered. Changes raise the store's
//! [Hub]; a [Subscription] says which results and tracks changed since it last looked.

use std::collections::{BTreeMap, BTreeSet};
use std::num::NonZeroUsize;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, Weak};
use std::time::Duration;

use eventfull_core::{JournalEntryOwned, JournalKindOwned, ResultId, RunRecordOwned, TrackId};
use eventfull_time::Tick;
use shrink_wrap::prelude::*;
use ww_tape::{BlockKind, BlockWriter, ClockTime, FileBlocks, SyncPolicy, TapeWriter};

use crate::error::{Refused, StoreError, io};
use crate::follow::{Seen, Watcher};
use crate::layout::ResultDir;
use crate::live::{CHUNK_CACHE_BYTES_DEFAULT, ChunkCache, LiveResult, ResultSnapshot};
use crate::notify::{Attached, Hub, Registry, Signal};
use crate::read::{ReadMode, ResultReader, TrackRecords, take_records};
use crate::sources::{OPEN_FILES_MAX, OpenFiles};
use crate::write::{ResultFinished, ResultOptions, ResultWriter, unique_nonce};

/// A watcher thread's usual interval ([FollowOthers::Every]): the result root is polled every 50 ms.
pub const POLL_INTERVAL_DEFAULT: Duration = Duration::from_millis(50);
/// Folder of the journal files in the result root.
pub const JOURNAL_DIR: &str = "journal";
/// The record track of journal entries.
const JOURNAL_TRACK: u32 = 1;
/// The clock of journal records: nanoseconds since the Unix epoch, as the entry's `wall`.
const JOURNAL_CLOCK: u32 = 1;
/// A journal block's buffer: one entry, a result id and a few varints.
const JOURNAL_BLOCK_BYTES: usize = 512;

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
    Followed(Arc<ResultSnapshot>),
    /// Seen finished: read it from its files.
    Finished,
}

struct Inner {
    roots: StoreRoots,
    options: StoreOptions,
    session: u64,
    files: Arc<OpenFiles>,
    cache: Arc<ChunkCache>,
    hub: Arc<Hub>,
    /// None once closed
    journal: Mutex<Option<TapeWriter>>,
    results: Mutex<BTreeMap<ResultId, Entry>>,
    watch: Mutex<Watcher>,
    stop: Mutex<bool>,
    stop_cv: Condvar,
}

/// A store of results, see the [module docs](self).
pub struct Store {
    inner: Arc<Inner>,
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
    /// Open the store at `roots`, made where missing, and start this session's journal.
    pub fn open(roots: StoreRoots, options: StoreOptions) -> Result<Self, StoreError> {
        for dir in [&roots.results, &roots.user, &roots.results.join(JOURNAL_DIR)] {
            std::fs::create_dir_all(dir).map_err(io("creating a store folder", dir))?;
        }
        let session = options.session.unwrap_or_else(unique_nonce);
        let path = roots.results.join(JOURNAL_DIR).join(journal_name(session));
        if ww_tape::writer::partial_name(&path).exists() {
            return Err(StoreError::Refused(Refused::Exists));
        }
        let journal = TapeWriter::create(&path, options.journal_sync)?;
        let files = OpenFiles::new(options.open_files_max);
        let inner = Arc::new(Inner {
            cache: ChunkCache::new(options.chunk_cache_bytes, Arc::clone(&files)),
            files,
            roots,
            session,
            hub: Arc::default(),
            journal: Mutex::new(Some(journal)),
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
    /// already.
    pub fn begin_result(&self, run: &RunRecordOwned, options: ResultOptions) -> Result<StoreWriter, StoreError> {
        let claims = ResultWriter::ids_of(run, &options)?;
        {
            let mut results = self.inner.lock_results();
            if claims.iter().any(|id| results.contains_key(id)) {
                return Err(StoreError::Refused(Refused::Exists));
            }
            results.extend(claims.iter().map(|id| (*id, Entry::Claimed)));
        }
        let unclaim = |e| {
            let mut results = self.inner.lock_results();
            for id in &claims {
                results.remove(id);
            }
            e
        };
        let writer = ResultWriter::create(&self.inner.roots.results, run, options).map_err(unclaim)?;
        let id = writer.dir().id();
        if let Err(e) = self.inner.journal(JournalKindOwned::Started { result: id }) {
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
        Ok(StoreWriter { writer, inner: Arc::clone(&self.inner), claims })
    }

    /// A new subscriber: its first look sees every result and track as changed.
    pub fn subscribe(&self) -> Subscription {
        Subscription {
            signal: self.inner.hub.subscribe(),
            inner: Arc::downgrade(&self.inner),
            tracks: BTreeMap::new(),
            results: BTreeMap::new(),
        }
    }

    /// Every result being written as it is now, in this process or another (as last polled).
    pub fn snapshot(&self) -> StoreSnapshot {
        let entries = self.inner.entries();
        let mut snap = StoreSnapshot::default();
        for (id, e) in entries {
            match e {
                Entry::Live(l) => {
                    snap.results.insert(id, l.snapshot());
                }
                Entry::Followed(s) => {
                    snap.results.insert(id, ResultSnapshot::clone(&s));
                }
                Entry::Finished => {
                    snap.finished.insert(id);
                }
                Entry::Claimed => {}
            }
        }
        snap
    }

    /// Read the result `id` from its files.
    pub fn read_result(&self, id: ResultId) -> Result<ResultReader, StoreError> {
        ResultReader::open_with(&ResultDir::new(&self.inner.roots.results, id), ReadMode::Prefix, Arc::clone(&self.inner.files))
    }

    /// Look for results other processes write and read what they added, now: what the watcher thread does at each
    /// interval. True when anything changed; always false when [StoreOptions::follow] is [FollowOthers::Off].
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
        let journal = self.inner.journal.lock().expect("no panic holds the journal").take();
        if let Some(j) = journal {
            j.finish()?;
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

    fn entries(&self) -> Vec<(ResultId, Entry)> {
        self.lock_results().iter().map(|(id, e)| (*id, e.clone())).collect()
    }

    fn journal(&self, kind: JournalKindOwned) -> Result<(), StoreError> {
        let wall = (self.options.wall_ns)();
        let item = JournalEntryOwned { wall: Tick(wall), kind }.to_ww_bytes_owned().map_err(StoreError::Encode)?;
        let mut guard = self.journal.lock().expect("no panic holds the journal");
        let writer = guard.as_mut().ok_or(StoreError::Write(ww_tape::WriteError::Failed))?;
        let mut buf = vec![0u8; JOURNAL_BLOCK_BYTES];
        let mut b = BlockWriter::new(&mut buf, BlockKind::Records, writer.next_id(), &[JOURNAL_CLOCK]);
        b.push(JOURNAL_TRACK, ClockTime::new(JOURNAL_CLOCK, wall), &[&item])
            .map_err(|_full| StoreError::Refused(Refused::TooMany))?;
        let len = b.finish();
        writer.write_block(buf.get(..len).expect("a block writer reports a length within its buffer"))?;
        Ok(())
    }

    /// See [Store::poll]. Pollers take turns on the watcher; the result map is updated after, never with both held.
    fn poll(&self) -> Result<bool, StoreError> {
        if self.options.follow == FollowOthers::Off {
            return Ok(false);
        }
        let (mut skip, mut shown) = (BTreeSet::new(), BTreeSet::new());
        for (id, e) in self.lock_results().iter() {
            if matches!(e, Entry::Followed(_)) {
                shown.insert(*id)
            } else {
                skip.insert(*id)
            };
        }
        let seen = self.lock_watch().poll(&self.roots.results, &self.files, &skip, &shown)?;
        let changed = apply(&mut self.lock_results(), seen);
        if changed {
            self.hub.raise();
        }
        Ok(changed)
    }
}

/// Put what a watcher saw into the result map, only where the result is not this process's: one registered after
/// the watcher looked keeps its entry. True when anything changed.
fn apply(results: &mut BTreeMap<ResultId, Entry>, seen: Vec<(ResultId, Seen)>) -> bool {
    let mut changed = false;
    for (id, s) in seen {
        if matches!(results.get(&id), None | Some(Entry::Followed(_))) {
            results.insert(
                id,
                match s {
                    Seen::Followed(snap) => Entry::Followed(snap),
                    Seen::Finished => Entry::Finished,
                },
            );
            changed = true;
        }
    }
    changed
}

/// What a result written in a store tells it.
struct StoreRegistry(Weak<Inner>);

impl Registry for StoreRegistry {
    fn backfill_started(&self, id: ResultId) -> Result<(), StoreError> {
        match self.0.upgrade() {
            Some(inner) => inner.journal(JournalKindOwned::Started { result: id }),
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

/// A journal file's name.
fn journal_name(session: u64) -> String {
    format!("{session:016x}.wwt")
}

/// A result being written in a [Store]: a [ResultWriter] (through `Deref`) whose start and finish are journalled.
pub struct StoreWriter {
    writer: ResultWriter,
    inner: Arc<Inner>,
    /// The result's id and its backfill results' that may come
    claims: Vec<ResultId>,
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
    /// [ResultWriter::finish], journalled.
    pub fn finish(self) -> Result<ResultFinished, StoreError> {
        let StoreWriter { writer, inner, claims } = self;
        let done = writer.finish()?;
        inner.finished(&claims, &done, true)?;
        Ok(done)
    }

    /// [ResultWriter::abort], journalled.
    pub fn abort(self, reason: &str) -> Result<ResultFinished, StoreError> {
        let StoreWriter { writer, inner, claims } = self;
        let done = writer.abort(reason)?;
        inner.finished(&claims, &done, false)?;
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
        self.hub.raise();
        for id in ids {
            self.journal(JournalKindOwned::Finished { result: id, complete })?;
        }
        Ok(())
    }
}

/// Every result being written, at one moment.
#[derive(Debug, Clone, Default)]
pub struct StoreSnapshot {
    /// Results being written, by id.
    pub results: BTreeMap<ResultId, ResultSnapshot>,
    /// Results seen finished while the store was open: read them from their files.
    pub finished: BTreeSet<ResultId>,
}

/// What changed since a [Subscription] last looked.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Change {
    /// A result seen for the first time, or seen finished.
    Result { result: ResultId, finished: bool },
    /// A track got items or chunks; `version` counts its changes.
    Track { result: ResultId, track: TrackId, version: u64 },
}

/// One subscriber of a store's changes, see the [module docs](self).
pub struct Subscription {
    signal: Arc<Signal>,
    inner: Weak<Inner>,
    tracks: BTreeMap<(ResultId, TrackId), u64>,
    results: BTreeMap<ResultId, bool>,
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
                Entry::Followed(s) => versions.extend(s.tracks.values().map(|t| (t.id, t.version))),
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

/// The journal entries of a result root.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct JournalRead {
    /// Each session's entries, in the order written.
    pub sessions: BTreeMap<u64, Vec<JournalEntryOwned>>,
    /// Where a session's journal stopped at damage: session, byte offset.
    pub damage: Vec<(u64, u64)>,
}

/// Read every journal file in `dir`, finished or not; a journal that doesn't read to its end is damage of its
/// session, the others are read all the same.
fn read_journals(dir: &Path) -> Result<JournalRead, StoreError> {
    let mut out = JournalRead::default();
    for e in std::fs::read_dir(dir).map_err(io("listing the journal", dir))? {
        let path = e.map_err(io("listing the journal", dir))?.path();
        let Some(session) = path
            .file_name()
            .and_then(|n| n.to_str())
            .and_then(|n| n.strip_suffix(".wwt").or_else(|| n.strip_suffix(".wwt.partial")))
            .filter(|s| s.len() == 16)
            .and_then(|s| u64::from_str_radix(s, 16).ok())
        else {
            continue;
        };
        let entries = out.sessions.entry(session).or_default();
        // a journal that doesn't open is damage of its session, as one that stops reading is
        let Ok(file) = std::fs::File::open(&path) else {
            out.damage.push((session, 0));
            continue;
        };
        let mut blocks = FileBlocks::new(std::io::BufReader::new(file));
        let mut records = TrackRecords::new();
        // no events track: every record is the journal's
        let (described, mut log) = (crate::Described::default(), crate::LogReader::default());
        loop {
            match blocks.next_block() {
                None => break,
                Some(Ok(b)) if b.kind == BlockKind::Records => {
                    if take_records(&described, &mut records, &mut log, &b).is_err() {
                        out.damage.push((session, blocks.offset()));
                        break;
                    }
                }
                Some(Ok(_)) => {}
                Some(Err(_)) => {
                    out.damage.push((session, blocks.offset()));
                    break;
                }
            }
        }
        for (_, item) in records.remove(&JOURNAL_TRACK).unwrap_or_default() {
            match JournalEntryOwned::from_ww_bytes_owned(&item) {
                Ok(e) => entries.push(e),
                Err(_) => {
                    out.damage.push((session, blocks.offset()));
                    break;
                }
            }
        }
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_a_watcher_saw_never_replaces_a_result_of_this_process() {
        let id = |n| ResultId { record: [n; 16], nonce: 0 };
        let mut results = BTreeMap::new();
        results.insert(id(1), Entry::Live(LiveResult::new(id(1))));
        results.insert(id(2), Entry::Claimed);
        results.insert(id(3), Entry::Finished);
        let empty = |n| Arc::new(ResultSnapshot { result: id(n), tracks: BTreeMap::new(), backfill: None });
        let seen = (1..=4).map(|n| (id(n), Seen::Followed(empty(n)))).collect();
        assert!(apply(&mut results, seen));
        assert!(matches!(results.get(&id(1)), Some(Entry::Live(_))));
        assert!(matches!(results.get(&id(2)), Some(Entry::Claimed)));
        assert!(matches!(results.get(&id(3)), Some(Entry::Finished)));
        assert!(matches!(results.get(&id(4)), Some(Entry::Followed(_))), "a result of another process is shown");
        assert!(!apply(&mut results, vec![(id(1), Seen::Finished)]));
    }
}
