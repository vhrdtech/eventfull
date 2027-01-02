//! Where a project's pieces go ([RunTapes]): its file or a stream file, by ww_tape_fs's [FilePieces], or a memory
//! project's tape, by ww_tape's [MemPieces], and once it spilled the file it spilled to ([MemTapes]).

use std::sync::Arc;

use ww_tape::piece::CUT_SLACK;
use ww_tape::sink::{MemError, MemPiece, MemPieces, MemSink, PieceStore, TapeSink};
use ww_tape::{BlockId, ByteSource, ChunkHead, ColumnSpec, Definitions, Placed, TapeWriter};
use ww_tape_fs::{FilePieces, FileSink, FsError};

use crate::error::StoreError;
use crate::held_open::{HeldOpen, ReadFile, ReadFrom, WriteFile};
use crate::held_pieces::HeldPieces;
use crate::marks::Marks;
use crate::piece_place::{PiecePlace, PieceSink, Place};
use crate::spill_file::{SpillFile, SpillSink};
use crate::staged::{FileTape, Staging};
use crate::sync::RwLock;
use crate::syncs::SyncLane;

/// Why a piece's sink failed: its file's, or its memory tape's.
#[derive(Debug)]
pub enum SinkError {
    /// A piece file's.
    File(FsError),
    /// A memory tape's.
    Memory(MemError),
    /// Refused for a piece of the file a memory project spilled to, with what was asked.
    Refused(&'static str),
    /// A memory project spilled: finding a piece failed.
    Store(Box<StoreError>),
}

impl core::fmt::Display for SinkError {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        match self {
            Self::File(e) => write!(f, "{e}"),
            Self::Memory(e) => write!(f, "{e}"),
            Self::Refused(what) => write!(f, "{what}: refused for a piece of a spill file"),
            Self::Store(e) => write!(f, "{e}"),
        }
    }
}

impl std::error::Error for SinkError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::File(e) => Some(e),
            Self::Memory(e) => Some(e),
            Self::Refused(_) => None,
            Self::Store(e) => Some(e),
        }
    }
}

/// The tapes of a run's chain: its file, a file per piece in the project's folder, or a memory tape per piece.
#[derive(Debug, Clone)]
pub(crate) enum RunTapes {
    Files(FileTapes),
    Memory(MemTapes),
}

/// A memory project's pieces: a memory tape each, and once the project spilled ([Store::spill](crate::Store::spill))
/// the file it spilled to.
///
/// Every clone shares both. Once spilled, the writer makes its new pieces in that file; a reader finds a piece in memory first,
/// then there. A piece keeps its seq and its bytes wherever it is, so a chunk's place in it stays true.
#[derive(Debug, Clone)]
pub(crate) struct MemTapes {
    pub(crate) memory: MemPieces,
    /// The file the project spilled to last: every piece not in memory is there, and its new pieces are made there
    spilled: Arc<RwLock<Option<Arc<SpillFile>>>>,
    /// The piece being written, which a spill moves
    written: PiecePlace,
    /// The pieces before this seq hold bytes from outside the process ([Self::loaded])
    loaded_end: u64,
    /// How often a compact wrote the pieces anew: a piece of another number holds other bytes under the same seq
    compacts: u64,
    /// The first piece a writer taken up again looks for ([Self::behind_holes])
    resume_from: u64,
}

/// Where a piece of [MemTapes] is.
#[derive(Debug, Clone)]
pub(crate) enum Found {
    /// In memory.
    Memory(MemPiece),
    /// In a file spilled to.
    Spilled(Arc<SpillFile>),
}

impl MemTapes {
    /// The pieces of `memory`, none spilled.
    pub(crate) fn new(memory: MemPieces, marks: Marks) -> Self {
        Self::loaded(memory, 0, marks)
    }

    /// The pieces of `memory`, none spilled, those before seq `end` made from bytes given from outside: a reader
    /// checks these as it checks a file's.
    pub(crate) fn loaded(memory: MemPieces, end: u64, marks: Marks) -> Self {
        Self {
            memory,
            spilled: Arc::new(RwLock::new(marks.lock("memory.spilled"), None)),
            written: PiecePlace::new(marks),
            loaded_end: end,
            compacts: 0,
            resume_from: 0,
        }
    }

