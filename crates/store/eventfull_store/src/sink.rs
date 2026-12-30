//! Where a project's pieces go ([RunTapes]): its file or a stream file, by ww_tape_fs's [FilePieces], or a memory
//! project's tape, by ww_tape's [MemPieces], and once it spilled the file it spilled to ([MemTapes]).

use std::sync::Arc;

use ww_tape::piece::CUT_SLACK;
use ww_tape::sink::{MemError, MemPiece, MemPieces, MemSink, PieceStore, TapeSink};
use ww_tape::{BlockId, ByteSource, ChunkHead, ColumnSpec, Definitions, Placed, TapeWriter};
use ww_tape_fs::{FilePieces, FileSink, FsError};

use crate::error::StoreError;
use crate::held_open::{HeldOpen, ReadFile, WriteFile};
use crate::marks::Marks;
use crate::spill_file::{SpillFile, SpillSink};
use crate::sync::RwLock;

/// Why a piece's sink failed: its file's, or its memory tape's.
#[derive(Debug)]
pub enum SinkError {
    /// A piece file's.
    File(FsError),
    /// A memory tape's.
    Memory(MemError),
    /// Refused for a piece of the file a memory project spilled to, with what was asked.
    Refused(&'static str),
    /// A memory project spilled: finding a piece, or copying the closed ones into its file, failed.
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
/// Every clone shares both. The writer makes its new pieces in the file spilled to last, after the closed pieces not
/// there yet; a reader finds a piece in memory first, then in that file, then in the one spilled to before it. A piece
/// keeps its seq and its bytes wherever it is, so a chunk's place in it stays true.
#[derive(Debug, Clone)]
pub(crate) struct MemTapes {
    pub(crate) memory: MemPieces,
    spilled: Arc<RwLock<Spilled>>,
    /// The pieces before this seq hold bytes from outside the process ([Self::loaded])
    loaded_end: u64,
    /// How often a compact wrote the pieces anew: a piece of another number holds other bytes under the same seq
    compacts: u64,
}

/// The files a memory project spilled to.
#[derive(Debug, Clone, Default)]
struct Spilled {
    /// Where its new pieces are made
    now: Option<Arc<SpillFile>>,
    /// Where they were made before the last spill, while its pieces are copied to `now`
    before: Option<Arc<SpillFile>>,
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
            spilled: Arc::new(RwLock::new(marks.lock("memory.spilled"), Spilled::default())),
            loaded_end: end,
            compacts: 0,
        }
    }

    /// The pieces of `file`, a compact's copy of these, none in memory. A clone of these finds the pieces it found before.
    pub(crate) fn compacted(&self, file: Arc<SpillFile>) -> Self {
        let marks = self.marks();
        let spilled = Spilled { now: Some(file), before: None };
        Self {
            memory: MemPieces::default(),
            spilled: Arc::new(RwLock::new(marks.lock("memory.spilled"), spilled)),
            loaded_end: 0,
            compacts: self.compacts + 1,
        }
    }

    /// The generation of the pieces, which verdicts and kept chunks are of: another once a compact wrote them anew.
    pub(crate) fn generation(&self) -> u64 {
        self.compacts
    }

    /// The file that holds every piece, the project's writer flushed: None while one is in memory, or in the file spilled to
    /// before the last.
    pub(crate) fn whole_file(&self) -> Result<Option<Arc<SpillFile>>, StoreError> {
        let Spilled { now, before } = self.spilled();
        let in_memory = self.memory.keys().map_err(StoreError::read)?;
        Ok(now.filter(|_| before.is_none() && in_memory.is_empty()))
    }

    /// Whether the store they are of marks its operations.
    pub(crate) fn marks(&self) -> Marks {
        self.spilled.marks()
    }

    /// Whether piece `seq` was made from bytes given from outside, maybe written on since.
    pub(crate) fn is_loaded(&self, seq: u64) -> bool {
        seq < self.loaded_end
    }

    fn spilled(&self) -> Spilled {
        self.spilled.reading("no panic holds a memory project's spill").clone()
    }

