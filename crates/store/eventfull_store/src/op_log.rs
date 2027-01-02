//! Every operation that changes a project's files, in order, as a test asks for it (feature `fakes`): what a kill after any of them
//! leaves is made again from it, with all that was written or without what was not synced (CORE-277).
//!
//! The seam is where a chain's pieces are written ([crate::sink]), so the files are the real ones. A log that is told to fail from an
//! operation on refuses that one and each after it, as a disk does that went away. One whose disk is held ([OpLog::hold_disk]) has
//! each operation that waits for the disk wait until it is let go, as a disk does that is slow.

use std::collections::{BTreeMap, BTreeSet};
use std::io::{Error, Result};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex, PoisonError, Weak};
use std::thread::ThreadId;

use crate::sink::Doing;

/// One operation on a file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FileOp {
    /// A new file, with the folders to it.
    Create,
    /// A new file whose name is on the disk once the folder is synced.
    Begin,
    /// Bytes behind all there are.
    Append(Vec<u8>),
    /// Cut to this length.
    Truncate(u64),
    Sync,
    Remove,
    /// Named so, in place of any file there. The disk may have the old name until the folder is synced.
    Rename(PathBuf),
    /// The names in the folder are on the disk.
    SyncFolder,
}

/// What a stop takes with it beside what came after it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Loses {
    /// Nothing: the process was killed.
    Nothing,
    /// What was written and not synced, and new names whose folder was not synced; a new file keeps its name, and a delete stays.
    Unsynced,
    /// Of a track's piece files the oldest that was not synced loses what was not, its name too; all that was written later is there.
    OldestUnsynced,
    /// As [Self::Unsynced], and deletes since the last new file: they come back.
    UnsyncedAndDeletes,
}

#[derive(Debug, Default)]
struct Log {
    ops: Vec<(PathBuf, FileOp)>,
    /// Who did each of them
    threads: Vec<ThreadId>,
    /// Operations that wait for the disk wait until this is over
    is_held: bool,
    /// Those that wait now
    waiting: usize,
    /// The operation from which on all fail
    fails_from: Option<usize>,
    refuses_deletes: bool,
    /// The file whose syncs fail
    refuses_syncs: Option<PathBuf>,
    /// Bytes that pieces moved from memory may still take; None for no bound
    room: Option<u64>,
    /// Bytes each such piece took whose file is not finished
    parts: BTreeMap<PathBuf, u64>,
}

#[derive(Debug, Default)]
struct Kept {
    log: Mutex<Log>,
    /// The disk was let go
    let_go: Condvar,
}

/// The disk of a log held ([OpLog::hold_disk]), until this is dropped.
#[derive(Debug)]
pub struct HeldDisk(Arc<Kept>);

impl Drop for HeldDisk {
    fn drop(&mut self) {
        self.0.log.lock().unwrap_or_else(PoisonError::into_inner).is_held = false;
        self.0.let_go.notify_all();
    }
}

/// The operations on the files under one folder, from when it was made ([OpLog::of]).
#[derive(Debug, Clone)]
pub struct OpLog {
    root: PathBuf,
    log: Arc<Kept>,
}

/// The logs kept now. Whether there is one is asked first, so that other tests of the process pay one load.
// spirit-level: allow(static-interior-mutability) tests only: the writers of a process share no other owner that reaches each file operation
static LOGS: Mutex<Vec<(PathBuf, Weak<Kept>)>> = Mutex::new(Vec::new());
static KEPT: AtomicBool = AtomicBool::new(false);