    /// The pieces of `file`, a compact's copy of these, none in memory. A clone of these finds the pieces it found before.
    pub(crate) fn compacted(&self, file: Arc<SpillFile>) -> Self {
        let marks = self.marks();
        Self {
            memory: MemPieces::default(),
            spilled: Arc::new(RwLock::new(marks.lock("memory.spilled"), Some(file))),
            written: PiecePlace::new(marks),
            loaded_end: 0,
            compacts: self.compacts + 1,
            resume_from: 0,
        }
    }

    /// The generation of the pieces, which verdicts and kept chunks are of: another once a compact wrote them anew.
    pub(crate) fn generation(&self) -> u64 {
        self.compacts
    }

    /// The file that holds every piece, the project's writer flushed: None while one is in memory.
    pub(crate) fn whole_file(&self) -> Result<Option<Arc<SpillFile>>, StoreError> {
        let in_memory = self.memory.keys().map_err(StoreError::read)?;
        Ok(self.file().filter(|_| in_memory.is_empty()))
    }

    /// Whether the store they are of marks its operations.
    pub(crate) fn marks(&self) -> Marks {
        self.spilled.marks()
    }

    /// Whether piece `seq` was made from bytes given from outside, maybe written on since.
    pub(crate) fn is_loaded(&self, seq: u64) -> bool {
        seq < self.loaded_end
    }

    /// The file the project spilled to last; None while it is in memory alone.
    pub(crate) fn file(&self) -> Option<Arc<SpillFile>> {
        self.spilled.reading("no panic holds a memory project's spill").clone()
    }

    /// The piece being written: a spill moves it with the guard held.
    pub(crate) fn written(&self) -> &PiecePlace {
        &self.written
    }

    /// Make new pieces in `file` from now on, and look for pieces there after memory. It holds every piece there is, and the
    /// guard of [Self::written] is held, so none is begun meanwhile.
    pub(crate) fn spill_to(&self, file: Arc<SpillFile>) {
        *self.spilled.writing("no panic holds a memory project's spill") = Some(file);
    }

    /// Where piece `seq` is: in memory, else in the file spilled to; None when neither holds it.
    pub(crate) fn find(&self, seq: u64) -> Result<Option<Found>, StoreError> {
        if let Some(piece) = self.memory.get(&seq).map_err(|e| StoreError::Read(Box::new(e)))? {
            return Ok(Some(Found::Memory(piece)));
        }
        Ok(self.file().filter(|f| f.holds(seq)).map(Found::Spilled))
    }

    /// Piece `seq`, found in `file`, opened to read through `open`. [StoreError::NoLongerHeld] when the file is gone
    /// (a later spill moved the piece to another one and its caller removed this one): looked up again then.
    pub(crate) fn open_spilled(
        &self,
        seq: u64,
        file: &Arc<SpillFile>,
        open: &crate::sources::OpenFiles,
    ) -> Result<crate::spill_file::SpilledPiece, StoreError> {
        let gone = || StoreError::NoLongerHeld { piece: seq };
        if let Some(piece) = file.open_piece(seq, open)? {
            return Ok(piece);
        }
        match self.find(seq)? {
            Some(Found::Spilled(other)) if !Arc::ptr_eq(&other, file) => other.open_piece(seq, open)?.ok_or_else(gone),
            _ => Err(gone()),
        }
    }

    /// The seq of the first piece held, in memory or in the file spilled to: a bound may have dropped those before,
    /// and a spill moved the rest out of memory. None when none is held.
    pub(crate) fn first(&self) -> Result<Option<u64>, StoreError> {
        let memory = self.memory.keys().map_err(|e| StoreError::Read(Box::new(e)))?.first().copied();
        Ok(memory.into_iter().chain(self.file().and_then(|f| f.first())).min())
    }

    /// These for a writer that goes on with the chain: it looks for no piece before the last hole a keep rule left. ww_tape
    /// resumes a chain whose front is gone, and refuses one with a hole that no close names.
    pub(crate) fn behind_holes(&self) -> Result<Self, StoreError> {
        let seqs = self.memory.keys().map_err(StoreError::read)?;
        let before_hole = seqs.iter().zip(seqs.iter().skip(1)).rposition(|(a, b)| a + 1 < *b);
        let resume_from = before_hole.and_then(|i| seqs.get(i + 1)).copied().unwrap_or(0);
        Ok(Self { resume_from, ..self.clone() })
    }

