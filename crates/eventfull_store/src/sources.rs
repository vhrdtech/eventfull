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
use ww_tape::sink::{MemError, MemPiece, MemPieces};
use ww_tape_fs::{FileSource, FsError};

use eventfull_core::RunId;

use crate::error::{StoreError, fs_err, io};
use crate::sync::Guarded;
use crate::verdicts::PieceId;

/// Default of [OpenFiles::max_open]: files a run's readers keep open at once.
pub const OPEN_FILES_MAX: NonZeroUsize = NonZeroUsize::new(64).expect("64 is not 0");

/// The pieces of one chain: a count of sources, each opened when it is read.
pub trait PieceSources {
    /// Why a source's bytes don't read.
    type Error: core::fmt::Debug + Send + Sync + 'static;
    /// The bytes of one source.
    type Source: ByteSource<Error = Self::Error> + ?Sized;

    /// How many sources there have been: they are numbered from 0, those below [Self::first] no longer held.
    fn count(&self) -> usize;

    /// The number of the first source held: those before it were dropped ([MemoryChain], whose run's bound drops its
    /// oldest pieces). Sources that never drop any hold them all.
    fn first(&self) -> usize {
        0
    }

    /// Source `i`, from [Self::first] to below [Self::count]; the reader drops it before it asks for another.
    fn open(&self, i: usize) -> Result<Arc<Self::Source>, StoreError>;

    /// Source `i`'s bytes when they are in memory as one byte string a chunk's parse may borrow: no copy is made.
    /// None reads a chunk's block into a buffer of its own.
    fn in_place(&self, i: usize) -> Option<Arc<[u8]>> {
        let _ = i;
        None
    }

    /// The seq of source `i`: its piece's number in the chain, the key a [ChunkCache](crate::ChunkCache) keeps its
    /// chunks by. Sources numbered from the chain's first piece have it as their number.
    fn seq(&self, i: usize) -> u64 {
        i as u64
    }

    /// The run and chain the sources are the pieces of, when they know it: a reader keeps the chunks it parses in a
    /// [ChunkCache](crate::ChunkCache) by it, shared with the other readers of the run. None: the reader keeps them under a
    /// place of its own.
    fn place(&self) -> Option<ChainPlace> {
        None
    }

    /// Whether the sources' bytes are all in memory, each the only copy: a residency read gives their chunks as in
    /// RAM. Files are not.
    fn in_memory(&self) -> bool {
        false
    }

    /// Look for sources again, for a reader that follows a chain still being written
    /// ([ChainReader::refresh](crate::ChainReader::refresh)): a source moved (a piece renamed once finished) keeps its
    /// number, a new one is appended, the first ones may be dropped. Sources that never change find nothing.
    fn rescan(&mut self) -> Result<Rescanned, StoreError> {
        Ok(Rescanned::default())
    }
}

/// Where a chain's pieces belong, so the readers of these pieces share the chunks they keep parsed.
///
/// Its run, its number (0 for the events chain, the track id for a series chain) and which bytes they are.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ChainPlace {
    pub(crate) run: RunId,
    pub(crate) chain: u64,
    /// The pieces' bytes among the run's: the number of the verdict table of their writer, never 0
    pub(crate) files: u64,
}

/// What a [PieceSources::rescan] found.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Rescanned {
    /// Sources whose place changed, the same bytes and more: a partial piece file renamed to its final name.
    pub moved: Vec<usize>,
    /// Sources appended, from the old count on.
    pub added: usize,
    /// Sources dropped from the front, from the old [first](PieceSources::first) on: the others keep their numbers.
    pub dropped: usize,
    /// A source is no longer there: the chain was cut or deleted, a reader reads it again whole.
    pub gone: bool,
}

/// Pieces already in memory, one byte string per source.
#[derive(Debug, Clone, Default)]
pub struct PieceBytes(Vec<Arc<[u8]>>);

impl From<Vec<Vec<u8>>> for PieceBytes {
    fn from(sources: Vec<Vec<u8>>) -> Self {
        Self(sources.into_iter().map(Arc::from).collect())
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

    fn in_place(&self, i: usize) -> Option<Arc<[u8]>> {
        self.0.get(i).cloned()
    }

    fn in_memory(&self) -> bool {
        true
    }
}

/// The pieces of a run kept in memory, as its reader reads them.
///
/// Made by [RunWriter::memory_chain](crate::RunWriter::memory_chain). Source `i` is the run's piece `i`. It holds the pieces it found until a
/// [rescan](PieceSources::rescan) finds them dropped: their bytes are freed then, with the last reader holding them.
#[derive(Debug, Clone)]
pub struct MemoryChain {
    tapes: MemPieces,
    /// The run and chain the pieces are of
    place: ChainPlace,
    /// The seq of the first piece held: the pieces before it were dropped
    first: u64,
    /// The pieces found from `first` on, in order
    held: Vec<MemPiece>,
}

impl MemoryChain {
    /// The pieces of `tapes` there now, of chain `place`.
    pub(crate) fn new(tapes: MemPieces, place: ChainPlace) -> Self {
        let first = tapes.keys().ok().and_then(|k| k.first().copied()).unwrap_or(0);
        let mut chain = Self { tapes, place, first, held: Vec::new() };
        chain.find_on();
        chain
    }

