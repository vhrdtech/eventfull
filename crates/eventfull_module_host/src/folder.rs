//! The private folder of a started module: made, held by its app, and removed whatever the module made of it.

use std::fs::{self, File, OpenOptions, TryLockError};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};
use std::{io, thread};

use exact_units::Bytes;

use crate::shape_file::open_plain;

/// How the name of every private folder starts.
const PREFIX: &str = "module-";
/// The file in a private folder that its app holds locked for as long as it needs the folder. The system lets go of it
/// when the app ends, however it ends.
const LOCK: &str = "lock";
/// How many new folders are tried. One is lost only to a [clear_work] of the same moment, or to a lasting refusal.
const MAKE_TRIES: usize = 16;
/// How long a removal that failed is tried again: Windows keeps the files of a process for a moment after its end.
const RETRY_MAX: Duration = Duration::from_secs(1);
/// The time between two such tries.
const TRY_AGAIN: Duration = Duration::from_millis(5);
/// How long one folder is emptied. A program that still writes in it could go on for ever.
const EMPTY_MAX: Duration = Duration::from_secs(60);
/// How many entries of the work folder may be unreadable before the rest is left: a broken disk could give errors for ever.
const UNREAD_MAX: usize = 16;
/// The files and folders of a module that are counted. More take the host too long.
const ENTRIES_MAX: usize = 100_000;
/// How deep a module may nest folders. Each level holds one folder open while it is counted.
const DEPTH_MAX: usize = 32;
/// What an entry takes at least: a small or empty file has its place on the disk too.
const ENTRY_MIN: u64 = 4096;

/// Removes the private folders in `work` ([Starter::work](crate::Starter::work)) whose app ended without a word, and
/// gives how many are gone. An app calls it once at its start, before its first module.
///
/// Folders that a running app holds stay, those of other apps too, and so does everything else in `work`.
///
/// Never call it on the thread of a window: it waits for the disk, up to a minute for each folder that is left.
///
/// The app holds the folder, not the module. A module that outlived its app, which
/// [OpenPart::OutlivesApp](crate::OpenPart::OutlivesApp) names, loses its folder here while it still runs: it is not ended,
/// and its files go. On Windows a program ends with its app, and the system keeps the file of one that runs.
///
/// # Errors
///
/// `work` can't be read, or a folder in it can't be read or removed. The others are removed all the same, and the first
/// error is given. After many unreadable entries the rest is left.
pub fn clear_work(work: &Path) -> io::Result<usize> {
    clear_all(fs::read_dir(work)?)
}

/// Removes the private folders among `entries` that no app holds.
fn clear_all(entries: impl Iterator<Item = io::Result<fs::DirEntry>>) -> io::Result<usize> {
    let (mut cleared, mut unread, mut failed) = (0, 0, None);
    for entry in entries {
        let error = match entry.map(|entry| clear_entry(&entry)) {
            Ok(Ok(true)) => {
                cleared += 1;
                continue;
            }
            Ok(Ok(false)) => continue,
            Ok(Err(error)) => error,
            Err(error) => {
                unread += 1;
                error
            }
        };
        failed = failed.or(Some(error));
        if unread >= UNREAD_MAX {
            break;
        }
    }
    failed.map_or(Ok(cleared), Err)
}

/// Removes `entry` of a work folder if it is a private folder that no app holds. Whether it did.
fn clear_entry(entry: &fs::DirEntry) -> io::Result<bool> {
    let ours = entry.file_name().as_encoded_bytes().starts_with(PREFIX.as_bytes()) && entry.file_type()?.is_dir();
    if ours { clear(&entry.path()) } else { Ok(false) }
}

/// Removes the private folder at `path` if no app holds it. Whether it did.
fn clear(path: &Path) -> io::Result<bool> {
    let lock = match open_plain(&path.join(LOCK)) {
        Ok(lock) => lock,
        // made or removed only in part, so it is empty. One that is not is no folder of ours, and the system keeps it.
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(fs::remove_dir(path).is_ok()),
        Err(error) => return Err(error),
    };
    match lock.try_lock() {
        Ok(()) => remove(path, lock).map(|()| true),
        Err(TryLockError::WouldBlock) => Ok(false),
        Err(TryLockError::Error(error)) => Err(error),
    }
}

