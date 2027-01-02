//! A store: an open project file ([ProjectFile]), its runs written and read, and what is shown of them.
//!
//! Every run of the store is an owner in the project file: its tracks, its describe items and its facts track
//! ([project](crate::project)). The project's entries say which runs there are and which are shown over which tracks:
//! a [put](Store::put) shows a run over tracks, over a range or whole, [withdraw](Store::withdraw) takes it back; the
//! layers of every track are the puts that show it, ordered by over-reference ([ProjectModel](eventfull_core::ProjectModel)).
//! The tracks so chosen across runs are the timeline a reader looks at ([Store::timeline], merged on read).
//!
//! One process writes a project file at a time: the file's lock refuses a second writer. Any other process may open
//! it to read ([Store::open_read]): no lock, no write, the file followed as it grows. Runs written in this process
//! ([Store::begin_run]) are read live from their writers. The store registers such a run, and each backfill run it may
//! get, before anything of it is in the file; a backfill run is shown inside the run it is the backfill of. Changes
//! raise the store's [Hub]; a [Subscription] says which runs and tracks changed since it last looked.

use logweaver_marks::span;
use std::collections::{BTreeMap, BTreeSet};
use std::num::NonZeroUsize;
use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, MutexGuard, Weak};
use std::time::Duration;

use eventfull_core::{
    CallOwned, ClockSpan, EntryRef, FactRef, Layer, ProjectId, PutOwned, Redo, RunId, RunOnly, RunRecordOwned, StoreNote, TouchedTracks,
    TrackId, Undo, WithdrawOwned,
};
use eventfull_time::{Clock, ClockKey, Tick, TickSpan};
use ww_tape::TrackHash;
use ww_tape::piece::ChainEnd;
use ww_tape_fs::follow::ChainWake;

use crate::checkpoints::{Absent, Gone, LineageCheck, SourceProofs, SpanCheck, check_lineage, check_span};
use crate::claims::{Claim, ReadBy, Reads};
use crate::close_waits::OnRefused;
use crate::describe::Described;
use crate::error::{Refused, StoreError};
use crate::files::away::whole;
use crate::files::{FileSystem, LinkError, ReadView, StoreFiles};
use crate::follow::{ProjectFollower, Refreshed};
use crate::hidden::Hidden;
use crate::input::RunLineage;
use crate::live::{CHUNK_CACHE_BYTES_DEFAULT, ChunkCache, Count, ItemCounts, LiveRun, LiveTrack, RunSnapshot};
use crate::marks::Marks;
use crate::notify::{Attached, FollowedWait, FollowedWaits, Hub, ItemWait, Registry, Signal, WaitSlot, WaitsEnded};
use crate::open_series::OpenSeries;
use crate::opened_runs::Readers;
use crate::parts::Need;
use crate::project::{ProjectFile, ProjectOptions};
use crate::read::{ChunkChecks, OpenStreams, ReadMode, RunReader, StreamFiles};
use crate::sources::{OPEN_FILES_MAX, OpenFiles};
use crate::sync::Mutex;
use crate::timeline::Timeline;
use crate::verdicts::VerdictTable;
use crate::write::{CloseAs, RunClosed, RunOptions, RunWriter};

/// How a [Store] runs.
#[derive(Debug, Clone)]
pub struct StoreOptions {
    /// How the project file is opened and written: who calls, the writing thread, cuts.
    pub project: ProjectOptions,
    /// Where the store's files lie, the projects it references among them: the file system by default. A store over
    /// others is opened to read alone ([Refused::NotWritable]).
    pub files: Arc<dyn StoreFiles>,
    /// Budget of the chunk cache readers share.
    pub chunk_cache_bytes: usize,
    /// Budget of the chunks' times the chunk cache keeps apart from their payloads ([ChunkCache::times_bytes]).
    pub chunk_times_bytes: usize,
    /// Most piece files open at once for reads.
    pub open_files_max: NonZeroUsize,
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
    /// Most bytes the times of late items take, of all tracks read together ([Store::late](crate::Store::late)): those of
    /// tracks no reader holds are let go first. A track they leave no room for is read without its late items, which says so.
    pub late_index_bytes_max: usize,
    /// Most bytes of the sums of 128-item blocks kept apart from the chunk bodies (`read/group_sums.rs`), at
    /// most [GROUP_SUMS_BYTES_MAX](crate::GROUP_SUMS_BYTES_MAX).
    pub group_sums_bytes_max: usize,
    /// Most bytes of index entries each chain of a run reader keeps of the index pages it read for ranges of a series
    /// track's chunks ([ChainReader::set_index_pages_bytes_max](crate::ChainReader::set_index_pages_bytes_max)).
    pub index_pages_bytes_max: usize,
    /// Most bytes of memory the runs kept open between questions take, about: past it the least recently used is closed, and the
    /// question that needs it next opens it again ([Store::kept_runs]). One run larger than this is kept alone.
    ///
    /// Counted are the lists a run's reader holds of its chunks and pages, its definitions, and what its reads make later,
    /// counted anew each time the run is used; the allocator's rounding is not. Not counted: what the chunk cache holds, the
    /// project file's index, which all runs share, the bytes of runs held in memory, and runs a caller holds.
    ///
    /// A small run of 12 tracks takes about 90 KiB, and 2 KiB more per piece of the project file: the default holds some
    /// thousands. Choose the bytes of the runs one view reads items of: fewer only cost openings, each once per question, and a
    /// device with little memory may set 16 MiB. Questions that read no item do not depend on it, but on
    /// [Self::run_facts_bytes_max].
    pub opened_runs_bytes_max: usize,
    /// Most bytes of memory what is known of closed runs takes apart from their files, about: their definitions, at most half
    /// of it, the tracks built of them and those tracks' outlines, a quarter each. With room for all, the second
    /// [stale](crate::Timeline::stale) question or [Catalogue](crate::Catalogue) opens no run.
    ///
    /// What came first stays: of a project with more runs than fit, those without room are opened once per question. A
    /// small run of 12 tracks takes about 40 KiB, so the default holds some thousands; a project of 100,000 such runs asks
    /// for 4 GiB, or opens most of them at each such question. A device with little memory may set 8 MiB.
    pub run_facts_bytes_max: usize,
    /// Most projects an open resolves through references, at every depth ([crate::references]).
    pub references_max: usize,
    /// Whether an open with a referenced project not found is refused or goes on with it listed as missing.
    pub missing_references: crate::references::MissingReferences,
    /// Whether a call that rewrites the project from its state ([Store::compact], [Store::self_contain],
    /// [Store::transfer]) is refused when it can't be told that the state holds every call.
    pub unsure_state: crate::check::UnsureState,
    /// Whether [Store::compact] is refused when a run it would remove logged items that no read shows, whose only copy goes
    /// with it.
    pub lost_items: crate::check::LostItemsRule,
    /// The host's way to find referenced projects, asked after the path a reference recorded.
    pub finder: Option<Arc<dyn crate::references::Finder>>,
    /// Bytes every unsaved run's pieces may hold together ([Storage::Unsaved](crate::Storage::Unsaved)): past it the
    /// oldest pieces of the run begun first go (CORE-188).
    pub unsaved_bytes_max: u64,
    /// Percent of a bound, of a run or of every unsaved run, past which an unsaved run shows as near its limit
    /// ([UnsavedHeld::near_limit](crate::UnsavedHeld::near_limit)).
    pub unsaved_warn_percent: u8,
}

impl StoreOptions {
    /// Options of `project`, the rest by default.
    pub fn new(project: ProjectOptions) -> Self {
        Self {
            project,
            files: FileSystem::shared(),
            chunk_cache_bytes: CHUNK_CACHE_BYTES_DEFAULT,
            chunk_times_bytes: crate::CHUNK_TIMES_BYTES_DEFAULT,
            open_files_max: OPEN_FILES_MAX,
            read_alloc_bytes_max: crate::merge::READ_ALLOC_BYTES_MAX_DEFAULT,
            origin_cache_bytes_max: crate::origin::ORIGIN_CACHE_BYTES_DEFAULT,
            late_index_bytes_max: crate::read::LATE_INDEX_BYTES_DEFAULT,
            group_sums_bytes_max: crate::GROUP_SUMS_BYTES_MAX,
            index_pages_bytes_max: crate::INDEX_PAGES_BYTES_DEFAULT,
            opened_runs_bytes_max: crate::OPENED_RUNS_BYTES_DEFAULT,
            run_facts_bytes_max: crate::RUN_FACTS_BYTES_DEFAULT,
            references_max: crate::references::REFERENCES_MAX_DEFAULT,
            missing_references: crate::references::MissingReferences::default(),
            unsure_state: crate::check::UnsureState::default(),
            lost_items: crate::check::LostItemsRule::default(),
            finder: None,
            unsaved_bytes_max: crate::unsaved::UNSAVED_TOTAL_BYTES_DEFAULT,
            unsaved_warn_percent: crate::unsaved::UNSAVED_WARN_PERCENT_DEFAULT,
        }
    }

    /// Refused ([Refused::NotWritable]) unless a store of these options may be written: on the file system.
    pub(crate) fn check_writable(&self) -> Result<(), StoreError> {
        if self.files.is_file_system() {
            Ok(())
        } else {
            Err(StoreError::Refused(Refused::NotWritable { files: self.files.name() }))
        }
    }

    /// Same calls, same bytes: the project's deterministic options ([ProjectOptions::deterministic]).
    pub fn deterministic() -> Self {
        Self::new(ProjectOptions::deterministic())
    }
}

/// The system clock's wall tick, nanoseconds since the Unix epoch; 0 before it, the most an i64 holds after 2262.
pub fn system_wall() -> Tick {
    Tick(
        web_time::SystemTime::now()
            .duration_since(web_time::UNIX_EPOCH)
            .map_or(0, |d| i64::try_from(d.as_nanos()).unwrap_or(i64::MAX)),
    )
}

/// Whether a put may show an aborted run.
///
/// A run is aborted when its last close was an abort (its writer stopped on purpose, everything written good) or a
/// recovery (its writer stopped without closing, open chunks may be lost).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Aborted {
    /// Refused with [RunRefused::Aborted](crate::RunRefused::Aborted).
    #[default]
    Refuse,
    Allow,
}

/// A run as the store holds it.
#[derive(Debug, Clone)]
pub(crate) enum Entry {
    /// Registered by this process and not shown on its own: being made, a backfill run (shown inside the run
    /// it is the backfill of) or one that may still come.
    Claimed,
    /// Closed, and taken by this process: a reopen or a prune does its file work, or the run it is the backfill run
    /// of is written again. Kept from every other writer, and shown as closed until its own writer registers.
    Taken,
    /// Written in this process.
    Live(Arc<LiveRun>),
    /// In the project file with no writer: read it from the file.
    Closed,
    /// Written by the process that writes the project file, as last read, in a store open to read
    /// ([Store::open_read]).
    Followed(Arc<RunSnapshot>, Arc<Described>),
}

/// How a store open to read ([Store::open_read]) follows its project file as another process writes it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Follow {
    /// Read on at each [Store::refresh] only.
    OnRefresh,
    /// A thread of the store reads on whenever the file changes: woken by the system where it tells (inotify), else
    /// looking again every `poll`, which also bounds how long a close waits for the thread.
    Watched { poll: Duration },
}

impl Default for Follow {
    fn default() -> Self {
        Self::Watched { poll: ww_tape_fs::follow::POLL_DEFAULT }
    }
}

/// When this process last wrote a run: places in one order over every store of the process, so runs of different
/// projects compare, and a run taken to another store keeps its own.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Session {
    began: u64,
    /// None while the run is written.
    ended: Option<u64>,
}

impl Session {
    /// The next place in the order: a number given once in a process.
    pub(crate) fn place() -> u64 {
        static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
        NEXT.fetch_add(1, std::sync::atomic::Ordering::AcqRel)
    }

    /// A session that begins now.
    fn begin() -> Self {
        Self { began: Self::place(), ended: None }
    }

    /// The session ends now.
    fn end(&mut self) {
        self.ended = Some(Self::place());
    }
}

/// Whether a run that read all of its input holds what the input holds now ([Inner::read_whole]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ReadWhole {
    /// It does, or reads on.
    All,
    /// The input was written on after the run ended.
    Grew,
    /// The project does not say.
    Unknown,
}

pub(crate) struct Inner {
    pub(crate) options: StoreOptions,
    pub(crate) project: ProjectFile,
    /// The projects it rests on or references, opened to read: runs whose data they hold are read from them
    pub(crate) references: Arc<crate::references::Registry>,
    /// The open the registry was made for: its drop lets go of the referenced stores, which hold the registry too
    owns_references: std::sync::atomic::AtomicBool,
    /// A copy beside another project's file: the runs of its own it holds ([crate::references])
    copied: std::sync::OnceLock<BTreeSet<RunId>>,
    pub(crate) files: Arc<OpenFiles>,
    pub(crate) cache: Arc<ChunkCache>,
    /// What checks found of every chunk read, for every reader, snapshot and opened run
    pub(crate) verdicts: Arc<VerdictTable>,
    pub(crate) hub: Arc<Hub>,
    /// Tasks waiting for item counts of runs not made yet
    pub(crate) others: FollowedWaits,
    /// Each run closed in this process: its tracks' counts at the close, so a wait answers without reading the file.
    /// The run's file changes only when this process writes it again.
    closed: Mutex<BTreeMap<RunId, BTreeMap<TrackId, ItemCounts>>>,
    /// When this process last began and ended each run it wrote.
    sessions: Mutex<BTreeMap<RunId, Session>>,
    /// The runs each run's run record names as inputs, by run, as read
    pub(crate) inputs: Mutex<BTreeMap<RunId, Vec<RunId>>>,
    /// The inputs of backfill runs this process may start, put in `inputs` when one starts
    pending: Mutex<BTreeMap<RunId, Vec<RunId>>>,
    runs: Mutex<BTreeMap<RunId, Entry>>,
    /// The unsaved runs, each in a memory project of its own, and those saved in this open (CORE-188)
    pub(crate) unsaved: crate::unsaved::Unsaved,
    /// The threads that open runs for what draws
    pub(crate) opens: Arc<crate::opener::Pool>,
    /// The closed runs that were opened short, from a list of files that lagged
    pub(crate) short: crate::short::ShortRuns,
    /// Closed runs opened for timelines, and what is known of them ([crate::opened_runs])
    readers: Mutex<Readers>,
    /// How often a run was opened from its files
    opened: AtomicU64,
    /// The [RunCursor](crate::RunCursor)s that read its runs. No writer takes it
    pub(crate) cursors: crate::readers::Cursors,
    /// The readers out of each run, kept or not
    holds: Mutex<crate::parts::RunHolds>,
    /// What came of keeping data around what decoders marked, by the track kept ([crate::keep_around])
    pub(crate) around: Mutex<BTreeMap<(RunId, TrackId), crate::AroundNow>>,
    /// Overviews of what keep rules let go of, as read ([crate::overview])
    pub(crate) overviews: Mutex<crate::overview::OverviewsKept>,
    /// Decoded chunks of origin tracks, at most [StoreOptions::origin_cache_bytes_max] bytes
    origin_cache: Mutex<crate::origin::OriginCache>,
    /// The times of late items, by run and track ([crate::read::joined])
    pub(crate) late: Mutex<crate::read::joined::LateKept>,
    /// The thread that reads them for frames
    pub(crate) late_fills: crate::read::joined::LateFills,
    /// Run records as read or begun: a run id is its record's hash, so one id never names two records
    records: Mutex<BTreeMap<RunId, Arc<RunRecordOwned>>>,
    /// Backfill runs and the run each is the backfill run of, as read or begun
    backfills: Mutex<BTreeMap<RunId, RunId>>,
    /// Whose the clocks of runs read are, for the maps of modules' runs ([crate::clock_graph])
    run_clocks: Mutex<crate::clock_graph::RunClocksRead>,
    /// The clock each track counts of the closed runs a put went over ([Self::layer_clock_key])
    layer_clocks: Mutex<LayerClocks>,
    /// The clocks that runs closed here defined for no track
    idle_clocks: Mutex<Arc<crate::clock_names::IdleClocks>>,
    /// The names of the clocks as they were made last, and what of
    clock_names: Mutex<Option<crate::clock_names::NamesMade>>,
    /// What the run records learned say of each other: readers of each input, claims of each id; taken last
    index: Mutex<crate::claims::RecordIndex>,
    /// The reader of the project file another process writes, in a store open to read; taken before the run map
    follower: Option<Mutex<ProjectFollower>>,
    /// The follower's thread is to stop
    stop: std::sync::atomic::AtomicBool,
    /// The newest failure of the follower's thread to read on
    follow_failed: Mutex<Option<StoreError>>,
    /// The follower's damage and the entries it passed over, as of its last refresh: read without waiting for it
    follow_status: Mutex<(Vec<crate::read::Damage>, u64)>,
    /// What the follower's thread runs right before each wait for the file: a pause point for the tests
    #[cfg(test)]
    before_wait: Mutex<Option<Arc<dyn Fn() + Send + Sync>>>,
    /// What a reopen or a prune runs once it took the run, right before its file work: a pause point for the tests
    #[cfg(test)]
    run_taken: Mutex<Option<Arc<dyn Fn() + Send + Sync>>>,
}

/// A store of runs, see the [module docs](self).
pub struct Store {
    pub(crate) inner: Hidden<Arc<Inner>>,
    /// The thread following the project file, in a store open to read with [Follow::Watched]
    pub(crate) watcher: Mutex<Option<std::thread::JoinHandle<()>>>,
}

impl core::fmt::Debug for Store {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("Store").field("path", &self.path()).finish_non_exhaustive()
    }
}

/// What [Store::stream_chunks] finds of a track.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum StreamChunks {
    /// Its chunks in its stream file.
    Listed(Vec<crate::ChunkRef>),
    /// It is in the project file, with no stream file of its own.
    InProject,
    /// The run has no stream file of it that reads, as one that was cut before the track's definition.
    NoFile,
}

impl Store {
    /// Open the project file at `path` to write, made when missing: its entries read, every run it holds known.
    /// Refused while another writer holds the file, and over files that are not the file system's
    /// ([Refused::NotWritable]).
    pub fn open(path: &Path, options: StoreOptions) -> Result<Self, StoreError> {
        Self::open_with(path, options, None)
    }