    /// The seq of the newest piece held; None when none is.
    pub(crate) fn last(&self) -> Result<Option<u64>, StoreError> {
        let memory = self.memory.keys().map_err(StoreError::read)?.last().copied();
        Ok(memory.into_iter().chain(self.file().and_then(|f| f.last())).max())
    }
}

/// Piece files: every piece in one file, or a file per piece in a folder, named after its seq and the label in force.
#[derive(Debug, Clone)]
pub(crate) struct FileTapes {
    files: FilePieces,
    /// The label each piece file created from now on takes after its seq, until another is set
    label: Option<String>,
    /// What the file is held in when a writer opens it to go on; None where it reads the file itself
    held: Option<HeldOpen>,
    /// A resume looks at no piece before this one
    resume_from: u64,
    /// The folder of one track alone, whose pieces have no label: a delete takes the file of that very name
    track_folder: Option<TrackTapes>,
    /// What an open to write changes in the files, until nothing refuses it any more; None where the files are written at once
    staging: Option<Staging>,
    /// Whether the reads of the files are marks
    marks: Marks,
}

/// The pieces of one track's folder: files there, or in memory until they move there.
#[derive(Debug, Clone)]
struct TrackTapes {
    dir: std::path::PathBuf,
    held: HeldPieces,
}

impl RunTapes {
    /// Every piece in the one file at `path`, of a store with `marks`.
    pub(crate) fn file(path: &std::path::Path, marks: Marks) -> Self {
        Self::Files(FileTapes {
            files: FilePieces::file(path),
            label: None,
            held: None,
            resume_from: 0,
            track_folder: None,
            staging: None,
            marks,
        })
    }

    /// The files read through `held`, which holds the newest once a writer opens it to go on.
    pub(crate) fn held(self, held: HeldOpen) -> Self {
        match self {
            Self::Files(t) => Self::Files(FileTapes { held: Some(held), ..t }),
            memory @ Self::Memory(_) => memory,
        }
    }

    /// The files written once `staging` settles, their changes held there until then.
    pub(crate) fn staged(self, staging: &Staging) -> Self {
        match self {
            Self::Files(t) => Self::Files(FileTapes { staging: Some(staging.clone()), ..t }),
            memory @ Self::Memory(_) => memory,
        }
    }

    /// A file per piece in the folder `dir`, each named after its seq and `label` until another is set
    /// ([Self::set_label]).
    pub(crate) fn folder(dir: &std::path::Path, label: Option<String>, marks: Marks) -> Self {
        Self::Files(FileTapes {
            files: FilePieces::new(dir),
            label,
            held: None,
            resume_from: 0,
            track_folder: None,
            staging: None,
            marks,
        })
    }

    /// A file per piece in the folder `dir` of one track, those in `held` in memory, a resume looking at no piece before `from`.
    /// Another file that has the number of a piece and a label, as a copy a person made, is never deleted in the piece's place.
    pub(crate) fn track_folder(dir: &std::path::Path, from: u64, held: HeldPieces, marks: Marks) -> Self {
        Self::Files(FileTapes {
            files: FilePieces::new(dir),
            label: None,
            held: None,
            resume_from: from,
            track_folder: Some(TrackTapes { dir: dir.to_path_buf(), held }),
            staging: None,
            marks,
        })
    }

    /// The pieces of a track's folder that are in memory; None of other tapes.
    pub(crate) fn held_pieces(&self) -> Option<&HeldPieces> {
        match self {
            Self::Files(t) => t.held_pieces(),
            Self::Memory(_) => None,
        }
    }

    /// Name each piece file created from now on after its seq and `label` (None: its seq alone). Refused for a label a
    /// file name can't hold ([ww_tape_fs::chain::check_label]); a memory tape has no name and takes any.
    pub(crate) fn set_label(&mut self, label: Option<&str>) -> Result<(), FsError> {
        match self {
            Self::Files(t) => {
                if let Some(label) = label {
                    ww_tape_fs::chain::check_label(label, t.files.label_bytes_max())?;
                }
                t.label = label.map(str::to_owned);
                Ok(())
            }
            Self::Memory(_) => Ok(()),
        }
    }