    /// The seqs of the pieces held, in order.
    pub fn seqs(&self) -> impl Iterator<Item = u64> + '_ {
        (self.first..).take(self.held.len())
    }

    /// The seq the next piece found gets.
    fn end(&self) -> u64 {
        self.first + self.held.len() as u64
    }

    /// Append the pieces there past the last one held: how many.
    fn find_on(&mut self) -> usize {
        let mut added = 0;
        while let Ok(Some(tape)) = self.tapes.get(&self.end()) {
            self.held.push(tape);
            added += 1;
        }
        added
    }
}

impl PieceSources for MemoryChain {
    type Error = MemError;
    type Source = MemPiece;

    fn count(&self) -> usize {
        usize::try_from(self.end()).expect("a run in memory holds fewer pieces than an address")
    }

    fn first(&self) -> usize {
        usize::try_from(self.first).expect("a run in memory holds fewer pieces than an address")
    }

    fn open(&self, i: usize) -> Result<Arc<MemPiece>, StoreError> {
        let seq = i as u64;
        match seq.checked_sub(self.first) {
            Some(k) => {
                let tape = usize::try_from(k).ok().and_then(|k| self.held.get(k));
                Ok(Arc::new(tape.expect("the reader asks only for sources below the count").clone()))
            }
            None => Err(StoreError::NoLongerHeld { piece: seq }),
        }
    }

    fn place(&self) -> Option<ChainPlace> {
        Some(self.place)
    }

    // TODO(TL-87): borrow a closed piece's bytes (in_place) once ww_tape freezes it into one Arc<[u8]>
    // (P2646#23nov-1608); until then a chunk's block is copied before its parse.

    fn in_memory(&self) -> bool {
        true
    }

    /// The pieces the run's bound dropped are let go from the front, the others keep their numbers; new pieces are
    /// appended. Pieces dropped before this chain found them count as dropped too.
    fn rescan(&mut self) -> Result<Rescanned, StoreError> {
        let mut found = Rescanned::default();
        let first_there = self.tapes.keys().map_err(|e| StoreError::Read(Box::new(e)))?.first().copied();
        if let Some(first) = first_there.filter(|f| *f > self.first) {
            let gone = (first - self.first) as usize;
            self.held.drain(..gone.min(self.held.len()));
            found.dropped = gone;
            self.first = first;
        }
        found.added = self.find_on();
        Ok(found)
    }
}

/// One open piece file, counted in its [OpenFiles] while it lives.
#[derive(Debug)]
pub struct PieceFile {
    source: FileSource,
    live: Arc<AtomicUsize>,
}

impl Drop for PieceFile {
    fn drop(&mut self) {
        self.live.fetch_sub(1, Ordering::Relaxed);
    }
}

impl ByteSource for PieceFile {
    type Error = FsError;

    fn size(&self) -> Result<u64, FsError> {
        self.source.size()
    }