    /// Open the overlay at `path` on `base` to write, made when missing (CORE-159): a project that holds only what its
    /// own runs write, and shows `base`'s runs, puts and items beneath its own. A run of `base` is read from `base`'s
    /// files; each track shows `base`'s layers, then the overlay's, the newest owning each tick it reaches. A run the
    /// overlay puts hides `base`'s layers over the whole span it is put over, also where it holds no items. Nothing of
    /// `base` is written: a call that changes the data of one of its runs is refused, and `base` is best opened to read
    /// ([Store::open_read]). `base` is read as it is now: its later runs show at the overlay's next open. Refused
    /// ([Refused::Base]) unless the file at `path` names `base`'s project. Without a base given, [Store::open] finds
    /// it as it finds a referenced project ([crate::references]).
    pub fn open_on(path: &Path, options: StoreOptions, base: Arc<Self>) -> Result<Self, StoreError> {
        Self::open_with(path, options, Some(base))
    }

    /// [Store::open] on `base`, or on none.
    fn open_with(path: &Path, options: StoreOptions, base: Option<Arc<Self>>) -> Result<Self, StoreError> {
        options.check_writable()?;
        let marks = options.project.marks;
        let (_hushed, _marked) = (marks.hush(), marks.opening());
        let registry = crate::references::Registry::new(&options, Follow::OnRefresh);
        let below = base.as_ref().map(|b| b.project().id());
        if let Some(b) = base {
            registry.register(b);
        }
        let resolver = crate::references::Resolver::root(Arc::clone(&registry), path)?;
        let project = if path.exists() {
            ProjectFile::open_resolved(path, options.project.clone(), below, resolver)?
        } else {
            ProjectFile::create_resolved(path, options.project.clone(), below, resolver)?
        };
        let store = Self::opened(
            project,
            VerdictTable::of_project_in(&crate::files::FileSystem::shared(), path, options.project.marks),
            (options, registry),
        );
        store.inner.make_clock_names();
        Ok(store)
    }

    /// The store of `project`, open to write, every run it holds closed: the verdicts of its chunks kept in `verdicts`.
    pub(crate) fn opened(
        project: ProjectFile,
        verdicts: Arc<VerdictTable>,
        options: (StoreOptions, Arc<crate::references::Registry>),
    ) -> Self {
        let runs = project.state().runs.keys().map(|id| (*id, Entry::Closed)).collect();
        let marks = options.0.project.marks;
        let inner = Inner::new(project, runs, (None, verdicts), options);
        Self {
            inner: Arc::new(inner).into(),
            watcher: Mutex::new(marks.lock("store.watcher"), None),
        }
    }

    /// A store kept in memory, bounded by `bound`: a [ProjectFile::memory] with no file, no lock and no stream files.
    /// Runs begin, close, reopen, are put, withdrawn, straightened and read as in a store of a file, late items go to
    /// backfill runs, and readers in the process read them through the same timelines, snapshots and run reads. Past
    /// the bound its oldest pieces are dropped ([MemoryBound::dropping](crate::MemoryBound::dropping)): a read of a run
    /// gives what the pieces held still hold. Kept whole ([MemoryBound::keeping](crate::MemoryBound::keeping)), it
    /// refuses data at the bound instead and moves to a project file with [Store::spill]. No other process
    /// can open it ([Store::open_read] takes a file).
    pub fn memory(options: StoreOptions, bound: crate::MemoryBound) -> Result<Self, StoreError> {
        options.check_writable()?;
        let project = ProjectFile::memory(options.project.clone(), bound)?;
        let registry = crate::references::Registry::new(&options, Follow::OnRefresh);
        Ok(Self::opened(project, VerdictTable::marking(options.project.marks), (options, registry)))
    }

    /// Open the project file at `path` to read while another process may write it: no lock taken, nothing recovered,
    /// every call that would write refused ([Refused::ReadOnly]). Its entries, runs and items are read before this
    /// returns, then followed as the file grows, as `follow` says: the project's state follows the entries (runs
    /// begun, closed or reopened, puts), a run being written shows in [Store::snapshot] as its sealed chunks and
    /// the items its live log holds past them, and every change raises the store's subscriptions.
    ///
    /// A closed file is read by its index, not walked: a damaged data block is told by the first read that touches it, not
    /// by the open ([check](crate::check) reads every block). A file that does not end at its close is walked as one
    /// still written, from its newest checkpoint.
    pub fn open_read(path: &Path, options: StoreOptions, follow: Follow) -> Result<Self, StoreError> {
        Self::open_read_with(path, options, follow, None)
    }

    /// Open the overlay at `path` on `base` to read while another process may write it (CORE-159): as
    /// [Store::open_read], with `base` beneath as [Store::open_on] says.
    pub fn open_read_on(path: &Path, options: StoreOptions, follow: Follow, base: Arc<Self>) -> Result<Self, StoreError> {
        Self::open_read_with(path, options, follow, Some(base))
    }

    /// [Store::open_read] on `base`, or on none.
    fn open_read_with(path: &Path, options: StoreOptions, follow: Follow, base: Option<Arc<Self>>) -> Result<Self, StoreError> {
        let marks = options.project.marks;
        let (_hushed, _marked) = (marks.hush(), marks.opening());
        let registry = crate::references::Registry::new(&options, follow);
        let given = base.as_ref().map(|b| b.project().id());
        if let Some(b) = base {
            registry.register(b);
        }
        let resolver = crate::references::Resolver::root(Arc::clone(&registry), path)?;
        let store = Self::open_following(path, options, follow, (resolver, given))?;
        store.inner.make_clock_names();
        Ok(store)
    }

    /// A referenced project at `path`, opened to read with the options of the open that references it; a copy that
    /// holds only the runs `copied` when given.
    pub(crate) fn open_referenced(
        path: &Path,
        options: &StoreOptions,
        follow: Follow,
        resolver: Arc<crate::references::Resolver>,
        copied: Option<BTreeSet<RunId>>,
    ) -> Result<Self, StoreError> {
        let marks = options.project.marks;
        let (_hushed, _marked) = (marks.hush(), marks.opening());
        let store = Self::open_following(path, options.clone(), follow, (resolver, None))?;
        store.inner.owns_references.store(false, std::sync::atomic::Ordering::Release);
        if let Some(runs) = copied {
            _ = store.inner.copied.set(runs);
        }
        Ok(store)
    }

    /// [Store::open_read] with the projects it names found by `resolver`, refused unless it rests on `given` when given.
    fn open_following(
        path: &Path,
        options: StoreOptions,
        follow: Follow,
        (resolver, given): (Arc<crate::references::Resolver>, Option<ProjectId>),
    ) -> Result<Self, StoreError> {
        let registry = Arc::clone(resolver.registry());
        let project = ProjectFile::reading(Arc::clone(&options.files), path, options.project.clone(), Some(resolver))?;
        let verdicts = VerdictTable::of_project_in(&options.files, path, options.project.marks);
        let poll = match follow {
            Follow::Watched { poll } => poll,
            Follow::OnRefresh => ww_tape_fs::follow::POLL_DEFAULT,
        };
        let mut follower = ProjectFollower::new(path, Arc::clone(project.inner()), Arc::clone(&verdicts), poll)?;
        // made before the first read: a change after it wakes the thread's first wait
        let wake = matches!(follow, Follow::Watched { .. }).then(|| follower.wake());
        let first = {
            let _marked = options.project.marks.span(|| span!("store.project.entries"));
            follower.refresh()?
        };
        if let Some(e) = follower.take_behind() {
            return Err(e);
        }
        if given.is_some() {
            crate::project::check_base(project.base(), given)?;
        }
        // a project not found fails only with MissingReferences::Refuse: a cycle or too many fail always
        if let Some(e) = project.inner().take_resolve_failed() {
            return Err(e);
        }
        let inner = Arc::new(Inner::new(project, BTreeMap::new(), (Some(follower), verdicts), (options, registry)));
        inner.take_followed(first);
        inner.hear_of_arrivals();
        let watcher = match wake {
            Some(wake) => {
                let (weak, marks) = (Arc::downgrade(&inner), inner.marks());
                let thread = std::thread::Builder::new()
                    .name("eventfull-follow".to_owned())
                    .spawn(move || {
                        // for life: the thread works for this store alone
                        let _hushed = marks.hush();
                        watch_loop(&weak, &*wake, poll);
                    })
                    .map_err(crate::error::io("starting the follower thread of", path))?;
                Some(thread)
            }
            None => None,
        };
        let watcher = Mutex::new(inner.marks().lock("store.watcher"), watcher);
        Ok(Self { inner: inner.into(), watcher })
    }

    /// Read on in a store open to read: what the writing process added since the last look is taken, and the
    /// subscriptions raised when anything changed; whether anything did. A store opened to write reads nothing and
    /// returns false. Waits while the follower's thread reads ([Follow::Watched]), never for its wait for the file; inside
    /// [ReadView::read] it doesn't wait and returns false then.
    ///
    /// # Errors
    ///
    /// A read failed; the next refresh reads the same bytes again. What was found of the other runs is taken still when
    /// the bytes of one are away ([StoreError::is_away]).
    pub fn refresh(&self) -> Result<bool, StoreError> {
        let Some(follower) = &self.inner.follower else { return Ok(false) };
        let mut follower = if ReadView::current().is_some() {
            match follower.try_lock() {
                Ok(f) => f,
                // the follower's thread is at it, perhaps waiting for the other PC
                Err(std::sync::TryLockError::WouldBlock) => return Ok(false),
                Err(std::sync::TryLockError::Poisoned(_)) => follower.held("a follower that panicked leaves its runs in no state to trust"),
            }
        } else {
            follower.held("a follower that panicked leaves its runs in no state to trust")
        };
        let found = follower.refresh()?;
        let behind = follower.take_behind();
        drop(follower);
        let changed = self.inner.take_followed(found);
        behind.map_or(Ok(changed), Err)
    }

    /// A number that changes whenever bytes came or the files changed at the other PC that holds them
    /// ([StoreFiles::arrivals]): what gave [StoreError::NotHere] is read again once it differs. Always 0 for files of this
    /// PC. The subscriptions are raised after each change ([Self::subscribe]), with no [Change] when nothing else came of it.
    pub fn arrivals(&self) -> u64 {
        self.inner.options.files.arrivals()
    }

    /// Why the PC that holds the files is not reached ([StoreFiles::link_error]); None while it is, and for files of this
    /// PC. The subscriptions are raised when it changes.
    pub fn link_error(&self) -> Option<LinkError> {
        self.inner.options.files.link_error()
    }

    /// Whether the files of the project are those of this PC's file system ([StoreFiles::is_file_system]): no read of them
    /// gives [StoreError::NotHere] or [StoreError::Link].
    pub fn is_file_system(&self) -> bool {
        self.inner.options.files.is_file_system()
    }

    /// The newest failure of the follower's thread to read on since the last call ([Follow::Watched]); it goes on
    /// after one, and reads the same bytes again at the next wake.
    pub fn take_follow_failure(&self) -> Option<StoreError> {
        self.inner.follow_failed.held("no panic holds the follower's failure").take()
    }

    /// Whether the store is open to read ([Store::open_read]).
    pub fn is_read_only(&self) -> bool {
        self.inner.project.inner().is_read_only()
    }

    /// In a store open to read, the entries and blocks the follower passed over so far: not whole, or a call the
    /// project's model refused (one about a run whose start was lost).
    pub fn follow_passed(&self) -> u64 {
        self.inner.followed_status().1
    }

    /// In a store open to read, what the follower's walk of the file stopped at and the writer is not writing: the
    /// rest of the file, every block after it unread until it reads. Empty while the walk reads to the end.
    pub fn follow_damage(&self) -> Vec<crate::read::Damage> {
        self.inner.followed_status().0
    }

    /// In a store open to read, where the follower's walk of the project file started: right after the newest
    /// checkpoint, the blocks before it taken from the file's index. None for a walk from the first block, or a store
    /// not open to read. Waits while the follower's thread reads ([Follow::Watched]).
    pub fn follow_start(&self) -> Option<u64> {
        let follower = self.inner.follower.as_ref()?;
        follower.held("a follower that panicked leaves its runs in no state to trust").start()
    }

    /// In a store open to read, the definitions the followed runs took so far, one taken by two runs counted twice: the
    /// count a test or a bench reads to show that closed runs take none. 0 for a store not open to read.
    pub fn follow_definitions(&self) -> u64 {
        let follower = self.inner.follower.as_ref();
        follower.map_or(0, |f| f.held("a follower that panicked leaves its runs in no state to trust").settled())
    }

    /// In a store open to read, where the follow of run `run`'s stream file of track `track` started: right after
    /// the newest checkpoint of its newest piece that has one, the blocks before it taken from the file's index. Of a folder of piece
    /// files it is a byte of the newest file, 0 before that has a checkpoint. None for a walk from the first block, a file not followed (its run closed, or not known yet), or a store not open to read.
    pub fn stream_follow_start(&self, run: RunId, track: TrackId) -> Option<u64> {
        let follower = self.inner.follower.as_ref()?;
        follower
            .held("a follower that panicked leaves its runs in no state to trust")
            .stream_start(run, track)
    }

    /// The project file; None for a store kept in memory ([Store::memory]).
    pub fn path(&self) -> Option<&Path> {
        self.inner.project.path()
    }
}

impl Inner {
    /// The store of `project`, its runs as `runs`, following the file with `follower` when open to read.
    pub(crate) fn new(
        project: ProjectFile,
        runs: BTreeMap<RunId, Entry>,
        (follower, verdicts): (Option<ProjectFollower>, Arc<VerdictTable>),
        (options, references): (StoreOptions, Arc<crate::references::Registry>),
    ) -> Self {
        let marks = options.project.marks;
        let files = OpenFiles::marking(Arc::clone(&options.files), options.open_files_max, marks);
        verdicts.limit_group_sums(options.group_sums_bytes_max);
        let cache = ChunkCache::new(options.chunk_cache_bytes, Arc::clone(&files));
        cache.set_times_budget(options.chunk_times_bytes);
        Self {
            cache,
            verdicts,
            files,
            project,
            references,
            owns_references: std::sync::atomic::AtomicBool::new(true),
            copied: std::sync::OnceLock::new(),
            hub: Arc::new(Hub::new(marks)),
            others: FollowedWaits::new(marks),
            closed: Mutex::new(marks.lock("store.closed"), Default::default()),
            sessions: Mutex::new(marks.lock("store.sessions"), Default::default()),
            inputs: Mutex::new(marks.lock("store.inputs"), Default::default()),
            pending: Mutex::new(marks.lock("store.pending"), Default::default()),
            runs: Mutex::new(marks.lock("store.runs"), runs),
            unsaved: crate::unsaved::Unsaved::new(options.unsaved_bytes_max, marks),
            opens: Arc::new(crate::opener::Pool::new(marks)),
            short: crate::short::ShortRuns::new(marks),
            readers: Mutex::new(
                marks.lock("store.readers"),
                Readers::new(options.opened_runs_bytes_max, options.run_facts_bytes_max),
            ),
            opened: AtomicU64::new(0),
            cursors: crate::readers::Cursors::new(marks),
            holds: Mutex::new(marks.lock("store.holds"), Default::default()),
            around: Mutex::new(marks.lock("store.around"), Default::default()),
            overviews: Mutex::new(marks.lock("store.overviews"), crate::overview::OverviewsKept::default()),
            origin_cache: Mutex::new(marks.lock("store.origin_cache"), Default::default()),
            late: Mutex::new(marks.lock("store.late"), Default::default()),
            late_fills: crate::read::joined::LateFills::new(marks),
            records: Mutex::new(marks.lock("store.records"), Default::default()),
            backfills: Mutex::new(marks.lock("store.backfills"), Default::default()),
            run_clocks: Mutex::new(marks.lock("store.run_clocks"), Default::default()),
            layer_clocks: Mutex::new(marks.lock("store.layer_clocks"), Default::default()),
            idle_clocks: Mutex::new(marks.lock("store.idle_clocks"), Default::default()),
            clock_names: Mutex::new(marks.lock("store.clock_names"), Default::default()),
            index: Mutex::new(marks.lock("store.index"), Default::default()),
            follower: follower.map(|f| Mutex::new(marks.lock("store.follower"), f)),
            stop: std::sync::atomic::AtomicBool::new(false),
            follow_failed: Mutex::new(marks.lock("store.follow_failed"), None),
            follow_status: Mutex::new(marks.lock("store.follow_status"), Default::default()),
            #[cfg(test)]
            before_wait: Mutex::new(marks.lock("store.before_wait"), Default::default()),
            #[cfg(test)]
            run_taken: Mutex::new(marks.lock("store.run_taken"), Default::default()),
            options,
        }
    }

    /// Whether the store marks its operations.
    pub(crate) fn marks(&self) -> Marks {
        self.options.project.marks
    }
}

/// Run `id` in a mark: the first digits of its record's id.
fn number_of(id: RunId) -> u64 {
    let [a, b, c, d, e, f, g, h, ..] = id.record;
    u64::from_be_bytes([a, b, c, d, e, f, g, h])
}

/// How many gaps the run's entries ended, and how many are open: another pair after any gap entry.
fn gaps_of(run: &eventfull_core::RunState) -> (usize, usize) {
    // a hole without an entry is lost only once nothing may be in memory
    (
        run.gaps.values().map(Vec::len).sum(),
        run.open_gaps.len() + run.keep.in_memory.len() * usize::from(!run.is_closed()),
    )
}

impl Inner {
    /// Raise the subscriptions whenever bytes of another PC came, for as long as the store is here.
    fn hear_of_arrivals(&self) {
        let hub = Arc::downgrade(&self.hub);
        self.options.files.on_arrival(Arc::new(move || {
            let hub = hub.upgrade();
            if let Some(hub) = &hub {
                hub.raise();
            }
            hub.is_some()
        }));
    }

