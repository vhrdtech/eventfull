//! A folder of the file system shown at a path where nothing is: what stands in for the files of another PC in tests.

use std::any::Any;
use std::io;
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, OnceLock};

use ww_tape::ByteSource;
use ww_tape_fs::FsError;
use ww_tape_fs::follow::{FollowError, FollowFrom, FollowOptions};
#[cfg(any(unix, windows))]
use ww_tape_fs::mapped::MapError;

#[cfg(any(unix, windows))]
use super::MapTape;
use super::{FileId, FileStat, FileSystem, FollowChain, Listing, StoreFile, StoreFiles, Volume};
use crate::marks::Marks;
use crate::sync::Mutex;

/// The files of a folder, named by paths under another one.
///
/// Whoever goes past the [StoreFiles] to the file system finds nothing at those paths, so a read that succeeds went
/// through them. The paths handed out are noted ([Self::read]).
#[derive(Debug)]
pub struct MovedFiles {
    system: FileSystem,
    /// The folder the paths given are under
    shown: PathBuf,
    /// Where its files are
    real: PathBuf,
    volume: Volume,
    read: Mutex<Vec<PathBuf>>,
    /// No byte is said to be here ([Self::set_far])
    is_far: Arc<AtomicBool>,
    /// Part of the names of the files whose opening panics
    broken: Mutex<Option<String>>,
    /// Parts of the names of the files whose opening waits, and what ends the wait
    shut: Mutex<Vec<(String, Arc<OnceLock<()>>)>>,
}

/// Files that whoever opens them waits for, until this is dropped ([MovedFiles::shut]).
#[derive(Debug)]
pub struct Shut(Arc<OnceLock<()>>);

impl Drop for Shut {
    fn drop(&mut self) {
        self.0.get_or_init(|| ());
    }
}

impl MovedFiles {
    /// The files of folder `real` under the paths of folder `shown`, their volume numbered `number`: one the process's
    /// other [StoreFiles] don't use ([Volume::Other]).
    pub fn new(shown: &Path, real: &Path, number: u64) -> Arc<Self> {
        Arc::new(Self {
            system: FileSystem,
            shown: shown.to_path_buf(),
            real: real.to_path_buf(),
            volume: Volume::Other(number),
            is_far: Arc::default(),
            read: Mutex::new(Marks::Off.lock("moved.read"), Default::default()),
            broken: Mutex::new(Marks::Off.lock("moved.broken"), Default::default()),
            shut: Mutex::new(Marks::Off.lock("moved.shut"), Default::default()),
        })
    }

    /// Every path opened, followed or mapped so far, in order.
    pub fn read(&self) -> Vec<PathBuf> {
        self.read.held("no panic holds the paths read").clone()
    }

    /// Whether every file says from now on that its bytes are not here, though a read gives them: what a reader asks of
    /// them before it reads is then as for another PC.
    pub fn set_far(&self, is_far: bool) {
        self.is_far.store(is_far, Ordering::Release);
    }

    /// Whoever opens a file with `part` in its name panics from now on, as a fault in a reader would.
    pub fn panic_at(&self, part: &str) {
        *self.broken.held("no panic holds the name") = Some(part.to_owned());
    }

    /// Whoever opens a file with `part` in its name waits from now on until what this gives is dropped, as for another PC
    /// that takes its time. Drop it before the store: that waits for its threads.
    #[must_use = "the files open once it is dropped"]
    pub fn shut(&self, part: &str) -> Shut {
        let open = Arc::new(OnceLock::new());
        self.shut.held("no panic holds the names").push((part.to_owned(), Arc::clone(&open)));
        Shut(open)
    }

    /// Where the file at `path` is.
    fn real(&self, path: &Path) -> io::Result<PathBuf> {
        let within = path.strip_prefix(&self.shown).map_err(|e| io::Error::new(io::ErrorKind::NotFound, e))?;
        Ok(self.real.join(within))
    }