    /// The label the piece files created from now on take; None without one, and for a memory tape.
    pub(crate) fn label(&self) -> Option<&str> {
        match self {
            Self::Files(t) => t.label.as_deref(),
            Self::Memory(_) => None,
        }
    }
}

/// A piece being written: its file or its memory tape.
pub(crate) enum RunSink {
    File(WriteFile),
    /// A tape in memory: of several pieces, or a piece of a track's folder that no file holds yet
    Memory(MemSink),
    /// A piece of a memory project, in memory or in the file it spilled to
    Piece(PieceSink),
}

impl core::fmt::Debug for RunSink {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        match self {
            Self::File(_) => f.write_str("RunSink::File"),
            Self::Memory(s) => f.debug_tuple("RunSink::Memory").field(s).finish(),
            Self::Piece(s) => f.debug_tuple("RunSink::Piece").field(s).finish(),
        }
    }
}

/// A finished piece read back.
#[derive(Debug)]
pub(crate) enum RunSource {
    File(ReadFile),
    Memory(MemPiece),
    Spilled(SpillSink),
}

impl TapeSink for RunSink {
    type Error = SinkError;

    fn write_all(&mut self, bytes: &[u8]) -> Result<(), SinkError> {
        match self {
            Self::File(s) => s.write_all(bytes).map_err(SinkError::File),
            Self::Memory(s) => s.write_all(bytes).map_err(SinkError::Memory),
            Self::Piece(s) => s.write_all(bytes),
        }
    }

    fn sync(&mut self) -> Result<(), SinkError> {
        match self {
            Self::File(s) => s.sync().map_err(SinkError::File),
            Self::Memory(s) => s.sync().map_err(SinkError::Memory),
            Self::Piece(s) => s.sync(),
        }
    }

    fn close(&mut self) -> Result<(), SinkError> {
        match self {
            Self::File(s) => s.close().map_err(SinkError::File),
            Self::Memory(s) => s.close().map_err(SinkError::Memory),
            Self::Piece(s) => s.close(),
        }
    }

    fn size(&self) -> Result<u64, SinkError> {
        match self {
            Self::File(s) => TapeSink::size(s).map_err(SinkError::File),
            Self::Memory(s) => TapeSink::size(s).map_err(SinkError::Memory),
            Self::Piece(s) => TapeSink::size(s),
        }
    }

    fn read_at(&self, offset: u64, buf: &mut [u8]) -> Result<(), SinkError> {
        match self {
            Self::File(s) => TapeSink::read_at(s, offset, buf).map_err(SinkError::File),
            Self::Memory(s) => TapeSink::read_at(s, offset, buf).map_err(SinkError::Memory),
            Self::Piece(s) => TapeSink::read_at(s, offset, buf),
        }
    }

    fn truncate(&mut self, len: u64) -> Result<(), SinkError> {
        match self {
            Self::File(s) => s.truncate(len).map_err(SinkError::File),
            Self::Memory(s) => s.truncate(len).map_err(SinkError::Memory),
            Self::Piece(s) => s.truncate(len),
        }
    }

    /// A piece in memory reserves its cut and a quarter more, not ww_tape's [CUT_SLACK]: the reserve is held as long
    /// as the piece, and at a cut of 128 KiB that slack would be 8 times the bytes. A piece past it grows its buffer.
    fn reserve(&mut self, bytes: u64) {
        let in_memory = |bytes: u64| {
            let cut = bytes.saturating_sub(CUT_SLACK.get());
            cut.saturating_add(cut / 4)
        };
        match self {
            Self::File(s) => s.reserve(bytes),
            Self::Memory(s) => s.reserve(in_memory(bytes)),
            Self::Piece(s) => s.reserve(in_memory(bytes)),
        }
    }

    fn base(&self) -> u64 {
        match self {
            Self::File(s) => s.base(),
            Self::Memory(s) => s.base(),
            Self::Piece(s) => s.base(),
        }
    }

