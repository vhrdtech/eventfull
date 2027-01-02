//! A project file as an open to write reads it: once, for ww_tape's resume and for the entries alike (CORE-225).
//!
//! ww_tape's resume reads a block at a time: the newest put of every state track, each key of a keyed one, the last page
//! of each track's index. These are several blocks per run, scattered over the file, and the read of the entries after it
//! needs most of them again. Once the writer's lock is taken, the blocks both need are read in file order and held
//! ([crate::file_hold]), and the resume's reads are served from there.
//!
//! Only bytes that can't change are served: a writer cuts a file's torn end and appends, so what lies before every cut
//! is the file's as long as the lock is held ([WriteFile]). Of a folder of piece files the newest is held, the one an open
//! starts from; the resume reads the few blocks it needs of the closed ones before it as it comes to them.

use std::fs::File;
use std::path::Path;
use std::sync::Arc;

use ww_tape::ByteSource;
use ww_tape::sink::TapeSink;
use ww_tape_fs::{FileSource, FsError};

use crate::file_hold::Hold;
use crate::files::FileSystem;
use crate::held_pieces::HeldPieces;
use crate::marks::Marks;
use crate::read::project_index;
use crate::read_times::ReadEnd;
use crate::sources::{OPEN_FILES_MAX, OpenFiles, PieceFile, PieceFiles, PieceSources};
use crate::staged::{FileTape, StagedRead};
use crate::sync::Mutex;
use crate::syncs::SyncLane;
use crate::verdicts::PieceId;

/// The file held for an open, and as it was when it was read.
#[derive(Debug)]
struct HeldFile {
    files: PieceFiles,
    file: Arc<PieceFile>,
    id: PieceId,
    _hold: Hold,
}

impl HeldFile {
    /// The file at `path`, opened through `open`, with the blocks an open to write reads. None where it doesn't read:
    /// the resume says why.
    fn read(path: &Path, open: &Arc<OpenFiles>) -> Option<Self> {
        let files = PieceFiles::pinned(path.to_path_buf(), Arc::clone(open)).ok()?;
        let id = files.pinned_id(false)?;
        let file = files.open(0).ok()?;
        let hold = file.hold();
        let index = project_index::kept(&id, false, || Ok(Arc::clone(&file))).ok()?;
        // the blocks of the runs' own records were read for the index alone: their room is for those to come
        let mut blocks = index.shared_blocks();
        file.held_bytes().keep_only(&blocks);
        file.read_ahead(index.resume_pages());
        blocks.extend(index.resume_blocks(&*file));
        file.read_ahead(blocks);
        Some(Self { files, file, id, _hold: hold })
    }

    /// Whether the file is as it was held: nothing wrote to it since.
    fn unchanged(&self) -> bool {
        self.files.pinned_id(false).is_some_and(|now| now.same_bytes(&self.id))
    }
}

/// How far an open to write is with the file it holds.
#[derive(Debug)]
enum Holding {
    /// The resume has not asked for it yet
    NotYet,
    /// What was held; None where the file doesn't read
    Held(Option<HeldFile>),
    /// The open let it go: a writer reads its files itself from now on
    Over,
}

/// The file one open to write holds: the project's, or the newest piece file of a folder, the one an open starts from.
/// Shared by the open and the tapes its writer has.
#[derive(Debug, Clone)]
pub(crate) struct HeldOpen {
    path: Arc<Path>,
    /// What the file is opened through, for the read of the entries too
    open: Arc<OpenFiles>,
    held: Arc<Mutex<Holding>>,
}

/// The bytes held for an open, kept while it lives.
#[derive(Debug)]
pub(crate) struct Kept {
    /// The files the entries are to be read through: that held among them
    pub(crate) open: Arc<OpenFiles>,
    _file: HeldFile,
}

impl HeldOpen {
    /// For an open of the project whose newest piece is in the file at `path`; nothing is read yet.
    pub(crate) fn new(path: &Path, marks: Marks) -> Self {
        Self {
            path: path.into(),
            open: OpenFiles::marking(FileSystem::shared(), OPEN_FILES_MAX, marks),
            held: Arc::new(Mutex::new(marks.lock("held_open"), Holding::NotYet)),
        }
    }

    fn marks(&self) -> Marks {
        self.held.marks()
    }

