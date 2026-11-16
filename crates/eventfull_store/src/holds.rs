//! Holds: the results a store session reads, which gc in any process leaves alone.
//!
//! Each session keeps `<results>/holds/<session>.lock`, locked while the session lives, and
//! `<session>.holds`, the results it holds, replaced whole (written aside, then renamed) whenever the set changes. A
//! hold is taken by writing it there first and then checking that the result's folder is in place; gc moves a
//! result's folder aside first and then reads the holds. So either the hold finds the folder gone, or gc finds the
//! hold. A session whose lock file is not locked is gone; gc removes its files.

use std::collections::{BTreeMap, BTreeSet};
use std::fs::{File, TryLockError};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard};

use eventfull_core::ResultId;

use crate::error::{ResultRefused, StoreError, io};
use crate::layout::{ResultDir, parse_result_dir_name};

/// Folder of the hold files in the result root.
pub const HOLDS_DIR: &str = "holds";
/// The lock file gc holds while it runs, in the result root.
pub const GC_LOCK: &str = "gc.lock";
/// Most results one session holds at once.
pub const HOLDS_MAX: usize = 1 << 16;
/// First bytes of a hold file.
const MAGIC: &[u8; 8] = b"efholds1";
/// Most bytes of a hold file read: the magic and [HOLDS_MAX] ids.
const HOLD_FILE_BYTES_MAX: u64 = (MAGIC.len() + HOLDS_MAX * ResultId::LEN) as u64;
/// Suffix of a result folder gc moved aside while it decides.
pub(crate) const COLLECTING_SUFFIX: &str = ".gc";

/// The folder a result is moved to while gc decides on it.
pub(crate) fn collecting_path(dir: &ResultDir) -> PathBuf {
    let mut p = dir.path().as_os_str().to_owned();
    p.push(COLLECTING_SUFFIX);
    PathBuf::from(p)
}

/// The holds of this store session, see the [module docs](self).
#[derive(Debug)]
pub(crate) struct Holds {
    root: PathBuf,
    session: u64,
    /// Locked while the session lives
    _lock: File,
    counts: Mutex<BTreeMap<ResultId, usize>>,
}

/// One hold of a result: gc in any process leaves the result's files in place while it lives.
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
        let mut counts = self.holds.lock();
        *counts.entry(self.result).or_insert(0) += 1;
        Hold { holds: Arc::clone(&self.holds), result: self.result }
    }
}

impl Drop for Hold {
    /// A hold file that can't be written keeps naming the result: gc keeps it longer, never shorter.
    fn drop(&mut self) {
        let mut counts = self.holds.lock();
        let gone = match counts.get_mut(&self.result) {
            Some(n) if *n > 1 => {
                *n -= 1;
                false
            }
            _ => true,
        };
        if gone {
            counts.remove(&self.result);
            self.holds.write(&counts).ok();
        }
    }
}

impl Holds {
    /// Start the holds of `session` in result root `root`; refused when a live session has this number.
    pub fn open(root: &Path, session: u64) -> Result<Arc<Self>, StoreError> {
        let dir = root.join(HOLDS_DIR);
        std::fs::create_dir_all(&dir).map_err(io("creating the holds folder", &dir))?;
        let path = dir.join(lock_name(session));
        // locked before it has its name, so a lock file in place is never one gc can take for a dead session's
        let aside = dir.join(format!("{}.new", lock_name(session)));
        let lock = File::create(&aside).map_err(io("creating a lock file", &aside))?;
        match lock.try_lock() {
            Ok(()) => {}
            Err(TryLockError::WouldBlock) => return Err(StoreError::Refused(crate::Refused::Exists)),
            Err(TryLockError::Error(e)) => return Err(io("locking", &aside)(e)),
        }
        if let Ok(other) = File::open(&path) {
            match other.try_lock() {
                Ok(()) => {}
                Err(TryLockError::WouldBlock) => {
                    std::fs::remove_file(&aside).ok();
                    return Err(StoreError::Refused(crate::Refused::Exists));
                }
                Err(TryLockError::Error(e)) => return Err(io("locking", &path)(e)),
            }
        }
        std::fs::rename(&aside, &path).map_err(io("naming a lock file", &path))?;
        let holds = Holds {
            root: root.to_path_buf(),
            session,
            _lock: lock,
            counts: Mutex::default(),
        };
        holds.write(&BTreeMap::new())?;
        Ok(Arc::new(holds))
    }