    fn holds_pieces(&self) -> bool {
        match self {
            Self::File(s) => s.holds_pieces(),
            Self::Memory(s) => s.holds_pieces(),
            Self::Piece(s) => s.holds_pieces(),
        }
    }

    fn rebase(&mut self, base: u64) -> Result<(), SinkError> {
        match self {
            Self::File(s) => s.rebase(base).map_err(SinkError::File),
            Self::Memory(s) => s.rebase(base).map_err(SinkError::Memory),
            Self::Piece(s) => s.rebase(base),
        }
    }
}

impl ByteSource for RunSource {
    type Error = SinkError;

    fn size(&self) -> Result<u64, SinkError> {
        match self {
            Self::File(s) => s.size().map_err(SinkError::File),
            Self::Memory(s) => s.size().map_err(SinkError::Memory),
            Self::Spilled(s) => ByteSource::size(s),
        }
    }

    fn read_at(&self, offset: u64, buf: &mut [u8]) -> Result<(), SinkError> {
        match self {
            Self::File(s) => s.read_at(offset, buf).map_err(SinkError::File),
            Self::Memory(s) => s.read_at(offset, buf).map_err(SinkError::Memory),
            Self::Spilled(s) => ByteSource::read_at(s, offset, buf),
        }
    }
}

impl RunTapes {
    /// The file of piece `key`; None for a piece of a memory project, in memory or in the file it spilled to, which
    /// holds other pieces too.
    pub(crate) fn path_of(&self, key: u64) -> Option<std::path::PathBuf> {
        match self {
            Self::Files(t) => Some(t.files.path_of(key)),
            Self::Memory(_) => None,
        }
    }
}

impl FileTapes {
    fn held_pieces(&self) -> Option<&HeldPieces> {
        self.track_folder.as_ref().map(|t| &t.held)
    }

    /// The file `tape` opened to go on, read through what an open holds of it.
    fn written(&self, tape: FileTape) -> Result<RunSink, FsError> {
        let file = match &self.held {
            Some(held) => WriteFile::held(tape, held)?,
            None => WriteFile::new(tape, self.marks),
        };
        Ok(RunSink::File(file.in_folder(self.held_pieces())))
    }

    /// The file `sink` of piece `key`, just opened to go on; its changes held where an open stages them.
    fn opened(&self, key: u64, sink: FileSink) -> Result<RunSink, FsError> {
        let tape = match &self.staging {
            Some(staging) => staging.hold(key, sink)?,
            None => FileTape::Own(sink),
        };
        self.written(tape)
    }

    /// The file of piece `key` as an open's own writer left it before, to go on.
    fn again(&self, key: u64) -> Option<RunSink> {
        let tape = self.staging.as_ref()?.again(key)?;
        Some(RunSink::File(WriteFile::new(tape, self.marks).in_folder(self.held_pieces())))
    }

    /// A new file for piece `key`, `whole` where it is to hold every piece.
    fn create(&mut self, key: u64, whole: bool) -> Result<RunSink, FsError> {
        let made = self.make(key, whole)?;
        if let Some(held) = self.held_pieces() {
            held.is_file(key);
        }
        Ok(made)
    }

    fn make(&mut self, key: u64, whole: bool) -> Result<RunSink, FsError> {
        if !whole {
            self.files.set_next_label(self.label.as_deref())?;
        }
        if let Some(lane) = self.held_pieces().and_then(HeldPieces::syncs).cloned() {
            return self.begin(key, &lane);
        }
        let path = self.files.path_of(key);
        // a file there already is refused by the create
        let is_new = !path.try_exists().unwrap_or(true);
        let staged = self.staging.as_ref().filter(|_| is_new).and_then(|s| s.create(key, path, whole));
        let tape = if let Some(tape) = staged {
            tape
        } else {
            noted_file(&self.files.path_of(key), Doing::Create)?;
            FileTape::Own(if whole {
                self.files.create_whole(&key)?
            } else {
                self.files.create(&key)?
            })
        };
        Ok(RunSink::File(WriteFile::new(tape, self.marks).in_folder(self.held_pieces())))
    }

