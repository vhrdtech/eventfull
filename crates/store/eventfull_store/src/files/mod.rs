//! The files of a store that is read, behind one seam: [StoreFiles].
//!
//! Everything that reads a project asks its [StoreFiles] for it: to open a file ([StoreFiles::open]), to say which file a
//! path names now and how long it is ([StoreFiles::stat]), to list a folder ([StoreFiles::list]), to follow a file as it
//! grows and wait for it ([StoreFiles::follow]), to map one ([StoreFiles::map]). [FileSystem] is the default, and
//! [StoreOptions::files](crate::StoreOptions::files) gives others: a folder of another PC, whose bytes come over a link.
//!
//! The files of a read travel in its [OpenFiles](crate::OpenFiles), which opens every piece through them. A project is
//! written on the file system alone: [Store::open](crate::Store::open) refuses other files, and locks, copies, renames and
//! removals of a writer name the file system's paths themselves.
//!
//! What the process keeps per file (indexes, verdicts) it keeps by [FileStat::id], so files of two implementations are
//! never taken for one another ([Volume]).
//!
//! Files of another PC may lack bytes. A read waits for them, or answers at once inside [ReadView::read]. An implementation
//! says so with [NotHere], and with [LinkError] when the other PC gives nothing, in the [io::Error] of the error it
//! gives. The store answers [StoreError::NotHere](crate::StoreError::NotHere) and
//! [StoreError::Link](crate::StoreError::Link) then, and keeps neither as damage.

use std::any::Any;
use std::io::{self, Read};
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::SystemTime;

use ww_tape::ByteSource;
use ww_tape_fs::follow::{ChainFollower, FollowError, FollowFrom, FollowOptions, LocalChain};
#[cfg(any(unix, windows))]
use ww_tape_fs::mapped::{MapError, MappedTape};
use ww_tape_fs::{FileSource, FsError};

pub(crate) mod away;
mod grown;
#[cfg(feature = "fakes")]
mod moved;
mod noted;
mod view;
mod wait;

pub use away::{LinkError, NotHere};
pub use grown::{FollowChain, OverHoles};
#[cfg(any(unix, windows))]
pub use grown::{MapChunk, MapTape};
#[cfg(feature = "fakes")]
pub use moved::MovedFiles;
pub use noted::{BytesRead, NotedFiles};
pub use view::{Missed, ReadView, SourceView};
pub use wait::{Lacking, ReadWait};

/// The paths of a folder, each read as it is asked for.
pub type Listing<'a> = Box<dyn Iterator<Item = io::Result<PathBuf>> + 'a>;

/// The number of a file among all files of the process's stores.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct FileId {
    /// Where the file lies.
    pub volume: Volume,
    /// Its number there: an inode. A file replaced has another one, a file grown or renamed keeps its own.
    pub file: u64,
}

/// What numbers the files of a [FileId].
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Volume {
    /// A device of this PC, by the system's number.
    Device(u64),
    /// Files of another implementation of [StoreFiles], by a number no other one in the process uses.
    Other(u64),
}

/// What a path names.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FileKind {
    /// A regular file.
    File,
    /// A folder.
    Folder,
    /// Neither: a pipe, a socket, a device.
    Other,
}

/// A file or folder as it was when looked at.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FileStat {
    /// What it is.
    pub kind: FileKind,
    /// The bytes it holds.
    pub len: u64,
    /// When it was last written; None where that is not known.
    pub modified: Option<SystemTime>,
    /// When it was made; None where that is not known.
    pub born: Option<SystemTime>,
    /// Which file it is. None on a system whose files have no number std tells (Windows), where a file is known by its
    /// name; every implementation but [FileSystem] gives one.
    pub id: Option<FileId>,
}

impl FileStat {
    /// What `m` says.
    fn of(m: &std::fs::Metadata) -> Self {
        #[cfg(unix)]
        let id = {
            use std::os::unix::fs::MetadataExt;
            Some(FileId { volume: Volume::Device(m.dev()), file: m.ino() })
        };
        #[cfg(not(unix))]
        let id = None;
        let kind = if m.is_file() {
            FileKind::File
        } else if m.is_dir() {
            FileKind::Folder
        } else {
            FileKind::Other
        };
        Self {
            kind,
            len: m.len(),
            modified: m.modified().ok(),
            born: m.created().ok(),
            id,
        }
    }
}

/// An open file, read by position.
///
/// It stays the file it was when opened, whatever is renamed over its path later.
pub trait StoreFile: ByteSource<Error = FsError> + core::fmt::Debug + Send + Sync {
    /// The open file as it is now, not what its path names now.
    fn stat(&self) -> Result<FileStat, FsError>;

    /// Bring the bytes `ranges` in the background, the first ones first: this thread reads them next, one after another.
    /// [StoreFiles::bring_soon] of an open file, for places that lie apart. None for a file that is never away.
    fn bring_soon(&self, ranges: &[Range<u64>]) -> Option<Box<dyn Any + Send + Sync>> {
        let _ = ranges;
        None
    }