    fn lock(&self) -> MutexGuard<'_, BTreeMap<ResultId, usize>> {
        self.counts.lock().expect("no panic holds the hold counts")
    }

    /// Hold `result`: written to the hold file, then its folder checked. Waits for a gc that has the folder aside.
    pub fn take(self: &Arc<Self>, result: ResultId) -> Result<Hold, StoreError> {
        // the count, the file and the check are one critical section: a second taker never returns before the first
        // has seen the folder
        let mut counts = self.lock();
        if let Some(n) = counts.get_mut(&result) {
            *n += 1;
            return Ok(Hold { holds: Arc::clone(self), result });
        }
        if counts.len() >= HOLDS_MAX {
            return Err(StoreError::Results(ResultRefused::TooMany));
        }
        counts.insert(result, 1);
        let present = self.write(&counts).and_then(|()| self.wait_present(result));
        match present {
            Ok(true) => Ok(Hold { holds: Arc::clone(self), result }),
            Ok(false) => {
                counts.remove(&result);
                self.write(&counts).ok();
                Err(StoreError::Results(ResultRefused::NotFound { result }))
            }
            Err(e) => {
                counts.remove(&result);
                self.write(&counts).ok();
                Err(e)
            }
        }
    }

    /// Whether `result`'s folder is in place, after waiting for a gc that has it aside.
    fn wait_present(&self, result: ResultId) -> Result<bool, StoreError> {
        let dir = ResultDir::new(&self.root, result);
        if dir.path().is_dir() {
            return Ok(true);
        }
        if !collecting_path(&dir).exists() {
            return Ok(false);
        }
        let path = self.root.join(GC_LOCK);
        let gc = File::open(&path).map_err(io("opening the gc lock", &path))?;
        gc.lock_shared().map_err(io("waiting for gc", &path))?;
        Ok(dir.path().is_dir())
    }

    /// The results this session holds.
    pub fn held(&self) -> BTreeSet<ResultId> {
        self.lock().keys().copied().collect()
    }

    /// Replace the hold file by one naming `counts`' results.
    fn write(&self, counts: &BTreeMap<ResultId, usize>) -> Result<(), StoreError> {
        let dir = self.root.join(HOLDS_DIR);
        let path = dir.join(holds_name(self.session));
        let aside = dir.join(format!("{}.new", holds_name(self.session)));
        let mut bytes = Vec::with_capacity(MAGIC.len() + counts.len() * ResultId::LEN);
        bytes.extend_from_slice(MAGIC);
        for id in counts.keys() {
            bytes.extend_from_slice(&id.record);
            bytes.extend_from_slice(&id.nonce.to_le_bytes());
        }
        let mut f = File::create(&aside).map_err(io("writing a hold file", &aside))?;
        f.write_all(&bytes).map_err(io("writing a hold file", &aside))?;
        std::fs::rename(&aside, &path).map_err(io("naming a hold file", &path))
    }
}

fn lock_name(session: u64) -> String {
    format!("{session:016x}.lock")
}

fn holds_name(session: u64) -> String {
    format!("{session:016x}.holds")
}

/// The results other live sessions of result root `root` hold, all but `own`'s; the files of sessions that are gone
/// are removed. Only gc calls it, holding the gc lock.
pub(crate) fn others_held(root: &Path, own: u64) -> Result<BTreeSet<ResultId>, StoreError> {
    let dir = root.join(HOLDS_DIR);
    let mut out = BTreeSet::new();
    let entries = match std::fs::read_dir(&dir) {
        Ok(e) => e,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(out),
        Err(e) => return Err(io("listing the holds", &dir)(e)),
    };
    let mut sessions = BTreeSet::new();
    for e in entries {
        let name = e.map_err(io("listing the holds", &dir))?.file_name();
        let Some(s) = name.to_str().and_then(|n| n.strip_suffix(".lock").or_else(|| n.strip_suffix(".holds"))) else {
            continue;
        };
        if let Some(session) = (s.len() == 16).then(|| u64::from_str_radix(s, 16).ok()).flatten() {
            sessions.insert(session);
        }
    }
    sessions.remove(&own);
    for session in sessions {
        let lock_path = dir.join(lock_name(session));
        let holds_path = dir.join(holds_name(session));
        let alive = match File::open(&lock_path) {
            Ok(f) => match f.try_lock() {
                Ok(()) => false,
                Err(TryLockError::WouldBlock) => true,
                Err(TryLockError::Error(e)) => return Err(io("locking", &lock_path)(e)),
            },
            // a hold file without a lock file: a session that was gone and half cleaned up
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => false,
            Err(e) => return Err(io("opening a lock file", &lock_path)(e)),
        };
        if !alive {
            std::fs::remove_file(&holds_path).ok();
            std::fs::remove_file(&lock_path).ok();
            continue;
        }
        out.extend(read_hold_file(&holds_path)?);
    }
    Ok(out)
}

/// The results a hold file names. A file cut or of another format names nothing it can be trusted for: refused, so
/// gc keeps everything rather than guess.
fn read_hold_file(path: &Path) -> Result<Vec<ResultId>, StoreError> {
    let f = match File::open(path) {
        Ok(f) => f,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(e) => return Err(io("opening a hold file", path)(e)),
    };
    let mut bytes = Vec::new();
    f.take(HOLD_FILE_BYTES_MAX + 1).read_to_end(&mut bytes).map_err(io("reading a hold file", path))?;
    let bad = || StoreError::Results(ResultRefused::BadHoldFile { path: path.to_path_buf() });
    let body = bytes.strip_prefix(MAGIC.as_slice()).ok_or_else(bad)?;
    if bytes.len() as u64 > HOLD_FILE_BYTES_MAX || body.len() % ResultId::LEN != 0 {
        return Err(bad());
    }
    let mut out = Vec::with_capacity(body.len() / ResultId::LEN);
    for c in body.as_chunks::<{ ResultId::LEN }>().0 {
        let (Some(record), Some(nonce)) = (c.first_chunk::<16>(), c.last_chunk::<8>()) else {
            return Err(bad());
        };
        out.push(ResultId { record: *record, nonce: u64::from_le_bytes(*nonce) });
    }
    Ok(out)
}

/// Whether `name` is a result folder gc moved aside, and its result.
pub(crate) fn parse_collecting_name(name: &str) -> Option<ResultId> {
    parse_result_dir_name(name.strip_suffix(COLLECTING_SUFFIX)?)
}
