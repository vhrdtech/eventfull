//! The syncs of a track's piece files, done on a thread beside its writer (CORE-277).
//!
//! The writer makes its piece files and appends to them itself, without a sync: what is written outlives the process. The syncs, those
//! of the folder and the deletes of pieces that a close names follow in the order the writer asked for them. So a kill leaves what it
//! would leave had the writer synced itself.
//!
//! A power failure may leave a piece torn, empty or without a name while one after it is whole, for the pieces not synced yet. They
//! are [UNSYNCED_MAX] at most: then the writer waits. What was in them is lost by its numbers, and
//! the next writer goes on behind ([crate::project::folder_again]). Nothing that relies on a piece is said before its sync.

use std::cell::Cell;
use std::fs::File;
use std::io;
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use exact_units::Nanos;
use ww_tape_fs::FsError;

use crate::beside::{Load, Turn, Worker};
use crate::judge::{Waited, WriterWaits};
use crate::sink::{Doing, noted_file};

/// The most of one track's files that is written and not synced: past it the writer waits.
///
/// A power failure takes no more: at 200 MB/s the last 2.7 s at most.
pub(crate) const UNSYNCED_MAX: Load = Load { bytes: 512 << 20, pieces: 32 };

/// A write to a file that takes this long was held back by the system: the disk is slower than the data.
const THROTTLED_MIN: Nanos<u64> = Nanos::new(10_000_000);

/// What syncs the files of a project's tracks, a lane for each folder.
pub(crate) type Syncer = Worker<Arc<Path>, FsError>;

/// What a writer waits for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum WaitsFor {
    Syncs,
    Numbers,
    Drops,
}

#[derive(Debug, Default)]
struct Count {
    times: AtomicU64,
    longest: AtomicU64,
}

impl Count {
    fn begins(&self) {
        self.times.fetch_add(1, Ordering::Relaxed);
    }

    fn took(&self, since: web_time::Instant) {
        let took = u64::try_from(since.elapsed().as_nanos()).unwrap_or(u64::MAX);
        self.longest.fetch_max(took, Ordering::Relaxed);
    }

    fn now(&self) -> Waited {
        Waited {
            times: self.times.load(Ordering::Relaxed),
            longest: Nanos::new(self.longest.load(Ordering::Relaxed)),
        }
    }
}

/// How often and how long a track's writer waited.
#[derive(Debug, Default)]
pub(crate) struct Waits {
    syncs: Count,
    numbers: Count,
    drops: Count,
    throttled: Count,
}

impl Waits {
    fn of_kind(&self, what: WaitsFor) -> &Count {
        match what {
            WaitsFor::Syncs => &self.syncs,
            WaitsFor::Numbers => &self.numbers,
            WaitsFor::Drops => &self.drops,
        }
    }

    /// Do `wait`, which calls what it is given once it begins to wait, as one for `what`. It counts from then on.
    pub(crate) fn of<R>(&self, what: WaitsFor, wait: impl FnOnce(&dyn Fn()) -> R) -> R {
        let of = self.of_kind(what);
        let since = web_time::Instant::now();
        let has_begun = Cell::new(false);
        let done = wait(&|| {
            has_begun.set(true);
            of.begins();
        });
        if has_begun.get() {
            of.took(since);
        }
        done
    }

    /// What `write` gives, counted where the system held it back.
    fn of_write<R>(&self, write: impl FnOnce() -> R) -> R {
        let since = web_time::Instant::now();
        let done = write();
        if since.elapsed().as_nanos() >= u128::from(THROTTLED_MIN.get()) {
            self.throttled.begins();
            self.throttled.took(since);
        }
        done
    }

    pub(crate) fn now(&self) -> WriterWaits {
        WriterWaits {
            syncs: self.syncs.now(),
            numbers: self.numbers.now(),
            drops: self.drops.now(),
            throttled: self.throttled.now(),
        }
    }
}

/// Where the syncs of one track's files go.
#[derive(Clone)]
pub(crate) struct SyncLane {
    syncer: Arc<Syncer>,
    dir: Arc<Path>,
    waits: Arc<Waits>,
    /// The writer waits for each: the same calls make the same bytes
    is_waited_for: bool,
}

impl core::fmt::Debug for SyncLane {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("SyncLane").field("dir", &self.dir).finish_non_exhaustive()
    }
}

fn io_error(what: &'static str, path: &Path) -> impl FnOnce(io::Error) -> FsError {
    let path = path.to_path_buf();
    move |error| FsError::Io { what, path, error }
}

impl SyncLane {
    pub(crate) fn new(syncer: Arc<Syncer>, dir: &Path, waits: Arc<Waits>, is_waited_for: bool) -> Self {
        Self { syncer, dir: Arc::from(dir), waits, is_waited_for }
    }

    fn give(&self, load: Load, work: impl FnOnce() -> Result<(), FsError> + Send + 'static) -> Result<(), FsError> {
        self.syncer.give(&self.dir, (Turn::InOrder, load), work)?;
        if self.is_waited_for {
            return self.syncer.wait(&self.dir);
        }
        self.waits.of(WaitsFor::Syncs, |begins| self.syncer.wait_for_room(&self.dir, UNSYNCED_MAX, begins))
    }

    /// Do `write`, unless an earlier sync failed.
    pub(crate) fn write(&self, write: impl FnOnce() -> Result<(), FsError>) -> Result<(), FsError> {
        self.syncer.heard(&self.dir)?;
        self.waits.of_write(write)
    }

    /// Bring the new file `file` at `path` to the disk, and its name.
    pub(crate) fn made(&self, path: &Path, file: Arc<File>) -> Result<(), FsError> {
        let (path, dir) = (path.to_path_buf(), Arc::clone(&self.dir));
        self.give(Load { bytes: 0, pieces: 1 }, move || {
            noted_file(&path, Doing::Sync)?;
            file.sync_all().map_err(io_error("syncing the new file", &path))?;
            noted_file(&dir, Doing::SyncFolder)?;
            #[cfg(unix)]
            File::open(&dir).and_then(|d| d.sync_all()).map_err(io_error("syncing the directory", &dir))?;
            Ok(())
        })
    }

    /// Bring the `bytes` written to the file `file` at `path` since its last sync to the disk.
    pub(crate) fn sync(&self, path: &Path, file: Arc<File>, bytes: u64) -> Result<(), FsError> {
        let path = path.to_path_buf();
        self.give(Load { bytes, pieces: 0 }, move || {
            noted_file(&path, Doing::Sync)?;
            file.sync_data().map_err(io_error("syncing the file", &path))
        })
    }

    /// Do `work` once every sync asked for so far is done; not at all where one fails.
    pub(crate) fn then(&self, work: impl FnOnce() -> Result<(), FsError> + Send + 'static) -> Result<(), FsError> {
        self.give(Load::default(), work)
    }

    /// Bytes written whose sync was asked for and is not done.
    pub(crate) fn unsynced(&self) -> u64 {
        self.syncer.load(&self.dir).bytes
    }

    /// Wait until every sync asked for so far is done.
    pub(crate) fn wait(&self) -> Result<(), FsError> {
        self.syncer.wait(&self.dir)
    }
}
