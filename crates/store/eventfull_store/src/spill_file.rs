//! The one file a memory project spills to ([Store::spill](crate::Store::spill), CORE-180): its pieces back to back,
//! as in a project file, each where the map of starts says.
//!
//! A memory project writes a tape per piece ([ww_tape::PieceTapes::Each]), so each piece written here is a window of
//! the file that starts at 0 for its writer and its readers: its bytes are those it would have in memory, and the
//! file opens as a project file once the store closes. One piece is written at a time, the last one; the pieces before
//! it are closed and never written again.

use std::collections::BTreeMap;
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use ww_tape::ByteSource;
use ww_tape::sink::{TapeSink, check_base};
use ww_tape_fs::{FileSink, FsError};

use crate::error::{Refused, StoreError};
use crate::marks::Marks;
use crate::sink::SinkError;
use crate::sources::{OpenFiles, PieceFile};
use crate::sync::{Mutex, RwLock};

/// A write to a spill file, `what` was done, that failed.
pub(crate) fn write_err(what: &'static str) -> impl FnOnce(FsError) -> StoreError {
    move |e| StoreError::Write(ww_tape::WriteError::Sink { what, error: SinkError::File(e) })
}

/// Bytes copied from a piece at a time.
pub(crate) const COPY_BYTES_MAX: usize = 1 << 20;

/// Give `sink` the bytes `range` of `piece`, a piece of a memory project, [COPY_BYTES_MAX] at a time.
pub(crate) fn copy_piece<B>(piece: &B, range: Range<u64>, mut sink: impl FnMut(&[u8]) -> Result<(), StoreError>) -> Result<(), StoreError>
where
    B: ByteSource + ?Sized,
    B::Error: std::error::Error + Send + Sync + 'static,
{
    let read = |e| StoreError::read(e);
    let front = piece.start().map_err(read)?;
    assert_eq!(front, 0, "a memory project's pieces keep their front: a copied piece is whole");
    let Range { start: mut at, end } = range;
    let next = |at: u64| usize::try_from(end.saturating_sub(at)).unwrap_or(usize::MAX).min(COPY_BYTES_MAX);
    let mut buf = vec![0; next(at)];
    while at < end {
        let len = next(at);
        let part = buf.get_mut(..len).expect("the buffer holds the largest read");
        piece.read_at(at, part).map_err(read)?;
        sink(part)?;
        at += len as u64;
    }
    Ok(())
}

/// The file a memory project spilled to: its writer's sink, and where each piece held starts.
pub(crate) struct SpillFile {
    /// Where the file is now: a later spill may rename it
    path: RwLock<PathBuf>,
    /// The file, locked as its one writer's, until the store closes; a piece starts at its byte 0 and the sink's base
    /// stays there
    sink: Mutex<Option<FileSink>>,
    /// Where each piece copied or written here starts, by seq: consecutive seqs, the last one the piece being written
    starts: RwLock<BTreeMap<u64, u64>>,
    /// The file opened to read, once its path may name another ([Self::hold_open])
    held: RwLock<Option<Arc<PieceFile>>>,
}

impl core::fmt::Debug for SpillFile {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("SpillFile")
            .field("path", &self.path())
            .field("pieces", &self.seqs().len())
            .finish_non_exhaustive()
    }
}

impl SpillFile {
    /// A new file at `path`, created exclusively: [FsError::Exists] when something is there.
    pub(crate) fn create(path: &Path, marks: Marks) -> Result<Arc<Self>, FsError> {
        let sink = FileSink::create_whole(path)?;
        Ok(Arc::new(Self::of(path, sink, (BTreeMap::new(), None), marks)))
    }

    fn of(path: &Path, sink: FileSink, (starts, held): (BTreeMap<u64, u64>, Option<Arc<PieceFile>>), marks: Marks) -> Self {
        Self {
            path: RwLock::new(marks.lock("spill.path"), path.to_path_buf()),
            sink: Mutex::new(marks.lock("spill.sink"), Some(sink)),
            starts: RwLock::new(marks.lock("spill.starts"), starts),
            held: RwLock::new(marks.lock("spill.held"), held),
        }
    }

