//! Holds: the results this process reads, which its gc leaves alone; and the lock that keeps other processes' gc
//! out while the store is open.
//!
//! Every [Store](crate::Store) open holds `<results>/store.lock` shared for its lifetime. Collecting files needs it
//! exclusively ([StoreLock::exclusive]), so gc runs only when no other opener, in this process or another, has the
//! root open. Another opener may read, write its own results, set pointers and delete through its journal; it never
//! collects while this one is open.
//!
//! Inside the process a hold is a count per result. gc claims a deleted result under the same mutex that takes
//! holds: a result held is kept, one claimed refuses new holds until its files are gone.

use std::collections::{BTreeMap, BTreeSet};
use std::fs::{File, TryLockError};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};

use eventfull_core::ResultId;

use crate::error::{ResultRefused, StoreError, io};
use crate::layout::ResultDir;

/// The lock file every open holds shared, in the result root.
pub const STORE_LOCK: &str = "store.lock";
/// The lock file a gc holds while it runs, in the result root.
pub const GC_LOCK: &str = "gc.lock";

/// The counts behind [Holds].
#[derive(Debug, Default)]
struct Table {
    counts: BTreeMap<ResultId, usize>,
    /// Results gc is removing: no new hold
    claimed: BTreeSet<ResultId>,
}

/// The holds of one store, see the [module docs](self).
#[derive(Debug)]
pub(crate) struct Holds {
    root: PathBuf,
    table: Mutex<Table>,
    /// Set when the store lock could not be taken shared again after a gc: no hold is safe then
    lost: Arc<AtomicBool>,
}

/// One hold of a result: this process's gc leaves the result's files in place while it lives.
#[derive(Debug)]
pub struct Hold {
    holds: Arc<Holds>,
    result: ResultId,
}

impl Hold {
    pub fn result(&self) -> ResultId {
        self.result
    }
}

impl Clone for Hold {
    fn clone(&self) -> Self {
        *self.holds.lock().counts.entry(self.result).or_insert(0) += 1;
        Hold { holds: Arc::clone(&self.holds), result: self.result }
    }
}

impl Drop for Hold {
    fn drop(&mut self) {
        self.holds.release(self.result);
    }
}

impl Holds {
    /// The holds of the store whose lock is `lock`.
    pub fn new(root: &Path, lock: &StoreLock) -> Arc<Self> {
        Arc::new(Holds {
            root: root.to_path_buf(),
            table: Mutex::default(),
            lost: Arc::clone(&lock.lost),
        })
    }

    fn lock(&self) -> MutexGuard<'_, Table> {
        self.table.lock().expect("no panic holds the hold table")
    }

    fn release(&self, result: ResultId) {
        let mut t = self.lock();
        if let Some(n) = t.counts.get_mut(&result) {
            *n = n.saturating_sub(1);
            if *n == 0 {
                t.counts.remove(&result);
            }
        }
    }

    /// Hold `result`; refused when gc is removing it, its folder is not there or the store lock is lost.
    pub fn take(self: &Arc<Self>, result: ResultId) -> Result<Hold, StoreError> {
        if self.lost.load(Ordering::Acquire) {
            return Err(lost(&self.root));
        }
        {
            let mut t = self.lock();
            if t.claimed.contains(&result) {
                return Err(StoreError::Results(ResultRefused::NotFound { result }));
            }
            *t.counts.entry(result).or_insert(0) += 1;
        }
        let hold = Hold { holds: Arc::clone(self), result };
        // a folder seen once held stays: this process's gc skips a held result, no other gc runs while it is open
        if !ResultDir::new(&self.root, result).path().is_dir() {
            return Err(StoreError::Results(ResultRefused::NotFound { result }));
        }
        Ok(hold)
    }

    /// Claim `result` for removal: false when it is held. A claimed result refuses holds until [Self::unclaim].
    pub fn claim(&self, result: ResultId) -> bool {
        let mut t = self.lock();
        if t.counts.contains_key(&result) {
            return false;
        }
        t.claimed.insert(result);
        true
    }

    pub fn unclaim(&self, result: ResultId) {
        self.lock().claimed.remove(&result);
    }
}

/// The shared lock of one open on the result root.
#[derive(Debug)]
pub(crate) struct StoreLock {
    root: PathBuf,
    file: File,
    lost: Arc<AtomicBool>,
}

/// The error of a store whose lock was lost.
fn lost(root: &Path) -> StoreError {
    io("the store lock was lost after a gc; reopen the store", &root.join(STORE_LOCK))(std::io::ErrorKind::Other.into())
}

impl StoreLock {
    /// Hold the root's store lock shared; waits while a gc of another opener has it exclusively.
    pub fn open(root: &Path) -> Result<Self, StoreError> {
        let path = root.join(STORE_LOCK);
        let file = File::options()
            .create(true)
            .truncate(false)
            .write(true)
            .open(&path)
            .map_err(io("opening the store lock", &path))?;
        file.lock_shared().map_err(io("locking the store", &path))?;
        Ok(StoreLock { root: root.to_path_buf(), file, lost: Arc::default() })
    }

    /// Run `f` with the root to this opener alone: the gc lock taken, the store lock exclusive. Refused without
    /// waiting when another gc runs or another opener has the root open; the store lock is shared again after.
    pub fn exclusive<T>(&self, f: impl FnOnce() -> Result<T, StoreError>) -> Result<T, StoreError> {
        if self.lost.load(Ordering::Acquire) {
            return Err(lost(&self.root));
        }
        let gc_path = self.root.join(GC_LOCK);
        let gc = File::options()
            .create(true)
            .truncate(false)
            .write(true)
            .open(&gc_path)
            .map_err(io("opening the gc lock", &gc_path))?;
        match gc.try_lock() {
            Ok(()) => {}
            Err(TryLockError::WouldBlock) => return Err(StoreError::Results(ResultRefused::InUse)),
            Err(TryLockError::Error(e)) => return Err(io("locking", &gc_path)(e)),
        }
        let path = self.root.join(STORE_LOCK);
        // with the gc lock held no other opener can take the store lock exclusively, so taking it shared again below
        // never waits
        self.file.unlock().map_err(io("unlocking the store", &path))?;
        let out = match self.file.try_lock() {
            Ok(()) => f(),
            Err(TryLockError::WouldBlock) => Err(StoreError::Results(ResultRefused::InUse)),
            Err(TryLockError::Error(e)) => Err(io("locking the store", &path)(e)),
        };
        if let Err(e) = self.file.lock_shared() {
            // without the lock another opener's gc could remove what this one reads: no read goes on
            self.lost.store(true, Ordering::Release);
            return Err(io("locking the store", &path)(e));
        }
        out
    }
}