    /// A new file for piece `key` of a track's folder, which `lane` brings to the disk.
    fn begin(&self, key: u64, lane: &SyncLane) -> Result<RunSink, FsError> {
        let path = self.files.path_of(key);
        noted_file(&path, Doing::Begin)?;
        let failed = |error: std::io::Error| match error.kind() {
            std::io::ErrorKind::AlreadyExists => FsError::Exists(path.clone()),
            _ => FsError::Io { what: "making the file", path: path.clone(), error },
        };
        std::fs::File::create_new(&path).map_err(failed)?;
        let sink = FileSink::reopen(&path)?.ok_or_else(|| failed(std::io::ErrorKind::NotFound.into()))?;
        let mut file = WriteFile::new(FileTape::Own(sink), self.marks).in_folder(self.held_pieces());
        lane.made(&path, file.file_to_sync()?)?;
        Ok(RunSink::File(file))
    }

    /// The closed file of piece `key`.
    fn closed(&self, key: u64) -> Result<Option<RunSource>, FsError> {
        let staged = self.staging.as_ref().and_then(|s| s.read(key));
        let (from, path) = match staged {
            Some(read) => {
                let path = read.path().to_path_buf();
                (ReadFrom::Staged(read), path)
            }
            None => match self.files.closed(&key)? {
                Some(file) => (ReadFrom::File(file), self.files.path_of(key)),
                None => return Ok(None),
            },
        };
        Ok(Some(RunSource::File(ReadFile::new(from, &path, (self.held.as_ref(), self.marks)))))
    }

    /// The first piece from `from` on that a resume looks at.
    fn first_from(&self, from: u64) -> Result<Option<u64>, FsError> {
        let from = from.max(self.resume_from);
        let staged = self.staging.as_ref().and_then(|s| s.first_from(from));
        Ok(self.files.first_from(from)?.into_iter().chain(staged).min())
    }
}

impl PieceStore for RunTapes {
    type Key = u64;
    type Error = SinkError;
    type Sink = RunSink;
    type Source = RunSource;

    fn key_of(&self, seq: u64) -> u64 {
        seq
    }

    /// A memory project spilled makes the piece at the end of the file it spilled to, which holds every piece before it.
    fn create(&mut self, key: &u64) -> Result<RunSink, SinkError> {
        match self {
            Self::Files(t) => match t.held_pieces().filter(|h| h.takes_new()) {
                Some(held) => held.create(*key).map(RunSink::Memory).map_err(SinkError::Memory),
                None => t.create(*key, false).map_err(SinkError::File),
            },
            Self::Memory(t) => {
                let begun = t.written.begin(*key, || match t.file() {
                    Some(file) => file.begin_piece(*key).map(|s| Some(Place::Spilled(s))).map_err(SinkError::File),
                    None => t.memory.create(key).map(|s| Some(Place::Memory(s))).map_err(SinkError::Memory),
                })?;
                Ok(RunSink::Piece(begun.expect("a new piece has a place")))
            }
        }
    }

    /// Of the file a memory project spilled to the last piece alone: one before it is never written again, None.
    fn reopen(&mut self, key: &u64) -> Result<Option<RunSink>, SinkError> {
        match self {
            Self::Files(t) => match t.again(*key) {
                Some(sink) => Ok(Some(sink)),
                None => t.files.reopen(key).and_then(|s| s.map(|s| t.opened(*key, s)).transpose()).map_err(SinkError::File),
            },
            Self::Memory(t) => {
                let begun = t.written.begin(*key, || match t.file() {
                    Some(file) if file.holds(*key) => Ok(SpillSink::last(&file, *key).map(Place::Spilled)),
                    _ => t.memory.reopen(key).map(|s| s.map(Place::Memory)).map_err(SinkError::Memory),
                })?;
                Ok(begun.map(RunSink::Piece))
            }
        }
    }

    fn closed(&self, key: &u64) -> Result<Option<RunSource>, SinkError> {
        match self {
            Self::Files(t) => match t.held_pieces().map_or(Ok(None), |h| h.closed(*key)).map_err(SinkError::Memory)? {
                Some(piece) => Ok(Some(RunSource::Memory(piece))),
                None => t.closed(*key).map_err(SinkError::File),
            },
            Self::Memory(t) => match t.find(*key).map_err(store_err)? {
                Some(Found::Memory(piece)) => Ok(Some(RunSource::Memory(piece))),
                Some(Found::Spilled(file)) => Ok(SpillSink::closed(&file, *key).map(RunSource::Spilled)),
                None => Ok(None),
            },
        }
    }