    /// Run `id` read from the project: its file, or the pieces of a memory project; its stream files as `which` says.
    pub(crate) fn open_run(&self, id: RunId, which: OpenStreams) -> Result<RunReader, StoreError> {
        let _hushed = self.marks().hush();
        let mut marked = self.marks().span(|| span!("store.run.open", run: u64 = number_of(id), streams: u64 = _));
        let before = self.gaps_said(id);
        if crate::RunOpener::of(self).is_some() {
            self.opens.count(id);
        }
        self.opened.fetch_add(1, Ordering::Relaxed);
        let mut r = self.open_run_as_found(id, which)?;
        self.note_short(id, &r);
        marked.set("streams", r.streams.len());
        r.set_index_pages_bytes_max(self.options.index_pages_bytes_max);
        self.give_gaps(id, &mut r, before)?;
        Ok(r)
    }

    /// Run `id` as `part` read it, with the stream files it left unopened opened as `which` says, nothing else read again. It
    /// is the same opening, taken on ([Store::openings_of]). None where the run is to be opened anew: a file of `part` did
    /// not read.
    pub(crate) fn open_further(&self, id: RunId, part: &RunReader, which: OpenStreams) -> Result<Option<RunReader>, StoreError> {
        let _hushed = self.marks().hush();
        let mut marked = self.marks().span(|| span!("store.run.further", run: u64 = number_of(id), streams: u64 = _));
        let before = self.gaps_said(id);
        let Some(mut r) = self.further_as_found(id, part, which)? else {
            return Ok(None);
        };
        self.note_short(id, &r);
        marked.set("streams", r.streams.len() - part.streams.len());
        r.set_index_pages_bytes_max(self.options.index_pages_bytes_max);
        self.give_gaps(id, &mut r, before)?;
        Ok(Some(r))
    }

    /// Keeps in mind that run `id` was opened as `r` with stream files that are not whole, if it was, to open it again once
    /// one of them changes.
    fn note_short(&self, id: RunId, r: &RunReader) {
        if self.short.note(&*self.options.files, id, r.short.values().cloned().collect()) {
            // who was told of the change found nothing to read again then
            self.hub.raise();
        }
    }

    /// [Self::open_further], its readers as they open.
    fn further_as_found(&self, id: RunId, part: &RunReader, which: OpenStreams) -> Result<Option<RunReader>, StoreError> {
        if let Some(store) = self.holder_of(id)? {
            return store.inner.further_as_found(id, part, which);
        }
        let project = self.project.inner();
        let Some(path) = project.path() else { return Ok(None) };
        part.further(&self.stream_files(id, path), which)
    }

    /// The files of run `id` of the project file at `path`, to be opened now.
    fn stream_files<'a>(&'a self, id: RunId, path: &'a Path) -> StreamFiles<'a> {
        StreamFiles {
            path,
            mode: ReadMode::Prefix,
            open: &self.files,
            cache: &self.cache,
            verdicts: &self.verdicts,
            growing: self.project.inner().grows(),
            is_closed: !self.is_changing(id),
            held: self.project.inner().held_pieces(id),
        }
    }

    /// The store that holds run `id` for this one: of an unsaved run, or of another project. None for a run of this
    /// project.
    fn holder_of(&self, id: RunId) -> Result<Option<Arc<Store>>, StoreError> {
        if let Some(store) = self.unsaved_store(id) {
            return Ok(Some(store));
        }
        // a run of another project: its record, chains and stream files are that project's
        match self.project.data_in(id) {
            Some(p) if p != self.project.id() => self.referenced_store(p).map(Some),
            _ => Ok(None),
        }
    }

    /// The runs the store knows.
    pub(crate) fn runs_known(&self) -> usize {
        self.lock_runs().len()
    }

    /// The gaps run `id`'s entries said ([gaps_of]).
    fn gaps_said(&self, id: RunId) -> (usize, usize) {
        self.with_run_state(id, gaps_of).unwrap_or_default()
    }

    /// Give `r`, run `id` read after `before` was taken of [Self::gaps_said], the gaps of its state tracks. A writer
    /// may end a gap after the read: its shared chain is read on until no gap came since, so the write that ends each
    /// gap is read with it and a value of before a gap never reads as known past it. Whether definitions came, or the
    /// chain was read anew.
    fn give_gaps(&self, id: RunId, r: &mut RunReader, mut before: (usize, usize)) -> Result<bool, StoreError> {
        let mut stale = false;
        loop {
            // compared and given under one lock: no gap comes between
            let now = self.with_run_state(id, |state| {
                let now = gaps_of(state);
                if now == before {
                    r.set_gaps(state);
                }
                now
            });
            match now {
                Some(now) if now != before => before = now,
                _ => return Ok(stale | r.leave_out_gone()?),
            }
            let f = r.events.refresh()?;
            stale |= f.reopened || f.described;
        }
    }

    /// Whether the project file, when it is a copy beside another project's, holds run `id`.
    pub(crate) fn copies(&self, id: RunId) -> bool {
        self.copied.get().is_none_or(|runs| runs.contains(&id))
    }

    /// Run `id` read from the project, its readers as they open.
    fn open_run_as_found(&self, id: RunId, which: OpenStreams) -> Result<RunReader, StoreError> {
        if let Some(store) = self.holder_of(id)? {
            return store.inner.open_run_as_found(id, which);
        }
        if !self.copies(id) {
            let project = self.project.id();
            return Err(StoreError::Reference(crate::references::ReferenceError::NotCopied { project, run: id }));
        }
        let project = self.project.inner();
        let heads = project.run(id).map(|r| r.pruned).unwrap_or_default();
        if let Some(path) = project.path() {
            // a file pruned by another process may still be kept open here: let go, its space is freed
            let files = crate::layout::files_dir(path);
            for track in heads.keys() {
                for place in crate::stream_place::both(&files, id, *track) {
                    place.forget(&self.files);
                }
            }
            let memory = project.memory_tracks().chains_of(id);
            return RunReader::open_project_streams(&self.stream_files(id, path), id, which)
                .map(|r| r.with_heads(&heads).with_memory(memory, &self.cache));
        }
        let (tapes, own) = {
            let ring = project.ring().expect("a project without a file is kept in memory");
            (ring.tapes.clone(), ring.own().pieces_of(id))
        };
        RunReader::open_memory(tapes, id, ReadMode::Prefix, (&self.files, &self.cache), &self.verdicts)
            .map(|r| r.with_heads(&heads).with_memory(own, &self.cache))
    }
}

impl Inner {
    /// The store of project `project`, which holds the data of some run of this one's view. Refused when it was
    /// not found ([ReferenceError::Missing](crate::references::ReferenceError::Missing)).
    pub(crate) fn referenced_store(&self, project: ProjectId) -> Result<Arc<Store>, StoreError> {
        if let Some(s) = self.references.store(project) {
            return Ok(s);
        }
        let looked = self.references.found(project).unwrap_or_default().looked;
        let recorded = self
            .project
            .inner()
            .with_model(|m| m.references().get(&project).map(|r| r.path.clone()).unwrap_or_default());
        Err(StoreError::Reference(crate::references::ReferenceError::Missing { project, recorded, looked }))
    }

    /// Every run the project's view holds now known to the store: those references brought in since its open.
    pub(crate) fn know_runs(&self) {
        let ids: Vec<RunId> = self.project.state().runs.keys().copied().collect();
        let mut runs = self.lock_runs();
        for id in ids {
            runs.entry(id).or_insert(Entry::Closed);
        }
    }
}

impl Store {
    /// The open project file: its id, its state, its calls.
    pub fn project(&self) -> &ProjectFile {
        &self.inner.project
    }

    /// The stretches track `track` of run `run` recorded nothing over ([EventsWriter::gap](crate::EventsWriter::gap)),
    /// as the project's entries read so far say: in order, apart. A state track's gap no write ended yet is not among
    /// them ([Self::open_gap]).
    pub fn gaps(&self, run: RunId, track: TrackId) -> Vec<TickSpan> {
        self.inner.with_run_state(run, |r| r.gaps.get(&track).cloned()).flatten().unwrap_or_default()
    }

    /// Where the value of state track `track` of run `run` is unknown from until its next write, as the project's
    /// entries read so far say ([EventsWriter::gap_from](crate::EventsWriter::gap_from)); None once that write ended it.
    pub fn open_gap(&self, run: RunId, track: TrackId) -> Option<Tick> {
        self.inner.with_run_state(run, |r| r.open_gaps.get(&track).copied()).flatten()
    }