/// Note what is done to the file at `path`, where a log of a folder above is kept.
pub(crate) fn note(path: &Path, doing: Doing<'_>) -> Result<()> {
    if !KEPT.load(Ordering::Acquire) {
        return Ok(());
    }
    let log = {
        let logs = LOGS.lock().unwrap_or_else(PoisonError::into_inner);
        logs.iter().find(|(root, _)| path.starts_with(root)).and_then(|(_, log)| log.upgrade())
    };
    let Some(kept) = log else { return Ok(()) };
    let mut log = kept.log.lock().unwrap_or_else(PoisonError::into_inner);
    if log.is_held && waits_for_disk(path, doing) {
        log.waiting += 1;
        while log.is_held {
            log = kept.let_go.wait(log).unwrap_or_else(PoisonError::into_inner);
        }
        log.waiting -= 1;
    }
    if log.fails_from.is_some_and(|from| log.ops.len() >= from) {
        return Err(Error::other("the test lets no more be written"));
    }
    let op = match doing {
        Doing::Create => FileOp::Create,
        Doing::Begin => FileOp::Begin,
        Doing::Append(bytes) => FileOp::Append(bytes.to_vec()),
        Doing::Truncate(len) => FileOp::Truncate(len),
        Doing::Sync => FileOp::Sync,
        Doing::Remove => FileOp::Remove,
        Doing::Rename(to) => FileOp::Rename(to.to_path_buf()),
        Doing::SyncFolder => FileOp::SyncFolder,
    };
    if log.refuses_deletes && op == FileOp::Remove {
        return Err(Error::other("another program holds the file"));
    }
    if op == FileOp::Sync && log.refuses_syncs.as_deref() == Some(path) {
        return Err(Error::other("the disk does not take it"));
    }
    log.take_room(path, &op)?;
    log.ops.push((path.to_path_buf(), op));
    log.threads.push(std::thread::current().id());
    Ok(())
}

/// Whether an operation waits for the disk: the name of a new file is synced with it, but for one on its way out of memory.
fn waits_for_disk(path: &Path, doing: Doing<'_>) -> bool {
    match doing {
        Doing::Create => path.extension().is_none_or(|e| e != "part"),
        Doing::Sync | Doing::SyncFolder | Doing::Remove => true,
        Doing::Begin | Doing::Append(_) | Doing::Truncate(_) | Doing::Rename(_) => false,
    }
}

impl Log {
    /// Take the room that `op` on the file at `path` needs, if it is a piece on its way out of memory; one taken away gives it back.
    fn take_room(&mut self, path: &Path, op: &FileOp) -> Result<()> {
        if path.extension().is_none_or(|e| e != "part") {
            return Ok(());
        }
        match op {
            FileOp::Append(bytes) => {
                let len = bytes.len() as u64;
                if let Some(room) = &mut self.room {
                    *room = room.checked_sub(len).ok_or_else(|| Error::other("no room on the disk"))?;
                }
                *self.parts.entry(path.to_path_buf()).or_default() += len;
            }
            FileOp::Remove => {
                let taken = self.parts.remove(path).unwrap_or(0);
                self.room = self.room.map(|room| room + taken);
            }
            FileOp::Rename(_) => _ = self.parts.remove(path),
            FileOp::Create | FileOp::Begin | FileOp::Truncate(_) | FileOp::Sync | FileOp::SyncFolder => {}
        }
        Ok(())
    }
}

impl OpLog {
    /// Keep a log of the operations on the files under `root`, a folder with none yet.
    pub fn of(root: &Path) -> Self {
        let log = Arc::new(Kept::default());
        let mut logs = LOGS.lock().unwrap_or_else(PoisonError::into_inner);
        logs.retain(|(_, log)| log.strong_count() > 0);
        logs.push((root.to_path_buf(), Arc::downgrade(&log)));
        KEPT.store(true, Ordering::Release);
        Self { root: root.to_path_buf(), log }
    }