    fn read_at(&self, offset: u64, buf: &mut [u8]) -> Result<(), FsError> {
        let t = crate::read_times::Timer::start();
        let read = self.source.read_at(offset, buf);
        t.read(buf.len());
        read
    }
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
        Arc::new(Self {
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
        self.get_fs(path).map_err(fs_err)
    }

    /// [Self::get] with the error as the file layer gave it.
    pub(crate) fn get_fs(&self, path: &Path) -> Result<Arc<PieceFile>, FsError> {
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
        let source = FileSource::open(path)?;
        self.live.fetch_add(1, Ordering::Relaxed);
        let file = Arc::new(PieceFile { source, live: Arc::clone(&self.live) });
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
    /// `path` (replaced from outside), told by the open handle's metadata, is closed first, so reads from now on open
    /// the one there. Where the system gives no file identity ([PieceId::is_file]) a kept file is always closed: it
    /// is opened again rather than trusted. None when the file can't be looked at.
    pub(crate) fn look(&self, path: &Path) -> Option<PieceId> {
        let now = PieceId::of(path)?;
        let kept = self.lock().iter().find(|(p, _)| p == path).map(|(_, f)| Arc::clone(f));
        if let Some(kept) = kept
            && !kept.source.metadata().is_ok_and(|m| now.is_file(&m))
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
        self.open.held("a reader that panicked holding the open files leaves them in no state to trust")
    }
}

/// The piece files of one chain, opened through a shared [OpenFiles].
#[derive(Debug, Clone)]
pub struct PieceFiles {
    paths: Vec<PathBuf>,
    open: Arc<OpenFiles>,
    /// The chain folder they were listed from, looked at again by a rescan
    dir: Option<PathBuf>,
}

impl PieceFiles {
    /// The files at `paths`, opened through `open`.
    pub fn new(paths: Vec<PathBuf>, open: Arc<OpenFiles>) -> Self {
        Self { paths, open, dir: None }
    }

    /// Every piece file in folder `dir`, finished or not, in name order.
    pub fn in_dir(dir: &Path, open: Arc<OpenFiles>) -> Result<Self, StoreError> {
        let paths = crate::layout::piece_files(dir).map_err(io("listing the pieces", dir))?;
        Ok(Self { paths, open, dir: Some(dir.to_path_buf()) })
    }

    /// The files' paths, by source.
    pub fn paths(&self) -> &[PathBuf] {
        &self.paths
    }
}

impl PieceSources for PieceFiles {
    type Error = FsError;
    type Source = PieceFile;

    fn count(&self) -> usize {
        self.paths.len()
    }

    fn open(&self, i: usize) -> Result<Arc<PieceFile>, StoreError> {
        self.open.get(self.paths.get(i).expect("the reader asks only for sources below the count"))
    }

    /// The seq its file is named by; its number among the files for a file of another name.
    fn seq(&self, i: usize) -> u64 {
        let named = self.paths.get(i).and_then(|p| p.file_name()?.to_str()).and_then(crate::layout::piece_seq);
        named.unwrap_or(i as u64)
    }

    /// For files made with [PieceFiles::in_dir]: a partial piece renamed to its final name is moved, and the pieces
    /// numbered after the newest are added while there, under either name. Only those names are looked at, so the cost
    /// doesn't grow with the pieces the folder holds; a piece deleted or added out of order is found by an open.
    fn rescan(&mut self) -> Result<Rescanned, StoreError> {
        let mut found = Rescanned::default();
        let Some(dir) = &self.dir else { return Ok(found) };
        let there = |p: &Path| p.try_exists().is_ok_and(|e| e);
        let mut next = 0;
        for (i, path) in self.paths.iter_mut().enumerate() {
            if let Some(seq) = piece_seq(path) {
                next = next.max(seq + 1);
            }
            // a piece is written as `NAME.partial` and renamed to `NAME` once finished
            if path.extension().is_none_or(|e| e != "partial") || there(path) {
                continue;
            }
            let done = path.with_extension("");
            if there(&done) {
                *path = done;
                found.moved.push(i);
            } else {
                found.gone = true;
            }
        }
        loop {
            let done = dir.join(ww_tape_fs::piece_name(next));
            let partial = crate::layout::partial_name(&done);
            let path = match (there(&done), there(&partial)) {
                (true, _) => done,
                (false, true) => partial,
                (false, false) => break,
            };
            self.paths.push(path);
            found.added += 1;
            next += 1;
        }
        Ok(found)
    }
}

/// The number in a piece file's name.
fn piece_seq(path: &Path) -> Option<u64> {
    path.file_name()?.to_str()?.get(..8)?.parse().ok()
}

/// The default set of open files, [OPEN_FILES_MAX].
pub(crate) fn default_open_files() -> Arc<OpenFiles> {
    OpenFiles::new(OPEN_FILES_MAX)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn read_all(f: &PieceFile) -> Vec<u8> {
        let mut buf = vec![0; usize::try_from(f.size().expect("size")).expect("small")];
        f.read_at(0, &mut buf).expect("read");
        buf
    }

    /// A piece replaced by a rename while a reader holds it open: a look by path closes the kept file, the next get
    /// opens the new one, and the reader still holding the old handle reads the old bytes, never a mix.
    #[test]
    fn a_piece_renamed_over_is_dropped_and_opened_again() {
        let dir = tempfile::tempdir().expect("scratch");
        let path = dir.path().join(ww_tape_fs::piece_name(0));
        std::fs::write(&path, b"old bytes").expect("write");
        let open = OpenFiles::new(NonZeroUsize::new(4).expect("4"));
        let held = open.get(&path).expect("open");
        assert_eq!(read_all(&held), b"old bytes");
        assert!(open.look(&path).is_some());
        // elsewhere a look can't tell the file and always closes it
        #[cfg(unix)]
        assert!(Arc::ptr_eq(&held, &open.get(&path).expect("open")), "an unchanged file stays open");

        let aside = dir.path().join("copy.tmp");
        std::fs::write(&aside, b"new bytes, longer").expect("write");
        std::fs::rename(&aside, &path).expect("rename");
        assert!(Arc::ptr_eq(&held, &open.get(&path).expect("open")), "kept until a look");
        assert!(open.look(&path).is_some());
        let again = open.get(&path).expect("open");
        assert!(!Arc::ptr_eq(&held, &again), "the replaced file is closed");
        assert_eq!(read_all(&again), b"new bytes, longer");
        assert_eq!(read_all(&held), b"old bytes", "the reader of the old file keeps it");
        drop(held);
        assert_eq!(open.open_now(), 1);
    }
}
