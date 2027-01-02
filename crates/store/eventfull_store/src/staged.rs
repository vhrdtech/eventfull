//! What an open to write changes in a project's files, held until nothing can refuse the open any more (CORE-273).
//!
//! ww_tape's resume writes before the store knows what the file holds: it cuts a torn end off, and behind an older end that
//! was lost it places the index by which a reader finds what follows. The entries are read after that, since they read
//! through that index, and some projects are refused for what they say. So the resume writes into a [Staging]: each file it
//! opens stays as it is, and what would be cut off it or appended to it is kept in memory. The open reads the files as they
//! would be through [Staging::files].
//!
//! [Staging::settle] then makes the changes, in the order of the pieces, and from then on the writer writes the files
//! themselves. An open that is refused drops the staging, and with it the locks of the files: no byte of any was touched.
//!
//! Held are a cut, an index, and where a folder goes on in a new piece the project's state, which the model holds already.

use std::collections::BTreeMap;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, MutexGuard};
use std::time::{Duration, SystemTime};

use ww_tape::ByteSource;
use ww_tape::sink::{TapeSink, check_base};
use ww_tape_fs::follow::{FollowError, FollowFrom, FollowOptions};
#[cfg(any(unix, windows))]
use ww_tape_fs::mapped::MapError;
use ww_tape_fs::{FileSink, FileSource, FsError};

#[cfg(any(unix, windows))]
use crate::files::MapTape;
use crate::files::{FileId, FileKind, FileStat, FileSystem, FollowChain, Listing, StoreFile, StoreFiles, Volume};
use crate::marks::Marks;
use crate::sink::{Doing, noted_file};
use crate::sync::Mutex;

/// The number of the next [Staging]'s files ([Volume::Other]), counted down from the largest: other implementations count up.
static NEXT_NUMBER: AtomicU64 = AtomicU64::new(u64::MAX);

/// The files an open to write would change, by their keys in the piece store. Clones are the same.
#[derive(Debug, Clone)]
pub(crate) struct Staging(Arc<Files>);

#[derive(Debug)]
struct Files {
    number: u64,
    marks: Marks,
    /// None once the changes are made
    staged: Mutex<Option<BTreeMap<u64, Arc<StagedFile>>>>,
}

/// One file of a [Staging].
pub(crate) struct StagedFile {
    path: PathBuf,
    /// Its number in the staging
    key: u64,
    /// What the files of the staging are numbered by
    number: u64,
    bytes: Mutex<Staged>,
}

impl core::fmt::Debug for StagedFile {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("StagedFile").field("path", &self.path).finish_non_exhaustive()
    }
}

/// The bytes of a [StagedFile]: those kept of the file, then those appended.
struct Staged {
    /// The file, locked; None for one not made yet, and once a writer took it back
    sink: Option<FileSink>,
    /// Whether it holds pieces back to back ([TapeSink::holds_pieces])
    pieces: bool,
    /// The changes are made: the sink is the file's writer's
    is_settled: bool,
    is_cut: bool,
    is_synced: bool,
    kept: u64,
    added: Vec<u8>,
    /// How often it changed: a reader keeps an index of it for the bytes it was read from
    changes: u32,
}

impl Staged {
    fn len(&self) -> u64 {
        self.kept.saturating_add(self.added.len() as u64)
    }

    fn is_changed(&self) -> bool {
        self.sink.is_none() || self.is_cut || !self.added.is_empty()
    }

    /// Cut the file to its first `len` bytes.
    fn cut_to(&mut self, len: u64) {
        if len < self.kept {
            self.kept = len;
            self.is_cut = true;
            self.added.clear();
        } else {
            let added = usize::try_from(len - self.kept).unwrap_or(usize::MAX);
            self.added.truncate(added);
        }
        self.changes = self.changes.saturating_add(1);
    }

    /// Fill `buf` from byte `at` of the file on.
    fn read(&self, path: &Path, at: u64, buf: &mut [u8]) -> Result<(), FsError> {
        let past = || io_error("reading the file", path, io::ErrorKind::UnexpectedEof.into());
        let of_file = usize::try_from(self.kept.saturating_sub(at)).map_or(buf.len(), |n| n.min(buf.len()));
        let (kept, added) = buf.split_at_mut(of_file);
        if !kept.is_empty() {
            TapeSink::read_at(self.sink.as_ref().ok_or_else(past)?, at, kept)?;
        }
        if !added.is_empty() {
            let from = at.saturating_add(of_file as u64).saturating_sub(self.kept);
            let from = usize::try_from(from).map_err(|_too_far| past())?;
            let bytes = from.checked_add(added.len()).and_then(|to| self.added.get(from..to));
            added.copy_from_slice(bytes.ok_or_else(past)?);
        }
        Ok(())
    }