/// A new folder that only this person can open. It goes when this drops. What the system refuses to remove then stays
/// until the next [clear_work].
pub(crate) struct PrivateFolder {
    path: PathBuf,
    /// `None` only once it drops.
    lock: Option<File>,
}

impl PrivateFolder {
    /// Makes one in `work`.
    pub(crate) fn make(work: &Path) -> io::Result<Self> {
        Self::make_with(work, take)
    }

    /// [Self::make], where `take` gives the held lock file of a new folder, or `None` when a [clear_work] came first.
    fn make_with(work: &Path, take: impl Fn(&Path) -> io::Result<Option<File>>) -> io::Result<Self> {
        let work = std::path::absolute(work)?;
        let mut refused = None;
        for _ in 0..MAKE_TRIES {
            // a work folder that forbids new folders is told here, at once
            let path = make_empty(&work)?;
            match take(&path) {
                Ok(Some(lock)) => return Ok(Self { path, lock: Some(lock) }),
                Ok(None) => {}
                // Windows refuses access to what is just being deleted, so a clear_work may have come first
                Err(error) if error.kind() == io::ErrorKind::PermissionDenied => {
                    refused = Some(error);
                    // if it is still there it stays until the next clear_work
                    drop(fs::remove_dir(&path));
                    thread::sleep(TRY_AGAIN);
                }
                Err(error) => return Err(error),
            }
        }
        Err(refused.unwrap_or_else(|| io::Error::other("every new folder was cleared away at once")))
    }

    /// Where it is, from the root.
    pub(crate) fn path(&self) -> &Path {
        &self.path
    }
}

impl Drop for PrivateFolder {
    fn drop(&mut self) {
        if let Some(lock) = self.lock.take() {
            drop(remove(&self.path, lock));
        }
    }
}

/// What the files of a module take.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Taken {
    /// No more than they may.
    Within,
    /// More.
    TooMuch,
}

/// Whether all that is in `folder` takes more than `max`. An entry counts with its length or its blocks, whichever is more, and
/// with [ENTRY_MIN] at least. A link counts itself, never what it leads to.
///
/// On Linux a confined module can't remove or move a file, so nothing hides from this. Elsewhere it can: a file moved while the
/// folder is read may be missed, and so is a removed one that is still open.
///
/// # Errors
///
/// A folder can't be read. Or there are more than [ENTRIES_MAX] entries or [DEPTH_MAX] levels, always as
/// [QuotaExceeded](io::ErrorKind::QuotaExceeded): what comes after them was not counted, and no later count gets further.
pub(crate) fn taken(folder: &Path, max: Bytes<u64>) -> io::Result<Taken> {
    let (mut sum, mut count) = (0_u64, 0_usize);
    let mut open = vec![fs::read_dir(folder)?];
    while let Some(entries) = open.last_mut() {
        let Some(entry) = entries.next() else {
            open.pop();
            continue;
        };
        count += 1;
        if count > ENTRIES_MAX {
            return Err(io::Error::new(io::ErrorKind::QuotaExceeded, "too many files"));
        }
        let path = entry?.path();
        // of the entry itself: Windows keeps an old length in the folder while a file is open
        let about = match fs::symlink_metadata(&path) {
            // removed meanwhile
            Err(error) if error.kind() == io::ErrorKind::NotFound => continue,
            about => about?,
        };
        sum = sum.saturating_add(size(&about));
        if sum > max.get() {
            return Ok(Taken::TooMuch);
        }
        if about.is_dir() {
            if open.len() >= DEPTH_MAX {
                return Err(io::Error::new(io::ErrorKind::QuotaExceeded, "too deep folders"));
            }
            match fs::read_dir(&path) {
                Err(error) if error.kind() == io::ErrorKind::NotFound => {}
                inner => open.push(inner?),
            }
        }
    }
    Ok(Taken::Within)
}

/// What an entry takes on the disk, or may come to take.
fn size(about: &fs::Metadata) -> u64 {
    /// The unit of the count of blocks, whatever the file system uses.
    #[cfg(unix)]
    const BLOCK: u64 = 512;
    #[cfg(unix)]
    let blocks = std::os::unix::fs::MetadataExt::blocks(about).saturating_mul(BLOCK);
    #[cfg(not(unix))]
    let blocks = 0;
    about.len().max(blocks).max(ENTRY_MIN)
}

