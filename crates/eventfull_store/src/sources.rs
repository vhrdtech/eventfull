//! Where a chain's piece bytes come from, opened only while they are read.
//!
//! A [ChainReader](crate::ChainReader) asks its [PieceSources] for a piece's bytes each time it reads them and keeps
//! none open itself. [PieceFiles] are the files of one chain folder: they are opened through [OpenFiles], a bounded
//! set of open files that the chains of a run share, so a run of many chains and many pieces holds at most
//! [OpenFiles::max_open] files open, plus one for each read in progress on another thread. [PieceBytes] are pieces
//! already in memory.

use std::collections::VecDeque;
use std::num::NonZeroUsize;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use ww_tape::ByteSource;

use crate::error::{StoreError, io};
use crate::verdicts::PieceId;

/// Default of [OpenFiles::max_open]: files a run's readers keep open at once.
pub const OPEN_FILES_MAX: NonZeroUsize = NonZeroUsize::new(64).expect("64 is not 0");

/// The pieces of one chain: a count of sources, each opened when it is read.
pub trait PieceSources {
    /// Why a source's bytes don't read.
    type Error: core::fmt::Debug + Send + Sync + 'static;
    /// The bytes of one source.
    type Source: ByteSource<Error = Self::Error> + ?Sized;

    /// How many sources there are.
    fn count(&self) -> usize;

    /// Source `i`, below [Self::count]; the reader drops it before it asks for another.
    fn open(&self, i: usize) -> Result<Arc<Self::Source>, StoreError>;

    /// Whether the sources' bytes are all in memory, each the only copy: a residency read gives their chunks as in
    /// RAM. Files are not.
    fn in_memory(&self) -> bool {
        false
    }
}

/// Pieces already in memory, one byte string per source.
#[derive(Debug, Clone, Default)]
pub struct PieceBytes(Vec<Arc<[u8]>>);

impl From<Vec<Vec<u8>>> for PieceBytes {
    fn from(sources: Vec<Vec<u8>>) -> Self {
        PieceBytes(sources.into_iter().map(Arc::from).collect())
    }
}

impl PieceSources for PieceBytes {
    type Error = ww_tape::reader::OutOfRange;
    type Source = [u8];

    fn count(&self) -> usize {
        self.0.len()
    }

    fn open(&self, i: usize) -> Result<Arc<[u8]>, StoreError> {
        Ok(Arc::clone(self.0.get(i).expect("the reader asks only for sources below the count")))
    }

    fn in_memory(&self) -> bool {
        true
    }
}

/// One open piece file, counted in its [OpenFiles] while it lives.
#[derive(Debug)]
pub struct PieceFile {
    file: std::fs::File,
    live: Arc<AtomicUsize>,
}

impl Drop for PieceFile {
    fn drop(&mut self) {
        self.live.fetch_sub(1, Ordering::Relaxed);
    }
}

impl ByteSource for PieceFile {
    type Error = std::io::Error;

    fn size(&self) -> Result<u64, std::io::Error> {
        Ok(self.file.metadata()?.len())
    }

    fn read_at(&self, offset: u64, buf: &mut [u8]) -> Result<(), std::io::Error> {
        read_file_at(&self.file, offset, buf)
    }
}

// ww_tape_fs::FileSource reads the same way but hides its file, whose metadata OpenFiles::look needs.
#[cfg(unix)]
fn read_file_at(file: &std::fs::File, offset: u64, buf: &mut [u8]) -> std::io::Result<()> {
    std::os::unix::fs::FileExt::read_exact_at(file, buf, offset)
}

#[cfg(windows)]
fn read_file_at(file: &std::fs::File, mut offset: u64, mut buf: &mut [u8]) -> std::io::Result<()> {
    let past_end = || std::io::Error::from(std::io::ErrorKind::InvalidData);
    while !buf.is_empty() {
        match std::os::windows::fs::FileExt::seek_read(file, buf, offset)? {
            0 => return Err(std::io::ErrorKind::UnexpectedEof.into()),
            n => {
                buf = core::mem::take(&mut buf).get_mut(n..).ok_or_else(past_end)?;
                offset = offset.checked_add(u64::try_from(n).map_err(std::io::Error::other)?).ok_or_else(past_end)?;
            }
        }
    }
    Ok(())
}

/// A bounded set of open piece files, the least recently read closed first; shared by the chains of a run.
#[derive(Debug)]
pub struct OpenFiles {
    max_open: usize,
    /// Least recently read first
    open: Mutex<VecDeque<(PathBuf, Arc<PieceFile>)>>,
    live: Arc<AtomicUsize>,
    peak: AtomicUsize,
}

impl OpenFiles {
    /// A set that keeps at most `max_open` files open.
    pub fn new(max_open: NonZeroUsize) -> Arc<Self> {
        Arc::new(OpenFiles {
            max_open: max_open.get(),
            open: Mutex::new(VecDeque::new()),
            live: Arc::new(AtomicUsize::new(0)),
            peak: AtomicUsize::new(0),
        })
    }