    /// Make the changes in the file at `path`. An append that fails is taken back where nothing was cut off.
    fn settle(&mut self, path: &Path) -> Result<(), FsError> {
        let mut sink = if let Some(sink) = self.sink.take() {
            sink
        } else {
            noted_file(path, Doing::Create)?;
            if self.pieces {
                FileSink::create_whole(path)?
            } else {
                FileSink::create(path)?
            }
        };
        if self.is_cut {
            noted_file(path, Doing::Truncate(self.kept))?;
            TapeSink::truncate(&mut sink, self.kept)?;
        }
        if !self.added.is_empty()
            && let Err(e) = noted_file(path, Doing::Append(&self.added)).and_then(|()| sink.write_all(&self.added))
        {
            if !self.is_cut {
                // the disk is full or gone: the error told is the write's
                drop(TapeSink::truncate(&mut sink, self.kept));
            }
            return Err(e);
        }
        if self.is_synced {
            noted_file(path, Doing::Sync)?;
            TapeSink::sync(&mut sink)?;
        }
        self.added = Vec::new();
        self.sink = Some(sink);
        self.is_settled = true;
        Ok(())
    }
}

impl StagedFile {
    fn bytes(&self) -> MutexGuard<'_, Staged> {
        self.bytes.held("no panic holds what an open would change of a file")
    }

    fn len(&self) -> Result<u64, FsError> {
        let bytes = self.bytes();
        if bytes.is_settled {
            drop(bytes);
            return ByteSource::size(&FileSource::open(&self.path)?);
        }
        Ok(bytes.len())
    }

    /// Fill `buf` from byte `at` of the file on.
    fn read(&self, at: u64, buf: &mut [u8]) -> Result<(), FsError> {
        let bytes = self.bytes();
        if bytes.is_settled {
            drop(bytes);
            return ByteSource::read_at(&FileSource::open(&self.path)?, at, buf);
        }
        bytes.read(&self.path, at, buf)
    }

    fn stat(&self) -> FileStat {
        let bytes = self.bytes();
        FileStat {
            kind: FileKind::File,
            len: bytes.len(),
            // no time of a file's: it differs after each change, which a length alone may not
            modified: Some(SystemTime::UNIX_EPOCH + Duration::from_secs(u64::from(bytes.changes))),
            born: None,
            id: Some(FileId { volume: Volume::Other(self.number), file: self.key }),
        }
    }
}

impl Staging {
    /// Nothing changed yet, for a store with `marks`.
    pub(crate) fn new(marks: Marks) -> Self {
        Self(Arc::new(Files {
            number: NEXT_NUMBER.fetch_sub(1, Ordering::Relaxed),
            marks,
            staged: Mutex::new(marks.lock("staging"), Some(BTreeMap::new())),
        }))
    }