/// A new empty folder in `work`.
fn make_empty(work: &Path) -> io::Result<PathBuf> {
    let mut folder = tempfile::Builder::new();
    folder.prefix(PREFIX);
    #[cfg(unix)]
    folder.permissions(<fs::Permissions as std::os::unix::fs::PermissionsExt>::from_mode(0o700));
    Ok(folder.tempdir_in(work)?.keep())
}

/// The held lock file of the new folder at `path`. `None`: a [clear_work] came first.
fn take(path: &Path) -> io::Result<Option<File>> {
    match make_lock(path)? {
        Some(lock) => hold(path, lock),
        None => Ok(None),
    }
}

/// The lock file of the new folder at `path`, not locked yet. `None`: a [clear_work] took the folder for a leftover.
fn make_lock(path: &Path) -> io::Result<Option<File>> {
    match OpenOptions::new().write(true).create_new(true).open(path.join(LOCK)) {
        Ok(lock) => Ok(Some(lock)),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error),
    }
}

/// `lock` once it is locked and the folder at `path` is surely this app's. `None`: a [clear_work] came first.
fn hold(path: &Path, lock: File) -> io::Result<Option<File>> {
    match lock.try_lock() {
        // whoever clears a folder holds its lock until the file is gone, so a file still there was never taken
        Ok(()) => Ok(path.join(LOCK).try_exists()?.then_some(lock)),
        Err(TryLockError::WouldBlock) => Ok(None),
        Err(TryLockError::Error(error)) => Err(error),
    }
}

/// Removes the private folder at `path`, held through `lock`. The lock file goes last: whatever stops the removal, the
/// next [clear_work] finds it.
fn remove(path: &Path, mut lock: File) -> io::Result<()> {
    let start = Instant::now();
    loop {
        let error = match empty(path, start + EMPTY_MAX) {
            Ok(()) => match remove_emptied(path, lock)? {
                Removal::Done => return Ok(()),
                Removal::Refused { error, lock: again } => {
                    lock = again;
                    error
                }
            },
            Err(error) => error,
        };
        if error.kind() == io::ErrorKind::NotFound && !path.exists() {
            return Ok(());
        }
        if start.elapsed() >= RETRY_MAX {
            return Err(error);
        }
        thread::sleep(TRY_AGAIN);
    }
}

/// How the removal of an emptied private folder came out.
#[derive(Debug)]
enum Removal {
    /// The folder is gone, or another [clear_work] took it.
    Done,
    /// The folder stays, held again through the new `lock`.
    Refused { error: io::Error, lock: File },
}

/// Removes the emptied private folder at `path` with its lock file, held through `lock`.
fn remove_emptied(path: &Path, lock: File) -> io::Result<Removal> {
    fs::remove_file(path.join(LOCK))?;
    let removed = fs::remove_dir(path);
    drop(lock);
    // where a file goes only once it is closed, the folder was not empty before
    let Err(error) = removed.or_else(|_| fs::remove_dir(path)) else {
        return Ok(Removal::Done);
    };
    // a program that lives on put something in it meanwhile. Without a lock file no clear_work would take it for ours.
    Ok(take(path)?.map_or(Removal::Done, |lock| Removal::Refused { error, lock }))
}

/// Removes everything but the lock file from the folder at `path`. The standard library's removal keeps a list of the
/// folders it is in, does not call itself, and follows no link.
#[cfg(windows)]
fn empty(path: &Path, _until: Instant) -> io::Result<()> {
    for entry in fs::read_dir(path)? {
        let entry = entry?;
        if entry.file_type()?.is_dir() {
            fs::remove_dir_all(entry.path())?;
        } else if entry.file_name() != LOCK {
            fs::remove_file(entry.path())?;
        }
    }
    Ok(())
}

/// Removes everything but the lock file from the folder at `path`, and gives up at `until`.
///
/// The standard library's removal calls itself for each folder in a folder and keeps each one open, so a module that
/// makes a very deep nest could use up the app's stack or its open files. This one never goes deeper than one folder.
#[cfg(unix)]
fn empty(path: &Path, until: Instant) -> io::Result<()> {
    let top = rustix::fs::open(path, FOLDER, rustix::fs::Mode::empty())?;
    let mut emptying = Emptying { top, until, steps: 0 };
    loop {
        let before = emptying.steps;
        match emptying.pass()? {
            Pass::Empty => return Ok(()),
            // a system may leave out names while others go, so it is read again for as long as something went
            Pass::Tried(_) if emptying.steps > before => {}
            Pass::Tried(failed) => return Err(failed.unwrap_or_else(|| io::ErrorKind::DirectoryNotEmpty.into())),
        }
    }
}