    /// Operations so far.
    pub fn len(&self) -> usize {
        self.held().ops.len()
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// Operation `at` and each after it fails, and is not done.
    pub fn fail_from(&self, at: usize) {
        self.held().fails_from = Some(at);
    }

    /// Whether each delete from now on fails, as of a file that another program holds open on Windows.
    pub fn refuse_deletes(&self, refuse: bool) {
        self.held().refuses_deletes = refuse;
    }

    /// Each sync of the file at `path` fails from now on.
    pub fn refuse_syncs_of(&self, path: &Path) {
        self.held().refuses_syncs = Some(path.to_path_buf());
    }

    /// The disk has room for `bytes` of pieces that move from memory to files from now on; None for no bound. One that is refused gives
    /// back what it took.
    pub fn give_room(&self, bytes: Option<u64>) {
        self.held().room = bytes;
    }

    /// Operation `at`: the file's place under the root, and what was done; None past the last.
    pub fn op(&self, at: usize) -> Option<(PathBuf, FileOp)> {
        let log = self.held();
        let (path, op) = log.ops.get(at)?;
        Some((path.strip_prefix(&self.root).ok()?.to_path_buf(), op.clone()))
    }

    /// The operations that wait for the disk, of those from `from` on, which the calling thread did.
    pub fn waits_of_this_thread(&self, from: usize) -> Vec<(PathBuf, FileOp)> {
        let me = std::thread::current().id();
        let log = self.held();
        let mine = log.ops.iter().zip(&log.threads).skip(from).filter(|(_, by)| **by == me).map(|(op, _)| op);
        let waits = |(path, op): &&(PathBuf, FileOp)| match op {
            FileOp::Create => waits_for_disk(path, Doing::Create),
            FileOp::Sync | FileOp::SyncFolder | FileOp::Remove => true,
            FileOp::Begin | FileOp::Append(_) | FileOp::Truncate(_) | FileOp::Rename(_) => false,
        };
        mine.filter(waits).cloned().collect()
    }

    /// Have each sync, each new file and each delete wait from now on, until what this gives is dropped.
    pub fn hold_disk(&self) -> HeldDisk {
        self.held().is_held = true;
        HeldDisk(Arc::clone(&self.log))
    }

    /// Operations that wait for a held disk now.
    pub fn waiting(&self) -> usize {
        self.held().waiting
    }

    /// Write the files as a stop after the first `count` operations leaves them, to the new folder `to`.
    pub fn stop_after(&self, count: usize, loses: Loses, to: &Path) -> Result<()> {
        let ops: Vec<_> = self.held().ops.iter().take(count).cloned().collect();
        let mut files: BTreeMap<&Path, File<'_>> = BTreeMap::new();
        let mut deleted: BTreeSet<&Path> = BTreeSet::new();
        for (path, op) in &ops {
            if *op == FileOp::Create {
                // the name of a new file is synced with it
                files.insert(path, File::default());
                deleted.clear();
                continue;
            }
            if *op == FileOp::Begin {
                files.insert(path, File { is_unnamed: true, ..File::default() });
                continue;
            }
            if *op == FileOp::SyncFolder {
                for (_, file) in files.iter_mut().filter(|(at, _)| at.parent() == Some(path)) {
                    file.before = None;
                    file.is_unnamed = false;
                }
                deleted.retain(|at| at.parent() != Some(path));
                continue;
            }
            if let FileOp::Rename(to) = op {
                let file = files.remove(path.as_path()).ok_or_else(|| Error::other("a file never made is renamed"))?;
                files.insert(to, File { before: Some(path), ..file });
                continue;
            }
            let file = files.get_mut(path.as_path()).ok_or_else(|| Error::other("an operation on a file never made"))?;
            match op {
                FileOp::Create | FileOp::Begin | FileOp::Rename(_) | FileOp::SyncFolder => {}
                FileOp::Append(bytes) => file.bytes.extend_from_slice(bytes),
                FileOp::Truncate(len) => file.bytes.truncate(usize::try_from(*len).map_err(Error::other)?),
                FileOp::Sync => file.synced = file.bytes.len(),
                FileOp::Remove => {
                    file.is_gone = true;
                    deleted.insert(path);
                }
            }
        }
        let is_unsynced =
            |(path, f): &(&&Path, &File<'_>)| path.parent() != Some(&self.root) && !f.is_gone && (f.is_unnamed || f.synced < f.bytes.len());
        let oldest = files.iter().find(is_unsynced).map(|(path, _)| *path);
        for (path, file) in files {
            let loses = match loses {
                Loses::OldestUnsynced if oldest == Some(path) => Loses::Unsynced,
                Loses::OldestUnsynced => Loses::Nothing,
                loses => loses,
            };
            if file.is_unnamed && loses != Loses::Nothing {
                continue;
            }
            let is_back = loses == Loses::UnsyncedAndDeletes && deleted.contains(path);
            let len = match (loses, file.synced) {
                (Loses::Nothing, _) => file.bytes.len(),
                _ => file.synced.min(file.bytes.len()),
            };
            if file.is_gone && !is_back {
                continue;
            }
            let path = file.before.filter(|_| loses != Loses::Nothing).unwrap_or(path);
            let copy = to.join(path.strip_prefix(&self.root).map_err(Error::other)?);
            copy.parent().map_or(Ok(()), std::fs::create_dir_all)?;
            std::fs::write(&copy, file.bytes.get(..len).unwrap_or_default())?;
        }
        Ok(())
    }

    fn held(&self) -> std::sync::MutexGuard<'_, Log> {
        self.log.log.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

#[derive(Default)]
struct File<'a> {
    bytes: Vec<u8>,
    /// Bytes as of its last sync
    synced: usize,
    is_gone: bool,
    /// Its folder was not synced since it was made
    is_unnamed: bool,
    /// The name the disk has for it, until its folder is synced
    before: Option<&'a Path>,
}