    /// Whether the bytes `range` are here, asking for none of them: a read of them meets no [NotHere]. Always, for a file
    /// that is never away.
    fn is_here(&self, range: Range<u64>) -> bool {
        let _ = range;
        true
    }

    /// Bring exactly the bytes `ranges` in the background, no byte around them: this thread reads just these next, places
    /// an index named. All of them are asked for at once, so the reads that follow wait one way there and back together.
    /// What is not brought once the answer is dropped is not wanted any more, unless the thread reads inside a [ReadView],
    /// which wants it as it wants what its reads lack. None for a file that is never away.
    fn bring_exact(&self, ranges: &[Range<u64>]) -> Option<Box<dyn Any + Send + Sync>> {
        self.bring_soon(ranges)
    }
}

impl StoreFile for FileSource {
    fn stat(&self) -> Result<FileStat, FsError> {
        self.metadata().map(|m| FileStat::of(&m))
    }
}

/// What [StoreFiles::on_arrival] calls; false once it is not to be called any more.
pub type OnArrival = Arc<dyn Fn() -> bool + Send + Sync>;

/// Where the files of a store that is read lie; see the [module docs](self).
pub trait StoreFiles: core::fmt::Debug + Send + Sync {
    /// The file at `path`, opened to read. [io::ErrorKind::NotFound] in an [FsError::Io] says that none is there.
    fn open(&self, path: &Path) -> Result<Box<dyn StoreFile>, FsError>;

    /// What `path` names now, links followed.
    fn stat(&self, path: &Path) -> io::Result<FileStat>;

    /// What folder `dir` holds, in no order; [io::ErrorKind::NotFound] where there is none.
    fn list(&self, dir: &Path) -> io::Result<Listing<'_>>;

    /// `path` as every path to the same file reads: whole, no link in it.
    fn canonical(&self, path: &Path) -> io::Result<PathBuf>;

    /// Follow the chain at `path` as `options` say, from `from` on when given. Its [wake](FollowChain::wake) waits for a
    /// change of the files.
    fn follow(&self, path: &Path, options: FollowOptions, from: Option<FollowFrom>) -> Result<Box<dyn FollowChain>, FollowError>;

    /// The tape in the file at `path`, mapped.
    #[cfg(any(unix, windows))]
    fn map(&self, path: &Path) -> Result<Box<dyn MapTape>, MapError>;

    /// Bring the bytes `range` of the file at `path` in the background: a reader needs them soon, a player the next
    /// seconds. They come after what a read waits for, as far as such small requests can keep to it. What is not brought
    /// once the answer is dropped is not wanted any more. None for files that are never away, which do nothing.
    fn bring_soon(&self, path: &Path, range: Range<u64>) -> Option<Box<dyn Any + Send + Sync>> {
        let _ = (path, range);
        None
    }

    /// See that a file opened at `path` has every byte that [Self::stat] says it has. A file that is open already may
    /// show a shorter length while its newest bytes are on their way: it waits for them, or answers at once, as a read of them
    /// does. Files that are never away do nothing.
    fn bring_grown(&self, path: &Path) -> io::Result<()> {
        let _ = path;
        Ok(())
    }

    /// What these files are, for a person: "the file system".
    fn name(&self) -> &'static str;

    /// A number that changes whenever bytes came or the files changed at another PC: what met [NotHere] is read again
    /// once it differs. Always 0 for files that are never away.
    fn arrivals(&self) -> u64 {
        0
    }

    /// A number that differs once the files were listed anew: with the same number, [Self::stat] says what it said. Always the
    /// same for files that are never away.
    fn listed(&self) -> u64 {
        self.arrivals()
    }

    /// What each of `paths` names, None where nothing is there or can be looked at: [Self::stat] of many at once.
    fn stat_all(&self, paths: &[&Path]) -> Vec<Option<FileStat>> {
        paths.iter().map(|path| self.stat(path).ok()).collect()
    }

    /// Call `told` after each change of [Self::arrivals], and after the PC that holds the files is no longer reached or is
    /// again, for as long as it returns true. It is called on the thread that brought the news, with no lock held, and is
    /// short. Files that are never away never call it, and let go of it at once.
    fn on_arrival(&self, told: OnArrival) {
        drop(told);
    }

    /// Why the PC that holds the files is not reached; None while it is, and for files of this PC.
    fn link_error(&self) -> Option<LinkError> {
        None
    }

    /// Whether the paths are this PC's file system's own: a project opened to write is written there.
    fn is_file_system(&self) -> bool {
        false
    }

    /// The piece files in folder `dir`, by seq and then by name; none where there is no folder. Names of another shape
    /// are passed over.
    fn pieces(&self, dir: &Path) -> Result<Vec<ww_tape_fs::chain::PieceFile>, FsError> {
        let failed = |error| FsError::Io {
            what: "listing the chain's directory",
            path: dir.to_path_buf(),
            error,
        };
        let listed = match self.list(dir) {
            Ok(listed) => listed,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
            Err(e) => return Err(failed(e)),
        };
        let mut files = Vec::new();
        for path in listed {
            let path = path.map_err(failed)?;
            let name = path.file_name().and_then(|n| n.to_str());
            let Some((seq, label)) = name.and_then(ww_tape_fs::chain::parse_piece_name) else {
                continue;
            };
            let label = label.map(str::to_owned);
            files.push(ww_tape_fs::chain::PieceFile { seq, label, path });
        }
        files.sort_by(|a, b| (a.seq, &a.path).cmp(&(b.seq, &b.path)));
        Ok(files)
    }