    fn staged(&self) -> MutexGuard<'_, Option<BTreeMap<u64, Arc<StagedFile>>>> {
        self.0.staged.held("no panic holds the files an open would change")
    }

    /// File `key`, when it was opened or made here.
    fn file(&self, key: u64) -> Option<Arc<StagedFile>> {
        self.staged().as_ref()?.get(&key).cloned()
    }

    /// The first file from `key` on that was opened or made here.
    pub(crate) fn first_from(&self, key: u64) -> Option<u64> {
        self.staged().as_ref()?.range(key..).next().map(|(k, _)| *k)
    }

    /// `sink`, the file `key` just opened, its changes held here; itself once the changes are made.
    pub(crate) fn hold(&self, key: u64, sink: FileSink) -> Result<FileTape, FsError> {
        let kept = TapeSink::size(&sink)?;
        let (path, pieces) = (sink.path().to_path_buf(), sink.holds_pieces());
        Ok(match self.add(key, path, pieces, (Some(sink), kept)) {
            Ok(tape) => tape,
            Err(sink) => FileTape::Own(sink.expect("the sink given comes back")),
        })
    }

    /// A new file `key` to be made at `path`, for `pieces` back to back or one. None once the changes are made.
    pub(crate) fn create(&self, key: u64, path: PathBuf, pieces: bool) -> Option<FileTape> {
        self.add(key, path, pieces, (None, 0)).ok()
    }

    /// File `key` held here, its sink given back where the changes are made.
    fn add(&self, key: u64, path: PathBuf, pieces: bool, (sink, kept): (Option<FileSink>, u64)) -> Result<FileTape, Option<FileSink>> {
        let mut staged = self.staged();
        let Some(files) = staged.as_mut() else { return Err(sink) };
        let file = Arc::new(StagedFile {
            path,
            key,
            number: self.0.number,
            bytes: Mutex::new(
                self.0.marks.lock("staged_file"),
                Staged {
                    sink,
                    pieces,
                    is_settled: false,
                    is_cut: false,
                    is_synced: false,
                    kept,
                    added: Vec::new(),
                    changes: 0,
                },
            ),
        });
        files.insert(key, Arc::clone(&file));
        Ok(FileTape::Staged { file, base: 0 })
    }

    /// File `key` to write on, as left by the writer that opened or made it here; None for another.
    pub(crate) fn again(&self, key: u64) -> Option<FileTape> {
        self.file(key).map(|file| FileTape::Staged { file, base: 0 })
    }

    /// File `key` to read, as left by its writer here; None for another.
    pub(crate) fn read(&self, key: u64) -> Option<StagedRead> {
        self.file(key).map(StagedRead)
    }

    /// Whether a file would be changed.
    pub(crate) fn is_changed(&self) -> bool {
        self.staged().as_ref().is_some_and(|files| files.values().any(|f| f.bytes().is_changed()))
    }

    /// The file system as it would be with the changes made.
    pub(crate) fn files(&self) -> Arc<dyn StoreFiles> {
        Arc::new(StagedFiles(self.clone()))
    }

    /// Make the changes, the oldest piece's first, and have every writer write its file itself from now on.
    pub(crate) fn settle(&self) -> Result<(), FsError> {
        let mut staged = self.staged();
        for file in staged.iter().flat_map(BTreeMap::values) {
            file.bytes().settle(&file.path)?;
        }
        *staged = None;
        Ok(())
    }
}

/// A file being written: the file itself, or what an open would change of it.
pub(crate) enum FileTape {
    Own(FileSink),
    Staged {
        file: Arc<StagedFile>,
        /// Where the piece being written starts in it
        base: u64,
    },
}

impl FileTape {
    /// Whether a write goes to the file itself.
    pub(crate) fn is_settled(&self) -> bool {
        match self {
            Self::Own(_) => true,
            Self::Staged { file, .. } => file.bytes().is_settled,
        }
    }

    /// The name of the file.
    pub(crate) fn path(&self) -> &Path {
        match self {
            Self::Own(sink) => sink.path(),
            Self::Staged { file, .. } => &file.path,
        }
    }

    /// What `own` makes of the file itself once its changes are made, else what `staged` makes of those held. Decided under
    /// one lock: a write is among the changes made, or goes to the file after them.
    fn change<R>(
        &mut self,
        own: impl FnOnce(&mut FileSink) -> Result<R, FsError>,
        staged: impl FnOnce(&mut Staged, u64, &Path) -> Result<R, FsError>,
    ) -> Result<R, FsError> {
        let (mut sink, base) = match self {
            Self::Own(sink) => return own(sink),
            Self::Staged { file, base } => {
                let mut bytes = file.bytes();
                if !bytes.is_settled {
                    return staged(&mut bytes, *base, &file.path);
                }
                let taken = bytes.sink.take();
                let sink = taken.ok_or_else(|| io_error("writing the file", &file.path, io::ErrorKind::ResourceBusy.into()))?;
                (sink, *base)
            }
        };
        TapeSink::rebase(&mut sink, base)?;
        let done = own(&mut sink);
        *self = Self::Own(sink);
        done
    }
}

/// `at` bytes past `base`, in the file at `path`.
fn in_file(base: u64, at: u64, path: &Path) -> Result<u64, FsError> {
    let past = || io_error("reading the file", path, io::ErrorKind::UnexpectedEof.into());
    base.checked_add(at).ok_or_else(past)
}

fn io_error(what: &'static str, path: &Path, error: io::Error) -> FsError {
    FsError::Io { what, path: path.to_path_buf(), error }
}