/// How a folder is opened: never through a link.
#[cfg(unix)]
const FOLDER: rustix::fs::OFlags = rustix::fs::OFlags::RDONLY
    .union(rustix::fs::OFlags::DIRECTORY)
    .union(rustix::fs::OFlags::NOFOLLOW)
    .union(rustix::fs::OFlags::CLOEXEC);

/// A private folder while it is emptied. Everything is named from an open folder, so a link put in the place of a folder
/// leads nowhere.
#[cfg(unix)]
struct Emptying {
    top: rustix::fd::OwnedFd,
    until: Instant,
    /// What was removed or moved so far.
    steps: u64,
}

/// What one reading of the private folder came to.
#[cfg(unix)]
enum Pass {
    /// There was nothing left but the lock file.
    Empty,
    /// Something was there. With the first error.
    Tried(Option<io::Error>),
}

#[cfg(unix)]
impl Emptying {
    /// Tries once to remove everything in the private folder.
    fn pass(&mut self) -> io::Result<Pass> {
        let mut pass = Pass::Empty;
        for entry in rustix::fs::Dir::read_from(&self.top)? {
            let entry = entry?;
            let name = entry.file_name();
            if is_self_or_parent(name) || name.to_bytes() == LOCK.as_bytes() {
                continue;
            }
            self.check_time()?;
            let failed = self.remove(name).err();
            pass = match pass {
                Pass::Empty => Pass::Tried(failed),
                Pass::Tried(first) => Pass::Tried(first.or(failed)),
            };
        }
        Ok(pass)
    }

    /// Removes `name` from the private folder. The folders in a folder are moved up beside it first, for a later pass.
    fn remove(&mut self, name: &std::ffi::CStr) -> io::Result<()> {
        use rustix::fs::{AtFlags, Dir, Mode, fchmod, openat, unlinkat};

        if unlink(&self.top, name)? {
            self.steps += 1;
            return Ok(());
        }
        let open = || openat(&self.top, name, FOLDER, Mode::empty());
        let folder = match open() {
            Err(rustix::io::Errno::ACCESS) => {
                give_access(&self.top, name)?;
                open()?
            }
            opened => opened?,
        };
        fchmod(&folder, Mode::RWXU)?;
        for entry in Dir::read_from(&folder)? {
            let entry = entry?;
            if is_self_or_parent(entry.file_name()) {
                continue;
            }
            self.check_time()?;
            if !unlink(&folder, entry.file_name())? {
                self.move_up(&folder, entry.file_name())?;
            }
            self.steps += 1;
        }
        unlinkat(&self.top, name, AtFlags::REMOVEDIR)?;
        self.steps += 1;
        Ok(())
    }

    /// Moves the folder `name` in `folder` into the private folder, under a new name.
    fn move_up(&self, folder: &rustix::fd::OwnedFd, name: &std::ffi::CStr) -> io::Result<()> {
        // counts on with every step, so no two are the same
        let new = format!("up-{}", self.steps);
        let rename = || rustix::fs::renameat(folder, name, &self.top, new.as_str());
        match rename() {
            // a folder changes when its parent does, so its own rights count
            Err(rustix::io::Errno::ACCESS) => {
                give_access(folder, name)?;
                Ok(rename()?)
            }
            renamed => Ok(renamed?),
        }
    }

    fn check_time(&self) -> io::Result<()> {
        if Instant::now() < self.until {
            Ok(())
        } else {
            Err(io::Error::new(io::ErrorKind::TimedOut, "the folder of a module was not emptied in time"))
        }
    }
}

/// Whether `name` is one of the two every folder lists for itself and its parent.
#[cfg(unix)]
fn is_self_or_parent(name: &std::ffi::CStr) -> bool {
    matches!(name.to_bytes(), b"." | b"..")
}