    /// The bytes of the file at `path` from its first on, up to where it ends when the reader gets there.
    fn reader(&self, path: &Path) -> io::Result<Box<dyn Read + Send>> {
        let file = self.open(path).map_err(io_error)?;
        Ok(Box::new(InOrder { file, at: 0, end: 0 }))
    }

    /// Copy the file at `from` to `to`, a path of the file system; how many bytes. A file at `to` is written over.
    fn fetch(&self, from: &Path, to: &Path) -> io::Result<u64> {
        let mut from = self.reader(from)?;
        io::copy(&mut from, &mut std::fs::File::create(to)?)
    }
}

/// Looks at a path, answered as [Path]'s of the same names.
impl dyn StoreFiles + '_ {
    /// Whether `path` names a folder; false where it can't be looked at.
    pub fn is_dir(&self, path: &Path) -> bool {
        self.stat(path).is_ok_and(|s| s.kind == FileKind::Folder)
    }

    /// Whether `path` names a regular file; false where it can't be looked at.
    pub fn is_file(&self, path: &Path) -> bool {
        self.stat(path).is_ok_and(|s| s.kind == FileKind::File)
    }

    /// Whether anything is at `path`; false where it can't be looked at.
    pub fn exists(&self, path: &Path) -> bool {
        self.stat(path).is_ok()
    }

    /// Whether anything is at `path`; the error where it can't be looked at.
    pub fn try_exists(&self, path: &Path) -> io::Result<bool> {
        match self.stat(path) {
            Ok(_) => Ok(true),
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(false),
            Err(e) => Err(e),
        }
    }
}

/// This PC's file system, the default [StoreFiles].
#[derive(Debug, Clone, Copy, Default)]
pub struct FileSystem;

impl FileSystem {
    /// The file system as the files of a store.
    pub fn shared() -> Arc<dyn StoreFiles> {
        Arc::new(Self)
    }
}

impl StoreFiles for FileSystem {
    fn open(&self, path: &Path) -> Result<Box<dyn StoreFile>, FsError> {
        Ok(Box::new(FileSource::open(path)?))
    }

    fn stat(&self, path: &Path) -> io::Result<FileStat> {
        std::fs::metadata(path).map(|m| FileStat::of(&m))
    }

    fn list(&self, dir: &Path) -> io::Result<Listing<'_>> {
        Ok(Box::new(std::fs::read_dir(dir)?.map(|entry| entry.map(|e| e.path()))))
    }

    fn canonical(&self, path: &Path) -> io::Result<PathBuf> {
        std::fs::canonicalize(path)
    }

    fn follow(&self, path: &Path, options: FollowOptions, from: Option<FollowFrom>) -> Result<Box<dyn FollowChain>, FollowError> {
        let chain = OverHoles::new(LocalChain::new(path, options.tapes));
        Ok(Box::new(match from {
            Some(from) => ChainFollower::over_from(chain, from, options.poll)?,
            None => ChainFollower::over(chain, options.start, options.poll)?,
        }))
    }

    #[cfg(any(unix, windows))]
    fn map(&self, path: &Path) -> Result<Box<dyn MapTape>, MapError> {
        Ok(Box::new(MappedTape::open(path)?))
    }

    fn name(&self) -> &'static str {
        "the file system"
    }

    fn is_file_system(&self) -> bool {
        true
    }

    fn pieces(&self, dir: &Path) -> Result<Vec<ww_tape_fs::chain::PieceFile>, FsError> {
        ww_tape_fs::chain::piece_files(dir)
    }

    fn reader(&self, path: &Path) -> io::Result<Box<dyn Read + Send>> {
        Ok(Box::new(std::fs::File::open(path)?))
    }

    fn fetch(&self, from: &Path, to: &Path) -> io::Result<u64> {
        std::fs::copy(from, to)
    }
}

/// A file read from its first byte on.
struct InOrder {
    file: Box<dyn StoreFile>,
    /// Where the next read starts
    at: u64,
    /// The file's length when last asked: asked again once it is reached, as the file may grow
    end: u64,
}

impl Read for InOrder {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        if self.at >= self.end {
            self.end = self.file.size().map_err(io_error)?;
        }
        let left = usize::try_from(self.end.saturating_sub(self.at)).unwrap_or(usize::MAX);
        let len = left.min(buf.len());
        let Some(part) = buf.get_mut(..len).filter(|p| !p.is_empty()) else {
            return Ok(0);
        };
        self.file.read_at(self.at, part).map_err(io_error)?;
        self.at += len as u64;
        Ok(len)
    }
}

/// `e` as the system's error it carries, so its kind and its cause stay; else wrapped whole.
fn io_error(e: FsError) -> io::Error {
    match e {
        FsError::Io { error, .. } => error,
        other => io::Error::other(other),
    }
}