    /// Refused for a memory project spilled: its chain makes a tape per piece.
    fn create_whole(&mut self, key: &u64) -> Result<RunSink, SinkError> {
        match self {
            Self::Files(t) => t.create(*key, true).map_err(SinkError::File),
            Self::Memory(t) if t.file().is_some() => Err(SinkError::Refused("a whole tape")),
            Self::Memory(t) => PieceStore::create_whole(&mut t.memory, key).map(RunSink::Memory).map_err(SinkError::Memory),
        }
    }

    /// Refused for a memory project spilled, as [Self::create_whole].
    fn open_whole(&mut self, key: &u64) -> Result<Option<RunSink>, SinkError> {
        match self {
            Self::Files(t) => match t.again(*key) {
                Some(sink) => Ok(Some(sink)),
                None => t
                    .files
                    .open_whole(key)
                    .and_then(|s| s.map(|s| t.opened(*key, s)).transpose())
                    .map_err(SinkError::File),
            },
            Self::Memory(t) if t.file().is_some() => Err(SinkError::Refused("a whole tape")),
            Self::Memory(t) => PieceStore::open_whole(&mut t.memory, key)
                .map(|s| s.map(RunSink::Memory))
                .map_err(SinkError::Memory),
        }
    }

    fn first_from(&self, from: u64) -> Result<Option<u64>, SinkError> {
        match self {
            Self::Files(t) => {
                let held = t.held_pieces().map_or(Ok(None), |h| h.first_from(from.max(t.resume_from)));
                // those in memory first: one that moves meanwhile is among the files then
                let held = held.map_err(SinkError::Memory)?;
                Ok(t.first_from(from).map_err(SinkError::File)?.into_iter().chain(held).min())
            }
            Self::Memory(t) => {
                let from = from.max(t.resume_from);
                let memory = PieceStore::first_from(&t.memory, from).map_err(SinkError::Memory)?;
                let spilled = t.file().and_then(|f| f.seqs().into_iter().find(|s| *s >= from));
                Ok(memory.into_iter().chain(spilled).min())
            }
        }
    }

    /// A piece of the file a memory project spilled to stays there: refused.
    fn remove(&mut self, key: &u64) -> Result<bool, SinkError> {
        match self {
            Self::Files(FileTapes { track_folder: Some(TrackTapes { dir, held }), .. }) => {
                // the close that names it is on the disk first
                held.wait_synced().map_err(SinkError::File)?;
                let was_held = held.remove(*key).map_err(store_err)?;
                let path = dir.join(ww_tape_fs::piece_name(*key));
                // one that went while it was in memory has no file
                if !path.try_exists().unwrap_or(true) {
                    return Ok(was_held);
                }
                noted(&path, Doing::Remove)?;
                crate::project::compact::remove_from(dir, &path).map_err(store_err)
            }
            Self::Files(t) => {
                noted(&t.files.path_of(*key), Doing::Remove)?;
                t.files.remove(key).map_err(SinkError::File)
            }
            Self::Memory(t) => match t.find(*key).map_err(store_err)? {
                Some(Found::Spilled(_)) => Err(SinkError::Refused("removing a piece")),
                _ => PieceStore::remove(&mut t.memory, key).map_err(SinkError::Memory),
            },
        }
    }

    /// A file keeps every byte: refused for a piece of the file a memory project spilled to.
    fn drop_front(&mut self, key: &u64, to: u64) -> Result<Option<u64>, SinkError> {
        match self {
            Self::Files(t) => t.files.drop_front(key, to).map_err(SinkError::File),
            Self::Memory(t) => match t.find(*key).map_err(store_err)? {
                Some(Found::Spilled(file)) => Err(SinkError::File(FsError::Whole(file.path()))),
                _ => PieceStore::drop_front(&mut t.memory, key, to).map_err(SinkError::Memory),
            },
        }
    }
}