    /// The file the project spilled to last; None while it is in memory alone.
    pub(crate) fn file(&self) -> Option<Arc<SpillFile>> {
        self.spilled().now
    }

    /// The file spilled to before the last spill, while its pieces are copied.
    pub(crate) fn before(&self) -> Option<Arc<SpillFile>> {
        self.spilled().before
    }

    /// Make new pieces in `file` from now on, and look for pieces there after memory; the file spilled to before is
    /// looked in after it until [Self::moved].
    pub(crate) fn spill_to(&self, file: Arc<SpillFile>) {
        let mut s = self.spilled.writing("no panic holds a memory project's spill");
        s.before = s.now.replace(file);
    }

    /// Let go of the file spilled to before: its pieces are all in the file spilled to last.
    pub(crate) fn moved(&self) {
        self.spilled.writing("no panic holds a memory project's spill").before = None;
    }

    /// Where piece `seq` is: in memory, else in the files spilled to; None when none holds it.
    pub(crate) fn find(&self, seq: u64) -> Result<Option<Found>, StoreError> {
        if let Some(piece) = self.memory.get(&seq).map_err(|e| StoreError::Read(Box::new(e)))? {
            return Ok(Some(Found::Memory(piece)));
        }
        let spilled = self.spilled();
        Ok([spilled.now, spilled.before].into_iter().flatten().find(|f| f.holds(seq)).map(Found::Spilled))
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

    /// The seq of the first piece held, in memory or in the files spilled to: a bound may have dropped those before,
    /// and a spill moved the rest out of memory. None when none is held.
    pub(crate) fn first(&self) -> Result<Option<u64>, StoreError> {
        let memory = self.memory.keys().map_err(|e| StoreError::Read(Box::new(e)))?.first().copied();
        let spilled = self.spilled();
        let files = [spilled.now, spilled.before].into_iter().flatten().filter_map(|f| f.first());
        Ok(memory.into_iter().chain(files).min())
    }

    /// The closed pieces not yet in `file` before piece `next`, in seq order: those in memory, and those of the file
    /// spilled to before.
    fn behind(&self, file: &SpillFile, next: u64) -> Result<Vec<(u64, Found)>, SinkError> {
        let from = file.last().map_or(0, |last| last + 1);
        let mut pieces = Vec::new();
        for seq in self.memory.keys().map_err(SinkError::Memory)?.into_iter().filter(|s| (from..next).contains(s)) {
            if let Some(piece) = self.memory.get(&seq).map_err(SinkError::Memory)? {
                pieces.push((seq, Found::Memory(piece)));
            }
        }
        if let Some(before) = self.before() {
            for seq in before.seqs().into_iter().filter(|s| (from..next).contains(s)) {
                if !pieces.iter().any(|(s, _)| *s == seq) {
                    pieces.push((seq, Found::Spilled(Arc::clone(&before))));
                }
            }
        }
        pieces.sort_by_key(|(seq, _)| *seq);
        Ok(pieces)
    }

    /// Copy into `file` the closed pieces before piece `next` not there yet ([Self::behind]), in seq order.
    pub(crate) fn catch_up(&self, file: &SpillFile, next: u64) -> Result<(), StoreError> {
        for (seq, piece) in self.behind(file, next).map_err(|e| StoreError::Read(Box::new(e)))? {
            match piece {
                Found::Memory(m) => file.append(seq, &m)?,
                Found::Spilled(from) => {
                    let piece = SpillSink::closed(&from, seq).expect("a piece listed in a spill file stays there");
                    file.append(seq, &piece)?;
                }
            }
        }
        Ok(())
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
    /// Whether the reads of the files are marks
    marks: Marks,
}

impl RunTapes {
    /// Every piece in the one file at `path`, of a store with `marks`.
    pub(crate) fn file(path: &std::path::Path, marks: Marks) -> Self {
        Self::Files(FileTapes { files: FilePieces::file(path), label: None, held: None, marks })
    }

    /// The files read through `held`, which holds the newest once a writer opens it to go on.
    pub(crate) fn held(self, held: HeldOpen) -> Self {
        match self {
            Self::Files(t) => Self::Files(FileTapes { held: Some(held), ..t }),
            memory @ Self::Memory(_) => memory,
        }
    }

    /// A file per piece in the folder `dir`, each named after its seq and `label` until another is set
    /// ([Self::set_label]).
    pub(crate) fn folder(dir: &std::path::Path, label: Option<String>, marks: Marks) -> Self {
        Self::Files(FileTapes { files: FilePieces::new(dir), label, held: None, marks })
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
    Memory(MemSink),
    Spilled(SpillSink),
}

impl core::fmt::Debug for RunSink {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        match self {
            Self::File(_) => f.write_str("RunSink::File"),
            Self::Memory(s) => f.debug_tuple("RunSink::Memory").field(s).finish(),
            Self::Spilled(s) => f.debug_tuple("RunSink::Spilled").field(s).finish(),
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
            Self::Spilled(s) => s.write_all(bytes),
        }
    }

    fn sync(&mut self) -> Result<(), SinkError> {
        match self {
            Self::File(s) => s.sync().map_err(SinkError::File),
            Self::Memory(s) => s.sync().map_err(SinkError::Memory),
            Self::Spilled(s) => s.sync(),
        }
    }

    fn close(&mut self) -> Result<(), SinkError> {
        match self {
            Self::File(s) => s.close().map_err(SinkError::File),
            Self::Memory(s) => s.close().map_err(SinkError::Memory),
            Self::Spilled(s) => s.close(),
        }
    }

    fn size(&self) -> Result<u64, SinkError> {
        match self {
            Self::File(s) => TapeSink::size(s).map_err(SinkError::File),
            Self::Memory(s) => TapeSink::size(s).map_err(SinkError::Memory),
            Self::Spilled(s) => TapeSink::size(s),
        }
    }

    fn read_at(&self, offset: u64, buf: &mut [u8]) -> Result<(), SinkError> {
        match self {
            Self::File(s) => TapeSink::read_at(s, offset, buf).map_err(SinkError::File),
            Self::Memory(s) => TapeSink::read_at(s, offset, buf).map_err(SinkError::Memory),
            Self::Spilled(s) => TapeSink::read_at(s, offset, buf),
        }
    }

    fn truncate(&mut self, len: u64) -> Result<(), SinkError> {
        match self {
            Self::File(s) => s.truncate(len).map_err(SinkError::File),
            Self::Memory(s) => s.truncate(len).map_err(SinkError::Memory),
            Self::Spilled(s) => s.truncate(len),
        }
    }

    /// A piece in memory reserves its cut and a quarter more, not ww_tape's [CUT_SLACK]: the reserve is held as long
    /// as the piece, and at a cut of 128 KiB that slack would be 8 times the bytes. A piece past it grows its buffer.
    fn reserve(&mut self, bytes: u64) {
        match self {
            Self::File(s) => s.reserve(bytes),
            Self::Memory(s) => {
                let cut = bytes.saturating_sub(CUT_SLACK.get());
                s.reserve(cut.saturating_add(cut / 4));
            }
            Self::Spilled(_) => {}
        }
    }

    fn base(&self) -> u64 {
        match self {
            Self::File(s) => s.base(),
            Self::Memory(s) => s.base(),
            Self::Spilled(s) => s.base(),
        }
    }

    fn holds_pieces(&self) -> bool {
        match self {
            Self::File(s) => s.holds_pieces(),
            Self::Memory(s) => s.holds_pieces(),
            Self::Spilled(s) => s.holds_pieces(),
        }
    }

    fn rebase(&mut self, base: u64) -> Result<(), SinkError> {
        match self {
            Self::File(s) => s.rebase(base).map_err(SinkError::File),
            Self::Memory(s) => s.rebase(base).map_err(SinkError::Memory),
            Self::Spilled(s) => s.rebase(base),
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
    /// The file `sink` opened to go on, read through what an open holds of it.
    fn written(&self, sink: FileSink) -> Result<RunSink, FsError> {
        let file = match &self.held {
            Some(held) => WriteFile::held(sink, held)?,
            None => WriteFile::new(sink, self.marks),
        };
        Ok(RunSink::File(file))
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

    /// A memory project spilled makes the piece at the end of the file it spilled to, once the closed pieces before
    /// it are there ([MemTapes::catch_up]).
    fn create(&mut self, key: &u64) -> Result<RunSink, SinkError> {
        match self {
            Self::Files(t) => {
                t.files.set_next_label(t.label.as_deref()).map_err(SinkError::File)?;
                t.files.create(key).map(|s| RunSink::File(WriteFile::new(s, t.marks))).map_err(SinkError::File)
            }
            Self::Memory(t) => match t.file() {
                Some(file) => {
                    t.catch_up(&file, *key).map_err(store_err)?;
                    file.begin_piece(*key).map(RunSink::Spilled).map_err(SinkError::File)
                }
                None => PieceStore::create(&mut t.memory, key).map(RunSink::Memory).map_err(SinkError::Memory),
            },
        }
    }

    /// Of the file a memory project spilled to the last piece alone: one before it is never written again, None.
    fn reopen(&mut self, key: &u64) -> Result<Option<RunSink>, SinkError> {
        match self {
            Self::Files(t) => t.files.reopen(key).and_then(|s| s.map(|s| t.written(s)).transpose()).map_err(SinkError::File),
            Self::Memory(t) => match t.file() {
                Some(file) if file.holds(*key) => Ok(SpillSink::last(&file, *key).map(RunSink::Spilled)),
                _ => PieceStore::reopen(&mut t.memory, key).map(|s| s.map(RunSink::Memory)).map_err(SinkError::Memory),
            },
        }
    }

    fn closed(&self, key: &u64) -> Result<Option<RunSource>, SinkError> {
        match self {
            Self::Files(t) => t
                .files
                .closed(key)
                .map(|s| s.map(|s| RunSource::File(ReadFile::new(s, &t.files.path_of(*key), (t.held.as_ref(), t.marks)))))
                .map_err(SinkError::File),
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
            Self::Files(t) => t
                .files
                .create_whole(key)
                .map(|s| RunSink::File(WriteFile::new(s, t.marks)))
                .map_err(SinkError::File),
            Self::Memory(t) if t.file().is_some() => Err(SinkError::Refused("a whole tape")),
            Self::Memory(t) => PieceStore::create_whole(&mut t.memory, key).map(RunSink::Memory).map_err(SinkError::Memory),
        }
    }

    /// Refused for a memory project spilled, as [Self::create_whole].
    fn open_whole(&mut self, key: &u64) -> Result<Option<RunSink>, SinkError> {
        match self {
            Self::Files(t) => {
                let Some(sink) = t.files.open_whole(key).map_err(SinkError::File)? else {
                    return Ok(None);
                };
                t.written(sink).map(Some).map_err(SinkError::File)
            }
            Self::Memory(t) if t.file().is_some() => Err(SinkError::Refused("a whole tape")),
            Self::Memory(t) => PieceStore::open_whole(&mut t.memory, key)
                .map(|s| s.map(RunSink::Memory))
                .map_err(SinkError::Memory),
        }
    }

    fn first_from(&self, from: u64) -> Result<Option<u64>, SinkError> {
        match self {
            Self::Files(t) => t.files.first_from(from).map_err(SinkError::File),
            Self::Memory(t) => {
                let memory = PieceStore::first_from(&t.memory, from).map_err(SinkError::Memory)?;
                let spilled = t.spilled();
                let files = [spilled.now, spilled.before]
                    .into_iter()
                    .flatten()
                    .filter_map(|f| f.seqs().into_iter().find(|s| *s >= from));
                Ok(memory.into_iter().chain(files).min())
            }
        }
    }

    /// A piece of the file a memory project spilled to stays there: refused.
    fn remove(&mut self, key: &u64) -> Result<bool, SinkError> {
        match self {
            Self::Files(t) => t.files.remove(key).map_err(SinkError::File),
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