/// Removes `name` from `folder` unless it is a folder. Whether it is gone. A link goes, never what it leads to.
#[cfg(unix)]
fn unlink(folder: &rustix::fd::OwnedFd, name: &std::ffi::CStr) -> io::Result<bool> {
    use rustix::io::Errno;

    match rustix::fs::unlinkat(folder, name, rustix::fs::AtFlags::empty()) {
        Ok(()) => Ok(true),
        // Linux says the first for a folder, macOS the second
        Err(Errno::ISDIR | Errno::PERM) => Ok(false),
        Err(error) => Err(error.into()),
    }
}

/// Lets this person read and change the folder `name` in `folder`, which a module may have forbidden. Never through a
/// link: Linux has no such call in every version, so there the folder is opened by its place alone and changed through
/// that.
#[cfg(target_os = "linux")]
fn give_access(folder: &rustix::fd::OwnedFd, name: &std::ffi::CStr) -> io::Result<()> {
    use std::os::fd::AsRawFd;
    use std::os::unix::fs::PermissionsExt;

    let place = rustix::fs::openat(folder, name, FOLDER.union(rustix::fs::OFlags::PATH), rustix::fs::Mode::empty())?;
    fs::set_permissions(format!("/proc/self/fd/{}", place.as_raw_fd()), fs::Permissions::from_mode(0o700))
}