    /// The project file at `path`, locked as its one writer's, its pieces there: its last one is written on
    /// ([SpillSink::last]). Readers read it through a handle of its own, opened by `open`, never by its path.
    pub(crate) fn adopt(path: &Path, open: &OpenFiles, marks: Marks) -> Result<Arc<Self>, StoreError> {
        let gone = || FsError::Io {
            what: "opening the file a project is written to",
            path: path.to_path_buf(),
            error: std::io::ErrorKind::NotFound.into(),
        };
        let sink = FileSink::open_whole(path).and_then(|s| s.ok_or_else(gone)).map_err(crate::error::fs_err)?;
        let file = open.open_apart(path).map_err(crate::error::fs_err)?;
        let tape = ww_tape::TapeReader::open(&*file).map_err(StoreError::read)?;
        let mut starts = BTreeMap::new();
        for (i, piece) in tape.pieces().iter().enumerate() {
            let (head, _) = tape
                .head(i)
                .map_err(StoreError::read)?
                .head
                .as_ref()
                .ok_or(StoreError::Refused(Refused::NotAProject))?;
            let seq = head.ident.seq;
            if starts.last_key_value().is_some_and(|(last, _)| last + 1 != seq) {
                return Err(StoreError::Refused(Refused::PieceSeq { seq }));
            }
            starts.insert(seq, piece.start);
        }
        drop(tape);
        Ok(Arc::new(Self::of(path, sink, (starts, Some(file)), marks)))
    }

    /// Open the file through `open` and read it by that handle from now on: another file is to take its path.
    pub(crate) fn hold_open(&self, open: &OpenFiles) -> Result<(), StoreError> {
        let mut held = self.held.writing("no panic holds a spill file's handle");
        if held.is_none() {
            *held = Some(open.open_apart(&self.path()).map_err(crate::error::fs_err)?);
        }
        Ok(())
    }

    /// Where the file is now.
    pub(crate) fn path(&self) -> PathBuf {
        self.path.reading("no panic holds a spill file's path").clone()
    }

    /// Whether piece `seq` is here.
    pub(crate) fn holds(&self, seq: u64) -> bool {
        self.starts().contains_key(&seq)
    }

    /// Where piece `seq` starts in the file; None when it isn't here.
    pub(crate) fn start_of(&self, seq: u64) -> Option<u64> {
        self.starts().get(&seq).copied()
    }

    /// Where piece `seq`, held here, ends: where the next one starts; None while it is the last.
    fn end_of(&self, seq: u64) -> Option<u64> {
        self.starts().range(seq + 1..).next().map(|(_, at)| *at)
    }

    /// The seq of the first piece here; None while none is.
    pub(crate) fn first(&self) -> Option<u64> {
        self.starts().keys().next().copied()
    }

    /// The seq of the last piece here; None while none is.
    pub(crate) fn last(&self) -> Option<u64> {
        self.starts().keys().next_back().copied()
    }

    /// The seqs of the pieces here, in order.
    pub(crate) fn seqs(&self) -> Vec<u64> {
        self.starts().keys().copied().collect()
    }