    /// The file at `path` as the resume reads it, held from now on; None for another file, one that doesn't read, and
    /// once the open is over. One written since it was held is read anew.
    pub(crate) fn hold(&self, path: &Path) -> Option<Arc<PieceFile>> {
        if *path != *self.path {
            return None;
        }
        match &*self.lock() {
            Holding::Over | Holding::Held(None) => return None,
            Holding::Held(Some(h)) if h.unchanged() => return Some(Arc::clone(&h.file)),
            Holding::Held(Some(_)) | Holding::NotYet => {}
        }
        // the old bytes go first: they would serve the read of the new
        *self.lock() = Holding::Held(None);
        self.open.forget(path);
        let held = HeldFile::read(path, &self.open);
        let file = held.as_ref().map(|h| Arc::clone(&h.file));
        *self.lock() = Holding::Held(held);
        file
    }

    /// The file held, let go by the writer; None when none is, or when the resume wrote to it, a torn end cut.
    pub(crate) fn take(&self) -> Option<Kept> {
        let held = std::mem::replace(&mut *self.lock(), Holding::Over);
        let Holding::Held(Some(file)) = held else { return None };
        file.unchanged().then(|| Kept { open: Arc::clone(&self.open), _file: file })
    }

    /// The file held now.
    fn file(&self) -> Option<Arc<PieceFile>> {
        match &*self.lock() {
            Holding::Held(Some(h)) => Some(Arc::clone(&h.file)),
            _ => None,
        }
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, Holding> {
        self.held.held("no panic holds the file held for an open")
    }
}

/// Where a [ReadFile] takes its bytes.
#[derive(Debug)]
pub(crate) enum ReadFrom {
    File(FileSource),
    /// The file as an open to write would leave it
    Staged(StagedRead),
}

impl ByteSource for ReadFrom {
    type Error = FsError;

    fn size(&self) -> Result<u64, FsError> {
        match self {
            Self::File(s) => s.size(),
            Self::Staged(s) => s.size(),
        }
    }

    fn read_at(&self, offset: u64, buf: &mut [u8]) -> Result<(), FsError> {
        match self {
            Self::File(s) => s.read_at(offset, buf),
            Self::Staged(s) => s.read_at(offset, buf),
        }
    }
}

/// A piece file only read, its reads counted; the one an open holds is read from there.
#[derive(Debug)]
pub(crate) struct ReadFile {
    source: ReadFrom,
    held: Option<Arc<PieceFile>>,
    read_to: ReadEnd,
}

impl ReadFile {
    /// `source`, the file at `path`, read through `held` when that holds it.
    pub(crate) fn new(source: ReadFrom, path: &Path, (held, marks): (Option<&HeldOpen>, Marks)) -> Self {
        // the file held is as it is on the disk
        let held = held.filter(|_| matches!(source, ReadFrom::File(_)));
        Self {
            source,
            held: held.and_then(|h| h.hold(path)),
            read_to: ReadEnd::new(path, marks),
        }
    }
}

impl ByteSource for ReadFile {
    type Error = FsError;

    fn size(&self) -> Result<u64, FsError> {
        self.source.size()
    }

    fn read_at(&self, offset: u64, buf: &mut [u8]) -> Result<(), FsError> {
        if let Some(held) = &self.held {
            return held.read_at(offset, buf);
        }
        self.read_to.read(offset, buf.len(), || self.source.read_at(offset, buf))
    }
}

/// A piece file being written, its reads counted ([ReadTimes](crate::ReadTimes)) and those of an open to write served
/// from the [HeldOpen].
pub(crate) struct WriteFile {
    sink: FileTape,
    held: Option<HeldOpen>,
    /// Where the bytes end that were there at the open and no cut took: they never change under the writer's lock
    unchanged_to: u64,
    read_to: ReadEnd,
    /// The pieces of the folder it is in, where a track has one to itself: they say where its syncs go
    folder: Option<HeldPieces>,
    /// The file opened once more, for the thread that syncs it
    to_sync: Option<Arc<File>>,
    /// Bytes written since its last sync
    unsynced: u64,
}

impl WriteFile {
    /// Synced where `folder` says, if it says so by then.
    pub(crate) fn in_folder(self, folder: Option<&HeldPieces>) -> Self {
        Self { folder: folder.cloned(), ..self }
    }

