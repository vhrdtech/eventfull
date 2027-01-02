//! The file system's files, every byte read of them noted: what an opening costs.

use std::collections::BTreeMap;
use std::io;
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use ww_tape::{ByteSource, PieceTapes};
use ww_tape_fs::follow::{ChainFiles, ChainFollower, FollowError, FollowFrom, FollowOptions, FollowWake, FollowedFile, LocalChain};
#[cfg(any(unix, windows))]
use ww_tape_fs::mapped::MapError;
use ww_tape_fs::{FileSource, FsError};

#[cfg(any(unix, windows))]
use super::MapTape;
use super::{FileStat, FileSystem, FollowChain, Listing, StoreFile, StoreFiles};
use crate::marks::Marks;
use crate::sync::Mutex;

/// The bytes read of each file, as stretches ascending and apart.
pub type BytesRead = BTreeMap<PathBuf, Vec<Range<u64>>>;

/// This PC's file system, which notes what is read of each file (CORE-253).
///
/// Noted are reads by position and those of a follower. A tape that is mapped ([StoreFiles::map]) is read by the system,
/// so nothing of it is noted. Bytes that the process holds already from an earlier read are not read again.
#[derive(Debug, Default)]
pub struct NotedFiles {
    notes: Arc<Notes>,
    /// A store may be written through them, and reads as one over the file system does
    is_written: bool,
}

impl NotedFiles {
    /// For a store opened to write, whose every read goes as over the file system itself. By default they are opened to read
    /// alone, as files of another PC are.
    pub fn of_writer() -> Self {
        Self { is_written: true, ..Self::default() }
    }

    /// How many bytes were read so far, bytes read twice counted twice.
    pub fn bytes_read(&self) -> exact_units::Bytes<u64> {
        exact_units::Bytes::new(self.notes.bytes.load(Ordering::Relaxed))
    }

    /// What was read so far, bytes read twice once.
    pub fn read(&self) -> BytesRead {
        let files = self.notes.files.held("no panic holds the notes");
        files
            .iter()
            .map(|(path, s)| (path.clone(), s.iter().map(|(from, to)| *from..*to).collect()))
            .collect()
    }
}

/// Per file the stretches read, each start with its end; no two touch, so there are never more than the file has gaps.
#[derive(Debug)]
struct Notes {
    files: Mutex<BTreeMap<PathBuf, BTreeMap<u64, u64>>>,
    /// The bytes of every read
    bytes: AtomicU64,
}

impl Default for Notes {
    fn default() -> Self {
        // one for all stores that read through these files, whatever their choice of marks
        let files = Mutex::new(Marks::Off.lock("noted.reads"), BTreeMap::new());
        Self { files, bytes: AtomicU64::new(0) }
    }
}

impl Notes {
    fn note(&self, path: &Path, from: u64, len: usize) {
        if len == 0 {
            return;
        }
        self.bytes.fetch_add(len as u64, Ordering::Relaxed);
        let mut files = self.files.held("no panic holds the notes");
        if !files.contains_key(path) {
            files.insert(path.to_path_buf(), BTreeMap::new());
        }
        if let Some(stretches) = files.get_mut(path) {
            join(stretches, from, from.saturating_add(len as u64));
        }
    }
}

/// Takes the bytes from `from` to `to` into `stretches`, those they touch made one with them.
fn join(stretches: &mut BTreeMap<u64, u64>, mut from: u64, mut to: u64) {
    while let Some((start, end)) = stretches.range(..=to).next_back().map(|(s, e)| (*s, *e)) {
        if end < from {
            break;
        }
        stretches.remove(&start);
        from = from.min(start);
        to = to.max(end);
    }
    stretches.insert(from, to);
}

/// An open file that notes its reads.
#[derive(Debug)]
struct NotedFile {
    file: FileSource,
    path: PathBuf,
    notes: Arc<Notes>,
}

impl ByteSource for NotedFile {
    type Error = FsError;