    fn starts(&self) -> std::sync::RwLockReadGuard<'_, BTreeMap<u64, u64>> {
        self.starts.reading("no panic holds a spill file's starts")
    }

    /// `f` done on the file's sink; refused once the store closed it ([Self::release]).
    fn with_sink<R>(&self, f: impl FnOnce(&mut FileSink) -> Result<R, FsError>) -> Result<R, FsError> {
        let mut sink = self.sink.held("a spill that panicked holding its file leaves it in no state to trust");
        match sink.as_mut() {
            Some(sink) => f(sink),
            None => Err(FsError::Io {
                what: "writing a spill file its store closed",
                path: self.path(),
                error: std::io::ErrorKind::NotConnected.into(),
            }),
        }
    }

    /// Sync the file and let go of its sink and its lock: the store closed, and the file opens as a project. Readers
    /// read on through their own handles.
    pub(crate) fn release(&self) -> Result<(), FsError> {
        let sink = self.sink.held("a spill that panicked holding its file leaves it in no state to trust").take();
        sink.map_or(Ok(()), |mut s| s.sync())
    }

    /// Hold piece `seq` from `start` on: the next after the last here.
    ///
    /// # Panics
    ///
    /// When `seq` doesn't follow the last piece here: the pieces of a chain lie in order.
    fn record(&self, seq: u64, start: u64) {
        let mut starts = self.starts.writing("no panic holds a spill file's starts");
        if let Some((last, _)) = starts.last_key_value() {
            assert_eq!(*last + 1, seq, "a spill file holds the pieces of a chain in order");
        }
        starts.insert(seq, start);
    }

    /// Start piece `seq`, which a writer writes from now on, at the file's end ([SpillSink]).
    pub(crate) fn begin_piece(self: &Arc<Self>, seq: u64) -> Result<SpillSink, FsError> {
        let start = self.len()?;
        self.record(seq, start);
        Ok(SpillSink { file: Arc::clone(self), seq, start })
    }

    /// Copy bytes `range` of `piece` to the file's end: the last piece begun here, whose bytes before `range` are here.
    pub(crate) fn copy<B>(&self, piece: &B, range: Range<u64>) -> Result<(), StoreError>
    where
        B: ByteSource + ?Sized,
        B::Error: std::error::Error + Send + Sync + 'static,
    {
        copy_piece(piece, range, |chunk| {
            // the lock is let go between two chunks: nobody waits for a whole piece
            self.with_sink(|s| s.write_all(chunk)).map_err(write_err("copying a piece to a spill file"))
        })
    }

    /// Take back every byte of the last piece here: it is copied anew.
    pub(crate) fn restart_last(&self) -> Result<(), FsError> {
        let start = self.starts().last_key_value().map(|(_, start)| *start);
        start.map_or(Ok(()), |start| self.with_sink(|s| s.truncate(start)))
    }

    /// Refused where the disk has no room for `pieces` too, and one of them once more: their bytes are written after the file's
    /// last, synced and taken back. For a file nobody writes to meanwhile.
    pub(crate) fn check_room<B>(&self, pieces: &[B]) -> Result<(), StoreError>
    where
        B: ByteSource,
        B::Error: std::error::Error + Send + Sync + 'static,
    {
        if pieces.is_empty() {
            return Ok(());
        }
        let what = "trying a disk's room for the tracks in pieces of their own";
        let end = self.len().map_err(write_err(what))?;
        let written = pieces.iter().chain(pieces.last()).try_for_each(|p| {
            let len = p.size().map_err(StoreError::read)?;
            self.copy(p, 0..len)
        });
        let synced = written.and_then(|()| self.sync().map_err(write_err(what)));
        self.with_sink(|s| s.truncate(end)).map_err(write_err(what))?;
        synced
    }

    /// Make every byte written durable.
    pub(crate) fn sync(&self) -> Result<(), FsError> {
        self.with_sink(|s| s.sync())
    }

    /// Rename the file to `to` by `rename`, over the empty file the caller made to hold the name: its writer and
    /// every reader holding it open go on with it.
    pub(crate) fn rename(&self, to: &Path, rename: crate::project::spill::Rename) -> std::io::Result<()> {
        let mut path = self.path.writing("no panic holds a spill file's path");
        rename(&path, to)?;
        *path = to.to_path_buf();
        Ok(())
    }

    /// Read `buf.len()` bytes at `at` in the file, through its writer's handle.
    fn read_at(&self, at: u64, buf: &mut [u8]) -> Result<(), FsError> {
        self.with_sink(|s| s.read_at(at, buf))
    }

    /// Bytes in the file.
    fn len(&self) -> Result<u64, FsError> {
        self.with_sink(|s| TapeSink::size(&*s))
    }

    /// Piece `seq`, held here, opened to read through `open`: a window of the file. A rename between the look at its
    /// path and the open is looked up once more. None when the file is gone.
    pub(crate) fn open_piece(self: &Arc<Self>, seq: u64, open: &OpenFiles) -> Result<Option<SpilledPiece>, StoreError> {
        let start = self.start_of(seq).expect("a piece found in a spill file stays there");
        let held = self.held.reading("no panic holds a spill file's handle").clone();
        if let Some(file) = held {
            return Ok(Some(SpilledPiece { file, spill: Arc::clone(self), seq, start }));
        }
        let mut tried = None;
        loop {
            let path = self.path();
            if tried.as_ref() == Some(&path) {
                return Ok(None);
            }
            match crate::layout::open_piece(&path, |p| open.get_fs(p)).map_err(crate::error::fs_err)? {
                Some(file) => return Ok(Some(SpilledPiece { file, spill: Arc::clone(self), seq, start })),
                None => tried = Some(path),
            }
        }
    }
}