    /// The stretches of track `track` of run `run` a memory bound dropped, in order, apart, each with its bound and
    /// when: as the project's entries read so far say, or for a memory-only track, as its bound dropped them.
    pub fn evicted(&self, run: RunId, track: TrackId) -> Vec<eventfull_core::Eviction> {
        self.inner.evicted(run, track)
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

    /// Start writing the run of `run` into the project file: registered before anything of it is written, raising
    /// the store's subscribers at every change. With [RunOptions::put] the run is shown over those tracks from its
    /// start. Refused when the run is registered or in the file already, or reads a run the project deleted.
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
        if self.is_read_only() {
            return Err(StoreError::Refused(Refused::ReadOnly));
        }
        if let Some(i) = run.inputs.iter().find(|i| self.inner.run_state(i.run).is_some_and(|r| r.hidden || r.removed)) {
            return Err(StoreError::Runs(crate::RunRefused::Deleted { run: i.run }));
        }
        if options.storage == crate::Storage::Saved {
            self.inner.refuse_unsaved_inputs(run.inputs.iter().map(|i| i.run))?;
        }
        let names = self.inner.clock_names();
        let saved = names.save_record(run)?;
        // what a run makes of modules' data alone says no more of the clocks than the modules did
        let of_modules = !run.inputs.is_empty() && run.inputs.iter().all(|i| names.is_by_module(i.run));
        let run: &RunRecordOwned = &saved;
        let claims = RunWriter::ids_of(run, &options, note.as_ref())?;
        if let Some(id) = claims.first() {
            self.inner.lock_records().insert(*id, Arc::new(run.clone()));
            let mut index = self.inner.lock_index();
            index.learn(*id, run);
            index.own(*id);
        }
        {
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
                self.inner.unclaim_unsaved(*id);
            }
            e
        };
        let put = options.put.clone();
        let writer = match options.storage {
            crate::Storage::Saved => RunWriter::begin_noted_in(&self.inner.project, run, options, note, Arc::clone(&self.inner.verdicts)),
            crate::Storage::Unsaved { bytes_max } => self.inner.begin_unsaved(run, &claims, (options, note), bytes_max),
        }
        .map_err(unclaim)?;
        let id = writer.id();
        if of_modules {
            writer.mark_by_module().map_err(unclaim)?;
        }
        if let Some((tracks, range)) = put {
            // over the tracks' tops as they are now: the rerun is the newest layer of each
            self.inner.put_unchecked(id, tracks, range, None).map_err(unclaim)?;
        }
        Ok(self.registered(writer, claims))
    }

    /// A run's writer just begun or reopened in the project file, registered as live.
    fn registered(&self, writer: RunWriter, claims: Vec<RunId>) -> StoreWriter {
        let id = writer.id();
        let live = writer.live();
        live.attach(Attached {
            hub: Arc::clone(&self.inner.hub),
            registry: Arc::new(StoreRegistry(Arc::downgrade(&self.inner))),
        });
        {
            // its counts at the last close go in the step that shows its writer: a wait finds one or the other
            let mut runs = self.inner.lock_runs();
            self.inner.lock_closed().remove(&id);
            self.inner.lock_sessions().insert(id, Session::begin());
            runs.insert(id, Entry::Live(live));
        }
        self.inner.hub.raise();
        self.inner.others.wake_if(|w| w.run == id, |_| None);
        StoreWriter {
            writer,
            inner: Arc::clone(&self.inner).into(),
            claims,
            closed: false,
        }
    }

    /// Show run `run` over `tracks`, over `range` or over everything it holds when none, as the newest layer of each:
    /// the put goes over their tops. Refused for a run not in the project, hidden, missing one of the tracks, aborted
    /// unless `aborted` allows it, or counting one of the tracks on another clock than the layers below with no two-way
    /// route of the [clock graph](crate::ClockGraph) between them.
    pub fn put(&self, run: RunId, tracks: &[TrackId], range: Option<ClockSpan>, aborted: Aborted) -> Result<FactRef, StoreError> {
        self.inner.check_put(run, tracks, range, aborted, None)?;
        self.inner.put_unchecked(run, tracks.to_vec(), range, None)
    }

    /// [Store::put] of run `run` of project `from`, which this project references: its data is read from the file
    /// of `from`, or of the project `from` reaches it through. Refused for a project not referenced
    /// ([Missing::Reference](eventfull_core::Missing::Reference)) and as [Store::put] is, the run checked as `from`
    /// holds it.
    pub fn put_from(
        &self,
        from: ProjectId,
        run: RunId,
        tracks: &[TrackId],
        range: Option<ClockSpan>,
        aborted: Aborted,
    ) -> Result<FactRef, StoreError> {
        self.inner.check_put(run, tracks, range, aborted, Some(from))?;
        let at = self.inner.put_unchecked(run, tracks.to_vec(), range, Some(from))?;
        self.inner.know_runs();
        Ok(at)
    }

    /// Show `run` whole over every track it holds now: what a rerun does. Returns those tracks. Refused for an
    /// aborted run.
    pub fn set_current(&self, run: RunId) -> Result<Vec<TrackId>, StoreError> {
        let tracks: Vec<TrackId> = self.inner.tracks_of(run)?.into_iter().collect();
        self.put(run, &tracks, None, Aborted::Refuse)?;
        Ok(tracks)
    }

    /// Take put `put` back for `tracks`: the run is no longer shown over them.
    pub fn withdraw(&self, put: FactRef, tracks: &[TrackId]) -> Result<(), StoreError> {
        self.inner.project.call(CallOwned::Withdraw(WithdrawOwned { put, tracks: tracks.to_vec() }))?;
        self.inner.raise();
        Ok(())
    }

    /// Undo entry `of` (a put, a withdrawal, a delete): its inverse is applied, and the subscribers hear of it. Returns
    /// the undo's own entry, which [Store::redo_entry] takes. Refused for an entry with no inverse or undone already.
    pub fn undo_entry(&self, of: EntryRef) -> Result<EntryRef, StoreError> {
        let undo = self.inner.project.call(CallOwned::Undo(Undo { of }))?;
        self.inner.raise();
        Ok(undo)
    }

    /// Undo undo `of`, an entry [Store::undo_entry] returned: what it undid holds again, and the subscribers hear of it.
    pub fn redo_entry(&self, of: EntryRef) -> Result<EntryRef, StoreError> {
        let redo = self.inner.project.call(CallOwned::Redo(Redo { of }))?;
        self.inner.raise();
        Ok(redo)
    }

    /// Hide run `run`: a put of it is refused until [Store::restore_run]. Its bytes stay
    /// in the project file. Refused while a put of the run is in force, one withheld not counted, and with
    /// [RunRefused::Writing](crate::RunRefused::Writing) while a reopen or a prune does its file work on it, or while
    /// the run it is the backfill run of is written again.
    pub fn delete_run(&self, run: RunId) -> Result<(), StoreError> {
        self.call(CallOwned::DeleteRun(RunOnly { run }))?;
        Ok(())
    }

    /// Show run `run` again after [Store::delete_run]. Refused for a run not hidden, or whose bytes are removed.
    pub fn restore_run(&self, run: RunId) -> Result<(), StoreError> {
        self.inner.project.call(CallOwned::RestoreRun(RunOnly { run }))?;
        self.inner.raise();
        Ok(())
    }

    /// Prune track `track` of run `run` (CORE-133): its stream file is removed, and the project file keeps its head
    /// ([crate::head]): the run, its record, its puts and the track's definition, chunk directory and summaries stay.
    /// Reads of the track give its summaries and, where its items were, a [Pruned](crate::HoleWhy::Pruned) hole. No
    /// other track or run is touched. The head and the [PruneTrack](eventfull_core::PruneTrack) entry naming it are
    /// synced before the file goes: a crash leaves the track whole or pruned, and the next open removes a file whose
    /// prune was written.
    ///
    /// # Errors
    ///
    /// The model's refusals ([StoreError::Project]): a run not closed, removed, or with the track pruned already;
    /// [RunRefused::Writing](crate::RunRefused::Writing) while a writer holds the run,
    /// [RunRefused::NotFound](crate::RunRefused::NotFound) for a run this store doesn't know, and
    /// [RunRefused::NoStreamFile](crate::RunRefused::NoStreamFile) for a track in the project file or a memory
    /// project; [RunRefused::NotWhole](crate::RunRefused::NotWhole) for a stream file with a damaged index, which stays;
    /// [RunRefused::NamedByPath](crate::RunRefused::NamedByPath) for a run that a path or an older version of
    /// one names. [Refused::SlotsLeftOut] where the open left out slots, which may name it too. [Refused::ReadOnly] in a store
    /// open to read.
    pub fn prune_track(&self, run: RunId, track: TrackId) -> Result<EntryRef, StoreError> {
        let _hushed = self.inner.marks().hush();
        if self.is_read_only() {
            return Err(StoreError::Refused(Refused::ReadOnly));
        }
        self.inner.take_closed(run)?;
        #[cfg(test)]
        self.inner.pause_run_taken();
        let pruned = self.prune_claimed(run, track);
        self.inner.lock_runs().insert(run, Entry::Closed);
        if pruned.is_ok() {
            self.inner.raise();
        }
        pruned
    }

    /// [Store::prune_track] with the run taken.
    fn prune_claimed(&self, run: RunId, track: TrackId) -> Result<EntryRef, StoreError> {
        let project = self.inner.project.inner();
        let through = self.inner.files.through();
        let place = project
            .files_dir()
            .map(|files| crate::stream_place::find_stream(&**through, &files, run, track))
            .transpose()?;
        let at = project.prune(run, track, || match &place {
            Some(place) if place.newest(&**through).exists()? => crate::head::make(&**through, run, track, place),
            _ => Err(StoreError::Runs(crate::RunRefused::NoStreamFile { run, track })),
        })?;
        self.inner.lock_readers().remove(run);
        let place = place.expect("a prune is written only for a stream file");
        place.forget(&self.inner.files);
        place.remove()?;
        Ok(at)
    }

    /// Make `call` on the project ([ProjectFile::call]): a user item, a pin, a map segment, any edit. Subscribers
    /// hear of it. A manual map segment that would close a loop of maps is refused ([Refused::MapLoop]); one an undo
    /// or redo brings back is not, and the clock graph leaves it out ([ClockGraph::loops](crate::ClockGraph::loops)).
    ///
    /// A clock in it goes by its name ([ClockNames](crate::ClockNames)) or as it is saved, by its key and a run. The entry
    /// keeps what the clock is, for when the run is gone.
    ///
    /// # Errors
    ///
    /// Tell the person of these, whose comment is not saved: [Refused::NoClock] for a name whose clock is no more, and
    /// [Refused::ClockDefinedAgain] for a clock of a run that was taken again and defines the key otherwise than when an
    /// earlier entry named it, unless another run defines the clock too.
    pub fn call(&self, mut call: CallOwned) -> Result<eventfull_core::EntryRef, StoreError> {
        let names = self.inner.save_call(&mut call)?;
        self.check_map_loop(&call)?;
        let at = self
            .inner
            .project
            .call_unless(None, call, names.as_deref(), |c| self.inner.refuse_delete_of_taken(c))?;
        self.inner.raise();
        Ok(at)
    }

    /// [Store::call] made by `actor` ([ProjectFile::call_as]): a widget's edit, an agent's op. Subscribers hear of it.
    pub fn call_as(&self, actor: eventfull_core::Actor, mut call: CallOwned) -> Result<eventfull_core::EntryRef, StoreError> {
        let names = self.inner.save_call(&mut call)?;
        self.check_map_loop(&call)?;
        let at = self
            .inner
            .project
            .call_unless(Some(actor), call, names.as_deref(), |c| self.inner.refuse_delete_of_taken(c))?;
        self.inner.raise();
        Ok(at)
    }

    /// [ProjectFile::call_made_as]: the call `make` makes from the model as it is, by `actor`. Subscribers hear of it.
    pub fn call_made_as<E>(
        &self,
        actor: eventfull_core::Actor,
        make: impl FnOnce(&eventfull_core::ProjectModel, eventfull_core::EntryRef) -> Result<CallOwned, E>,
    ) -> Result<eventfull_core::EntryRef, crate::CallMadeError<E>> {
        // of a call that puts no clock they are not needed, which is not known before it is made
        let names = self.inner.clock_names();
        let saved = |model: &eventfull_core::ProjectModel, next: eventfull_core::EntryRef| -> Result<CallOwned, crate::CallMadeError<E>> {
            let mut call = make(model, next).map_err(crate::CallMadeError::Maker)?;
            names.save_call(&mut call, model).map_err(crate::CallMadeError::Store)?;
            Ok(call)
        };
        let at = self.inner.project.call_made_keeping(actor, Some(&names), saved).map_err(|e| match e {
            crate::CallMadeError::Maker(e) => e,
            crate::CallMadeError::Store(e) => crate::CallMadeError::Store(e),
        })?;
        self.inner.raise();
        Ok(at)
    }

    /// [Refused::MapLoop] for a manual map segment of a pair with no current map whose clocks are joined already,
    /// [Refused::MapOfPlaces] for one of a clock that counts no time.
    fn check_map_loop(&self, call: &CallOwned) -> Result<(), StoreError> {
        let CallOwned::PutMapSegment(p) = call else { return Ok(()) };
        let graph = self.clock_graph()?;
        // a manual segment goes before a module's map, which then gives way
        let named = |clock| graph.names().means(clock).ok_or(StoreError::Refused(Refused::NoClock { clock }));
        let (from, to) = p.clocks();
        let counts_places = |clock| graph.names().said(clock).is_some_and(|(rate, _)| rate.is_none());
        if let Some(places) = [from, to].into_iter().find(|c| counts_places(*c)) {
            return Err(StoreError::Refused(Refused::MapOfPlaces { clock: places.key }));
        }
        let (from, to) = (named(from)?, named(to)?);
        if graph.current(from, to).is_none() && graph.has_path_without_modules(from, to) {
            return Err(StoreError::Refused(Refused::MapLoop { from: p.from, to: p.to }));
        }
        Ok(())
    }

    /// Undo `actor`'s newest edit in force ([ProjectFile::undo_as]). Subscribers hear of it.
    pub fn undo_as(&self, actor: eventfull_core::Actor) -> Result<eventfull_core::EntryRef, StoreError> {
        let at = self.inner.project.undo_as(actor)?;
        self.inner.raise();
        Ok(at)
    }

    /// Redo `actor`'s newest undo since its last edit ([ProjectFile::redo_as]). Subscribers hear of it.
    pub fn redo_as(&self, actor: eventfull_core::Actor) -> Result<eventfull_core::EntryRef, StoreError> {
        let at = self.inner.project.redo_as(actor)?;
        self.inner.raise();
        Ok(at)
    }

    /// Undo the open's actor's newest edit in force, on whichever track it is ([ProjectFile::undo]). Subscribers hear
    /// of it.
    pub fn undo(&self) -> Result<eventfull_core::EntryRef, StoreError> {
        let at = self.inner.project.undo()?;
        self.inner.raise();
        Ok(at)
    }

    /// Redo the open's actor's newest undo since its last edit ([ProjectFile::redo]). Subscribers hear of it.
    pub fn redo(&self) -> Result<eventfull_core::EntryRef, StoreError> {
        let at = self.inner.project.redo()?;
        self.inner.raise();
        Ok(at)
    }

    /// The layers of `track`, oldest first.
    pub fn layers(&self, track: TrackId) -> Vec<Layer> {
        let layers = self.inner.layers_apart(&crate::Apart::new());
        layers.get(&crate::LaneTrack::of(track)).map(|l| l.to_vec()).unwrap_or_default()
    }

    /// The layers of every track some put shows, oldest first.
    pub fn all_layers(&self) -> BTreeMap<TrackId, Vec<Layer>> {
        self.inner.layers()
    }

    /// The run record of run `id`, as the project file holds it.
    pub fn run_record(&self, id: RunId) -> Result<RunRecordOwned, StoreError> {
        let record = self.inner.record_of(id).ok_or(StoreError::Runs(crate::RunRefused::Unreadable { run: id }))?;
        Ok(Arc::unwrap_or_clone(record))
    }

    /// Reopen run `id` of the project to write on after its close, as [RunWriter::reopen_in] does with `options`, the
    /// new session's: the run is written in this store again, and its backfill run when a late item comes. Its tracks have
    /// the numbers [Self::described] lists them under ([RunWriter::track_number]), not those they were added under.
    ///
    /// # Errors
    ///
    /// [RunRefused::Writing](crate::RunRefused::Writing) while this store writes the run;
    /// [RunRefused::NotFound](crate::RunRefused::NotFound) for a run the project doesn't hold.
    pub fn reopen(&self, id: RunId, options: RunOptions) -> Result<StoreWriter, StoreError> {
        if self.is_read_only() {
            return Err(StoreError::Refused(Refused::ReadOnly));
        }
        self.inner.take_closed(id)?;
        let unclaim = |e| {
            self.inner.lock_runs().insert(id, Entry::Closed);
            e
        };
        let run = self
            .inner
            .record_of(id)
            .ok_or(StoreError::Runs(crate::RunRefused::Unreadable { run: id }))
            .map_err(unclaim)?;
        let backfill = crate::write::run_id(&crate::write::backfill_run(&run, id), id.nonce)
            .ok_or(StoreError::Runs(crate::RunRefused::Unreadable { run: id }))
            .map_err(unclaim)?;
        let claims = vec![id, backfill];
        {
            let mut runs = self.inner.lock_runs();
            // the one it had stays shown as closed until a late item makes its writer; else one may still come
            let claimed = match runs.get(&backfill) {
                Some(Entry::Claimed | Entry::Taken | Entry::Live(_) | Entry::Followed(..)) => {
                    drop(runs);
                    return Err(unclaim(StoreError::Runs(crate::RunRefused::Writing { run: backfill })));
                }
                Some(Entry::Closed) => Entry::Taken,
                None => Entry::Claimed,
            };
            runs.insert(backfill, claimed);
            drop(runs);
            let read: Vec<RunId> = run.inputs.iter().map(|i| i.run).chain([id]).collect();
            self.inner.lock_pending().insert(backfill, read);
        }
        let unclaim = |e| {
            let mut runs = self.inner.lock_runs();
            runs.insert(id, Entry::Closed);
            give_back(&mut runs, backfill);
            drop(runs);
            self.inner.lock_pending().remove(&backfill);
            e
        };
        self.inner.lock_records().insert(id, run.clone());
        self.inner.lock_index().own(id);
        self.inner.lock_readers().remove(id);
        #[cfg(test)]
        self.inner.pause_run_taken();
        let writer = RunWriter::reopen_noted_in(&self.inner.project, id, options, Arc::clone(&self.inner.verdicts)).map_err(unclaim)?;
        Ok(self.registered(writer, claims))
    }

    /// The cursors that read its runs now, each with how far it is behind.
    pub fn readers(&self) -> Vec<crate::ReaderStats> {
        self.inner.cursors.stats()
    }

    /// A new subscriber: its first look sees every run and track as changed.
    pub fn subscribe(&self) -> Subscription {
        Subscription {
            signal: self.inner.hub.subscribe(),
            slot: Arc::new(WaitSlot::new(self.inner.marks())),
            waiting: None,
            inner: Arc::downgrade(&self.inner).into(),
            tracks: BTreeMap::new(),
            runs: BTreeMap::new(),
            covered: BTreeMap::new(),
            // calls before the subscription are no change to it
            project: (self.inner.project.inner().version(), self.inner.unsaved.moves()),
            renewed: self.inner.short.renewed(),
        }
    }

    /// Every run of the store and the layers of every track, as of now.
    pub fn snapshot(&self) -> Result<StoreSnapshot, StoreError> {
        let mut snap = StoreSnapshot::default();
        for (id, e) in self.inner.shown() {
            match e {
                Entry::Live(l) => {
                    snap.runs.insert(id, l.snapshot());
                }
                Entry::Followed(s, _) => {
                    snap.runs.insert(id, RunSnapshot::clone(&s));
                }
                Entry::Closed => {
                    snap.closed.insert(id);
                }
                Entry::Claimed | Entry::Taken => {}
            }
        }
        // a backfill run made since the entries were read is in its run already
        for run in snap.runs.values() {
            let mut inside = run.backfill.as_deref();
            while let Some(b) = inside {
                snap.closed.remove(&b.run);
                inside = b.backfill.as_deref();
            }
        }
        snap.layers = self.inner.layers();
        Ok(snap)
    }

    /// The timeline of the store as of now: every track's layers, read through cursors.
    pub fn timeline(&self) -> Result<Timeline, StoreError> {
        self.timeline_apart(&crate::Apart::new())
    }

    /// The timeline of the store as of now with the layers of each project in `apart` kept apart
    /// ([LaneTrack](crate::LaneTrack)): each part of a track read as a track of its own ([Timeline::lane]).
    pub fn timeline_apart(&self, apart: &crate::Apart) -> Result<Timeline, StoreError> {
        Ok(Timeline::now(&self.inner, apart))
    }

    /// The layers of every part of every track some put shows, oldest first, with the layers of each project in
    /// `apart` kept apart ([LaneTrack](crate::LaneTrack)).
    pub fn layers_apart(&self, apart: &crate::Apart) -> BTreeMap<crate::LaneTrack, Vec<Layer>> {
        self.inner.layers_apart(apart).iter().map(|(lane, l)| (*lane, l.to_vec())).collect()
    }

    /// [Self::layers_apart] made from nothing, whatever is kept: what a test compares the kept ones with.
    #[cfg(feature = "fakes")]
    pub fn layers_from_nothing(&self, apart: &crate::Apart) -> BTreeMap<crate::LaneTrack, Vec<Layer>> {
        self.inner.layers_from_nothing(apart).iter().map(|(lane, l)| (*lane, l.to_vec())).collect()
    }

    /// The definitions of run `id`: of its writer while this process writes it, else of the project file.
    pub fn described(&self, id: RunId) -> Result<Arc<Described>, StoreError> {
        self.inner.described(id)
    }

    /// The tracks that eventfull wrote into run `run` about its other tracks: origin tracks
    /// ([StoreNote::OriginMap], [StoreNote::OriginBySource]) and numbers of a feed ([StoreNote::FeedNumbers]). They are
    /// read through the run, take no put and are no lanes. Also of a run being written. Refused as
    /// [Self::described] refuses.
    pub fn own_tracks(&self, run: RunId) -> Result<BTreeSet<TrackId>, StoreError> {
        Ok(self.described(run)?.own_tracks().collect())
    }

    /// Where track `track` of closed run `run`, one with a stream file of its own, ends, as the project file states it: its
    /// first item, one past its last and their ticks. The stream file is not read. A track stated holds an item.
    ///
    /// None where nothing is stated, the run is being written, or the stream file is gone or not as long as stated: the
    /// track is to be read then. A different file of the same length is not told from the closed one here. The first read of
    /// the track finds that it holds another track, and gives none of its items.
    pub fn stated_end(&self, run: RunId, track: TrackId) -> Result<Option<eventfull_core::TrackEndOwned>, StoreError> {
        if self.inner.is_changing(run) {
            return Ok(None);
        }
        let index = self.inner.run_index_for(run, Need::Said)?;
        let reader = &index.reader;
        let end = reader.events.described().stated_end(track, eventfull_core::ChainRef::Stream(track));
        Ok(end.filter(|end| reader.as_stated.contains(&track) && end.first_item < end.end_item).cloned())
    }

    /// The sealed chunks of track `track` of closed run `run` in the track's stream file, by first item. The run opened is
    /// shared with the timelines and kept as they keep it, and of its stream files this one alone is opened where the
    /// project file tells enough of the others. Refused as [Self::read_run] refuses.
    pub fn stream_chunks(&self, run: RunId, track: TrackId) -> Result<StreamChunks, StoreError> {
        if !self.inner.lock_runs().contains_key(&run) {
            return Err(StoreError::Runs(crate::RunRefused::NotFound { run }));
        }
        let index = self.inner.run_index_for(run, Need::Alone(track))?;
        let reader = &index.reader;
        if let Some(chain) = reader.streams.get(&track) {
            return Ok(StreamChunks::Listed(chain.chunks(track)?.iter().copied().collect()));
        }
        let is_shared = reader.events.described().track_by_id(track).is_some();
        Ok(if is_shared { StreamChunks::InProject } else { StreamChunks::NoFile })
    }

    /// The digest of track `track` of run `run` ([RunReader::track_digest]): what proves two runs, of this project or
    /// of two, hold the same data. Refused as [Self::read_run] refuses.
    pub fn track_digest(&self, run: RunId, track: TrackId) -> Result<TrackHash, StoreError> {
        self.read_run(run)?.track_digest(track)
    }

    /// Run `id` read from the project file. A run this process writes comes with its series' open frames
    /// ([RunReader::set_open_series]); after each refresh of its chains, give it [Self::open_series] again.
    pub fn read_run(&self, id: RunId) -> Result<HeldRun, StoreError> {
        if !self.inner.lock_runs().contains_key(&id) {
            return Err(StoreError::Runs(crate::RunRefused::NotFound { run: id }));
        }
        let opener = crate::RunOpener::of(&self.inner);
        let reader = match &opener {
            Some(opener) => opener.own(&self.inner, id)?,
            None => self.inner.open_run_with_series(id, OpenStreams::All)?,
        };
        let mut held = HeldRun { reader, run: id, _hold: self.inner.hold(id) };
        // opened by another thread a while ago: read on to what the run holds now
        if opener.is_some() && self.inner.is_changing(id) {
            self.refresh_held(&mut held);
        }
        Ok(held)
    }

    /// The opened runs the store keeps, what is known of closed ones, and how often it opened one. Each run kept is counted anew,
    /// O(their lists), and those past [StoreOptions::opened_runs_bytes_max] go.
    pub fn kept_runs(&self) -> crate::KeptRuns {
        let opened = self.inner.lock_readers().opened();
        for (id, index) in &opened {
            self.inner.count_opened(*id, index);
        }
        let (runs, bytes, facts_bytes) = self.inner.lock_readers().kept();
        crate::KeptRuns {
            runs,
            bytes,
            facts_bytes,
            opened: self.inner.opened.load(Ordering::Relaxed),
        }
    }

    /// The open frames of run `id`'s series, those its writer holds until a seal, when this process writes it. Take
    /// them before a refresh of the run's chains and give them to its reader after ([RunReader::set_open_series]).
    pub fn open_series(&self, id: RunId) -> Option<BTreeMap<TrackId, OpenSeries>> {
        self.inner.live_of(id).map(|l| l.series_snapshot())
    }

    /// Reads `held`'s chains on from where they were, the shared one and each track's own, then gives it its writer's
    /// open frames ([Self::open_series]), taken before the chains so a seal between leaves no frame out: a run being
    /// written followed in place, its new samples and items read without reading the rest again.
    pub fn refresh_held(&self, held: &mut HeldRun) -> HeldRefresh {
        let open = self.open_series(held.run);
        let banks = self.inner.live_of(held.run).map(|l| l.banks_open());
        let mut r = self.refresh_chains(held);
        held.reader.set_open_banks(banks.unwrap_or_default());
        if let Some(open) = open
            && let Err(e) = held.reader.set_open_series(open)
        {
            r.failed.get_or_insert(e);
        }
        r
    }

    /// [Self::refresh_held] for a reader that takes its writer's open frames itself: it gives `held` none, and takes
    /// none from the writer. Such a reader takes them before this call, so a seal between leaves no frame out.
    pub(crate) fn refresh_chains(&self, held: &mut HeldRun) -> HeldRefresh {
        let _hushed = self.inner.marks().hush();
        let gaps = self.inner.gaps_said(held.run);
        let mut r = HeldRefresh::default();
        match held.reader.events.refresh() {
            Ok(f) => r.shared_stale = f.reopened || f.described,
            Err(e) => r.failed = Some(e),
        }
        for (track, chain) in &mut held.reader.streams {
            match chain.refresh() {
                Ok(f) if f.reopened || f.described => r.stale.push(*track),
                Ok(_) => {}
                Err(e) => {
                    // a chain whose bytes are away reads on from where it is
                    if !e.is_away() {
                        r.stale.push(*track);
                    }
                    r.failed.get_or_insert(e);
                }
            }
        }
        // it may read the shared chain on, which lets go of the open frames: those are given after
        match self.inner.give_gaps(held.run, &mut held.reader, gaps) {
            Ok(stale) => r.shared_stale |= stale,
            Err(e) => {
                r.failed.get_or_insert(e);
            }
        }
        r
    }

    /// The live edge on `clock` of run `id`, which this process writes ([LiveRun::covered]): where a live view puts its
    /// cursor. It is for drawing and promises nothing for a track, which [RunCursor::complete_to](crate::RunCursor)
    /// does. None for a run this process does not write, or whose writer said none yet.
    pub fn covered(&self, id: RunId, clock: ClockKey) -> Option<Tick> {
        let live = self.inner.live_of(id)?;
        // the run says it of the key: no names are made here, which a frame asks once a lane
        let key = self.inner.lock_clock_names().as_ref().map_or(clock, |made| made.names().key(clock));
        live.covered(key).map(Tick)
    }

    /// The tick of `clock` up to which track `track` of run `id`, which this process writes, is written: the later of what
    /// its writer said of the track ([RunWriter::cover_track_to](crate::RunWriter::cover_track_to)) and of the whole run on the
    /// clock. No other track of the run holds it back, as one does [Self::covered]. None for a run this process does not
    /// write, and where neither was said.
    pub fn covered_of(&self, id: RunId, track: TrackId, clock: ClockKey) -> Option<Tick> {
        let live = self.inner.live_of(id)?;
        let key = self.inner.lock_clock_names().as_ref().map_or(clock, |made| made.names().key(clock));
        live.covered_of(track, key).map(Tick)
    }

    /// The run with id `id`, as the run records the store knows say.
    pub fn claim(&self, id: RunId) -> Result<Claim, StoreError> {
        whole(|| {
            self.inner.learn_known(Some(id));
            Ok(self.inner.lock_index().claim(id))
        })
    }

    /// The run whose record hashes to `record`, as the run records the store knows say.
    pub fn claim_record(&self, record: [u8; 16]) -> Result<Claim, StoreError> {
        whole(|| {
            self.inner.learn_known(None);
            Ok(self.inner.lock_index().claim_record(record))
        })
    }

    /// The runs that read track `track` of run `run`, as their lineage says.
    pub fn read_by(&self, run: RunId, track: TrackId) -> Result<ReadBy, StoreError> {
        whole(|| {
            self.inner.learn_known(Some(run));
            Ok(self.inner.lock_index().read_by(run, track))
        })
    }

    /// Check run `id`'s lineage against its sources in the project, as `checks` says ([check_lineage]).
    pub fn verify_lineage(&self, id: RunId, checks: ChunkChecks) -> Result<LineageCheck, StoreError> {
        let run = self.read_run(id)?;
        let mut sources: BTreeMap<RunId, (HeldRun, SourceProofs<crate::sources::ProjectPiece>)> = BTreeMap::new();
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

    /// The state in force at `at` of every relation target of track `track` of run `id`: the item of the target's
    /// state track, None for a target run the store doesn't hold.
    pub fn context_at(&self, id: RunId, track: TrackId, at: Tick) -> Result<Vec<crate::read::ContextAt>, StoreError> {
        let reader = self.read_run(id)?;
        let relations = reader.context_relations(track)?;
        if !relations.is_empty() {
            self.inner.learn_known(None);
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

    /// Run `id` and its backfill run, read for their relations. A backfill run that does not read is an error: without it
    /// the run's late items would be missing unsaid.
    pub fn read_relations(&self, id: RunId) -> Result<HeldRelations, StoreError> {
        let run = self.read_run(id)?;
        let backfill = self.inner.backfill_run_of(id)?.map(|b| self.read_run(b)).transpose()?;
        Ok(HeldRelations { run, backfill })
    }

    /// Reads the run of `held` on from where it was, its shared chain first, then its stream files: what
    /// [Self::read_relations] opens whole. Its backfill run stays as it was read.
    ///
    /// # Errors
    ///
    /// The first failure of a chain to read on: `held` is then in no state to read, and is opened again.
    pub fn refresh_relations(&self, held: &mut HeldRelations) -> Result<(), StoreError> {
        self.refresh_chains(&mut held.run).failed.map_or(Ok(()), Err)
    }

    /// End the project file's piece being written now ([ProjectFile::cut]).
    pub fn cut(&self) -> Result<(), StoreError> {
        self.inner.project.cut()
    }

    /// End undo for as long as this open lasts, so that a compact gives back what only an undo needed ([ProjectFile::end_undo]).
    /// Subscribers hear of it.
    pub fn end_undo(&self) -> Result<(), StoreError> {
        self.inner.project.end_undo()?;
        self.inner.raise();
        Ok(())
    }

    /// Close the store and its project file ([ProjectFile::close]): every run still written ended, every unit sent
    /// placed, the file's lock let go, though others may hold the store still. A run's writer, a timeline or a
    /// subscription holding it refuses what would write from then on ([Refused::ProjectClosed]) and reads what the
    /// file held. The unsaved runs are lost with it, unless taken off before ([Store::take_unsaved]).
    ///
    /// Where the disk refuses what runs have in memory only, the error is [StoreError::CloseWaits] and the store stays open: those
    /// runs take no more data and read on, every other run goes on. Call again once there is room
    /// ([RunWriter::close](crate::RunWriter::close)), or give the data up ([Self::close_losing_unwritten]). The store stays open too
    /// where a run with such data can't be closed for another reason: the error is that one, and the run takes data still.
    pub fn close(&self) -> Result<(), StoreError> {
        self.close_told().map(drop)
    }

    /// [Self::close], telling what the gather at the close did ([ProjectFile::close_told]).
    pub fn close_told(&self) -> Result<crate::ProjectClosed, StoreError> {
        self.close_or_wait(OnRefused::Wait)
    }

    /// [Self::close_told], and data that the disk refuses is lost for good, named as holes
    /// ([RunWriter::close_losing_unwritten](crate::RunWriter::close_losing_unwritten)).
    pub fn close_losing_unwritten(&self) -> Result<crate::ProjectClosed, StoreError> {
        self.close_or_wait(OnRefused::Lose)
    }

    /// What closes that the disk refused have left to write now, of every run; None where no close waits.
    pub fn close_waits(&self) -> Option<crate::CloseWaits> {
        self.inner.project.inner().close_waits()
    }

    fn close_or_wait(&self, on_refused: OnRefused) -> Result<crate::ProjectClosed, StoreError> {
        // before anything stops: a store whose close waits is open
        self.inner.project.inner().write_all_windows(on_refused)?;
        self.stop_watcher();
        self.inner.opens.stop();
        self.inner.late_fills.stop();
        let unsaved = self.inner.close_unsaved();
        let closed = self.inner.project.inner().close_told(on_refused)?;
        unsaved.map(|()| closed)
    }

    /// Stop the follower's thread and wait for it: at most its poll interval.
    fn stop_watcher(&self) {
        self.inner.stop.store(true, std::sync::atomic::Ordering::Release);
        let watcher = self.watcher.held("no panic holds the follower's thread").take();
        if let Some(t) = watcher {
            // a thread that panicked has nothing left to stop
            _ = t.join();
        }
    }
}

impl Drop for Store {
    /// Stops the follower's thread and those that open runs.
    fn drop(&mut self) {
        self.stop_watcher();
        self.inner.opens.stop();
        self.inner.late_fills.stop();
    }
}

/// The follower's thread of a store open to read: waits on `wake` for the file to change, at most `poll`, then reads
/// on and takes what it found, until the store stops it or is gone. It waits without the follower's lock, so a
/// [Store::refresh] waits only for a read in progress; a change after `wake` was made ends a wait, so none written
/// after a read that found nothing is missed. Bytes of another PC it does not wait for, but for a run that is reopened:
/// it reads on at the wake they bring.
fn watch_loop(inner: &Weak<Inner>, wake: &dyn ChainWake, poll: Duration) {
    let view = ReadView::new();
    loop {
        #[cfg(test)]
        if let Some(inner) = inner.upgrade() {
            inner.pause_before_wait();
        }
        wake.wait(poll);
        let Some(inner) = inner.upgrade() else { return };
        if inner.stop.load(std::sync::atomic::Ordering::Acquire) {
            return;
        }
        let Some(follower) = &inner.follower else { return };
        let failed = view.read(|| {
            let mut follower = follower.held("a follower that panicked leaves its runs in no state to trust");
            let found = follower.refresh();
            let behind = follower.take_behind();
            drop(follower);
            match found {
                Ok(found) => {
                    inner.take_followed(found);
                    behind
                }
                Err(e) => Some(e),
            }
        });
        // a read that failed is tried again at the next wake; bytes on their way are no failure
        if let Some(e) = failed.filter(|e| !matches!(e, StoreError::NotHere(_))) {
            *inner.follow_failed.held("no panic holds the follower's failure") = Some(e);
        }
    }
}

impl Drop for Inner {
    fn drop(&mut self) {
        self.hub.raise();
        // a store dropped unclosed lets go of the file it spilled to as one closed does; a failed sync has no caller
        // to go to here, [Store::close] reports it
        _ = self.project.inner().release_spill();
        if self.owns_references.load(std::sync::atomic::Ordering::Acquire) {
            self.references.clear();
        }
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
    pub(crate) fn lock_runs(&self) -> MutexGuard<'_, BTreeMap<RunId, Entry>> {
        self.runs.held("no panic holds the run map")
    }

    /// Take run `id`, closed, from every other writer for the file work of a reopen or a prune: it stays shown as
    /// closed. Refused while a writer or another taker holds it.
    fn take_closed(&self, id: RunId) -> Result<(), StoreError> {
        let mut runs = self.lock_runs();
        match runs.get(&id) {
            Some(Entry::Claimed | Entry::Taken | Entry::Live(_) | Entry::Followed(..)) => {
                Err(StoreError::Runs(crate::RunRefused::Writing { run: id }))
            }
            Some(Entry::Closed) => {
                runs.insert(id, Entry::Taken);
                Ok(())
            }
            None => Err(StoreError::Runs(crate::RunRefused::NotFound { run: id })),
        }
    }

    /// Refuse a delete of a run taken for file work. Asked with the project's writer held, as a compact asks
    /// [Self::writing]: the file work is then wholly before the delete or after it.
    fn refuse_delete_of_taken(&self, call: &CallOwned) -> Result<(), StoreError> {
        match call {
            CallOwned::DeleteRun(RunOnly { run }) if matches!(self.lock_runs().get(run), Some(Entry::Taken)) => {
                Err(StoreError::Runs(crate::RunRefused::Writing { run: *run }))
            }
            _ => Ok(()),
        }
    }

    /// Whether this process writes run `id` or registered it to.
    pub(crate) fn writes(&self, id: RunId) -> bool {
        matches!(self.lock_runs().get(&id), Some(Entry::Claimed | Entry::Taken | Entry::Live(_)))
    }

    /// Whether run `run`, which read all of run `input` without a range named, holds what `input` holds now. A run
    /// still written reads on, and one that ended after its input read it to its end; an aborted one may not have, so
    /// its input is to have ended before it began.
    ///
    /// Runs of one project are ordered by their places among its entries. An unsaved run has a project of its own:
    /// those are ordered as this process began and ended them ([Session]).
    ///
    /// `grew` says whether the input holds more than run `run` noted at its close ([StoreNote::ReadUpTo]): that
    /// decides alone, but for a run that was aborted, which may have read less than there was. None without a note:
    /// then the order says it.
    pub(crate) fn read_whole(&self, input: RunId, run: RunId, grew: Option<bool>) -> ReadWhole {
        let (Some(i), Some(r)) = (self.run_state(input), self.run_state(run)) else {
            return ReadWhole::Unknown;
        };
        if self.writes(run) || !r.is_closed() {
            return ReadWhole::All;
        }
        match grew {
            Some(true) => return ReadWhole::Grew,
            Some(false) if !r.ended_aborted() => return ReadWhole::All,
            _ => {}
        }
        // an input that holds no more: whether all of it was read is open
        let went_on = if grew.is_some() { ReadWhole::Unknown } else { ReadWhole::Grew };
        if self.writes(input) || !i.is_closed() {
            return went_on;
        }
        let home = |id| {
            if self.unsaved_store(id).is_some() {
                None
            } else {
                self.project.data_in(id)
            }
        };
        let (began, ended, input_ended) = if home(input).is_some() && home(input) == home(run) {
            (Some(r.began), r.last_closed, i.last_closed)
        } else {
            let sessions = self.lock_sessions();
            let of = |id| sessions.get(&id).copied();
            match (of(input).and_then(|s| s.ended), of(run)) {
                // the input ended before this process wrote either
                (None, Some(_)) => return ReadWhole::All,
                // both ended in an earlier open: an input written in one session only ended before its reader did
                (None, None) if i.opened == i.began => return ReadWhole::All,
                (None, None) => return ReadWhole::Unknown,
                (Some(_), None) => return went_on,
                (input_ended, Some(s)) => (Some(s.began), s.ended, input_ended),
            }
        };
        if input_ended < began {
            ReadWhole::All
        } else if input_ended >= ended {
            went_on
        } else if r.ended_aborted() {
            ReadWhole::Unknown
        } else {
            ReadWhole::All
        }
    }

    /// Run `id` as the project's entries say: closed, aborted, hidden. None for a run the project doesn't hold.
    pub(crate) fn run_state(&self, id: RunId) -> Option<eventfull_core::RunState> {
        if let Some(store) = self.unsaved_store(id) {
            return store.inner.run_state(id);
        }
        self.project.inner().run(id)
    }

    /// What `f` makes of run `id`'s state ([Self::run_state]), without a copy of it.
    pub(crate) fn with_run_state<R>(&self, id: RunId, f: impl FnOnce(&eventfull_core::RunState) -> R) -> Option<R> {
        if let Some(store) = self.unsaved_store(id) {
            return store.inner.with_run_state(id, f);
        }
        self.project.inner().with_run(id, f)
    }

    /// What a memory bound dropped of track `track` of run `run`: its entries' stretches, else its memory-only chain's.
    pub(crate) fn evicted(&self, run: RunId, track: TrackId) -> Vec<eventfull_core::Eviction> {
        if let Some(store) = self.unsaved_store(run) {
            return store.inner.evicted(run, track);
        }
        match self.run_state(run).and_then(|mut r| r.evicted.remove(&track)) {
            Some(e) => e,
            None => self.project.inner().memory_tracks().evicted((run, track)).to_vec(),
        }
    }

    /// The run that run `of`, or the run whose backfill run `of` is, was straightened into, of those the project
    /// shows: the run whose describe notes [StoreNote::Straightened] of it. None when no straighten of it completed.
    pub(crate) fn straightened_into(&self, of: RunId) -> Option<RunId> {
        let mut of = of;
        for _ in 0..crate::timeline::NESTED_BACKFILL_DEPTH_MAX {
            match self.run_index_for(of, Need::Said).ok().and_then(|i| backfill_of(&i.reader)) {
                Some(parent) => of = parent,
                None => break,
            }
        }
        let note = StoreNote::Straightened { of };
        let state = self.project.state();
        state
            .runs
            .iter()
            .filter(|(id, r)| r.closes > 0 && !r.hidden && !r.removed && **id != of)
            .find_map(|(id, _)| self.run_index_for(*id, Need::Said).ok()?.described().ok()?.notes.contains(&note).then_some(*id))
    }

    /// The backfill run of run `id`, None when it has none: the one this process wrote or read before, else found by the
    /// id its run record gives and the store's note in it, as after a reopen. A run being written has none until its
    /// first late item.
    fn backfill_run_of(&self, id: RunId) -> Result<Option<RunId>, StoreError> {
        let known = self.lock_backfills().iter().find(|(_, of)| **of == id).map(|(b, _)| *b);
        if known.is_some() {
            return Ok(known);
        }
        let Some(record) = self.record_of(id) else { return Ok(None) };
        let Some(backfill) = crate::write::run_id(&crate::write::backfill_run(&record, id), id.nonce) else {
            return Ok(None);
        };
        if matches!(self.lock_runs().get(&backfill), None | Some(Entry::Claimed)) {
            return Ok(None);
        }
        let index = self.run_index(backfill)?;
        match backfill_of(&index.reader) {
            Some(of) if of == id => {
                self.lock_backfills().insert(backfill, id);
                Ok(Some(backfill))
            }
            // the note went with the run's definitions: whose run it is, is not known
            None if run_of(&index.reader).is_none() => Err(StoreError::Runs(crate::RunRefused::Unreadable { run: backfill })),
            // a producer's run under the same id
            _ => Ok(None),
        }
    }

    /// Run `id`'s share of the readers' count, for a reader of it to hold.
    pub(crate) fn hold(&self, id: RunId) -> Arc<crate::parts::RunHold> {
        self.holds.held("no panic holds the readers' count").hold(id)
    }

    /// Whether a reader holds run `id` now: one of the kept set only, or one the kept set lets go of meanwhile, is
    /// let go first.
    pub(crate) fn held_out(&self, id: RunId) -> bool {
        self.lock_readers().remove(id);
        self.holds.held("no panic holds the readers' count").held(id)
    }

    /// A run written now, in this process or followed from another, or claimed to be: None when every run is closed.
    pub(crate) fn writing(&self) -> Option<RunId> {
        self.lock_runs().iter().find(|(_, e)| !matches!(e, Entry::Closed)).map(|(id, _)| *id)
    }

    /// Whether the project holds run `id`, written or not.
    pub(crate) fn holds(&self, id: RunId) -> bool {
        let runs = self.lock_runs();
        match runs.get(&id) {
            Some(Entry::Live(_) | Entry::Closed | Entry::Taken | Entry::Followed(..)) => true,
            Some(Entry::Claimed) => live_backfill(&runs, id).is_some(),
            None => false,
        }
    }

    /// The live run `id` when this process writes it, a backfill run begun inside a live run included.
    pub(crate) fn live_of(&self, id: RunId) -> Option<Arc<LiveRun>> {
        let runs = self.lock_runs();
        match runs.get(&id) {
            Some(Entry::Live(l)) => Some(Arc::clone(l)),
            Some(Entry::Claimed | Entry::Taken) => live_backfill(&runs, id),
            _ => None,
        }
    }

    /// The definitions of run `id` ([Store::described]).
    pub(crate) fn described(&self, id: RunId) -> Result<Arc<Described>, StoreError> {
        if let Some(d) = self.described_held(id) {
            return d;
        }
        let stamp = self.run_stamp(id);
        if let Some(d) = Some(stamp)
            .filter(|s| !s.is_changing())
            .and_then(|stamp| self.lock_readers().definitions(id, stamp))
        {
            return Ok(d);
        }
        let index = self.run_index_for(id, Need::Said)?;
        let d = index.described()?;
        // read of files that did not change meanwhile
        if !stamp.is_changing() && index.was_at(stamp) {
            self.lock_readers().define(id, (&d, index.described_bytes()), stamp);
        }
        Ok(d)
    }

    /// Whether run `id` is being written, here or by the process this one follows, and shows itself: its writer does not
    /// keep it back.
    pub(crate) fn shows_as_written(&self, id: RunId) -> bool {
        match self.lock_runs().get(&id) {
            Some(Entry::Live(run)) => !run.is_kept_back(),
            Some(Entry::Followed(..)) => true,
            _ => false,
        }
    }

    /// The runs this process writes or follows.
    pub(crate) fn held_runs(&self) -> Vec<RunId> {
        let runs = self.lock_runs();
        runs.iter()
            .filter(|(_, e)| matches!(e, Entry::Live(_) | Entry::Followed(..)))
            .map(|(id, _)| *id)
            .collect()
    }

    /// The runs that are not closed for good: written, followed, or taken by this process.
    pub(crate) fn unclosed_runs(&self) -> Vec<RunId> {
        let runs = self.lock_runs();
        runs.iter().filter(|(_, e)| !matches!(e, Entry::Closed)).map(|(id, _)| *id).collect()
    }

    /// The definitions of run `id` while this process writes it, or as last read while it is followed.
    pub(crate) fn described_held(&self, id: RunId) -> Option<Result<Arc<Described>, StoreError>> {
        if let Some(Entry::Followed(_, d)) = self.lock_runs().get(&id) {
            return Some(Ok(Arc::clone(d)));
        }
        self.live_of(id).map(|l| l.described())
    }

    /// The follower's damage and the entries it passed over, as of its last refresh.
    fn followed_status(&self) -> (Vec<crate::read::Damage>, u64) {
        self.follow_status.held("no panic holds the follower's status").clone()
    }

    /// Run `id` as last read while another process writes it, in a store open to read.
    pub(crate) fn followed_of(&self, id: RunId) -> Option<Arc<RunSnapshot>> {
        match self.lock_runs().get(&id) {
            Some(Entry::Followed(s, _)) => Some(Arc::clone(s)),
            _ => None,
        }
    }

    /// The snapshot of run `id` while this process writes it.
    pub(crate) fn live_snapshot(&self, id: RunId) -> Option<RunSnapshot> {
        self.live_of(id).map(|l| l.snapshot())
    }

    /// The tracks of run `id`'s writer while this process writes it.
    pub(crate) fn live_tracks(&self, id: RunId) -> Option<BTreeSet<TrackId>> {
        self.live_of(id).map(|l| l.snapshot().tracks.keys().copied().collect())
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

    pub(crate) fn lock_idle_clocks(&self) -> MutexGuard<'_, Arc<crate::clock_names::IdleClocks>> {
        self.idle_clocks.held("no panic holds the clocks without a track")
    }

    pub(crate) fn lock_run_clocks(&self) -> MutexGuard<'_, crate::clock_graph::RunClocksRead> {
        self.run_clocks.held("no panic holds the runs' clocks")
    }

    pub(crate) fn lock_clock_names(&self) -> MutexGuard<'_, Option<crate::clock_names::NamesMade>> {
        self.clock_names.held("no panic holds the clocks' names")
    }

    pub(crate) fn lock_records(&self) -> MutexGuard<'_, BTreeMap<RunId, Arc<RunRecordOwned>>> {
        self.records.held("no panic holds the run records")
    }

    pub(crate) fn lock_index(&self) -> MutexGuard<'_, crate::claims::RecordIndex> {
        self.index.held("no panic holds the record index")
    }

    /// Why run `id` is not here to read: a run the project holds is gone from it (hidden or its bytes removed), any
    /// other is unresolved.
    pub(crate) fn not_here(&self, id: RunId) -> Absent {
        match self.project.state().runs.get(&id) {
            Some(r) if r.hidden || r.removed => Absent::Gone(Gone::Run { removed: r.removed }),
            Some(_) => Absent::Gone(Gone::Run { removed: false }),
            None => Absent::Unresolved,
        }
    }

    /// Learn the run records of the project's runs not learned yet, and of run `named`: what each reads, from its
    /// lineage track.
    pub(crate) fn learn_known(&self, named: Option<RunId>) {
        let mut ids: Vec<RunId> = self.lock_runs().keys().copied().collect();
        // runs learned by their records elsewhere (a timeline) since
        ids.extend(self.lock_index().unlearned());
        // an id named that no run of the project has stays unclaimed
        ids.extend(named.filter(|id| self.project.state().runs.contains_key(id)));
        let unknown: Vec<RunId> = {
            let index = self.lock_index();
            ids.into_iter().filter(|id| index.needs(*id)).collect()
        };
        for id in unknown {
            match whole(|| Ok(self.record_of(id))) {
                Ok(Some(r)) => _ = self.learn_record(id, &r),
                Ok(None) => {
                    self.lock_index().learn_id(id);
                    continue;
                }
                // its record is away: learned once it came
                Err(_) => continue,
            }
            // what it read, from its lineage track; a run that doesn't read now is learned again later
            let Ok(index) = self.run_index_for(id, Need::Said) else { continue };
            let events = &index.reader.events;
            let reads = if events.end() == ChainEnd::Unclosed || self.writes(id) {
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
    }

    /// Keep run `id`'s record `record` and learn what it says of the run.
    /// Keep `record`, run `id`'s, unless one is known: the one kept where both say the same.
    pub(crate) fn learn_record(&self, id: RunId, record: &RunRecordOwned) -> Arc<RunRecordOwned> {
        let known = Arc::clone(self.lock_records().entry(id).or_insert_with(|| Arc::new(record.clone())));
        self.lock_index().learn(id, record);
        if *known == *record { known } else { Arc::new(record.clone()) }
    }

    pub(crate) fn lock_pending(&self) -> MutexGuard<'_, BTreeMap<RunId, Vec<RunId>>> {
        self.pending.held("no panic holds the pending inputs")
    }

    pub(crate) fn lock_inputs(&self) -> MutexGuard<'_, BTreeMap<RunId, Vec<RunId>>> {
        self.inputs.held("no panic holds the input index")
    }

    pub(crate) fn raise(&self) {
        self.hub.raise();
    }

    /// Write a put of `run` over `tracks` and `range`, over their tops now, without checks.
    pub(crate) fn put_unchecked(
        &self,
        run: RunId,
        tracks: Vec<TrackId>,
        range: Option<ClockSpan>,
        from: Option<ProjectId>,
    ) -> Result<FactRef, StoreError> {
        let range = range.map(|r| self.clock_names().save_span(run, r)).transpose()?;
        if let Some(store) = self.unsaved_store(run).filter(|_| from.is_none()) {
            // an unsaved run is put in its own memory project, until a save puts it here
            let project = store.project().inner();
            let before = project.version();
            let at = store.inner.put_unchecked(run, tracks, range, None)?;
            self.unsaved.moved(project.touched_since(before, project.version()));
            self.raise();
            return Ok(at);
        }
        let over = self.project.inner().tops(&tracks);
        let at = self.project.call(CallOwned::Put(PutOwned { run, tracks, range, over, from, withheld: false }))?;
        self.raise();
        match at {
            eventfull_core::EntryRef::Fact(f) => Ok(f),
            eventfull_core::EntryRef::Project(_) => unreachable!("a put is a call about its run, on its facts track"),
        }
    }

    /// Where a track of a run shown closed is counted: by its counts at the close, when this process closed it.
    fn locate_closed(&self, run: RunId, track: TrackId) -> Located {
        let closed = self.lock_closed();
        let Some(tracks) = closed.get(&run) else {
            return Located::ReadFiles;
        };
        tracks.get(&track).map_or(Located::NoSuchTrack, |c| Located::Closed(*c))
    }

    fn locate(&self, run: RunId, track: TrackId) -> Located {
        let live = {
            let runs = self.lock_runs();
            match runs.get(&run) {
                Some(Entry::Live(l)) => Arc::clone(l),
                Some(Entry::Closed) => return self.locate_closed(run, track),
                Some(Entry::Taken) => match live_backfill(&runs, run) {
                    Some(b) => b,
                    None => return self.locate_closed(run, track),
                },
                Some(Entry::Followed(s, _)) => {
                    return s.tracks.get(&track).map_or(Located::NoSuchTrack, |t| {
                        Located::Followed(ItemCounts {
                            sealed: t.sealed_items(),
                            stable: t.stable_items(),
                            durable: t.durable_items(),
                        })
                    });
                }
                Some(Entry::Claimed) => match live_backfill(&runs, run) {
                    Some(b) => b,
                    None => return Located::NotYet,
                },
                // in a store open to read, a run not read yet may come
                None if self.follower.is_some() => return Located::NotYet,
                None => return Located::ReadFiles,
            }
        };
        live.track(track).map_or(Located::NoSuchTrack, Located::Live)
    }

    /// Let go of the files kept open whose place another file took, with the chunks read of a stream file: the places
    /// that the refresh `found` are in the new ones.
    fn let_replaced_go(&self, found: &Refreshed) {
        let Some(path) = self.project.path() else { return };
        if found.replaced {
            self.files.forget(path);
        }
        for (run, track) in &found.streams_replaced {
            let places = crate::stream_place::both(&crate::layout::files_dir(path), *run, *track);
            for place in places {
                place.forget(&self.files);
            }
            self.cache.forget_run(*run);
        }
    }

    /// Take what a refresh of the follower found: a run being written shows as last read, one closed is read from
    /// the file; subscriptions are raised and waits on followed runs looked at again. Whether anything changed.
    fn take_followed(&self, mut found: Refreshed) -> bool {
        let Some(follower) = &self.follower else { return false };
        let mut follower = follower.held("a follower that panicked leaves its runs in no state to trust");
        *self.follow_status.held("no panic holds the follower's status") = (follower.damage().to_vec(), follower.passed());
        if found.is_empty() && !self.project.inner().followed_unshown() {
            return false;
        }
        // the model as of this refresh: shown once the runs are in step with it, so that a run the state names
        // is one the store holds
        let (state, version) = self.project.inner().followed_state();
        let mut seen = Vec::new();
        {
            let runs = self.lock_runs();
            // a new file after a compact: every run is read from it, its blocks lie at other places
            let none = BTreeMap::new();
            let before = if found.replaced { &none } else { &*runs };
            for (id, r) in &state.runs {
                let was = before.get(id);
                if r.is_closed() {
                    if !matches!(was, Some(Entry::Closed)) {
                        seen.push((*id, Entry::Closed));
                    }
                } else if (found.runs.contains(id) || !matches!(was, Some(Entry::Followed(..))))
                    && let Some((snap, described)) = follower.snapshot(*id)
                {
                    seen.push((*id, Entry::Followed(snap, described)));
                }
            }
        }
        drop(follower);
        let compacts = self.project.inner().compacts();
        let closed = seen.iter().filter(|(_, e)| matches!(e, Entry::Closed)).filter_map(|(run, _)| {
            let of = state.runs.get(run).filter(|r| crate::clock_graph::can_tell_clocks(r))?;
            // one of another project is read there
            self.project.data_in(*run).filter(|p| *p == self.project.id())?;
            Some((*run, crate::clock_graph::Session::of(compacts, of)))
        });
        let closed: Vec<_> = closed.collect();
        self.let_replaced_go(&found);
        if found.replaced {
            let old = std::mem::replace(&mut *self.lock_runs(), seen.into_iter().collect());
            self.lock_readers().clear();
            for run in old.keys() {
                self.cache.forget_run(*run);
            }
        } else {
            {
                let mut readers = self.lock_readers();
                for (id, _) in &seen {
                    // a run read from the file before is read again: it was written on since
                    readers.remove(*id);
                }
            }
            let mut runs = self.lock_runs();
            runs.extend(seen);
            // a run a trim took out of the project (CORE-164)
            runs.retain(|id, e| !matches!(e, Entry::Closed) || state.runs.contains_key(id));
        }
        // a view asks for the names of the clocks as it is drawn: what they need of the file is read here, before the
        // state that names the runs shows
        {
            let mut kept = self.lock_run_clocks();
            for (run, session) in &closed {
                if let Some(of) = found.closed.remove(run) {
                    kept.insert(*run, (*session, Arc::new(of)));
                }
            }
        }
        self.read_run_clocks(&closed);
        self.project.inner().show_followed((state, version));
        // a store that nobody asked yet may be one that a project opens beneath it, holding locks that the names need
        if self.lock_clock_names().is_some() {
            self.make_clock_names();
        }
        self.hub.raise();
        self.others.wake_if(
            |w| found.runs.contains(&w.run) || !matches!(self.locate(w.run, w.track), Located::Followed(_) | Located::NotYet),
            |_| None,
        );
        true
    }

    /// Run the tests' pause point before a wait of the follower's thread, when one is set.
    #[cfg(test)]
    fn pause_before_wait(&self) {
        let pause = self.before_wait.held("no panic holds the pause point").clone();
        if let Some(pause) = pause {
            pause();
        }
    }

    /// Run the tests' pause point before the file work of a reopen or a prune, when one is set.
    #[cfg(test)]
    fn pause_run_taken(&self) {
        let pause = self.run_taken.held("no panic holds the pause point").clone();
        if let Some(pause) = pause {
            pause();
        }
    }

    pub(crate) fn lock_sessions(&self) -> MutexGuard<'_, BTreeMap<RunId, Session>> {
        self.sessions.held("no panic holds the runs' sessions")
    }

    pub(crate) fn lock_closed(&self) -> MutexGuard<'_, BTreeMap<RunId, BTreeMap<TrackId, ItemCounts>>> {
        self.closed.held("no panic holds the closed runs' counts")
    }

    /// The runs as a reader sees them, each once: a run taken for file work is closed, and one shown inside the run it
    /// is the backfill run of, or still to come, is left out.
    fn shown(&self) -> Vec<(RunId, Entry)> {
        let runs = self.lock_runs();
        let each = runs.iter().filter_map(|(id, e)| match e {
            Entry::Claimed => None,
            Entry::Taken => live_backfill(&runs, *id).is_none().then_some((*id, Entry::Closed)),
            Entry::Live(_) | Entry::Closed | Entry::Followed(..) => Some((*id, e.clone())),
        });
        each.collect()
    }
}