/// What is about to be done to a piece file, as a test's log takes it.
#[derive(Debug, Clone, Copy)]
#[cfg_attr(not(feature = "fakes"), expect(dead_code, reason = "a test's log alone reads it"))]
pub(crate) enum Doing<'a> {
    Create,
    /// A new file, its name synced later
    Begin,
    Append(&'a [u8]),
    Truncate(u64),
    Sync,
    Remove,
    /// Given another name
    Rename(&'a std::path::Path),
    /// The names in a folder brought to the disk
    SyncFolder,
}

/// [noted_file], for a caller whose errors are a sink's.
pub(crate) fn noted(path: &std::path::Path, doing: Doing<'_>) -> Result<(), SinkError> {
    noted_file(path, doing).map_err(SinkError::File)
}

/// Note what is done to the file at `path` where a test keeps a log of it ([crate::OpLog]), which may refuse it.
#[cfg(feature = "fakes")]
pub(crate) fn noted_file(path: &std::path::Path, doing: Doing<'_>) -> Result<(), FsError> {
    crate::op_log::note(path, doing).map_err(|error| FsError::Io { what: "writing", path: path.to_path_buf(), error })
}

#[cfg(not(feature = "fakes"))]
#[inline]
#[expect(clippy::unnecessary_wraps, reason = "with the feature `fakes` a test makes an operation fail")]
pub(crate) fn noted_file(_: &std::path::Path, _: Doing<'_>) -> Result<(), FsError> {
    Ok(())
}

/// A [SinkError] of a store's error.
fn store_err(e: StoreError) -> SinkError {
    SinkError::Store(Box::new(e))
}

/// A piece writer on a sink of [RunTapes].
pub(crate) type Writer = TapeWriter<RunSink>;

/// The piece being written with the definitions its chain holds: what every write of data passes to ww_tape, which
/// puts the definitions the data needs before it.
pub(crate) struct Out<'a> {
    pub w: &'a mut Writer,
    pub defs: &'a Definitions,
    /// The tracks a block of the chain names ([Chain::declare](crate::chain::Chain::declare))
    pub named: &'a mut std::collections::BTreeSet<u32>,
}

impl Out<'_> {
    /// A chunk block ([TapeWriter::write_chunk]); where it starts in the piece, after the puts placed before it, and
    /// its unit hash as the writer states it.
    pub fn write_chunk(&mut self, head: &ChunkHead, columns: &[(ColumnSpec, &[u8])]) -> Result<Placed, StoreError> {
        let placed = self.w.write_chunk(self.defs, head, columns)?;
        self.named.insert(head.track_number.get());
        Ok(placed)
    }

    /// A small block placed in the next gap ([TapeWriter::defer_block]).
    pub fn defer_block(&mut self, block: Vec<u8>) -> Result<(), StoreError> {
        // a refused block fails the write, so its tracks named too change nothing
        name_tracks(&block, self.named);
        Ok(self.w.defer_block(self.defs, block)?)
    }

    /// A record block of data ([TapeWriter::write_block]).
    pub fn write_block(&mut self, block: &[u8]) -> Result<(), StoreError> {
        self.w.write_block(self.defs, block)?;
        name_tracks(block, self.named);
        Ok(())
    }

    /// Session and seq of the next block the writer places ([TapeWriter::next_id]).
    pub fn next_id(&self) -> BlockId {
        self.w.next_id()
    }
}

/// Add the tracks whose data `block`, which a writer took, holds to `named`: a chunk's or summary's track, a record
/// block's records' tracks.
fn name_tracks(block: &[u8], named: &mut std::collections::BTreeSet<u32>) {
    let Ok(b) = ww_tape::Block::read(block) else { return };
    if let Some(c) = b.chunk() {
        named.insert(c.head().track_number.get());
    } else if let Some(head) = b.summary_head() {
        named.insert(head.track_number.get());
    } else {
        let mut buf = Vec::new();
        if let Ok(d) = b.decode(&mut buf) {
            named.extend(d.records().flatten().map(|r| r.track).filter_map(|t| match t {
                ww_tape::RecordTrack::Data(n) => Some(n.get()),
                ww_tape::RecordTrack::Definitions => None,
            }));
        }
    }
}