/// The piece being written to a [SpillFile], or one closed there read back by its writer: bytes counted from the
/// piece's start.
#[derive(Debug)]
pub(crate) struct SpillSink {
    file: Arc<SpillFile>,
    seq: u64,
    start: u64,
}

impl SpillSink {
    /// Closed piece `seq` of `file`, held there, to read.
    pub(crate) fn closed(file: &Arc<SpillFile>, seq: u64) -> Option<Self> {
        let start = file.start_of(seq)?;
        Some(Self { file: Arc::clone(file), seq, start })
    }

    /// Piece `seq` of `file` to write on, when it is the last there; None for another, which is never written again.
    pub(crate) fn last(file: &Arc<SpillFile>, seq: u64) -> Option<Self> {
        Self::closed(file, seq).filter(|_| file.last() == Some(seq))
    }

    /// The file's path, for an error.
    fn path(&self) -> PathBuf {
        self.file.path()
    }

    /// # Panics
    ///
    /// When the piece is not the last of the file: a piece closed there is never written again.
    fn assert_last(&self) {
        assert_eq!(self.file.last(), Some(self.seq), "only the last piece of a spill file is written");
    }
}

impl TapeSink for SpillSink {
    type Error = SinkError;

    fn write_all(&mut self, bytes: &[u8]) -> Result<(), SinkError> {
        self.assert_last();
        self.file.with_sink(|s| s.write_all(bytes)).map_err(SinkError::File)
    }

    fn sync(&mut self) -> Result<(), SinkError> {
        self.file.sync().map_err(SinkError::File)
    }

    /// Nothing: the file's bytes say the piece is closed.
    fn close(&mut self) -> Result<(), SinkError> {
        Ok(())
    }

    fn size(&self) -> Result<u64, SinkError> {
        let end = match self.file.end_of(self.seq) {
            Some(end) => end,
            None => self.file.len().map_err(SinkError::File)?,
        };
        Ok(end - self.start)
    }

    fn read_at(&self, offset: u64, buf: &mut [u8]) -> Result<(), SinkError> {
        let at = self.start.checked_add(offset).ok_or(SinkError::Refused("a read past the end of a spill file"))?;
        self.file.read_at(at, buf).map_err(SinkError::File)
    }

    fn truncate(&mut self, len: u64) -> Result<(), SinkError> {
        self.assert_last();
        let at = self.start.checked_add(len).ok_or(SinkError::Refused("a cut past the end of a spill file"))?;
        self.file.with_sink(|s| s.truncate(at)).map_err(SinkError::File)
    }

    /// A piece of its own: its bytes start at 0.
    fn rebase(&mut self, base: u64) -> Result<(), SinkError> {
        let size = TapeSink::size(self)?;
        check_base(base, size, false)
            .map(|_| ())
            .map_err(|refused| SinkError::File(FsError::Base { path: self.path(), refused }))
    }
}

impl ByteSource for SpillSink {
    type Error = SinkError;

    fn size(&self) -> Result<u64, SinkError> {
        TapeSink::size(self)
    }

    fn read_at(&self, offset: u64, buf: &mut [u8]) -> Result<(), SinkError> {
        TapeSink::read_at(self, offset, buf)
    }
}

/// A piece of a memory project in the file it spilled to, as its readers read it: a window of the file opened through
/// the run's [OpenFiles], counted from the piece's start.
#[derive(Debug)]
pub struct SpilledPiece {
    file: Arc<PieceFile>,
    spill: Arc<SpillFile>,
    seq: u64,
    start: u64,
}

impl ByteSource for SpilledPiece {
    type Error = FsError;

    /// To the next piece's start; to the file's end while it is the last. The file's length is read first: a next
    /// piece begun after it starts no earlier, so the size never takes in a byte of another piece.
    fn size(&self) -> Result<u64, FsError> {
        let len = self.file.size()?;
        let end = self.spill.end_of(self.seq).map_or(len, |next| next.min(len));
        Ok(end.saturating_sub(self.start))
    }

    fn read_at(&self, offset: u64, buf: &mut [u8]) -> Result<(), FsError> {
        let at = self.start.checked_add(offset).ok_or_else(|| FsError::Io {
            what: "reading a spilled piece",
            path: self.spill.path(),
            error: std::io::ErrorKind::UnexpectedEof.into(),
        })?;
        self.file.read_at(at, buf)
    }
}