/// End the claim of run `id` in `runs` with no writer made: a run the store held is closed as before, one that never
/// came is gone.
fn give_back(runs: &mut BTreeMap<RunId, Entry>, id: RunId) {
    match runs.get(&id) {
        Some(Entry::Taken) => {
            runs.insert(id, Entry::Closed);
        }
        Some(Entry::Claimed) => {
            runs.remove(&id);
        }
        _ => {}
    }
}

/// The backfill run `id` begun inside a run this process writes: shown inside the run it is the backfill of.
fn live_backfill(runs: &BTreeMap<RunId, Entry>, id: RunId) -> Option<Arc<LiveRun>> {
    runs.values().find_map(|e| match e {
        Entry::Live(l) => l.backfill().filter(|b| b.run == id),
        _ => None,
    })
}

struct StoreRegistry(Weak<Inner>);

impl Registry for StoreRegistry {
    fn backfill_started(&self, id: RunId, of: RunId) -> Result<(), StoreError> {
        if let Some(inner) = self.0.upgrade() {
            // the lock order is pending, then inputs and backfills: pending is let go first here
            let read = inner.lock_pending().remove(&id);
            if let Some(read) = read {
                inner.lock_inputs().insert(id, read);
                inner.lock_backfills().insert(id, of);
                inner.lock_index().learn_id(id);
            }
        }
        Ok(())
    }