    fn size(&self) -> Result<u64, FsError> {
        self.file.size()
    }

    fn read_at(&self, offset: u64, buf: &mut [u8]) -> Result<(), FsError> {
        self.file.read_at(offset, buf)?;
        self.notes.note(&self.path, offset, buf.len());
        Ok(())
    }
}

impl StoreFile for NotedFile {
    fn stat(&self) -> Result<FileStat, FsError> {
        StoreFile::stat(&self.file)
    }
}

/// A chain of the file system that is followed, its reads noted.
struct NotedChain {
    chain: LocalChain,
    path: PathBuf,
    notes: Arc<Notes>,
}

/// A file of a [NotedChain].
struct NotedPiece {
    file: std::fs::File,
    path: PathBuf,
    notes: Arc<Notes>,
}

impl FollowedFile for NotedPiece {
    fn read_some(&self, offset: u64, buf: &mut [u8]) -> io::Result<usize> {
        let read = self.file.read_some(offset, buf)?;
        self.notes.note(&self.path, offset, read);
        Ok(read)
    }

    fn is_replaced(&self) -> bool {
        FollowedFile::is_replaced(&self.file)
    }
}

impl ChainFiles for NotedChain {
    type File = NotedPiece;
    type Wake = FollowWake;

    fn tapes(&self) -> PieceTapes {
        self.chain.tapes()
    }

    fn pieces(&self) -> io::Result<Vec<u64>> {
        self.chain.pieces()
    }

    fn open(&mut self, piece: u64) -> io::Result<NotedPiece> {
        let file = self.chain.open(piece)?;
        // a chain in a folder is noted by its folder: the follower does not say which file a piece is
        Ok(NotedPiece { file, path: self.path.clone(), notes: Arc::clone(&self.notes) })
    }

    fn wake(&self) -> FollowWake {
        self.chain.wake()
    }
}

impl StoreFiles for NotedFiles {
    fn open(&self, path: &Path) -> Result<Box<dyn StoreFile>, FsError> {
        let file = FileSource::open(path)?;
        Ok(Box::new(NotedFile { file, path: path.to_path_buf(), notes: Arc::clone(&self.notes) }))
    }

    fn stat(&self, path: &Path) -> io::Result<FileStat> {
        StoreFiles::stat(&FileSystem, path)
    }

    fn list(&self, dir: &Path) -> io::Result<Listing<'_>> {
        FileSystem.list(dir)
    }

    fn canonical(&self, path: &Path) -> io::Result<PathBuf> {
        FileSystem.canonical(path)
    }

    fn follow(&self, path: &Path, options: FollowOptions, from: Option<FollowFrom>) -> Result<Box<dyn FollowChain>, FollowError> {
        let chain = NotedChain {
            chain: LocalChain::new(path, options.tapes),
            path: path.to_path_buf(),
            notes: Arc::clone(&self.notes),
        };
        let chain = super::OverHoles::new(chain);
        Ok(Box::new(match from {
            Some(from) => ChainFollower::over_from(chain, from, options.poll)?,
            None => ChainFollower::over(chain, options.start, options.poll)?,
        }))
    }

    #[cfg(any(unix, windows))]
    fn map(&self, path: &Path) -> Result<Box<dyn MapTape>, MapError> {
        FileSystem.map(path)
    }

    fn is_file_system(&self) -> bool {
        self.is_written
    }

    fn name(&self) -> &'static str {
        "the file system, its reads noted"
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stretches_that_touch_are_one() {
        let mut s = BTreeMap::new();
        for (from, to) in [(10, 20), (40, 50), (0, 5), (20, 25), (42, 45)] {
            join(&mut s, from, to);
        }
        assert_eq!(s, BTreeMap::from([(0, 5), (10, 25), (40, 50)]));
        join(&mut s, 4, 41);
        assert_eq!(s, BTreeMap::from([(0, 50)]));
    }
}