    /// Most files kept open.
    pub fn max_open(&self) -> usize {
        self.max_open
    }

    /// Piece files open now, those a read in progress holds included.
    pub fn open_now(&self) -> usize {
        self.live.load(Ordering::Relaxed)
    }

    /// Most piece files that were open at once.
    pub fn open_most(&self) -> usize {
        self.peak.load(Ordering::Relaxed)
    }

    /// The file at `path`, opened unless it is open already.
    pub(crate) fn get(&self, path: &Path) -> Result<Arc<PieceFile>, StoreError> {
        self.get_io(path).map_err(io("opening a piece", path))
    }

    /// [Self::get] with the error as the file system gave it.
    pub(crate) fn get_io(&self, path: &Path) -> std::io::Result<Arc<PieceFile>> {
        let evicted = {
            let mut open = self.lock();
            if let Some(at) = open.iter().position(|(p, _)| p == path) {
                let entry = open.remove(at).expect("the position was just found");
                let file = Arc::clone(&entry.1);
                open.push_back(entry);
                return Ok(file);
            }
            // closed before the new one opens, so the bound holds at the peak too
            if open.len() >= self.max_open { open.pop_front() } else { None }
        };
        drop(evicted);
        let file = std::fs::File::open(path)?;
        self.live.fetch_add(1, Ordering::Relaxed);
        let file = Arc::new(PieceFile { file, live: Arc::clone(&self.live) });
        self.peak.fetch_max(self.live.load(Ordering::Relaxed), Ordering::Relaxed);
        let evicted = {
            let mut open = self.lock();
            // another thread may have filled the set meanwhile
            let evicted = if open.len() >= self.max_open { open.pop_front() } else { None };
            open.push_back((path.to_path_buf(), Arc::clone(&file)));
            evicted
        };
        drop(evicted);
        Ok(file)
    }

    /// The piece file at `path` as it is now, for its chain's verdicts; a file kept open that is no longer the one at
    /// `path` (replaced from outside) is closed first, so reads from now on open the one there. None when the file
    /// can't be looked at.
    pub(crate) fn look(&self, path: &Path) -> Option<PieceId> {
        let now = PieceId::of(path)?;
        let kept = self.lock().iter().find(|(p, _)| p == path).map(|(_, f)| Arc::clone(f));
        if let Some(kept) = kept
            && !kept.file.metadata().is_ok_and(|m| now.is_file(path, &m))
        {
            let mut gone = None;
            {
                let mut open = self.lock();
                if let Some(at) = open.iter().position(|(_, f)| Arc::ptr_eq(f, &kept)) {
                    gone = open.remove(at);
                }
            }
            drop(gone);
        }
        Some(now)
    }

    /// Close every file under folder `dir` that no read holds: its files were removed, and a file written again at
    /// the same path opens anew.
    pub(crate) fn forget(&self, dir: &Path) {
        let mut gone = Vec::new();
        self.lock().retain(|(p, f)| {
            let keep = !p.starts_with(dir);
            if !keep {
                gone.push(Arc::clone(f));
            }
            keep
        });
        drop(gone);
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, VecDeque<(PathBuf, Arc<PieceFile>)>> {
        self.open
            .lock()
            .expect("a reader that panicked holding the open files leaves them in no state to trust")
    }
}

/// The piece files of one chain, opened through a shared [OpenFiles].
#[derive(Debug, Clone)]
pub struct PieceFiles {
    paths: Vec<PathBuf>,
    open: Arc<OpenFiles>,
}

impl PieceFiles {
    /// The files at `paths`, opened through `open`.
    pub fn new(paths: Vec<PathBuf>, open: Arc<OpenFiles>) -> Self {
        PieceFiles { paths, open }
    }

    /// Every piece file in folder `dir`, finished or not, in name order.
    pub fn in_dir(dir: &Path, open: Arc<OpenFiles>) -> Result<Self, StoreError> {
        let paths = crate::layout::piece_files(dir).map_err(io("listing the pieces", dir))?;
        Ok(PieceFiles { paths, open })
    }

    /// The files' paths, by source.
    pub fn paths(&self) -> &[PathBuf] {
        &self.paths
    }
}

impl PieceSources for PieceFiles {
    type Error = std::io::Error;
    type Source = PieceFile;

    fn count(&self) -> usize {
        self.paths.len()
    }

    fn open(&self, i: usize) -> Result<Arc<PieceFile>, StoreError> {
        self.open.get(self.paths.get(i).expect("the reader asks only for sources below the count"))
    }
}

/// The default set of open files, [OPEN_FILES_MAX].
pub(crate) fn default_open_files() -> Arc<OpenFiles> {
    OpenFiles::new(OPEN_FILES_MAX)
}