    fn run_ready(&self, id: RunId) {
        if let Some(inner) = self.0.upgrade() {
            inner.others.wake_if(|w| w.run == id, |_| None);
        }
    }
}

/// The writer of a run of the store, see [Store::begin_run]: a [RunWriter] (through `Deref`) the store follows.
pub struct StoreWriter {
    pub(crate) writer: RunWriter,
    pub(crate) inner: Hidden<Arc<Inner>>,
    /// The run's id and its backfill runs' that may come
    claims: Vec<RunId>,
    /// Closed, as asked or aborted: a drop before ends the item waits on the run
    closed: bool,
}

impl Drop for StoreWriter {
    /// A writer dropped without a close, by a panic too, ends its run for the cursors ([crate::RunCursor]) and the item
    /// waits of this process: no item comes any more, and what a track's handle still out pushes after it is refused
    /// ([Refused::Closed]). The files say nothing of it: the next open of the project recovers the run.
    fn drop(&mut self) {
        if !self.closed {
            let live = self.writer.live();
            live.leave();
            self.inner.project.inner().was_left(self.writer.id());
            live.end_waits(WaitsEnded::WriterGone);
        }
    }
}

/// What [Store::refresh_held] found.
#[derive(Debug, Default)]
pub struct HeldRefresh {
    /// The first failure of a chain to read on, or of the open frames to take: the reader is in no state to read on. After
    /// one for bytes that are away ([StoreError::is_away]) it is as it was, and the next refresh reads on.
    pub failed: Option<StoreError>,
    /// The shared chain was read again whole or got new definitions: what was laid out from it is laid out again.
    pub shared_stale: bool,
    /// Tracks of chains of their own read again whole, with new definitions, or that failed.
    pub stale: Vec<TrackId>,
}

/// A [RunReader] (through `Deref`) of a run of the store.
pub struct HeldRun {
    reader: RunReader,
    run: RunId,
    /// The store's count of readers of the run, held while this reader is
    _hold: Arc<crate::parts::RunHold>,
}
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

impl HeldRun {
    /// The run it reads.
    pub fn run_id(&self) -> RunId {
        self.run
    }
}

impl core::fmt::Debug for HeldRun {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("HeldRun").field("run", &self.run).finish_non_exhaustive()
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
    /// Open `source`'s events track `track` as an input of this run, see [RunWriter::open_input]; the store learns
    /// that this run reads it.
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