    /// [Self::real] of a path whose bytes are asked for.
    fn noted(&self, path: &Path) -> io::Result<PathBuf> {
        let real = self.real(path)?;
        self.read.held("no panic holds the paths read").push(path.to_path_buf());
        Ok(real)
    }
}

/// `stat` of a file on volume `volume`.
fn on(volume: Volume, stat: FileStat) -> FileStat {
    FileStat { id: stat.id.map(|id| FileId { volume, ..id }), ..stat }
}

/// `error` of opening `path`.
fn opening(path: &Path, error: io::Error) -> FsError {
    FsError::Io { what: "opening the file", path: path.to_path_buf(), error }
}

impl StoreFiles for MovedFiles {
    fn open(&self, path: &Path) -> Result<Box<dyn StoreFile>, FsError> {
        let broken = self.broken.held("no panic holds the name").clone();
        let is_broken = broken.is_some_and(|part| path.to_string_lossy().contains(&part));
        assert!(!is_broken, "a reader of {} is at fault", path.display());
        let shut = self.shut.held("no panic holds the names").clone();
        for (_, open) in shut.iter().filter(|(part, _)| path.to_string_lossy().contains(part)) {
            open.wait();
        }
        let real = self.noted(path).map_err(|e| opening(path, e))?;
        let file = self.system.open(&real)?;
        Ok(Box::new(MovedFile { file, volume: self.volume, is_far: Arc::clone(&self.is_far) }))
    }

    fn stat(&self, path: &Path) -> io::Result<FileStat> {
        Ok(on(self.volume, self.system.stat(&self.real(path)?)?))
    }

    fn list(&self, dir: &Path) -> io::Result<Listing<'_>> {
        let listed = self.system.list(&self.real(dir)?)?;
        let dir = dir.to_path_buf();
        Ok(Box::new(
            listed.map(move |path| path.map(|p| p.file_name().map_or_else(|| dir.clone(), |name| dir.join(name)))),
        ))
    }

    fn canonical(&self, path: &Path) -> io::Result<PathBuf> {
        self.real(path)?;
        Ok(path.to_path_buf())
    }

    fn follow(&self, path: &Path, options: FollowOptions, from: Option<FollowFrom>) -> Result<Box<dyn FollowChain>, FollowError> {
        let real = self.noted(path).map_err(FollowError::Io)?;
        self.system.follow(&real, options, from)
    }

    #[cfg(any(unix, windows))]
    fn map(&self, path: &Path) -> Result<Box<dyn MapTape>, MapError> {
        let real = self.noted(path).map_err(|e| MapError::Fs(opening(path, e)))?;
        self.system.map(&real)
    }

    fn name(&self) -> &'static str {
        "moved files"
    }
}

/// An open file of a [MovedFiles].
#[derive(Debug)]
struct MovedFile {
    file: Box<dyn StoreFile>,
    volume: Volume,
    is_far: Arc<AtomicBool>,
}

impl ByteSource for MovedFile {
    type Error = FsError;

    fn size(&self) -> Result<u64, FsError> {
        self.file.size()
    }

    fn read_at(&self, offset: u64, buf: &mut [u8]) -> Result<(), FsError> {
        self.file.read_at(offset, buf)
    }
}

impl StoreFile for MovedFile {
    fn stat(&self) -> Result<FileStat, FsError> {
        self.file.stat().map(|s| on(self.volume, s))
    }

    fn is_here(&self, range: Range<u64>) -> bool {
        !self.is_far.load(Ordering::Acquire) && self.file.is_here(range)
    }

    fn bring_soon(&self, ranges: &[Range<u64>]) -> Option<Box<dyn Any + Send + Sync>> {
        self.file.bring_soon(ranges)
    }

    fn bring_exact(&self, ranges: &[Range<u64>]) -> Option<Box<dyn Any + Send + Sync>> {
        self.file.bring_exact(ranges)
    }
}