/// Lets this person read and change the folder `name` in `folder`, which a module may have forbidden. Never through a
/// link. Untested on macOS.
#[cfg(all(unix, not(target_os = "linux")))]
fn give_access(folder: &rustix::fd::OwnedFd, name: &std::ffi::CStr) -> io::Result<()> {
    use rustix::fs::{AtFlags, Mode, chmodat};

    Ok(chmodat(folder, name, Mode::RWXU, AtFlags::SYMLINK_NOFOLLOW)?)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn work() -> tempfile::TempDir {
        tempfile::tempdir().expect("a work folder")
    }

    /// A folder as an app that was killed leaves it: with its lock file, which nobody holds.
    fn leftover(work: &Path) -> PathBuf {
        let path = make_empty(work).expect("a folder");
        make_lock(&path).expect("a lock file").expect("nobody clears");
        fs::create_dir(path.join("work")).expect("a folder in it");
        fs::write(path.join("work/file"), "left").expect("a file in it");
        path
    }

    #[test]
    fn a_dropped_folder_is_gone() {
        let work = work();
        let folder = PrivateFolder::make(work.path()).expect("a folder");
        let path = folder.path().to_owned();
        fs::write(path.join("file"), "some").expect("a file in it");
        drop(folder);
        assert!(!path.exists());
    }

    #[test]
    fn only_folders_nobody_holds_are_cleared() {
        let work = work();
        let held = PrivateFolder::make(work.path()).expect("a folder");
        let left = leftover(work.path());
        assert_eq!(clear_work(work.path()).expect("cleared"), 1);
        assert!(!left.exists());
        assert!(held.path().join(LOCK).exists());
        assert_eq!(clear_work(work.path()).expect("cleared"), 0);
    }

    #[test]
    fn an_unreadable_entry_does_not_keep_the_others() {
        let work = work();
        let left = leftover(work.path());
        let unreadable = || Err(io::Error::other("a broken entry"));
        let entries = fs::read_dir(work.path()).expect("the work folder");
        let error = clear_all([unreadable()].into_iter().chain(entries)).expect_err("the first error");
        assert_eq!(error.to_string(), "a broken entry");
        assert!(!left.exists());
        // and errors without end do not keep it for ever
        clear_all(std::iter::repeat_with(unreadable)).expect_err("it gives up");
    }

    #[test]
    fn a_file_added_during_the_removal_leaves_a_folder_that_is_cleared_later() {
        let work = work();
        let path = make_empty(work.path()).expect("a folder");
        let lock = make_lock(&path).expect("a lock file").expect("nobody clears");
        let lock = hold(&path, lock).expect("no error").expect("nobody clears");
        // as if a program added it after the folder was emptied
        fs::write(path.join("late"), "added").expect("a file in it");
        let Removal::Refused { lock, .. } = remove_emptied(&path, lock).expect("no error") else {
            panic!("the folder is not empty")
        };
        assert!(path.join(LOCK).exists());
        assert_eq!(clear_work(work.path()).expect("cleared"), 0, "it is still held");
        drop(lock);
        assert_eq!(clear_work(work.path()).expect("cleared"), 1);
        assert!(!path.exists());
    }

    #[test]
    fn what_is_no_private_folder_is_not_cleared() {
        let work = work();
        // named alike, and yet somebody else's: it has files and no lock file
        let kept = [work.path().join("module-notes"), work.path().join("other")];
        for folder in &kept {
            fs::create_dir(folder).expect("a folder");
            fs::write(folder.join("file"), "kept").expect("a file in it");
        }
        fs::write(work.path().join("module-file"), "kept").expect("a file");
        assert_eq!(clear_work(work.path()).expect("cleared"), 0);
        assert!(kept.iter().all(|folder| folder.join("file").exists()));
        assert!(work.path().join("module-file").exists());
    }

    #[test]
    fn a_folder_cleared_before_its_lock_file_is_made_is_not_used() {
        let work = work();
        let path = make_empty(work.path()).expect("a folder");
        assert_eq!(clear_work(work.path()).expect("cleared"), 1);
        assert!(make_lock(&path).expect("no error").is_none());
    }

    #[test]
    fn a_folder_cleared_before_its_lock_is_taken_is_not_used() {
        let work = work();
        let path = make_empty(work.path()).expect("a folder");
        let lock = make_lock(&path).expect("a lock file").expect("nobody clears");
        assert_eq!(clear_work(work.path()).expect("cleared"), 1);
        assert!(hold(&path, lock).expect("no error").is_none());
    }

    #[test]
    fn a_folder_refused_while_it_is_deleted_is_replaced_by_a_new_one() {
        let work = work();
        let first = std::cell::Cell::new(true);
        // as Windows answers while a clear_work deletes the folder
        let refused_once = |path: &Path| {
            if first.replace(false) {
                Err(io::ErrorKind::PermissionDenied.into())
            } else {
                take(path)
            }
        };
        let folder = PrivateFolder::make_with(work.path(), refused_once).expect("a folder");
        assert!(folder.path().join(LOCK).exists());
        drop(folder);
        assert_eq!(fs::read_dir(work.path()).expect("the work folder").count(), 0);
    }

    #[test]
    fn a_lasting_refusal_is_told() {
        let work = work();
        let tries = std::cell::Cell::new(0);
        let refused = |_: &Path| {
            tries.set(tries.get() + 1);
            Err(io::ErrorKind::PermissionDenied.into())
        };
        let error = PrivateFolder::make_with(work.path(), refused).err().expect("no folder");
        assert_eq!((error.kind(), tries.get()), (io::ErrorKind::PermissionDenied, MAKE_TRIES));
        assert_eq!(fs::read_dir(work.path()).expect("the work folder").count(), 0);
    }

    #[test]
    fn a_folder_being_cleared_is_not_used() {
        let work = work();
        let path = make_empty(work.path()).expect("a folder");
        let lock = make_lock(&path).expect("a lock file").expect("nobody clears");
        let clearing = open_plain(&path.join(LOCK)).expect("the lock file");
        clearing.try_lock().expect("nobody holds it");
        assert!(hold(&path, lock).expect("no error").is_none());
    }

    #[test]
    fn a_folder_that_was_given_is_never_cleared_meanwhile() {
        const FOLDERS: usize = 200;
        let work = work();
        let made = std::sync::atomic::AtomicBool::new(false);
        thread::scope(|scope| {
            scope.spawn(|| {
                while !made.load(std::sync::atomic::Ordering::SeqCst) {
                    clear_work(work.path()).expect("cleared");
                }
            });
            // told on every way out, or the other thread would never end
            let folders: Vec<_> = (0..FOLDERS).map(|_| PrivateFolder::make(work.path())).collect();
            made.store(true, std::sync::atomic::Ordering::SeqCst);
            for folder in folders {
                assert!(folder.expect("a folder").path().join(LOCK).exists());
            }
        });
    }

    #[cfg(unix)]
    #[test]
    fn a_very_deep_nest_is_removed() {
        use rustix::fs::{Mode, mkdirat, openat};

        const DEPTH: usize = 5_000;
        // more folders than a program may usually have open at once, 1024
        const LEAST: usize = 1_100;
        let work = work();
        let folder = PrivateFolder::make(work.path()).expect("a folder");
        let path = folder.path().to_owned();
        let mut at = rustix::fs::open(&path, FOLDER, Mode::empty()).expect("the folder");
        let mut depth = 0;
        while depth < DEPTH {
            match mkdirat(&at, "d", Mode::RWXU) {
                Ok(()) => {}
                // the files of a container limit the whole path, which a short name keeps long enough
                Err(rustix::io::Errno::NAMETOOLONG) => break,
                Err(error) => panic!("a folder at {depth}: {error}"),
            }
            at = openat(&at, "d", FOLDER, Mode::empty()).expect("the new folder");
            depth += 1;
        }
        assert!(depth >= LEAST, "only {depth} deep");
        drop(at);
        drop(folder);
        assert!(!path.exists());
    }

    #[cfg(unix)]
    #[test]
    fn a_link_goes_and_what_it_leads_to_stays() {
        let (work, other) = (work(), work());
        fs::write(other.path().join("file"), "kept").expect("a file elsewhere");
        let folder = PrivateFolder::make(work.path()).expect("a folder");
        let path = folder.path().to_owned();
        fs::create_dir(path.join("work")).expect("a folder in it");
        for link in ["link", "work/link"] {
            std::os::unix::fs::symlink(other.path(), path.join(link)).expect("a link");
        }
        drop(folder);
        assert!(!path.exists());
        assert!(other.path().join("file").exists());
    }

    #[cfg(unix)]
    #[test]
    fn folders_that_forbid_everything_are_removed() {
        use std::os::unix::fs::PermissionsExt;

        let work = work();
        let folder = PrivateFolder::make(work.path()).expect("a folder");
        let path = folder.path().to_owned();
        fs::create_dir_all(path.join("work/inner/last")).expect("folders in it");
        for closed in ["work/inner/last", "work/inner", "work"] {
            fs::set_permissions(path.join(closed), fs::Permissions::from_mode(0o0)).expect("closed");
        }
        drop(folder);
        assert!(!path.exists());
    }

    #[test]
    fn small_files_count_with_their_place_on_the_disk() {
        let work = work();
        for n in 0..4 {
            fs::write(work.path().join(n.to_string()), "").expect("an empty file");
        }
        let entries = |count| Bytes::new(count * ENTRY_MIN);
        assert_eq!(taken(work.path(), entries(4)).expect("counted"), Taken::Within);
        assert_eq!(taken(work.path(), entries(3)).expect("counted"), Taken::TooMuch);
        assert_eq!(taken(&work.path().join("none"), entries(4)).expect_err("no folder").kind(), io::ErrorKind::NotFound);
    }

    #[test]
    fn a_file_in_a_folder_counts_and_one_with_holes_with_its_length() {
        const LEN: u64 = 1 << 20;
        let work = work();
        fs::create_dir_all(work.path().join("a/b")).expect("folders");
        // held open, as a module holds the file it writes
        let file = File::create(work.path().join("a/b/holes")).expect("a file");
        file.set_len(LEN).expect("a long file");
        assert_eq!(taken(work.path(), Bytes::new(LEN)).expect("counted"), Taken::TooMuch, "the folders count too");
        assert_eq!(taken(work.path(), Bytes::new(LEN + 16 * ENTRY_MIN)).expect("counted"), Taken::Within);
    }

    #[test]
    fn folders_too_deep_are_not_counted() {
        let work = work();
        let nest = |depth| (0..depth).fold(work.path().to_owned(), |path, _| path.join("d"));
        fs::create_dir_all(nest(DEPTH_MAX - 1)).expect("folders");
        assert_eq!(taken(work.path(), Bytes::new(u64::MAX)).expect("counted"), Taken::Within);
        fs::create_dir_all(nest(DEPTH_MAX)).expect("folders");
        let error = taken(work.path(), Bytes::new(u64::MAX)).expect_err("too deep");
        assert_eq!(error.kind(), io::ErrorKind::QuotaExceeded);
    }

    #[cfg(unix)]
    #[test]
    fn a_link_to_a_big_file_counts_only_itself() {
        let (work, other) = (work(), work());
        let big = File::create(other.path().join("big")).expect("a file elsewhere");
        big.set_len(1 << 30).expect("a long file");
        std::os::unix::fs::symlink(other.path().join("big"), work.path().join("file")).expect("a link");
        std::os::unix::fs::symlink(other.path(), work.path().join("folder")).expect("a link");
        assert_eq!(taken(work.path(), Bytes::new(2 * ENTRY_MIN)).expect("counted"), Taken::Within);
    }
}