    /// Close the run as `how` says, see [RunWriter::close]: the store reads it from the project file from then on.
    pub fn close(&mut self, how: CloseAs<'_>) -> Result<RunClosed, StoreError> {
        self.end_as(how.into(), OnRefused::Wait)
    }

    /// Close the run, losing what the disk refuses, see [RunWriter::close_losing_unwritten].
    pub fn close_losing_unwritten(&mut self, how: CloseAs<'_>) -> Result<RunClosed, StoreError> {
        self.end_as(how.into(), OnRefused::Lose)
    }

    /// Notes first how much each track the run read whole holds now ([StoreNote::ReadUpTo]).
    pub(crate) fn end_as(&mut self, how: crate::write::Ending<'_>, on_refused: OnRefused) -> Result<RunClosed, StoreError> {
        let read = Timeline::new(Arc::clone(&self.inner), Arc::default()).reads_now(self.writer.id());
        self.end_noting((how, on_refused), &read)
    }

    /// [Self::end_as] with `notes` on what the run read: a copy of a run read what that one did.
    pub(crate) fn end_noting(
        &mut self,
        (how, on_refused): (crate::write::Ending<'_>, OnRefused),
        notes: &[StoreNote],
    ) -> Result<RunClosed, StoreError> {
        // a close that waited noted them
        if !self.writer.is_waiting() {
            self.writer.store_notes(notes)?;
        }
        let (done, failed) = self.writer.end_whole(how, on_refused)?;
        // closed, also where a track failed to seal
        self.closed = true;
        self.inner.closed(&self.claims, &done);
        self.inner.saved_closed(done.id)?;
        failed.map_or(Ok(done), Err)
    }
}

impl Inner {
    /// The runs of `claims` closed as `done` says: read from the project file from now on, their counts at the close
    /// kept for waits.
    fn closed(&self, claims: &[RunId], done: &RunClosed) {
        let mut backfill = done.backfill.as_deref();
        let mut ids = vec![done.id];
        let mut streams = vec![&done.streams];
        while let Some(b) = backfill {
            ids.push(b.id);
            streams.push(&b.streams);
            backfill = b.backfill.as_deref();
        }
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
        for (l, streams) in lives.iter().zip(streams) {
            self.keep_run_clocks(l, streams);
        }
        {
            let mut closed = self.lock_closed();
            for l in &lives {
                self.lock_sessions().entry(l.run).or_insert_with(Session::begin).end();
                self.cursors.ended(l);
                closed.insert(l.run, l.tracks().iter().map(|t| (t.id, t.counts())).collect());
            }
        }
        {
            let mut readers = self.lock_readers();
            let mut runs = self.lock_runs();
            for id in claims {
                readers.remove(*id);
                if ids.contains(id) {
                    runs.insert(*id, Entry::Closed);
                } else {
                    give_back(&mut runs, *id);
                }
            }
        }
        let mut pending = self.lock_pending();
        for id in claims {
            pending.remove(id);
        }
        drop(pending);
        self.make_clock_names();
        self.hub.raise();
        for l in &lives {
            l.end_waits(WaitsEnded::Closed);
        }
        self.others.wake_if(|w| claims.contains(&w.run), |_| None);
    }
}

/// The run record of a run as its describe items hold it.
pub(crate) fn run_of(r: &RunReader) -> Option<&RunRecordOwned> {
    std::iter::once(&r.events).chain(r.streams.values()).find_map(|c| c.described().run.as_ref())
}

/// The run a run is a backfill run of, as the store noted it ([StoreNote::Backfill]); never inferred from the run
/// record, whose shape a producer controls.
pub(crate) fn backfill_of(r: &RunReader) -> Option<RunId> {
    std::iter::once(&r.events).chain(r.streams.values()).find_map(|c| {
        c.described().notes.iter().find_map(|n| match n {
            StoreNote::Backfill { of } => Some(*of),
            StoreNote::FloatSeries { .. }
            | StoreNote::Straightened { .. }
            | StoreNote::OriginMap { .. }
            | StoreNote::OriginBySource { .. }
            | StoreNote::ReadUpTo { .. }
            | StoreNote::FeedNumbers { .. }
            | StoreNote::ByModule
            | StoreNote::Unknown(_) => None,
        })
    })
}

/// The clock each track of a closed run counts, by track, and the session of the run they were read after.
type LayerClocks = BTreeMap<RunId, (crate::clock_graph::Session, Box<[(TrackId, ClockKey)]>)>;

/// What a run's definitions say for a put: the tracks that take one, each track's clock, the origin tracks, the
/// tracks it defines (a track without data has no definition).
struct Readable {
    tracks: BTreeSet<TrackId>,
    clocks: BTreeMap<TrackId, ClockKey>,
    origins: BTreeSet<TrackId>,
    defined: BTreeSet<TrackId>,
}

impl Inner {
    /// The tracks of run `id`: of the project file, and of its writer when this process writes it.
    pub(crate) fn tracks_of(&self, id: RunId) -> Result<BTreeSet<TrackId>, StoreError> {
        let mut tracks = self.read_checked(id, Aborted::Allow)?.tracks;
        if let Some(live) = self.live_tracks(id) {
            tracks.extend(live);
            for own in self.described(id)?.own_tracks() {
                tracks.remove(&own);
            }
        }
        Ok(tracks)
    }

    /// Refused unless run `run` may be shown over `tracks` and `range`: the project holds it, not hidden, it holds
    /// every track and none is an origin track, it is not aborted unless `aborted` allows it, and each track counts
    /// one clock in it, in `range` (or what it covers) and in the layers below from the same project
    /// ([Layer::origin](eventfull_core::Layer::origin)): another project's layers may count another clock, a part of
    /// their own where a view keeps them apart ([LaneTrack](crate::LaneTrack)).
    pub(crate) fn check_put(
        self: &Arc<Self>,
        run: RunId,
        tracks: &[TrackId],
        range: Option<ClockSpan>,
        aborted: Aborted,
        from: Option<ProjectId>,
    ) -> Result<(), StoreError> {
        if tracks.len() > crate::PUT_TRACKS_MAX {
            return Err(StoreError::Runs(crate::RunRefused::TooMany));
        }
        // a run the view doesn't hold yet is checked as the project it is put from holds it
        let elsewhere = match from {
            Some(p) if self.run_state(run).is_none() => {
                if !self.project.inner().with_model(|m| m.needs(p)) {
                    return Err(StoreError::Project(eventfull_core::Refusal::Missing(eventfull_core::Missing::Reference(p))));
                }
                Some(self.referenced_store(p)?)
            }
            _ => None,
        };
        let source: &Self = elsewhere.as_ref().map_or(self, |s| &s.inner);
        let mut r = source.read_checked(run, aborted)?;
        if let Some(live) = source.live_of(run) {
            r.origins.extend(live.described()?.own_tracks());
        }
        if let Some(track) = tracks.iter().find(|t| r.origins.contains(t)) {
            return Err(StoreError::Runs(crate::RunRefused::OriginTrack { run, track: *track }));
        }
        if let Some(live) = source.live_snapshot(run) {
            for t in live.tracks.values() {
                r.tracks.insert(t.id);
                r.defined.insert(t.id);
                if let Some(c) = t.clock {
                    r.clocks.insert(t.id, c);
                }
            }
        }
        if let Some(track) = tracks.iter().find(|t| !r.tracks.contains(t)) {
            return Err(StoreError::Runs(crate::RunRefused::NoTrack { run, track: *track }));
        }
        let layers = self.layers_apart(&crate::Apart::new());
        let origin = from.or_else(|| self.project.data_in(run)).unwrap_or_else(|| self.project.id());
        let mut graph: Option<crate::ClockGraph> = None;
        // this project may not know the clocks of a run of another project yet
        let known = self.clock_names();
        let new = elsewhere.as_ref().and_then(|s| s.inner.run_clocks(run).ok().flatten());
        let names = new.map_or_else(|| Arc::clone(&known), |of| Arc::new(self.clock_names_with(run, &of)));
        let named = |key: ClockKey| names.name(run, key);
        let range = range.map(|r| match known.saved(r.clock) {
            // a key is the run's own clock of it, a name the clock of that name
            saved if saved.key == r.clock => named(r.clock),
            saved => names.resolve(saved).unwrap_or(r.clock),
        });
        for track in tracks {
            let of_run = r.clocks.get(track).copied().map(named);
            // a track the run never defines has no data there: it gives nothing and counts no clock
            if of_run.is_none() && r.defined.contains(track) {
                return Err(StoreError::Runs(crate::RunRefused::UnknownClock { run, track: *track }));
            }
            let covers = range.or_else(|| source.record_of(run).and_then(|r| r.covers).map(|c| named(c.clock)));
            let below = layers
                .get(&crate::LaneTrack::of(*track))
                .into_iter()
                .flat_map(|l| l.iter())
                .filter(|l| l.origin() == origin)
                .filter_map(|l| {
                    let clock = names.name(l.run, self.layer_clock_key(l.run, *track)?);
                    (l.run != run).then(|| (l.run, l.range.map_or(clock, |r| names.span(l.run, r).clock)))
                });
            let mut clock: Option<ClockKey> = None;
            for (of, c) in of_run.into_iter().chain(covers).map(|c| (run, c)).chain(below) {
                match clock {
                    Some(k) if k != c => {
                        // a clock the timeline places on the other through a two-way route (CORE-196)
                        let g = match &mut graph {
                            Some(g) => g,
                            // with the maps of the run itself, which nothing may show yet
                            None => graph.insert(self.clock_graph_with(run, source.described(run)?, &names)?),
                        };
                        if g.route_for(of, c, k).is_ok_and(|r| !r.map.is_one_way()) {
                            continue;
                        }
                        return Err(StoreError::Runs(crate::RunRefused::OtherClock { run, track: *track, clock: c }));
                    }
                    _ => clock = Some(c),
                }
            }
        }
        Ok(())
    }

    /// The clock track `track` of run `run` counts, by its name ([ClockNames](crate::ClockNames)); None when the run
    /// doesn't define it.
    pub(crate) fn track_clock(&self, run: RunId, track: TrackId) -> Option<ClockKey> {
        self.track_clock_key(run, track).map(|key| self.clock_names().name(run, key))
    }

    /// The key of the clock track `track` of run `run` counts.
    fn track_clock_key(&self, run: RunId, track: TrackId) -> Option<ClockKey> {
        if let Some(p) = self.project.data_in(run)
            && p != self.project.id()
        {
            return self.references.store(p)?.inner.track_clock_key(run, track);
        }
        if let Some(live) = self.live_snapshot(run) {
            return live.tracks.get(&track).and_then(|t| t.clock);
        }
        let d = self.run_index_for(run, Need::Said).ok()?.described().ok()?;
        let def = d.track_by_id(track)?;
        d.clocks.get(&def.clock.get()).map(Clock::key)
    }

    /// [Self::track_clock_key] of a run shown below a put, kept for a closed run as long as its session lasts: a put looks at
    /// every layer of its tracks, more runs than are kept open.
    fn layer_clock_key(&self, run: RunId, track: TrackId) -> Option<ClockKey> {
        if let Some(p) = self.project.data_in(run)
            && p != self.project.id()
        {
            return self.references.store(p)?.inner.layer_clock_key(run, track);
        }
        // taken before the run is read: one that changes meanwhile is read again
        let session = self.session_of(run)?;
        let is_closed = self.with_run_state(run, eventfull_core::RunState::is_closed)?;
        if !is_closed || self.live_of(run).is_some() {
            return self.track_clock_key(run, track);
        }
        let of_track = |clocks: &[(TrackId, ClockKey)]| {
            let at = clocks.binary_search_by_key(&track, |(t, _)| *t).ok()?;
            clocks.get(at).map(|(_, clock)| *clock)
        };
        let kept = self.layer_clocks.held("no panic holds the layers' clocks");
        if let Some((of, clocks)) = kept.get(&run)
            && *of == session
            && let Some(clock) = of_track(clocks)
        {
            return Some(clock);
        }
        drop(kept);
        let d = self.run_index_for(run, Need::Said).ok()?.described().ok()?;
        let clock_of = |def: &ww_tape::TrackDefOwned| d.clocks.get(&def.clock.get()).map(Clock::key);
        let clocks: BTreeMap<TrackId, ClockKey> = d
            .tracks
            .values()
            .filter_map(|def| Some((crate::describe::track_def_id(def), clock_of(def)?)))
            .collect();
        // as the definitions say it, where two of them are of one track
        let clock = clock_of(d.track_by_id(track)?)?;
        if clocks.get(&track) == Some(&clock) {
            let mut kept = self.layer_clocks.held("no panic holds the layers' clocks");
            kept.insert(run, (session, clocks.into_iter().collect()));
        }
        Some(clock)
    }