impl TapeSink for FileTape {
    type Error = FsError;

    fn write_all(&mut self, bytes: &[u8]) -> Result<(), FsError> {
        self.change(
            |sink| {
                noted_file(sink.path(), Doing::Append(bytes))?;
                sink.write_all(bytes)
            },
            |staged, _, _| {
                staged.added.extend_from_slice(bytes);
                staged.changes = staged.changes.saturating_add(1);
                Ok(())
            },
        )
    }

    fn sync(&mut self) -> Result<(), FsError> {
        self.change(
            |sink| {
                noted_file(sink.path(), Doing::Sync)?;
                TapeSink::sync(sink)
            },
            |staged, _, _| {
                staged.is_synced = true;
                Ok(())
            },
        )
    }

    /// A piece file's close does nothing, so one held has nothing to make up for.
    fn close(&mut self) -> Result<(), FsError> {
        self.change(
            |sink| {
                noted_file(sink.path(), Doing::Sync)?;
                TapeSink::close(sink)
            },
            |_, _, _| Ok(()),
        )
    }

    fn size(&self) -> Result<u64, FsError> {
        match self {
            Self::Own(sink) => TapeSink::size(sink),
            Self::Staged { file, base } => Ok(file.len()?.saturating_sub(*base)),
        }
    }

    fn read_at(&self, offset: u64, buf: &mut [u8]) -> Result<(), FsError> {
        match self {
            Self::Own(sink) => TapeSink::read_at(sink, offset, buf),
            Self::Staged { file, base } => file.read(in_file(*base, offset, &file.path)?, buf),
        }
    }

    fn truncate(&mut self, len: u64) -> Result<(), FsError> {
        self.change(
            |sink| {
                noted_file(sink.path(), Doing::Truncate(sink.base().saturating_add(len)))?;
                TapeSink::truncate(sink, len)
            },
            |staged, base, path| {
                staged.cut_to(in_file(base, len, path)?);
                Ok(())
            },
        )
    }

    fn refuses_cut(error: &FsError) -> bool {
        <FileSink as TapeSink>::refuses_cut(error)
    }

    fn reserve(&mut self, bytes: u64) {
        if let Self::Own(sink) = self {
            sink.reserve(bytes);
        }
    }

    fn base(&self) -> u64 {
        match self {
            Self::Own(sink) => sink.base(),
            Self::Staged { base, .. } => *base,
        }
    }

    fn holds_pieces(&self) -> bool {
        match self {
            Self::Own(sink) => sink.holds_pieces(),
            Self::Staged { file, .. } => file.bytes().pieces,
        }
    }

    fn rebase(&mut self, to: u64) -> Result<(), FsError> {
        let based = self.change(
            |sink| TapeSink::rebase(sink, to).map(|()| sink.base()),
            |staged, _, path| {
                let refused = |refused| FsError::Base { path: path.to_path_buf(), refused };
                check_base(to, staged.len(), staged.pieces).map_err(refused)
            },
        )?;
        if let Self::Staged { base, .. } = self {
            *base = based;
        }
        Ok(())
    }
}

/// A file of a [Staging] read as it would be.
#[derive(Debug)]
pub(crate) struct StagedRead(Arc<StagedFile>);

impl StagedRead {
    /// The name of the file.
    pub(crate) fn path(&self) -> &Path {
        &self.0.path
    }
}

impl ByteSource for StagedRead {
    type Error = FsError;

    fn size(&self) -> Result<u64, FsError> {
        self.0.len()
    }

    fn read_at(&self, offset: u64, buf: &mut [u8]) -> Result<(), FsError> {
        self.0.read(offset, buf)
    }
}

impl StoreFile for StagedRead {
    fn stat(&self) -> Result<FileStat, FsError> {
        Ok(self.0.stat())
    }
}

/// The file system with the changes of a [Staging] made.
#[derive(Debug)]
struct StagedFiles(Staging);

impl StagedFiles {
    /// The file at `path`, where the staging holds it.
    fn at(&self, path: &Path) -> Option<Arc<StagedFile>> {
        self.0.staged().iter().flat_map(BTreeMap::values).find(|f| f.path == path).cloned()
    }

    /// The paths in folder `dir` of the files to be made.
    fn new_in(&self, dir: &Path) -> Vec<PathBuf> {
        let staged = self.0.staged();
        let new = staged.iter().flat_map(BTreeMap::values).filter(|f| f.bytes().sink.is_none());
        new.map(|f| f.path.clone()).filter(|p| p.parent() == Some(dir)).collect()
    }
}