    /// Where the file is synced by another thread: nothing of it is held back by an open, and its folder says so.
    fn syncs(&self) -> Option<SyncLane> {
        let lane = self.folder.as_ref().and_then(HeldPieces::syncs).cloned();
        lane.filter(|_| self.sink.is_settled())
    }

    /// The file, for the thread that syncs it.
    pub(crate) fn file_to_sync(&mut self) -> Result<Arc<File>, FsError> {
        if let Some(file) = &self.to_sync {
            return Ok(Arc::clone(file));
        }
        let path = self.sink.path();
        let opened = File::options().append(true).open(path);
        let opened = opened.map_err(|error| FsError::Io {
            what: "opening the file to sync it",
            path: path.to_path_buf(),
            error,
        })?;
        Ok(Arc::clone(self.to_sync.insert(Arc::new(opened))))
    }

    /// `sink`, nothing held for it.
    pub(crate) fn new(sink: FileTape, marks: Marks) -> Self {
        let read_to = ReadEnd::new(sink.path(), marks);
        Self {
            sink,
            held: None,
            unchanged_to: 0,
            read_to,
            folder: None,
            to_sync: None,
            unsynced: 0,
        }
    }

    /// `sink`, just locked: read through `held` when that holds it.
    pub(crate) fn held(sink: FileTape, held: &HeldOpen) -> Result<Self, FsError> {
        if held.hold(sink.path()).is_none() {
            return Ok(Self::new(sink, held.marks()));
        }
        let unchanged_to = sink.base().saturating_add(TapeSink::size(&sink)?);
        Ok(Self {
            unchanged_to,
            held: Some(held.clone()),
            ..Self::new(sink, held.marks())
        })
    }

    /// Fill `buf` from the file held; false where it is to be read from the sink.
    fn read_held(&self, offset: u64, buf: &mut [u8]) -> bool {
        let at = self.sink.base().checked_add(offset);
        let end = at.and_then(|at| at.checked_add(buf.len() as u64));
        let (Some(at), Some(file)) = (
            at.filter(|_| end.is_some_and(|e| e <= self.unchanged_to)),
            self.held.as_ref().and_then(HeldOpen::file),
        ) else {
            return false;
        };
        ByteSource::read_at(&*file, at, buf).is_ok()
    }
}

impl TapeSink for WriteFile {
    type Error = FsError;

    fn write_all(&mut self, bytes: &[u8]) -> Result<(), FsError> {
        let Some(lane) = self.syncs() else {
            return self.sink.write_all(bytes);
        };
        self.unsynced += bytes.len() as u64;
        lane.write(|| self.sink.write_all(bytes))
    }

    fn sync(&mut self) -> Result<(), FsError> {
        let Some(lane) = self.syncs() else {
            return self.sink.sync();
        };
        let file = self.file_to_sync()?;
        lane.sync(self.sink.path(), file, std::mem::take(&mut self.unsynced))
    }

    fn close(&mut self) -> Result<(), FsError> {
        // a piece file's close does nothing beyond the sync before it
        if self.syncs().is_some() { Ok(()) } else { self.sink.close() }
    }

    fn size(&self) -> Result<u64, FsError> {
        TapeSink::size(&self.sink)
    }

    fn read_at(&self, offset: u64, buf: &mut [u8]) -> Result<(), FsError> {
        if self.read_held(offset, buf) {
            return Ok(());
        }
        let at = self.sink.base().saturating_add(offset);
        self.read_to.read(at, buf.len(), || TapeSink::read_at(&self.sink, offset, buf))
    }

    fn truncate(&mut self, len: u64) -> Result<(), FsError> {
        if let Some(lane) = self.syncs() {
            lane.wait()?;
        }
        // before the cut: one that fails halfway may have taken the bytes
        self.unchanged_to = self.unchanged_to.min(self.sink.base().saturating_add(len));
        self.sink.truncate(len)
    }

    fn reserve(&mut self, bytes: u64) {
        self.sink.reserve(bytes);
    }

    fn base(&self) -> u64 {
        self.sink.base()
    }

    fn holds_pieces(&self) -> bool {
        self.sink.holds_pieces()
    }

    fn rebase(&mut self, base: u64) -> Result<(), FsError> {
        self.sink.rebase(base)
    }
}