    /// What run `id`'s definitions say for a put ([Readable]); refused for a run the project doesn't hold or hides,
    /// that doesn't read whole, and, unless `aborted` allows it, one whose last close was an abort or a recovery.
    fn read_checked(&self, id: RunId, aborted: Aborted) -> Result<Readable, StoreError> {
        let state = self.run_state(id).ok_or(StoreError::Runs(crate::RunRefused::NotFound { run: id }))?;
        if state.hidden || state.removed {
            return Err(StoreError::Runs(crate::RunRefused::Deleted { run: id }));
        }
        if state.ended_aborted() && aborted == Aborted::Refuse {
            return Err(StoreError::Runs(crate::RunRefused::Aborted { run: id }));
        }
        let index = self.run_index(id)?;
        let r = &index.reader;
        if !r.failed.is_empty() || !r.missing.is_empty() || (run_of(r).is_none() && !self.writes(id)) {
            return Err(StoreError::Runs(crate::RunRefused::Unreadable { run: id }));
        }
        self.lock_inputs()
            .entry(id)
            .or_insert_with(|| run_of(r).map(|run| run.inputs.iter().map(|i| i.run).collect()).unwrap_or_default());
        if let Some(run) = run_of(r) {
            self.learn_record(id, run);
        }
        if let Some(parent) = backfill_of(r) {
            self.lock_backfills().insert(id, parent);
        }
        let mut clocks = BTreeMap::new();
        let mut defined = BTreeSet::new();
        for c in std::iter::once(&r.events).chain(r.streams.values()) {
            for def in c.described().tracks.values() {
                defined.insert(crate::describe::track_def_id(def));
                if let Some(clock) = c.described().clocks.get(&def.clock.get()) {
                    clocks.insert(crate::describe::track_def_id(def), clock.key());
                }
            }
        }
        let origins: BTreeSet<TrackId> = std::iter::once(&r.events)
            .chain(r.streams.values())
            .flat_map(|c| c.described().own_tracks())
            .collect();
        // the tracks the project's entries name for the run, the manifest's in its files
        let tracks = state
            .tracks
            .iter()
            .chain(r.manifest.values().flatten())
            .copied()
            .filter(|t| !origins.contains(t))
            .collect();
        Ok(Readable { tracks, clocks, origins, defined })
    }
}

/// Every run of a store and the layers of every track at one moment ([Store::snapshot]).
#[derive(Debug, Clone, Default)]
pub struct StoreSnapshot {
    /// Runs written in this process, by id.
    pub runs: BTreeMap<RunId, RunSnapshot>,
    /// Runs of the project file with no writer: read them from the file.
    pub closed: BTreeSet<RunId>,
    /// The layers of every track some put shows, oldest first.
    pub layers: BTreeMap<TrackId, Vec<Layer>>,
}

impl StoreSnapshot {
    /// The layers of `track`, oldest first; empty when it has none.
    pub fn layers(&self, track: TrackId) -> &[Layer] {
        self.layers.get(&track).map_or(&[], Vec::as_slice)
    }
}
/// What changed since a [Subscription] last looked.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Change {
    /// A run seen for the first time, or a writer took it or let it go: `writer` says whether one holds it now. Also a
    /// closed run of another PC whose files were listed longer than it was opened from: it is read again.
    Run { run: RunId, writer: bool },
    /// A track was seen for the first time, or got items or chunks; `version` counts its changes. A track first seen
    /// may hold no item yet. A wait for items waits for them, not for the first change.
    Track { run: RunId, track: TrackId, version: u64 },
    /// The writer of a run said that it has written further ([RunWriter::cover_to]), or added a clock, a map or a
    /// bundle.
    Covered { run: RunId },
    /// The project took calls: a put, a withdrawal, a run begun or closed; `version` counts these changes. An
    /// unsaved run put, or discarded and its puts gone, is heard so too, `version` as it was (CORE-188, CORE-203).
    ///
    /// `tracks` are those that any of these calls touched, as [TouchedTracks] says what that means: another track shows what it
    /// showed, and a reader of it has nothing to read again. None where only the version moved. A subscription that did not
    /// look for more than [TOUCHED_ENTRIES_MAX](crate::TOUCHED_ENTRIES_MAX) calls is told all.
    Project { version: u64, tracks: TouchedTracks },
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
    /// Closed in this process: its counts at the close.
    Closed(ItemCounts),
    /// Registered and not made yet: a backfill run that may come; in a store open to read, a run not read yet.
    NotYet,
    /// Written by another process, as last read: wait for the next read.
    Followed(ItemCounts),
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
    inner: Hidden<Weak<Inner>>,
    tracks: BTreeMap<(RunId, TrackId), u64>,
    runs: BTreeMap<RunId, bool>,
    /// How often the writer of each run being written had moved a covered tick or added a definition
    covered: BTreeMap<RunId, u64>,
    /// The project's version and the unsaved runs discarded at the last look
    project: (u64, u64),
    /// How often runs opened short had been found changed at the last look
    renewed: u64,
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
        let project = inner.project.inner();
        let seen = (project.version(), inner.unsaved.moves());
        let last = std::mem::replace(&mut self.project, seen);
        if last != seen {
            let mut tracks = project.touched_since(last.0, seen.0);
            tracks.join(&inner.unsaved.touched_since(last.1, seen.1));
            out.push(Change::Project { version: seen.0, tracks });
        }
        inner.short.look(&*inner.options.files);
        let renewed = inner.short.renewed();
        for run in inner.short.renewed_since(std::mem::replace(&mut self.renewed, renewed)) {
            // told below, as one seen for the first time
            self.runs.remove(&run);
        }
        let mut versions = Vec::new();
        // a backfill run being written is reached through the run it is the backfill of
        let mut entries = inner.shown();
        let mut i = 0;
        while let Some((run, entry)) = entries.get(i).cloned() {
            i += 1;
            let writer = match &entry {
                Entry::Closed => false,
                // dropped without a close: the run is here still, and nobody writes it
                Entry::Live(l) => !l.is_left(),
                _ => true,
            };
            if self.runs.insert(run, writer) != Some(writer) {
                out.push(Change::Run { run, writer });
            }
            versions.clear();
            match &entry {
                Entry::Live(l) => {
                    let moves = l.writer_moves();
                    if self.covered.insert(run, moves).unwrap_or(0) != moves {
                        out.push(Change::Covered { run });
                    }
                    l.versions(&mut versions);
                    if let Some(b) = l.backfill()
                        && !entries.iter().any(|(id, _)| *id == b.run)
                    {
                        entries.push((b.run, Entry::Live(b)));
                    }
                }
                Entry::Followed(s, _) => versions.extend(s.tracks.values().map(|t| (t.id, t.version))),
                // a closed run's tracks in memory chains of their own change as their bound drops their oldest pieces
                Entry::Closed => inner.project.inner().drops_of(run, &mut versions),
                Entry::Claimed | Entry::Taken => {}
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
pub(crate) mod tests {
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

    /// The record of a run of producer `id`.
    fn record(id: &str) -> RunRecordOwned {
        use eventfull_core::ProducerOwned;
        use ww_version::{FullVersionOwned, VersionOwned};
        RunRecordOwned {
            producer: ProducerOwned {
                id: id.into(),
                version: FullVersionOwned::new("eventfull_store".into(), VersionOwned::new(0, 1, 0)),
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

    /// A refresh of a store open to read shows the project's state only once the store's runs are in step with it:
    /// between the follower's read and the store's take of it, the state and its version are those before the
    /// refresh; after the take, every run the state names reads.
    #[test]
    fn a_followed_state_shows_only_runs_the_store_holds() {
        let root = tempfile::tempdir().expect("scratch");
        let (written, mut writer, track) = live_store(root.path(), RunOptions::deterministic());
        drop(track);
        let a = writer.close(CloseAs::Closed).expect("closed").id;
        drop(writer);
        written.project().flush().expect("flush");
        let reader = Store::open_read(&root.path().join("p.wwt"), StoreOptions::deterministic(), Follow::OnRefresh).expect("open to read");
        let (before, version) = (reader.project().state(), reader.project().version());
        assert!(before.runs.get(&a).is_some_and(eventfull_core::RunState::is_closed), "run a is read at the open");

        let mut w = written.begin_run(&record("second"), RunOptions::deterministic()).expect("run");
        let b = w.close(CloseAs::Closed).expect("closed").id;
        drop(w);
        written.project().flush().expect("flush");
        let found = reader
            .inner
            .follower
            .as_ref()
            .expect("a follower")
            .held("no panic holds the follower")
            .refresh()
            .expect("refresh");
        assert!(found.project, "the refresh applied run b's entries");
        assert_eq!(reader.project().state(), before, "the state before the store took the refresh");
        assert_eq!(reader.project().version(), version, "the version before the store took the refresh");

        assert!(reader.inner.take_followed(found), "the store took a change");
        let state = reader.project().state();
        assert!(state.runs.get(&b).is_some_and(eventfull_core::RunState::is_closed), "run b is shown closed");
        assert!(reader.project().version() > version, "the version names the change");
        for run in state.runs.keys() {
            reader.read_run(*run).expect("every run the state names reads");
        }
    }

    /// A store with one live run and one events track of reorder window 0, its writer shared with a pause point.
    fn live_store(
        root: &std::path::Path,
        options: RunOptions,
    ) -> (Store, StoreWriter, std::rc::Rc<std::cell::RefCell<crate::EventsWriter>>) {
        let store = Store::open(&root.join("p.wwt"), StoreOptions::deterministic()).expect("store");
        let (writer, track) = live_writer(&store, options);
        (store, writer, track)
    }

    /// Events track `name` of instants, under `number`, on clock 1.
    pub(crate) fn instants_track(number: u32, name: &str) -> ww_tape::TrackDefOwned {
        use eventfull_core::EventsDef;
        use shrink_wrap::prelude::UNib32;
        use ww_version::{FullVersionOwned, VersionOwned};
        ww_tape::TrackDefOwned {
            number: ww_tape::TrackNum::new(number),
            key: ww_tape::track_key(0xabc, &[ww_tape::Segment::Name(name)]),
            clock: ww_tape::ClockNum::new(1),
            dimensions: vec![],
            items: ww_tape::ItemsOwned::WireWeaver {
                api: FullVersionOwned::new("poll-test".into(), VersionOwned::new(1, 0, 0)),
                bundle: vec![],
                path: vec![UNib32(1)],
                keys: vec![],
                item: None,
                wire: Some(ww_tape::WireVersion::new(1, 0)),
            },
            label: name.into(),
            repeat: ww_tape::TrackRepeat::Stream,
            kind: ww_tape::TrackKindOwned::Events(EventsDef::INSTANTS),
            owner: [0; 32],
            relations: Vec::new(),
            defined_twice: false,
        }
    }

    /// A run of `store` being written, with one events track of instants on a clock of 1 ns ticks.
    pub(crate) fn live_writer(store: &Store, options: RunOptions) -> (StoreWriter, std::rc::Rc<std::cell::RefCell<crate::EventsWriter>>) {
        live_writer_in(store, options, crate::EventsChain::Shared)
    }

    /// [live_writer] of a track in `chain`.
    pub(crate) fn live_writer_in(
        store: &Store,
        options: RunOptions,
        chain: crate::EventsChain,
    ) -> (StoreWriter, std::rc::Rc<std::cell::RefCell<crate::EventsWriter>>) {
        let mut writer = store.begin_run(&record("poll-test"), options).expect("run");
        let clock = Clock::with_tick_resolution(
            ClockKey(1),
            eventfull_time::ClockOrigin::Boot,
            eventfull_time::Rate::new(exact_units::Magnitude::pow10(9)),
            "host".into(),
        );
        writer.add_clock(&clock.expect("clock")).expect("clock added");
        let track = writer
            .add_events_track_with(&instants_track(1, "rx"), crate::EventsOptions { window: Some(0), chain })
            .expect("track");
        (writer, std::rc::Rc::new(std::cell::RefCell::new(track)))
    }

    /// Questions between two changes take the layers once and build a settled track once; a run being written grows
    /// without a new take, its own track read anew and the others kept; a put takes them again.
    #[test]
    fn the_timeline_is_kept_until_the_project_changes() {
        let root = tempfile::tempdir().expect("scratch");
        let (store, mut writer, track) = live_store(root.path(), RunOptions::deterministic());
        let settled = track.borrow().id();
        track.borrow_mut().push(Tick(1), Tick(1), 0, &[1]).expect("pushed");
        drop(track);
        let closed = writer.close(CloseAs::Closed).expect("closed").id;
        drop(writer);
        store.put(closed, &[settled], None, Aborted::Refuse).expect("put");
        let mut live = store.begin_run(&record("grows"), RunOptions::deterministic()).expect("run");
        let clock = Clock::with_tick_resolution(
            ClockKey(1),
            eventfull_time::ClockOrigin::Boot,
            eventfull_time::Rate::new(exact_units::Magnitude::pow10(9)),
            "host".into(),
        );
        live.add_clock(&clock.expect("clock")).expect("clock added");
        let mut grows = live
            .add_events_track_with(&instants_track(1, "tx"), crate::EventsOptions { window: Some(0), ..Default::default() })
            .expect("track");
        store.put(live.id(), &[grows.id()], None, Aborted::Refuse).expect("put");

        let made = || store.inner.lock_readers().timelines.made;
        let items = |track| {
            let t = store.timeline().expect("timeline").track(track).expect("track");
            t.cursor(None).expect("cursor").collect().expect("items").items.len()
        };
        let first = store.timeline().expect("timeline").track(settled).expect("track");
        let before = made();
        for n in 1..=5 {
            grows.push(Tick(n), Tick(n), 0, &[1]).expect("pushed");
            assert_eq!(items(grows.id()), usize::try_from(n).expect("small"), "the growing run is read as it is now");
            let again = store.timeline().expect("timeline").track(settled).expect("track");
            assert!(Arc::ptr_eq(&first, &again), "the settled track is kept while another run grows");
        }
        assert_eq!(made(), before, "no question took the layers again");

        store
            .put(
                closed,
                &[settled],
                Some(ClockSpan {
                    clock: ClockKey(1),
                    span: TickSpan::new(Tick(0), Tick(9)).expect("span"),
                }),
                Aborted::Refuse,
            )
            .expect("put");
        let after = store.timeline().expect("timeline").track(settled).expect("track");
        assert_eq!(after.layers.len(), 2, "the new put shows");
        assert_eq!(made(), before + 1, "a put takes the layers again, once");
        drop((first, after));
        assert!(!store.inner.held_out(closed), "a run only the store keeps is let go when it is asked for");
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
            seen: Mutex::new(Marks::On.lock("store.seen"), Default::default()),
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

    /// A refresh of a watched store returns while its follower's thread waits for the file: it waits for no wait of
    /// that thread, only for a read in progress.
    #[test]
    fn a_refresh_returns_while_the_follower_thread_waits() {
        let root = tempfile::tempdir().expect("scratch");
        let path = root.path().join("p.wwt");
        Store::open(&path, StoreOptions::deterministic()).expect("store").close().expect("closed");
        let poll = Duration::from_millis(20);
        let store = Store::open_read(&path, StoreOptions::deterministic(), Follow::Watched { poll }).expect("open to read");
        // the thread stops right before its next wait for the file and stays there until the test lets it go on
        let at_wait = Arc::new(std::sync::Barrier::new(2));
        let theirs = Arc::clone(&at_wait);
        *store.inner.before_wait.held("not poisoned") = Some(Arc::new(move || {
            theirs.wait();
            theirs.wait();
        }));
        at_wait.wait();
        let follower = store.inner.follower.as_ref().expect("a follower");
        let free = follower.try_lock().is_ok();
        // a refresh while the lock is held would wait for the thread, which waits for the test
        let refreshed = free.then(|| store.refresh());
        store.inner.before_wait.held("not poisoned").take();
        at_wait.wait();
        assert!(free, "the follower's lock is held across its thread's wait");
        assert!(matches!(refreshed, Some(Ok(false))), "{refreshed:?}");
    }

    /// A closed run of `store` with a backfill run and a track in a stream file of its own: the run, its backfill run,
    /// that track and the track it wrote its three items to.
    fn closed_run(store: &Store) -> (RunId, RunId, TrackId, TrackId) {
        let (mut writer, track) = live_writer(store, RunOptions::deterministic());
        let own_def = instants_track(2, "own");
        let own = crate::describe::track_def_id(&own_def);
        let options = crate::EventsOptions { window: Some(0), chain: crate::EventsChain::Own };
        let mut in_file = writer.add_events_track_with(&own_def, options).expect("a track with a file");
        in_file.push(Tick(5), Tick(5), 0, &[2]).expect("pushed");
        // the last comes late: it goes to the backfill run
        for at in [10, 20, 1] {
            track.borrow_mut().push(Tick(at), Tick(at), 0, &[1]).expect("pushed");
        }
        drop((track, in_file));
        let done = writer.close(CloseAs::Closed).expect("closed");
        // a hidden run, so that a compact has something to remove
        let mut gone = store.begin_run(&record("gone"), RunOptions::deterministic()).expect("run");
        let gone = gone.close(CloseAs::Closed).expect("closed").id;
        store.delete_run(gone).expect("hidden");
        let backfill = done.backfill.expect("the late item went to a backfill run").id;
        (done.id, backfill, own, crate::describe::track_def_id(&instants_track(1, "rx")))
    }

    /// What `look` finds while `work` holds a run it took, stopped right before its file work; and what `work` gives.
    fn while_taken<T, W: Send>(store: &Store, work: impl FnOnce() -> W + Send, look: impl FnOnce() -> T) -> (T, W) {
        let taken = Arc::new(std::sync::Barrier::new(2));
        let theirs = Arc::clone(&taken);
        *store.inner.run_taken.held("not poisoned") = Some(Arc::new(move || {
            theirs.wait();
            theirs.wait();
        }));
        std::thread::scope(|s| {
            let working = s.spawn(work);
            taken.wait();
            store.inner.run_taken.held("not poisoned").take();
            // a look that fails lets the work go on, so the test ends
            let seen = std::panic::catch_unwind(std::panic::AssertUnwindSafe(look));
            taken.wait();
            let done = working.join().expect("no panic");
            (seen.unwrap_or_else(|failed| std::panic::resume_unwind(failed)), done)
        })
    }

    /// Whether `snap` shows run `run` closed, and nothing of it as written.
    fn closed_in(snap: &StoreSnapshot, run: RunId) -> bool {
        snap.closed.contains(&run)
            && !snap.runs.contains_key(&run)
            && !snap.runs.values().any(|r| r.backfill.as_ref().is_some_and(|b| b.run == run))
    }

    /// Run `run` and its backfill run are shown closed, as before their run was taken, and `sub` hears of no change.
    fn assert_shown_closed(store: &Store, (run, backfill): (RunId, RunId), sub: &mut Subscription) {
        let snap = store.snapshot().expect("a snapshot");
        assert!(closed_in(&snap, run), "the run is shown closed: {snap:?}");
        assert!(closed_in(&snap, backfill), "its backfill run is shown closed: {snap:?}");
        assert!(store.inner.holds(run) && store.inner.holds(backfill), "the store holds both");
        assert_eq!(sub.changes(), [], "nothing changed for a subscriber");
    }

    /// While run `run` is taken, a second reopen, a prune of `track`, a compact and a delete are refused.
    fn assert_kept_out(store: &Store, run: RunId, track: TrackId) {
        let refused = |what: &str, done: Result<(), StoreError>| {
            assert!(
                matches!(done, Err(StoreError::Runs(crate::RunRefused::Writing { run: r })) if r == run),
                "{what} is kept out: {done:?}"
            );
        };
        refused("a second reopen", store.reopen(run, RunOptions::deterministic()).map(drop));
        refused("a prune", store.prune_track(run, track).map(drop));
        // a compact names the first run in its way: this one or its backfill run
        let compacted = store.compact().map(drop);
        assert!(
            matches!(compacted, Err(StoreError::Runs(crate::RunRefused::Writing { .. }))),
            "a compact is kept out: {compacted:?}"
        );
        refused("a delete", store.delete_run(run));
        refused("a delete by its call", store.call(CallOwned::DeleteRun(RunOnly { run })).map(drop));
    }

    /// A closed run being reopened is shown closed, its backfill run too, until its writer registers; no second one
    /// gets it meanwhile.
    #[test]
    fn a_run_is_shown_closed_until_its_reopen_has_its_writer() {
        let root = tempfile::tempdir().expect("scratch");
        let store = Store::open(&root.path().join("p.wwt"), StoreOptions::deterministic()).expect("store");
        let (run, backfill, own, rx) = closed_run(&store);
        let mut sub = store.subscribe();
        sub.changes();
        let mut waiting = store.subscribe();
        let cx = &mut std::task::Context::from_waker(std::task::Waker::noop());
        let closed = std::task::Poll::Ready(ItemsWait::Closed(2));
        assert_eq!(waiting.poll_items(run, rx, 9, Count::Sealed, cx), closed, "closed below the count");
        let ((), reopened) = while_taken(
            &store,
            || {
                let mut writer = store.reopen(run, RunOptions::deterministic())?;
                let snap = store.snapshot()?;
                assert!(snap.runs.contains_key(&run) && !snap.closed.contains(&run), "shown by its writer alone: {snap:?}");
                assert!(closed_in(&snap, backfill), "no late item came yet: {snap:?}");
                writer.close(CloseAs::Closed).map(drop)
            },
            || {
                assert_shown_closed(&store, (run, backfill), &mut sub);
                assert_eq!(waiting.poll_items(run, rx, 9, Count::Sealed, cx), closed, "a wait hears what it heard before");
                assert_kept_out(&store, run, own);
            },
        );
        reopened.expect("reopened and closed");
        let snap = store.snapshot().expect("a snapshot");
        assert!(closed_in(&snap, run) && closed_in(&snap, backfill), "both closed again: {snap:?}");
    }

    /// A closed run whose track is pruned is shown closed throughout; no second one gets it meanwhile.
    #[test]
    fn a_run_is_shown_closed_while_a_track_of_it_is_pruned() {
        let root = tempfile::tempdir().expect("scratch");
        let store = Store::open(&root.path().join("p.wwt"), StoreOptions::deterministic()).expect("store");
        let (run, backfill, own, _) = closed_run(&store);
        let mut sub = store.subscribe();
        sub.changes();
        let ((), pruned) = while_taken(
            &store,
            || store.prune_track(run, own),
            || {
                assert_shown_closed(&store, (run, backfill), &mut sub);
                assert_kept_out(&store, run, own);
            },
        );
        pruned.expect("pruned");
        let snap = store.snapshot().expect("a snapshot");
        assert!(closed_in(&snap, run) && closed_in(&snap, backfill), "{snap:?}");
    }

    /// A reopen and a prune that fail leave the run and its backfill run shown closed, and free for the next.
    #[test]
    fn a_failed_reopen_or_prune_leaves_the_run_shown_closed() {
        let root = tempfile::tempdir().expect("scratch");
        let store = Store::open(&root.path().join("p.wwt"), StoreOptions::deterministic()).expect("store");
        let (run, backfill, own, rx) = closed_run(&store);
        let mut sub = store.subscribe();
        sub.changes();
        let no_file = store.prune_track(run, rx);
        assert!(matches!(no_file, Err(StoreError::Runs(crate::RunRefused::NoStreamFile { .. }))), "{no_file:?}");
        assert_shown_closed(&store, (run, backfill), &mut sub);
        // the next one gets it; a pruned run is then not written on
        store.prune_track(run, own).expect("pruned");
        sub.changes();
        let reopened = store.reopen(run, RunOptions::deterministic()).map(drop);
        assert!(matches!(reopened, Err(StoreError::Project(eventfull_core::Refusal::Pruned { .. }))), "{reopened:?}");
        assert_shown_closed(&store, (run, backfill), &mut sub);
        store.delete_run(run).expect("free: a delete gets it");
    }
}