impl StoreFiles for StagedFiles {
    fn open(&self, path: &Path) -> Result<Box<dyn StoreFile>, FsError> {
        match self.at(path) {
            Some(file) => Ok(Box::new(StagedRead(file))),
            None => FileSystem.open(path),
        }
    }

    fn stat(&self, path: &Path) -> io::Result<FileStat> {
        match self.at(path) {
            Some(file) => Ok(file.stat()),
            None => StoreFiles::stat(&FileSystem, path),
        }
    }

    fn list(&self, dir: &Path) -> io::Result<Listing<'_>> {
        let new = self.new_in(dir).into_iter().map(Ok);
        Ok(Box::new(FileSystem.list(dir)?.chain(new)))
    }

    fn canonical(&self, path: &Path) -> io::Result<PathBuf> {
        FileSystem.canonical(path)
    }

    fn follow(&self, path: &Path, options: FollowOptions, from: Option<FollowFrom>) -> Result<Box<dyn FollowChain>, FollowError> {
        FileSystem.follow(path, options, from)
    }

    #[cfg(any(unix, windows))]
    fn map(&self, path: &Path) -> Result<Box<dyn MapTape>, MapError> {
        FileSystem.map(path)
    }

    fn name(&self) -> &'static str {
        "the file system, as an open to write would leave it"
    }

    fn is_file_system(&self) -> bool {
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn held(path: &Path) -> (Staging, FileTape) {
        let staging = Staging::new(Marks::Off);
        let sink = FileSink::open_whole(path).expect("opened").expect("there");
        let tape = staging.hold(0, sink).expect("held");
        (staging, tape)
    }

    fn all(tape: &FileTape) -> Vec<u8> {
        let mut bytes = vec![0; usize::try_from(TapeSink::size(tape).expect("a size")).expect("small")];
        TapeSink::read_at(tape, 0, &mut bytes).expect("read");
        bytes
    }

    #[test]
    fn a_file_changes_as_it_is_settled_and_not_before() {
        let root = tempfile::tempdir().expect("scratch");
        let path = root.path().join("a.wwt");
        std::fs::write(&path, b"0123456789").expect("written");
        let (staging, mut tape) = held(&path);
        assert!(!staging.is_changed());
        tape.rebase(2).expect("within");
        tape.truncate(5).expect("cut");
        tape.write_all(b"abcd").expect("held");
        tape.truncate(7).expect("cut");
        tape.sync().expect("held");
        assert_eq!(all(&tape), b"23456ab");
        let seen = staging.files().open(&path).expect("open");
        assert_eq!(seen.size().expect("a size"), 9);
        assert!(staging.is_changed());
        assert_eq!(std::fs::read(&path).expect("read"), b"0123456789");
        staging.settle().expect("settled");
        assert_eq!(std::fs::read(&path).expect("read"), b"0123456ab");
        assert_eq!(all(&tape), b"23456ab", "read before it is written");
        tape.write_all(b"!").expect("written");
        assert!(matches!(tape, FileTape::Own(_)));
        assert_eq!((all(&tape), tape.base()), (b"23456ab!".to_vec(), 2));
        assert_eq!(std::fs::read(&path).expect("read"), b"0123456ab!");
    }

    #[test]
    fn a_staging_dropped_leaves_the_file_and_its_lock_free() {
        let root = tempfile::tempdir().expect("scratch");
        let (path, new) = (root.path().join("a.wwt"), root.path().join("b.wwt"));
        std::fs::write(&path, b"0123456789").expect("written");
        let (staging, mut tape) = held(&path);
        tape.truncate(3).expect("cut");
        let mut made = staging.create(1, new.clone(), false).expect("still held");
        made.write_all(b"new").expect("held");
        let listed: Vec<_> = staging.files().list(root.path()).expect("listed").map(|p| p.expect("a path")).collect();
        assert!(listed.contains(&new) && listed.len() == 2, "{listed:?}");
        assert!(FileSink::open_whole(&path).is_err(), "locked");
        drop((staging, tape, made));
        assert_eq!(std::fs::read(&path).expect("read"), b"0123456789");
        assert!(!new.exists());
        FileSink::open_whole(&path).expect("free").expect("there");
    }
}
